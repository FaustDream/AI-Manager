//! 闲鱼抓取：隐藏宿主页面里调官方 mtop SDK。
//!
//! 为什么不能在 Rust 里直连：闲鱼的会话键（`cookie2`/`tfstk`）是 CHIPS 分区 Cookie，
//! `Network.getCookies` 之外的纯 HTTP 路径拿不到分区值，必然 `SESSION_EXPIRED`。
//! 让浏览器页面自己发请求，签名与分区 Cookie 都天然正确。

use crate::app::cdp::BrowserMode;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::adapters;
use crate::app::orders::fetch::{FetchCtx, FetchOutcome, FetchProgress};
use crate::app::orders::session::{self, CdpSession};
use crate::app::orders::types::FetchRequest;
use serde_json::Value;
use std::time::Duration;

const XIANYU_BOUGHT_URL: &str = "https://www.goofish.com/bought";
const XIANYU_API: &str = "mtop.idle.web.trade.bought.list";
const XIANYU_APP_KEY: &str = "34839810";

pub async fn fetch(ctx: &FetchCtx, _request: &FetchRequest) -> Result<FetchOutcome> {
    let mut session = CdpSession::open("xianyu", XIANYU_BOUGHT_URL, BrowserMode::Offscreen).await?;
    let result = match run_attempt(ctx, &mut session).await {
        // Reflow 的关键补步：闲鱼短命会话键过期时，先打开首页让 SSO 静默续期，再重试一轮。
        // 直接把 SESSION_EXPIRED 交给界面，用户会被迫反复扫码（实测 33 分钟后必现）。
        Err(e)
            if e.kind == ErrorKind::AuthExpired
                && e.detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("SESSION_EXPIRED"))
                && !ctx.is_cancelled() =>
        {
            ctx.progress(FetchProgress {
                message: Some("登录态过期，正在后台静默续期…".into()),
                ..Default::default()
            });
            if let Err(renew_err) = renew_session(&mut session).await {
                session.close().await;
                return Err(renew_err);
            }
            run_attempt(ctx, &mut session).await
        }
        other => other,
    };
    session.close().await;
    result
}

/// 打开闲鱼首页让 SSO 刷新短命 Cookie，再回到订单页。
async fn renew_session(session: &mut CdpSession) -> Result<()> {
    session.navigate("https://www.goofish.com").await?;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    // 给 SSO 写入Cookie 的时间，别刚打开首页就切走
    tokio::time::sleep(Duration::from_secs(3)).await;
    session.navigate(XIANYU_BOUGHT_URL).await?;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    Ok(())
}

async fn run_attempt(ctx: &FetchCtx, session: &mut CdpSession) -> Result<FetchOutcome> {
    let current_url = session.current_url().await.unwrap_or_default();
    if current_url.contains("login") || current_url.contains("passport") {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "闲鱼登录态已失效，请重新扫码登录",
        ));
    }
    // 等页面 SDK 挂出来（最多 session_ready_timeout_secs）
    session
        .wait_truthy(
            "!!(window.lib && window.lib.mtop && window.lib.mtop.request)",
            Duration::from_secs(ctx.settings.session_ready_timeout_secs),
            "闲鱼页面 SDK",
        )
        .await?;

    let cookies = session
        .cookies(&["https://www.goofish.com", "https://www.taobao.com"])
        .await?;
    if !session::has_any_cookie(&cookies, &[("unb", "goofish"), ("unb", "taobao")]) {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "闲鱼登录态已失效，请重新扫码登录",
        ));
    }

    let mut page = 1u32;
    let mut pages = 0u64;
    let mut orders = 0u64;
    let mut offset: Option<String> = None;
    loop {
        ctx.check_cancel()?;
        let raw = session
            .evaluate(
                &mtop_script(page, offset.as_deref()),
                Duration::from_secs(ctx.settings.page_timeout_secs),
            )
            .await?;
        let body = parse_mtop_result(&raw)?;
        let parsed = adapters::xianyu::parse(&body)?;
        let count = parsed.orders.len() as u64;
        let all_known = ctx.all_known(&parsed.orders);
        let page_info = parsed.page_info.clone().unwrap_or_default();
        pages += 1;
        orders += count;
        ctx.ingest(parsed.orders)?;
        ctx.progress(FetchProgress {
            pages: Some(pages),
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
        let Some(next) = page_info.cursor.filter(|c| !c.is_empty()) else {
            break;
        };
        offset = Some(next);
        page += 1;
        if pages >= ctx.settings.max_pages as u64 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(ctx.settings.page_delay_ms)).await;
    }

    let nickname = session::nickname_of(&cookies, &["tracknick", "_nk_"]);
    Ok(FetchOutcome {
        pages,
        orders,
        nickname,
    })
}

/// 页面脚本把成功/失败包成 `{ok,result,error}`：
/// mtop 库 reject 的是**响应对象**（含 ret），要先还原成 JSON 再交给适配器，
/// 否则 SESSION_EXPIRED / 滑块这类语义会退化成一句「SDK 调用失败」。
fn parse_mtop_result(raw: &Value) -> Result<Value> {
    match raw.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(raw.get("result").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let error = raw.get("error").and_then(Value::as_str).unwrap_or("");
            if let Ok(json) = serde_json::from_str::<Value>(error) {
                return Ok(json);
            }
            if error.contains("SESSION_EXPIRED") || error.contains("NOT_LOGIN") {
                return Err(AppError::new(
                    ErrorKind::AuthExpired,
                    "闲鱼登录态已失效，请重新扫码登录",
                ));
            }
            if error.contains("USER_VALIDATE") || error.contains("ILLEGAL_ACCESS") {
                return Err(AppError::new(
                    ErrorKind::Provider,
                    "闲鱼要求人机验证，请在页面中完成后重试",
                ));
            }
            Err(AppError::new(
                ErrorKind::Provider,
                format!("闲鱼页面 SDK 调用失败：{error}"),
            ))
        }
        // 兼容旧页面脚本的裸响应形态
        None => Ok(raw.clone()),
    }
}

fn mtop_script(page: u32, offset: Option<&str>) -> String {
    let offset_line = offset
        .map(|value| {
            format!(
                "options.data.offsetRow = {};",
                serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
            )
        })
        .unwrap_or_default();
    format!(
        r#"(async () => {{
  const options = {{
    v: '1.0', type: 'POST', appKey: '{XIANYU_APP_KEY}', accountSite: 'xianyu',
    dataType: 'json', timeout: 20000, needLoginPC: false, showErrorToast: false,
    valueType: 'string', needLogin: false, sessionOption: 'AutoLoginOnly', ecode: 0,
    api: '{XIANYU_API}',
    data: {{ pageNumber: {page}, orderStatus: 'ALL' }}
  }};
  {offset_line}
  return await new Promise((resolve) => {{
    const done = (ok, value) => {{
      let msg = '';
      try {{ msg = value && typeof value === 'object' ? JSON.stringify(value) : String(value || ''); }}
      catch (e) {{ msg = String(value || ''); }}
      resolve({{ ok, result: ok ? value : null, error: ok ? null : msg }});
    }};
    try {{
      const request = window.lib && window.lib.mtop && window.lib.mtop.request;
      if (typeof request !== 'function') {{ done(false, '页面 SDK 未就绪'); return; }}
      // 与 Reflow 的 __reflowPageSdk.mtopRequest 一致：回调与 Promise 两条路都要接。
      // 只接回调时，新版 SDK 返回 Promise 会让外层 Promise 永远 pending。
      const maybe = request(options, (res) => done(true, res), (err) => done(false, err));
      if (maybe && typeof maybe.then === 'function') {{
        maybe.then((res) => done(true, res)).catch((err) => done(false, err));
      }}
    }} catch (e) {{
      done(false, e);
    }}
  }});
}})()"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_contains_page_and_offset() {
        let script = mtop_script(3, Some("abc"));
        assert!(script.contains("pageNumber: 3"));
        assert!(script.contains("offsetRow = \"abc\""));
    }

    #[test]
    fn script_omits_offset_on_first_page() {
        let script = mtop_script(1, None);
        assert!(!script.contains("offsetRow"));
    }
}
