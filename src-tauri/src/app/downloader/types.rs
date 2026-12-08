//! 媒体下载域的数据模型。字段口径对齐 OmniDownloader 的 windows/core/models.py，
//! 只保留「解析 + 下载队列」用得到的部分；formats 刻意不带 yt-dlp 的 url，
//! 避免带签名的直链随 IPC 落到界面。

use crate::app::error::{AppError, ErrorKind, Result};
use serde::{Deserialize, Serialize};

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DownloadType {
    /// 音画合流：yt-dlp 直接给合并格式，无需 FFmpeg 后处理
    VideoWithAudio,
    /// 仅画面
    VideoOnly,
    /// 仅声音
    AudioOnly,
    /// 封面：保留类型以对齐上游模型，当前不做实现
    Cover,
}

impl DownloadType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VideoWithAudio => "VIDEO_WITH_AUDIO",
            Self::VideoOnly => "VIDEO_ONLY",
            Self::AudioOnly => "AUDIO_ONLY",
            Self::Cover => "COVER",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim() {
            "VIDEO_WITH_AUDIO" => Ok(Self::VideoWithAudio),
            "VIDEO_ONLY" => Ok(Self::VideoOnly),
            "AUDIO_ONLY" => Ok(Self::AudioOnly),
            "COVER" => Ok(Self::Cover),
            other => Err(AppError::new(
                ErrorKind::Invalid,
                format!("不支持的下载类型：{other}"),
            )),
        }
    }

    pub fn is_supported(self) -> bool {
        !matches!(self, Self::Cover)
    }
}

/// 序列化名即前端文案键：Downloading 对应运行态（等价于上游 DOWNLOADING），
/// Error 对应失败态（等价于上游 FAILED）；Paused 是本地队列的暂停位。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    Downloading,
    Paused,
    Done,
    Error,
    Canceled,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Done => "done",
            Self::Error => "error",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim() {
            "pending" => Ok(Self::Pending),
            "downloading" | "running" => Ok(Self::Downloading),
            "paused" => Ok(Self::Paused),
            "done" => Ok(Self::Done),
            "error" | "failed" => Ok(Self::Error),
            "canceled" | "cancelled" => Ok(Self::Canceled),
            other => Err(AppError::new(
                ErrorKind::Invalid,
                format!("未知任务状态：{other}"),
            )),
        }
    }

    /// 终态不再参与队列调度，也不允许 retry 之外的状态翻转。
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Error | Self::Canceled)
    }
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloaderFormat {
    pub format_id: String,
    #[serde(default)]
    pub resolution_label: String,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub fps: i64,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub is_video_only: bool,
    #[serde(default)]
    pub is_audio_only: bool,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloaderMedia {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    /// 秒。yt-dlp 的 duration 本身就是秒，不再换算成毫秒。
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub thumbnail: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub formats: Vec<DownloaderFormat>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderTask {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub thumbnail: String,
    pub download_type: DownloadType,
    pub status: TaskStatus,
    /// 0.0 ~ 100.0
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub format_id: String,
    #[serde(default)]
    pub speed_text: String,
    #[serde(default)]
    pub eta_text: String,
    #[serde(default)]
    pub local_file_path: String,
    /// None 表示没有错误；Some 是给界面的一句话原因。
    /// 无错误时不下发该字段，与前端的可选字段镜像一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub error: Option<String>,
    /// RFC3339 字符串，与前端 DownloaderTask 契约一致
    pub created_at: String,
}

impl DownloaderTask {
    pub fn new(
        id: String,
        url: String,
        download_type: DownloadType,
        format_id: String,
        created_at: String,
    ) -> Self {
        Self {
            id,
            url,
            title: String::new(),
            author: String::new(),
            thumbnail: String::new(),
            download_type,
            status: TaskStatus::Pending,
            progress: 0.0,
            format_id,
            speed_text: String::new(),
            eta_text: String::new(),
            local_file_path: String::new(),
            error: None,
            created_at,
        }
    }
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloaderSettings {
    #[serde(default)]
    pub output_dir: String,
    #[serde(default)]
    pub yt_dlp_path: String,
    #[serde(default)]
    pub ffmpeg_path: String,
}

/// SSE `downloader:progress` 的载荷，与前端 DownloaderProgress 对齐。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderProgress {
    pub id: String,
    pub progress: f64,
    pub status: String,
}
