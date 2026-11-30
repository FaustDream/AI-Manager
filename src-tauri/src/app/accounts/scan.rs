//! 扫描编排：遍历各平台 Provider，把产物**扫到一个就落库一个**。
//!
//! 顺序原则的原因：先把凭据加密写进去，再处理下一个，这样内存里同时存在的
//! 明文 token 始终只有一个（整包解密会让所有 token 同时在内存）。

use super::adopt;
use crate::app::accounts::credential::Credential;
use crate::app::accounts::{repo, AccountIdentity};
use crate::app::db::Db;
use crate::app::error::Result;
use crate::app::providers::{self, ScannedAccount};
use crate::app::timeutil::now_ms;

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ScanReport {
    /// 扫到的账号总数（含已存在的）
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub scanned: usize,
    /// 新增的字段
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub added: usize,
    /// 跳过的条数：客户端还留着登录态、但用户已经从账号库删掉的号。
    /// 不回写、不提示成错误——这是尊重用户删除，不是扫描失败。
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub skipped: usize,
    /// 每个平台的明细：平台标签 → 条数
    pub by_platform: std::collections::BTreeMap<String, usize>,
    pub errors: Vec<String>,
}

pub fn scan_all(db: &Db) -> Result<ScanReport> {
    let mut report = scan_providers(db, providers::all())?;
    // CodeBuddy 两端不是独立平台（它们登的就是 WorkBuddy 账号），所以不在 `providers::all()`
    // 里。端上登着、库里还没有的号在这里补收：列表里那一行端才有账号可挂。
    adopt::adopt_codebuddy(db, &crate::app::clients::Roots::system(), &mut report);
    Ok(report)
}

/// 只扫**一家**平台。刷新凭据用：为了一个账号把六家客户端全读一遍没有意义，
/// 而且其它平台的扫描失败会混进错误列表里，把「这个账号续不了」的结论搅浑。
pub fn scan_platform(db: &Db, client_key: &str) -> Result<ScanReport> {
    let provider = providers::for_platform(client_key).ok_or_else(|| {
        crate::app::error::AppError::new(
            crate::app::error::ErrorKind::Unsupported,
            format!("{client_key} 不是已知平台"),
        )
    })?;
    scan_providers(db, vec![provider])
}

fn scan_providers(db: &Db, providers: Vec<Box<dyn providers::Provider>>) -> Result<ScanReport> {
    let mut report = ScanReport::default();
    let known: std::collections::HashSet<String> =
        repo::list(db)?.into_iter().map(|v| v.iid).collect();
    // 墓碑一次读全：扫到的每个号都要比一次，逐条查库没必要。
    // 读失败就当作没有墓碑——扫描本身不该因为这张表挂掉。
    let erased = repo::tombstones(db).unwrap_or_else(|e| {
        crate::app::log::log(
            crate::app::log::Level::Warn,
            "accounts",
            format!(
                "读取已删除账号标记失败，本次扫描按未删除处理：{}",
                e.message
            ),
        );
        std::collections::HashSet::new()
    });

    for provider in providers {
        let label = provider.label();
        let mut added = 0usize;
        let mut skipped = 0usize;
        let count = provider.scan(&mut |scanned| {
            let iid = &scanned.identity.iid;
            if erased.contains(iid) {
                // 用户删过这个号，客户端还留着登录态：不写库、不报错。
                // 要恢复只有一条路——用户自己重新登录（那条路会清墓碑）。
                skipped += 1;
                return Ok(());
            }
            let is_new = !known.contains(iid);
            persist(db, scanned, provider.as_ref())?;
            if is_new {
                added += 1;
            }
            Ok(())
        });
        match count {
            Ok(count) => {
                *report.by_platform.entry(label.to_string()).or_insert(0) += count;
                report.scanned += count;
                report.added += added;
                report.skipped += skipped;
            }
            // 单个平台失败不拖垮整次扫描：其他平台照常入库，错误汇总给界面
            Err(e) => report.errors.push(format!("{label}：{}", e.message)),
        }
    }

    cleanup_legacy_zcode_rows(db);
    Ok(report)
}

/// 清理历史缺陷留下的「zcode:ZCode 账号」垃圾行。
///
/// 客户端 3.18 的 v2 加密解不开 → identity 全兜底 →
/// 「ZCode 账号」同时成了显示名和 account_id，每次扫描都会再插一行。修复后同一份
/// 登录会以正确身份入库，垃圾行留着只会一直「查不出积分」。**只删能确认与客户端
/// 当前登录是同一份的**（identity 解出来相等），其余保留给用户手动处理。
fn cleanup_legacy_zcode_rows(db: &Db) {
    const LEGACY_IID: &str = "zcode:ZCode 账号";
    let Ok(rows) = repo::list(db) else {
        return;
    };
    let current = providers::for_platform("zcode").and_then(|p| p.current_id());
    let Some(current) = current else {
        return;
    };
    for row in rows.iter().filter(|r| r.iid == LEGACY_IID && r.has_secret) {
        let bytes = match repo::secret_of(db, &row.iid) {
            Ok(Some(bytes)) => bytes,
            _ => continue,
        };
        let cred = match Credential::parse(&bytes) {
            Ok(cred) => cred,
            Err(_) => continue,
        };
        let Some(raw) = cred.meta_json("credentials") else {
            continue;
        };
        if crate::app::providers::zcode::identity(raw).0 == current
            && repo::delete(db, &row.iid).unwrap_or(false)
        {
            crate::app::log::log(
                crate::app::log::Level::Info,
                "accounts",
                "已清理历史缺陷留下的重复行「zcode:ZCode 账号」（同一登录已用正确身份入库）",
            );
        }
    }
}

fn persist(db: &Db, scanned: ScannedAccount, provider: &dyn providers::Provider) -> Result<()> {
    let AccountIdentity { ref platform, .. } = scanned.identity;
    debug_assert_eq!(
        platform,
        provider.platform(),
        "Provider 的 platform 必须与身份一致"
    );
    let now = now_ms();

    // 客户端文件不一定是最新的一份：应用内「重新授权」只写本地库，客户端可能还停在
    // 更早的旧登录态（甚至就是授权前那份已过期的）。重扫若无条件覆盖，用户刚授权的
    // 凭据会被打回旧值——表现就是「授权白做了、到期一直显示已过期」。
    let retained = repo::save_scanned(
        db,
        &scanned.identity,
        &scanned.secret,
        now,
        |local, candidate| provider.keep_local_credential(local, candidate, now),
    )?;
    if retained {
        crate::app::log::log(
            crate::app::log::Level::Info,
            "accounts",
            format!(
                "{}：客户端登录态不比本地更新，保留本地凭据与来源",
                scanned.identity.name
            ),
        );
    }
    // scanned 在这里释放：凭据明文不跨账号留存
    Ok(())
}

/// 重扫时是否保留本地那份凭据（`true` = 客户端这份不作为准）。
///
/// 唯一原则：**客户端这份必须能证明自己更新**，否则不覆盖已授权进来的本地凭据。
/// 判据只用到期时间——它是唯一跨平台可比的「新旧」信号：
///   - 本地明确过期 → 没理由保留，用客户端的；
///   - 客户端明确过期、本地没过期（或有效期未知）→ 留着，别把授权打回旧状态；
///   - 两份都有效 → 明显更晚才换（1 小时内视为同一份，避免来回抖）；
///   - 客户端没给有效期 → 本地有效就留着，别把已知的有效期换成「未知」；
///   - 两边都没有效期 → 以客户端为准（ZCode 就是这种，token 只有客户端会续）。
pub(crate) fn keeps_local(local: Option<i64>, scanned: Option<i64>, now: i64) -> bool {
    const EXPIRY_ROLLBACK_SLACK_MS: i64 = 3600 * 1000;
    if local.is_some_and(|ms| ms <= now) {
        return false;
    }
    match (local, scanned) {
        (_, Some(s)) if s <= now => true,
        (None, Some(_)) => false,
        (Some(l), Some(s)) => l + EXPIRY_ROLLBACK_SLACK_MS >= s,
        (Some(_), None) => true,
        (None, None) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::accounts::credential::{iso_from_ms, Credential};

    fn persist(db: &Db, scanned: ScannedAccount, platform: &str) -> Result<()> {
        super::persist(
            db,
            scanned,
            providers::for_platform(platform).unwrap().as_ref(),
        )
    }

    fn fake(iid: &str, secret: &str) -> ScannedAccount {
        let (platform, account_id) = iid.split_once(':').unwrap();
        let cred = Credential {
            token: secret.into(),
            ..Default::default()
        };
        ScannedAccount::new(
            AccountIdentity {
                iid: iid.into(),
                platform: platform.into(),
                platform_label: "Test".into(),
                account_id: account_id.into(),
                name: "测试账号".into(),
                requires_checkin: true,
                has_secret: true,
                ..Default::default()
            },
            &cred,
        )
        .unwrap()
    }

    #[test]
    fn persist_writes_identity_and_encrypted_secret() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        persist(&db, fake("qoder:a", "tok-a"), "qoder").unwrap();
        persist(&db, fake("qoder:b", "tok-b"), "qoder").unwrap();

        let rows = repo::list(&db).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r.has_secret));
        // 凭据必须能解回原文，且不是明文存储
        let back = repo::secret_of(&db, "qoder:a").unwrap().unwrap();
        assert_eq!(Credential::parse(&back).unwrap().token, "tok-a");
    }

    #[test]
    fn second_scan_refreshes_secret_without_duplicating() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        persist(&db, fake("qoder:a", "1"), "qoder").unwrap();

        persist(&db, fake("qoder:a", "2"), "qoder").unwrap();

        assert_eq!(repo::list(&db).unwrap().len(), 1, "同一账号不能变成两行");
        let back = repo::secret_of(&db, "qoder:a").unwrap().unwrap();
        assert_eq!(Credential::parse(&back).unwrap().token, "2", "凭据应被刷新");
    }

    fn fake_with_expiry(iid: &str, token: &str, expires_at: i64) -> ScannedAccount {
        let (platform, account_id) = iid.split_once(':').unwrap();
        let cred = Credential {
            token: token.into(),
            expires_at: iso_from_ms(expires_at),
            ..Default::default()
        };
        ScannedAccount::new(
            AccountIdentity {
                iid: iid.into(),
                platform: platform.into(),
                platform_label: "Test".into(),
                account_id: account_id.into(),
                name: "测试账号".into(),
                expires_at: Some(expires_at),
                requires_checkin: true,
                has_secret: true,
                ..Default::default()
            },
            &cred,
        )
        .unwrap()
    }

    /// 重新授权把新凭据写进库里之后，客户端文件可能还停在更早的旧登录态。
    /// 重扫不能拿那份更早的凭据把库里更晚的有效期覆盖掉。
    #[test]
    fn stale_scan_does_not_roll_back_a_longer_valid_expiry() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let now = now_ms();
        // Credential 里的 ISO 到期时间精确到秒，测试基准也先对齐到秒
        let newer = (now + 50 * 24 * 3600 * 1000) / 1000 * 1000;
        let older = (now + 3 * 3600 * 1000) / 1000 * 1000;

        persist(&db, fake_with_expiry("qoder:a", "new", newer), "qoder").unwrap();
        persist(&db, fake_with_expiry("qoder:a", "old", older), "qoder").unwrap();

        let back = repo::secret_of(&db, "qoder:a").unwrap().unwrap();
        let cred = Credential::parse(&back).unwrap();
        assert_eq!(cred.token, "new", "更早的客户端凭据不能覆盖更新的凭据");
        assert_eq!(cred.expires_ms(), Some(newer));
        assert_eq!(repo::list(&db).unwrap()[0].expires_at, Some(newer));
    }

    /// 授权后客户端仍停在授权前的旧（已过期）登录态：重扫不能把刚授权的凭据打回去。
    /// 这就是「授权完接着扫一次本机，等于白授权」的现场。
    #[test]
    fn expired_client_credential_does_not_overwrite_a_fresh_authorization() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let now = now_ms();
        let future = (now + 30 * 24 * 3600 * 1000) / 1000 * 1000;
        let past = (now - 2 * 24 * 3600 * 1000) / 1000 * 1000;

        persist(
            &db,
            fake_with_expiry("workbuddy:u1", "authorized", future),
            "workbuddy",
        )
        .unwrap();
        persist(
            &db,
            fake_with_expiry("workbuddy:u1", "stale", past),
            "workbuddy",
        )
        .unwrap();

        let cred =
            Credential::parse(&repo::secret_of(&db, "workbuddy:u1").unwrap().unwrap()).unwrap();
        assert_eq!(
            cred.token, "authorized",
            "客户端那份过期凭据不能顶掉刚授权的"
        );
        assert_eq!(cred.expires_ms(), Some(future));
        assert_eq!(repo::list(&db).unwrap()[0].expires_at, Some(future));
    }

    /// 本地有效期未知（平台不返回 exp）同样不能被客户端的过期凭据顶掉——
    /// 这种凭据多半是网页授权刚拿到的，顶掉之后连「到期」都显示不出来。
    #[test]
    fn unknown_local_expiry_survives_an_expired_scan() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let now = now_ms();
        let past = (now - 24 * 3600 * 1000) / 1000 * 1000;

        persist(&db, fake("zcode:u1", "authorized"), "zcode").unwrap();
        persist(&db, fake_with_expiry("zcode:u1", "stale", past), "zcode").unwrap();

        let cred = Credential::parse(&repo::secret_of(&db, "zcode:u1").unwrap().unwrap()).unwrap();
        assert_eq!(cred.token, "authorized");
        assert_eq!(cred.expires_ms(), None, "不能凭空写入客户端的过期时间");
    }

    /// 本地确实过期的账号：客户端的有效凭据才是新的，必须换过来，否则永远卡在过期。
    #[test]
    fn valid_client_credential_replaces_an_expired_local_one() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let now = now_ms();
        let past = (now - 5 * 24 * 3600 * 1000) / 1000 * 1000;
        let future = (now + 20 * 24 * 3600 * 1000) / 1000 * 1000;

        persist(
            &db,
            fake_with_expiry("workbuddy:u1", "expired", past),
            "workbuddy",
        )
        .unwrap();
        persist(
            &db,
            fake_with_expiry("workbuddy:u1", "renewed", future),
            "workbuddy",
        )
        .unwrap();

        let cred =
            Credential::parse(&repo::secret_of(&db, "workbuddy:u1").unwrap().unwrap()).unwrap();
        assert_eq!(cred.token, "renewed");
        assert_eq!(cred.expires_ms(), Some(future));
    }

    /// ZCode 这类两端都没有 exp 的平台：token 只有客户端会续，必须以客户端为准。
    #[test]
    fn no_expiry_on_either_side_takes_the_client_copy() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        persist(&db, fake("zcode:u1", "old"), "zcode").unwrap();
        persist(&db, fake("zcode:u1", "renewed"), "zcode").unwrap();
        let cred = Credential::parse(&repo::secret_of(&db, "zcode:u1").unwrap().unwrap()).unwrap();
        assert_eq!(cred.token, "renewed");
    }

    fn workbuddy_copy(token: &str, updated_at: i64, current: bool) -> ScannedAccount {
        let mut scanned = fake("workbuddy:u1", token);
        scanned.identity.source = if current {
            "workbuddy-desktop.info".into()
        } else {
            "workbuddy-desktop.info.backup".into()
        };
        let mut cred = Credential::parse(&scanned.secret).unwrap();
        cred.put("credential_updated_at", serde_json::json!(updated_at));
        cred.put("ticket_is_current", serde_json::json!(current));
        scanned.secret = cred.to_bytes().unwrap();
        scanned
    }

    #[test]
    fn workbuddy_backup_never_replaces_the_new_client_login() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        persist(&db, workbuddy_copy("client-new", 2000, true), "workbuddy").unwrap();
        persist(&db, workbuddy_copy("backup-old", 3000, false), "workbuddy").unwrap();
        let cred =
            Credential::parse(&repo::secret_of(&db, "workbuddy:u1").unwrap().unwrap()).unwrap();
        assert_eq!(cred.token, "client-new");
        assert_eq!(
            repo::identity(&db, "workbuddy:u1").unwrap().unwrap().source,
            "workbuddy-desktop.info"
        );
    }

    #[test]
    fn stale_workbuddy_scan_preserves_web_credential_and_its_source() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let mut web = workbuddy_copy("web-new", 2000, true);
        web.identity.source = "浏览器登录".into();
        persist(&db, web, "workbuddy").unwrap();
        persist(&db, workbuddy_copy("client-old", 1000, true), "workbuddy").unwrap();
        let cred =
            Credential::parse(&repo::secret_of(&db, "workbuddy:u1").unwrap().unwrap()).unwrap();
        assert_eq!(cred.token, "web-new");
        assert_eq!(
            repo::identity(&db, "workbuddy:u1").unwrap().unwrap().source,
            "浏览器登录"
        );
    }

    #[test]
    fn newer_workbuddy_client_login_updates_even_with_a_shorter_expiry() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let now = now_ms();
        let mut old = workbuddy_copy("old", 1000, true);
        let mut new = workbuddy_copy("new", 2000, true);
        for (scanned, expiry) in [(&mut old, now + 20 * 86400000), (&mut new, now + 86400000)] {
            let mut cred = Credential::parse(&scanned.secret).unwrap();
            cred.expires_at = iso_from_ms(expiry);
            scanned.identity.expires_at = cred.expires_ms();
            scanned.secret = cred.to_bytes().unwrap();
        }
        persist(&db, old, "workbuddy").unwrap();
        persist(&db, new, "workbuddy").unwrap();
        let cred =
            Credential::parse(&repo::secret_of(&db, "workbuddy:u1").unwrap().unwrap()).unwrap();
        assert_eq!(cred.token, "new");
    }

    /// 回归（真实机实测）：删掉 WorkBuddy 国际版账号后，启动扫描又把它收回来，
    /// 用户看到的是「凭据没删干净」。
    ///
    /// 根因：删除只动本机记录（客户端登录态要留给用户自己用），客户端那份票据
    /// 还在，扫描照样读得到。所以删除必须留墓碑，扫描看墓碑跳过；
    /// 只有用户自己重新登录（显式添加）才清掉它。
    #[test]
    fn deleted_account_is_not_resurrected_by_scan() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let auth = dir.path().join("auth");
        std::fs::create_dir_all(&auth).unwrap();
        // 客户端写的就是这份 `.info`：明文字段原样可读，不需要走客户端加密
        let ticket = serde_json::json!({
            "auth": {"accessToken": "tk-intl", "refreshToken": "rt-intl", "expiresAt": 4102444800000i64},
            "account": {"uid": "u-intl", "nickname": "935411629@qq.com"},
        });
        std::fs::write(
            auth.join("workbuddy-desktop-ai.info"),
            serde_json::to_vec(&ticket).unwrap(),
        )
        .unwrap();

        let provider = || -> Vec<Box<dyn providers::Provider>> {
            vec![Box::new(providers::WorkBuddyProvider::at(
                true,
                auth.clone(),
                dir.path().join("client"),
                dir.path().join("profiles"),
            ))]
        };
        const IID: &str = "workbuddy:u-intl@intl";

        let first = scan_providers(&db, provider()).unwrap();
        assert_eq!(first.added, 1, "{:?}", first.errors);
        assert_eq!(first.skipped, 0);

        assert!(repo::delete(&db, IID).unwrap(), "删除应命中这一行");

        let second = scan_providers(&db, provider()).unwrap();
        assert_eq!(second.added, 0, "删掉的号不能被自动扫描收回来");
        assert_eq!(second.skipped, 1, "跳过数要能让界面/日志说清原因");
        assert!(repo::identity(&db, IID).unwrap().is_none());

        // 用户自己重新登录（显式添加会清墓碑）→ 扫描恢复收录
        assert!(repo::clear_tombstone(&db, IID).unwrap());
        let third = scan_providers(&db, provider()).unwrap();
        assert_eq!(third.added, 1, "显式登录后必须能被重新收录");
        assert_eq!(third.skipped, 0);
        assert!(repo::identity(&db, IID).unwrap().is_some());
    }

    /// 真实机验证：`cargo test --lib scan_all_real -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn scan_all_real_machine() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        let report = scan_all(&db).unwrap();
        println!("扫描结果：{report:?}");
        for row in repo::list(&db).unwrap() {
            println!(
                "  {} · {} · 凭据 {}",
                row.platform_label, row.name, row.has_secret
            );
        }
    }
}
