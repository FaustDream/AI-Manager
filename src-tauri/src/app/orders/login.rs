//! 三平台二维码登录。
//!
//! 与 Reflow 的 `qr-login.ts` 同一套策略，但宿主从 Electron 窗口换成 CDP：
//!
//! | 平台 | 方式 | 做法 |
//! |---|---|---|
//! | 淘宝 | native | 登录页里 fetch 二维码接口，轮询返回码；确认后走完一次性跳转，以 `unb` 落地为准 |
//! | 京东 | dom | 登录页里提取二维码（canvas 转 dataURL / img 区域截图）；轮询 `thor|pin` |
//! | 拼多多 | dom | 先点「扫码登录」页签，再提取二维码；轮询 `PDDAccessToken` |
//!
//! 红线：不构造带签名的业务请求、不碰系统代理/证书、不读取用户密码；
//! 登录始终由平台官方页面/官方接口完成。

use crate::app::cdp::BrowserMode;
use crate::app::events;
use crate::app::log;
use crate::app::net::{Http, HttpRequest, RealHttp};
use crate::app::orders::session::{cookie_line_deletes, cookie_string, CdpSession};
use crate::app::orders::store::{OrderStore, PlatformState};
use crate::app::orders::types::LoginStatus;
use crate::app::orders::platform_name;
use crate::app::runtime;
use crate::app::timeutil::now_ms;
use crate::app::{config, error::{AppError, ErrorKind, Result}};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const EVENT: &str = "orders:login";

/// 二维码自动获取失败时的提示：给出下一步，且不再引导用户去操作浏览器窗口。
const QR_FETCH_FAILED_HINT: &str =
    "没能自动获取二维码，请点「重试」。浏览器窗口保持后台运行，不会打扰你。";

/// 一个进行中的登录会话。
struct ActiveLogin {
    platform: String,
    cancel: AtomicBool,
    status: Mutex<LoginStatus>,
}

fn active_map() -> &'static Mutex<HashMap<String, Arc<ActiveLogin>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Arc<ActiveLogin>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn source_of(platform: &str) -> &'static str {
    match platform {
        "taobao" => "native",
        _ => "dom",
    }
}

fn idle_status(platform: &str) -> LoginStatus {
    LoginStatus {
        platform: platform.to_string(),
        state: "idle".into(),
        message: String::new(),
        qr_image: None,
        source: source_of(platform).into(),
        ts: now_ms(),
    }
}

fn set_status(active: &ActiveLogin, state: &str, message: impl Into<String>, qr_image: Option<String>) {
    let status = LoginStatus {
        platform: active.platform.clone(),
        state: state.into(),
        message: message.into(),
        qr_image,
        source: source_of(&active.platform).into(),
        ts: now_ms(),
    };
    if let Ok(mut slot) = active.status.lock() {
        *slot = status.clone();
    }
    events::emit(EVENT, &status);
}

/// 当前登录状态；没有进行中的会话时返回 idle。
pub fn status(platform: &str) -> LoginStatus {
    active_map()
        .lock()
        .ok()
        .and_then(|map| map.get(platform).cloned())
        .and_then(|active| active.status.lock().ok().map(|s| s.clone()))
        .unwrap_or_else(|| idle_status(platform))
}

/// 该平台是否有进行中的登录会话。
///
/// 登录与抓取共用同一个持久 profile：同时开两个浏览器会抢文件锁，
/// 后启动的那个会直接退出，表现为「连不上调试端口」。
pub fn is_active(platform: &str) -> bool {
    active_map()
        .lock()
        .ok()
        .is_some_and(|map| map.contains_key(platform))
}

/// 开始登录。已有进行中的会话时直接返回它（不重复开窗口）。
pub fn start(platform: &str, store: Arc<OrderStore>) -> Result<LoginStatus> {
    start_with(platform, store, |active, store| {
        runtime::runtime().spawn(run(active, store));
    })
}

/// `start` 的可注入内核：测试传 no-op spawn，就能只验状态槽与登记身份，不启动浏览器。
fn start_with<F>(platform: &str, store: Arc<OrderStore>, spawn: F) -> Result<LoginStatus>
where
    F: FnOnce(Arc<ActiveLogin>, Arc<OrderStore>),
{
    if !crate::app::orders::is_known_platform(platform) {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("未知平台：{platform}"),
        ));
    }
    {
        let mut map = active_map()
            .lock()
            .map_err(|e| AppError::new(ErrorKind::Io, format!("登录状态锁损坏：{e}")))?;
        if let Some(active) = map.get(platform).cloned() {
            // 已取消的残留会话不能复用：否则「取消后立即重试」会一直回放 cancelled
            if !active.cancel.load(Ordering::SeqCst) {
                return Ok(active
                    .status
                    .lock()
                    .map(|s| s.clone())
                    .unwrap_or_else(|_| idle_status(platform)));
            }
            map.remove(platform);
        }
        let active = Arc::new(ActiveLogin {
            platform: platform.to_string(),
            cancel: AtomicBool::new(false),
            status: Mutex::new(idle_status(platform)),
        });
        map.insert(platform.to_string(), active.clone());
        set_status(&active, "starting", "正在准备登录…", None);
        spawn(active, store);
    }
    Ok(status(platform))
}

/// 取消进行中的登录。返回取消后的状态。
pub fn cancel(platform: &str) -> LoginStatus {
    if let Some(active) = active_map()
        .lock()
        .ok()
        .and_then(|map| map.get(platform).cloned())
    {
        active.cancel.store(true, Ordering::SeqCst);
        set_status(&active, "cancelled", "已取消登录", None);
    }
    status(platform)
}

fn check_cancel(active: &ActiveLogin) -> Result<()> {
    if active.cancel.load(Ordering::SeqCst) {
        return Err(AppError::new(ErrorKind::Cancelled, "已取消"));
    }
    Ok(())
}

/// 该 platform 当前登记的会话是否仍是这次 run 持有的那个。
///
/// 取消后立即重试会新建 ActiveLogin；旧 run 迟到收尾时若不加这道身份校验，
/// 就会把新会话的 waiting/二维码盖成 cancelled，甚至删掉新会话的登记。
fn is_current_active(platform: &str, active: &Arc<ActiveLogin>) -> bool {
    active_map()
        .lock()
        .ok()
        .and_then(|map| map.get(platform).cloned())
        .is_some_and(|current| Arc::ptr_eq(&current, active))
}

async fn run(active: Arc<ActiveLogin>, store: Arc<OrderStore>) {
    let platform = active.platform.clone();
    let result = match platform.as_str() {
        "taobao" => run_taobao(&active).await,
        "jd" => run_jd(&active).await,
        "pdd" => run_pdd(&active).await,
        _ => Err(AppError::new(ErrorKind::Invalid, "未知平台")),
    };

    // 旧 run 迟到：新会话已接管，不能再写终态或删登记
    if !is_current_active(&platform, &active) {
        return;
    }

    finish_login(&active, &store, &platform, result);
    if let Ok(mut map) = active_map().lock() {
        if map
            .get(&platform)
            .is_some_and(|current| Arc::ptr_eq(current, &active))
        {
            map.remove(&platform);
        }
    }
}

/// 写入终态。**成功优先于取消**：扫码确认后前端关闭弹窗会触发 cancel，
/// 若先看 cancel 标志，已成功的登录会被覆盖成 cancelled，凭据也不写库。
fn finish_login(
    active: &ActiveLogin,
    store: &OrderStore,
    platform: &str,
    result: Result<String>,
) {
    match result {
        Ok(nickname) => {
            let previous = store.platform_state(platform).unwrap_or_default();
            let _ = store.set_platform_state(
                platform,
                &PlatformState {
                    nickname: if nickname.is_empty() {
                        previous.nickname
                    } else {
                        nickname
                    },
                    last_fetch_at: previous.last_fetch_at,
                    logged_in: true,
                },
            );
            set_status(active, "success", "登录成功", None);
        }
        Err(e) if e.is_cancelled() || active.cancel.load(Ordering::SeqCst) => {
            set_status(active, "cancelled", "已取消登录", None);
        }
        Err(e) => {
            log::fail(
                "orders",
                "orders_login",
                format!("{}登录失败：{}", platform_name(platform), e.message),
                e.evidence(),
            );
            set_status(active, "failed", e.message.clone(), None);
        }
    }
}

// ---------------------------------------------------------------------------
// 淘宝：native 二维码
// ---------------------------------------------------------------------------

const TAOBAO_QR_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";

/// 淘宝二维码接口走 Rust 直连：Reflow 用 Electron `net` 绑定 session 发请求，
/// 页面内 fetch 会被 CORS 拦下（2026-12-04 用户实测取不到码）。
async fn taobao_qr_http(http: &dyn Http, cookie: &str, url: &str) -> Result<(Value, Vec<String>)> {
    let mut req = HttpRequest::get(url);
    req.headers = vec![
        ("user-agent".into(), TAOBAO_QR_UA.into()),
        ("cookie".into(), cookie.to_string()),
        (
            "referer".into(),
            "https://login.taobao.com/member/login.jhtml".into(),
        ),
        ("accept".into(), "application/json, text/plain, */*".into()),
    ];
    let resp = http.send(req).await?;
    if resp.status != 200 {
        return Err(AppError::new(
            ErrorKind::Provider,
            format!("淘宝二维码接口 HTTP {}", resp.status),
        ));
    }
    let json = resp.json()?;
    let set_cookie = resp
        .headers_of("set-cookie")
        .into_iter()
        .map(str::to_string)
        .collect();
    Ok((json, set_cookie))
}

/// 同名新值顶掉旧值：分区里历史域会各写一份，全拼会让 Cookie 头超长被网关截断。
///
/// Set-Cookie 按行序生效：同名取**最新**；删除指令（Max-Age=0 / Expires 已过期）
/// 移除同名旧值，不能把删除标记当成一个空值继续带下去。
fn merge_set_cookie(cookie: &str, lines: &[String]) -> String {
    let mut order: Vec<String> = Vec::new();
    let mut values: HashMap<String, String> = HashMap::new();
    for pair in cookie.split(';') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let Some((name, _)) = pair.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if !values.contains_key(name) {
            order.push(name.to_string());
        }
        values.insert(name.to_string(), pair.to_string());
    }
    for line in lines {
        let first = line.split(';').next().unwrap_or("").trim();
        let Some((name, _)) = first.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if cookie_line_deletes(line) {
            values.remove(name);
            order.retain(|item| item.as_str() != name);
            continue;
        }
        if !values.contains_key(name) {
            order.push(name.to_string());
        }
        values.insert(name.to_string(), first.to_string());
    }
    order
        .into_iter()
        .filter_map(|name| values.get(&name).cloned())
        .collect::<Vec<_>>()
        .join("; ")
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

async fn run_taobao(active: &Arc<ActiveLogin>) -> Result<String> {
    let settings = config::get().orders;
    // 宿主只提供 Cookie 与扫码后的落地页；二维码走 Rust 直连，不弹网页
    let mut session =
        CdpSession::open("taobao", "https://www.taobao.com", BrowserMode::Offscreen).await?;
    let result = async {
        let cookies = session
            .cookies(&["https://www.taobao.com", "https://login.taobao.com"])
            .await?;
        let mut cookie = cookie_string(&cookies, "taobao", &[]);
        let http = RealHttp::new();
        let ts = now_ms();
        let generate_url = format!(
            "https://qrlogin.taobao.com/qrcodelogin/generateQRCode4Login.do?from=tb&appkey=00000000&_ksTS={ts}_{}",
            ts % 10000
        );
        let (generated, set_cookie) = taobao_qr_http(&http, &cookie, &generate_url).await?;
        cookie = merge_set_cookie(&cookie, &set_cookie);
        let success = generated
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let ticket = generated
            .get("lgToken")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let image = generated
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if !success || ticket.is_empty() || image.is_empty() {
            return Err(AppError::new(
                ErrorKind::Provider,
                "淘宝二维码生成失败（平台接口返回异常）",
            ));
        }
        set_status(
            active,
            "waiting",
            "请使用淘宝 App 扫描二维码",
            Some(absolutize(&image)),
        );

        let deadline = now_ms() + (settings.qr_ttl_secs as i64) * 1000;
        let mut last_state = "waiting";
        while now_ms() < deadline {
            check_cancel(active)?;
            let check_url = format!(
                "https://qrlogin.taobao.com/qrcodelogin/qrcodeLoginCheck.do?lgToken={}&defaulturl={}&_ksTS={}_1",
                percent_encode(&ticket),
                percent_encode("https://www.taobao.com"),
                now_ms()
            );
            let (checked, set_cookie) = taobao_qr_http(&http, &cookie, &check_url).await?;
            cookie = merge_set_cookie(&cookie, &set_cookie);
            let code = checked.get("code").and_then(Value::as_str).unwrap_or("");
            match login_rules::classify_taobao_code(code) {
                login_rules::TaobaoCode::Scanned => {
                    if last_state != "scanned" {
                        last_state = "scanned";
                        set_status(active, "scanned", "已扫描，请在手机上确认登录", None);
                    }
                }
                login_rules::TaobaoCode::Confirmed => {
                    // 先删浏览器里的旧 unb，再按 Set-Cookie 原始属性写回本次新值：
                    // 只带 url 会写成 host-only，跳转页在 login.taobao.com 带不上。
                    let for_browser = login_rules::strip_stale("taobao", &cookie, &set_cookie);
                    clear_stale(&mut session, "taobao").await;
                    // 兜底父域：登录态要跨 www.taobao.com 与 login.taobao.com，
                    // 按 url 写会变成 host-only，跳转页带不上就永远写不出 unb。
                    let _ = session
                        .set_cookie_lines_on(&set_cookie, "https://www.taobao.com", Some(".taobao.com"))
                        .await;
                    let _ = session
                        .set_cookie_string_on(&for_browser, "https://www.taobao.com", Some(".taobao.com"))
                        .await;
                    let redirect = checked
                        .get("url")
                        .or_else(|| checked.get("redirectUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    // 跳转链由页面 JS 走完并写入 unb：先让它在原地跑完，
                    // 立刻导航首页会把还没写完的 Cookie 打断（原实现就是这么丢的）。
                    let mut landed = false;
                    if !redirect.is_empty() {
                        let _ = session.navigate(&absolutize(redirect)).await;
                        landed = wait_cookie(
                            &mut session,
                            "taobao",
                            Duration::from_secs(25),
                        )
                        .await?;
                    }
                    if !landed {
                        let _ = session.navigate("https://www.taobao.com").await;
                        landed = wait_cookie(
                            &mut session,
                            "taobao",
                            Duration::from_secs(20),
                        )
                        .await?;
                    }
                    if !landed {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            "已确认登录，但登录态没写进本机（请重新扫码）",
                        ));
                    }
                    // 阿里登录页存在「先写 Cookie 再撤销」：隔 1.5s 复查
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let cookies = session.cookies(&["https://www.taobao.com"]).await?;
                    if !login_rules::is_logged_in("taobao", &cookies) {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            "登录态写入后被平台撤销（可能触发了二次校验），请重新扫码",
                        ));
                    }
                    return Ok(login_rules::nickname("taobao", &cookies));
                }
                login_rules::TaobaoCode::Expired => {
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        "二维码已过期，请刷新",
                    ));
                }
                login_rules::TaobaoCode::Waiting => {
                    let message = checked
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|m| !m.is_empty())
                        .unwrap_or("等待扫码…");
                    if last_state != "waiting" {
                        last_state = "waiting";
                        set_status(active, "waiting", message, None);
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(settings.poll_interval_ms)).await;
        }
        Err(AppError::new(ErrorKind::Provider, "二维码已过期，请刷新"))
    }
    .await;
    session.close().await;
    result
}

// ---------------------------------------------------------------------------
// 京东：DOM 提取二维码
// ---------------------------------------------------------------------------

async fn run_jd(active: &Arc<ActiveLogin>) -> Result<String> {
    let settings = config::get().orders;
    let url = "https://passport.jd.com/new/login.aspx";
    let mut session = CdpSession::open("jd", url, BrowserMode::Offscreen).await?;
    // 首屏图片在 CDP 附加前已加载，重载一次才能拦到本次会话的码
    let _ = session.navigate(url).await;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    // 旧 thor/pin 是失效会话的残留：不清会「没扫码就报成功」，抓取再失败
    clear_stale(&mut session, "jd").await;
    // 京东登录页默认可能停在账号密码页签：先切扫码视图再提取
    let _ = session
        .evaluate(SCRIPT_CLICK_QR_TAB, Duration::from_secs(8))
        .await;
    session.pump_network(Duration::from_millis(800)).await;
    let mut last_qr = String::new();
    let result = async {
        if let Some(qr) = extract_qr(&mut session).await? {
            last_qr = qr.clone();
            set_status(active, "waiting", "请使用京东 App 扫描二维码", Some(qr));
        } else {
            // 提取失败直接结束本次登录，不弹浏览器窗口让用户手动操作
            set_status(
                active,
                "failed",
                QR_FETCH_FAILED_HINT,
                None,
            );
            return Err(AppError::new(
                ErrorKind::Provider,
                "京东二维码提取失败，请重试",
            ));
        }
        let deadline = now_ms() + (settings.qr_ttl_secs as i64) * 1000;
        let mut last_state = "waiting";
        while now_ms() < deadline {
            check_cancel(active)?;
            let cookies = session.cookies(login_rules::urls("jd")).await?;
            if login_rules::is_logged_in("jd", &cookies) {
                return Ok(login_rules::nickname("jd", &cookies));
            }
            let state = session
                .evaluate(SCRIPT_READ_LOGIN_STATE, Duration::from_secs(8))
                .await
                .unwrap_or(Value::Null);
            let state = state.as_str().unwrap_or("waiting");
            if state == "scanned" && last_state != "scanned" {
                last_state = "scanned";
                set_status(active, "scanned", "已扫描，请在手机上确认登录", None);
            } else if state == "expired" {
                // 页面会自己换码：重新提取，拿到新图就继续等
                if let Some(qr) = extract_qr(&mut session).await? {
                    if qr != last_qr {
                        last_qr = qr.clone();
                        last_state = "waiting";
                        set_status(active, "waiting", "二维码已刷新，请重新扫描", Some(qr));
                    }
                }
            }
            session
                .pump_network(Duration::from_millis(settings.poll_interval_ms))
                .await;
        }
        Err(AppError::new(ErrorKind::Provider, "二维码已过期，请刷新"))
    }
    .await;
    session.close().await;
    result
}

// ---------------------------------------------------------------------------
// 拼多多：DOM 提取二维码（先切「扫码登录」页签）
// ---------------------------------------------------------------------------

async fn run_pdd(active: &Arc<ActiveLogin>) -> Result<String> {
    let settings = config::get().orders;
    let url = "https://mobile.yangkeduo.com/login.html";
    let mut session = CdpSession::open("pdd", url, BrowserMode::Offscreen).await?;
    // PDD 的码由点击后生成，但仍重载一次以便 Network 域覆盖后续刷新
    let _ = session.navigate(url).await;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    // 旧 token 是失效会话残留：不清会「没扫码就报成功」
    clear_stale(&mut session, "pdd").await;
    let result = async {
        // 默认可能停在短信页签；点「扫码登录」再提取
        for _ in 0..10 {
            check_cancel(active)?;
            let clicked = session
                .evaluate(SCRIPT_CLICK_QR_TAB, Duration::from_secs(8))
                .await
                .unwrap_or(Value::Bool(false));
            if clicked.as_bool().unwrap_or(false) {
                session.pump_network(Duration::from_millis(1200)).await;
                break;
            }
            session.pump_network(Duration::from_millis(600)).await;
        }
        match extract_qr(&mut session).await? {
            Some(qr) => set_status(active, "waiting", "请使用拼多多 App 扫描二维码", Some(qr)),
            None => {
                set_status(
                    active,
                    "failed",
                    QR_FETCH_FAILED_HINT,
                    None,
                );
                return Err(AppError::new(
                    ErrorKind::Provider,
                    "拼多多二维码提取失败，请重试",
                ));
            }
        }
        let deadline = now_ms() + (settings.qr_ttl_secs as i64) * 1000;
        while now_ms() < deadline {
            check_cancel(active)?;
            let cookies = session.cookies(login_rules::urls("pdd")).await?;
            if login_rules::is_logged_in("pdd", &cookies) {
                return Ok(login_rules::nickname("pdd", &cookies));
            }
            session
                .pump_network(Duration::from_millis(settings.poll_interval_ms))
                .await;
        }
        Err(AppError::new(ErrorKind::Provider, "二维码已过期，请刷新"))
    }
    .await;
    session.close().await;
    result
}

// ---------------------------------------------------------------------------
// 共用：二维码提取与 Cookie 等待
// ---------------------------------------------------------------------------

async fn extract_qr(session: &mut CdpSession) -> Result<Option<String>> {
    let mut found = session
        .evaluate(SCRIPT_FIND_QR, Duration::from_secs(10))
        .await?;
    if found.is_null() {
        // 部分平台的登录码在跨域 iframe 里：
        // 逐 frame 建 isolated world 执行同一段提取脚本（Reflow 的 WebFrameMain 等价做法）。
        let frames = session.frame_ids().await.unwrap_or_default();
        for frame_id in frames {
            if let Ok(value) = session
                .evaluate_in_frame(&frame_id, SCRIPT_FIND_QR, Duration::from_secs(8))
                .await
            {
                if !value.is_null() {
                    found = value;
                    break;
                }
            }
        }
    }
    if found.is_null() {
        // 登录页默认可能停在短信页签：先切到「扫码登录」，再重新找一次
        let _ = session
            .evaluate(SCRIPT_CLICK_QR_TAB, Duration::from_secs(8))
            .await;
        session.pump_network(Duration::from_millis(1500)).await;
        found = session
            .evaluate(SCRIPT_FIND_QR, Duration::from_secs(8))
            .await?;
        if found.is_null() {
            let frames = session.frame_ids().await.unwrap_or_default();
            for frame_id in frames {
                if let Ok(value) = session
                    .evaluate_in_frame(&frame_id, SCRIPT_FIND_QR, Duration::from_secs(6))
                    .await
                {
                    if !value.is_null() {
                        found = value;
                        break;
                    }
                }
            }
        }
        // 元素级提取仍失败：先用 Network 拦到的最近一张图——
        // iframe 里的 rect 是 iframe 视口坐标，顶层截图会截偏。
        if found.is_null() {
            if let Some(data_url) = session.latest_qr_data_url() {
                return Ok(Some(data_url));
            }
            // 没有拦截结果才退回截图，用户扫截图里的码，窗口保持隐藏
            for (x, y, width, height) in session.qr_candidate_rects().await.unwrap_or_default() {
                if let Ok(data_url) = session.screenshot(x, y, width, height).await {
                    if data_url.len() > 1000 {
                        return Ok(Some(format!("data:image/png;base64,{data_url}")));
                    }
                }
            }
        }
    }
    if found.is_null() {
        return Ok(None);
    }
    let kind = found.get("kind").and_then(Value::as_str).unwrap_or("");
    if kind == "data" {
        return Ok(found
            .get("dataUrl")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string));
    }
    let x = found.get("x").and_then(Value::as_f64).unwrap_or(0.0);
    let y = found.get("y").and_then(Value::as_f64).unwrap_or(0.0);
    // 页面正在显示的那张码：优先返回 Network 层抓到的原始字节，绝不重新按 URL 请求
    if let Some(src) = found.get("src").and_then(Value::as_str) {
        if let Some(data_url) = session.qr_data_url(src) {
            return Ok(Some(data_url));
        }
    }
    let width = found.get("width").and_then(Value::as_f64).unwrap_or(0.0);
    let height = found.get("height").and_then(Value::as_f64).unwrap_or(0.0);
    if width <= 0.0 || height <= 0.0 {
        return Ok(None);
    }
    let data = session.screenshot(x, y, width, height).await?;
    Ok(if data.is_empty() {
        None
    } else {
        Some(format!("data:image/png;base64,{data}"))
    })
}

/// 清掉该平台的旧登录凭据。
///
/// 按实际 Cookie 的 domain 逐条删除，而不是只删某个固定域：分区里历史域
/// （host-only 与 `.xxx.com` 各一份）都会留值，漏删任意一份都能把
/// 「已有凭据」判成登录成功（Reflow 的 `clearLoginCookies` 同义）。
async fn clear_stale(session: &mut CdpSession, platform: &str) {
    let cookies = session
        .cookies(login_rules::urls(platform))
        .await
        .unwrap_or_default();
    for (name, domain, partition_key) in login_rules::stale_hits(platform, &cookies) {
        let _ = session
            .delete_cookie(&name, &domain, partition_key.as_deref())
            .await;
    }
}

async fn wait_cookie(
    session: &mut CdpSession,
    platform: &str,
    timeout: Duration,
) -> Result<bool> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let cookies = session
            .cookies(login_rules::urls(platform))
            .await
            .unwrap_or_default();
        if login_rules::is_logged_in(platform, &cookies) {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
}

fn absolutize(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_string()
    }
}

// ---------------------------------------------------------------------------
// 页面内脚本（自包含；不构造带签名的业务请求）
// ---------------------------------------------------------------------------

/// 找最像二维码的元素。移植自 Reflow 的 `SCRIPT_FIND_QR`：
/// canvas 直接转 dataURL；img 返回绝对 src 与区域坐标，src 用于匹配 Network
/// 拦截到的原始字节，匹配不到才按坐标截图（京东的码与会话绑定，不能重取）。
const SCRIPT_FIND_QR: &str = r#"(() => {
  const MIN = 90, MAX = 460;
  const score = (el) => {
    const tag = el.tagName;
    const cls = ((el.className && el.className.baseVal !== undefined ? el.className.baseVal : el.className) || '') + '';
    const hint = (cls + ' ' + (el.id||'') + ' ' + (el.alt||'') + ' ' + (el.title||'')).toLowerCase();
    const src = ((el.currentSrc || el.src || '') + '');
    let s = 0;
    if (/qr|qrcode|二维码|xcode/.test(hint)) s += 100;
    if (/-xcode/i.test(src)) s += 60;
    if (src.indexOf('-tps-') !== -1 || src.indexOf('/tps/') !== -1) s -= 120;
    const w = el.naturalWidth || el.width || el.clientWidth || 0;
    const h = el.naturalHeight || el.height || el.clientHeight || 0;
    if (w >= MIN && w <= MAX && h >= MIN && h <= MAX) s += 30;
    if (w && h && Math.abs(w - h) / Math.max(w, h) < 0.12) s += 20;
    if (tag === 'CANVAS') s += 120;
    if (w < MIN || h < MIN) s -= 60;
    return s;
  };
  const cands = [];
  document.querySelectorAll('canvas').forEach((el) => cands.push(el));
  document.querySelectorAll('img').forEach((el) => cands.push(el));
  document.querySelectorAll('[style*="background"]').forEach((el) => cands.push(el));
  let best = null, bestScore = 0;
  for (const el of cands) {
    const s = score(el);
    if (s > bestScore) { bestScore = s; best = el; }
  }
  if (!best || bestScore < 100) return null;
  try {
    if (best.tagName === 'CANVAS') {
      return { kind: 'data', dataUrl: best.toDataURL('image/png') };
    }
    const raw = best.currentSrc || best.src || '';
    if (raw.startsWith('data:image')) return { kind: 'data', dataUrl: raw };
    const r = best.getBoundingClientRect();
    let src = raw;
    try { src = new URL(raw, location.href).href; } catch (e) {}
    return { kind: 'rect', src, x: r.x, y: r.y, width: r.width, height: r.height };
  } catch (e) {}
  return null;
})()"#;

const SCRIPT_READ_LOGIN_STATE: &str = r#"(() => {
  const text = ((document.body && document.body.innerText) || '').replace(/\s+/g, ' ');
  if (/扫描成功|请在手机上确认|已扫码/.test(text)) return 'scanned';
  if (/二维码已失效|二维码已过期|二维码过期/.test(text)) return 'expired';
  return 'waiting';
})()"#;

const SCRIPT_CLICK_QR_TAB: &str = r#"(() => {
  const target = '扫码登录';
  const els = [...document.querySelectorAll('*')].filter(
    (e) => (e.textContent || '').trim() === target && e.children.length <= 2
  );
  if (!els.length) return false;
  els[0].click();
  return true;
})()"#;

// ---------------------------------------------------------------------------
// 登录策略表（纯数据 + 纯判定）
// ---------------------------------------------------------------------------

/// 与 Reflow `QR_STRATEGIES` 一一对应的登录策略。
///
/// 四平台真正的差异只有「认哪个 Cookie」「登录前清哪些」「昵称取哪个」，
/// 集中成数据后可以直接单测策略本身，不必启动浏览器或碰真实 profile。
pub mod login_rules {
    use crate::app::orders::session::{self, CookieInfo};

    /// 一条登录凭据判定：Cookie 名 + 域名片段。
    #[derive(Debug, Clone, Copy)]
    pub struct CookieRule {
        pub name: &'static str,
        pub domain: &'static str,
    }

    const fn rule(name: &'static str, domain: &'static str) -> CookieRule {
        CookieRule { name, domain }
    }

    /// `success` 的判定语义。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum VerifyMode {
        /// 任一命中即登录（阿里系、京东）。
        Any,
        /// 全部命中才算登录。当前四个平台都是 `Any`，保留以对齐原项目的 verifyMode 语义。
        #[allow(dead_code)]
        All,
    }

    pub struct PlatformRules {
        pub success: &'static [CookieRule],
        /// 会话级 token：只有 unb 可能是上次会话残留，必须再命中其中之一才算有效。
        pub token: &'static [CookieRule],
        pub mode: VerifyMode,
        /// 登录前必须清掉的旧凭据：残留值会把「已有凭据」判成登录成功。
        pub stale: &'static [CookieRule],
        /// 读取 / 清理 Cookie 用的 URL 集合。
        pub urls: &'static [&'static str],
        /// 昵称候选（按优先级）。
        pub nickname: &'static [&'static str],
    }

    const TAOBAO: PlatformRules = PlatformRules {
        // 只认 unb（数字账号 ID）：tracknick 是昵称，掉登录后残留很久，
        // 拿它判定会「扫完码显示成功但抓取说没登录」。
        success: &[rule("unb", "taobao")],
        token: &[],
        mode: VerifyMode::Any,
        stale: &[rule("unb", "taobao")],
        urls: &["https://www.taobao.com", "https://login.taobao.com"],
        nickname: &["tracknick", "_nk_"],
    };

    const JD: PlatformRules = PlatformRules {
        // 必须 Any：thor 每次登录都换新，pin 是账号昵称、重新登录时值不变，
        // All 会永远判不成功，弹窗卡死在等待扫码。
        success: &[rule("thor", "jd.com"), rule("pin", "jd.com")],
        token: &[],
        mode: VerifyMode::Any,
        stale: &[
            rule("thor", "jd.com"),
            rule("pin", "jd.com"),
            rule("unick", "jd.com"),
            rule("session", "jd.com"),
        ],
        urls: &["https://passport.jd.com", "https://www.jd.com"],
        // 只认 unick：pin 是账号标识（可能是数字 ID），当昵称会显示成账号 ID。
        nickname: &["unick"],
    };

    const PDD: PlatformRules = PlatformRules {
        success: &[rule("PDDAccessToken", "yangkeduo")],
        token: &[],
        mode: VerifyMode::Any,
        stale: &[rule("PDDAccessToken", "yangkeduo")],
        urls: &["https://mobile.yangkeduo.com"],
        nickname: &["pdd_user_name"],
    };

    pub fn of(platform: &str) -> Option<&'static PlatformRules> {
        match platform {
            "taobao" => Some(&TAOBAO),
            "jd" => Some(&JD),
            "pdd" => Some(&PDD),
            _ => None,
        }
    }

    pub fn urls(platform: &str) -> &'static [&'static str] {
        of(platform).map(|rules| rules.urls).unwrap_or(&[])
    }

    /// 按平台策略判定是否真的登录成功。
    pub fn is_logged_in(platform: &str, cookies: &[CookieInfo]) -> bool {
        let Some(rules) = of(platform) else {
            return false;
        };
        if rules.success.is_empty() {
            return false;
        }
        let hit = |rule: &CookieRule| {
            cookies
                .iter()
                .any(|cookie| cookie.name == rule.name && cookie.domain.contains(rule.domain))
        };
        let base = match rules.mode {
            VerifyMode::All => rules.success.iter().all(hit),
            VerifyMode::Any => rules.success.iter().any(hit),
        };
        if !base {
            return false;
        }
        // 有会话 token 要求的平台：光有 unb 不够，token 命中任一才算真登录
        rules.token.is_empty() || rules.token.iter().any(hit)
    }

    /// 当前 Cookie 里命中的旧凭据，返回 (name, 实际 domain)，供逐条精确删除。
    /// 返回 (name, domain, partitionKey)：分区 Cookie 必须带分区键才删得掉。
    pub fn stale_hits(
        platform: &str,
        cookies: &[CookieInfo],
    ) -> Vec<(String, String, Option<String>)> {
        let Some(rules) = of(platform) else {
            return Vec::new();
        };
        let mut out: Vec<(String, String, Option<String>)> = Vec::new();
        for cookie in cookies {
            let matched = rules
                .stale
                .iter()
                .any(|rule| cookie.name == rule.name && cookie.domain.contains(rule.domain));
            if !matched {
                continue;
            }
            let entry = (
                cookie.name.clone(),
                cookie.domain.clone(),
                cookie.partition_key.clone(),
            );
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
        out
    }

    /// 写回浏览器用的 Cookie 头串：剔除旧凭据，以及本次 Set-Cookie 已按原属性
    /// 写过的同名项——后者再走 url 写一遍会多出 host-only 副本，盖住带 domain 的新值。
    pub fn strip_stale(platform: &str, cookie: &str, fresh: &[String]) -> String {
        let Some(rules) = of(platform) else {
            return cookie.to_string();
        };
        let fresh_names: Vec<&str> = fresh
            .iter()
            .filter_map(|line| line.split(';').next())
            .filter_map(|pair| pair.split('=').next())
            .map(str::trim)
            .collect();
        cookie
            .split(';')
            .map(str::trim)
            .filter(|pair| !pair.is_empty())
            .filter(|pair| {
                let name = pair.split('=').next().unwrap_or("");
                let stale = rules.stale.iter().any(|rule| rule.name == name);
                !stale && !fresh_names.contains(&name)
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// 昵称只用于展示，不参与登录判定。
    pub fn nickname(platform: &str, cookies: &[CookieInfo]) -> String {
        match of(platform) {
            Some(rules) => session::nickname_of(cookies, rules.nickname),
            None => String::new(),
        }
    }

    /// 淘宝二维码轮询返回码。
    ///
    /// 阿里系：10000 未扫码 / 10001 已扫待确认 / 10006 已确认 / 10004 过期。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TaobaoCode {
        Waiting,
        Scanned,
        Confirmed,
        Expired,
    }

    pub fn classify_taobao_code(code: &str) -> TaobaoCode {
        match code {
            "10001" => TaobaoCode::Scanned,
            "10006" => TaobaoCode::Confirmed,
            "10004" => TaobaoCode::Expired,
            _ => TaobaoCode::Waiting,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn cookie(name: &str, domain: &str, value: &str) -> CookieInfo {
            CookieInfo {
                name: name.into(),
                domain: domain.into(),
                path: "/".into(),
                value: value.into(),
                partition_key: None,
            }
        }

        #[test]
        fn taobao_accepts_only_unb() {
            // 只有昵称不算登录：掉登录后 tracknick 会残留很久
            assert!(!is_logged_in(
                "taobao",
                &[cookie("tracknick", ".taobao.com", "nick")]
            ));
            assert!(is_logged_in(
                "taobao",
                &[cookie("unb", ".taobao.com", "123")]
            ));
            // 别的域的 unb 不能冒充淘宝登录态
            assert!(!is_logged_in(
                "taobao",
                &[cookie("unb", ".example.com", "123")]
            ));
        }


        #[test]
        fn jd_uses_any_semantics() {
            // thor 缺失、只有 pin 也算成功
            assert!(is_logged_in("jd", &[cookie("pin", ".jd.com", "nick")]));
            assert!(is_logged_in("jd", &[cookie("thor", ".jd.com", "token")]));
            assert!(!is_logged_in(
                "jd",
                &[cookie("unick", ".jd.com", "nick")]
            ));
            assert!(!is_logged_in("jd", &[]));
        }

        #[test]
        fn pdd_accepts_only_yangkeduo_token() {
            assert!(is_logged_in(
                "pdd",
                &[cookie("PDDAccessToken", ".yangkeduo.com", "token")]
            ));
            assert!(!is_logged_in(
                "pdd",
                &[cookie("PDDAccessToken", ".pinduoduo.com", "token")]
            ));
            assert!(!is_logged_in("pdd", &[cookie("pdd_user_name", ".yangkeduo.com", "n")]));
        }

        #[test]
        fn stale_lists_cover_original_requirements() {
            let taobao = of("taobao").unwrap();
            assert!(taobao.stale.iter().any(|r| r.name == "unb"));

            let jd = of("jd").unwrap();
            for name in ["thor", "pin", "unick", "session"] {
                assert!(jd.stale.iter().any(|r| r.name == name), "京东缺少旧凭据 {name}");
            }

            let pdd = of("pdd").unwrap();
            assert!(pdd
                .stale
                .iter()
                .any(|r| r.name == "PDDAccessToken" && r.domain == "yangkeduo"));
        }

        #[test]
        fn stale_hits_use_actual_cookie_domain() {
            let cookies = vec![
                cookie("unb", "www.taobao.com", "1"),
                cookie("unb", ".taobao.com", "2"),
                cookie("cookie2", ".taobao.com", "3"),
            ];
            let hits = stale_hits("taobao", &cookies);
            // host-only 与 `.taobao.com` 两份都要删，漏一份就能骗过落地判定
            assert_eq!(
                hits,
                vec![
                    ("unb".to_string(), "www.taobao.com".to_string(), None),
                    ("unb".to_string(), ".taobao.com".to_string(), None),
                ]
            );
        }

        #[test]
        fn stale_hits_carry_partition_key_so_partitioned_cookie_can_be_deleted() {
            // 分区 Cookie 删除必须带 partitionKey，否则只删掉非分区副本。
            let mut keyed = cookie("unb", ".taobao.com", "old");
            keyed.partition_key = Some("https://taobao.com".to_string());
            let hits = stale_hits("taobao", &[keyed]);
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].0, "unb");
            assert_eq!(hits[0].2.as_deref(), Some("https://taobao.com"));
        }

        #[test]
        fn strip_stale_removes_old_and_already_written_names() {
            let fresh = vec![
                "unb=new; Domain=.taobao.com; Path=/".to_string(),
                "cookie2=c2; Path=/".to_string(),
            ];
            let stripped = strip_stale("taobao", "unb=new; cookie2=c2; tracknick=nick", &fresh);
            // 新 unb 与本次下发的 cookie2 已按原属性写过，头串里不再重复
            assert_eq!(stripped, "tracknick=nick");
            // 非旧凭据、非本次下发：原样保留
            assert_eq!(strip_stale("taobao", "tracknick=nick", &[]), "tracknick=nick");
        }

        #[test]
        fn taobao_code_mapping() {
            assert_eq!(classify_taobao_code("10001"), TaobaoCode::Scanned);
            assert_eq!(classify_taobao_code("10006"), TaobaoCode::Confirmed);
            assert_eq!(classify_taobao_code("10004"), TaobaoCode::Expired);
            assert_eq!(classify_taobao_code("10000"), TaobaoCode::Waiting);
            assert_eq!(classify_taobao_code(""), TaobaoCode::Waiting);
            assert_eq!(classify_taobao_code("99999"), TaobaoCode::Waiting);
        }

        #[test]
        fn nickname_priority() {
            let taobao = vec![
                cookie("_nk_", ".taobao.com", "secondary"),
                cookie("tracknick", ".taobao.com", "primary"),
            ];
            assert_eq!(nickname("taobao", &taobao), "primary");

            let jd = vec![
                cookie("pin", ".jd.com", "pin-name"),
                cookie("unick", ".jd.com", "unick-name"),
            ];
            assert_eq!(nickname("jd", &jd), "unick-name");
            // 只有 pin 时不再拿账号标识当昵称：宁可空着，也不显示账号 ID
            assert_eq!(nickname("jd", &[cookie("pin", ".jd.com", "pin-name")]), "");
        }

        #[test]
        fn unknown_platform_never_logged_in() {
            assert!(!is_logged_in("meituan", &[cookie("unb", ".taobao.com", "1")]));
            assert!(stale_hits("meituan", &[cookie("unb", ".taobao.com", "1")]).is_empty());
        }

        #[test]
        fn qr_failure_hint_is_actionable_without_browser_window() {
            let hint = super::super::QR_FETCH_FAILED_HINT;
            assert!(hint.contains("重试"));
            assert!(!hint.contains("弹出的"));
            assert!(!hint.contains("手动登录"));
        }
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// 取消后立即重试必须新建会话：否则会一直回放旧 cancelled 状态，二维码永不出现。
    #[test]
    fn restart_after_cancel_creates_new_session() {
        let dir = tempfile::tempdir().expect("临时目录");
        let store = Arc::new(OrderStore::open_at(&dir.path().join("orders.db")).expect("打开临时订单库"));
        let spawns = Arc::new(AtomicUsize::new(0));

        let first = {
            let spawns = spawns.clone();
            start_with("taobao", store.clone(), move |_active, _store| {
                spawns.fetch_add(1, Ordering::SeqCst);
            })
        }
        .expect("首次应能开始");
        assert_eq!(first.state, "starting");

        let before = active_map()
            .lock()
            .expect("登记表")
            .get("taobao")
            .cloned()
            .expect("首次应登记会话");

        assert_eq!(cancel("taobao").state, "cancelled");

        let second = {
            let spawns = spawns.clone();
            start_with("taobao", store, move |_active, _store| {
                spawns.fetch_add(1, Ordering::SeqCst);
            })
        }
        .expect("取消后应能重新开始");
        assert_eq!(second.state, "starting", "重试必须新建会话而不是回放 cancelled");

        let after = active_map()
            .lock()
            .expect("登记表")
            .get("taobao")
            .cloned()
            .expect("重试后应有新会话");
        assert!(!Arc::ptr_eq(&before, &after), "必须换成新的 ActiveLogin");
        assert_eq!(spawns.load(Ordering::SeqCst), 2, "两次开始各应 spawn 一次");

        if let Ok(mut map) = active_map().lock() {
            map.remove("taobao");
        }
    }

    /// 扫码确认成功后前端会关弹窗并触发 cancel：成功必须优先，不能被覆盖成取消。
    #[test]
    fn success_wins_over_cancel_flag() {
        let dir = tempfile::tempdir().expect("临时目录");
        let store = OrderStore::open_at(&dir.path().join("orders.db")).expect("打开临时订单库");
        let active = ActiveLogin {
            platform: "taobao".into(),
            cancel: AtomicBool::new(true),
            status: Mutex::new(idle_status("taobao")),
        };
        finish_login(&active, &store, "taobao", Ok("nick".into()));
        assert_eq!(
            active.status.lock().expect("状态槽").state,
            "success",
            "cancel 标志为真也不能盖掉成功"
        );
        assert!(
            store.platform_state("taobao").expect("读取平台状态").logged_in,
            "成功必须写 logged_in"
        );
    }

    /// Set-Cookie 同名取最新；删除指令要移除旧值，而不是留下空值。
    #[test]
    fn merge_set_cookie_takes_latest_and_honors_deletion() {
        let merged = merge_set_cookie(
            "unb=old; cookie2=c1; tracknick=nick",
            &[
                "unb=new; Domain=.taobao.com; Path=/".to_string(),
                "cookie2=c2; Path=/".to_string(),
            ],
        );
        assert_eq!(merged, "unb=new; cookie2=c2; tracknick=nick");

        let deleted = merge_set_cookie("unb=old; cookie2=c1", &["unb=; Max-Age=0".to_string()]);
        assert_eq!(deleted, "cookie2=c1");
    }
}
