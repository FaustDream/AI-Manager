//! ZCode 活动资格：上报激活事件、查可领套餐、提交领取、到点自动领取。
//!
//! 官方客户端领活动之前会先上报两条埋点（`app_launch` / `app_daily_active`），服务端据此
//! 认定「这是个在用的客户端」才下发资格——不上报就查不到可领套餐。服务端对这条查询有
//! 60 秒冷却，账号之间还要隔 5 秒：节奏照官方客户端来，快了只会换来一串限流。
//!
//! 领取本身要带阿里云验证码参数，验证码只能在浏览器里跑（官方 SDK），所以这一段拆成
//! 两步：后端把「哪个账号领哪个套餐」推给界面（`zcode:captcha`），界面完成验证后带着
//! 参数调 `run_claim`。

use crate::app::accounts::credential::Credential;
use crate::app::accounts::AccountView;
use crate::app::checkin::store::{self as ledger, CreditClaim};
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::log::{self, Item, Outcome};
use crate::app::net::{Http, HttpRequest};
use crate::app::providers::zclaim::{self, ClaimOutcome, ClaimPlan};
use crate::app::providers::zcode::{request_id, ZCodeProvider, APP_VERSION};
use crate::app::timeutil::now_ms;
use crate::app::zcode::identity;
use crate::app::zcode::store;
use crate::app::zcode::types::{ZcodeCaptchaConfig, ZcodeCaptchaRequest, ZcodeEligibility};
use crate::app::{accounts, events, progress};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVENT_URL: &str = "https://zcode.z.ai/api/v1/event/report";
const CLIENT_CONFIGS_URL: &str = "https://zcode.z.ai/api/v1/client/configs";
const ACTIVATION_EVENTS: [&str; 2] = ["app_launch", "app_daily_active"];

/// 活动资格查询的冷却。服务端就是按这个节奏放行的，客户端自己先挡一道，
/// 省得每次都拿一串限流码去试。
const COOLDOWN_MS: i64 = 60_000;
/// 账号之间的间隔。
const ACCOUNT_GAP: Duration = Duration::from_millis(5_000);
/// 一次验证码请求的截止时长：过了这个点界面不再提交，后端也不再认。
const CAPTCHA_REQUEST_MS: i64 = 180_000;
/// 自动领取一轮之后给账号自己的冷却：没有可领的也没必要几分钟后再问一遍。
const AUTO_COOLDOWN_MS: i64 = 600_000;
/// 服务端配置取不到时沿用的验证码参数（region, prefix, sceneId）。
const DEFAULT_CAPTCHA: (&str, &str, &str) = ("cn", "no8xfe", "11xygtvd");

/// 上次查询活动资格的时刻 → `zcode.preview_at:<iid>`
const KV_PREVIEW_AT: &str = "zcode.preview_at:";
/// 自动领取冷却到期时刻 → `zcode.claim_cool:<iid>`
const KV_CLAIM_COOL: &str = "zcode.claim_cool:";
/// 服务端说「这个号下次什么时候才能领」（领取返回 1005）→ `zcode.next_claim_at:<iid>`
pub const KV_NEXT_CLAIM: &str = "zcode.next_claim_at:";
/// 等待界面完成验证的自动领取请求 → `zcode.captcha_pending:<iid>`（值是截止时刻）
const KV_CAPTCHA_PENDING: &str = "zcode.captcha_pending:";

/// `progress` 的动作名：界面上「刷新资格 2 / 5」按它归集。
const ACTION: &str = "zcode_eligibility";
const LOG_ACTION: &str = "zcode_refresh_eligibility";

// ------------------------------------------------------------------ 环境信息

/// 静默执行一条系统命令并取回 stdout（不弹控制台窗口）。
#[cfg(windows)]
fn capture(program: &str, args: &[&str]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new(program)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(not(windows))]
fn capture(_program: &str, _args: &[&str]) -> Option<String> {
    None
}

/// `tzutil /g` 给的是 Windows 时区名，换成 IANA 名；认不出就照实报 unknown。
fn local_timezone_name() -> String {
    let name = capture("tzutil.exe", &["/g"])
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    match name.as_str() {
        "China Standard Time" | "China Daylight Time" => "Asia/Shanghai",
        "Singapore Standard Time" => "Asia/Singapore",
        "Tokyo Standard Time" => "Asia/Tokyo",
        "UTC" => "UTC",
        _ => "unknown",
    }
    .to_string()
}

fn local_os_version() -> Option<String> {
    let text = capture(
        "reg.exe",
        &[
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion",
            "/v",
            "CurrentBuildNumber",
        ],
    )?;
    let build = text
        .lines()
        .find(|line| line.contains("CurrentBuildNumber"))?
        .rsplit(' ')
        .find(|token| !token.is_empty())?;
    Some(format!("10.0.{build}"))
}

// ------------------------------------------------------------------ 冷却

fn read_ms(db: &Db, key: &str) -> Option<i64> {
    db.kv_get(key)
        .ok()
        .flatten()
        .and_then(|text| text.trim().parse::<i64>().ok())
}

fn write_ms(db: &Db, key: &str, value: i64) {
    if let Err(e) = db.kv_set(key, &value.to_string()) {
        log::log(
            log::Level::Warn,
            "zcode",
            format!("写入冷却时刻失败（{key}）：{}", e.message),
        );
    }
}

fn seconds_left(until: i64, now: i64) -> i64 {
    // 向上取整：还剩 1 毫秒也算 1 秒
    ((until - now).max(0) + 999) / 1000
}

fn too_frequent(seconds: i64) -> AppError {
    AppError::new(
        ErrorKind::RateLimited,
        format!("操作太频繁，{seconds} 秒后可再次刷新"),
    )
}

/// 这个账号还要等多久才能再查活动资格；`None` = 现在就可以。
fn cooldown_left(db: &Db, iid: &str, now: i64) -> Option<i64> {
    read_ms(db, &format!("{KV_PREVIEW_AT}{iid}"))
        .map(|last| seconds_left(last + COOLDOWN_MS, now))
        .filter(|seconds| *seconds > 0)
}

/// 时刻还没到（冷却中）。
fn not_before(db: &Db, key: &str, now: i64) -> bool {
    read_ms(db, key).is_some_and(|until| until > now)
}

// ------------------------------------------------------------------ 激活与查询

fn timezone_name() -> String {
    static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CACHE.get_or_init(local_timezone_name).clone()
}

fn os_version() -> Option<String> {
    static CACHE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHE.get_or_init(local_os_version).clone()
}

fn activation_event_body(element: &str, user_id: &str, device_mid: &str) -> Value {
    json!({
        "event_id": request_id(),
        "client_timezone": timezone_name(),
        "client_language": "zh-CN",
        "element_name": element,
        "event_region": "app",
        "event_type": "view",
        "event_text": "",
        "event_extra_detail": {},
        "user_id": user_id,
        "screen_resolution": "2560x1440",
        "app_version": APP_VERSION,
        "device_os_category": std::env::consts::OS,
        "device_os_version": os_version().unwrap_or_default(),
        "device_mid": device_mid,
        "mac_id": "",
        "marketing_params": "{}",
    })
}

/// 上报两条激活事件。请求不带鉴权头（与官方客户端一致），只认业务码 0。
async fn report_activation(http: &dyn Http, user_id: &str, device_mid: &str) -> Result<()> {
    for element in ACTIVATION_EVENTS {
        let body = activation_event_body(element, user_id, device_mid);
        let resp = http
            .send(HttpRequest::post(EVENT_URL).json_body(&body))
            .await
            .map_err(|e| {
                AppError::new(
                    ErrorKind::Provider,
                    format!("活动资格激活上报失败：{}", e.message),
                )
            })?;
        if resp.status >= 400 {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("活动资格激活上报返回 HTTP {}", resp.status),
            ));
        }
        let data: Value = serde_json::from_str(&resp.body).unwrap_or(Value::Null);
        let code = data.get("code").and_then(Value::as_i64).unwrap_or(-1);
        if code != 0 {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("活动资格激活被拒绝（code {code}）"),
            ));
        }
    }
    Ok(())
}

/// 服务端限流时还剩多少秒：回包里给了就用它的，没给按 60 秒冷却算。
fn retry_seconds(data: &Value) -> i64 {
    let node = data.get("data").unwrap_or(data);
    for key in [
        "retry_after",
        "retryAfter",
        "remaining",
        "remain",
        "cooldown",
        "ttl",
    ] {
        if let Some(seconds) = node.get(key).and_then(Value::as_i64).filter(|s| *s > 0) {
            return seconds;
        }
    }
    let message = data
        .get("msg")
        .or_else(|| data.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    // 「请 42 秒后再试」：只认紧跟在「秒」前面的那个数
    message
        .find('秒')
        .and_then(|index| {
            let digits: String = message[..index]
                .chars()
                .rev()
                // 数字和「秒」之间通常隔一个空格：先越过空白再取数
                .skip_while(|c| c.is_whitespace())
                .take_while(char::is_ascii_digit)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            digits.parse::<i64>().ok()
        })
        .filter(|seconds| *seconds > 0)
        .unwrap_or(COOLDOWN_MS / 1000)
}

/// 查可领套餐（`billing/preview`）。限流与鉴权失败各自映射成统一错误的对应类别，
/// 调用方据此决定「等一会儿再试」还是「重新授权」。
async fn preview(http: &dyn Http, cred: &Credential) -> Result<Vec<ClaimPlan>> {
    let token = ZCodeProvider::candidate_tokens(cred)
        .first()
        .cloned()
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::Provider,
                "没有可用的登录凭据，请先保存该账号的登录",
            )
        })?;
    let headers = ZCodeProvider::zai_headers(cred, &token, cred.meta_str("device_mid"));
    let resp = http
        .send(HttpRequest::get(zclaim::preview_url(APP_VERSION)).headers(&headers))
        .await
        .map_err(|e| {
            AppError::new(
                ErrorKind::Provider,
                format!("活动预览请求失败：{}", e.message),
            )
        })?;
    let data = resp.json().unwrap_or(Value::Null);
    let code = data.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if resp.status == 429 || matches!(code, 3002 | 3008 | 3009 | 3010) {
        return Err(too_frequent(retry_seconds(&data)));
    }
    if resp.status == 401 || resp.status == 403 || matches!(code, 401 | 1006) {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "登录态已失效，请重新授权该账号",
        ));
    }
    if resp.status >= 400 {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("活动预览返回 HTTP {}", resp.status),
        ));
    }
    if code != 0 && code != 200 {
        return Err(AppError::new(
            ErrorKind::Provider,
            zclaim::failure_message(code, &data),
        ));
    }
    Ok(zclaim::plans_of_response(&data))
}

/// 一个账号的资格探测结论：激活事件上报成功与否（尽力而为，失败不挡查询）+ 可领套餐。
struct Probe {
    activated: bool,
    activation_error: Option<String>,
    plans: Result<Vec<ClaimPlan>>,
}

async fn probe(http: &dyn Http, cred: &Credential) -> Probe {
    let mid = cred.meta_str("device_mid").unwrap_or_default();
    let mut activated = false;
    let mut activation_error = None;
    if let Some(user_id) = cred
        .meta_json("credentials")
        .and_then(identity::user_info_id)
    {
        match report_activation(http, &user_id, mid).await {
            Ok(()) => activated = true,
            Err(e) => activation_error = Some(e.message),
        }
    }
    Probe {
        activated,
        activation_error,
        plans: preview(http, cred).await,
    }
}

fn eligibility(
    row: &AccountView,
    plans: Vec<ClaimPlan>,
    activated: bool,
    error: Option<String>,
) -> ZcodeEligibility {
    ZcodeEligibility {
        iid: row.iid.clone(),
        name: row.display_name(),
        plans,
        activated,
        error,
    }
}

/// 把探测结论整理成界面要的结果与日志用的成败。
fn conclude(row: &AccountView, probe: Probe) -> (ZcodeEligibility, Outcome) {
    match probe.plans {
        Ok(plans) => {
            // 资格没激活成功时查到的「无可领」不可信：不拿它盖掉上一次的结果
            let empty_without_activation = !probe.activated && plans.is_empty();
            let error = if empty_without_activation {
                Some(
                    probe
                        .activation_error
                        .unwrap_or_else(|| "活动资格未激活".to_string()),
                )
            } else {
                None
            };
            let outcome = if probe.activated && error.is_none() {
                Outcome::Ok
            } else {
                Outcome::Partial
            };
            (eligibility(row, plans, probe.activated, error), outcome)
        }
        Err(e) => {
            let outcome = if e.kind.is_transient() {
                Outcome::Retry
            } else {
                Outcome::Fail
            };
            (
                eligibility(row, Vec::new(), probe.activated, Some(e.message)),
                outcome,
            )
        }
    }
}

/// 「刷新资格」：对一批账号逐个上报激活并查可领套餐。
///
/// 冷却中的账号不重复打接口，结果里带上「还要等多少秒」；全部都在冷却时整体返回限流错误。
/// 逐账号顺序处理、账号间隔 5 秒，每做完一个推一次 `zcode:eligibility`。
pub async fn refresh_eligibility(
    db: Arc<Db>,
    http: Arc<dyn Http>,
    iids: Option<&[String]>,
) -> Result<Vec<ZcodeEligibility>> {
    let rows = {
        let db = db.clone();
        let wanted = iids.map(<[String]>::to_vec);
        // blocking 的返回是两层 Result：外层是任务本身的故障，内层才是取账号的结论
        crate::app::runtime::blocking(move || store::visible_targets(&db, wanted.as_deref(), false))
            .await??
    };
    refresh_with(db, http, rows, ACCOUNT_GAP).await
}

async fn refresh_with(
    db: Arc<Db>,
    http: Arc<dyn Http>,
    rows: Vec<AccountView>,
    gap: Duration,
) -> Result<Vec<ZcodeEligibility>> {
    let started = Instant::now();
    let now = now_ms();
    let mut done: Vec<ZcodeEligibility> = Vec::new();
    let mut pending: Vec<AccountView> = Vec::new();
    let mut shortest: Option<i64> = None;
    // 之后还要按传入顺序给结果排序，所以只借用、不拿走 rows
    for row in &rows {
        match cooldown_left(&db, &row.iid, now) {
            Some(seconds) => {
                shortest = Some(shortest.map_or(seconds, |left| left.min(seconds)));
                done.push(eligibility(
                    row,
                    Vec::new(),
                    false,
                    Some(too_frequent(seconds).message),
                ));
            }
            None => pending.push(row.clone()),
        }
    }
    if pending.is_empty() {
        return match shortest {
            Some(seconds) => Err(too_frequent(seconds)),
            None => Ok(done),
        };
    }

    let batch = crate::app::model_quota::batch_id();
    progress::start(ACTION, &batch, pending.len());
    for (index, row) in pending.iter().enumerate() {
        if index > 0 {
            tokio::time::sleep(gap).await;
        }
        let item_started = Instant::now();
        let probe = match accounts::load_credential(db.clone(), &row.iid).await {
            Ok((_, cred)) => probe(http.as_ref(), &cred).await,
            Err(e) => Probe {
                activated: false,
                activation_error: None,
                plans: Err(e),
            },
        };
        // 查过一次就记时刻：成功失败都占这 60 秒，免得失败后被立刻反复点
        write_ms(&db, &format!("{KV_PREVIEW_AT}{}", row.iid), now);
        let (item, outcome) = conclude(row, probe);
        log::item(
            Item::new("刷新 ZCode 活动资格", &item.name, outcome)
                .reason(match (&item.error, item.plans.len()) {
                    (Some(message), _) => message.clone(),
                    (None, 0) => "没有可领的活动".to_string(),
                    (None, count) => format!("{count} 个可领套餐"),
                })
                .batch(&batch)
                .ms(item_started.elapsed().as_millis() as u64),
        );
        progress::tick(
            ACTION,
            &batch,
            if item.error.is_some() { "fail" } else { "ok" },
        );
        events::emit("zcode:eligibility", &item);
        done.push(item);
    }
    progress::end(ACTION, &batch);
    // 结果按传入顺序回去：冷却的账号排在前面处理，不能让它们在结果里抢到别人前面
    done.sort_by_key(|item| rows.iter().position(|row| row.iid == item.iid));
    let failed = done.iter().filter(|item| item.error.is_some()).count();
    log::action(
        LOG_ACTION,
        "user",
        failed == 0,
        started.elapsed().as_millis() as u64,
        format!(
            "刷新 ZCode 活动资格：{} 个账号，{} 个有可领套餐，{} 个异常",
            done.len(),
            done.iter().filter(|item| !item.plans.is_empty()).count(),
            failed
        ),
    );
    Ok(done)
}

// ------------------------------------------------------------------ 领取

fn default_captcha_config(enabled: bool) -> ZcodeCaptchaConfig {
    ZcodeCaptchaConfig {
        enabled,
        region: DEFAULT_CAPTCHA.0.to_string(),
        prefix: DEFAULT_CAPTCHA.1.to_string(),
        scene_id: DEFAULT_CAPTCHA.2.to_string(),
    }
}

fn parse_captcha_config(data: &Value) -> ZcodeCaptchaConfig {
    if data.get("code").and_then(Value::as_i64) != Some(0) {
        return default_captcha_config(true);
    }
    let node = data
        .pointer("/data/configs/captcha")
        .cloned()
        .unwrap_or(Value::Null);
    let text = |key: &str| {
        node.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    ZcodeCaptchaConfig {
        enabled: node
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        region: text("region"),
        prefix: text("prefix"),
        scene_id: text("sceneId"),
    }
}

/// 验证码配置：取自官方客户端配置；取不到或残缺就回落默认值（默认需要验证）。
pub async fn captcha_config(http: &dyn Http) -> ZcodeCaptchaConfig {
    let req = HttpRequest::get(CLIENT_CONFIGS_URL).headers(&ZCodeProvider::zai_headers(
        &Credential::default(),
        "",
        None,
    ));
    let fetched = match http.send(req).await {
        Ok(resp) if resp.status < 400 => serde_json::from_str::<Value>(&resp.body)
            .ok()
            .map(|data| parse_captcha_config(&data)),
        _ => None,
    };
    match fetched {
        Some(config) if !config.prefix.is_empty() && !config.scene_id.is_empty() => config,
        Some(config) if !config.enabled => config,
        _ => default_captcha_config(true),
    }
}

/// 提交一次领取。验证码参数由界面完成安全验证后传上来；服务端配置说不需要验证时可以不带。
/// 自动领取的请求过了截止时刻不再提交——那一次领取已经作废，重新发起比拿旧参数去撞墙可靠。
pub async fn run_claim(
    db: Arc<Db>,
    http: &dyn Http,
    iid: &str,
    plan_id: &str,
    captcha_param: Option<&str>,
    captcha_region: Option<&str>,
    auto: bool,
) -> Result<ClaimOutcome> {
    let param = captcha_param.unwrap_or_default().trim().to_string();
    if param.is_empty() && captcha_config(http).await.enabled {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "需要先完成安全验证才能领取",
        ));
    }
    if auto {
        let key = format!("{KV_CAPTCHA_PENDING}{iid}");
        let fresh = read_ms(&db, &key).is_some_and(|until| until >= now_ms());
        let _ = db.kv_delete(&key);
        if !fresh {
            return Err(AppError::new(
                ErrorKind::Invalid,
                "这次自动领取请求已过期，请手动领取",
            ));
        }
    }
    let (view, cred) = accounts::load_credential(db.clone(), iid).await?;
    let region = captcha_region
        .map(str::trim)
        .filter(|region| !region.is_empty())
        .unwrap_or(DEFAULT_CAPTCHA.0);
    let outcome = match zclaim::submit_with_captcha(
        &cred,
        http,
        cred.meta_str("device_mid"),
        plan_id,
        &param,
        region,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(rejected) => {
            if let Some(next_at) = rejected.next_at_ms {
                write_ms(&db, &format!("{KV_NEXT_CLAIM}{iid}"), next_at);
            }
            return Err(rejected.error);
        }
    };
    let name = if outcome.name.is_empty() {
        plan_id.to_string()
    } else {
        outcome.name.clone()
    };
    ledger::record_claim(
        db.clone(),
        iid,
        CreditClaim {
            event_key: format!(
                "activity:{plan_id}:{}:{}",
                outcome.effective_at, outcome.ends_at
            ),
            source: "activity".into(),
            amount: None,
            description: name.clone(),
            claimed_at: now_ms(),
        },
    )
    .await;
    log::action(
        "zcode_claim",
        if auto { "schedule" } else { "user" },
        true,
        0,
        format!("ZCode 活动领取成功（{}）：{name}", view.display_name()),
    );
    Ok(outcome)
}

// ------------------------------------------------------------------ 自动领取

/// 到点的账号：可见、启用、有凭据，领取的功能开关开着，且不在任何一种冷却里。
fn due_accounts(db: &Db, now: i64) -> Result<Vec<AccountView>> {
    let gates = crate::app::accounts::feature_gates::view(db)?;
    if !crate::app::accounts::feature_gates::platform_on(&gates, "zcode", "claim") {
        return Ok(Vec::new());
    }
    Ok(store::visible_targets(db, None, true)?
        .into_iter()
        .filter(|row| crate::app::accounts::feature_gates::account_on(&gates, &row.iid, "claim"))
        .filter(|row| {
            [KV_NEXT_CLAIM, KV_CLAIM_COOL]
                .iter()
                .all(|prefix| !not_before(db, &format!("{prefix}{}", row.iid), now))
        })
        .collect())
}

/// 自动领取一轮：到点的账号逐个上报激活并查可领套餐，取第一个可领的推给界面做验证。
/// 返回给人看的汇总行（「谁需要完成安全验证」），没有到点的账号返回 `None`。
pub async fn auto_claim_round(db: Arc<Db>, http: Arc<dyn Http>) -> Option<String> {
    let now = now_ms();
    let due = {
        let db = db.clone();
        // 两层 Result 都按「这一轮没有到点的账号」处理：自动领取读不到名单不该把整轮调度带崩
        crate::app::runtime::blocking(move || due_accounts(&db, now))
            .await
            .ok()?
            .ok()?
    };
    if due.is_empty() {
        return None;
    }
    let batch = crate::app::model_quota::batch_id();
    progress::start(ACTION, &batch, due.len());
    let mut waiting: Vec<String> = Vec::new();
    for (index, row) in due.iter().enumerate() {
        if index > 0 {
            tokio::time::sleep(ACCOUNT_GAP).await;
        }
        let item_started = Instant::now();
        // 无论结果如何都进 10 分钟冷却：有可领的在验证完成前不该再问一遍，没有的更不用
        write_ms(
            &db,
            &format!("{KV_CLAIM_COOL}{}", row.iid),
            now + AUTO_COOLDOWN_MS,
        );
        let plans = match accounts::load_credential(db.clone(), &row.iid).await {
            Ok((_, cred)) => probe(http.as_ref(), &cred).await.plans,
            Err(e) => Err(e),
        };
        let name = row.display_name();
        let (label, outcome) = match plans {
            Ok(plans) if !plans.is_empty() => {
                let plan = &plans[0];
                let expires_at = now_ms() + CAPTCHA_REQUEST_MS;
                write_ms(&db, &format!("{KV_CAPTCHA_PENDING}{}", row.iid), expires_at);
                events::emit(
                    "zcode:captcha",
                    ZcodeCaptchaRequest {
                        iid: row.iid.clone(),
                        plan_id: plan.plan_id.clone(),
                        plan_name: plan.name.clone(),
                        account_name: name.clone(),
                        auto: true,
                        expires_at,
                    },
                );
                // 这 60 秒的查询冷却同样生效：手动点「刷新资格」不必再撞一次
                write_ms(&db, &format!("{KV_PREVIEW_AT}{}", row.iid), now);
                let shown = if plan.name.is_empty() {
                    &plan.plan_id
                } else {
                    &plan.name
                };
                waiting.push(format!("{name}（{shown}）"));
                (format!("可领 {shown}，已请界面完成安全验证"), Outcome::Ok)
            }
            Ok(_) => ("没有可领的活动".to_string(), Outcome::Ok),
            Err(e) => {
                // 登录失效不是等一等就好的：这个号这一轮自动领取到此为止
                if matches!(e.kind, ErrorKind::AuthExpired) {
                    write_ms(
                        &db,
                        &format!("{KV_NEXT_CLAIM}{}", row.iid),
                        now + AUTO_COOLDOWN_MS,
                    );
                }
                let outcome = if e.kind.is_transient() {
                    Outcome::Retry
                } else {
                    Outcome::Fail
                };
                (e.message, outcome)
            }
        };
        log::item(
            Item::new("ZCode 自动领取", &name, outcome)
                .reason(label)
                .batch(&batch)
                .ms(item_started.elapsed().as_millis() as u64),
        );
        progress::tick(ACTION, &batch, "ok");
    }
    progress::end(ACTION, &batch);
    if waiting.is_empty() {
        return None;
    }
    Some(format!("需要完成安全验证：{}", waiting.join("、")))
}

/// 哪些账号此刻到点（不做任何网络请求；定时轮与诊断共用这一份判据）。
pub fn due_at(db: &Db, now: i64) -> Result<Vec<String>> {
    Ok(due_accounts(db, now)?
        .into_iter()
        .map(|row| row.iid)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::accounts::AccountIdentity;
    use crate::app::net::MockHttp;

    const JWT: &str = "jwt-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const UID: &str = "1970000000000";
    const PREVIEW_URL: &str = "https://zcode.z.ai/api/v1/zcode-plan/billing/preview";
    const PLANS_OK: &str = r#"{"code":200,"data":{"plans":[
        {"plan_id":"gift","name":"周末礼包","priority":3,"entitlements":[
            {"meter":"model_usage","unit_type":"token","show_name":"GLM-5.3","grant_units":100000000,"period":"one_time","effective_at":1770000000}
        ]}
    ]}}"#;

    struct Fixture {
        /// 只为让临时数据目录活到用例结束
        _dir: tempfile::TempDir,
        db: Arc<Db>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Arc::new(Db::open_at(&dir.path().join("app.db")).unwrap());
            Self { _dir: dir, db }
        }

        /// 往账号库里放一个带凭据的 ZCode 账号。
        fn seed(&self, iid: &str, name: &str, enabled: bool) {
            let mut credential = Credential {
                token: JWT.into(),
                ..Default::default()
            };
            credential.put("credentials", json!({
                "oauth:active_provider": "bigmodel",
                "zcodejwttoken": JWT,
                "oauth:bigmodel:user_info": json!({ "id": UID, "displayName": name }).to_string(),
            }));
            credential.put("device_mid", "mid-for-tests");
            crate::app::accounts::repo::save_scanned(
                &self.db,
                &AccountIdentity {
                    iid: iid.into(),
                    platform: "zcode".into(),
                    platform_label: "ZCode".into(),
                    account_id: iid.split_once(':').unwrap().1.into(),
                    name: name.into(),
                    requires_checkin: false,
                    has_secret: true,
                    ..Default::default()
                },
                &credential.to_bytes().unwrap(),
                1,
                |_, _| false,
            )
            .unwrap();
            crate::app::accounts::repo::set_enabled(&self.db, iid, enabled).unwrap();
        }

        fn set_ms(&self, key: &str, value: i64) {
            self.db.kv_set(key, &value.to_string()).unwrap();
        }
    }

    fn routes_ok(http: &MockHttp) {
        http.on(EVENT_URL, 200, r#"{"code":0}"#);
        http.on(
            &format!("{PREVIEW_URL}?app_version={APP_VERSION}&platform=win32-x64"),
            200,
            PLANS_OK,
        );
    }

    fn preview_route() -> String {
        format!("{PREVIEW_URL}?app_version={APP_VERSION}&platform=win32-x64")
    }

    fn row(iid: &str, name: &str) -> AccountView {
        AccountView::new(
            AccountIdentity {
                iid: iid.into(),
                platform: "zcode".into(),
                account_id: iid.split_once(':').unwrap().1.into(),
                name: name.into(),
                has_secret: true,
                requires_checkin: false,
                ..Default::default()
            },
            0,
        )
    }

    #[test]
    fn retry_seconds_reads_the_server_hint_or_falls_back_to_the_cooldown() {
        assert_eq!(
            retry_seconds(&json!({ "code": 3002, "data": { "retry_after": 42 } })),
            42
        );
        assert_eq!(
            retry_seconds(&json!({ "code": 3002, "msg": "请等 17 秒后再试" })),
            17
        );
        assert_eq!(
            retry_seconds(&json!({ "code": 3002, "msg": "请求过于频繁" })),
            60
        );
        assert_eq!(
            retry_seconds(&json!({ "code": 3002, "msg": "code 3002 不是秒数" })),
            60,
            "不是「N 秒」里的数字不认"
        );
    }

    #[test]
    fn captcha_config_falls_back_to_the_default_when_unavailable() {
        let disabled = parse_captcha_config(&json!({
            "code": 0,
            "data": { "configs": { "captcha": { "enabled": false } } },
        }));
        assert!(!disabled.enabled);

        let fresh = parse_captcha_config(&json!({
            "code": 0,
            "data": { "configs": { "captcha": { "enabled": true, "region": "sg", "prefix": "ppp", "sceneId": "sss" } } },
        }));
        assert_eq!(
            (
                fresh.enabled,
                fresh.region.as_str(),
                fresh.prefix.as_str(),
                fresh.scene_id.as_str()
            ),
            (true, "sg", "ppp", "sss")
        );
        assert_eq!(
            parse_captcha_config(&json!({ "code": 500 })).scene_id,
            DEFAULT_CAPTCHA.2
        );
    }

    /// 资格刷新：先上报两条激活事件再查套餐；全部在冷却时整体返回限流错误。
    #[tokio::test]
    async fn refresh_reports_activation_then_queries_and_honours_the_cooldown() {
        let fx = Fixture::new();
        fx.seed("zcode:7", "慎静", true);
        let http = Arc::new(MockHttp::new());
        routes_ok(&http);

        let list = refresh_with(
            fx.db.clone(),
            http.clone(),
            vec![row("zcode:7", "慎静")],
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(list.len(), 1);
        assert!(
            list[0].activated,
            "{}",
            list[0].error.clone().unwrap_or_default()
        );
        assert_eq!(list[0].plans.len(), 1);
        assert_eq!(list[0].plans[0].name, "周末礼包");
        assert_eq!(list[0].error, None);
        assert_eq!(
            http.call_count(EVENT_URL),
            2,
            "app_launch 与 app_daily_active 各一次"
        );
        let first = http.last_body(EVENT_URL).unwrap();
        let body: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(
            body["element_name"], "app_daily_active",
            "两条事件依次上报，最后一条是日活"
        );
        assert_eq!(body["user_id"], UID);
        assert_eq!(body["device_mid"], "mid-for-tests");
        assert_eq!(body["app_version"], APP_VERSION);
        assert_eq!(http.call_count(&preview_route()), 1);

        // 60 秒冷却内再点：不发请求，逐账号报「还要等多久」
        let again = refresh_with(
            fx.db.clone(),
            Arc::new(MockHttp::new()),
            vec![row("zcode:7", "慎静")],
            Duration::ZERO,
        )
        .await
        .unwrap_err();
        assert_eq!(again.kind, ErrorKind::RateLimited);
        assert_eq!(again.message, "操作太频繁，60 秒后可再次刷新");

        // 部分冷却：冷却的那个带原因，没冷却的照常刷新，结果按传入顺序
        fx.seed("zcode:8", "阿静", true);
        let http = MockHttp::new();
        routes_ok(&http);
        let list = refresh_with(
            fx.db.clone(),
            Arc::new(http),
            vec![row("zcode:7", "慎静"), row("zcode:8", "阿静")],
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(list[0].iid, "zcode:7");
        assert_eq!(
            list[0].error.as_deref(),
            Some("操作太频繁，60 秒后可再次刷新")
        );
        assert_eq!(list[1].iid, "zcode:8");
        assert!(list[1].activated);
        assert_eq!(list[1].plans.len(), 1);
    }

    /// 激活没成功时查到的「无可领」不可信：带上原因，界面不会拿它盖掉上一次的结果。
    #[tokio::test]
    async fn an_unactivated_account_with_no_plans_is_reported_as_not_activated() {
        let fx = Fixture::new();
        fx.seed("zcode:7", "慎静", true);
        let http = MockHttp::new();
        http.on(EVENT_URL, 500, "");
        http.on(&preview_route(), 200, r#"{"code":200,"data":{"plans":[]}}"#);
        let list = refresh_with(
            fx.db.clone(),
            Arc::new(http),
            vec![row("zcode:7", "慎静")],
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert!(!list[0].activated);
        assert_eq!(
            list[0].error.as_deref(),
            Some("活动资格激活上报返回 HTTP 500")
        );
        assert!(list[0].plans.is_empty());

        // 激活失败但套餐查到了：照常给出套餐，只标「未激活」
        let fx = Fixture::new();
        fx.seed("zcode:7", "慎静", true);
        let http = MockHttp::new();
        http.on(EVENT_URL, 500, "");
        http.on(&preview_route(), 200, PLANS_OK);
        let list = refresh_with(
            fx.db.clone(),
            Arc::new(http),
            vec![row("zcode:7", "慎静")],
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert!(!list[0].activated);
        assert_eq!(list[0].error, None);
        assert_eq!(list[0].plans.len(), 1);
    }

    #[tokio::test]
    async fn a_rate_limited_preview_is_classified_as_rate_limited() {
        let http = MockHttp::new();
        http.on(EVENT_URL, 200, r#"{"code":0}"#);
        http.on(
            &preview_route(),
            200,
            r#"{"code":3002,"msg":"请求过于频繁，请 12 秒后再试"}"#,
        );
        let mut cred = Credential::default();
        cred.put("credentials", json!({ "zcodejwttoken": JWT }));
        let err = preview(&http, &cred).await.unwrap_err();
        assert_eq!(err.kind, ErrorKind::RateLimited);
        assert_eq!(err.message, "操作太频繁，12 秒后可再次刷新");
    }

    /// 到点判据：可见、启用、有凭据、功能开关开着，且不在两种冷却里。
    #[test]
    fn due_accounts_respect_gates_cooldowns_and_enabled() {
        let fx = Fixture::new();
        let now = 1_800_000_000_000;
        fx.seed("zcode:a", "甲", true);
        fx.seed("zcode:b", "停用", false);
        fx.seed("zcode:c", "丙", true);
        fx.set_ms(&format!("{KV_NEXT_CLAIM}zcode:c"), now + 1);
        fx.set_ms(&format!("{KV_CLAIM_COOL}zcode:a"), now);
        assert_eq!(
            due_at(&fx.db, now).unwrap(),
            vec!["zcode:a".to_string()],
            "到点的冷却不算冷却"
        );

        crate::app::accounts::feature_gates::set_account(&fx.db, "zcode:a", "claim", false)
            .unwrap();
        assert!(
            due_at(&fx.db, now).unwrap().is_empty(),
            "账号开关关着的不领"
        );

        crate::app::accounts::feature_gates::set_platform(&fx.db, "zcode", "claim", false).unwrap();
        assert!(due_at(&fx.db, now).unwrap().is_empty());

        crate::app::accounts::feature_gates::set_platform(&fx.db, "zcode", "claim", true).unwrap();
        crate::app::accounts::feature_gates::set_account(&fx.db, "zcode:a", "claim", true).unwrap();
        fx.set_ms(&format!("{KV_NEXT_CLAIM}zcode:a"), now + 1);
        assert!(
            due_at(&fx.db, now).unwrap().is_empty(),
            "服务端说下次可领的时刻没到就不领"
        );
    }

    /// 自动领取一轮：到点的账号查到可领套餐就推验证请求并进入冷却；汇总行点名谁在等验证。
    #[tokio::test]
    async fn auto_claim_round_pushes_a_captcha_request_for_the_first_claimable_plan() {
        let fx = Fixture::new();
        fx.seed("zcode:7", "慎静", true);
        let http = Arc::new(MockHttp::new());
        routes_ok(&http);

        let line = auto_claim_round(fx.db.clone(), http.clone()).await.unwrap();
        assert_eq!(line, "需要完成安全验证：慎静（周末礼包）");
        assert_eq!(http.call_count(EVENT_URL), 2);
        let pending = read_ms(&fx.db, &format!("{KV_CAPTCHA_PENDING}zcode:7")).unwrap();
        assert!(pending > now_ms() && pending <= now_ms() + CAPTCHA_REQUEST_MS);
        assert!(
            due_at(&fx.db, now_ms()).unwrap().is_empty(),
            "这一轮过后进入 10 分钟冷却"
        );

        // 没有到点的账号：什么都不做
        assert_eq!(auto_claim_round(fx.db.clone(), http.clone()).await, None);
    }

    /// 领取：验证码参数带上；1005 把「下次可领」写进库；成功记一笔台账。
    #[tokio::test]
    async fn run_claim_submits_with_the_captcha_and_records_the_outcome() {
        let fx = Fixture::new();
        fx.seed("zcode:7", "慎静", true);
        fx.set_ms(&format!("{KV_PREVIEW_AT}zcode:7"), 0);
        let http = MockHttp::new();
        let claim_url = "https://zcode.z.ai/api/v1/zcode-plan/billing/claim";

        // 缺验证码参数：服务端默认要验证 → 拒绝
        http.on(CLIENT_CONFIGS_URL, 404, "");
        let err = run_claim(fx.db.clone(), &http, "zcode:7", "gift", None, None, false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert_eq!(http.call_count(claim_url), 0);

        // 模拟响应按注册顺序逐个出队：先把两份都排好——1005 一次，之后一直是成功
        http.on(
            claim_url,
            200,
            r#"{"code":1005,"msg":"领取过于频繁","data":{"plan":{"ends_at":1770000000}}}"#,
        );
        http.on(claim_url, 200, r#"{"code":200,"data":{"plan":{"name":"周末礼包","starts_at":1770000000,"ends_at":1770500000}}}"#);

        // 1005：服务端给了下次可领时刻（秒级）
        let err = run_claim(
            fx.db.clone(),
            &http,
            "zcode:7",
            "gift",
            Some("captcha-param"),
            Some("cn"),
            false,
        )
        .await
        .unwrap_err();
        assert!(err.message.starts_with("领取过于频繁"), "{}", err.message);
        assert_eq!(
            read_ms(&fx.db, &format!("{KV_NEXT_CLAIM}zcode:7")),
            Some(1_770_000_000_000),
            "秒级的 ends_at 换成毫秒存库"
        );
        assert_eq!(
            http.last_header(claim_url, "X-Aliyun-Captcha-Verify-Param")
                .as_deref(),
            Some("captcha-param")
        );

        // 成功：记台账
        let outcome = run_claim(
            fx.db.clone(),
            &http,
            "zcode:7",
            "gift",
            Some("captcha-param"),
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(outcome.name, "周末礼包");
        assert_eq!(outcome.effective_at, 1_770_000_000_000);
        assert_eq!(
            http.last_header(claim_url, "X-Aliyun-Captcha-Verify-Region")
                .as_deref(),
            Some("cn"),
            "没传地区用默认"
        );
        let rows = crate::app::accounts::repo::list(&fx.db).unwrap();
        assert_eq!(rows.len(), 1);
    }

    /// 自动领取的请求过了截止时刻就作废；没过期时正常提交并清掉标记。
    #[tokio::test]
    async fn an_expired_auto_claim_request_is_refused() {
        let fx = Fixture::new();
        fx.seed("zcode:7", "慎静", true);
        let http = MockHttp::new();
        let claim_url = "https://zcode.z.ai/api/v1/zcode-plan/billing/claim";
        http.on(claim_url, 200, r#"{"code":200,"data":{"plan":{"name":"周末礼包","starts_at":1770000000,"ends_at":1770500000}}}"#);

        let err = run_claim(
            fx.db.clone(),
            &http,
            "zcode:7",
            "gift",
            Some("p"),
            None,
            true,
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid, "没有在等的请求");
        assert_eq!(http.call_count(claim_url), 0);

        fx.set_ms(&format!("{KV_CAPTCHA_PENDING}zcode:7"), now_ms() - 1);
        let err = run_claim(
            fx.db.clone(),
            &http,
            "zcode:7",
            "gift",
            Some("p"),
            None,
            true,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("已过期"), "{}", err.message);

        fx.set_ms(&format!("{KV_CAPTCHA_PENDING}zcode:7"), now_ms() + 60_000);
        run_claim(
            fx.db.clone(),
            &http,
            "zcode:7",
            "gift",
            Some("p"),
            None,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            read_ms(&fx.db, &format!("{KV_CAPTCHA_PENDING}zcode:7")),
            None,
            "提交后清掉"
        );
        assert_eq!(http.call_count(claim_url), 1);
    }
}
