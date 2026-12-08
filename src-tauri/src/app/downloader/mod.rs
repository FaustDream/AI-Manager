//! 媒体下载域：链接解析 + 下载队列编排。
//!
//! HTTP 壳的 AppState 不持有本域状态：下载器是一套自带库、自带运行任务的
//! 独立能力，按 `app::events` 与 `app::paths` 的既有约定接入，不扩壳层状态。

pub mod engine;
pub mod store;
pub mod types;

#[cfg(test)]
mod tests;

pub use types::{
    DownloadType, DownloaderFormat, DownloaderMedia, DownloaderProgress, DownloaderSettings,
    DownloaderTask, TaskStatus,
};

use crate::app::clock::{Clock, SystemClock};
use crate::app::downloader::engine::Analyzer;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::events;
use crate::app::log::{self, Level};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

static SERVICE: OnceLock<std::result::Result<Arc<Service>, AppError>> = OnceLock::new();

/// 命令层唯一入口。初始化失败不 panic：前端拿到结构化错误，能提示去设置里改路径。
pub fn service() -> std::result::Result<&'static Arc<Service>, AppError> {
    match SERVICE.get_or_init(|| Service::open().map(Arc::new)) {
        Ok(service) => Ok(service),
        Err(e) => Err(AppError::new(e.kind, e.message.clone())
            .with_detail(e.detail.clone().unwrap_or_default())),
    }
}

/// settings_set 的补丁：只覆盖前端实际传上来的字段。
#[derive(Debug, Default)]
pub struct SettingsPatch {
    pub output_dir: Option<String>,
    pub yt_dlp_path: Option<String>,
    pub ffmpeg_path: Option<String>,
}

pub struct Service {
    store: Arc<store::Store>,
    /// 运行中的 yt-dlp pid，取消时按 pid 精确杀，不按进程名扫
    running: Mutex<HashMap<String, u32>>,
    /// 已请求取消的任务：子进程被杀会走非正常退出码，这里用来区分「取消」与「失败」
    canceled: Mutex<HashSet<String>>,
    id_seq: AtomicU64,
}

impl Service {
    pub fn open() -> Result<Self> {
        Self::open_at(&store::db_path())
    }

    pub fn open_at(path: &Path) -> Result<Self> {
        Ok(Self::new(store::Store::open_at(path)?))
    }

    fn new(store: store::Store) -> Self {
        Self {
            store: Arc::new(store),
            running: Mutex::new(HashMap::new()),
            canceled: Mutex::new(HashSet::new()),
            id_seq: AtomicU64::new(0),
        }
    }

    pub fn store(&self) -> &store::Store {
        &self.store
    }

    fn new_id(&self) -> String {
        let millis = SystemClock.now().timestamp_millis();
        let seq = self.id_seq.fetch_add(1, Ordering::Relaxed);
        format!("dl-{millis}-{seq:04x}")
    }

    /// 解析链接。只给 http/https：yt-dlp 还支持搜索词等语法，
    /// 但那会让「链接解析」变成隐式搜索，界面无从展示解析结果。
    pub async fn analyze(&self, url: String) -> Result<DownloaderMedia> {
        let url = validate_url(&url)?;
        let settings = self.store.settings_get()?;
        let exe = engine::resolve_ytdlp(&settings.yt_dlp_path)?;
        let json = crate::app::runtime::blocking(move || {
            engine::YtDlpAnalyzer { exe }.analyze(&url)
        })
        .await??;
        engine::parse_metadata(&json)
    }

    pub async fn start(
        self: &Arc<Self>,
        url: String,
        format_id: Option<String>,
        download_type: DownloadType,
    ) -> Result<String> {
        let url = validate_url(&url)?;
        if !download_type.is_supported() {
            return Err(AppError::new(
                ErrorKind::Invalid,
                format!("暂不支持的下载类型：{}", download_type.as_str()),
            ));
        }
        let settings = self.store.settings_get()?;
        // 提前确认 yt-dlp 可用：缺工具时当场报错，不要留一条永远 pending 的任务。
        let _ = engine::resolve_ytdlp(&settings.yt_dlp_path)?;
        let created_at = SystemClock.now().to_rfc3339();
        let task = DownloaderTask::new(
            self.new_id(),
            url,
            download_type,
            format_id.unwrap_or_default(),
            created_at,
        );
        let id = task.id.clone();
        self.store.insert(&task)?;
        self.emit_updated();
        self.spawn_run(task)?;
        Ok(id)
    }

    /// 建任务与重试共用同一条后台执行路径，避免两处状态推进口径不一致。
    fn spawn_run(self: &Arc<Self>, task: DownloaderTask) -> Result<()> {
        let settings = self.store.settings_get()?;
        let exe = engine::resolve_ytdlp(&settings.yt_dlp_path)?;
        let service = self.clone();
        crate::app::runtime::runtime().spawn(async move {
            service.run_task(task, exe, settings).await;
        });
        Ok(())
    }

    async fn run_task(self: Arc<Self>, task: DownloaderTask, exe: PathBuf, settings: DownloaderSettings) {
        let task = Arc::new(Mutex::new(task));
        {
            let mut guard = lock(&task);
            guard.status = TaskStatus::Downloading;
            if let Err(e) = self.store.save(&guard) {
                log::log(Level::Warn, "downloader", format!("任务状态写库失败：{}", e.message));
            }
        }
        self.emit_updated();

        let task_id = lock(&task).id.clone();
        let (url, format_id, download_type) = {
            let guard = lock(&task);
            (guard.url.clone(), guard.format_id.clone(), guard.download_type)
        };
        let output_dir = if settings.output_dir.trim().is_empty() {
            store::default_output_dir().to_string_lossy().into_owned()
        } else {
            settings.output_dir.clone()
        };
        let ffmpeg = if settings.ffmpeg_path.trim().is_empty() {
            None
        } else {
            Some(settings.ffmpeg_path.as_str())
        };
        let explicit = if format_id.is_empty() {
            None
        } else {
            Some(format_id.as_str())
        };
        let args = match engine::build_download_args(&engine::DownloadArgs {
            url: &url,
            format_id: explicit,
            download_type,
            output_dir: &output_dir,
            ffmpeg_path: ffmpeg,
        }) {
            Ok(args) => args,
            Err(e) => {
                self.finish_task(&task, Err(e), false);
                return;
            }
        };

        let pid_service = self.clone();
        let pid_task_id = task_id.clone();
        let progress_task = task.clone();
        let progress_store = self.store.clone();
        let progress_task_id = task_id.clone();
        let result = crate::app::runtime::blocking(move || {
            if let Err(e) = std::fs::create_dir_all(&output_dir) {
                return Err(AppError::new(ErrorKind::Io, e.to_string()));
            }
            engine::run_ytdlp(
                &exe,
                &args,
                |pid| pid_service.track_pid(&pid_task_id, pid),
                |sample| {
                    {
                        let mut guard = lock(&progress_task);
                        guard.progress = sample.percent;
                        if !sample.speed.is_empty() {
                            guard.speed_text = sample.speed.clone();
                        }
                        if !sample.eta.is_empty() {
                            guard.eta_text = sample.eta.clone();
                        }
                        if let Err(e) = progress_store.save(&guard) {
                            log::log(
                                Level::Warn,
                                "downloader",
                                format!("下载进度写库失败：{}", e.message),
                            );
                        }
                    }
                    events::emit(
                        "downloader:progress",
                        DownloaderProgress {
                            id: progress_task_id.clone(),
                            progress: sample.percent,
                            status: TaskStatus::Downloading.as_str().to_string(),
                        },
                    );
                },
            )
        })
        .await;

        self.untrack_pid(&task_id);
        let canceled = lock(&self.canceled).remove(&task_id);
        match result {
            Ok(Ok(())) => self.finish_task(&task, Ok(()), canceled),
            Ok(Err(e)) | Err(e) => self.finish_task(&task, Err(e), canceled),
        }
    }

    fn finish_task(&self, task: &Arc<Mutex<DownloaderTask>>, result: Result<()>, canceled: bool) {
        {
            let mut guard = lock(task);
            if canceled {
                guard.status = TaskStatus::Canceled;
                guard.error = None;
            } else {
                match result {
                    Ok(()) => {
                        guard.status = TaskStatus::Done;
                        guard.progress = 100.0;
                        guard.error = None;
                    }
                    Err(e) => {
                        guard.status = TaskStatus::Error;
                        guard.error = Some(e.message);
                    }
                }
            }
            if let Err(e) = self.store.save(&guard) {
                log::log(Level::Warn, "downloader", format!("任务结果写库失败：{}", e.message));
            }
        }
        self.emit_updated();
    }

    fn track_pid(&self, id: &str, pid: u32) {
        lock(&self.running).insert(id.to_string(), pid);
    }

    fn untrack_pid(&self, id: &str) {
        lock(&self.running).remove(id);
    }

    fn emit_updated(&self) {
        events::emit("downloader:updated", serde_json::json!({}));
    }

    pub async fn cancel(self: &Arc<Self>, id: &str) -> Result<()> {
        let mut task = self.find(id)?;
        if task.status.is_terminal() {
            return Ok(());
        }
        let pid = lock(&self.running).remove(id);
        if let Some(pid) = pid {
            let _ = crate::app::process::kill_pid(pid);
        }
        lock(&self.canceled).insert(id.to_string());
        task.status = TaskStatus::Canceled;
        task.error = None;
        self.store.save(&task)?;
        self.emit_updated();
        Ok(())
    }

    pub async fn retry(self: &Arc<Self>, id: &str) -> Result<()> {
        let mut task = self.find(id)?;
        if !task.status.is_terminal() {
            return Err(AppError::new(
                ErrorKind::Invalid,
                "任务仍在进行中，不能重试",
            ));
        }
        lock(&self.canceled).remove(id);
        task.status = TaskStatus::Pending;
        task.progress = 0.0;
        task.error = None;
        task.speed_text.clear();
        task.eta_text.clear();
        self.store.save(&task)?;
        self.emit_updated();
        self.spawn_run(task)
    }

    pub async fn remove(self: &Arc<Self>, id: &str) -> Result<()> {
        let task = self.find(id)?;
        if !task.status.is_terminal() {
            let pid = lock(&self.running).remove(id);
            if let Some(pid) = pid {
                let _ = crate::app::process::kill_pid(pid);
            }
            lock(&self.canceled).insert(id.to_string());
        }
        lock(&self.canceled).remove(id);
        self.store.delete(id)?;
        self.emit_updated();
        Ok(())
    }

    pub async fn clear(self: &Arc<Self>) -> Result<()> {
        let running: Vec<String> = lock(&self.running).keys().cloned().collect();
        for id in running {
            let pid = lock(&self.running).remove(&id);
            if let Some(pid) = pid {
                let _ = crate::app::process::kill_pid(pid);
            }
            lock(&self.canceled).insert(id);
        }
        self.store.clear()?;
        // 任务行已删除，后台协程不会再回来问「是不是取消的」，标记可以一并回收。
        lock(&self.running).clear();
        lock(&self.canceled).clear();
        self.emit_updated();
        Ok(())
    }

    pub fn tasks(&self) -> Result<Vec<DownloaderTask>> {
        self.store.list()
    }

    pub fn settings_get(&self) -> Result<DownloaderSettings> {
        let mut settings = self.store.settings_get()?;
        if settings.output_dir.trim().is_empty() {
            settings.output_dir = store::default_output_dir().to_string_lossy().into_owned();
        }
        Ok(settings)
    }

    pub fn settings_update(&self, patch: SettingsPatch) -> Result<()> {
        let mut settings = self.store.settings_get()?;
        if let Some(output_dir) = patch.output_dir {
            settings.output_dir = output_dir;
        }
        if let Some(yt_dlp_path) = patch.yt_dlp_path {
            settings.yt_dlp_path = yt_dlp_path;
        }
        if let Some(ffmpeg_path) = patch.ffmpeg_path {
            settings.ffmpeg_path = ffmpeg_path;
        }
        self.store.settings_set(&settings)
    }

    fn find(&self, id: &str) -> Result<DownloaderTask> {
        self.store.get(id)?.ok_or_else(|| {
            AppError::new(ErrorKind::Invalid, format!("任务不存在：{id}"))
        })
    }
}

fn validate_url(url: &str) -> Result<String> {
    let url = url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "请输入以 http:// 或 https:// 开头的链接",
        ));
    }
    Ok(url)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
