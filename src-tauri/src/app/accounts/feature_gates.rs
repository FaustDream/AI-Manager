//! 账号功能开关：**平台总闸决定入口显不显示，账号开关决定这个号能不能用**。
//!
//! 与 `taskflags`（自动任务开不开）是两回事：这一层只管账号中心动作按钮的
//! 可见性与可用性。按钮点了会写客户端或打平台接口，给用户一个逐号收窄的闸门，
//! 免得整组账号里只有一两个能用却把所有按钮都摆出来。
//!
//! 两层共享一份 kv：平台键与账号 iid 不会撞（iid 都带 `平台:` 前缀），
//! 缺项一律按「开」处理——老账号升级后不该突然少掉入口。

use crate::app::db::Db;
use crate::app::error::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const KV_KEY: &str = "account_feature_gates";

/// 功能键：与账号中心的动作一一对应，不复用能力表列名（能力表回答「能不能」，这里回答「让不让」）。
pub const FEATURES: [&str; 4] = ["token", "renew", "reauth", "claim"];

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FeatureGates {
    /// 平台 → 功能 → 按钮是否显示
    #[serde(default)]
    pub platforms: BTreeMap<String, BTreeMap<String, bool>>,
    /// 账号 iid → 功能 → 这个账号能不能用
    #[serde(default)]
    pub accounts: BTreeMap<String, BTreeMap<String, bool>>,
}

fn parse(raw: &str) -> Result<FeatureGates> {
    Ok(serde_json::from_str(raw).unwrap_or_default())
}

pub fn view(db: &Db) -> Result<FeatureGates> {
    Ok(db.kv_get(KV_KEY)?.as_deref().map(parse).transpose()?.unwrap_or_default())
}

fn save(db: &Db, gates: &FeatureGates) -> Result<()> {
    db.kv_set(KV_KEY, &serde_json::to_string(gates).unwrap_or_default())
}

/// 入口是否显示：没写过就是显示；平台不支持的功能由能力表在界面上另行挡掉。
pub fn platform_on(gates: &FeatureGates, platform: &str, feature: &str) -> bool {
    gates
        .platforms
        .get(platform)
        .and_then(|row| row.get(feature))
        .copied()
        .unwrap_or(true)
}

/// 这个账号能不能用：没写过就是可用。
pub fn account_on(gates: &FeatureGates, iid: &str, feature: &str) -> bool {
    gates
        .accounts
        .get(iid)
        .and_then(|row| row.get(feature))
        .copied()
        .unwrap_or(true)
}

pub fn set_platform(db: &Db, platform: &str, feature: &str, enabled: bool) -> Result<()> {
    let mut gates = view(db)?;
    gates
        .platforms
        .entry(platform.to_string())
        .or_default()
        .insert(feature.to_string(), enabled);
    save(db, &gates)
}

pub fn set_account(db: &Db, iid: &str, feature: &str, enabled: bool) -> Result<()> {
    let mut gates = view(db)?;
    gates
        .accounts
        .entry(iid.to_string())
        .or_default()
        .insert(feature.to_string(), enabled);
    save(db, &gates)
}

/// 批量设一个账号的全部功能（启停联动用），只覆盖这一账号那一行。
pub fn set_account_all(db: &Db, iid: &str, enabled: bool) -> Result<()> {
    let mut gates = view(db)?;
    let row = gates.accounts.entry(iid.to_string()).or_default();
    for feature in FEATURES {
        row.insert(feature.to_string(), enabled);
    }
    save(db, &gates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn missing_entries_default_to_on() {
        let (_dir, db) = db();
        let gates = view(&db).unwrap();
        assert!(platform_on(&gates, "workbuddy", "token"));
        assert!(account_on(&gates, "workbuddy:a", "claim"));
    }

    #[test]
    fn platform_gate_and_account_gate_are_independent() {
        let (_dir, db) = db();
        set_platform(&db, "workbuddy", "token", false).unwrap();
        set_account(&db, "workbuddy:a", "token", false).unwrap();
        let gates = view(&db).unwrap();
        assert!(!platform_on(&gates, "workbuddy", "token"));
        assert!(platform_on(&gates, "zcode", "token"));
        assert!(!account_on(&gates, "workbuddy:a", "token"));
        assert!(account_on(&gates, "workbuddy:b", "token"));
    }

    #[test]
    fn set_account_all_touches_only_that_account() {
        let (_dir, db) = db();
        set_account_all(&db, "workbuddy:a", false).unwrap();
        let gates = view(&db).unwrap();
        for feature in FEATURES {
            assert!(!account_on(&gates, "workbuddy:a", feature));
            assert!(account_on(&gates, "workbuddy:b", feature));
        }
        assert!(platform_on(&gates, "workbuddy", "token"));
    }
}
