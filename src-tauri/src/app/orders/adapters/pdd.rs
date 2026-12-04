//! 拼多多 `order_list_v4` 解析。
//!
//! 真实结构（Reflow 2026-10-26 真机响应）：
//! `{ orders: [ { order_sn, mall{id,mall_name}, order_status_prompt,
//!   orders:[{order_goods:[{goods_name,goods_price(分),goods_number,thumb_url,spec}],order_sn}],
//!   display_amount(分), sort_id(前 10 位是秒级时间戳), order_time, ... } ] }`
//!
//! 一个父订单一行：商品名/规格拼接、数量汇总，子单号进 `extra.subOrderIds`。
//! 金额接口给的是**分**，统一转元。

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::types::{Order, PageInfo, ParsedOrders};
use crate::app::orders::util::{
    fen_to_yuan, join_semicolon, num_of, pick, str_of, to_datetime_string,
};
use serde_json::Value;

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

/// 从多种包裹形态取订单数组。
pub fn extract_array(body: &Value) -> Vec<&Value> {
    let candidates = [
        get(body, "result").and_then(|r| get(r, "order_list")),
        get(body, "result").and_then(|r| get(r, "orders")),
        get(body, "result").and_then(|r| get(r, "list")),
        get(body, "data").and_then(|d| get(d, "order_list")),
        get(body, "data").and_then(|d| get(d, "orders")),
        get(body, "orders"),
        get(body, "order_list"),
    ];
    for candidate in candidates.into_iter().flatten() {
        if let Some(rows) = candidate.as_array() {
            return rows.iter().collect();
        }
    }
    Vec::new()
}

/// 子单号 `261023-396304074272433` 的前 6 位是 YYMMDD。
fn date_from_sub_sn(sn: &str) -> Option<String> {
    let bytes = sn.as_bytes();
    if bytes.len() < 8 || bytes[6] != b'-' {
        return None;
    }
    if !sn[..6].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("20{}-{}-{} 00:00:00", &sn[0..2], &sn[2..4], &sn[4..6]))
}

/// `sort_id` 前 10 位是下单秒级时间戳（`1792758823` + 子单号 + `0000`）。
fn time_from_sort_id(sort_id: &str) -> Option<String> {
    if sort_id.len() < 16 || !sort_id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let sec: i64 = sort_id[..10].parse().ok()?;
    if sec < 1_000_000_000 {
        return None;
    }
    to_datetime_string(&Value::Number(sec.into()))
}

fn pdd_image_url(value: Option<&Value>) -> String {
    let text = value.map(str_of).unwrap_or_default();
    if text.starts_with("//") {
        format!("https:{text}")
    } else {
        text
    }
}

fn pdd_link_url(value: Option<&Value>) -> String {
    let text = value.map(str_of).unwrap_or_default();
    if text.is_empty() {
        return String::new();
    }
    if text.starts_with("http://") || text.starts_with("https://") {
        return text;
    }
    format!("https://mobile.yangkeduo.com/{}", text.trim_start_matches('/'))
}

fn goods_of(raw: &Value) -> Vec<&Value> {
    let subs: Vec<&Value> = get(raw, "orders")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    if !subs.is_empty() {
        let mut goods = Vec::new();
        for sub in subs {
            if let Some(rows) = get(sub, "order_goods").and_then(Value::as_array) {
                goods.extend(rows.iter());
            }
        }
        return goods;
    }
    get(raw, "order_goods")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default()
}

/// v4 单条父订单 → 统一 Order。
fn normalize_v4(raw: &Value, account: &str) -> Order {
    let subs: Vec<&Value> = get(raw, "orders")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    let goods = goods_of(raw);
    let first = goods.first().copied().unwrap_or(&Value::Null);

    let mut order = Order {
        platform: "pdd".into(),
        account: account.into(),
        order_id: pick(&[
            get(raw, "order_sn"),
            subs.first().and_then(|s| get(s, "order_sn")),
        ]),
        ..Default::default()
    };
    order.title = join_semicolon(goods.iter().map(|g| {
        get(g, "goods_name").map(str_of).unwrap_or_default()
    }));
    order.image_url = pdd_image_url(get(first, "thumb_url"));
    order.paid_amount = fen_to_yuan(
        get(raw, "display_amount").or_else(|| get(raw, "order_amount")).unwrap_or(&Value::Null),
    );
    order.unit_price = fen_to_yuan(get(first, "goods_price").unwrap_or(&Value::Null));
    let qty: f64 = goods
        .iter()
        .filter_map(|g| get(g, "goods_number").and_then(num_of))
        .sum();
    order.quantity = if qty > 0.0 { Some(qty as i64) } else { None };
    order.status = pick(&[
        get(raw, "order_status_prompt"),
        subs.first().and_then(|s| get(s, "order_status_prompt")),
    ]);
    order.shop_name = get(raw, "mall")
        .and_then(|m| get(m, "mall_name"))
        .map(str_of)
        .unwrap_or_default();

    // 时间优先级：order_time（精确到秒）> sort_id 前缀 > 拼团创建时间 > 子单号日期
    let order_time = get(raw, "order_time").and_then(to_datetime_string);
    let sort_time = get(raw, "sort_id").map(str_of).and_then(|s| time_from_sort_id(&s));
    let group_time = get(raw, "group_order")
        .and_then(|g| get(g, "create_at"))
        .and_then(num_of)
        .filter(|n| *n > 0.0)
        .and_then(|n| to_datetime_string(&Value::Number((n as i64).into())));
    let sub_sn_date = subs
        .first()
        .and_then(|s| get(s, "order_sn"))
        .map(str_of)
        .and_then(|sn| date_from_sub_sn(&sn));
    order.created_at = order_time.or(sort_time).or(group_time).or(sub_sn_date);

    order.shipped_at = get(raw, "shipping_time").and_then(to_datetime_string);
    order.completed_at = get(raw, "receive_time").and_then(to_datetime_string);
    order.tracking_no = get(raw, "tracking_number").map(str_of).unwrap_or_default();

    if let Some(mall_id) = get(raw, "mall").and_then(|m| get(m, "id")) {
        let text = str_of(mall_id);
        if !text.is_empty() {
            order.extra.insert("mallId".into(), text);
        }
    }
    if let Some(goods_id) = get(first, "goods_id") {
        let text = str_of(goods_id);
        if !text.is_empty() {
            order.extra.insert("goodsId".into(), text);
        }
    }
    let sku = join_semicolon(goods.iter().map(|g| {
        get(g, "spec").map(str_of).unwrap_or_default()
    }));
    if !sku.is_empty() {
        order.extra.insert("skuSpec".into(), sku);
    }
    let item_url = pdd_link_url(get(raw, "order_link_url"));
    if !item_url.is_empty() {
        order.extra.insert("itemUrl".into(), item_url);
    }
    let sub_ids: Vec<String> = subs
        .iter()
        .filter_map(|s| get(s, "order_sn"))
        .map(str_of)
        .filter(|s| !s.is_empty())
        .collect();
    if !sub_ids.is_empty() {
        order.extra.insert("subOrderIds".into(), sub_ids.join(","));
    }

    order.order_state = crate::app::orders::state::order_state_of(&order.status, &order.paid_amount);
    order
}

/// 旧扁平结构（order_list/v1 之类）→ 统一 Order。保留兼容分支，
/// 结构里没有 v4 的 `mall` / `display_amount` / `orders` 时走这里。
fn normalize_flat(raw: &Value, account: &str) -> Order {
    let goods: Vec<&Value> = get(raw, "goods_list")
        .or_else(|| get(raw, "goodsList"))
        .and_then(Value::as_array)
        .map(|rows| rows.iter().collect())
        .unwrap_or_default();
    let first = goods.first().copied().unwrap_or(&Value::Null);

    let mut order = Order {
        platform: "pdd".into(),
        account: account.into(),
        order_id: pick(&[get(raw, "order_sn"), get(raw, "orderSn")]),
        ..Default::default()
    };
    order.title = join_semicolon(goods.iter().map(|g| {
        pick(&[get(g, "goods_name"), get(g, "goodsName")])
    }));
    order.image_url = pick(&[
        get(first, "goods_thumb_url"),
        get(first, "thumb_url"),
        get(first, "image_url"),
    ]);
    order.paid_amount = pick(&[
        get(raw, "pay_amount"),
        get(raw, "total_amount"),
        get(raw, "totalAmount"),
    ]);
    order.unit_price = pick(&[get(first, "goods_price"), get(first, "price")]);
    let qty: f64 = goods
        .iter()
        .filter_map(|g| {
            get(g, "goods_count")
                .or_else(|| get(g, "count"))
                .or_else(|| get(g, "quantity"))
                .and_then(num_of)
        })
        .sum();
    order.quantity = if qty > 0.0 { Some(qty as i64) } else { None };
    order.status = pick(&[
        get(raw, "order_status_text"),
        get(raw, "status_text"),
        get(raw, "orderStatusDesc"),
    ]);
    order.shop_name = pick(&[get(raw, "mall_name"), get(raw, "mallName")]);
    let created = pick(&[
        get(raw, "created_at"),
        get(raw, "created_time"),
        get(raw, "createTime"),
    ]);
    order.created_at = to_datetime_string(&Value::String(created));
    let paid = pick(&[get(raw, "pay_time")]);
    order.paid_at = to_datetime_string(&Value::String(paid));
    let shipped = pick(&[get(raw, "shipping_time"), get(raw, "ship_time")]);
    order.shipped_at = to_datetime_string(&Value::String(shipped));
    let completed = pick(&[get(raw, "receive_time"), get(raw, "confirm_time")]);
    order.completed_at = to_datetime_string(&Value::String(completed));

    let address = get(raw, "address");
    order.receiver_name = pick(&[
        address.and_then(|a| get(a, "receiver_name")),
        address.and_then(|a| get(a, "receiver_name_sensitive")),
        get(raw, "receiver_name"),
    ]);
    order.receiver_address = pick(&[
        address.and_then(|a| get(a, "address")),
        get(raw, "receiver_address"),
    ]);
    order.receiver_phone = pick(&[
        address.and_then(|a| get(a, "mobile")),
        get(raw, "receiver_phone"),
    ]);
    let tracking = get(raw, "tracking");
    order.logistics_company = pick(&[
        tracking.and_then(|t| get(t, "company")),
        get(raw, "express_company"),
    ]);
    order.tracking_no = pick(&[
        tracking.and_then(|t| get(t, "tracking_no")),
        get(raw, "tracking_no"),
    ]);

    if let Some(mall_id) = get(raw, "mall_id").or_else(|| get(raw, "mallId")) {
        order.extra.insert("mallId".into(), str_of(mall_id));
    }
    if let Some(goods_id) = get(first, "goods_id").or_else(|| get(first, "goodsId")) {
        order.extra.insert("goodsId".into(), str_of(goods_id));
    }
    let sku = join_semicolon(goods.iter().map(|g| {
        pick(&[get(g, "sku"), get(g, "spec")])
    }));
    if !sku.is_empty() {
        order.extra.insert("skuSpec".into(), sku);
    }
    if let Some(link) = get(first, "link").or_else(|| get(first, "goods_url")) {
        let text = str_of(link);
        if !text.is_empty() {
            order.extra.insert("itemUrl".into(), text);
        }
    }
    if let Some(method) = get(raw, "pay_method").or_else(|| get(raw, "payMethod")) {
        order.extra.insert("payMethod".into(), str_of(method));
    }
    if let Some(remark) = get(raw, "remark").or_else(|| get(raw, "buyer_remark")) {
        order.extra.insert("remark".into(), str_of(remark));
    }
    if let Some(freight) = get(raw, "freight") {
        let text = str_of(freight);
        if !text.is_empty() {
            order.extra.insert("freight".into(), text);
        }
    }
    if let Some(status) = tracking
        .and_then(|t| get(t, "status_text"))
        .or_else(|| get(raw, "tracking_status"))
    {
        order.extra.insert("trackingStatus".into(), str_of(status));
    }

    order.order_state = crate::app::orders::state::order_state_of(&order.status, &order.paid_amount);
    order
}

fn is_v4_list(rows: &[&Value]) -> bool {
    rows.first().is_some_and(|first| {
        get(first, "mall").is_some()
            || get(first, "display_amount").is_some()
            || get(first, "orders").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
    })
}

fn page_info_of(body: &Value) -> Option<PageInfo> {
    let p = get(body, "result").or_else(|| get(body, "data"))?;
    let has_more = get(p, "has_more")
        .or_else(|| get(p, "hasMore"))
        .map(|v| v.as_bool().unwrap_or_else(|| !v.is_null()))
        .unwrap_or(false);
    let total = get(p, "total_count")
        .or_else(|| get(p, "total"))
        .and_then(num_of)
        .map(|n| n as i64);
    if !has_more && total.is_none() {
        return None;
    }
    Some(PageInfo {
        has_more,
        total_count: total,
        cursor: None,
    })
}

/// 解析一页。`error_code = 40001` 是登录失效，必须与「结构改版」分开报。
pub fn parse(body: &Value) -> Result<ParsedOrders> {
    let error_code = get(body, "error_code").and_then(num_of).unwrap_or(0.0);
    if error_code == 40001.0 {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "拼多多登录态已失效，请重新扫码登录",
        ));
    }
    if error_code != 0.0 {
        let message = pick(&[get(body, "error_msg"), get(body, "errorMsg")]);
        return Err(AppError::new(
            ErrorKind::Provider,
            format!(
                "拼多多接口错误 {}：{message}",
                error_code as i64
            ),
        ));
    }
    let rows = extract_array(body);
    if rows.is_empty() {
        let message = pick(&[
            get(body, "error_msg"),
            get(body, "errorMsg"),
            get(body, "result").and_then(|r| get(r, "error_msg")),
        ]);
        return Err(AppError::new(
            ErrorKind::Provider,
            format!(
                "拼多多订单响应中未找到订单数组{}{}",
                if message.is_empty() { "" } else { "：" },
                message
            ),
        ));
    }
    let account = pick(&[
        get(body, "result").and_then(|r| get(r, "user")).and_then(|u| get(u, "uid")),
        get(body, "result").and_then(|r| get(r, "mall_id")),
        get(body, "data").and_then(|d| get(d, "uid")),
    ]);
    let v4 = is_v4_list(&rows);
    // v4 的翻页游标是「上一批最后一条自己的 offset」，fallback order_sn。
    // 必须在 into_iter 之前取，解析成 Order 后原始字段就丢了。
    let next_cursor = rows.last().map(|raw| {
        get(raw, "offset")
            .map(str_of)
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| pick(&[get(raw, "order_sn")]))
    });
    let orders = rows
        .into_iter()
        .map(|raw| {
            if v4 {
                normalize_v4(raw, &account)
            } else {
                normalize_flat(raw, &account)
            }
        })
        .collect();
    Ok(ParsedOrders {
        orders,
        page_info: page_info_of(body),
        next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::orders::types::OrderState;
    use serde_json::json;

    #[test]
    fn parses_v4_order() {
        let body = json!({
            "orders": [{
                "order_sn": "PO-1",
                "display_amount": 1997,
                "order_status_prompt": "待收货",
                "order_time": "2026-01-02 03:04:05",
                "shipping_time": "2026-01-03 04:05:06",
                "tracking_number": "SF123",
                "mall": { "id": 88, "mall_name": "拼多多店" },
                "orders": [{ "order_sn": "261023-1", "order_goods": [{
                    "goods_name": "商品 A", "goods_price": 999, "goods_number": 2,
                    "thumb_url": "//img.pdd.com/a.jpg", "spec": "默认", "goods_id": 7788
                }]}],
                "order_link_url": "goods.html?id=1"
            }]
        });
        let parsed = parse(&body).unwrap();
        assert_eq!(parsed.orders.len(), 1);
        let order = &parsed.orders[0];
        assert_eq!(order.order_id, "PO-1");
        assert_eq!(order.paid_amount, "19.97");
        assert_eq!(order.unit_price, "9.99");
        assert_eq!(order.quantity, Some(2));
        assert_eq!(order.shop_name, "拼多多店");
        assert_eq!(order.status, "待收货");
        assert_eq!(order.created_at.as_deref(), Some("2026-01-02 03:04:05"));
        assert_eq!(order.image_url, "https://img.pdd.com/a.jpg");
        assert_eq!(order.extra.get("mallId").map(String::as_str), Some("88"));
        assert_eq!(order.order_state, OrderState::Pending);
    }

    #[test]
    fn parses_flat_order() {
        let body = json!({
            "result": {
                "order_list": [{
                    "order_sn": "FLAT1",
                    "order_status_text": "已完成",
                    "pay_amount": "12.50",
                    "mall_name": "店",
                    "created_at": "2026-01-02 03:04:05",
                    "goods_list": [{ "goods_name": "商品", "goods_count": 1, "goods_price": "12.50" }]
                }]
            }
        });
        let parsed = parse(&body).unwrap();
        assert_eq!(parsed.orders[0].order_id, "FLAT1");
        assert_eq!(parsed.orders[0].paid_amount, "12.50");
        assert_eq!(parsed.orders[0].order_state, OrderState::Success);
    }

    #[test]
    fn login_error_code_is_auth_expired() {
        let err = parse(&json!({ "error_code": 40001 })).unwrap_err();
        assert_eq!(err.kind, ErrorKind::AuthExpired);
    }

    #[test]
    fn sort_id_and_sub_sn_fallbacks() {
        let expected = to_datetime_string(&Value::Number(1_792_758_823i64.into())).unwrap();
        assert_eq!(
            time_from_sort_id("17927588231234567890").as_deref(),
            Some(expected.as_str())
        );
        assert_eq!(date_from_sub_sn("261023-123").as_deref(), Some("2026-10-23 00:00:00"));
        assert!(date_from_sub_sn("bad").is_none());
    }
}
