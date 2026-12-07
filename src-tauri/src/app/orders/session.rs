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
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// 一条 Cookie（只保留抓取需要的字段）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieInfo {
    pub name: String,
    pub domain: String,
    pub path: String,
    pub value: String,
    /// CHIPS 分区 Cookie 的分区键：删除时必须带上，否则只删掉非分区副本，
    /// 旧凭据会一直留着骗过「是否已登录」判据。
    pub partition_key: Option<String>,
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
            // CDP 的 partitionKey 是对象 {topLevelSite}；非分区 Cookie 没有这个字段。
            partition_key: raw
                .get("partitionKey")
                .and_then(|pk| pk.get("topLevelSite"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        })
    }
}

/// 进程内 profile 占用登记。
///
/// 登录与抓取共用同一个持久 profile：两边都要开浏览器，先开的占着 `lockfile`，
/// 后开的会把 URL 交给前一个实例然后自己退出（表现为连不上调试端口）。
/// 抓取侧原本只在启动时查「是否在登录」，反方向没有检查；这里在会话层做
/// profile 级互斥，两个方向都拦得住，且不用改抓取流程。
fn open_profiles() -> &'static Mutex<HashSet<PathBuf>> {
    static SET: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 一个 profile 的占用凭证，`CdpSession` 持有期间有效；释放即删除登记。
struct ProfileGuard {
    path: PathBuf,
}

impl ProfileGuard {
    fn acquire(profile: &Path, platform: &str) -> Result<Self> {
        let mut open = open_profiles()
            .lock()
            .map_err(|e| AppError::new(ErrorKind::Io, format!("浏览器会话登记表损坏：{e}")))?;
        if !open.insert(profile.to_path_buf()) {
            return Err(AppError::new(
                ErrorKind::Conflict,
                format!(
                    "{}的浏览器窗口还在用着（正在抓取或登录），请等当前任务结束再试",
                    crate::app::orders::platform_name(platform)
                ),
            ));
        }
        Ok(Self {
            path: profile.to_path_buf(),
        })
    }
}

impl Drop for ProfileGuard {
    fn drop(&mut self) {
        if let Ok(mut open) = open_profiles().lock() {
            open.remove(&self.path);
        }
    }
}

/// 平台浏览器会话。用完必须 `close()`：否则无头进程会一直挂着。
pub struct CdpSession {
    child: Child,
    cdp: CdpClient,
    session_id: String,
    profile: PathBuf,
    /// Network 域拦到的页面图片：key=请求 URL，value=dataURL
    qr_images: HashMap<String, String>,
    /// 插入顺序，用于容量裁剪与按新旧匹配同路径的图
    qr_order: Vec<String>,
    /// 释放顺序不重要，但要活到会话结束：Drop 时解除 profile 占用登记
    _guard: ProfileGuard,
}

impl CdpSession {
    /// 打开一个平台会话。`url` 是宿主页（抓取时是订单页，登录时是登录页）。
    pub async fn open(platform: &str, url: &str, mode: BrowserMode) -> Result<Self> {
        let profile = crate::app::paths::orders_profiles_dir().join(platform);
        std::fs::create_dir_all(&profile)?;
        // 先占登记（同进程内互斥），再收拾上一次残留的浏览器（跨进程占用）
        let guard = ProfileGuard::acquire(&profile, platform)?;
        cdp::prepare_profile(&profile).await?;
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
        // 网络拦截是增强能力：即便页面已关闭或域不可用也照常开会话，继续走截图兜底
        let _ = cdp
            .call("Network.enable", json!({}), Some(&session_id))
            .await;
        let mut session = Self {
            child,
            cdp,
            session_id,
            profile,
            qr_images: HashMap::new(),
            qr_order: Vec::new(),
            _guard: guard,
        };
        // 启动参数在多显示器 / 混合 DPI 下可能被 Chromium 校正回屏幕内，再用 CDP 复核一次。
        // 用户要求绝不显示窗口：隐藏失败就关掉刚起的浏览器，不继续跑。
        if let Err(e) = session.force_offscreen().await {
            let _ = session.child.kill();
            let _ = session.child.wait();
            return Err(AppError::new(
                ErrorKind::Io,
                format!("无法隐藏浏览器窗口，已中止以免打扰你：{e}"),
            ));
        }
        Ok(session)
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

    /// 重新启用 Network 域（`open` 已启用；重载页面后调用也幂等）。
    pub async fn enable_network(&mut self) -> Result<()> {
        self.cdp
            .call("Network.enable", json!({}), Some(&self.session_id))
            .await?;
        Ok(())
    }

    /// 在等待窗口内消费 Network 事件，缓存页面实际收到的图片字节。
    ///
    /// 事件只在连接被读取时送达：没有命令在等的时候必须调用这里，否则即使
    /// `Network.enable` 也收不到 `loadingFinished`。取响应体要等 `listen` 返回，
    /// 否则会与它争用 `self.cdp` 的可变借用。
    pub async fn pump_network(&mut self, duration: Duration) {
        let mut urls: HashMap<String, String> = HashMap::new();
        let mut mimes: HashMap<String, String> = HashMap::new();
        let mut finished: Vec<(String, String, String)> = Vec::new();
        self.cdp
            .listen(duration, |event| {
                let Some(params) = event.get("params") else {
                    return;
                };
                match event.get("method").and_then(Value::as_str) {
                    Some("Network.requestWillBeSent") => {
                        let (Some(id), Some(url)) = (
                            params.get("requestId").and_then(Value::as_str),
                            params
                                .get("request")
                                .and_then(|r| r.get("url"))
                                .and_then(Value::as_str),
                        ) else {
                            return;
                        };
                        if url.starts_with("http://") || url.starts_with("https://") {
                            urls.insert(id.to_string(), url.to_string());
                        }
                    }
                    Some("Network.responseReceived") => {
                        if params.get("type").and_then(Value::as_str) != Some("Image") {
                            return;
                        }
                        let Some(id) = params.get("requestId").and_then(Value::as_str) else {
                            return;
                        };
                        if !urls.contains_key(id) {
                            return;
                        }
                        let mime = params
                            .get("response")
                            .and_then(|r| r.get("mimeType"))
                            .and_then(Value::as_str)
                            .filter(|m| m.starts_with("image/"))
                            .unwrap_or("image/png");
                        mimes.insert(id.to_string(), mime.to_string());
                    }
                    Some("Network.loadingFinished") => {
                        let Some(id) = params.get("requestId").and_then(Value::as_str) else {
                            return;
                        };
                        if let (Some(url), Some(mime)) = (urls.get(id), mimes.get(id)) {
                            finished.push((id.to_string(), url.clone(), mime.clone()));
                        }
                    }
                    _ => {}
                }
            })
            .await;
        // listen 借走了 self.cdp，取响应体必须等它返回；请求体可能已被回收，失败就跳过
        for (id, url, mime) in finished {
            let Ok(resp) = self
                .cdp
                .call(
                    "Network.getResponseBody",
                    json!({ "requestId": id }),
                    Some(&self.session_id),
                )
                .await
            else {
                continue;
            };
            if let Some(data_url) = qr_body_data_url(&resp, &mime) {
                insert_qr_image(&mut self.qr_images, &mut self.qr_order, url, data_url);
            }
        }
    }

    /// 用 img 的绝对 src 找回页面自己收到的那张码：先精确，再去 query 按路径兜底。
    pub fn qr_data_url(&self, src: &str) -> Option<String> {
        match_qr_image(&self.qr_images, &self.qr_order, src)
    }

    /// 元素级提取失败时的兜底：用最近一次拦到的图片，避免 iframe 坐标截图偏移。
    /// 拦到的普通站点小图不能当码给出，必须过字节数校验。
    pub fn latest_qr_data_url(&self) -> Option<String> {
        let url = self.qr_order.last()?;
        let data_url = self.qr_images.get(url)?;
        qr_image_large_enough(data_url).then(|| data_url.clone())
    }

    pub async fn navigate(&mut self, url: &str) -> Result<()> {
        self.cdp
            .call(
                "Page.navigate",
                json!({ "url": url }),
                Some(&self.session_id),
            )
            .await?;
        // 平台弹窗/导航可能把窗口重新定位回屏内：每次导航后复核一遍
        if let Err(e) = self.force_offscreen().await {
            crate::app::log::log(
                crate::app::log::Level::Warn,
                "orders",
                format!("导航后复核窗口位置失败：{e}"),
            );
        }
        Ok(())
    }

    /// 把所有页面窗口钉到屏幕外。单个 target 失败只记 Warn 并继续，
    /// 全部失败才算隐藏失败（调用方据此决定是否中止）。
    pub async fn force_offscreen(&mut self) -> Result<()> {
        let targets = self.cdp.call("Target.getTargets", json!({}), None).await?;
        let ids = page_target_ids(&targets);
        if ids.is_empty() {
            return Err(AppError::new(ErrorKind::Io, "没有可用的页面目标"));
        }
        let mut last_err: Option<AppError> = None;
        let mut hidden = 0usize;
        for target_id in ids {
            match self.offscreen_target(&target_id).await {
                Ok(()) => hidden += 1,
                Err(e) => {
                    crate::app::log::log(
                        crate::app::log::Level::Warn,
                        "orders",
                        format!("隐藏窗口失败（{target_id}）：{e}"),
                    );
                    last_err = Some(e);
                }
            }
        }
        if hidden == 0 {
            return Err(last_err.unwrap_or_else(|| {
                AppError::new(ErrorKind::Io, "无法隐藏浏览器窗口")
            }));
        }
        Ok(())
    }

    async fn offscreen_target(&mut self, target_id: &str) -> Result<()> {
        let window = self
            .cdp
            .call(
                "Browser.getWindowForTarget",
                json!({ "targetId": target_id }),
                None,
            )
            .await?;
        let window_id = window
            .get("windowId")
            .and_then(Value::as_i64)
            .ok_or_else(|| AppError::new(ErrorKind::Io, "没有可用的浏览器窗口"))?;
        self.cdp
            .call(
                "Browser.setWindowBounds",
                json!({ "windowId": window_id, "bounds": offscreen_bounds() }),
                None,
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

    /// 把一段 `name=value; ...` 写回浏览器 profile（只用于 Cookie 头串，不含属性）。
    ///
    /// Rust 侧直连二维码接口时，响应 Set-Cookie 不会自动落进浏览器；
    /// 扫码确认后的跳转页要走浏览器，必须先把这次会话的 Cookie 写回去。
    pub async fn set_cookie_string(&mut self, cookie: &str, url: &str) -> Result<()> {
        self.set_cookie_string_on(cookie, url, None).await
    }

    /// 同 `set_cookie_string`，但没带 Domain 属性的 Cookie 一律落到 `fallback_domain`。
    ///
    /// 阿里系登录态横跨 `www.taobao.com` 与 `login.taobao.com`：按 url 写只会得到
    /// host-only，跳转页带不上，扫码确认后 `unb` 永远落不了地。调用方按平台传父域。
    pub async fn set_cookie_string_on(
        &mut self,
        cookie: &str,
        url: &str,
        fallback_domain: Option<&str>,
    ) -> Result<()> {
        let lines: Vec<String> = cookie
            .split(';')
            .map(str::trim)
            .filter(|pair| !pair.is_empty())
            .map(str::to_string)
            .collect();
        self.set_cookie_lines_on(&lines, url, fallback_domain)
            .await
    }

    /// 按 Set-Cookie 原始属性写回：domain/path/secure/httpOnly/expires 有则带上。
    ///
    /// 只带 url 会让所有 Cookie 变成 host-only，跳转页在别的子域就带不上；
    /// 单条失败只记 Warn，不让一条坏 Cookie 中断整次登录。
    pub async fn set_cookie_lines(&mut self, lines: &[String], fallback_url: &str) -> Result<()> {
        self.set_cookie_lines_on(lines, fallback_url, None).await
    }

    /// 同 `set_cookie_lines`，另给「没有 Domain 属性」的 Cookie 一个兜底父域。
    pub async fn set_cookie_lines_on(
        &mut self,
        lines: &[String],
        fallback_url: &str,
        fallback_domain: Option<&str>,
    ) -> Result<()> {
        for line in lines {
            let Some(cookie) = parse_set_cookie(line) else {
                continue;
            };
            let name = cookie.name.clone();
            let mut params = json!({
                "name": cookie.name,
                "value": cookie.value,
                "url": fallback_url,
            });
            match cookie.domain {
                Some(domain) => params["domain"] = json!(domain),
                None => {
                    if let Some(domain) = fallback_domain {
                        params["domain"] = json!(domain);
                    }
                }
            }
            if let Some(path) = cookie.path {
                params["path"] = json!(path);
            }
            if cookie.secure {
                params["secure"] = json!(true);
            }
            if cookie.http_only {
                params["httpOnly"] = json!(true);
            }
            if let Some(expires) = cookie.expires {
                params["expires"] = json!(expires);
            }
            if let Err(e) = self
                .cdp
                .call("Network.setCookie", params, Some(&self.session_id))
                .await
            {
                crate::app::log::log(
                    crate::app::log::Level::Warn,
                    "orders",
                    format!("写回 Cookie 失败（{name}）：{e}"),
                );
            }
        }
        Ok(())
    }

    /// 删除一条 Cookie（淘宝「扫码成功后先清旧 unb」用）。
    pub async fn delete_cookie(
        &mut self,
        name: &str,
        domain: &str,
        partition_key: Option<&str>,
    ) -> Result<()> {
        let mut params = json!({ "name": name, "domain": domain });
        if let Some(site) = partition_key {
            params["partitionKey"] = json!({ "topLevelSite": site });
        }
        self.cdp
            .call("Network.deleteCookies", params, Some(&self.session_id))
            .await?;
        Ok(())
    }

    /// 页面里所有 frame 的 id（含跨域 iframe）。
    ///
    /// 部分平台的登录码在跨域 iframe 里，只扫主文档够不着。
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
    /// 各平台登录页结构不同：有的码在 iframe，京东/拼多多可能是主文档 canvas，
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

/// 二维码缓冲上限：长挂登录页会不断刷新图片，只留最近几张。
const QR_IMAGE_CAP: usize = 8;

/// 兜底图片的最小字节数。真二维码 PNG 经压缩后通常数 KB；favicon / 小图标
/// 普遍在 1~2 KB 以下，2000 字节能挡掉大部分误判，又不至于拒掉 >=147px 的码。
const QR_MIN_IMAGE_BYTES: usize = 2000;

/// 兜底用的拦截图必须够大，否则可能把站点图标当二维码送给前端。
fn qr_image_large_enough(data_url: &str) -> bool {
    let Some(encoded) = data_url
        .strip_prefix("data:image/")
        .and_then(|rest| rest.split_once(";base64,"))
        .map(|(_, body)| body)
    else {
        return false;
    };
    B64.decode(encoded)
        .map(|bytes| bytes.len() >= QR_MIN_IMAGE_BYTES)
        .unwrap_or(false)
}

/// 把 `Network.getResponseBody` 的 result 拼成前端 `<img src>` 可用的 dataURL。
///
/// 非 base64 的响应体在 CDP 里是 Latin-1 字节串（JSON 里的 \u00XX），
/// 必须逐字符还原成字节再编码，直接用 UTF-8 字节会把图片改坏。
fn qr_body_data_url(result: &Value, mime: &str) -> Option<String> {
    let body = result.get("body")?.as_str()?;
    if body.is_empty() {
        return None;
    }
    let encoded = if result
        .get("base64Encoded")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        body.to_string()
    } else {
        B64.encode(body.chars().map(|c| c as u8).collect::<Vec<u8>>())
    };
    Some(format!("data:{mime};base64,{encoded}"))
}

fn insert_qr_image(
    images: &mut HashMap<String, String>,
    order: &mut Vec<String>,
    url: String,
    data_url: String,
) {
    if !images.contains_key(&url) {
        order.push(url.clone());
    }
    images.insert(url, data_url);
    while order.len() > QR_IMAGE_CAP {
        let old = order.remove(0);
        images.remove(&old);
    }
}

fn match_qr_image(
    images: &HashMap<String, String>,
    order: &[String],
    src: &str,
) -> Option<String> {
    if let Some(data_url) = images.get(src) {
        return Some(data_url.clone());
    }
    // 页面给 img 加动态查询参数时按 origin+path 兜底；同路径取最近抓到的那张
    let path = src.split('?').next().unwrap_or(src);
    order.iter().rev().find_map(|url| {
        if url.split('?').next() == Some(path) {
            images.get(url).cloned()
        } else {
            None
        }
    })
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

/// 所有 `type=page` 的 target id（平台弹窗也是 page，不能只处理第一个）。
fn page_target_ids(targets: &Value) -> Vec<String> {
    targets
        .get("targetInfos")
        .and_then(Value::as_array)
        .map(|infos| {
            infos
                .iter()
                .filter(|target| target.get("type").and_then(Value::as_str) == Some("page"))
                .filter_map(|target| target.get("targetId").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// 屏外窗口 bounds。不能设 minimized：会停渲染，截图兜底与页面签名都要画面。
fn offscreen_bounds() -> Value {
    json!({
        "windowState": "normal",
        "left": -3200,
        "top": -3200,
        "width": 1280,
        "height": 960
    })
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
            return percent_decode(&value);
        }
    }
    String::new()
}

/// 平台会把中文昵称以 URL 编码写进 Cookie（`%E5%BC%A0%E4%B8%89` = 张三），
/// 展示前解码一次。Cookie 不是表单值：`+` 保持加号；非法序列原样保留；
/// UTF-8 解码失败时保留原始 `%XX` 串，避免输出替换字符（给 GBK 留余地）。
pub(crate) fn percent_decode(input: &str) -> String {
    let decoded = if input.contains('%') {
        let bytes = input.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' && i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                    out.push(hi << 4 | lo);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        }
        String::from_utf8(out).unwrap_or_else(|_| input.to_string())
    } else {
        input.to_string()
    };
    // 淘宝 tracknick 常是 `%5Cu58A8%5Cu8FF9`：URL 解码后得到 `\u58A8\u8FF9`
    // 字面串，还要按 Unicode 转义还原才是中文。只做 URL 解码会显示成一串 \uXXXX。
    unescape_unicode(&decoded)
}

fn unescape_unicode(input: &str) -> String {
    if !input.contains("\\u") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find("\\u") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        let hex: String = after.chars().take(4).collect();
        if hex.len() == 4 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            if let Ok(code) = u32::from_str_radix(&hex, 16) {
                if let Some(ch) = char::from_u32(code) {
                    out.push(ch);
                    rest = &after[4..];
                    continue;
                }
            }
        }
        out.push_str("\\u");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 一条 Set-Cookie 的解析结果。写回浏览器时按原属性落库，避免全变 host-only。
pub struct SetCookie {
    pub name: String,
    pub value: String,
    pub domain: Option<String>,
    pub path: Option<String>,
    pub secure: bool,
    pub http_only: bool,
    /// Unix 秒；Max-Age 优先于 Expires（RFC 6265）。
    pub expires: Option<i64>,
}

fn parse_http_date(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc2822(text)
        .ok()
        .or_else(|| chrono::DateTime::parse_from_str(text, "%a, %d %b %Y %H:%M:%S GMT").ok())
        .map(|dt| dt.timestamp())
}

pub fn parse_set_cookie(line: &str) -> Option<SetCookie> {
    let mut parts = line.split(';');
    let first = parts.next()?.trim();
    let (name, value) = first.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let mut out = SetCookie {
        name: name.to_string(),
        value: value.trim().to_string(),
        domain: None,
        path: None,
        secure: false,
        http_only: false,
        expires: None,
    };
    let mut max_age: Option<i64> = None;
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, val) = part.split_once('=').unwrap_or((part, ""));
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" => out.domain = Some(val.trim().to_string()),
            "path" => out.path = Some(val.trim().to_string()),
            "secure" => out.secure = true,
            "httponly" => out.http_only = true,
            "max-age" => max_age = val.trim().parse::<i64>().ok(),
            "expires" => out.expires = parse_http_date(val.trim()),
            _ => {}
        }
    }
    if let Some(age) = max_age {
        out.expires = Some(chrono::Utc::now().timestamp() + age);
    }
    Some(out)
}

/// 该 Set-Cookie 是否是删除指令（Max-Age<=0 或 Expires 已过期）。
pub fn cookie_line_deletes(line: &str) -> bool {
    parse_set_cookie(line)
        .and_then(|cookie| cookie.expires)
        .is_some_and(|expires| expires <= chrono::Utc::now().timestamp())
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
            partition_key: None,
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
        let cookies = vec![cookie("unb", "taobao.com", "123")];
        assert!(has_any_cookie(&cookies, &[("unb", "taobao")]));
    }

    /// 登录与抓取共用同一个 profile：同一时刻只允许一个会话占用，
    /// 否则后开的浏览器会把 URL 交给前一个实例然后自己退出（10061）。
    #[test]
    fn profile_guard_is_exclusive_per_profile() {
        let dir = tempfile::tempdir().expect("临时目录");
        let profile = dir.path().join("taobao");
        let first = ProfileGuard::acquire(&profile, "taobao").expect("首次应占用成功");
        let err = match ProfileGuard::acquire(&profile, "taobao") {
            Ok(_) => panic!("第二次必须被拒"),
            Err(e) => e,
        };
        assert_eq!(err.kind, ErrorKind::Conflict);
        assert!(err.message.contains("淘宝"), "错误话术应带平台名：{}", err.message);
        drop(first);
        assert!(
            ProfileGuard::acquire(&profile, "taobao").is_ok(),
            "会话结束后必须能再次占用"
        );
    }

    #[test]
    fn different_profiles_do_not_conflict() {
        let dir = tempfile::tempdir().expect("临时目录");
        let _jd = ProfileGuard::acquire(&dir.path().join("jd"), "jd").expect("京东应可占用");
        let _pdd = ProfileGuard::acquire(&dir.path().join("pdd"), "pdd").expect("拼多多应可占用");
    }

    #[test]
    fn qr_body_data_url_uses_base64_when_flagged() {
        let resp = json!({ "base64Encoded": true, "body": "iVBORw0KGgo=" });
        assert_eq!(
            qr_body_data_url(&resp, "image/png").as_deref(),
            Some("data:image/png;base64,iVBORw0KGgo=")
        );
    }

    #[test]
    fn qr_body_data_url_reencodes_latin1_body() {
        let raw = vec![0x89u8, b'P', b'N', b'G'];
        let body: String = raw.iter().map(|b| char::from(*b)).collect();
        let resp = json!({ "base64Encoded": false, "body": body });
        let expected = format!("data:image/png;base64,{}", B64.encode(&raw));
        assert_eq!(qr_body_data_url(&resp, "image/png").as_deref(), Some(expected.as_str()));
        assert_eq!(
            qr_body_data_url(&json!({ "base64Encoded": false, "body": "" }), "image/png"),
            None
        );
    }

    #[test]
    fn qr_data_url_matches_exact_then_path() {
        let url = "https://passport.jd.com/qrcode.jpg";
        let mut images = HashMap::new();
        let mut order = Vec::new();
        insert_qr_image(
            &mut images,
            &mut order,
            url.to_string(),
            "data:image/jpeg;base64,AAA".to_string(),
        );
        assert_eq!(
            match_qr_image(&images, &order, url).as_deref(),
            Some("data:image/jpeg;base64,AAA")
        );
        assert_eq!(
            match_qr_image(&images, &order, "https://passport.jd.com/qrcode.jpg?t=123").as_deref(),
            Some("data:image/jpeg;base64,AAA")
        );
        assert_eq!(match_qr_image(&images, &order, "https://other.test/qrcode.jpg"), None);
    }

    #[test]
    fn qr_image_cache_keeps_recent_eight() {
        let mut images = HashMap::new();
        let mut order = Vec::new();
        for i in 0..(QR_IMAGE_CAP + 3) {
            insert_qr_image(
                &mut images,
                &mut order,
                format!("https://x.test/{i}.png"),
                format!("data:image/png;base64,{i}"),
            );
        }
        assert_eq!(images.len(), QR_IMAGE_CAP);
        assert_eq!(order.len(), QR_IMAGE_CAP);
        assert!(!images.contains_key("https://x.test/0.png"));
        assert!(images.contains_key(&format!("https://x.test/{}.png", QR_IMAGE_CAP + 2)));
        // 同一 URL 再写入不应重复占用顺序项
        insert_qr_image(
            &mut images,
            &mut order,
            "https://x.test/10.png".to_string(),
            "new".to_string(),
        );
        assert_eq!(order.len(), QR_IMAGE_CAP);
    }

    #[test]
    fn qr_image_large_enough_rejects_icons_and_invalid_data() {
        let big = format!("data:image/png;base64,{}", B64.encode(vec![0u8; QR_MIN_IMAGE_BYTES]));
        assert!(qr_image_large_enough(&big));
        let small = format!("data:image/png;base64,{}", B64.encode(vec![0u8; QR_MIN_IMAGE_BYTES - 1]));
        assert!(!qr_image_large_enough(&small));
        assert!(!qr_image_large_enough("https://x.test/icon.png"));
        assert!(!qr_image_large_enough("data:image/png;base64,!!not-base64!!"));
    }

    #[test]
    fn nickname_of_decodes_percent_encoded_cookie() {
        let cookies = vec![cookie("tracknick", ".taobao.com", "%E5%BC%A0%E4%B8%89")];
        assert_eq!(nickname_of(&cookies, &["tracknick"]), "张三");
    }

    #[test]
    fn percent_decode_decodes_cookie_nickname() {
        assert_eq!(percent_decode("%E5%BC%A0%E4%B8%89"), "张三");
        assert_eq!(percent_decode("%e5%bc%a0%e4%b8%89"), "张三");
        assert_eq!(percent_decode("nick-%E5%BC%A0%E4%B8%89"), "nick-张三");
        // 淘宝 tracknick 的实际形态：URL 编码的 \uXXXX 字面串
        assert_eq!(percent_decode("%5Cu58A8%5Cu8FF9"), "墨迹");
        assert_eq!(percent_decode("nick%5Cu5C0F%5Cu660E"), "nick小明");
    }

    #[test]
    fn percent_decode_keeps_plain_plus_and_invalid_sequences() {
        assert_eq!(percent_decode("nick"), "nick");
        assert_eq!(percent_decode("a+b"), "a+b");
        assert_eq!(percent_decode("%ZZ"), "%ZZ");
        assert_eq!(percent_decode("nick%"), "nick%");
        assert_eq!(percent_decode("%E5%BC%A0%ZZ"), "张%ZZ");
    }

    #[test]
    fn percent_decode_falls_back_on_non_utf8_bytes() {
        // GBK 编码解码后不是合法 UTF-8，保留原始串，不输出替换字符
        assert_eq!(percent_decode("%D5%C5"), "%D5%C5");
        assert_eq!(percent_decode("%E5"), "%E5");
    }

    #[test]
    fn parse_set_cookie_keeps_original_attributes() {
        let parsed = parse_set_cookie(
            "unb=123; Domain=.taobao.com; Path=/; Secure; HttpOnly; Max-Age=3600",
        )
        .expect("应能解析");
        assert_eq!(parsed.name, "unb");
        assert_eq!(parsed.value, "123");
        assert_eq!(parsed.domain.as_deref(), Some(".taobao.com"));
        assert_eq!(parsed.path.as_deref(), Some("/"));
        assert!(parsed.secure);
        assert!(parsed.http_only);
        assert!(parsed.expires.is_some(), "Max-Age 应换算成 expires");
    }

    #[test]
    fn cookie_deletion_flags_max_age_zero_and_past_expires() {
        assert!(cookie_line_deletes("unb=; Max-Age=0"));
        assert!(cookie_line_deletes(
            "unb=; Expires=Thu, 01 Jan 1970 00:00:00 GMT"
        ));
        assert!(!cookie_line_deletes("unb=123; Path=/"));
        assert!(!cookie_line_deletes(
            "unb=123; Expires=Wed, 21 Oct 2099 07:28:00 GMT"
        ));
    }

    #[test]
    fn page_target_ids_keep_all_pages_and_drop_others() {
        let targets = json!({
            "targetInfos": [
                { "type": "page", "targetId": "p1" },
                { "type": "background_page", "targetId": "b1" },
                { "type": "page", "targetId": "p2" },
                { "type": "iframe", "targetId": "i1" },
                { "type": "page" }
            ]
        });
        assert_eq!(
            page_target_ids(&targets),
            vec!["p1".to_string(), "p2".to_string()],
            "所有 page 都要选中，非 page 或缺 id 的丢弃"
        );
    }

    #[test]
    fn offscreen_bounds_stay_off_screen_without_minimizing() {
        let bounds = offscreen_bounds();
        assert_eq!(bounds["left"], json!(-3200));
        assert_eq!(bounds["top"], json!(-3200));
        assert_eq!(bounds["windowState"], json!("normal"));
        assert_eq!(bounds["width"], json!(1280));
        assert_eq!(bounds["height"], json!(960));
    }
}
