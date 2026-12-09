//! 签到与积分的编排层：查状态 → 判幂等 → 调接口 → 记台账。
//!
//! 三条顺序不能改（`docs/phase-3-checkin.md` §4.2）：
//!   **日期检测 → 账号状态校验 → 调用签到接口**
//!
//! 幂等只有一道防线：`daily_marks`。它必须在**调接口之前**检查、
//! 在**成功之后**写入、失败**不写**。这一条错了，用户一天会被扣好几次。

pub mod store;

pub use store::{SqliteCheckin, SqliteLedger};

use crate::app::accounts::{self, AccountView};
use crate::app::clock::Clock;
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::log::{self, Item, Outcome};
use crate::app::net::Http;
use crate::app::progress;
use crate::app::providers;
use crate::app::runtime::blocking;
use crate::contracts::{CheckinStore, Ledger};
use crate::types::{ActionResult, CreditSnapshot, StatusResult};
use chrono::{DateTime, Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::Semaphore;

/// 批次号：同一批的逐账号记录挂在同一个 id 下，事后能整批捞出来。
fn batch_id() -> String {
    format!("batch-{}", Local::now().format("%Y%m%d-%H%M%S"))
}

/// 写一条逐账号记录。**成功也要写**——成功那行要能看出耗时和奖励，
/// 否则「全绿」和「全都没跑」在日志里长得一样。
fn record(
    subject: &str,
    step: &str,
    outcome: Outcome,
    reason: &str,
    evidence: &str,
    started: std::time::Instant,
    batch: Option<&str>,
) {
    let mut item = Item::new("签到", subject, outcome)
        .step(step)
        .reason(reason)
        .evidence(evidence)
        .ms(started.elapsed().as_millis() as u64);
    if let Some(batch) = batch {
        item = item.batch(batch);
    }
    log::item(item);
}

/// 批次收尾：`成功 + 跳过 + 失败` 必须等于 `总计`，所以跳过用减法算——
/// 三个数字对不上就说明有账号既没成功也没被计进失败，那是记录漏了。
fn finish_batch(
    action: &str,
    batch_id: &str,
    total: usize,
    round: &RoundResult,
    failures: &[String],
    trigger: &str,
    started: std::time::Instant,
) {
    let skipped = total.saturating_sub(round.success + round.failed);
    let detail = if failures.is_empty() {
        String::new()
    } else {
        format!(" | 失败明细: {}", failures.join("；"))
    };
    log::action(
        action,
        trigger,
        round.failed == 0,
        started.elapsed().as_millis() as u64,
        format!(
            "批次 {batch_id} 结束 | 总计={total} | 成功={} | 跳过={skipped} | 失败={}{detail}",
            round.success, round.failed
        ),
    );
}

/// 写盘失败的兜底：不中断签到流程，但必须留痕（红线：不裸吞写盘错误）。
/// 日志只带平台前缀，不带完整 iid——界面与日志不显示 uid。
fn log_write_failure(what: &str, scope: &str, e: AppError) {
    crate::app::log::log(
        crate::app::log::Level::Warn,
        "checkin",
        format!("{what}（{scope}）：{}", e.message),
    );
}

/// 日志里只留平台前缀，不出现完整 iid。
fn platform_scope(iid: &str) -> String {
    iid.split(':').next().unwrap_or(iid).to_string()
}

/// 「领取请求可能已发出、但结果不确定」的错误类别。
///
/// 这些失败后保留 `reserved`，让下一轮只回查、不重复领取；其余（凭证失效 / 活动
/// 关闭 / 配置无效 / 限流等）确定没有提交出去，直接清除标记，不挡用户重试。
/// 限流（429）不算：平台明确拒了，等于没提交。
fn uncertain_submit(kind: ErrorKind) -> bool {
    // 只有「请求可能已发出、但没拿到响应」才需要保留 reserved 等下一轮回查：
    // 典型是超时 / 连接中断。平台明确回了 4xx/5xx（Provider）说明这一发已经落地，
    // 失败就是失败，清掉标记让用户还能手动重试；否则一次 500 会把账号锁一整天。
    matches!(kind, ErrorKind::Io | ErrorKind::Sqlite)
}

/// 定时轮询的平台节流判定：距上次成功查询不足平台最小间隔 → 本轮跳过。
///
/// - `min_minutes = 0`：平台不设限，跟随全局任务间隔；
/// - `last_ok_at` 为空：从没查成功过，本轮必须查（不能让新账号一直等着）。
fn throttled(min_minutes: u64, last_ok_at: Option<i64>, now_ms: i64) -> bool {
    if min_minutes == 0 {
        return false;
    }
    match last_ok_at {
        Some(at) => now_ms.saturating_sub(at) < (min_minutes as i64) * 60_000,
        None => false,
    }
}

/// 「签到 · 积分」里单个账号的签到归属。五类互斥，加起来等于总数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckinSlot {
    Signed,
    Already,
    NotApplicable,
    Deferred,
    Failed,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 一个账号的积分查询结果。用具名结构而不是元组：ts-rs 对元组里的类型不生成 import。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountCredit {
    pub iid: String,
    pub snapshot: CreditSnapshot,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 「签到 · 积分」一轮的统计。
///
/// 积分失败明细不在这里——逐账号在 `credits` 的 `error` 字段里，界面按行显示。
/// `signed + already + not_applicable + deferred + checkin_failed` 恒等于 `total`。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RefreshRoundReport {
    /// 逐账号的余额结果，顺序 = 完成顺序
    pub credits: Vec<AccountCredit>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: usize,
    /// 本次真的提交并签成功
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub signed: usize,
    /// 今日已签（本地标记或平台结论），**没有重复提交**
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub already: usize,
    /// 平台没有签到玩法，或用户在设置里关掉了这个软件的签到
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub not_applicable: usize,
    /// 本轮积分查询失败，签到留到下一轮（不拿坏凭据去撞签到接口）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub deferred: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub checkin_failed: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ms: u64,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 一轮轮询的统计。界面只拿它拼一句提示文案。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoundResult {
    pub new_day: bool,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub scanned: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub due: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub success: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub already: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub failed: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub waiting: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub skipped: usize,
    /// 本轮结束时刻（RFC3339），落 kv 供界面显示「上一轮」
    pub at: String,
    pub message: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 跨账号的一条领取记录（日志页「最近领取」用）。
#[derive(Debug, Clone, Serialize)]
pub struct RecentClaim {
    pub iid: String,
    /// 展示名（已脱敏/别名）
    pub name: String,
    pub source: String,
    pub amount: Option<f64>,
    pub description: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub claimed_at: i64,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 详情面板要的数据。**全部来自本地库**，点开一行才查，不打接口。
#[derive(Debug, Clone, Serialize)]
pub struct AccountDetail {
    pub balance: Option<f64>,
    /// 契约 6：当天最新看到的余额 − 当天首笔基线
    pub today_delta: Option<f64>,
    pub lots: Vec<crate::types::CreditLot>,
    pub claims: Vec<store::CreditClaim>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub next_at: Option<i64>,
    pub checked_in: bool,
    /// 今天真正签到的时刻（不是刷新时刻）
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub checked_at: Option<i64>,
    /// 额度窗口：名称 → 已用百分比
    pub quota: std::collections::BTreeMap<String, f64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub quota_at: Option<i64>,
}

#[derive(Clone)]
pub struct Service {
    db: Arc<Db>,
    http: Arc<dyn Http>,
    clock: Arc<dyn Clock>,
}

impl Service {
    pub fn new(db: Arc<Db>, http: Arc<dyn Http>, clock: Arc<dyn Clock>) -> Self {
        Self { db, http, clock }
    }

    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    /// 网络层：ZCode 账号库的额度 / 资格 / 领取与编排共用同一个 HTTP 客户端
    /// （同一份超时与系统代理配置），不各自再建。
    pub fn http(&self) -> &Arc<dyn Http> {
        &self.http
    }

    /// 取账号视图与凭据包。凭据只在这一次调用里存在，不往外传。
    async fn load(&self, iid: &str) -> Result<(AccountView, accounts::credential::Credential)> {
        accounts::load_credential(self.db.clone(), iid).await
    }

    fn provider_of(iid: &str) -> Result<Box<dyn providers::Provider>> {
        providers::for_iid(iid)
            .ok_or_else(|| AppError::new(ErrorKind::Unsupported, "这个平台的账号暂不支持该操作"))
    }

    /// 查签到状态。免签到的平台只查积分，不去「看」签到状态。
    pub async fn status(&self, iid: &str) -> Result<StatusResult> {
        let (view, cred) = self.load(iid).await?;
        let provider = Self::provider_of(iid)?;
        let cooldown = provider.cooldown_hours();
        let requires = provider.requires_checkin();
        let (result, quota) = if requires {
            (provider.status(&cred, self.http.as_ref()).await?, None)
        } else {
            let snapshot = provider.credits(&cred, self.http.as_ref()).await?;
            // StatusResult 没有 quota 字段，额度得单独带下去，否则这一发会把刚查到的
            // 窗口百分比丢掉，列表只能显示上一次的旧值。
            let quota = Self::quota_map(&snapshot);
            (
                StatusResult {
                    checked_in: None,
                    summary: snapshot.summary,
                    balance: snapshot.balance,
                    lots: snapshot.lots,
                    next_at: None,
                },
                quota,
            )
        };
        self.persist(iid, &result, quota).await;
        self.apply_checkin_verdict(iid, result.checked_in, cooldown)
            .await;
        if requires && result.next_at.is_none() {
            self.fallback_next_at(iid, cooldown).await;
        }
        let _ = view;
        Ok(result)
    }

    /// 把平台给出的签到结论落到本地去重表。**唯一的落地实现**，状态查询与积分查询共用。
    ///
    /// 本工具没签过（用户在官方客户端签的）时，不补标记列表会一直停在「待查询」，
    /// 每轮轮询还会再问一次接口；平台明确说没签也要记下来，否则早上打开每个账号
    /// 都只显示「待查询」。只认接口明确给的 true/false——None 是「没观察到」，别猜。
    ///
    /// 冷却为 0 的平台按自然日去重，平台说「没签」不足以推翻本地已落地的当日标记
    /// （可能是时区口径差），所以只在有冷却小时数时才校正。
    async fn apply_checkin_verdict(&self, iid: &str, verdict: Option<bool>, cooldown: u32) {
        match verdict {
            Some(true) => {
                if let Err(e) = self.mark_today(iid).await {
                    log_write_failure("写入去重标记失败", &platform_scope(iid), e);
                }
            }
            Some(false) => {
                if cooldown > 0 {
                    let db = self.db.clone();
                    let clock = self.clock.clone();
                    let key = iid.to_string();
                    match blocking(move || {
                        SqliteCheckin::new(&db).clear_today_mark(&key, clock.as_ref())
                    })
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) | Err(e) => {
                            log_write_failure("校正签到标记失败", &platform_scope(iid), e)
                        }
                    }
                }
                self.note_unchecked(iid).await;
            }
            None => {}
        }
    }

    /// 额度窗口转成有序表：CreditView 按 BTreeMap 存，界面显示顺序才稳定。
    fn quota_map(snapshot: &CreditSnapshot) -> Option<std::collections::BTreeMap<String, f64>> {
        snapshot.quota.as_ref().map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), *value))
                .collect()
        })
    }

    /// 只查积分（高频刷新走这条）。
    ///
    /// 平台若在这一发里**顺带**给出了签到结论（`CreditSnapshot::checked_in`），
    /// 一并落到本地去重表——不多打任何接口。接口分离的平台留 `None`，行为不变。
    pub async fn credits(&self, iid: &str) -> Result<CreditSnapshot> {
        self.credits_with_rescan(iid, false).await
    }

    /// 手动刷新允许「客户端已续过票据 → 重扫一次再试」；定时轮询不重扫，
    /// 后台不替用户改写账号库（与「启动扫描客户端」开关同一口径）。
    async fn credits_with_rescan(&self, iid: &str, allow_rescan: bool) -> Result<CreditSnapshot> {
        let (_, cred) = self.load(iid).await?;
        let provider = Self::provider_of(iid)?;
        let snapshot = match provider.credits(&cred, self.http.as_ref()).await {
            Ok(snapshot) => snapshot,
            Err(e) if allow_rescan
                && matches!(e.kind, ErrorKind::AuthExpired)
                && provider.scannable() =>
            {
                let db = self.db.clone();
                let key = crate::app::providers::client_key_of(iid).to_string();
                crate::app::runtime::blocking(move || {
                    crate::app::accounts::scan::scan_platform(&db, &key)
                })
                .await??;
                let (_, fresh) = self.load(iid).await?;
                provider.credits(&fresh, self.http.as_ref()).await?
            }
            Err(e) => return Err(e),
        };
        if let Some(balance) = snapshot.balance {
            self.note_balance(iid, balance).await;
        }
        let quota = Self::quota_map(&snapshot);
        self.note_view(iid, quota, snapshot.lots.clone(), snapshot.balance)
            .await;
        self.apply_checkin_verdict(iid, snapshot.checked_in, provider.cooldown_hours())
            .await;
        Ok(snapshot)
    }

    /// 「签到 · 积分」：一个按钮走完两件事——先刷平台余额，再对**今天还没签**的账号签到。
    ///
    /// 为什么合并：两件事对同一批账号、同一份凭据、同一个并发预算，分成两个按钮
    /// 用户得记住先点哪个，而且刷完积分再点签到会把同一批凭据再读一遍。
    ///
    /// 已签不重复触发的判据有三层，缺一不可：
    ///   1. 本地 `daily_marks`（权威，本工具签过的记在这）；
    ///   2. 平台在积分那一发顺带给的结论（ima 这种同源平台，零新增请求）；
    ///   3. `checkin_traced` 内部的 marked/reserved 二次幂等 + provider 自己的状态检查。
    ///
    /// 积分查询失败的账号本轮不签：拿一份读不出来的凭据去撞签到接口，
    /// 只会多一次风控样本，留到下一轮更划算。
    pub async fn refresh_round(&self, iids: &[String], trigger: &str) -> RefreshRoundReport {
        let accounts = self.accounts().await.unwrap_or_default();
        let live: std::collections::HashMap<&str, &crate::app::accounts::AccountView> = accounts
            .iter()
            .filter(|a| a.enabled && a.has_secret)
            .map(|a| (a.iid.as_str(), a))
            .collect();
        let wanted: Vec<String> = iids
            .iter()
            .filter(|iid| live.contains_key(iid.as_str()))
            .cloned()
            .collect();
        let total = wanted.len();
        let batch_id = batch_id();
        let started = std::time::Instant::now();
        let names = self.account_names().await;
        let (max_concurrent, gap_ms) = self.checkin_limits().await;
        let mut report = RefreshRoundReport {
            total,
            ..Default::default()
        };
        if total == 0 {
            return report;
        }
        progress::start("checkin_refresh", &batch_id, total);

        let allow_rescan = trigger != "schedule";
        let semaphore = Arc::new(Semaphore::new(max_concurrent));
        let mut tasks = tokio::task::JoinSet::new();
        for (index, iid) in wanted.iter().enumerate() {
            let service = self.clone();
            let permit = semaphore.clone();
            let batch = batch_id.clone();
            let iid = iid.clone();
            let name = names.get(iid.as_str()).cloned();
            let requires = live
                .get(iid.as_str())
                .map(|a| a.requires_checkin)
                .unwrap_or(false);
            tasks.spawn(async move {
                let _permit = permit.acquire_owned().await.ok();
                let account_started = std::time::Instant::now();
                // ① 积分（ima 这类平台的签到结论也在这一发里落地）
                let snapshot = match service.refresh_snapshot(&iid, allow_rescan).await {
                    Ok(snapshot) => {
                        service.health_ok(&iid).await;
                        snapshot
                    }
                    Err(e) => {
                        service.health_fail(&iid, e.kind).await;
                        let subject = name.clone().unwrap_or_else(|| platform_scope(&iid));
                        log::item(
                            Item::new("签到 · 积分", &subject, Outcome::of_error(e.kind))
                                .step("查询积分")
                                .evidence(e.evidence())
                                .batch(&batch)
                                .ms(account_started.elapsed().as_millis() as u64),
                        );
                        CreditSnapshot {
                            summary: e.message.clone(),
                            error: Some(e.message),
                            balance: None,
                            lots: None,
                            quota: None,
                            checked_in: None,
                        }
                    }
                };

                // ② 签到：只在「有玩法 + 今天没签 + 这一发凭据是好的」时提交。
                // 「显示签到」是入口可见性，不拦手动动作；自动任务的开关由 task_resolver 裁决。
                let verdict = if !requires {
                    CheckinSlot::NotApplicable
                } else if snapshot.error.is_some() {
                    CheckinSlot::Deferred
                } else if snapshot.checked_in == Some(true) || service.marked_today(&iid).await {
                    CheckinSlot::Already
                } else {
                    match service.checkin_traced(&iid, Some(&batch)).await.1 {
                        Ok(result) if result.ok && !result.already => CheckinSlot::Signed,
                        Ok(result) if result.ok => CheckinSlot::Already,
                        Ok(_) => CheckinSlot::Failed,
                        Err(_) => CheckinSlot::Failed,
                    }
                };
                // 一行做完就推一行，界面不必等整批
                crate::app::accounts::emit_account(service.db.clone(), &iid).await;
                (iid, snapshot, verdict)
            });
            if gap_ms > 0 && index + 1 < wanted.len() {
                tokio::time::sleep(std::time::Duration::from_millis(gap_ms)).await;
            }
        }

        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((iid, snapshot, verdict)) => {
                    match verdict {
                        CheckinSlot::Signed => report.signed += 1,
                        CheckinSlot::Already => report.already += 1,
                        CheckinSlot::NotApplicable => report.not_applicable += 1,
                        CheckinSlot::Deferred => report.deferred += 1,
                        CheckinSlot::Failed => report.checkin_failed += 1,
                    }
                    let tag = if snapshot.error.is_some() || verdict == CheckinSlot::Failed {
                        "fail"
                    } else if verdict == CheckinSlot::Signed {
                        "ok"
                    } else {
                        "skip"
                    };
                    progress::tick("checkin_refresh", &batch_id, tag);
                    report.credits.push(AccountCredit { iid, snapshot });
                }
                Err(_) => {
                    report.checkin_failed += 1;
                    progress::tick("checkin_refresh", &batch_id, "fail");
                }
            }
        }
        progress::end("checkin_refresh", &batch_id);
        report.ms = started.elapsed().as_millis() as u64;

        let credit_failed = report
            .credits
            .iter()
            .filter(|row| row.snapshot.error.is_some())
            .count();
        log::action(
            "checkin_refresh",
            trigger,
            credit_failed == 0 && report.checkin_failed == 0,
            report.ms,
            format!(
                "批次 {batch_id} 结束 | 总计={total} | 新签={} | 已签={} | 无签到={} | 延后={} | 签到失败={}{}",
                report.signed,
                report.already,
                report.not_applicable,
                report.deferred,
                report.checkin_failed,
                if credit_failed > 0 {
                    format!(" | 积分失败={credit_failed}")
                } else {
                    String::new()
                }
            ),
        );
        crate::app::events::emit("credits:round", serde_json::json!({ "trigger": trigger }));
        report
    }

    /// 批量刷积分：并发 3（与状态查询同口径），单账号失败不拖垮整批。
    /// 失败账号在 `error` 里带原因，界面只认这个字段，不靠数值是否为空反推。
    ///
    /// 失败必须逐条落日志：界面只会说「N 个查询失败」，不写后端就查不出
    /// 是哪几个账号、卡在哪一步、原文是什么。
    pub async fn credits_batch(
        &self,
        iids: &[String],
        trigger: &str,
    ) -> Vec<(String, CreditSnapshot)> {
        let total = iids.len();
        let batch_id = batch_id();
        let started = std::time::Instant::now();
        // 失败行要显示账号名而不是 uid：先取一次名字表，查不到就退回平台前缀
        let names = self.account_names().await;
        if total > 0 {
            progress::start("checkin_credits", &batch_id, total);
        }

        let allow_rescan = trigger != "schedule";
        let semaphore = Arc::new(Semaphore::new(3));
        let mut tasks = tokio::task::JoinSet::new();
        for iid in iids {
            let service = self.clone();
            let permit = semaphore.clone();
            let iid = iid.clone();
            let batch = batch_id.clone();
            let name = names.get(iid.as_str()).cloned();
            tasks.spawn(async move {
                let _permit = permit.acquire_owned().await.ok();
                let account_started = std::time::Instant::now();
                let snapshot = match service.refresh_snapshot(&iid, allow_rescan).await {
                    Ok(snapshot) => {
                        service.health_ok(&iid).await;
                        snapshot
                    }
                    Err(e) => {
                        service.health_fail(&iid, e.kind).await;
                        let subject = name.unwrap_or_else(|| platform_scope(&iid));
                        log::item(
                            Item::new("刷新积分", &subject, Outcome::of_error(e.kind))
                                .step("查询积分")
                                .evidence(e.evidence())
                                .batch(&batch)
                                .ms(account_started.elapsed().as_millis() as u64),
                        );
                        CreditSnapshot {
                            summary: e.message.clone(),
                            error: Some(e.message),
                            balance: None,
                            lots: None,
                            quota: None,
                            // 查询失败 = 没观察到，不能替平台下结论
                            checked_in: None,
                        }
                    }
                };
                (iid, snapshot)
            });
        }
        let mut out = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(pair) = joined {
                let tag = if pair.1.error.is_none() { "ok" } else { "fail" };
                progress::tick("checkin_credits", &batch_id, tag);
                out.push(pair);
            } else {
                // 任务被取消/panic：这一项不会进 out，但用户看到的计数必须往前走
                progress::tick("checkin_credits", &batch_id, "fail");
            }
        }
        if total > 0 {
            progress::end("checkin_credits", &batch_id);
        }

        // 失败明细：界面上的「N 个查询失败」必须能和日志对上账
        let failures: Vec<String> = out
            .iter()
            .filter_map(|(iid, snapshot)| {
                snapshot.error.as_ref().map(|error| {
                    let subject = names
                        .get(iid.as_str())
                        .cloned()
                        .unwrap_or_else(|| platform_scope(iid));
                    format!("{subject} → {error}")
                })
            })
            .collect();
        let failed = failures.len();
        let detail = if failures.is_empty() {
            String::new()
        } else {
            format!(" | 失败明细: {}", failures.join("；"))
        };
        // 批次收尾：界面上的「N 个查询失败」必须能和日志对上账。
        // 定时触发且全绿时不记：用户把积分任务配得很密时，每条都记等于刷屏，
        // 由调度器按「有没有失败」决定是否落记录。
        if trigger != "schedule" || failed > 0 {
            log::action(
                "checkin_credits",
                trigger,
                failed == 0,
                started.elapsed().as_millis() as u64,
                format!(
                    "批次 {batch_id} 结束 | 总计={total} | 成功={} | 失败={failed}{detail}",
                    total.saturating_sub(failed)
                ),
            );
        }
        out
    }

    /// 托盘「立即签到」用：所有启用、有凭据、需要签到的账号。
    pub async fn enabled_checkin_iids(&self) -> Vec<String> {
        self.accounts()
            .await
            .map(|list| {
                list.into_iter()
                    .filter(|a| a.requires_checkin && a.has_secret && a.enabled)
                    .map(|a| a.iid)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 批量签到的节奏：并发上限 + 账号间隔。来自应用配置（data/config.toml 或设置界面）。
    async fn checkin_limits(&self) -> (usize, u64) {
        let config = crate::app::config::get();
        (
            config.checkin.max_concurrent.clamp(1, 6),
            config.checkin.gap_ms.min(60_000),
        )
    }

    /// 测试用：读取批量节奏配置。
    #[doc(hidden)]
    pub async fn batch_limits_for_test(&self) -> (usize, u64) {
        self.checkin_limits().await
    }

    async fn health_ok(&self, iid: &str) {
        let db = self.db.clone();
        let key = iid.to_string();
        let now = self.clock.now().timestamp_millis();
        let _ = blocking(move || accounts::repo::note_health_ok(&db, &key, now)).await;
    }

    async fn health_fail(&self, iid: &str, kind: ErrorKind) {
        // 断网 / 限流不算账号坏：不落健康标记，否则账号中心会一路红到下次成功。
        // 这类失败仍会进动作日志（记为「待重试」），可查但不误导。
        if kind.is_transient() {
            return;
        }
        let db = self.db.clone();
        let key = iid.to_string();
        let now = self.clock.now().timestamp_millis();
        let kind = kind.as_str().to_string();
        let _ = blocking(move || accounts::repo::note_health_fail(&db, &key, &kind, now)).await;
    }

    /// iid → 账号名。只为日志服务，读不到就退化成平台前缀。
    async fn account_names(&self) -> std::collections::HashMap<String, String> {
        self.accounts()
            .await
            .map(|list| {
                list.into_iter()
                    .map(|account| {
                        let name = account.display_name();
                        (account.iid, name)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 「刷新积分」实际打的那一发：只查积分接口，**不为了签到状态额外打任何端点**。
    ///
    /// 旧实现为了让「用户在官方客户端签过」的账号能显示已签，每次积分刷新都先打
    /// 一次签到状态接口——5 分钟一轮、十几个账号，等于把状态端点也变成了脚本样本。
    /// 现在按平台隔离：接口分离的平台（Trae / Qoder / WorkBuddy）签到结论只由本地
    /// `daily_marks` 与真实签到回答；而像 ima 这样算力与签到本来就由同一发活动面板
    /// 回答的平台，结论顺带带回来（`CreditSnapshot::checked_in`），零新增请求。
    async fn refresh_snapshot(&self, iid: &str, allow_rescan: bool) -> Result<CreditSnapshot> {
        self.credits_with_rescan(iid, allow_rescan).await
    }

    /// 定时积分刷新：全部有凭据的账号刷一遍余额。返回 (总数, 失败数)。
    ///
    /// 平台可以声明自己的最小刷新间隔（`Provider::credits_min_interval_minutes`）：
    /// 距离上次成功查询不够久的账号，这一轮直接跳过——豆包的活动面板接口
    /// 按 5 分钟一问是 288 次/天，节奏完全不像人。手动刷新不走这里，不受限制。
    pub async fn credits_round(&self) -> (usize, usize) {
        let accounts = match self.accounts().await {
            Ok(list) => list,
            Err(_) => return (0, 0),
        };
        let now = self.clock.now().timestamp_millis();
        // details() 内部连做 4 次 rusqlite 读，不能占着 async worker（与 activity::round_for 同口径）
        let db = self.db.clone();
        let task_flags =
            match blocking(move || crate::app::accounts::task_resolver::effective_all(&db)).await {
                Ok(Ok(flags)) => flags,
                // 外层：后台任务失败；内层：effective_all 自身失败——均沿用原静默缺省行为
                Ok(Err(_)) | Err(_) => Default::default(),
            };
        let mut iids = Vec::new();
        for account in accounts.into_iter().filter(|a| {
            a.has_secret
                && a.enabled
                && task_flags
                    .get(&a.iid)
                    .and_then(|row| row.get("credits"))
                    .copied()
                    .unwrap_or(true)
        }) {
            let min = Self::provider_of(&account.iid)
                .map(|provider| provider.credits_min_interval_minutes())
                .unwrap_or(0);
            if throttled(min, account.last_ok_at, now) {
                continue;
            }
            iids.push(account.iid);
        }
        let total = iids.len();
        if total == 0 {
            return (0, 0);
        }
        let out = self.credits_batch(&iids, "schedule").await;
        // 只认显式错误标记：成功但没拿到数值的账号不算失败
        let failed = out.iter().filter(|(_, s)| s.error.is_some()).count();
        (total, failed)
    }

    /// 详情面板：只读本地库（余额、今日增减、批次、下次可签、额度），一次都不打接口。
    pub async fn detail(&self, iid: &str) -> AccountDetail {
        let checked_in = self.marked_today(iid).await;
        let today = self.clock.today();
        let stamp = today.format("%Y-%m-%d").to_string();
        let db = self.db.clone();
        let key = iid.to_string();
        let (balance, delta, lots, next_at, checked_at, quota, quota_at) = blocking(move || {
            let store = SqliteCheckin::new(&db);
            let view = store.view_of(&key);
            // 详情显示今天的最新余额；没有实时缓存才退回当日首笔基线
            let balance = view
                .as_ref()
                .and_then(|item| {
                    let at = chrono::Local.timestamp_millis_opt(item.at).single()?;
                    if at.date_naive() == today {
                        item.balance
                    } else {
                        None
                    }
                })
                .or_else(|| store.balance_on(&key, &stamp));
            // 实时批次比台账更接近「现在还剩什么」；平台从不给批次才退回台账
            let platform_lots = view.as_ref().and_then(|item| item.lots.clone());
            let mut lots = platform_lots
                .as_ref()
                .map(|items| store::lots_for_display(&key, items.clone()))
                .unwrap_or_default();
            if platform_lots.is_none() && !accounts::is_intl_account(&key) {
                // 平台给过批次（哪怕是空数组）就不再退回台账：台账只记发放不记消耗，
                // 积分用光后旧到期日会把「即将过期」算成一个不存在的金额。
                // 国际版也不退回：它的批次到期不可信，旧日期也不该翻出来
                lots = store::lots_of(&db, &key, 10);
            }
            (
                balance,
                store::today_delta(&db, &key, today),
                lots,
                store.next_at(&key).map(|at| at.timestamp_millis()),
                store.last_checkin_at(&key).map(|at| at.timestamp_millis()),
                view.as_ref()
                    .map(|item| item.quota.clone())
                    .unwrap_or_default(),
                view.map(|item| item.at),
            )
        })
        .await
        .unwrap_or((None, None, Vec::new(), None, None, Default::default(), None));
        let db = self.db.clone();
        let key = iid.to_string();
        let claims = match blocking(move || SqliteCheckin::new(&db).claims(&key)).await {
            Ok(Ok(claims)) => claims,
            Ok(Err(e)) | Err(e) => {
                log::fail(
                    "checkin",
                    "credit_claim_read",
                    "读取积分领取记录失败",
                    e.evidence(),
                );
                Vec::new()
            }
        };
        AccountDetail {
            claims,
            balance,
            today_delta: delta,
            lots,
            next_at,
            checked_in,
            checked_at,
            quota,
            quota_at,
        }
    }

    /// 跨账号最近领取：日志页「最近领取」用，最多 100 条。
    pub async fn recent_claims(&self, limit: usize) -> Vec<RecentClaim> {
        let names = self.account_names().await;
        let db = self.db.clone();
        match blocking(move || SqliteCheckin::new(&db).recent_claims(limit)).await {
            Ok(Ok(rows)) => rows
                .into_iter()
                .map(|(iid, claim)| RecentClaim {
                    name: names
                        .get(&iid)
                        .cloned()
                        .unwrap_or_else(|| platform_scope(&iid)),
                    iid,
                    source: claim.source,
                    amount: claim.amount,
                    description: claim.description,
                    claimed_at: claim.claimed_at,
                })
                .collect(),
            Ok(Err(e)) | Err(e) => {
                log::fail(
                    "checkin",
                    "credit_claim_read",
                    "读取最近领取失败",
                    e.evidence(),
                );
                Vec::new()
            }
        }
    }

    /// 单账号签到。**幂等在这**：当日已签直接返回，绝不调接口。
    pub async fn checkin(&self, iid: &str) -> Result<ActionResult> {
        self.checkin_traced(iid, None).await.1
    }
    /// 带执行记录的单账号签到，返回 (账号名, 结果)。`batch` 有值时挂在批次下。
    ///
    /// 记录写在这一层而不是 `batch` 里：只有这里知道失败卡在哪一步
    /// （读凭据 / 签到前检查 / 提交签到 / 落库），`batch` 手上只有一个 Result，
    /// 写不出「环节」，最后只能落一句「部分账号失败」——那正是要避免的废话。
    async fn checkin_traced(
        &self,
        iid: &str,
        batch: Option<&str>,
    ) -> (String, Result<ActionResult>) {
        let started = std::time::Instant::now();
        let mut subject = iid.to_string();

        let (view, cred) = match self.load(iid).await {
            Ok(pair) => {
                subject = pair.0.display_name();
                pair
            }
            Err(e) => {
                record(
                    &subject,
                    "读取凭据",
                    Outcome::Fail,
                    &e.message,
                    &format!("账号={iid}"),
                    started,
                    batch,
                );
                return (subject, Err(e));
            }
        };
        let provider = match Self::provider_of(iid) {
            Ok(provider) => provider,
            Err(e) => {
                record(
                    &subject,
                    "签到前检查",
                    Outcome::Fail,
                    &e.message,
                    &format!("账号={iid}"),
                    started,
                    batch,
                );
                return (subject, Err(e));
            }
        };

        if !provider.requires_checkin() {
            // 没有签到玩法是「跳过」，不是「失败」：ok=false 会被 batch 统计成 failed，
            // 用户看到没有签到功能的账号也被算作签到失败。用 ok+already 归入 skip。
            let result = ActionResult {
                ok: true,
                message: format!("{} 无需签到", view.platform_label),
                granted: None,
                validity_days: None,
                already: true,
            };
            record(
                &subject,
                "签到前检查",
                Outcome::Skip,
                &result.message,
                &format!("平台={}", view.platform_label),
                started,
                batch,
            );
            return (subject, Ok(result));
        }
        // 本机验证优先：所有平台一律先看 daily_marks，命中就当天不再碰任何接口。
        // 若只看 cooldown_hours()==0，Qoder 这类 24 小时窗口的平台
        // 会绕过本地表重复提交——那正是账号被风控的入口之一。
        if self.marked_today(iid).await {
            let result = ActionResult {
                ok: true,
                message: "今日已签到（本工具的记录）".into(),
                granted: None,
                validity_days: None,
                already: true,
            };
            record(
                &subject,
                "签到前检查",
                Outcome::Skip,
                &result.message,
                "依据=本地去重表 daily_marks 命中",
                started,
                batch,
            );
            return (subject, Ok(result));
        }

        // 今天已有提交但结果未确认（reserved）：只回查、不重复领取。这是跨轮次幂等
        // 的第二道防线——上一轮「领取已发出、响应丢了」时，本轮不能再发第二次。
        if self.reserved_today(iid).await {
            if let Ok(status) = provider.status(&cred, self.http.as_ref()).await {
                if status.checked_in == Some(true) {
                    let _ = self.mark_today(iid).await;
                    self.settle_today(iid).await;
                    let result = ActionResult {
                        ok: true,
                        message: "今日签到已由平台确认（提交后回查）".into(),
                        granted: None,
                        validity_days: None,
                        already: true,
                    };
                    record(
                        &subject,
                        "签到前检查",
                        Outcome::Skip,
                        &result.message,
                        "依据=checkin_attempts.reserved 回查命中",
                        started,
                        batch,
                    );
                    return (subject, Ok(result));
                }
            }
            let result = ActionResult {
                ok: true,
                message: "今日签到已提交、结果待确认，本轮只回查不重复领取".into(),
                granted: None,
                validity_days: None,
                already: true,
            };
            record(
                &subject,
                "签到前检查",
                Outcome::Skip,
                &result.message,
                "依据=checkin_attempts.reserved 未确认",
                started,
                batch,
            );
            return (subject, Ok(result));
        }

        // 签到前先查一次积分：把当天第一笔余额落库，作为「今天用了/到账多少」的基线。
        // 必须发生在真正提交之前，否则签到后的余额会被当成起点，今天的到账就永远算不出来。
        // 查询失败不阻断签到——拿不到基线也比错过当天签到强，失败会单独落一条日志。
        let mut before_balance = None;
        match provider.credits(&cred, self.http.as_ref()).await {
            Ok(snapshot) => {
                before_balance = snapshot.balance;
                if let Some(balance) = snapshot.balance {
                    self.note_balance(iid, balance).await;
                }
                let quota = Self::quota_map(&snapshot);
                self.note_view(iid, quota, snapshot.lots.clone(), snapshot.balance)
                    .await;
            }
            Err(e) => {
                record(
                    &subject,
                    "签到前查积分",
                    Outcome::of_error(e.kind),
                    &e.message,
                    &format!("平台={} 账号={iid} 基线未写入", view.platform_label),
                    started,
                    batch,
                );
            }
        }

        // 提交前先打 reserved 标记：这一步之后平台可能已处理、响应却丢了，
        // 标记先落库，后续轮次据此只回查不重领。
        self.reserve_today(iid).await;

        // 只发一次真实签到：失败不自动重试，避免把「一次失败」放大成三次请求。
        // 请求是否到达平台无法本地判断，因此不确定的失败保留 reserved，
        // 由下一轮做一次状态回查；确定没提交出去的直接清除标记。
        let result = match provider.checkin(&cred, self.http.as_ref()).await {
            Ok(value) => {
                self.settle_today(iid).await;
                value
            }
            Err(e) => {
                if !uncertain_submit(e.kind) {
                    self.settle_today(iid).await;
                }
                self.health_fail(iid, e.kind).await;
                record(
                    &subject,
                    "提交签到",
                    Outcome::of_error(e.kind),
                    &e.message,
                    &format!(
                        "平台={} 账号={iid} 提交=1次 · {}",
                        view.platform_label,
                        e.evidence()
                    ),
                    started,
                    batch,
                );
                return (subject, Err(e));
            }
        };
        if result.ok {
            self.health_ok(iid).await;
        } else {
            self.health_fail(iid, ErrorKind::Provider).await;
        }

        // 只要平台给了确定性成功（含「今天已签」），当天就封闸：写 daily_marks。
        // 后续轮次在 checkin_traced 开头直接返回，不再调签到接口，直到第二天。
        if result.ok {
            if let Err(e) = self.mark_today(iid).await {
                record(
                    &subject,
                    "记录签到结果",
                    Outcome::Fail,
                    &e.message,
                    &e.evidence(),
                    started,
                    batch,
                );
            }
            // 下次可签时刻按本地规则推算，不再为了拿 next_at 额外查一次状态
            self.fallback_next_at(iid, provider.cooldown_hours()).await;
        }
        // 「本轮早领过」没有新发放：只写去重标记，不记领取台账
        if result.ok && !result.already {
            // 平台给了发放金额时，用「签到前余额 + 发放」本地推算最新余额，
            // 不用为了刷新数字再打一次积分接口；拿不到金额就等下一轮定时刷新。
            if let (Some(before), Some(granted)) = (before_balance, result.granted) {
                if granted > 0.0 {
                    self.note_view(iid, None, None, Some(before + granted))
                        .await;
                }
            }
            let claimed_at = self.clock.now().timestamp_millis();
            store::record_claim(
                self.db.clone(),
                iid,
                store::CreditClaim {
                    event_key: format!("checkin:{claimed_at}"),
                    source: "checkin".into(),
                    amount: result.granted,
                    description: "签到领取".into(),
                    claimed_at,
                },
            )
            .await;
            if let Some(granted) = result.granted.filter(|g| *g > 0.0) {
                self.record_grant(iid, granted, result.validity_days, provider.live_credit())
                    .await;
            }
        }

        // 结果归类：跳过 ≠ 失败。跳过要写清依据，失败要写清证据
        let (outcome, evidence) = if result.already {
            (
                Outcome::Skip,
                format!("平台={} 接口=签到 返回=今日已签", view.platform_label),
            )
        } else if result.ok {
            let granted = match (result.granted, result.validity_days) {
                (Some(g), Some(days)) => format!("奖励=+{g} 有效期={days}天"),
                (Some(g), None) => format!("奖励=+{g}"),
                _ => "奖励=无新发放".to_string(),
            };
            (
                Outcome::Ok,
                format!("平台={} {granted}", view.platform_label),
            )
        } else {
            (
                Outcome::Fail,
                format!("平台={} 账号={iid}", view.platform_label),
            )
        };
        record(
            &subject,
            "提交签到",
            outcome,
            &result.message,
            &evidence,
            started,
            batch,
        );
        (subject, Ok(result))
    }

    /// 批量签到：并发 3（平台风控上限）。
    ///
    /// 记录分三层：批次开始 → 每个账号一条（在 `checkin_traced` 里）→ 批次结束。
    /// 结束行的 `成功 + 跳过 + 失败` 恒等于 `总计`（跳过用减法算），对不上就是有漏。
    pub async fn batch(&self, iids: &[String], trigger: &str) -> RoundResult {
        // 停用账号不参与自动批次：前端可能已经过滤，但后端必须再守一次
        let accounts = self.accounts().await.unwrap_or_default();
        let enabled: std::collections::HashSet<&str> = accounts
            .iter()
            .filter(|a| a.enabled)
            .map(|a| a.iid.as_str())
            .collect();
        let wanted: Vec<String> = iids
            .iter()
            .filter(|iid| enabled.contains(iid.as_str()))
            .cloned()
            .collect();
        let total = wanted.len();
        let batch_id = batch_id();
        let started = std::time::Instant::now();
        let (max_concurrent, gap_ms) = self.checkin_limits().await;
        log::item(log::Item::marker("批次", &batch_id).note(format!(
            "开始 | 动作=批量签到 | 账号数={total} | 并发={max_concurrent} | 间隔={gap_ms}ms"
        )));
        // 界面按钮旁的「N / total」：总数只有这里知道，完成数前端按 tick 累加
        if total > 0 {
            progress::start("checkin_batch", &batch_id, total);
        }

        let mut round = RoundResult {
            scanned: total,
            ..Default::default()
        };
        let semaphore = Arc::new(Semaphore::new(max_concurrent));
        let mut tasks = tokio::task::JoinSet::new();

        for (index, iid) in wanted.iter().enumerate() {
            let service = self.clone();
            let permit_sem = semaphore.clone();
            let batch = batch_id.clone();
            let iid = iid.clone();
            tasks.spawn(async move {
                let _permit = permit_sem.acquire_owned().await.ok();
                service.checkin_traced(&iid, Some(&batch)).await
            });
            // 账号间隔控制「开始时间」，并发上限仍由 Semaphore 管；两者独立可配
            if gap_ms > 0 && index + 1 < wanted.len() {
                tokio::time::sleep(std::time::Duration::from_millis(gap_ms)).await;
            }
        }

        let mut failures: Vec<String> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            // 结果分类与进度标签一起算：分类写在 match 里，标签必须同源，
            // 否则「成功 3」和条上的 3 格可能对不上
            let outcome = match joined {
                Ok((subject, Ok(result))) => {
                    round.due += 1;
                    match action_outcome(&result) {
                        "ok" => {
                            round.success += 1;
                            "ok"
                        }
                        "skip" => {
                            round.already += 1;
                            "skip"
                        }
                        _ => {
                            round.failed += 1;
                            failures.push(format!("{subject} → {}", result.message));
                            "fail"
                        }
                    }
                }
                Ok((subject, Err(e))) => {
                    round.failed += 1;
                    failures.push(format!("{subject} → {}", e.message));
                    "fail"
                }
                Err(_) => {
                    round.failed += 1;
                    "fail"
                }
            };
            progress::tick("checkin_batch", &batch_id, outcome);
        }
        round.at = self.now_text();
        round.message = round.summary();
        finish_batch(
            "checkin_batch",
            &batch_id,
            total,
            &round,
            &failures,
            trigger,
            started,
        );
        if total > 0 {
            progress::end("checkin_batch", &batch_id);
        }
        round
    }

    /// 跑一轮完整流程。`new_day` 靠 `daily_marks` 里的日期判断。
    ///
    /// `trigger` 只用于执行记录（`user` 手动点 / `schedule` 定时），不影响业务。
    pub async fn run_round(&self, trigger: &str) -> RoundResult {
        let today = self.clock.today().format("%Y-%m-%d").to_string();
        let new_day = self.is_new_day(&today);
        let batch_id = batch_id();
        let started = std::time::Instant::now();
        let mut round = RoundResult {
            new_day,
            ..Default::default()
        };

        let accounts = match self.accounts().await {
            Ok(list) => list,
            Err(e) => {
                round.at = self.now_text();
                round.message = format!("读取账号失败：{e}");
                log::action(
                    "checkin_round",
                    trigger,
                    false,
                    started.elapsed().as_millis() as u64,
                    format!("批次 {batch_id} 未能开始 | 环节=读取账号 | 原因={e}"),
                );
                return round;
            }
        };
        round.scanned = accounts.len();
        // details() 内部连做 4 次 rusqlite 读，不能占着 async worker（与 activity::round_for 同口径）
        let db = self.db.clone();
        let task_flags =
            match blocking(move || crate::app::accounts::task_resolver::effective_all(&db)).await {
                Ok(Ok(flags)) => flags,
                // 外层：后台任务失败；内层：effective_all 自身失败——均沿用原静默缺省行为
                Ok(Err(_)) | Err(_) => Default::default(),
            };
        // 签到按需参与：只跑「账号级打开了签到」的号。解析不到结论时按缺省（关）处理——
        // 宁可这一轮少签一个，也不要把整个账号库都送进平台接口。
        let checkin_default = crate::app::task_registry::default_enabled("checkin");
        let targets: Vec<AccountView> = accounts
            .into_iter()
            .filter(|a| {
                a.requires_checkin
                    && a.has_secret
                    && a.enabled
                    && task_flags
                        .get(&a.iid)
                        .and_then(|row| row.get("checkin"))
                        .copied()
                        .unwrap_or(checkin_default)
            })
            .collect();

        // 第二步：只查本机记录，不再为每个账号调一次状态接口。
        // 定时轮询本身也要算进平台风控，本地 daily_marks 已经能回答「今天签没签」。
        // 上一轮「已提交但响应丢失」的账号（reserved）交给 checkin_traced 做一次回查，
        // 这里不提前查，避免同一轮里重复请求。
        let mut due: Vec<String> = Vec::new();
        for account in &targets {
            if self.marked_today(&account.iid).await {
                round.skipped += 1;
                continue;
            }
            due.push(account.iid.clone());
        }

        // 第三步：只对「今天还没签成功 + 现在确实可签」的账号调接口
        round.due = due.len();
        // 批次标记只在真的要调接口时写：同日轮询「无需签到」是正常心跳，
        // 每轮都留一条开始行只会把真正的签到记录淹掉。
        if !due.is_empty() {
            log::item(log::Item::marker("批次", &batch_id).note(format!(
                "开始 | 动作=签到轮询 | 账号总数={} | 参与签到={} | 新的一天={new_day}",
                round.scanned,
                targets.len()
            )));
            // 分母用 due.len()：今日已签的账号不进这一轮，不该出现在进度里
            progress::start("checkin_round", &batch_id, due.len());
        }
        let mut failures: Vec<String> = Vec::new();
        for iid in &due {
            let (subject, outcome) = self.checkin_traced(iid, Some(&batch_id)).await;
            let tag = match &outcome {
                Ok(r) if r.ok && !r.already => "ok",
                Ok(r) if r.ok => "skip",
                _ => "fail",
            };
            match outcome {
                Ok(result) if result.ok && !result.already => round.success += 1,
                Ok(result) if result.ok => round.already += 1,
                Ok(result) => {
                    round.failed += 1;
                    failures.push(format!("{subject} → {}", result.message));
                }
                Err(e) => {
                    round.failed += 1;
                    failures.push(format!("{subject} → {}", e.message));
                }
            }
            progress::tick("checkin_round", &batch_id, tag);
        }
        if !due.is_empty() {
            progress::end("checkin_round", &batch_id);
        }

        round.at = self.now_text();
        round.message = round.summary();
        // 定时触发的汇总由调度器统一记一条（带规则文案），这里不再重复记；
        // 手动/托盘触发仍由这里落一条执行记录。
        if trigger != "schedule" {
            finish_batch(
                "checkin_round",
                &batch_id,
                round.scanned,
                &round,
                &failures,
                trigger,
                started,
            );
        }
        self.save_daily_state(&today, &round);
        round
    }

    // ---------------------------------------------------------------- ZCode 活动领取
    // ZCode 活动领取：不是签到轮询的一部分（ZCode requires_checkin=false），
    // 是界面上单独的动作；领取会开浏览器过验证码。

    /// 平台奖励积分明细（WorkBuddy 个人中心「套餐与积分」那一页的口径）。
    ///
    /// 与积分余额的区别：余额只回答「现在有多少」，这里回答「哪几批、各剩多少、
    /// 什么时候到期」——正是网页上那张明细表的内容。
    pub async fn reward_credits(
        &self,
        iid: &str,
    ) -> Result<crate::app::providers::workbuddy::RewardCredits> {
        let (_, cred) = self.load(iid).await?;
        let provider = Self::provider_of(iid)?;
        provider.credit_rewards(&cred, self.http.as_ref()).await
    }

    /// 发一次最小对话取服务端下发的实时模型额度。只用于 WorkBuddy 两版，
    /// 且只在用户主动刷新时调用——本地历史快照不能代表当前用量。
    pub async fn probe_model_quota(
        &self,
        iid: &str,
        model: &str,
    ) -> Result<Option<crate::app::model_quota::ModelFreeQuota>> {
        if crate::app::providers::platform_of(iid) != Some("workbuddy") {
            return Ok(None);
        }
        let (_, cred) = self.load(iid).await?;
        let intl = crate::app::providers::client_key_of(iid) == "workbuddy_intl";
        crate::app::model_quota::probe(&cred, self.http.as_ref(), intl, model).await
    }

    /// 凭据包里的 uid：批量刷新靠它判断「有没有可用凭据」。缺 uid 的凭据拼不出合规的
    /// 探测请求，与其发出去被拒，不如在发请求之前就跳过。
    async fn quota_uid(&self, iid: &str) -> Result<Option<String>> {
        let (_, cred) = self.load(iid).await?;
        Ok(cred
            .meta_str("uid")
            .map(str::trim)
            .filter(|uid| !uid.is_empty())
            .map(str::to_string))
    }

    /// 批量刷新模型免费额度：手动「一键刷新」与定时轮的共用入口。
    /// 顺序、计数与事件都在 `model_quota::refresh_batch`，这里只接上真实的库、网络与账号行推送。
    /// 纳入哪些行由调用方决定（定时轮先筛掉停用账号，手动的不筛）。
    pub async fn refresh_model_quota_batch(
        &self,
        rows: &[AccountView],
        edition: crate::app::model_quota::Edition,
        batch: &str,
    ) -> crate::app::model_quota::BatchOutcome {
        let db = self.db.clone();
        crate::app::model_quota::refresh_batch(
            rows,
            edition,
            batch,
            |iid| {
                let iid = iid.to_string();
                async move { self.quota_uid(&iid).await }
            },
            |iid, model| {
                let (iid, model) = (iid.to_string(), model.to_string());
                async move { self.probe_model_quota(&iid, &model).await }
            },
            |iid| {
                let (db, iid) = (db.clone(), iid.to_string());
                async move { accounts::emit_account(db, &iid).await }
            },
        )
        .await
    }

    /// 可领取的活动套餐列表（preview 为主、marketing 补充）。
    pub async fn zcode_claimable(
        &self,
        iid: &str,
    ) -> Result<Vec<crate::app::providers::zclaim::ClaimPlan>> {
        let (_, cred) = self.load(iid).await?;
        let provider = Self::provider_of(iid)?;
        provider.claim_plans(&cred, self.http.as_ref()).await
    }

    // ---------------------------------------------------------------- 内部

    async fn accounts(&self) -> Result<Vec<AccountView>> {
        let db = self.db.clone();
        blocking(move || accounts::repo::list(&db)).await?
    }

    async fn persist(
        &self,
        iid: &str,
        status: &StatusResult,
        quota: Option<std::collections::BTreeMap<String, f64>>,
    ) {
        if let Some(balance) = status.balance {
            self.note_balance(iid, balance).await;
        }
        self.note_next_at(iid, status.next_at).await;
        self.note_view(iid, quota, status.lots.clone(), status.balance)
            .await;
    }

    /// 把「平台此刻还剩什么」落成展示缓存。写失败只落日志：缓存丢了顶多显示旧值，
    /// 不能因此把一次成功的签到判成失败。
    async fn note_view(
        &self,
        iid: &str,
        quota: Option<std::collections::BTreeMap<String, f64>>,
        lots: Option<Vec<crate::types::CreditLot>>,
        balance: Option<f64>,
    ) {
        if quota.is_none() && lots.is_none() && balance.is_none() {
            return;
        }
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || {
            SqliteCheckin::new(&db).note_view(
                &iid,
                quota,
                lots,
                balance,
                clock.now().timestamp_millis(),
            )
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log_write_failure("写入额度缓存失败", &scope, e),
        }
    }

    async fn note_balance(&self, iid: &str, balance: f64) {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || SqliteCheckin::new(&db).note_balance(&iid, balance, clock.as_ref()))
            .await
        {
            // 内层返回的是「有没有记一笔」的 bool，写盘失败才要看
            Ok(Ok(_)) => {}
            // 内层是写盘失败、外层是任务崩溃，都要留痕
            Ok(Err(e)) | Err(e) => log_write_failure("写入余额快照失败", &scope, e),
        }
    }

    /// 契约 22：接口没给 `next_at` 就把旧值删掉，否则重启后还会按老时刻「等待」。
    async fn note_next_at(&self, iid: &str, next: Option<DateTime<Local>>) {
        let db = self.db.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || {
            let store = SqliteCheckin::new(&db);
            match next {
                Some(at) => store.note_next_at(&iid, at),
                None => db.kv_delete(&format!("next_at:{iid}")),
            }
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log_write_failure("写入下次可签时刻失败", &scope, e),
        }
    }

    /// 契约 4 的生产接线：活动制平台的下次可签时刻由接口下发，接口没给时
    /// 按本地记录推算（自然日次日 0 点 / 上次 + N 小时）。只推「今天已签成功」
    /// 的账号——没签的账号下次可签就是现在，没有「下次」可言。
    async fn fallback_next_at(&self, iid: &str, cooldown_hours: u32) {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || {
            let store = SqliteCheckin::new(&db);
            if store.marked_today(&iid, clock.as_ref()) {
                if let Some(last) = store.last_checkin_at(&iid) {
                    if let Some(next) = store.next_checkin_at(cooldown_hours, last, clock.as_ref())
                    {
                        return store.note_next_at(&iid, next);
                    }
                }
            }
            Ok(())
        })
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log_write_failure("写入推算的下次可签时刻失败", &scope, e),
        }
    }

    async fn marked_today(&self, iid: &str) -> bool {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        // 崩溃/读失败按「未标记」处理：多问一次接口，去重由服务端兜底
        blocking(move || SqliteCheckin::new(&db).marked_today(&iid, clock.as_ref()))
            .await
            .unwrap_or(false)
    }

    async fn mark_today(&self, iid: &str) -> Result<()> {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        blocking(move || SqliteCheckin::new(&db).mark_today(&iid, clock.as_ref())).await?
    }

    /// 今天是否已提交签到但结果未确认（`reserved`）。读失败按「未提交」处理。
    async fn reserved_today(&self, iid: &str) -> bool {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        blocking(move || SqliteCheckin::new(&db).reserved_today(&iid, clock.as_ref()))
            .await
            .unwrap_or(false)
    }

    /// 提交领取前打 reserved 标记；写失败只留痕，不中断签到（去重仍由服务端兜底）。
    async fn reserve_today(&self, iid: &str) {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || SqliteCheckin::new(&db).reserve_today(&iid, clock.as_ref())).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log_write_failure("写入签到提交标记失败", &scope, e),
        }
    }

    /// 确认结果后清除 reserved。
    async fn settle_today(&self, iid: &str) {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || SqliteCheckin::new(&db).settle_today(&iid, clock.as_ref())).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log_write_failure("清除签到提交标记失败", &scope, e),
        }
    }

    /// 「平台说今天没签」只影响展示，写失败不值得打断任何流程。
    async fn note_unchecked(&self, iid: &str) {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || SqliteCheckin::new(&db).note_unchecked(&iid, clock.as_ref())).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log_write_failure("写入未签状态失败", &scope, e),
        }
    }

    async fn record_grant(
        &self,
        iid: &str,
        granted: f64,
        validity_days: Option<i64>,
        live_credit: bool,
    ) {
        let db = self.db.clone();
        let clock = self.clock.clone();
        let iid = iid.to_string();
        let scope = platform_scope(&iid);
        match blocking(move || {
            // 契约 5 的生产接线（add_if_needed）：live_credit=true 平台自己返回
            // 批次，台账不重复记——这条幂等判断收在契约实现里，不在调用方
            SqliteLedger::new(&db).add_if_needed(
                live_credit,
                &iid,
                granted,
                validity_days,
                clock.as_ref(),
            )
        })
        .await
        {
            Ok(Ok(_)) => {}
            // 台账只记本工具亲眼发放的批次，写失败就永久丢了，必须留痕
            Ok(Err(e)) | Err(e) => log_write_failure("写入积分台账失败", &scope, e),
        }
    }

    /// 当天还有没有更早的轮次记录：没有就是「新的一天」。
    fn is_new_day(&self, today: &str) -> bool {
        let previous = self
            .db
            .kv_get("daily:date")
            .ok()
            .flatten()
            .unwrap_or_default();
        let new_day = previous != today;
        if new_day {
            if let Err(e) = self.db.kv_set("daily:date", today) {
                log_write_failure("写入轮询日期失败", "daily", e);
            }
        }
        new_day
    }

    fn save_daily_state(&self, today: &str, round: &RoundResult) {
        if let Ok(text) = serde_json::to_string(round) {
            if let Err(e) = self.db.kv_set("daily:last", &text) {
                log_write_failure("写入上一轮统计失败", "daily", e);
            }
        }
        if let Err(e) = self.db.kv_set("daily:date", today) {
            log_write_failure("写入轮询日期失败", "daily", e);
        }
    }

    pub fn daily_state(&self) -> Option<RoundResult> {
        let raw = self.db.kv_get("daily:last").ok().flatten()?;
        serde_json::from_str(&raw).ok()
    }

    fn now_text(&self) -> String {
        self.clock
            .now()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
    }
}

impl RoundResult {
    /// 全量计数：执行记录要能看出「11 个账号到底去哪了」。
    ///
    /// `summary()` 只列非零项，适合界面上那一行；日志要的是完整交代，
    /// 否则「无需签到」四个字背后是 11 个已签还是 11 个跳过，事后查不出来。
    pub fn detail(&self) -> String {
        format!(
            "{} · 扫描 {} · 到期 {} · 成功 {} · 已签 {} · 失败 {} · 等待 {} · 跳过 {}",
            self.message,
            self.scanned,
            self.due,
            self.success,
            self.already,
            self.failed,
            self.waiting,
            self.skipped
        )
    }

    pub fn summary(&self) -> String {
        let mut parts = vec![
            if self.new_day {
                "新的一天".to_string()
            } else {
                "同日轮询".to_string()
            },
            format!("{} 个账号", self.scanned),
        ];
        if self.due > 0 {
            parts.push(format!("可签 {}", self.due));
        }
        if self.success > 0 {
            parts.push(format!("成功 {}", self.success));
        }
        if self.already > 0 {
            parts.push(format!("已领 {}", self.already));
        }
        if self.waiting > 0 {
            parts.push(format!("等待窗口 {}", self.waiting));
        }
        if self.failed > 0 {
            parts.push(format!("失败 {}", self.failed));
        }
        if self.due == 0 && self.already == 0 && self.waiting == 0 {
            parts.push("无需签到".into());
        }
        parts.join(" · ")
    }
}

/// 触发方归一化：命令层收到的客户端传参只认已知值，未知/缺省一律按「手动」处理，
/// 不让任意字符串透传进动作日志。`auto` 是总览页积分过期时的自动补刷——
/// 不是用户点的，记成「手动」会误导排障。
pub fn normalize_trigger(raw: Option<&str>) -> &'static str {
    match raw {
        Some("auto") => "auto",
        Some("startup") => "startup",
        Some("tray") => "tray",
        Some("schedule") => "schedule",
        _ => "user",
    }
}

/// 单账号签到结论的归桶：ok=成功、ok+already=跳过、其余=失败。
/// 抽出来给 batch 与测试共用，避免「无需签到」这类跳过被算成失败。
fn action_outcome(result: &ActionResult) -> &'static str {
    if result.ok && !result.already {
        "ok"
    } else if result.ok {
        "skip"
    } else {
        "fail"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_checkin_platform_is_skip_not_failure() {
        let result = ActionResult {
            ok: true,
            message: "WorkBuddy 国际版无需签到".into(),
            granted: None,
            validity_days: None,
            already: true,
        };
        assert_eq!(action_outcome(&result), "skip");
        let failed = ActionResult {
            ok: false,
            message: "真的失败".into(),
            granted: None,
            validity_days: None,
            already: false,
        };
        assert_eq!(action_outcome(&failed), "fail");
        assert_eq!(action_outcome(&ActionResult { already: false, ..result }), "ok");
    }

    #[test]
    fn throttle_respects_platform_interval_and_never_blocks_first_query() {
        let now = 1_800_000_000_000i64;
        // 平台不设限：永远不跳过
        assert!(!throttled(0, Some(now), now));
        // 没查过：必须查（新账号不能一直等）
        assert!(!throttled(30, None, now));
        // 29 分钟前查过：跳过；31 分钟前：放行
        assert!(throttled(30, Some(now - 29 * 60_000), now));
        assert!(!throttled(30, Some(now - 31 * 60_000), now));
        // 边界：正好 30 分钟放行
        assert!(!throttled(30, Some(now - 30 * 60_000), now));
        // 时钟回拨（last_ok_at 在未来）按「刚查过」处理，不刷
        assert!(throttled(30, Some(now + 60_000), now));
    }

    #[test]
    fn trigger_normalization_whitelists_known_values() {
        assert_eq!(normalize_trigger(None), "user");
        assert_eq!(normalize_trigger(Some("user")), "user");
        assert_eq!(
            normalize_trigger(Some("auto")),
            "auto",
            "自动补刷必须与手动区分"
        );
        assert_eq!(normalize_trigger(Some("schedule")), "schedule");
        assert_eq!(normalize_trigger(Some("startup")), "startup");
        assert_eq!(normalize_trigger(Some("tray")), "tray");
        // 未知值按手动处理，不透传任意字符串进动作日志
        assert_eq!(normalize_trigger(Some("hacker")), "user");
        assert_eq!(normalize_trigger(Some("")), "user");
    }
}
