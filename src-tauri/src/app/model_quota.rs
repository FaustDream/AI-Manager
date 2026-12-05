//! Hy4 flash 等模型的「免费额度」读数。
//!
//! 服务端不给查询端点：额度随每次对话的 `usage.quota` 下发，客户端把它写进
//! `~/.workbuddy{,-ai}/projects/**/*.jsonl` 的 `providerData.rawUsage.quota`。
//! 这里只读那份落盘记录，取本机最近一次读数；发对话请求去「刷新」会消耗额度，
//! 所以宁可显示上次读数，也不为一次展示去打模型接口。

use crate::app::accounts::credential::Credential;
use crate::app::clients::Roots;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::net::{Http, HttpRequest};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 对话端点：额度只能随这一发的 usage 下发，没有独立查询接口。
const CHAT_CN: &str = "https://copilot.tencent.com/v2/chat/completions";
const CHAT_INTL: &str = "https://www.workbuddy.ai/v2/chat/completions";
/// 渠道校验按官方客户端形态放行；UA/Origin 随版本域切换，不能只换 token。
const CLIENT_VERSION: &str = "5.11.3";
const UA_CN: &str = "WorkBuddy/5.11.3";
const UA_INTL: &str = "WorkBuddy AI/5.11.3";
const ORIGIN_CN: &str = "https://www.codebuddy.cn";
const ORIGIN_INTL: &str = "https://www.workbuddy.ai";

/// percent 真机下发的是数字，老快照里也可能是数字字符串；两种都认。
fn parse_percent(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
}

/// 重置时刻：真机既有 10 位 unix 秒，也有 11 位「秒×10」（服务端多带一位）；
/// 按位数阈值区分，先还原成秒再换成界面要的毫秒。
fn parse_reset_ms(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    let seconds = value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        .or_else(|| value.as_f64().map(|f| f as i64))?;
    if seconds.unsigned_abs() >= 10_000_000_000 {
        Some((seconds / 10).saturating_mul(1000))
    } else {
        Some(seconds.saturating_mul(1000))
    }
}

/// 429 body 里 code/msg/resetAt 一次取齐：code/msg 留作日志证据，resetAt 给倒计时。
#[derive(Debug, PartialEq, Eq)]
struct Quota429 {
    code: Option<i64>,
    msg: String,
    resets_at: Option<i64>,
}

fn parse_429(body: &str) -> Quota429 {
    let value: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    Quota429 {
        code: value.get("code").and_then(|v| v.as_i64()).or_else(|| {
            value
                .get("code")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse().ok())
        }),
        msg: value
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        resets_at: parse_reset_ms(value.get("resetAt").or_else(|| value.get("reset_at"))),
    }
}

/// sha256("wb2a:{purpose}:{uid}") 前 18 字节：同一账号跨重启恒定的虚拟设备 id。
fn stable_id(purpose: &str, uid: &str) -> String {
    let digest = Sha256::digest(format!("wb2a:{purpose}:{uid}").as_bytes());
    digest
        .iter()
        .take(18)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 会话族五个 ID 各有语义，不能复用同一个值；纳秒 + 序号保证每次调用都不同。
fn unique_hex(label: &str) -> String {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seed = format!("{label}:{nanos}:{}:{}", std::process::id(), NONCE.fetch_add(1, Ordering::Relaxed));
    let digest = Sha256::digest(seed.as_bytes());
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelFreeQuota {
    /// 模型 id；服务端口径（hy4flash-free / hy4-flash / deepseek-v4.1-flash …）
    pub model: String,
    /// 界面短名；只展示 Hy4 flash / DeepSeek V4.1 Flash 两类
    pub label: String,
    /// 服务端下发的**已用**百分比（0–100）；实测连续对话后该值上升。
    /// 界面显示的「剩余」需用 100 减它，不能把它直接当剩余。
    pub percent: f64,
    /// 重置时刻，毫秒；服务端是 unix 秒字符串
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub resets_at: Option<i64>,
    /// 读数时刻（那条 jsonl 的 timestamp），毫秒
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub read_at: Option<i64>,
    /// 探测时服务端直接返回 429：额度已用完（比快照百分比更权威）
    pub exhausted: bool,
}

/// 会话正文在 `projects/<slug>/<id>.jsonl`，slug 下还可能有子目录。
fn jsonl_files(projects: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(projects, &mut files);
    files.sort();
    files
}

/// 从一条 jsonl 记录里取 `providerData.rawUsage.quota` 与 timestamp。
fn quota_of_line(line: &str) -> Option<(i64, ModelFreeQuota)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let quota = value.pointer("/providerData/rawUsage/quota")?;
    let model = quota.get("model")?.as_str()?.to_string();
    let percent = parse_percent(quota.get("percent")?)?;
    let resets_at = parse_reset_ms(quota.get("reset_at"));
    let read_at = value
        .get("timestamp")
        .and_then(|v| v.as_i64())
        .or_else(|| value.get("timestamp").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()));
    Some((
        read_at.unwrap_or(0),
        ModelFreeQuota {
            model,
            label: String::new(),
            percent,
            resets_at,
            read_at,
            exhausted: false,
        },
    ))
}

/// 只认这两类模型：Hy4 flash（免费档与其付费档共用同一个额度窗口）与 DS V4.1 Flash。
/// 服务端真实 id 是 `hy4flash-free`（无连字符）和 `deepseek-v4.1-flash`；
/// 老快照里带连字符的 `hy4-flash-free` 同样归到 Hy4 flash，历史读数不丢。
/// 其余模型的 quota 不进界面，免得把无关读数当成用户的免费额度。
/// 返回显示名与排序权重（Hy4 在前）。
fn model_label(model: &str) -> Option<(&'static str, u8)> {
    let m = model.to_ascii_lowercase();
    if m.contains("hy4") && m.contains("flash") {
        Some(("Hy4 flash", 0))
    } else if m.contains("deepseek") && m.contains("v4.1") && m.contains("flash") && !m.contains("economy") {
        // -economy 是另一计费档，与标准 flash 不是同一个额度窗口，不能混进同一行
        Some(("DeepSeek V4.1 Flash", 1))
    } else {
        None
    }
}

/// 一份本地快照的来源：会话 jsonl 目录 + 记录 session→uid 的库。
/// 国内版 CodeBuddy CLI 把会话写在 `~/.codebuddy/projects`、归属在 `codebuddy.db`
/// 的 `conversations` 表；WorkBuddy 桌面版是 `~/.workbuddy/projects` + `workbuddy.db`
/// 的 `sessions` 表。两者都得认，否则国内版额度一直读不到。
struct SnapshotSource {
    projects: PathBuf,
    db: PathBuf,
    table: &'static str,
}

fn sources(roots: &Roots, intl: bool) -> Vec<SnapshotSource> {
    if intl {
        let root = roots.workbuddy(true);
        vec![SnapshotSource {
            projects: root.join("projects"),
            db: root.join("workbuddy.db"),
            table: "sessions",
        }]
    } else {
        let cli = roots.codebuddy_home();
        let desk = roots.workbuddy(false);
        vec![
            SnapshotSource {
                projects: cli.join("projects"),
                db: cli.join("codebuddy.db"),
                table: "conversations",
            },
            SnapshotSource {
                projects: desk.join("projects"),
                db: desk.join("workbuddy.db"),
                table: "sessions",
            },
        ]
    }
}

/// 取某个 uid 在一份快照来源里拥有的 session id。jsonl 的文件名就是 session id，
/// 据此把读数分到账号——不这么做的话，同一客户端目录下所有账号会共用一条读数。
/// 库不存在（该来源没用过）返回空集合，不报错。
fn session_ids_of(src: &SnapshotSource, uid: &str) -> Result<HashSet<String>> {
    let mut ids = HashSet::new();
    if !src.db.is_file() {
        return Ok(ids);
    }
    let conn = match Connection::open_with_flags(&src.db, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(conn) => conn,
        Err(_) => return Ok(ids),
    };
    // 表名来自本模块固定常量，不是外部输入
    let sql = format!("SELECT id FROM {} WHERE user_id = ?1", src.table);
    let mut stmt = match conn.prepare(&sql) {
        Ok(stmt) => stmt,
        Err(_) => return Ok(ids),
    };
    let rows = match stmt.query_map([uid], |row| row.get::<_, String>(0)) {
        Ok(rows) => rows,
        Err(_) => return Ok(ids),
    };
    for row in rows.flatten() {
        ids.insert(row);
    }
    Ok(ids)
}

/// 从流式对话响应里取最后一帧 `usage.quota`。服务端只在这一发下发实时额度。
fn quota_from_sse(sse: &str) -> Option<ModelFreeQuota> {
    let mut found = None;
    for line in sse.lines() {
        let Some(text) = line.strip_prefix("data:") else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() || text == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        // 前面每个 chunk 的 usage 都是 null，最后一帧才有 quota；逐帧跳过无效帧。
        let Some(quota) = value.pointer("/usage/quota") else {
            continue;
        };
        let Some(model) = quota.get("model").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(percent) = quota.get("percent").and_then(parse_percent) else {
            continue;
        };
        let resets_at = parse_reset_ms(quota.get("reset_at"));
        let Some((label, _)) = model_label(model) else {
            continue;
        };
        found = Some(ModelFreeQuota {
            model: model.to_string(),
            label: label.to_string(),
            percent,
            resets_at,
            read_at: Some(chrono::Local::now().timestamp_millis()),
            exhausted: false,
        });
    }
    found
}

/// 发一次最小对话，取服务端下发的实时额度。只在用户主动刷新时调用：
/// 不发对话就没有新快照，本地历史快照不能代表当前用量。
pub async fn probe(
    cred: &Credential,
    http: &dyn Http,
    intl: bool,
    model: &str,
) -> Result<Option<ModelFreeQuota>> {
    let url = if intl { CHAT_INTL } else { CHAT_CN };
    let uid = cred.meta_str("uid").unwrap_or("");
    let origin = if intl { ORIGIN_INTL } else { ORIGIN_CN };
    let mut req = HttpRequest::post(url);
    // /v2 按官方客户端形态做渠道校验；缺任何一支头族就会被判 11128，
    // 所以这里逐项复刻桌面端请求，而不是只塞 token 与 UA。
    req.headers = vec![
        ("Authorization".into(), format!("Bearer {}", cred.token)),
        ("Content-Type".into(), "application/json".into()),
        ("Accept".into(), "application/json, text/event-stream".into()),
        ("Accept-Language".into(), if intl { "en-US" } else { "zh-CN" }.into()),
        ("X-Requested-With".into(), "XMLHttpRequest".into()),
        ("X-CodeBuddy-Request".into(), "1".into()),
        (
            "User-Agent".into(),
            if intl { UA_INTL } else { UA_CN }.to_string(),
        ),
        ("Origin".into(), origin.to_string()),
        ("Referer".into(), format!("{origin}/")),
        ("X-User-Id".into(), uid.to_string()),
        ("X-Product".into(), "WorkBuddy".into()),
        ("X-Agent-Purpose".into(), "conversation".into()),
        ("X-IDE-Name".into(), "WorkBuddy".into()),
        ("X-IDE-Type".into(), "WorkBuddy".into()),
        ("X-IDE-Version".into(), CLIENT_VERSION.into()),
        ("X-Machine-ID".into(), stable_id("machine", uid)),
        ("X-Session-ID".into(), stable_id("session", uid)),
        ("X-Conversation-ID".into(), unique_hex("conversation")),
        ("X-Conversation-Request-ID".into(), unique_hex("request")),
        ("X-Conversation-Message-ID".into(), unique_hex("message")),
        ("X-Root-Request-ID".into(), unique_hex("root")),
        ("X-Trace-ID".into(), unique_hex("trace")),
    ];
    if intl {
        req.headers.push(("X-No-Enterprise-Id".into(), "1".into()));
        req.headers.push(("X-Domain".into(), "www.workbuddy.ai".into()));
    } else if let Some(domain) = cred.meta_str("domain").filter(|s| !s.is_empty()) {
        req.headers.push(("X-Domain".into(), domain.to_string()));
    }
    req.body = Some(
        json!({
            "model": model,
            // 首条必须是 system，否则 11-128「first message is not system prompt」。
            "messages": [
                {"role": "system", "content": "You are a helpful assistant."},
                {"role": "user", "content": "ping"},
            ],
            "stream": true,
            "max_tokens": 1,
        })
        .to_string(),
    );
    let resp = http.send(req).await?;
    if resp.status == 401 || resp.status == 403 {
        return Err(AppError::new(ErrorKind::AuthExpired, "HTTP 401/403（登录态可能过期）"));
    }
    if resp.status == 429 {
        // 服务端直接限流：额度已用完，这是比任何快照都权威的结论。
        // resetAt 是 unix 秒，换成毫秒后界面才能显示重置倒计时。
        let info = parse_429(&resp.body);
        crate::app::log::log(
            crate::app::log::Level::Debug,
            "model_quota",
            format!("额度探测 429：code={:?} msg={}", info.code, info.msg),
        );
        let (label, _) = model_label(model).unwrap_or((model, u8::MAX));
        return Ok(Some(ModelFreeQuota {
            model: model.to_string(),
            label: label.to_string(),
            percent: 100.0,
            resets_at: info.resets_at,
            read_at: Some(chrono::Local::now().timestamp_millis()),
            exhausted: true,
        }));
    }
    if resp.status >= 400 {
        let hint: String = resp.body.chars().take(200).collect();
        let lower = resp.body.to_ascii_lowercase();
        // 国际版 400 code 11128 是网关拦非官方客户端，不是登录过期，也不是平台故障。
        let blocked = parse_429(&resp.body).code == Some(11128)
            || lower.contains("request illegal")
            || lower.contains("channel verification");
        if blocked {
            return Err(AppError::new(
                ErrorKind::Provider,
                "平台拦截了非官方客户端的额度探测请求（渠道校验未通过）",
            )
            .with_detail(hint));
        }
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("HTTP {}（额度探测）：{hint}", resp.status),
        ));
    }
    Ok(quota_from_sse(&resp.body))
}

/// 扫描指定版本客户端的会话记录，按模型给出最近一次读数。
/// 给 uid 时只认该账号的会话，杜绝同版本账号串读数。
/// 每个模型只保留最新一条；顺序固定为 Hy4 flash → DeepSeek V4.1 Flash。
pub fn latest(roots: &Roots, intl: bool, uid: Option<&str>) -> Result<Vec<ModelFreeQuota>> {
    // key 是模型 id，保证免费档（hy4flash-free）与付费档（hy4-flash）不会互相覆盖
    let mut newest: BTreeMap<String, (i64, ModelFreeQuota)> = BTreeMap::new();
    for src in sources(roots, intl) {
        if !src.projects.is_dir() {
            continue;
        }
        let session_ids = match uid {
            Some(uid) if !uid.is_empty() => Some(session_ids_of(&src, uid)?),
            _ => None,
        };
        for path in jsonl_files(&src.projects) {
            if let Some(ids) = &session_ids {
                let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                if !ids.contains(name) {
                    continue;
                }
            }
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                Err(_) => continue,
            };
            for line in text.lines() {
                if !line.contains("\"quota\"") {
                    continue;
                }
                if let Some((at, mut quota)) = quota_of_line(line) {
                    let Some((label, _)) = model_label(&quota.model) else {
                        continue;
                    };
                    quota.label = label.to_string();
                    let replace = newest
                        .get(&quota.model)
                        .is_none_or(|(current, _)| at > *current);
                    if replace {
                        newest.insert(quota.model.clone(), (at, quota));
                    }
                }
            }
        }
    }
    let mut rows: Vec<ModelFreeQuota> = newest.into_values().map(|(_, q)| q).collect();
    // Hy4 免费档与付费档共用同一个额度窗口，界面不需要两行「Hy4 flash」：
    // 只留读数更新的一条（read_at 更大），模型 id 仍如实保留。
    let hy4_latest = rows
        .iter()
        .filter(|q| model_label(&q.model).is_some_and(|(_, order)| order == 0))
        .filter_map(|q| q.read_at.map(|at| (at, q.model.clone())))
        .max_by_key(|(at, _)| *at)
        .map(|(_, model)| model);
    if let Some(keep) = hy4_latest {
        rows.retain(|q| {
            model_label(&q.model).is_none_or(|(_, order)| order != 0) || q.model == keep
        });
    }
    // reset_at 保持服务端原值：过期即上一周期，前端据此不显示已失效的百分比。
    rows.sort_by_key(|q| {
        model_label(&q.model)
            .map(|(_, order)| order)
            .unwrap_or(u8::MAX)
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_quota_reads_newest_per_model_and_orders_hy4_first() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join(".workbuddy").join("projects").join("demo");
        fs::create_dir_all(&dir).unwrap();
        let old = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":90,"reset_at":"2000"}}}}"#;
        let new = r#"{"timestamp":2000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":46,"reset_at":"3000"}}}}"#;
        let ds = r#"{"timestamp":1500,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash","percent":30,"reset_at":"2500"}}}}"#;
        let noise = r#"{"timestamp":9000,"providerData":{"rawUsage":{"quota":{"model":"glm-5.3-flash","percent":10,"reset_at":"9000"}}}}"#;
        fs::write(dir.join("chat.jsonl"), format!("{old}\n{new}\n{ds}\n{noise}")).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        let rows = latest(&roots, false, None).unwrap();
        assert_eq!(rows.len(), 2, "无关模型不能混进来");
        assert_eq!(rows[0].label, "Hy4 flash");
        assert_eq!(rows[0].percent, 46.0, "同模型取最新一条");
        assert_eq!(rows[0].resets_at, Some(3_000_000), "重置时刻保持服务端原值");
        assert_eq!(rows[0].read_at, Some(2000));
        assert_eq!(rows[1].label, "DeepSeek V4.1 Flash");
        assert_eq!(rows[1].percent, 30.0);
    }

    #[test]
    fn free_and_paid_tier_of_hy4_show_only_the_newest() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join(".workbuddy").join("projects").join("demo");
        fs::create_dir_all(&dir).unwrap();
        let free = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":20,"reset_at":"2000"}}}}"#;
        let paid = r#"{"timestamp":2000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash","percent":40,"reset_at":"3000"}}}}"#;
        fs::write(dir.join("chat.jsonl"), format!("{free}\n{paid}")).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        let rows = latest(&roots, false, None).unwrap();
        assert_eq!(rows.len(), 1, "两档共用窗口，界面只出现一行 Hy4 flash");
        assert_eq!(rows[0].model, "hy4-flash", "取读数更新的那条");
        assert_eq!(rows[0].percent, 40.0);
    }

    #[test]
    fn intl_and_cn_are_isolated() {
        let base = tempfile::tempdir().unwrap();
        let cn = base.path().join(".workbuddy").join("projects").join("demo");
        let intl = base.path().join(".workbuddy-ai").join("projects").join("demo");
        fs::create_dir_all(&cn).unwrap();
        fs::create_dir_all(&intl).unwrap();
        let cn_rec = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":80,"reset_at":"2000"}}}}"#;
        let intl_rec = r#"{"timestamp":900,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash","percent":30,"reset_at":"1800"}}}}"#;
        fs::write(cn.join("a.jsonl"), cn_rec).unwrap();
        fs::write(intl.join("b.jsonl"), intl_rec).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        assert_eq!(latest(&roots, false, None).unwrap()[0].model, "hy4flash-free");
        assert_eq!(latest(&roots, true, None).unwrap()[0].model, "deepseek-v4.1-flash");
    }

    /// 国内版客户端把会话写在 ~/.codebuddy/projects，不在 ~/.workbuddy/projects。
    /// 这里必须能读到，否则国内版额度永远显示不出来。
    #[test]
    fn cn_reads_codebuddy_cli_snapshot() {
        let base = tempfile::tempdir().unwrap();
        let cli = base.path().join(".codebuddy").join("projects").join("demo");
        fs::create_dir_all(&cli).unwrap();
        let hy4 = r#"{"timestamp":3000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":12,"reset_at":"4000"}}}}"#;
        let ds = r#"{"timestamp":2500,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash","percent":30,"reset_at":"4000"}}}}"#;
        fs::write(cli.join("chat.jsonl"), format!("{hy4}\n{ds}")).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        let rows = latest(&roots, false, None).unwrap();
        assert_eq!(rows.len(), 2, "国内版从 codebuddy CLI 快照读到两个模型");
        assert_eq!(rows[0].model, "hy4flash-free");
        assert_eq!(rows[0].percent, 12.0);
        assert_eq!(rows[1].model, "deepseek-v4.1-flash");
    }

    /// 两个来源都有同一模型时取读数更新的一条，不能因为遍历顺序被旧值覆盖。
    #[test]
    fn cn_merges_both_sources_by_newest_read() {
        let base = tempfile::tempdir().unwrap();
        let cli = base.path().join(".codebuddy").join("projects").join("demo");
        let desk = base.path().join(".workbuddy").join("projects").join("demo");
        fs::create_dir_all(&cli).unwrap();
        fs::create_dir_all(&desk).unwrap();
        let old = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":90,"reset_at":"2000"}}}}"#;
        let new = r#"{"timestamp":5000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":20,"reset_at":"6000"}}}}"#;
        fs::write(cli.join("old.jsonl"), old).unwrap();
        fs::write(desk.join("new.jsonl"), new).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        let rows = latest(&roots, false, None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].percent, 20.0, "两个来源取最新读数");
    }

    /// -economy 是另一计费档，不进免费额度展示。
    #[test]
    fn economy_tier_is_not_mixed_into_free_quota() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join(".workbuddy-ai").join("projects").join("demo");
        fs::create_dir_all(&dir).unwrap();
        let normal = r#"{"timestamp":3000,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash","percent":30,"reset_at":"4000"}}}}"#;
        let economy = r#"{"timestamp":9000,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash-economy","percent":5,"reset_at":"9000"}}}}"#;
        fs::write(dir.join("chat.jsonl"), format!("{normal}\n{economy}")).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        let rows = latest(&roots, true, None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].model, "deepseek-v4.1-flash");
    }

    #[test]
    fn missing_projects_yields_empty() {
        let base = tempfile::tempdir().unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        assert!(latest(&roots, false, None).unwrap().is_empty());
    }

    /// 同版本不同账号的会话不能串读数：uid 过滤只认该账号的 session。
    #[test]
    fn uid_filter_isolates_accounts() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join(".workbuddy");
        let a = root.join("projects").join("a");
        let b = root.join("projects").join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let rec_a = r#"{"timestamp":2000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":10,"reset_at":"3000"}}}}"#;
        let rec_b = r#"{"timestamp":3000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":90,"reset_at":"4000"}}}}"#;
        fs::write(a.join("session-a.jsonl"), rec_a).unwrap();
        fs::write(b.join("session-b.jsonl"), rec_b).unwrap();
        let conn = Connection::open(root.join("workbuddy.db")).unwrap();
        conn.execute("CREATE TABLE sessions (id TEXT PRIMARY KEY, user_id TEXT NOT NULL)", [])
            .unwrap();
        conn.execute("INSERT INTO sessions VALUES ('session-a', 'uid-a')", []).unwrap();
        conn.execute("INSERT INTO sessions VALUES ('session-b', 'uid-b')", []).unwrap();
        drop(conn);
        let roots = Roots::at(base.path(), ".", ".");
        assert_eq!(latest(&roots, false, Some("uid-a")).unwrap()[0].percent, 10.0);
        assert_eq!(latest(&roots, false, Some("uid-b")).unwrap()[0].percent, 90.0);
    }

    #[test]
    fn quota_from_sse_skips_null_chunks_and_takes_last() {
        let sse = [
            "data: {\"choices\":[],\"usage\":null}",
            "data: {\"choices\":[],\"usage\":{\"quota\":null}}",
            "data: {\"choices\":[],\"usage\":{\"quota\":{\"model\":\"hy4flash-free\",\"percent\":12,\"reset_at\":\"1800000000\"}}}",
            "data: {\"choices\":[],\"usage\":{\"quota\":{\"model\":\"hy4flash-free\",\"percent\":46,\"reset_at\":\"1800000100\"}}}",
            "data: [DONE]",
        ]
        .join("\n");
        let quota = quota_from_sse(&sse).unwrap();
        assert_eq!(quota.percent, 46.0, "取最后一帧的实时读数");
        assert_eq!(quota.resets_at, Some(1_800_000_100_000));
        assert_eq!(quota.label, "Hy4 flash");
    }

    #[test]
    fn quota_from_sse_ignores_unknown_models() {
        let sse = "data: {\"usage\":{\"quota\":{\"model\":\"glm-5.3\",\"percent\":9,\"reset_at\":\"1800000000\"}}}";
        assert!(quota_from_sse(sse).is_none());
    }

    #[tokio::test]
    async fn probe_429_uses_server_reset_at() {
        use crate::app::net::MockHttp;

        let http = MockHttp::new();
        http.on(
            CHAT_CN,
            429,
            r#"{"code":6004,"resetAt":1800000000,"msg":"free quota exhausted"}"#,
        );
        let quota = probe(&Credential::default(), &http, false, "hy4flash-free")
            .await
            .unwrap()
            .unwrap();
        assert!(quota.exhausted, "429 是额度已耗尽的权威结论");
        assert_eq!(quota.percent, 100.0);
        assert_eq!(quota.resets_at, Some(1_800_000_000_000), "数字秒换成毫秒");
    }

    #[test]
    fn parse_429_extracts_code_msg_and_reset() {
        let info = parse_429(r#"{"code":6004,"resetAt":1800000000,"msg":"配额已用完"}"#);
        assert_eq!(info.code, Some(6004));
        assert_eq!(info.msg, "配额已用完");
        assert_eq!(info.resets_at, Some(1_800_000_000_000));
        // resetAt 也可能是字符串秒；非 JSON body 不能 panic。
        assert_eq!(
            parse_429(r#"{"code":"6004","reset_at":"1800000000"}"#).resets_at,
            Some(1_800_000_000_000)
        );
        assert_eq!(parse_429("not json").resets_at, None);
    }

    #[tokio::test]
    async fn probe_intl_channel_block_gets_precise_message() {
        use crate::app::net::MockHttp;

        let http = MockHttp::new();
        http.on(
            CHAT_INTL,
            400,
            r#"{"code":11128,"msg":"request illegal: This call failed channel verification"}"#,
        );
        let err = probe(&Credential::default(), &http, true, "hy4flash-free")
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(
            err.message.contains("平台拦截了非官方客户端的额度探测请求"),
            "不能误导成登录过期或平台故障：{}",
            err.message
        );
    }

    #[test]
    fn model_label_recognizes_server_ids() {
        assert_eq!(model_label("hy4flash-free"), Some(("Hy4 flash", 0)));
        assert_eq!(model_label("hy4-flash-free"), Some(("Hy4 flash", 0)), "历史快照仍认");
        assert_eq!(
            model_label("deepseek-v4.1-flash"),
            Some(("DeepSeek V4.1 Flash", 1))
        );
        assert_eq!(model_label("glm-5.3-flash"), None);
    }

    #[test]
    fn deepseek_quota_null_yields_none() {
        let sse = [
            "data: {\"usage\":null}",
            "data: {\"usage\":{\"quota\":null}}",
            "data: {\"usage\":{\"quota\":{\"model\":\"deepseek-v4.1-flash\",\"percent\":null,\"reset_at\":null}}}",
            "data: [DONE]",
        ]
        .join("\n");
        assert!(
            quota_from_sse(&sse).is_none(),
            "只有 quota 确实为 null 才算无数据（国内版 DeepSeek 如此），不能按模型名预设"
        );
    }

    #[test]
    fn quota_parsing_accepts_numeric_and_string_forms() {
        let line = r#"{"timestamp":"1800000000","providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":"46.5","reset_at":1800000100}}}}"#;
        let (read_at, quota) = quota_of_line(line).unwrap();
        assert_eq!(read_at, 1_800_000_000);
        assert_eq!(quota.percent, 46.5, "字符串百分比也能解析");
        assert_eq!(quota.resets_at, Some(1_800_000_100_000), "数字秒也能解析");
    }

    #[test]
    fn parse_reset_ms_supports_10_and_11_digits() {
        assert_eq!(
            parse_reset_ms(Some(&json!(1796469951))),
            Some(1_796_469_951_000),
            "10 位按 unix 秒"
        );
        assert_eq!(
            parse_reset_ms(Some(&json!("17964401550"))),
            Some(1_796_440_155_000),
            "11 位是秒×10，先除 10 再换毫秒"
        );
    }

    #[tokio::test]
    async fn probe_sends_official_client_shape_cn() {
        use crate::app::net::MockHttp;

        let http = MockHttp::new();
        http.on(
            CHAT_CN,
            200,
            "data: {\"usage\":{\"quota\":{\"model\":\"hy4flash-free\",\"percent\":7,\"reset_at\":\"17964401550\"}}}",
        );
        let mut cred = Credential::default();
        cred.put("uid", "uid-a");
        cred.put("domain", "cn.example");
        let quota = probe(&cred, &http, false, "hy4flash-free")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quota.percent, 7.0);
        assert_eq!(quota.resets_at, Some(1_796_440_155_000));

        let body: Value = serde_json::from_str(&http.last_body(CHAT_CN).unwrap()).unwrap();
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "You are a helpful assistant.");
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "ping");
        assert_eq!(body["stream"].as_bool(), Some(true));
        assert_eq!(body["max_tokens"].as_i64(), Some(1));

        assert_eq!(
            http.last_header(CHAT_CN, "X-CodeBuddy-Request").as_deref(),
            Some("1")
        );
        assert_eq!(http.last_header(CHAT_CN, "User-Agent").as_deref(), Some(UA_CN));
        assert_eq!(
            http.last_header(CHAT_CN, "Accept").as_deref(),
            Some("application/json, text/event-stream")
        );
        assert_eq!(http.last_header(CHAT_CN, "X-User-Id").as_deref(), Some("uid-a"));
        assert_eq!(http.last_header(CHAT_CN, "X-Domain").as_deref(), Some("cn.example"));
        assert_eq!(http.last_header(CHAT_CN, "X-Product").as_deref(), Some("WorkBuddy"));
        assert_eq!(
            http.last_header(CHAT_CN, "X-Machine-ID").unwrap().len(),
            36,
            "设备指纹取 sha256 前 18 字节"
        );
        let conversation = http.last_header(CHAT_CN, "X-Conversation-ID").unwrap();
        assert_eq!(conversation.len(), 32);
        assert_ne!(
            conversation,
            http.last_header(CHAT_CN, "X-Trace-ID").unwrap(),
            "会话族 ID 不能复用成同一个值"
        );
    }

    #[tokio::test]
    async fn probe_sends_official_client_shape_intl_and_reads_deepseek() {
        use crate::app::net::MockHttp;

        let http = MockHttp::new();
        http.on(
            CHAT_INTL,
            200,
            "data: {\"usage\":{\"quota\":{\"model\":\"deepseek-v4.1-flash\",\"percent\":0,\"reset_at\":\"1796469951\"}}}",
        );
        let quota = probe(&Credential::default(), &http, true, "deepseek-v4.1-flash")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quota.label, "DeepSeek V4.1 Flash");
        assert_eq!(quota.percent, 0.0);
        assert_eq!(quota.resets_at, Some(1_796_469_951_000));
        assert_eq!(http.last_header(CHAT_INTL, "User-Agent").as_deref(), Some(UA_INTL));
        assert_eq!(
            http.last_header(CHAT_INTL, "X-No-Enterprise-Id").as_deref(),
            Some("1")
        );
        assert_eq!(
            http.last_header(CHAT_INTL, "X-Domain").as_deref(),
            Some("www.workbuddy.ai")
        );
        assert_eq!(
            http.last_header(CHAT_INTL, "Accept-Language").as_deref(),
            Some("en-US")
        );
        assert_eq!(http.last_header(CHAT_INTL, "Origin").as_deref(), Some(ORIGIN_INTL));
    }

}
