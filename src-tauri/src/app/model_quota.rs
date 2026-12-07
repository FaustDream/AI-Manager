//! Hy4 flash 等模型的「免费额度」读数。
//!
//! 服务端不给查询端点：额度随每次对话的 `usage.quota` 下发，客户端把它写进
//! `~/.workbuddy{,-ai}/projects/**/*.jsonl` 的 `providerData.rawUsage.quota`。
//! 这里只读那份落盘记录，取本机最近一次读数；发对话请求去「刷新」会消耗额度，
//! 所以宁可显示上次读数，也不为一次展示去打模型接口。

use crate::app::accounts::credential::Credential;
use crate::app::accounts::{self, AccountView};
use crate::app::clients::Roots;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::log::{self, Item, Outcome};
use crate::app::net::{Http, HttpRequest};
use crate::app::{events, progress};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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
    /// 界面短名；国内版只展示 Hy4 flash，国际版还展示 DeepSeek V4.1 Flash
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

/// 按版本认模型：Hy4 flash 两版都展示（免费档与付费档共用一个额度窗口，快照里
/// 带连字符的 `hy4-flash-free` 同样归到这一类，历史读数不丢）；DeepSeek V4.1 Flash
/// 只在国际版展示，`-economy` 是另一计费档，不能混进同一行。
/// 其余模型的 quota 不进界面，也不为它们发探测请求。返回显示名与排序权重（Hy4 在前）。
fn model_label(model: &str, intl: bool) -> Option<(&'static str, u8)> {
    let m = model.to_ascii_lowercase();
    if m.contains("hy4") && m.contains("flash") {
        Some(("Hy4 flash", 0))
    } else if intl
        && m.contains("deepseek")
        && m.contains("v4.1")
        && m.contains("flash")
        && !m.contains("economy")
    {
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
fn quota_from_sse(sse: &str, intl: bool) -> Option<ModelFreeQuota> {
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
        let Some((label, _)) = model_label(model, intl) else {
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
        let (label, _) = model_label(model, intl).unwrap_or((model, u8::MAX));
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
    Ok(quota_from_sse(&resp.body, intl))
}

// ---------------------------------------------------------------- 批量刷新

/// 按版本选一轮批量刷新探测的模型：国内版只 Hy4 flash，国际版还含 DeepSeek V4.1 Flash。
/// 顺序即事件数组里的顺序（Hy4 在前）。为界面看不到的读数发对话请求是白耗额度，
/// 所以这里与 `model_label` 同口径。
fn quota_models(intl: bool) -> &'static [&'static str] {
    const CN: &[&str] = &["hy4flash-free"];
    const INTL: &[&str] = &["hy4flash-free", "deepseek-v4.1-flash"];
    if intl { INTL } else { CN }
}

/// 进度事件的动作键：界面按它认领「这条进度属于哪颗按钮」。
pub const BATCH_ACTION: &str = "quota_batch";

/// 批次号：同一批的逐账号记录与进度事件（start / tick / end）都挂在它下面。
/// 秒级时间戳之后再带一个进程内序号——手动点击与定时轮可能落在同一秒，
/// 批次号撞车时界面会把两批的完成数算到一起。
pub fn batch_id() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!(
        "quota-{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// 刷新哪一版 WorkBuddy。两版共用 `workbuddy` 平台前缀，靠账号 id 的 `@intl` 后缀区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    Cn,
    Intl,
    /// 两版一起刷：定时任务不按版本分开
    Both,
}

impl Edition {
    /// 命令入参的取值。只认 `cn` / `intl`——手动入口按版本分开，没有「两版」这个选项。
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "cn" => Ok(Self::Cn),
            "intl" => Ok(Self::Intl),
            _ => Err(AppError::new(
                ErrorKind::Invalid,
                "版本参数不合法：只支持 cn（国内版）或 intl（国际版）",
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cn => "国内版",
            Self::Intl => "国际版",
            Self::Both => "两版",
        }
    }

    fn includes(self, iid: &str) -> bool {
        match self {
            Self::Both => true,
            Self::Intl => accounts::is_intl_account(iid),
            Self::Cn => !accounts::is_intl_account(iid),
        }
    }
}

/// 平台级批量刷新额度的结果。`total` 是本次纳入的账号数，`refreshed + failed + skipped` 与它相等。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct QuotaBatchReport {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub refreshed: usize,
    /// 刷新失败的账号数（任一模型探测失败即算失败）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub failed: usize,
    /// 没有可用凭据、被跳过的账号数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub skipped: usize,
    pub message: String,
}

/// 一个账号各模型的探测结论，与所选版本的 `quota_models` 同序。
/// 成败怎么归类交给调用方：手动命令「任一档失败即失败」，定时轮「有数据即成功」。
#[derive(Debug)]
pub struct AccountQuota {
    pub iid: String,
    pub results: Vec<Result<Option<ModelFreeQuota>>>,
}

/// 一轮批量刷新的逐账号结论。
#[derive(Debug, Default)]
pub struct BatchOutcome {
    /// 真的发过探测的账号，顺序 = 处理顺序
    pub probed: Vec<AccountQuota>,
    /// 没有可用凭据、一次请求都没发的账号
    pub skipped: Vec<String>,
}

impl BatchOutcome {
    /// 手动命令的汇总口径：任一模型探测失败即算失败。
    pub fn report(&self) -> QuotaBatchReport {
        let failed = self
            .probed
            .iter()
            .filter(|account| account.results.iter().any(Result::is_err))
            .count();
        let skipped = self.skipped.len();
        let refreshed = self.probed.len() - failed;
        let total = refreshed + failed + skipped;
        QuotaBatchReport {
            total,
            refreshed,
            failed,
            skipped,
            message: format!("{total} 个账号：成功 {refreshed} · 失败 {failed} · 跳过 {skipped}"),
        }
    }
}

/// 对一批账号行逐个做**真实**额度刷新；手动「一键刷新」与定时轮共用这一条路径。
///
/// 纳入 WorkBuddy 且版本匹配的行，**不看 `enabled`**：停用只挡自动任务，用户亲手点的
/// 刷新对停用账号同样该出数。要只刷启用账号的调用方（定时轮）自己先筛。
/// 没有可用凭据（无 secret，或凭据里取不到 uid）的行一次请求都不发，计入跳过。
///
/// 取 uid 与探测都由调用方注入：这里只管顺序、计数和事件，不碰库也不碰网络。
/// 逐账号、逐模型**顺序**发——每一发都真实消耗用户额度，并发只会把服务端压力翻倍。
///
/// 每做完一个账号：产出了额度行就推 `quota:refreshed`（`{ iid: 行数组 }`）、让调用方
/// 重推该账号行，再推一条进度。单个账号失败只记账，不中断整批。
pub async fn refresh_batch<U, UF, P, PF, A, AF>(
    rows: &[AccountView],
    edition: Edition,
    batch: &str,
    uid_of: U,
    probe: P,
    push_account: A,
) -> BatchOutcome
where
    U: Fn(&str) -> UF,
    UF: Future<Output = Result<Option<String>>>,
    P: Fn(&str, &str) -> PF,
    PF: Future<Output = Result<Option<ModelFreeQuota>>>,
    A: Fn(&str) -> AF,
    AF: Future<Output = ()>,
{
    let targets: Vec<&AccountView> = rows
        .iter()
        .filter(|row| {
            crate::app::providers::platform_of(&row.iid) == Some("workbuddy")
                && edition.includes(&row.iid)
        })
        .collect();
    let mut outcome = BatchOutcome::default();
    // 没有账号也照样走一遍 start / end：界面据此换掉上一批残留的读数
    progress::start(BATCH_ACTION, batch, targets.len());
    for row in targets {
        refresh_one(row, batch, &uid_of, &probe, &push_account, &mut outcome).await;
    }
    progress::end(BATCH_ACTION, batch);
    outcome
}

/// 单个账号的一轮：判凭据 → 逐模型探测 → 推事件 → 记账。
async fn refresh_one<U, UF, P, PF, A, AF>(
    row: &AccountView,
    batch: &str,
    uid_of: &U,
    probe: &P,
    push_account: &A,
    outcome: &mut BatchOutcome,
) where
    U: Fn(&str) -> UF,
    UF: Future<Output = Result<Option<String>>>,
    P: Fn(&str, &str) -> PF,
    PF: Future<Output = Result<Option<ModelFreeQuota>>>,
    A: Fn(&str) -> AF,
    AF: Future<Output = ()>,
{
    let started = Instant::now();
    let subject = row.display_name();

    // 没有 secret 就不去解凭据；有 secret 但缺 uid 同样发不出合规的探测请求
    let uid = if row.has_secret {
        match uid_of(&row.iid).await {
            Ok(uid) => uid,
            Err(e) => {
                note_skip(
                    &subject,
                    batch,
                    &format!("读取凭据失败：{}", e.message),
                    started,
                );
                outcome.skipped.push(row.iid.clone());
                return;
            }
        }
    } else {
        None
    };
    if uid.is_none() {
        let reason = if row.has_secret {
            "凭据里没有 uid"
        } else {
            "没有保存凭据"
        };
        note_skip(&subject, batch, reason, started);
        outcome.skipped.push(row.iid.clone());
        return;
    }

    // 探测循环与下面的失败归因共用同一份版本列表，否则国际版 DeepSeek 会被
    // 发出请求却漏掉失败记账（或反过来）。版本只从账号 iid 判定。
    let models = quota_models(accounts::is_intl_account(&row.iid));
    let mut results = Vec::with_capacity(models.len());
    for model in models {
        let result = probe(&row.iid, model).await;
        if let Err(err) = &result {
            log::fail(
                "model_quota",
                "quota_refresh_probe",
                format!("额度探测失败（{model}）"),
                err.message.clone(),
            );
        }
        results.push(result);
    }

    let quotas: Vec<ModelFreeQuota> = results
        .iter()
        .filter_map(|result| result.as_ref().ok())
        .flatten()
        .cloned()
        .collect();
    if !quotas.is_empty() {
        events::emit(
            "quota:refreshed",
            BTreeMap::from([(row.iid.clone(), quotas)]),
        );
        push_account(&row.iid).await;
    }

    // 任一模型探测失败就把这轮记成失败：日志要留失败证据，不能因为个别账号有读数就当成功
    let failures: Vec<(&str, &AppError)> = models
        .iter()
        .zip(&results)
        .filter_map(|(model, result)| result.as_ref().err().map(|e| (*model, e)))
        .collect();
    if !failures.is_empty() {
        let evidence = failures
            .iter()
            .map(|(model, e)| format!("{model}：{}", e.evidence()))
            .collect::<Vec<_>>()
            .join("；");
        log::item(
            Item::new("刷新模型额度", &subject, Outcome::Fail)
                .step("探测模型额度")
                .reason(format!("{} 个模型的额度探测失败", failures.len()))
                .evidence(evidence)
                .batch(batch)
                .ms(started.elapsed().as_millis() as u64),
        );
    }
    progress::tick(
        BATCH_ACTION,
        batch,
        if failures.is_empty() { "ok" } else { "fail" },
    );
    outcome.probed.push(AccountQuota {
        iid: row.iid.clone(),
        results,
    });
}

/// 跳过也要留一行：报告里只有一个「跳过 N」，为什么跳过只能来日志里查。
fn note_skip(subject: &str, batch: &str, reason: &str, started: Instant) {
    log::item(
        Item::new("刷新模型额度", subject, Outcome::Skip)
            .reason(reason)
            .batch(batch)
            .ms(started.elapsed().as_millis() as u64),
    );
    progress::tick(BATCH_ACTION, batch, "skip");
}

/// 扫描指定版本客户端的会话记录，按模型给出最近一次读数。
/// 给 uid 时只认该账号的会话，杜绝同版本账号串读数。
/// 每个模型只保留最新一条；展示哪些模型按版本由 `model_label` 决定。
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
                    let Some((label, _)) = model_label(&quota.model, intl) else {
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
        .filter(|q| model_label(&q.model, intl).is_some_and(|(_, order)| order == 0))
        .filter_map(|q| q.read_at.map(|at| (at, q.model.clone())))
        .max_by_key(|(at, _)| *at)
        .map(|(_, model)| model);
    if let Some(keep) = hy4_latest {
        rows.retain(|q| {
            model_label(&q.model, intl).is_none_or(|(_, order)| order != 0) || q.model == keep
        });
    }
    // reset_at 保持服务端原值：过期即上一周期，前端据此不显示已失效的百分比。
    rows.sort_by_key(|q| {
        model_label(&q.model, intl)
            .map(|(_, order)| order)
            .unwrap_or(u8::MAX)
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cn_latest_reads_newest_hy4_and_ignores_other_models() {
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
        assert_eq!(rows.len(), 1, "DeepSeek 等无关模型不能混进来");
        assert_eq!(rows[0].label, "Hy4 flash");
        assert_eq!(rows[0].percent, 46.0, "同模型取最新一条");
        assert_eq!(rows[0].resets_at, Some(3_000_000), "重置时刻保持服务端原值");
        assert_eq!(rows[0].read_at, Some(2000));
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
        let cn_rows = latest(&roots, false, None).unwrap();
        assert_eq!(cn_rows.len(), 1);
        assert_eq!(cn_rows[0].percent, 80.0, "国内版只读国内版快照");
        assert_eq!(cn_rows[0].model, "hy4flash-free", "国内版仍不展示 DeepSeek");
        let intl_rows = latest(&roots, true, None).unwrap();
        assert_eq!(intl_rows.len(), 1);
        assert_eq!(intl_rows[0].model, "deepseek-v4.1-flash", "国际版恢复 DeepSeek");
        assert_eq!(intl_rows[0].percent, 30.0, "国际版只读国际版快照");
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
        assert_eq!(rows.len(), 1, "国内版从 codebuddy CLI 快照读到 Hy4，DeepSeek 仍不出现");
        assert_eq!(rows[0].model, "hy4flash-free");
        assert_eq!(rows[0].percent, 12.0);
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

    /// -economy 是另一计费档，即便国际版恢复了 DeepSeek 也不能混进标准档。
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
        assert_eq!(rows.len(), 1, "-economy 不能混进免费额度展示");
        assert_eq!(rows[0].model, "deepseek-v4.1-flash");
        assert_eq!(rows[0].percent, 30.0, "取标准档读数，不能取 -economy 的");
    }

    /// 国际版两档都在快照里时都要读出来，顺序固定 Hy4 在前、DeepSeek 在后。
    #[test]
    fn intl_latest_reads_both_models_in_order() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join(".workbuddy-ai").join("projects").join("demo");
        fs::create_dir_all(&dir).unwrap();
        let ds = r#"{"timestamp":900,"providerData":{"rawUsage":{"quota":{"model":"deepseek-v4.1-flash","percent":30,"reset_at":"1800"}}}}"#;
        let hy4 = r#"{"timestamp":1000,"providerData":{"rawUsage":{"quota":{"model":"hy4flash-free","percent":80,"reset_at":"2000"}}}}"#;
        fs::write(dir.join("chat.jsonl"), format!("{ds}\n{hy4}")).unwrap();
        let roots = Roots::at(base.path(), ".", ".");
        let rows = latest(&roots, true, None).unwrap();
        assert_eq!(rows.len(), 2, "国际版两档都展示");
        assert_eq!(rows[0].label, "Hy4 flash");
        assert_eq!(rows[0].percent, 80.0);
        assert_eq!(rows[1].label, "DeepSeek V4.1 Flash");
        assert_eq!(rows[1].percent, 30.0);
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
        let quota = quota_from_sse(&sse, false).unwrap();
        assert_eq!(quota.percent, 46.0, "取最后一帧的实时读数");
        assert_eq!(quota.resets_at, Some(1_800_000_100_000));
        assert_eq!(quota.label, "Hy4 flash");
    }

    #[test]
    fn quota_from_sse_ignores_unknown_models() {
        let sse = "data: {\"usage\":{\"quota\":{\"model\":\"glm-5.3\",\"percent\":9,\"reset_at\":\"1800000000\"}}}";
        assert!(quota_from_sse(sse, true).is_none());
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
    fn model_label_recognizes_server_ids_by_edition() {
        assert_eq!(model_label("hy4flash-free", false), Some(("Hy4 flash", 0)));
        assert_eq!(model_label("hy4flash-free", true), Some(("Hy4 flash", 0)));
        assert_eq!(model_label("hy4-flash-free", false), Some(("Hy4 flash", 0)), "历史快照仍认");
        assert_eq!(
            model_label("deepseek-v4.1-flash", false),
            None,
            "国内版仍不展示 DeepSeek"
        );
        assert_eq!(
            model_label("deepseek-v4.1-flash", true),
            Some(("DeepSeek V4.1 Flash", 1)),
            "国际版恢复 DeepSeek"
        );
        assert_eq!(
            model_label("deepseek-v4.1-flash-economy", true),
            None,
            "-economy 是另一计费档"
        );
        assert_eq!(model_label("glm-5.3-flash", true), None);
    }

    #[test]
    fn null_quota_yields_none() {
        let sse = [
            "data: {\"usage\":null}",
            "data: {\"usage\":{\"quota\":null}}",
            "data: {\"usage\":{\"quota\":{\"model\":\"hy4flash-free\",\"percent\":null,\"reset_at\":null}}}",
            "data: [DONE]",
        ]
        .join("\n");
        assert!(
            quota_from_sse(&sse, false).is_none(),
            "只有 quota 确实为 null 才算无数据，不能按模型名预设"
        );
        let sse_ds = [
            "data: {\"usage\":null}",
            "data: {\"usage\":{\"quota\":{\"model\":\"deepseek-v4.1-flash\",\"percent\":null,\"reset_at\":null}}}",
        ]
        .join("\n");
        assert!(
            quota_from_sse(&sse_ds, true).is_none(),
            "国际版 DeepSeek 的 null 同样不算数据"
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
    async fn probe_sends_official_client_shape_intl_and_reads_hy4() {
        use crate::app::net::MockHttp;

        let http = MockHttp::new();
        http.on(
            CHAT_INTL,
            200,
            "data: {\"usage\":{\"quota\":{\"model\":\"hy4flash-free\",\"percent\":0,\"reset_at\":\"1796469951\"}}}",
        );
        let quota = probe(&Credential::default(), &http, true, "hy4flash-free")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quota.label, "Hy4 flash");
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

    #[tokio::test]
    async fn probe_intl_reads_deepseek_quota() {
        use crate::app::net::MockHttp;

        let http = MockHttp::new();
        http.on(
            CHAT_INTL,
            200,
            "data: {\"usage\":{\"quota\":{\"model\":\"deepseek-v4.1-flash\",\"percent\":18,\"reset_at\":\"1796469951\"}}}",
        );
        let quota = probe(&Credential::default(), &http, true, "deepseek-v4.1-flash")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(quota.label, "DeepSeek V4.1 Flash");
        assert_eq!(quota.percent, 18.0);
        // 请求的模型名要如实透传，不能因为恢复 DeepSeek 就改回 Hy4
        let body: Value = serde_json::from_str(&http.last_body(CHAT_INTL).unwrap()).unwrap();
        assert_eq!(body["model"], "deepseek-v4.1-flash");
        assert_eq!(http.last_header(CHAT_INTL, "User-Agent").as_deref(), Some(UA_INTL));
    }

    // -------------------------------------------------------------- 批量刷新

    use crate::app::accounts::AccountIdentity;
    use crate::app::events::Event;
    use std::sync::{Arc, Mutex};
    use tokio::sync::broadcast;

    const HY4: &str = "hy4flash-free";
    const DS: &str = "deepseek-v4.1-flash";

    /// 构造期望的额度行；两版共用的模型名按国际版口径取标签，国内版只用 HY4。
    fn quota(model: &str, percent: f64) -> ModelFreeQuota {
        let label = model_label(model, true).map_or(model, |(label, _)| label);
        ModelFreeQuota {
            model: model.into(),
            label: label.into(),
            percent,
            resets_at: Some(1_800_000_000_000),
            read_at: Some(1_800_000_000_000),
            exhausted: false,
        }
    }

    fn row(iid: &str, has_secret: bool) -> AccountView {
        let (platform, account_id) = iid.split_once(':').unwrap();
        AccountView::new(
            AccountIdentity {
                iid: iid.to_string(),
                platform: platform.to_string(),
                platform_label: "WorkBuddy".into(),
                account_id: account_id.to_string(),
                name: "测试账号".into(),
                requires_checkin: true,
                has_secret,
                ..Default::default()
            },
            0,
        )
    }

    fn probed_iids(outcome: &BatchOutcome) -> Vec<String> {
        outcome
            .probed
            .iter()
            .map(|account| account.iid.clone())
            .collect()
    }

    /// 内存里的「探测实现」：按 `iid|model` 排好回应并记下调用顺序，不碰库也不碰网络。
    struct FakeProbe {
        log: Mutex<Vec<String>>,
        uids: BTreeMap<String, Result<Option<String>>>,
        answers: BTreeMap<String, Result<Option<ModelFreeQuota>>>,
    }

    impl FakeProbe {
        fn new() -> Self {
            Self {
                log: Mutex::new(Vec::new()),
                uids: BTreeMap::new(),
                answers: BTreeMap::new(),
            }
        }

        /// 没单独设置的行默认取得到 uid；要造「取不到」或「读凭据出错」的行用这两个方法。
        fn set_uid(&mut self, iid: &str, uid: Option<&str>) {
            self.uids.insert(iid.into(), Ok(uid.map(str::to_string)));
        }

        fn set_uid_error(&mut self, iid: &str) {
            self.uids.insert(
                iid.into(),
                Err(AppError::new(ErrorKind::Crypto, "解密失败")),
            );
        }

        fn answer(&mut self, iid: &str, model: &str, result: Result<Option<ModelFreeQuota>>) {
            self.answers.insert(format!("{iid}|{model}"), result);
        }

        fn fail(&mut self, iid: &str, model: &str, message: &str) {
            self.answer(
                iid,
                model,
                Err(AppError::new(ErrorKind::AuthExpired, message)),
            );
        }

        fn uid_of(&self, iid: String) -> Result<Option<String>> {
            self.log.lock().unwrap().push(format!("uid {iid}"));
            self.uids
                .get(&iid)
                .cloned()
                .unwrap_or(Ok(Some(iid.clone())))
        }

        async fn probe(&self, iid: String, model: String) -> Result<Option<ModelFreeQuota>> {
            // 进 → 让出一次执行权 → 出：顺序执行时进出严格交替，加了并发就会出现连续两条「进」
            self.log.lock().unwrap().push(format!("→ {iid}|{model}"));
            tokio::task::yield_now().await;
            self.log.lock().unwrap().push(format!("← {iid}|{model}"));
            self.answers
                .get(&format!("{iid}|{model}"))
                .cloned()
                .unwrap_or(Ok(None))
        }

        async fn push(&self, iid: String) {
            self.log.lock().unwrap().push(format!("push {iid}"));
            events::emit("test:push", iid.as_str());
        }

        fn calls(&self) -> Vec<String> {
            self.log.lock().unwrap().clone()
        }
    }

    /// 把内存实现接成批量刷新的三个注入点。
    /// 入参在进 async 块之前先转成 owned：注入点要求每次调用返回同一个 future 类型，
    /// 借着入参生命周期的 future 过不了 `Fn(&str) -> Fut` 这道约束。
    async fn run(
        fake: &FakeProbe,
        rows: &[AccountView],
        edition: Edition,
        batch: &str,
    ) -> BatchOutcome {
        refresh_batch(
            rows,
            edition,
            batch,
            |iid| {
                let (fake, iid) = (fake, iid.to_string());
                async move { fake.uid_of(iid) }
            },
            |iid, model| {
                let (fake, iid, model) = (fake, iid.to_string(), model.to_string());
                async move { fake.probe(iid, model).await }
            },
            |iid| {
                let (fake, iid) = (fake, iid.to_string());
                async move { fake.push(iid).await }
            },
        )
        .await
    }

    /// 批量调用返回时事件都已入队：一次性排空总线，只留本用例自己的
    /// （批次号对得上的进度、iid 属于本用例的额度与账号行推送）。
    fn drain(
        rx: &mut broadcast::Receiver<Event>,
        batch: &str,
        iids: &[&str],
    ) -> Vec<(String, Value)> {
        let mut seen = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(event) => {
                    let mine = match event.name.as_str() {
                        "progress" => event.payload["batch"] == batch,
                        "quota:refreshed" => event
                            .payload
                            .as_object()
                            .is_some_and(|map| map.keys().any(|key| iids.contains(&key.as_str()))),
                        "test:push" => event
                            .payload
                            .as_str()
                            .is_some_and(|iid| iids.contains(&iid)),
                        _ => false,
                    };
                    if mine {
                        seen.push((event.name, event.payload));
                    }
                }
                // Closed 只在发送端全部丢弃时出现；总线持有的是 static 发送端，走到这里说明夹具被拆了
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(broadcast::error::TryRecvError::Closed) => {
                    panic!("事件总线已关闭，本用例的顺序断言不可信")
                }
                Err(broadcast::error::TryRecvError::Lagged(dropped)) => {
                    panic!("事件总线溢出，丢了 {dropped} 条，本用例的顺序断言不可信")
                }
            }
        }
        seen
    }

    /// 事件序列压成人读的时间线：`start` / `tick ok` / `quota` / `push` / `end`。
    fn timeline(seen: &[(String, Value)]) -> Vec<String> {
        seen.iter()
            .map(|(name, payload)| match name.as_str() {
                "progress" => match payload["phase"].as_str().unwrap_or("") {
                    "tick" => format!("tick {}", payload["outcome"].as_str().unwrap_or("")),
                    phase => phase.to_string(),
                },
                "quota:refreshed" => "quota".to_string(),
                _ => "push".to_string(),
            })
            .collect()
    }

    /// 版本过滤：`cn` 不含 `@intl` 行，`intl` 只含 `@intl` 行；其它平台的行既不取凭据也不探测。
    #[tokio::test]
    async fn batch_includes_only_workbuddy_rows_of_the_edition() {
        let fake = FakeProbe::new();
        let rows = vec![
            row("workbuddy:cn-1", true),
            row("workbuddy:intl-1@intl", true),
            row("zcode:cn-1", true),
        ];

        let cn = run(&fake, &rows, Edition::Cn, "t-edition").await;
        assert_eq!(probed_iids(&cn), ["workbuddy:cn-1"], "cn 不含 @intl 行");

        let intl = run(&fake, &rows, Edition::Intl, "t-edition").await;
        assert_eq!(
            probed_iids(&intl),
            ["workbuddy:intl-1@intl"],
            "intl 只含 @intl 行"
        );

        // 定时轮两版一起刷，仍然只认 WorkBuddy
        let both = run(&fake, &rows, Edition::Both, "t-edition").await;
        assert_eq!(
            probed_iids(&both),
            ["workbuddy:cn-1", "workbuddy:intl-1@intl"]
        );
        assert!(
            fake.calls().iter().all(|call| !call.contains("zcode")),
            "其它平台的行一次都不该被碰：{:?}",
            fake.calls()
        );
    }

    /// 国内版账号只探 Hy4，国际版账号探 Hy4 + DeepSeek：调用顺序、事件时间线、
    /// 报告分组各自按版本正确。
    #[tokio::test]
    async fn batch_probes_edition_models_and_groups_events() {
        let mut fake = FakeProbe::new();
        let rows = vec![
            row("workbuddy:cn-1", true),
            row("workbuddy:intl-1@intl", true),
        ];
        fake.answer("workbuddy:cn-1", HY4, Ok(Some(quota(HY4, 11.0))));
        fake.answer("workbuddy:intl-1@intl", HY4, Ok(Some(quota(HY4, 22.0))));
        fake.answer("workbuddy:intl-1@intl", DS, Ok(Some(quota(DS, 33.0))));

        let mut rx = events::subscribe();
        let outcome = run(&fake, &rows, Edition::Both, "t-models").await;

        let expected: Vec<String> = [
            "uid workbuddy:cn-1".to_string(),
            format!("→ workbuddy:cn-1|{HY4}"),
            format!("← workbuddy:cn-1|{HY4}"),
            "push workbuddy:cn-1".to_string(),
            "uid workbuddy:intl-1@intl".to_string(),
            format!("→ workbuddy:intl-1@intl|{HY4}"),
            format!("← workbuddy:intl-1@intl|{HY4}"),
            format!("→ workbuddy:intl-1@intl|{DS}"),
            format!("← workbuddy:intl-1@intl|{DS}"),
            "push workbuddy:intl-1@intl".to_string(),
        ]
        .to_vec();
        assert_eq!(
            fake.calls(),
            expected,
            "逐账号、逐模型顺序发且不并发：国内版一档、国际版两档"
        );
        assert_eq!(outcome.probed[0].results.len(), 1);
        assert_eq!(outcome.probed[1].results.len(), 2);
        let report = outcome.report();
        assert_eq!(
            (report.total, report.refreshed, report.failed, report.skipped),
            (2, 2, 0, 0)
        );

        let iids = ["workbuddy:cn-1", "workbuddy:intl-1@intl"];
        let seen = drain(&mut rx, "t-models", &iids);
        assert_eq!(
            timeline(&seen),
            ["start", "quota", "push", "tick ok", "quota", "push", "tick ok", "end"]
        );
        let quota_events: Vec<&Value> = seen
            .iter()
            .filter(|(name, _)| name == "quota:refreshed")
            .map(|(_, payload)| payload)
            .collect();
        assert_eq!(
            quota_events,
            vec![
                &json!({ "workbuddy:cn-1": [quota(HY4, 11.0)] }),
                &json!({ "workbuddy:intl-1@intl": [quota(HY4, 22.0), quota(DS, 33.0)] }),
            ],
            "两版各自分组，国际版两行按 Hy4 → DeepSeek 顺序"
        );
    }

    /// 失败归因必须用该账号版本的模型列表：国际版 DeepSeek 失败不能按国内版
    /// 只有 Hy4 的列表被当成成功。
    #[tokio::test]
    async fn batch_failure_attribution_uses_edition_models() {
        let mut fake = FakeProbe::new();
        let rows = vec![row("workbuddy:intl-fail@intl", true)];
        fake.answer("workbuddy:intl-fail@intl", HY4, Ok(Some(quota(HY4, 7.0))));
        fake.fail("workbuddy:intl-fail@intl", DS, "HTTP 401/403（登录态可能过期）");

        let mut rx = events::subscribe();
        let outcome = run(&fake, &rows, Edition::Intl, "t-attr").await;

        assert_eq!(outcome.probed[0].results.len(), 2, "国际版两档都要探测");
        assert_eq!(outcome.report().failed, 1);
        assert!(
            fake.calls()
                .iter()
                .any(|call| call == &format!("→ workbuddy:intl-fail@intl|{DS}")),
            "DeepSeek 必须真的被探测：{:?}",
            fake.calls()
        );
        let seen = drain(&mut rx, "t-attr", &["workbuddy:intl-fail@intl"]);
        assert_eq!(
            timeline(&seen),
            ["start", "quota", "push", "tick fail", "end"],
            "DeepSeek 失败要把本账号记成失败，不能按国内版只有 Hy4 的列表判成功"
        );
    }

    /// 没有可用凭据的行计入跳过：无 secret 不去解凭据，有 secret 但取不到 uid（或读凭据出错）
    /// 同样一次请求都不发。
    #[tokio::test]
    async fn batch_skips_rows_without_usable_credential() {
        let mut fake = FakeProbe::new();
        let rows = vec![
            row("workbuddy:ok-1", true),
            row("workbuddy:nosec-1", false),
            row("workbuddy:nouid-1", true),
            row("workbuddy:badsec-1", true),
        ];
        fake.set_uid("workbuddy:nouid-1", None);
        fake.set_uid_error("workbuddy:badsec-1");
        fake.answer("workbuddy:ok-1", HY4, Ok(Some(quota(HY4, 12.0))));

        let mut rx = events::subscribe();
        let outcome = run(&fake, &rows, Edition::Cn, "t-skip").await;

        assert_eq!(probed_iids(&outcome), ["workbuddy:ok-1"]);
        assert_eq!(
            outcome.skipped,
            [
                "workbuddy:nosec-1",
                "workbuddy:nouid-1",
                "workbuddy:badsec-1"
            ]
        );
        let report = outcome.report();
        assert_eq!(
            (
                report.total,
                report.refreshed,
                report.failed,
                report.skipped
            ),
            (4, 1, 0, 3)
        );
        assert_eq!(
            report.message, "4 个账号：成功 1 · 失败 0 · 跳过 3",
            "total 必须等于成功 + 失败 + 跳过"
        );

        let calls = fake.calls();
        assert!(
            calls.iter().all(|call| !call.contains("nosec")),
            "无 secret 的行不该去解凭据：{calls:?}"
        );
        let probes: Vec<&String> = calls.iter().filter(|call| call.starts_with("→ ")).collect();
        assert!(
            probes.iter().all(|call| call.contains("ok-1")) && probes.len() == 1,
            "跳过的行一次探测都不能发：{calls:?}"
        );

        // 只有 ok-1 产出了额度行：推一次；其余三个都是 skip
        let iids: Vec<&str> = rows.iter().map(|row| row.iid.as_str()).collect();
        let seen = drain(&mut rx, "t-skip", &iids);
        assert_eq!(
            timeline(&seen),
            [
                "start",
                "quota",
                "push",
                "tick ok",
                "tick skip",
                "tick skip",
                "tick skip",
                "end",
            ]
        );
        assert_eq!(seen[0].1["total"], 4, "分母是纳入的账号数，跳过的也算在内");
    }

    /// 单个账号失败不中断整批；失败的账号没有额度行也不推，后续账号照常探测。
    #[tokio::test]
    async fn batch_keeps_going_after_a_failed_account() {
        let mut fake = FakeProbe::new();
        let rows = vec![
            row("workbuddy:a-1", true),
            row("workbuddy:b-1", true),
            row("workbuddy:c-1", true),
        ];
        fake.answer("workbuddy:a-1", HY4, Ok(Some(quota(HY4, 3.0))));
        fake.fail("workbuddy:b-1", HY4, "HTTP 401/403（登录态可能过期）");
        fake.answer("workbuddy:c-1", HY4, Ok(Some(quota(HY4, 5.0))));

        let mut rx = events::subscribe();
        let outcome = run(&fake, &rows, Edition::Cn, "t-fail").await;

        // 三发探测严格顺序：每个账号先取 uid，再逐模型「进 / 出」交替；
        // 只有产出额度行的账号才重推账号行，失败的 b-1 不推。
        let expected: Vec<String> = [("a-1", true), ("b-1", false), ("c-1", true)]
            .iter()
            .flat_map(|(name, pushed)| {
                let iid = format!("workbuddy:{name}");
                let mut calls = vec![
                    format!("uid {iid}"),
                    format!("→ {iid}|{HY4}"),
                    format!("← {iid}|{HY4}"),
                ];
                if *pushed {
                    calls.push(format!("push {iid}"));
                }
                calls
            })
            .collect();
        assert_eq!(
            fake.calls(),
            expected,
            "失败之后后面的账号照常探测，且不并发"
        );

        let report = outcome.report();
        assert_eq!(
            (
                report.total,
                report.refreshed,
                report.failed,
                report.skipped
            ),
            (3, 2, 1, 0)
        );
        assert_eq!(report.message, "3 个账号：成功 2 · 失败 1 · 跳过 0");

        let iids = ["workbuddy:a-1", "workbuddy:b-1", "workbuddy:c-1"];
        let seen = drain(&mut rx, "t-fail", &iids);
        assert_eq!(
            timeline(&seen),
            [
                "start",
                "quota",
                "push",
                "tick ok",
                "tick fail",
                "quota",
                "push",
                "tick ok",
                "end",
            ]
        );
        assert_eq!(seen[0].1["total"], 3);
        // 失败账号不产额度行：只推成功账号的行，不把 b-1 的读数串进别的 iid
        let quota_events: Vec<&Value> = seen
            .iter()
            .filter(|(name, _)| name == "quota:refreshed")
            .map(|(_, payload)| payload)
            .collect();
        assert_eq!(
            quota_events,
            vec![
                &json!({ "workbuddy:a-1": [quota(HY4, 3.0)] }),
                &json!({ "workbuddy:c-1": [quota(HY4, 5.0)] }),
            ],
            "失败的账号不该推额度行"
        );
    }

    /// `quota:refreshed` 的载荷保持 iid → 行数组（按探测顺序）；没数据的账号不推。
    #[tokio::test]
    async fn batch_pushes_only_accounts_that_produced_rows() {
        let mut fake = FakeProbe::new();
        let rows = vec![
            row("workbuddy:full-1", true),
            row("workbuddy:empty-1", true),
        ];
        fake.answer("workbuddy:full-1", HY4, Ok(Some(quota(HY4, 1.0))));

        let mut rx = events::subscribe();
        let outcome = run(&fake, &rows, Edition::Cn, "t-rows").await;

        let iids = ["workbuddy:full-1", "workbuddy:empty-1"];
        let seen = drain(&mut rx, "t-rows", &iids);
        assert_eq!(
            timeline(&seen),
            ["start", "quota", "push", "tick ok", "tick ok", "end"]
        );
        assert_eq!(
            seen[1].1,
            json!({ "workbuddy:full-1": [quota(HY4, 1.0)] })
        );
        assert_eq!(
            probed_iids(&outcome).len(),
            2,
            "没数据不算失败，两个账号都真的探测过"
        );
    }

    /// 一个账号都没有：仍然走一遍 start / end（总数 0），界面据此清掉上一批的读数。
    #[tokio::test]
    async fn batch_with_no_target_still_opens_and_closes_progress() {
        let fake = FakeProbe::new();
        let rows = vec![row("zcode:1", true)];

        let mut rx = events::subscribe();
        let outcome = run(&fake, &rows, Edition::Cn, "t-empty").await;

        assert!(fake.calls().is_empty());
        assert_eq!(
            outcome.report().message,
            "0 个账号：成功 0 · 失败 0 · 跳过 0"
        );
        let seen = drain(&mut rx, "t-empty", &[]);
        assert_eq!(timeline(&seen), ["start", "end"]);
        assert_eq!(seen[0].1["total"], 0);
    }

    #[test]
    fn edition_parse_only_accepts_cn_and_intl() {
        assert_eq!(Edition::parse("cn").unwrap(), Edition::Cn);
        assert_eq!(Edition::parse("intl").unwrap(), Edition::Intl);
        for bad in ["", "CN", "both", "us"] {
            let err = Edition::parse(bad).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid, "{bad:?} 应判非法入参");
        }
        assert_ne!(
            batch_id(),
            batch_id(),
            "批次号必须每次不同，否则界面会把两批的完成数算到一起"
        );
    }

    /// 走真实编排层：凭据从库里取、版本决定打哪个端点；缺 uid / 无 secret 的账号在发请求之前就被跳过。
    #[tokio::test]
    async fn service_batch_loads_credentials_and_targets_the_edition_endpoint() {
        use crate::app::accounts::repo;
        use crate::app::checkin::Service;
        use crate::app::db::Db;
        use crate::app::net::MockHttp;

        let base = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::open_at(&base.path().join("app.db")).unwrap());
        for (iid, secret) in [
            (
                "workbuddy:svc-cn",
                Some(r#"{"token":"tk-cn","meta":{"uid":"svc-cn"}}"#),
            ),
            (
                "workbuddy:svc-nouid",
                Some(r#"{"token":"tk-nouid","meta":{}}"#),
            ),
            ("workbuddy:svc-nosec", None),
            (
                "workbuddy:svc-intl@intl",
                Some(r#"{"token":"tk-intl","meta":{"uid":"svc-intl"}}"#),
            ),
        ] {
            let (platform, account_id) = iid.split_once(':').unwrap();
            repo::upsert_identity(
                &db,
                &AccountIdentity {
                    iid: iid.into(),
                    platform: platform.into(),
                    platform_label: "WorkBuddy".into(),
                    account_id: account_id.into(),
                    name: "测试账号".into(),
                    requires_checkin: true,
                    ..Default::default()
                },
                0,
            )
            .unwrap();
            if let Some(secret) = secret {
                repo::set_secret(&db, iid, secret.as_bytes(), None).unwrap();
            }
        }
        // 探测回「没有 quota」：不产额度行，也就不会去推账号行（那要读本机客户端登录态）
        let http = Arc::new(MockHttp::new());
        http.on(CHAT_CN, 200, r#"data: {"choices":[],"usage":null}"#);
        http.on(CHAT_INTL, 200, r#"data: {"choices":[],"usage":null}"#);
        let clock = Arc::new(crate::app::clock::FakeClock::at(
            "2026-12-05T10:00:00+08:00",
        ));
        let service = Service::new(db.clone(), http.clone(), clock);
        let rows = repo::list(&db).unwrap();
        assert_eq!(
            rows.iter().filter(|row| row.has_secret).count(),
            3,
            "夹具：三个账号有凭据"
        );

        let cn = service
            .refresh_model_quota_batch(&rows, Edition::Cn, "t-svc")
            .await;
        assert_eq!(probed_iids(&cn), ["workbuddy:svc-cn"]);
        assert_eq!(cn.skipped, ["workbuddy:svc-nouid", "workbuddy:svc-nosec"]);
        assert_eq!(http.call_count(CHAT_CN), 1, "国内版账号只探测 Hy4 一档");
        assert_eq!(http.call_count(CHAT_INTL), 0);

        let intl = service
            .refresh_model_quota_batch(&rows, Edition::Intl, "t-svc")
            .await;
        assert_eq!(probed_iids(&intl), ["workbuddy:svc-intl@intl"]);
        assert!(intl.skipped.is_empty());
        assert_eq!(http.call_count(CHAT_INTL), 2, "国际版账号两档各打一发国际版端点");
        assert_eq!(http.call_count(CHAT_CN), 1, "国内版账号不在这一批里，只探 Hy4 一档");
        assert_eq!(intl.report().message, "1 个账号：成功 1 · 失败 0 · 跳过 0");
    }
}
