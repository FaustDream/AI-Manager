//! CDP（Chrome DevTools Protocol）客户端与浏览器探测。
//!
//! 订单抓取与「豆包浏览器登录」共用这一层：
//! - 订单抓取用**持久 profile**（`data/orders/profiles/<platform>`）当签名宿主；
//! - 豆包登录用**临时 profile**，退出即删。
//!
//! 为什么不直接读浏览器的 Cookie 库：Chrome 127+ 是 v20 应用绑定加密，
//! 现有的 DPAPI + AES-GCM 只解得了 v10。CDP 的 `Network.getCookies` 拿到的是
//! 浏览器解密后的明文，且与页面会话天然一致。
//!
//! 只连本机环回地址，`--remote-debugging-port=0` 由系统分配随机端口。

use crate::app::error::{AppError, ErrorKind, Result};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{client_async, WebSocketStream};

/// 等浏览器写 `DevToolsActivePort` 的时限。
const PORT_TIMEOUT_MS: u64 = 15 * 1000;
/// 轮询端口文件的间隔。
const PORT_POLL_MS: u64 = 150;
/// 单次「端口是否已监听」探测的超时：只连本机环回，不该等久。
const PORT_PROBE_MS: u64 = 300;
/// CDP 连接重试次数与间隔。
///
/// 文件写出与监听就绪不是同一时刻：Edge 冷启动时可能先落盘、几百毫秒后才 listen，
/// 原来的 6×300ms 不够用，会把一次竞态报成「连不上调试端口（10061）」。
const CONNECT_ATTEMPTS: usize = 10;
const CONNECT_INTERVAL_MS: u64 = 400;
/// 关闭残留实例后，等它释放 profile 的时限。
const PROFILE_RELEASE_MS: u64 = 8 * 1000;

/// 给界面展示浏览器列表用。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct BrowserInfo {
    pub id: String,
    pub name: String,
}

/// 探测 Chrome / Edge 的安装位置。只看 exe 在不在，绝不碰用户的日常浏览器 profile。
pub fn discover_browsers() -> Vec<BrowserInfo> {
    let mut out = Vec::new();
    if browser_exe("chrome").is_some() {
        out.push(BrowserInfo {
            id: "chrome".into(),
            name: "Chrome".into(),
        });
    }
    if browser_exe("edge").is_some() {
        out.push(BrowserInfo {
            id: "edge".into(),
            name: "Edge".into(),
        });
    }
    out
}

/// 按 id 找浏览器可执行文件。Chrome 优先，Edge 兜底（`id` 为空时）。
pub fn browser_exe(id: &str) -> Option<PathBuf> {
    let pf = std::env::var("ProgramFiles").ok().map(PathBuf::from);
    let pfx86 = std::env::var("ProgramFiles(x86)").ok().map(PathBuf::from);
    let local = std::env::var("LOCALAPPDATA").ok().map(PathBuf::from);
    let candidates: Vec<Option<PathBuf>> = match id {
        "edge" => vec![
            pfx86.map(|p| p.join("Microsoft/Edge/Application/msedge.exe")),
            pf.map(|p| p.join("Microsoft/Edge/Application/msedge.exe")),
        ],
        "chrome" => vec![
            pf.map(|p| p.join("Google/Chrome/Application/chrome.exe")),
            pfx86.map(|p| p.join("Google/Chrome/Application/chrome.exe")),
            local.map(|p| p.join("Google/Chrome/Application/chrome.exe")),
        ],
        _ => {
            let mut all = Vec::new();
            all.extend(browser_exe("chrome"));
            all.extend(browser_exe("edge"));
            return all.into_iter().next();
        }
    };
    candidates.into_iter().flatten().find(|p| p.exists())
}

/// 浏览器窗口形态。
///
/// 订单抓取**不用无头**：京东订单页要页面签名器、拼多多要
/// anti_content hook，无头模式在这些站点上会被风控或渲染差异误判。
/// `Offscreen` 是有头窗口移到屏幕外，行为与 Reflow 的隐藏 BrowserWindow 等价。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserMode {
    /// 用户可见（登录、过滑块）
    Visible,
    /// 有头但移出屏幕（抓取签名宿主）
    Offscreen,
    /// 无头（只留给不依赖页面环境的场景）
    Headless,
}

/// 启动一个独立浏览器会话。
///
/// `DETACHED_PROCESS`：不继承本进程控制台，避免关终端时浏览器跟着退出。
pub fn launch_browser(
    browser_id: &str,
    profile: &Path,
    url: &str,
    mode: BrowserMode,
) -> Result<Child> {
    launch_browser_with(browser_id, profile, url, mode, &[])
}

/// 同 `launch_browser`，另加启动参数（登录窗口走代理用 `--proxy-server=…`）。
pub fn launch_browser_with(
    browser_id: &str,
    profile: &Path,
    url: &str,
    mode: BrowserMode,
    extra_args: &[String],
) -> Result<Child> {
    let exe = browser_exe(browser_id)
        .ok_or_else(|| AppError::new(ErrorKind::Io, "没有找到可用的 Chrome / Edge"))?;
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    // 持久 profile 可能留着上一次会话的端口文件。这里不再直接删：那个文件指向
    // 仍在占用 profile 的旧实例，是唯一能把它优雅关掉的把手。清理统一交给
    // `prepare_profile`（先判断占用 → 关旧实例 → 再删文件）。

    let mut cmd = Command::new(&exe);
    cmd.arg("--remote-debugging-port=0")
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-background-mode")
        .arg("--disable-extensions")
        .arg("--disable-sync")
        .arg("--mute-audio")
        .arg("--remote-allow-origins=*")
        .arg("--window-size=1280,960");
    match mode {
        BrowserMode::Visible => {}
        BrowserMode::Offscreen => {
            // 移到屏幕外：仍是真实渲染栈，只是用户看不见
            cmd.arg("--window-position=-2400,-2400");
        }
        BrowserMode::Headless => {
            cmd.arg("--headless=new").arg("--disable-gpu");
        }
    }
    // 额外参数排在固定参数之后、URL 之前：URL 必须是最后一个位置参数
    cmd.args(extra_args);
    cmd.arg(url).creation_flags(DETACHED_PROCESS);
    cmd.spawn()
        .map_err(|e| AppError::new(ErrorKind::Io, format!("启动浏览器失败：{e}")))
}

pub fn rand_suffix() -> String {
    let mut buf = [0u8; 8];
    let _ = getrandom::getrandom(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// 启动前确认 profile 没有被上一次残留的浏览器会话占着。
///
/// 10061 的成因：旧实例还持有 profile，新实例把 URL 交给它之后自己退出，
/// `DevToolsActivePort` 不更新，于是读不到端口 / 连不上端口。这里先判断占用，
/// 再让旧实例自己关（走它自己的调试端点），确认释放后才允许启动新实例。
///
/// **不按进程名杀浏览器**：用户自己的 Chrome/Edge 用的是别的 profile，
/// 按名字扫会误杀正在用的浏览器；而命令行匹配要拉子进程（wmic 在新版
/// Windows 已移除），既慢又可能被安全软件拦。这里只用 profile 自己的
/// `lockfile` 与调试端点，命中的必然是「用这个 profile 启动的那个实例」。
pub async fn prepare_profile(profile: &Path) -> Result<()> {
    let port_file = profile.join("DevToolsActivePort");
    if !profile_in_use(profile) {
        let _ = std::fs::remove_file(&port_file);
        return Ok(());
    }

    // 残留实例还活着：读它写下的调试端点，让它自己退出（Browser.close）
    if let Some(ws_url) = read_devtools_port_file(&port_file).await {
        if let Ok(mut cdp) = CdpClient::connect_with(
            &ws_url,
            3,
            Duration::from_millis(200),
        )
        .await
        {
            let _ = cdp
                .call_with_timeout("Browser.close", json!({}), None, Duration::from_secs(3))
                .await;
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_millis(PROFILE_RELEASE_MS);
    while profile_in_use(profile) {
        if tokio::time::Instant::now() >= deadline {
            return Err(AppError::new(
                ErrorKind::Conflict,
                "上一个浏览器会话没有退出（窗口可能还在后台），请稍后重试或重启应用",
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let _ = std::fs::remove_file(&port_file);
    Ok(())
}

/// profile 是否正被某个浏览器进程占用。
///
/// 判据是 Chromium 在用户数据目录根写下的 `lockfile`：运行期间以独占方式打开，
/// 进程退出（含被强杀）即删除。所以「文件在 + 独占打开失败」= 有活实例。
/// 只在文件存在时才探测：新 profile 不该由我们创建这个文件。
pub fn profile_in_use(profile: &Path) -> bool {
    let lock = profile.join("lockfile");
    lock.exists() && lock_is_held(&lock)
}

/// 文件是否被别的进程独占着（Windows 上以 `share_mode(0)` 打开必然失败）。
fn lock_is_held(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(path)
    {
        Ok(file) => {
            drop(file);
            false
        }
        // 32 = ERROR_SHARING_VIOLATION（被别的进程占用）。
        // std 不保证把它映射成 PermissionDenied（实测落到 Uncategorized），所以按原始错误码判。
        // 真正的权限/路径故障（如 5 = ACCESS_DENIED）不能算占用：
        // 那会让启动流程空等后报「上个会话没退出」，把真实故障藏起来。
        Err(e) => matches!(e.raw_os_error(), Some(32))
    }
}

/// 读端口文件并确认端口真的在监听，返回可连的 ws 地址。
///
/// 文件先落盘、监听后起来的窗口期很常见，这里连不上就当「还没就绪」。
async fn read_devtools_port_file(port_file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(port_file).ok()?;
    let (port, ws_path) = parse_devtools_active_port(&text)?;
    if port_ready(port).await {
        Some(devtools_ws_url(port, &ws_path))
    } else {
        None
    }
}

/// 解析 `DevToolsActivePort`：第一行端口、第二行浏览器 WebSocket 路径。
fn parse_devtools_active_port(text: &str) -> Option<(u16, String)> {
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse::<u16>().ok()?;
    let ws_path = lines.next()?.trim().to_string();
    if port == 0 || ws_path.is_empty() {
        return None;
    }
    Some((port, ws_path))
}

fn devtools_ws_url(port: u16, ws_path: &str) -> String {
    format!("ws://127.0.0.1:{port}{ws_path}")
}

/// 端口是否已在监听（只连本机环回）。
async fn port_ready(port: u16) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_millis(PORT_PROBE_MS),
            TcpStream::connect(("127.0.0.1", port))
        )
        .await,
        Ok(Ok(_))
    )
}

/// 读 `<profile>/DevToolsActivePort`：第一行端口、第二行浏览器 WebSocket 路径。
///
/// 只有「文件存在 + 端口已监听」才算就绪：Chrome 可能先写文件、监听还没起来，
/// 这时立刻返回就会连出一个 10061。
pub async fn read_devtools_port(profile: &Path) -> Result<String> {
    read_devtools_port_within(profile, Duration::from_millis(PORT_TIMEOUT_MS)).await
}

/// 同 `read_devtools_port`，时限可注入（单测用短时限，不拖慢测试）。
pub async fn read_devtools_port_within(profile: &Path, timeout: Duration) -> Result<String> {
    let port_file = profile.join("DevToolsActivePort");
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(url) = read_devtools_port_file(&port_file).await {
            return Ok(url);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(AppError::new(
                ErrorKind::Io,
                "浏览器调试端口一直没就绪，请重试",
            ));
        }
        tokio::time::sleep(Duration::from_millis(PORT_POLL_MS)).await;
    }
}

/// CDP over WebSocket 客户端。串行调用：一条命令等到响应再发下一条。
pub struct CdpClient {
    ws: WebSocketStream<TcpStream>,
    next_id: u64,
}

impl CdpClient {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_with(
            url,
            CONNECT_ATTEMPTS,
            Duration::from_millis(CONNECT_INTERVAL_MS),
        )
        .await
    }

    /// 同 `connect`，重试次数与间隔可注入（单测用短参数，不等真实浏览器）。
    pub async fn connect_with(url: &str, attempts: usize, interval: Duration) -> Result<Self> {
        let attempts = attempts.max(1);
        let mut last = None;
        for attempt in 0..attempts {
            match Self::connect_once(url).await {
                Ok(cdp) => return Ok(cdp),
                Err(e) => {
                    last = Some(e);
                    if attempt + 1 < attempts {
                        tokio::time::sleep(interval).await;
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| AppError::new(ErrorKind::Io, "浏览器调试端口连接失败")))
    }

    async fn connect_once(url: &str) -> Result<Self> {
        let request = url
            .into_client_request()
            .map_err(|e| AppError::new(ErrorKind::Io, format!("调试地址无效：{e}")))?;
        let port = parse_ws_port(url)?;
        let stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|e| AppError::new(ErrorKind::Io, format!("连不上浏览器调试端口：{e}")))?;
        let (ws, _) = client_async(request, stream)
            .await
            .map_err(|e| AppError::new(ErrorKind::Io, format!("WebSocket 握手失败：{e}")))?;
        Ok(Self { ws, next_id: 0 })
    }

    /// 默认 10 秒超时。
    pub async fn call(
        &mut self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
    ) -> Result<Value> {
        self.call_with_timeout(method, params, session_id, Duration::from_secs(10))
            .await
    }

    /// 发一条 CDP 命令并等对应 id 的响应；事件（无 id）直接跳过。
    pub async fn call_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
        timeout: Duration,
    ) -> Result<Value> {
        self.call_with_events(method, params, session_id, timeout, |_| {})
            .await
    }

    /// 同 `call_with_timeout`，但等响应期间到达的事件逐条交给 `on_event`
    /// （需要边等命令边处理事件的地方用，比如拦截页面导航）。
    pub async fn call_with_events(
        &mut self,
        method: &str,
        params: Value,
        session_id: Option<&str>,
        timeout: Duration,
        mut on_event: impl FnMut(&Value),
    ) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({ "id": id, "method": method, "params": params });
        if let Some(sid) = session_id {
            msg["sessionId"] = json!(sid);
        }
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| AppError::new(ErrorKind::Io, format!("浏览器连接已断开：{e}")))?;

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let item = tokio::time::timeout_at(deadline, self.ws.next())
                .await
                .map_err(|_| AppError::new(ErrorKind::Io, format!("浏览器响应超时（{method}）")))?
                .ok_or_else(|| AppError::new(ErrorKind::Io, "浏览器连接已断开"))?
                .map_err(|e| AppError::new(ErrorKind::Io, format!("浏览器通信失败：{e}")))?;
            if let Message::Text(text) = item {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                if v.get("id").and_then(Value::as_u64) != Some(id) {
                    // 这段时间没有在等别的命令：其余响应不可能出现，到这里的一定是事件
                    on_event(&v);
                    continue;
                }
                if let Some(err) = v.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("CDP 错误");
                    return Err(AppError::new(
                        ErrorKind::Io,
                        format!("浏览器调试失败：{msg}"),
                    ));
                }
                return Ok(v.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    /// 只收不发：在 `duration` 内把到达的事件逐条交给 `on_event`。
    ///
    /// 事件只在这条连接被读取时才会送达——没有命令在等的时候，想及时看到导航请求
    /// 就得有人守着读。浏览器先断开时静默返回，由调用方按进程状态判断「窗口关了」。
    pub async fn listen(&mut self, duration: Duration, mut on_event: impl FnMut(&Value)) {
        let deadline = tokio::time::Instant::now() + duration;
        while let Ok(item) = tokio::time::timeout_at(deadline, self.ws.next()).await {
            // 流结束（None）与通信出错都按「窗口关了」处理：静默返回，由调用方按进程状态判断
            let Some(Ok(Message::Text(text))) = item else {
                return;
            };
            let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if value.get("id").is_none() {
                on_event(&value);
            }
        }
    }
}

fn parse_ws_port(url: &str) -> Result<u16> {
    let rest = url
        .strip_prefix("ws://127.0.0.1:")
        .or_else(|| url.strip_prefix("ws://localhost:"))
        .ok_or_else(|| AppError::new(ErrorKind::Io, "调试地址不是本机 ws"))?;
    rest.split('/')
        .next()
        .unwrap_or("")
        .parse::<u16>()
        .map_err(|_| AppError::new(ErrorKind::Io, "调试端口无效"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use tempfile::tempdir;

    /// 起一个监听再立刻释放，拿一个确定没人监听的端口。
    fn free_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("应能绑定临时端口");
        listener.local_addr().expect("应有本地地址").port()
    }

    #[test]
    fn parses_devtools_active_port_lines() {
        assert_eq!(
            parse_devtools_active_port("1987\n/devtools/browser/abc\n"),
            Some((1987, "/devtools/browser/abc".to_string()))
        );
        // 端口 0 / 缺第二行 / 非数字都不是有效端口文件
        assert_eq!(parse_devtools_active_port("0\n/devtools/browser/abc"), None);
        assert_eq!(parse_devtools_active_port("1987\n"), None);
        assert_eq!(parse_devtools_active_port("not-a-port\n/x"), None);
        assert_eq!(parse_devtools_active_port(""), None);
    }

    /// 只有 lockfile 文件、没有进程持有（上次被强杀的残留）时不能算占用，
    /// 否则每次启动都会被自己的旧文件拒之门外。
    #[test]
    fn stale_lockfile_is_not_in_use() {
        let dir = tempdir().expect("临时目录");
        std::fs::write(dir.path().join("lockfile"), b"").expect("写 lockfile");
        assert!(!profile_in_use(dir.path()));
    }

    /// 浏览器运行期间 lockfile 是独占打开的：探到占用，释放后恢复可用。
    #[test]
    fn held_lockfile_marks_profile_in_use() {
        let dir = tempdir().expect("临时目录");
        let lock = dir.path().join("lockfile");
        std::fs::write(&lock, b"").expect("写 lockfile");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&lock)
            .expect("应能独占打开");
        assert!(profile_in_use(dir.path()), "被独占时应判定为占用");
        drop(held);
        assert!(!profile_in_use(dir.path()), "释放后不应再判为占用");
    }

    #[test]
    fn fresh_profile_is_not_in_use() {
        let dir = tempdir().expect("临时目录");
        assert!(!profile_in_use(dir.path()));
    }

    /// 权限类失败不是「被浏览器占用」：把目录当 lockfile 时独占打开必然失败，
    /// 此时应能继续走启动流程，而不是空等后报「上个会话没退出」。
    #[test]
    fn unreadable_lockfile_is_not_treated_as_in_use() {
        let dir = tempdir().expect("临时目录");
        std::fs::create_dir(dir.path().join("lockfile")).expect("造一个打不开的 lockfile");
        assert!(!profile_in_use(dir.path()));
    }

    /// 端口文件先落盘、监听还没起来的窗口期：必须继续等，不能把旧端口当就绪。
    #[tokio::test]
    async fn written_but_unlistened_port_is_not_ready() {
        let dir = tempdir().expect("临时目录");
        let port = free_port();
        std::fs::write(
            dir.path().join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x\n"),
        )
        .expect("写端口文件");
        let err = read_devtools_port_within(dir.path(), Duration::from_millis(400))
            .await
            .expect_err("端口没监听时必须报错");
        assert!(err.to_string().contains("没就绪"), "错误话术应指向端口未就绪：{err}");
    }

    #[tokio::test]
    async fn listening_port_yields_ws_url() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("应能监听");
        let port = listener.local_addr().expect("本地地址").port();
        let dir = tempdir().expect("临时目录");
        std::fs::write(
            dir.path().join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x\n"),
        )
        .expect("写端口文件");
        let url = read_devtools_port_within(dir.path(), Duration::from_millis(600))
            .await
            .expect("端口在监听时应当就绪");
        assert_eq!(url, format!("ws://127.0.0.1:{port}/devtools/browser/x"));
        drop(listener);
    }

    #[tokio::test]
    async fn missing_port_file_times_out() {
        let dir = tempdir().expect("临时目录");
        assert!(
            read_devtools_port_within(dir.path(), Duration::from_millis(200))
                .await
                .is_err(),
            "没有端口文件时必须超时报错"
        );
    }

    /// 连接重试必须有上限：端口一直连不上时要及时返回，不能无限等。
    #[tokio::test]
    async fn connect_gives_up_after_attempts() {
        let port = free_port();
        let url = format!("ws://127.0.0.1:{port}/devtools/browser/x");
        let err = match CdpClient::connect_with(&url, 2, Duration::from_millis(10)).await {
            Ok(_) => panic!("端口连不上时必须报错"),
            Err(e) => e,
        };
        assert!(
            err.to_string().contains("连不上") || err.to_string().contains("失败"),
            "错误应说明连接失败：{err}"
        );
    }
}
