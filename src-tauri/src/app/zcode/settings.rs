//! ZCode 账号库的行为设置：热切换、授权登录走代理。
//!
//! 存 kv `zcode.settings`——几个字段的行为配置，不值得给账号库加列。设置不像 `config.toml`
//! 那样有「唯一配置源」的必要：它只被 ZCode 账号库这一个模块读，跟着账号库一起走。

use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::zcode::types::ZcodeSettings;

const KV_KEY: &str = "zcode.settings";

impl ZcodeSettings {
    /// 生效的代理地址：开关关着就是不用代理，哪怕地址还留着。
    pub fn effective_proxy(&self) -> Option<&str> {
        if !self.auth_proxy_on {
            return None;
        }
        self.auth_proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
    }
}

/// 缺省：都关。读不出来（没存过、手改坏了）也按缺省，不让一份坏配置拖垮账号库。
pub fn get(db: &Db) -> ZcodeSettings {
    db.kv_get(KV_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 校验并保存，返回最终生效的值。地址只要非空就校验（存一个用不了的地址没有意义）；
/// 开关打开时还必须有地址。
pub fn set(db: &Db, input: ZcodeSettings) -> Result<ZcodeSettings> {
    let mut next = input;
    next.auth_proxy_url = match next.auth_proxy_url.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(raw) => Some(validate_proxy_url(raw)?),
    };
    if next.auth_proxy_on && next.auth_proxy_url.is_none() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "开启「授权登录走代理」前请先填写代理地址（http://主机:端口 或 socks5://主机:端口）",
        ));
    }
    let text = serde_json::to_string(&next)
        .map_err(|e| AppError::new(ErrorKind::Invalid, format!("保存 ZCode 设置失败：{e}")))?;
    db.kv_set(KV_KEY, &text)?;
    Ok(next)
}

/// `http://host:port` 或 `socks5://host:port`：必须带端口，不支持账号密码，不带路径。
/// 返回规范化后的地址（小写 scheme、去掉首尾空白）。
pub fn validate_proxy_url(raw: &str) -> Result<String> {
    let text = raw.trim();
    let lowered = text.to_ascii_lowercase();
    let (scheme, rest) = if let Some(rest) = lowered.strip_prefix("http://") {
        ("http", rest)
    } else if let Some(rest) = lowered.strip_prefix("socks5://") {
        ("socks5", rest)
    } else {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "代理地址需以 http:// 或 socks5:// 开头（如 http://127.0.0.1:7890）",
        ));
    };
    if rest.contains('@') {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "代理地址不能带账号密码，请使用免认证的本地代理",
        ));
    }
    if rest.contains('/') || rest.contains('\\') {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "代理地址只写主机和端口，不带路径",
        ));
    }
    let Some((host, port)) = rest.rsplit_once(':') else {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "代理地址必须带端口（如 :7890）",
        ));
    };
    // IPv6 要写成方括号，否则地址里的冒号会和端口分隔符混淆
    let bracketed = host.starts_with('[') && host.ends_with(']') && host.len() > 2;
    if host.is_empty() || (!bracketed && (host.contains(' ') || host.contains(':'))) {
        return Err(AppError::new(ErrorKind::Invalid, "代理主机格式不正确"));
    }
    let number: u32 = port
        .parse()
        .map_err(|_| AppError::new(ErrorKind::Invalid, format!("代理端口「{port}」不是数字")))?;
    if !(1..=65535).contains(&number) {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("代理端口 {number} 超出范围（1-65535）"),
        ));
    }
    Ok(format!("{scheme}://{host}:{number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn defaults_are_off_and_absent() {
        let (_dir, db) = db();
        let settings = get(&db);
        assert!(!settings.hot_switch);
        assert!(!settings.auth_proxy_on);
        assert_eq!(settings.auth_proxy_url, None);
        assert_eq!(settings.effective_proxy(), None);
    }

    #[test]
    fn set_round_trips_and_normalizes_the_url() {
        let (_dir, db) = db();
        let saved = set(
            &db,
            ZcodeSettings {
                hot_switch: true,
                auth_proxy_on: true,
                auth_proxy_url: Some("  SOCKS5://127.0.0.1:1080 ".into()),
            },
        )
        .unwrap();
        assert_eq!(
            saved.auth_proxy_url.as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(get(&db), saved, "读回来必须与保存时的生效值一致");
        assert_eq!(get(&db).effective_proxy(), Some("socks5://127.0.0.1:1080"));

        // 开关关掉后地址还留着，但不生效
        let off = ZcodeSettings {
            auth_proxy_on: false,
            ..saved.clone()
        };
        set(&db, off).unwrap();
        assert_eq!(get(&db).effective_proxy(), None);

        // 空白地址等于清除
        set(
            &db,
            ZcodeSettings {
                auth_proxy_url: Some("   ".into()),
                ..ZcodeSettings::default()
            },
        )
        .unwrap();
        assert_eq!(get(&db).auth_proxy_url, None);
    }

    #[test]
    fn turning_the_proxy_on_requires_a_usable_url() {
        let (_dir, db) = db();
        let err = set(
            &db,
            ZcodeSettings {
                auth_proxy_on: true,
                ..ZcodeSettings::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert!(err.message.contains("先填写代理地址"), "{}", err.message);

        // 开关关着也不收非法地址
        let err = set(
            &db,
            ZcodeSettings {
                auth_proxy_url: Some("ftp://x:1".into()),
                ..ZcodeSettings::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
    }

    #[test]
    fn proxy_url_validation_matches_the_contract() {
        assert_eq!(
            validate_proxy_url("http://127.0.0.1:7890").unwrap(),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            validate_proxy_url("socks5://127.0.0.1:1080").unwrap(),
            "socks5://127.0.0.1:1080"
        );
        assert_eq!(
            validate_proxy_url("http://[::1]:7890").unwrap(),
            "http://[::1]:7890"
        );
        assert_eq!(
            validate_proxy_url("http://proxy.example.com:1").unwrap(),
            "http://proxy.example.com:1"
        );
        assert_eq!(
            validate_proxy_url("http://h:65535").unwrap(),
            "http://h:65535"
        );

        let rejects = [
            ("", "scheme"),
            ("127.0.0.1:7890", "scheme"),
            ("https://127.0.0.1:7890", "scheme"),
            ("http://user:pass@127.0.0.1:7890", "auth"),
            ("http://127.0.0.1:7890/", "path"),
            ("http://127.0.0.1:7890/api", "path"),
            ("http://127.0.0.1", "port"),
            ("http://:7890", "host"),
            ("http://127.0.0.1:0", "range"),
            ("http://127.0.0.1:65536", "range"),
            ("http://127.0.0.1:abc", "numeric"),
            ("http://[::1", "host"),
            ("http://::1:7890", "host"),
        ];
        for (raw, why) in rejects {
            let err = validate_proxy_url(raw).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Invalid, "{raw}（{why}）");
        }
    }

    /// 手改坏的配置不拖垮账号库：按缺省处理。
    #[test]
    fn corrupt_stored_settings_fall_back_to_defaults() {
        let (_dir, db) = db();
        db.kv_set(KV_KEY, "{not json").unwrap();
        assert_eq!(get(&db), ZcodeSettings::default());
    }
}
