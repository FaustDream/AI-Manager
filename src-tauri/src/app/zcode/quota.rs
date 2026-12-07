//! ZCode 额度总览：每个套餐、每个模型的用量行。
//!
//! 官方客户端读额度走两条通道，各自认各自的令牌：
//!   - **Monitor**（`open.bigmodel.cn/api/monitor`）：coding-plan 的 apiKey，给 5 小时窗 / 周额度；
//!   - **ZaiBilling**（`zcode.z.ai/.../billing/balance`）：`zcodejwttoken` 或 start-plan 的 apiKey，
//!     给各模型的额度明细。
//!
//! 哪个令牌能走哪条通道由 `pick_channels` 按 config.json 的 provider 段与新代际标记决定；
//! 两条通道的结果合并成「套餐 → 额度条目」的平铺行。渠道选不出来或全失败时，退回候选令牌
//! 逐个试——宁可多打一次接口，也不要因为令牌排错位就显示「没有额度」。
//!
//! 读数存 kv `zcode_quota:<iid>`，挂在账号行的 `zcode_quota` 上；批量刷新走 `progress`，
//! 逐账号推 `zcode:quota`。

use crate::app::accounts::{self, AccountView};
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::log::{self, Item, Outcome};
use crate::app::model_quota::{batch_id, QuotaBatchReport};
use crate::app::net::{Http, HttpRequest};
use crate::app::providers::zcode::{
    self as zcode_provider, ZCodeProvider, APP_VERSION, BALANCE_URL, LIMIT_URL, SUBSCRIPTION_URL,
};
use crate::app::zcode::types::{ZcodePlanQuota, ZcodeQuotaEvent, ZcodeQuotaOverview};
use crate::app::{events, progress};
use chrono::TimeZone;
use serde_json::Value;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KV_PREFIX: &str = "zcode_quota:";
/// `progress` 的动作名：界面上「刷新中 3 / 8」按它归集。
const ACTION: &str = "zcode_quota";
const LOG_ACTION: &str = "zcode_quota_refresh";

/// 一条通道及其令牌。排在前面的先试。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Channel {
    Monitor(String),
    ZaiBilling(String),
}

// ------------------------------------------------------------------ 令牌挑选

fn looks_like_token(value: &str) -> bool {
    value.trim().len() > 20
}

fn plain(creds: &Value, key: &str) -> Option<String> {
    creds.get(key)?.as_str().and_then(zcode_provider::decrypt)
}

/// 新代际客户端把 coding-plan 的 apiKey 放进 credentials.json，不再放 config.json。
fn coding_plan_keys_from_creds(creds: &Value) -> Vec<String> {
    let Some(map) = creds.as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter(|(key, _)| {
            key.starts_with("account-provider:")
                && key.ends_with(":api-key")
                && key.contains("coding-plan")
        })
        .filter_map(|(key, value)| value.as_str().and_then(|_| plain(creds, key)))
        .filter(|key| looks_like_token(key))
        .fold(Vec::new(), |mut out, key| {
            if !out.contains(&key) {
                out.push(key);
            }
            out
        })
}

/// config.json 的 provider 段，启用的排前面（稳定排序：同组内保持文件顺序）。
fn ordered_providers(config: Option<&Value>) -> Vec<(&String, &Value)> {
    let mut ordered: Vec<(&String, &Value)> = config
        .and_then(|c| c.get("provider"))
        .and_then(|p| p.as_object())
        .map(|p| p.iter().collect())
        .unwrap_or_default();
    ordered.sort_by_key(|(_, p)| !p.get("enabled").and_then(|e| e.as_bool()).unwrap_or(false));
    ordered
}

fn provider_key(p: &Value) -> Option<String> {
    let key = p.pointer("/options/apiKey")?.as_str()?;
    (!key.starts_with("enc:") && looks_like_token(key)).then(|| key.to_string())
}

fn coding_plan_api_keys(config: Option<&Value>) -> Vec<String> {
    ordered_providers(config)
        .into_iter()
        .filter(|(id, _)| id.contains("coding-plan"))
        .filter_map(|(_, p)| provider_key(p))
        .fold(Vec::new(), |mut out, key| {
            if !out.contains(&key) {
                out.push(key);
            }
            out
        })
}

/// 余额通道用的令牌：非智谱族优先 JWT；智谱族用 start-plan 条目里写死的 JWT / apiKey。
fn zai_billing_token(creds: &Value, config: Option<&Value>) -> Option<String> {
    let jwt = plain(creds, "zcodejwttoken");
    let active = plain(creds, "oauth:active_provider");
    let use_jwt = if active.as_deref() != Some("bigmodel") {
        jwt.is_some()
    } else {
        false
    };
    if use_jwt {
        return jwt;
    }
    ordered_providers(config)
        .into_iter()
        .filter(|(id, _)| id.contains("start-plan"))
        .find_map(|(_, p)| provider_key(p))
}

fn pick_channels(creds: &Value, config: Option<&Value>, new_gen: bool) -> Vec<Channel> {
    let mut channels: Vec<Channel> = Vec::new();
    let monitor = |channels: &mut Vec<Channel>, key: String| {
        if !channels.contains(&Channel::Monitor(key.clone())) {
            channels.push(Channel::Monitor(key));
        }
    };
    let billing = |channels: &mut Vec<Channel>, token: String| {
        if !channels.contains(&Channel::ZaiBilling(token.clone())) {
            channels.push(Channel::ZaiBilling(token));
        }
    };

    if new_gen {
        for key in coding_plan_keys_from_creds(creds) {
            monitor(&mut channels, key);
        }
        if let Some(token) = zai_billing_token(creds, config) {
            billing(&mut channels, token);
        }
    }
    for (id, p) in ordered_providers(config) {
        let key = provider_key(p);
        if id.contains("start-plan") {
            let jwt = plain(creds, "zcodejwttoken");
            let active = plain(creds, "oauth:active_provider");
            let use_jwt = if id.starts_with("builtin:zai") {
                jwt.is_some()
            } else {
                jwt.is_some() && active.as_deref() == Some("bigmodel")
            };
            let token = if use_jwt { jwt } else { None }.or(key);
            if let Some(token) = token {
                billing(&mut channels, token);
            }
        } else if id.contains("coding-plan") {
            if let Some(key) = key {
                monitor(&mut channels, key);
            }
        }
    }
    if !new_gen {
        for key in coding_plan_keys_from_creds(creds) {
            monitor(&mut channels, key);
        }
    }
    channels
}

/// 兜底候选令牌（渠道选不出来或全失败时逐个试）：JWT → 当前族的 access token → 其余族。
fn candidate_tokens(creds: &Value, config: Option<&Value>, new_gen: bool) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let add = |plain: Option<String>, tokens: &mut Vec<String>| {
        if let Some(plain) = plain {
            if looks_like_token(&plain) && !tokens.contains(&plain) {
                tokens.push(plain);
            }
        }
    };
    let creds_keys = coding_plan_keys_from_creds(creds);
    if new_gen {
        for key in &creds_keys {
            add(Some(key.clone()), &mut tokens);
        }
    }
    for key in coding_plan_api_keys(config) {
        if !tokens.contains(&key) {
            tokens.push(key);
        }
    }
    let active = plain(creds, "oauth:active_provider").unwrap_or_else(|| "zai".to_string());
    add(plain(creds, "zcodejwttoken"), &mut tokens);
    for key in [
        format!("oauth:{active}:access_token"),
        "oauth:bigmodel:access_token".to_string(),
        "oauth:zai:access_token".to_string(),
        "oauth:zai_cn:access_token".to_string(),
    ] {
        add(plain(creds, &key), &mut tokens);
    }
    if !new_gen {
        for key in creds_keys {
            add(Some(key), &mut tokens);
        }
    }
    tokens
}

// ------------------------------------------------------------------ HTTP

fn headers_for(
    cred: &crate::app::accounts::credential::Credential,
    token: &str,
    mid: Option<&str>,
    zai: bool,
) -> Vec<(String, String)> {
    if zai {
        ZCodeProvider::zai_headers(cred, token, mid)
    } else {
        ZCodeProvider::bigmodel_headers(cred, token)
    }
}

/// GET + JSON，429 退避重试。401/403 是「令牌被拒」而不是平台故障，映射成 AuthExpired。
async fn get_json(http: &dyn Http, url: &str, headers: &[(String, String)]) -> Result<Value> {
    let mut last = String::new();
    for delay in [0u64, 500, 1500, 4000] {
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        let resp = match http.send(HttpRequest::get(url).headers(headers)).await {
            Ok(resp) => resp,
            Err(e) => {
                return Err(AppError::new(
                    ErrorKind::Provider,
                    format!("网络错误：{}", e.message),
                ))
            }
        };
        if resp.status == 429 {
            last = "额度接口限流（HTTP 429）".to_string();
            continue;
        }
        if resp.status == 401 || resp.status == 403 {
            return Err(AppError::new(
                ErrorKind::AuthExpired,
                format!("登录态已失效（HTTP {}）", resp.status),
            ));
        }
        if resp.status >= 400 {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("额度接口返回 HTTP {}", resp.status),
            ));
        }
        return resp.json();
    }
    Err(AppError::new(ErrorKind::RateLimited, last))
}

fn business_ok(data: &Value) -> bool {
    let code = data.get("code").and_then(|c| c.as_i64());
    (code.is_none() || code == Some(200) || code == Some(0))
        && data.get("success").and_then(|s| s.as_bool()) != Some(false)
}

fn biz_code(data: &Value) -> i64 {
    data.get("code").and_then(|c| c.as_i64()).unwrap_or(0)
}

fn error_text(data: &Value) -> String {
    ["msg", "message", "error"]
        .iter()
        .find_map(|key| data.get(*key).and_then(|x| x.as_str()))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn is_no_plan_message(message: &str) -> bool {
    message.contains("不存在coding plan") || message.contains("没有资格")
}

/// 业务码 → 错误类别：鉴权失败要能让调用方判「换下一个令牌 / 需要重新登录」。
fn kind_of_code(code: i64) -> ErrorKind {
    match code {
        401 | 1006 => ErrorKind::AuthExpired,
        3002 | 3008 | 3009 | 3010 => ErrorKind::RateLimited,
        _ => ErrorKind::Provider,
    }
}

fn biz_error(data: &Value) -> AppError {
    let code = biz_code(data);
    let message = error_text(data);
    AppError::new(
        kind_of_code(code),
        if message.is_empty() {
            format!("额度接口返回 code={code}")
        } else {
            format!("额度接口返回 code={code}：{message}")
        },
    )
}

// ------------------------------------------------------------------ 归一化

#[derive(Debug, Clone, Default, PartialEq)]
struct QuotaItem {
    name: String,
    total: Option<f64>,
    used: Option<f64>,
    remaining: Option<f64>,
    percent_used: Option<f64>,
    unit: String,
    reset_at: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct PlanSlot {
    pid: String,
    tier: Option<String>,
    tier_code: Option<String>,
    name: Option<String>,
    expire_at: Option<i64>,
    total: Option<f64>,
    used: Option<f64>,
    remaining: Option<f64>,
    percent_used: Option<f64>,
    items: Vec<QuotaItem>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Overview {
    plans: Vec<PlanSlot>,
    refreshed_at: i64,
    source: String,
}

fn unit_label(unit: Option<i64>, number: Option<i64>) -> String {
    match unit {
        Some(3) => format!("每 {} 小时", number.unwrap_or(5)),
        Some(4) => "每天".to_string(),
        Some(5) => "每月".to_string(),
        Some(6) => "每周".to_string(),
        _ => "每周期".to_string(),
    }
}

/// 时间戳（秒或毫秒）→ 毫秒。小于 2001 年的数不是时刻，按没给处理。
fn moment_ms(raw: i64) -> Option<i64> {
    if raw > 1_000_000_000_000 {
        Some(raw)
    } else if raw > 1_000_000_000 {
        Some(raw * 1000)
    } else {
        None
    }
}

/// 套餐 / 额度条目的到期或重置时刻（毫秒）。字段名各家接口不统一，逐个认。
fn expire_ms(obj: &Value) -> Option<i64> {
    const KEYS: [&str; 12] = [
        "nextRenewTime",
        "expireTime",
        "expire_time",
        "endTime",
        "end_time",
        "expireAt",
        "expiredTime",
        "validEndTime",
        "expires_at",
        "expiresAt",
        "expired_at",
        "period_end",
    ];
    for key in KEYS {
        let Some(value) = obj.get(key) else {
            continue;
        };
        if let Some(text) = value.as_str().map(str::trim).filter(|t| !t.is_empty()) {
            if let Some(at) = text.parse::<i64>().ok().and_then(moment_ms) {
                return Some(at);
            }
            if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
                return Some(at.timestamp_millis());
            }
            // `2025-01-02 03:04:05` / `2025-01-02T03:04:05`：按本机时区解释
            let naive = text.replace('T', " ");
            if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(&naive, "%Y-%m-%d %H:%M:%S") {
                if let Some(at) = chrono::Local.from_local_datetime(&naive).single() {
                    return Some(at.timestamp_millis());
                }
            }
            continue;
        }
        if let Some(at) = value.as_i64().and_then(moment_ms) {
            return Some(at);
        }
    }
    None
}

fn tier_from_level(level: &str) -> String {
    let lowered = level.to_lowercase();
    for (needle, tier) in [
        ("max", "Max"),
        ("pro", "Pro"),
        ("lite", "Lite"),
        ("free", "Free"),
    ] {
        if lowered.contains(needle) {
            return tier.to_string();
        }
    }
    level.trim().to_string()
}

fn is_active_coding_plan_entry(s: &Value) -> bool {
    let coding_name = ["productId", "productName"].iter().any(|k| {
        s.get(k)
            .and_then(|v| v.as_str())
            .map(|v| v.to_lowercase().contains("coding"))
            .unwrap_or(false)
    });
    coding_name
        && s.get("inCurrentPeriod").and_then(|v| v.as_bool()) == Some(true)
        && s.get("status").and_then(|v| v.as_str()) == Some("VALID")
}

/// 接口回包有 `data` / `result` 两层包装的习惯，逐层剥到有内容的那个节点。
fn unwrap(data: &Value) -> Value {
    let mut cur = data.clone();
    for _ in 0..4 {
        if !cur.is_object() {
            return cur;
        }
        if let Some(d) = cur.get("data") {
            cur = d.clone();
            continue;
        }
        if let Some(r) = cur.get("result") {
            cur = r.clone();
            continue;
        }
        break;
    }
    cur
}

fn flatten_numbers(obj: &Value, prefix: &str, out: &mut Vec<(String, f64)>) {
    match obj {
        Value::Object(map) => {
            for (k, v) in map {
                let path = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                match to_number(v) {
                    Some(n) => out.push((path, n)),
                    None => flatten_numbers(v, &path, out),
                }
            }
        }
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                let path = format!("{prefix}.{i}");
                match to_number(v) {
                    Some(n) => out.push((path, n)),
                    None => flatten_numbers(v, &path, out),
                }
            }
        }
        _ => {}
    }
}

fn to_number(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return n.is_finite().then_some(n);
    }
    v.as_str()
        .map(|s| s.replace(',', ""))
        .and_then(|t| t.trim().parse::<f64>().ok())
}

fn matching_numbers<'a>(
    pool: &'a [(String, f64)],
    keys: &'a [&str],
) -> impl Iterator<Item = f64> + 'a {
    pool.iter()
        .filter(move |(path, _)| {
            let name = path.rsplit('.').next().unwrap_or("");
            keys.contains(&name)
        })
        .map(|(_, value)| *value)
}

fn sum_numbers(pool: &[(String, f64)], keys: &[&str]) -> Option<f64> {
    let mut total = 0.0;
    let mut count = 0;
    for value in matching_numbers(pool, keys) {
        total += value;
        count += 1;
    }
    (count > 0).then_some(total)
}

fn first_number(pool: &[(String, f64)], keys: &[&str]) -> Option<f64> {
    matching_numbers(pool, keys).next()
}

fn plan_tier_from_id(plan_id: &str, name: Option<&str>) -> (String, String) {
    let mut hay = plan_id.to_lowercase();
    if let Some(n) = name {
        hay.push(' ');
        hay.push_str(&n.to_lowercase());
    }
    if hay.contains("max") {
        ("Max".into(), "max".into())
    } else if hay.contains("pro") {
        ("Pro".into(), "pro".into())
    } else if hay.contains("lite") {
        ("Lite".into(), "lite".into())
    } else if hay.contains("start") {
        ("Start Plan".into(), "start".into())
    } else if [
        "trial",
        "taste",
        "experience",
        "gift",
        "weekend",
        "promo",
        "activity",
        "体验",
    ]
    .iter()
    .any(|k| hay.contains(k))
    {
        ("体验".into(), "trial".into())
    } else {
        (plan_id.to_string(), "other".into())
    }
}

fn tier_code_from_display(tier: &str) -> String {
    let lowered = tier.to_lowercase();
    if lowered.contains("max") {
        "max".into()
    } else if lowered.contains("pro") {
        "pro".into()
    } else if lowered.contains("lite") {
        "lite".into()
    } else if lowered.contains("start") {
        "start".into()
    } else if lowered.contains("trial") || tier.contains("体验") {
        "trial".into()
    } else {
        "other".into()
    }
}

fn extract_plan_tier(current_data: &Value) -> Option<String> {
    let cur = unwrap(current_data);
    let plans = cur.get("plans")?.as_array()?;
    let active: Vec<&Value> = plans
        .iter()
        .filter(|p| {
            p.get("status")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_lowercase()
                == "active"
        })
        .collect();
    if active.is_empty() {
        return None;
    }
    let matches = |keywords: &[&str]| {
        active.iter().any(|p| {
            let id = p
                .get("plan_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            let name = p
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            keywords.iter().any(|k| id.contains(k) || name.contains(k))
        })
    };
    if matches(&["max"]) {
        Some("Max".into())
    } else if matches(&["pro"]) {
        Some("Pro".into())
    } else if matches(&["lite"]) {
        Some("Lite".into())
    } else if matches(&["start-plan", "start plan", "start"]) {
        Some("Start Plan".into())
    } else {
        None
    }
}

/// Monitor 通道：`limits[]` 是几个窗口，外加 subscription/list 给的套餐名与档位。
fn normalize_quota_limit(limit_resp: &Value, sub_resp: Option<&Value>) -> Overview {
    let data = limit_resp.get("data").cloned().unwrap_or(Value::Null);
    let limits = data
        .get("limits")
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();

    let mut items: Vec<QuotaItem> = Vec::new();
    let mut main: Option<QuotaItem> = None;
    for l in &limits {
        let typ = l.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let unit = l.get("unit").and_then(|u| u.as_i64());
        let number = l.get("number").and_then(|n| n.as_i64());
        let total = l.get("usage").and_then(|v| v.as_f64());
        let used = l.get("currentValue").and_then(|v| v.as_f64());
        let percentage = l.get("percentage").and_then(|v| v.as_f64());
        let reset_at = l
            .get("nextResetTime")
            .and_then(|v| v.as_i64())
            .filter(|ms| *ms > 0);
        let period = unit_label(unit, number);
        let is_duration = typ == "TIME_LIMIT";
        let (name, unit) = match typ {
            "TOKENS_LIMIT" => (format!("提示次数（{period}）"), "次".to_string()),
            "TIME_LIMIT" => (format!("使用时长（{period}）"), "分钟".to_string()),
            _ => (format!("{typ}（{period}）"), String::new()),
        };
        let percent_used = match (total, used) {
            (Some(t), Some(u)) if t > 0.0 => Some((u / t * 100.0).clamp(0.0, 100.0)),
            _ => percentage.map(|p| p.clamp(0.0, 100.0)),
        };
        let item = QuotaItem {
            name,
            total,
            used,
            remaining: l.get("remaining").and_then(|v| v.as_f64()),
            percent_used,
            unit,
            reset_at,
        };
        // 时长窗口代表「这个套餐用掉多少」：有它的卡片拿它当主进度
        if is_duration && total.is_some() {
            main = main.or_else(|| Some(item.clone()));
        }
        items.push(item);
    }

    let level = data.get("level").and_then(|l| l.as_str()).map(String::from);
    let mut plan_tier = level.as_deref().map(tier_from_level);
    let mut expire_at = None;
    let mut product_name = None;
    if let Some(sub) = sub_resp.filter(|sub| business_ok(sub)) {
        if let Some(list) = sub.get("data").and_then(|d| d.as_array()) {
            let current = list
                .iter()
                .find(|s| is_active_coding_plan_entry(s))
                .or_else(|| list.first());
            if let Some(s) = current {
                if let Some(name) = s
                    .get("productName")
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                {
                    product_name = Some(name.to_string());
                    plan_tier = Some(tier_from_level(name));
                }
                expire_at = expire_ms(s);
            }
        }
    }

    let main = main.or_else(|| items.iter().find(|i| i.total.is_some()).cloned());
    let (total, used, remaining, percent_used) = match &main {
        Some(m) => (m.total, m.used, m.remaining, m.percent_used),
        None => (None, None, None, items.iter().find_map(|i| i.percent_used)),
    };
    let plans = if plan_tier.is_some() || !items.is_empty() {
        vec![PlanSlot {
            tier: plan_tier.clone(),
            tier_code: plan_tier.as_deref().map(tier_code_from_display),
            name: product_name,
            expire_at,
            total,
            used,
            remaining,
            percent_used,
            items: items.clone(),
            ..Default::default()
        }]
    } else {
        Vec::new()
    };
    Overview {
        plans,
        ..Default::default()
    }
}

/// ZaiBilling 通道：`plans[]` 给套餐，`balances[]` 给每个套餐下的额度条目。
fn normalize_balance(balance_data: &Value) -> Overview {
    let balance = unwrap(balance_data);
    let mut pool: Vec<(String, f64)> = Vec::new();
    flatten_numbers(&balance, "", &mut pool);

    let mut slots: Vec<PlanSlot> = balance
        .get("plans")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|pl| {
                    pl.get("status")
                        .and_then(|s| s.as_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case("active"))
                })
                .map(|pl| {
                    let pid = pl
                        .get("plan_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let pname = pl.get("name").and_then(|v| v.as_str()).map(str::to_string);
                    let (tier, tier_code) = plan_tier_from_id(&pid, pname.as_deref());
                    PlanSlot {
                        pid: pid.clone(),
                        tier: Some(tier),
                        tier_code: Some(tier_code),
                        name: Some(pname.filter(|s| !s.trim().is_empty()).unwrap_or(pid)),
                        expire_at: expire_ms(pl),
                        ..Default::default()
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let balances = balance.get("balances").and_then(|b| b.as_array());
    let id_keys = ["plan_id", "planId", "entitlement_id"];
    // 条目都没带套餐 id、且只有一个套餐：条目就属于它
    let any_pid = balances.is_some_and(|arr| {
        arr.iter().any(|item| {
            id_keys.iter().any(|k| {
                item.get(*k)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            })
        })
    });
    let mut loose: Vec<QuotaItem> = Vec::new();
    for item in balances.into_iter().flatten() {
        let total = item.get("total_units").and_then(to_number);
        let used = item.get("used_units").and_then(to_number);
        let remaining = item
            .get("remaining_units")
            .and_then(to_number)
            .or_else(|| item.get("available_units").and_then(to_number));
        let quota = QuotaItem {
            name: ["show_name", "name", "entitlement_id", "plan_id"]
                .iter()
                .find_map(|k| item.get(*k).and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_string(),
            total,
            used,
            remaining,
            percent_used: match (total, used) {
                (Some(t), Some(u)) if t > 0.0 => Some((u / t * 100.0).clamp(0.0, 100.0)),
                _ => None,
            },
            unit: item
                .get("unit_type")
                .or_else(|| item.get("meter"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            reset_at: expire_ms(item),
        };
        let owner = id_keys
            .iter()
            .find_map(|k| item.get(*k).and_then(Value::as_str))
            .unwrap_or("");
        let target = if !owner.is_empty() {
            slots.iter_mut().find(|s| s.pid == owner)
        } else if slots.len() == 1 && !any_pid {
            slots.first_mut()
        } else {
            None
        };
        match target {
            Some(slot) => {
                if slot.expire_at.is_none() {
                    slot.expire_at = quota.reset_at;
                }
                slot.items.push(quota);
            }
            None => loose.push(quota),
        }
    }

    if slots.is_empty() {
        if !loose.is_empty() {
            let tier = extract_plan_tier(balance_data);
            slots.push(PlanSlot {
                tier_code: tier.as_deref().map(tier_code_from_display),
                tier,
                items: std::mem::take(&mut loose),
                ..Default::default()
            });
        } else {
            // 没有 plans / balances 结构时的兜底：把回包里所有总量、已用量加起来
            let total = sum_numbers(&pool, &["total_units"]).or_else(|| {
                first_number(
                    &pool,
                    &[
                        "total",
                        "totalQuota",
                        "totalCredits",
                        "quotaTotal",
                        "amountTotal",
                        "creditTotal",
                    ],
                )
            });
            let used = sum_numbers(&pool, &["used_units"]).or_else(|| {
                first_number(
                    &pool,
                    &[
                        "used",
                        "usedQuota",
                        "usedCredits",
                        "quotaUsed",
                        "amountUsed",
                        "consumed",
                        "totalUsed",
                    ],
                )
            });
            let remaining = sum_numbers(&pool, &["remaining_units"]).or_else(|| {
                first_number(
                    &pool,
                    &[
                        "remaining",
                        "remain",
                        "balance",
                        "available",
                        "availableQuota",
                        "left",
                        "quotaRemaining",
                    ],
                )
            });
            if total.is_some() || used.is_some() || remaining.is_some() {
                let tier = extract_plan_tier(balance_data);
                slots.push(PlanSlot {
                    tier_code: tier.as_deref().map(tier_code_from_display),
                    tier,
                    total,
                    used,
                    remaining,
                    ..Default::default()
                });
            }
        }
    } else if !loose.is_empty() {
        slots.push(PlanSlot {
            name: Some("其他额度".into()),
            tier_code: Some("other".into()),
            items: loose,
            ..Default::default()
        });
    }

    for slot in &mut slots {
        if slot.items.is_empty() && slot.total.is_none() {
            continue;
        }
        let sum = |pick: fn(&QuotaItem) -> Option<f64>| -> Option<f64> {
            let values: Vec<f64> = slot.items.iter().filter_map(pick).collect();
            (!values.is_empty()).then(|| values.iter().sum())
        };
        slot.total = sum(|i| i.total).or(slot.total);
        slot.used = sum(|i| i.used).or(slot.used);
        slot.remaining = sum(|i| i.remaining).or(slot.remaining);
        if slot.total.is_none() {
            if let (Some(u), Some(r)) = (slot.used, slot.remaining) {
                slot.total = Some(u + r);
            }
        }
        if slot.used.is_none() {
            if let (Some(t), Some(r)) = (slot.total, slot.remaining) {
                slot.used = Some((t - r).max(0.0));
            }
        }
        if slot.remaining.is_none() {
            if let (Some(t), Some(u)) = (slot.total, slot.used) {
                slot.remaining = Some((t - u).max(0.0));
            }
        }
        if slot.percent_used.is_none() {
            slot.percent_used = match (slot.total, slot.used) {
                (Some(t), Some(u)) if t > 0.0 => Some((u / t * 100.0).clamp(0.0, 100.0)),
                _ => None,
            };
        }
    }

    // 只有一个套餐、条目也没给到期：拿回包里任何一处到期时间当它的有效期
    if slots.len() == 1 && slots[0].expire_at.is_none() {
        let chain = expire_ms(&balance)
            .or_else(|| {
                balance
                    .get("plans")
                    .and_then(|p| p.as_array())
                    .and_then(|arr| arr.iter().filter_map(expire_ms).max())
            })
            .or_else(|| {
                balance
                    .get("balances")
                    .and_then(|b| b.as_array())
                    .and_then(|arr| arr.iter().filter_map(expire_ms).max())
            })
            .or_else(|| slots[0].items.iter().find_map(|i| i.reset_at));
        slots[0].expire_at = chain;
    }
    Overview {
        plans: slots,
        ..Default::default()
    }
}

/// 多条通道的读数合并：不同来源里档位与套餐名都相同的只留先到的那份（Monitor 的字段更全）。
fn merge_parts(parts: &[Overview]) -> Overview {
    let mut plans: Vec<PlanSlot> = Vec::new();
    let mut plan_src: Vec<String> = Vec::new();
    let mut sources: Vec<&str> = Vec::new();
    let mut refreshed_at = 0i64;
    for part in parts {
        if !sources.contains(&part.source.as_str()) {
            sources.push(&part.source);
        }
        refreshed_at = refreshed_at.max(part.refreshed_at);
        for slot in &part.plans {
            let duplicate = plan_src.iter().enumerate().any(|(i, src)| {
                src != &part.source
                    && plans[i].tier == slot.tier
                    && plans[i].name == slot.name
                    && !plans[i].items.is_empty()
                    && !slot.items.is_empty()
            });
            if !duplicate {
                plans.push(slot.clone());
                plan_src.push(part.source.clone());
            }
        }
    }
    Overview {
        plans,
        refreshed_at,
        source: sources.join(" + "),
    }
}

/// 总量量级文案（≥1 亿读「亿」、≥1 万读「万」），接口没给单位时用它提示量级。
fn magnitude(value: f64) -> String {
    let trim = |text: String| text.trim_end_matches('0').trim_end_matches('.').to_string();
    if value >= 1e8 {
        format!("{}亿", trim(format!("{:.1}", value / 1e8)))
    } else if value >= 1e4 {
        format!("{}万", trim(format!("{:.1}", value / 1e4)))
    } else {
        String::new()
    }
}

fn unknown(value: Option<f64>) -> f64 {
    // 序列化成 null：界面按「未知」处理，不把缺失当成 0
    value.unwrap_or(f64::NAN)
}

fn unit_of(total: Option<f64>, unit: &str) -> String {
    let unit = unit.trim();
    if !unit.is_empty() {
        return unit.to_string();
    }
    total.map(magnitude).unwrap_or_default()
}

fn slot_rows(slot: &PlanSlot) -> Vec<ZcodePlanQuota> {
    let name = slot
        .name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| slot.tier.clone())
        .unwrap_or_else(|| {
            if slot.pid.is_empty() {
                "额度".to_string()
            } else {
                slot.pid.clone()
            }
        });
    let tier = slot.tier.clone().unwrap_or_default();
    if slot.items.is_empty() {
        // 只有汇总数的套餐也给一行：进度条有东西可画
        return vec![ZcodePlanQuota {
            name,
            tier,
            model: String::new(),
            used: unknown(slot.used),
            total: slot.total,
            unit: unit_of(slot.total, ""),
            percent_used: unknown(slot.percent_used),
            resets_at: slot.expire_at,
        }];
    }
    slot.items
        .iter()
        .map(|item| ZcodePlanQuota {
            name: name.clone(),
            tier: tier.clone(),
            model: item.name.clone(),
            used: unknown(item.used),
            total: item.total,
            unit: unit_of(item.total, &item.unit),
            percent_used: unknown(item.percent_used),
            resets_at: item.reset_at.or(slot.expire_at),
        })
        .collect()
}

fn to_overview(overview: &Overview) -> ZcodeQuotaOverview {
    ZcodeQuotaOverview {
        plans: overview.plans.iter().flat_map(slot_rows).collect(),
        refreshed_at: overview.refreshed_at,
        source: overview.source.clone(),
        error: None,
    }
}

/// 没读到额度：读数换成一句原因，界面照实说而不是继续显示旧数字。
fn failure_overview(error: &AppError) -> ZcodeQuotaOverview {
    ZcodeQuotaOverview {
        plans: Vec::new(),
        refreshed_at: crate::app::timeutil::now_ms(),
        source: String::new(),
        error: Some(error.message.clone()),
    }
}

// ------------------------------------------------------------------ 查询

async fn query_channels(
    http: &dyn Http,
    cred: &crate::app::accounts::credential::Credential,
    channels: &[Channel],
) -> Result<Overview> {
    let mid = cred.meta_str("device_mid");
    let mut best_err: Option<AppError> = None;
    let mut saw_no_plan = false;
    let mut parts: Vec<Overview> = Vec::new();
    let monitor_url = LIMIT_URL.to_string();
    let billing_url = format!("{BALANCE_URL}?app_version={APP_VERSION}");
    for channel in channels {
        let (url, token, zai, source) = match channel {
            Channel::Monitor(key) => (&monitor_url, key, false, "bigmodel.cn/api/monitor"),
            Channel::ZaiBilling(token) => (&billing_url, token, true, "zcode.z.ai/billing"),
        };
        let headers = headers_for(cred, token, mid, zai);
        let resp = match get_json(http, url, &headers).await {
            Ok(resp) => resp,
            Err(e) => {
                if best_err.is_none() {
                    best_err = Some(e);
                }
                continue;
            }
        };
        if !business_ok(&resp) {
            if is_no_plan_message(&error_text(&resp)) {
                saw_no_plan = true;
            } else if best_err.is_none() {
                best_err = Some(biz_error(&resp));
            }
            continue;
        }
        let part = match channel {
            // 套餐名与档位在 subscription/list 里：拿不到也照样出额度行
            Channel::Monitor(_) => normalize_quota_limit(
                &resp,
                get_json(http, SUBSCRIPTION_URL, &headers)
                    .await
                    .ok()
                    .as_ref(),
            ),
            Channel::ZaiBilling(_) => normalize_balance(&resp),
        };
        if part.plans.is_empty() {
            saw_no_plan = true;
        } else {
            parts.push(Overview {
                refreshed_at: crate::app::timeutil::now_ms(),
                source: source.to_string(),
                ..part
            });
        }
    }
    if !parts.is_empty() {
        return Ok(merge_parts(&parts));
    }
    if saw_no_plan {
        return Ok(Overview {
            source: "no_plan".to_string(),
            ..Default::default()
        });
    }
    Err(best_err.unwrap_or_else(|| AppError::new(ErrorKind::Provider, "额度查询失败")))
}

/// 一个令牌从头试：Monitor 不成就试 ZaiBilling。
async fn query_token(
    http: &dyn Http,
    cred: &crate::app::accounts::credential::Credential,
    token: &str,
) -> Result<Overview> {
    let mut best_err = None;
    let monitor = get_json(http, LIMIT_URL, &headers_for(cred, token, None, false)).await;
    match monitor {
        Ok(resp) if business_ok(&resp) => {
            let headers = headers_for(cred, token, None, false);
            let sub = get_json(http, SUBSCRIPTION_URL, &headers).await.ok();
            return Ok(normalize_quota_limit(&resp, sub.as_ref()));
        }
        Ok(resp) => {
            if !is_no_plan_message(&error_text(&resp)) {
                best_err = Some(biz_error(&resp));
            }
        }
        Err(e) => best_err = Some(e),
    }
    let billing = get_json(
        http,
        &format!("{BALANCE_URL}?app_version={APP_VERSION}"),
        &headers_for(cred, token, None, true),
    )
    .await;
    // 余额通道回了业务成功就以它为准：没有套餐也是一种读数（「暂无套餐」），不是失败
    match billing {
        Ok(resp) if business_ok(&resp) => {
            return Ok(Overview {
                source: "zcode.z.ai/billing".to_string(),
                ..normalize_balance(&resp)
            })
        }
        Ok(_) => {}
        Err(e) => {
            if best_err.is_none() {
                best_err = Some(e);
            }
        }
    }
    Err(best_err.unwrap_or_else(|| AppError::new(ErrorKind::Provider, "额度查询失败")))
}

/// 读一个账号的额度总览。先按渠道走，渠道选不出来或全军覆没再退回候选令牌逐个试；
/// 所有令牌都被拒才判登录失效——两套体系互相独立，一边 401 说明不了另一边。
async fn overview_of(
    http: &dyn Http,
    cred: &crate::app::accounts::credential::Credential,
    new_gen: bool,
) -> Result<Overview> {
    let creds = cred
        .meta_json("credentials")
        .cloned()
        .unwrap_or(Value::Null);
    let config = cred.meta_json("config").cloned();
    let channels = pick_channels(&creds, config.as_ref(), new_gen);
    if !channels.is_empty() {
        if let Ok(overview) = query_channels(http, cred, &channels).await {
            return Ok(overview);
        }
    }
    let tokens = candidate_tokens(&creds, config.as_ref(), new_gen);
    if tokens.is_empty() {
        return Err(AppError::new(
            ErrorKind::Provider,
            "没有可用的登录凭据，请重新授权该账号",
        ));
    }
    let mut first_issue: Option<AppError> = None;
    let mut auth_failed = 0usize;
    for token in &tokens {
        match query_token(http, cred, token).await {
            Ok(overview) => return Ok(overview),
            Err(e) if matches!(e.kind, ErrorKind::AuthExpired) => auth_failed += 1,
            Err(e) => {
                if first_issue.is_none() {
                    first_issue = Some(e);
                }
            }
        }
    }
    if auth_failed == tokens.len() {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "登录态已失效：所有候选令牌都被平台拒绝",
        ));
    }
    Err(first_issue.unwrap_or_else(|| AppError::new(ErrorKind::Provider, "额度查询失败")))
}

// ------------------------------------------------------------------ 存取与批量

fn quota_key(iid: &str) -> String {
    format!("{KV_PREFIX}{iid}")
}

/// 账号行上挂的额度读数（账号列表与单行推送共用这一处读取）。
pub fn cached(db: &Db, iid: &str) -> Option<ZcodeQuotaOverview> {
    db.kv_get(&quota_key(iid))
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// 给账号行挂上缓存里的额度读数。
pub fn decorate(db: &Db, rows: &mut [AccountView]) {
    for row in rows.iter_mut().filter(|row| row.platform == "zcode") {
        row.zcode_quota = cached(db, &row.iid);
    }
}

fn store_sync(db: &Db, iid: &str, overview: &ZcodeQuotaOverview) {
    let text = serde_json::to_string(overview).unwrap_or_default();
    if let Err(e) = db.kv_set(&quota_key(iid), &text) {
        log::log(
            log::Level::Warn,
            "zcode",
            format!("写入额度缓存失败（界面读数不持久）：{}", e.message),
        );
    }
}

/// 读一个账号的额度并落缓存，返回落下的那份读数；没读到时返回原因。
async fn refresh_with(
    db: &Arc<Db>,
    http: &dyn Http,
    iid: &str,
    new_gen: bool,
) -> Result<ZcodeQuotaOverview> {
    let (_, cred) = accounts::load_credential(db.clone(), iid).await?;
    let outcome = overview_of(http, &cred, new_gen).await;
    let overview = match &outcome {
        Ok(inner) => to_overview(inner),
        Err(e) => failure_overview(e),
    };
    store_sync(db, iid, &overview);
    events::emit(
        "zcode:quota",
        ZcodeQuotaEvent {
            iid: iid.to_string(),
            overview: overview.clone(),
        },
    );
    outcome.map(|_| overview)
}

/// 对一批 ZCode 账号逐个刷新额度。手动「刷新额度」与定时轮共用这一条路径；
/// `trigger` 是日志里的触发方（`user` / `schedule`）。
pub async fn refresh_batch(
    db: Arc<Db>,
    http: Arc<dyn Http>,
    rows: &[AccountView],
    trigger: &str,
) -> QuotaBatchReport {
    let new_gen = ZCodeProvider::new().new_gen();
    let batch = batch_id();
    let refresh = |iid: &str| {
        let (db, http) = (db.clone(), http.clone());
        let iid = iid.to_string();
        async move { refresh_with(&db, http.as_ref(), &iid, new_gen).await }
    };
    let push = |iid: &str| {
        let (db, iid) = (db.clone(), iid.to_string());
        async move { accounts::emit_account(db, &iid).await }
    };
    refresh_batch_with(rows, trigger, &batch, refresh, push).await
}

/// 「刷新积分」顺带刷 ZCode 额度：额度与积分一样是「点一下就该是最新」的数，不该让用户
/// 再逐张卡点一次。只挑这次刷新里的 ZCode 账号；刷不成只记日志，不拖累积分那部分的结果。
pub async fn refresh_alongside_credits(
    db: Arc<Db>,
    http: Arc<dyn Http>,
    iids: &[String],
    trigger: &str,
) {
    let wanted = alongside_credits(iids);
    if wanted.is_empty() {
        return;
    }
    let rows = {
        let db = db.clone();
        let read = crate::app::runtime::blocking(move || {
            crate::app::zcode::store::visible_targets(&db, Some(&wanted), false)
        })
        .await;
        match read {
            Ok(Ok(rows)) => rows,
            Ok(Err(e)) => {
                log::fail(
                    "zcode",
                    ACTION,
                    "刷新积分时读取 ZCode 账号失败",
                    e.evidence(),
                );
                return;
            }
            Err(e) => {
                log::fail(
                    "zcode",
                    ACTION,
                    "刷新积分时读取 ZCode 账号失败",
                    e.to_string(),
                );
                return;
            }
        }
    };
    if rows.is_empty() {
        return;
    }
    refresh_batch(db, http, &rows, trigger).await;
}

/// 「刷新积分」顺带刷的那一批：这批 iid 里的 ZCode 账号，保持传入顺序。
pub fn alongside_credits(iids: &[String]) -> Vec<String> {
    iids.iter()
        .filter(|iid| iid.starts_with("zcode:"))
        .cloned()
        .collect()
}

/// 批量的编排：只管顺序、计数、进度与日志；读额度与重推账号行由调用方注入，
/// 单测因此不必碰真实客户端目录。
///
/// 逐账号**顺序**发：额度接口限流很常见，并发只会把 N 个账号一起打进 429。
/// 单个账号失败只记账，不中断整批。
async fn refresh_batch_with<R, RF, A, AF>(
    rows: &[AccountView],
    trigger: &str,
    batch: &str,
    refresh: R,
    push_account: A,
) -> QuotaBatchReport
where
    R: Fn(&str) -> RF,
    RF: Future<Output = Result<ZcodeQuotaOverview>>,
    A: Fn(&str) -> AF,
    AF: Future<Output = ()>,
{
    let started = Instant::now();
    progress::start(ACTION, batch, rows.len());
    let (mut refreshed, mut failed, mut skipped) = (0usize, 0usize, 0usize);
    let mut first_error: Option<String> = None;
    for row in rows {
        let account = row.display_name();
        let account_started = Instant::now();
        if !row.has_secret {
            log::item(
                Item::new("刷新 ZCode 额度", &account, Outcome::Skip)
                    .reason("没有保存凭据")
                    .batch(batch),
            );
            progress::tick(ACTION, batch, "skip");
            skipped += 1;
            continue;
        }
        match refresh(&row.iid).await {
            Ok(overview) => {
                // 没有套餐不是失败：照实说「没有可显示的额度」
                log::item(
                    Item::new("刷新 ZCode 额度", &account, Outcome::Ok)
                        .reason(if overview.plans.is_empty() {
                            "没有套餐额度".to_string()
                        } else {
                            format!("{} 条额度行 · {}", overview.plans.len(), overview.source)
                        })
                        .batch(batch)
                        .ms(account_started.elapsed().as_millis() as u64),
                );
                progress::tick(ACTION, batch, "ok");
                refreshed += 1;
            }
            Err(e) => {
                // 网络与限流不是账号的错：日志记「待重试」，不把一次断网染成红色失败
                let transient = e.kind.is_transient();
                log::item(
                    Item::new(
                        "刷新 ZCode 额度",
                        &account,
                        if transient {
                            Outcome::Retry
                        } else {
                            Outcome::Fail
                        },
                    )
                    .step("查询额度")
                    .reason(e.message.clone())
                    .evidence(e.evidence())
                    .batch(batch)
                    .ms(account_started.elapsed().as_millis() as u64),
                );
                progress::tick(ACTION, batch, "fail");
                if first_error.is_none() {
                    first_error = Some(format!("{}：{}", account, e.message));
                }
                failed += 1;
            }
        }
        push_account(&row.iid).await;
    }
    progress::end(ACTION, batch);
    let mut message = format!(
        "{} 个账号：成功 {refreshed} · 失败 {failed} · 跳过 {skipped}",
        rows.len()
    );
    if let Some(error) = first_error {
        message.push_str(&format!("；{error}"));
    }
    log::action(
        LOG_ACTION,
        trigger,
        failed == 0,
        started.elapsed().as_millis() as u64,
        message.clone(),
    );
    QuotaBatchReport {
        total: rows.len(),
        refreshed,
        failed,
        skipped,
        message,
    }
}

/// 切换、保存登录、添加账号之后给目标账号补刷一次：后台跑，不阻塞调用方。
pub fn spawn_refresh(db: Arc<Db>, iid: impl Into<String>) {
    let iid = iid.into();
    crate::app::runtime::runtime().spawn(async move {
        let http: Arc<dyn Http> = Arc::new(crate::app::net::RealHttp::new());
        let new_gen = ZCodeProvider::new().new_gen();
        if let Err(e) = refresh_with(&db, http.as_ref(), &iid, new_gen).await {
            log::fail(
                "zcode",
                LOG_ACTION,
                "补刷 ZCode 额度失败",
                format!("{iid}：{}", e.evidence()),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::accounts::credential::Credential;
    use crate::app::net::MockHttp;
    use serde_json::json;

    const JWT: &str = "jwt-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const MONITOR_KEY: &str = "monitor-key-bbbbbbbbbbbbbbbbbbbbbb";
    const NEW_GEN_KEY: &str = "new-gen-key-ddddddddddddddddddddd";
    const ACCESS: &str = "access-cccccccccccccccccccccccccccc";

    fn billing_url() -> String {
        format!("{BALANCE_URL}?app_version={APP_VERSION}")
    }

    fn creds(entries: &[(&str, Value)]) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("oauth:active_provider".into(), json!("bigmodel"));
        map.insert("zcodejwttoken".into(), json!(JWT));
        map.insert("oauth:bigmodel:access_token".into(), json!(ACCESS));
        for (key, value) in entries {
            map.insert((*key).to_string(), value.clone());
        }
        Value::Object(map)
    }

    /// 旧代际客户端的 config.json：coding-plan 与 start-plan 两个条目。
    fn config() -> Value {
        let entry = |name: &str, key: &str| json!({ "name": name, "options": { "apiKey": key }, "enabled": true });
        json!({
            "provider": {
                "builtin:bigmodel-coding-plan": entry("BigModel - Coding Plan", MONITOR_KEY),
                "builtin:bigmodel-start-plan": entry("BigModel- Coding Plan", JWT),
            }
        })
    }

    fn credential(creds: &Value, config: Option<Value>) -> Credential {
        let mut credential = Credential {
            token: JWT.into(),
            ..Default::default()
        };
        credential.put("credentials", creds.clone());
        if let Some(config) = config {
            credential.put("config", config);
        }
        credential
    }

    const LIMIT_OK: &str = r#"{"code":200,"data":{"level":"lite","limits":[
        {"type":"TIME_LIMIT","unit":3,"number":5,"usage":600,"currentValue":150,"percentage":25,"nextResetTime":1760000000000},
        {"type":"TOKENS_LIMIT","unit":3,"number":5,"usage":1200,"currentValue":300},
        {"type":"TIME_LIMIT","unit":6,"number":1,"usage":3000,"currentValue":900}
    ]}}"#;
    const SUBSCRIPTION_OK: &str = r#"{"code":200,"data":[{"productId":"glm-coding","productName":"GLM Coding Plan Lite","inCurrentPeriod":true,"status":"VALID","endTime":"2026-01-31 00:00:00"}]}"#;
    const BALANCE_OK: &str = r#"{"code":200,"data":{
        "plans":[{"plan_id":"start-plan","name":"Start Plan","status":"active"},{"plan_id":"old-plan","status":"expired"}],
        "balances":[
            {"plan_id":"start-plan","show_name":"GLM-5.3","total_units":100000000,"used_units":25000000,"unit_type":"token","period_end":1765000000},
            {"plan_id":"start-plan","show_name":"GLM-5.3-Flash","total_units":5000000,"used_units":1000000,"unit_type":"5M"}
        ]}}"#;

    #[test]
    fn channels_and_tokens_follow_the_config_and_the_generation() {
        let base = creds(&[]);
        let config = config();
        assert_eq!(
            pick_channels(&base, Some(&config), false),
            vec![
                Channel::Monitor(MONITOR_KEY.into()),
                Channel::ZaiBilling(JWT.into()),
            ],
            "旧代际：config.json 的 coding-plan key 走监控、start-plan 的 JWT 走余额"
        );
        assert_eq!(
            candidate_tokens(&base, Some(&config), false),
            vec![MONITOR_KEY, JWT, ACCESS]
        );

        let next = creds(&[(
            "account-provider:bigmodel:coding-plan:api-key",
            json!(NEW_GEN_KEY),
        )]);
        assert_eq!(
            pick_channels(&next, Some(&config), true),
            vec![
                Channel::Monitor(NEW_GEN_KEY.into()),
                Channel::ZaiBilling(JWT.into()),
                Channel::Monitor(MONITOR_KEY.into()),
            ],
            "新代际：credentials.json 里的 coding-plan key 排在最前"
        );
        assert_eq!(
            pick_channels(&next, None, true),
            vec![Channel::Monitor(NEW_GEN_KEY.into())],
            "没有 config.json 也还有渠道"
        );
        assert_eq!(
            candidate_tokens(&next, None, true),
            vec![NEW_GEN_KEY, JWT, ACCESS]
        );
    }

    /// 两条通道的读数合并成一个总览：套餐 → 额度条目平铺成行，各用自己的令牌。
    #[tokio::test]
    async fn overview_merges_the_monitor_and_billing_channels() {
        let http = MockHttp::new();
        http.on(LIMIT_URL, 200, LIMIT_OK);
        http.on(SUBSCRIPTION_URL, 200, SUBSCRIPTION_OK);
        http.on(&billing_url(), 200, BALANCE_OK);

        let overview = overview_of(&http, &credential(&creds(&[]), Some(config())), false)
            .await
            .unwrap();
        let public = to_overview(&overview);

        assert_eq!(
            overview.source,
            "bigmodel.cn/api/monitor + zcode.z.ai/billing"
        );
        assert_eq!(overview.plans.len(), 2);
        assert_eq!(public.error, None);
        assert_eq!(public.plans.len(), 5);

        let duration = &public.plans[0];
        assert_eq!(duration.name, "GLM Coding Plan Lite");
        assert_eq!(duration.tier, "Lite");
        assert_eq!(duration.model, "使用时长（每 5 小时）");
        assert_eq!((duration.used, duration.total), (150.0, Some(600.0)));
        assert_eq!(duration.percent_used, 25.0);
        assert_eq!(duration.unit, "分钟");
        assert_eq!(duration.resets_at, Some(1_760_000_000_000));
        assert_eq!(public.plans[1].model, "提示次数（每 5 小时）");
        assert_eq!(public.plans[1].unit, "次");
        assert_eq!(
            public.plans[1].percent_used, 25.0,
            "没给百分比就按已用/总量算"
        );
        // 条目没有自己的重置时刻：落到套餐的有效期
        assert!(public.plans[1].resets_at.is_some());

        let model = &public.plans[3];
        assert_eq!(
            (
                model.name.as_str(),
                model.tier.as_str(),
                model.model.as_str()
            ),
            ("Start Plan", "Start Plan", "GLM-5.3")
        );
        assert_eq!(
            (model.used, model.total),
            (25_000_000.0, Some(100_000_000.0))
        );
        assert_eq!(model.unit, "token");
        assert_eq!(
            model.resets_at,
            Some(1_765_000_000_000),
            "秒级时间戳换成毫秒"
        );
        assert_eq!(public.plans[4].unit, "5M", "接口的英文量级文案原样透传");

        // 各走各的令牌：监控用 coding-plan key，余额用 JWT
        assert_eq!(
            http.last_header(LIMIT_URL, "Authorization").as_deref(),
            Some(format!("Bearer {MONITOR_KEY}").as_str())
        );
        assert_eq!(
            http.last_header(&billing_url(), "Authorization").as_deref(),
            Some(format!("Bearer {JWT}").as_str())
        );
    }

    /// 渠道选不出来时退回候选令牌：监控被拒不等于令牌坏了，余额通道能通就算读到。
    #[tokio::test]
    async fn overview_falls_back_to_candidate_tokens_when_no_channel_is_picked() {
        let http = MockHttp::new();
        http.on(LIMIT_URL, 401, "");
        http.on(&billing_url(), 200, BALANCE_OK);

        let overview = overview_of(&http, &credential(&creds(&[]), None), false)
            .await
            .unwrap();
        assert_eq!(overview.source, "zcode.z.ai/billing");
        assert_eq!(overview.plans.len(), 1);
        assert_eq!(
            http.call_count(LIMIT_URL),
            1,
            "第一个令牌就成功，不再往下试"
        );
    }

    #[tokio::test]
    async fn overview_reports_auth_expired_only_when_every_token_is_rejected() {
        let http = MockHttp::new();
        http.on(LIMIT_URL, 401, "");
        http.on(&billing_url(), 401, "");

        let err = overview_of(&http, &credential(&creds(&[]), None), false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::AuthExpired);
        assert!(err.message.contains("所有候选令牌"), "{}", err.message);
        assert_eq!(
            http.call_count(&billing_url()),
            2,
            "JWT 与 access token 各试一遍"
        );
    }

    #[tokio::test]
    async fn a_rate_limited_answer_is_not_mistaken_for_a_bad_login() {
        let http = MockHttp::new();
        http.on(LIMIT_URL, 200, r#"{"code":3002,"msg":"请求过于频繁"}"#);
        http.on(&billing_url(), 200, r#"{"code":3002,"msg":"请求过于频繁"}"#);
        let err = overview_of(&http, &credential(&creds(&[]), None), false)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::RateLimited);

        // HTTP 429 先退避重试，重试期间拿到结果就不算失败
        let http = MockHttp::new();
        http.on_sequence(LIMIT_URL, vec![(429, ""), (200, LIMIT_OK)]);
        http.on(SUBSCRIPTION_URL, 200, SUBSCRIPTION_OK);
        http.on(&billing_url(), 200, BALANCE_OK);
        let overview = overview_of(&http, &credential(&creds(&[]), Some(config())), false)
            .await
            .unwrap();
        assert_eq!(overview.plans.len(), 2);
        assert_eq!(http.call_count(LIMIT_URL), 2, "429 之后重试了一次");
    }

    /// 「没有套餐」是一种读数，不是失败：界面照实说没有可显示的额度。
    #[tokio::test]
    async fn having_no_plan_is_a_reading_not_a_failure() {
        let http = MockHttp::new();
        http.on(LIMIT_URL, 200, r#"{"code":401,"msg":"没有资格"}"#);
        http.on(
            &billing_url(),
            200,
            r#"{"code":200,"data":{"plans":[],"balances":[]}}"#,
        );
        let overview = overview_of(&http, &credential(&creds(&[]), None), false)
            .await
            .unwrap();
        let public = to_overview(&overview);
        assert!(public.plans.is_empty());
        assert_eq!(public.error, None);

        let http = MockHttp::new();
        http.on(LIMIT_URL, 200, r#"{"code":401,"msg":"不存在coding plan"}"#);
        let overview = overview_of(&http, &credential(&creds(&[]), Some(config())), true)
            .await
            .unwrap();
        // 新代际 + 智谱族：只有监控渠道，它说没有资格 → no_plan
        assert_eq!(overview.source, "no_plan");
    }

    #[test]
    fn balance_without_plan_structure_falls_back_to_summing_the_numbers() {
        let overview = normalize_balance(&json!({
            "code": 200,
            "data": {
                "total_units": 1000, "used_units": 250, "remaining_units": 750,
            }
        }));
        assert_eq!(overview.plans.len(), 1);
        let slot = &overview.plans[0];
        assert_eq!(slot.tier, None);
        assert_eq!(
            (slot.total, slot.used, slot.remaining),
            (Some(1000.0), Some(250.0), Some(750.0))
        );
        assert_eq!(slot.percent_used, Some(25.0));

        // 条目不带套餐 id、且只有一个套餐：条目归到这个套餐下
        let overview = normalize_balance(&json!({
            "data": {
                "plans": [{"plan_id": "lite-x", "status": "ACTIVE"}],
                "balances": [{"name": "GLM", "total_units": 10, "used_units": 4, "expires_at": 1765000000}],
            }
        }));
        assert_eq!(overview.plans.len(), 1);
        assert_eq!(overview.plans[0].items.len(), 1);
        assert_eq!(overview.plans[0].expire_at, Some(1_765_000_000_000));
        assert_eq!(
            to_overview(&overview).plans[0].unit,
            "",
            "总量不到一万时不需要量级提示"
        );

        // 归不到任何套餐的条目不丢：单列一个「其他额度」
        let overview = normalize_balance(&json!({
            "data": {
                "plans": [{"plan_id": "lite-x", "status": "active"}],
                "balances": [{"plan_id": "gift", "show_name": "赠送额度", "total_units": 100000000, "used_units": 0}],
            }
        }));
        assert_eq!(overview.plans.len(), 2);
        let other = &to_overview(&overview).plans[1];
        assert_eq!(
            (other.name.as_str(), other.model.as_str()),
            ("其他额度", "赠送额度")
        );
        assert_eq!(other.unit, "1亿", "接口没给单位时用量级提示");
    }

    #[test]
    fn expire_ms_accepts_seconds_milliseconds_and_date_strings() {
        use chrono::TimeZone;
        assert_eq!(
            expire_ms(&json!({ "expires_at": 1765000000 })),
            Some(1_765_000_000_000)
        );
        assert_eq!(
            expire_ms(&json!({ "expires_at": 1765000000123i64 })),
            Some(1_765_000_000_123)
        );
        assert_eq!(
            expire_ms(&json!({ "expires_at": "1765000000" })),
            Some(1_765_000_000_000)
        );
        assert_eq!(
            expire_ms(&json!({ "endTime": "2026-01-31T00:00:00+08:00" })),
            Some(
                chrono::DateTime::parse_from_rfc3339("2026-01-31T00:00:00+08:00")
                    .unwrap()
                    .timestamp_millis()
            )
        );
        assert_eq!(
            expire_ms(&json!({ "validEndTime": "2026-01-02 03:04:05" })),
            Some(
                chrono::Local
                    .with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
                    .single()
                    .unwrap()
                    .timestamp_millis()
            )
        );
        assert_eq!(expire_ms(&json!({ "expireTime": 0 })), None);
        assert_eq!(expire_ms(&json!({})), None);
    }

    #[test]
    fn merge_parts_drops_the_same_plan_seen_through_both_channels() {
        let mut monitor = normalize_quota_limit(
            &serde_json::from_str(LIMIT_OK).unwrap(),
            Some(&serde_json::from_str(SUBSCRIPTION_OK).unwrap()),
        );
        monitor.source = "bigmodel.cn/api/monitor".into();
        // 余额通道给出同档位同名的套餐（字段更少）：只留监控那份
        let mut billing = Overview {
            plans: vec![PlanSlot {
                tier: Some("Lite".into()),
                name: Some("GLM Coding Plan Lite".into()),
                items: vec![QuotaItem {
                    name: "重复条目".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        billing.source = "zcode.z.ai/billing".into();
        billing.refreshed_at = 7;
        let merged = merge_parts(&[monitor, billing]);
        assert_eq!(merged.plans.len(), 1);
        assert_eq!(merged.plans[0].items.len(), 3);
        assert_eq!(merged.refreshed_at, 7);
        assert_eq!(
            merged.source,
            "bigmodel.cn/api/monitor + zcode.z.ai/billing"
        );
    }

    /// 缓存读回：读不到的数（NaN）序列化成 null，读回仍是「未知」而不是 0。
    #[test]
    fn cached_overview_keeps_unknown_numbers_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let overview = ZcodeQuotaOverview {
            plans: vec![ZcodePlanQuota {
                name: "Lite".into(),
                tier: "Lite".into(),
                model: "GLM-5.3".into(),
                used: f64::NAN,
                total: None,
                unit: String::new(),
                percent_used: f64::NAN,
                resets_at: None,
            }],
            refreshed_at: 42,
            source: "zcode.z.ai/billing".into(),
            error: None,
        };
        store_sync(&db, "zcode:7", &overview);
        let back = cached(&db, "zcode:7").unwrap();
        assert!(back.plans[0].used.is_nan());
        assert!(back.plans[0].percent_used.is_nan());
        assert_eq!(
            (back.refreshed_at, back.source.as_str()),
            (42, "zcode.z.ai/billing")
        );
        assert_eq!(cached(&db, "zcode:none"), None);

        let mut rows = vec![
            AccountView::new(
                crate::app::accounts::AccountIdentity {
                    iid: "zcode:7".into(),
                    platform: "zcode".into(),
                    ..Default::default()
                },
                0,
            ),
            AccountView::new(
                crate::app::accounts::AccountIdentity {
                    iid: "qoder:u1".into(),
                    platform: "qoder".into(),
                    ..Default::default()
                },
                1,
            ),
        ];
        decorate(&db, &mut rows);
        assert!(rows[0].zcode_quota.is_some());
        assert!(rows[1].zcode_quota.is_none(), "别的平台不挂 ZCode 读数");
    }

    /// 批量刷新的计数口径：单个失败不中断整批，没凭据的直接跳过。
    #[tokio::test]
    async fn batch_counts_each_account_and_keeps_going_after_a_failure() {
        let row = |iid: &str, has_secret: bool| AccountView {
            has_secret,
            ..AccountView::new(
                crate::app::accounts::AccountIdentity {
                    iid: iid.into(),
                    platform: "zcode".into(),
                    ..Default::default()
                },
                0,
            )
        };
        let rows = vec![
            row("zcode:a", true),
            row("zcode:b", true),
            row("zcode:c", false),
        ];
        let refreshed = std::sync::atomic::AtomicUsize::new(0);
        let pushed = std::sync::atomic::AtomicUsize::new(0);
        let report = refresh_batch_with(
            &rows,
            "user",
            "batch-test",
            |iid| {
                refreshed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let iid = iid.to_string();
                async move {
                    if iid == "zcode:b" {
                        Err(AppError::new(ErrorKind::AuthExpired, "登录态已失效"))
                    } else {
                        Ok(failure_overview(&AppError::new(
                            ErrorKind::Provider,
                            "unused",
                        )))
                    }
                }
            },
            |_| {
                pushed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                async {}
            },
        )
        .await;
        assert_eq!(
            (
                report.total,
                report.refreshed,
                report.failed,
                report.skipped
            ),
            (3, 1, 1, 1)
        );
        assert_eq!(
            refreshed.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "没凭据的不发请求"
        );
        assert_eq!(
            pushed.load(std::sync::atomic::Ordering::Relaxed),
            2,
            "跳过的不重推账号行"
        );
        assert!(
            report.message.contains("成功 1 · 失败 1 · 跳过 1"),
            "{}",
            report.message
        );
        assert!(
            report.message.contains("登录态已失效"),
            "第一个失败的原因带进汇总"
        );
    }

    /// 「刷新积分」顺带刷的那一批：只挑这次刷新里的 ZCode 账号，别的平台不碰。
    #[test]
    fn credits_refresh_picks_only_zcode_accounts() {
        let pick = |iids: &[&str]| {
            alongside_credits(
                &iids
                    .iter()
                    .map(|iid| (*iid).to_string())
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            pick(&["workbuddy:a", "zcode:b", "qoder:c", "zcode:d@zai"]),
            vec!["zcode:b".to_string(), "zcode:d@zai".to_string()],
            "保持传入顺序"
        );
        assert!(
            pick(&["workbuddy:a", "ima:b"]).is_empty(),
            "没有 ZCode 账号就不刷"
        );
        assert!(pick(&[]).is_empty());
    }
}
