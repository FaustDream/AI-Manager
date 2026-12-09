//! 各客户端会话来源的定位与扫描。
//!
//! **指纹便宜、扫描贵**：`sources()` 只 stat 元数据给出每个来源的指纹，
//! 上层比对指纹决定要不要真去读内容（`scan_one`）。换号会改变归属判定，
//! 所以 WorkBuddy 的指纹里带上当前 uid。

pub mod codebuddy;
pub mod others;
pub mod qoder_plugin;
pub mod trae;
pub mod trae_plugin;
pub mod wb;

use crate::app::clients::Roots;
use crate::app::error::Result;
use crate::app::sessions::store::RawRow;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// wb.rs 写入的缓存键统一是 `wb:<source_key>:<session_id>`；回收只动这个前缀。
const WB_CACHE_PREFIX: &str = "wb:";

/// 消息条数与体积的缓存：**按会话**而不是按来源。
///
/// 客户端一直在写自己的库，来源级指纹几乎每次都会变；但绝大多数会话的正文文件
/// 没动过。按「文件元数据」缓存计数，重扫一个来源就从「读几十 MB 正文」变成
/// 「几十次 stat」，不能省。
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct MsgCache {
    #[serde(default)]
    pub entries: HashMap<String, Cached>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cached {
    pub fp: String,
    pub msgs: i64,
    pub size: i64,
}

impl MsgCache {
    pub fn hit(&self, key: &str, fp: &str) -> Option<&Cached> {
        self.entries.get(key).filter(|item| item.fp == fp)
    }

    pub fn put(&mut self, key: &str, fp: &str, msgs: i64, size: i64) {
        self.entries.insert(
            key.to_string(),
            Cached {
                fp: fp.to_string(),
                msgs,
                size,
            },
        );
    }

    /// 轮末整集回收：`live` 只放本轮真正见到的缓存键，其余丢弃。
    /// 调用方必须保证 `live` 覆盖本轮参与扫描的来源；没参与扫描的来源不该走这条路。
    pub fn retain_live(&mut self, live: &HashSet<String>) {
        self.entries.retain(|key, _| live.contains(key));
    }

    /// 单来源回收：只动 `wb:<source_key>:` 前缀，其他来源的键一个不碰。
    pub fn retain_source(&mut self, source_key: &str, live: &HashSet<String>) {
        let prefix = wb_prefix(source_key);
        self.entries
            .retain(|key, _| !key.starts_with(&prefix) || live.contains(key));
    }

    /// 来源被整体移除时清掉该来源的全部缓存键，同样不碰其他来源。
    pub fn drop_source(&mut self, source_key: &str) {
        let prefix = wb_prefix(source_key);
        self.entries.retain(|key, _| !key.starts_with(&prefix));
    }
}

fn wb_prefix(source_key: &str) -> String {
    format!("{WB_CACHE_PREFIX}{source_key}:")
}

/// 一个来源的身份与指纹。`present=false` 表示这个客户端没装/没登录过。
#[derive(Debug, Clone)]
pub struct SourceInfo {
    pub key: String,
    pub label: String,
    pub fp: String,
    pub present: bool,
}

/// 便宜的来源清单：只碰元数据，不读正文。
pub fn sources(roots: &Roots) -> Vec<SourceInfo> {
    let mut out = Vec::new();
    for ep in wb::editions(roots) {
        let fp = wb::fingerprint(&ep);
        out.push(SourceInfo {
            key: ep.key.to_string(),
            label: ep.label.to_string(),
            fp,
            present: true,
        });
    }
    for src in codebuddy::roots(roots) {
        out.push(SourceInfo {
            key: src.platform.to_string(),
            label: src.label.to_string(),
            fp: src.fp.clone(),
            present: src.dirs.iter().any(|(_, dir)| dir.is_dir()),
        });
    }
    for info in others::sources(roots) {
        out.push(info);
    }
    for info in trae::sources(roots) {
        out.push(info);
    }
    for info in qoder_plugin::sources(roots) {
        out.push(info);
    }
    for info in trae_plugin::sources(roots) {
        out.push(info);
    }
    out
}

/// 真去扫一个来源。`key` 必须来自 `sources()`。
pub fn scan_one(
    roots: &Roots,
    key: &str,
    cache: &mut MsgCache,
    errors: &mut Vec<String>,
) -> Result<Vec<RawRow>> {
    let errors_before = errors.len();
    let editions = wb::editions(roots);
    let is_wb = editions.iter().any(|ep| ep.key == key);
    let rows = if let Some(ep) = editions.iter().find(|ep| ep.key == key) {
        wb::scan(ep, cache, errors)
    } else if let Some(src) = codebuddy::roots(roots)
        .into_iter()
        .find(|s| s.platform == key)
    {
        // CodeBuddy 两端不再回写错误：目录在但会话为零只算「空来源」，不是读取失败
        // （见 codebuddy::scan 末尾），所以这条路径不需要 errors。
        codebuddy::scan(&src)
    } else if key == "Trae CN" || key == "Trae" {
        let label = trae::EDITIONS
            .iter()
            .find(|(edition, _, _)| *edition == key)
            .map(|(_, label, _)| *label)
            .unwrap_or(key);
        trae::scan(roots, key, label, errors)
    } else if key == "qoder_plugin_cn" || key == "qoder_plugin_intl" {
        let label = qoder_plugin::EDITIONS
            .iter()
            .find(|(edition, _, _)| *edition == key)
            .map(|(_, label, _)| *label)
            .unwrap_or(key);
        qoder_plugin::scan(roots, key, label, errors)
    } else if key == "trae_plugin_cn" {
        trae_plugin::scan(roots, key, "Trae CN 插件", errors)
    } else {
        others::scan_one(roots, key, errors)
    };

    // 只回收「本轮真正扫成功的 WB 来源」：缓存键只有 WB 系在写，其他来源没有条目；
    // 指纹没变被跳过的来源根本不会走到这里，它的键原样保留，不会误删。
    // 读取失败的来源也不回收，否则下一轮全部 cache miss，和「读失败保留上次索引」相悖。
    if is_wb && errors.len() == errors_before {
        let live: HashSet<String> = rows
            .iter()
            .filter(|row| row.source_key == key)
            .map(|row| format!("{WB_CACHE_PREFIX}{key}:{}", row.session_id))
            .collect();
        cache.retain_source(key, &live);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> MsgCache {
        let mut cache = MsgCache::default();
        cache.put("wb:wb-desktop:s1", "fp", 1, 10);
        cache.put("wb:wb-desktop:s2", "fp", 1, 10);
        cache.put("wb:wb-ide:s3", "fp", 1, 10);
        cache
    }

    #[test]
    fn retain_source_only_touches_that_source() {
        let mut cache = seeded();
        let live: HashSet<String> = ["wb:wb-desktop:s1".to_string()].into_iter().collect();
        cache.retain_source("wb-desktop", &live);
        assert!(cache.entries.contains_key("wb:wb-desktop:s1"));
        assert!(!cache.entries.contains_key("wb:wb-desktop:s2"));
        assert!(
            cache.entries.contains_key("wb:wb-ide:s3"),
            "本轮没参与扫描的来源不能误删"
        );
    }

    #[test]
    fn drop_source_clears_prefix_only() {
        let mut cache = seeded();
        cache.drop_source("wb-desktop");
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.entries.contains_key("wb:wb-ide:s3"));
    }

    #[test]
    fn retain_live_keeps_only_seen_keys() {
        let mut cache = seeded();
        let live: HashSet<String> = ["wb:wb-desktop:s1".to_string(), "wb:wb-ide:s3".to_string()]
            .into_iter()
            .collect();
        cache.retain_live(&live);
        assert_eq!(cache.entries.len(), 2);
    }
}
