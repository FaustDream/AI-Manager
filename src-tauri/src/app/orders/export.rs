//! 订单导出：CSV / XLSX（单 Sheet 或按平台分 Sheet）。
//!
//! 列定义是**唯一来源**：前端列选择、CSV 表头、Excel 表头都读 `export_columns()`，
//! 不在页面里再写一份。金额与时间一律按字符串写，保留平台原始精度。

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::orders::store::OrderStore;
use crate::app::orders::types::{ExportColumn, ExportRequest, Order, OrdersExportReport};
use crate::app::paths;
use chrono::Local;
use rust_xlsxwriter::{Format, Workbook};
use std::path::{Path, PathBuf};

fn col(key: &str, header: &str, width: u32, format: &str) -> ExportColumn {
    ExportColumn {
        key: key.into(),
        header: header.into(),
        width,
        format: format.into(),
    }
}

/// 全平台共有的核心列（顺序即默认导出顺序）。
pub fn core_columns() -> Vec<ExportColumn> {
    vec![
        col("platform", "平台", 8, "text"),
        col("account", "账号", 14, "text"),
        col("orderId", "订单号", 24, "text"),
        col("createdAt", "下单时间", 20, "datetime"),
        col("title", "商品名称", 36, "text"),
        col("unitPrice", "单价", 10, "number"),
        col("paidAmount", "实付金额", 12, "number"),
        col("quantity", "数量", 6, "number"),
        col("status", "订单状态", 12, "text"),
        col("orderState", "状态归类", 10, "text"),
        col("shopName", "店铺名", 18, "text"),
        col("receiverName", "收货人", 10, "text"),
        col("receiverAddress", "收货地址", 30, "text"),
        col("receiverPhone", "收货电话", 14, "text"),
        col("logisticsCompany", "物流公司", 12, "text"),
        col("trackingNo", "运单号", 20, "text"),
        col("paidAt", "付款时间", 20, "datetime"),
        col("shippedAt", "发货时间", 20, "datetime"),
        col("completedAt", "成交时间", 20, "datetime"),
    ]
}

/// 平台扩展列（订单 `extra` 里的键）。
pub fn extra_columns() -> Vec<ExportColumn> {
    vec![
        col("payMethod", "支付方式", 14, "text"),
        col("itemId", "商品ID（淘宝）", 16, "text"),
        col("itemIds", "商品ID列表", 24, "text"),
        col("itemCount", "商品件数", 8, "number"),
        col("sellerId", "卖家ID", 14, "text"),
        col("skuText", "规格（淘宝）", 20, "text"),
        col("skuSpec", "规格（拼多多）", 20, "text"),
        col("freight", "运费", 8, "number"),
        col("bizType", "业务类型", 10, "text"),
        col("priceLabel", "价格标签", 10, "text"),
        col("alipayTradeNo", "支付宝交易号", 24, "text"),
        col("mallId", "店铺ID", 14, "text"),
        col("goodsId", "商品ID（拼多多）", 16, "text"),
        col("subOrderIds", "子订单号", 24, "text"),
        col("remark", "备注", 20, "text"),
        col("trackingStatus", "快递状态", 12, "text"),
    ]
}

/// 前端列选择用：核心列 + 扩展列。
pub fn export_columns() -> Vec<ExportColumn> {
    let mut out = core_columns();
    out.extend(extra_columns());
    out
}

fn column_value(order: &Order, key: &str) -> String {
    match key {
        "platform" => order.platform.clone(),
        "account" => order.account.clone(),
        "orderId" => order.order_id.clone(),
        "createdAt" => order.created_at.clone().unwrap_or_default(),
        "title" => order.title.clone(),
        "unitPrice" => order.unit_price.clone(),
        "paidAmount" => order.paid_amount.clone(),
        "quantity" => order.quantity.map(|n| n.to_string()).unwrap_or_default(),
        "status" => order.status.clone(),
        "orderState" => order.order_state.label().to_string(),
        "shopName" => order.shop_name.clone(),
        "receiverName" => order.receiver_name.clone(),
        "receiverAddress" => order.receiver_address.clone(),
        "receiverPhone" => order.receiver_phone.clone(),
        "logisticsCompany" => order.logistics_company.clone(),
        "trackingNo" => order.tracking_no.clone(),
        "paidAt" => order.paid_at.clone().unwrap_or_default(),
        "shippedAt" => order.shipped_at.clone().unwrap_or_default(),
        "completedAt" => order.completed_at.clone().unwrap_or_default(),
        _ => order.extra.get(key).cloned().unwrap_or_default(),
    }
}

fn matches(order: &Order, request: &ExportRequest) -> bool {
    if !request.order_keys.is_empty() {
        let key = format!("{}|{}|{}", order.platform, order.account, order.order_id);
        if !request.order_keys.iter().any(|item| item == &key) {
            return false;
        }
    }
    if !request.platforms.is_empty() && !request.platforms.contains(&order.platform) {
        return false;
    }
    if !request.states.is_empty()
        && !request
            .states
            .iter()
            .any(|state| state == order.order_state.as_str())
    {
        return false;
    }
    if let Some(year) = request.year.as_deref().filter(|y| !y.is_empty()) {
        if !order
            .created_at
            .as_deref()
            .unwrap_or("")
            .starts_with(year)
        {
            return false;
        }
    }
    let keyword = request.keyword.trim().to_lowercase();
    if !keyword.is_empty() {
        let haystack = format!(
            "{} {} {} {}",
            order.title, order.order_id, order.shop_name, order.status
        )
        .to_lowercase();
        if !haystack.contains(&keyword) {
            return false;
        }
    }
    true
}

fn selected_columns(request: &ExportRequest) -> Vec<ExportColumn> {
    let all = export_columns();
    if request.columns.is_empty() {
        return core_columns();
    }
    let mut out = Vec::new();
    for key in &request.columns {
        if let Some(column) = all.iter().find(|column| &column.key == key) {
            out.push(column.clone());
        }
    }
    if out.is_empty() {
        core_columns()
    } else {
        out
    }
}

/// 导出入口：筛选 → 生成文件。
pub fn export(store: &OrderStore, request: ExportRequest) -> Result<OrdersExportReport> {
    let format = if request.format == "csv" { "csv" } else { "xlsx" };
    let layout = if request.layout == "multi-sheet" {
        "multi-sheet"
    } else {
        "single"
    };
    let columns = selected_columns(&request);
    let orders: Vec<Order> = store
        .all()?
        .into_iter()
        // 已下线平台的历史订单留在库里，但不进导出：与界面列表同一口径。
        .filter(|order| crate::app::orders::is_known_platform(&order.platform))
        .filter(|order| matches(order, &request))
        .collect();
    if orders.is_empty() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "当前筛选条件下没有可导出的订单",
        ));
    }

    let dir = paths::orders_export_dir();
    std::fs::create_dir_all(&dir)?;
    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let file_name = format!("订单_{stamp}.{format}");
    let path = unique_path(&dir, &file_name);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or(file_name);

    if format == "csv" {
        write_csv(&path, &orders, &columns)?;
    } else {
        write_xlsx(&path, &orders, &columns, layout)?;
    }

    let report = OrdersExportReport {
        path: path.display().to_string(),
        file_name,
        row_count: orders.len() as u64,
        format: format.into(),
        layout: layout.into(),
        platforms: {
            let mut platforms: Vec<String> = orders.iter().map(|o| o.platform.clone()).collect();
            platforms.sort();
            platforms.dedup();
            platforms
        },
    };
    Ok(report)
}

fn unique_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "订单".into());
    let ext = Path::new(file_name)
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "xlsx".into());
    for index in 2..1000 {
        let path = dir.join(format!("{stem}_{index}.{ext}"));
        if !path.exists() {
            return path;
        }
    }
    candidate
}

fn csv_field(value: &str) -> String {
    if value.contains(',')
        || value.contains('"')
        || value.contains('\n')
        || value.contains('\r')
    {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn write_csv(path: &Path, orders: &[Order], columns: &[ExportColumn]) -> Result<()> {
    let mut text = String::from("\u{feff}");
    text.push_str(
        &columns
            .iter()
            .map(|column| csv_field(&column.header))
            .collect::<Vec<_>>()
            .join(","),
    );
    text.push_str("\r\n");
    for order in orders {
        text.push_str(
            &columns
                .iter()
                .map(|column| csv_field(&column_value(order, &column.key)))
                .collect::<Vec<_>>()
                .join(","),
        );
        text.push_str("\r\n");
    }
    std::fs::write(path, text)?;
    Ok(())
}

fn write_xlsx(
    path: &Path,
    orders: &[Order],
    columns: &[ExportColumn],
    layout: &str,
) -> Result<()> {
    let mut workbook = Workbook::new();
    let header = Format::new().set_bold();
    if layout == "multi-sheet" {
        let mut platforms: Vec<String> = orders.iter().map(|o| o.platform.clone()).collect();
        platforms.sort();
        platforms.dedup();
        for platform in platforms {
            let rows: Vec<&Order> = orders.iter().filter(|o| o.platform == platform).collect();
            let name = crate::app::orders::platform_name(&platform);
            write_sheet(&mut workbook, name, &rows, columns, &header)?;
        }
    } else {
        let rows: Vec<&Order> = orders.iter().collect();
        write_sheet(&mut workbook, "订单", &rows, columns, &header)?;
    }
    workbook
        .save(path)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("写入 Excel 失败：{e}")))?;
    Ok(())
}

fn write_sheet(
    workbook: &mut Workbook,
    name: &str,
    orders: &[&Order],
    columns: &[ExportColumn],
    header: &Format,
) -> Result<()> {
    let sheet = workbook.add_worksheet();
    // Excel 工作表名上限 31 字符，且不能含 : \ / ? * [ ]
    let safe: String = name
        .chars()
        .map(|c| if ":\\/?*[]".contains(c) { '_' } else { c })
        .take(31)
        .collect();
    sheet
        .set_name(if safe.is_empty() { "订单" } else { &safe })
        .map_err(|e| AppError::new(ErrorKind::Io, format!("工作表命名失败：{e}")))?;
    for (col_index, column) in columns.iter().enumerate() {
        let col_index = col_index as u16;
        sheet
            .write_string_with_format(0, col_index, &column.header, header)
            .map_err(|e| AppError::new(ErrorKind::Io, format!("写入表头失败：{e}")))?;
        sheet
            .set_column_width(col_index, column.width as f64)
            .map_err(|e| AppError::new(ErrorKind::Io, format!("设置列宽失败：{e}")))?;
    }
    sheet
        .set_freeze_panes(1, 0)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("冻结表头失败：{e}")))?;
    for (row_index, order) in orders.iter().enumerate() {
        let row = row_index as u32 + 1;
        for (col_index, column) in columns.iter().enumerate() {
            let value = column_value(order, &column.key);
            if value.is_empty() {
                continue;
            }
            sheet
                .write_string(row, col_index as u16, &value)
                .map_err(|e| AppError::new(ErrorKind::Io, format!("写入单元格失败：{e}")))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Order {
        let mut order = Order {
            platform: "jd".into(),
            order_id: "1".into(),
            title: "商品,含逗号".into(),
            paid_amount: "10.00".into(),
            status: "交易成功".into(),
            order_state: crate::app::orders::types::OrderState::Success,
            created_at: Some("2026-01-02 03:04:05".into()),
            ..Default::default()
        };
        order.extra.insert("payMethod".into(), "在线支付".into());
        order
    }

    #[test]
    fn csv_escapes_commas_and_quotes() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_field("plain"), "plain");
    }

    #[test]
    fn column_value_reads_core_and_extra() {
        let order = sample();
        assert_eq!(column_value(&order, "orderId"), "1");
        assert_eq!(column_value(&order, "orderState"), "交易成功");
        assert_eq!(column_value(&order, "payMethod"), "在线支付");
        assert_eq!(column_value(&order, "missing"), "");
    }

    #[test]
    fn filter_matches_year_and_keyword() {
        let order = sample();
        let mut request = ExportRequest {
            year: Some("2026".into()),
            keyword: "逗号".into(),
            ..Default::default()
        };
        assert!(matches(&order, &request));
        request.keyword = "不存在".into();
        assert!(!matches(&order, &request));
        request.keyword.clear();
        request.year = Some("2025".into());
        assert!(!matches(&order, &request));
    }

    #[test]
    fn default_columns_are_core() {
        let columns = selected_columns(&ExportRequest::default());
        assert!(columns.iter().any(|c| c.key == "orderId"));
        assert!(!columns.iter().any(|c| c.key == "payMethod"));
    }

    #[test]
    fn export_column_headers_are_unique() {
        let columns = export_columns();
        let mut seen = std::collections::HashSet::new();
        for column in &columns {
            assert!(
                seen.insert(column.header.as_str()),
                "导出表头重复：{}（key={}）",
                column.header,
                column.key
            );
        }
    }
}
