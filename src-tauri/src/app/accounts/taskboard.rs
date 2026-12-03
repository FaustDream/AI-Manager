//! 平台任务开关板：**哪个平台的哪个自动任务要跑，由用户在任务页上摆**。
//!
//! 与 `taskflags`（账号级细调）是两层，且方向不同：
//!   - `taskflags` 按账号存「这个号关掉了哪些任务」，默认全开，只收窄；
//!   - 本模块按平台存「这个平台的哪些任务开关存在、开着还是关着」，是平台级总闸。
//!
//! 生效口径由 `task_resolver` 统一裁决：平台总闸对账号级开关有否决权。
//! 这样既保留逐账号的旧交互，又让平台级开关真的能停掉一整批账号，而不是假开关。
//!
//! 默认布局完全由能力表推导：平台支持的任务才生成开关，平台做不了的不给开关
//! （`features::available` 是唯一判据）；某个任务如果**所有平台都不支持**，
//! 它在默认布局里根本不存在——界面因此不会出现点了必然失败的开关。
//!
//! 布局（分组顺序 / 开关顺序 / 开关挂在哪个平台）落 kv，不建表：它只服务这一个页面，
//! 不参与查询与排序；加表要迁移账号库，代价远大于收益。

use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::features;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const KV_KEY: &str = "account_task_board";

/// 布局版本：能力表新增平台 / 任务时递增。读到的旧版本布局会在保存时被补上新的默认项，
/// 同版本内则严格按用户摆的位置渲染（不会把用户移走的开关又变回来）。
pub const VERSION: u32 = 1;

/// 任务定义不在本模块维护：任务板、账号开关、调度动作共用 `task_registry`。
pub use crate::app::task_registry::{TaskDef, TASKS};

fn task_def(key: &str) -> Option<&'static TaskDef> {
    crate::app::task_registry::def(key)
}

/// 平台有没有这个任务（能力表判据）。未知平台一律 false：不认识的平台不该凭空多出开关。
pub fn supports(platform: &str, task: &str) -> bool {
    match task_def(task) {
        Some(def) => features::available(platform, def.capability),
        None => false,
    }
}

/// 平台支持但这个任务默认要不要跑。**平台总闸缺省开**：它表达的是
/// 「这个平台允许这类自动任务」，不表达「每个账号都参与」——账号级参与
/// 由 `taskflags` 按任务缺省裁决（签到缺省不参与）。
/// 如果这里也按任务缺省关，账号级打开就会被总闸否决，用户要开两处才生效。
fn default_enabled(platform: &str, task: &str) -> bool {
    supports(platform, task)
}

// ------------------------------------------------------------------ 落盘的形状

/// 落 kv 的布局：只存「谁挂在谁身上、什么顺序、开还是关」，不存标签与可用性——
/// 那些是能力表的推导结果，存下来迟早和能力表对不上。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBoard {
    pub version: u32,
    #[serde(default)]
    pub groups: Vec<StoredGroup>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGroup {
    pub platform: String,
    #[serde(default)]
    pub items: Vec<StoredItem>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredItem {
    pub task: String,
    pub enabled: bool,
}

impl Default for StoredBoard {
    fn default() -> Self {
        default_board()
    }
}

// ------------------------------------------------------------------ 给界面的形状

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct BoardTask {
    pub key: String,
    pub label: String,
    pub hint: String,
    /// 账号没写过开关时这项任务默认参不参与（任务注册表是唯一真源）。
    /// 页面置灰兜底与「还差一个前提」的格子都要照它画，不能自己猜「默认全开」。
    pub default_enabled: bool,
    /// 定时任务编辑器的动作键；设置页的清单从这里生成，不再另写一份
    pub schedule_action: String,
    /// 定时任务列表里的名字
    pub schedule_label: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct BoardItem {
    pub task: String,
    pub enabled: bool,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct BoardGroup {
    pub platform: String,
    pub label: String,
    pub items: Vec<BoardItem>,
}

/// 一个任务在哪些平台上可用：界面拖拽时就地判定「能不能放到这个分组」，
/// 不必再取一次能力矩阵；后端保存时仍会独立校验一遍。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct BoardSupport {
    pub task: String,
    pub platforms: Vec<String>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct TaskBoard {
    pub version: u32,
    pub tasks: Vec<BoardTask>,
    pub groups: Vec<BoardGroup>,
    pub support: Vec<BoardSupport>,
}

// ------------------------------------------------------------------ 默认与清洗

/// 默认布局：能力表支持的平台 × 任务。没有可跑任务的平台不生成分组——
/// 一个只有组头、没有开关的分组只是噪音。
fn default_items(platform: &str) -> Vec<StoredItem> {
    TASKS
        .iter()
        .filter(|task| supports(platform, task.key))
        .map(|task| StoredItem {
            task: task.key.to_string(),
            enabled: default_enabled(platform, task.key),
        })
        .collect()
}

pub fn default_board() -> StoredBoard {
    let groups = features::platforms()
        .filter_map(|(platform, _)| {
            let items = default_items(platform);
            (!items.is_empty()).then(|| StoredGroup {
                platform: platform.to_string(),
                items,
            })
        })
        .collect();
    StoredBoard {
        version: VERSION,
        groups,
    }
}

/// 读历史布局时的宽松清洗：认不出的平台 / 任务、平台已经不支持的开关、组内重复、
/// 以及被移空的组都直接丢掉。**只在读取时清洗**，保存时走严格校验（见 `validate`），
/// 否则一次能力表调整就会让界面悄悄少掉开关，用户还以为是自己的操作没生效。
fn sanitize(mut board: StoredBoard) -> StoredBoard {
    let mut seen_groups = BTreeSet::new();
    board.groups.retain_mut(|group| {
        if features::platform_label(&group.platform).is_none()
            || !seen_groups.insert(group.platform.clone())
        {
            return false;
        }
        let mut seen_tasks = BTreeSet::new();
        group.items.retain(|item| {
            task_def(&item.task).is_some()
                && supports(&group.platform, &item.task)
                && seen_tasks.insert(item.task.clone())
        });
        !group.items.is_empty()
    });
    board.version = VERSION;
    board
}

/// 读旧布局时按新能力补齐：用户摆过的位置和已有选择都保留，新增开关按默认开追加。
/// 同版本内绝不补——用户把开关拖走是明确的布局选择，不是数据丢失。
fn read_board(raw: StoredBoard) -> StoredBoard {
    let legacy = raw.version < VERSION;
    let mut board = sanitize(raw);
    if !legacy {
        return board;
    }
    for (platform, _) in features::platforms() {
        let defaults = default_items(platform);
        if defaults.is_empty() {
            continue;
        }
        match board
            .groups
            .iter_mut()
            .find(|group| group.platform == platform)
        {
            Some(group) => {
                for item in defaults {
                    if !group.items.iter().any(|current| current.task == item.task) {
                        group.items.push(item);
                    }
                }
            }
            None => board.groups.push(StoredGroup {
                platform: platform.to_string(),
                items: defaults,
            }),
        }
    }
    board
}

/// 保存前的严格校验：界面能摆出来的布局不该出现这些问题，一旦出现说明前端有 bug，
/// 静默吞掉只会让用户看到一个和操作不符的结果。空分组是正常结果（开关被移走后整组消失），
/// 直接丢弃而不报错。
fn validate(board: &StoredBoard) -> Result<()> {
    let mut seen_groups = BTreeSet::new();
    for group in &board.groups {
        let label = features::platform_label(&group.platform).ok_or_else(|| {
            AppError::new(
                ErrorKind::Invalid,
                format!("未知平台「{}」，开关板无法保存", group.platform),
            )
        })?;
        if !seen_groups.insert(group.platform.clone()) {
            return Err(AppError::new(
                ErrorKind::Conflict,
                format!("平台「{label}」出现了两个分组"),
            ));
        }
        let mut seen_tasks = BTreeSet::new();
        for item in &group.items {
            let task = task_def(&item.task).ok_or_else(|| {
                AppError::new(
                    ErrorKind::Invalid,
                    format!("未知任务「{}」，开关板无法保存", item.task),
                )
            })?;
            if !seen_tasks.insert(item.task.clone()) {
                return Err(AppError::new(
                    ErrorKind::Conflict,
                    format!("「{label}」里「{}」出现了两次", task.label),
                ));
            }
            if !supports(&group.platform, &item.task) {
                let note = features::unavailable_note(&group.platform, task.capability);
                return Err(AppError::new(
                    ErrorKind::Conflict,
                    if note.is_empty() {
                        format!(
                            "「{label}」不支持「{}」，不能把开关放到这个平台",
                            task.label
                        )
                    } else {
                        format!(
                            "「{label}」不支持「{}」，不能把开关放到这个平台：{note}",
                            task.label
                        )
                    },
                ));
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ 读写

fn parse(raw: &str) -> Result<StoredBoard> {
    serde_json::from_str(raw).map_err(|e| {
        AppError::new(
            ErrorKind::Invalid,
            format!("任务开关布局格式无效：{e}（请检查 data 下的 kv 配置）"),
        )
    })
}

/// 当前布局。没写过就是能力表推导出的默认布局。
pub fn stored(db: &Db) -> Result<StoredBoard> {
    match db.kv_get(KV_KEY)? {
        Some(raw) => Ok(read_board(parse(&raw)?)),
        None => Ok(default_board()),
    }
}

/// 平台 → 任务 → 是否允许自动跑。只包含布局里真的存在的开关；
/// 查不到的平台 / 任务按「允许」处理，与「缺省全开」的旧行为一致。
pub fn gate(db: &Db) -> Result<BTreeMap<String, BTreeMap<String, bool>>> {
    let mut out: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
    for group in stored(db)?.groups {
        out.entry(group.platform).or_default().extend(
            group
                .items
                .into_iter()
                .map(|item| (item.task, item.enabled)),
        );
    }
    Ok(out)
}

/// 组装给界面用的完整视图：布局 + 能力表推导出的标签与支持范围。
pub fn view(db: &Db) -> Result<TaskBoard> {
    let board = stored(db)?;
    Ok(TaskBoard {
        version: board.version,
        tasks: TASKS
            .iter()
            .map(|task| BoardTask {
                key: task.key.to_string(),
                label: task.label.to_string(),
                hint: task.hint.to_string(),
                default_enabled: crate::app::task_registry::default_enabled(task.key),
                schedule_action: task.schedule_action.to_string(),
                schedule_label: task.schedule_label.to_string(),
            })
            .collect(),
        groups: board
            .groups
            .into_iter()
            .filter_map(|group| {
                let label = features::platform_label(&group.platform)?.to_string();
                Some(BoardGroup {
                    platform: group.platform,
                    label,
                    items: group
                        .items
                        .into_iter()
                        .map(|item| BoardItem {
                            task: item.task,
                            enabled: item.enabled,
                        })
                        .collect(),
                })
            })
            .collect(),
        support: TASKS
            .iter()
            .map(|task| BoardSupport {
                task: task.key.to_string(),
                platforms: features::platforms()
                    .filter(|(platform, _)| supports(platform, task.key))
                    .map(|(platform, _)| platform.to_string())
                    .collect(),
            })
            .collect(),
    })
}

/// 保存布局：严格校验 → 丢弃空分组 → 落 kv → 回读视图。
pub fn save(db: &Db, mut board: StoredBoard) -> Result<TaskBoard> {
    validate(&board)?;
    board.groups.retain(|group| !group.items.is_empty());
    board.version = VERSION;
    db.kv_set(
        KV_KEY,
        &serde_json::to_string(&board).map_err(|e| {
            AppError::new(ErrorKind::Invalid, format!("任务开关布局无法序列化：{e}"))
        })?,
    )?;
    view(db)
}

/// 恢复默认布局。
pub fn reset(db: &Db) -> Result<TaskBoard> {
    save(db, default_board())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        (dir, db)
    }

    fn group<'a>(board: &'a TaskBoard, platform: &str) -> &'a BoardGroup {
        board
            .groups
            .iter()
            .find(|group| group.platform == platform)
            .unwrap_or_else(|| panic!("缺 {platform} 分组"))
    }

    #[test]
    fn default_board_only_contains_what_the_platform_can_do() {
        let (_dir, db) = db();
        let board = view(&db).unwrap();
        // 国际版没有签到、没有猫猫旅行；这两项不该在国际版分组里出现
        let intl: Vec<&str> = group(&board, "workbuddy_intl")
            .items
            .iter()
            .map(|item| item.task.as_str())
            .collect();
        assert!(!intl.contains(&"checkin"), "国际版没有签到，不该生成开关");
        assert!(!intl.contains(&"travel"), "国际版没有猫猫旅行");
        // 国内版四项都有
        let cn: Vec<&str> = group(&board, "workbuddy")
            .items
            .iter()
            .map(|item| item.task.as_str())
            .collect();
        assert_eq!(cn, vec!["checkin", "credits", "travel", "status"]);
    }

    #[test]
    fn tasks_nobody_supports_never_appear() {
        // 能力表里没有任何平台支持的任务不该出现在视图里：那只是必然失败的开关
        let (_dir, db) = db();
        let board = view(&db).unwrap();
        for task in &board.tasks {
            let supported = board
                .support
                .iter()
                .find(|support| support.task == task.key)
                .map(|support| !support.platforms.is_empty())
                .unwrap_or(false);
            if !supported {
                assert!(
                    board
                        .groups
                        .iter()
                        .all(|group| group.items.iter().all(|item| item.task != task.key)),
                    "{} 没有平台支持却生成了开关",
                    task.label
                );
            }
        }
    }

    #[test]
    fn every_generated_group_has_items_and_unique_platforms() {
        let (_dir, db) = db();
        let board = view(&db).unwrap();
        assert!(board.groups.iter().all(|group| !group.items.is_empty()));
        let mut keys: Vec<&str> = board
            .groups
            .iter()
            .map(|group| group.platform.as_str())
            .collect();
        let before = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(before, keys.len(), "同一平台出现了两个分组");
    }

    #[test]
    fn defaults_are_enabled_for_supported_tasks() {
        let (_dir, db) = db();
        let board = view(&db).unwrap();
        // 平台总闸缺省开：平台能做的任务都允许跑；「哪个账号参与」是账号级的事
        assert!(board
            .groups
            .iter()
            .flat_map(|group| group.items.iter())
            .all(|item| item.enabled));
    }

    #[test]
    fn moving_a_switch_to_an_unsupported_platform_is_a_conflict() {
        let (_dir, db) = db();
        let mut board = stored(&db).unwrap();
        let intl = board
            .groups
            .iter_mut()
            .find(|group| group.platform == "workbuddy_intl")
            .unwrap();
        intl.items.push(StoredItem {
            task: "checkin".into(),
            enabled: true,
        });
        let err = save(&db, board).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Conflict);
        assert!(
            err.message.contains("不支持"),
            "冲突要说清原因：{}",
            err.message
        );
    }

    #[test]
    fn duplicate_switch_in_one_platform_is_a_conflict() {
        let (_dir, db) = db();
        let mut board = stored(&db).unwrap();
        let cn = board
            .groups
            .iter_mut()
            .find(|group| group.platform == "workbuddy")
            .unwrap();
        cn.items.push(StoredItem {
            task: "checkin".into(),
            enabled: false,
        });
        let err = save(&db, board).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Conflict);
    }

    #[test]
    fn empty_groups_are_dropped_instead_of_failing() {
        let (_dir, db) = db();
        let mut board = stored(&db).unwrap();
        // 用户把某一组的开关都移走后，整组只剩空壳：保存时要丢掉而不是报错
        board.groups[0].items.clear();
        let saved = save(&db, board).unwrap();
        assert!(saved.groups.iter().all(|group| !group.items.is_empty()));
        assert_eq!(saved.groups.len(), default_board().groups.len() - 1);
    }

    #[test]
    fn saving_keeps_the_order_the_user_placed() {
        let (_dir, db) = db();
        let mut board = stored(&db).unwrap();
        // 把国际版提到第一组，并把签到排到积分后面
        let intl = board
            .groups
            .iter()
            .position(|group| group.platform == "workbuddy_intl")
            .unwrap();
        let moved = board.groups.remove(intl);
        board.groups.insert(0, moved);
        let saved = save(&db, board.clone()).unwrap();
        assert_eq!(saved.groups[0].platform, "workbuddy_intl");
        // 再读一次仍是这个顺序（落盘生效，不只是返回值）
        assert_eq!(stored(&db).unwrap(), sanitize(board));
    }

    #[test]
    fn gate_reports_only_configured_switches() {
        let (_dir, db) = db();
        let mut board = stored(&db).unwrap();
        let cn = board
            .groups
            .iter_mut()
            .find(|group| group.platform == "workbuddy")
            .unwrap();
        cn.items[0].enabled = false; // checkin
        save(&db, board).unwrap();
        let gate = gate(&db).unwrap();
        assert!(!gate["workbuddy"]["checkin"]);
        assert!(gate["workbuddy"]["credits"]);
        assert!(
            !gate["workbuddy_intl"].contains_key("checkin"),
            "国际版没有签到开关，门控里也不该凭空出现"
        );
    }

    #[test]
    fn reset_restores_the_capability_defaults() {
        let (_dir, db) = db();
        let mut board = stored(&db).unwrap();
        board.groups.truncate(1);
        save(&db, board).unwrap();
        let shape = |board: &TaskBoard| -> Vec<(String, Vec<(String, bool)>)> {
            board
                .groups
                .iter()
                .map(|group| {
                    (
                        group.platform.clone(),
                        group
                            .items
                            .iter()
                            .map(|item| (item.task.clone(), item.enabled))
                            .collect(),
                    )
                })
                .collect()
        };
        let reset = reset(&db).unwrap();
        assert_eq!(shape(&reset), shape(&view(&db).unwrap()));
        assert!(reset.groups.len() > 1, "恢复默认要还原全部分组");
    }

    #[test]
    fn legacy_or_broken_layout_is_cleaned_on_read() {
        let (_dir, db) = db();
        // 老版本可能留下：不认识的平台、不支持的任务、重复项、空组
        let raw = serde_json::json!({
            "version": 0,
            "groups": [
                {"platform": "workbuddy_intl", "items": [
                    {"task": "checkin", "enabled": true},
                    {"task": "credits", "enabled": false},
                    {"task": "credits", "enabled": true},
                    {"task": "nope", "enabled": true}
                ]},
                {"platform": "unknown", "items": [{"task": "checkin", "enabled": true}]},
                {"platform": "zcode", "items": []}
            ]
        });
        db.kv_set(KV_KEY, &raw.to_string()).unwrap();
        let board = view(&db).unwrap();
        assert!(
            !board.groups.iter().any(|g| g.platform == "unknown"),
            "不认识的平台要清掉"
        );
        let group = group(&board, "workbuddy_intl");
        let items: Vec<&str> = group.items.iter().map(|i| i.task.as_str()).collect();
        assert_eq!(
            items,
            vec!["credits", "status"],
            "不支持的签到、重复项与未知任务要清掉；新能力按默认补齐"
        );
        assert!(!group.items[0].enabled, "用户已有的选择不能被迁移覆盖");
    }

    #[test]
    fn new_capability_is_added_to_saved_board_on_read() {
        let (_dir, db) = db();
        // 老布局只存了签到；新增能力后读取时应补齐，而不是等用户点「恢复默认」
        let raw = serde_json::json!({
            "version": 0,
            "groups": [
                {"platform": "workbuddy", "items": [{"task": "checkin", "enabled": false}]}
            ]
        });
        db.kv_set(KV_KEY, &raw.to_string()).unwrap();

        let board = view(&db).unwrap();
        let items: Vec<&str> = group(&board, "workbuddy")
            .items
            .iter()
            .map(|item| item.task.as_str())
            .collect();

        assert_eq!(items, vec!["checkin", "credits", "travel", "status"]);
        assert!(
            !group(&board, "workbuddy").items[0].enabled,
            "补齐新开关不能改掉用户已有的选择"
        );
    }

    #[test]
    fn task_keys_match_the_account_level_flags() {
        // 两层开关共用同一批任务键：一边改名、另一边没跟上，门控就会静默失效
        let keys: Vec<&str> = TASKS.iter().map(|task| task.key).collect();
        assert_eq!(keys, crate::app::accounts::taskflags::TASKS.to_vec());
    }
}
