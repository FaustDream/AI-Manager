//! 凭据包：账号库里**唯一**以密文形式存在的东西。
//!
//! 字段名与既有账号记录保持一致——导入的账号把整条记录加密存进来了，切换登录
//! 要读的 `token` / `refresh_token` / `meta` 就在里面。新扫到的账号也写同一套结构，
//! 于是「导入的」和「扫到的」走同一条读写路径，不需要按来源分支。
//!
//! **边界**：`Credential` 只在 `repo::secret_of()` 之后短暂存在，
//! 用于一次切换或一次接口调用；不得挂到 `AccountView` 上、不得进日志。

use crate::app::error::{AppError, ErrorKind, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 刷新接口换回来的新令牌。
///
/// `refresh_token` 用 `Option` 而不是空串表达「平台没下发」：轮换（rotation）型
/// 客户端只在真的换发了新 refresh token 时才给，缺字段时必须保留旧值，否则下一次
/// 刷新就会拿一个被平台作废的 refresh token 去换。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CredentialUpdate {
    pub token: String,
    pub refresh_token: Option<String>,
}

impl std::fmt::Debug for CredentialUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 与 Credential 同一口径：派生 Debug 会让 {:?}（含 unwrap_err 的 panic 消息）
        // 带出明文令牌，这里只暴露长度
        f.debug_struct("CredentialUpdate")
            .field("token", &format!("[redacted:{}]", self.token.len()))
            .field(
                "refresh_token",
                &self
                    .refresh_token
                    .as_ref()
                    .map(|t| format!("[redacted:{}]", t.len())),
            )
            .finish()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Credential {
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub refresh_token: String,
    /// ISO8601；空串表示「不知道」，与存量导入记录同一口径
    #[serde(default)]
    pub expires_at: String,
    /// 平台相关字段，键名：uid / edition / domain / email / phone /
    /// region / device_id / credentials / config / ticket …
    #[serde(default)]
    pub meta: Map<String, Value>,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 手写 Debug：token / meta 里是登录态与账号信息，
        // 派生实现会让任何一次 {:?}（unwrap_err 的 panic 消息也算）带出明文
        f.debug_struct("Credential")
            .field("token", &format!("[redacted:{}]", self.token.len()))
            .field(
                "refresh_token",
                &format!("[redacted:{}]", self.refresh_token.len()),
            )
            .field("expires_at", &self.expires_at)
            .field("meta_keys", &self.meta.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Credential {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        serde_json::from_slice(bytes)
            .map_err(|e| AppError::new(ErrorKind::Invalid, format!("凭据包不是合法 JSON：{e}")))
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(self)?)
    }

    /// refresh_token 顶层与 meta 两处都认。
    pub fn refresh(&self) -> &str {
        if !self.refresh_token.is_empty() {
            return &self.refresh_token;
        }
        self.meta_str("refresh_token").unwrap_or("")
    }

    pub fn expires_ms(&self) -> Option<i64> {
        let text = self.expires_at.trim();
        if text.is_empty() {
            return None;
        }
        crate::app::timeutil::parse_ts(&Value::String(text.to_string()))
    }

    pub fn meta_str(&self, key: &str) -> Option<&str> {
        self.meta.get(key).and_then(|v| v.as_str())
    }

    pub fn meta_json(&self, key: &str) -> Option<&Value> {
        self.meta.get(key).filter(|v| !v.is_null())
    }

    /// 账号自己的 UA（扫描/登录时随凭据一起保存）。
    /// 旧凭据没有这个字段，调用方传平台常量即可，行为不变。
    pub fn user_agent(&self, fallback: &str) -> String {
        self.meta_str("ua")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback)
            .to_string()
    }

    pub fn put(&mut self, key: &str, value: impl Into<Value>) {
        self.meta.insert(key.to_string(), value.into());
    }

    /// 把刷新接口换回的新令牌合并进凭据包。
    ///
    /// 空 token / 缺省（或空）refresh_token 一律视为「平台没给新值」，保持旧字段——
    /// 这是 rotation 客户端合并新令牌的标准写法：拿不到就当没发生，绝不把旧值抹成空。
    pub fn apply_update(&mut self, update: &CredentialUpdate) {
        if !update.token.is_empty() {
            self.token = update.token.clone();
        }
        if let Some(refresh_token) = update.refresh_token.as_deref() {
            let refresh_token = refresh_token.trim();
            if !refresh_token.is_empty() {
                self.refresh_token = refresh_token.to_string();
            }
        }
    }
}

/// unix 毫秒 → ISO8601（UTC）。字段是 ISO，写回时不能变成数字。
pub fn iso_from_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 实际导入进来的记录形状，一个字都不能改
    const V1_ITEM: &str = r#"{
        "platform": "workbuddy",
        "account_id": "cceec57c-ac71-48e0-996c-6df5cc602cf3",
        "name": "凌致",
        "token": "tk_live",
        "refresh_token": "rt_live",
        "expires_at": "2026-11-20T10:00:00+00:00",
        "requires_checkin": true,
        "meta": {"uid": "cceec57c-ac71-48e0-996c-6df5cc602cf3", "domain": "www.workbuddy.cn"}
    }"#;

    #[test]
    fn reads_v1_imported_record() {
        let cred = Credential::parse(V1_ITEM.as_bytes()).unwrap();
        assert_eq!(cred.token, "tk_live");
        assert_eq!(cred.refresh(), "rt_live");
        assert_eq!(
            cred.meta_str("uid"),
            Some("cceec57c-ac71-48e0-996c-6df5cc602cf3")
        );
        assert!(cred.expires_ms().is_some(), "ISO 到期时间必须能解析成 ms");
    }

    #[test]
    fn roundtrip_keeps_every_field() {
        let cred = Credential::parse(V1_ITEM.as_bytes()).unwrap();
        let again = Credential::parse(&cred.to_bytes().unwrap()).unwrap();
        assert_eq!(again.token, cred.token);
        assert_eq!(again.meta, cred.meta);
    }

    #[test]
    fn refresh_falls_back_to_meta() {
        // 有些平台把 refresh 只写在 meta 里，也有两边都写的
        let cred = Credential::parse(br#"{"token":"t","meta":{"refresh_token":"rt"}}"#).unwrap();
        assert_eq!(cred.refresh(), "rt");
    }

    #[test]
    fn empty_expiry_is_unknown_not_epoch() {
        let cred = Credential::parse(br#"{"token":"t","expires_at":""}"#).unwrap();
        assert_eq!(cred.expires_ms(), None);
    }

    #[test]
    fn bad_json_is_an_invalid_error() {
        let err = Credential::parse(b"not json").unwrap_err();
        assert_eq!(err.kind, crate::app::error::ErrorKind::Invalid);
    }

    #[test]
    fn iso_roundtrip_is_utc_seconds() {
        let iso = iso_from_ms(1_700_000_000_000);
        assert_eq!(iso, "2023-11-14T22:13:20Z");
        assert_eq!(
            Credential {
                expires_at: iso,
                ..Default::default()
            }
            .expires_ms(),
            Some(1_700_000_000_000)
        );
    }

    #[test]
    fn put_stores_platform_specific_values() {
        let mut cred = Credential::default();
        cred.put("region", json!("cn"));
        assert_eq!(cred.meta_str("region"), Some("cn"));
    }

    #[test]
    fn user_agent_prefers_saved_value_and_falls_back() {
        let mut cred = Credential::default();
        assert_eq!(cred.user_agent("const"), "const", "旧凭据没有 ua 时用常量");

        cred.put("ua", json!("Mozilla/5.0 Account/1.0"));
        assert_eq!(cred.user_agent("const"), "Mozilla/5.0 Account/1.0");

        cred.put("ua", json!("  "));
        assert_eq!(cred.user_agent("const"), "const", "空白 ua 视为未保存");
    }

    fn base_cred() -> Credential {
        Credential {
            token: "old".into(),
            refresh_token: "rt-old".into(),
            ..Default::default()
        }
    }

    #[test]
    fn empty_update_keeps_every_field() {
        let mut cred = base_cred();
        cred.apply_update(&CredentialUpdate::default());
        assert_eq!(cred.token, "old");
        assert_eq!(cred.refresh_token, "rt-old");
    }

    #[test]
    fn update_replaces_token_and_refresh_token() {
        let mut cred = base_cred();
        cred.apply_update(&CredentialUpdate {
            token: "new".into(),
            refresh_token: Some("rt-new".into()),
        });
        assert_eq!(cred.token, "new");
        assert_eq!(cred.refresh_token, "rt-new");
    }

    #[test]
    fn missing_refresh_token_keeps_the_old_one() {
        let mut cred = base_cred();
        // 平台没下发新 refresh token（None 或空串）都不能清掉旧值，
        // 否则下一次刷新就拿不到可用的 refresh token 了
        cred.apply_update(&CredentialUpdate {
            token: "new".into(),
            refresh_token: None,
        });
        assert_eq!(cred.token, "new");
        assert_eq!(cred.refresh_token, "rt-old");

        cred.apply_update(&CredentialUpdate {
            token: "newer".into(),
            refresh_token: Some("   ".into()),
        });
        assert_eq!(cred.refresh_token, "rt-old", "空白 refresh_token 同样不覆盖");
    }

    #[test]
    fn blank_token_does_not_wipe_the_saved_one() {
        let mut cred = base_cred();
        cred.apply_update(&CredentialUpdate {
            token: String::new(),
            refresh_token: Some("rt-new".into()),
        });
        assert_eq!(cred.token, "old", "空 token 不能把已保存的令牌抹掉");
        assert_eq!(cred.refresh_token, "rt-new");
    }
}
