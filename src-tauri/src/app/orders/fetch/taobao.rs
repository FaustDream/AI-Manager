//! 淘宝抓取：隐藏页预热 → mtop H5 直连（本地 md5 签名）→ 协议树翻页，
//! 再用网页版 `asyncBought` 补外卖/本地生活单。
//!
//! 签名是公开稳定的：`sign = md5(token & t & appKey & dataJson)`，
//! token 取 Cookie `_m_h5_tk` 的第一段。token 缺失/过期时网关会在 `set-cookie`
//! 里下发新的，用它重签一次即可。

use crate::app::cdp::BrowserMode;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::net::{Http, HttpRequest};
use crate::app::orders::adapters;
use crate::app::orders::fetch::{FetchCtx, FetchOutcome, FetchProgress};
use crate::app::orders::session::{self, CdpSession};
use crate::app::orders::types::FetchRequest;
use crate::app::timeutil::now_ms;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::time::Duration;

const MTOP_API: &str = "mtop.taobao.order.queryboughtlistV2";
const MTOP_APP_KEY: &str = "12574478";
const MTOP_ORIGIN: &str = "https://buyertrade.taobao.com";
const MTOP_REFERER: &str = "https://buyertrade.taobao.com/trade/itemlist/list_bought_items.htm";
const TAOBAO_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
/// 鉴权 Cookie 必须排在头最前：长 Cookie 头被截断时丢的是末尾。
const AUTH_COOKIES: &[&str] = &["_m_h5_tk", "_m_h5_tk_enc", "cookie2", "unb", "_tb_token_"];

fn md5_hex(text: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// `encodeURIComponent` 语义（空格是 %20，不是 +）。
fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn mtop_token(cookie: &str) -> String {
    for pair in cookie.split(';') {
        let pair = pair.trim();
        if let Some(value) = pair.strip_prefix("_m_h5_tk=") {
            let token = value.split('_').next().unwrap_or("");
            if token.len() >= 16 && token.chars().all(|c| c.is_ascii_hexdigit()) {
                return token.to_string();
            }
        }
    }
    String::new()
}

fn strip_mtop_token(cookie: &str) -> String {
    cookie
        .split("; ")
        .filter(|pair| !pair.is_empty() && !pair.starts_with("_m_h5_tk=") && !pair.starts_with("_m_h5_tk_enc="))
        .collect::<Vec<_>>()
        .join("; ")
}

fn merge_cookie_pairs(cookie: &str, pairs: &[String]) -> String {
    let dropped: Vec<&str> = pairs
        .iter()
        .map(|pair| pair.split('=').next().unwrap_or(""))
        .collect();
    let rest: Vec<&str> = cookie
        .split("; ")
        .filter(|pair| !pair.is_empty() && !dropped.contains(&pair.split('=').next().unwrap_or("")))
        .collect();
    let mut out: Vec<String> = pairs.to_vec();
    out.extend(rest.iter().map(|s| s.to_string()));
    out.join("; ")
}

fn token_pairs_from_headers(headers: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (key, value) in headers {
        if !key.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        if let Some(pair) = value.split(';').next() {
            if pair.starts_with("_m_h5_tk=") || pair.starts_with("_m_h5_tk_enc=") {
                out.push(pair.to_string());
            }
        }
    }
    out
}

fn ret_text(json: &Value) -> String {
    match json.get("ret") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect::<Vec<_>>()
            .join(";"),
        Some(other) => other.as_str().unwrap_or("").to_string(),
        None => String::new(),
    }
}

fn is_token_error(ret: &str) -> bool {
    [
        "FAIL_SYS_TOKEN_EMPTY",
        "FAIL_SYS_TOKEN_EXPIRED",
        // 阿里官方把 EXPIRED 拼成了 EXOIRED，线上仍在返回
        "FAIL_SYS_TOKEN_EXOIRED",
        "FAIL_SYS_TOKEN_ILLEGAL",
        "TOKEN_FORBIDDEN",
    ]
    .iter()
    .any(|word| ret.contains(word))
}

fn is_session_expired(ret: &str) -> bool {
    ret.contains("FAIL_SYS_SESSION_EXPIRED")
}

fn is_user_validate(ret: &str) -> bool {
    ret.contains("FAIL_SYS_USER_VALIDATE")
        || ret.contains("RGV587_FLAG")
        || ret.contains("FAIL_SYS_ANTI")
}

/// 拉一页 mtop。token 引导/会话自愈都在这里，调用方只管翻页。
async fn mtop_page(
    ctx: &FetchCtx,
    http: &dyn Http,
    cookie: &mut String,
    page: u32,
) -> Result<Value> {
    let data = json!({
        "tabCode": "all",
        "page": page,
        "OrderType": "OrderList",
        "appName": "tborder",
        "appVersion": "3.0",
        "condition": "{\"directRouteToTm2Scene\":\"1\"}",
        "__needlessClearProtocol__": true
    });
    let data_json = data.to_string();
    let mut attempt = 0;
    loop {
        ctx.check_cancel()?;
        let token = mtop_token(cookie);
        let t = now_ms().to_string();
        let sign = md5_hex(&format!("{token}&{t}&{MTOP_APP_KEY}&{data_json}"));
        let url = format!(
            "https://h5api.m.taobao.com/h5/{MTOP_API}/1.0/?jsv=2.7.2&appKey={MTOP_APP_KEY}&t={t}&sign={sign}&v=1.0&ecode=1&timeout=8000&dataType=json&valueType=original&ttid=1@tbwang_mac_1.0.0#pc&needLogin=true&type=originaljson&isHttps=1&needRetry=true&api={MTOP_API}"
        );
        let mut req = HttpRequest::post(url);
        req.headers = vec![
            (
                "content-type".into(),
                "application/x-www-form-urlencoded".into(),
            ),
            ("accept".into(), "application/json".into()),
            ("origin".into(), MTOP_ORIGIN.into()),
            ("referer".into(), MTOP_REFERER.into()),
            ("user-agent".into(), TAOBAO_UA.into()),
            ("cookie".into(), cookie.clone()),
        ];
        req.body = Some(format!("data={}", percent_encode(&data_json)));
        let resp = http.send(req).await?;
        if resp.status != 200 {
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("淘宝接口 HTTP {}", resp.status),
            ));
        }
        let json = resp.json()?;
        let ret = ret_text(&json);
        if is_user_validate(&ret) {
            return Err(AppError::new(
                ErrorKind::Provider,
                "淘宝要求滑块/人机验证，请打开淘宝页面手动完成后重试",
            )
            .with_detail(ret));
        }
        if is_token_error(&ret) && attempt == 0 {
            let pairs = token_pairs_from_headers(&resp.headers);
            if !pairs.is_empty() {
                *cookie = merge_cookie_pairs(cookie, &pairs);
                attempt += 1;
                continue;
            }
            return Err(AppError::new(
                ErrorKind::Provider,
                "mtop 网关未下发 token（Cookie 不完整或网关异常），请重试",
            ));
        }
        if is_session_expired(&ret) && attempt < 2 {
            let pairs = token_pairs_from_headers(&resp.headers);
            if !pairs.is_empty() {
                *cookie = merge_cookie_pairs(cookie, &pairs);
            } else {
                *cookie = strip_mtop_token(cookie);
            }
            attempt += 1;
            continue;
        }
        if is_session_expired(&ret) {
            return Err(AppError::new(
                ErrorKind::AuthExpired,
                "淘宝登录态已失效，请重新扫码登录",
            ));
        }
        return Ok(json);
    }
}

pub async fn fetch(ctx: &FetchCtx, _request: &FetchRequest) -> Result<FetchOutcome> {
    // 宿主页预热：mtop 要新鲜的 cookie2/_tb_token_，纯接口调用不会续期
    let mut session = CdpSession::open("taobao", "https://www.taobao.com", BrowserMode::Offscreen).await?;
    let result = run(ctx, &mut session).await;
    session.close().await;
    result
}

async fn run(ctx: &FetchCtx, session: &mut CdpSession) -> Result<FetchOutcome> {
    session.wait_ready(Duration::from_secs(20)).await.ok();
    // 给 SSO 一点时间刷新短命 Cookie（session2/sgcookie）
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let cookies = session
        .cookies(&[
            "https://www.taobao.com",
            "https://buyertrade.taobao.com",
            "https://h5api.m.taobao.com",
        ])
        .await?;
    if !session::has_cookie(&cookies, "unb", "taobao") {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "淘宝未登录（分区里没有 unb），请先扫码登录",
        ));
    }
    let mut cookie = session::cookie_string(&cookies, "taobao", AUTH_COOKIES);
    if cookie.is_empty() {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "淘宝未登录（分区里没有 Cookie），请先扫码登录",
        ));
    }

    let http = crate::app::net::RealHttp::new();
    let mut pages = 0u64;
    let mut orders = 0u64;
    let mut page = 1u32;
    loop {
        ctx.check_cancel()?;
        let json = mtop_page(ctx, &http, &mut cookie, page).await?;
        let parsed = adapters::taobao::parse(&json)?;
        let count = parsed.orders.len() as u64;
        let all_known = ctx.all_known(&parsed.orders);
        let page_info = parsed.page_info.clone().unwrap_or_default();
        pages += 1;
        orders += count;
        ctx.ingest(parsed.orders)?;
        ctx.progress(FetchProgress {
            pages: Some(page as u64),
            orders: Some(orders),
            detail: Some(format!("第 {page} 页 · 本页 {count} 单")),
            ..Default::default()
        });
        if all_known {
            ctx.progress(FetchProgress {
                message: Some("增量同步：本页无新订单，已停止翻页".into()),
                ..Default::default()
            });
            break;
        }
        if !page_info.has_more || count == 0 {
            break;
        }
        let next = page_info
            .cursor
            .as_deref()
            .and_then(|text| text.parse::<u32>().ok())
            .unwrap_or(page + 1);
        if next <= page {
            break;
        }
        page = next;
        if pages >= ctx.settings.max_pages as u64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(ctx.settings.page_delay_ms)).await;
    }

    // 外卖/本地生活补抓：失败不影响主通道（主通道已经拿到实物订单）
    if !ctx.is_cancelled() {
        let token = session::cookie_value(&cookies, "_tb_token_");
        let _ = fetch_async(ctx, session, &token, &mut pages, &mut orders).await;
    }

    let nickname = session::nickname_of(&cookies, &["tracknick", "_nk_"]);
    Ok(FetchOutcome {
        pages,
        orders,
        nickname,
    })
}

/// 网页版 `asyncBought` 补抓（外卖单只在它里面有 `bizType`）。
async fn fetch_async(
    ctx: &FetchCtx,
    session: &mut CdpSession,
    token_hint: &str,
    pages: &mut u64,
    orders: &mut u64,
) -> Result<()> {
    session
        .navigate("https://buyertrade.taobao.com/trade/itemlist/list_bought_items.htm")
        .await?;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    let mut page = 1u32;
    loop {
        ctx.check_cancel()?;
        let raw = session
            .evaluate(
                &async_page_script(page, token_hint),
                Duration::from_secs(ctx.settings.page_timeout_secs),
            )
            .await?;
        let status = raw.get("status").and_then(Value::as_u64).unwrap_or(0);
        if status != 200 {
            break;
        }
        let text = raw.get("text").and_then(Value::as_str).unwrap_or("");
        let json: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(_) => break,
        };
        if !adapters::taobao::is_async_body(&json) {
            break;
        }
        let parsed = adapters::taobao::parse_async(&json);
        if parsed.is_empty() {
            break;
        }
        let count = parsed.len() as u64;
        *pages += 1;
        *orders += count;
        ctx.ingest(parsed)?;
        ctx.progress(FetchProgress {
            pages: Some(*pages),
            orders: Some(*orders),
            detail: Some(format!("网页版补抓第 {page} 页 · 本页 {count} 单")),
            ..Default::default()
        });
        if count < 20 {
            break;
        }
        page += 1;
        if page > ctx.settings.max_pages {
            break;
        }
        tokio::time::sleep(Duration::from_millis(ctx.settings.page_delay_ms)).await;
    }
    Ok(())
}

/// 页面内执行一页网页版查询。先 POST（真实页面形态），响应里没有 mainOrders 再退 GET。
fn async_page_script(page: u32, token_hint: &str) -> String {
    let token_hint = serde_json::to_string(token_hint).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(async () => {{
  const token = (document.cookie.match(/(?:^|; )_tb_token_=([^;]*)/) || [])[1] || {token_hint}
  const base = 'https://buyertrade.taobao.com/trade/itemlist/asyncBought.htm' +
    '?action=itemlist/BoughtQueryAction&event_submit_do_query=1' +
    '&_input_charset=utf8&tabCode=all&pageNum={page}'
  const body = new URLSearchParams({{
    _tb_token_: token,
    pageNum: '{page}',
    prePageNo: '{prev}',
    tabCode: 'all'
  }}).toString()
  const send = async (method) => {{
    const res = await fetch(base, {{
      method,
      credentials: 'include',
      headers: {{
        'x-requested-with': 'XMLHttpRequest',
        'content-type': 'application/x-www-form-urlencoded; charset=UTF-8'
      }},
      body: method === 'POST' ? body : undefined
    }})
    const buf = await res.arrayBuffer()
    let text = new TextDecoder('utf-8').decode(buf)
    if (text.includes('\uFFFD')) {{
      try {{
        const gbk = new TextDecoder('gbk').decode(buf)
        if (gbk.split('\uFFFD').length < text.split('\uFFFD').length) text = gbk
      }} catch (e) {{}}
    }}
    return {{ status: res.status, text: text.slice(0, 500000) }}
  }}
  let r = await send('POST')
  if (!/"mainOrders"\s*:/.test(r.text)) r = await send('GET')
  return r
}})()"#,
        prev = page.saturating_sub(1).max(1)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_known_value() {
        assert_eq!(
            md5_hex("abc"),
            "900150983cd24fb0d6963f7d28e17f72".to_string()
        );
    }

    #[test]
    fn token_extraction_and_strip() {
        let cookie = "a=1; _m_h5_tk=abcdef0123456789_1234567890123; cookie2=2";
        assert_eq!(mtop_token(cookie), "abcdef0123456789");
        assert_eq!(strip_mtop_token(cookie), "a=1; cookie2=2");
    }

    #[test]
    fn cookie_pairs_are_prepended_and_deduped() {
        let merged = merge_cookie_pairs(
            "a=1; _m_h5_tk=old; b=2",
            &["_m_h5_tk=new".to_string()],
        );
        assert_eq!(merged, "_m_h5_tk=new; a=1; b=2");
    }

    #[test]
    fn percent_encode_uses_upper_hex() {
        assert_eq!(percent_encode("a b&c"), "a%20b%26c");
    }
}
