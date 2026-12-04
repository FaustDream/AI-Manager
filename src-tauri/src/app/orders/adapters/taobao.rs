//! 淘宝「已买到的宝贝」解析。
//!
//! 两条通道：
//! 1. mtop `queryboughtlistV2` 的**协议树**（`data.hierarchy.structure` +
//!    `data.data` 节点映射）—— 主通道，覆盖实物订单；
//! 2. 网页版 `asyncBought.htm` 的 `mainOrders` 数组 —— 补抓外卖/本地生活，
//!    `extra.bizType === "5000"` 是权威判据（协议树里没有这个字段）。
//!
//! 遍历逻辑移植自 Reflow 的 `platform/taobao.ts` 与 `taobao-page.ts`。

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::types::{Order, PageInfo, ParsedOrders};
use crate::app::orders::util::{
    absolute_url, join_semicolon, normalize_money, num_of, pick, str_of, to_datetime_string,
};
use serde_json::{Map, Value};

type NodeMap = Map<String, Value>;
type Structure = Map<String, Value>;

fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

fn node_map(body: &Value) -> Option<&NodeMap> {
    get(body, "data")?.get("data")?.as_object()
}

fn hierarchy(body: &Value) -> Option<&Structure> {
    get(body, "data")?
        .get("hierarchy")?
        .get("structure")?
        .as_object()
}

fn children<'a>(structure: &'a Structure, key: &str) -> &'a [Value] {
    structure
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn child_keys(structure: &Structure, key: &str) -> Vec<String> {
    children(structure, key)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

fn first_child_by_prefix(structure: &Structure, key: &str, prefix: &str) -> String {
    child_keys(structure, key)
        .into_iter()
        .find(|child| child.starts_with(prefix))
        .unwrap_or_default()
}

fn walk_children(
    structure: &Structure,
    key: &str,
    predicate: &dyn Fn(&str) -> bool,
    out: &mut Vec<String>,
) {
    for child in child_keys(structure, key) {
        if predicate(&child) {
            out.push(child);
        } else {
            walk_children(structure, &child, predicate, out);
        }
    }
}

/// 从店铺 outUrl 解析数字卖家 ID（shopNNNN.taobao.com 或 user_number_id 参数）。
fn parse_seller_id(shop_url: &str) -> String {
    let url = absolute_url(shop_url);
    if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    {
        let host = rest.split('/').next().unwrap_or("");
        if let Some(number) = host
            .strip_prefix("shop")
            .and_then(|h| h.strip_suffix(".taobao.com"))
        {
            if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
                return number.to_string();
            }
        }
    }
    if let Some(pos) = url.find("user_number_id=") {
        let rest = &url[pos + "user_number_id=".len()..];
        let end = rest.find(['&', '#']).unwrap_or(rest.len());
        return rest[..end].to_string();
    }
    String::new()
}

struct TaobaoSub {
    title: String,
    pic: String,
    quantity: Option<i64>,
    sku_text: String,
    item_id: String,
    real_total: String,
}

fn build_sub(node: &Value) -> Option<TaobaoSub> {
    let item = get(node, "fields").and_then(|f| get(f, "item"))?;
    let quantity = get(item, "quantity").and_then(num_of);
    let sku_text = get(item, "skuInfo")
        .and_then(Value::as_array)
        .map(|rows| {
            join_semicolon(rows.iter().map(|sku| {
                pick(&[get(sku, "skuText"), get(sku, "skuValue")])
            }))
        })
        .unwrap_or_else(|| get(item, "skuText").map(str_of).unwrap_or_default());
    Some(TaobaoSub {
        title: get(item, "title").map(str_of).unwrap_or_default(),
        pic: get(item, "pic").map(str_of).map(|u| absolute_url(&u)).unwrap_or_default(),
        quantity: quantity.map(|n| n as i64),
        sku_text,
        item_id: get(item, "itemId").map(str_of).unwrap_or_default(),
        real_total: get(item, "priceInfo")
            .and_then(|p| get(p, "actualTotalFee"))
            .map(str_of)
            .map(|t| normalize_money(&t))
            .unwrap_or_default(),
    })
}

fn build_order(node_map: &NodeMap, structure: &Structure, container_key: &str) -> Option<Order> {
    let shop_info_key = first_child_by_prefix(structure, container_key, "shopInfo_");
    let order_col_key = first_child_by_prefix(structure, container_key, "orderColContainer_");
    let shop_info = node_map.get(&shop_info_key)?;
    let shop_fields = get(shop_info, "fields").unwrap_or(&Value::Null);
    let order_id = pick(&[
        get(shop_fields, "orderId"),
        get(shop_info, "id"),
    ]);
    if order_id.is_empty() {
        return None;
    }

    let detail_col_key = first_child_by_prefix(structure, &order_col_key, "orderDetailCol_");
    let payment_col_key = first_child_by_prefix(structure, &order_col_key, "orderPaymentCol_");
    let mut item_keys = Vec::new();
    walk_children(structure, &detail_col_key, &|k| k.starts_with("orderItemInfo_"), &mut item_keys);
    let mut payment_keys = Vec::new();
    walk_children(structure, &payment_col_key, &|k| k.starts_with("orderPayment_"), &mut payment_keys);
    let payment_fields = payment_keys
        .first()
        .and_then(|key| node_map.get(key))
        .and_then(|node| get(node, "fields"))
        .unwrap_or(&Value::Null);

    let subs: Vec<TaobaoSub> = item_keys
        .iter()
        .filter_map(|key| node_map.get(key).and_then(build_sub))
        .collect();

    let mut order = Order {
        platform: "taobao".into(),
        order_id,
        ..Default::default()
    };
    order.created_at = get(shop_fields, "createTime")
        .map(str_of)
        .and_then(|text| to_datetime_string(&Value::String(text)));
    order.status = get(shop_fields, "tradeTitle").map(str_of).unwrap_or_default();
    order.title = join_semicolon(subs.iter().map(|s| s.title.clone()));
    order.image_url = subs.first().map(|s| s.pic.clone()).unwrap_or_default();
    let qty: i64 = subs.iter().filter_map(|s| s.quantity).sum();
    order.quantity = if qty > 0 { Some(qty) } else { None };
    order.paid_amount = get(payment_fields, "actualFee")
        .and_then(|fee| get(fee, "value"))
        .map(str_of)
        .map(|t| normalize_money(&t))
        .unwrap_or_default();
    order.shop_name = pick(&[
        get(shop_fields, "shopName"),
        get(shop_fields, "sellerName"),
    ]);
    order.unit_price = subs.first().map(|s| s.real_total.clone()).unwrap_or_default();

    let out_url = get(shop_fields, "outUrl").map(str_of).unwrap_or_default();
    let seller_id = parse_seller_id(&out_url);
    if !seller_id.is_empty() {
        order.extra.insert("sellerId".into(), seller_id);
    }
    let item_ids: Vec<String> = subs
        .iter()
        .map(|s| s.item_id.clone())
        .filter(|id| !id.is_empty())
        .collect();
    if !item_ids.is_empty() {
        order.extra.insert("itemIds".into(), item_ids.join(","));
    }
    let sku_text = join_semicolon(subs.iter().map(|s| s.sku_text.clone()));
    if !sku_text.is_empty() {
        order.extra.insert("skuText".into(), sku_text);
    }
    if let Some(freight) = get(payment_fields, "pcPostFee").and_then(|fee| get(fee, "value")) {
        let text = normalize_money(&str_of(freight));
        if !text.is_empty() {
            order.extra.insert("freight".into(), text);
        }
    }
    order
        .extra
        .insert("itemCount".into(), subs.len().to_string());
    if let Some(detail_url) = get(shop_fields, "orderDetailUrl") {
        let text = absolute_url(&str_of(detail_url));
        if !text.is_empty() {
            order.extra.insert("detailUrl".into(), text);
        }
    }

    order.order_state = crate::app::orders::state::order_state_of(&order.status, &order.paid_amount);
    Some(order)
}

/// 协议树 → 订单列表。
pub fn extract_orders(body: &Value) -> Vec<Order> {
    let (Some(nodes), Some(structure)) = (node_map(body), hierarchy(body)) else {
        return Vec::new();
    };
    child_keys(structure, "orderContainer")
        .into_iter()
        .filter(|key| key.starts_with("shopOrderContainer_"))
        .filter_map(|key| build_order(nodes, structure, &key))
        .collect()
}

/// 分页：`pageControl.hasMore` 优先，`pagination.fields.hasMore` 兜底。
pub fn page_info_of(body: &Value) -> PageInfo {
    let data = get(body, "data").unwrap_or(&Value::Null);
    let page_control = get(data, "global").and_then(|g| get(g, "pageControl"));
    let pagination_fields = get(data, "data")
        .and_then(|d| get(d, "pagination"))
        .and_then(|p| get(p, "fields"));
    let has_more = page_control
        .and_then(|p| get(p, "hasMore"))
        .and_then(Value::as_bool)
        .or_else(|| {
            pagination_fields
                .and_then(|f| get(f, "hasMore"))
                .map(|v| v.as_bool().unwrap_or_else(|| !v.is_null()))
        })
        .unwrap_or(false);
    let current_page = pagination_fields
        .and_then(|f| get(f, "currentPage"))
        .and_then(num_of)
        .unwrap_or(1.0) as i64;
    let next_page = page_control
        .and_then(|p| get(p, "nextPageIndex"))
        .and_then(num_of)
        .map(|n| n as i64)
        .filter(|n| *n > 0)
        .unwrap_or(current_page + 1);
    PageInfo {
        has_more,
        total_count: None,
        cursor: Some(next_page.to_string()),
    }
}

fn ret_text(body: &Value) -> String {
    match get(body, "ret") {
        Some(Value::Array(items)) => items.iter().map(str_of).collect::<Vec<_>>().join(";"),
        Some(other) => str_of(other),
        None => String::new(),
    }
}

/// 解析 mtop 协议树。风控/会话错误要能区分，不能都报「解析失败」。
pub fn parse(body: &Value) -> Result<ParsedOrders> {
    let ret = ret_text(body);
    if ret.contains("FAIL_SYS_USER_VALIDATE") {
        return Err(AppError::new(
            ErrorKind::Provider,
            "淘宝要求滑块/人机验证，请在淘宝页面手动完成后重试",
        )
        .with_detail(ret));
    }
    let orders = extract_orders(body);
    if orders.is_empty() {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("淘宝订单节点树解析为空{}", if ret.is_empty() { String::new() } else { format!("，ret={ret}") }),
        ));
    }
    Ok(ParsedOrders {
        orders,
        page_info: Some(page_info_of(body)),
        ..Default::default()
    })
}

// ---------------------------------------------------------------------------
// 网页版 asyncBought（外卖/本地生活补抓）
// ---------------------------------------------------------------------------

fn money_text(value: Option<&Value>) -> String {
    value
        .map(str_of)
        .map(|t| normalize_money(&t))
        .unwrap_or_default()
}

/// 这份 body 是不是网页版（asyncBought）响应。
pub fn is_async_body(body: &Value) -> bool {
    get(body, "mainOrders").is_some_and(|v| v.is_array())
}

fn build_async_order(raw: &Value) -> Option<Order> {
    let order_info = get(raw, "orderInfo");
    let order_id = pick(&[
        order_info.and_then(|o| get(o, "id")),
        get(raw, "id"),
    ]);
    if order_id.is_empty() {
        return None;
    }
    let subs: Vec<&Value> = get(raw, "subOrders")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter(|s| get(s, "itemInfo").is_some()).collect())
        .unwrap_or_default();
    let titles: Vec<String> = subs
        .iter()
        .map(|s| {
            get(s, "itemInfo")
                .and_then(|i| get(i, "title"))
                .map(str_of)
                .unwrap_or_default()
        })
        .filter(|t| !t.is_empty())
        .collect();
    let qty: f64 = subs
        .iter()
        .filter_map(|s| get(s, "quantity").and_then(num_of))
        .sum();

    let mut order = Order {
        platform: "taobao".into(),
        order_id,
        ..Default::default()
    };
    order.created_at = order_info
        .and_then(|o| get(o, "createTime"))
        .and_then(to_datetime_string);
    order.status = get(raw, "statusInfo")
        .and_then(|s| get(s, "text"))
        .map(str_of)
        .unwrap_or_default();
    order.title = titles.join("；");
    order.image_url = subs
        .first()
        .and_then(|s| get(s, "itemInfo"))
        .and_then(|i| get(i, "pic"))
        .map(str_of)
        .map(|u| absolute_url(&u))
        .unwrap_or_default();
    order.quantity = if qty > 0.0 { Some(qty as i64) } else { None };
    order.paid_amount = money_text(get(raw, "payInfo").and_then(|p| get(p, "actualFee")));
    order.shop_name = pick(&[
        get(raw, "seller").and_then(|s| get(s, "shopName")),
        get(raw, "seller").and_then(|s| get(s, "nick")),
    ]);
    order.unit_price = money_text(
        subs.first()
            .and_then(|s| get(s, "priceInfo"))
            .and_then(|p| get(p, "actualTotalFee").or_else(|| get(p, "price"))),
    );

    if let Some(biz_type) = get(raw, "extra").and_then(|e| get(e, "bizType")) {
        order.extra.insert("bizType".into(), str_of(biz_type));
    }
    let seller_id = get(raw, "seller")
        .and_then(|s| get(s, "id"))
        .map(str_of)
        .unwrap_or_default();
    if !seller_id.is_empty() {
        order.extra.insert("sellerId".into(), seller_id);
    }
    let item_ids: Vec<String> = subs
        .iter()
        .filter_map(|s| get(s, "itemInfo"))
        .filter_map(|i| get(i, "id"))
        .map(str_of)
        .filter(|id| !id.is_empty())
        .collect();
    if !item_ids.is_empty() {
        order.extra.insert("itemIds".into(), item_ids.join(","));
    }
    let freight = get(raw, "payInfo")
        .and_then(|p| get(p, "postFees"))
        .and_then(Value::as_array)
        .and_then(|fees| fees.first())
        .and_then(|fee| get(fee, "value"))
        .map(str_of)
        .map(|t| normalize_money(&t))
        .unwrap_or_default();
    if !freight.is_empty() {
        order.extra.insert("freight".into(), freight);
    }
    let detail_url = get(raw, "statusInfo")
        .and_then(|s| get(s, "url"))
        .map(str_of)
        .map(|u| absolute_url(&u))
        .unwrap_or_default();
    if !detail_url.is_empty() {
        order.extra.insert("detailUrl".into(), detail_url);
    }
    order
        .extra
        .insert("itemCount".into(), subs.len().to_string());

    order.order_state = crate::app::orders::state::order_state_of(&order.status, &order.paid_amount);
    Some(order)
}

/// 网页版 mainOrders → 订单列表（空/异常结构返回空数组，不抛错）。
pub fn parse_async(body: &Value) -> Vec<Order> {
    get(body, "mainOrders")
        .and_then(Value::as_array)
        .map(|rows| rows.iter().filter_map(build_async_order).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::orders::types::OrderState;
    use serde_json::json;

    #[test]
    fn parses_protocol_tree() {
        let body = json!({
            "ret": ["SUCCESS::调用成功"],
            "data": {
                "hierarchy": {
                    "structure": {
                        "orderContainer": ["shopOrderContainer_1"],
                        "shopOrderContainer_1": ["shopInfo_1", "orderColContainer_1"],
                        "orderColContainer_1": ["orderDetailCol_1", "orderPaymentCol_1"],
                        "orderDetailCol_1": ["orderItemInfo_1"],
                        "orderPaymentCol_1": ["orderPayment_1"]
                    }
                },
                "data": {
                    "shopInfo_1": { "id": "1", "fields": {
                        "orderId": "TB123",
                        "createTime": "2026-01-02 03:04:05",
                        "tradeTitle": "交易成功",
                        "shopName": "小店",
                        "sellerName": "卖家",
                        "outUrl": "https://shop123456.taobao.com",
                        "orderDetailUrl": "//trade.taobao.com/detail?id=1"
                    }},
                    "orderItemInfo_1": { "fields": { "item": {
                        "title": "商品 A",
                        "pic": "//img.alicdn.com/a.jpg",
                        "quantity": 2,
                        "itemId": "9988",
                        "skuInfo": [{ "skuText": "红色" }],
                        "priceInfo": { "actualTotalFee": "39.80" }
                    }}},
                    "orderPayment_1": { "fields": {
                        "actualFee": { "value": "39.80" },
                        "pcPostFee": { "value": "0.00" }
                    }}
                },
                "global": { "pageControl": { "hasMore": true, "nextPageIndex": 2 } }
            }
        });
        let parsed = parse(&body).unwrap();
        assert_eq!(parsed.orders.len(), 1);
        let order = &parsed.orders[0];
        assert_eq!(order.order_id, "TB123");
        assert_eq!(order.title, "商品 A");
        assert_eq!(order.quantity, Some(2));
        assert_eq!(order.paid_amount, "39.80");
        assert_eq!(order.shop_name, "小店");
        assert_eq!(order.extra.get("sellerId").map(String::as_str), Some("123456"));
        assert_eq!(order.extra.get("skuText").map(String::as_str), Some("红色"));
        assert_eq!(order.order_state, OrderState::Success);
        let page = parsed.page_info.unwrap();
        assert!(page.has_more);
        assert_eq!(page.cursor.as_deref(), Some("2"));
    }

    #[test]
    fn validate_error_is_reported() {
        let err = parse(&json!({ "ret": ["FAIL_SYS_USER_VALIDATE::请验证"] })).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Provider);
        assert!(err.message.contains("验证"));
    }

    #[test]
    fn parses_async_main_orders() {
        let body = json!({
            "mainOrders": [{
                "id": "ASYNC1",
                "extra": { "bizType": 5000 },
                "orderInfo": { "id": "ASYNC1", "createTime": "2026-01-02 03:04:05" },
                "payInfo": { "actualFee": "25.50", "postFees": [{ "value": "3.00" }] },
                "seller": { "id": 7788, "shopName": "外卖店" },
                "statusInfo": { "text": "已完成", "url": "//trade.taobao.com/detail?id=2" },
                "subOrders": [{
                    "quantity": 1,
                    "itemInfo": { "id": "5566", "title": "套餐", "pic": "//img.alicdn.com/b.jpg" },
                    "priceInfo": { "actualTotalFee": "22.50" }
                }]
            }]
        });
        assert!(is_async_body(&body));
        let orders = parse_async(&body);
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].extra.get("bizType").map(String::as_str), Some("5000"));
        assert_eq!(orders[0].extra.get("freight").map(String::as_str), Some("3.00"));
        assert_eq!(orders[0].paid_amount, "25.50");
    }
}
