//! 后台常驻任务：调度器、启动扫描、活动轮询、事件桥。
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
    sessions: Arc<crate::app::sessions::Service>,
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
                let sessions = sessions.clone();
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
                            run_schedule(&db, &service, &activity, &catalog, &sessions, &item).await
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

            // 睡到最近一条规则的下次执行时刻。
            //
            // 上下界都是防死循环的硬约束：下限 5 秒，规则写错（或时钟回拨）导致
            // 「永远 due」时，循环也只会每 5 秒醒一次，不会把平台接口打成空转；
            // 上限 30 分钟兜底，防止时钟跳变漏事件。
            let wait_ms = next_wait_ms(next_at, now);
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_millis(wait_ms)) => {},
                _ = crate::app::schedule::changed() => {},
            }
        }
    });
}

/// 两次判定之间的等待毫秒数：睡到最近的下次执行时刻，夹在 5 秒到 30 分钟之间。
fn next_wait_ms(
    next_at: Option<chrono::DateTime<chrono::Local>>,
    now: chrono::DateTime<chrono::Local>,
) -> u64 {
    next_at
        .map(|next| (next - now).num_milliseconds())
        .unwrap_or(30 * 60 * 1000)
        .clamp(5_000, 30 * 60 * 1000) as u64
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

/// 一轮额度刷新的聚合结果。`payload` 就是 `quota:refreshed` 的 JSON 形状：
/// iid → 该账号的模型额度数组；没拿到任何额度的账号不进 payload。
#[derive(Debug, Default)]
struct QuotaRound {
    /// 拿到至少一条额度的账号数
    success: usize,
    /// 两档都没数据且没有失败的账号数
    empty: usize,
    /// 一档额度都没拿到且至少有一次失败的账号数
    failed: usize,
    payload: std::collections::HashMap<String, Vec<crate::app::model_quota::ModelFreeQuota>>,
}

impl QuotaRound {
    /// 收齐一个账号的两档探测再归类：有数据优先算成功，
    /// 全空但失败过算失败，否则算无数据。三类相加即账号总数。
    fn record_account<E>(
        &mut self,
        iid: &str,
        results: Vec<std::result::Result<Option<crate::app::model_quota::ModelFreeQuota>, E>>,
    ) {
        let mut rows = Vec::new();
        let mut had_error = false;
        for result in results {
            match result {
                Ok(Some(quota)) => rows.push(quota),
                Ok(None) => {}
                Err(_) => had_error = true,
            }
        }
        if !rows.is_empty() {
            self.success += 1;
            self.payload.insert(iid.to_string(), rows);
        } else if had_error {
            self.failed += 1;
        } else {
            self.empty += 1;
        }
    }

    fn detail(&self) -> String {
        format!(
            "{} 个账号：成功 {} · 无数据 {} · 失败 {}",
            self.success + self.empty + self.failed,
            self.success,
            self.empty,
            self.failed
        )
    }
}

pub(crate) async fn execute_schedule(
    db: &Arc<Db>,
    service: &Arc<crate::app::checkin::Service>,
    activity: &Arc<crate::app::activity::Service>,
    catalog: &Arc<crate::app::catalog::Service>,
    sessions: &Arc<crate::app::sessions::Service>,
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
            let round = activity.round("schedule").await;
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
        SessionScan => {
            match sessions.scan().await {
                Ok(report) => {
                    events::emit("session:scan", &report);
                    // 正文索引跟在扫描后面；失败只记日志，不能连累扫描
                    match sessions.index_fts(20).await {
                        Ok(0) | Err(_) => {}
                        Ok(count) => log::log(
                            Level::Info,
                            "sessions",
                            format!("正文索引：本轮写入 {count} 条"),
                        ),
                    }
                    ScheduleOutcome {
                        ok: report.errors.is_empty(),
                        detail: format!("{}{}", report.summary(), report.error_detail()),
                        changed: report.scanned > 0 || !report.errors.is_empty(),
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
        ZcodeClaim => {
            // 新口径：到点的账号先上报激活再查可领套餐，需要验证时推 `zcode:captcha`
            // 给界面，提交（带验证码参数）与记账都在 `run_claim`。
            let line =
                crate::app::zcode::claim::auto_claim_round(db.clone(), service.http().clone()).await;
            match line {
                Some(line) => {
                    events::emit("zcode:claim", &line);
                    ScheduleOutcome {
                        ok: true,
                        detail: line,
                        changed: true,
                        next_wake_ms: None,
                    }
                }
                None => ScheduleOutcome {
                    ok: true,
                    detail: "没有到点可领的账号".into(),
                    changed: false,
                    next_wake_ms: None,
                },
            }
        }
        ZcodeQuota => {
            // 账号清单是同步 DB 读；刷新是 async（内部还会再进 blocking 取凭据），
            // 必须留在 async 上下文里跑，不能塞进 blocking 闭包里 await。
            let listed = crate::app::runtime::blocking({
                let db = db.clone();
                move || crate::app::zcode::store::visible_targets(&db, None, true)
            })
            .await
            .and_then(|rows| rows);
            match listed {
                Ok(rows) if rows.is_empty() => ScheduleOutcome {
                    ok: true,
                    detail: "没有 ZCode 账号".into(),
                    changed: false,
                    next_wake_ms: None,
                },
                Ok(rows) => {
                    let report = crate::app::zcode::quota::refresh_batch(
                        db.clone(),
                        service.http().clone(),
                        &rows,
                        "schedule",
                    )
                    .await;
                    ScheduleOutcome {
                        ok: report.failed == 0,
                        detail: report.message,
                        changed: report.refreshed > 0,
                        next_wake_ms: None,
                    }
                }
                Err(e) => ScheduleOutcome {
                    ok: false,
                    detail: e.message,
                    changed: true,
                    next_wake_ms: None,
                },
            }
        }
        StartupScan => {
            let db = db.clone();
            let result =
                crate::app::runtime::blocking(move || crate::app::accounts::scan_all(&db)).await;
            match result {
                Ok(Ok(report)) => {
                    events::emit("accounts:scanned", ());
                    ScheduleOutcome {
                        ok: true,
                        detail: format!(
                            "扫描 {} 个账号（新增 {}，跳过 {}）",
                            report.scanned, report.added, report.skipped
                        ),
                        changed: report.added > 0 || report.skipped > 0,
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
        TokenRefresh => {
            let db = db.clone();
            let result = crate::app::runtime::blocking(move || {
                let iids: Vec<String> = crate::app::accounts::repo::list(&db)?
                    .into_iter()
                    .map(|account| account.iid)
                    .collect();
                crate::app::accounts::credential_refresh::refresh_credentials(&db, &iids)
            })
            .await;
            match result {
                Ok(Ok(report)) => {
                    if report.refreshed > 0 || report.failed > 0 {
                        events::emit("accounts:scanned", ());
                    }
                    ScheduleOutcome {
                        ok: report.failed == 0,
                        detail: format!(
                            "{} 个账号：刷新 {} · 已最新 {} · 需重新授权 {} · 不支持 {} · 失败 {}",
                            report.total,
                            report.refreshed,
                            report.up_to_date,
                            report.need_reauth,
                            report.unsupported,
                            report.failed
                        ),
                        changed: report.refreshed > 0
                            || report.need_reauth > 0
                            || report.failed > 0,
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
        QuotaRefresh => {
            // 账号清单是同步 DB 读；probe 是 async（内部还会再进 blocking 取凭据），
            // 必须留在 async 上下文里跑，不能塞进 blocking 闭包里 await。
            let listed = crate::app::runtime::blocking({
                let db = db.clone();
                move || {
                    Ok::<Vec<crate::app::accounts::AccountView>, crate::app::error::AppError>(
                        crate::app::accounts::repo::list(&db)?
                            .into_iter()
                            .filter(|account| {
                                account.enabled
                                    && account.has_secret
                                    && crate::app::providers::platform_of(&account.iid)
                                        == Some("workbuddy")
                            })
                            .collect::<Vec<_>>(),
                    )
                }
            })
            .await;
            let rows = match listed {
                Ok(Ok(rows)) => rows,
                Ok(Err(e)) => {
                    return ScheduleOutcome {
                        ok: false,
                        detail: e.message.clone(),
                        changed: true,
                        next_wake_ms: None,
                    }
                }
                Err(e) => {
                    return ScheduleOutcome {
                        ok: false,
                        detail: e.to_string(),
                        changed: true,
                        next_wake_ms: None,
                    }
                }
            };
            // 与手动「一键刷新」是同一个函数：逐账号推额度、账号行与进度，两版一起刷。
            // 定时轮只刷启用账号，所以名单在上面先筛好。
            let batch = crate::app::model_quota::batch_id();
            let outcome = service
                .refresh_model_quota_batch(&rows, crate::app::model_quota::Edition::Both, &batch)
                .await;
            let mut round = QuotaRound::default();
            for account in &outcome.probed {
                round.record_account(&account.iid, account.results.clone());
            }
            // 取不到 uid 而被跳过的账号一次请求都没发：没有数据，也不算失败
            round.empty += outcome.skipped.len();
            // 整轮结束仍推一次聚合结果：只认这一条的界面拿得到完整快照，
            // 逐账号推送只是让读数更早出现（前端按 iid 合并，重复下发幂等）。
            events::emit("quota:refreshed", &round.payload);
            ScheduleOutcome {
                ok: round.failed == 0,
                detail: round.detail(),
                changed: round.success > 0,
                next_wake_ms: None,
            }
        }
        RotationRound => {
            let db = db.clone();
            // 与命令层同源：轮换要写客户端登录态，roots 必须取会话服务那份。
            let roots = sessions.roots().clone();
            let result = crate::app::runtime::blocking(move || {
                crate::app::accounts::rotation::rotate(
                    &db,
                    &roots,
                    &crate::app::accounts::rotation::RotationOptions::default(),
                    |d| std::thread::sleep(d),
                )
            })
            .await;
            match result {
                Ok(Ok(report)) => {
                    events::emit("rotation:progress", &report);
                    ScheduleOutcome {
                        ok: report.failed == 0,
                        detail: format!(
                            "{} 个账号：切换 {} · 失败 {} · 跳过 {} · 恢复 {}",
                            report.total,
                            report.switched,
                            report.failed,
                            report.skipped,
                            report.restored
                        ),
                        changed: report.switched > 0 || report.failed > 0,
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
    }
}

/// 定时触发：执行 + 只在「有变化」时写一条执行记录。
async fn run_schedule(
    db: &Arc<Db>,
    service: &Arc<crate::app::checkin::Service>,
    activity: &Arc<crate::app::activity::Service>,
    catalog: &Arc<crate::app::catalog::Service>,
    sessions: &Arc<crate::app::sessions::Service>,
    item: &crate::app::schedule::Schedule,
) {
    let started = std::time::Instant::now();
    let outcome = execute_schedule(db, service, activity, catalog, sessions, item).await;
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

/// 技能 / MCP 实时同步：文件一变就刷新界面，库变了再按开关自动分发。
///
/// 旧行为是「启动 20 秒后跑一次」，用户改了技能库或平台目录要重启才看得到。
/// 现在常驻轮询变更签名（只 stat 元数据，不读内容）：签名变了推 `hub:changed`，
/// 前端据此重取快照；库变了且开关开着，顺带把落后于库的平台副本刷新一遍。
/// 间隔由 `[hub] watch_interval_secs` 决定（账号配置页可改，0 = 仅启动时同步）。
/// MCP 不参与自动分发（没有中心库，判断不了归属），但它的变化同样会刷新界面。
pub fn spawn_hub_watch(db: Arc<Db>, hub: Arc<crate::app::hub::Hub>) {
    crate::app::runtime::runtime().spawn(async move {
        // 先按老规矩等 20 秒，别跟首屏抢 IO；这一轮同时补上「应用关着时改的库」
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;

        if auto_sync_enabled(&db).await {
            let report = sync_now(hub.clone()).await;
            if report.done() > 0 {
                log::log(
                    Level::Info,
                    "hub",
                    format!("启动自动同步：{}", report.summary()),
                );
            }
        }

        // 基线取在启动同步之后：同步自己写出来的文件不该算「用户改动」
        let mut last = hub_signature(hub.clone()).await;
        loop {
            // 每轮重读间隔：账号配置页改完立即生效，不用重启
            let interval = crate::app::config::get().hub.watch_interval_secs.min(60);
            if interval == 0 {
                // 关闭实时检测：保持常驻空转（改回非 0 后下一轮生效）
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                continue;
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
            let now = hub_signature(hub.clone()).await;
            if now == last {
                continue;
            }
            let library_changed = now.library != last.library;
            last = now;
            // 平台侧或库变了：先让界面立刻看到最新状态
            crate::app::events::emit("hub:changed", ());
            if !library_changed || !auto_sync_enabled(&db).await {
                continue;
            }
            let report = sync_now(hub.clone()).await;
            if report.done() == 0 {
                continue;
            }
            log::log(
                Level::Info,
                "hub",
                format!("技能自动同步：{}", report.summary()),
            );
            // 同步刚写了平台目录：基线推到最新，免得下一轮把这次写入
            // 当成新的外部改动再刷一遍
            last = hub_signature(hub.clone()).await;
            crate::app::events::emit("hub:changed", ());
        }
    });
}

/// 自动同步开关在 kv `hub.auto_sync`，缺省视为开；读失败也按开处理。
async fn auto_sync_enabled(db: &Arc<Db>) -> bool {
    let db = db.clone();
    crate::app::runtime::blocking(move || {
        db.kv_get("hub.auto_sync")
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_str::<bool>(&v).ok())
            .unwrap_or(true)
    })
    .await
    .unwrap_or(true)
}

async fn hub_signature(hub: Arc<crate::app::hub::Hub>) -> crate::app::hub::Signature {
    crate::app::runtime::blocking(move || crate::app::hub::signature(&hub))
        .await
        .unwrap_or_default()
}

async fn sync_now(hub: Arc<crate::app::hub::Hub>) -> crate::app::hub::DeployReport {
    crate::app::runtime::blocking(move || crate::app::hub::skills::sync_all(&hub))
        .await
        .unwrap_or_default()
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

/// ZCode 运行状态监测：每 5 秒看一次「客户端是否在跑 + 登录文件指纹」，
/// 有变化才算状态、推 `zcode:state`。界面上的运行胶囊与「当前登录」靠它保持实时。
///
/// 与调度器任务（`zcode_quota`）各管一件事：这里只读本机文件，不打平台接口，
/// 所以不进调度器——调度器的节奏是分钟级，状态胶囊要的是秒级。
pub fn spawn_zcode_watch(db: Arc<Db>) {
    crate::app::runtime::runtime().spawn(async move {
        // 先等首屏稳定（与调度器同一口径），再取基线
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        // 监测闭包要把它带进阻塞线程：包一层共享，循环里每轮借用同一份
        let provider = std::sync::Arc::new(crate::app::providers::zcode::ZCodeProvider::new());
        let mut last = crate::app::zcode::store::sample(&provider);
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let now = crate::app::zcode::store::sample(&provider);
            if now == last {
                continue;
            }
            last = now;
            let read = db.clone();
            let provider = provider.clone();
            match crate::app::runtime::blocking(move || {
                crate::app::zcode::store::state(&read, &provider)
            })
            .await
            {
                Ok(Ok(state)) => crate::app::events::emit("zcode:state", &state),
                Ok(Err(e)) | Err(e) => log::log(
                    Level::Warn,
                    "zcode",
                    format!("刷新 ZCode 运行现状失败：{}", e.message),
                ),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

    /// 事件 payload 的纯聚合测试：不发网络，只验证 iid → 模型数组这一形状，
    /// 以及部分失败时已拿到的数据仍然整轮推出去。
    #[test]
    fn quota_round_payload_shape_is_iid_to_model_rows() {
        use crate::app::model_quota::ModelFreeQuota;

        let mut round = QuotaRound::default();
        let hy4 = ModelFreeQuota {
            model: "hy4flash-free".into(),
            label: "Hy4 flash".into(),
            percent: 46.0,
            resets_at: Some(1_800_000_000_000),
            read_at: Some(1_800_000_000_000),
            exhausted: false,
        };
        let ds = ModelFreeQuota {
            model: "deepseek-v4.1-flash".into(),
            label: "DeepSeek V4.1 Flash".into(),
            percent: 100.0,
            resets_at: None,
            read_at: Some(1_800_000_000_000),
            exhausted: true,
        };
        round.record_account(
            "workbuddy:u1",
            vec![Ok::<_, ()>(Some(hy4)), Ok::<_, ()>(Some(ds))],
        );
        round.record_account(
            "workbuddy:u2@intl",
            vec![Ok::<_, ()>(None), Ok::<_, ()>(None)],
        );
        round.record_account(
            "workbuddy:u3",
            vec![Err("渠道校验未通过"), Err("渠道校验未通过")],
        );
        // 一档成功、一档失败：算成功，已拿到的那档照常进 payload。
        let partial = ModelFreeQuota {
            model: "hy4flash-free".into(),
            label: "Hy4 flash".into(),
            percent: 7.0,
            resets_at: None,
            read_at: None,
            exhausted: false,
        };
        round.record_account(
            "workbuddy:u4",
            vec![Ok::<_, ()>(Some(partial)), Err(())],
        );

        assert_eq!(round.detail(), "4 个账号：成功 2 · 无数据 1 · 失败 1");
        let value = serde_json::to_value(&round.payload).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 2, "无数据/全失败的账号不进 payload");
        let rows = value["workbuddy:u1"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "同账号两个模型按探测顺序聚合");
        assert_eq!(rows[0]["model"], "hy4flash-free");
        assert_eq!(rows[0]["label"], "Hy4 flash");
        assert_eq!(rows[0]["percent"], 46.0);
        assert_eq!(rows[1]["model"], "deepseek-v4.1-flash");
        assert_eq!(rows[1]["exhausted"], true);
        assert_eq!(value["workbuddy:u4"].as_array().unwrap().len(), 1);
        assert!(value["workbuddy:u2@intl"].is_null());
        assert!(value["workbuddy:u3"].is_null());
    }

    /// 调度循环的等待必须被夹住：永远 due 的规则最多 5 秒醒一次，
    /// 没有下次时刻时最多睡 30 分钟——两条都是打破死循环的硬约束。
    #[test]
    fn scheduler_wait_is_clamped_on_both_ends() {
        let now = Local.with_ymd_and_hms(2026, 12, 3, 8, 0, 0).unwrap();
        assert_eq!(next_wait_ms(Some(now), now), 5_000, "过期时刻不能空转");
        assert_eq!(
            next_wait_ms(Some(now - chrono::Duration::minutes(5)), now),
            5_000
        );
        assert_eq!(next_wait_ms(None, now), 30 * 60 * 1000);
        assert_eq!(
            next_wait_ms(Some(now + chrono::Duration::hours(5)), now),
            30 * 60 * 1000
        );
        assert_eq!(
            next_wait_ms(Some(now + chrono::Duration::seconds(90)), now),
            90_000
        );
    }
}
