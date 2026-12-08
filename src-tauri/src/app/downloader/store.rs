//! 媒体下载域的独立 SQLite 库：download_tasks + downloader_settings。
//! 单独成库而不是往 app.db 加表——下载任务是可清空的产物队列，
//! 与账号/会话这类回退依据混在一个库里会让备份与清理口径纠缠。

use super::types::{DownloadType, DownloaderSettings, DownloaderTask, TaskStatus};
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::paths;
use rusqlite::types::Type;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub struct Store {
    conn: Mutex<Connection>,
}

pub fn db_path() -> PathBuf {
    paths::data_dir().join("downloader.db")
}

/// 默认输出目录落在约定数据目录下，不碰用户真实的「下载」目录；
/// 测试里 paths::data_dir() 被指向 tempfile，自然也不会写真实 data/。
pub fn default_output_dir() -> PathBuf {
    paths::data_dir().join("downloads")
}

impl Store {
    pub fn open() -> Result<Self> {
        Self::open_at(&db_path())
    }

    pub fn open_at(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.bootstrap()?;
        Ok(store)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn bootstrap(&self) -> Result<()> {
        self.lock().execute_batch(
            "CREATE TABLE IF NOT EXISTS download_tasks (
                 id              TEXT PRIMARY KEY,
                 url             TEXT NOT NULL,
                 title           TEXT NOT NULL DEFAULT '',
                 author          TEXT NOT NULL DEFAULT '',
                 thumbnail       TEXT NOT NULL DEFAULT '',
                 download_type   TEXT NOT NULL,
                 status          TEXT NOT NULL,
                 progress        REAL NOT NULL DEFAULT 0,
                 format_id       TEXT NOT NULL DEFAULT '',
                 speed_text      TEXT NOT NULL DEFAULT '',
                 eta_text        TEXT NOT NULL DEFAULT '',
                 local_file_path TEXT NOT NULL DEFAULT '',
                 error           TEXT,
                 created_at      TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_download_tasks_created
                 ON download_tasks(created_at DESC);
             CREATE TABLE IF NOT EXISTS downloader_settings (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )?;
        Ok(())
    }

    pub fn insert(&self, task: &DownloaderTask) -> Result<()> {
        self.lock().execute(
            "INSERT INTO download_tasks(
                 id, url, title, author, thumbnail, download_type, status, progress,
                 format_id, speed_text, eta_text, local_file_path, error, created_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                task.id,
                task.url,
                task.title,
                task.author,
                task.thumbnail,
                task.download_type.as_str(),
                task.status.as_str(),
                task.progress,
                task.format_id,
                task.speed_text,
                task.eta_text,
                task.local_file_path,
                task.error,
                task.created_at,
            ],
        )?;
        Ok(())
    }

    /// 整行覆盖：任务状态字段很多，逐字段 UPDATE 容易漏，统一按实体写回。
    pub fn save(&self, task: &DownloaderTask) -> Result<()> {
        let changed = self.lock().execute(
            "UPDATE download_tasks SET
                 url=?2, title=?3, author=?4, thumbnail=?5, download_type=?6, status=?7,
                 progress=?8, format_id=?9, speed_text=?10, eta_text=?11,
                 local_file_path=?12, error=?13, created_at=?14
             WHERE id=?1",
            params![
                task.id,
                task.url,
                task.title,
                task.author,
                task.thumbnail,
                task.download_type.as_str(),
                task.status.as_str(),
                task.progress,
                task.format_id,
                task.speed_text,
                task.eta_text,
                task.local_file_path,
                task.error,
                task.created_at,
            ],
        )?;
        if changed == 0 {
            return Err(AppError::new(
                ErrorKind::Sqlite,
                format!("任务不存在，无法更新：{}", task.id),
            ));
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Option<DownloaderTask>> {
        self.lock()
            .query_row(
                "SELECT id, url, title, author, thumbnail, download_type, status, progress,
                        format_id, speed_text, eta_text, local_file_path, error, created_at
                 FROM download_tasks WHERE id=?1",
                params![id],
                row_to_task,
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list(&self) -> Result<Vec<DownloaderTask>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, url, title, author, thumbnail, download_type, status, progress,
                    format_id, speed_text, eta_text, local_file_path, error, created_at
             FROM download_tasks ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], row_to_task)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete(&self, id: &str) -> Result<bool> {
        Ok(self
            .lock()
            .execute("DELETE FROM download_tasks WHERE id=?1", params![id])?
            > 0)
    }

    pub fn clear(&self) -> Result<usize> {
        Ok(self
            .lock()
            .execute("DELETE FROM download_tasks", [])?)
    }

    pub fn settings_get(&self) -> Result<DownloaderSettings> {
        let raw: Option<String> = self
            .lock()
            .query_row(
                "SELECT value FROM downloader_settings WHERE key='settings'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(text) => serde_json::from_str(&text).map_err(Into::into),
            None => Ok(DownloaderSettings::default()),
        }
    }

    pub fn settings_set(&self, settings: &DownloaderSettings) -> Result<()> {
        let text = serde_json::to_string(settings)?;
        self.lock().execute(
            "INSERT INTO downloader_settings(key, value) VALUES ('settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![text],
        )?;
        Ok(())
    }
}

fn row_to_task(row: &Row<'_>) -> rusqlite::Result<DownloaderTask> {
    Ok(DownloaderTask {
        id: row.get(0)?,
        url: row.get(1)?,
        title: row.get(2)?,
        author: row.get(3)?,
        thumbnail: row.get(4)?,
        download_type: parse_enum(5, row.get(5)?, DownloadType::parse)?,
        status: parse_enum(6, row.get(6)?, TaskStatus::parse)?,
        progress: row.get(7)?,
        format_id: row.get(8)?,
        speed_text: row.get(9)?,
        eta_text: row.get(10)?,
        local_file_path: row.get(11)?,
        error: row.get(12)?,
        created_at: row.get(13)?,
    })
}

fn parse_enum<T>(idx: usize, raw: String, parse: fn(&str) -> Result<T>) -> rusqlite::Result<T> {
    parse(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, Box::new(e))
    })
}
