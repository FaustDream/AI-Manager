//! 解析层的小工具：值取值、时间规整、金额换算。
//!
//! 各平台接口的字段类型不稳定（同一个字段今天返回字符串、明天返回数字），
//! 所以这里统一「宽松读、保守出」：读不到给空串/null，绝不 panic、绝不输出垃圾值。

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde_json::Value;

/// 字符串或数字 → String；其他类型给空串。
pub fn str_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

/// 依次取第一个非空值。用于「同一语义有多个候选字段」的平台。
pub fn pick(values: &[Option<&Value>]) -> String {
    for value in values.iter().flatten() {
        let text = str_of(value);
        if !text.trim().is_empty() {
            return text;
        }
    }
    String::new()
}

/// 数字字段：能转成 f64 就给值，否则 None。0 是合法值，不能当空。
pub fn num_of(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// 分 → 元。非数字/空值给空串；整元去掉尾零（59.80 → 59.8）。
pub fn fen_to_yuan(value: &Value) -> String {
    let Some(n) = num_of(value) else {
        return String::new();
    };
    trim_money(n / 100.0)
}

/// 金额文本清洗：只留数字、小数点和负号（`¥1,299.00` → `1299.00`）。
pub fn normalize_money(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect()
}

/// 固定两位后再去尾零。`100.00` → `100`，`10.50` → `10.5`，`0.00` → `0`。
fn trim_money(n: f64) -> String {
    if !n.is_finite() {
        return String::new();
    }
    let text = format!("{n:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.to_string()
    }
}

/// 秒/毫秒时间戳 → 毫秒。小于 1e12 视为秒（10 位与 13 位并存）。
pub fn to_millis(value: &Value) -> Option<i64> {
    let n = num_of(value)?;
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    Some(if n < 1e12 { (n * 1000.0) as i64 } else { n as i64 })
}

/// 任意时间输入 → `YYYY-MM-DD HH:mm:ss`（本地时区）。
///
/// 接受：毫秒/秒时间戳（数字或纯数字字符串）、`YYYY-MM-DD HH:mm:ss`、
/// `YYYY/MM/DD HH:mm:ss`、RFC3339（带时区）、纯日期。
/// 解析不了返回 None —— 宁可不显示，也不要往表格里塞 `Invalid Date`。
pub fn to_datetime_string(value: &Value) -> Option<String> {
    const FMT: &str = "%Y-%m-%d %H:%M:%S";
    match value {
        Value::Number(number) => timestamp_string(number.as_f64()?),
        Value::String(raw) => {
            let text = raw.trim();
            if text.is_empty() {
                return None;
            }
            if text.chars().all(|c| c.is_ascii_digit()) {
                return timestamp_string(text.parse::<f64>().ok()?);
            }
            if let Ok(dt) = NaiveDateTime::parse_from_str(text, FMT) {
                return Some(dt.format(FMT).to_string());
            }
            if let Ok(dt) = NaiveDateTime::parse_from_str(text, "%Y/%m/%d %H:%M:%S") {
                return Some(dt.format(FMT).to_string());
            }
            if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
                return Some(dt.with_timezone(&Local).format(FMT).to_string());
            }
            if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
                return Some(date.and_hms_opt(0, 0, 0)?.format(FMT).to_string());
            }
            if let Ok(date) = NaiveDate::parse_from_str(text, "%Y/%m/%d") {
                return Some(date.and_hms_opt(0, 0, 0)?.format(FMT).to_string());
            }
            None
        }
        _ => None,
    }
}

fn timestamp_string(n: f64) -> Option<String> {
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    let millis = if n < 1e12 { (n * 1000.0) as i64 } else { n as i64 };
    Local
        .timestamp_millis_opt(millis)
        .single()
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 协议相对地址补 https；其他原样返回。
pub fn absolute_url(text: &str) -> String {
    let value = text.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with("//") {
        format!("https:{value}")
    } else if value.starts_with("http://") || value.starts_with("https://") {
        value.to_string()
    } else {
        String::new()
    }
}

/// 用「；」连接非空片段（多商品订单的标题/规格）。
pub fn join_semicolon(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join("；")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn str_of_handles_string_and_number() {
        assert_eq!(str_of(&json!("abc")), "abc");
        assert_eq!(str_of(&json!(12.5)), "12.5");
        assert_eq!(str_of(&json!(null)), "");
        assert_eq!(str_of(&json!({"a": 1})), "");
    }

    #[test]
    fn fen_to_yuan_trims_trailing_zero() {
        assert_eq!(fen_to_yuan(&json!(1997)), "19.97");
        assert_eq!(fen_to_yuan(&json!(5980)), "59.8");
        assert_eq!(fen_to_yuan(&json!(10000)), "100");
        assert_eq!(fen_to_yuan(&json!("")), "");
        assert_eq!(fen_to_yuan(&json!("abc")), "");
    }

    #[test]
    fn normalize_money_strips_symbols() {
        assert_eq!(normalize_money("¥1,299.00"), "1299.00");
        assert_eq!(normalize_money("59.80元"), "59.80");
    }

    #[test]
    fn datetime_accepts_timestamp_and_text() {
        assert_eq!(
            to_datetime_string(&json!("2026-01-02 03:04:05")).as_deref(),
            Some("2026-01-02 03:04:05")
        );
        assert_eq!(
            to_datetime_string(&json!("2026/01/02 03:04:05")).as_deref(),
            Some("2026-01-02 03:04:05")
        );
        // 秒级时间戳：只校验日期，避免把本地时区写死进断言
        let text = to_datetime_string(&json!(1767300000)).unwrap();
        assert!(text.starts_with("2026-01-02 "), "{text}");
        assert_eq!(to_datetime_string(&json!("not-a-date")), None);
        assert_eq!(to_datetime_string(&json!("")), None);
    }

    #[test]
    fn absolute_url_only_accepts_http() {
        assert_eq!(absolute_url("//img.example.com/a.jpg"), "https://img.example.com/a.jpg");
        assert_eq!(absolute_url("https://a/b"), "https://a/b");
        assert_eq!(absolute_url("javascript:alert(1)"), "");
    }
}
