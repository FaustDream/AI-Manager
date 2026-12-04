//! 闲鱼抓取：隐藏宿主页面里调官方 mtop SDK。
//!
//! 为什么不能在 Rust 里直连：闲鱼的会话键（`cookie2`/`tfstk`）是 CHIPS 分区 Cookie，
//! `Network.getCookies` 之外的纯 HTTP 路径拿不到分区值，必然 `SESSION_EXPIRED`。
//! 让浏览器页面自己发请求，签名与分区 Cookie 都天然正确。

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::adapters;
use crate::app::orders::fetch::{FetchCtx, FetchOutcome, FetchProgress};
use crate::app::orders::session::{self, CdpSession};
use crate::app::orders::types::FetchRequest;
use std::time::Duration;

const XIANYU_BOUGHT_URL: &str = "https://www.goofish.com/bought";
const XIANYU_API: &str = "mtop.idle.web.trade.bought.list";
const XIANYU_APP_KEY: &str = "34839810";

pub async fn fetch(ctx: &FetchCtx, _request: &FetchRequest) -> Result<FetchOutcome> {
    let mut session = CdpSession::open("xianyu", XIANYU_BOUGHT_URL, true).await?;
    let result = run(ctx, &mut session).await;
    session.close().await;
    result
}

async fn run(ctx: &FetchCtx, session: &mut CdpSession) -> Result<FetchOutcome> {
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
        let parsed = adapters::xianyu::parse(&raw)?;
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
    try {{
      window.lib.mtop.request(
        options,
        (res) => resolve(res),
        (err) => resolve(err || {{ ret: ['FAIL_SYS_UNKNOWN'] }})
      );
    }} catch (e) {{
      resolve({{ ret: ['FAIL_SYS_CLIENT_ERROR:' + ((e && e.message) || e)] }});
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
