//! 账号级任务开关：每个账号可以按任务单独关掉自动执行。
//!
//! 与 `AccountView.enabled`（总停用）是两层：总停用一次摘掉这个账号的全部
//! 自动任务；这里做的是细粒度覆盖。默认全部为开，没写过的账号不改变现有行为。
//!
//! 存 kv 而不是给账号表加列：这是一份按 iid 索引的小字典，不参与查询排序；
//! 加列要迁移账号库，代价远大于收益。

use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 与界面任务列一一对应。新增任务必须同步这里与前端 `ACCOUNT_TASKS`。
pub const TASKS: [&str; 4] = ["checkin", "credits", "travel", "status"];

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
        .unwrap_or(true))
}

/// **调度器唯一该读的口径**：账号级开关 AND 平台级开关板。
///
/// 两层各自独立：账号级是「这个号单独关掉了什么」，平台级是任务页上按平台摆的总闸。
/// 只读 `all()` 会让平台级开关变成假开关——界面关了、定时任务照跑。
/// 返回每个账号的完整四项，调用方不必再关心「没写过 = 开」的缺省规则。
pub fn effective_all(db: &Db) -> Result<BTreeMap<String, Flags>> {
    let own_all = all(db)?;
    let gate = super::taskboard::gate(db)?;
    let mut out = BTreeMap::new();
    for row in super::repo::list(db)? {
        let platform = crate::app::features::platform_of_iid(&row.iid);
        let own = own_all.get(&row.iid);
        let mut flags = Flags::new();
        for task in TASKS {
            let own_on = own.and_then(|row| row.get(task)).copied().unwrap_or(true);
            // 布局里没有这个开关（平台不支持 / 老数据）时按开处理：
            // 不能因为布局缺项就把旧账号的自动任务一起停掉。
            let gate_on = gate
                .get(platform)
                .and_then(|row| row.get(task))
                .copied()
                .unwrap_or(true);
            flags.insert(task.to_string(), own_on && gate_on);
        }
        out.insert(row.iid, flags);
    }
    Ok(out)
}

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
    db.kv_set(KV_KEY, &serde_json::to_string(&map).map_err(|e| {
        AppError::new(ErrorKind::Invalid, format!("账号任务开关无法序列化：{e}"))
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_flags_default_to_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        assert!(enabled(&db, "workbuddy:a", "checkin").unwrap());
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
        assert!(enabled(&db, "workbuddy:b", "checkin").unwrap());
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
        assert!(effective_all(&db).unwrap()["workbuddy:a"]["checkin"]);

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

        let flags = effective_all(&db).unwrap();
        assert!(
            !flags["workbuddy:a"]["checkin"],
            "平台总闸关了，账号级缺省开也不能跑"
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
            Flags::from([("credits".to_string(), false)]),
        )
        .unwrap();
        let flags = effective_all(&db).unwrap();
        assert!(!flags["workbuddy:a"]["credits"]);
        assert!(flags["workbuddy:a"]["checkin"]);
    }
}
