// hub 的 IPC 命令：只做转接，业务在 app/ 对应模块。

use super::*;
use crate::app::error::ErrorKind;
// 下载走 RealHttp（尊重新的代理模式）；get 是 Http trait 的默认方法
use crate::app::net::Http as _;

// ------------------------------------------------------------ 技能与 MCP

pub fn target_keys(names: &[String]) -> Vec<crate::contracts::TargetKey> {
    names
        .iter()
        .filter_map(|name| crate::app::hub::targets::from_key_name(name))
        .collect()
}

/// 链接只接受 http(s)：命令是本机边界，不能只靠前端校验 scheme。
fn check_download_url(url: &str) -> std::result::Result<(), AppError> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(())
    } else {
        Err(AppError::new(
            ErrorKind::Invalid,
            "只支持 http:// 或 https:// 开头的链接",
        ))
    }
}

/// 从链接下载一段文本。走 RealHttp（尊重代理模式），限 5 MB 防把大文件当技能/MCP。
/// 返回 JSON 形态的错误串，与其余命令一样用 `?` 上抛即可。
async fn download_text(url: &str) -> std::result::Result<String, String> {
    const MAX_BYTES: usize = 5 * 1024 * 1024;
    check_download_url(url).map_err(err_text)?;
    let http = crate::app::net::RealHttp::new();
    let resp = http.get(url).await.map_err(|e| {
        err_text(AppError::new(
            e.kind,
            format!("下载链接失败：{}", e.message),
        ))
    })?;
    if !resp.is_ok() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            format!("下载链接失败：HTTP {}（链接不可用或已失效）", resp.status),
        )));
    }
    if resp.body.trim().is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "下载到的内容是空的，不像是一个技能或 MCP 配置",
        )));
    }
    if resp.body.len() > MAX_BYTES {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "下载的内容超过 5 MB，不像是一个技能或 MCP 配置",
        )));
    }
    Ok(resp.body)
}

/// 技能 + MCP + 平台清单，一次读完。
pub async fn hub_snapshot(
    state: &AppState,
) -> std::result::Result<crate::app::hub::HubSnapshot, String> {
    let hub = state.hub.clone();
    crate::app::runtime::blocking(move || crate::app::hub::snapshot(&hub))
        .await
        .map_err(err_text)
}

/// 从某个平台批量把技能收进技能库（「从软件保存到库」）。
pub async fn hub_skill_import_many(
    state: &AppState,
    target: String,
    names: Vec<String>,
) -> std::result::Result<crate::app::hub::ImportReport, String> {
    let hub = state.hub.clone();
    let key = crate::app::hub::targets::from_key_name(&target).ok_or_else(|| {
        err_text(AppError::new(
            ErrorKind::Invalid,
            format!("未知平台：{target}"),
        ))
    })?;
    let report =
        crate::app::runtime::blocking(move || crate::app::hub::import_many(&hub, key, &names))
            .await
            .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?;
    // 一条都没导进来就是失败：只看 errors 非空会把
    // 「10 个全失败」和「9 成功 1 失败」在级别上混为一谈
    let level = if report.errors.is_empty() {
        Level::Info
    } else if report.imported.is_empty() {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = if report.errors.is_empty() {
        String::new()
    } else {
        format!(" · 失败明细={}", report.errors.join("；"))
    };
    log::log(
        level,
        "hub",
        format!("从平台导入技能：{}{detail}", report.summary()),
    );
    Ok(report)
}

/// 部署技能到选中的平台：平台已有的同名目录先备份再换成指向库的链接。
pub async fn hub_skill_deploy(
    state: &AppState,
    name: String,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    let report = crate::app::runtime::blocking(move || {
        crate::app::hub::skills::deploy(&hub, &name, &keys)
    })
    .await
    .map_err(err_text)?
    .map_err(err_text)?;
    // 部署全失败必须是 error：界面只会说一句「部署失败」，日志里得有原因
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!("部署技能：{}{detail}", report.summary()),
    );
    Ok(report)
}

/// 一键部署全部技能：逐个把选中的技能写到目标平台，单条失败记进报告并继续。
pub async fn hub_skill_deploy_many(
    state: &AppState,
    names: Vec<String>,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    if names.is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "没有可部署的条目",
        )));
    }
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    let job_names = names.clone();
    let report = crate::app::runtime::blocking(move || {
        let mut report = crate::app::hub::DeployReport::default();
        for name in &job_names {
            match crate::app::hub::skills::deploy(&hub, name, &keys) {
                Ok(one) => report.steps.extend(one.steps),
                // 单条失败不中断整批：记一条失败 step，用户仍能看到是哪一条、为什么
                Err(e) => report.steps.push(crate::app::hub::Step {
                    ok: false,
                    target: name.clone(),
                    message: e.message,
                    path: String::new(),
                    conflict: false,
                }),
            }
        }
        report
    })
    .await
    .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!(
            "批量部署技能：{} 项 · {}{detail}",
            names.len(),
            report.summary()
        ),
    );
    Ok(report)
}

/// 从平台移除技能（只删本工具部署的副本）。
pub async fn hub_skill_remove(
    state: &AppState,
    name: String,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    let report =
        crate::app::runtime::blocking(move || crate::app::hub::skills::remove(&hub, &name, &keys))
            .await
            .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!("移除技能：{}{detail}", report.summary()),
    );
    Ok(report)
}

/// 统一删除技能：库和全部平台的同名副本一起删。
pub async fn hub_skill_delete(
    state: &AppState,
    name: String,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let job_name = name.clone();
    let report =
        crate::app::runtime::blocking(move || crate::app::hub::skills::delete(&hub, &job_name))
            .await
            .map_err(err_text)?
            .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!("统一删除技能：{name} · {}{detail}", report.summary()),
    );
    Ok(report)
}

/// 批量统一删除技能：库和全部平台的同名副本一起删，逐项备份进回收站。
pub async fn hub_skill_delete_many(
    state: &AppState,
    names: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let job_names = names.clone();
    let report =
        crate::app::runtime::blocking(move || crate::app::hub::skills::delete_many(&hub, &job_names))
            .await
            .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!(
            "批量统一删除技能：{} 项 · {}{detail}",
            names.len(),
            report.summary()
        ),
    );
    Ok(report)
}

/// 从某个平台把技能导入库。
pub async fn hub_skill_import(
    state: &AppState,
    target: String,
    name: String,
) -> std::result::Result<crate::app::hub::skills::SkillInfo, String> {
    let hub = state.hub.clone();
    let key = crate::app::hub::targets::from_key_name(&target).ok_or_else(|| {
        err_text(AppError::new(
            ErrorKind::Invalid,
            format!("未知平台：{target}"),
        ))
    })?;
    crate::app::runtime::blocking(move || crate::app::hub::skills::import(&hub, key, &name))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

#[derive(serde::Serialize)]

pub struct McpImportReport {
    pub names: Vec<String>,
    pub report: crate::app::hub::DeployReport,
}

/// 手动导入：把一个本地技能目录复制进技能库。
pub async fn hub_skill_import_local(
    state: &AppState,
    path: String,
) -> std::result::Result<crate::app::hub::skills::SkillInfo, String> {
    let hub = state.hub.clone();
    let folder = std::path::PathBuf::from(path.trim());
    let info =
        crate::app::runtime::blocking(move || crate::app::hub::skills::import_local(&hub, &folder))
            .await
            .map_err(err_text)?
            .map_err(err_text)?;
    log::log(
        Level::Info,
        "hub",
        format!("手动导入技能：{} · {}", info.name, info.summary()),
    );
    Ok(info)
}

/// 从链接下载 SKILL.md 正文并保存进技能库（代理模式由 RealHttp 决定）。
/// 名字优先取正文 frontmatter 的 name，没写才用 URL 末段（安全化，非法则报错）。
pub async fn hub_skill_import_url(
    state: &AppState,
    url: String,
) -> std::result::Result<crate::app::hub::skills::SkillInfo, String> {
    let text = download_text(&url).await?;
    let hub = state.hub.clone();
    let url_label = url.clone();
    let info = crate::app::runtime::blocking(
        move || -> crate::app::error::Result<crate::app::hub::skills::SkillInfo> {
            let declared = crate::app::hub::skills::declared_name_from_text(&text);
            let name = if declared.trim().is_empty() {
                crate::app::hub::skills::name_from_url(&url)?.trim().to_string()
            } else {
                declared.trim().to_string()
            };
            // create 自带同名冲突检测，绝不覆盖已有技能
            crate::app::hub::skills::create(&hub, &name, &text)
        },
    )
    .await
    .map_err(err_text)?
    .map_err(err_text)?;
    log::log(
        Level::Info,
        "hub",
        format!(
            "从链接导入技能（{url_label}）：{} · {}",
            info.name,
            info.summary()
        ),
    );
    Ok(info)
}

/// 手动创建：把一段 SKILL.md 正文落成库里的一个技能。
pub async fn hub_skill_create(
    state: &AppState,
    name: String,
    text: String,
) -> std::result::Result<crate::app::hub::skills::SkillInfo, String> {
    let hub = state.hub.clone();
    let info =
        crate::app::runtime::blocking(move || crate::app::hub::skills::create(&hub, &name, &text))
            .await
            .map_err(err_text)?
            .map_err(err_text)?;
    log::log(
        Level::Info,
        "hub",
        format!("新建技能：{} · {}", info.name, info.summary()),
    );
    Ok(info)
}

/// 把一条「软件自带」的 MCP 收进分发库（原位打标记，再按需写到其他平台）。
pub async fn hub_mcp_claim(
    state: &AppState,
    name: String,
    source: String,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let key = crate::app::hub::targets::from_key_name(&source).ok_or_else(|| {
        err_text(AppError::new(
            ErrorKind::Invalid,
            format!("未知平台：{source}"),
        ))
    })?;
    let keys = target_keys(&targets);
    let report =
        crate::app::runtime::blocking(move || crate::app::hub::mcp_claim(&hub, &name, key, &keys))
            .await
            .map_err(err_text)?
            .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!("收录 MCP：{}{detail}", report.summary()),
    );
    Ok(report)
}

/// 把一段 MCP 配置文本解析并写到目标平台，组装成报告。
/// `hub_mcp_import` 与 `hub_mcp_import_url` 共用这一段，避免两处口径漂移。
fn import_mcp_text(
    hub: &crate::app::hub::Hub,
    text: &str,
    keys: &[crate::contracts::TargetKey],
) -> std::result::Result<McpImportReport, AppError> {
    let entries = crate::app::hub::parse_text(text)?;
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let mut report = crate::app::hub::DeployReport::default();
    for entry in &entries {
        let one = crate::app::hub::mcp_add(hub, entry, keys);
        report.steps.extend(one.steps);
    }
    Ok(McpImportReport { names, report })
}

/// 粘贴一段 MCP 配置，写到选中的平台。
pub async fn hub_mcp_import(
    state: &AppState,
    text: String,
    targets: Vec<String>,
) -> std::result::Result<McpImportReport, String> {
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    if keys.is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "先选至少一个平台",
        )));
    }
    let report = crate::app::runtime::blocking(move || import_mcp_text(&hub, &text, &keys))
        .await
        .map_err(err_text)?
        .map_err(err_text)?;
    log::log(
        Level::Info,
        "hub",
        format!(
            "导入 MCP：{} · {}",
            report.names.join("、"),
            report.report.summary()
        ),
    );
    Ok(report)
}

/// 从链接下载 MCP 配置并写到选中的平台（代理模式由 RealHttp 决定）。
pub async fn hub_mcp_import_url(
    state: &AppState,
    url: String,
    targets: Vec<String>,
) -> std::result::Result<McpImportReport, String> {
    let text = download_text(&url).await?;
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    if keys.is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "先选至少一个平台",
        )));
    }
    let report = crate::app::runtime::blocking(move || import_mcp_text(&hub, &text, &keys))
        .await
        .map_err(err_text)?
        .map_err(err_text)?;
    log::log(
        Level::Info,
        "hub",
        format!(
            "从链接导入 MCP（{url}）：{} · {}",
            report.names.join("、"),
            report.report.summary()
        ),
    );
    Ok(report)
}

/// 从本地配置文件导入 MCP：读文件内容当配置，写到选中的平台。
/// 与「链接导入」「粘贴配置」共用 import_mcp_text，三种入口口径一致。
pub async fn hub_mcp_import_local(
    state: &AppState,
    path: String,
    targets: Vec<String>,
) -> std::result::Result<McpImportReport, String> {
    const MAX_BYTES: u64 = 5 * 1024 * 1024;
    let file = std::path::PathBuf::from(path.trim());
    let text = crate::app::runtime::blocking(
        move || -> std::result::Result<String, AppError> {
            if !file.is_file() {
                return Err(AppError::new(
                    ErrorKind::Invalid,
                    format!("不是本地文件：{}", file.display()),
                ));
            }
            let meta = std::fs::metadata(&file)
                .map_err(|e| AppError::new(ErrorKind::Io, format!("读取文件信息失败：{e}")))?;
            if meta.len() > MAX_BYTES {
                return Err(AppError::new(
                    ErrorKind::Invalid,
                    "文件超过 5 MB，不像是一份 MCP 配置",
                ));
            }
            std::fs::read_to_string(&file)
                .map_err(|e| AppError::new(ErrorKind::Io, format!("读取文件失败：{e}")))
        },
    )
    .await
    .map_err(err_text)?
    .map_err(err_text)?;
    if text.trim().is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "文件是空的，不像是一份 MCP 配置",
        )));
    }
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    if keys.is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "先选至少一个平台",
        )));
    }
    let label = path.trim().to_string();
    let report = crate::app::runtime::blocking(move || import_mcp_text(&hub, &text, &keys))
        .await
        .map_err(err_text)?
        .map_err(err_text)?;
    log::log(
        Level::Info,
        "hub",
        format!(
            "从本地文件导入 MCP（{label}）：{} · {}",
            report.names.join("、"),
            report.report.summary()
        ),
    );
    Ok(report)
}

/// 从选中的平台删掉一条 MCP（只删本工具写的）。
pub async fn hub_mcp_remove(
    state: &AppState,
    name: String,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    crate::app::runtime::blocking(move || crate::app::hub::mcp_remove(&hub, &name, &keys))
        .await
        .map_err(err_text)
}

/// 统一删除 MCP：所有平台的同名条目一起删，含非本工具写的。
pub async fn hub_mcp_delete(
    state: &AppState,
    name: String,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let job_name = name.clone();
    let report =
        crate::app::runtime::blocking(move || crate::app::hub::mcp_delete(&hub, &job_name))
            .await
            .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!("统一删除 MCP：{name} · {}{detail}", report.summary()),
    );
    Ok(report)
}

/// 把一条已存在的 MCP 条目写到更多平台（MCP 表每行的「部署」）。
pub async fn hub_mcp_deploy(
    state: &AppState,
    name: String,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    crate::app::runtime::blocking(move || crate::app::hub::mcp_deploy(&hub, &name, &keys))
        .await
        .map_err(err_text)
}

/// 一键部署全部 MCP：逐个把选中的条目写到目标平台，单条失败记进报告并继续。
pub async fn hub_mcp_deploy_many(
    state: &AppState,
    names: Vec<String>,
    targets: Vec<String>,
) -> std::result::Result<crate::app::hub::DeployReport, String> {
    if names.is_empty() {
        return Err(err_text(AppError::new(
            ErrorKind::Invalid,
            "没有可部署的条目",
        )));
    }
    let hub = state.hub.clone();
    let keys = target_keys(&targets);
    let job_names = names.clone();
    let report = crate::app::runtime::blocking(move || {
        let mut report = crate::app::hub::DeployReport::default();
        for name in &job_names {
            let one = crate::app::hub::mcp_deploy(&hub, name, &keys);
            report.steps.extend(one.steps);
        }
        report
    })
    .await
    .map_err(err_text)?;
    let level = if report.failed() == 0 {
        Level::Info
    } else if report.done() == 0 {
        Level::Error
    } else {
        Level::Warn
    };
    let detail = report
        .first_error()
        .map(|e| format!(" · 首个失败={e}"))
        .unwrap_or_default();
    log::log(
        level,
        "hub",
        format!(
            "批量部署 MCP：{} 项 · {}{detail}",
            names.len(),
            report.summary()
        ),
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 下载入口的 scheme 白名单：真值表覆盖两类合法与常见误填，
    /// 防止非 http(s) 链接（file/data 等）被当成技能或 MCP 拉取。
    #[test]
    fn download_url_accepts_only_http_schemes() {
        assert!(check_download_url("https://x/SKILL.md").is_ok());
        assert!(check_download_url("  HTTP://x/mcp.json  ").is_ok());
        assert!(check_download_url("file:///C:/secret").is_err());
        assert!(check_download_url("data:text/plain,hi").is_err());
        assert!(check_download_url("x/SKILL.md").is_err());
    }
}
