//! 签到编排的端到端断言：**幂等防线到底有没有拦住第二次调用**。
//!
//! 契约 2 在 `contracts.rs` 里只验了去重表本身；这里验的是「表 → 编排 → 网络」
//! 整条链路——重复调用一次的代价由用户承担，所以必须用 `MockHttp.calls()` 硬断言。

mod support;

use ai_manager::app::accounts::{repo, AccountIdentity};
use ai_manager::app::checkin::Service;
use ai_manager::app::db::Db;
use ai_manager::app::net::MockHttp;
use ai_manager::contracts::CheckinStore;
use std::sync::Arc;
use support::*;

const STATUS_URL: &str = "https://api.trae.cn/trae/api/v2/ug/checkin_credits/status";
const CLAIM_URL: &str = "https://api.trae.cn/trae/api/v2/ug/checkin_credits/claim";
const USAGE_URL: &str = "https://api.trae.cn/trae/api/v2/pay/ide_user_ent_usage";

fn seed_trae_account(db: &Db) -> String {
    let iid = "trae:u1".to_string();
    let identity = AccountIdentity {
        iid: iid.clone(),
        platform: "trae".into(),
        platform_label: "Trae CN".into(),
        account_id: "u1".into(),
        name: "测试账号".into(),
        expires_at: None,
        source: "storage.json".into(),
        requires_checkin: true,
        has_secret: true,
    };
    repo::upsert_identity(db, &identity, 0).unwrap();
    // 凭据包里只要有 token 就够：Trae 的请求靠它拼 Authorization
    let secret = br#"{"token":"jwt-live","expires_at":"","meta":{"uid":"u1","region":"cn","device_id":"d1"}}"#;
    repo::set_secret(db, &iid, secret, None).unwrap();
    iid
}

fn mock_http(claim_status: u16, claim_body: &str) -> Arc<MockHttp> {
    let http = Arc::new(MockHttp::new());
    http.on(
        STATUS_URL,
        200,
        r#"{"checked_in":false,"enable":true,"credits":10}"#,
    );
    http.on(CLAIM_URL, claim_status, claim_body);
    http.on(
        USAGE_URL,
        200,
        r#"{"usage_summary":{"total_amount":100,"consumed_amount":40}}"#,
    );
    http
}

#[tokio::test]
async fn second_checkin_does_not_call_the_api_again() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let first = service.checkin(&iid).await.unwrap();
    assert!(first.ok, "第一次应成功：{}", first.message);
    assert!(!first.already);
    assert_eq!(http.call_count(CLAIM_URL), 1, "第一次必须真的调一次");
    let detail = serde_json::to_value(service.detail(&iid).await).unwrap();
    assert_eq!(detail["claims"].as_array().unwrap().len(), 1);
    assert_eq!(detail["claims"][0]["source"], "checkin");
    assert_eq!(
        detail["claims"][0]["claimed_at"],
        clock.now().timestamp_millis()
    );

    // 同一天再点一次：去重表挡住了，接口一次都不能再打
    let second = service.checkin(&iid).await.unwrap();
    assert!(second.ok);
    assert!(second.already, "第二次应标记为「今日已签」");
    let detail = serde_json::to_value(service.detail(&iid).await).unwrap();
    assert_eq!(
        detail["claims"].as_array().unwrap().len(),
        1,
        "重放不新增领取"
    );
    assert_eq!(
        http.call_count(CLAIM_URL),
        1,
        "重复签到绝不能再打接口——这一天会被平台扣两次"
    );
}

#[tokio::test]
async fn run_round_skips_marked_accounts_without_any_api_call() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    // 签到按需参与：先让这个账号明确参加自动签到，再验「已签就跳过」
    ai_manager::app::accounts::taskflags::set(
        &db,
        &iid,
        std::collections::BTreeMap::from([("checkin".to_string(), true)]),
    )
    .unwrap();
    // 本机已记录今天签过：轮询必须直接跳过，不能为了「确认」再打状态/签到接口
    ai_manager::app::checkin::SqliteCheckin::new(&db)
        .mark_today(&iid, clock.as_ref())
        .unwrap();
    let round = service.run_round("user").await;
    assert!(round.skipped >= 1);
    assert_eq!(round.due, 0);
    assert_eq!(http.call_count(STATUS_URL), 0, "本地已签不该再查状态");
    assert_eq!(http.call_count(CLAIM_URL), 0, "本地已签不该再调签到接口");
}

#[tokio::test]
async fn failed_checkin_does_not_mark_today() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    // 第一次失败只提交一次（不再自动重试），之后重签成功；失败不能写去重表
    let http = Arc::new(MockHttp::new());
    http.on(
        STATUS_URL,
        200,
        r#"{"checked_in":false,"enable":true,"credits":10}"#,
    );
    http.on_sequence(
        CLAIM_URL,
        vec![
            (500, r#"{"message":"服务器开小差"}"#),
            (200, r#"{"code":0}"#),
        ],
    );
    http.on(
        USAGE_URL,
        200,
        r#"{"usage_summary":{"total_amount":100,"consumed_amount":40}}"#,
    );
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    // 一次 500：如实把错误往上抛，关键是别记成已签，也别自动补发第二次
    let failed = service.checkin(&iid).await;
    assert!(failed.is_err(), "接口失败要如实报错，不能静默成功");
    assert_eq!(
        http.call_count(CLAIM_URL),
        1,
        "风控优先：一次失败只提交一次，不能自动重试"
    );

    let retried = service.checkin(&iid).await.unwrap();
    assert!(
        retried.ok,
        "失败不写去重表，第二次应当还能签：{}",
        retried.message
    );
    assert_eq!(
        http.call_count(CLAIM_URL),
        2,
        "失败一轮 1 次、成功后重签 1 次；失败不占去重名额"
    );
}

#[tokio::test]
async fn status_records_balance_and_next_at() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let status = service.status(&iid).await.unwrap();
    // Trae 的余额来自用量接口：100 - 40
    assert_eq!(status.balance, Some(60.0));

    // 契约 6：余额写进快照表，重启后仍能读到
    let store = ai_manager::app::checkin::SqliteCheckin::new(&db);
    assert_eq!(store.balance_on(&iid, "2026-10-30"), Some(60.0));
    // 契约 21：列表重读时余额从库里补出来，不需要再问一次接口
    let mut rows = repo::list(&db).unwrap();
    ai_manager::app::checkin::store::hydrate(&db, &mut rows, clock.as_ref());
    assert_eq!(rows[0].balance, Some(60.0), "重启后列表仍要显示上次余额");
}

/// 停用账号不参与自动批次：后端必须再守一次，不能只靠界面过滤。
#[tokio::test]
async fn disabled_account_is_skipped_by_automatic_batch() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    repo::set_enabled(&db, &iid, false).unwrap();

    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock);

    let round = service.batch(std::slice::from_ref(&iid), "user").await;
    assert_eq!(round.scanned, 0, "停用账号不该进入批次");
    assert_eq!(http.call_count(CLAIM_URL), 0, "停用账号连接口都不该打");
}

/// 账号之间的间隔与并发上限从 kv 读取；默认值必须保持旧行为。
#[tokio::test]
async fn batch_limits_default_to_legacy_behavior() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    seed_trae_account(&db);
    let service = Service::new(
        db.clone(),
        mock_http(200, r#"{"code":0}"#),
        Arc::new(clock_at("2026-10-30T10:00:00+08:00")),
    );
    assert_eq!(service.batch_limits_for_test().await, (3, 0));
}

/// 积分刷新只打积分接口；Trae 的签到状态在另一个端点上，这一发看不到就不许猜。
/// 平台侧已签的账号在下一次签到提交时会被 provider 拦住并落本地标记。
/// （ima 那种「算力与签到同一发回答」的平台走另一条路，见本文件末尾的 ima 用例。）
#[tokio::test]
async fn refresh_does_not_query_checkin_status() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = Arc::new(MockHttp::new());
    http.on(
        STATUS_URL,
        200,
        r#"{"checked_in":true,"enable":true,"credits":10}"#,
    );
    http.on(
        USAGE_URL,
        200,
        r#"{"usage_summary":{"total_amount":100,"consumed_amount":40}}"#,
    );
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let store = ai_manager::app::checkin::SqliteCheckin::new(&db);
    assert!(
        !store.marked_today(&iid, clock.as_ref()),
        "前提：本工具没有这个账号的签到记录"
    );

    // 「刷新积分」按钮打的就是这一发：只查积分，不查签到状态
    let out = service
        .credits_batch(std::slice::from_ref(&iid), "user")
        .await;
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].1.balance, Some(60.0), "余额照旧要刷出来");
    assert!(
        !store.marked_today(&iid, clock.as_ref()),
        "积分刷新不能替平台下「今天已签」的结论"
    );
    assert_eq!(
        http.call_count(STATUS_URL),
        0,
        "积分刷新不该再打签到状态接口"
    );

    // 真正走一次签到：provider 先查状态，平台说已签就不提交 claim，服务层落本地标记
    let result = service.checkin(&iid).await.unwrap();
    assert!(result.ok && result.already);
    assert!(
        store.marked_today(&iid, clock.as_ref()),
        "平台确认已签后，本地标记必须补上"
    );
    assert_eq!(http.call_count(CLAIM_URL), 0, "平台已签就别再调签到接口");

    let mut rows = repo::list(&db).unwrap();
    ai_manager::app::checkin::store::hydrate(&db, &mut rows, clock.as_ref());
    assert_eq!(
        rows[0].checked_in,
        Some(true),
        "列表要显示「已签」，不是「待查询」"
    );
}

/// 平台明确说「今天没签」时，列表要显示「未签」——不能也画成「待查询」。
/// 「待查询」只留给平台没给结论（活动未开放 / 查询失败）的那一种。
#[tokio::test]
async fn status_records_negative_checkin_so_list_is_not_unknown() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    // mock_http 的 status 返回 checked_in=false
    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let status = service.status(&iid).await.unwrap();
    assert_eq!(status.checked_in, Some(false));

    let mut rows = repo::list(&db).unwrap();
    ai_manager::app::checkin::store::hydrate(&db, &mut rows, clock.as_ref());
    assert_eq!(
        rows[0].checked_in,
        Some(false),
        "要说「未签」，不是「待查询」"
    );
}

#[tokio::test]
async fn increased_balance_without_checkin_does_not_block_later_checkin() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    http.on(
        USAGE_URL,
        200,
        r#"{"usage_summary":{"total_amount":200,"consumed_amount":40}}"#,
    );
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());
    service
        .credits_batch(std::slice::from_ref(&iid), "user")
        .await;
    service
        .credits_batch(std::slice::from_ref(&iid), "user")
        .await;
    let store = ai_manager::app::checkin::SqliteCheckin::new(&db);
    assert_eq!(
        store.balance_on(&iid, "2026-10-30"),
        Some(60.0),
        "当天首笔余额是基线，不能被第二次查询覆盖"
    );
    assert!(!store.marked_today(&iid, clock.as_ref()));
    assert!(!service.detail(&iid).await.checked_in);
    let detail = serde_json::to_value(service.detail(&iid).await).unwrap();
    assert_eq!(detail["balance"], 160.0, "详情显示最新余额");
    assert_eq!(detail["today_delta"], 100.0, "最新 160 - 基线 60");
    assert_eq!(
        detail["claims"],
        serde_json::json!([]),
        "余额增加不是领取凭证"
    );
    assert_eq!(http.call_count(CLAIM_URL), 0);
    assert!(service.checkin(&iid).await.unwrap().ok);
    assert_eq!(http.call_count(CLAIM_URL), 1);
}

#[tokio::test]
async fn correcting_daily_mark_keeps_history_and_other_accounts() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let clock = Arc::new(clock_at("2026-10-30T09:00:00+08:00"));
    let store = ai_manager::app::checkin::SqliteCheckin::new(&db);
    store.mark_today("qoder_intl:u1", clock.as_ref()).unwrap();
    store.mark_today("trae:u1", clock.as_ref()).unwrap();
    let history = store.last_checkin_at("qoder_intl:u1");
    store
        .clear_today_mark("qoder_intl:u1", clock.as_ref())
        .unwrap();
    assert!(!store.marked_today("qoder_intl:u1", clock.as_ref()));
    assert!(store.marked_today("trae:u1", clock.as_ref()));
    assert_eq!(store.last_checkin_at("qoder_intl:u1"), history);
    store.mark_today("qoder_intl:u1", clock.as_ref()).unwrap();
    assert!(store.marked_today("qoder_intl:u1", clock.as_ref()));
}

#[tokio::test]
async fn trae_claim_amount_is_unknown_even_when_balance_increases() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    http.on_sequence(
        USAGE_URL,
        vec![
            (
                200,
                r#"{"usage_summary":{"total_amount":150,"consumed_amount":40}}"#,
            ),
            (
                200,
                r#"{"usage_summary":{"total_amount":150,"consumed_amount":40}}"#,
            ),
        ],
    );
    let service = Service::new(db, http, Arc::new(clock_at("2026-10-30T10:00:00+08:00")));
    let result = service.checkin(&iid).await.unwrap();
    assert!(result.ok && !result.already);
    assert_eq!(result.granted, None, "余额差不能冒充领取金额");
    let detail = serde_json::to_value(service.detail(&iid).await).unwrap();
    assert_eq!(detail["claims"].as_array().unwrap().len(), 1);
    assert!(detail["claims"][0]["amount"].is_null());
}

const WB_DAILY_URL: &str = "https://copilot.tencent.com/v2/billing/meter/daily-checkin";
const TRAVEL_STATUS_URL: &str = "https://www.workbuddy.cn/activity/growth/buddy/travel/status";
const TRAVEL_CLAIM_URL: &str = "https://www.workbuddy.cn/activity/growth/buddy/travel/claim";

fn seed_workbuddy_account(db: &Db) -> String {
    let iid = "workbuddy:u1".to_string();
    repo::upsert_identity(
        db,
        &AccountIdentity {
            iid: iid.clone(),
            platform: "workbuddy".into(),
            platform_label: "WorkBuddy".into(),
            account_id: "u1".into(),
            name: "测试旅行账号".into(),
            requires_checkin: true,
            has_secret: true,
            ..Default::default()
        },
        0,
    )
    .unwrap();
    repo::set_secret(
        db,
        &iid,
        br#"{"token":"test-only","meta":{"uid":"u1"}}"#,
        None,
    )
    .unwrap();
    iid
}

#[tokio::test]
async fn distinct_confirmed_claims_on_one_date_keep_both_records() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    use ai_manager::app::checkin::SqliteCheckin;
    let iid = seed_workbuddy_account(&db);
    let http = Arc::new(MockHttp::new());
    http.on(WB_DAILY_URL, 200, r#"{"code":0,"data":{"credit":10}}"#);
    let first_clock = Arc::new(clock_at("2026-10-30T09:00:00+08:00"));
    let first = Service::new(db.clone(), http.clone(), first_clock.clone());
    assert!(!first.checkin(&iid).await.unwrap().already);
    SqliteCheckin::new(&db)
        .clear_today_mark(&iid, first_clock.as_ref())
        .unwrap();
    let second = Service::new(
        db.clone(),
        http,
        Arc::new(clock_at("2026-10-30T10:00:00+08:00")),
    );
    assert!(!second.checkin(&iid).await.unwrap().already);
    let claims = SqliteCheckin::new(&db).claims(&iid).unwrap();
    assert_eq!(claims.len(), 2, "同一日期的两笔明确成功不能合并");
    assert_ne!(claims[0].event_key, claims[1].event_key);
}

#[tokio::test]
async fn live_credit_checkin_marks_today_and_stops_after_success() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_workbuddy_account(&db);
    let http = Arc::new(MockHttp::new());
    // 先失败一次（不写标记），再成功一次；成功之后当天不再打签到接口
    http.on_sequence(
        WB_DAILY_URL,
        vec![
            (200, r#"{"code":42,"msg":"拒绝"}"#),
            (200, r#"{"code":0,"data":{"credit":10}}"#),
            (200, r#"{"code":10001}"#),
        ],
    );
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let failed = service.checkin(&iid).await.unwrap();
    assert!(!failed.ok, "平台明确拒绝不能算成功");
    assert_eq!(
        http.call_count(WB_DAILY_URL),
        1,
        "失败只提交一次，不自动重试"
    );
    let before = serde_json::to_value(service.detail(&iid).await).unwrap();
    assert_eq!(before["claims"], serde_json::json!([]), "失败不记领取");

    let ok = service.checkin(&iid).await.unwrap();
    assert!(ok.ok && !ok.already);
    assert_eq!(http.call_count(WB_DAILY_URL), 2);
    let detail = serde_json::to_value(service.detail(&iid).await).unwrap();
    assert_eq!(detail["claims"].as_array().unwrap().len(), 1);
    assert_eq!(detail["claims"][0]["amount"], 10.0);
    assert!(ai_manager::app::checkin::store::lots_of(&db, &iid, 10).is_empty());

    // 成功后当天封闸：第三次点击不能再打签到接口
    let replay = service.checkin(&iid).await.unwrap();
    assert!(replay.ok && replay.already);
    assert_eq!(
        http.call_count(WB_DAILY_URL),
        2,
        "签到成功后当天不能再使用签到接口"
    );
}

#[tokio::test]
async fn travel_claim_records_only_confirmed_success_and_deduplicates_trip() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_workbuddy_account(&db);
    let http = Arc::new(MockHttp::new());
    http.on(
        TRAVEL_STATUS_URL,
        200,
        r#"{"code":0,"data":{"state":"arrived","record_id":7,"depart_at":1793234984}}"#,
    );
    http.on_sequence(
        TRAVEL_CLAIM_URL,
        vec![
            (
                200,
                r#"{"code":0,"data":{"already":true,"reward_credit":8}}"#,
            ),
            (200, r#"{"code":42,"msg":"拒绝"}"#),
            (200, r#"{"code":0,"data":{"reward_credit":8}}"#),
            (200, r#"{"code":0,"data":{"reward_credit":8}}"#),
        ],
    );
    let activity = ai_manager::app::activity::Service::new(db.clone(), http.clone());
    let checkin = Service::new(db, http, Arc::new(clock_at("2026-10-30T10:00:00+08:00")));
    assert!(activity.claim(&iid, "user").await.unwrap().already);
    assert!(activity.claim(&iid, "user").await.is_err());
    let before = serde_json::to_value(checkin.detail(&iid).await).unwrap();
    assert_eq!(before["claims"], serde_json::json!([]));
    for _ in 0..2 {
        assert!(activity.claim(&iid, "user").await.unwrap().ok);
    }
    let detail = serde_json::to_value(checkin.detail(&iid).await).unwrap();
    assert_eq!(detail["claims"].as_array().unwrap().len(), 1);
    assert_eq!(detail["claims"][0]["source"], "travel");
    assert_eq!(detail["claims"][0]["amount"], 8.0);
}

#[tokio::test]
async fn automatic_travel_keeps_claim_when_depart_fails_and_skips_replay() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_workbuddy_account(&db);
    ai_manager::app::activity::store::set(
        &db,
        &iid,
        ai_manager::app::activity::TravelPrefs {
            enabled: true,
            location_id: Some(1),
        },
    )
    .unwrap();
    let http = Arc::new(MockHttp::new());
    http.on(
        TRAVEL_STATUS_URL,
        200,
        r#"{"code":0,"data":{"state":"arrived","record_id":9,"depart_at":1793234984}}"#,
    );
    http.on_sequence(
        TRAVEL_CLAIM_URL,
        vec![
            (200, r#"{"code":0,"data":{"reward_credit":8}}"#),
            (200, r#"{"code":0,"data":{"already":true}}"#),
        ],
    );
    http.on(
        "https://www.workbuddy.cn/activity/growth/buddy/travel/config",
        200,
        r#"{"code":0,"data":{"locations":[{"id":1,"name":"咖啡馆"}]}}"#,
    );
    http.on(
        "https://www.workbuddy.cn/activity/growth/buddy/travel/depart",
        200,
        r#"{"code":42,"msg":"派出失败"}"#,
    );
    let activity = ai_manager::app::activity::Service::new(db.clone(), http.clone());
    let checkin = Service::new(db, http, Arc::new(clock_at("2026-10-30T10:00:00+08:00")));
    let first = activity.round("schedule").await;
    assert_eq!(first.claimed, 1);
    assert_eq!(first.failed, 1);
    let replay = activity.round("schedule").await;
    assert_eq!(replay.claimed, 0, "重放不能算本轮新领取");
    let detail = serde_json::to_value(checkin.detail(&iid).await).unwrap();
    assert_eq!(detail["claims"].as_array().unwrap().len(), 1);
    assert_eq!(detail["claims"][0]["source"], "travel");
}

#[tokio::test]
async fn manual_and_automatic_travel_share_time_identity_without_record_id() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_workbuddy_account(&db);
    ai_manager::app::activity::store::set(
        &db,
        &iid,
        ai_manager::app::activity::TravelPrefs {
            enabled: true,
            location_id: Some(1),
        },
    )
    .unwrap();
    let http = Arc::new(MockHttp::new());
    http.on(
        TRAVEL_STATUS_URL,
        200,
        r#"{"code":0,"data":{"state":"arrived","depart_at":1793234984}}"#,
    );
    http.on(TRAVEL_CLAIM_URL, 200, r#"{"code":0,"data":{}}"#);
    http.on(
        "https://www.workbuddy.cn/activity/growth/buddy/travel/config",
        200,
        r#"{"code":0,"data":{"locations":[{"id":1,"name":"咖啡馆"}]}}"#,
    );
    http.on(
        "https://www.workbuddy.cn/activity/growth/buddy/travel/depart",
        200,
        r#"{"code":42,"msg":"派出失败"}"#,
    );
    let activity = ai_manager::app::activity::Service::new(db.clone(), http);
    assert!(activity.claim(&iid, "user").await.unwrap().ok);
    assert_eq!(activity.round("schedule").await.claimed, 1);
    let rows = ai_manager::app::checkin::SqliteCheckin::new(&db)
        .claims(&iid)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].event_key.starts_with("travel:depart:"));
    assert_eq!(rows[0].amount, None);
}

const ZCODE_LIMIT_URL: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";
const ZCODE_SUBSCRIPTION_URL: &str = "https://open.bigmodel.cn/api/biz/subscription/list";
const QUOTA_20: &str = r#"{"code":200,"data":{"limits":[{"type":"TOKENS_LIMIT","unit":3,"number":1,"usage":100,"currentValue":20}]}}"#;
const QUOTA_80: &str = r#"{"code":200,"data":{"limits":[{"type":"TOKENS_LIMIT","unit":3,"number":1,"usage":100,"currentValue":80}]}}"#;

fn seed_zcode_account(db: &Db) -> String {
    let iid = "zcode:u1".to_string();
    let identity = AccountIdentity {
        iid: iid.clone(),
        platform: "zcode".into(),
        platform_label: "ZCode".into(),
        account_id: "u1".into(),
        name: "测试账号".into(),
        expires_at: None,
        source: "credentials.json".into(),
        requires_checkin: false,
        has_secret: true,
    };
    repo::upsert_identity(db, &identity, 0).unwrap();
    // config.provider 里的明文 apiKey 是 candidate_tokens 唯一不走 DPAPI 的通道
    let secret = br#"{"token":"","meta":{"config":{"provider":{"p1":{"name":"coding-plan","options":{"apiKey":"plain-test-api-key-0123456789"}}}}}}"#;
    repo::set_secret(db, &iid, secret, None).unwrap();
    iid
}

/// 免签到平台走 status() 时，新额度也必须落库：列表数值只认 credit_view，
/// 缓存停在旧百分比就等于这次刷新白做了。
#[tokio::test]
async fn status_refreshes_quota_cache_for_quota_only_platform() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_zcode_account(&db);
    let http = Arc::new(MockHttp::new());
    http.on_sequence(ZCODE_LIMIT_URL, vec![(200, QUOTA_20), (200, QUOTA_80)]);
    http.on(ZCODE_SUBSCRIPTION_URL, 200, r#"{"code":200,"data":[]}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());
    let store = ai_manager::app::checkin::SqliteCheckin::new(&db);

    let snap = service.credits(&iid).await.unwrap();
    assert!(snap.quota.is_some(), "额度型账号应拿到 quota");
    assert_eq!(
        store.view_of(&iid).unwrap().quota.values().next(),
        Some(&20.0)
    );

    // 平台侧额度已变成 80%，这一发不能把新值丢掉
    service.status(&iid).await.unwrap();
    assert_eq!(
        store.view_of(&iid).unwrap().quota.values().next(),
        Some(&80.0),
        "status 也必须把新额度写进 credit_view 缓存"
    );

    // 契约 21：列表数值从库里读，不从返回值里攒
    let mut rows = repo::list(&db).unwrap();
    ai_manager::app::checkin::store::hydrate(&db, &mut rows, clock.as_ref());
    assert_eq!(rows[0].quota.values().next(), Some(&80.0));
    assert_eq!(http.call_count(ZCODE_LIMIT_URL), 2, "不能为刷新多打接口");
}

/// 「成功但没拿到数值」和「查询失败」必须能区分，界面只认 error 字段。
#[tokio::test]
async fn credits_batch_marks_only_real_failures() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let ok_iid = seed_trae_account(&db);
    let bad_iid = "trae:u2".to_string();
    repo::upsert_identity(
        &db,
        &AccountIdentity {
            iid: bad_iid.clone(),
            platform: "trae".into(),
            platform_label: "Trae CN".into(),
            account_id: "u2".into(),
            name: "无凭据账号".into(),
            expires_at: None,
            source: "storage.json".into(),
            requires_checkin: true,
            has_secret: true,
        },
        0,
    )
    .unwrap();
    // 故意不写 secret_blob：load() 会明确报「没有保存凭据」

    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let out = service
        .credits_batch(&[ok_iid.clone(), bad_iid.clone()], "user")
        .await;
    assert_eq!(out.len(), 2);
    let ok = out.iter().find(|(iid, _)| iid == &ok_iid).unwrap();
    let bad = out.iter().find(|(iid, _)| iid == &bad_iid).unwrap();
    assert!(ok.1.error.is_none(), "查询成功不能标成失败");
    assert_eq!(ok.1.balance, Some(60.0));
    assert!(bad.1.error.is_some(), "真正的错误要有显式标记");
    assert!(bad.1.error.as_ref().unwrap().contains("没有保存凭据"));
}

// ---------------------------------------------------------------- ima：算力与签到同源

const IMA_REFRESH_URL: &str = "https://ima.qq.com/cgi-bin/auth_login/refresh";
const IMA_ACTIVITY_URL: &str = "https://ima.qq.com/cgi-bin/daily_login_activity/get_activity_info";
const IMA_BALANCE_URL: &str = "https://ima.qq.com/cgi-bin/token_manager/get_balance";
const IMA_CHECKIN_URL: &str = "https://ima.qq.com/cgi-bin/daily_login_activity/check_in";

fn seed_ima_account(db: &Db) -> String {
    let iid = "ima:1234567890123456".to_string();
    repo::upsert_identity(
        db,
        &AccountIdentity {
            iid: iid.clone(),
            platform: "ima".into(),
            platform_label: "ima".into(),
            account_id: "1234567890123456".into(),
            name: "ima 账号".into(),
            expires_at: None,
            source: "Cookies".into(),
            requires_checkin: true,
            has_secret: true,
        },
        0,
    )
    .unwrap();
    let secret = br#"{"refresh_token":"rt-live","expires_at":"","meta":{"ima_uid":"1234567890123456","uid_type":"2","ima_guid":"guid-abc"}}"#;
    repo::set_secret(db, &iid, secret, None).unwrap();
    iid
}

/// `today_status == 2` = 平台说今天已签。
fn ima_http(today: i64) -> Arc<MockHttp> {
    let http = Arc::new(MockHttp::new());
    http.on(IMA_REFRESH_URL, 200, r#"{"code":0,"token":"tk-live"}"#);
    http.on(
        IMA_ACTIVITY_URL,
        200,
        &format!(
            r#"{{"code":0,"infos":[{{"top":"今日","status":{today}}},{{"top":"满签奖励","status":4}}],"checkin_days":5,"total_reward_points":120}}"#
        ),
    );
    http.on(IMA_BALANCE_URL, 200, r#"{"code":0,"balance":"650","display_amount":"650"}"#);
    http.on(IMA_CHECKIN_URL, 200, r#"{"code":0,"reward_received":10}"#);
    http
}

/// ima 的「查算力」和「今天签没签」是**同一发活动面板请求**回答的。
///
/// 用户在 ima 官方客户端签过之后，本工具刷一次算力就该显示「已签」——
/// 活动面板已经在手上，把结论丢掉等于让用户对着「待查询」干等，
/// 而且下一轮还会再问一次接口。这里断言零新增请求。
#[tokio::test]
async fn ima_credits_refresh_records_platform_checkin() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_ima_account(&db);
    let http = ima_http(2);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let store = ai_manager::app::checkin::SqliteCheckin::new(&db);
    assert!(
        !store.marked_today(&iid, clock.as_ref()),
        "前提：本工具没有这个账号的签到记录（用户在官方客户端签的）"
    );

    let snapshot = service.credits(&iid).await.unwrap();
    assert_eq!(snapshot.balance, Some(650.0), "算力照旧要刷出来");
    assert_eq!(
        snapshot.checked_in,
        Some(true),
        "活动面板已经说了今天已签，结论不能丢"
    );
    assert!(
        store.marked_today(&iid, clock.as_ref()),
        "平台确认已签后，本地标记必须补上"
    );

    let mut rows = repo::list(&db).unwrap();
    ai_manager::app::checkin::store::hydrate(&db, &mut rows, clock.as_ref());
    assert_eq!(
        rows[0].checked_in,
        Some(true),
        "列表要显示「已签」，不是「待查询」"
    );

    // 隔离要求：这一发只能是 snapshot 自己的三个请求，不许为了签到状态多发一次
    assert_eq!(http.call_count(IMA_REFRESH_URL), 1);
    assert_eq!(http.call_count(IMA_ACTIVITY_URL), 1);
    assert_eq!(http.call_count(IMA_BALANCE_URL), 1);
    assert_eq!(http.call_count(IMA_CHECKIN_URL), 0, "查状态不该顺手提交签到");
    assert_eq!(http.calls().len(), 3, "零新增请求");
}

/// 平台说「今天还没签」时不能凭本地猜测补标记，也不许顺手替用户签。
#[tokio::test]
async fn ima_credits_refresh_does_not_mark_when_platform_says_unchecked() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_ima_account(&db);
    let http = ima_http(3);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let snapshot = service.credits(&iid).await.unwrap();
    assert_eq!(snapshot.checked_in, Some(false));
    assert!(
        !ai_manager::app::checkin::SqliteCheckin::new(&db)
            .marked_today(&iid, clock.as_ref()),
        "平台说没签就不能标记已签"
    );
    assert_eq!(http.call_count(IMA_CHECKIN_URL), 0, "刷积分不代签");

    let mut rows = repo::list(&db).unwrap();
    ai_manager::app::checkin::store::hydrate(&db, &mut rows, clock.as_ref());
    assert_eq!(rows[0].checked_in, Some(false), "列表要显示「未签」");
}

/// 隔离防线：接口分离的平台，积分那一发**不许**顺带去看签到状态。
///
/// ima 的算力与签到同源，可以带结论；Trae 的签到状态在另一个端点上，
/// 为了填一个字段去打它，就把 5 分钟一轮的积分刷新变成了状态端点的脚本样本。
/// 这条断言存在的意义是：以后有人想「顺手统一一下」时会立刻红。
#[tokio::test]
async fn split_endpoint_platforms_never_report_checkin_from_credits() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let snapshot = service.credits(&iid).await.unwrap();
    assert_eq!(
        snapshot.checked_in, None,
        "Trae 的积分接口看不到签到状态，必须留 None"
    );
    assert_eq!(http.call_count(STATUS_URL), 0);
    assert_eq!(http.call_count(CLAIM_URL), 0);
    assert!(
        !ai_manager::app::checkin::SqliteCheckin::new(&db)
            .marked_today(&iid, clock.as_ref()),
        "没观察到结论就不能落任何标记"
    );
}

/// 「签到 · 积分」对今日已签的账号只刷积分，绝不重复提交签到接口。
#[tokio::test]
async fn refresh_round_skips_checkin_for_already_marked_accounts() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_trae_account(&db);
    let http = mock_http(200, r#"{"code":0}"#);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());
    ai_manager::app::checkin::SqliteCheckin::new(&db)
        .mark_today(&iid, clock.as_ref())
        .unwrap();

    let report = service
        .refresh_round(std::slice::from_ref(&iid), "user")
        .await;
    assert_eq!(report.total, 1);
    assert_eq!(report.already, 1, "已签应归入「已签」而不是新签");
    assert_eq!(report.signed, 0);
    assert_eq!(report.credits.len(), 1);
    assert_eq!(report.credits[0].snapshot.balance, Some(60.0), "积分照旧要刷");
    assert_eq!(http.call_count(CLAIM_URL), 0, "已签不许再提交");
    assert_eq!(http.call_count(STATUS_URL), 0, "已签也不许再查状态");
}

/// 平台在积分那一发说「已签」（ima），合并按钮同样不再提交签到。
#[tokio::test]
async fn refresh_round_trusts_platform_verdict_without_reclaiming() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_ima_account(&db);
    let http = ima_http(2);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let report = service
        .refresh_round(std::slice::from_ref(&iid), "user")
        .await;
    assert_eq!(report.total, 1);
    assert_eq!(report.already, 1);
    assert_eq!(report.signed, 0);
    assert_eq!(report.credits[0].snapshot.balance, Some(650.0));
    assert_eq!(http.call_count(IMA_CHECKIN_URL), 0, "平台说已签就别再签");
    assert!(
        ai_manager::app::checkin::SqliteCheckin::new(&db)
            .marked_today(&iid, clock.as_ref()),
        "平台结论要落本地标记"
    );
}

/// 还没签的账号，合并按钮要真的把它签掉——一次调用走完两件事。
#[tokio::test]
async fn refresh_round_signs_pending_accounts_in_one_pass() {
    let paths = TestPaths::new();
    let db = Arc::new(Db::open_at(&paths.join("app.db")).unwrap());
    let iid = seed_ima_account(&db);
    // today_status == 3 = 可领取
    let http = ima_http(3);
    let clock = Arc::new(clock_at("2026-10-30T10:00:00+08:00"));
    let service = Service::new(db.clone(), http.clone(), clock.clone());

    let report = service
        .refresh_round(std::slice::from_ref(&iid), "user")
        .await;
    assert_eq!(report.total, 1);
    assert_eq!(report.signed, 1, "没签的账号要真的签一次");
    assert_eq!(report.already, 0);
    assert!(http.call_count(IMA_CHECKIN_URL) >= 1, "必须真的提交签到");
    assert!(
        ai_manager::app::checkin::SqliteCheckin::new(&db)
            .marked_today(&iid, clock.as_ref()),
        "签成功要落标记，下次不再触发"
    );

    // 再点一次：已签，不重复提交
    let before = http.call_count(IMA_CHECKIN_URL);
    let again = service
        .refresh_round(std::slice::from_ref(&iid), "user")
        .await;
    assert_eq!(again.already, 1);
    assert_eq!(again.signed, 0);
    assert_eq!(
        http.call_count(IMA_CHECKIN_URL),
        before,
        "第二次点按钮不能再打签到接口"
    );
}
