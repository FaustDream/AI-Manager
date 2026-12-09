//! 账号中心的数据层。
//!
//! 四块：`view` 一行一个视图 + 合并规则；`repo` SQL 与凭据边界；`credential`
//! 加密存放的凭据包；`scan` 扫描编排（Provider 在 `app/providers/`，一家一个文件）。
//! 切换登录在 `app/providers/*::switch_to`，编排在 `switch`。

pub mod add;
pub mod adopt;
pub mod browser_login;
pub mod cloud;
pub mod cookie;
pub mod credential;
pub mod credential_refresh;
pub mod feature_gates;
pub mod login;
pub mod login_state;
pub mod profile;
pub mod refresh;
pub mod repo;
pub mod rotation;
pub mod scan;
pub mod switch;
pub mod task_resolver;
pub mod taskboard;
pub mod taskflags;
pub mod view;

use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::runtime::blocking;
use std::sync::Arc;

/// 取账号视图与凭据包。**唯一入口**：签到、旅行、诊断都走这里，
/// 避免每处各写一遍「找不到账号 / 没保存凭据」的错误话术。
/// 凭据只在这一次调用里存在，不往外传。
pub async fn load_credential(
    db: Arc<Db>,
    iid: &str,
) -> Result<(view::AccountView, credential::Credential)> {
    let wanted = iid.to_string();
    blocking(move || {
        let view = repo::list(&db)?
            .into_iter()
            .find(|v| v.iid == wanted)
            .ok_or_else(|| AppError::new(ErrorKind::Invalid, "账号不存在，可能已被删除"))?;
        let bytes = repo::secret_of(&db, &wanted)?.ok_or_else(|| {
            AppError::new(
                ErrorKind::Invalid,
                "这个账号没有保存凭据，请重新点「扫描客户端」",
            )
        })?;
        Ok((view, credential::Credential::parse(&bytes)?))
    })
    .await?
}

pub use credential_refresh::{
    refresh_credential, refresh_credentials, RefreshCredentialOutcome, RefreshCredentialState,
    RefreshCredentialsReport,
};
pub use refresh::{refresh_all, refresh_status, RefreshReport};

/// 推送**一行**账号的最新视图。批量动作里每完成一个账号就发一次，
/// 界面据此逐行更新，不必等整批结束才看到变化。
///
/// 口径与 `account_list` 完全一致（hydrate → ZCode 额度读数 → 脱敏 → 登录态装饰 → CodeBuddy 落位），
/// 否则实时推来的行和随后整表重取的行会闪一下不一样的值。
/// 事件是刷新提示不是可靠队列：读不到账号就静默跳过，不影响主流程。
pub async fn emit_account(db: Arc<Db>, iid: &str) {
    let wanted = iid.to_string();
    let read_db = db.clone();
    let row = blocking(move || {
        // 只取目标行：批量刷新时这个函数每账号调一次，整表 list + 逐行 hydrate 会退化成 O(N²)
        let Some(mut row) = repo::one(&read_db, &wanted)? else {
            return Ok(None);
        };
        let one = std::slice::from_mut(&mut row);
        crate::app::checkin::store::hydrate(&read_db, one, &crate::app::clock::SystemClock);
        crate::app::zcode::quota::decorate(&read_db, one);
        Ok::<_, AppError>(Some(row))
    })
    .await;
    let Ok(Ok(Some(mut row))) = row else {
        return;
    };
    row.name = row.display_name();
    if login_state::decorate_one(db, &mut row).await.is_err() {
        return;
    }
    decorate_codebuddy(
        &crate::app::clients::Roots::system(),
        std::slice::from_mut(&mut row),
    )
    .await;
    crate::app::events::emit("account:updated", &row);
}
pub use rotation::{preview as rotation_preview, rotate, RotationItem, RotationOptions, RotationPreview, RotationReport, RotationState};
pub use scan::{scan_all, scan_platform, ScanReport};
pub use switch::{current_iids, is_current, switch, switch_codebuddy, SwitchResult};
pub use view::{AccountIdentity, AccountTable, AccountView};

/// WorkBuddy 国内/国际共用 `workbuddy` 平台前缀，靠 account_id 的 `@intl` 后缀区分。
/// 参数可以是完整 iid 或纯 account_id，两者都以该后缀结尾。
pub fn is_intl_account(key: &str) -> bool {
    key.ends_with("@intl")
}

/// 去掉 `@intl` 后的真实 uid；其余账号原样返回。
pub fn uid_of(key: &str) -> &str {
    key.trim_end_matches("@intl")
}

/// 档案/客户端版本目录名：`cn` / `intl`。
pub fn edition_of(key: &str) -> &'static str {
    if is_intl_account(key) {
        "intl"
    } else {
        "cn"
    }
}

/// 给账号行补上 CodeBuddy 落位（`AccountView.codebuddy`）：账号列表与单行推送共用，
/// 两条路径给出的行才长得一样。
///
/// 两端登录态**每次调用只读一遍**，再按 uid 对到各行——逐行各读一遍等于把同一份
/// 客户端文件读 N 遍。没有国内版行时不读盘。
/// 读失败就整批留 `None`：落位读不到不该连账号列表一起拖垮，界面也不猜。
pub async fn decorate_codebuddy(
    roots: &crate::app::clients::Roots,
    rows: &mut [view::AccountView],
) {
    if !rows.iter().any(|row| row.codebuddy_uid().is_some()) {
        return;
    }
    let roots = roots.clone();
    match blocking(move || crate::app::providers::codebuddy::statuses(&roots)).await {
        Ok(statuses) => view::apply_codebuddy(rows, &statuses),
        Err(e) => crate::app::log::log(
            crate::app::log::Level::Warn,
            "accounts",
            format!("读取 CodeBuddy 登录态失败，账号行不带落位：{}", e.message),
        ),
    }
}
