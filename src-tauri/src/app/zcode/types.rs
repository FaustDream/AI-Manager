//! ZCode 账号库对界面的载荷类型（ts-rs 生成 `src/lib/types/Zcode*.ts`）。
//!
//! 字段名与可空性是前后端契约：`cmd.ts` 的 `CmdReturn` 与界面已按这份形状取值，
//! 这里只负责让生成物与契约一致，不改名、不改可选性。

use crate::app::providers::zclaim::ClaimPlan;
use serde::{Deserialize, Deserializer, Serialize};

/// `used` / `percent_used` 读不到时序列化成 `null`（serde_json 对 NaN 的口径），类型上仍是 number；
/// 从 kv 读回时把 `null` 还原成 NaN，界面按「未知」处理。
fn number_or_nan<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(deserializer)?.unwrap_or(f64::NAN))
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ZcodeState {
    pub zcode_running: bool,
    /// ZCode 客户端里当前有登录
    pub live_logged_in: bool,
    /// 当前登录已在账号库里；false 且已登录 = 「未保存的登录」
    pub live_in_library: bool,
    /// 当前登录对应的账号库条目
    pub active_iid: Option<String>,
    /// 当前登录的显示名（取不到为 null）
    pub live_name: Option<String>,
    pub hot_switch: bool,
    pub auth_proxy_on: bool,
    pub auth_proxy_url: Option<String>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ZcodeSettings {
    /// 热切换：客户端运行中直接替换登录态、不重启（默认关）
    pub hot_switch: bool,
    /// 仅「添加账号」的登录窗口走代理；额度 / 领取 / 切换等流量不变
    pub auth_proxy_on: bool,
    /// `http://host:port` 或 `socks5://host:port`，不支持账号密码
    pub auth_proxy_url: Option<String>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZcodeAccountResult {
    pub ok: bool,
    pub message: String,
    pub iid: Option<String>,
    pub name: Option<String>,
    /// 该登录已在账号库里：本次只更新了它的凭据，没有新增条目
    pub duplicate: bool,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZcodeSwitchReport {
    pub switched: bool,
    /// 目标就是当前登录，什么都没做
    pub already_active: bool,
    pub name: String,
    /// 切换前自动存档的登录名（当前登录不在账号库时）
    pub preserved_as: Option<String>,
    /// 本次是否关闭过客户端
    pub killed: bool,
    /// 是否走了热切换（未重启客户端）
    pub hot: bool,
    pub message: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZcodePlanQuota {
    pub name: String,
    /// 档位短名，如 `Start 5.4`
    pub tier: String,
    pub model: String,
    #[serde(deserialize_with = "number_or_nan")]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub used: f64,
    /// 总量；接口没给时为 null
    pub total: Option<f64>,
    /// 用量单位文案，如 `1亿`、`5M`
    pub unit: String,
    #[serde(deserialize_with = "number_or_nan")]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub percent_used: f64,
    /// 本轮额度重置时刻，毫秒；接口没给时为 null
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub resets_at: Option<i64>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZcodeQuotaOverview {
    pub plans: Vec<ZcodePlanQuota>,
    /// 读数时刻，毫秒
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub refreshed_at: i64,
    /// 数据来源，如 `bigmodel.cn/api/monitor`、`zcode.z.ai/billing`
    pub source: String,
    /// 没读到额度时的原因（令牌过期、无套餐…）；读到额度时为 null
    pub error: Option<String>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ZcodeEligibility {
    pub iid: String,
    pub name: String,
    pub plans: Vec<ClaimPlan>,
    /// 活动资格激活事件是否上报成功
    pub activated: bool,
    pub error: Option<String>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZcodeCaptchaConfig {
    pub enabled: bool,
    pub region: String,
    pub prefix: String,
    pub scene_id: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZcodeLoginStart {
    pub provider: String,
    pub label: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub poll_interval_ms: i64,
    /// 登录流程过期时刻，毫秒
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub expires_at: i64,
    /// 登录窗口是否走了代理
    pub via_proxy: bool,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ZcodeCaptchaRequest {
    pub iid: String,
    pub plan_id: String,
    pub plan_name: String,
    pub account_name: String,
    /// 由自动领取触发（界面上标注来源）
    pub auto: bool,
    /// 这次请求的截止时刻，毫秒；过期后不再提交
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub expires_at: i64,
}

/// SSE `zcode:quota` 的负载：账号库变动后界面按 iid 把读数并到对应的行上。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ZcodeQuotaEvent {
    pub iid: String,
    pub overview: ZcodeQuotaOverview,
}
