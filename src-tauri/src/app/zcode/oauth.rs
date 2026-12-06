//! ZCode「添加账号」：自带一个临时 profile 的浏览器窗口走官方授权，拿到登录后**只存进账号库**。
//!
//! 流程与 `login.rs` 的重新授权是同一套（`oauth/cli/init` 申请 → 浏览器里登录授权 →
//! `oauth/cli/poll` 轮询），区别有两处：
//!   - 窗口是我们自己拉起来的 Chromium（临时 profile，用完即删）。授权完成时页面会跳
//!     `zcode://…`，系统会拿它去唤起 ZCode 客户端并**顶掉当前登录**——所以用 CDP 的
//!     `Fetch` 把这类导航拦下来；
//!   - 拿到凭据只入库、不动客户端：「添加账号」不该把正在用的登录换掉。
//!
//! 国内 IP 打开授权页只给手机号登录，邮箱登录要走海外出口：设置里开了「授权登录走代理」
//! 就给这个窗口加 `--proxy-server`。代理只作用于登录窗口，额度 / 领取 / 切换的流量不变。

use crate::app::accounts::login::{self, ZcodeFlow, ZcodePoll};
use crate::app::cdp::{self, BrowserInfo, BrowserMode, CdpClient};
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::log;
use crate::app::net::Http;
use crate::app::providers::zcode::ZCodeProvider;
use crate::app::timeutil::now_ms;
use crate::app::zcode::identity;
use crate::app::zcode::settings;
use crate::app::zcode::store;
use crate::app::zcode::types::{ZcodeAccountResult, ZcodeLoginStart};
use crate::app::{events, runtime};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// 登录结果的实时通道：成功与失败都推 `ZcodeAccountResult`，取消不推（界面自己收尾）。
const EVENT: &str = "zcode:login";
/// 整个流程的上限：够用户输密码 / 收验证码，超时就当放弃。
const LOGIN_TIMEOUT_MS: i64 = 5 * 60 * 1000;
/// 临时 profile 的父目录（系统临时目录下，与豆包登录的同一类位置）。
const PROFILE_DIR: &str = "ai-manager-zcode-login";
/// 授权完成时页面会跳的自定义协议。
const BLOCKED_SCHEME: &str = "zcode://";
/// 守着读事件的步长：比轮询间隔短，导航请求能及时拦下。
const LISTEN_STEP_MS: u64 = 800;
const CDP_TIMEOUT: Duration = Duration::from_secs(10);

struct Manager {
    active: AtomicBool,
    cancel: AtomicBool,
}

static MANAGER: OnceLock<Manager> = OnceLock::new();

fn manager() -> &'static Manager {
    MANAGER.get_or_init(|| Manager {
        active: AtomicBool::new(false),
        cancel: AtomicBool::new(false),
    })
}

/// 界面上显示的登录方式名。
pub fn provider_label(provider: &str) -> &'static str {
    match provider {
        "bigmodel" => "国内版（BigModel）",
        "zai" => "国际版（z.ai）",
        _ => "ZCode",
    }
}

/// 登录窗口的代理参数。地址由设置层校验并规范化过（`http://主机:端口` 或 `socks5://…`）。
fn proxy_args(proxy: Option<&str>) -> Vec<String> {
    proxy
        .map(|url| vec![format!("--proxy-server={url}")])
        .unwrap_or_default()
}

/// 流程的截止时刻：服务端给了有效期就取它，但不超过 5 分钟。
fn deadline_of(server_expires: Option<i64>, now: i64) -> i64 {
    server_expires
        .unwrap_or(i64::MAX)
        .min(now + LOGIN_TIMEOUT_MS)
}

/// 是否有登录流程在跑。
pub fn is_active() -> bool {
    manager().active.load(Ordering::SeqCst)
}

/// 取消进行中的登录：登录窗口会在收尾时关掉。返回是否真的有流程被取消。
pub fn cancel() -> bool {
    let m = manager();
    let active = m.active.load(Ordering::SeqCst);
    m.cancel.store(true, Ordering::SeqCst);
    active
}

/// 发起「添加账号」：申请授权流程并打开登录窗口。返回的只是「已开始」，
/// 结果走 SSE `zcode:login`。同一时刻只接一个登录流程。
pub async fn start(db: Arc<Db>, http: Arc<dyn Http>, provider: &str) -> Result<ZcodeLoginStart> {
    let variant = match provider {
        "bigmodel" | "zai" => provider,
        _ => return Err(AppError::new(ErrorKind::Invalid, "不支持的 ZCode 登录方式")),
    };
    let m = manager();
    if m.active.swap(true, Ordering::SeqCst) {
        return Err(AppError::new(
            ErrorKind::Conflict,
            "已经有一个登录窗口在等待，请先完成或取消它",
        ));
    }
    m.cancel.store(false, Ordering::SeqCst);
    let flow = match login::init_zcode_flow(variant).await {
        Ok(flow) => flow,
        Err(e) => {
            m.active.store(false, Ordering::SeqCst);
            return Err(e);
        }
    };
    let proxy = {
        let db = db.clone();
        runtime::blocking(move || settings::get(&db).effective_proxy().map(str::to_string))
            .await
            .unwrap_or(None)
    };
    let expires_at = deadline_of(flow.expires_at_ms, now_ms());
    let start = ZcodeLoginStart {
        provider: variant.to_string(),
        label: provider_label(variant).to_string(),
        poll_interval_ms: flow.poll_interval_ms as i64,
        expires_at,
        via_proxy: proxy.is_some(),
    };
    runtime::runtime().spawn(async move {
        run(db, http, flow, proxy, expires_at).await;
    });
    Ok(start)
}

/// 流程的后半段：开窗口 → 边拦导航边轮询 → 入库 → 收尾，结束后放开「进行中」标记并推结果。
async fn run(
    db: Arc<Db>,
    http: Arc<dyn Http>,
    flow: ZcodeFlow,
    proxy: Option<String>,
    expires_at: i64,
) {
    let m = manager();
    let result = run_inner(&db, http.as_ref(), &flow, proxy.as_deref(), expires_at).await;
    let cancelled = m.cancel.swap(false, Ordering::SeqCst)
        || matches!(&result, Err(e) if e.kind == ErrorKind::Cancelled);
    m.active.store(false, Ordering::SeqCst);
    if cancelled {
        log::log(log::Level::Info, "zcode", "ZCode 添加账号已取消");
        return;
    }
    let payload = match result {
        Ok(payload) => payload,
        Err(e) => {
            log::fail("zcode", "zcode_login", "ZCode 添加账号失败", e.evidence());
            ZcodeAccountResult {
                ok: false,
                message: e.message,
                iid: None,
                name: None,
                duplicate: false,
            }
        }
    };
    events::emit(EVENT, &payload);
}

/// 一条被拦下的导航请求：`(会话 id, 请求 id, 是否该拒绝)`。
type Paused = (String, String, bool);

/// 从 CDP 事件里挑出被 `Fetch` 暂停的请求。只有 `zcode://` 的该拒绝，其余放行。
fn note_paused(event: &Value, out: &mut Vec<Paused>) {
    if event.get("method").and_then(Value::as_str) != Some("Fetch.requestPaused") {
        return;
    }
    let Some(params) = event.get("params") else {
        return;
    };
    let url = params
        .pointer("/request/url")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (Some(session), Some(request)) = (
        event.get("sessionId").and_then(Value::as_str),
        params.get("requestId").and_then(Value::as_str),
    ) else {
        return;
    };
    out.push((
        session.to_string(),
        request.to_string(),
        url.starts_with(BLOCKED_SCHEME),
    ));
}

/// 对暂停的请求逐条回话：该拒绝的 `failRequest`，其余 `continueRequest`。
async fn answer_paused(cdp: &mut CdpClient, paused: &mut Vec<Paused>) {
    for (session, request, block) in paused.drain(..) {
        let params = if block {
            json!({ "requestId": request, "errorReason": "Aborted" })
        } else {
            json!({ "requestId": request })
        };
        let _ = cdp
            .call(
                if block {
                    "Fetch.failRequest"
                } else {
                    "Fetch.continueRequest"
                },
                params,
                Some(&session),
            )
            .await;
    }
}

/// 给每个还没处理过的页面目标挂上 `Fetch` 拦截（只拦 `zcode://*`）。
/// 新开的弹窗页也走这里：每轮按目标列表补一遍。
async fn arm_interceptor(
    cdp: &mut CdpClient,
    armed: &mut HashMap<String, String>,
    paused: &mut Vec<Paused>,
) {
    let targets = cdp
        .call_with_events("Target.getTargets", json!({}), None, CDP_TIMEOUT, |event| {
            note_paused(event, paused)
        })
        .await;
    let Ok(targets) = targets else {
        return;
    };
    let pages: Vec<String> = targets
        .get("targetInfos")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter(|target| target.get("type").and_then(Value::as_str) == Some("page"))
                .filter_map(|target| target.get("targetId").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    armed.retain(|target, _| pages.contains(target));
    for target in pages {
        if armed.contains_key(&target) {
            continue;
        }
        // 目标可能在两步之间就被关掉：挂不上就下一轮再说，不算流程失败
        let Ok(attached) = cdp
            .call_with_events(
                "Target.attachToTarget",
                json!({ "targetId": target, "flatten": true }),
                None,
                CDP_TIMEOUT,
                |event| note_paused(event, paused),
            )
            .await
        else {
            continue;
        };
        let Some(session) = attached.get("sessionId").and_then(Value::as_str) else {
            continue;
        };
        let session = session.to_string();
        let enabled = cdp
            .call_with_events(
                "Fetch.enable",
                json!({ "patterns": [{ "urlPattern": "zcode://*", "requestStage": "Request" }] }),
                Some(&session),
                CDP_TIMEOUT,
                |event| note_paused(event, paused),
            )
            .await;
        if enabled.is_ok() {
            armed.insert(target, session);
        }
    }
}

async fn run_inner(
    db: &Arc<Db>,
    http: &dyn Http,
    flow: &ZcodeFlow,
    proxy: Option<&str>,
    expires_at: i64,
) -> Result<ZcodeAccountResult> {
    let browser: BrowserInfo = cdp::discover_browsers().into_iter().next().ok_or_else(|| {
        AppError::new(
            ErrorKind::Io,
            "没有找到可用的 Chrome / Edge，无法打开登录窗口",
        )
    })?;
    let profile = TempProfile::new()?;
    let mut child = cdp::launch_browser_with(
        &browser.id,
        profile.path(),
        &flow.authorize_url,
        BrowserMode::Visible,
        &proxy_args(proxy),
    )?;

    // 拿不到调试端口 / 连不上 CDP：窗口拦不住自定义协议，宁可不开这个窗口
    let mut cdp = match open_cdp(profile.path()).await {
        Ok(cdp) => cdp,
        Err(e) => {
            close(&mut child);
            return Err(e);
        }
    };

    let mut armed: HashMap<String, String> = HashMap::new();
    let mut ready: Option<Value> = None;
    let outcome: Result<()> = loop {
        if manager().cancel.load(Ordering::SeqCst) {
            break Err(AppError::new(ErrorKind::Cancelled, "已取消"));
        }
        if now_ms() >= expires_at {
            break Err(AppError::new(
                ErrorKind::Io,
                "登录超时（5 分钟），没有完成添加",
            ));
        }
        // 窗口被用户关了：服务端可能已经拿到结果，最后问一次再下结论
        if matches!(child.try_wait(), Ok(Some(_))) {
            match login::poll_zcode(http, flow).await {
                ZcodePoll::Ready(data) => {
                    ready = Some(data);
                    break Ok(());
                }
                _ => break Err(AppError::new(ErrorKind::Io, "登录窗口已关闭，没有完成登录")),
            }
        }

        let mut paused: Vec<Paused> = Vec::new();
        arm_interceptor(&mut cdp, &mut armed, &mut paused).await;
        answer_paused(&mut cdp, &mut paused).await;
        cdp.listen(
            Duration::from_millis(LISTEN_STEP_MS.min(flow.poll_interval_ms)),
            |event| note_paused(event, &mut paused),
        )
        .await;
        answer_paused(&mut cdp, &mut paused).await;

        match login::poll_zcode(http, flow).await {
            ZcodePoll::Pending => continue,
            ZcodePoll::Ready(data) => {
                ready = Some(data);
                break Ok(());
            }
            ZcodePoll::Failed(e) => break Err(e),
        }
    };

    // 收尾（无论成败）：优雅关 → 硬杀 → 删临时目录。窗口只为这一次授权而开，
    // 多留一秒都是一份带着登录态的浏览器。
    close_browser(&mut cdp, &mut child).await;
    drop(profile);
    outcome?;

    let Some(data) = ready else {
        return Err(AppError::new(ErrorKind::Io, "登录没有返回数据"));
    };
    let (_, _, expires, credential) = login::zcode_credential(&data, flow).await?;
    let Some(ident) = credential
        .meta_json("credentials")
        .and_then(identity::of_credentials)
    else {
        return Err(AppError::new(
            ErrorKind::AuthExpired,
            "登录返回的数据里没有账号身份，无法保存",
        ));
    };
    let imported = {
        let db = db.clone();
        let ident = ident.clone();
        runtime::blocking(move || {
            store::import_login(&db, &ZCodeProvider::new(), &ident, &credential, expires)
        })
        .await
    };
    let imported = match imported {
        Ok(Ok(imported)) => imported,
        Ok(Err(e)) => return Err(e),
        Err(e) => return Err(e),
    };
    if let Some(iid) = imported.iid.as_deref().filter(|_| imported.ok) {
        crate::app::zcode::quota::spawn_refresh(db.clone(), iid);
    }
    Ok(imported)
}

/// 等浏览器写出调试端口并连上 CDP。
async fn open_cdp(profile: &Path) -> Result<CdpClient> {
    let ws_url = cdp::read_devtools_port(profile).await?;
    CdpClient::connect(&ws_url).await
}

/// 窗口还没连上调试端口时的收尾：只杀进程（没有 CDP 连接可用）。
fn close(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// 关掉登录窗口：先 `Browser.close`（浏览器收到就关，未必回响应，超时兜底），再硬杀兜底。
async fn close_browser(cdp: &mut CdpClient, child: &mut Child) {
    let _ = tokio::time::timeout(
        Duration::from_millis(800),
        cdp.call("Browser.close", json!({}), None),
    )
    .await;
    let _ = tokio::time::sleep(Duration::from_millis(500)).await;
    close(child);
}

/// 临时 profile 目录：退出即删，绝不留登录残留。
struct TempProfile(PathBuf);

impl TempProfile {
    fn new() -> Result<Self> {
        let base = std::env::temp_dir().join(PROFILE_DIR);
        std::fs::create_dir_all(&base)
            .map_err(|e| AppError::new(ErrorKind::Io, format!("创建临时目录失败：{e}")))?;
        let dir = base.join(format!("login-{}-{}", now_ms(), cdp::rand_suffix()));
        std::fs::create_dir_all(&dir)
            .map_err(|e| AppError::new(ErrorKind::Io, format!("创建临时目录失败：{e}")))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        // Chromium 的渲染进程在主进程退出后要一小会儿才释放文件锁，删不掉就重试几次。
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_window_gets_a_proxy_flag_only_when_one_is_configured() {
        assert!(proxy_args(None).is_empty());
        assert_eq!(
            proxy_args(Some("http://127.0.0.1:7890")),
            vec!["--proxy-server=http://127.0.0.1:7890"]
        );
        assert_eq!(
            proxy_args(Some("socks5://127.0.0.1:1080")),
            vec!["--proxy-server=socks5://127.0.0.1:1080"]
        );
        assert_eq!(provider_label("bigmodel"), "国内版（BigModel）");
        assert_eq!(provider_label("zai"), "国际版（z.ai）");
    }

    #[test]
    fn the_deadline_never_exceeds_five_minutes() {
        let now = 1_800_000_000_000;
        assert_eq!(deadline_of(None, now), now + LOGIN_TIMEOUT_MS);
        assert_eq!(deadline_of(Some(now + 60_000), now), now + 60_000);
        assert_eq!(
            deadline_of(Some(now + 60 * 60_000), now),
            now + LOGIN_TIMEOUT_MS
        );
    }

    /// 只有 `zcode://` 的导航该拒绝；拦截规则若有漏网的其他请求要放行，否则页面会卡死。
    #[test]
    fn only_the_custom_scheme_navigation_is_blocked() {
        let mut out = Vec::new();
        note_paused(
            &json!({
                "method": "Fetch.requestPaused",
                "sessionId": "sess-1",
                "params": { "requestId": "req-1", "request": { "url": "zcode://oauth/callback?code=x" } }
            }),
            &mut out,
        );
        note_paused(
            &json!({
                "method": "Fetch.requestPaused",
                "sessionId": "sess-2",
                "params": { "requestId": "req-2", "request": { "url": "https://zcode.z.ai/api/x" } }
            }),
            &mut out,
        );
        note_paused(
            &json!({ "method": "Target.targetCreated", "params": { "targetInfo": {} } }),
            &mut out,
        );
        assert_eq!(
            out,
            vec![
                ("sess-1".to_string(), "req-1".to_string(), true),
                ("sess-2".to_string(), "req-2".to_string(), false),
            ]
        );
    }

    /// 取消是幂等的：没有流程在跑时什么都不做。
    #[test]
    fn cancelling_without_a_flow_is_a_no_op() {
        assert!(!is_active());
        assert!(!cancel());
    }
}
