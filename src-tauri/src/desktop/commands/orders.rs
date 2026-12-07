//! orders 的 IPC 命令：只做转接，业务在 `app/orders`。
//!
//! 列表读取与导出都是同步 SQLite / 文件 IO，一律走 `runtime::blocking`，
//! 否则命令通道会在等磁盘时卡住整页刷新。

use super::*;
use crate::app::orders::export;
use crate::app::orders::fetch::FetchManager;
use crate::app::orders::login;
use crate::app::orders::store::OrderStore;
use crate::app::orders::types::{
    CacheSummary, ExportColumn, ExportRequest, OrdersExportReport, FetchRequest,
    LoginStatus, Order, PlatformInfo,
};
use crate::app::orders::{platform_name, PLATFORMS};
use crate::app::runtime;
use std::sync::Arc;

fn store(state: &AppState) -> Arc<OrderStore> {
    state.orders.clone()
}

fn fetch_manager(state: &AppState) -> Arc<FetchManager> {
    state.orders_fetch.clone()
}

pub async fn orders_platforms(
    state: &AppState,
) -> std::result::Result<Vec<PlatformInfo>, String> {
    let store = store(state);
    runtime::blocking(move || {
        let counts = store.count_by_platform().unwrap_or_default();
        let mut out = Vec::new();
        for meta in PLATFORMS {
            let count = counts
                .iter()
                .find(|(platform, _)| platform == meta.id)
                .map(|(_, count)| *count)
                .unwrap_or(0);
            let state_row = store.platform_state(meta.id).unwrap_or_default();
            out.push(PlatformInfo {
                id: meta.id.into(),
                name: meta.name.into(),
                // 登录标记由登录成功/退出登录写入；抓取失败不改它
                logged_in: state_row.logged_in,
                nickname: state_row.nickname,
                order_count: count,
                last_fetch_at: state_row.last_fetch_at,
                supports_qr: true,
                home_url: meta.home_url.into(),
            });
        }
        Ok(out)
    })
    .await
    .map_err(err_text)?
}

pub async fn orders_all(state: &AppState) -> std::result::Result<Vec<Order>, String> {
    let store = store(state);
    runtime::blocking(move || store.all())
        .await
        .map_err(err_text)?
        // 只返回仍注册的平台：已下线平台的历史订单留在库里不动，
        // 但不再出现在列表、统计与导出里，否则界面会冒出一个点不进去的平台。
        .map(|rows| {
            rows.into_iter()
                .filter(|order| crate::app::orders::is_known_platform(&order.platform))
                .collect::<Vec<_>>()
        })
        .map_err(err_text)
}

pub async fn orders_fetch_start(
    state: &AppState,
    request: FetchRequest,
) -> std::result::Result<bool, String> {
    fetch_manager(state)
        .start(request)
        .map(|_| true)
        .map_err(err_text)
}

pub async fn orders_fetch_cancel(
    state: &AppState,
    platform: String,
) -> std::result::Result<bool, String> {
    Ok(fetch_manager(state).cancel(&platform))
}

pub async fn orders_login_start(
    state: &AppState,
    platform: String,
) -> std::result::Result<LoginStatus, String> {
    login::start(&platform, store(state)).map_err(err_text)
}

pub async fn orders_login_status(
    _state: &AppState,
    platform: String,
) -> std::result::Result<LoginStatus, String> {
    Ok(login::status(&platform))
}

pub async fn orders_login_cancel(
    _state: &AppState,
    platform: String,
) -> std::result::Result<LoginStatus, String> {
    Ok(login::cancel(&platform))
}

/// 退出登录：删掉该平台的浏览器 profile（Cookie 载体），清掉昵称。
/// 只动登录态，不动订单数据。
pub async fn orders_logout(
    state: &AppState,
    platform: String,
) -> std::result::Result<(), String> {
    if !crate::app::orders::is_known_platform(&platform) {
        return Err(err_text(AppError::new(
            crate::app::error::ErrorKind::Invalid,
            format!("未知平台：{platform}"),
        )));
    }
    // 抓取中删 profile 会与浏览器进程抢文件锁：先让这一轮停下
    fetch_manager(state).cancel(&platform);
    let profile = crate::app::paths::orders_profiles_dir().join(&platform);
    if profile.exists() {
        std::fs::remove_dir_all(&profile).map_err(|e| {
            err_text(AppError::new(
                crate::app::error::ErrorKind::Io,
                format!("清理登录态失败：{e}"),
            ))
        })?;
    }
    let label = platform_name(&platform).to_string();
    let store = store(state);
    runtime::blocking(move || {
        let previous = store.platform_state(&platform).unwrap_or_default();
        store.set_platform_state(
            &platform,
            &crate::app::orders::store::PlatformState {
                nickname: String::new(),
                last_fetch_at: previous.last_fetch_at,
                logged_in: false,
            },
        )
    })
    .await
    .map_err(err_text)?
    .map_err(err_text)?;
    log::action(
        "orders_logout",
        "user",
        true,
        0,
        format!("退出{label}登录"),
    );
    Ok(())
}

pub async fn orders_export_columns(
    _state: &AppState,
) -> std::result::Result<Vec<ExportColumn>, String> {
    Ok(export::export_columns())
}

pub async fn orders_export(
    state: &AppState,
    request: ExportRequest,
) -> std::result::Result<OrdersExportReport, String> {
    let store = store(state);
    runtime::blocking(move || export::export(&store, request))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

pub async fn orders_clear(state: &AppState) -> std::result::Result<u64, String> {
    let store = store(state);
    runtime::blocking(move || store.clear())
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

pub async fn orders_cache_summary(
    state: &AppState,
) -> std::result::Result<Vec<CacheSummary>, String> {
    let store = store(state);
    runtime::blocking(move || {
        store.cache_summary().map(|rows| {
            rows.into_iter()
                .map(|(platform, count, saved_at)| CacheSummary {
                    platform,
                    count,
                    saved_at,
                })
                .collect()
        })
    })
    .await
    .map_err(err_text)?
    .map_err(err_text)
}
