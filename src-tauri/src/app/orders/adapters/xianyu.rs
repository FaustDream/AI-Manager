//! 闲鱼（goofish）买家订单解析。
//!
//! 接口：`mtop.idle.web.trade.bought.list`，响应 `{ data: { items, nextPage,
//! lastEndRow, totalCount }, ret }`。
//!
//! 字段路径（Reflow 附录 B.2，源自真实快照）：
//! `commonData.orderIdStr ?? orderId` / `head.data.createTime`
//! `content.data.detailInfo.auctionTitle` / `auctionPic`
//! `content.data.priceInfo.price` / `buyAmount`
//! `head.data.statusViewMsg` / `head.data.userInfo.userNick`（买家视角是卖家）

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::types::{Order, PageInfo, ParsedOrders};
use crate::app::orders::util::{num_of, pick, str_of, to_datetime_string};
use serde_json::Value;

const IMAGE_THUMB_SUFFIX: &str = "_220x10000Q90.jpg";

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

fn ret_text(body: &Value) -> String {
    match get(body, "ret") {
        Some(Value::Array(items)) => items.iter().map(str_of).collect::<Vec<_>>().join(";"),
        Some(other) => str_of(other),
        None => String::new(),
    }
}

/// 商品图规整：http → https、截断 `?`/`#`、补缩略图后缀（不重复追加）。
pub fn compress_image_url(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let https = if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("https://{rest}")
    } else {
        trimmed.to_string()
    };
    let base = https
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_string();
    if base.is_empty() {
        return String::new();
    }
    if base.ends_with(IMAGE_THUMB_SUFFIX) {
        base
    } else {
        format!("{base}{IMAGE_THUMB_SUFFIX}")
    }
}

/// `nextPage` 兼容布尔与字符串 `"true"`。
pub fn is_next_page(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "true",
        _ => false,
    }
}

/// 真正的会话失效：只有它才提示「未登录」。
pub fn is_session_expired(ret: &str) -> bool {
    ret.contains("SESSION_EXPIRED")
}

/// mtop 令牌瞬时失败（含阿里官方拼写 `FAIL_SYS_TOKEN_EXOIRED`）：
/// 页面 SDK 会自动取新令牌并重试，首条失败不当成解析异常。
pub fn is_token_transient(ret: &str) -> bool {
    ret.contains("FAIL_SYS_TOKEN")
}

fn normalize_item(raw: &Value) -> Order {
    let common = get(raw, "commonData");
    let head_data = get(raw, "head").and_then(|h| get(h, "data"));
    let content_data = get(raw, "content").and_then(|c| get(c, "data"));
    let detail = content_data.and_then(|d| get(d, "detailInfo"));
    let price = content_data.and_then(|d| get(d, "priceInfo"));

    let mut order = Order {
        platform: "xianyu".into(),
        order_id: pick(&[
            common.and_then(|c| get(c, "orderIdStr")),
            common.and_then(|c| get(c, "orderId")),
        ]),
        ..Default::default()
    };
    order.created_at = head_data
        .and_then(|h| get(h, "createTime"))
        .and_then(to_datetime_string);
    order.title = detail
        .and_then(|d| get(d, "auctionTitle"))
        .map(str_of)
        .unwrap_or_default();
    order.image_url = detail
        .and_then(|d| get(d, "auctionPic"))
        .map(str_of)
        .map(|url| compress_image_url(&url))
        .unwrap_or_default();
    order.paid_amount = price
        .and_then(|p| get(p, "price"))
        .map(str_of)
        .unwrap_or_default();
    order.quantity = price
        .and_then(|p| get(p, "buyAmount"))
        .and_then(num_of)
        .map(|n| n as i64);
    order.status = head_data
        .and_then(|h| get(h, "statusViewMsg"))
        .map(str_of)
        .unwrap_or_default();
    // 买家视角：userInfo 是卖家昵称 → 落到店铺列
    order.shop_name = head_data
        .and_then(|h| get(h, "userInfo"))
        .and_then(|u| get(u, "userNick"))
        .map(str_of)
        .unwrap_or_default();

    if let Some(item_id) = common.and_then(|c| get(c, "itemId")) {
        let text = str_of(item_id);
        if !text.is_empty() {
            order.extra.insert("itemId".into(), text);
        }
    }
    if let Some(seller_id) = head_data
        .and_then(|h| get(h, "userInfo"))
        .and_then(|u| get(u, "userId"))
    {
        let text = str_of(seller_id);
        if !text.is_empty() {
            order.extra.insert("sellerId".into(), text);
        }
    }
    if let Some(biz_code) = common
        .and_then(|c| get(c, "utArgs"))
        .and_then(|u| get(u, "idleBizCode"))
    {
        let text = str_of(biz_code);
        if !text.is_empty() {
            order.extra.insert("idleBizCode".into(), text);
        }
    }
    if let Some(price_label) = price.and_then(|p| get(p, "auctionPriceDesc")) {
        let text = str_of(price_label);
        if !text.is_empty() {
            order.extra.insert("priceLabel".into(), text);
        }
    }

    order.order_state = crate::app::orders::state::order_state_of(&order.status, &order.paid_amount);
    order
}

fn page_info_of(data: &Value) -> PageInfo {
    let total = get(data, "totalCount").and_then(num_of).map(|n| n as i64);
    PageInfo {
        has_more: is_next_page(get(data, "nextPage")),
        // 实测 totalCount 恒为 "0"，仅非 0 时下发
        total_count: total.filter(|n| *n > 0),
        cursor: get(data, "lastEndRow")
            .map(str_of)
            .filter(|s| !s.is_empty()),
    }
}

/// 解析一页。会话过期 → `AuthExpired`；令牌瞬时失败 → 空结果（不刷诊断噪音）。
pub fn parse(body: &Value) -> Result<ParsedOrders> {
    if !body.is_object() {
        return Err(AppError::new(
            ErrorKind::Provider,
            "闲鱼列表响应结构异常：期望对象",
        ));
    }
    let ret = ret_text(body);
    if is_session_expired(&ret) {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "闲鱼会话已过期（未登录），请重新扫码登录",
        )
        .with_detail(ret));
    }
    if is_token_transient(&ret) {
        return Ok(ParsedOrders::default());
    }
    let data = get(body, "data");
    let items = data.and_then(|d| get(d, "items")).and_then(Value::as_array);
    let Some(items) = items else {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!(
                "闲鱼列表响应结构异常：期望 data.items 数组{}",
                if ret.is_empty() { String::new() } else { format!("，ret={ret}") }
            ),
        ));
    };
    Ok(ParsedOrders {
        orders: items.iter().map(normalize_item).collect(),
        page_info: data.map(page_info_of),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::orders::types::OrderState;
    use serde_json::json;

    #[test]
    fn parses_items() {
        let body = json!({
            "ret": ["SUCCESS::调用成功"],
            "data": {
                "items": [{
                    "commonData": {
                        "orderIdStr": "XY1",
                        "itemId": "5566",
                        "utArgs": { "idleBizCode": "biz" }
                    },
                    "head": { "data": {
                        "createTime": "2026-01-02 03:04:05",
                        "statusViewMsg": "交易成功",
                        "userInfo": { "userId": "99", "userNick": "卖家" }
                    }},
                    "content": { "data": {
                        "detailInfo": {
                            "auctionTitle": "二手商品",
                            "auctionPic": "http://img.goofish.com/a.jpg?x=1"
                        },
                        "priceInfo": { "price": "88.00", "buyAmount": 1, "auctionPriceDesc": "¥88" }
                    }}
                }],
                "nextPage": "true",
                "lastEndRow": "abc",
                "totalCount": "0"
            }
        });
        let parsed = parse(&body).unwrap();
        assert_eq!(parsed.orders.len(), 1);
        let order = &parsed.orders[0];
        assert_eq!(order.order_id, "XY1");
        assert_eq!(order.title, "二手商品");
        assert_eq!(
            order.image_url,
            "https://img.goofish.com/a.jpg_220x10000Q90.jpg"
        );
        assert_eq!(order.paid_amount, "88.00");
        assert_eq!(order.quantity, Some(1));
        assert_eq!(order.shop_name, "卖家");
        assert_eq!(order.order_state, OrderState::Success);
        assert_eq!(order.extra.get("sellerId").map(String::as_str), Some("99"));
        let page = parsed.page_info.unwrap();
        assert!(page.has_more);
        assert_eq!(page.cursor.as_deref(), Some("abc"));
        assert_eq!(page.total_count, None);
    }

    #[test]
    fn session_expired_is_auth_error() {
        let err = parse(&json!({
            "data": {},
            "ret": ["FAIL_SYS_SESSION_EXPIRED::Session过期"]
        }))
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::AuthExpired);
    }

    #[test]
    fn token_transient_is_empty_not_error() {
        let parsed = parse(&json!({ "ret": ["FAIL_SYS_TOKEN_EMPTY::令牌为空"] })).unwrap();
        assert!(parsed.orders.is_empty());
    }

    #[test]
    fn image_url_is_idempotent() {
        let url = compress_image_url("https://img.goofish.com/a.jpg");
        assert_eq!(compress_image_url(&url), url);
    }

    #[test]
    fn next_page_accepts_bool_and_string() {
        assert!(is_next_page(Some(&json!(true))));
        assert!(is_next_page(Some(&json!("true"))));
        assert!(!is_next_page(Some(&json!("false"))));
        assert!(!is_next_page(None));
    }

    #[test]
    fn empty_items_is_ok_with_page_info() {
        let parsed = parse(&json!({ "data": { "items": [] }, "ret": ["SUCCESS"] })).unwrap();
        assert!(parsed.orders.is_empty());
        assert!(parsed.page_info.is_some());
    }
}
