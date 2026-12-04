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
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// 对话端点：额度只能随这一发的 usage 下发，没有独立查询接口。
const CHAT_CN: &str = "https://copilot.tencent.com/v2/chat/completions";
const CHAT_INTL: &str = "https://www.workbuddy.ai/v2/chat/completions";
const CHAT_UA: &str = "WorkBuddy/5.8.3";

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelFreeQuota {
    /// 模型 id；服务端口径（hy4-flash-free / hy4-flash / deepseek-v4.1-flash …）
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
    let percent = quota
        .get("percent")
        .and_then(|v| v.as_f64())
        .or_else(|| quota.get("percent").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()))?;
    let resets_at = quota
        .get("reset_at")
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<i64>().ok())
        .or_else(|| quota.get("reset_at").and_then(|v| v.as_i64()))
        .map(|sec| sec * 1000);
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
/// 其余模型的 quota 不进界面，免得把无关读数当成用户的免费额度。
/// 返回显示名与排序权重（Hy4 在前）。
fn model_label(model: &str) -> Option<(&'static str, u8)> {
    let m = model.to_ascii_lowercase();
    if m.contains("hy4") && m.contains("flash") {
        Some(("Hy4 flash", 0))
    } else if m.contains("deepseek") && m.contains("v4.1") && m.contains("flash") {
        Some(("DeepSeek V4.1 Flash", 1))
    } else {
        None
    }
}

/// 取某个 uid 在该版本客户端里拥有的 session id。jsonl 的文件名就是 session id，
/// 据此把读数分到账号——不这么做的话，同一客户端目录下所有账号会共用一条读数。
fn session_ids_of(roots: &Roots, intl: bool, uid: &str) -> Result<HashSet<String>> {
    let db = roots.workbuddy(intl).join("workbuddy.db");
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("打开会话库失败：{e}")))?;
    let mut stmt = conn
        .prepare("SELECT id FROM sessions WHERE user_id = ?1")
        .map_err(|e| AppError::new(ErrorKind::Io, format!("查询会话库失败：{e}")))?;
    let rows = stmt
        .query_map([uid], |row| row.get::<_, String>(0))
        .map_err(|e| AppError::new(ErrorKind::Io, format!("查询会话库失败：{e}")))?;
    let mut ids = HashSet::new();
    for row in rows {
        if let Ok(id) = row {
            ids.insert(id);
        }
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
        let Some(percent) = quota.get("percent").and_then(|v| v.as_f64()) else {
            continue;
        };
        let resets_at = quota
            .get("reset_at")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<i64>().ok())
            .or_else(|| quota.get("reset_at").and_then(|v| v.as_i64()))
            .map(|sec| sec * 1000);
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
    let mut req = HttpRequest::post(url);
    req.headers = vec![
        ("Authorization".into(), format!("Bearer {}", cred.token)),
        ("X-User-Id".into(), cred.meta_str("uid").unwrap_or("").to_string()),
        ("Content-Type".into(), "application/json".into()),
        // 用抓包验证过的客户端 UA：凭据里存的 UA 是插件侧的，对话网关按客户端版本校验。
        ("User-Agent".into(), CHAT_UA.to_string()),
        ("Accept-Language".into(), "zh-CN".into()),
    ];
    if let Some(domain) = cred.meta_str("domain") {
        req.headers.push(("X-Domain".into(), domain.to_string()));
    }
    req.body = Some(
        json!({
            "model": model,
            "messages": [{"role": "user", "content": "hi"}],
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
        let (label, _) = model_label(model).unwrap_or((model, u8::MAX));
        return Ok(Some(ModelFreeQuota {
            model: model.to_string(),
            label: label.to_string(),
            percent: 100.0,
            resets_at: None,
            read_at: Some(chrono::Local::now().timestamp_millis()),
            exhausted: true,
        }));
    }
    if resp.status >= 400 {
        let hint: String = resp.body.chars().take(200).collect();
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
    let root = roots.workbuddy(intl);
    let projects = root.join("projects");
    let session_ids = match uid {
        Some(uid) if !uid.is_empty() => Some(session_ids_of(roots, intl, uid)?),
        _ => None,
    };
    // key 是模型 id，保证免费档（hy4-flash-free）与付费档（hy4-flash）不会互相覆盖
    let mut newest: BTreeMap<String, (i64, ModelFreeQuota)> = BTreeMap::new();
    for path in jsonl_files(&projects) {
        if let Some(ids) = &session_ids {
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !ids.contains(name) {
                continue;
            }
        }
        let text = fs::read_to_string(&path).map_err(|e| {
            AppError::new(ErrorKind::Io, format!("读取会话记录失败：{e}"))
        })?;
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
        let old = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash-free","percent":90,"reset_at":"2000"}}}}"#;
        let new = r#"{"timestamp":2000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash-free","percent":46,"reset_at":"3000"}}}}"#;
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
        let free = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash-free","percent":20,"reset_at":"2000"}}}}"#;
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
        let cn_rec = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash-free","percent":80,"reset_at":"2000"}}}}"#;
        let intl_rec = r#"{"timestamp":900,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash","percent":30,"reset_at":"1800"}}}}"#;
        fs::write(cn.join("a.jsonl"), cn_rec).unwrap();
        fs::write(intl.join("b.jsonl"), intl_rec).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        assert_eq!(latest(&roots, false, None).unwrap()[0].model, "hy4-flash-free");
        assert_eq!(latest(&roots, true, None).unwrap()[0].model, "deepseek-v4.1-flash");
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
        let rec_a = r#"{"timestamp":2000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash-free","percent":10,"reset_at":"3000"}}}}"#;
        let rec_b = r#"{"timestamp":3000,"providerData":{"rawUsage":{"quota":{"model":"hy4-flash-free","percent":90,"reset_at":"4000"}}}}"#;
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
            "data: {\"choices\":[],\"usage\":{\"quota\":{\"model\":\"hy4-flash-free\",\"percent\":12,\"reset_at\":\"1800000000\"}}}",
            "data: {\"choices\":[],\"usage\":{\"quota\":{\"model\":\"hy4-flash-free\",\"percent\":46,\"reset_at\":\"1800000100\"}}}",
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

}
