//! 会话中心的数据层：索引构建（增量）+ 游标分页 + 筛选。
//!
//! 两条铁律（`docs/phase-4-sessions.md` §2）：
//!   1. **列表只读 `app.db`**，永远不碰客户端库——客户端正在写的时候列表也不能转圈；
//!   2. 派生字段（消息数 / 体积 / 状态）由扫描补齐，扫到哪补到哪。
//!
//! 增量靠源指纹：`sources()` 只 stat 元数据，指纹没变就整源复用索引。

pub mod backend;
pub mod delete;
pub mod export;
pub mod fts;
pub mod locate;
pub mod marks;
pub mod preview;
pub mod restore;
pub mod sources;
pub mod store;

pub use export::ExportReport;
pub use preview::Preview;
pub use store::{Facets, Filter, RawRow, SqliteSessions};

use crate::app::accounts::{is_intl_account, uid_of};
use crate::app::clients::Roots;
use crate::app::db::Db;
use crate::app::error::Result;
use crate::app::progress;
use crate::app::runtime::blocking;
use crate::app::sessions::sources::MsgCache;
use crate::contracts::{RestoreReport, SessionStore};
use crate::types::{Page, SessionRow};
use serde::Serialize;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct SessionScanReport {
    /// 真去扫了的来源数
    pub scanned: usize,
    /// 因指纹没变被跳过的来源数
    pub skipped: usize,
    /// 写进索引的行数
    pub rows: usize,
    /// 客户端没装/没登录过的来源
    pub missing: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ms: u64,
    pub errors: Vec<String>,
}

impl SessionScanReport {
    pub fn summary(&self) -> String {
        let mut text = format!(
            "扫描 {} 个来源，跳过 {} 个，写入 {} 条，用时 {:.1}s",
            self.scanned,
            self.skipped,
            self.rows,
            self.ms as f64 / 1000.0
        );
        // 「未安装」不进文案：客户端没装是既知事实，写进告警行只会让每一轮都看着像出事。
        // 这里报的是**条目数**，不是来源数——同一个来源读失败会贡献多条。
        if !self.errors.is_empty() {
            text.push_str(&format!("，读取失败 {} 条", self.errors.len()));
        }
        text
    }

    /// 失败明细：summary 只给条数，明细必须能查到「是哪几处、什么原因」。
    ///
    /// 日志行有长度上限（超长会截断成「共 N 字」），所以最多列前三条，其余给计数。
    pub fn error_detail(&self) -> String {
        if self.errors.is_empty() {
            return String::new();
        }
        const KEEP: usize = 3;
        let head: Vec<&str> = self.errors.iter().take(KEEP).map(String::as_str).collect();
        let rest = self.errors.len().saturating_sub(KEEP);
        format!(
            " | 失败明细: {}{}",
            head.join("；"),
            if rest > 0 {
                format!("（另 {rest} 条）")
            } else {
                String::new()
            }
        )
    }
}

/// 这条来源属不属于 WorkBuddy 系：本体国内 / 国际版 + CodeBuddy IDE / IDEA 插件。
///
/// 只有这一系的读取失败算告警。其余平台（Trae / Qoder / 豆包 / ZCode）在本工具里
/// 是按各自平台支持的能干多少干多少，目录没装或正被客户端写入都是常态，
/// 不该每 5 分钟把整轮扫描标成失败。
fn is_wb_family(key: &str) -> bool {
    sources::wb::LABELS.iter().any(|(k, _)| *k == key)
        || sources::codebuddy::PLATFORMS.iter().any(|(k, _)| *k == key)
}

#[derive(Clone)]
pub struct Service {
    db: Arc<Db>,
    roots: Roots,
}

impl Service {
    pub fn new(db: Arc<Db>, roots: Roots) -> Self {
        Self { db, roots }
    }

    pub fn roots(&self) -> &Roots {
        &self.roots
    }

    /// 增量扫描：指纹没变的来源整源跳过，变了的重扫并整源替换。
    pub async fn scan(&self) -> Result<SessionScanReport> {
        let db = self.db.clone();
        let roots = self.roots.clone();
        blocking(move || {
            let started = Instant::now();
            let mut report = SessionScanReport::default();
            let store = SqliteSessions::new(&db);
            let infos = sources::sources(&roots);
            let mut seen = BTreeSet::new();
            // 消息计数缓存放 kv：一次读入、一次写回，不为每个文件建行
            let mut cache: MsgCache = db
                .kv_get("sess_msg_cache")
                .ok()
                .flatten()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            // 非 WorkBuddy 系来源的读取失败：轮末合并成一条 debug，既不进告警也不逐条刷屏
            let mut other_notes: Vec<String> = Vec::new();

            for info in &infos {
                if !info.present {
                    report.missing += 1;
                    continue;
                }
                seen.insert(info.key.clone());
                let kv_key = format!("sess_fp:{}", info.key);
                if db.kv_get(&kv_key).ok().flatten().as_deref() == Some(info.fp.as_str()) {
                    report.skipped += 1;
                    continue;
                }
                // 错误先收在本地：只有 WorkBuddy 系（本体 + CodeBuddy 两端）的读取失败
                // 才升级成告警，其余平台只在轮末记一行 debug 明细。
                let mut local_errors: Vec<String> = Vec::new();
                let rows = match sources::scan_one(&roots, &info.key, &mut cache, &mut local_errors)
                {
                    Ok(rows) => rows,
                    Err(e) => {
                        local_errors.push(format!("{}：{}", info.label, e.message));
                        Vec::new()
                    }
                };
                let read_failed = !local_errors.is_empty();
                if is_wb_family(&info.key) {
                    report.errors.append(&mut local_errors);
                } else {
                    // Trae / Qoder / 豆包这些平台：目录没装、库正被客户端写入都是常态，
                    // 算进「来源报错」会让每一轮扫描都红一次。明细仍留痕（debug，不打扰）。
                    other_notes.append(&mut local_errors);
                }
                // 读取失败且没有解析出任何行：保留上次索引，也不落指纹，下一轮继续重试。
                // 否则 Trae 加密库 / Qoder 库被锁时会把整源列表清空。
                if rows.is_empty() && read_failed {
                    continue;
                }
                match store.replace_source(&info.key, &rows) {
                    Ok(count) => {
                        report.rows += count;
                        report.scanned += 1;
                        // 写库失败时不要把指纹落下去，否则这个来源永远不会再被扫
                        db.kv_set(&kv_key, &info.fp)?;
                    }
                    Err(e) => {
                        report
                            .errors
                            .push(format!("{}：写入索引失败：{}", info.label, e.message));
                    }
                }
            }

            // 其他平台的读取失败只留痕：debug 进 app.jsonl（日志页可查），不进 app.log，
            // 也不算这一轮失败——它们按各自平台能干的活干，缺目录/库被占是常态。
            if !other_notes.is_empty() {
                const KEEP: usize = 3;
                let head: Vec<&str> = other_notes.iter().take(KEEP).map(String::as_str).collect();
                let rest = other_notes.len().saturating_sub(KEEP);
                crate::app::log::log(
                    crate::app::log::Level::Debug,
                    "sessions",
                    format!(
                        "会话扫描：{} 条非 WorkBuddy 系来源读取失败（{}{}）",
                        other_notes.len(),
                        head.join("；"),
                        if rest > 0 {
                            format!("；另 {rest} 条")
                        } else {
                            String::new()
                        }
                    ),
                );
            }

            // 客户端卸载了：索引里留着的行会让页面出现点不动的幽灵行
            for facet in store.facets()?.sources {
                if !seen.contains(&facet.value) {
                    store.drop_source(&facet.value)?;
                    // 连同 MsgCache 里该来源的条目一起清掉，否则卸载后键会永久残留。
                    cache.drop_source(&facet.value);
                    let _ = db.kv_delete(&format!("sess_fp:{}", facet.value));
                }
            }

            if let Ok(text) = serde_json::to_string(&cache) {
                let _ = db.kv_set("sess_msg_cache", &text);
            }

            report.ms = started.elapsed().as_millis() as u64;
            Ok(report)
        })
        .await?
    }

    pub async fn page(
        &self,
        filter: Filter,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<Page<SessionRow>> {
        let db = self.db.clone();
        blocking(move || {
            let mut page = SqliteSessions::new(&db).page(&filter, cursor.as_deref(), limit)?;
            // 账号列显示昵称（界面不出现 uid）；uid 原文仍留给行 key 与筛选
            let names = account_names(&db);
            for row in &mut page.items {
                row.account_label = account_label(&row.account, &names);
            }
            Ok(page)
        })
        .await?
    }

    /// 彻底删除：选中即可删，不可逆，确认由界面负责。
    pub async fn purge(&self, keys: Vec<String>) -> Result<delete::PurgeReport> {
        self.purge_with(keys, true).await
    }

    /// `with_guard=false` 只给测试用：不碰真实客户端进程。
    #[doc(hidden)]
    pub async fn purge_with(
        &self,
        keys: Vec<String>,
        with_guard: bool,
    ) -> Result<delete::PurgeReport> {
        let db = self.db.clone();
        let roots = self.roots.clone();
        blocking(move || {
            // 坏 key 必须在动客户端文件之前挡下；状态不再决定能不能删
            for key in &keys {
                preview::parse_key(key)?;
            }
            let batch = format!("purge-{}", PURGE_BATCH.fetch_add(1, Ordering::Relaxed));
            progress::start("session_purge", &batch, keys.len());
            let result = delete::purge(&roots, &db, &keys, with_guard, "session_purge", &batch);
            progress::end("session_purge", &batch);
            result
        })
        .await?
    }

    /// 当前筛选下的全部行 key（不分页），给「选中全部」用。
    pub async fn keys(&self, filter: Filter) -> Result<Vec<String>> {
        let db = self.db.clone();
        blocking(move || SqliteSessions::new(&db).keys(&filter)).await?
    }

    /// 正文预览：按行 key 找正文，三种来源各自的解析在 `preview.rs`。
    pub async fn preview(&self, key: String) -> Result<Preview> {
        let roots = self.roots.clone();
        blocking(move || {
            let target = preview::parse_key(&key)?;
            Ok(preview::load(&roots, &target))
        })
        .await?
    }

    pub async fn facets(&self) -> Result<Facets> {
        let db = self.db.clone();
        blocking(move || SqliteSessions::new(&db).facets()).await?
    }

    // -------------------------------------------------- 置顶 / 改名 / 隐藏 / 标签 / 导出

    /// 置顶 / 取消置顶（只写本地标记）。
    pub async fn pin(&self, keys: Vec<String>, on: bool) -> Result<usize> {
        let db = self.db.clone();
        blocking(move || marks::pin(&db, &keys, on)).await?
    }

    /// 本地改名（锁定）或恢复原标题（`title = None`）。
    pub async fn rename(&self, key: String, title: Option<String>) -> Result<()> {
        let db = self.db.clone();
        blocking(move || marks::rename(&db, &key, title.as_deref())).await?
    }

    /// 取消本地隐藏。隐藏沿用既有 `session_hide`（on=true 走 marks::hide）。
    pub async fn unhide(&self, keys: Vec<String>) -> Result<usize> {
        let db = self.db.clone();
        blocking(move || marks::unhide(&db, &keys)).await?
    }

    /// 隐藏 / 取消隐藏二合一（界面只有一个开关位）。
    pub async fn hide(&self, keys: Vec<String>, on: bool) -> Result<usize> {
        let db = self.db.clone();
        blocking(move || {
            if on {
                marks::hide(&db, &keys)
            } else {
                marks::unhide(&db, &keys)
            }
        })
        .await?
    }

    /// 全量替换一个会话的标签。
    pub async fn tags_set(&self, key: String, tags: Vec<String>) -> Result<usize> {
        let db = self.db.clone();
        blocking(move || marks::tags_set(&db, &key, &tags)).await?
    }

    /// 读取一个会话当前的标签（编辑弹窗打开时用，避免全量替换清空已有标签）。
    pub async fn tags_of(&self, key: String) -> Result<Vec<String>> {
        let db = self.db.clone();
        blocking(move || marks::tags_of(&db, &key)).await?
    }

    /// 导出会话正文到 `data/exports/`，返回报告（路径在界面 toast 里）。
    pub async fn export(&self, keys: Vec<String>, format: &str) -> Result<ExportReport> {
        let roots = self.roots.clone();
        let db = self.db.clone();
        let format = format.to_string();
        blocking(move || {
            let fmt = export::ExportFormat::parse(&format)?;
            export::export(&roots, &db, &keys, fmt)
        })
        .await?
    }

    /// 该会话的正文所在目录（文件落盘的来源才有；正文在库里的返回 None）。
    pub async fn body_dir(&self, key: String) -> Result<Option<std::path::PathBuf>> {
        let roots = self.roots.clone();
        blocking(move || Ok(locate::body_dir(&roots, &preview::parse_key(&key)?))).await?
    }

    /// 未命名会话的标题建议：取首条用户消息截短。不落库，纯只读，
    /// 由界面在「一键治理」弹窗里人工确认后才走 `rename`。
    pub async fn suggest_titles(&self, keys: Vec<String>) -> Result<Vec<(String, String)>> {
        let roots = self.roots.clone();
        blocking(move || {
            let mut out = Vec::new();
            for key in &keys {
                let Ok(target) = preview::parse_key(key) else {
                    continue;
                };
                let loaded = preview::load(&roots, &target);
                let suggestion = loaded
                    .messages
                    .iter()
                    .find(|m| m.role == "user" && !m.text.trim().is_empty())
                    .map(|m| first_line(&m.text, 30));
                if let Some(title) = suggestion {
                    out.push((key.clone(), title));
                }
            }
            Ok(out)
        })
        .await?
    }

    /// FTS 后台索引一批（后台任务与手动触发共用）。
    pub async fn index_fts(&self, limit: usize) -> Result<usize> {
        let roots = self.roots.clone();
        let db = self.db.clone();
        blocking(move || {
            if !fts::enabled(&db) {
                return Ok(0);
            }
            fts::index_batch(&roots, &db, limit)
        })
        .await?
    }
}

/// 标题建议：首行截 30 字。换行当边界（jsonl 里一条消息可能带多行正文）。
fn first_line(text: &str, max_chars: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 每次彻底删除一个批次号：进度事件按批聚合，上一批的尾巴不能算到这一批。
static PURGE_BATCH: AtomicU64 = AtomicU64::new(0);

/// 账号库的 (platform, iid, name) 列表，给账号列昵称映射用。
fn account_names(db: &Db) -> Vec<(String, String, String)> {
    crate::app::accounts::repo::list(db)
        .map(|list| {
            list.into_iter()
                .map(|view| (view.platform.clone(), view.iid.clone(), view.name.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// 会话行的账号列取值是客户端里的 uid；账号库里的 iid 是 `平台:uid`（国际版带 `@intl`）。
/// 匹配不上（Qoder / ZCode / Trae 的库根本没有账号字段）就显示「本机」。
fn account_label(uid: &str, names: &[(String, String, String)]) -> String {
    if uid.is_empty() {
        return "本机".into();
    }
    for (platform, iid, name) in names {
        let Some((_, account_id)) = iid.split_once(':') else {
            continue;
        };
        if account_id == uid || uid_of(account_id) == uid {
            let tag = if is_intl_account(account_id) {
                "国际版"
            } else {
                ""
            };
            let _ = platform;
            return if tag.is_empty() {
                name.clone()
            } else {
                format!("{name}（{tag}）")
            };
        }
    }
    if uid == "default" {
        "未登录".into()
    } else {
        "未知账号".into()
    }
}

/// 契约接口的同步实现：`page` 走本地索引，`restore_account` 走客户端库。
/// 命令层用异步的 `Service`，契约测试用这个——两者共用同一份 SQL 与同一个恢复函数。
pub struct Store {
    db: Arc<Db>,
    roots: Roots,
}

impl Store {
    pub fn new(db: Arc<Db>, roots: Roots) -> Self {
        Self { db, roots }
    }
}

impl SessionStore for Store {
    fn page(
        &self,
        cursor: Option<&str>,
        limit: usize,
        state: Option<&str>,
    ) -> Result<Page<SessionRow>> {
        let filter = Filter {
            state: state.map(str::to_string),
            ..Default::default()
        };
        SqliteSessions::new(&self.db).page(&filter, cursor, limit)
    }

    fn restore_account(&self, edition: &str, uid: &str) -> Result<RestoreReport> {
        // 主体名：库里查得到就用昵称，查不到退回 uid（执行记录要能看出是谁）
        let subject = crate::app::accounts::repo::list(&self.db)
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|a| crate::app::accounts::uid_of(&a.iid) == uid)
            })
            .map(|a| a.name)
            .unwrap_or_else(|| uid.to_string());
        restore::account(&self.roots, edition, uid, &subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::events;

    /// 彻底删除按批次发进度：start(total) → 每条一次 tick → end。
    /// 界面进度条只信这几个事件，少了任何一段都会卡住或读成 0。
    #[tokio::test]
    async fn purge_emits_progress_for_every_session() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Arc::new(Db::open_at(&dir.path().join("app.db")).unwrap());
        let store = SqliteSessions::new(&db);
        let rows = (1..=3)
            .map(|i| {
                let mut row = RawRow::empty("workbuddy", "cn", "WorkBuddy 国内版");
                row.session_id = format!("s{i:04}");
                row.title = format!("会话 {i}");
                row.account = "u1".into();
                row.state = crate::types::SessionState::Visible;
                row
            })
            .collect::<Vec<_>>();
        store.replace_source("cn", &rows).unwrap();
        let service = Service::new(
            db.clone(),
            Roots::at(
                dir.path().join("home"),
                dir.path().join("appdata"),
                dir.path().join("local"),
            ),
        );
        let mut rx = events::subscribe();
        let keys = (1..=3)
            .map(|i| format!("workbuddy|cn|u1|s{i:04}"))
            .collect::<Vec<_>>();
        let _ = service.purge_with(keys, false).await.unwrap();

        let mut seen = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if event.name == "progress" && event.payload["action"] == "session_purge" {
                seen.push(event.payload);
            }
        }
        assert_eq!(seen.len(), 5, "1 次 start + 3 次 tick + 1 次 end");
        assert_eq!(seen[0]["phase"], "start");
        assert_eq!(seen[0]["total"], 3);
        assert!(seen[1..4].iter().all(|p| p["phase"] == "tick"));
        assert_eq!(seen[4]["phase"], "end");
        assert!(
            seen[1..].iter().all(|p| p["batch"] == seen[0]["batch"]),
            "同一批次的进度必须带同一个 batch"
        );
    }

    #[test]
    fn account_labels() {
        let names = vec![
            (
                "workbuddy".to_string(),
                "workbuddy:u1".to_string(),
                "慎静绛思".to_string(),
            ),
            (
                "workbuddy".to_string(),
                "workbuddy:u2@intl".to_string(),
                "Faust".to_string(),
            ),
        ];
        assert_eq!(account_label("u1", &names), "慎静绛思");
        assert_eq!(account_label("u2", &names), "Faust（国际版）");
        assert_eq!(account_label("", &names), "本机");
        assert_eq!(account_label("nobody", &names), "未知账号");
        assert_eq!(account_label("default", &[]), "未登录");
    }

    /// 只有 WorkBuddy 系（本体两端 + CodeBuddy 两端）的读取失败算告警。
    #[test]
    fn wb_family_is_wb_body_and_codebuddy_ends() {
        for key in ["cn", "intl", "CodeBuddyIDE", "JetBrains"] {
            assert!(is_wb_family(key), "{key} 应属于 WorkBuddy 系");
        }
        for key in ["Trae CN", "Trae", "qoder_cn", "qoder_intl", "qoder_plugin_cn", "zcode"] {
            assert!(!is_wb_family(key), "{key} 不该算 WorkBuddy 系");
        }
    }

    /// 摘要只报条数、不报「来源数」，也不把未安装写进告警行。
    #[test]
    fn summary_reports_error_entries_not_sources() {
        let report = SessionScanReport {
            scanned: 1,
            skipped: 7,
            rows: 87,
            missing: 2,
            ms: 1837,
            errors: vec![
                "WorkBuddy 国内版：会话库打不开".into(),
                "CodeBuddy 插件：工作区索引里没有读到会话".into(),
            ],
            ..Default::default()
        };
        let text = report.summary();
        assert!(text.contains("读取失败 2 条"), "{text}");
        assert!(!text.contains("个来源报错"), "{text}");
        assert!(!text.contains("未安装"), "未安装不该进告警文案：{text}");
        assert_eq!(
            report.error_detail(),
            " | 失败明细: WorkBuddy 国内版：会话库打不开；CodeBuddy 插件：工作区索引里没有读到会话"
        );
    }

    /// 明细最多列三条：日志行有长度上限，超出的退回计数。
    #[test]
    fn error_detail_caps_at_three() {
        let report = SessionScanReport {
            errors: (1..=5).map(|i| format!("来源{i}：失败")).collect(),
            ..Default::default()
        };
        let detail = report.error_detail();
        assert!(detail.contains("来源1：失败；来源2：失败；来源3：失败"), "{detail}");
        assert!(detail.contains("另 2 条"), "{detail}");
        assert!(!detail.contains("来源4"), "{detail}");
        assert_eq!(SessionScanReport::default().error_detail(), "");
    }
}
