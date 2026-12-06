// zcode 的 IPC 命令：只做转接，业务在 app/zcode。
//
// 账号库里改了登录的几个动作（保存登录 / 切换 / 关闭客户端）做完都推一次 `zcode:state`：
// 界面上「当前」标记与「有未保存的登录」靠它跟上，不必等下一轮监测。

use super::*;
use crate::app::db::Db;
use crate::app::error::ErrorKind;
use crate::app::model_quota::QuotaBatchReport;
use crate::app::providers::zcode::ZCodeProvider;
use crate::app::zcode::types::{
    ZcodeAccountResult, ZcodeCaptchaConfig, ZcodeEligibility, ZcodeLoginStart, ZcodeSettings,
    ZcodeState, ZcodeSwitchReport,
};
use crate::app::zcode::{claim, oauth, quota, settings, store};
use std::sync::Arc;

/// 库上的同步操作放到阻塞线程里跑，错误按既有口径解包成 `{kind, message}`。
async fn run_db<T: Send + 'static>(
    db: Arc<Db>,
    f: impl FnOnce(&Db) -> Result<T, AppError> + Send + 'static,
) -> std::result::Result<T, String> {
    crate::app::runtime::blocking(move || f(&db))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 读一次运行现状并推给界面。读失败只记日志：这是一次附带的状态刷新，主操作已经成功。
async fn push_state(db: &Arc<Db>) {
    let read = db.clone();
    match run_db(read, move |db| store::state(db, &ZCodeProvider::new())).await {
        Ok(state) => crate::app::events::emit("zcode:state", &state),
        Err(e) => log::log(
            Level::Warn,
            "zcode",
            format!("刷新 ZCode 运行现状失败：{e}"),
        ),
    }
}

pub async fn zcode_state(state: &AppState) -> std::result::Result<ZcodeState, String> {
    let db = state.db.clone();
    run_db(db, move |db| store::state(db, &ZCodeProvider::new())).await
}

pub async fn zcode_settings(state: &AppState) -> std::result::Result<ZcodeSettings, String> {
    let db = state.db.clone();
    run_db(db, move |db| Ok(settings::get(db))).await
}

pub async fn zcode_settings_set(
    state: &AppState,
    input: ZcodeSettings,
) -> std::result::Result<ZcodeSettings, String> {
    let db = state.db.clone();
    let saved = run_db(db, move |db| settings::set(db, input)).await?;
    push_state(&state.db).await;
    Ok(saved)
}

/// 把客户端当前登录存进账号库。`name` 给了就设成别名。
pub async fn zcode_capture(
    state: &AppState,
    name: Option<String>,
) -> std::result::Result<ZcodeAccountResult, String> {
    let started = std::time::Instant::now();
    let db = state.db.clone();
    let result = run_db(db, move |db| {
        store::capture(db, &ZCodeProvider::new(), name.as_deref())
    })
    .await?;
    if result.ok {
        // 新存的登录还没有额度读数：补刷一次，卡片上不至于一直写着「点刷新获取」
        if let Some(iid) = result.iid.as_deref() {
            quota::spawn_refresh(state.db.clone(), iid);
        }
    }
    push_state(&state.db).await;
    log::action(
        "zcode_capture",
        "user",
        result.ok,
        started.elapsed().as_millis() as u64,
        result.message.clone(),
    );
    Ok(result)
}

pub async fn zcode_switch(
    state: &AppState,
    iid: String,
    force: Option<bool>,
) -> std::result::Result<ZcodeSwitchReport, String> {
    let started = std::time::Instant::now();
    let db = state.db.clone();
    // 闭包按值拿走一份 iid；切换成功后还要用原值补刷这个账号的额度
    let target = iid.clone();
    let outcome = run_db(db, move |db| {
        store::switch(db, &ZCodeProvider::new(), &target, force.unwrap_or(false))
    })
    .await;
    // 切换改了客户端登录：无论成败界面上的「当前」都要重读
    push_state(&state.db).await;
    match outcome {
        Ok(report) => {
            if report.switched {
                quota::spawn_refresh(state.db.clone(), &iid);
            }
            log::action(
                "zcode_switch",
                "user",
                true,
                started.elapsed().as_millis() as u64,
                report.message.clone(),
            );
            Ok(report)
        }
        Err(e) => {
            log::action(
                "zcode_switch",
                "user",
                false,
                started.elapsed().as_millis() as u64,
                format!("切换 ZCode 登录失败：{e}"),
            );
            Err(e)
        }
    }
}

pub async fn zcode_kill(state: &AppState) -> std::result::Result<ZcodeState, String> {
    let db = state.db.clone();
    // 关客户端要等进程真正退出（最多 5 秒），放阻塞线程
    let next = run_db(db, move |db| store::kill(db, &ZCodeProvider::new())).await?;
    crate::app::events::emit("zcode:state", &next);
    Ok(next)
}

/// 刷新额度。`iids` 缺省 / null / 空数组 = 全部可见的 ZCode 账号。
pub async fn zcode_quota_refresh(
    state: &AppState,
    iids: Option<Vec<String>>,
) -> std::result::Result<QuotaBatchReport, String> {
    let db = state.db.clone();
    let rows = run_db(db, move |db| {
        store::visible_targets(db, iids.as_deref(), false)
    })
    .await?;
    Ok(quota::refresh_batch(
        state.db.clone(),
        state.checkin.http().clone(),
        &rows,
        "user",
    )
    .await)
}

/// 刷新活动资格：逐个上报激活事件并查可领套餐。
pub async fn zcode_refresh_eligibility(
    state: &AppState,
    iids: Option<Vec<String>>,
) -> std::result::Result<Vec<ZcodeEligibility>, String> {
    claim::refresh_eligibility(
        state.db.clone(),
        state.checkin.http().clone(),
        iids.as_deref(),
    )
    .await
    .map_err(err_text)
}

pub async fn zcode_captcha_config(
    state: &AppState,
) -> std::result::Result<ZcodeCaptchaConfig, String> {
    Ok(claim::captcha_config(state.checkin.http().as_ref()).await)
}

/// 打开登录窗口开始添加账号。结果走 SSE `zcode:login`，这里只回「已开始」。
pub async fn zcode_login_start(
    state: &AppState,
    provider: String,
) -> std::result::Result<ZcodeLoginStart, String> {
    let started = std::time::Instant::now();
    let http = state.checkin.http().clone();
    let outcome = oauth::start(state.db.clone(), http, &provider).await;
    let ok = outcome.is_ok();
    let message = match &outcome {
        Ok(start) => format!("已打开 ZCode {} 的登录窗口", start.label),
        Err(e) => format!("打开 ZCode 登录窗口失败：{}", e.message),
    };
    log::action(
        "zcode_login_start",
        "user",
        ok,
        started.elapsed().as_millis() as u64,
        message,
    );
    outcome.map_err(err_text)
}

/// 取消进行中的登录（没有流程在跑时什么也不做）。
pub async fn zcode_login_cancel(_state: &AppState) -> std::result::Result<(), String> {
    let cancelled = oauth::cancel();
    log::action(
        "zcode_login_cancel",
        "user",
        true,
        0,
        if cancelled {
            "已请求取消 ZCode 登录"
        } else {
            "没有进行中的 ZCode 登录"
        },
    );
    Ok(())
}
