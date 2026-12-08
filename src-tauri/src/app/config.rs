//! 应用配置：`data/config.toml` 是全局配置的唯一真源。
//!
//! 两条调整通道，一个存储：
//! - **改文件**：启动时加载一次，改完重启生效；
//! - **设置界面**：`config_set` 更新内存并写回文件，立即生效（文件注释会被重写掉）。
//!
//! 代码里不再散落硬编码的阈值/间隔；确实无法配置化的（平台端点、协议常量）
//! 在使用处注释说明。kv 配置键（checkin.max_concurrent 等）在首次
//! 生成配置文件时迁移进来并删除，用户调过的值不丢。

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::{fsx, paths};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::RwLock;

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatalogConfig {
    pub enabled: bool,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub sync_interval_min: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub detail_interval_hours: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub full_check_days: u64,
    /// 最新更新热刷新间隔（分钟）。0 = 关闭热刷新；国内源轻页面增量，SSE 推送自动刷新
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub hot_interval_min: u64,
    /// 热刷新单源页预算（小预算让 B站 只拉时间线、其余源只拉首页/推荐页）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub hot_max_pages: u32,
    pub history_days: u32,
    pub future_days: u32,
    pub max_pages_per_job: u32,
    pub retry_count: u32,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub retry_delay_ms: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub request_gap_ms: u64,
    pub countries: Vec<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub source_timeout_secs: u64,
}

impl Default for CatalogConfig {
    fn default() -> Self {
        Self {
            enabled: true, sync_interval_min: 180, detail_interval_hours: 24,
            full_check_days: 7, hot_interval_min: 15, hot_max_pages: 6,
            history_days: 7, future_days: 7,
            max_pages_per_job: 128, retry_count: 2, retry_delay_ms: 1500,
            request_gap_ms: 700, source_timeout_secs: 600,
            countries: ["CN", "JP", "KR", "US", "GB", "TH", "HK", "TW", "FR", "DE", "ES", "IT", "AU", "CA"]
                .into_iter().map(str::to_string).collect(),
        }
    }
}

/// 平台功能开关的用户覆盖：`[features.<平台键>] <功能键> = false`。
///
/// 只存用户改过的那几格——没写的一律跟随 `app::capability` 的能力表（能做就显示）。
/// 用嵌套 map 而不是给每个功能加字段：加一个开关不必动配置结构与旧文件。
pub type FeatureOverrides = BTreeMap<String, BTreeMap<String, bool>>;

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckinConfig {
    /// 批量签到/诊断的并发上限（实际执行时收敛到 1..=6）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub max_concurrent: usize,
    /// 账号之间的间隔毫秒（实际执行时上限 60000）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub gap_ms: u64,
}

/// 代理模式：系统代理（默认，跟随「Internet 选项」）/ 直连（不使用任何代理）。
///
/// 直连不只是不挂系统代理：还要 `.no_proxy()` 屏蔽 HTTP_PROXY / HTTPS_PROXY /
/// ALL_PROXY 环境变量，否则「直连」会被环境变量悄悄带回代理。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    System,
    Direct,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// 单次平台请求的超时秒数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub timeout_secs: u64,
    /// 只读 GET 失败后的重试次数（POST 永不重试：签到重放等于重复领取）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub get_retry: u32,
    /// 代理模式：`system` = 走系统代理（默认）；`direct` = 直连不使用任何代理
    pub proxy_mode: ProxyMode,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityConfig {
    /// 每个账号保留的本机旅行记录条数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub travel_events_limit: usize,
    /// ZCode 活动自动领取（领取要开浏览器过验证码，缺省关）
    pub zcode_auto_claim: bool,
    /// ZCode 活动自动领取的探测间隔分钟
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub zcode_claim_min: u64,
}

/// 本机会话索引的扫描节奏。放在配置而不是写死 5 分钟：
/// 客户端会话多、磁盘慢的机器可以调大，想更快看到新会话可以调小。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionsConfig {
    /// 会话索引增量扫描的间隔分钟
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub scan_interval_min: u64,
}

/// 定时任务的**默认种子**。只在「还没有任何定时任务配置」时读一次，
/// 之后以设置页里的实际规则为准（用户改过就按用户的）。
///
/// 放配置文件而不是写在 `schedule::seed()` 里：默认几点签到、默认开不开，
/// 属于「应用怎么跑」，要和签到并发、超时一样能在 `data/config.toml` 里解释清楚。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScheduleConfig {
    /// 「每日签到」默认时刻（HH:mm）
    pub checkin_at: String,
    /// 首次生成时是否带上「每日签到」这条任务；关掉 = 只建状态刷新与资料库采集
    pub checkin_enabled: bool,
    /// 「每日状态刷新」默认时刻（HH:mm），与签到错开
    pub status_at: String,
    /// 「令牌刷新」（重扫客户端凭据）默认时刻（HH:mm），与状态刷新错开
    pub token_refresh_at: String,
    /// 「猫猫旅行」默认探测间隔分钟
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub travel_interval_min: u32,
}

/// 点主窗口关闭按钮时的行为。存配置文件而不是 kv：它是运行行为，
/// 和签到并发、超时一样属于「应用怎么跑」，改完要能被 `data/config.toml` 解释。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseAction {
    /// 收进系统托盘，进程常驻（定时任务继续跑）
    #[default]
    Tray,
    /// 直接退出进程
    Exit,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub close_action: CloseAction,
    /// 开机自启启动时自动收进托盘（不弹主窗口），定时任务照常跑
    pub start_minimized: bool,
}

/// 账号库的来源策略。状态与凭据的真源已经是云端（见 `accounts::cloud`），
/// 这里只管「启动时要不要顺手扫一遍本地客户端把新账号捞进来」。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountsConfig {
    /// 启动时扫描本地客户端登录态并入库（关掉 = 只用浏览器登录添加账号）
    pub scan_on_startup: bool,
    /// 切换账号后恢复会话失败时的后台重试次数
    pub session_restore_retries: u32,
    /// 每次重试的退避秒数；长度不足时最后一次间隔重复使用
    pub session_restore_backoff_secs: Vec<u64>,
}

/// CodeBuddy 系两个客户端的数据目录覆盖。
///
/// 两个客户端的登录态分别落在各自软件的缺省数据目录里；用户改过安装/配置目录时
/// （IDE 改了 user-data-dir、JetBrains 改了 idea.config.path），检测「有没有装」与
/// 切换写盘都会找错地方。这里给一条自定义通道，留空 = 用缺省位置。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CodebuddyConfig {
    /// CodeBuddy IDE 数据目录（缺省 `%APPDATA%\CodeBuddy CN`）；留空用缺省
    pub ide_dir: String,
    /// JetBrains 配置目录（缺省 `%APPDATA%\JetBrains`，插件与 secret-storage.xml 所在）；留空用缺省
    pub idea_dir: String,
}

/// 订单归集：抓取节奏、超时与登录二维码的参数。
///
/// 全部集中在这里，适配器与抓取编排不写死数字——平台改版或风控收紧时，
/// 用户能在设置里调慢/调长，不用等一次发版。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrdersConfig {
    /// 京东「全部年份」追溯的年数（含今年）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub years: u32,
    /// 翻页之间的间隔毫秒
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub page_delay_ms: u64,
    /// 单次接口请求超时秒数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub request_timeout_secs: u64,
    /// 页面脚本（签名 / SDK 调用）超时秒数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub page_timeout_secs: u64,
    /// 单平台安全页数上限
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub max_pages: u32,
    /// 等页面签名器 / SDK 就绪的时限秒数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub session_ready_timeout_secs: u64,
    /// 二维码有效期秒数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub qr_ttl_secs: u64,
    /// 登录状态轮询间隔毫秒
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub poll_interval_ms: u64,
    /// 拼多多每页条数
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub page_size: u32,
}

impl Default for OrdersConfig {
    fn default() -> Self {
        // 与 Reflow 实测参数一致：600ms 间隔不会触发风控，30s 足够等 SPA 挂出签名器
        Self {
            years: 5,
            page_delay_ms: 600,
            request_timeout_secs: 20,
            page_timeout_secs: 30,
            max_pages: 200,
            session_ready_timeout_secs: 30,
            qr_ttl_secs: 150,
            poll_interval_ms: 2000,
            page_size: 30,
        }
    }
}

/// 技能 / MCP 的变更检测参数。
///
/// 轮询间隔决定「别的客户端或手工改了技能目录、MCP 配置」多久能被界面看到。
/// 调小更及时但更费 IO（每轮要对技能库与各平台目录做一遍元数据 stat），
/// 0 = 关闭实时检测，只在启动时同步一次。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HubConfig {
    /// 变更检测的轮询间隔秒数（0-60，0 = 仅启动时同步）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub watch_interval_secs: u64,
}

impl Default for HubConfig {
    fn default() -> Self {
        // 3 秒：约 4000 个文件只 stat 元数据，实测一轮几十毫秒，改动基本「立刻」可见
        Self {
            watch_interval_secs: 3,
        }
    }
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    #[serde(default)]
    pub checkin: CheckinConfig,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub catalog: CatalogConfig,
    #[serde(default)]
    pub sessions: SessionsConfig,
    #[serde(default)]
    pub schedule: ScheduleConfig,
    #[serde(default)]
    pub activity: ActivityConfig,
    #[serde(default)]
    pub accounts: AccountsConfig,
    #[serde(default)]
    pub codebuddy: CodebuddyConfig,
    /// 技能 / MCP 变更检测
    #[serde(default)]
    pub hub: HubConfig,
    /// 订单归集：抓取节奏与登录参数
    #[serde(default)]
    pub orders: OrdersConfig,
    #[serde(default)]
    pub window: WindowConfig,
    /// 平台功能开关（设置 → 常规 → 各软件功能）：界面显示什么由用户定，不写死在页面里
    #[serde(default)]
    pub features: FeatureOverrides,
}

impl Default for WindowConfig {
    fn default() -> Self {
        // 默认收托盘：定时签到靠常驻进程跑，一关就退等于把自动签到关掉
        Self {
            close_action: CloseAction::Tray,
            start_minimized: false,
        }
    }
}

impl Default for CheckinConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 3,
            gap_ms: 0,
        }
    }
}
impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            timeout_secs: 15,
            get_retry: 1,
            proxy_mode: ProxyMode::System,
        }
    }
}
impl Default for SessionsConfig {
    fn default() -> Self {
        Self {
            scan_interval_min: 5,
        }
    }
}
impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            // 沿用升级前写死的时刻，老用户不该因为一次升级就「签到突然不跑了」
            checkin_at: "08:30".into(),
            checkin_enabled: true,
            // 与签到错开：两者都要读账号库，挤在同一分钟只是白排一次队列
            status_at: "09:00".into(),
            token_refresh_at: "10:00".into(),
            travel_interval_min: 60,
        }
    }
}
impl Default for ActivityConfig {
    fn default() -> Self {
        Self {
            travel_events_limit: 50,
            zcode_auto_claim: false,
            zcode_claim_min: 15,
        }
    }
}
impl Default for AccountsConfig {
    fn default() -> Self {
        // 缺省保持现状：老用户升级后账号列表不会突然空掉。
        // 想彻底只走浏览器登录的人在设置里关掉即可。
        Self {
            scan_on_startup: true,
            session_restore_retries: 5,
            session_restore_backoff_secs: vec![1, 2, 4, 8, 16],
        }
    }
}

/// 文件头说明：字段级注释写在首次生成的模板里，设置界面保存后会重写正文，
/// 这段头一直保留，说明两条调整通道的规则。
const HEADER: &str = r#"
# AI Manager 应用配置（data/config.toml）
#
# - 改这个文件后重启软件生效；
# - 设置界面的「配置」区改完立即生效，同时会写回本文件（字段注释会被去掉）；
# - 缺字段一律用内置默认值，删掉某行等于恢复默认。
#
"#;

/// 首次生成用的带注释模板：值 = 内置默认。之后以文件实际内容为准。
const TEMPLATE: &str = r#"
[checkin]
# 批量签到/诊断的并发上限（1-6）
max_concurrent = 3
# 账号之间的间隔毫秒（0-60000）
gap_ms = 0

[network]
# 单次平台请求的超时秒数；走代理调慢链路时可以调大
timeout_secs = 15
# 只读 GET 失败后的重试次数（POST 永不重试）
get_retry = 1
# 代理模式：system = 走系统代理（默认）；direct = 直连，忽略系统代理与环境变量代理
proxy_mode = "system"

[catalog]
enabled = true
sync_interval_min = 180
detail_interval_hours = 24
full_check_days = 7
# 最新更新热刷新间隔（分钟），0 = 关闭；只拉国内源最轻页面并推送页面刷新
hot_interval_min = 15
# 热刷新单源页预算（小预算 = 只拉时间线/首页/推荐页）
hot_max_pages = 6
history_days = 7
future_days = 7
max_pages_per_job = 128
retry_count = 2
retry_delay_ms = 1500
request_gap_ms = 700
countries = ["CN", "JP", "KR", "US", "GB", "TH", "HK", "TW", "FR", "DE", "ES", "IT", "AU", "CA"]
source_timeout_secs = 600

[sessions]
# 本机会话索引增量扫描的间隔分钟
scan_interval_min = 5

[schedule]
# 首次启动时生成的「每日签到」时刻（HH:mm）。之后以设置 → 自动任务里的规则为准。
checkin_at = "08:30"
# 是否生成「每日签到」这条默认任务；关掉 = 只建状态刷新与资料库采集。
# 注意：签到还要求账号在「账号任务」里打开签到开关，缺省不参与。
checkin_enabled = true
# 「每日状态刷新」默认时刻（HH:mm），与签到错开
status_at = "09:00"
# 「令牌刷新」（重扫客户端凭据）默认时刻（HH:mm）
token_refresh_at = "10:00"
# 「猫猫旅行」默认探测间隔分钟
travel_interval_min = 60

[activity]
# 每个账号保留的本机旅行记录条数
travel_events_limit = 50
# ZCode 活动自动领取（要开浏览器过验证码，缺省关）
zcode_auto_claim = false
# ZCode 自动领取的探测间隔分钟
zcode_claim_min = 15

[accounts]
# 启动时扫描本地客户端登录态并入库。
# 关掉 = 账号只从浏览器登录添加；已入库的账号、切换、云端校验都不受影响。
scan_on_startup = true

[codebuddy]
# CodeBuddy IDE 数据目录（缺省 %APPDATA%\CodeBuddy CN）；改了安装/数据目录才需要填。
ide_dir = ""
# JetBrains 配置目录（缺省 %APPDATA%\JetBrains，插件与 secret-storage.xml 所在）。
idea_dir = ""

[hub]
# 技能 / MCP 变更检测的轮询间隔秒数（0-60）。调小更及时、更费 IO；0 = 仅启动时同步一次。
watch_interval_secs = 3

[orders]
# 京东「全部年份」追溯的年数（含今年）
years = 5
# 翻页之间的间隔毫秒；平台风控收紧时调大
page_delay_ms = 600
# 单次接口请求超时秒数
request_timeout_secs = 20
# 页面脚本（签名 / SDK 调用）超时秒数
page_timeout_secs = 30
# 单平台安全页数上限
max_pages = 200
# 等页面签名器 / SDK 就绪的时限秒数
session_ready_timeout_secs = 30
# 二维码有效期秒数
qr_ttl_secs = 150
# 登录状态轮询间隔毫秒
poll_interval_ms = 2000
# 拼多多每页条数
page_size = 30

[window]
# 点关闭按钮：tray = 收进托盘继续常驻；exit = 直接退出
close_action = "tray"
# 开机自启启动时自动最小化到托盘（不弹主窗口）
start_minimized = false

[features]
# 各软件的功能开关（设置 → 常规 → 各软件功能）：显示签到 / 切换账号 / 恢复对话 / 猫猫旅行。
# 这里只记用户改过的格子；没写的跟随平台能力默认值（能做就显示）。
# 例：关掉 WorkBuddy 的「切换账号」入口：
# [features.workbuddy]
# switch = false
"#;

static CONFIG: RwLock<Option<AppConfig>> = RwLock::new(None);

/// 进程内当前配置。未初始化（单元测试）时给默认值，业务代码不用判空。
pub fn get() -> AppConfig {
    CONFIG
        .read()
        .ok()
        .and_then(|guard| guard.clone())
        .unwrap_or_default()
}

/// 更新内存并写回文件（设置界面通道）。文件写入失败也保留内存值：
/// 界面已经生效，落盘失败下次启动回到文件值，日志里有据可查。
pub fn store(config: AppConfig) -> Result<()> {
    *CONFIG
        .write()
        .map_err(|e| AppError::new(ErrorKind::Io, format!("配置锁损坏：{e}")))? =
        Some(config.clone());
    write_file(&config)
}

/// 启动时调用：加载 `data/config.toml`（缺文件先迁移旧 kv 键再落模板）。
/// 解析失败不崩：记日志、用默认值——一份坏配置不该挡住整个应用。
pub fn init(db: &crate::app::db::Db) -> AppConfig {
    let path = paths::data_dir().join("config.toml");
    let (config, existed) = match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<AppConfig>(&text) {
            Ok(config) => (config, true),
            Err(e) => {
                crate::app::log::log(
                    crate::app::log::Level::Warn,
                    "config",
                    format!(
                        "config.toml 解析失败（{}），已用默认值；修好文件后重启即可",
                        e
                    ),
                );
                (AppConfig::default(), true)
            }
        },
        Err(_) => {
            let config = migrate_from_kv(db);
            (config, false)
        }
    };
    if !existed {
        // 全新安装（值等于默认）才写带字段注释的模板；迁移过旧 kv 值的按实际值落盘
        if config == AppConfig::default() {
            let _ = fsx::write_atomic(&path, TEMPLATE.as_bytes());
        } else {
            let _ = write_file(&config);
        }
    }
    if let Ok(mut guard) = CONFIG.write() {
        *guard = Some(config.clone());
    }
    config
}

/// 旧 kv 配置键 → 配置对象（只在首次生成配置文件时执行一次），迁移完删掉旧键。
fn migrate_from_kv(db: &crate::app::db::Db) -> AppConfig {
    let kv_number = |key: &str| -> Option<i64> {
        db.kv_get(key)
            .ok()
            .flatten()
            .and_then(|text| text.trim().parse().ok())
    };
    let kv_bool = |key: &str| -> Option<bool> {
        db.kv_get(key)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str::<bool>(&text).ok())
    };
    let config = AppConfig {
        checkin: CheckinConfig {
            max_concurrent: kv_number("checkin.max_concurrent")
                .map(|v| v as usize)
                .unwrap_or(3),
            gap_ms: kv_number("checkin.gap_ms").map(|v| v as u64).unwrap_or(0),
        },
        activity: ActivityConfig {
            zcode_auto_claim: kv_bool("zcode_auto_claim").unwrap_or(false),
            ..ActivityConfig::default()
        },
        ..AppConfig::default()
    };
    for key in [
        "checkin.max_concurrent",
        "checkin.gap_ms",
        "zcode_auto_claim",
    ] {
        let _ = db.kv_delete(key);
    }
    config
}

fn write_file(config: &AppConfig) -> Result<()> {
    let path = paths::data_dir().join("config.toml");
    let body = toml::to_string_pretty(config)
        .map_err(|e| AppError::new(ErrorKind::Invalid, format!("配置序列化失败：{e}")))?;
    std::fs::create_dir_all(paths::data_dir())
        .map_err(|e| AppError::new(ErrorKind::Io, format!("创建数据目录失败：{e}")))?;
    fsx::write_atomic(&path, format!("{HEADER}{body}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let config: AppConfig = toml::from_str("[network]\ntimeout_secs = 42").unwrap();
        assert_eq!(config.network.timeout_secs, 42);
        assert_eq!(config.network.get_retry, 1, "缺字段应回默认");
        assert_eq!(config.checkin.max_concurrent, 3);
    }

    /// 代理模式的真值表：缺字段 = system，写了 direct 才能覆盖成直连。
    /// 这两句都是真业务断言（默认值 + 用户覆盖），不是恒真断言。
    #[test]
    fn proxy_mode_defaults_to_system_and_direct_overrides() {
        let missing: AppConfig = toml::from_str("[network]\ntimeout_secs = 42").unwrap();
        assert_eq!(missing.network.proxy_mode, ProxyMode::System);

        let direct: AppConfig = toml::from_str("[network]\nproxy_mode = \"direct\"").unwrap();
        assert_eq!(direct.network.proxy_mode, ProxyMode::Direct);
        assert_eq!(direct.network.timeout_secs, 15, "没写的字段仍回默认");
    }

    // 技能 / MCP 的轮询间隔：缺省 3 秒，配置文件可覆盖，0 = 仅启动时同步
    #[test]
    fn hub_watch_interval_defaults_and_overrides() {
        let config: AppConfig = toml::from_str("").unwrap();
        assert_eq!(config.hub.watch_interval_secs, 3);
        let config: AppConfig = toml::from_str("[hub]\nwatch_interval_secs = 10").unwrap();
        assert_eq!(config.hub.watch_interval_secs, 10);
        let config: AppConfig = toml::from_str("[hub]\nwatch_interval_secs = 0").unwrap();
        assert_eq!(config.hub.watch_interval_secs, 0, "0 表示关闭实时检测");
    }

    #[test]
    fn schedule_defaults_live_in_the_config_file() {
        let config: AppConfig = toml::from_str("").unwrap();
        assert_eq!(config.schedule.checkin_at, "08:30");
        assert!(config.schedule.checkin_enabled);
        assert_eq!(config.schedule.status_at, "09:00");

        // 用户改文件即生效，代码里不再有第二份时刻
        let config: AppConfig =
            toml::from_str("[schedule]\ncheckin_at = \"07:10\"\ncheckin_enabled = false").unwrap();
        assert_eq!(config.schedule.checkin_at, "07:10");
        assert!(!config.schedule.checkin_enabled);
        assert_eq!(config.schedule.status_at, "09:00", "没写的字段仍回默认");
    }

    #[test]
    fn broken_file_is_reported_not_defaults_silently() {
        // 解析失败要报错（调用方记日志降级），而不是静默吞成默认值
        assert!(toml::from_str::<AppConfig>("%%%不是toml%%%").is_err());
    }

    #[test]
    fn roundtrip_preserves_values() {
        let config = AppConfig {
            network: NetworkConfig {
                timeout_secs: 33,
                get_retry: 2,
                proxy_mode: ProxyMode::System,
            },
            ..AppConfig::default()
        };
        let text = toml::to_string_pretty(&config).unwrap();
        let parsed: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(parsed.network.timeout_secs, 33);
        assert_eq!(parsed.activity.travel_events_limit, 50);
    }

    #[test]
    fn feature_overrides_survive_a_roundtrip() {
        let config = AppConfig {
            features: BTreeMap::from([(
                "workbuddy".to_string(),
                BTreeMap::from([("switch".to_string(), false)]),
            )]),
            ..AppConfig::default()
        };
        let text = toml::to_string_pretty(&config).unwrap();
        let parsed: AppConfig = toml::from_str(&text).unwrap();
        assert!(!parsed.features["workbuddy"]["switch"]);
        // 只写了一格：同一平台的其他功能不能因此变成关
        assert_eq!(parsed.features["workbuddy"].len(), 1);
    }

    #[test]
    fn accounts_scan_switch_defaults_on_and_can_be_turned_off() {
        // 缺省开：老用户的账号列表不会因为升级变空
        let missing: AppConfig = toml::from_str("[network]\ntimeout_secs = 42").unwrap();
        assert!(missing.accounts.scan_on_startup);

        let off: AppConfig = toml::from_str("[accounts]\nscan_on_startup = false").unwrap();
        assert!(!off.accounts.scan_on_startup);
    }

    #[test]
    fn template_parses_and_matches_defaults() {
        let parsed: AppConfig = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(parsed, AppConfig::default(), "模板值必须与内置默认一致");
    }

    #[test]
    fn migrate_reads_legacy_kv_and_cleans_up() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = crate::app::db::Db::open_at(&dir.path().join("app.db")).unwrap();
        db.kv_set("checkin.max_concurrent", "5").unwrap();
        db.kv_set("zcode_auto_claim", "true").unwrap();

        let config = migrate_from_kv(&db);
        assert_eq!(config.checkin.max_concurrent, 5);
        assert!(config.activity.zcode_auto_claim);
        assert!(
            db.kv_get("checkin.max_concurrent").unwrap().is_none(),
            "迁移后旧键应删除"
        );
    }
}
