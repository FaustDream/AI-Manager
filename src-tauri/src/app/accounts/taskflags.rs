//! 账号级任务开关：每个账号可以按任务单独打开 / 关掉自动执行。
//!
//! 与 `AccountView.enabled`（总停用）是两层：总停用一次摘掉这个账号的全部
//! 自动任务；这里做的是细粒度选择。**缺省值由任务注册表给**：签到缺省关
//! （没打开的号不进签到轮询，避免把整个账号库都送进平台接口），其余缺省开。
//!
//! 存 kv 而不是给账号表加列：这是一份按 iid 索引的小字典，不参与查询排序；
//! 加列要迁移账号库，代价远大于收益。

use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 任务键来自唯一注册表，不再在本模块另写一份。
pub use crate::app::task_registry::KEYS as TASKS;

const KV_KEY: &str = "account_task_flags";

pub type Flags = BTreeMap<String, bool>;

fn parse(raw: &str) -> Result<BTreeMap<String, Flags>> {
    serde_json::from_str(raw).map_err(|e| {
        AppError::new(
            ErrorKind::Invalid,
            format!("账号任务开关格式无效：{e}（请检查 data 下的 kv 配置）"),
        )
    })
}

pub fn all(db: &Db) -> Result<BTreeMap<String, Flags>> {
    match db.kv_get(KV_KEY)? {
        Some(raw) => parse(&raw),
        None => Ok(BTreeMap::new()),
    }
}

pub fn get(db: &Db, iid: &str) -> Result<Flags> {
    Ok(all(db)?.remove(iid).unwrap_or_default())
}

pub fn enabled(db: &Db, iid: &str, task: &str) -> Result<bool> {
    Ok(get(db, iid)?
        .get(task)
        .copied()
        .unwrap_or_else(|| crate::app::task_registry::default_enabled(task)))
}

/// 生效判定在 `task_resolver`：本模块只负责账号级这份原始值。
/// 页面和调度器都不要再自己拼 `AND`，否则「为什么没跑」会各说各话。

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskFlagRow {
    pub iid: String,
    pub flags: Flags,
}

pub fn rows(db: &Db) -> Result<Vec<TaskFlagRow>> {
    Ok(all(db)?
        .into_iter()
        .map(|(iid, flags)| TaskFlagRow { iid, flags })
        .collect())
}

pub fn set(db: &Db, iid: &str, flags: Flags) -> Result<()> {
    let mut map = all(db)?;
    map.insert(iid.to_string(), flags);
    db.kv_set(
        KV_KEY,
        &serde_json::to_string(&map).map_err(|e| {
            AppError::new(ErrorKind::Invalid, format!("账号任务开关无法序列化：{e}"))
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_flags_follow_the_task_default() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        // 签到按需参与：没写过就是「不参与自动签到」，手动签到不受影响
        assert!(!enabled(&db, "workbuddy:a", "checkin").unwrap());
        assert!(enabled(&db, "workbuddy:a", "credits").unwrap());
        assert!(get(&db, "workbuddy:a").unwrap().is_empty());
    }

    #[test]
    fn set_one_task_does_not_change_others() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let mut flags = get(&db, "workbuddy:a").unwrap();
        flags.insert("checkin".into(), false);
        set(&db, "workbuddy:a", flags).unwrap();
        assert!(!enabled(&db, "workbuddy:a", "checkin").unwrap());
        assert!(enabled(&db, "workbuddy:a", "credits").unwrap());
        // 别的账号没写过：按任务缺省（签到不参与、积分参与）
        assert!(!enabled(&db, "workbuddy:b", "checkin").unwrap());
        assert!(enabled(&db, "workbuddy:b", "credits").unwrap());
    }

    fn seed(db: &Db, iid: &str, platform: &str) {
        crate::app::accounts::repo::upsert_identity(
            db,
            &crate::app::accounts::AccountIdentity {
                iid: iid.into(),
                platform: platform.into(),
                platform_label: "Test".into(),
                account_id: iid.split(':').nth(1).unwrap_or("x").into(),
                name: "测试账号".into(),
                requires_checkin: true,
                ..Default::default()
            },
            1,
        )
        .unwrap();
    }

    #[test]
    fn platform_gate_stops_every_account_on_that_platform() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        seed(&db, "workbuddy:a", "workbuddy");
        seed(&db, "qoder:b", "qoder");
        // 签到缺省关：先显式打开，才谈得上「平台总闸否决账号级开」
        for iid in ["workbuddy:a", "qoder:b"] {
            set(&db, iid, Flags::from([("checkin".to_string(), true)])).unwrap();
        }
        assert!(
            crate::app::accounts::task_resolver::effective_all(&db).unwrap()["workbuddy:a"]
                ["checkin"]
        );

        let mut board = super::super::taskboard::stored(&db).unwrap();
        let group = board
            .groups
            .iter_mut()
            .find(|group| group.platform == "workbuddy")
            .unwrap();
        group
            .items
            .iter_mut()
            .find(|item| item.task == "checkin")
            .unwrap()
            .enabled = false;
        super::super::taskboard::save(&db, board).unwrap();

        let flags = crate::app::accounts::task_resolver::effective_all(&db).unwrap();
        assert!(
            !flags["workbuddy:a"]["checkin"],
            "平台总闸关了，账号级打开也不能跑"
        );
        assert!(flags["workbuddy:a"]["credits"], "关一个任务不该牵连别的");
        assert!(flags["qoder:b"]["checkin"], "别的平台不受影响");
    }

    #[test]
    fn account_level_off_still_wins_over_the_platform_gate() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        seed(&db, "workbuddy:a", "workbuddy");
        set(
            &db,
            "workbuddy:a",
            Flags::from([
                ("credits".to_string(), false),
                ("checkin".to_string(), true),
            ]),
        )
        .unwrap();
        let flags = crate::app::accounts::task_resolver::effective_all(&db).unwrap();
        assert!(!flags["workbuddy:a"]["credits"]);
        assert!(flags["workbuddy:a"]["checkin"], "显式打开的签到不受影响");
    }
}
