//! 启动器配置：目前只有监听端口，落在后端数据目录的 `launcher.json`。
//!
//! 与后端共用一份 `data/`（打包目录整个拷走即可），读坏值一律回落默认端口：
//! 配置写坏了不该把服务拦在门外。

use std::path::{Path, PathBuf};

/// 与 `src-tauri/src/desktop/web.rs` 的 `DEFAULT_WEB_PORT` 对齐。
pub const DEFAULT_PORT: u16 = 5274;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self { port: DEFAULT_PORT }
    }
}

impl Config {
    pub fn load() -> Config {
        Self::load_from(&path())
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&path())
    }

    /// 文件缺失、JSON 损坏、端口越界都回落默认值。
    pub fn load_from(path: &Path) -> Config {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Config::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return Config::default();
        };
        let port = value
            .get("port")
            .and_then(|v| v.as_u64())
            .filter(|p| (1..=u16::MAX as u64).contains(p))
            .map(|p| p as u16)
            .unwrap_or(DEFAULT_PORT);
        Config { port }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("创建配置目录失败（{}）：{e}", dir.display()))?;
        }
        let text = format!("{{\n  \"port\": {}\n}}\n", self.port);
        std::fs::write(path, text).map_err(|e| format!("写入配置失败（{}）：{e}", path.display()))
    }
}

fn path() -> PathBuf {
    crate::backend::data_dir().join("launcher.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher.json");
        Config { port: 6001 }.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path).port, 6001);
    }

    #[test]
    fn missing_file_falls_back_to_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Config::load_from(&dir.path().join("无.json")).port, DEFAULT_PORT);
    }

    #[test]
    fn corrupt_or_out_of_range_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher.json");

        std::fs::write(&path, "不是 JSON").unwrap();
        assert_eq!(Config::load_from(&path).port, DEFAULT_PORT);

        std::fs::write(&path, r#"{"port": 0}"#).unwrap();
        assert_eq!(Config::load_from(&path).port, DEFAULT_PORT);

        std::fs::write(&path, r#"{"port": 70000}"#).unwrap();
        assert_eq!(Config::load_from(&path).port, DEFAULT_PORT);
    }

    #[test]
    fn nested_dir_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("launcher.json");
        Config { port: 5300 }.save_to(&path).unwrap();
        assert!(path.is_file());
    }
}
