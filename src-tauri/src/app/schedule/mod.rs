//! 定时任务：所有自动任务按「类型」各一条，不再按账号建任务。
//!
//! 原来的「内置任务」（会话扫描、iPod/ZCode 领奖、启动扫描本地登录态）已经并进来，
//! 和签到、旅行、状态刷新、资料库采集、令牌刷新共用同一份规则与执行记录。
//! 任务数量从「每账号一条」降为「每类型一条」，所以没有自定义名称、动作选择与删除入口。
//!
//! 存 kv（`schedules`）而不是新建表：这是一份几十行的配置，不是业务数据，
//! 加表就要加迁移，而迁移的代价远大于它带来的收益。
//!
//! **触发规则只有三种**：每天固定时刻、每隔 N 分钟（整小时仍按「每 N 小时」显示）、启动时。
//! cron 表达式对「让应用跑一轮」这件事是过度设计。
//!
//! **定点执行的唯一入口**：所有定时规则都由本模块的 `due()` 与
//! `desktop/background.rs::spawn_scheduler` 统一消费；禁止在业务代码里另写
//! `loop { sleep(..) }` 或独立定时器，避免同一时刻重复执行。

use crate::app::activity::store as travel_store;
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};

const KV_KEY: &str = "schedules";
/// 老配置（旅行按账号建任务）合并成按类型的一份，只做一次。
const MERGED_KV: &str = "schedule.merged_v2";
/// 额度刷新是后加的任务类型：老配置的 `schedules` 已落盘，seed 补不进去，单独做一次性补录。
const QUOTA_ADDED_KV: &str = "schedule.quota_added";
/// 凭据轮换同样后加：老配置要靠一次性补录拿到它，但默认停用——
/// 它会关客户端并改写本机登录态，不能在用户不知情时自动跑。
const ROTATION_ADDED_KV: &str = "schedule.rotation_added";
/// ZCode 额度刷新也是后加的任务类型：同样靠一次性补录进老配置，默认启用（只读额度，不改任何登录态）。
const ZCODE_QUOTA_ADDED_KV: &str = "schedule.zcode_quota_added";
/// kv 的单次写入原子，但读改写不是；偏好联动与调度标记必须串行，避免互相覆盖。
static CONFIG_LOCK: Mutex<()> = Mutex::new(());
static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// 启动型任务用它区分「上次运行时留下的记录」和「本次启动已经跑过」。
static PROCESS_START: OnceLock<DateTime<Local>> = OnceLock::new();

fn process_start() -> &'static DateTime<Local> {
    PROCESS_START.get_or_init(Local::now)
}

pub async fn changed() {
    CHANGED.notified().await;
}

/// 配置被外部改写（回滚快照）后唤醒调度循环：不唤醒就要等下一次兜底轮询。
pub fn notify_changed() {
    CHANGED.notify_one();
}

/// 能定时的动作。一种动作对应一条任务，文案从任务注册表取。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleAction {
    /// 跑一轮签到（与「手动跑一轮」同一条链路）
    CheckinRound,
    /// 刷一轮余额/配额
    CreditsRound,
    /// 猫猫旅行：回来 → 领取 → 再派出（只处理打开自动旅行的账号）
    TravelRound,
    /// 账号状态刷新：云端校验凭据有效性 + 校正到期时间（不重扫入库）
    StatusRound,
    /// 资料库采集：按来源分页拉公开元数据（不绑账号）
    CatalogSync,
    /// 本机会话索引增量扫描
    SessionScan,
    /// iPod / ZCode 活动自动领取
    ZcodeClaim,
    /// ZCode 账号库的额度总览：逐账号读官方接口的套餐 / 模型用量并推事件
    ZcodeQuota,
    /// 启动时扫描本地客户端登录态并入库
    StartupScan,
    /// 令牌刷新：重扫客户端已续好的凭据并写回本地库
    TokenRefresh,
    /// 模型免费额度刷新：探测各 WorkBuddy 账号的两档模型额度并推事件
    QuotaRefresh,
    /// 批量凭据轮换：会关客户端并改写本机登录态，默认停用，只由用户显式开启
    RotationRound,
}

impl ScheduleAction {
    pub fn label(self) -> &'static str {
        crate::app::task_registry::action_label(self.as_str()).unwrap_or("未知任务")
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CheckinRound => "checkin_round",
            Self::CreditsRound => "credits_round",
            Self::TravelRound => "travel_round",
            Self::StatusRound => "status_round",
            Self::CatalogSync => "catalog_sync",
            Self::SessionScan => "session_scan",
            Self::ZcodeClaim => "zcode_claim",
            Self::ZcodeQuota => "zcode_quota",
            Self::StartupScan => "startup_scan",
            Self::TokenRefresh => "token_refresh",
            Self::QuotaRefresh => "quota_refresh",
            Self::RotationRound => "rotation_round",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::CheckinRound => "checkin",
            Self::CreditsRound => "credits",
            Self::TravelRound => "travel",
            Self::StatusRound => "status",
            Self::CatalogSync => "catalog",
            Self::SessionScan => "session",
            Self::ZcodeClaim => "zcode",
            Self::ZcodeQuota => "zcode_quota",
            Self::StartupScan => "startup",
            Self::TokenRefresh => "token",
            Self::QuotaRefresh => "quota",
            Self::RotationRound => "rotation",
        }
    }
}

/// 触发方式。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    /// 每天 `at`（`HH:mm`）触发一次
    Daily,
    /// 每隔 `minutes`（分钟，整小时用 `hours`）触发一次
    Every,
    /// 每次进程启动时触发一次（只在启动扫描这条任务上用）
    Startup,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub action: ScheduleAction,
    pub kind: RuleKind,
    /// `kind = daily` 时的触发时刻，`HH:mm`
    pub at: Option<String>,
    /// `kind = every` 时的间隔小时数
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub hours: Option<u32>,
    /// `kind = every` 时的间隔分钟数。与 `hours` 二选一，**分钟优先**：
    /// 积分/用量这种要跟得紧的任务按分钟配，签到这种一天一次仍按小时。
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    #[serde(default)]
    pub minutes: Option<u32>,
    pub enabled: bool,
    /// 上次真正跑起来的时刻（RFC3339）。`every` 用它推下一次，也用来判「今天跑过没」
    pub last_run: Option<String>,
    /// 旅行专用：下一次唤醒时刻（RFC3339）。
    ///
    /// 由上一轮状态里的「预计到站 + 5 分钟领取冗余」算出：到点直接去领，不再等固定间隔。
    /// 有它就按它唤醒，没有（待派出 / 今日上限 / 已领完）才回落到 `every` 规则。
    #[serde(default)]
    pub next_at: Option<String>,
    /// 首次间隔的固定锚点；与真实执行记录分开，升级旧规则时补齐。
    #[serde(default)]
    pub created_at: Option<String>,
}

impl Schedule {
    /// 规则的人话描述，界面与执行记录都用它，避免两处各拼一遍。
    pub fn rule_text(&self) -> String {
        match self.kind {
            RuleKind::Daily => {
                format!("每天 {}", self.at.clone().unwrap_or_else(|| "--:--".into()))
            }
            RuleKind::Every => match self.interval_minutes() {
                Some(m) if m >= 60 && m % 60 == 0 => format!("每 {} 小时", m / 60),
                Some(m) => format!("每 {m} 分钟"),
                None => "每隔 --".into(),
            },
            RuleKind::Startup => "启动时".into(),
        }
    }

    /// 间隔多少分钟。`minutes` 优先，没有才回落到 `hours`。
    fn interval_minutes(&self) -> Option<i64> {
        match (self.minutes, self.hours) {
            (Some(m), _) if m > 0 => Some(m as i64),
            (_, Some(h)) if h > 0 => Some(h as i64 * 60),
            _ => None,
        }
    }

    /// 下一次该跑的时刻（只用于展示「下次什么时候」）。停用 / 规则不合法一律 None。
    pub fn next_run(&self, now: DateTime<Local>) -> Option<DateTime<Local>> {
        if !self.enabled {
            return None;
        }
        match self.kind {
            RuleKind::Daily => {
                let slot = self.daily_slot(now)?;
                if slot > now {
                    Some(slot)
                } else {
                    Local
                        .from_local_datetime(
                            &(now.date_naive() + Duration::days(1)).and_time(slot.time()),
                        )
                        .single()
                }
            }
            RuleKind::Every => {
                if self.action == ScheduleAction::TravelRound {
                    if let Some(at) = self.wake_at() {
                        return Some(at);
                    }
                }
                Some(self.anchor(now) + Duration::minutes(self.interval_minutes()?))
            }
            // 启动型没有「下次」：下一次就是下一次开机。
            RuleKind::Startup => None,
        }
    }

    /// 平台状态给出的唤醒时刻（只有旅行任务会有）。
    fn wake_at(&self) -> Option<DateTime<Local>> {
        self.next_at
            .as_deref()
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .map(|at| at.with_timezone(&Local))
    }

    /// 现在该跑吗。
    ///
    /// **每天固定时刻带补跑**：过了点但今天还没跑过，就算 due。这个工具是托盘常驻、
    /// 但不保证 24 小时开机——只在 08:30 那一刻判一次，用户很可能整天都没签上。
    /// **启动型**：上次运行时刻早于本次进程启动就算 due（同一进程内只跑一次）。
    pub fn due(&self, now: DateTime<Local>) -> bool {
        if !self.enabled {
            return false;
        }
        match self.kind {
            RuleKind::Daily => match self.daily_slot(now) {
                Some(slot) => now >= slot && !self.ran_today(now),
                None => false,
            },
            RuleKind::Every => self.next_run(now).map(|at| at <= now).unwrap_or(false),
            RuleKind::Startup => self
                .last_run
                .as_deref()
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                .map(|at| at.with_timezone(&Local) < *process_start())
                .unwrap_or(true),
        }
    }

    /// 今天的触发时刻。
    fn daily_slot(&self, now: DateTime<Local>) -> Option<DateTime<Local>> {
        let at = NaiveTime::parse_from_str(self.at.as_deref()?, "%H:%M").ok()?;
        Local
            .from_local_datetime(&now.date_naive().and_time(at))
            .single()
    }

    fn anchor(&self, now: DateTime<Local>) -> DateTime<Local> {
        self.last_run
            .as_deref()
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .or_else(|| {
                self.created_at
                    .as_deref()
                    .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            })
            .map(|at| at.with_timezone(&Local))
            .unwrap_or(now)
    }

    /// 今天是否已经跑过（按本地日期比）。
    fn ran_today(&self, now: DateTime<Local>) -> bool {
        self.last_run
            .as_deref()
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .map(|at| at.with_timezone(&Local).date_naive() == now.date_naive())
            .unwrap_or(false)
    }

    /// 校验并补全。id 为空表示新建，由这里分配。
    fn normalize(mut self, now: DateTime<Local>) -> Result<Self> {
        self.name = self.name.trim().to_string();
        if self.name.is_empty() {
            self.name = self.action.label().to_string();
        }
        match self.kind {
            RuleKind::Daily => {
                let at = self.at.as_deref().unwrap_or("").trim().to_string();
                NaiveTime::parse_from_str(&at, "%H:%M").map_err(|_| {
                    AppError::new(ErrorKind::Invalid, "时刻要写成 HH:mm，例如 08:30")
                })?;
                self.at = Some(at);
                self.hours = None;
                self.minutes = None;
            }
            RuleKind::Every => {
                let minutes = match (
                    self.minutes.filter(|m| *m > 0),
                    self.hours.filter(|h| *h > 0),
                ) {
                    (Some(minutes), _) => minutes,
                    (None, Some(hours)) => hours.saturating_mul(60),
                    (None, None) => 0,
                };
                if minutes == 0 || minutes > 24 * 60 * 7 {
                    return Err(AppError::new(
                        ErrorKind::Invalid,
                        "间隔要在 1 分钟到 10080 分钟（7 天）之间",
                    ));
                }
                self.minutes = Some(minutes);
                self.hours = if minutes % 60 == 0 {
                    Some(minutes / 60)
                } else {
                    None
                };
                self.at = None;
            }
            RuleKind::Startup => {
                self.at = None;
                self.hours = None;
                self.minutes = None;
            }
        }
        if self.id.trim().is_empty() {
            self.id = format!("{}-{}", self.action.key(), now.format("%Y%m%d%H%M%S"));
        }
        if self.created_at.is_none() {
            self.created_at = Some(now.to_rfc3339());
        }
        // 用户改了规则就以规则为准：上一轮从平台状态推出来的唤醒时刻不再适用。
        self.next_at = None;
        Ok(self)
    }
}

/// 读取全部定时任务。首次读取写默认种子，老配置只做一次按类型合并。
pub fn list(db: &Db) -> Result<Vec<Schedule>> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    load(db, Local::now())
}

fn load(db: &Db, now: DateTime<Local>) -> Result<Vec<Schedule>> {
    let mut dirty = false;
    let mut list = match db.kv_get(KV_KEY)? {
        Some(text) => match serde_json::from_str::<Vec<Schedule>>(&text) {
            Ok(list) => list,
            Err(e) => {
                crate::app::log::log(
                    crate::app::log::Level::Warn,
                    "schedule",
                    format!("定时任务配置解析失败，已重置为默认：{e}"),
                );
                dirty = true;
                seed(now)
            }
        },
        None => {
            dirty = true;
            seed(now)
        }
    };
    for task in &mut list {
        if task.created_at.is_none() {
            task.created_at = Some(now.to_rfc3339());
            dirty = true;
        }
    }
    if db.kv_get(MERGED_KV)?.is_none() {
        dirty |= merge_account_tasks(&mut list, now);
        let _ = db.kv_set(MERGED_KV, "1");
    }
    if db.kv_get(QUOTA_ADDED_KV)?.is_none() {
        if !list.iter().any(|task| task.action == ScheduleAction::QuotaRefresh) {
            list.push(default_task(ScheduleAction::QuotaRefresh, now));
            dirty = true;
        }
        let _ = db.kv_set(QUOTA_ADDED_KV, "1");
    }
    if db.kv_get(ROTATION_ADDED_KV)?.is_none() {
        if !list.iter().any(|task| task.action == ScheduleAction::RotationRound) {
            list.push(default_task(ScheduleAction::RotationRound, now));
            dirty = true;
        }
        let _ = db.kv_set(ROTATION_ADDED_KV, "1");
    }
    if db.kv_get(ZCODE_QUOTA_ADDED_KV)?.is_none() {
        if !list.iter().any(|task| task.action == ScheduleAction::ZcodeQuota) {
            list.push(default_task(ScheduleAction::ZcodeQuota, now));
            dirty = true;
        }
        let _ = db.kv_set(ZCODE_QUOTA_ADDED_KV, "1");
    }
    if dirty {
        save_all(db, &list)?;
        CHANGED.notify_one();
    }
    Ok(list)
}

/// 老配置迁移：每条账号一条的旅行任务并为一条；会话 / 领奖 / 启动 / 令牌这些
/// 原先只存在于代码里的后台循环补成任务。用户已有的规则与停用状态原样保留。
fn merge_account_tasks(list: &mut Vec<Schedule>, now: DateTime<Local>) -> bool {
    let mut changed = false;
    let any_travel_enabled = list
        .iter()
        .any(|task| task.action == ScheduleAction::TravelRound && task.enabled);
    let mut seen_travel = false;
    for task in list.iter_mut() {
        if task.action != ScheduleAction::TravelRound {
            continue;
        }
        if seen_travel {
            continue;
        }
        seen_travel = true;
        task.id = "travel-round".into();
        task.name = ScheduleAction::TravelRound.label().into();
        // 老任务一旦有任意一个账号还在自动旅行，全局任务就得保持开；
        // 全部关掉才继承那条停用状态。
        if any_travel_enabled {
            task.enabled = true;
        }
    }
    // 第一条保留规则（时刻 / 间隔 / 停用状态），其余按账号拆的重复项直接移除。
    let before = list.len();
    let mut kept_travel = false;
    list.retain(|task| {
        if task.action != ScheduleAction::TravelRound {
            return true;
        }
        if kept_travel {
            false
        } else {
            kept_travel = true;
            true
        }
    });
    changed |= before != list.len();
    for action in [
        ScheduleAction::TravelRound,
        ScheduleAction::SessionScan,
        ScheduleAction::ZcodeClaim,
        ScheduleAction::StartupScan,
        ScheduleAction::TokenRefresh,
    ] {
        if !list.iter().any(|task| task.action == action) {
            list.push(default_task(action, now));
            changed = true;
        }
    }
    changed
}

/// 每种类型一条默认任务。时刻与节奏从 `config.toml [schedule]` / 原配置段取，
/// 与签到默认时刻同一口径：升级后不会偷偷改掉用户原来的后台节奏。
fn default_task(action: ScheduleAction, now: DateTime<Local>) -> Schedule {
    let cfg = crate::app::config::get();
    let schedule = cfg.schedule;
    let (kind, at, minutes, enabled) = match action {
        ScheduleAction::CheckinRound => (
            RuleKind::Daily,
            Some(config_at(&schedule.checkin_at, "08:30", "checkin_at")),
            None,
            schedule.checkin_enabled,
        ),
        ScheduleAction::CreditsRound => (RuleKind::Every, None, Some(30), false),
        ScheduleAction::TravelRound => (
            RuleKind::Every,
            None,
            Some(schedule.travel_interval_min.max(1)),
            true,
        ),
        ScheduleAction::StatusRound => (
            RuleKind::Daily,
            Some(config_at(&schedule.status_at, "09:00", "status_at")),
            None,
            true,
        ),
        ScheduleAction::CatalogSync => (
            RuleKind::Every,
            None,
            Some(cfg.catalog.sync_interval_min.clamp(30, 10_080) as u32),
            true,
        ),
        ScheduleAction::SessionScan => (
            RuleKind::Every,
            None,
            Some(cfg.sessions.scan_interval_min.max(1) as u32),
            true,
        ),
        ScheduleAction::ZcodeClaim => (
            RuleKind::Every,
            None,
            Some(cfg.activity.zcode_claim_min.max(1) as u32),
            cfg.activity.zcode_auto_claim,
        ),
        ScheduleAction::StartupScan => (
            RuleKind::Startup,
            None,
            None,
            cfg.accounts.scan_on_startup,
        ),
        ScheduleAction::TokenRefresh => (
            RuleKind::Daily,
            Some(config_at(
                &schedule.token_refresh_at,
                "10:00",
                "token_refresh_at",
            )),
            None,
            true,
        ),
        // 额度探测会真实发一次对话：默认 30 分钟一次，频率可在定时任务卡片里改。
        ScheduleAction::QuotaRefresh => (RuleKind::Every, None, Some(30), true),
        // 轮换会关客户端、改写登录态：默认停用，时刻只是用户开启后的起点。
        ScheduleAction::RotationRound => (RuleKind::Daily, Some("03:00".into()), None, false),
        // ZCode 额度是只读查询：默认 5 分钟一次，界面上「实时余额」靠它。
        ScheduleAction::ZcodeQuota => (RuleKind::Every, None, Some(5), true),
    };
    Schedule {
        id: action.key().to_string(),
        name: action.label().to_string(),
        action,
        kind,
        at,
        hours: minutes.filter(|m| m.is_multiple_of(60)).map(|m| m / 60),
        minutes,
        enabled,
        last_run: None,
        next_at: None,
        // 资料库采集原本启动后先跑一轮；锚点回拨一个间隔即可保留这个行为。
        created_at: if action == ScheduleAction::CatalogSync {
            Some((now - Duration::minutes(i64::from(minutes.unwrap_or(0)))).to_rfc3339())
        } else {
            Some(now.to_rfc3339())
        },
    }
}

/// 旅行参与开关只写偏好；定时任务已经是全局一条，不再随账号开关增删。
pub fn sync_travel_prefs(
    db: &Db,
    iid: &str,
    _name: &str,
    prefs: crate::app::activity::TravelPrefs,
) -> Result<crate::app::activity::TravelPrefs> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    travel_store::set(db, iid, prefs)
}

/// 配置里的时刻必须是 `HH:mm`：写错了回落并留一条日志，
/// 不让一个笔误把整份默认任务弄坏（缺一条任务比整个调度停摆好排查）。
fn config_at(value: &str, fallback: &str, field: &str) -> String {
    let text = value.trim();
    if NaiveTime::parse_from_str(text, "%H:%M").is_ok() {
        return text.to_string();
    }
    crate::app::log::log(
        crate::app::log::Level::Warn,
        "schedule",
        format!("配置 schedule.{field} 不是 HH:mm（{text}），已回落为 {fallback}"),
    );
    fallback.to_string()
}

/// 全新配置：每种类型一条，不多不少。
fn seed(now: DateTime<Local>) -> Vec<Schedule> {
    [
        ScheduleAction::CheckinRound,
        ScheduleAction::CreditsRound,
        ScheduleAction::TravelRound,
        ScheduleAction::StatusRound,
        ScheduleAction::CatalogSync,
        ScheduleAction::SessionScan,
        ScheduleAction::ZcodeClaim,
        ScheduleAction::StartupScan,
        ScheduleAction::TokenRefresh,
        ScheduleAction::QuotaRefresh,
        ScheduleAction::RotationRound,
        ScheduleAction::ZcodeQuota,
    ]
    .into_iter()
    .map(|action| default_task(action, now))
    .collect()
}

fn save_all(db: &Db, list: &[Schedule]) -> Result<()> {
    let text = serde_json::to_string(list)
        .map_err(|e| AppError::new(ErrorKind::Invalid, format!("序列化定时任务失败：{e}")))?;
    // 写前留一份：定时任务改错了只能靠这个回滚（设置页「配置历史」）
    crate::app::config_history::capture(db, KV_KEY, Some(&text))?;
    db.kv_set(KV_KEY, &text)
}

/// 新建或更新一条（按 id 覆盖）。规则校验（时刻格式、间隔范围）在后端做。
pub fn save(db: &Db, input: Schedule) -> Result<Schedule> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let now = Local::now();
    let mut list = load(db, now)?;
    let mut input = input;
    if let Some(existing) = list.iter().find(|s| s.id == input.id) {
        input.last_run = existing.last_run.clone();
        input.created_at = existing.created_at.clone();
    } else {
        input.last_run = None;
        input.created_at = Some(now.to_rfc3339());
    }
    let schedule = input.normalize(now)?;
    match list.iter_mut().find(|item| item.id == schedule.id) {
        Some(existing) => *existing = schedule.clone(),
        None => list.push(schedule.clone()),
    }
    save_all(db, &list)?;
    CHANGED.notify_one();
    crate::app::log::log(
        crate::app::log::Level::Info,
        "schedule",
        format!(
            "定时任务已保存：{} · {}",
            schedule.name,
            schedule.rule_text()
        ),
    );
    Ok(schedule)
}

pub fn delete(db: &Db, id: &str) -> Result<()> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = load(db, Local::now())?;
    let Some(index) = list.iter().position(|item| item.id == id) else {
        return Err(AppError::new(ErrorKind::Invalid, "这条定时任务不存在"));
    };
    let removed = list.remove(index);
    save_all(db, &list)?;
    CHANGED.notify_one();
    crate::app::log::log(
        crate::app::log::Level::Info,
        "schedule",
        format!("定时任务已删除：{}", removed.name),
    );
    Ok(())
}

/// 记一次「已经跑起来了」。**必须在真正执行之前写**：执行可能几十秒，
/// 期间下一跳如果再判一次 due，同一分钟会被触发两次。
pub fn mark_ran(db: &Db, id: &str) -> Result<Option<Schedule>> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let result = mark(db, id, Local::now(), false)?;
    CHANGED.notify_one();
    Ok(result)
}

/// 记下「这一跳什么时候再来」——只对旅行任务生效。
pub fn set_travel_wake(db: &Db, id: &str, at_ms: Option<i64>) -> Result<()> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let now = Local::now();
    let mut list = load(db, now)?;
    let Some(item) = list.iter_mut().find(|item| item.id == id) else {
        return Ok(());
    };
    if item.action != ScheduleAction::TravelRound {
        return Ok(());
    }
    let next = at_ms.and_then(|ms| {
        DateTime::from_timestamp_millis(ms).map(|at| at.with_timezone(&Local).to_rfc3339())
    });
    if item.next_at == next {
        return Ok(());
    }
    item.next_at = next;
    save_all(db, &list)?;
    CHANGED.notify_one();
    Ok(())
}

/// 不能执行睡眠前的快照：在同一读改写锁内重新检查开关、时间并记执行时刻。
pub fn take_due(db: &Db, id: &str, now: DateTime<Local>) -> Result<Option<Schedule>> {
    let _guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    mark(db, id, now, true)
}

fn mark(db: &Db, id: &str, now: DateTime<Local>, only_due: bool) -> Result<Option<Schedule>> {
    let mut list = load(db, now)?;
    let Some(item) = list.iter_mut().find(|item| item.id == id) else {
        return Ok(None);
    };
    if only_due && !item.due(now) {
        return Ok(None);
    }
    item.last_run = Some(now.to_rfc3339());
    let snapshot = item.clone();
    save_all(db, &list)?;
    Ok(Some(snapshot))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn daily(action: ScheduleAction, at: &str) -> Schedule {
        Schedule {
            id: action.key().to_string(),
            name: action.label().to_string(),
            action,
            created_at: None,
            kind: RuleKind::Daily,
            at: Some(at.into()),
            hours: None,
            minutes: None,
            enabled: true,
            last_run: None,
            next_at: None,
        }
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    #[test]
    fn daily_next_run_rolls_to_tomorrow() {
        let now = at(2026, 11, 4, 7, 0);
        assert_eq!(
            daily(ScheduleAction::CheckinRound, "08:30").next_run(now),
            Some(at(2026, 11, 4, 8, 30))
        );
        let now = at(2026, 11, 4, 9, 0);
        assert_eq!(
            daily(ScheduleAction::CheckinRound, "08:30").next_run(now),
            Some(at(2026, 11, 5, 8, 30))
        );
    }

    #[test]
    fn every_uses_last_run_as_anchor() {
        let mut task = daily(ScheduleAction::CreditsRound, "08:30");
        task.kind = RuleKind::Every;
        task.minutes = Some(120);
        task.hours = Some(2);
        task.at = None;
        let now = at(2026, 11, 4, 10, 0);
        assert_eq!(task.next_run(now), Some(at(2026, 11, 4, 12, 0)));
        assert!(!task.due(now));
        task.last_run = Some(at(2026, 11, 4, 9, 0).to_rfc3339());
        assert_eq!(task.next_run(now), Some(at(2026, 11, 4, 11, 0)));
        assert!(task.due(at(2026, 11, 4, 11, 0)));
        assert_eq!(task.rule_text(), "每 2 小时");
    }

    #[test]
    fn startup_is_due_once_per_process() {
        let mut task = daily(ScheduleAction::StartupScan, "00:00");
        task.kind = RuleKind::Startup;
        task.at = None;
        assert_eq!(task.rule_text(), "启动时");
        assert_eq!(task.next_run(Local::now()), None);
        assert!(task.due(*process_start()));
        // 本次启动已经跑过：同一进程里不再 due
        task.last_run = Some(Local::now().to_rfc3339());
        assert!(!task.due(Local::now()));
        // 上次运行时刻早于本次启动：开机后补跑
        task.last_run = Some((*process_start() - Duration::hours(1)).to_rfc3339());
        assert!(task.due(Local::now()));
    }

    #[test]
    fn daily_catches_up_once_per_day() {
        let now = at(2026, 11, 4, 21, 0);
        let mut task = daily(ScheduleAction::CheckinRound, "08:30");
        assert!(task.due(now));
        task.last_run = Some(at(2026, 11, 4, 8, 31).to_rfc3339());
        assert!(!task.due(now));
        task.last_run = Some(at(2026, 11, 3, 8, 31).to_rfc3339());
        assert!(task.due(now));
        assert_eq!(task.next_run(now), Some(at(2026, 11, 5, 8, 30)));
    }

    #[test]
    fn disabled_is_never_due() {
        let mut task = daily(ScheduleAction::CheckinRound, "00:00");
        task.enabled = false;
        assert!(task.next_run(at(2026, 11, 4, 12, 0)).is_none());
        assert!(!task.due(at(2026, 11, 4, 12, 0)));
    }

    #[test]
    fn normalize_rejects_bad_rules_and_drops_other_fields() {
        assert!(daily(ScheduleAction::CheckinRound, "8点半")
            .normalize(at(2026, 11, 4, 10, 0))
            .is_err());

        let mut task = daily(ScheduleAction::CheckinRound, "08:30");
        task.id = String::new();
        task.name = "  ".into();
        task.hours = Some(5);
        let out = task.normalize(at(2026, 11, 4, 10, 0)).unwrap();
        assert!(out.id.starts_with("checkin-"));
        assert_eq!(out.name, "签到轮询");
        assert_eq!(out.hours, None);

        let mut startup = daily(ScheduleAction::StartupScan, "08:30");
        startup.kind = RuleKind::Startup;
        let out = startup.normalize(at(2026, 11, 4, 10, 0)).unwrap();
        assert_eq!(out.at, None);
        assert_eq!(out.minutes, None);
    }

    #[test]
    fn seed_has_one_task_per_type() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let tasks = list(&db).unwrap();
        assert_eq!(tasks.len(), 12);
        let mut actions: Vec<_> = tasks.iter().map(|task| task.action).collect();
        actions.sort_by_key(|action| action.as_str());
        let mut expected = vec![
            ScheduleAction::CheckinRound,
            ScheduleAction::CreditsRound,
            ScheduleAction::TravelRound,
            ScheduleAction::StatusRound,
            ScheduleAction::CatalogSync,
            ScheduleAction::SessionScan,
            ScheduleAction::ZcodeClaim,
            ScheduleAction::ZcodeQuota,
            ScheduleAction::StartupScan,
            ScheduleAction::TokenRefresh,
            ScheduleAction::QuotaRefresh,
            ScheduleAction::RotationRound,
        ];
        expected.sort_by_key(|action| action.as_str());
        assert_eq!(actions, expected);
        assert_eq!(list(&db).unwrap().len(), 12, "反复读取不能重复补任务");
    }

    #[test]
    fn zcode_quota_seed_defaults_to_5_minutes_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let task = list(&db)
            .unwrap()
            .into_iter()
            .find(|task| task.action == ScheduleAction::ZcodeQuota)
            .unwrap();
        assert_eq!(task.kind, RuleKind::Every);
        assert_eq!(task.minutes, Some(5));
        assert!(task.enabled);
        assert_eq!(task.id, "zcode_quota");
        assert_eq!(task.name, "ZCode 额度刷新");
        assert_eq!(task.rule_text(), "每 5 分钟");
        // 与自动领取是两条任务：id 不能撞（领取那条是 `zcode`）
        assert_ne!(task.id, ScheduleAction::ZcodeClaim.key());
    }

    #[test]
    fn quota_refresh_seed_defaults_to_30_minutes_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let task = list(&db)
            .unwrap()
            .into_iter()
            .find(|task| task.action == ScheduleAction::QuotaRefresh)
            .unwrap();
        assert_eq!(task.kind, RuleKind::Every);
        assert_eq!(task.minutes, Some(30));
        assert!(task.enabled);
        assert_eq!(task.id, "quota");
        assert_eq!(task.name, "额度刷新");
        assert_eq!(task.rule_text(), "每 30 分钟");
    }

    #[test]
    fn quota_refresh_action_names_are_stable() {
        let action = ScheduleAction::QuotaRefresh;
        assert_eq!(action.as_str(), "quota_refresh");
        assert_eq!(action.key(), "quota");
        assert_eq!(action.label(), "额度刷新");
        assert_eq!(crate::app::task_registry::action_label(action.as_str()), Some("额度刷新"));
    }

    #[test]
    fn legacy_config_gets_quota_refresh_task_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        db.kv_set(MERGED_KV, "1").unwrap();
        save_all(&db, &[daily(ScheduleAction::StatusRound, "09:00")]).unwrap();
        // 老配置没有额度刷新：一次性补录，且默认 30 分钟、启用
        let tasks = list(&db).unwrap();
        assert_eq!(tasks.len(), 4);
        let quota = tasks
            .iter()
            .find(|task| task.action == ScheduleAction::QuotaRefresh)
            .unwrap();
        assert_eq!(quota.minutes, Some(30));
        assert!(quota.enabled);
        // ZCode 额度刷新同样补录：默认 5 分钟、启用
        let zcode_quota = tasks
            .iter()
            .find(|task| task.action == ScheduleAction::ZcodeQuota)
            .unwrap();
        assert_eq!(zcode_quota.minutes, Some(5));
        assert!(zcode_quota.enabled);
        // 轮换同样补录，但必须默认停用：它会关客户端、改写登录态
        let rotation = tasks
            .iter()
            .find(|task| task.action == ScheduleAction::RotationRound)
            .unwrap();
        assert!(!rotation.enabled);
        // 补录只做一次，用户之后删掉就保持删掉
        delete(&db, &quota.id).unwrap();
        delete(&db, &zcode_quota.id).unwrap();
        assert_eq!(list(&db).unwrap().len(), 2);
    }

    /// 老库里每个账号一条旅行任务，合并后只剩一条；用户改过的规则不丢。
    #[test]
    fn legacy_account_travel_tasks_merge_into_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let now = at(2026, 11, 4, 10, 0);
        let mut first = default_task(ScheduleAction::TravelRound, now);
        first.id = "travel-account:workbuddy:u1".into();
        first.minutes = Some(90);
        first.hours = None;
        first.enabled = false;
        let mut second = first.clone();
        second.id = "travel-account:workbuddy:u2".into();
        second.enabled = true;
        save_all(&db, &[first, second]).unwrap();

        let tasks = list(&db).unwrap();
        let travel: Vec<_> = tasks
            .iter()
            .filter(|task| task.action == ScheduleAction::TravelRound)
            .collect();
        assert_eq!(travel.len(), 1, "按账号拆开的任务必须并为一条");
        assert_eq!(travel[0].id, "travel-round");
        assert_eq!(travel[0].minutes, Some(90), "用户改过的间隔要保留");
        assert!(travel[0].enabled, "还有一个账号在旅行就不能整条停用");
        // 迁移只补新类型（旅行 / 会话 / 领奖 / 启动 / 令牌 / 额度刷新 / 凭据轮换 / ZCode 额度），
        // 老配置里没有的签到 / 积分 / 状态 / 资料库不擅自补回——用户可能删过。
        assert_eq!(tasks.len(), 8, "只补新增类型，不复活用户删掉的老任务");
        assert_eq!(list(&db).unwrap().len(), 8, "合并只做一次");
    }

    #[test]
    fn travel_prefs_do_not_create_or_delete_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let before = list(&db).unwrap();
        let prefs = crate::app::activity::TravelPrefs {
            enabled: true,
            location_id: Some(1),
        };
        sync_travel_prefs(&db, "workbuddy:u1", "账号一", prefs.clone()).unwrap();
        let after = list(&db).unwrap();
        assert_eq!(before, after, "旅行参与开关只写偏好，不动任务表");
        assert_eq!(
            travel_store::prefs_of(&db, "workbuddy:u1").enabled,
            prefs.enabled
        );
    }

    #[test]
    fn delete_only_removes_the_named_task() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let task = list(&db)
            .unwrap()
            .into_iter()
            .find(|task| task.action == ScheduleAction::TokenRefresh)
            .unwrap();
        delete(&db, &task.id).unwrap();
        assert!(!list(&db)
            .unwrap()
            .iter()
            .any(|item| item.action == ScheduleAction::TokenRefresh));
        assert!(list(&db).unwrap().len() == 11);
    }

    #[test]
    fn every_first_deadline_does_not_drift() {
        let created = at(2026, 11, 4, 10, 0);
        let mut value = serde_json::to_value(daily(ScheduleAction::SessionScan, "08:30")).unwrap();
        value["kind"] = "every".into();
        value["at"] = serde_json::Value::Null;
        value["hours"] = 1.into();
        value["created_at"] = created.to_rfc3339().into();
        let task: Schedule = serde_json::from_value(value).unwrap();
        assert!(!task.due(created + Duration::minutes(59)));
        assert!(task.due(created + Duration::hours(1)));
    }

    #[test]
    fn take_due_rechecks_disabled_rescheduled_and_deleted_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let mut task = list(&db)
            .unwrap()
            .into_iter()
            .find(|task| task.action == ScheduleAction::StatusRound)
            .unwrap();
        task.at = Some("00:00".into());
        save(&db, task.clone()).unwrap();
        let now = at(2026, 11, 4, 12, 0);
        assert!(task.due(now));
        task.enabled = false;
        save(&db, task.clone()).unwrap();
        assert!(take_due(&db, &task.id, now).unwrap().is_none());
        task.enabled = true;
        task.at = Some("23:30".into());
        save(&db, task.clone()).unwrap();
        assert!(take_due(&db, &task.id, now).unwrap().is_none());
        task.at = Some("00:00".into());
        save(&db, task.clone()).unwrap();
        assert!(take_due(&db, &task.id, now).unwrap().is_some());
        assert!(
            take_due(&db, &task.id, now).unwrap().is_none(),
            "同一轮不得重复取出"
        );
        delete(&db, &task.id).unwrap();
        assert!(take_due(&db, &task.id, now).unwrap().is_none());
    }

    #[test]
    fn travel_wake_only_applies_to_travel() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let checkin = list(&db)
            .unwrap()
            .into_iter()
            .find(|task| task.action == ScheduleAction::CheckinRound)
            .unwrap();
        set_travel_wake(&db, &checkin.id, Some(at(2026, 11, 4, 11, 30).timestamp_millis()))
            .unwrap();
        let stored = list(&db)
            .unwrap()
            .into_iter()
            .find(|task| task.id == checkin.id)
            .unwrap();
        assert_eq!(stored.next_at, None);
    }

    #[test]
    fn invalid_configured_time_falls_back() {
        assert_eq!(config_at("07:05", "08:30", "checkin_at"), "07:05");
        assert_eq!(config_at(" 07:05 ", "08:30", "checkin_at"), "07:05");
        assert_eq!(config_at("25:99", "08:30", "checkin_at"), "08:30");
        assert_eq!(config_at("", "09:00", "status_at"), "09:00");
    }
}
