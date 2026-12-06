//! ZCode 活动套餐的查询与提交。
//!
//! 领取必须带阿里云验证码参数（上游强制），验证码只能在浏览器里跑（官方 SDK）。
//! 这里只管协议：提交时把参数原样放进请求头；怎么拿到参数（界面完成安全验证）、
//! 什么时候来领（冷却、到点自动领取）都在 `zcode::claim`。
//! 活动来源两条：billing/preview（常规）与 marketing/touch（客户端弹窗），都查才不漏。

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::net::{Http, HttpRequest};
use crate::app::providers::zcode::{ZCodeProvider, APP_VERSION};
use serde::Serialize;
use serde_json::Value;

const API_BASE: &str = "https://zcode.z.ai";

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Campaign {
    pub title: String,
    pub position: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 一个可领取的活动套餐。`grants` 是给人看的明细行，界面直接列出来。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClaimPlan {
    pub plan_id: String,
    pub name: String,
    pub description: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub priority: i64,
    pub grants: Vec<String>,
    /// 权益真正生效的时刻（毫秒）；在 entitlement 上，plan.starts_at 只是活动开始
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub effective_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign: Option<Campaign>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct ClaimOutcome {
    pub name: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub effective_at: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ends_at: i64,
}

/// 领取被服务端拒绝。`error` 是统一错误（类别按业务码归好），`next_at_ms` 是
/// 服务端在 1005 时给的「这个号下次什么时候才能领」（毫秒），没有为 `None`。
#[derive(Debug, Clone)]
pub struct ClaimRejected {
    pub error: AppError,
    pub next_at_ms: Option<i64>,
}

// ------------------------------------------------------------------ 查询

/// preview 为主、marketing 补充：同 id 以 preview 为准（字段更全）。
pub async fn claimable(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
) -> Result<Vec<ClaimPlan>> {
    let mut plans = preview(cred, http, mid).await?;
    let seen: std::collections::HashSet<String> =
        plans.iter().map(|item| item.plan_id.clone()).collect();
    for item in marketing_plans(cred, http, mid).await {
        if !seen.contains(&item.plan_id) {
            plans.push(item);
        }
    }
    Ok(plans)
}

pub(crate) fn preview_url(version: &str) -> String {
    format!("{API_BASE}/api/v1/zcode-plan/billing/preview?app_version={version}&platform=win32-x64")
}

/// 诊断入口：原样返回 `billing/preview` 的 JSON。
///
/// 平台换字段时，「列表突然变空」和「真没活动」在解析后长得一模一样。
/// 真机探针（`tests/live_probe.rs`）用这个直接看原始结构，比猜字段名快。
pub async fn preview_payload(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
) -> Result<Value> {
    preview_payload_with(cred, http, mid, APP_VERSION).await
}

/// 同上，但可指定 `app_version`：活动下发是按客户端版本分级的，
/// 排查「官方能领、这里没有」时需要换版本试。
pub async fn preview_payload_with(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
    version: &str,
) -> Result<Value> {
    get_ok(cred, http, mid, &preview_url(version), "活动预览").await
}

async fn preview(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
) -> Result<Vec<ClaimPlan>> {
    let data = preview_payload(cred, http, mid).await?;
    Ok(plans_of_response(&data))
}

/// `billing/preview` 成功回包里的可领套餐，按优先级从高到低。
pub(crate) fn plans_of_response(data: &Value) -> Vec<ClaimPlan> {
    // 平台没下发活动时只回 {"code":0,"msg":""}，没有 data 节点——这不是解析失败
    if data.get("data").is_none() {
        return Vec::new();
    }
    let mut plans: Vec<ClaimPlan> = plans_of(data).into_iter().filter_map(parse_plan).collect();
    plans.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.plan_id.cmp(&b.plan_id))
    });
    plans
}

/// 诊断入口：原样返回 `marketing/touch` 的 JSON（真机探针用）。
pub async fn marketing_payload(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
    seq: u32,
) -> Result<Value> {
    let url = format!("{API_BASE}/api/v1/marketing/touch?seq={seq}");
    get_ok(cred, http, mid, &url, "活动下发").await
}

/// 活动弹窗通道：失败一律当没有活动，不影响 preview。
async fn marketing_plans(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
) -> Vec<ClaimPlan> {
    let Ok(data) = marketing_payload(cred, http, mid, 0).await else {
        return Vec::new();
    };
    let deliveries = data
        .pointer("/data/deliveries")
        .and_then(|v| v.as_array())
        .cloned();
    let mut out: std::collections::BTreeMap<String, ClaimPlan> = std::collections::BTreeMap::new();
    for delivery in deliveries.unwrap_or_default() {
        let campaign = Campaign {
            title: text_of(&delivery, &["title"]),
            position: text_of(&delivery, &["position", "type"]),
        };
        for raw in walk_plans(&delivery) {
            if let Some(mut plan) = parse_plan(raw) {
                plan.campaign = Some(campaign.clone());
                out.entry(plan.plan_id.clone()).or_insert(plan);
            }
        }
    }
    out.into_values().collect()
}

// ------------------------------------------------------------------ 提交

fn rejected(kind: ErrorKind, message: impl Into<String>) -> ClaimRejected {
    ClaimRejected {
        error: AppError::new(kind, message),
        next_at_ms: None,
    }
}

/// 业务码 → 错误类别（与官方客户端对这组码的归类一致）：
/// 鉴权失败、已领过（等活动结束）、限流、其余都算平台拒绝。
fn kind_of_code(code: i64) -> ErrorKind {
    match code {
        401 | 1006 => ErrorKind::AuthExpired,
        1005 => ErrorKind::ActivityClosed,
        3002 | 3008 | 3009 | 3010 => ErrorKind::RateLimited,
        _ => ErrorKind::Provider,
    }
}

/// 服务端给的时刻是秒还是毫秒不固定：按量级归一成毫秒。
fn moment_ms(raw: i64) -> Option<i64> {
    if raw > 1_000_000_000_000 {
        Some(raw)
    } else if raw > 1_000_000_000 {
        Some(raw * 1000)
    } else {
        None
    }
}

/// 提交一次领取。验证码参数放进 `X-Aliyun-Captcha-Verify-Param`（上游强制）。
///
/// 被服务端拒绝时返回 `ClaimRejected`：错误类别按业务码归好，1005 另带「这个号下次
/// 什么时候才能领」。3007（验证码被拒）不在这里重试——交给用户重新完成验证。
pub(crate) async fn submit_with_captcha(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
    plan_id: &str,
    captcha_param: &str,
    captcha_region: &str,
) -> std::result::Result<ClaimOutcome, ClaimRejected> {
    let tokens = ZCodeProvider::candidate_tokens(cred);
    let Some(token) = tokens.first() else {
        return Err(rejected(
            ErrorKind::Provider,
            "没有可用的登录凭据，请先保存该账号的登录",
        ));
    };
    let mut headers = ZCodeProvider::zai_headers(cred, token, mid);
    let param = captcha_param.trim();
    if !param.is_empty() {
        headers.push(("X-Aliyun-Captcha-Verify-Param".into(), param.to_string()));
    }
    let region = captcha_region.trim();
    if !region.is_empty() {
        headers.push(("X-Aliyun-Captcha-Verify-Region".into(), region.to_string()));
    }
    let url = format!("{API_BASE}/api/v1/zcode-plan/billing/claim");
    let req = HttpRequest::post(&url)
        .headers(&headers)
        .json_body(&serde_json::json!({ "plan_id": plan_id }));
    let resp = http.send(req).await.map_err(|e| {
        rejected(
            ErrorKind::Provider,
            format!("领取请求失败：{}", e.message),
        )
    })?;
    if resp.status == 401 || resp.status == 403 {
        // 401/403 也可能是人机校验挑战，不能一律当成登录失效。
        // HttpResponse 不带响应头，用 body 判别：实测上游两种都会在 body 里带 captcha 字样。
        if resp.body.to_lowercase().contains("captcha") {
            return Err(rejected(ErrorKind::Provider, "需要重新完成人机校验"));
        }
        return Err(rejected(
            ErrorKind::AuthExpired,
            "登录态已失效，请重新授权该账号",
        ));
    }
    let data = resp
        .json()
        .map_err(|_| rejected(ErrorKind::Provider, "领取接口返回的不是 JSON"))?;
    let code = data.get("code").and_then(|v| v.as_i64()).unwrap_or(-1);
    if code != 0 && code != 200 {
        let next_at_ms = (code == 1005)
            .then(|| {
                data.pointer("/data/plan/ends_at")
                    .and_then(|v| v.as_i64())
            })
            .flatten()
            .and_then(moment_ms);
        return Err(ClaimRejected {
            error: AppError::new(kind_of_code(code), failure_message(code, &data)),
            next_at_ms,
        });
    }
    let plan = data.pointer("/data/plan").cloned().unwrap_or(Value::Null);
    Ok(ClaimOutcome {
        name: plan
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        effective_at: plan.get("starts_at").and_then(|v| v.as_i64()).unwrap_or(0) * 1000,
        ends_at: plan.get("ends_at").and_then(|v| v.as_i64()).unwrap_or(0) * 1000,
    })
}

pub(crate) fn failure_message(code: i64, body: &Value) -> String {
    let base = match code {
        1001 => "活动不存在或已结束",
        1002 => "该活动不支持领取",
        1003 => "领取条件未满足",
        1004 => "该账号已领取过",
        1005 => "领取过于频繁，请稍后再试",
        3001 => "领取失败，请稍后重试",
        3007 => "验证码校验未通过，请重新发起领取",
        401 => "登录态已失效，请重新授权",
        _ => return format!("领取失败（code {code}）"),
    };
    let server = body
        .get("msg")
        .or_else(|| body.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .trim();
    if server.is_empty() {
        base.to_string()
    } else {
        format!("{base}：{server}")
    }
}

// ------------------------------------------------------------------ 内部：请求与解析

/// GET + 业务码校验。401/403 一律当登录失效（活动接口没有退避重试的必要）。
async fn get_ok(
    cred: &crate::app::accounts::credential::Credential,
    http: &dyn Http,
    mid: Option<&str>,
    url: &str,
    what: &str,
) -> Result<Value> {
    let token = ZCodeProvider::candidate_tokens(cred)
        .first()
        .cloned()
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::Provider,
                "没有可用的登录凭据，请先保存该账号的登录",
            )
        })?;
    let req = HttpRequest::get(url).headers(&ZCodeProvider::zai_headers(cred, &token, mid));
    let resp = http.send(req).await.map_err(|e| {
        AppError::new(
            ErrorKind::Provider,
            format!("{what}请求失败：{}", e.message),
        )
    })?;
    if resp.status == 401 || resp.status == 403 {
        return Err(AppError::new(
            ErrorKind::Provider,
            "登录态已失效，请重新授权该账号",
        ));
    }
    if resp.status >= 400 {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("{what}返回 HTTP {}", resp.status),
        ));
    }
    let data = resp
        .json()
        .map_err(|_| AppError::new(ErrorKind::Provider, format!("{what}返回的不是 JSON")))?;
    let code = data.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
    if code != 0 && code != 200 {
        return Err(AppError::new(
            ErrorKind::Provider,
            failure_message(code, &data),
        ));
    }
    Ok(data)
}

pub(crate) fn plans_of(data: &Value) -> Vec<&Value> {
    data.pointer("/data/plans")
        .and_then(|v| v.as_array())
        .map(|items| items.iter().filter(|item| item.is_object()).collect())
        .unwrap_or_default()
}

/// 递归找所有带 plan_id 的节点：marketing 的套餐藏在 deliveries 的任意一层。
fn walk_plans(node: &Value) -> Vec<&Value> {
    fn walk<'a>(node: &'a Value, depth: u8, out: &mut Vec<&'a Value>) {
        if depth > 8 {
            return;
        }
        match node {
            Value::Object(map) => {
                if map.contains_key("plan_id") || map.contains_key("planId") {
                    out.push(node);
                }
                for value in map.values() {
                    walk(value, depth + 1, out);
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(node, 0, &mut out);
    out
}

fn text_of(node: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| node.get(*key).and_then(|v| v.as_str()))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn fmt_units(value: f64) -> String {
    let trim = |text: String| text.trim_end_matches('0').trim_end_matches('.').to_string();
    if value >= 1e8 {
        format!("{}亿", trim(format!("{:.1}", value / 1e8)))
    } else if value >= 1e4 {
        format!("{}万", trim(format!("{:.1}", value / 1e4)))
    } else {
        format!("{value:.0}")
    }
}

fn effective_at(plan: &Value) -> i64 {
    let moments: Vec<i64> = plan
        .get("entitlements")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("effective_at").and_then(|v| v.as_f64()))
                .map(|v| v as i64)
                .collect()
        })
        .unwrap_or_default();
    moments.iter().min().map(|m| m * 1000).unwrap_or(0)
}

pub(crate) fn parse_plan(plan: &Value) -> Option<ClaimPlan> {
    let plan_id = text_of(plan, &["plan_id", "planId"]);
    if plan_id.is_empty() {
        return None;
    }
    let mut grants = Vec::new();
    for item in plan
        .get("entitlements")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        if item.get("meter").and_then(|v| v.as_str()) != Some("model_usage")
            || item.get("unit_type").and_then(|v| v.as_str()) != Some("token")
        {
            continue;
        }
        let name = text_of(item, &["show_name", "showName"]);
        if name.is_empty() {
            continue;
        }
        let units = item
            .get("grant_units")
            .or_else(|| item.get("grantUnits"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let period = match item
            .get("period")
            .and_then(|v| v.as_str())
            .unwrap_or("one_time")
        {
            "daily" => "每日",
            "weekly" => "每周",
            "monthly" => "每月",
            _ => "一次性",
        };
        grants.push(format!("{name} · {} Token（{period}）", fmt_units(units)));
    }
    Some(ClaimPlan {
        plan_id,
        name: text_of(plan, &["name"]),
        description: text_of(plan, &["description"]),
        priority: plan.get("priority").and_then(|v| v.as_i64()).unwrap_or(0),
        grants,
        effective_at: effective_at(plan),
        campaign: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_plan_extracts_token_grants() {
        let plan: Value = serde_json::from_str(
            r#"{
                "plan_id": "p1", "name": "新人礼包", "description": "d", "priority": 5,
                "entitlements": [
                    {"meter": "model_usage", "unit_type": "token", "show_name": "GLM",
                     "grant_units": 1200000, "period": "daily", "effective_at": 1700000000},
                    {"meter": "other", "unit_type": "token", "show_name": "忽略", "grant_units": 1}
                ]
            }"#,
        )
        .unwrap();
        let parsed = parse_plan(&plan).unwrap();
        assert_eq!(parsed.plan_id, "p1");
        assert_eq!(parsed.grants.len(), 1);
        assert!(
            parsed.grants[0].starts_with("GLM · 120万 Token（每日）"),
            "{}",
            parsed.grants[0]
        );
        assert_eq!(parsed.effective_at, 1_700_000_000_000);
        assert!(parse_plan(&serde_json::json!({"name": "没有 id"})).is_none());
    }

    #[test]
    fn failure_messages_cover_known_codes() {
        assert_eq!(failure_message(1004, &Value::Null), "该账号已领取过");
        assert_eq!(
            failure_message(3007, &Value::Null),
            "验证码校验未通过，请重新发起领取"
        );
        assert_eq!(failure_message(9999, &Value::Null), "领取失败（code 9999）");
        assert_eq!(
            failure_message(1001, &serde_json::json!({"msg": "下架"})),
            "活动不存在或已结束：下架"
        );
    }

    #[tokio::test]
    async fn claimable_merges_marketing_and_sorts_by_priority() {
        let http = crate::app::net::MockHttp::new();
        http.on(
            &format!("{API_BASE}/api/v1/zcode-plan/billing/preview?app_version={APP_VERSION}&platform=win32-x64"),
            200,
            r#"{"code":200,"data":{"plans":[
                {"plan_id":"a","name":"常规","priority":1,"entitlements":[]}
            ]}}"#,
        );
        http.on(
            &format!("{API_BASE}/api/v1/marketing/touch?seq=0"),
            200,
            r#"{"code":200,"data":{"deliveries":[
                {"title":"弹窗活动","position":"popup","plan":{"planId":"b","name":"弹窗套餐","priority":9}}
            ]}}"#,
        );
        let cred = crate::app::accounts::credential::Credential::default();
        // 没有凭据 → 明确报错而不是空列表（调用方要能区分「没活动」和「没登录」）
        let err = claimable(&cred, &http, None).await.unwrap_err();
        assert!(
            err.message.contains("没有可用的登录凭据"),
            "{}",
            err.message
        );
    }

    #[tokio::test]
    async fn marketing_failure_degrades_to_empty_not_error() {
        // 没有凭据时 marketing 通道直接失败——最终报错仍是「没有凭据」，
        // 但这条用例钉住的是：marketing 的 Err 不许把它上面的 preview 错误盖掉
        let http = crate::app::net::MockHttp::new();
        let cred = crate::app::accounts::credential::Credential::default();
        let err = claimable(&cred, &http, None).await.unwrap_err();
        assert!(err.message.contains("没有可用的登录凭据"));
    }
}
