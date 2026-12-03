//! 后端进程的落点解析与生命周期原语。
//!
//! 只回答五个问题：后端 exe 在哪、怎么拉起、端口是否就绪、怎么优雅退出、
//! 怎么问后端要版本信息。数据目录规则与 src-tauri/src/app/paths.rs 对齐：
//! debug 构建用仓库根 data/（编译期 CARGO_MANIFEST_DIR），release 用 exe 同级
//! data/，AIMANAGER_DATA_DIR 可覆盖。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// 后端是控制台子系统程序（契约 19）：不给它弹控制台，输出走管道进启动器窗口。
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    /// AIMANAGER_BACKEND_EXE 指定
    Env,
    /// 启动器同级（打包布局：portable zip / 安装目录）
    Sibling,
    /// 仓库开发布局（src-tauri/target/<profile>）
    Repo,
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub kind: LayoutKind,
    pub exe: PathBuf,
    pub cwd: PathBuf,
    pub data_dir: PathBuf,
    pub dist_index: PathBuf,
}

impl Layout {
    pub fn app_jsonl(&self) -> PathBuf {
        self.data_dir.join("logs").join("app.jsonl")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.data_dir.join("logs")
    }
}

/// 从 start 目录向上找含 src-tauri/Cargo.toml 的仓库根。
fn repo_root(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start.to_path_buf());
    while let Some(d) = dir {
        if d.join("src-tauri").join("Cargo.toml").is_file() {
            return Some(d);
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    None
}

/// 缺 exe 时的指引：启动器不构建（保持轻量），只把路指清楚。
fn missing_hint() -> String {
    "未找到后端 ai-manager.exe。请先完成构建：开发期在仓库根运行 start.cmd \
     （或 npm run build 后 cargo build）；安装版请把 ai-manager.exe 放在本启动器同级目录。"
        .to_string()
}

/// 数据目录（启动器自身视角）：配置读写要在后端 exe 缺失时也能工作，
/// 所以按启动器所在目录找仓库锚点，而不是等 resolve() 成功。
pub fn data_dir() -> PathBuf {
    let anchor = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    data_dir_at(anchor.as_deref())
}

/// 与 src-tauri/src/app/paths.rs 同口径：环境变量 → 仓库根 data/ → 锚点同级 data/。
fn data_dir_at(anchor: Option<&Path>) -> PathBuf {
    if let Some(dir) = std::env::var_os("AIMANAGER_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let anchor = anchor.unwrap_or(Path::new("."));
    repo_root(anchor)
        .map(|root| root.join("data"))
        .unwrap_or_else(|| anchor.join("data"))
}

/// 定位后端与配套目录。候选顺序：环境变量 → 启动器同级 → 仓库 target/debug → target/release。
pub fn resolve() -> Result<Layout, String> {
    let launcher_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or("定位启动器自身失败")?;

    let mut picked: Option<(PathBuf, LayoutKind)> = None;
    if let Some(exe) = std::env::var_os("AIMANAGER_BACKEND_EXE").map(PathBuf::from) {
        if exe.is_file() {
            picked = Some((exe, LayoutKind::Env));
        }
    }
    if picked.is_none() {
        let sibling = launcher_dir.join("ai-manager.exe");
        if sibling.is_file() {
            picked = Some((sibling, LayoutKind::Sibling));
        }
    }
    if picked.is_none() {
        if let Some(root) = repo_root(&launcher_dir) {
            for profile in ["debug", "release"] {
                let exe = root
                    .join("src-tauri")
                    .join("target")
                    .join(profile)
                    .join("ai-manager.exe");
                if exe.is_file() {
                    picked = Some((exe, LayoutKind::Repo));
                    break;
                }
            }
        }
    }
    let (exe, kind) = picked.ok_or_else(missing_hint)?;

    // 仓库布局以 src-tauri/Cargo.toml 为锚：cwd 与数据目录都按仓库根（同 start.cmd 的 /D 仓库根）。
    let exe_dir = exe.parent().unwrap_or(Path::new(".")).to_path_buf();
    let root = repo_root(&exe_dir);
    let data_dir = data_dir_at(Some(&exe_dir));
    let dist_index = root
        .as_ref()
        .map(|r| r.join("dist").join("index.html"))
        .unwrap_or_else(|| exe_dir.join("dist").join("index.html"));
    let cwd = root.unwrap_or(exe_dir);

    Ok(Layout {
        kind,
        exe,
        cwd,
        data_dir,
        dist_index,
    })
}

/// 拉起后端：CREATE_NO_WINDOW + 输出管道。工作目录与 start.cmd 的 /D 一致。
/// 端口经环境变量下发（默认端口也显式传，避免启动器与后端两份默认值漂移）。
pub fn spawn_backend(layout: &Layout, port: u16) -> Result<Child, String> {
    use std::os::windows::process::CommandExt;
    Command::new(&layout.exe)
        .current_dir(&layout.cwd)
        .env("AIMANAGER_WEB_PORT", port.to_string())
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("拉起后端失败（{}）：{e}", layout.exe.display()))
}

/// 端口就绪判定：后端 axum 只绑 127.0.0.1，直连探测，不走系统代理。
pub fn port_open(port: u16) -> bool {
    let Ok(addr) = format!("127.0.0.1:{port}").parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()
}

/// 本机命令通道请求。后端安全面要求自定义头 `x-ai-manager-web`（web.rs security_guard）；
/// 本工具形态（无 Origin）与 curl 同类，放行。Connection: close 简化响应读取。
fn post_request(port: u16, path: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\n\
         x-ai-manager-web: 1\r\n\
         Content-Length: 2\r\n\
         Connection: close\r\n\
         \r\n\
         {{}}"
    )
}

/// 发一次本机 POST，返回 (状态码, 响应体)。
fn post(port: u16, path: &str) -> Result<(u16, String), String> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e| format!("端口解析失败：{e}"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|e| format!("连接后端失败：{e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    stream
        .write_all(post_request(port, path).as_bytes())
        .map_err(|e| format!("发送请求失败：{e}"))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("读取响应失败：{e}"))?;
    parse_response(&raw)
}

/// 解析 HTTP 响应：状态行 + 头 + 体。体支持 Content-Length 与 chunked 两种。
fn parse_response(raw: &[u8]) -> Result<(u16, String), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("响应缺少头部分隔")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status_line = head.lines().next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("响应状态行无法解析：{status_line}"))?;
    let body = &raw[split + 4..];
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(body)
    } else {
        body.to_vec()
    };
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// chunked 解码：hyper 对长度未知的响应会用这种编码。
fn decode_chunked(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = rest.windows(2).position(|w| w == b"\r\n") {
        let size_line = String::from_utf8_lossy(&rest[..pos]);
        let size_text = size_line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let start = pos + 2;
        if rest.len() < start + size {
            break;
        }
        out.extend_from_slice(&rest[start..start + size]);
        rest = &rest[start + size..];
        // 每个 chunk 数据后面跟 CRLF
        if rest.starts_with(b"\r\n") {
            rest = &rest[2..];
        }
    }
    out
}

/// 通知后端优雅退出（复用界面电源按钮同一条命令链路，不新增后端接口）。
pub fn request_quit(port: u16) -> Result<(), String> {
    let (status, _) = post(port, "/cmd/app_quit")?;
    if status == 200 {
        Ok(())
    } else {
        Err(format!("后端未确认退出指令：HTTP {status}"))
    }
}

#[derive(Debug, Clone)]
pub struct UpdateOutcome {
    pub current: String,
    pub latest: String,
    pub has_update: bool,
    pub url: String,
}

/// 问后端要版本信息：GitHub 检查逻辑只在后端实现一份，启动器不重复造。
pub fn check_update(port: u16) -> Result<UpdateOutcome, String> {
    let (status, body) = post(port, "/cmd/update_check")?;
    if status != 200 {
        return Err(format!("检查更新失败：HTTP {status}"));
    }
    let value: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("响应不是合法 JSON：{e}"))?;
    if value.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let reason = value
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("未知错误");
        return Err(format!("检查更新失败：{reason}"));
    }
    let data = value.get("data").ok_or("响应缺少 data")?;
    let text = |key: &str| {
        data.get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    Ok(UpdateOutcome {
        current: text("current"),
        latest: text("latest"),
        has_update: data.get("has_update").and_then(|v| v.as_bool()) == Some(true),
        url: text("url"),
    })
}

/// 用默认程序打开 URL 或目录（打开界面 / 日志目录）。与后端 process::open_url 同一 API。
pub fn open_target(target: &str) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = HSTRING::from("open");
    let file = HSTRING::from(target);
    let code = unsafe { ShellExecuteW(None, &verb, &file, None, None, SW_SHOWNORMAL) }.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("系统拒绝打开：{target}"))
    }
}

pub fn open_ui(port: u16) -> Result<(), String> {
    open_target(&format!("http://127.0.0.1:{port}/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_root_walks_up_to_marker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        let deep = root.join("a").join("b");
        std::fs::create_dir_all(root.join("src-tauri")).unwrap();
        std::fs::write(root.join("src-tauri").join("Cargo.toml"), "[package]").unwrap();
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(repo_root(&deep), Some(root));
    }

    #[test]
    fn repo_root_is_none_without_marker() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(repo_root(&deep), None);
    }

    #[test]
    fn post_request_carries_security_header_and_body() {
        let req = post_request(6001, "/cmd/update_check");
        assert!(req.starts_with("POST /cmd/update_check HTTP/1.1"), "{req}");
        assert!(req.contains("Host: 127.0.0.1:6001"), "{req}");
        assert!(req.contains("x-ai-manager-web: 1"), "{req}");
        assert!(req.contains("Content-Length: 2"), "{req}");
        assert!(req.ends_with("{}"), "{req}");
    }

    #[test]
    fn parse_response_reads_plain_body() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\n{\"ok\":1}";
        let (status, body) = parse_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "{\"ok\":1}");
    }

    #[test]
    fn parse_response_decodes_chunked_body() {
        // `{"ok"` 5 字节 + `:1}` 3 字节
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"ok\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        let (status, body) = parse_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "{\"ok\":1}");
    }

    #[test]
    fn decode_chunked_keeps_multibyte_split_across_chunks() {
        // “中” 占 3 字节，被切成 1+2：按字节拼回后仍是合法 UTF-8
        let body = b"1\r\n\xe4\r\n2\r\n\xb8\xad\r\n0\r\n\r\n";
        let out = decode_chunked(body);
        assert_eq!(String::from_utf8(out).unwrap(), "中");
    }

    #[test]
    fn parse_response_rejects_malformed() {
        assert!(parse_response(b"garbage").is_err());
        assert!(parse_response(b"HTTP/1.1 abc\r\n\r\n").is_err());
    }

    #[test]
    fn unused_local_port_is_not_open() {
        // 127.0.0.1:1 拒绝连接是稳定的（无代理介入，直连探测）
        assert!(!port_open(1));
    }

    #[test]
    fn missing_hint_names_the_build_entry() {
        assert!(missing_hint().contains("start.cmd"));
        assert!(missing_hint().contains("ai-manager.exe"));
    }
}
