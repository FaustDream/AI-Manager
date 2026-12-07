//! 本地用量统计：从客户端会话 jsonl 的 `providerData.rawUsage` 汇总 token 与积分。
//!
//! 服务端没有用量查询端点，客户端把每次对话请求的消耗写进
//! `~/.workbuddy{,-ai}/projects/**/*.jsonl` 与 `~/.codebuddy/projects/**/*.jsonl`。
//! 这里只读那份落盘记录，按账号 uid 聚合——绝不发对话请求，发一次本身就是一次消耗。
//!
//! 两条口径必须钉死，否则数字对不上：
//!   * `prompt_tokens` 已经包含缓存命中，`total = input + output + cache_write`，
//!     不能再把 `cache_read` 加进总量；`cache_read` 只单列出来算命中率。
//!   * 同一次请求会在多条记录里重复出现 `rawUsage`，按
//!     `(timestamp, prompt_tokens, completion_tokens, cache_read, cache_write, model)`
//!     指纹去重；按文件 mtime 从旧到新扫，先到先得。
//!   * `subagents/` 子目录的日志会重放父会话上下文，整目录跳过，否则重复计数。

use crate::app::clients::Roots;
use crate::app::error::Result;
use chrono::{Duration, Local, TimeZone};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

/// 一段用量的合计。`total` 是**服务端口径**：输入 + 输出 + 缓存写入；
/// `input` 已含缓存命中，`cache_read` 单独留出来算命中率，不再叠加。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsageTotals {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub input: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub output: i64,
    /// 缓存命中 token；仅用于算命中率，不计入 `total`。
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cache_read: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cache_write: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: i64,
    pub credit: f64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub requests: i64,
}

/// 按模型的用量拆分。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct UsageModelRow {
    pub model: String,
    pub totals: UsageTotals,
}

/// 按天（本地时区 YYYY-MM-DD）的用量拆分，只保留最近 30 天。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct UsageDayRow {
    pub day: String,
    pub totals: UsageTotals,
}

/// 一个账号的本地用量读数。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct AccountUsage {
    /// 这个平台是否接了本地用量统计；false 时其余字段都是空。
    pub available: bool,
    /// 不可用时的原因，直接给界面展示。
    pub note: String,
    pub totals: UsageTotals,
    pub models: Vec<UsageModelRow>,
    pub days: Vec<UsageDayRow>,
    /// 本次读数时刻，毫秒。
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub read_at: i64,
}

impl AccountUsage {
    /// 平台未接入时的空读数：界面据此显示「该平台暂未接入」而不是一堆 0。
    pub fn unavailable(note: impl Into<String>) -> Self {
        Self {
            available: false,
            note: note.into(),
            totals: UsageTotals::default(),
            models: Vec::new(),
            days: Vec::new(),
            read_at: now_ms(),
        }
    }
}

/// 命令层的平台判断：只有 WorkBuddy 两版有本地用量记录。
/// 返回 `Some` 表示不该往下读盘，直接把这份「不可用」结果交给界面。
pub fn unsupported_result(iid: &str) -> Option<AccountUsage> {
    if crate::app::providers::platform_of(iid) == Some("workbuddy") {
        None
    } else {
        Some(AccountUsage::unavailable("该平台暂未接入本地用量统计"))
    }
}

/// iid 是否国际版（`workbuddy:xxx@intl`）。
pub fn intl_of(iid: &str) -> bool {
    crate::app::accounts::is_intl_account(iid)
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

// ---------------------------------------------------------------- 数据来源

/// 一份快照来源：会话 jsonl 目录 + 记录 session→uid 的库。
/// 国内版 CodeBuddy CLI 写在 `~/.codebuddy/projects`（`codebuddy.db.conversations`），
/// WorkBuddy 桌面版写在 `~/.workbuddy/projects`（`workbuddy.db.sessions`）；
/// 国际版只有 `~/.workbuddy-ai`。与 model_quota 的归集口径一致。
struct UsageSource {
    projects: PathBuf,
    db: PathBuf,
    table: &'static str,
}

fn sources(roots: &Roots, intl: bool) -> Vec<UsageSource> {
    if intl {
        let root = roots.workbuddy(true);
        vec![UsageSource {
            projects: root.join("projects"),
            db: root.join("workbuddy.db"),
            table: "sessions",
        }]
    } else {
        let cli = roots.codebuddy_home();
        let desk = roots.workbuddy(false);
        vec![
            UsageSource {
                projects: cli.join("projects"),
                db: cli.join("codebuddy.db"),
                table: "conversations",
            },
            UsageSource {
                projects: desk.join("projects"),
                db: desk.join("workbuddy.db"),
                table: "sessions",
            },
        ]
    }
}

/// 某个 uid 在一份来源里拥有的 session id。jsonl 文件名就是 session id，
/// 据此把用量分到账号——不这么做同一客户端目录下所有账号会共用一份统计。
fn session_ids_of(src: &UsageSource, uid: &str) -> HashSet<String> {
    let mut ids = HashSet::new();
    if !src.db.is_file() {
        return ids;
    }
    let Ok(conn) = Connection::open_with_flags(&src.db, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return ids;
    };
    // 表名是本模块固定常量，不是外部输入
    let sql = format!("SELECT id FROM {} WHERE user_id = ?1", src.table);
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return ids;
    };
    if let Ok(rows) = stmt.query_map([uid], |row| row.get::<_, String>(0)) {
        for row in rows.flatten() {
            ids.insert(row);
        }
    }
    ids
}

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
    files
}

/// `subagents/` 下的日志会重放父会话上下文，计入就是重复计数，整目录跳过。
fn is_under_subagents(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case("subagents"))
}

/// 参与统计的文件及其元信息。mtime 用于「先到先得」的去重顺序，
/// (path, mtime, size) 整体用于缓存签名。
struct FileMeta {
    path: PathBuf,
    mtime: i64,
    size: u64,
}

/// 收集本账号参与统计的文件，按 mtime 从旧到新排序（去重先到先得）。
fn collect_files(roots: &Roots, intl: bool, uid: &str) -> Vec<FileMeta> {
    let mut files = Vec::new();
    for src in sources(roots, intl) {
        if !src.projects.is_dir() {
            continue;
        }
        let ids = session_ids_of(&src, uid);
        if ids.is_empty() {
            continue;
        }
        for path in jsonl_files(&src.projects) {
            if is_under_subagents(&path) {
                continue;
            }
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if !ids.contains(stem) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            files.push(FileMeta {
                path,
                mtime,
                size: meta.len(),
            });
        }
    }
    files.sort_by(|a, b| a.mtime.cmp(&b.mtime).then_with(|| a.path.cmp(&b.path)));
    files
}

/// 缓存签名：所有参与文件按路径排序后的 (path, mtime, size) 拼起来。
/// 顺序无关，只要任何一个文件变了签名就变。
fn signature_of(files: &[FileMeta]) -> String {
    let mut sorted: Vec<&FileMeta> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut sig = String::new();
    for f in sorted {
        sig.push_str(&f.path.to_string_lossy());
        sig.push('|');
        sig.push_str(&f.mtime.to_string());
        sig.push('|');
        sig.push_str(&f.size.to_string());
        sig.push('\n');
    }
    sig
}

// ---------------------------------------------------------------- 聚合

/// 一条请求的原始用量。
struct RawUsage {
    timestamp: i64,
    model: String,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    credit: f64,
}

fn as_i64(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    v.as_i64()
        .or_else(|| v.as_f64().map(|f| f as i64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn as_f64(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// 从一条 jsonl 记录里取用量。`rawUsage` 存在但没有 `prompt_tokens` 时不是用量记录
/// （例如只带 quota 的帧），跳过。
fn usage_of_line(line: &str) -> Option<RawUsage> {
    if !line.contains("rawUsage") {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    let provider = value.get("providerData")?;
    let raw = provider.get("rawUsage")?;
    if !raw.is_object() {
        return None;
    }
    let input = as_i64(raw.get("prompt_tokens"))?;
    let timestamp = as_i64(value.get("timestamp"))?;
    let model = provider
        .get("requestModelName")
        .and_then(Value::as_str)
        .or_else(|| provider.get("model").and_then(Value::as_str))
        .unwrap_or("unknown")
        .to_string();
    Some(RawUsage {
        timestamp,
        model,
        input,
        output: as_i64(raw.get("completion_tokens")).unwrap_or(0),
        cache_read: as_i64(raw.get("prompt_cache_hit_tokens")).unwrap_or(0),
        cache_write: as_i64(raw.get("prompt_cache_write_tokens")).unwrap_or(0),
        credit: as_f64(raw.get("credit")).unwrap_or(0.0),
    })
}

fn accumulate(totals: &mut UsageTotals, r: &RawUsage) {
    totals.input += r.input;
    totals.output += r.output;
    totals.cache_read += r.cache_read;
    totals.cache_write += r.cache_write;
    // 服务端口径：缓存命中已在 input 里，不能再加 cache_read
    totals.total += r.input + r.output + r.cache_write;
    totals.credit += r.credit;
    totals.requests += 1;
}

fn local_day(ts_ms: i64) -> Option<String> {
    Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .map(|dt| dt.format("%Y-%m-%d").to_string())
}

/// 聚合结果（不含 read_at，便于缓存复用；read_at 每次返回时现算）。
#[derive(Clone)]
struct Aggregated {
    totals: UsageTotals,
    models: Vec<UsageModelRow>,
    days: Vec<UsageDayRow>,
}

fn scan(files: &[FileMeta]) -> Aggregated {
    // 指纹：同一次请求在多条记录里重复出现，先到先得
    let mut seen: HashSet<(i64, i64, i64, i64, i64, String)> = HashSet::new();
    let mut totals = UsageTotals::default();
    let mut models: BTreeMap<String, UsageTotals> = BTreeMap::new();
    let mut days: BTreeMap<String, UsageTotals> = BTreeMap::new();
    // 只出最近 30 天（含今天）
    let today = Local::now().format("%Y-%m-%d").to_string();
    let cutoff = (Local::now() - Duration::days(29))
        .format("%Y-%m-%d")
        .to_string();

    for file in files {
        let Ok(text) = fs::read_to_string(&file.path) else {
            continue;
        };
        for line in text.lines() {
            let Some(rec) = usage_of_line(line) else {
                continue;
            };
            let fingerprint = (
                rec.timestamp,
                rec.input,
                rec.output,
                rec.cache_read,
                rec.cache_write,
                rec.model.clone(),
            );
            if !seen.insert(fingerprint) {
                continue;
            }
            accumulate(&mut totals, &rec);
            accumulate(models.entry(rec.model.clone()).or_default(), &rec);
            if let Some(day) = local_day(rec.timestamp) {
                if day >= cutoff && day <= today {
                    accumulate(days.entry(day).or_default(), &rec);
                }
            }
        }
    }

    let mut model_rows: Vec<UsageModelRow> = models
        .into_iter()
        .map(|(model, totals)| UsageModelRow { model, totals })
        .collect();
    // 总量大的在前，同量按模型名稳定排序
    model_rows.sort_by(|a, b| {
        b.totals
            .total
            .cmp(&a.totals.total)
            .then_with(|| a.model.cmp(&b.model))
    });

    let day_rows: Vec<UsageDayRow> = days
        .into_iter()
        .map(|(day, totals)| UsageDayRow { day, totals })
        .collect();

    Aggregated {
        totals,
        models: model_rows,
        days: day_rows,
    }
}

// ---------------------------------------------------------------- 缓存

/// 内存缓存：key 是 `intl|uid`，value 是 (文件签名, 聚合结果)。
/// 签名不变直接返回，避免每次打开详情都把 ~140MB 的 jsonl 重扫一遍。
static CACHE: OnceLock<Mutex<HashMap<String, (String, Aggregated)>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<String, (String, Aggregated)>> {
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn build(agg: &Aggregated) -> AccountUsage {
    AccountUsage {
        available: true,
        note: String::new(),
        totals: agg.totals.clone(),
        models: agg.models.clone(),
        days: agg.days.clone(),
        read_at: now_ms(),
    }
}

/// 读一个账号的本地用量。uid 用来把会话归到账号；intl 决定读哪份客户端目录。
pub fn for_uid(roots: &Roots, intl: bool, uid: &str) -> Result<AccountUsage> {
    let files = collect_files(roots, intl, uid);
    let signature = signature_of(&files);
    let key = format!("{}|{}", intl as u8, uid);

    {
        let cache = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_sig, agg)) = cache.get(&key) {
            if *cached_sig == signature {
                return Ok(build(agg));
            }
        }
    }

    let agg = scan(&files);
    cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, (signature, agg.clone()));
    Ok(build(&agg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// 在临时目录里搭一份 WorkBuddy 国内版快照：projects 目录 + workbuddy.db.sessions。
    fn fixture(uid: &str, sessions: &[&str]) -> (tempfile::TempDir, Roots) {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join(".workbuddy");
        fs::create_dir_all(root.join("projects")).unwrap();
        let conn = Connection::open(root.join("workbuddy.db")).unwrap();
        conn.execute(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, user_id TEXT NOT NULL)",
            [],
        )
        .unwrap();
        for id in sessions {
            conn.execute("INSERT INTO sessions VALUES (?1, ?2)", [id, uid])
                .unwrap();
        }
        drop(conn);
        let roots = Roots::at(base.path(), ".", ".");
        (base, roots)
    }

    fn write(base: &tempfile::TempDir, rel: &str, lines: &[&str]) {
        let path = base.path().join(".workbuddy").join("projects").join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.join("\n")).unwrap();
    }

    fn record(ts: i64, model: &str, input: i64, output: i64, read: i64, write: i64, credit: f64) -> String {
        format!(
            r#"{{"timestamp":{ts},"providerData":{{"requestModelName":"{model}","rawUsage":{{"prompt_tokens":{input},"completion_tokens":{output},"prompt_cache_hit_tokens":{read},"prompt_cache_write_tokens":{write},"credit":{credit}}}}}}}"#
        )
    }

    /// ① 同一次请求的重复行只算一次；跨文件重复也只算一次。
    #[test]
    fn duplicate_requests_are_counted_once() {
        let (base, roots) = fixture("uid-dedup", &["s1", "s2"]);
        let line = record(1_800_000_000_000, "Hy4 flash", 100, 20, 40, 10, 1.5);
        write(&base, "demo/s1.jsonl", &[&line, &line, &line]);
        write(&base, "demo/s2.jsonl", &[&line]);

        let usage = for_uid(&roots, false, "uid-dedup").unwrap();
        assert_eq!(usage.totals.requests, 1, "同一请求重复行只算一次");
        assert_eq!(usage.totals.input, 100);
        assert_eq!(usage.totals.credit, 1.5);
    }

    /// ② subagents 目录的日志会重放父会话上下文，必须整目录跳过。
    #[test]
    fn subagents_are_skipped() {
        let (base, roots) = fixture("uid-sub", &["s1"]);
        write(
            &base,
            "demo/s1.jsonl",
            &[&record(1_800_000_000_000, "Hy4 flash", 100, 10, 0, 0, 0.0)],
        );
        // 子代理目录里的同一条记录不能重复计入
        write(
            &base,
            "demo/subagents/s1.jsonl",
            &[&record(1_800_000_000_000, "Hy4 flash", 100, 10, 0, 0, 0.0)],
        );
        // 另一条子代理独有记录也不能进统计
        write(
            &base,
            "demo/subagents/child.jsonl",
            &[&record(1_800_000_000_500, "Hy4 flash", 999, 99, 0, 0, 9.0)],
        );

        let usage = for_uid(&roots, false, "uid-sub").unwrap();
        assert_eq!(usage.totals.requests, 1, "subagents 一律跳过");
        assert_eq!(usage.totals.input, 100);
    }

    /// ③ total = input + output + cache_write，且 cache_read 不叠加。
    #[test]
    fn total_excludes_cache_read() {
        let (base, roots) = fixture("uid-total", &["s1"]);
        write(
            &base,
            "demo/s1.jsonl",
            &[&record(1_800_000_000_000, "Hy4 flash", 100, 20, 40, 10, 0.0)],
        );

        let usage = for_uid(&roots, false, "uid-total").unwrap();
        assert_eq!(usage.totals.input, 100);
        assert_eq!(usage.totals.output, 20);
        assert_eq!(usage.totals.cache_read, 40, "命中单列");
        assert_eq!(usage.totals.cache_write, 10);
        assert_eq!(usage.totals.total, 130, "100 + 20 + 10，不含 cache_read");
        assert_eq!(usage.totals.requests, 1);
    }

    /// ④ 缓存命中率字段：按模型拆分时 cache_read 同样单列且不进 total。
    #[test]
    fn cache_read_is_exposed_per_model() {
        let (base, roots) = fixture("uid-cache", &["s1"]);
        write(
            &base,
            "demo/s1.jsonl",
            &[
                &record(1_800_000_000_000, "Hy4 flash", 100, 20, 40, 0, 0.0),
                &record(1_800_000_001_000, "Deepseek-V4.1-Flash", 50, 5, 30, 0, 0.0),
            ],
        );

        let usage = for_uid(&roots, false, "uid-cache").unwrap();
        assert_eq!(usage.models.len(), 2);
        let hy4 = usage.models.iter().find(|m| m.model == "Hy4 flash").unwrap();
        assert_eq!(hy4.totals.cache_read, 40);
        assert_eq!(hy4.totals.total, 120, "命中率分母不含 cache_read");
        let total_read: i64 = usage.models.iter().map(|m| m.totals.cache_read).sum();
        assert_eq!(total_read, usage.totals.cache_read);
    }

    /// ⑤ 非 WorkBuddy 平台直接给「不可用」，不读盘也不冒充有数据。
    #[test]
    fn non_workbuddy_is_unavailable() {
        assert!(!intl_of("workbuddy:abc"), "国内版不带 @intl");
        assert!(intl_of("workbuddy:abc@intl"), "国际版带 @intl");

        let usage = unsupported_result("zcode:abc").expect("非 WorkBuddy 应给出不可用结果");
        assert!(!usage.available);
        assert!(usage.note.contains("暂未接入"));
        assert_eq!(usage.totals.total, 0);
        assert!(usage.models.is_empty());
        assert!(usage.days.is_empty());

        assert!(unsupported_result("workbuddy:abc").is_none(), "WorkBuddy 继续往下读");
    }

    /// 按天拆分用本地日期，且最近 30 天窗口外的旧记录不计入 days（但计入总量）。
    #[test]
    fn days_are_split_by_local_date() {
        let (base, roots) = fixture("uid-day", &["s1"]);
        let now = Local::now().timestamp_millis();
        let old = (Local::now() - Duration::days(90)).timestamp_millis();
        write(
            &base,
            "demo/s1.jsonl",
            &[
                &record(now, "Hy4 flash", 10, 1, 0, 0, 0.0),
                &record(old, "Hy4 flash", 7, 1, 0, 0, 0.0),
            ],
        );

        let usage = for_uid(&roots, false, "uid-day").unwrap();
        assert_eq!(usage.totals.requests, 2, "总量含全部历史");
        assert_eq!(usage.days.len(), 1, "只有最近 30 天进按天拆分");
        let today = Local::now().format("%Y-%m-%d").to_string();
        assert_eq!(usage.days[0].day, today);
        assert_eq!(usage.days[0].totals.input, 10);
    }

    /// 签名不变命中缓存；任一文件 mtime/size 变了才重扫。
    #[test]
    fn cache_reuses_result_until_files_change() {
        let (base, roots) = fixture("uid-cache-hit", &["s1"]);
        write(
            &base,
            "demo/s1.jsonl",
            &[&record(1_800_000_000_000, "Hy4 flash", 100, 20, 0, 0, 0.0)],
        );
        let first = for_uid(&roots, false, "uid-cache-hit").unwrap();
        assert_eq!(first.totals.requests, 1);

        // 再写一条：文件 size 变化 → 签名变化 → 重扫
        write(
            &base,
            "demo/s1.jsonl",
            &[
                &record(1_800_000_000_000, "Hy4 flash", 100, 20, 0, 0, 0.0),
                &record(1_800_000_002_000, "Hy4 flash", 5, 1, 0, 0, 0.0),
            ],
        );
        let second = for_uid(&roots, false, "uid-cache-hit").unwrap();
        assert_eq!(second.totals.requests, 2, "文件变了要重扫");
    }

    /// 只统计属于该 uid 的 session，别的账号的会话不串进来。
    #[test]
    fn other_accounts_sessions_are_ignored() {
        let (base, roots) = fixture("uid-me", &["mine"]);
        // 另一个账号的 session 也在同一个库里
        let conn = Connection::open(base.path().join(".workbuddy").join("workbuddy.db")).unwrap();
        conn.execute("INSERT INTO sessions VALUES ('theirs', 'uid-other')", [])
            .unwrap();
        drop(conn);
        write(
            &base,
            "demo/mine.jsonl",
            &[&record(1_800_000_000_000, "Hy4 flash", 10, 1, 0, 0, 0.0)],
        );
        write(
            &base,
            "demo/theirs.jsonl",
            &[&record(1_800_000_000_000, "Hy4 flash", 999, 99, 0, 0, 0.0)],
        );

        let usage = for_uid(&roots, false, "uid-me").unwrap();
        assert_eq!(usage.totals.input, 10, "别的账号的会话不算进来");
    }
}
