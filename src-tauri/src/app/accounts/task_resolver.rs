//! 自动任务的唯一生效口径：平台总闸、账号总停用、账号级细调、能力、任务特有条件。
//!
//! 页面与调度器都读这里的结果，不再各自拼 `AND`，也不再自行翻译「为什么没跑」。
//! 优先级固定：账号总停用 → 平台总闸 → 账号级显式关 → 能力 → 特有条件 → 任务缺省。
//! 平台总闸是否决权：账号级开关为 true 也不能把平台关掉的任务打开。
//! 「任务缺省关」放在最后：平台根本做不到的任务要先说「不支持」，而不是
//! 「你还没打开」——后者会让用户去翻一个打开也没用的开关。
//! 显示开关（`config.toml [features]`）只管界面入口，不在这里出现。

use crate::app::db::Db;
use crate::app::error::Result;
use crate::app::task_registry;
use serde::Serialize;
use std::collections::BTreeMap;

use super::AccountView;

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectiveTask {
    pub enabled: bool,
    /// account / platform / account_task / capability / task_condition
    pub blocked_by: Option<String>,
    /// 给用户看的「为什么不会自动跑」；可跑时为空
    pub reason: String,
}

fn allowed() -> EffectiveTask {
    EffectiveTask {
        enabled: true,
        blocked_by: None,
        reason: String::new(),
    }
}

fn blocked(by: &str, reason: impl Into<String>) -> EffectiveTask {
    EffectiveTask {
        enabled: false,
        blocked_by: Some(by.to_string()),
        reason: reason.into(),
    }
}

/// 签到随账号自动参与的平台：账号卡片上不摆「参与签到」开关，
/// 用户不需要手动决定哪个号签到（见 list.tsx / platform-presentation.ts 同一口径）。
/// 账号级 flag 对这里的签到不再有否决权；账号总停用、平台总闸、能力、任务前提仍照旧。
pub fn checkin_automatic(platform: &str) -> bool {
    matches!(platform, "trae" | "ima")
}

/// 一次读完所有判据，避免每个账号每个任务都回查 kv。
pub fn details(db: &Db) -> Result<BTreeMap<String, BTreeMap<String, EffectiveTask>>> {
    let rows = super::repo::list(db)?;
    let gate = super::taskboard::gate(db)?;
    let own_all = super::taskflags::all(db)?;
    let travel_prefs = crate::app::activity::store::all(db);
    let mut out = BTreeMap::new();

    for row in rows {
        let platform = crate::app::features::platform_of_iid(&row.iid);
        let own = own_all.get(&row.iid);
        let mut tasks = BTreeMap::new();
        for def in task_registry::TASKS {
            // 账号级只认「显式写过」的值；没写过时用任务注册表的缺省（签到缺省关）。
            let explicit = own.and_then(|flags| flags.get(def.key)).copied();
            // 自动签到的平台没有账号级开关：存量的 flag 不该继续挡住它，
            // 也不必再等用户 opt-in。这里只放行账号级那一层，上面几道否决照旧。
            let account_gate = !(def.key == "checkin" && checkin_automatic(&platform));
            let verdict = if !row.enabled {
                blocked("account", "这个账号已总停用")
            } else if gate
                .get(platform)
                .and_then(|group| group.get(def.key))
                .copied()
                == Some(false)
            {
                blocked("platform", "平台的任务总开关已关闭")
            } else if account_gate && explicit == Some(false) {
                blocked("account_task", "这个账号单独关掉了这项任务")
            } else if !crate::app::features::available(platform, def.capability) {
                blocked("capability", "这个平台不支持这项自动任务")
            } else if let Some(reason) = task_condition(def.key, platform, &row, &travel_prefs) {
                blocked("task_condition", reason)
            } else if account_gate && explicit.is_none() && !task_registry::default_enabled(def.key)
            {
                // 签到按需参与：账号没打开就明确说「没参与」，而不是让它混进轮询
                blocked("account_task", "这个账号还没打开这项自动任务")
            } else {
                allowed()
            };
            tasks.insert(def.key.to_string(), verdict);
        }
        out.insert(row.iid, tasks);
    }
    Ok(out)
}

/// 任务自己的前置条件（与平台能力无关）：没有签到玩法、旅行只对国内版、没开自动旅行。
fn task_condition(
    key: &str,
    platform: &str,
    row: &AccountView,
    travel_prefs: &BTreeMap<String, crate::app::activity::TravelPrefs>,
) -> Option<&'static str> {
    match key {
        "checkin" if !row.requires_checkin => Some("这个平台没有签到玩法"),
        "travel" if platform != "workbuddy" => Some("猫猫旅行只对 WorkBuddy 国内版开放"),
        "travel"
            if !travel_prefs
                .get(&row.iid)
                .map(|pref| pref.enabled)
                .unwrap_or(false) =>
        {
            Some("还没在账号详情里打开自动旅行")
        }
        _ => None,
    }
}

/// 调度器用的布尔口径，缺省仍按「开」——老账号没写过开关也不该突然停跑。
pub fn effective_all(db: &Db) -> Result<BTreeMap<String, BTreeMap<String, bool>>> {
    Ok(details(db)?
        .into_iter()
        .map(|(iid, tasks)| {
            (
                iid,
                tasks
                    .into_iter()
                    .map(|(task, verdict)| (task, verdict.enabled))
                    .collect(),
            )
        })
        .collect())
}

pub fn resolve(db: &Db, iid: &str, task: &str) -> Result<EffectiveTask> {
    Ok(details(db)?
        .get(iid)
        .and_then(|tasks| tasks.get(task))
        .cloned()
        .unwrap_or_else(|| blocked("missing", "账号或任务不存在")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        (dir, db)
    }

    fn seed(db: &Db, iid: &str, platform: &str, requires_checkin: bool) {
        crate::app::accounts::repo::upsert_identity(
            db,
            &crate::app::accounts::AccountIdentity {
                iid: iid.into(),
                platform: platform.into(),
                platform_label: "Test".into(),
                account_id: iid.split(':').nth(1).unwrap_or("x").into(),
                name: "测试账号".into(),
                requires_checkin,
                ..Default::default()
            },
            1,
        )
        .unwrap();
    }

    fn platform_off(db: &Db, platform: &str, task: &str) {
        let mut board = crate::app::accounts::taskboard::stored(db).unwrap();
        board
            .groups
            .iter_mut()
            .find(|group| group.platform == platform)
            .unwrap()
            .items
            .iter_mut()
            .find(|item| item.task == task)
            .unwrap()
            .enabled = false;
        crate::app::accounts::taskboard::save(db, board).unwrap();
    }

    #[test]
    fn platform_gate_vetoes_an_account_level_on() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a", "workbuddy", true);
        crate::app::accounts::taskflags::set(
            &db,
            "workbuddy:a",
            BTreeMap::from([("checkin".to_string(), true)]),
        )
        .unwrap();
        platform_off(&db, "workbuddy", "checkin");

        let verdict = resolve(&db, "workbuddy:a", "checkin").unwrap();
        assert!(!verdict.enabled);
        assert_eq!(verdict.blocked_by.as_deref(), Some("platform"));
    }

    #[test]
    fn account_total_off_beats_everything() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a", "workbuddy", true);
        crate::app::accounts::repo::set_enabled(&db, "workbuddy:a", false).unwrap();

        let verdict = resolve(&db, "workbuddy:a", "credits").unwrap();
        assert_eq!(verdict.blocked_by.as_deref(), Some("account"));
    }

    #[test]
    fn account_level_off_stays_its_own_reason() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a", "workbuddy", true);
        crate::app::accounts::taskflags::set(
            &db,
            "workbuddy:a",
            BTreeMap::from([
                ("credits".to_string(), false),
                ("checkin".to_string(), true),
            ]),
        )
        .unwrap();

        let verdict = resolve(&db, "workbuddy:a", "credits").unwrap();
        assert_eq!(verdict.blocked_by.as_deref(), Some("account_task"));
        assert!(resolve(&db, "workbuddy:a", "checkin").unwrap().enabled);
    }

    /// 签到缺省不参与：没打开开关的账号不该被自动轮询送进平台接口，
    /// 但平台做不到签到时仍要先说「没有签到玩法」。
    #[test]
    fn checkin_needs_an_explicit_account_level_opt_in() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a", "workbuddy", true);
        seed(&db, "workbuddy:b", "workbuddy", false);

        let verdict = resolve(&db, "workbuddy:a", "checkin").unwrap();
        assert!(!verdict.enabled);
        assert_eq!(verdict.blocked_by.as_deref(), Some("account_task"));

        // 没有签到玩法的平台：原因必须说平台，而不是「你还没打开」
        let verdict = resolve(&db, "workbuddy:b", "checkin").unwrap();
        assert_eq!(verdict.blocked_by.as_deref(), Some("task_condition"));

        crate::app::accounts::taskflags::set(
            &db,
            "workbuddy:a",
            BTreeMap::from([("checkin".to_string(), true)]),
        )
        .unwrap();
        assert!(resolve(&db, "workbuddy:a", "checkin").unwrap().enabled);
    }

    /// Trae / ima 的签到随账号自动参与：没写过 flag 就跑，以前关掉的也不再挡路，
    /// 但账号总停用、平台总闸这两道否决仍旧有效。
    #[test]
    fn checkin_is_automatic_on_trae_and_ima() {
        let (_dir, db) = db();
        seed(&db, "trae:a", "trae", true);
        seed(&db, "ima:b", "ima", true);

        for iid in ["trae:a", "ima:b"] {
            let verdict = resolve(&db, iid, "checkin").unwrap();
            assert!(verdict.enabled, "{iid} 的签到应缺省参与");
            assert!(verdict.blocked_by.is_none());
        }

        // 存量 flag：以前手动关过也放行，因为卡片上已经没有这个开关了
        crate::app::accounts::taskflags::set(
            &db,
            "trae:a",
            BTreeMap::from([("checkin".to_string(), false)]),
        )
        .unwrap();
        assert!(resolve(&db, "trae:a", "checkin").unwrap().enabled);

        // 平台总闸仍能否决
        platform_off(&db, "ima", "checkin");
        let verdict = resolve(&db, "ima:b", "checkin").unwrap();
        assert!(!verdict.enabled);
        assert_eq!(verdict.blocked_by.as_deref(), Some("platform"));

        // 账号总停用仍能否决
        crate::app::accounts::repo::set_enabled(&db, "ima:b", false).unwrap();
        assert_eq!(
            resolve(&db, "ima:b", "checkin")
                .unwrap()
                .blocked_by
                .as_deref(),
            Some("account")
        );

        // 其它平台的签到仍是按需参与
        seed(&db, "workbuddy:c", "workbuddy", true);
        assert!(!resolve(&db, "workbuddy:c", "checkin").unwrap().enabled);
    }

    #[test]
    fn travel_needs_the_extra_account_preference() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a", "workbuddy", false);

        let verdict = resolve(&db, "workbuddy:a", "travel").unwrap();
        assert_eq!(verdict.blocked_by.as_deref(), Some("task_condition"));

        crate::app::activity::store::set(
            &db,
            "workbuddy:a",
            crate::app::activity::TravelPrefs {
                enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(resolve(&db, "workbuddy:a", "travel").unwrap().enabled);
    }
}
