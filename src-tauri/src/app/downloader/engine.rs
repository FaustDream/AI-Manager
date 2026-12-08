//! yt-dlp 调用层。唯一会拼参数、起子进程、读进度的地方；
//! 解析走可注入的 Analyzer，测试用假 JSON，不联网、不下载。

use super::types::{DownloadType, DownloaderFormat, DownloaderMedia};
use crate::app::error::{AppError, ErrorKind, Result};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 解析后端。真实实现跑 yt-dlp；测试注入内存 JSON，避免联网。
pub trait Analyzer: Send + Sync {
    fn analyze(&self, url: &str) -> Result<Value>;
}

pub struct YtDlpAnalyzer {
    pub exe: PathBuf,
}

impl Analyzer for YtDlpAnalyzer {
    fn analyze(&self, url: &str) -> Result<Value> {
        if !self.exe.is_file() {
            return Err(AppError::new(
                ErrorKind::Invalid,
                format!("yt-dlp 不存在：{}", self.exe.display()),
            ));
        }
        let (program, prefix) = command_for(&self.exe)?;
        let output = Command::new(program)
            .args(&prefix)
            .args(build_analyze_args(url))
            .output()
            .map_err(|e| AppError::new(ErrorKind::Io, format!("启动 yt-dlp 失败：{e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AppError::new(
                ErrorKind::Provider,
                format!("解析失败：{}", sanitize_error(&stderr)),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        serde_json::from_str(stdout.trim()).map_err(Into::into)
    }
}

/// 单条视频解析：`--dump-single-json` 只吐元信息，`--no-playlist` 避免整集展开。
pub fn build_analyze_args(url: &str) -> Vec<String> {
    vec![
        "--dump-single-json".into(),
        "--no-playlist".into(),
        "--no-warnings".into(),
        url.to_string(),
    ]
}

#[derive(Debug, Clone)]
pub struct DownloadArgs<'a> {
    pub url: &'a str,
    pub format_id: Option<&'a str>,
    pub download_type: DownloadType,
    pub output_dir: &'a str,
    /// None/空串表示不做 FFmpeg 后处理
    pub ffmpeg_path: Option<&'a str>,
}

/// 参数拼装是纯函数：格式选择与输出模板都在这里定死，可从测试逐项断言。
/// 输出模板用 yt-dlp 的 `%(title)s` 占位符，标题不经过我们拼进路径——
/// 既让 yt-dlp 自己处理非法字符，也避免把链接里的字符串当路径片段注入。
pub fn build_download_args(args: &DownloadArgs<'_>) -> Result<Vec<String>> {
    if !args.download_type.is_supported() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("暂不支持的下载类型：{}", args.download_type.as_str()),
        ));
    }
    let has_ffmpeg = args
        .ffmpeg_path
        .map(|p| !p.trim().is_empty())
        .unwrap_or(false);
    let explicit = args.format_id.map(str::trim).filter(|s| !s.is_empty());
    let format = if let Some(id) = explicit {
        id.to_string()
    } else {
        match args.download_type {
            // 合流格式优先：FFmpeg 不在时退回单个同时含音视频的格式，
            // 保证「没配 FFmpeg 也能下载」而不是直接失败。
            DownloadType::VideoWithAudio => {
                if has_ffmpeg {
                    "bv*+ba/b".into()
                } else {
                    "b".into()
                }
            }
            DownloadType::VideoOnly => "bv*/b".into(),
            DownloadType::AudioOnly => "ba/b".into(),
            DownloadType::Cover => unreachable!("上面已拦截"),
        }
    };

    let mut out = vec![
        "--no-playlist".to_string(),
        "--newline".to_string(),
        "-f".to_string(),
        format,
        "-o".to_string(),
        format!(
            "{}/%(title)s.%(ext)s",
            args.output_dir.trim_end_matches(['/', '\\'])
        ),
    ];
    if let Some(ffmpeg) = args.ffmpeg_path.filter(|p| !p.trim().is_empty()) {
        out.push("--ffmpeg-location".to_string());
        out.push(ffmpeg.to_string());
        // 仅在「纯音频 + 用户没自己选格式」时转码；显式格式可能是用户挑好的音频流，
        // 再抽一遍 mp3 会白白重编码。
        if args.download_type == DownloadType::AudioOnly && explicit.is_none() {
            out.push("--extract-audio".to_string());
            out.push("--audio-format".to_string());
            out.push("mp3".to_string());
        }
    }
    out.push(args.url.to_string());
    Ok(out)
}

/// yt-dlp 定位优先级：显式配置 → 随包资源 → PATH。
/// 随包资源开发期在仓库 resources/，发布期在 exe 同级 resources/。
pub fn resolve_ytdlp(configured: &str) -> Result<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Ok(path);
        }
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("配置的 yt-dlp 不存在：{configured}"),
        ));
    }

    let mut candidates = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("resources")
        .join("yt-dlp")];
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        candidates.push(exe_dir.join("resources").join("yt-dlp"));
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }
    if let Some(found) = find_in_path("yt-dlp") {
        return Ok(found);
    }
    Err(AppError::new(
        ErrorKind::Invalid,
        "未找到 yt-dlp：请在设置里指定路径，或把 yt-dlp 放入 PATH",
    ))
}

/// 随包资产是官方通用 zipapp（shebang + PK zip），Windows 不能直接 CreateProcess，
/// 必须交给 Python 解释器执行；原生 .exe 仍直接启动。
fn command_for(exe: &Path) -> Result<(PathBuf, Vec<String>)> {
    if !is_python_zipapp(exe) {
        return Ok(launch_spec(exe, Path::new("")));
    }
    let python = resolve_python()?;
    Ok(launch_spec(exe, &python))
}

/// 纯函数：只决定「用谁启动、前面塞什么参数」，便于不依赖本机 Python 做断言。
pub(crate) fn launch_spec(exe: &Path, python: &Path) -> (PathBuf, Vec<String>) {
    if is_python_zipapp(exe) {
        (python.to_path_buf(), vec![exe.to_string_lossy().into_owned()])
    } else {
        (exe.to_path_buf(), Vec::new())
    }
}

/// 只按 shebang 判断：zipapp 的首行一定是 `#!/usr/bin/env python3`，
/// 原生 PE 的首字节是 MZ，不可能命中。
pub(crate) fn is_python_zipapp(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 256];
    let Ok(n) = file.read(&mut head) else {
        return false;
    };
    let text = String::from_utf8_lossy(&head[..n]);
    text.lines()
        .next()
        .map(|line| line.starts_with("#!") && line.to_ascii_lowercase().contains("python"))
        .unwrap_or(false)
}

fn resolve_python() -> Result<PathBuf> {
    if let Ok(custom) = std::env::var("AIMANAGER_PYTHON") {
        let custom = custom.trim();
        if !custom.is_empty() {
            let path = PathBuf::from(custom);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    for name in ["python", "python3", "py"] {
        if let Some(found) = find_in_path(name) {
            return Ok(found);
        }
    }
    Err(AppError::new(
        ErrorKind::Invalid,
        "随包 yt-dlp 是 Python zipapp，但未找到 Python：请安装 Python 或设置 AIMANAGER_PYTHON",
    ))
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let direct = dir.join(name);
        if direct.is_file() {
            return Some(direct);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_url = false;
    for (i, ch) in text.char_indices() {
        if in_url {
            if ch.is_whitespace() {
                in_url = false;
                out.push(ch);
            }
            continue;
        }
        if text[i..].starts_with("https://") || text[i..].starts_with("http://") {
            out.push_str("[URL已隐藏]");
            in_url = true;
            continue;
        }
        out.push(ch);
    }
    out
}

/// 把 yt-dlp 的 JSON 映射成前端友好的元信息。formats 里的直链一律丢弃，
/// 它常带签名参数，属于凭据，不能随 IPC 进入界面。
pub fn parse_metadata(value: &Value) -> Result<DownloaderMedia> {
    let title = str_field(value, "title");
    if title.is_empty() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "解析结果缺少标题，链接可能已失效或需要登录",
        ));
    }
    let formats = value
        .get("formats")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(parse_format).collect())
        .unwrap_or_default();
    Ok(DownloaderMedia {
        url: str_field(value, "webpage_url"),
        title,
        author: first_nonempty(value, &["uploader", "channel", "creator"]),
        duration: value
            .get("duration")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        thumbnail: str_field(value, "thumbnail"),
        site: first_nonempty(value, &["extractor_key", "site_name", "webpage_url_domain"]),
        formats,
    })
}

fn parse_format(value: &Value) -> Option<DownloaderFormat> {
    let format_id = str_field(value, "format_id");
    if format_id.is_empty() {
        return None;
    }
    let height = int_field(value, "height");
    let width = int_field(value, "width");
    let vcodec = str_field(value, "vcodec");
    let acodec = str_field(value, "acodec");
    let note = str_field(value, "format_note");
    let resolution_label = if height > 0 {
        format!("{height}p")
    } else if !note.is_empty() {
        note.clone()
    } else {
        str_field(value, "format")
    };
    Some(DownloaderFormat {
        format_id,
        resolution_label,
        width,
        height,
        fps: int_field(value, "fps"),
        ext: str_field(value, "ext"),
        note,
        is_video_only: vcodec != "none" && acodec == "none" && !vcodec.is_empty(),
        is_audio_only: vcodec == "none" && acodec != "none" && !acodec.is_empty(),
    })
}

fn str_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn int_field(value: &Value, key: &str) -> i64 {
    value
        .get(key)
        .and_then(Value::as_i64)
        .or_else(|| {
            value
                .get(key)
                .and_then(Value::as_f64)
                .map(|f| f.round() as i64)
        })
        .unwrap_or(0)
}

fn first_nonempty(value: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|key| str_field(value, key))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProgressSample {
    pub percent: f64,
    pub speed: String,
    pub eta: String,
}

/// 只认 yt-dlp 的 `[download] 12.3% of … at … ETA …` 行；
/// 其他行（ERROR、后处理提示）交给退出码判定，不在这里猜。
pub fn parse_progress_line(line: &str) -> Option<ProgressSample> {
    let marker = "[download]";
    let start = line.find(marker)?;
    let rest = &line[start + marker.len()..];
    let pct_at = rest.find('%')?;
    let before = rest[..pct_at].trim();
    let percent = before.split_whitespace().last()?.parse::<f64>().ok()?;
    let after = &rest[pct_at + 1..];
    let (mut speed, mut eta) = (String::new(), String::new());
    if let Some(at) = after.find(" at ") {
        let tail = &after[at + 4..];
        if let Some(e) = tail.find(" ETA ") {
            speed = tail[..e].trim().to_string();
            eta = tail[e + 5..].trim().to_string();
        } else {
            speed = tail.trim().to_string();
        }
    }
    Some(ProgressSample {
        percent,
        speed,
        eta,
    })
}

/// 同步跑完整条下载。stdout 逐行给进度；stderr 用独立线程收走，
/// 避免管道写满后子进程卡死。on_pid 把 pid 交回 Service 供取消使用。
pub fn run_ytdlp(
    exe: &Path,
    args: &[String],
    on_pid: impl FnOnce(u32),
    mut on_progress: impl FnMut(ProgressSample),
) -> Result<()> {
    let (program, prefix) = command_for(exe)?;
    let mut cmd = Command::new(program);
    cmd.args(&prefix)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // 外部命令不得弹控制台：与 app::process 的静默启动同一口径。
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| AppError::new(ErrorKind::Io, format!("启动下载失败：{e}")))?;
    on_pid(child.id());

    let stderr_reader = child.stderr.take();
    let stderr_thread = stderr_reader.map(|reader| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let _ = BufReader::new(reader).read_to_string(&mut buf);
            buf
        })
    });
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().flatten() {
            if let Some(sample) = parse_progress_line(&line) {
                on_progress(sample);
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| AppError::new(ErrorKind::Io, format!("等待下载进程失败：{e}")))?;
    let stderr = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(AppError::new(
            ErrorKind::Provider,
            format!("下载失败：{}", sanitize_error(&stderr)),
        ))
    }
}

/// 错误信息先抹掉 URL 再取末行、截断：yt-dlp 常把带签名的直链写进 stderr，
/// 原文既不进日志也不进界面。
pub(crate) fn sanitize_error(raw: &str) -> String {
    let redacted = redact_urls(raw);
    let last = redacted
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .last()
        .unwrap_or("yt-dlp 未给出原因");
    let truncated: String = last.chars().take(300).collect();
    if truncated.chars().count() < last.chars().count() {
        format!("{truncated}…")
    } else {
        truncated
    }
}
