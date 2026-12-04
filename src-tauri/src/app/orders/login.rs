//! 四平台二维码登录。
//!
//! 与 Reflow 的 `qr-login.ts` 同一套策略，但宿主从 Electron 窗口换成 CDP：
//!
//! | 平台 | 方式 | 做法 |
//! |---|---|---|
//! | 淘宝 | native | 登录页里 fetch 二维码接口，轮询返回码；确认后走完一次性跳转，以 `unb` 落地为准 |
//! | 闲鱼 | page | 开**有头**窗口让用户直接扫；轮询 `unb@goofish|taobao` |
//! | 京东 | dom | 登录页里提取二维码（canvas 转 dataURL / img 区域截图）；轮询 `thor|pin|unick` |
//! | 拼多多 | dom | 先点「扫码登录」页签，再提取二维码；轮询 `PDDAccessToken` |
//!
//! 红线：不构造带签名的业务请求、不碰系统代理/证书、不读取用户密码；
//! 登录始终由平台官方页面/官方接口完成。

use crate::app::events;
use crate::app::log;
use crate::app::orders::session::{has_any_cookie, CdpSession};
use crate::app::orders::store::{OrderStore, PlatformState};
use crate::app::orders::types::LoginStatus;
use crate::app::orders::{platform_name, session};
use crate::app::runtime;
use crate::app::timeutil::now_ms;
use crate::app::{config, error::{AppError, ErrorKind, Result}};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const EVENT: &str = "orders:login";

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
        "xianyu" => "page",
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

/// 开始登录。已有进行中的会话时直接返回它（不重复开窗口）。
pub fn start(platform: &str, store: Arc<OrderStore>) -> Result<LoginStatus> {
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
        if let Some(active) = map.get(platform) {
            return Ok(active
                .status
                .lock()
                .map(|s| s.clone())
                .unwrap_or_else(|_| idle_status(platform)));
        }
        let active = Arc::new(ActiveLogin {
            platform: platform.to_string(),
            cancel: AtomicBool::new(false),
            status: Mutex::new(idle_status(platform)),
        });
        map.insert(platform.to_string(), active.clone());
        set_status(&active, "starting", "正在准备登录…", None);
        runtime::runtime().spawn(run(active, store));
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

async fn run(active: Arc<ActiveLogin>, store: Arc<OrderStore>) {
    let platform = active.platform.clone();
    let result = match platform.as_str() {
        "taobao" => run_taobao(&active).await,
        "xianyu" => run_xianyu(&active).await,
        "jd" => run_jd(&active).await,
        "pdd" => run_pdd(&active).await,
        _ => Err(AppError::new(ErrorKind::Invalid, "未知平台")),
    };

    if active.cancel.load(Ordering::SeqCst) {
        set_status(&active, "cancelled", "已取消登录", None);
    } else {
        match result {
            Ok(nickname) => {
                let previous = store.platform_state(&platform).unwrap_or_default();
                let _ = store.set_platform_state(
                    &platform,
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
                set_status(&active, "success", "登录成功", None);
            }
            Err(e) if e.is_cancelled() => {
                set_status(&active, "cancelled", "已取消登录", None);
            }
            Err(e) => {
                log::fail(
                    "orders",
                    "orders_login",
                    format!("{}登录失败：{}", platform_name(&platform), e.message),
                    e.evidence(),
                );
                set_status(&active, "failed", e.message.clone(), None);
            }
        }
    }
    if let Ok(mut map) = active_map().lock() {
        map.remove(&platform);
    }
}

// ---------------------------------------------------------------------------
// 淘宝：native 二维码
// ---------------------------------------------------------------------------

async fn run_taobao(active: &Arc<ActiveLogin>) -> Result<String> {
    let settings = config::get().orders;
    // 宿主页用登录页：二维码接口在 qrlogin.taobao.com，同主域下 CORS 才放行
    let mut session = CdpSession::open(
        "taobao",
        "https://login.taobao.com/member/login.jhtml",
        true,
    )
    .await?;
    let result = async {
        session.wait_ready(Duration::from_secs(20)).await.ok();
        let generated = session
            .evaluate(TAOBAO_QR_GENERATE, Duration::from_secs(15))
            .await?;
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
            let checked = session
                .evaluate(&taobao_check_script(&ticket), Duration::from_secs(15))
                .await?;
            let code = checked.get("code").and_then(Value::as_str).unwrap_or("");
            match code {
                "10001" => {
                    if last_state != "scanned" {
                        last_state = "scanned";
                        set_status(active, "scanned", "已扫描，请在手机上确认登录", None);
                    }
                }
                "10006" => {
                    // 先清旧 unb：残留的失效凭据会让「跳转走完」这一步被误判成已登录，
                    // 这次扫码就白扫了（Reflow 2026-11-11 实测抓取立刻 SESSION_EXPIRED）
                    let _ = session.delete_cookie("unb", ".taobao.com").await;
                    let redirect = checked
                        .get("url")
                        .or_else(|| checked.get("redirectUrl"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if !redirect.is_empty() {
                        let _ = session.navigate(&absolutize(redirect)).await;
                    }
                    let _ = session.navigate("https://www.taobao.com").await;
                    let landed = wait_cookie(
                        &mut session,
                        &["https://www.taobao.com"],
                        &[("unb", "taobao")],
                        Duration::from_secs(20),
                    )
                    .await?;
                    if !landed {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            "已确认登录，但登录态没写进本机（请重新扫码）",
                        ));
                    }
                    // 阿里登录页存在「先写 Cookie 再撤销」：隔 1.5s 复查
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    let cookies = session.cookies(&["https://www.taobao.com"]).await?;
                    if !has_any_cookie(&cookies, &[("unb", "taobao")]) {
                        return Err(AppError::new(
                            ErrorKind::Provider,
                            "登录态写入后被平台撤销（可能触发了二次校验），请重新扫码",
                        ));
                    }
                    return Ok(nickname_from(&cookies, &["tracknick", "_nk_"]));
                }
                "10004" => {
                    return Err(AppError::new(
                        ErrorKind::Provider,
                        "二维码已过期，请刷新",
                    ));
                }
                _ => {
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
// 闲鱼：有头小窗，用户直接扫
// ---------------------------------------------------------------------------

async fn run_xianyu(active: &Arc<ActiveLogin>) -> Result<String> {
    let settings = config::get().orders;
    let mut session = CdpSession::open(
        "xianyu",
        "https://passport.goofish.com/mini_login.htm?lang=zh_cn&appName=xianyu&appEntrance=web&styleType=vertical",
        false,
    )
    .await?;
    set_status(
        active,
        "waiting",
        "请在弹出的窗口里点「扫码登录」，再用闲鱼 App 扫码",
        None,
    );
    let deadline = now_ms() + (settings.qr_ttl_secs as i64) * 1000;
    loop {
        if let Err(e) = check_cancel(active) {
            session.close().await;
            return Err(e);
        }
        let cookies = session
            .cookies(&[
                "https://www.goofish.com",
                "https://passport.goofish.com",
                "https://www.taobao.com",
            ])
            .await
            .unwrap_or_default();
        if has_any_cookie(&cookies, &[("unb", "goofish"), ("unb", "taobao")]) {
            let nickname = nickname_from(&cookies, &["tracknick", "_nk_"]);
            session.close().await;
            return Ok(nickname);
        }
        if now_ms() >= deadline {
            session.close().await;
            return Err(AppError::new(
                ErrorKind::Provider,
                "登录超时，请重新发起登录",
            ));
        }
        tokio::time::sleep(Duration::from_millis(settings.poll_interval_ms)).await;
    }
}

// ---------------------------------------------------------------------------
// 京东：DOM 提取二维码
// ---------------------------------------------------------------------------

async fn run_jd(active: &Arc<ActiveLogin>) -> Result<String> {
    let settings = config::get().orders;
    let mut session =
        CdpSession::open("jd", "https://passport.jd.com/new/login.aspx", true).await?;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    let mut last_qr = String::new();
    let result = async {
        if let Some(qr) = extract_qr(&mut session).await? {
            last_qr = qr.clone();
            set_status(active, "waiting", "请使用京东 App 扫描二维码", Some(qr));
        } else {
            set_status(active, "waiting", "请在窗口中完成京东登录", None);
        }
        let deadline = now_ms() + (settings.qr_ttl_secs as i64) * 1000;
        let mut last_state = "waiting";
        while now_ms() < deadline {
            check_cancel(active)?;
            let cookies = session.cookies(&["https://passport.jd.com", "https://www.jd.com"]).await?;
            if has_any_cookie(
                &cookies,
                &[("thor", "jd.com"), ("pin", "jd.com"), ("unick", "jd.com")],
            ) {
                return Ok(nickname_from(&cookies, &["unick", "pin"]));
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
            tokio::time::sleep(Duration::from_millis(settings.poll_interval_ms)).await;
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
    let mut session =
        CdpSession::open("pdd", "https://mobile.yangkeduo.com/login.html", true).await?;
    session.wait_ready(Duration::from_secs(20)).await.ok();
    let result = async {
        // 默认可能停在短信页签；点「扫码登录」再提取
        for _ in 0..10 {
            check_cancel(active)?;
            let clicked = session
                .evaluate(SCRIPT_CLICK_QR_TAB, Duration::from_secs(8))
                .await
                .unwrap_or(Value::Bool(false));
            if clicked.as_bool().unwrap_or(false) {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        match extract_qr(&mut session).await? {
            Some(qr) => set_status(active, "waiting", "请使用拼多多 App 扫描二维码", Some(qr)),
            None => set_status(active, "waiting", "请在窗口中完成拼多多登录", None),
        }
        let deadline = now_ms() + (settings.qr_ttl_secs as i64) * 1000;
        while now_ms() < deadline {
            check_cancel(active)?;
            let cookies = session
                .cookies(&["https://mobile.yangkeduo.com"])
                .await?;
            if has_any_cookie(&cookies, &[("PDDAccessToken", "yangkeduo")]) {
                return Ok(nickname_from(&cookies, &["pdd_user_name"]));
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
// 共用：二维码提取与 Cookie 等待
// ---------------------------------------------------------------------------

async fn extract_qr(session: &mut CdpSession) -> Result<Option<String>> {
    let found = session
        .evaluate(SCRIPT_FIND_QR, Duration::from_secs(10))
        .await?;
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

async fn wait_cookie(
    session: &mut CdpSession,
    urls: &[&str],
    rules: &[(&str, &str)],
    timeout: Duration,
) -> Result<bool> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let cookies = session.cookies(urls).await.unwrap_or_default();
        if has_any_cookie(&cookies, rules) {
            return Ok(true);
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
}

fn nickname_from(cookies: &[session::CookieInfo], names: &[&str]) -> String {
    session::nickname_of(cookies, names)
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

const TAOBAO_QR_GENERATE: &str = r#"(async () => {
  const ts = Date.now();
  const url = 'https://qrlogin.taobao.com/qrcodelogin/generateQRCode4Login.do?from=tb&appkey=00000000&_ksTS=' + ts + '_' + (ts % 10000);
  const res = await fetch(url, { credentials: 'include' });
  return await res.json();
})()"#;

fn taobao_check_script(ticket: &str) -> String {
    let ticket = serde_json::to_string(ticket).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(async () => {{
  const lgToken = {ticket};
  const defaulturl = encodeURIComponent('https://www.taobao.com');
  const url = 'https://qrlogin.taobao.com/qrcodelogin/qrcodeLoginCheck.do?lgToken=' + encodeURIComponent(lgToken) + '&defaulturl=' + defaulturl + '&_ksTS=' + Date.now() + '_1';
  const res = await fetch(url, {{ credentials: 'include' }});
  return await res.json();
}})()"#
    )
}

/// 找最像二维码的元素。移植自 Reflow 的 `SCRIPT_FIND_QR`：
/// canvas 直接转 dataURL；img 返回区域坐标，由 `Page.captureScreenshot` 截图
/// （不重新请求图片 —— 京东的码与会话绑定，重取会拿到另一张）。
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
    return { kind: 'rect', x: r.x, y: r.y, width: r.width, height: r.height };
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
    (e) => e.children.length === 0 && (e.textContent || '').trim() === target
  );
  if (!els.length) return false;
  els[0].click();
  return true;
})()"#;
