//! 稳定身份：`family`（国内 bigmodel / 国际 zai）+ `user_key`。
//!
//! 「两条登录是同一个账号」只看这两位：同族且 `user_key` 非空且相等。旧口径把令牌指纹、
//! 整串邮箱、族后缀都混进 account_id，解不开密文时同一个号会落成好几行；这里不再有
//! 指纹回退——识别不出身份的登录由调用方决定不建行。
//!
//! `user_key` 的取值链固定：`zcodejwttoken` JWT 的 user_id / sub（客户端自己的登录令牌，
//! 同一条账号不管从哪个入口登录都是这一套编号）→ `user_info` 的 id / user_id → 访问令牌
//! JWT 的 user_id / sub → 邮箱小写。
//!
//! 算身份要解开客户端加密，不算便宜：算出来后按行缓存在 kv `zcode.identity:v2:<iid>`，
//! 缓存里带账号库密文的指纹，密文换了缓存自动失效。键名带版本号：取值链变了就整体重算，
//! 不让两套口径的缓存混着用。

use crate::app::accounts::credential::Credential;
use crate::app::db::Db;
use crate::app::error::Result;
use crate::app::providers::zcode;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const CACHE_PREFIX: &str = "zcode.identity:v2:";
/// 客户端实际在用的三个登录族；`zai_cn` 是 z.ai 中国区。
const PROVIDERS: [&str; 3] = ["bigmodel", "zai", "zai_cn"];
/// 早期版本解不开密文时留下的占位名，界面据此把那种行标成「旧记录」——新名字绝不能撞上它。
pub const LEGACY_PLACEHOLDER: &str = "ZCode 账号";

fn plain(creds: &Value, key: &str) -> Option<String> {
    creds.get(key)?.as_str().and_then(zcode::decrypt)
}

fn plain_json(creds: &Value, key: &str) -> Value {
    plain(creds, key)
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

/// 客户端声明（或按键位推断）的登录族。
fn active_provider(creds: &Value) -> &'static str {
    if let Some(active) = plain(creds, "oauth:active_provider") {
        if let Some(family) = PROVIDERS.iter().find(|family| **family == active.as_str()) {
            return family;
        }
    }
    PROVIDERS
        .iter()
        .copied()
        .find(|family| creds.get(format!("oauth:{family}:access_token")).is_some())
        .unwrap_or("bigmodel")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Family {
    Bigmodel,
    Zai,
}

impl Family {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bigmodel => "bigmodel",
            Self::Zai => "zai",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "bigmodel" => Some(Self::Bigmodel),
            "zai" => Some(Self::Zai),
            _ => None,
        }
    }

    /// 客户端的三个登录族归成两大家。`zai_cn` 是 z.ai 中国区，和智谱是同一套账号
    /// （实测同一个 uid），归国内族——否则同一个人的国内登录会被后缀拆成两条。
    pub fn of_provider(provider: &str) -> Self {
        if provider == "zai" {
            Self::Zai
        } else {
            Self::Bigmodel
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub family: Family,
    pub user_key: String,
    pub name: String,
    pub email: String,
}

impl Identity {
    /// 归并键：族 + user_key。
    pub fn key(&self) -> String {
        format!("{}:{}", self.family.as_str(), self.user_key)
    }

    pub fn same_account(&self, other: &Identity) -> bool {
        !self.user_key.is_empty() && self.key() == other.key()
    }

    /// 账号库里的 account_id：与存量行同一形态（国际族带 `@zai` 后缀）。
    pub fn account_id(&self) -> String {
        match self.family {
            Family::Zai => format!("{}@zai", self.user_key),
            Family::Bigmodel => self.user_key.clone(),
        }
    }

    pub fn iid(&self) -> String {
        format!("zcode:{}", self.account_id())
    }

    /// 只留身份位：显示名与邮箱不参与比较，也不进缓存。
    pub fn bare(&self) -> Self {
        Self {
            family: self.family,
            user_key: self.user_key.clone(),
            name: String::new(),
            email: String::new(),
        }
    }
}

/// 标识位的取值：非空字符串，或数字（大整数按原样转写，不丢精度）。
fn id_of(value: Option<&Value>) -> Option<String> {
    let text = match value? {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number
            .as_u64()
            .map(|n| n.to_string())
            .or_else(|| number.as_i64().map(|n| n.to_string()))?,
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

fn jwt_id(token: Option<&str>) -> Option<String> {
    let payload = token?.split('.').nth(1)?;
    if payload.is_empty() {
        return None;
    }
    let raw = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&raw).ok()?;
    id_of(claims.get("user_id")).or_else(|| id_of(claims.get("sub")))
}

fn email_of(info: &Value) -> Option<String> {
    info.get("email")
        .and_then(Value::as_str)
        .or_else(|| info.pointer("/rawProfile/email").and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_lowercase)
}

fn display_name_of(info: &Value, user_key: &str) -> String {
    let text = |key: &str| {
        info.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let named = text("displayName")
        .or_else(|| text("username"))
        // 手机号登录的账号，客户端把手机号写成 xxx@phone.local，只留号码
        .or_else(|| email_of(info).map(|email| email.split('@').next().unwrap_or("").to_string()))
        .filter(|name| !name.is_empty());
    match named {
        Some(name) => name,
        // 取不到任何可读的名字时用 user_key 的尾巴区分，避免所有无名账号都叫同一个名字
        None => {
            let chars: Vec<char> = user_key.chars().collect();
            let tail: String = chars[chars.len().saturating_sub(4)..].iter().collect();
            format!("ZCode 用户 {tail}")
        }
    }
}

/// `user_info` 里的用户标识（取值链的第一环）：活动资格激活上报要的就是它。
pub fn user_info_id(creds: &Value) -> Option<String> {
    if !creds.is_object() {
        return None;
    }
    let info = plain_json(
        creds,
        &format!("oauth:{}:user_info", active_provider(creds)),
    );
    id_of(info.get("id")).or_else(|| id_of(info.get("user_id")))
}

/// 解开后的 credentials.json → 稳定身份。识别不出（取值链每一环都空）返回 `None`。
pub fn of_credentials(creds: &Value) -> Option<Identity> {
    if !creds.is_object() {
        return None;
    }
    let provider = active_provider(creds);
    let info = plain_json(creds, &format!("oauth:{provider}:user_info"));
    let email = email_of(&info);
    let user_key = jwt_id(plain(creds, "zcodejwttoken").as_deref())
        .or_else(|| id_of(info.get("id")))
        .or_else(|| id_of(info.get("user_id")))
        .or_else(|| jwt_id(plain(creds, &format!("oauth:{provider}:access_token")).as_deref()))
        .or_else(|| email.clone())
        .filter(|key| !key.is_empty())?;
    let name = display_name_of(&info, &user_key);
    Some(Identity {
        family: Family::of_provider(provider),
        user_key,
        name,
        email: email.unwrap_or_default(),
    })
}

/// account_id 的形态只有三种（`user_key` / `user_key@zai` / 存量的 `user_key@zai_cn`），
/// 按它反推归并键——墓碑是按 account_id 记的，要知道「删掉的是哪个账号」只能从这里反推。
pub fn key_of_account_id(account_id: &str) -> String {
    let lowered = account_id.trim().to_lowercase();
    if let Some(key) = lowered.strip_suffix("@zai") {
        return format!("{}:{key}", Family::Zai.as_str());
    }
    let key = lowered.strip_suffix("@zai_cn").unwrap_or(&lowered);
    format!("{}:{key}", Family::Bigmodel.as_str())
}

pub fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Serialize, Deserialize)]
struct Cached {
    family: String,
    user_key: String,
    fp: String,
}

fn cache_key(iid: &str) -> String {
    format!("{CACHE_PREFIX}{iid}")
}

/// 取值链换版之前的缓存键：换版后没有任何读取方，写新缓存时顺手清掉同一行的旧条目，
/// 不让两套口径的结果一起留在库里。
const LEGACY_CACHE_PREFIX: &str = "zcode.identity:";

/// 把算好的身份连同密文指纹写进缓存。
pub fn remember(db: &Db, iid: &str, secret: &[u8], ident: &Identity) -> Result<()> {
    let cached = Cached {
        family: ident.family.as_str().to_string(),
        user_key: ident.user_key.clone(),
        fp: fingerprint(secret),
    };
    let text = serde_json::to_string(&cached).map_err(|e| {
        crate::app::error::AppError::new(crate::app::error::ErrorKind::Invalid, e.to_string())
    })?;
    db.kv_set(&cache_key(iid), &text)?;
    let _ = db.kv_delete(&format!("{LEGACY_CACHE_PREFIX}{iid}"));
    Ok(())
}

/// 账号库里某一行的身份。缓存命中（指纹一致）就不解密；否则解开密文重算并回写。
/// 返回的身份只含身份位；这一行识别不出登录时为 `None`。
pub fn of_row(db: &Db, iid: &str, secret: &[u8]) -> Result<Option<Identity>> {
    let fp = fingerprint(secret);
    let key = cache_key(iid);
    if let Some(text) = db.kv_get(&key)? {
        if let Ok(cached) = serde_json::from_str::<Cached>(&text) {
            if cached.fp == fp && !cached.user_key.is_empty() {
                if let Some(family) = Family::parse(&cached.family) {
                    return Ok(Some(Identity {
                        family,
                        user_key: cached.user_key,
                        name: String::new(),
                        email: String::new(),
                    }));
                }
            }
        }
    }
    let ident = Credential::parse(secret)
        .ok()
        .and_then(|cred| cred.meta_json("credentials").and_then(of_credentials));
    match ident {
        Some(ident) => {
            remember(db, iid, secret, &ident)?;
            Ok(Some(ident.bare()))
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::accounts::repo;
    use crate::app::db::Db;
    use serde_json::Map;

    /// 客户端格式的 credentials.json（测试用明文值：`decrypt` 对非 `enc:` 值原样放行）。
    fn creds(entries: &[(&str, Value)]) -> Value {
        let mut map = Map::new();
        for (key, value) in entries {
            map.insert((*key).to_string(), value.clone());
        }
        Value::Object(map)
    }

    fn user_info(json: Value) -> Value {
        Value::String(json.to_string())
    }

    /// 账号库里存的凭据包：`meta.credentials` 放 credentials.json 的内容。
    fn secret_of(creds: &Value) -> Vec<u8> {
        let mut credential = Credential::default();
        credential.put("credentials", creds.clone());
        credential.to_bytes().unwrap()
    }

    /// 三段式假 JWT：只保证 payload 段能解出 JSON（身份解析不验签）。
    fn jwt(claims: Value) -> String {
        format!(
            "eyJhbGciOiJub25lIn0.{}.sig",
            URL_SAFE_NO_PAD.encode(claims.to_string())
        )
    }

    /// 客户端登录令牌里没有账号编号时，`user_info` 的 id 才是用来认账号的那一个。
    #[test]
    fn user_info_id_wins_when_the_client_token_has_no_uid() {
        let value = creds(&[
            ("oauth:active_provider", Value::String("bigmodel".into())),
            (
                "oauth:bigmodel:user_info",
                user_info(serde_json::json!({ "id": "12345", "displayName": "慎静" })),
            ),
        ]);
        let ident = of_credentials(&value).unwrap();
        assert_eq!(ident.family, Family::Bigmodel);
        assert_eq!(ident.user_key, "12345");
        assert_eq!(ident.name, "慎静");
        assert_eq!(ident.iid(), "zcode:12345");
    }

    /// UID 以客户端自己的登录令牌（`zcodejwttoken`）为准：同一条账号在 `user_info` 与
    /// 访问令牌里各有一套编号（实测 z.ai 登录的 `user_info` 是 UUID、访问令牌里是另一串
    /// 数字），不同登录入口写出的字段还不一样全，按那两处取值会把同一个号认成两个账号。
    #[test]
    fn client_token_uid_wins_over_user_info_and_access_token() {
        let value = creds(&[
            ("oauth:active_provider", Value::String("zai".into())),
            (
                "oauth:zai:user_info",
                user_info(serde_json::json!({ "user_id": "uuid-1", "id": "other" })),
            ),
            (
                "oauth:zai:access_token",
                Value::String(jwt(serde_json::json!({ "user_id": "from-access" }))),
            ),
            (
                "zcodejwttoken",
                Value::String(jwt(
                    serde_json::json!({ "user_id": "uid-1", "sub": "sub-1" }),
                )),
            ),
        ]);
        assert_eq!(of_credentials(&value).unwrap().user_key, "uid-1");

        // 令牌里只有 sub 时同样以它为准
        let by_sub = creds(&[
            (
                "oauth:bigmodel:user_info",
                user_info(serde_json::json!({ "id": "other" })),
            ),
            (
                "zcodejwttoken",
                Value::String(jwt(serde_json::json!({ "sub": "sub-1" }))),
            ),
        ]);
        assert_eq!(of_credentials(&by_sub).unwrap().user_key, "sub-1");

        // 令牌里没有账号编号（或令牌解不开）：退回 user_info
        let opaque = creds(&[
            (
                "oauth:bigmodel:user_info",
                user_info(serde_json::json!({ "id": "7" })),
            ),
            ("zcodejwttoken", Value::String("not-a-jwt-000000".into())),
        ]);
        assert_eq!(of_credentials(&opaque).unwrap().user_key, "7");
    }

    #[test]
    fn numeric_ids_keep_their_digits() {
        let value = creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "id": 80000000000000001u64 })),
        )]);
        assert_eq!(
            of_credentials(&value).unwrap().user_key,
            "80000000000000001"
        );
    }

    #[test]
    fn falls_back_along_the_fixed_chain() {
        // 没有 id：访问令牌 JWT 的 sub
        let by_access = creds(&[
            (
                "oauth:bigmodel:user_info",
                user_info(serde_json::json!({ "email": "A@B.c" })),
            ),
            (
                "oauth:bigmodel:access_token",
                Value::String(jwt(serde_json::json!({ "sub": "from-access" }))),
            ),
        ]);
        assert_eq!(of_credentials(&by_access).unwrap().user_key, "from-access");

        // 没有 access token 的声明：zcodejwttoken 的 user_id
        let by_jwt = creds(&[(
            "zcodejwttoken",
            Value::String(jwt(serde_json::json!({ "user_id": "from-jwt" }))),
        )]);
        assert_eq!(of_credentials(&by_jwt).unwrap().user_key, "from-jwt");

        // 都没有：邮箱小写
        let by_email = creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "email": " Some.One@Example.com " })),
        )]);
        let ident = of_credentials(&by_email).unwrap();
        assert_eq!(ident.user_key, "some.one@example.com");
        assert_eq!(ident.email, "some.one@example.com");
    }

    /// 指纹行时代的登录（没有任何标识）必须返回 None：调用方据此不建行。
    #[test]
    fn login_without_any_identifier_is_unidentifiable() {
        let value = creds(&[
            ("oauth:active_provider", Value::String("zai".into())),
            (
                "oauth:zai:access_token",
                Value::String("not-even-a-jwt-token-0123456789".into()),
            ),
        ]);
        assert!(of_credentials(&value).is_none());
        assert!(of_credentials(&Value::Array(vec![])).is_none());
    }

    /// `zai_cn` 与智谱是同一套账号：归国内族、account_id 不带后缀，和智谱那一行落在同一个 iid。
    #[test]
    fn zai_cn_login_lands_on_the_bigmodel_family() {
        let zai_cn = creds(&[
            ("oauth:active_provider", Value::String("zai_cn".into())),
            (
                "oauth:zai_cn:user_info",
                user_info(serde_json::json!({ "id": "123" })),
            ),
        ]);
        let ident = of_credentials(&zai_cn).unwrap();
        assert_eq!(ident.family, Family::Bigmodel);
        assert_eq!(ident.iid(), "zcode:123");

        let zai = creds(&[
            ("oauth:active_provider", Value::String("zai".into())),
            (
                "oauth:zai:user_info",
                user_info(serde_json::json!({ "id": "123" })),
            ),
        ]);
        let other = of_credentials(&zai).unwrap();
        assert_eq!(other.iid(), "zcode:123@zai");
        assert!(!ident.same_account(&other), "国际族与国内族是两个账号");
        assert!(
            ident.same_account(&ident.clone().bare()),
            "显示名不参与身份比较"
        );
    }

    /// 族缺省按键位推断，都没有就是智谱。
    #[test]
    fn family_is_inferred_from_token_keys_when_undeclared() {
        let inferred = creds(&[("oauth:zai:access_token", Value::String("t".into()))]);
        assert_eq!(of_credentials(&inferred), None, "没有标识仍然识别不出");
        assert_eq!(active_provider(&inferred), "zai");
        assert_eq!(active_provider(&creds(&[])), "bigmodel");
    }

    #[test]
    fn phone_login_shows_the_number_and_placeholders_never_reuse_the_legacy_name() {
        let phone = creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "email": "13800000000@phone.local" })),
        )]);
        let ident = of_credentials(&phone).unwrap();
        assert_eq!(ident.name, "13800000000");
        assert_eq!(ident.user_key, "13800000000@phone.local");

        let nameless = creds(&[(
            "zcodejwttoken",
            Value::String(jwt(serde_json::json!({ "sub": "123456" }))),
        )]);
        let ident = of_credentials(&nameless).unwrap();
        assert_ne!(ident.name, LEGACY_PLACEHOLDER);
        assert_eq!(ident.name, "ZCode 用户 3456");
    }

    #[test]
    fn account_id_maps_back_to_the_merge_key() {
        assert_eq!(key_of_account_id("123"), "bigmodel:123");
        assert_eq!(key_of_account_id("123@zai"), "zai:123");
        assert_eq!(key_of_account_id("123@zai_cn"), "bigmodel:123");
        assert_eq!(
            key_of_account_id(" Some.One@Example.com "),
            "bigmodel:some.one@example.com"
        );
        // 族由 active_provider 声明；不声明时按键位推断，只有 user_info 推不出国际族
        let ident = of_credentials(&creds(&[
            ("oauth:active_provider", Value::String("zai".into())),
            (
                "oauth:zai:user_info",
                user_info(serde_json::json!({ "id": "123" })),
            ),
        ]))
        .unwrap();
        assert_eq!(key_of_account_id(&ident.account_id()), ident.key());
    }

    #[test]
    fn user_info_id_follows_the_active_provider() {
        let value = creds(&[
            ("oauth:active_provider", Value::String("zai".into())),
            (
                "oauth:bigmodel:user_info",
                user_info(serde_json::json!({ "id": "wrong" })),
            ),
            (
                "oauth:zai:user_info",
                user_info(serde_json::json!({ "user_id": "right" })),
            ),
        ]);
        assert_eq!(user_info_id(&value).as_deref(), Some("right"));
        assert_eq!(user_info_id(&creds(&[])), None);
    }

    fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open_at(&dir.path().join("app.db")).unwrap();
        (dir, db)
    }

    /// 指纹变了缓存就失效：行里换了别的账号的凭据，身份必须跟着变。
    #[test]
    fn row_identity_cache_is_keyed_by_the_secret_fingerprint() {
        let (_dir, db) = db();
        repo::upsert_identity(
            &db,
            &crate::app::accounts::AccountIdentity {
                iid: "zcode:row".into(),
                platform: "zcode".into(),
                account_id: "row".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
        let first = creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "id": "first" })),
        )]);
        repo::set_secret(&db, "zcode:row", &secret_of(&first), None).unwrap();

        let bytes = repo::secret_of(&db, "zcode:row").unwrap().unwrap();
        assert_eq!(
            of_row(&db, "zcode:row", &bytes).unwrap().unwrap().user_key,
            "first"
        );
        assert!(
            db.kv_get(&cache_key("zcode:row")).unwrap().is_some(),
            "算过一次就该落缓存"
        );

        let second = creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "id": "second" })),
        )]);
        repo::set_secret(&db, "zcode:row", &secret_of(&second), None).unwrap();
        let bytes = repo::secret_of(&db, "zcode:row").unwrap().unwrap();
        assert_eq!(
            of_row(&db, "zcode:row", &bytes).unwrap().unwrap().user_key,
            "second"
        );
    }

    /// 缓存命中时不再解析凭据：`remember` 写进去的身份对一段根本不是 JSON 的密文同样成立。
    #[test]
    fn cache_hit_skips_parsing_the_credential() {
        let (_dir, db) = db();
        let ident = of_credentials(&creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "id": "7", "displayName": "慎静" })),
        )]))
        .unwrap();
        remember(&db, "zcode:7", b"not json at all", &ident).unwrap();
        let cached = of_row(&db, "zcode:7", b"not json at all").unwrap().unwrap();
        assert_eq!(cached.user_key, "7");
        assert!(cached.name.is_empty(), "缓存里不存显示名");
        // 密文变了就不再命中，而这段密文解不出身份
        assert!(of_row(&db, "zcode:7", b"still not json").unwrap().is_none());
    }

    /// 取值链换版前的缓存不再被读：这一行重算身份时把旧条目清掉，别的行的不动。
    #[test]
    fn recomputing_a_row_drops_its_legacy_cache_entry() {
        let (_dir, db) = db();
        db.kv_set("zcode.identity:zcode:7", r#"{"family":"bigmodel"}"#)
            .unwrap();
        db.kv_set("zcode.identity:zcode:8", r#"{"family":"bigmodel"}"#)
            .unwrap();
        let ident = of_credentials(&creds(&[(
            "oauth:bigmodel:user_info",
            user_info(serde_json::json!({ "id": "7" })),
        )]))
        .unwrap();
        remember(&db, "zcode:7", b"secret-7", &ident).unwrap();
        assert_eq!(db.kv_get("zcode.identity:zcode:7").unwrap(), None);
        assert!(db.kv_get("zcode.identity:zcode:8").unwrap().is_some());
        assert!(db.kv_get("zcode.identity:v2:zcode:7").unwrap().is_some());
    }

    #[test]
    fn fingerprints_are_stable_and_content_sensitive() {
        assert_eq!(fingerprint(b"abc"), fingerprint(b"abc"));
        assert_ne!(fingerprint(b"abc"), fingerprint(b"abd"));
        assert_eq!(fingerprint(b"abc").len(), 64);
    }
}
