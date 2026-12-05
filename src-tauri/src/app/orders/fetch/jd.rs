//! 京东抓取：隐藏宿主等 `PSign`/`SHA256` 就绪 → 逐年逐页在页面里 fetch。
//!
//! 京东的 `pcorder_center_list` 需要 `h5st` 签名，算法在订单页自己的 JS 里
//! （`window.PSign.sign`），逆向成本高且随版本变化。所以签名交给页面算：
//! 宿主页加载订单中心，之后每页只是一次页面内 `fetch`。

use crate::app::cdp::BrowserMode;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::adapters;
use crate::app::orders::fetch::{FetchCtx, FetchOutcome, FetchProgress};
use crate::app::orders::session::{self, CdpSession};
use crate::app::orders::types::FetchRequest;
use chrono::{Datelike, Local};
use serde_json::Value;
use std::time::Duration;

const JD_ORDER_CENTER_URL: &str = "https://order.jd.com/center/list.action";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JdRange {
    Current,
    Year(i32),
}

/// `range='all'` 展开成逐年计划（今年用 `current`，往年用具体年份）。
fn resolve_year_ranges(
    range: Option<&str>,
    years: Option<u32>,
    current_year: i32,
) -> Vec<JdRange> {
    match range {
        Some("all") => {
            let n = years.unwrap_or(5).clamp(1, 10) as i32;
            (0..n)
                .map(|i| {
                    if i == 0 {
                        JdRange::Current
                    } else {
                        JdRange::Year(current_year - i)
                    }
                })
                .collect()
        }
        Some(text) if text.chars().all(|c| c.is_ascii_digit()) => text
            .parse::<i32>()
            .map(|year| vec![JdRange::Year(year)])
            .unwrap_or_else(|_| vec![JdRange::Current]),
        _ => vec![JdRange::Current],
    }
}

/// 年份码：今年 = 2，往年 = YYYY（`d` 参数语义）。
fn year_code(range: JdRange, current_year: i32) -> i64 {
    match range {
        JdRange::Current => 2,
        JdRange::Year(year) if year == current_year => 2,
        JdRange::Year(year) => year as i64,
    }
}

/// 页面内执行一次 `pcorder_center_list` 调用（自包含，可 stringify 注入）。
fn api_call_script(d: i64, page: u32) -> String {
    format!(
        r#"(async () => {{
  const getCookie = (n) => (document.cookie.match(new RegExp('(?:^|; )' + n + '=([^;]*)')) || [])[1] || ''
  const data = {{ page: {page}, s: 4096, d: {d} }}
  const params = {{
    appid: 'order-jd-com', functionId: 'pcorder_center_list', client: 'pc',
    clientVersion: '1.0.0', uuid: getCookie('__jda') || '', loginType: '3', t: Date.now()
  }}
  let h5st = ''
  try {{
    const signPayload = {{ ...params, body: window.SHA256(JSON.stringify(data)) }}
    const r = await window.PSign.sign(signPayload)
    h5st = (r && r.h5st) || ''
  }} catch (e) {{}}
  let jt = ''
  try {{
    jt = await new Promise((res, rej) => {{
      if (window.getJsToken) window.getJsToken(res, 200)
      else res('')
    }})
  }} catch (e) {{}}
  const qs = new URLSearchParams({{ ...params, source: 'pc_order_center', h5st }})
  if (jt) qs.set('x-api-eid-token', jt)
  const res = await fetch('https://api.m.jd.com/api?' + qs.toString(), {{
    method: 'POST',
    credentials: 'include',
    headers: {{ 'content-type': 'application/x-www-form-urlencoded' }},
    body: 'body=' + encodeURIComponent(JSON.stringify(data))
  }})
  return {{ status: res.status, text: (await res.text()).slice(0, 400000) }}
}})()"#
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JdVerdict {
    Ok,
    YearEnd,
    Login,
    Error,
}

/// 单页响应定性：区分「该年到底」「登录失效」「真异常」。
fn classify(body: &Value, pages_so_far: u64, raw: &str) -> JdVerdict {
    if body.get("data").is_some_and(|v| !v.is_null()) {
        return JdVerdict::Ok;
    }
    let lower = raw.to_lowercase();
    if lower.contains("passport")
        || lower.contains("login")
        || lower.contains("notlogin")
        || raw.contains("未登录")
        || raw.contains("登录")
    {
        return JdVerdict::Login;
    }
    // 前面已经成功取到过数据 → 空壳只能是页码越界
    if pages_so_far > 0 && adapters::jd::is_empty_page_shell(body) {
        return JdVerdict::YearEnd;
    }
    JdVerdict::Error
}

pub async fn fetch(ctx: &FetchCtx, request: &FetchRequest) -> Result<FetchOutcome> {
    let mut session = CdpSession::open("jd", JD_ORDER_CENTER_URL, BrowserMode::Offscreen).await?;
    let result = run(ctx, request, &mut session).await;
    session.close().await;
    result
}

async fn run(
    ctx: &FetchCtx,
    request: &FetchRequest,
    session: &mut CdpSession,
) -> Result<FetchOutcome> {
    let current_url = session.current_url().await.unwrap_or_default();
    if current_url.contains("passport.jd.com") || current_url.contains("/login") {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "京东登录态已失效，请重新扫码登录",
        ));
    }

    // 等 SPA 挂出签名器（最多 session_ready_timeout_secs）
    session
        .wait_truthy(
            "!!(window.PSign && window.PSign.sign && window.SHA256)",
            Duration::from_secs(ctx.settings.session_ready_timeout_secs),
            "京东订单页签名器",
        )
        .await?;

    let current_year = Local::now().year();
    let ranges = resolve_year_ranges(request.range.as_deref(), request.years, current_year);
    let mut pages = 0u64;
    let mut orders = 0u64;

    'outer: for (index, range) in ranges.iter().enumerate() {
        let d = year_code(*range, current_year);
        let year_label = match range {
            JdRange::Current => "今年".to_string(),
            JdRange::Year(year) => format!("{year} 年"),
        };
        for page in 1..=ctx.settings.max_pages {
            ctx.check_cancel()?;
            let raw = session
                .evaluate(
                    &api_call_script(d, page),
                    Duration::from_secs(ctx.settings.page_timeout_secs),
                )
                .await?;
            let status = raw.get("status").and_then(Value::as_u64).unwrap_or(0);
            if status != 200 {
                return Err(AppError::new(
                    ErrorKind::Provider,
                    format!("京东接口 HTTP {status}"),
                ));
            }
            let text = raw.get("text").and_then(Value::as_str).unwrap_or("");
            let json: Value = serde_json::from_str(text).unwrap_or(Value::Null);
            match classify(&json, pages, text) {
                JdVerdict::Login => {
                    return Err(AppError::new(
                        ErrorKind::AuthExpired,
                        "京东登录态已失效，请重新扫码登录",
                    ));
                }
                JdVerdict::YearEnd => {
                    ctx.progress(FetchProgress {
                        pages: Some(pages),
                        orders: Some(orders),
                        detail: Some(format!("{year_label}已到底（第 {page} 页无数据）")),
                        ..Default::default()
                    });
                    continue 'outer;
                }
                JdVerdict::Error => {
                    let head = text.trim().chars().take(200).collect::<String>();
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        if pages == 0 {
                            format!("京东接口返回异常数据：{head}（本次一单未取到，请确认登录态）")
                        } else {
                            format!("京东接口返回异常数据：{head}（第 {page} 页）")
                        },
                    ));
                }
                JdVerdict::Ok => {}
            }

            let parsed = adapters::jd::parse(&json)?;
            let count = parsed.orders.len() as u64;
            let all_known = ctx.all_known(&parsed.orders);
            pages += 1;
            orders += count;
            ctx.ingest(parsed.orders)?;
            ctx.progress(FetchProgress {
                pages: Some(pages),
                orders: Some(orders),
                detail: Some(format!(
                    "第 {}/{} 年 · {year_label} 第 {page} 页 · 已抓 {orders} 单",
                    index + 1,
                    ranges.len()
                )),
                ..Default::default()
            });
            if all_known {
                ctx.progress(FetchProgress {
                    message: Some("增量同步：本页无新订单，已停止翻页".into()),
                    ..Default::default()
                });
                break 'outer;
            }
            // 不满 20 条 = 该年度到底
            if count < 20 {
                continue 'outer;
            }
            tokio::time::sleep(Duration::from_millis(ctx.settings.page_delay_ms)).await;
        }
    }

    let nickname = session
        .cookies(&["https://www.jd.com"])
        .await
        .map(|cookies| session::nickname_of(&cookies, &["unick", "pin"]))
        .unwrap_or_default();
    Ok(FetchOutcome {
        pages,
        orders,
        nickname,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn year_ranges_expand() {
        assert_eq!(
            resolve_year_ranges(Some("all"), Some(3), 2026),
            vec![
                JdRange::Current,
                JdRange::Year(2025),
                JdRange::Year(2024)
            ]
        );
        assert_eq!(
            resolve_year_ranges(Some("2024"), None, 2026),
            vec![JdRange::Year(2024)]
        );
        assert_eq!(
            resolve_year_ranges(None, None, 2026),
            vec![JdRange::Current]
        );
    }

    #[test]
    fn year_code_maps_current_to_two() {
        assert_eq!(year_code(JdRange::Current, 2026), 2);
        assert_eq!(year_code(JdRange::Year(2026), 2026), 2);
        assert_eq!(year_code(JdRange::Year(2024), 2026), 2024);
    }

    #[test]
    fn classify_distinguishes_year_end_from_login() {
        assert_eq!(
            classify(&json!({ "data": { "orderList": [] } }), 0, ""),
            JdVerdict::Ok
        );
        assert_eq!(
            classify(
                &json!({ "success": true, "traceId": "x" }),
                3,
                r#"{"success":true}"#
            ),
            JdVerdict::YearEnd
        );
        assert_eq!(
            classify(&json!({}), 3, r#"{"url":"https://passport.jd.com/login"}"#),
            JdVerdict::Login
        );
        assert_eq!(classify(&json!({}), 0, "{}"), JdVerdict::Error);
    }
}
