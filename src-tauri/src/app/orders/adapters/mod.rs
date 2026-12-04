//! 平台适配器：响应 JSON → 统一订单。
//!
//! 与 Reflow 的适配器一一对应，但只保留**解析**部分：
//! 主动抓取直接拿到响应体，不需要「URL 路由 + 注入桥 + 被动捕获」那一套。

pub mod jd;
pub mod pdd;
pub mod taobao;
pub mod xianyu;
