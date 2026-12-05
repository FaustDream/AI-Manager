//! 拼多多抓取：Cookie 直连 + `offset` 游标翻页；不完整时截获页面 `anti_content` 走第二通道。
//!
//! 关键语义（Reflow 2026-11-01 逆向 `react_orders` 后定型）：
//! - v4 分页的真实游标 = **上一批最后一条订单自己的 `offset`**（fallback `order_sn`），
//!   不是页号 × 30；
//! - 用对游标后不需要 `anti_content`，纯 Cookie 直连可翻全量；
//! - `anti_content` 通道保留为风控兜底（每页 10 条）。

use crate::app::cdp::BrowserMode;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::net::{Http, HttpRequest};
use crate::app::orders::adapters;
use crate::app::orders::fetch::{FetchCtx, FetchOutcome, FetchProgress};
use crate::app::orders::session::{self, CdpSession};
use crate::app::orders::types::FetchRequest;
use serde_json::{json, Value};
use std::time::Duration;

const PDD_ORDER_URL: &str = "https://mobile.yangkeduo.com/proxy/api/api/aristotle/order_list_v4";
const PDD_HOME_URL: &str = "https://mobile.yangkeduo.com/orders.html";
const PDD_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

fn request_headers(cookie: &str, token: &str) -> Vec<(String, String)> {
    let mut out = vec![
        (
            "content-type".into(),
            "application/json;charset=UTF-8".into(),
        ),
        ("accept".into(), "application/json, text/plain, */*".into()),
        ("origin".into(), "https://mobile.yangkeduo.com".into()),
        ("referer".into(), PDD_HOME_URL.into()),
        ("user-agent".into(), PDD_UA.into()),
        ("cookie".into(), cookie.to_string()),
    ];
    if !token.is_empty() {
        out.push(("AccessToken".into(), token.to_string()));
        out.push(("token".into(), token.to_string()));
    }
    out
}

pub async fn fetch(ctx: &FetchCtx, _request: &FetchRequest) -> Result<FetchOutcome> {
    let mut session = CdpSession::open("pdd", PDD_HOME_URL, BrowserMode::Offscreen).await?;
    let result = run(ctx, &mut session).await;
    session.close().await;
    result
}

async fn run(ctx: &FetchCtx, session: &mut CdpSession) -> Result<FetchOutcome> {
    session.wait_ready(Duration::from_secs(20)).await.ok();
    let cookies = session
        .cookies(&["https://mobile.yangkeduo.com"])
        .await?;
    let token = session::cookie_value(&cookies, "PDDAccessToken");
    if token.is_empty() {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "拼多多未登录（分区里没有 PDDAccessToken），请先扫码登录",
        ));
    }
    let cookie = session::cookie_string(&cookies, "yangkeduo", &["PDDAccessToken", "pdd_user_id"]);
    let pdduid = session::cookie_value(&cookies, "pdd_user_id");
    let url = format!("{PDD_ORDER_URL}?pdduid={pdduid}");
    let headers = request_headers(&cookie, &token);
    let http = crate::app::net::RealHttp::new();
    let size = ctx.settings.page_size.clamp(10, 100);

    let mut cursor: Option<String> = None;
    let mut pages = 0u64;
    let mut orders = 0u64;
    let mut complete = false;
    loop {
        ctx.check_cancel()?;
        let json = direct_page(&http, &url, &headers, cursor.as_deref(), size).await?;
        let parsed = adapters::pdd::parse(&json)?;
        let count = parsed.orders.len() as u64;
        let all_known = ctx.all_known(&parsed.orders);
        let next = parsed.next_cursor.clone();
        pages += 1;
        orders += count;
        ctx.ingest(parsed.orders)?;
        ctx.progress(FetchProgress {
            pages: Some(pages),
            orders: Some(orders),
            detail: Some(format!("已抓取 {pages} 页 · {orders} 单")),
            ..Default::default()
        });
        if all_known {
            complete = true;
            break;
        }
        // 抓到底：空页 / 末页不满页
        if count == 0 || count < size as u64 {
            complete = true;
            break;
        }
        let Some(next) = next else {
            break;
        };
        // 服务端无视游标（一直回同一批）→ 交给 anti_content 通道
        if cursor.as_deref() == Some(next.as_str()) {
            break;
        }
        cursor = Some(next);
        if pages >= ctx.settings.max_pages as u64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(ctx.settings.page_delay_ms)).await;
    }

    // 直连不完整 → 截获页面 anti_content 走第二通道
    if !complete && !ctx.is_cancelled() {
        ctx.progress(FetchProgress {
            message: Some("直连通道不完整，尝试页面风控参数通道…".into()),
            ..Default::default()
        });
        if let Some(ac) = capture_anti_content().await? {
            let outcome = fetch_with_ac(ctx, &http, &url, &headers, &ac, &mut pages, &mut orders).await?;
            complete = outcome;
        }
    }

    if !complete && orders == 0 {
        return Err(AppError::new(
            ErrorKind::Provider,
            "拼多多接口直连失败（无可用响应），请稍后重试",
        ));
    }
    let nickname = session::nickname_of(&cookies, &["pdd_user_name"]);
    Ok(FetchOutcome {
        pages,
        orders,
        nickname,
    })
}

async fn direct_page(
    http: &dyn Http,
    url: &str,
    headers: &[(String, String)],
    cursor: Option<&str>,
    size: u32,
) -> Result<Value> {
    let mut body = json!({
        "type": "all",
        "page": 1,
        "size": size,
        "origin_host_name": "mobile.yangkeduo.com"
    });
    if let Some(cursor) = cursor {
        body["offset"] = json!(cursor);
    }
    let mut req = HttpRequest::post(url);
    req.headers = headers.to_vec();
    req.body = Some(body.to_string());
    let resp = http.send(req).await?;
    if resp.status != 200 {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("拼多多接口 HTTP {}", resp.status),
        ));
    }
    resp.json()
}

async fn fetch_with_ac(
    ctx: &FetchCtx,
    http: &dyn Http,
    url: &str,
    headers: &[(String, String)],
    anti_content: &str,
    pages: &mut u64,
    orders: &mut u64,
) -> Result<bool> {
    let mut page = 1u32;
    let mut complete = false;
    loop {
        ctx.check_cancel()?;
        let body = json!({
            "type": "all",
            "page": page,
            "origin_host_name": "mobile.yangkeduo.com",
            "scene": "order_list_h5",
            "page_from": 0,
            "front_env": 1,
            "pay_front_supports": [],
            "anti_content": anti_content
        });
        let mut req = HttpRequest::post(url);
        req.headers = headers.to_vec();
        req.body = Some(body.to_string());
        let resp = http.send(req).await?;
        if resp.status != 200 {
            break;
        }
        let json = resp.json()?;
        let parsed = adapters::pdd::parse(&json)?;
        let count = parsed.orders.len() as u64;
        *pages += 1;
        *orders += count;
        ctx.ingest(parsed.orders)?;
        ctx.progress(FetchProgress {
            pages: Some(*pages),
            orders: Some(*orders),
            detail: Some(format!("风控参数通道第 {page} 页 · 本页 {count} 单")),
            ..Default::default()
        });
        // scene 模式每页 10 条
        if count < 10 {
            complete = true;
            break;
        }
        page += 1;
        if page > 300 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(ctx.settings.page_delay_ms)).await;
    }
    Ok(complete)
}

/// 打开订单页让拼多多自己发一次订单请求，截获 `anti_content`。
async fn capture_anti_content() -> Result<Option<String>> {
    let mut session = CdpSession::open("pdd", PDD_HOME_URL, BrowserMode::Offscreen).await?;
    session.add_init_script(PDD_HOOK).await.ok();
    session.navigate(PDD_HOME_URL).await.ok();
    session.wait_ready(Duration::from_secs(20)).await.ok();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let value = session
            .evaluate("window.__reflowPddAc || null", Duration::from_secs(8))
            .await
            .unwrap_or(Value::Null);
        if let Some(ac) = value.get("ac").and_then(Value::as_str) {
            if ac.len() > 32 {
                let ac = ac.to_string();
                session.close().await;
                return Ok(Some(ac));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    session.close().await;
    Ok(None)
}

/// 页面内 hook：记录页面自己发出的 `order_list_v4` 请求体里的 `anti_content`。
/// 先于页面脚本执行（`Page.addScriptToEvaluateOnNewDocument`）。
const PDD_HOOK: &str = r#";(function () {
  try {
    window.__reflowPddAc = null;
    const record = (url, body) => {
      try {
        if (String(url).indexOf('order_list_v4') === -1 || typeof body !== 'string') return;
        const j = JSON.parse(body);
        if (j && j.anti_content) {
          window.__reflowPddAc = { ac: j.anti_content, ts: Date.now() };
        }
      } catch (e) {}
    };
    const origFetch = window.fetch;
    if (origFetch) {
      window.fetch = function (input, init) {
        try {
          const url = typeof input === 'string' ? input : (input && input.url) || '';
          const body = init && typeof init.body === 'string' ? init.body : null;
          record(url, body);
        } catch (e) {}
        return origFetch.apply(this, arguments);
      };
    }
    const origOpen = XMLHttpRequest.prototype.open;
    const origSend = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = function (m, u) {
      this.__u = u;
      return origOpen.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function (b) {
      record(this.__u, b);
      return origSend.apply(this, arguments);
    };
  } catch (e) {}
})()"#;
