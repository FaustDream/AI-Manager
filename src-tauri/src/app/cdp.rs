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
use crate::app::timeutil::now_ms;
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
const PORT_TIMEOUT_MS: i64 = 15 * 1000;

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
/// 订单抓取**不用无头**：京东订单页要页面签名器、闲鱼要页面 SDK、拼多多要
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

    // 持久 profile 会留下上一次会话的端口文件：不删就会读到已关闭实例的旧端口，
    // 表现为「连不上浏览器调试端口（10061）」（2026-12-04 用户实测）。
    let _ = std::fs::remove_file(profile.join("DevToolsActivePort"));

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

/// 读 `<profile>/DevToolsActivePort`：第一行端口、第二行浏览器 WebSocket 路径。
pub async fn read_devtools_port(profile: &Path) -> Result<String> {
    let path = profile.join("DevToolsActivePort");
    let deadline = now_ms() + PORT_TIMEOUT_MS;
    loop {
        if now_ms() >= deadline {
            return Err(AppError::new(
                ErrorKind::Io,
                "浏览器调试端口一直没就绪，请重试",
            ));
        }
        if let Ok(text) = std::fs::read_to_string(&path) {
            let mut lines = text.lines();
            let port = lines.next().unwrap_or("").trim().to_string();
            let ws_path = lines.next().unwrap_or("").trim().to_string();
            if !port.is_empty() && !ws_path.is_empty() {
                return Ok(format!("ws://127.0.0.1:{port}{ws_path}"));
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// CDP over WebSocket 客户端。串行调用：一条命令等到响应再发下一条。
pub struct CdpClient {
    ws: WebSocketStream<TcpStream>,
    next_id: u64,
}

impl CdpClient {
    pub async fn connect(url: &str) -> Result<Self> {
        // 端口文件刚写出时监听可能还没起来：短重试几次，别把一次竞态报成「连不上」
        let mut last = None;
        for _ in 0..6 {
            match Self::connect_once(url).await {
                Ok(cdp) => return Ok(cdp),
                Err(e) => {
                    last = Some(e);
                    tokio::time::sleep(Duration::from_millis(300)).await;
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
