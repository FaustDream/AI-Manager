//! 订单归集的数据模型：解析、存储、导出与前端展示共用一份定义。
//!
//! 金额一律保留字符串（平台原始精度），不在存储层做浮点运算；
//! 统计与展示需要数值时由前端 `stats.ts` 统一清洗，避免两套口径。
//!
//! 归一状态在**写入时**由 `state.rs` 算好落库：前端统计、表格标签与 Excel 导出
//! 都读同一个字段，不各自再判一遍平台原文。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 五种语义状态。平台原文五花八门（交易成功 / 已完成 / 退款关闭 …），
/// 落库前统一成这五个桶，统计与导出都只认它。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OrderState {
    /// 交易成功：钱已花掉且货/服务已结清
    Success,
    /// 进行中：已付款未完成（待发货 / 已发货 / 运输中 …）
    #[default]
    Pending,
    /// 退款中：钱出去了一部分，还在退
    Refunding,
    /// 已退款：钱已退回，不计入实付
    Refunded,
    /// 已关闭 / 已取消：未成交，不计入任何金额口径
    Closed,
}

impl OrderState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Pending => "pending",
            Self::Refunding => "refunding",
            Self::Refunded => "refunded",
            Self::Closed => "closed",
        }
    }

    /// 读库用。损坏值按 `Pending` 保守处理——宁可少算金额，也不把未知状态
    /// 当成交易成功塞进总计。
    pub fn parse(text: &str) -> Self {
        match text {
            "success" => Self::Success,
            "refunding" => Self::Refunding,
            "refunded" => Self::Refunded,
            "closed" => Self::Closed,
            _ => Self::Pending,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Success => "交易成功",
            Self::Pending => "进行中",
            Self::Refunding => "退款中",
            Self::Refunded => "已退款",
            Self::Closed => "已关闭",
        }
    }
}

/// 统一订单。所有取值均为「已规整」的展示值：
/// 时间字段 `YYYY-MM-DD HH:mm:ss` 或 null；金额是字符串。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    /// 所属平台 = 适配器 id（xianyu / jd / taobao / pdd）
    pub platform: String,
    /// 归属账号标识（单账号场景为平台用户 id 或空串）
    pub account: String,
    /// 订单号（平台唯一）
    pub order_id: String,
    pub created_at: Option<String>,
    pub title: String,
    pub image_url: String,
    pub unit_price: String,
    pub paid_amount: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub quantity: Option<i64>,
    /// 订单状态（平台原文，不做翻译）
    pub status: String,
    /// 归一状态（`state.rs` 的产出，统计与导出的唯一口径）
    pub order_state: OrderState,
    pub shop_name: String,
    pub receiver_name: String,
    pub receiver_address: String,
    pub receiver_phone: String,
    pub logistics_company: String,
    pub tracking_no: String,
    pub paid_at: Option<String>,
    pub shipped_at: Option<String>,
    pub completed_at: Option<String>,
    /// 平台特有字段（闲鱼币抵扣、Offer ID、发票四要素 …），导出为扩展列
    pub extra: BTreeMap<String, String>,
}

/// 平台摘要：界面侧栏与登录弹窗用。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    pub id: String,
    pub name: String,
    /// 分区里是否已有该平台的登录凭据（只判存在，不读值）
    pub logged_in: bool,
    pub nickname: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub order_count: u64,
    /// 最近一次成功抓取的时间戳（毫秒，0 = 从未抓取）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub last_fetch_at: i64,
    /// 是否支持扫码登录（当前四平台都支持）
    pub supports_qr: bool,
    pub home_url: String,
}

/// 抓取生命周期事件。经 `app/events.rs` 的 `orders:fetch` 推给界面。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchEvent {
    pub platform: String,
    /// started / progress / completed
    pub phase: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub pages: Option<u64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_pages: Option<u64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub orders: Option<u64>,
    /// 结构化进度说明（如「第 2/9 年 · 2024 年 第 3 页」）
    pub detail: Option<String>,
    pub message: Option<String>,
    pub ok: Option<bool>,
    pub cancelled: Option<bool>,
    pub error: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ts: i64,
}

/// 登录状态。经 `orders:login` 推送；二维码只走事件，不写盘。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginStatus {
    pub platform: String,
    /// starting / waiting / scanned / success / expired / failed / cancelled
    pub state: String,
    pub message: String,
    /// data:image/png;base64,... 或远端图片 URL；page 模式为空
    pub qr_image: Option<String>,
    /// native / dom / page
    pub source: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ts: i64,
}

/// 导出列定义：前端列选择与后端导出共用，避免两边各写一份表头。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportColumn {
    pub key: String,
    pub header: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub width: u32,
    /// text / number / datetime
    pub format: String,
}

/// 导出请求。筛选条件与界面一致：平台 / 状态 / 年份 / 关键词。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub keyword: String,
    /// 选中的列 key（空 = 全部核心列）
    #[serde(default)]
    pub columns: Vec<String>,
    /// 仅导出这些订单（`platform|account|orderId`）；空 = 按筛选条件全量
    #[serde(default)]
    pub order_keys: Vec<String>,
    /// xlsx / csv
    #[serde(default)]
    pub format: String,
    /// single / multi-sheet
    #[serde(default)]
    pub layout: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrdersExportReport {
    pub path: String,
    pub file_name: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub row_count: u64,
    pub format: String,
    pub layout: String,
    pub platforms: Vec<String>,
}

/// 本地订单数据概览（设置页「订单数据」用）。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheSummary {
    pub platform: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub count: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub saved_at: i64,
}

/// 分页状态：解析器从响应里读出，供抓取循环判断是否继续。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PageInfo {
    pub has_more: bool,
    pub total_count: Option<i64>,
    /// 翻页游标（闲鱼 lastEndRow / 淘宝 nextPageIndex）
    pub cursor: Option<String>,
}

/// 一次解析的产出。
#[derive(Debug, Clone, Default)]
pub struct ParsedOrders {
    pub orders: Vec<Order>,
    pub page_info: Option<PageInfo>,
    /// 下一页游标（拼多多 v4 的 `offset` = 上一批最后一条自己的 offset）。
    pub next_cursor: Option<String>,
}

/// 抓取请求。`range` 只对京东有意义（`current` / `all` / 年份字符串）。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchRequest {
    pub platform: String,
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub years: Option<u32>,
    #[serde(default)]
    pub incremental: Option<bool>,
}

/// 一次抓取的结果。
#[derive(Debug, Clone, Default)]
pub struct FetchOutcome {
    pub pages: u64,
    pub orders: u64,
    pub nickname: String,
}

/// 抓取进度的增量描述（平台抓取循环往里填，由 `FetchCtx::progress` 统一发事件）。
#[derive(Debug, Clone, Default)]
pub struct FetchProgress {
    pub pages: Option<u64>,
    pub total_pages: Option<u64>,
    pub orders: Option<u64>,
    pub detail: Option<String>,
    pub message: Option<String>,
}

/// 一次写入的结果：新增与更新分开报，界面能说清「抓到 N 单，其中 M 单是新的」。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpsertReport {
    pub inserted: u64,
    pub updated: u64,
}
