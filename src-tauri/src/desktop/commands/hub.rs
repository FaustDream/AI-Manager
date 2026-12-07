// hub 的 IPC 命令：只做转接，业务在 app/ 对应模块。

use super::*;
use crate::app::error::ErrorKind;

// ------------------------------------------------------------ 技能与 MCP

pub fn target_keys(names: &[String]) -> Vec<crate::contracts::TargetKey> {
    names
        .iter()
        .filter_map(|name| crate::app::hub::targets::from_key_name(name))
        .collect()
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
    crate::app::runtime::blocking(move || {
        let entries = crate::app::hub::parse_text(&text)?;
        let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        let mut report = crate::app::hub::DeployReport::default();
        for entry in &entries {
            let one = crate::app::hub::mcp_add(&hub, entry, &keys);
            report.steps.extend(one.steps);
        }
        Ok(McpImportReport { names, report })
    })
    .await
    .map_err(err_text)?
    .map_err(err_text)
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
