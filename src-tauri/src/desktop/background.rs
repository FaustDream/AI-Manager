//! 后台常驻任务：调度器、启动扫描、用量采集、活动轮询、事件桥。
//!
//! 全部是「启动后自转」的 spawn 点，只负责把业务服务按节奏叫起来；
//! 规则与业务都在 `app/` 对应模块。新增后台任务加在这里，
//! `mod.rs` 的 setup 只保留组装。

use crate::app::db::Db;
use crate::app::log::{self, Level};
use std::sync::Arc;

/// 定时任务调度器：睡到下次执行点，配置变更即时唤醒。
///
/// **定时器必须在 Rust 侧**：前端 `setInterval` 在窗口隐藏/被挂起时就停了，
/// 而后台常驻正是这个工具的主场景。
///
/// 规则本身是用户配的（`app::schedule`，存 kv），这里只负责「到点了就叫起来」，
/// 并且每次触发都落一条 `trigger=schedule` 的执行记录——用户事后能看到
/// 「它自己跑过什么、成没成、花了多久」。
pub fn spawn_scheduler(
    db: Arc<Db>,
    service: Arc<crate::app::checkin::Service>,
    activity: Arc<crate::app::activity::Service>,
    catalog: Arc<crate::app::catalog::Service>,
) {
    use std::collections::HashSet;
    use std::sync::Mutex;

    crate::app::runtime::runtime().spawn(async move {
        // 等首屏稳定再开始判点，别和账号列表抢 SQLite 的读连接
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(20)) => {},
            _ = crate::app::schedule::changed() => {},
        }
        // 正在跑的 id：一轮签到几十秒，期间不能被下一跳重复捞起来
        let running: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));

        loop {
            let now = chrono::Local::now();
            let list = crate::app::runtime::blocking({
                let db = db.clone();
                move || crate::app::schedule::list(&db)
            })
            .await
            .ok()
            .and_then(|result| result.ok())
            .unwrap_or_default();

            let mut next_at: Option<chrono::DateTime<chrono::Local>> = None;
            for item in &list {
                // 计算下次执行时刻时，把「本轮就要跑」的任务按已跑过处理，
                // 否则 every 规则会拿着旧的 last_run 算出一个过去时刻，导致 5 秒空转
                let mut candidate = item.clone();
                if item.due(now) {
                    candidate.last_run = Some(now.to_rfc3339());
                }
                if let Some(next) = candidate.next_run(now) {
                    next_at = Some(match next_at {
                        Some(current) => current.min(next),
                        None => next,
                    });
                }
                if !item.due(now) {
                    continue;
                }
                {
                    let mut guard = running.lock().unwrap_or_else(|e| e.into_inner());
                    if !guard.insert(item.id.clone()) {
                        continue;
                    }
                }
                let service = service.clone();
                let activity = activity.clone();
                let catalog = catalog.clone();
                let running = running.clone();
                let db = db.clone();
                let id = item.id.clone();
                crate::app::runtime::runtime().spawn(async move {
                    let fresh = crate::app::runtime::blocking({
                        let id = id.clone();
                        let db = db.clone();
                        move || crate::app::schedule::take_due(&db, &id, chrono::Local::now())
                    })
                    .await;
                    match fresh {
                        Ok(Ok(Some(item))) => {
                            run_schedule(&db, &service, &activity, &catalog, &item).await
                        }
                        Ok(Ok(None)) => {}
                        Ok(Err(e)) | Err(e) => log::fail(
                            "schedule",
                            "schedule_start",
                            "读取或标记定时任务失败，未执行",
                            e.evidence(),
                        ),
                    }
                    running
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id);
                });
            }

            // 睡到最近一条规则的下次执行时刻；最长 30 分钟兜底，防止时钟跳变漏事件
            let wait_ms = next_at
                .map(|next| (next - now).num_milliseconds())
                .unwrap_or(30 * 60 * 1000)
                .clamp(5_000, 30 * 60 * 1000) as u64;
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_millis(wait_ms)) => {},
                _ = crate::app::schedule::changed() => {},
            }
        }
    });
}

/// 执行一条定时任务的动作本体：返回 (是否成功, 结果文案)，**不写日志**。
///
/// 定时触发和「立即执行」都走这里，只是外面各自记一条 trigger 不同的执行记录——
/// 两条链路各写一遍动作分支，早晚会漂。
/// 一次定时执行的结论。
///
/// `changed` 是这次优化新加的判断依据：**没产生任何变化的轮询不写日志**。
/// 积分刷新与旅行轮询都是「按用户配的间隔」在跑（默认积分 5 分钟、旅行 1 小时），
/// 全绿时逐条记录只是心跳噪声；「定时任务到底跑没跑」由「定时任务」页的 last_run 回答，
/// 日志只留变化与失败。
pub(crate) struct ScheduleOutcome {
    pub ok: bool,
    pub detail: String,
    pub changed: bool,
    /// 猫猫旅行专用：把下一跳收紧到「预计到站 + 5 分钟」的时刻（毫秒）。
    /// 其余动作恒为 `None`，调度器据此决定要不要改写任务的下次唤醒。
    pub next_wake_ms: Option<i64>,
}

pub(crate) async fn execute_schedule(
    db: &Arc<Db>,
    service: &Arc<crate::app::checkin::Service>,
    activity: &Arc<crate::app::activity::Service>,
    catalog: &Arc<crate::app::catalog::Service>,
    item: &crate::app::schedule::Schedule,
) -> ScheduleOutcome {
    use crate::app::events;
    use crate::app::schedule::ScheduleAction::*;

    match item.action {
        CheckinRound => {
            let round = service.run_round("schedule").await;
            // 界面收到就更新底部那一行；收不到也不影响结算
            events::emit("checkin:round", &round);
            ScheduleOutcome {
                ok: round.failed == 0,
                detail: round.detail(),
                changed: round.success > 0 || round.failed > 0,
                next_wake_ms: None,
            }
        }
        CreditsRound => {
            let (total, failed) = service.credits_round().await;
            if total > 0 {
                events::emit("credits:round", total);
            }
            ScheduleOutcome {
                ok: failed == 0,
                detail: format!("{total} 个账号，失败 {failed}"),
                // 全绿没有可看的信息：余额数字在账号列表上，日志里不必按任务间隔重复一遍
                changed: failed > 0,
                next_wake_ms: None,
            }
        }
        TravelRound => {
            let round = match item.account_iid.as_deref() {
                Some(iid) => activity.round_for("schedule", Some(iid)).await,
                None => activity.round("schedule").await,
            };
            events::emit("activity:round", &round.message);
            ScheduleOutcome {
                ok: round.failed == 0,
                detail: round.message,
                changed: round.claimed > 0 || round.departed > 0 || round.failed > 0,
                // 还有账号在路上：到站 + 5 分钟再来领；全都在待派出/上限就给 None，
                // 调度器回落到用户配的间隔
                next_wake_ms: round.next_wake_ms,
            }
        }
        StatusRound => {
            // 只校验不重扫：后台不该替用户改写账号库（与「启动扫描客户端」开关同一口径）。
            // 能续的新有效期由云端/本地凭据给出并写回，续不了的留下失败标记等重新授权。
            let db = db.clone();
            let result =
                crate::app::runtime::blocking(move || crate::app::accounts::refresh_status(&db))
                    .await;
            match result {
                Ok(Ok(report)) => {
                    events::emit("accounts:scanned", ());
                    let need_reauth = report.expired + report.missing_secret;
                    ScheduleOutcome {
                        ok: report.errors.is_empty(),
                        detail: format!(
                            "{} 个账号：云端确认 {} · 回退本机 {} · 需重新授权 {}",
                            report.total, report.cloud_ok, report.cloud_fallback, need_reauth
                        ),
                        // 全绿且到期时间没变化 = 例行心跳，不必每天留一行
                        changed: report.updated > 0 || need_reauth > 0 || !report.errors.is_empty(),
                        next_wake_ms: None,
                    }
                }
                Ok(Err(e)) => ScheduleOutcome {
                    ok: false,
                    detail: e.message.clone(),
                    changed: true,
                    next_wake_ms: None,
                },
                Err(e) => ScheduleOutcome {
                    ok: false,
                    detail: e.to_string(),
                    changed: true,
                    next_wake_ms: None,
                },
            }
        }
        CatalogSync => {
            if !crate::app::config::get().catalog.enabled {
                return ScheduleOutcome {
                    ok: true,
                    detail: "资料库采集已停用".into(),
                    changed: false,
                    next_wake_ms: None,
                };
            }
            match catalog.auto_sync().await {
                Ok(report) => {
                    let failed = report
                        .sources
                        .iter()
                        .filter(|source| source.enabled && source.status == "failed")
                        .count();
                    ScheduleOutcome {
                        ok: failed == 0,
                        detail: format!(
                            "新增 {}、更新 {}、更新记录 {}{}",
                            report.added,
                            report.updated,
                            report.releases,
                            if failed > 0 {
                                format!("；{failed} 个来源失败，详见采集管理")
                            } else {
                                String::new()
                            }
                        ),
                        changed: report.added > 0
                            || report.updated > 0
                            || report.releases > 0
                            || failed > 0,
                        next_wake_ms: None,
                    }
                }
                Err(e) => ScheduleOutcome {
                    ok: false,
                    detail: e.message.clone(),
                    changed: true,
                    next_wake_ms: None,
                },
            }
        }
    }
}

/// 定时触发：执行 + 只在「有变化」时写一条执行记录。
async fn run_schedule(
    db: &Arc<Db>,
    service: &Arc<crate::app::checkin::Service>,
    activity: &Arc<crate::app::activity::Service>,
    catalog: &Arc<crate::app::catalog::Service>,
    item: &crate::app::schedule::Schedule,
) {
    let started = std::time::Instant::now();
    let outcome = execute_schedule(db, service, activity, catalog, item).await;
    // 猫猫旅行：把下一跳定在「到站 + 5 分钟」。写失败不影响这轮结论，
    // 只是退回用户配的间隔（下下跳仍会再查一次状态）。
    if item.action == crate::app::schedule::ScheduleAction::TravelRound {
        let db = db.clone();
        let id = item.id.clone();
        let wake = outcome.next_wake_ms;
        let _ = crate::app::runtime::blocking(move || {
            crate::app::schedule::set_travel_wake(&db, &id, wake)
        })
        .await;
    }
    // 无事可做的心跳轮询不留痕：这类「正常流程」每天能刷出上百行，
    // 真正需要排查时反而把失败记录淹了。服务内部的动作记录也已按同一口径收敛。
    if outcome.changed {
        log::action(
            &format!("schedule.{}", item.id),
            "schedule",
            outcome.ok,
            started.elapsed().as_millis() as u64,
            format!(
                "定时「{}」（{}）：{}",
                item.name,
                item.rule_text(),
                outcome.detail
            ),
        );
    }
}

/// ZCode 活动自动领取（开关 `activity.zcode_auto_claim` **默认关**）：
/// 按配置的间隔（缺省 15 分钟）探测一轮，找到可领的就领第一个——领取会开浏览器
/// 过验证码，所以必须是用户主动打开的开关。间隔每轮重读配置，设置里改完下一轮生效。
pub fn spawn_zcode_auto_claim(service: Arc<crate::app::checkin::Service>) {
    crate::app::runtime::runtime().spawn(async move {
        loop {
            let interval_min = crate::app::config::get().activity.zcode_claim_min.max(1);
            tokio::time::sleep(std::time::Duration::from_secs(interval_min * 60)).await;
            let enabled = crate::app::config::get().activity.zcode_auto_claim;
            if !enabled {
                continue;
            }
            let started = std::time::Instant::now();
            if let Some(line) = service.zcode_auto_claim_round().await {
                log::action(
                    "schedule.zcode_claim",
                    "schedule",
                    true,
                    started.elapsed().as_millis() as u64,
                    format!("ZCode 自动领取：{line}"),
                );
                crate::app::events::emit("zcode:claim", &line);
            }
        }
    });
}

/// 会话索引增量扫描：启动 8 秒后一次，之后按 `sessions.scan_interval_min`（缺省 5 分钟）一轮。
///
/// 不引文件监听：客户端写 WAL 时一次会话会产生大量事件，反而把扫描频率放大；
/// 轮询 + 手动刷新已经能覆盖「外部新增/删除后列表更新」，且不新增 `notify` 依赖。
pub fn spawn_session_scan(service: Arc<crate::app::sessions::Service>) {
    crate::app::runtime::runtime().spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        loop {
            let started = std::time::Instant::now();
            match service.scan().await {
                Ok(report) => {
                    if report.scanned > 0 || report.archived > 0 || !report.errors.is_empty() {
                        log::action(
                            "session_scan",
                            "schedule",
                            report.errors.is_empty(),
                            started.elapsed().as_millis() as u64,
                            format!("{}{}", report.summary(), report.error_detail()),
                        );
                    }
                    crate::app::events::emit("session:scan", &report);
                }
                Err(e) => log::fail("sessions", "session_scan", "定时会话扫描失败", e.evidence()),
            }
            // 正文全文索引跟在扫描后面：扫描只写索引行，索引这步才读正文。
            // 每轮限量 20 条，这轮扫不完的下轮接着来（进度在 facets.fts 里）。
            // 失败只记日志：搜索是增值功能，索引器坏了不能连累扫描循环。
            match service.index_fts(20).await {
                Ok(0) => {}
                Ok(count) => log::log(
                    log::Level::Info,
                    "sessions",
                    format!("正文索引：本轮写入 {count} 条"),
                ),
                Err(e) => log::fail("sessions", "session_fts", "正文索引失败", e.evidence()),
            }
            let interval_min = crate::app::config::get().sessions.scan_interval_min.max(1);
            tokio::time::sleep(std::time::Duration::from_secs(interval_min * 60)).await;
        }
    });
}

/// 本地用量采集：启动 15 秒后跑一次，之后按 `usage.scan_interval_min`（缺省 30 分钟）一轮。
///
/// 只读客户端落盘文件，慢一点没关系；失败只记日志，不影响任何业务。
pub fn spawn_usage_scan(db: Arc<Db>) {
    crate::app::runtime::runtime().spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        loop {
            let db = db.clone();
            match crate::app::runtime::blocking(move || {
                crate::app::usage::scan_all(&db, &crate::app::clients::Roots::system())
            })
            .await
            {
                Ok(Ok(report)) if report.inserted > 0 => log::log(
                    Level::Info,
                    "usage",
                    format!(
                        "用量采集：新增 {} 条（扫描 {}）",
                        report.inserted, report.scanned
                    ),
                ),
                Ok(Ok(_)) => {}
                Ok(Err(e)) | Err(e) => {
                    log::fail("usage", "usage_scan", "用量采集失败", e.evidence())
                }
            }
            // 间隔每轮都读一次配置：设置界面改完，下一轮就按新值走
            let interval_min = crate::app::config::get().usage.scan_interval_min.max(1);
            tokio::time::sleep(std::time::Duration::from_secs(interval_min * 60)).await;
        }
    });
}

/// 事件桥（源侧）：把 lib 层的两个广播源接进统一事件总线
/// （日志实时行 → `log:line`；新领取记录 → `claim:recorded`）。
/// 前端经 `desktop::web` 的 SSE 订阅总线，壳启动时必须调它。
pub fn spawn_source_bridges() {
    crate::app::runtime::runtime().spawn(async move {
        let mut rx = log::subscribe_live();
        loop {
            match rx.recv().await {
                Ok(line) => {
                    crate::app::events::emit("log:line", &line);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });

    // 领取记录是本地台账：签到 / ZCode 活动 / 猫猫旅行任一路径写成功后推一条，
    // 详情面板据此立刻重取，不用等用户点刷新或下一轮轮询。
    crate::app::runtime::runtime().spawn(async move {
        let mut rx = crate::app::checkin::store::subscribe_claims();
        loop {
            match rx.recv().await {
                Ok(iid) => {
                    crate::app::events::emit("claim:recorded", iid);
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

/// 启动自动扫描账号：账号同步在开机后台执行。
///
/// 延后 2 秒再跑：先让窗口上屏，扫描要读多个客户端目录，不该和冷启动抢 IO。
/// 增量扫描本身很快；失败只记日志，不阻塞窗口。
pub fn spawn_startup_scan(db: Arc<Db>) {
    crate::app::runtime::runtime().spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        // 账号状态与凭据的真源已经是云端（`accounts::cloud`），这里只负责
        // 「顺手把本地客户端里的新账号捞进库」。关掉开关的用户走纯浏览器登录，
        // 再扫一遍只会让列表里冒出他没主动添加的账号。
        if !crate::app::config::get().accounts.scan_on_startup {
            log::log(
                Level::Info,
                "accounts",
                "已按设置跳过启动扫描（账号只从浏览器登录添加）".to_string(),
            );
            return;
        }
        let started = std::time::Instant::now();
        match crate::app::runtime::blocking(move || crate::app::accounts::scan_all(&db)).await {
            Ok(Ok(report)) => {
                log::action(
                    "account_scan",
                    "startup",
                    true,
                    started.elapsed().as_millis() as u64,
                    // 跳过数要说出来：用户删过号、客户端还留着登录态时，
                    // 这一行是他唯一能看到「为什么列表里没有它」的依据
                    format!(
                        "启动自动扫描：{} 个账号（新增 {}{}）",
                        report.scanned,
                        report.added,
                        if report.skipped > 0 {
                            format!("，跳过 {} 个已从账号库删除", report.skipped)
                        } else {
                            String::new()
                        }
                    ),
                );
                // 扫描完通知界面重拉列表与「当前登录」
                crate::app::events::emit("accounts:scanned", ());
            }
            Ok(Err(e)) => log::fail("accounts", "account_scan", "启动自动扫描失败", e.evidence()),
            Err(e) => log::fail(
                "accounts",
                "account_scan",
                "启动自动扫描失败",
                format!("kind=io · 原文={e}"),
            ),
        }
    });
}

/// 启动自动同步技能（STAGES §7.1）。开关在 kv `hub.auto_sync`，缺省视为开。
/// 挪到启动 20 秒后执行，别跟账号列表抢首屏；MCP 不参与（见 `skills::sync_all` 的注释）。
pub fn spawn_hub_auto_sync(db: Arc<Db>, hub: Arc<crate::app::hub::Hub>) {
    crate::app::runtime::runtime().spawn(async move {
        let enabled = crate::app::runtime::blocking(move || {
            db.kv_get("hub.auto_sync")
                .ok()
                .flatten()
                .and_then(|v| serde_json::from_str::<bool>(&v).ok())
                .unwrap_or(true)
        })
        .await;
        // 读开关失败按缺省开处理；panic 导致的 Err 也走这一支
        if !enabled.unwrap_or(true) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        let report = crate::app::runtime::blocking(move || crate::app::hub::skills::sync_all(&hub))
            .await
            .unwrap_or_default();
        if report.done() > 0 {
            log::log(
                Level::Info,
                "hub",
                format!("启动自动同步：{}", report.summary()),
            );
        }
    });
}

/// 启动豆包 OpenAI 兼容接口（内嵌 axum，只绑 127.0.0.1）。
/// 首次启动会自动生成 API Key；端口/Key 都存本地 kv。启动失败只记日志不阻塞主流程。
/// 用户上次在设置页手动「停止」过就不自动起——那是明确意图，不该被开机流程覆盖。
pub fn spawn_model_api(db: Arc<Db>) {
    crate::app::runtime::runtime().spawn(async move {
        // 等首屏稳定再绑端口，别和账号列表抢资源
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        match crate::app::model_api::autostart(db).await {
            Ok(Some(info)) => log::log(
                Level::Info,
                "model_api",
                format!("豆包模型接口已启动：127.0.0.1:{}", info.port),
            ),
            Ok(None) => log::log(
                Level::Info,
                "model_api",
                "豆包模型接口上次已被手动停止，本次不自动启动",
            ),
            Err(e) => log::log(
                Level::Warn,
                "model_api",
                format!("豆包模型接口启动失败：{}", e.message),
            ),
        }
    });
}

/// 一次性去重回填：升级后的第一轮把存量行补进新口径（归一化标题/人员/逐源信息），
/// 并做首次全库扫描。60 秒后跑避开启动高峰；锁被占用就静默跳过（auto_sync 会补）。
pub fn spawn_catalog_dedupe_backfill(catalog: Arc<crate::app::catalog::Service>) {
    crate::app::runtime::runtime().spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        if let Err(err) = catalog.run_dedupe_backfill_once().await {
            log::fail("catalog", "catalog_dedupe", "资料库去重回填失败", err.evidence());
        }
    });
}

/// 资料库「最新更新」热刷新：按 hot_interval_min（缺省 15 分钟，0=关闭）拉国内源
/// 最轻页面（时间线/推荐页/首页），页面经 SSE 自动刷新。间隔每轮重读配置；
/// 与全量采集共用互斥锁，挤不进去的本轮直接跳过。
pub fn spawn_catalog_hot_sync(catalog: Arc<crate::app::catalog::Service>) {
    crate::app::runtime::runtime().spawn(async move {
        // 首跑延后 90 秒：避开启动扫描与首屏查询
        tokio::time::sleep(std::time::Duration::from_secs(90)).await;
        let mut first_round = true;
        loop {
            let interval_min = crate::app::config::get().catalog.hot_interval_min;
            if interval_min == 0 {
                // 用户关掉了热刷新：低频探望，配置改回来下一轮生效
                tokio::time::sleep(std::time::Duration::from_secs(300)).await;
                first_round = true;
                continue;
            }
            let wait = if first_round { 0 } else { interval_min.max(1) };
            if wait > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(wait * 60)).await;
            }
            first_round = false;
            let started = std::time::Instant::now();
            match catalog.hot_sync().await {
                Ok(Some(report)) => {
                    if report.added > 0 || report.updated > 0 {
                        log::log(
                            Level::Info,
                            "catalog",
                            format!(
                                "最新更新热刷新：新增 {} · 更新 {} · 发行 {} 条（{}）",
                                report.added,
                                report.updated,
                                report.releases,
                                crate::app::log::fmt_ms(started.elapsed().as_millis() as u64)
                            ),
                        );
                    }
                }
                Ok(None) => {}
                Err(_) => {} // hot_sync 内部已落失败日志
            }
        }
    });
}
