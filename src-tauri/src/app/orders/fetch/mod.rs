//! 抓取编排：取消、增量基准、进度事件、写库与收尾。
//!
//! 平台差异收在各自文件里（jd / taobao / pdd / xianyu），这一层只做三件事：
//! - 同一平台同一时刻只跑一轮（`active` 表就是锁）；
//! - 每页解析出的订单走同一条 `ingest`（去重写库 + `orders:captured` 事件）；
//! - 生命周期事件 `orders:fetch` 的 started / progress / completed 由这里统一发。

pub mod jd;
pub mod pdd;
pub mod taobao;
pub mod xianyu;

use crate::app::config::OrdersConfig;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::events;
use crate::app::log;
use crate::app::orders::store::{OrderStore, PlatformState};
use crate::app::orders::types::{FetchEvent, FetchOutcome, FetchProgress, FetchRequest, Order};
use crate::app::orders::{is_known_platform, platform_name};
use crate::app::runtime;
use crate::app::timeutil::now_ms;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const EVENT: &str = "orders:fetch";

/// 平台抓取共享上下文。平台模块只依赖它，不直接碰 AppState / 事件名。
pub struct FetchCtx {
    pub platform: String,
    /// 增量基准：本地已有的单号集合（`None` = 全量）
    pub known: Option<HashSet<String>>,
    pub cancel: Arc<AtomicBool>,
    pub store: Arc<OrderStore>,
    pub settings: OrdersConfig,
}

impl FetchCtx {
    pub fn check_cancel(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AppError::new(ErrorKind::Cancelled, "已取消"));
        }
        Ok(())
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// 写一页订单。返回新增（此前本地没有）的单数。
    pub fn ingest(&self, orders: Vec<Order>) -> Result<u64> {
        if orders.is_empty() {
            return Ok(0);
        }
        let report = self.store.upsert(&orders)?;
        events::emit(
            "orders:captured",
            json!({
                "platform": self.platform,
                "count": orders.len(),
                "inserted": report.inserted,
                "updated": report.updated,
            }),
        );
        Ok(report.inserted)
    }

    pub fn progress(&self, progress: FetchProgress) {
        events::emit(
            EVENT,
            &FetchEvent {
                platform: self.platform.clone(),
                phase: "progress".into(),
                pages: progress.pages,
                total_pages: progress.total_pages,
                orders: progress.orders,
                detail: progress.detail,
                message: progress.message,
                ok: None,
                cancelled: None,
                error: None,
                ts: now_ms(),
            },
        );
    }

    /// 整页都是本地已知单 → 增量同步可以收工。
    pub fn all_known(&self, orders: &[Order]) -> bool {
        self.known.as_ref().is_some_and(|known| {
            !orders.is_empty()
                && orders
                    .iter()
                    .all(|order| !order.order_id.is_empty() && known.contains(&order.order_id))
        })
    }
}

/// 抓取管理：持有本地库与进行中的取消标志。
pub struct FetchManager {
    store: Arc<OrderStore>,
    active: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl FetchManager {
    pub fn new(store: Arc<OrderStore>) -> Self {
        Self {
            store,
            active: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_running(&self, platform: &str) -> bool {
        self.active
            .lock()
            .map(|map| map.contains_key(platform))
            .unwrap_or(false)
    }

    /// 启动一轮抓取。同一平台已有任务时返回 `Conflict`（界面据此提示「正在抓取」）。
    pub fn start(self: &Arc<Self>, request: FetchRequest) -> Result<()> {
        let platform = request.platform.clone();
        if !is_known_platform(&platform) {
            return Err(AppError::new(
                ErrorKind::Invalid,
                format!("未知平台：{platform}"),
            ));
        }
        // 登录与抓取共用同一个浏览器 profile：登录窗口还开着时再起一个会抢锁
        if crate::app::orders::login::is_active(&platform) {
            return Err(AppError::new(
                ErrorKind::Conflict,
                format!(
                    "{}正在登录，请先完成扫码（或关闭登录窗口）再抓取",
                    platform_name(&platform)
                ),
            ));
        }
        {
            let mut active = self
                .active
                .lock()
                .map_err(|e| AppError::new(ErrorKind::Io, format!("抓取状态锁损坏：{e}")))?;
            if active.contains_key(&platform) {
                return Err(AppError::new(
                    ErrorKind::Conflict,
                    format!("{}正在抓取，请等这一轮结束", platform_name(&platform)),
                ));
            }
            active.insert(platform.clone(), Arc::new(AtomicBool::new(false)));
        }
        events::emit(
            EVENT,
            &FetchEvent {
                platform: platform.clone(),
                phase: "started".into(),
                pages: None,
                total_pages: None,
                orders: None,
                detail: None,
                message: Some("开始抓取…".into()),
                ok: None,
                cancelled: None,
                error: None,
                ts: now_ms(),
            },
        );
        let manager = self.clone();
        runtime::runtime().spawn(async move {
            manager.run(request).await;
        });
        Ok(())
    }

    /// 请求取消。返回是否确有进行中的任务。
    pub fn cancel(&self, platform: &str) -> bool {
        let flag = self
            .active
            .lock()
            .ok()
            .and_then(|map| map.get(platform).cloned());
        if let Some(flag) = flag {
            flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    async fn run(self: Arc<Self>, request: FetchRequest) {
        let platform = request.platform.clone();
        let cancel = self
            .active
            .lock()
            .ok()
            .and_then(|map| map.get(&platform).cloned())
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));

        // 增量基准：只取本平台的单号，别把别的平台也算进来
        let known = if request.incremental.unwrap_or(false) {
            let ids: HashSet<String> = self
                .store
                .all()
                .unwrap_or_default()
                .into_iter()
                .filter(|order| order.platform == platform && !order.order_id.is_empty())
                .map(|order| order.order_id)
                .collect();
            if ids.is_empty() {
                None
            } else {
                events::emit(
                    EVENT,
                    &FetchEvent {
                        platform: platform.clone(),
                        phase: "progress".into(),
                        pages: None,
                        total_pages: None,
                        orders: None,
                        detail: None,
                        message: Some(format!("增量同步：以本地 {} 单为基准", ids.len())),
                        ok: None,
                        cancelled: None,
                        error: None,
                        ts: now_ms(),
                    },
                );
                Some(ids)
            }
        } else {
            None
        };

        let ctx = FetchCtx {
            platform: platform.clone(),
            known,
            cancel,
            store: self.store.clone(),
            settings: crate::app::config::get().orders,
        };

        let result = match platform.as_str() {
            "jd" => jd::fetch(&ctx, &request).await,
            "taobao" => taobao::fetch(&ctx, &request).await,
            "pdd" => pdd::fetch(&ctx, &request).await,
            "xianyu" => xianyu::fetch(&ctx, &request).await,
            _ => Err(AppError::new(ErrorKind::Invalid, "未知平台")),
        };

        match result {
            Ok(outcome) => {
                let previous = self.store.platform_state(&platform).unwrap_or_default();
                let _ = self.store.set_platform_state(
                    &platform,
                    &PlatformState {
                        nickname: if outcome.nickname.is_empty() {
                            previous.nickname
                        } else {
                            outcome.nickname
                        },
                        last_fetch_at: now_ms(),
                        logged_in: previous.logged_in,
                    },
                );
                events::emit(
                    EVENT,
                    &FetchEvent {
                        platform: platform.clone(),
                        phase: "completed".into(),
                        pages: Some(outcome.pages),
                        total_pages: None,
                        orders: Some(outcome.orders),
                        detail: None,
                        message: Some("抓取完成".into()),
                        ok: Some(true),
                        cancelled: Some(false),
                        error: None,
                        ts: now_ms(),
                    },
                );
                log::log(
                    log::Level::Info,
                    "orders",
                    format!(
                        "{}抓取完成：{} 页 · {} 单",
                        platform_name(&platform),
                        outcome.pages,
                        outcome.orders
                    ),
                );
                if outcome.orders == 0 {
                    // 0 单不是错误，但排障时最需要知道：是接口返回空、登录态没落盘，还是解析没命中
                    log::log(
                        log::Level::Warn,
                        "orders",
                        format!(
                            "{}抓取完成但 0 单：检查登录态是否落盘、接口是否返回空数组",
                            platform_name(&platform)
                        ),
                    );
                }
            }
            Err(e) if e.is_cancelled() => {
                events::emit(
                    EVENT,
                    &FetchEvent {
                        platform: platform.clone(),
                        phase: "completed".into(),
                        pages: None,
                        total_pages: None,
                        orders: None,
                        detail: None,
                        message: Some("已取消".into()),
                        ok: Some(true),
                        cancelled: Some(true),
                        error: None,
                        ts: now_ms(),
                    },
                );
            }
            Err(e) => {
                log::fail(
                    "orders",
                    "orders_fetch",
                    format!("{}抓取失败：{}", platform_name(&platform), e.message),
                    e.evidence(),
                );
                events::emit(
                    EVENT,
                    &FetchEvent {
                        platform: platform.clone(),
                        phase: "completed".into(),
                        pages: None,
                        total_pages: None,
                        orders: None,
                        detail: None,
                        message: Some(e.message.clone()),
                        ok: Some(false),
                        cancelled: Some(false),
                        error: Some(e.message.clone()),
                        ts: now_ms(),
                    },
                );
            }
        }

        if let Ok(mut active) = self.active.lock() {
            active.remove(&platform);
        }
    }
}
