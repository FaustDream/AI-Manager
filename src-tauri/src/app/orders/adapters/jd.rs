//! 京东订单解析（`pcorder_center_list` / `list.action?__fetch__=1`）。
//!
//! 字段路径取自 Reflow 的 `platform/jd.ts`（原版 asar 明文归一化函数）：
//! `consigneeInfo{customerName,address,mobile}` / `shopInfo{shopName,shopUrl}`
//! `itemPayInfo{fistPrice(原版拼写),shouldPay,totalPrice,price,paymentTypeName}`
//! `statusInfo.orderStateName` / `wareList[]{name,imgPath,num,wareUrl}` / `dateSubmit`

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::types::{Order, ParsedOrders};
use crate::app::orders::util::{
    absolute_url, join_semicolon, normalize_money, num_of, str_of, to_datetime_string,
};
use serde_json::Value;

/// `statusInfo.orderState` 数字码 → 文案。只收录已核实的码，未收录给空串——
/// 宁可不显示，也不要猜错状态。
fn jd_state_name(code: &str) -> &'static str {
    match code {
        "18" => "已完成",
        _ => "",
    }
}

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

/// 取第一个「存在且非空」的金额字段。0 是合法值（免费问诊/赠品单），不能当空。
fn first_amount(pay: Option<&Value>) -> String {
    let Some(pay) = pay else {
        return String::new();
    };
    for key in ["fistPrice", "shouldPay", "totalPrice", "price"] {
        let text = get(pay, key).map(str_of).unwrap_or_default();
        if !text.trim().is_empty() {
            return normalize_money(&text);
        }
    }
    String::new()
}

/// 从两种响应包裹中取订单数组：裸数组（`__fetch__`）或 `data.orderList` /
/// `data.data.orderList`。
pub fn extract_order_array(body: &Value) -> Vec<&Value> {
    if let Some(list) = body.as_array() {
        return list.iter().collect();
    }
    let data = get(body, "data");
    let list = data
        .and_then(|d| get(d, "orderList"))
        .or_else(|| data.and_then(|d| get(d, "data")).and_then(|d| get(d, "orderList")));
    list.and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default()
}

fn normalize(raw: &Value) -> Order {
    let mut order = Order {
        platform: "jd".into(),
        ..Default::default()
    };
    order.order_id = get(raw, "orderId").map(str_of).unwrap_or_default();
    order.created_at = get(raw, "dateSubmit").and_then(to_datetime_string);
    let status_name = get(raw, "statusInfo")
        .and_then(|s| get(s, "orderStateName"))
        .map(str_of)
        .unwrap_or_default();
    let status_code = get(raw, "statusInfo")
        .and_then(|s| get(s, "orderState"))
        .map(str_of)
        .unwrap_or_default();
    order.status = if !status_name.trim().is_empty() {
        status_name
    } else {
        jd_state_name(&status_code).to_string()
    };
    order.paid_amount = first_amount(get(raw, "itemPayInfo"));
    order.shop_name = {
        let name = get(raw, "shopInfo")
            .and_then(|s| get(s, "shopName"))
            .map(str_of)
            .unwrap_or_default();
        if name.trim().is_empty() {
            "京东".into()
        } else {
            name
        }
    };
    let consignee = get(raw, "consigneeInfo");
    order.receiver_name = consignee
        .and_then(|c| get(c, "customerName"))
        .map(str_of)
        .unwrap_or_default();
    order.receiver_address = consignee
        .and_then(|c| get(c, "address"))
        .map(str_of)
        .unwrap_or_default();
    order.receiver_phone = consignee
        .and_then(|c| get(c, "mobile"))
        .map(str_of)
        .unwrap_or_default();

    let wares: Vec<&Value> = get(raw, "wareList")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    order.title = join_semicolon(wares.iter().map(|w| {
        get(w, "name").map(str_of).unwrap_or_default()
    }));
    order.image_url = wares
        .first()
        .and_then(|w| get(w, "imgPath"))
        .map(str_of)
        .map(|text| absolute_url(&text))
        .unwrap_or_default();
    let qty: f64 = wares
        .iter()
        .filter_map(|w| get(w, "num").and_then(num_of))
        .sum();
    order.quantity = if qty > 0.0 { Some(qty as i64) } else { None };

    if let Some(pay) = get(raw, "itemPayInfo") {
        if let Some(method) = get(pay, "paymentTypeName") {
            let text = str_of(method);
            if !text.is_empty() {
                order.extra.insert("payMethod".into(), text);
            }
        }
    }
    if let Some(shop) = get(raw, "shopInfo") {
        if let Some(url) = get(shop, "shopUrl") {
            let text = str_of(url);
            if !text.is_empty() {
                order.extra.insert("shopUrl".into(), text);
            }
        }
    }
    order
        .extra
        .insert("itemCount".into(), wares.len().to_string());
    if let Some(url) = wares.first().and_then(|w| get(w, "wareUrl")) {
        let text = str_of(url);
        if !text.is_empty() {
            order.extra.insert("itemUrl".into(), text);
        }
    }

    order.order_state = crate::app::orders::state::order_state_of(&order.status, &order.paid_amount);
    order
}

/// 解析一页。两种包裹都取不到数组时给 Provider 错误（登录跳转/验证页会走到这里）。
pub fn parse(body: &Value) -> Result<ParsedOrders> {
    let rows = extract_order_array(body);
    if rows.is_empty() {
        return Err(AppError::new(
            ErrorKind::Provider,
            "京东订单响应中未找到订单数组（可能未登录或需要滑块验证）",
        ));
    }
    Ok(ParsedOrders {
        orders: rows.into_iter().map(normalize).collect(),
        page_info: None,
        ..Default::default()
    })
}

/// 空壳响应判定：翻过最后一页时京东不返回 `data.orderList: []`，而是回一个
/// 只有信封字段的响应（`{revision, success:true, traceId, requestId, recycleType}`）。
pub fn is_empty_page_shell(body: &Value) -> bool {
    let Some(obj) = body.as_object() else {
        return false;
    };
    if obj.get("data").is_some_and(|v| !v.is_null()) {
        return false;
    }
    if obj.get("success") != Some(&Value::Bool(true)) {
        return false;
    }
    match obj.get("code") {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty() || text == "0",
        Some(Value::Number(number)) => number.as_i64() == Some(0),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::orders::types::OrderState;
    use serde_json::json;

    #[test]
    fn parses_wrapped_order_list() {
        let body = json!({
            "data": {
                "orderList": [{
                    "orderId": "123456",
                    "dateSubmit": "2026-01-02 03:04:05",
                    "statusInfo": { "orderStateName": "已完成" },
                    "itemPayInfo": { "fistPrice": "199.00", "paymentTypeName": "在线支付" },
                    "shopInfo": { "shopName": "京东自营", "shopUrl": "https://mall.jd.com/1" },
                    "consigneeInfo": { "customerName": "张三", "address": "某省某市", "mobile": "138****0000" },
                    "wareList": [
                        { "name": "商品 A", "imgPath": "//img.jd.com/a.jpg", "num": 2, "wareUrl": "https://item.jd.com/1.html" }
                    ]
                }]
            }
        });
        let parsed = parse(&body).unwrap();
        assert_eq!(parsed.orders.len(), 1);
        let order = &parsed.orders[0];
        assert_eq!(order.order_id, "123456");
        assert_eq!(order.status, "已完成");
        assert_eq!(order.order_state, OrderState::Success);
        assert_eq!(order.paid_amount, "199.00");
        assert_eq!(order.title, "商品 A");
        assert_eq!(order.image_url, "https://img.jd.com/a.jpg");
        assert_eq!(order.quantity, Some(2));
        assert_eq!(order.receiver_name, "张三");
        assert_eq!(order.extra.get("payMethod").map(String::as_str), Some("在线支付"));
    }

    #[test]
    fn parses_bare_array_and_numeric_state() {
        let body = json!([{
            "orderId": "1",
            "statusInfo": { "orderState": 18 },
            "itemPayInfo": { "shouldPay": 0 }
        }]);
        let parsed = parse(&body).unwrap();
        assert_eq!(parsed.orders[0].status, "已完成");
        assert_eq!(parsed.orders[0].paid_amount, "0");
        assert_eq!(parsed.orders[0].shop_name, "京东");
    }

    #[test]
    fn empty_response_is_provider_error() {
        let err = parse(&json!({ "data": null })).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
    }

    #[test]
    fn empty_page_shell_is_recognized() {
        assert!(is_empty_page_shell(&json!({
            "revision": 1, "success": true, "traceId": "x", "requestId": "y", "recycleType": 1
        })));
        assert!(!is_empty_page_shell(&json!({ "success": true, "code": "1" })));
        assert!(!is_empty_page_shell(&json!({ "data": { "orderList": [] } })));
    }
}
