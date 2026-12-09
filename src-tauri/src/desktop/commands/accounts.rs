// accounts 的 IPC 命令：只做转接，业务在 app/ 对应模块。

use super::*;
use crate::app::accounts::task_resolver::EffectiveTask;
use crate::app::error::ErrorKind;

// ------------------------------------------------------------------ 账号中心

pub async fn account_list(
    state: &AppState,
) -> std::result::Result<Vec<crate::app::accounts::AccountView>, String> {
    let db = state.db.clone();
    // 数据库调用必须在阻塞线程里跑，否则界面在等结果期间没有响应
    let mut rows: Vec<crate::app::accounts::AccountView> = crate::app::runtime::blocking(
        move || -> std::result::Result<Vec<crate::app::accounts::AccountView>, AppError> {
            let mut rows = crate::app::accounts::repo::list(&db)?;
            // 余额 / 今日已签 从库里补出来：重扫与重启都不会把它们冲掉（契约 21）
            crate::app::checkin::store::hydrate(&db, &mut rows, &crate::app::clock::SystemClock);
            // ZCode 的额度读数挂在账号行上：最近一次刷新的结果，没刷过就是空
            crate::app::zcode::quota::decorate(&db, &mut rows);
            // 脱敏在出口做一次：前端不必各自实现，也就不会有人漏掉
            for row in &mut rows {
                row.name = row.display_name();
            }
            // 登录态按各平台自己声明的凭据形态算，界面只渲染结论。
            // 复用已取到的 rows 算可切换集合：login_state::decorate 内部会再
            // repo::list 一遍（账号列表的第二次全量扫描），这里直接用同一份 rows，
            // 判据与 decorate 一致：current_iids + switchable_from + compute。
            if !rows.is_empty() {
                let current: std::collections::HashSet<String> =
                    crate::app::accounts::switch::current_iids()
                        .into_iter()
                        .collect();
                let switchable = crate::app::accounts::switch::switchable_from(&db, &rows)?;
                let now = chrono::Local::now().timestamp_millis();
                for row in &mut rows {
                    let Some(provider) = crate::app::providers::for_iid(&row.iid) else {
                        // 平台键不在登记表里（历史遗留行）：留 None，界面回落旧日期渲染
                        continue;
                    };
                    row.login = Some(crate::app::accounts::login_state::compute(
                        &provider.credential_shape(),
                        row.has_secret,
                        row.expires_at,
                        row.last_fail_kind.as_deref(),
                        current.contains(&row.iid),
                        switchable.contains(&row.iid),
                        now,
                    ));
                }
            }
            Ok(rows)
            },
        )
        .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)?;
    // CodeBuddy 落位：两端登录态整批只读一遍，再按 uid 对到国内版行上
    crate::app::accounts::decorate_codebuddy(state.sessions.roots(), &mut rows).await;
    Ok(rows)
}

/// 设置账号别名；传空字符串恢复平台昵称。别名单独存 kv，重扫不会覆盖。
pub async fn account_set_alias(
    state: &AppState,
    iid: String,
    alias: String,
) -> std::result::Result<String, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::repo::set_alias(&db, &iid, &alias))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 平台奖励积分明细：按包名聚合的剩余/总量/到期（对应网页「套餐与积分」）。
pub async fn account_reward_credits(
    state: &AppState,
    iid: String,
) -> std::result::Result<crate::app::providers::workbuddy::RewardCredits, String> {
    state.checkin.reward_credits(&iid).await.map_err(err_text)
}

/// Hy4 flash 与 DS V4.1 Flash 的免费额度：读本机客户端会话里各模型最近一次的 usage.quota。
/// 只有 WorkBuddy 两版有这项读数；其它平台直接给空，不把同一份数据挂到别人名下。
/// 按账号 uid 过滤会话，同版本不同账号不串号；不主动发对话请求，避免消耗额度。
pub async fn model_free_quota(
    state: &AppState,
    iid: String,
) -> std::result::Result<Vec<crate::app::model_quota::ModelFreeQuota>, String> {
    if crate::app::providers::platform_of(&iid) != Some("workbuddy") {
        return Ok(Vec::new());
    }
    let intl = crate::app::providers::client_key_of(&iid) == "workbuddy_intl";
    let (_, cred) = crate::app::accounts::load_credential(state.db.clone(), &iid)
        .await
        .map_err(err_text)?;
    // uid 先转成 Option 再 move 进闭包：latest 内部对 None 与 Some("") 一视同仁，
    // 都走「不按账号过滤」那条路，与原写法口径一致
    let uid = cred.meta_str("uid").map(str::to_string);
    let roots = crate::app::clients::Roots::system();
    // 递归扫会话 jsonl 是纯盘活：放阻塞线程，别让界面在等结果期间变灰
    crate::app::runtime::blocking(move || {
        crate::app::model_quota::latest(&roots, intl, uid.as_deref())
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)
}

/// 主动刷新：发一次最小对话，取服务端下发的实时额度（本地快照只作参考）。
pub async fn model_free_quota_refresh(
    state: &AppState,
    iid: String,
    model: String,
) -> std::result::Result<Option<crate::app::model_quota::ModelFreeQuota>, String> {
    state
        .checkin
        .probe_model_quota(&iid, &model)
        .await
        .map_err(err_text)
}

/// 平台级「一键刷新模型免费额度」：对指定版本的**全部** WorkBuddy 账号逐个发一次最小对话，
/// 取服务端下发的实时额度。逐账号经 SSE 推 `quota:refreshed` 与 `progress`，最后回汇总。
///
/// 停用账号照样刷新：停用只挡自动任务，用户亲手点的刷新没有理由绕开它。
/// 每一发都真实消耗用户额度，所以逐账号顺序发、不并发。
pub async fn model_free_quota_refresh_all(
    state: &AppState,
    edition: String,
) -> std::result::Result<crate::app::model_quota::QuotaBatchReport, String> {
    // 入参先校验：非法版本不该走到任何账号读取
    let edition = crate::app::model_quota::Edition::parse(&edition).map_err(err_text)?;
    let db = state.db.clone();
    let started = std::time::Instant::now();
    let rows = crate::app::runtime::blocking(move || crate::app::accounts::repo::list(&db))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)?;
    let batch = crate::app::model_quota::batch_id();
    let outcome = state
        .checkin
        .refresh_model_quota_batch(&rows, edition, &batch)
        .await;
    let report = outcome.report();
    // 逐账号的失败与跳过已由批量函数记条目；这里只交代整次动作的结论
    log::action(
        "model_free_quota_refresh_all",
        "user",
        report.failed == 0,
        started.elapsed().as_millis() as u64,
        format!(
            "一键刷新模型免费额度（{}）：{}",
            edition.label(),
            report.message
        ),
    );
    Ok(report)
}

/// 本地用量统计：从客户端会话 jsonl 的 `providerData.rawUsage` 汇总 token 与积分。
/// 只有 WorkBuddy 两版有本地记录，其它平台直接给「不可用」；按账号 uid 归集会话，
/// 同版本不同账号不串号。全程只读落盘记录，不发对话请求（发一次本身就消耗额度）。
pub async fn account_usage(
    state: &AppState,
    iid: String,
) -> std::result::Result<crate::app::usage::AccountUsage, String> {
    // 非 WorkBuddy 平台不读盘：直接回「暂未接入」，界面据此显示原因而不是一堆 0
    if let Some(usage) = crate::app::usage::unsupported_result(&iid) {
        return Ok(usage);
    }
    let intl = crate::app::usage::intl_of(&iid);
    let (_, cred) = crate::app::accounts::load_credential(state.db.clone(), &iid)
        .await
        .map_err(err_text)?;
    let uid = cred.meta_str("uid").map(str::to_string).unwrap_or_default();
    if uid.is_empty() {
        return Ok(crate::app::usage::AccountUsage::unavailable(
            "凭据里没有账号 uid，无法定位本地会话",
        ));
    }
    let roots = crate::app::clients::Roots::system();
    // 扫 jsonl 是纯磁盘活：放阻塞线程，别让界面在等结果期间变灰
    crate::app::runtime::blocking(move || crate::app::usage::for_uid(&roots, intl, &uid))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 启用/停用账号：只影响自动签到与自动积分轮询，手动单账号操作仍可执行。
pub async fn account_set_enabled(
    state: &AppState,
    iid: String,
    enabled: bool,
) -> std::result::Result<bool, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || {
        crate::app::accounts::repo::set_enabled(&db, &iid, enabled)
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)
}

pub async fn account_reorder(
    state: &AppState,
    iids: Vec<String>,
) -> std::result::Result<(), String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::repo::reorder(&db, &iids))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

pub async fn account_delete(state: &AppState, iid: String) -> std::result::Result<bool, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::repo::delete(&db, &iid))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 扫描各客户端登录态并入库。
/// 走 `spawn_blocking`：读客户端库 + DPAPI/AES 解密是纯阻塞活，放主线程会让窗口变灰。
pub async fn account_scan(
    state: &AppState,
) -> std::result::Result<crate::app::accounts::ScanReport, String> {
    let db = state.db.clone();
    // 结果由调用方记账：启动扫描在后台落动作行，界面手动扫描由前端命令面回传
    crate::app::runtime::blocking(move || crate::app::accounts::scan_all(&db))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 只扫描一个平台。ima 这类只存在于本机客户端的平台不该顺带读其他客户端，
/// 否则一个「扫描客户端」会把六家客户端全拉起来，错误也会混在一起。
pub async fn account_scan_platform(
    state: &AppState,
    platform: String,
) -> std::result::Result<crate::app::accounts::ScanReport, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::scan_platform(&db, &platform))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 用 Cookie 添加账号（豆包这类「没有可借用登录流程」的平台）。
///
/// 返回新账号的 iid：同一份 Cookie 重复添加会落回同一行，界面按 iid 就能判重。
pub async fn account_add_cookie(
    state: &AppState,
    platform: String,
    cookie: String,
    name: String,
) -> std::result::Result<String, String> {
    let db = state.db.clone();
    let identity = crate::app::runtime::blocking(move || {
        crate::app::accounts::cookie::add(&db, &platform, &cookie, &name)
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)?;
    crate::app::log::action(
        "添加账号",
        "user",
        true,
        0,
        format!(
            "用 Cookie 添加账号：{}（{}）",
            identity.name, identity.platform_label
        ),
    );
    Ok(identity.iid)
}

// ---------------------------------------------------------------- 豆包浏览器登录

/// 探测本机可用的 Chrome / Edge（只判断 exe 在不在，不碰用户日常浏览器）。
pub async fn doubao_browser_list(
) -> std::result::Result<Vec<crate::app::accounts::browser_login::BrowserInfo>, String> {
    crate::app::runtime::blocking(crate::app::accounts::browser_login::discover_browsers)
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))
}

/// 发起豆包浏览器登录：起一个独立临时会话窗口，后台轮询 cookie、核验身份并入库。
/// 返回「已开始」的即时状态；后续进度走 `doubao:login` 事件，成功还会推 `account:login`。
pub async fn doubao_browser_login_start(
    state: &AppState,
    browser_id: Option<String>,
) -> std::result::Result<crate::app::accounts::browser_login::BrowserLoginStatus, String> {
    let db = state.db.clone();
    let status = crate::app::accounts::browser_login::start(db, browser_id).map_err(err_text)?;
    log::log(
        Level::Info,
        "accounts",
        format!("豆包浏览器登录：已发起（state={}）", status.state),
    );
    Ok(status)
}

/// 当前浏览器登录会话的状态（弹窗轮询用；有 `doubao:login` 事件时也可以只靠事件）。
pub async fn doubao_browser_login_status(
) -> std::result::Result<crate::app::accounts::browser_login::BrowserLoginStatus, String> {
    Ok(crate::app::accounts::browser_login::status())
}

/// 取消进行中的豆包浏览器登录。
pub async fn doubao_browser_login_cancel(
) -> std::result::Result<crate::app::accounts::browser_login::BrowserLoginStatus, String> {
    Ok(crate::app::accounts::browser_login::cancel())
}

/// 浏览器登录第一步：申请登录地址 → 后台等登录完成。
/// **不自动打开浏览器**：界面自己给出链接和「在浏览器打开」，避免一次点击弹两个窗口。
/// 登录成功后由后台任务入库并 emit `account:login`，界面据此刷新。
pub async fn account_login_start(
    state: &AppState,
    platform: String,
) -> std::result::Result<crate::app::accounts::login::LoginStart, String> {
    let pending = crate::app::accounts::login::start(&platform)
        .await
        .map_err(err_text)?;
    log::log(
        Level::Info,
        "accounts",
        format!(
            "浏览器登录：已生成 {} 的登录链接，等待用户在浏览器完成授权",
            pending.start.label
        ),
    );

    spawn_login_wait(
        state.db.clone(),
        platform,
        pending.ticket.clone(),
        "account_login",
        "浏览器登录",
    );
    Ok(pending.start)
}

/// 详情页的「重新授权」：给已有账号重新走一遍浏览器登录，成功后凭据自动落库。
///
/// 与「添加账号」的差异只有两点：
///   1. 平台键由 **iid** 推出来（WorkBuddy 国际版带 `@intl`），界面不用自己拼；
///   2. 日志按「重新授权」记，事后能分清这一次是补凭据还是加号。
///
/// 凭据由 `login::save()` 自动保存：iid 相同 = 覆盖这个账号的凭据与到期时间；
/// 登进了别的账号 = 作为新账号入库（返回值里带新 iid，界面据此提示）。
pub async fn account_reauth_start(
    state: &AppState,
    iid: String,
) -> std::result::Result<crate::app::accounts::login::LoginStart, String> {
    let db = state.db.clone();
    let key = {
        let db = db.clone();
        crate::app::runtime::blocking(move || {
            crate::app::accounts::login::reauth_platform(&db, &iid)
        })
        .await
        .map_err(err_text)?
        .map_err(err_text)?
    };

    let pending = crate::app::accounts::login::start(&key)
        .await
        .map_err(err_text)?;
    log::log(
        Level::Info,
        "accounts",
        format!(
            "重新授权：已生成 {} 的登录链接，等待用户在浏览器完成授权",
            pending.start.label
        ),
    );

    spawn_login_wait(
        db,
        key,
        pending.ticket.clone(),
        "account_reauth",
        "重新授权",
    );
    Ok(pending.start)
}

/// 登录的后半段：后台等授权 → 入库 → 推 `account:login`。
/// 「添加账号」与「重新授权」共用：两处各写一遍必然有一处忘了落失败日志。
fn spawn_login_wait(
    db: std::sync::Arc<crate::app::db::Db>,
    platform_key: String,
    ticket: String,
    action: &'static str,
    scene: &'static str,
) {
    // 日志要用平台名，但 platform_key 会被 move 进阻塞闭包，先留一份
    let log_platform = platform_key.clone();
    crate::app::runtime::runtime().spawn(async move {
        let result = crate::app::runtime::blocking(move || {
            crate::app::accounts::login::wait_for_login(&db, &platform_key, &ticket)
        })
        .await;
        let outcome = match result {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(e)) | Err(e) => {
                // 失败原因必须带 kind 与 detail：只有一句「登录超时」时，
                // 分不清是网络、平台拒绝还是用户没操作
                log::fail(
                    "accounts",
                    action,
                    format!("{scene}失败：{}", e.message),
                    format!("{} · 平台={log_platform}", e.evidence()),
                );
                crate::app::accounts::login::LoginOutcome {
                    ok: false,
                    message: e.message,
                    iid: String::new(),
                }
            }
        };
        if outcome.ok {
            log::log(
                Level::Info,
                "accounts",
                format!("{scene}：{}", outcome.message),
            );
        }
        crate::app::events::emit("account:login", &outcome);
    });
}

/// 「刷新所有账号状态」：重扫客户端登录态 + 用凭据包校正到期时间。
///
/// 要点是**让本地库追上客户端的实际登录情况**：登录态被客户端刷新过、凭据换了、
/// 到期时间变了，界面上的「剩 N 天」「已过期」都跟着一起更新。
/// 不自己实现 token 续期——凭据真过期了就重新授权，走平台自己的登录页。
///
/// 走阻塞线程：读客户端库 + 逐个解密凭据全是磁盘活，放主线程会让窗口变灰。
pub async fn account_refresh_all(
    state: &AppState,
) -> std::result::Result<crate::app::accounts::refresh::RefreshReport, String> {
    let db = state.db.clone();
    let started = std::time::Instant::now();
    let report =
        crate::app::runtime::blocking(move || crate::app::accounts::refresh::refresh_all(&db))
            .await
            .map_err(err_text)?
            .map_err(err_text)?;
    // 失败明细必须进日志：界面只说「N 个账号有问题」，事后要能查是哪几个、什么原因
    let detail = if report.errors.is_empty() {
        String::new()
    } else {
        format!(" | 失败明细: {}", report.errors.join("；"))
    };
    log::action(
        "account_refresh_all",
        "user",
        report.errors.is_empty(),
        started.elapsed().as_millis() as u64,
        format!(
            "刷新账号状态：{} 个账号 · 有凭据 {} · 缺凭据 {} · 已过期 {} · 临期 {} · 校正到期 {} · 当前登录 {} · 扫描 {}（新增 {}）{detail}",
            report.total,
            report.with_secret,
            report.missing_secret,
            report.expired,
            report.expiring,
            report.updated,
            report.current,
            report.scanned,
            report.added
        ),
    );
    Ok(report)
}

/// 刷新单个账号的凭据：**不管当前是否过期都重扫一次**，把客户端里的最新凭据
/// 与有效期写回本地库；刷新完仍过期才明确告诉用户「只能重新授权」。
/// **不猜任何平台的 refresh 协议**。
///
/// 走阻塞线程：重扫要读客户端文件、解密凭据，是纯磁盘活。
pub async fn account_refresh_credential(
    state: &AppState,
    iid: String,
) -> std::result::Result<crate::app::accounts::RefreshCredentialOutcome, String> {
    let db = state.db.clone();
    let target = iid.clone();
    let started = std::time::Instant::now();
    let outcome = crate::app::runtime::blocking(move || {
        crate::app::accounts::refresh_credential(&db, &target)
    })
    .await
    .map_err(err_text)?;
    match &outcome {
        Ok(out) => log::action(
            "account_refresh_credential",
            "user",
            out.state != crate::app::accounts::RefreshCredentialState::NeedReauth,
            started.elapsed().as_millis() as u64,
            format!("刷新凭据 {iid}：{:?} · {}", out.state, out.message),
        ),
        Err(e) => log::fail(
            "accounts",
            "account_refresh_credential",
            format!("刷新凭据 {iid} 失败：{}", e.message),
            serde_json::json!({ "kind": e.kind.as_str(), "iid": iid }).to_string(),
        ),
    }
    outcome.map_err(err_text)
}

/// 读取 token 自身的有效期：只解 JWT payload 的 `exp`，不联网、不写库。
///
/// 与界面上的「凭据到期」可能不同——后者优先用客户端票据写的到期时间；
/// 这里只回答「这张 token 到什么时候」。非 JWT / 没有 exp 时返回 null，
/// 界面要说「平台未提供」，不能当成 0 或已过期。
pub async fn account_token_expiry(
    state: &AppState,
    iid: String,
) -> std::result::Result<Option<i64>, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || {
        let bytes = crate::app::accounts::repo::secret_of(&db, &iid)?.ok_or_else(|| {
            AppError::new(
                crate::app::error::ErrorKind::Invalid,
                "这个账号没有保存凭据",
            )
        })?;
        let cred = crate::app::accounts::credential::Credential::parse(&bytes)?;
        Ok::<_, AppError>(crate::app::timeutil::jwt_exp_ms(&cred.token))
    })
    .await
    .map_err(err_text)?
    .map_err(err_text)
}

/// 读取一个账号的任务开关；没写过的任务按「开」处理，界面据此画开关。
pub async fn account_task_flags(
    state: &AppState,
    iid: String,
) -> std::result::Result<crate::app::accounts::taskflags::Flags, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::taskflags::get(&db, &iid))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

/// 写入一个账号的任务开关。`config_set` 是整份覆盖，这里按 iid 合并，
/// 不会把别的账号或别的配置冲掉。
pub async fn account_task_flags_set(
    state: &AppState,
    iid: String,
    flags: crate::app::accounts::taskflags::Flags,
) -> std::result::Result<(), String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::taskflags::set(&db, &iid, flags))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

/// 账号功能开关：一个 kv 同时给出平台总闸与逐号开关，页面据此决定按钮显隐与置灰。
pub async fn account_feature_gates(
    state: &AppState,
) -> std::result::Result<crate::app::accounts::feature_gates::FeatureGates, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::feature_gates::view(&db))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

/// 平台总闸：关掉后这一平台该类动作按钮不再显示。
pub async fn account_feature_gate_platform(
    state: &AppState,
    platform: String,
    feature: String,
    enabled: bool,
) -> std::result::Result<crate::app::accounts::feature_gates::FeatureGates, String> {
    let db = state.db.clone();
    let result = crate::app::runtime::blocking(move || {
        crate::app::accounts::feature_gates::set_platform(&db, &platform, &feature, enabled)?;
        crate::app::accounts::feature_gates::view(&db)
    })
    .await
    .map_err(err_text)?;
    result.map_err(err_text)
}

/// 账号开关：关掉后这个账号该类动作按钮置灰不可点，但入口仍然可见。
pub async fn account_feature_gate_account(
    state: &AppState,
    iid: String,
    feature: String,
    enabled: bool,
) -> std::result::Result<crate::app::accounts::feature_gates::FeatureGates, String> {
    let db = state.db.clone();
    let result = crate::app::runtime::blocking(move || {
        crate::app::accounts::feature_gates::set_account(&db, &iid, &feature, enabled)?;
        crate::app::accounts::feature_gates::view(&db)
    })
    .await
    .map_err(err_text)?;
    result.map_err(err_text)
}

/// 每个账号每项自动任务的最终生效结果与阻断原因。页面与调度器共用这一份裁决。
pub async fn account_task_effective(
    state: &AppState,
) -> std::result::Result<
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, EffectiveTask>>,
    String,
> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::task_resolver::details(&db))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

/// 读取平台任务开关板：布局 + 能力表推导出的标签与支持范围。
pub async fn account_task_board(
    state: &AppState,
) -> std::result::Result<crate::app::accounts::taskboard::TaskBoard, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::taskboard::view(&db))
        .await
        .map_err(err_text)?
        .map_err(err_text)
}

/// 保存开关板（含拖拽后的分组 / 顺序 / 归属与开关状态）。
/// 冲突（平台不支持、同组重复）由后端复核并原样回给界面，不静默丢弃。
pub async fn account_task_board_set(
    state: &AppState,
    board: crate::app::accounts::taskboard::StoredBoard,
) -> std::result::Result<crate::app::accounts::taskboard::TaskBoard, String> {
    let db = state.db.clone();
    let started = std::time::Instant::now();
    let groups = board.groups.len();
    let result =
        crate::app::runtime::blocking(move || crate::app::accounts::taskboard::save(&db, board))
            .await
            .map_err(err_text)?;
    match &result {
        Ok(_) => log::action(
            "account_task_board_set",
            "user",
            true,
            started.elapsed().as_millis() as u64,
            format!("保存平台任务开关：{groups} 个分组"),
        ),
        Err(e) => log::fail(
            "accounts",
            "account_task_board_set",
            format!("保存平台任务开关失败：{}", e.message),
            e.evidence(),
        ),
    }
    result.map_err(err_text)
}

/// 恢复默认布局：按能力表重新生成，丢弃用户摆过的位置。
pub async fn account_task_board_reset(
    state: &AppState,
) -> std::result::Result<crate::app::accounts::taskboard::TaskBoard, String> {
    let db = state.db.clone();
    let result = crate::app::runtime::blocking(move || crate::app::accounts::taskboard::reset(&db))
        .await
        .map_err(err_text)?;
    if result.is_ok() {
        log::action(
            "account_task_board_reset",
            "user",
            true,
            0,
            "恢复默认任务开关布局",
        );
    }
    result.map_err(err_text)
}

/// 批量刷新凭据：按平台分组，每家客户端只重扫一次。
/// `iids` 为空表示刷新库里全部账号。
pub async fn account_refresh_credentials(
    state: &AppState,
    iids: Option<Vec<String>>,
) -> std::result::Result<crate::app::accounts::RefreshCredentialsReport, String> {
    let db = state.db.clone();
    let started = std::time::Instant::now();
    let targets = match iids {
        Some(list) => list,
        // 没指定就刷全部：批量按钮的默认语义
        None => crate::app::runtime::blocking({
            let db = db.clone();
            move || {
                crate::app::accounts::repo::list(&db)
                    .map(|rows| rows.into_iter().map(|r| r.iid).collect::<Vec<String>>())
            }
        })
        .await
        .map_err(err_text)?
        .map_err(err_text)?,
    };
    let count = targets.len();
    let report = crate::app::runtime::blocking(move || {
        crate::app::accounts::refresh_credentials(&db, &targets)
    })
    .await
    .map_err(err_text)?
    .map_err(err_text)?;
    log::action(
        "account_refresh_credentials",
        "user",
        report.failed == 0,
        started.elapsed().as_millis() as u64,
        format!(
            "批量刷新凭据：{count} 个账号 · 更新 {} · 已是最新 {} · 需重新授权 {} · 不支持 {} · 失败 {}{}",
            report.refreshed,
            report.up_to_date,
            report.need_reauth,
            report.unsupported,
            report.failed,
            if report.errors.is_empty() {
                String::new()
            } else {
                format!(" | {}", report.errors.join("；"))
            }
        ),
    );
    Ok(report)
}

/// 切换登录。会写客户端登录态文件：失败一律带结构化 kind，界面按 kind 给话术。
pub async fn account_switch(
    state: &AppState,
    iid: String,
) -> std::result::Result<crate::app::accounts::SwitchResult, String> {
    let db = state.db.clone();
    // 切换后要把旧账号的会话关联到新账号，恢复逻辑需要客户端目录
    let roots = state.sessions.roots().clone();
    crate::app::runtime::blocking(move || crate::app::accounts::switch(&db, &roots, &iid))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 用 WorkBuddy 国内版档案切换 CodeBuddy 软件 / IDEA 插件的登录。
/// `target`：`"software"`（CodeBuddy 软件）或 `"idea"`（IDEA 插件）。
/// 与 `account_switch` 分开：三端同号但一端一按钮，切谁只动谁。
pub async fn account_switch_codebuddy(
    state: &AppState,
    iid: String,
    target: String,
) -> std::result::Result<crate::app::accounts::SwitchResult, String> {
    let db = state.db.clone();
    let roots = state.sessions.roots().clone();
    crate::app::runtime::blocking(move || {
        crate::app::accounts::switch_codebuddy(&db, &roots, &iid, &target)
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)
}

/// CodeBuddy 系两个客户端（软件 / IDEA 插件）的当前登录状态。
/// 详情页用它把「现在登的是谁 / 有没有装」显示清楚，切换后刷新。
pub async fn account_codebuddy_targets(
    state: &AppState,
) -> std::result::Result<Vec<crate::app::providers::codebuddy::CodebuddyTargetStatus>, String> {
    let roots = state.sessions.roots().clone();
    crate::app::runtime::blocking(move || crate::app::providers::codebuddy::statuses(&roots))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))
}

/// 账号 UID。列表载荷里不带它（契约 17：界面不渲染 uid），
/// 只有用户点「UID」时才按需取一次，复制到剪贴板。
/// 口径：WorkBuddy 国际版带 `@intl` 后缀。
pub async fn account_uid(state: &AppState, iid: String) -> std::result::Result<String, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || {
        crate::app::accounts::repo::identity(&db, &iid)?
            .map(|identity| identity.account_id)
            .ok_or_else(|| AppError::new(ErrorKind::Invalid, "账号不存在，可能已被删除"))
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)
}

/// 各客户端当前登录的账号（界面给行标「当前」）。
pub async fn account_current() -> std::result::Result<Vec<String>, String> {
    crate::app::runtime::blocking(crate::app::accounts::current_iids)
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))
}

/// 现在能被切到客户端的账号 iid 集合。界面据此禁用「切不了」的切换按钮并说明原因。
pub async fn account_switchable() -> std::result::Result<Vec<String>, String> {
    crate::app::runtime::blocking(move || {
        let db = crate::app::db::Db::open()?;
        crate::app::accounts::switch::switchable_iids(&db)
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)
}

/// 添加账号第一步：退出该平台登录态并启动客户端。
/// 第二步是用户自己在客户端里登录，然后点「扫描客户端」——见 `accounts::add` 的说明。
pub async fn account_add_prepare(
    platform: String,
) -> std::result::Result<crate::app::accounts::add::AddOutcome, String> {
    let outcome =
        crate::app::runtime::blocking(move || crate::app::accounts::add::prepare(&platform))
            .await
            .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
            .map_err(err_text)?;
    log::log(
        Level::Info,
        "accounts",
        format!(
            "添加账号：已打开 {} 的登录页（{}）",
            outcome.label, outcome.exe
        ),
    );
    Ok(outcome)
}

pub async fn account_add_finish(
    state: &AppState,
    platform: String,
) -> std::result::Result<crate::app::accounts::ScanReport, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::add::finish(&db, &platform))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 只打开客户端（不动登录态）：自动启动失败时的手动兜底。
pub async fn account_open_client(platform: String) -> std::result::Result<bool, String> {
    crate::app::runtime::blocking(move || crate::app::accounts::add::open_client(&platform))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

// ---------------------------------------------------------------- 备注

/// 设置备注；空字符串表示清空。
pub async fn account_set_note(
    state: &AppState,
    iid: String,
    note: String,
) -> std::result::Result<String, String> {
    let db = state.db.clone();
    let saved = crate::app::runtime::blocking(move || {
        crate::app::accounts::repo::set_note(&db, &iid, &note)
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)?;
    Ok(saved)
}

// ---------------------------------------------------------------- 批量凭据轮换

use std::sync::{Mutex, OnceLock};

/// 只保存最近一次报告：轮换是同步命令，await 期间界面用 busy 态即可，
/// 不需要跨命令的 running 标志。
static LAST_ROTATION: OnceLock<Mutex<Option<crate::app::accounts::rotation::RotationReport>>> =
    OnceLock::new();

fn last_rotation() -> &'static Mutex<Option<crate::app::accounts::rotation::RotationReport>> {
    LAST_ROTATION.get_or_init(|| Mutex::new(None))
}

/// 命令层状态：running 恒为 false（同步命令由前端 busy 态表达），last 是最近一次报告。
#[derive(serde::Serialize)]
pub struct RotationStatus {
    pub running: bool,
    pub last: Option<crate::app::accounts::rotation::RotationReport>,
}

/// 轮换前先看能切哪些、切不了的原因；只读，不碰登录态。
pub async fn account_rotation_preview(
    state: &AppState,
) -> std::result::Result<crate::app::accounts::rotation::RotationPreview, String> {
    let db = state.db.clone();
    crate::app::runtime::blocking(move || crate::app::accounts::rotation::preview(&db))
        .await
        .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
        .map_err(err_text)
}

/// 批量轮换一轮：seconds 在命令层换算成毫秒，缺省项沿用 rotation 模块的默认值。
pub async fn account_rotation_run(
    state: &AppState,
    iids: Option<Vec<String>>,
    settle_secs: Option<f64>,
    gap_secs: Option<f64>,
    restore: Option<bool>,
) -> std::result::Result<crate::app::accounts::rotation::RotationReport, String> {
    let db = state.db.clone();
    // 轮换要写客户端登录态，roots 与 switch 同源
    let roots = state.sessions.roots().clone();
    let started = std::time::Instant::now();
    let mut opts = crate::app::accounts::rotation::RotationOptions::default();
    // 只覆盖显式传入的项，其余留给 Default：前端不必每次带全参数
    if let Some(secs) = settle_secs {
        opts.settle_ms = (secs.max(0.0) * 1000.0).round() as u64;
    }
    if let Some(secs) = gap_secs {
        opts.gap_ms = (secs.max(0.0) * 1000.0).round() as u64;
    }
    if let Some(restore) = restore {
        opts.restore_origin = restore;
    }
    opts.iids = iids;

    let report = crate::app::runtime::blocking(move || {
        crate::app::accounts::rotation::rotate(&db, &roots, &opts, |d| std::thread::sleep(d))
    })
    .await
    .map_err(|e| err_text(AppError::new(ErrorKind::Io, e.to_string())))?
    .map_err(err_text)?;

    // 只记数字：iid 明细与任何凭据都不进日志
    log::action(
        "account_rotation_run",
        "user",
        report.failed == 0,
        started.elapsed().as_millis() as u64,
        format!(
            "批量凭据轮换：{} 个账号 · 切换 {} · 失败 {} · 跳过 {} · 恢复 {} · 耗时 {}ms",
            report.total,
            report.switched,
            report.failed,
            report.skipped,
            report.restored,
            report.ms
        ),
    );
    // 同步命令已把完整报告作为返回值交给界面，这里不再发 rotation:progress，
    // 否则按钮路径会 toast 两次。定时任务在后台跑，才需要由事件通知界面。
    *last_rotation()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(report.clone());
    Ok(report)
}

/// 最近一次轮换报告。命令都是同步的，不存在「正在跑」的跨命令状态。
pub async fn account_rotation_status() -> std::result::Result<RotationStatus, String> {
    let last = last_rotation()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    Ok(RotationStatus {
        running: false,
        last,
    })
}
