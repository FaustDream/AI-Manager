//! 平台浏览器会话：持久 profile + CDP 原语。
//!
//! 这是 Reflow 里 `BrowserWindow({ partition })` 的替代：
//! - 每个平台一个持久 `--user-data-dir`（`data/orders/profiles/<platform>`），
//!   登录态与抓取共用同一份 Cookie；
//! - 无头运行（登录时开有头窗口），页面主世界执行脚本算签名 / 调页面 SDK；
//! - 全程只连 `127.0.0.1` 的随机调试端口。
//!
//! 凭据边界：Cookie 只在内存里拼成请求头，不写订单库、不进日志、不进导出文件。

use crate::app::cdp::{self, BrowserMode, CdpClient};
use crate::app::error::{AppError, ErrorKind, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Child;
use std::time::Duration;

/// 一条 Cookie（只保留抓取需要的字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieInfo {
    pub name: String,
    pub domain: String,
    pub path: String,
    pub value: String,
}

impl CookieInfo {
    pub fn from_json(raw: &Value) -> Option<Self> {
        let name = raw.get("name")?.as_str()?.to_string();
        if name.is_empty() {
            return None;
        }
        Some(Self {
            name,
            domain: raw
                .get("domain")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            path: raw
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("/")
                .to_string(),
            value: raw
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }
}

/// 平台浏览器会话。用完必须 `close()`：否则无头进程会一直挂着。
pub struct CdpSession {
    child: Child,
    cdp: CdpClient,
    session_id: String,
    profile: PathBuf,
}

impl CdpSession {
    /// 打开一个平台会话。`url` 是宿主页（抓取时是订单页，登录时是登录页）。
    pub async fn open(platform: &str, url: &str, mode: BrowserMode) -> Result<Self> {
        let profile = crate::app::paths::orders_profiles_dir().join(platform);
        std::fs::create_dir_all(&profile)?;
        let browser = cdp::discover_browsers().into_iter().next().ok_or_else(|| {
            AppError::new(
                ErrorKind::Io,
                "没有找到可用的 Chrome / Edge，请安装后再试",
            )
        })?;
        let mut child = cdp::launch_browser(&browser.id, &profile, url, mode)?;

        let ws_url = match cdp::read_devtools_port(&profile).await {
            Ok(url) => url,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let mut cdp = match CdpClient::connect(&ws_url).await {
            Ok(client) => client,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let session_id = match attach_first_page(&mut cdp).await {
            Ok(sid) => sid,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        Ok(Self {
            child,
            cdp,
            session_id,
            profile,
        })
    }

    pub fn profile(&self) -> &PathBuf {
        &self.profile
    }

    /// 在页面主世界执行脚本（`awaitPromise`，返回 JSON 值）。
    pub async fn evaluate(&mut self, expression: &str, timeout: Duration) -> Result<Value> {
        let resp = self
            .cdp
            .call_with_timeout(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
                Some(&self.session_id),
                timeout,
            )
            .await?;
        if let Some(details) = resp.get("exceptionDetails") {
            let text = details
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("页面脚本执行失败");
            let description = details
                .get("exception")
                .and_then(|e| e.get("description"))
                .and_then(Value::as_str)
                .unwrap_or("");
            return Err(AppError::new(
                ErrorKind::Provider,
                if description.is_empty() {
                    format!("页面脚本执行失败：{text}")
                } else {
                    format!("页面脚本执行失败：{description}")
                },
            ));
        }
        Ok(resp
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 读当前页面可见的 Cookie（含 HttpOnly；CHIPS 分区值也能拿到）。
    pub async fn cookies(&mut self, urls: &[&str]) -> Result<Vec<CookieInfo>> {
        let resp = self
            .cdp
            .call(
                "Network.getCookies",
                json!({ "urls": urls }),
                Some(&self.session_id),
            )
            .await?;
        Ok(resp
            .get("cookies")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(CookieInfo::from_json).collect())
            .unwrap_or_default())
    }

    pub async fn navigate(&mut self, url: &str) -> Result<()> {
        self.cdp
            .call(
                "Page.navigate",
                json!({ "url": url }),
                Some(&self.session_id),
            )
            .await?;
        Ok(())
    }

    /// 页面下次加载前注入脚本（拼多多 anti_content hook 用）。
    pub async fn add_init_script(&mut self, source: &str) -> Result<()> {
        self.cdp
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": source }),
                Some(&self.session_id),
            )
            .await?;
        Ok(())
    }

    /// 把一段 `name=value; ...` 写回浏览器 profile。
    ///
    /// Rust 侧直连二维码接口时，响应 Set-Cookie 不会自动落进浏览器；
    /// 扫码确认后的跳转页要走浏览器，必须先把这次会话的 Cookie 写回去。
    pub async fn set_cookie_string(&mut self, cookie: &str, url: &str) -> Result<()> {
        for pair in cookie.split(';') {
            let pair = pair.trim();
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let _ = self
                .cdp
                .call(
                    "Network.setCookie",
                    json!({ "name": name, "value": value, "url": url }),
                    Some(&self.session_id),
                )
                .await;
        }
        Ok(())
    }

    /// 删除一条 Cookie（淘宝「扫码成功后先清旧 unb」用）。
    pub async fn delete_cookie(&mut self, name: &str, domain: &str) -> Result<()> {
        self.cdp
            .call(
                "Network.deleteCookies",
                json!({ "name": name, "domain": domain }),
                Some(&self.session_id),
            )
            .await?;
        Ok(())
    }

    /// 页面里所有 frame 的 id（含跨域 iframe）。
    ///
    /// 闲鱼登录码在 `passport.goofish.com` 的 iframe 里，只扫主文档够不着。
    pub async fn frame_ids(&mut self) -> Result<Vec<String>> {
        let tree = self
            .cdp
            .call("Page.getFrameTree", json!({}), None)
            .await?;
        let mut out = Vec::new();
        if let Some(root) = tree.get("frameTree") {
            collect_frame_ids(root, &mut out);
        }
        Ok(out)
    }

    /// 在指定 frame 的 isolated world 里执行脚本。
    ///
    /// isolated world 能读跨域 iframe 的 DOM（canvas.toDataURL / img），
    /// 但不碰页面 JS 变量，正适合只做二维码提取。
    pub async fn evaluate_in_frame(
        &mut self,
        frame_id: &str,
        expression: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let world = self
            .cdp
            .call(
                "Page.createIsolatedWorld",
                json!({
                    "frameId": frame_id,
                    "worldName": "orders-qr",
                    "grantUniveralAccess": true
                }),
                None,
            )
            .await?;
        let Some(context_id) = world.get("executionContextId").and_then(Value::as_i64) else {
            return Ok(Value::Null);
        };
        let resp = self
            .cdp
            .call_with_timeout(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "contextId": context_id
                }),
                None,
                timeout,
            )
            .await?;
        // frame 导航中抛异常是常态，返回空值让调用方继续找下一个 frame
        if resp.get("exceptionDetails").is_some() {
            return Ok(Value::Null);
        }
        Ok(resp
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// 把原本移出屏幕的窗口搬回可见区域。
    ///
    /// 二维码提取失败时的兜底：让用户能在窗口里手动完成登录，
    /// 而不是对着一个空白弹窗干等。
    pub async fn show_window(&mut self) -> Result<()> {
        let targets = self
            .cdp
            .call("Target.getTargets", json!({}), None)
            .await?;
        let target_id = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .and_then(|infos| {
                infos.iter().find(|target| {
                    target.get("type").and_then(Value::as_str) == Some("page")
                })
            })
            .and_then(|target| target.get("targetId").and_then(Value::as_str));
        let Some(target_id) = target_id else {
            return Ok(());
        };
        let window = self
            .cdp
            .call(
                "Browser.getWindowForTarget",
                json!({ "targetId": target_id }),
                None,
            )
            .await?;
        let Some(window_id) = window.get("windowId").and_then(Value::as_i64) else {
            return Ok(());
        };
        self.cdp
            .call(
                "Browser.setWindowBounds",
                json!({
                    "windowId": window_id,
                    "bounds": {
                        "windowState": "normal",
                        "left": 120,
                        "top": 120,
                        "width": 1280,
                        "height": 960
                    }
                }),
                None,
            )
            .await?;
        Ok(())
    }

    /// 二维码候选区域：iframe / canvas / 大尺寸 img 的位置。
    ///
    /// 各平台登录页结构不同：闲鱼码在 iframe，京东/拼多多可能是主文档 canvas，
    /// 元素级脚本都取不到时，把候选区域截图回传，弹窗里至少能显示一张可扫的码图。
    pub async fn qr_candidate_rects(&mut self) -> Result<Vec<(f64, f64, f64, f64)>> {
        const SCRIPT: &str = r#"(function () {
          const out = [];
          const push = (el) => {
            const r = el.getBoundingClientRect();
            if (r.width >= 120 && r.height >= 120) {
              out.push({ x: r.x, y: r.y, width: r.width, height: r.height });
            }
          };
          document.querySelectorAll('iframe, canvas, img').forEach(push);
          if (!out.length) {
            out.push({ x: 0, y: 0, width: window.innerWidth, height: window.innerHeight });
          }
          return out;
        })()"#;
        let resp = self
            .cdp
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": SCRIPT,
                    "awaitPromise": false,
                    "returnByValue": true
                }),
                Some(&self.session_id),
            )
            .await?;
        let Some(values) = resp
            .get("result")
            .and_then(|r| r.get("value"))
            .and_then(Value::as_array)
        else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for value in values {
            let x = value.get("x").and_then(Value::as_f64).unwrap_or(0.0);
            let y = value.get("y").and_then(Value::as_f64).unwrap_or(0.0);
            let width = value.get("width").and_then(Value::as_f64).unwrap_or(0.0);
            let height = value.get("height").and_then(Value::as_f64).unwrap_or(0.0);
            if width >= 120.0 && height >= 120.0 {
                out.push((x, y, width, height));
            }
        }
        Ok(out)
    }

    /// 截取页面一块区域（二维码是 img/背景图时用：不重新请求图片，
    /// 拿到的就是页面正在显示的那张码）。
    pub async fn screenshot(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Result<String> {
        let resp = self
            .cdp
            .call(
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "clip": { "x": x, "y": y, "width": width, "height": height, "scale": 1 },
                    "captureBeyondViewport": false,
                }),
                Some(&self.session_id),
            )
            .await?;
        Ok(resp
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string())
    }

    pub async fn current_url(&mut self) -> Result<String> {
        let value = self
            .evaluate("location.href", Duration::from_secs(5))
            .await?;
        Ok(value.as_str().unwrap_or("").to_string())
    }

    /// 等 `document.readyState === 'complete'`。
    pub async fn wait_ready(&mut self, timeout: Duration) -> Result<()> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let state = self
                .evaluate("document.readyState", Duration::from_secs(5))
                .await?;
            if state.as_str() == Some("complete") {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::new(ErrorKind::Io, "页面加载超时"));
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    /// 轮询直到表达式返回真值（页面 SDK / 签名器就绪判定）。
    pub async fn wait_truthy(
        &mut self,
        expression: &str,
        timeout: Duration,
        label: &str,
    ) -> Result<bool> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let value = self
                .evaluate(expression, Duration::from_secs(8))
                .await
                .unwrap_or(Value::Bool(false));
            if truthy(&value) {
                return Ok(true);
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::new(
                    ErrorKind::Provider,
                    format!("{label}未就绪（页面可能改版）"),
                ));
            }
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
    }

    /// 优雅关闭：`Browser.close` → 等进程退出 → 硬杀兜底。profile 保留。
    ///
    /// 多等一会儿再杀：Chrome 正常退出时才把会话 Cookie 刷进 profile，
    /// 立刻 kill 会让「刚扫码成功、抓取又说没登录」。
    pub async fn close(mut self) {
        let _ = tokio::time::timeout(
            Duration::from_millis(800),
            self.cdp.call("Browser.close", json!({}), None),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn collect_frame_ids(node: &Value, out: &mut Vec<String>) {
    if let Some(id) = node
        .get("frame")
        .and_then(|frame| frame.get("id"))
        .and_then(Value::as_str)
    {
        out.push(id.to_string());
    }
    if let Some(children) = node.get("childFrames").and_then(Value::as_array) {
        for child in children {
            collect_frame_ids(child, out);
        }
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

async fn attach_first_page(cdp: &mut CdpClient) -> Result<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let targets = cdp.call("Target.getTargets", json!({}), None).await?;
        let page = targets
            .get("targetInfos")
            .and_then(Value::as_array)
            .and_then(|infos| {
                infos.iter().find(|target| {
                    target.get("type").and_then(Value::as_str) == Some("page")
                })
            });
        if let Some(page) = page {
            let target_id = page
                .get("targetId")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !target_id.is_empty() {
                let attached = cdp
                    .call(
                        "Target.attachToTarget",
                        json!({ "targetId": target_id, "flatten": true }),
                        None,
                    )
                    .await?;
                if let Some(session_id) = attached.get("sessionId").and_then(Value::as_str) {
                    return Ok(session_id.to_string());
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(AppError::new(ErrorKind::Io, "浏览器没有可用的页面"));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

// ---------------------------------------------------------------------------
// Cookie 串拼装（纯函数，便于单测）
// ---------------------------------------------------------------------------

/// 从会话 Cookie 拼出请求头。与 Reflow 的 `sessionCookieString` 一致：
/// - 只取域名匹配的；
/// - 同名去重取第一份（分区里历史域会各写一份，全拼会让 Cookie 头超长被截断）；
/// - `prefer` 里的名字按给定顺序前置（鉴权项排在后面会被网关截断丢掉）。
pub fn cookie_string(cookies: &[CookieInfo], domain_part: &str, prefer: &[&str]) -> String {
    let mut seen: Vec<(String, String)> = Vec::new();
    for cookie in cookies {
        if !cookie.domain.contains(domain_part) || cookie.name.is_empty() {
            continue;
        }
        if seen.iter().any(|(name, _)| name == &cookie.name) {
            continue;
        }
        seen.push((cookie.name.clone(), cookie.value.clone()));
    }
    let mut out: Vec<String> = Vec::new();
    for name in prefer {
        if let Some(pos) = seen.iter().position(|(n, _)| n == name) {
            let (n, v) = seen.remove(pos);
            out.push(format!("{n}={v}"));
        }
    }
    out.extend(seen.into_iter().map(|(n, v)| format!("{n}={v}")));
    out.join("; ")
}

pub fn cookie_value(cookies: &[CookieInfo], name: &str) -> String {
    cookies
        .iter()
        .find(|cookie| cookie.name == name)
        .map(|cookie| cookie.value.clone())
        .unwrap_or_default()
}

/// 登录态判定：只看「真的登录了」的凭据（昵称类 Cookie 掉登录后还会残留）。
pub fn has_cookie(cookies: &[CookieInfo], name: &str, domain_part: &str) -> bool {
    cookies
        .iter()
        .any(|cookie| cookie.name == name && cookie.domain.contains(domain_part))
}

pub fn has_any_cookie(cookies: &[CookieInfo], rules: &[(&str, &str)]) -> bool {
    rules
        .iter()
        .any(|(name, domain)| has_cookie(cookies, name, domain))
}

/// 昵称：多个候选名依次取第一个非空值。
pub fn nickname_of(cookies: &[CookieInfo], names: &[&str]) -> String {
    for name in names {
        let value = cookie_value(cookies, name);
        if !value.trim().is_empty() {
            return value;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, domain: &str, value: &str) -> CookieInfo {
        CookieInfo {
            name: name.into(),
            domain: domain.into(),
            path: "/".into(),
            value: value.into(),
        }
    }

    #[test]
    fn cookie_string_filters_and_dedupes() {
        let cookies = vec![
            cookie("cna", "taobao.com", "old"),
            cookie("cna", "h5api.taobao.com", "new"),
            cookie("unb", "taobao.com", "123"),
            cookie("other", "jd.com", "x"),
        ];
        let text = cookie_string(&cookies, "taobao", &["unb"]);
        assert_eq!(text, "unb=123; cna=old");
    }

    #[test]
    fn cookie_string_prefers_auth_cookies_first() {
        let cookies = vec![
            cookie("a", "taobao.com", "1"),
            cookie("_m_h5_tk", "taobao.com", "token"),
            cookie("cookie2", "taobao.com", "2"),
        ];
        let text = cookie_string(&cookies, "taobao", &["_m_h5_tk", "cookie2"]);
        assert!(text.starts_with("_m_h5_tk=token; cookie2=2; a=1"));
    }

    #[test]
    fn login_rules_require_real_credential() {
        let cookies = vec![cookie("tracknick", "taobao.com", "nick")];
        assert!(!has_any_cookie(&cookies, &[("unb", "taobao")]));
        let cookies = vec![cookie("unb", "goofish.com", "123")];
        assert!(has_any_cookie(&cookies, &[("unb", "taobao"), ("unb", "goofish")]));
    }
}
