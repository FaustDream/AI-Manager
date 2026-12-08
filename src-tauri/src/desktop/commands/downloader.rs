// 媒体下载的 IPC 命令：只做转接，编排与持久化都在 app/downloader。

use super::*;
use crate::app::downloader::{self, DownloadType, SettingsPatch};

pub async fn downloader_analyze(
    _state: &AppState,
    url: String,
) -> std::result::Result<downloader::DownloaderMedia, String> {
    downloader::service().map_err(err_text)?.analyze(url).await.map_err(err_text)
}

pub async fn downloader_start(
    _state: &AppState,
    url: String,
    format_id: Option<String>,
    download_type: DownloadType,
) -> std::result::Result<String, String> {
    let service = downloader::service().map_err(err_text)?;
    service.start(url, format_id, download_type).await.map_err(err_text)
}

pub async fn downloader_cancel(
    _state: &AppState,
    id: String,
) -> std::result::Result<(), String> {
    downloader::service().map_err(err_text)?.cancel(&id).await.map_err(err_text)
}

pub async fn downloader_retry(
    _state: &AppState,
    id: String,
) -> std::result::Result<(), String> {
    downloader::service().map_err(err_text)?.retry(&id).await.map_err(err_text)
}

pub async fn downloader_remove(
    _state: &AppState,
    id: String,
) -> std::result::Result<(), String> {
    downloader::service().map_err(err_text)?.remove(&id).await.map_err(err_text)
}

pub async fn downloader_clear(_state: &AppState) -> std::result::Result<(), String> {
    downloader::service().map_err(err_text)?.clear().await.map_err(err_text)
}

pub async fn downloader_tasks(
    _state: &AppState,
) -> std::result::Result<Vec<downloader::DownloaderTask>, String> {
    downloader::service()
        .map_err(err_text)?
        .tasks()
        .map_err(err_text)
}

pub async fn downloader_settings_get(
    _state: &AppState,
) -> std::result::Result<downloader::DownloaderSettings, String> {
    downloader::service()
        .map_err(err_text)?
        .settings_get()
        .map_err(err_text)
}

pub async fn downloader_settings_set(
    _state: &AppState,
    output_dir: Option<String>,
    yt_dlp_path: Option<String>,
    ffmpeg_path: Option<String>,
) -> std::result::Result<(), String> {
    let patch = SettingsPatch {
        output_dir,
        yt_dlp_path,
        ffmpeg_path,
    };
    downloader::service()
        .map_err(err_text)?
        .settings_update(patch)
        .map_err(err_text)
}
