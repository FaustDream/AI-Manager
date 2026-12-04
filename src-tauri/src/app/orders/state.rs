//! 订单状态机：把各平台五花八门的状态文案归一成五种语义状态。
//!
//! 与 Reflow 的 `shared/order-state.ts` 同一套规则、同一优先级。区别只在实现：
//! 那边用正则，这里用关键词 `contains` —— 规则表本身就是一组子串，
//! 不需要引入 regex 依赖，也没有编译开销。
//!
//! 顺序要点（改之前先看测试）：
//! - 「退款关闭」「退款成功」是终态退款，必须先于「关闭」判断
//! - 「退款中」要排在「成功」之后：有的平台文案同时出现「交易成功」与「退款中」
//! - 兜底：完全未识别的文案，有实付按 success，没有按 pending

use crate::app::orders::types::OrderState;

/// 终态退款：钱已经退回来了。
const REFUNDED: &[&str] = &[
    "退款成功",
    "已退款",
    "已退货",
    "已退回",
    "退货成功",
    "退款完成",
    "已全额退款",
    "退款关闭",
    "退货关闭",
    "售后成功",
];

/// 未成交关闭。
const CLOSED: &[&str] = &[
    "交易关闭",
    "订单关闭",
    "已取消",
    "取消订单",
    "已撤销",
    "超时未付款",
    "未付自动关闭",
];

/// 交易完成。
const SUCCESS: &[&str] = &[
    "交易成功",
    "已完成",
    "已签收",
    "已收货",
    "交易完成",
    "订单完成",
    "已确认收货",
    "已评价",
    "充值成功",
    "已提货",
];

/// 退款进行中：钱还没回到账上。
const REFUNDING: &[&str] = &["退款中", "退货中", "售后中", "待退款", "退款处理", "申请退款"];

/// 已付款未完成。
const PENDING: &[&str] = &[
    "待付款",
    "未付款",
    "待发货",
    "未发货",
    "已发货",
    "处理中",
    "运输中",
    "派送中",
    "进行中",
    "已下单",
    "备货中",
    "待收货",
    "待使用",
    "待分享",
    "已预约",
];

fn contains_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

/// 状态文案 → 归一状态。
///
/// `paid_amount` 只用于兜底：空文案 + 有实付（京东虚拟单缺状态名）按 success 计，
/// 避免真实完成的订单被口径调整挤掉金额。
pub fn order_state_of_status(status: &str, paid_amount: Option<&str>) -> OrderState {
    let text = status.trim();
    if text.is_empty() {
        return if paid_amount.is_some_and(|v| !v.trim().is_empty()) {
            OrderState::Success
        } else {
            OrderState::Pending
        };
    }
    if contains_any(text, REFUNDED) {
        return OrderState::Refunded;
    }
    if contains_any(text, CLOSED) {
        return OrderState::Closed;
    }
    if contains_any(text, SUCCESS) {
        return OrderState::Success;
    }
    if contains_any(text, REFUNDING) {
        return OrderState::Refunding;
    }
    if contains_any(text, PENDING) {
        return OrderState::Pending;
    }
    if paid_amount.is_some_and(|v| !v.trim().is_empty()) {
        OrderState::Success
    } else {
        OrderState::Pending
    }
}

/// `Order` 形态的便捷入口。
pub fn order_state_of(status: &str, paid_amount: &str) -> OrderState {
    order_state_of_status(status, Some(paid_amount))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refunded_beats_closed_and_success() {
        // 「退款成功后关闭」这类混合文案必须落到已退款，而不是关闭
        assert_eq!(
            order_state_of_status("退款成功，交易关闭", Some("99.00")),
            OrderState::Refunded
        );
        assert_eq!(
            order_state_of_status("退款关闭", Some("99.00")),
            OrderState::Refunded
        );
        assert_eq!(
            order_state_of_status("已退货", Some("99.00")),
            OrderState::Refunded
        );
    }

    #[test]
    fn closed_states_are_closed() {
        for text in ["交易关闭", "已取消", "超时未付款", "未付自动关闭"] {
            assert_eq!(order_state_of_status(text, None), OrderState::Closed, "{text}");
        }
    }

    #[test]
    fn success_states_are_success() {
        for text in ["交易成功", "已完成", "已确认收货", "充值成功", "已评价"] {
            assert_eq!(
                order_state_of_status(text, Some("10.00")),
                OrderState::Success,
                "{text}"
            );
        }
    }

    #[test]
    fn refunding_is_not_refunded() {
        for text in ["退款中", "待退款", "退款处理", "申请退款"] {
            assert_eq!(
                order_state_of_status(text, Some("10.00")),
                OrderState::Refunding,
                "{text}"
            );
        }
    }

    #[test]
    fn pending_states_are_pending() {
        for text in ["待付款", "待发货", "已发货", "运输中", "待收货", "已预约"] {
            assert_eq!(
                order_state_of_status(text, Some("10.00")),
                OrderState::Pending,
                "{text}"
            );
        }
    }

    #[test]
    fn unknown_status_falls_back_by_paid_amount() {
        // 未知文案 + 有实付 = 视为已完成；无实付 = 视为进行中
        assert_eq!(
            order_state_of_status("平台新文案", Some("10.00")),
            OrderState::Success
        );
        assert_eq!(order_state_of_status("平台新文案", None), OrderState::Pending);
        assert_eq!(order_state_of_status("", Some("10.00")), OrderState::Success);
        assert_eq!(order_state_of_status("", None), OrderState::Pending);
    }

    #[test]
    fn state_round_trips_through_text() {
        for state in [
            OrderState::Success,
            OrderState::Pending,
            OrderState::Refunding,
            OrderState::Refunded,
            OrderState::Closed,
        ] {
            assert_eq!(OrderState::parse(state.as_str()), state);
        }
        // 损坏值按 pending 保守处理
        assert_eq!(OrderState::parse("garbage"), OrderState::Pending);
    }
}
