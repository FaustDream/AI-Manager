//! 手动更新账号 Token：把用户粘贴的新令牌写回凭据包，并让后续请求立刻用上它。
//!
//! 为什么需要它：客户端里的票据过期、而重扫又拿不到新票据时（客户端没登这个号、
//! 或平台只在网页续期），用户手上唯一能救活账号的就是一枚新 Token。以前只能重新
//! 走一遍登录，这里给一条最短路径。
//!
//! 边界都收敛在本模块：
//!   - 粘贴内容按平台规整（豆包的 Cookie 允许空格与换行，其余平台必须是单个令牌）；
//!   - 空 / 太短 / 带空白 → `Invalid`，话术直接告诉用户该粘什么；
//!   - 账号没有凭据包 / 解不开 → 明确错误，不静默写半份凭据；
//!   - 到期时间：显式给的优先，其次读新 Token 自带的 `exp`，都没有才保留原值；
//!   - 写入成功顺手清掉旧的失败标记：新令牌意味着「上次 401」已经不作数了。
//!
//! **不记日志**：Token 明文只在函数栈上存在，调用方只记平台与长度。

use crate::app::accounts::credential::Credential;
use crate::app::accounts::repo;
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::features;
use serde::Serialize;

/// 更新结果。只回可展示的信息，不带令牌本身。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct UpdateTokenOutcome {
    pub platform: String,
    /// 更新后的到期时间（unix ms）；Token 不是 JWT 且没给到期日时为 null
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_at: Option<i64>,
    pub message: String,
}

/// 豆包把登录态当 Cookie 存：整行 `a=b; c=d` 是合法输入，空格是分隔符不是错误。
fn platform_allows_whitespace(platform: &str) -> bool {
    platform == "doubao"
}

/// 规整粘贴内容：去掉首尾空白与常见的头前缀，其余平台再拒绝内部空白。
///
/// 不做「猜测修复」——把用户粘错的半截内容改写成另一个令牌，比直接报错更糟。
fn normalize(raw: &str, platform: &str) -> Result<String> {
    let mut text = raw.trim();
    for prefix in ["authorization:", "bearer ", "cookie:"] {
        if text.len() >= prefix.len() && text[..prefix.len()].eq_ignore_ascii_case(prefix) {
            text = text[prefix.len()..].trim();
            break;
        }
    }
    if text.is_empty() {
        return Err(AppError::new(ErrorKind::Invalid, "Token 不能为空"));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "Token 里含有不可见控制字符，请重新复制一次",
        ));
    }
    if platform_allows_whitespace(platform) {
        // 豆包 Cookie：换行/制表符按空格处理，连续空白压成一个，具体规整交给 Provider
        return Ok(text.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    if text.chars().any(char::is_whitespace) {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "Token 里不能有空格或换行：只粘贴令牌本身（不要带 Bearer 前缀或整段请求头）",
        ));
    }
    // 过短的内容基本是粘错了对象（粘了用户名、手机号、半截 URL）
    if text.chars().count() < 8 {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "这段内容太短，看起来不是 Token：请粘贴完整的令牌",
        ));
    }
    Ok(text.to_string())
}

/// 写入新 Token。`expires_at` 是用户显式给的到期时间（unix ms），可空。
pub fn update_token(
    db: &Db,
    iid: &str,
    raw: &str,
    expires_at: Option<i64>,
) -> Result<UpdateTokenOutcome> {
    let platform = features::platform_of_iid(iid).to_string();
    let token = normalize(raw, &platform)?;

    let bytes = repo::secret_of(db, iid)?.ok_or_else(|| {
        AppError::new(
            ErrorKind::Invalid,
            "这个账号还没有保存凭据：先添加账号，或在客户端登录一次后点「刷新凭据」",
        )
    })?;
    let mut cred = Credential::parse(&bytes)?;

    if cred.token == token {
        return Ok(UpdateTokenOutcome {
            platform,
            expires_at: cred.expires_ms().or(expires_at),
            message: "新 Token 与当前保存的一致，未做改动".to_string(),
        });
    }

    cred.token = token;
    // 显式给的时间优先；否则读新令牌自带的 exp；两者都没有就保留原到期时间
    let next_expiry = expires_at.or_else(|| crate::app::timeutil::jwt_exp_ms(&cred.token));
    // 凭据包里的到期时间也一起更新：只写数据库列会让「重扫回填」把旧值读回来
    if let Some(ms) = next_expiry {
        cred.expires_at = crate::app::accounts::credential::iso_from_ms(ms);
    }
    repo::set_secret(db, iid, &cred.to_bytes()?, next_expiry)?;
    // 旧令牌留下的 401 标记已经不作数：不清掉的话列表会一直红到下一轮成功
    repo::clear_health_fail(db, iid)?;

    Ok(UpdateTokenOutcome {
        platform,
        expires_at: next_expiry.or_else(|| cred.expires_ms()),
        message: "已保存新的 Token".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        (dir, db)
    }

    fn seed(db: &Db, iid: &str) {
        let platform = iid.split(':').next().unwrap_or("workbuddy");
        repo::upsert_identity(
            db,
            &crate::app::accounts::AccountIdentity {
                iid: iid.into(),
                platform: platform.into(),
                platform_label: "Test".into(),
                account_id: iid.split(':').nth(1).unwrap_or("x").into(),
                name: "测试账号".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    }

    fn seed_credential(db: &Db, iid: &str, cred: &Credential) {
        repo::set_secret(db, iid, &cred.to_bytes().unwrap(), None).unwrap();
    }

    fn stored_credential(db: &Db, iid: &str) -> Credential {
        Credential::parse(&repo::secret_of(db, iid).unwrap().unwrap()).unwrap()
    }

    fn jwt(exp: i64) -> String {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        let payload = URL_SAFE_NO_PAD.encode(format!(r#"{{"exp":{exp}}}"#).as_bytes());
        format!("eyJhbGciOiJub25lIn0.{payload}.sig")
    }

    #[test]
    fn rejects_empty_and_whitespace_pasted_values() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a");
        assert_eq!(
            update_token(&db, "workbuddy:a", "   ", None)
                .unwrap_err()
                .kind,
            ErrorKind::Invalid
        );
        let err = update_token(&db, "workbuddy:a", "abc def ghi jkl", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("空格"), "{}", err.message);
        let err = update_token(&db, "workbuddy:a", "short", None).unwrap_err();
        assert!(err.message.contains("太短"), "{}", err.message);
    }

    #[test]
    fn strips_the_authorization_prefix_users_copy_by_mistake() {
        assert_eq!(
            normalize("Bearer tk_live_1234", "workbuddy").unwrap(),
            "tk_live_1234"
        );
        assert_eq!(
            normalize("Authorization: tk_live_1234", "workbuddy").unwrap(),
            "tk_live_1234"
        );
    }

    #[test]
    fn doubao_cookie_may_contain_spaces_and_newlines() {
        let text = normalize("Cookie: a=1;\r\n b=2 ; c=3", "doubao").unwrap();
        assert_eq!(text, "a=1; b=2 ; c=3");
    }

    #[test]
    fn missing_credential_is_explained_instead_of_written() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a");
        let err = update_token(&db, "workbuddy:a", "tk_live_1234", None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("还没有保存凭据"), "{}", err.message);
    }

    #[test]
    fn keeps_every_other_field_of_the_credential_package() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a");
        let mut cred = Credential {
            token: "old_token_1".into(),
            refresh_token: "rt_live".into(),
            expires_at: "2026-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        cred.put("uid", "u-1");
        seed_credential(&db, "workbuddy:a", &cred);

        let out = update_token(&db, "workbuddy:a", "new_token_2", None).unwrap();
        assert_eq!(out.message, "已保存新的 Token");
        let saved = stored_credential(&db, "workbuddy:a");
        assert_eq!(saved.token, "new_token_2");
        assert_eq!(
            saved.refresh_token, "rt_live",
            "换 Token 不该动 refresh token"
        );
        assert_eq!(saved.meta_str("uid"), Some("u-1"));
        // 新令牌不是 JWT 且没给到期日：保留原来的到期时间，不能清成空
        assert_eq!(saved.expires_ms(), out.expires_at);
        assert!(saved.expires_ms().is_some());
    }

    #[test]
    fn expiry_comes_from_the_new_token_when_it_is_a_jwt() {
        let (_dir, db) = db();
        seed(&db, "qoder:a");
        seed_credential(
            &db,
            "qoder:a",
            &Credential {
                token: "old_token_1".into(),
                ..Default::default()
            },
        );
        let token = jwt(4_102_444_800);
        let out = update_token(&db, "qoder:a", &token, None).unwrap();
        assert_eq!(out.expires_at, Some(4_102_444_800_000));
        assert_eq!(
            stored_credential(&db, "qoder:a").expires_ms(),
            Some(4_102_444_800_000)
        );
    }

    #[test]
    fn explicit_expiry_wins_over_the_token_itself() {
        let (_dir, db) = db();
        seed(&db, "qoder:a");
        seed_credential(
            &db,
            "qoder:a",
            &Credential {
                token: "old_token_1".into(),
                ..Default::default()
            },
        );
        let out =
            update_token(&db, "qoder:a", &jwt(4_102_444_800), Some(1_900_000_000_000)).unwrap();
        assert_eq!(out.expires_at, Some(1_900_000_000_000));
    }

    #[test]
    fn same_token_is_reported_and_not_rewritten() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a");
        seed_credential(
            &db,
            "workbuddy:a",
            &Credential {
                token: "same_token_1".into(),
                expires_at: "2026-05-01T00:00:00Z".into(),
                ..Default::default()
            },
        );
        let out = update_token(&db, "workbuddy:a", "same_token_1", None).unwrap();
        assert!(out.message.contains("一致"), "{}", out.message);
        assert!(out.expires_at.is_some());
    }

    #[test]
    fn updating_clears_the_previous_failure_mark() {
        let (_dir, db) = db();
        seed(&db, "workbuddy:a");
        seed_credential(
            &db,
            "workbuddy:a",
            &Credential {
                token: "old_token_1".into(),
                ..Default::default()
            },
        );
        repo::note_health_fail(&db, "workbuddy:a", "auth_expired", 10).unwrap();
        update_token(&db, "workbuddy:a", "new_token_2", None).unwrap();
        let row = repo::list(&db).unwrap().remove(0);
        assert_eq!(row.last_fail_kind, None, "新令牌后不该还挂着旧的失败原因");
    }
}
