//! ZCode 账号库：读当前登录、入库、归并重复行、切换、运行状态。
//!
//! 重复行是这次重写的起因：同一个号在库里落成好几行（扫描建一行、浏览器登录建一行、
//! 解不开密文时又按指纹建一行），各查各的状态。处理原则只有三条：
//!   - **身份为准**：登录能不能认出来、两条登录是不是同一个号，全由 `identity` 回答；
//!   - **只隐藏不删除**：重复行写 kv 影子标记（`zcode.shadow:<iid>` = 规范行），`repo::list`
//!     不再返回它们。行本身一个字段都不动——那是用户的真实凭据，归并错了还能撤回；
//!   - **显式操作优先于自动扫描**：用户亲手添加 / 登录的号要能冲掉墓碑，扫描永远不能。
//!
//! 公开入口都串在一把进程级锁后面：归并要读「库里全部行 + 客户端当前登录」再整体下结论，
//! 两条流程交错着写标记会互相把对方的规范行藏起来。

use crate::app::accounts::credential::Credential;
use crate::app::accounts::{self, repo, view::mask_phone, AccountView};
use crate::app::db::Db;
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::providers::zcode::{self as zcode_provider, ZCodeProvider};
use crate::app::providers::{Provider, ScannedAccount};
use crate::app::timeutil::now_ms;
use crate::app::zcode::identity::{self, Identity};
use crate::app::zcode::settings;
use crate::app::zcode::types::{ZcodeAccountResult, ZcodeState, ZcodeSwitchReport};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

static STORE_LOCK: Mutex<()> = Mutex::new(());

fn store_guard() -> MutexGuard<'static, ()> {
    // 持锁途中 panic 不代表库坏了：锁里没有需要回滚的中间状态
    STORE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 当前登录里的中继密钥：属于「这台机器」而不是某个账号，切换时从当前登录抄给目标。
const RELAY_KEY: &str = "web-remote-control:external-relay:pass_hash";

/// 客户端里当前登录的那一份：扫描产物（含凭据包）+ 解出来的稳定身份。
pub struct Live {
    pub scanned: ScannedAccount,
    pub identity: Option<Identity>,
    raw: Value,
}

impl Live {
    /// 读客户端当前登录；没登录（或没装客户端）返回 `None`。
    pub fn read(provider: &ZCodeProvider) -> Result<Option<Self>> {
        let mut captured: Option<ScannedAccount> = None;
        provider.scan(&mut |scanned| {
            captured = Some(scanned);
            Ok(())
        })?;
        Ok(Self::of_scanned(captured))
    }

    pub fn of_scanned(scanned: Option<ScannedAccount>) -> Option<Self> {
        let scanned = scanned?;
        let credential = Credential::parse(&scanned.secret).ok()?;
        let raw = credential
            .meta_json("credentials")
            .cloned()
            .filter(|value| value.is_object())?;
        let identity = identity::of_credentials(&raw);
        Some(Self {
            scanned,
            identity,
            raw,
        })
    }

    /// credentials.json 的原文（值仍可能是 `enc:` 密文）。
    pub fn raw(&self) -> &Value {
        &self.raw
    }

    /// 给人看的名字：优先稳定身份里的名字，识别不出时退回扫描给的昵称；占位名不算名字。
    fn display_name(&self) -> Option<String> {
        let name = self
            .identity
            .as_ref()
            .map(|ident| ident.name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.scanned.identity.name);
        (name != identity::LEGACY_PLACEHOLDER).then(|| mask_phone(name))
    }
}

/// 扫描到的登录落库的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Absorbed {
    /// 库里没有这个号：新建了一行
    Created(String),
    /// 库里已有同身份的行：回写同步到那一行，iid 不变
    Synced(String),
    /// 没有落库：识别不出身份，或这个号被用户删过
    Skipped,
}

/// 一次归并的结论。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// 参与归并的 ZCode 行数
    pub rows: usize,
    /// 归并后被隐藏的行数
    pub shadowed: usize,
}

/// 账号库里的一行 ZCode，连同解出来的身份。
struct RowInfo {
    iid: String,
    name: String,
    updated_at: i64,
    has_secret: bool,
    shadowed: bool,
    identity: Option<Identity>,
    /// credentials.json 原文；密文解不开时仍然拿得到（比较用），身份才是 `None`
    raw: Option<Value>,
    config: Option<Value>,
}

fn shadow_key(iid: &str) -> String {
    format!("{}{iid}", repo::ZCODE_SHADOW_PREFIX)
}

fn set_shadow(db: &Db, iid: &str, target: &str) -> Result<()> {
    if db.kv_get(&shadow_key(iid))?.as_deref() != Some(target) {
        db.kv_set(&shadow_key(iid), target)?;
    }
    Ok(())
}

/// 撤销某一行的影子标记，让它重新出现在账号列表里（归并的逆操作，只动标记、不动行）。
/// 它不是持久豁免：只要这一行仍与某条规范行同身份，下一次扫描的归并会再次把它隐藏。
pub fn unshadow(db: &Db, iid: &str) -> Result<bool> {
    let _guard = store_guard();
    if repo::identity(db, iid)?.is_none() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "账号不存在，可能已被删除",
        ));
    }
    let existed = db.kv_get(&shadow_key(iid))?.is_some();
    db.kv_delete(&shadow_key(iid))?;
    Ok(existed)
}

/// 墓碑 iid → 归并键（与 `Identity::key` 同一形态）。存量墓碑按旧口径的 account_id 记，
/// 对不上新身份的键不会命中——宁可让一个号复活，也不能误伤同族的另一个号。
fn tombstoned_keys(erased: &HashSet<String>) -> HashSet<String> {
    erased
        .iter()
        .filter_map(|iid| iid.strip_prefix("zcode:"))
        .map(identity::key_of_account_id)
        .collect()
}

/// 用户显式添加 / 登录了这个号：清掉它的墓碑。
fn forget_tombstones(db: &Db, ident: &Identity) -> Result<()> {
    for iid in repo::tombstones(db)? {
        let Some(account_id) = iid.strip_prefix("zcode:") else {
            continue;
        };
        if identity::key_of_account_id(account_id) == ident.key() {
            repo::clear_tombstone(db, &iid)?;
        }
    }
    Ok(())
}

/// 「客户端登录 → 我已登录，刷新凭据」流程的收尾是显式添加：当前登录这个号以前删过也要加回来。
pub fn forget_tombstones_of_live(db: &Db) -> Result<()> {
    let Some(ident) = Live::read(&ZCodeProvider::new())?.and_then(|live| live.identity) else {
        return Ok(());
    };
    forget_tombstones(db, &ident)
}

/// 显式保存了一份 ZCode 登录（浏览器重新授权）：同身份的墓碑到此为止，并刷新身份缓存。
pub fn explicit_save(db: &Db, iid: &str, credential: &Credential) -> Result<()> {
    let Some(ident) = credential
        .meta_json("credentials")
        .and_then(identity::of_credentials)
    else {
        return Ok(());
    };
    forget_tombstones(db, &ident)?;
    identity::remember(db, iid, &credential.to_bytes()?, &ident)
}

/// 把库里的 ZCode 行逐个解出身份。一次只解一行，解不开的行身份留空但原文照留。
fn index_rows(db: &Db) -> Result<Vec<RowInfo>> {
    let hidden = repo::shadowed(db)?;
    let mut out = Vec::new();
    for row in repo::list_all(db)?
        .into_iter()
        .filter(|row| row.platform == "zcode")
    {
        let updated_at = repo::updated_at(db, &row.iid)?.unwrap_or_default();
        let shadowed = hidden.contains(&row.iid);
        let mut identity = None;
        let mut raw = None;
        let mut config = None;
        if row.has_secret {
            // 单行的密文坏了不该拖垮整次归并：这一行按「识别不出」处理
            if let Ok(Some(bytes)) = repo::secret_of(db, &row.iid) {
                identity = identity::of_row(db, &row.iid, &bytes)?;
                if let Ok(credential) = Credential::parse(&bytes) {
                    raw = credential
                        .meta_json("credentials")
                        .cloned()
                        .filter(|value| value.is_object());
                    config = credential
                        .meta_json("config")
                        .cloned()
                        .filter(|value| value.is_object());
                }
            }
        }
        out.push(RowInfo {
            name: row.name,
            iid: row.iid,
            updated_at,
            has_secret: row.has_secret,
            shadowed,
            identity,
            raw,
            config,
        });
    }
    Ok(out)
}

fn latest_of<'a>(rows: impl IntoIterator<Item = &'a RowInfo>) -> Option<&'a RowInfo> {
    rows.into_iter()
        .max_by_key(|row| (row.updated_at, row.iid.clone()))
}

/// 名字是不是「给人认的昵称」：手机号、纯数字 id 与早期占位名都算不上。
fn readable_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name != identity::LEGACY_PLACEHOLDER
        && !name.chars().all(|c| c.is_ascii_digit())
}

/// 一组同身份的行里挑规范行：先看谁与客户端当前登录是同一份，否则取最新且有凭据的那条。
fn pick_canonical<'a>(rows: &[&'a RowInfo], live_raw: Option<&Value>) -> Option<&'a RowInfo> {
    if rows.is_empty() {
        return None;
    }
    if let Some(live) = live_raw {
        let same = rows
            .iter()
            .copied()
            .filter(|row| row.has_secret && row.raw.as_ref() == Some(live));
        if let Some(row) = latest_of(same) {
            return Some(row);
        }
    }
    let with_secret: Vec<&RowInfo> = rows.iter().copied().filter(|row| row.has_secret).collect();
    latest_of(if with_secret.is_empty() {
        rows.iter().copied()
    } else {
        with_secret.iter().copied()
    })
}

fn same_rows<'a>(rows: &'a [RowInfo], ident: &Identity) -> Vec<&'a RowInfo> {
    rows.iter()
        .filter(|row| {
            row.identity
                .as_ref()
                .is_some_and(|other| other.same_account(ident))
        })
        .collect()
}

fn sync_row(
    db: &Db,
    row: &RowInfo,
    scanned: &ScannedAccount,
    ident: &Identity,
    now: i64,
) -> Result<()> {
    let live = Credential::parse(&scanned.secret)?;
    // 登录文件一个字节没变：只刷新身份字段（昵称之类），来源与凭据都保持原样
    let unchanged = row.raw.as_ref() == live.meta_json("credentials")
        && row.config.as_ref() == live.meta_json("config");
    let mut identity = scanned.identity.clone();
    identity.iid = row.iid.clone();
    identity.account_id = ident.account_id();
    if !ident.name.is_empty() {
        identity.name = ident.name.clone();
    }
    let retained = repo::save_scanned(db, &identity, &scanned.secret, now, |local, candidate| {
        unchanged || accounts::scan::keeps_local(local.expires_ms(), candidate.expires_ms(), now)
    })?;
    if !retained {
        identity::remember(db, &row.iid, &scanned.secret, ident)?;
    }
    Ok(())
}

fn create_row(db: &Db, scanned: &ScannedAccount, ident: &Identity, now: i64) -> Result<String> {
    let mut identity = scanned.identity.clone();
    identity.iid = ident.iid();
    identity.account_id = ident.account_id();
    if !ident.name.is_empty() {
        identity.name = ident.name.clone();
    }
    repo::save_scanned(db, &identity, &scanned.secret, now, |_, _| false)?;
    identity::remember(db, &identity.iid, &scanned.secret, ident)?;
    Ok(identity.iid)
}

/// 当前登录可识别时：库里已有同身份的行就回写同步进去（iid 不变），没有才新建。
fn absorb(db: &Db, live: &Live, erased: &HashSet<String>, now: i64) -> Result<Absorbed> {
    let Some(ident) = live.identity.as_ref() else {
        return Ok(Absorbed::Skipped);
    };
    if erased.contains(&ident.iid())
        || erased.contains(&live.scanned.identity.iid)
        || tombstoned_keys(erased).contains(&ident.key())
    {
        return Ok(Absorbed::Skipped);
    }
    let rows = index_rows(db)?;
    match pick_canonical(&same_rows(&rows, ident), Some(live.raw())) {
        Some(row) => {
            sync_row(db, row, &live.scanned, ident, now)?;
            Ok(Absorbed::Synced(row.iid.clone()))
        }
        None => {
            let iid = create_row(db, &live.scanned, ident, now)?;
            Ok(Absorbed::Created(iid))
        }
    }
}

/// 扫描入口：吸收当前登录，随后做一次幂等归并（扫描是触发归并最稳的时机——
/// 每次启动、每次手动扫描都会走到这里）。
pub fn absorb_scanned(
    db: &Db,
    scanned: ScannedAccount,
    erased: &HashSet<String>,
) -> Result<Absorbed> {
    let _guard = store_guard();
    let Some(live) = Live::of_scanned(Some(scanned)) else {
        return Ok(Absorbed::Skipped);
    };
    let absorbed = absorb(db, &live, erased, now_ms())?;
    merge_with(db, Some(&live))?;
    Ok(absorbed)
}

/// 归并的主体（不取锁，供已持锁的入口复用）。
fn merge_with(db: &Db, live: Option<&Live>) -> Result<MergeReport> {
    let rows = index_rows(db)?;
    let report = MergeReport {
        rows: rows.len(),
        ..Default::default()
    };
    if rows.is_empty() {
        return Ok(report);
    }
    let live_raw = live.map(Live::raw);
    let dead = tombstoned_keys(&repo::tombstones(db)?);
    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        if let Some(key) = row.identity.as_ref().map(Identity::key) {
            groups.entry(key).or_default().push(index);
        }
    }

    // 归并之后的隐藏集合：规范行换了人时，旧规范行的标记要撤掉
    let mut hidden_now: HashSet<String> = rows
        .iter()
        .filter(|row| row.shadowed)
        .map(|row| row.iid.clone())
        .collect();
    let mut shadowed = 0usize;
    for members in groups.values() {
        let buried = members.first().is_some_and(|index| {
            rows[*index]
                .identity
                .as_ref()
                .is_some_and(|ident| dead.contains(&ident.key()))
        });
        // 用户删过这个号：已经藏起来的重复行保持隐藏，不能因为规范行没了就顶上来复活它。
        // 升级前就是可见的行不动它——用户删的是另一条重复记录，不是这个号。
        let candidates: Vec<&RowInfo> = members
            .iter()
            .map(|index| &rows[*index])
            .filter(|row| !buried || !row.shadowed)
            .collect();
        let canonical = pick_canonical(&candidates, live_raw);
        // 规范行只按凭据新旧挑，它的名字未必是给人认的那个：同一个号的两条旧记录，
        // 新的那条可能存着手机号、旧的才是昵称。可见行沿用同身份里可读的昵称，
        // 否则归并之后用户熟悉的昵称会跟着重复行一起被藏起来。
        if let Some(keep) = canonical.filter(|keep| !readable_name(&keep.name)) {
            let nicknamed = members
                .iter()
                .map(|index| &rows[*index])
                .find(|row| readable_name(&row.name));
            if let (Some(named), Some(mut current)) = (nicknamed, repo::identity(db, &keep.iid)?) {
                current.name = named.name.clone();
                repo::upsert_identity(db, &current, now_ms())?;
            }
        }
        for index in members {
            let row = &rows[*index];
            if buried && row.shadowed {
                shadowed += 1;
                continue;
            }
            match canonical {
                Some(keep) if keep.iid == row.iid => {
                    if row.shadowed {
                        db.kv_delete(&shadow_key(&row.iid))?;
                    }
                    hidden_now.remove(&row.iid);
                }
                Some(keep) => {
                    set_shadow(db, &row.iid, &keep.iid)?;
                    hidden_now.insert(row.iid.clone());
                    shadowed += 1;
                }
                None => {}
            }
        }
    }

    // 识别不出的旧行只加不减：只有原文与某条可见行完全相同时才归并，拿不准就留着
    let visible: Vec<&RowInfo> = rows
        .iter()
        .filter(|row| row.identity.is_some() && !hidden_now.contains(&row.iid))
        .collect();
    for row in rows.iter().filter(|row| row.identity.is_none()) {
        let Some(raw) = row.raw.as_ref() else {
            continue;
        };
        if let Some(target) = visible
            .iter()
            .find(|other| other.raw.as_ref() == Some(raw) && other.iid != row.iid)
        {
            if !row.shadowed {
                set_shadow(db, &row.iid, &target.iid)?;
                shadowed += 1;
            }
        }
    }
    Ok(MergeReport { shadowed, ..report })
}

/// 归并库里的重复行（幂等）：同一身份只留一条可见，其余写影子标记。
pub fn merge(db: &Db, provider: &ZCodeProvider) -> Result<MergeReport> {
    let _guard = store_guard();
    if !repo::list_all(db)?
        .iter()
        .any(|row| row.platform == "zcode")
    {
        return Ok(MergeReport::default());
    }
    let live = Live::read(provider)?;
    merge_with(db, live.as_ref())
}

/// 账号库里某一行的展示名：别名优先，所以先看带别名的那份列表；被隐藏的行退回原始昵称。
fn display_name_of(db: &Db, iid: &str) -> String {
    repo::list(db)
        .or_else(|_| repo::list_all(db))
        .ok()
        .and_then(|rows| rows.into_iter().find(|row| row.iid == iid))
        .map(|row| row.display_name())
        .unwrap_or_else(|| iid.to_string())
}

/// 保存客户端当前登录到账号库。`name` 给了就顺手设成别名。
pub fn capture(
    db: &Db,
    provider: &ZCodeProvider,
    name: Option<&str>,
) -> Result<ZcodeAccountResult> {
    let _guard = store_guard();
    let missed = |message: &str| -> Result<ZcodeAccountResult> {
        Ok(ZcodeAccountResult {
            ok: false,
            message: message.to_string(),
            iid: None,
            name: None,
            duplicate: false,
        })
    };
    let Some(live) = Live::read(provider)? else {
        return missed("ZCode 客户端里没有登录，请先在客户端里登录一次");
    };
    let Some(ident) = live.identity.clone() else {
        return missed("当前登录识别不出账号（凭据解不开），无法保存");
    };
    // 用户亲手点的保存 = 显式添加：这个号以前删过也要加回来
    forget_tombstones(db, &ident)?;
    let (iid, duplicate) = match absorb(db, &live, &HashSet::new(), now_ms())? {
        Absorbed::Created(iid) => (iid, false),
        Absorbed::Synced(iid) => (iid, true),
        Absorbed::Skipped => return missed("当前登录没有落库"),
    };
    if let Some(alias) = name.map(str::trim).filter(|alias| !alias.is_empty()) {
        repo::set_alias(db, &iid, alias)?;
    }
    merge_with(db, Some(&live))?;
    let shown = display_name_of(db, &iid);
    Ok(ZcodeAccountResult {
        ok: true,
        message: if duplicate {
            format!("已更新 {shown} 的登录凭据")
        } else {
            format!("已添加 {shown}")
        },
        iid: Some(iid),
        name: Some(shown),
        duplicate,
    })
}

/// 把一份新拿到的登录存进账号库（浏览器授权登录）：按身份去重——
/// 库里已有这个号就更新那一行的凭据，绝不因为登录族后缀不同再建一行。
pub fn import_login(
    db: &Db,
    provider: &ZCodeProvider,
    ident: &Identity,
    credential: &Credential,
    expires_at: Option<i64>,
) -> Result<ZcodeAccountResult> {
    let _guard = store_guard();
    forget_tombstones(db, ident)?;
    let plain = credential.to_bytes()?;
    let rows = index_rows(db)?;
    let outcome = match pick_canonical(&same_rows(&rows, ident), None) {
        Some(row) => {
            let mut identity = repo::identity(db, &row.iid)?
                .ok_or_else(|| AppError::new(ErrorKind::Invalid, "账号不存在，可能已被删除"))?;
            if !ident.name.is_empty() && identity.name.trim().is_empty() {
                identity.name = ident.name.clone();
            }
            identity.expires_at = expires_at.or(identity.expires_at);
            let iid = identity.iid.clone();
            accounts::login::save(db, identity, credential, expires_at, &iid)?;
            identity::remember(db, &iid, &plain, ident)?;
            (iid, true)
        }
        None => {
            let outcome = accounts::login::save(
                db,
                crate::app::accounts::AccountIdentity {
                    iid: ident.iid(),
                    platform: "zcode".into(),
                    platform_label: zcode_provider::family_label(ident.family.as_str()).to_string(),
                    account_id: ident.account_id(),
                    name: ident.name.clone(),
                    expires_at,
                    source: "浏览器登录".into(),
                    requires_checkin: false,
                    has_secret: true,
                },
                credential,
                expires_at,
                &ident.name,
            )?;
            identity::remember(db, &outcome.iid, &plain, ident)?;
            (outcome.iid, false)
        }
    };
    let (iid, duplicate) = outcome;
    merge_with(db, Live::read(provider)?.as_ref())?;
    let shown = display_name_of(db, &iid);
    Ok(ZcodeAccountResult {
        ok: true,
        message: if duplicate {
            format!("已更新 {shown} 的登录凭据")
        } else {
            format!("已添加 {shown}")
        },
        iid: Some(iid.clone()),
        name: Some(shown),
        duplicate,
    })
}

fn is_live(live: Option<&Live>, target: &Value, target_ident: Option<&Identity>) -> bool {
    let Some(live) = live else {
        return false;
    };
    match (&live.identity, target_ident) {
        (Some(a), Some(b)) => a.same_account(b),
        _ => live.raw() == target,
    }
}

/// 切换前把当前登录存档：客户端里登着、库里却没有的这个号不能因为一次切换就丢了。
fn preserve_live(db: &Db, live: Option<&Live>) -> Result<Option<String>> {
    let Some(live) = live else {
        return Ok(None);
    };
    let Some(ident) = live.identity.as_ref() else {
        return Ok(None);
    };
    let erased = repo::tombstones(db)?;
    // 用户删过的号不自动存档：存了就等于把删除撤销了
    if tombstoned_keys(&erased).contains(&ident.key()) {
        return Ok(None);
    }
    // 存档失败不拦切换：客户端里那份登录还在，用户随时可以再点「保存当前登录」
    match absorb(db, live, &HashSet::new(), now_ms()) {
        Ok(Absorbed::Created(_)) => Ok(live.display_name()),
        Ok(_) => Ok(None),
        Err(e) => {
            crate::app::log::log(
                crate::app::log::Level::Warn,
                "zcode",
                format!("切换前存档当前登录失败：{}", e.message),
            );
            Ok(None)
        }
    }
}

/// 用一份 credentials.json 覆盖凭据包里的登录。`token` 与扫描同一口径跟 `zcodejwttoken` 对齐：
/// 只改 `credentials` 不改 `token`，库里就会留着一个旧令牌。
fn adopt_credentials(credential: &mut Credential, raw: &Value) {
    credential.put("credentials", raw.clone());
    if let Some(jwt) = raw.get("zcodejwttoken").and_then(Value::as_str) {
        credential.token = jwt.to_string();
    }
}

/// 目标凭据带上当前登录里的中继密钥：它属于这台机器，切换后远程控制不断线。
fn with_relay(target: &Value, live_raw: Option<&Value>) -> Value {
    let Some(relay) = live_raw.and_then(|live| live.get(RELAY_KEY)) else {
        return target.clone();
    };
    let mut out = target.clone();
    if let Some(map) = out.as_object_mut() {
        map.insert(RELAY_KEY.to_string(), relay.clone());
    }
    out
}

fn swap_verified(
    write: impl FnMut() -> Result<()>,
    read: impl FnMut() -> Option<Value>,
    expected: &Value,
) -> std::result::Result<(), Option<AppError>> {
    swap_verified_with(write, read, expected, &std::thread::sleep)
}

/// 退避时长由调用方注入：单测不真等。
fn swap_verified_with(
    mut write: impl FnMut() -> Result<()>,
    mut read: impl FnMut() -> Option<Value>,
    expected: &Value,
    pause: &dyn Fn(Duration),
) -> std::result::Result<(), Option<AppError>> {
    let backoff = |attempt: u32| {
        pause(Duration::from_millis(250 + u64::from(attempt) * 250));
    };
    let mut last_err = None;
    for attempt in 0..3u32 {
        if let Err(e) = write() {
            last_err = Some(e);
            backoff(attempt);
            continue;
        }
        // 写完立刻读到的可能是刚写进页缓存的那份：隔一会儿再读一次，两次都是目标才算换成功
        if read().as_ref() == Some(expected) {
            pause(Duration::from_millis(150));
            if read().as_ref() == Some(expected) {
                return Ok(());
            }
        }
        backoff(attempt);
    }
    Err(last_err)
}

fn relaunch() {
    if let Err(e) = accounts::add::launch_client("zcode") {
        crate::app::log::log(
            crate::app::log::Level::Warn,
            "zcode",
            format!("切换后重新拉起 ZCode 失败：{}", e.message),
        );
    }
}

/// 切换 ZCode 客户端的登录账号。
///
/// 热切换（设置开着且客户端在运行）直接换登录文件、不重启；否则客户端在运行时要先关——
/// 不带 `force` 就报错让用户确认，带了就关、切完再拉起。切换前先把当前登录存档，
/// 切换后把带中继密钥的凭据回填进库。
pub fn switch(
    db: &Db,
    provider: &ZCodeProvider,
    iid: &str,
    force: bool,
) -> Result<ZcodeSwitchReport> {
    let _guard = store_guard();
    let row = repo::identity(db, iid)?
        .filter(|row| row.platform == "zcode")
        .ok_or_else(|| AppError::new(ErrorKind::Invalid, "账号不存在，可能已被删除"))?;
    if !row.has_secret {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "这个账号没有保存凭据，无法切换",
        ));
    }
    let bytes = repo::secret_of(db, iid)?
        .ok_or_else(|| AppError::new(ErrorKind::Invalid, "这个账号没有保存凭据，无法切换"))?;
    let mut credential = Credential::parse(&bytes)?;
    let target = zcode_provider::login_credentials(&credential)?;
    let target_ident = identity::of_credentials(&target);
    let name = display_name_of(db, iid);

    let live = Live::read(provider)?;
    if is_live(live.as_ref(), &target, target_ident.as_ref()) {
        // 客户端这份可能比库里的新（令牌续过）：回写，别让下一次切换用旧令牌
        if let Some(raw) = live.as_ref().map(Live::raw).filter(|raw| *raw != &target) {
            let mut current = credential.clone();
            adopt_credentials(&mut current, raw);
            let plain = current.to_bytes()?;
            repo::set_secret(db, iid, &plain, None)?;
            if let Some(ident) = &target_ident {
                identity::remember(db, iid, &plain, ident)?;
            }
        }
        return Ok(ZcodeSwitchReport {
            switched: false,
            already_active: true,
            name,
            preserved_as: None,
            killed: false,
            hot: false,
            message: "这个账号就是 ZCode 当前登录的账号".to_string(),
        });
    }

    let running = provider.client_running();
    let hot = running && settings::get(db).hot_switch;
    let mut killed = false;
    if running && !hot {
        if !force {
            return Err(AppError::new(
                ErrorKind::ClientRunning,
                "ZCode 客户端正在运行，切换会先关闭它。确认后再点一次，或在设置里开启「热切换」",
            ));
        }
        accounts::add::close_client("zcode")?;
        killed = true;
        // 客户端退出时可能回写过登录文件：关掉以后重读一次再存档
    }
    let live = if killed { Live::read(provider)? } else { live };
    let preserved_as = preserve_live(db, live.as_ref())?;

    let to_write = with_relay(&target, live.as_ref().map(Live::raw));
    let config = credential
        .meta_json("config")
        .cloned()
        .filter(|value| value.is_object());
    let device_mid = credential.meta_str("device_mid").map(str::to_string);
    let arms_uid = credential.meta_str("arms_uid").map(str::to_string);

    if hot {
        let verified = swap_verified(
            || {
                zcode_provider::write_login(
                    provider,
                    &to_write,
                    config.as_ref(),
                    device_mid.as_deref(),
                    arms_uid.as_deref(),
                    false,
                )
            },
            || {
                provider
                    .live_credentials()
                    .filter(|value| value.is_object())
            },
            &to_write,
        );
        if let Err(e) = verified {
            return Err(e.unwrap_or_else(|| {
                AppError::new(
                    ErrorKind::WriteFailed,
                    "热切换没有生效：登录文件写入后被客户端改回，请关闭 ZCode 后重试",
                )
            }));
        }
    } else if let Err(e) = zcode_provider::write_login(
        provider,
        &to_write,
        config.as_ref(),
        device_mid.as_deref(),
        arms_uid.as_deref(),
        true,
    ) {
        // 客户端是为这次切换关的：写失败了也得还给用户一个开着的客户端
        if killed {
            relaunch();
        }
        return Err(e);
    }

    if to_write != target {
        adopt_credentials(&mut credential, &to_write);
        let plain = credential.to_bytes()?;
        repo::set_secret(db, iid, &plain, None)?;
        if let Some(ident) = &target_ident {
            identity::remember(db, iid, &plain, ident)?;
        }
    }
    drop(credential);
    if killed {
        relaunch();
    }
    Ok(ZcodeSwitchReport {
        switched: true,
        already_active: false,
        name: name.clone(),
        preserved_as,
        killed,
        hot,
        message: if hot {
            format!("已热切换到 {name}（ZCode 无需重启）")
        } else {
            format!("ZCode 已切换到 {name}")
        },
    })
}

/// 关闭 ZCode 客户端，返回最新状态。
pub fn kill(db: &Db, provider: &ZCodeProvider) -> Result<ZcodeState> {
    accounts::add::close_client("zcode")?;
    state(db, provider)
}

/// 当前运行状态与登录概况。
pub fn state(db: &Db, provider: &ZCodeProvider) -> Result<ZcodeState> {
    let settings = settings::get(db);
    let running = provider.client_running();
    let live = Live::read(provider)?;
    let mut matched: Option<&RowInfo> = None;
    let mut live_name = None;
    let mut logged_in = false;
    // 行清单要活得比 `matched` 长：它借的是清单里的元素
    let rows;
    if let Some(live) = live.as_ref() {
        logged_in = true;
        live_name = live.display_name();
        if let Some(ident) = live.identity.as_ref() {
            rows = index_rows(db)?;
            matched = latest_of(rows.iter().filter(|row| !row.shadowed).filter(|row| {
                row.identity
                    .as_ref()
                    .is_some_and(|other| other.same_account(ident))
            }));
        }
    }
    Ok(ZcodeState {
        zcode_running: running,
        live_logged_in: logged_in,
        live_in_library: matched.is_some(),
        active_iid: matched.map(|row| row.iid.clone()),
        live_name,
        hot_switch: settings.hot_switch,
        auth_proxy_on: settings.auth_proxy_on,
        auth_proxy_url: settings.auth_proxy_url,
    })
}

/// 登录文件的指纹：长度、修改时间、内容哈希。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveFingerprint {
    pub len: u64,
    pub mtime: Option<i64>,
    pub hash: String,
}

/// 常驻监测每轮采到的样：客户端是否在运行 + 登录文件指纹。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WatchSample {
    pub running: bool,
    pub fingerprint: Option<LiveFingerprint>,
}

pub fn fingerprint_of(path: &Path) -> Option<LiveFingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|delta| delta.as_millis() as i64);
    Some(LiveFingerprint {
        len: meta.len(),
        mtime,
        hash: identity::fingerprint(&bytes),
    })
}

pub fn sample(provider: &ZCodeProvider) -> WatchSample {
    WatchSample {
        running: provider.client_running(),
        fingerprint: fingerprint_of(&provider.credentials_path()),
    }
}

/// 自动任务（额度刷新 / 自动领取）的操作对象：可见、有凭据的 ZCode 行。
/// `iids` 为空或缺省 = 全部；`enabled_only` 给定时轮用（停用只挡自动任务）。
pub fn visible_targets(
    db: &Db,
    iids: Option<&[String]>,
    enabled_only: bool,
) -> Result<Vec<AccountView>> {
    let mut rows: Vec<AccountView> = repo::list(db)?
        .into_iter()
        .filter(|row| row.platform == "zcode" && row.has_secret)
        .collect();
    if let Some(wanted) = iids.filter(|wanted| !wanted.is_empty()) {
        rows.retain(|row| wanted.contains(&row.iid));
    }
    if enabled_only {
        rows.retain(|row| row.enabled);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::accounts::AccountIdentity;
    use crate::app::zcode::identity::Family;
    use crate::app::zcode::types::ZcodeSettings;
    use serde_json::json;

    struct Fixture {
        dir: tempfile::TempDir,
        db: Db,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open_at(&dir.path().join("app.db")).unwrap();
            Self { dir, db }
        }

        /// 客户端目录与账号库都在临时目录里；`alive` 固定「客户端是否在跑」，不碰真实进程表。
        fn provider(&self, alive: bool) -> ZCodeProvider {
            ZCodeProvider::at(self.dir.path().to_path_buf(), None).assume_alive(alive)
        }

        fn live_path(&self) -> std::path::PathBuf {
            self.dir
                .path()
                .join(".zcode")
                .join("v2")
                .join("credentials.json")
        }

        fn write_live(&self, creds: &Value) {
            let path = self.live_path();
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_vec_pretty(creds).unwrap()).unwrap();
        }

        fn live(&self) -> Value {
            serde_json::from_slice(&std::fs::read(self.live_path()).unwrap()).unwrap()
        }

        /// 模拟扫描读到的当前登录。
        fn scanned(&self) -> Option<ScannedAccount> {
            let mut captured = None;
            self.provider(false)
                .scan(&mut |scanned| {
                    captured = Some(scanned);
                    Ok(())
                })
                .unwrap();
            captured
        }

        /// 账号库里 ZCode 行的 iid（`all` = 连被隐藏的重复行一起）。
        fn zcode_iids(&self, all: bool) -> Vec<String> {
            let rows = if all {
                repo::list_all(&self.db)
            } else {
                repo::list(&self.db)
            }
            .unwrap();
            rows.iter()
                .filter(|row| row.platform == "zcode")
                .map(|row| row.iid.clone())
                .collect()
        }

        /// 库里某一行的凭据包。
        fn credential(&self, iid: &str) -> Credential {
            Credential::parse(&repo::secret_of(&self.db, iid).unwrap().unwrap()).unwrap()
        }
    }

    /// 客户端格式的 credentials.json（测试用明文值：`decrypt` 对非 `enc:` 值原样放行）。
    fn creds(provider: &str, uid: &str, token: &str, display: &str) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("oauth:active_provider".into(), json!(provider));
        map.insert("zcodejwttoken".into(), json!(token));
        map.insert(
            format!("oauth:{provider}:access_token"),
            json!(format!("{token}-access")),
        );
        map.insert(
            format!("oauth:{provider}:user_info"),
            json!(json!({ "id": uid, "displayName": display }).to_string()),
        );
        Value::Object(map)
    }

    /// 往账号库里放一行（模拟旧版本扫描 / 浏览器登录留下的行）。
    fn seed(db: &Db, iid: &str, name: &str, creds: &Value, updated_at: i64) {
        let mut credential = Credential {
            token: creds["zcodejwttoken"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            ..Default::default()
        };
        credential.put("credentials", creds.clone());
        repo::save_scanned(
            db,
            &AccountIdentity {
                iid: iid.into(),
                platform: "zcode".into(),
                platform_label: "ZCode".into(),
                account_id: iid.split_once(':').unwrap().1.into(),
                name: name.into(),
                requires_checkin: false,
                has_secret: true,
                ..Default::default()
            },
            &credential.to_bytes().unwrap(),
            updated_at,
            |_, _| false,
        )
        .unwrap();
    }

    fn absorb_now(fx: &Fixture, erased: &HashSet<String>) -> Absorbed {
        let live = Live::of_scanned(fx.scanned()).unwrap();
        absorb(&fx.db, &live, erased, now_ms()).unwrap()
    }

    #[test]
    fn absorb_creates_a_row_then_syncs_into_that_same_row() {
        let fx = Fixture::new();
        fx.write_live(&creds("bigmodel", "7", "tok-a-000000", "慎静"));
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Created("zcode:7".into())
        );
        // 令牌换了还是同一个号：不新建行，只刷新那一行的凭据
        fx.write_live(&creds("bigmodel", "7", "tok-b-000000", "慎静"));
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Synced("zcode:7".into())
        );
        assert_eq!(fx.zcode_iids(true), vec!["zcode:7".to_string()]);
        assert_eq!(
            fx.credential("zcode:7").meta_json("credentials").unwrap()["zcodejwttoken"],
            "tok-b-000000"
        );
        // 登录文件没变：回写同步只刷新身份字段，不重写凭据
        let before = repo::secret_of(&fx.db, "zcode:7").unwrap().unwrap();
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Synced("zcode:7".into())
        );
        assert_eq!(repo::secret_of(&fx.db, "zcode:7").unwrap().unwrap(), before);
    }

    /// 同步口径与存量扫描一致：ZCode 的令牌没有有效期，两端都说不清谁新，以客户端为准。
    #[test]
    fn sync_takes_the_client_copy_when_neither_side_has_an_expiry() {
        let fx = Fixture::new();
        fx.write_live(&creds("bigmodel", "7", "first-token-00000000", "慎静"));
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Created("zcode:7".into())
        );
        fx.write_live(&creds("bigmodel", "7", "second-token-0000000", "慎静"));
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Synced("zcode:7".into())
        );
        assert_eq!(
            fx.credential("zcode:7").meta_json("credentials").unwrap()["zcodejwttoken"],
            "second-token-0000000"
        );
    }

    /// 识别不出身份的登录不再建行：结束「一个匿名登录一个指纹行」。
    #[test]
    fn an_unidentifiable_login_is_not_stored() {
        let fx = Fixture::new();
        fx.write_live(&json!({
            "oauth:active_provider": "bigmodel",
            "oauth:bigmodel:access_token": "opaque-token-without-any-id-0000",
        }));
        assert_eq!(absorb_now(&fx, &HashSet::new()), Absorbed::Skipped);
        assert!(fx.zcode_iids(true).is_empty());
    }

    /// z.ai 中国区与智谱是同一套账号：同一 uid 的登录不能因为后缀不同落成两行。
    #[test]
    fn a_zai_cn_login_syncs_into_the_domestic_row_of_the_same_uid() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:7",
            "旧名",
            &creds("bigmodel", "7", "old-token-0000000", "慎静"),
            1,
        );
        fx.write_live(&creds("zai_cn", "7", "cn-token-00000000", "慎静"));
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Synced("zcode:7".into())
        );
        assert_eq!(fx.zcode_iids(true), vec!["zcode:7".to_string()]);
    }

    /// 国际族与国内族 uid 相同也是两个号。
    #[test]
    fn the_same_uid_in_two_families_stays_two_accounts() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:7",
            "国内",
            &creds("bigmodel", "7", "cn-token-000000000", "国内"),
            1,
        );
        fx.write_live(&creds("zai", "7", "intl-token-00000000", "国际"));
        assert_eq!(
            absorb_now(&fx, &HashSet::new()),
            Absorbed::Created("zcode:7@zai".into())
        );
        let mut iids = fx.zcode_iids(true);
        iids.sort();
        assert_eq!(iids, vec!["zcode:7".to_string(), "zcode:7@zai".to_string()]);
    }

    #[test]
    fn merge_hides_duplicates_keeping_the_row_the_client_is_logged_in_as() {
        let fx = Fixture::new();
        let a = creds("bigmodel", "7", "tok-a-000000", "慎静");
        let b = creds("zai_cn", "7", "tok-b-000000", "慎静");
        seed(&fx.db, "zcode:7", "扫描行", &a, 100);
        seed(&fx.db, "zcode:7@zai_cn", "登录行", &b, 50);
        fx.write_live(&b);

        let report = merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(report.rows, 2);
        assert_eq!(report.shadowed, 1);
        // 与当前登录一致的那条当规范行；另一条只是隐藏，行与凭据都原样保留
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7@zai_cn".to_string()]);
        assert_eq!(fx.zcode_iids(true).len(), 2);
        assert_eq!(
            fx.db
                .kv_get(&format!("{}zcode:7", repo::ZCODE_SHADOW_PREFIX))
                .unwrap()
                .as_deref(),
            Some("zcode:7@zai_cn")
        );
        assert_eq!(
            fx.credential("zcode:7").meta_json("credentials").unwrap()["zcodejwttoken"],
            "tok-a-000000"
        );

        // 幂等：再归并一次不多藏也不少藏
        assert_eq!(merge(&fx.db, &fx.provider(false)).unwrap(), report);

        // 撤销隐藏后它回到列表；但只要仍是重复行，下一次归并会再次隐藏
        assert!(unshadow(&fx.db, "zcode:7").unwrap());
        assert_eq!(fx.zcode_iids(false).len(), 2);
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7@zai_cn".to_string()]);
    }

    /// 规范行按凭据新旧挑，名字未必可读：同身份里有昵称的，可见行沿用昵称，
    /// 否则归并后用户熟悉的昵称会跟着重复行一起被藏起来。
    #[test]
    fn merge_keeps_a_readable_nickname_on_the_visible_row() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:80000000000000001",
            "工作号",
            &creds("bigmodel", "80000000000000001", "tok-old-0000000", "工作号"),
            10,
        );
        seed(
            &fx.db,
            "zcode:00000000@zai_cn",
            "13800000000",
            &creds(
                "bigmodel",
                "80000000000000001",
                "tok-new-0000000",
                "13800000000",
            ),
            20,
        );
        merge(&fx.db, &fx.provider(false)).unwrap();
        let shown = fx.zcode_iids(false);
        assert_eq!(
            shown,
            vec!["zcode:00000000@zai_cn".to_string()],
            "凭据新的那条当规范行"
        );
        // 连被藏起来的行一起读：归并只隐藏，不删行
        let name_of = |iid: &str| {
            repo::list_all(&fx.db)
                .unwrap()
                .into_iter()
                .find(|row| row.iid == iid)
                .map(|row| row.name)
        };
        assert_eq!(name_of("zcode:00000000@zai_cn").as_deref(), Some("工作号"));
        // 被藏起来的那条原样不动；再归并一次不多改也不改回
        assert_eq!(
            name_of("zcode:80000000000000001").as_deref(),
            Some("工作号")
        );
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false), shown);
        assert_eq!(name_of("zcode:00000000@zai_cn").as_deref(), Some("工作号"));

        // 两条都是手机号时无从挑选：保持最新那条的名字
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:7",
            "13800000000",
            &creds("bigmodel", "7", "tok-a-0000000", "13800000000"),
            10,
        );
        seed(
            &fx.db,
            "zcode:7@zai",
            "13800000000",
            &creds("zai", "7", "tok-b-0000000", "13800000000"),
            20,
        );
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false).len(), 2, "族不同是两个号");
        assert_eq!(
            repo::list(&fx.db)
                .unwrap()
                .iter()
                .filter(|row| row.name == "13800000000")
                .count(),
            2
        );
    }

    /// 规范行换了人（客户端改成登另一个号）：旧规范行的标记要撤掉。
    #[test]
    fn merge_moves_the_shadow_when_the_live_login_moves_to_the_other_row() {
        let fx = Fixture::new();
        let a = creds("bigmodel", "7", "tok-a-000000", "慎静");
        let b = creds("bigmodel", "7", "tok-b-000000", "慎静");
        seed(&fx.db, "zcode:7", "扫描行", &a, 100);
        seed(&fx.db, "zcode:7@zai_cn", "登录行", &b, 50);
        fx.write_live(&b);
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7@zai_cn".to_string()]);

        fx.write_live(&a);
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7".to_string()]);
        assert_eq!(
            fx.db
                .kv_get(&format!("{}zcode:7", repo::ZCODE_SHADOW_PREFIX))
                .unwrap(),
            None
        );
    }

    /// 规范行被用户删掉以后，藏着的重复行不能顶上来把它复活。
    #[test]
    fn a_deleted_account_is_not_brought_back_by_its_hidden_duplicate() {
        let fx = Fixture::new();
        let a = creds("bigmodel", "7", "tok-a-000000", "慎静");
        let b = creds("zai_cn", "7", "tok-b-000000", "慎静");
        seed(&fx.db, "zcode:7", "扫描行", &a, 100);
        seed(&fx.db, "zcode:7@zai_cn", "登录行", &b, 50);
        fx.write_live(&b);
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7@zai_cn".to_string()]);

        assert!(repo::delete(&fx.db, "zcode:7@zai_cn").unwrap());
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert!(fx.zcode_iids(false).is_empty(), "删掉的号不能被重复行复活");
        assert_eq!(
            fx.zcode_iids(true),
            vec!["zcode:7".to_string()],
            "重复行本身不删"
        );

        // 用户显式重新添加：墓碑清掉，号回来
        let result = capture(&fx.db, &fx.provider(false), None).unwrap();
        assert!(result.ok, "{}", result.message);
        assert_eq!(
            result.iid.as_deref(),
            Some("zcode:7"),
            "复用的是库里那条重复行"
        );
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7".to_string()]);
    }

    /// 升级前就是可见的行不动：用户删的是另一条重复记录，不是这个号。
    #[test]
    fn a_tombstoned_duplicate_does_not_hide_a_row_that_was_visible_all_along() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:7",
            "扫描行",
            &creds("bigmodel", "7", "tok-a-000000", "慎静"),
            100,
        );
        seed(
            &fx.db,
            "zcode:7@zai_cn",
            "删掉的行",
            &creds("zai_cn", "7", "tok-b-000000", "慎静"),
            50,
        );
        assert!(repo::delete(&fx.db, "zcode:7@zai_cn").unwrap());
        merge(&fx.db, &fx.provider(false)).unwrap();
        assert_eq!(fx.zcode_iids(false), vec!["zcode:7".to_string()]);
    }

    /// 识别不出的旧行不自动隐藏；原文与某条可见行完全相同的才归并。
    #[test]
    fn unidentifiable_rows_are_kept_unless_identical_to_a_visible_row() {
        let fx = Fixture::new();
        // 没有用户标识、也解不出 JWT 的凭据：身份算不出来
        let opaque = json!({
            "oauth:active_provider": "bigmodel",
            "oauth:bigmodel:access_token": "opaque-token-without-any-id-0000",
        });
        seed(&fx.db, "zcode:sealed", "旧记录", &opaque, 100);
        seed(
            &fx.db,
            "zcode:other",
            "另一条旧记录",
            &json!({ "foo": "bar" }),
            90,
        );
        merge(&fx.db, &fx.provider(false)).unwrap();
        let mut kept = fx.zcode_iids(false);
        kept.sort();
        assert_eq!(
            kept,
            vec!["zcode:other".to_string(), "zcode:sealed".to_string()]
        );

        // 同一份原文、但这一行算得出身份（身份缓存还在）：没缓存的那条归并进去
        let ident = Identity {
            family: Family::Bigmodel,
            user_key: "7".into(),
            name: "慎静".into(),
            email: String::new(),
        };
        let sealed = repo::secret_of(&fx.db, "zcode:sealed").unwrap().unwrap();
        identity::remember(&fx.db, "zcode:sealed", &sealed, &ident).unwrap();
        seed(&fx.db, "zcode:legacy", "旧记录", &opaque, 10);
        merge(&fx.db, &fx.provider(false)).unwrap();
        let mut kept = fx.zcode_iids(false);
        kept.sort();
        assert_eq!(
            kept,
            vec!["zcode:other".to_string(), "zcode:sealed".to_string()]
        );
        assert_eq!(
            fx.db
                .kv_get(&format!("{}zcode:legacy", repo::ZCODE_SHADOW_PREFIX))
                .unwrap()
                .as_deref(),
            Some("zcode:sealed")
        );
        assert_eq!(fx.zcode_iids(true).len(), 3, "归并只隐藏，不删行");
    }

    #[test]
    fn scan_respects_tombstones_until_the_user_captures_explicitly() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:7",
            "删掉的号",
            &creds("bigmodel", "7", "tok-a-000000", "慎静"),
            1,
        );
        assert!(repo::delete(&fx.db, "zcode:7").unwrap());
        let erased = repo::tombstones(&fx.db).unwrap();
        fx.write_live(&creds("zai_cn", "7", "tok-b-000000", "慎静"));

        // 同一个号换了登录族再登录：旧口径的墓碑（按 account_id 记）按身份也能命中
        let live = Live::of_scanned(fx.scanned()).unwrap();
        assert_eq!(
            absorb(&fx.db, &live, &erased, now_ms()).unwrap(),
            Absorbed::Skipped
        );
        assert!(
            fx.zcode_iids(true).is_empty(),
            "自动扫描不能把删掉的号收回来"
        );

        let result = capture(&fx.db, &fx.provider(false), Some("工作号")).unwrap();
        assert!(result.ok, "{}", result.message);
        assert!(!result.duplicate);
        assert_eq!(result.iid.as_deref(), Some("zcode:7"));
        assert_eq!(result.name.as_deref(), Some("工作号"), "保存时给的别名生效");
        assert!(repo::tombstones(&fx.db).unwrap().is_empty());

        // 再保存一次：同一身份只更新凭据
        let again = capture(&fx.db, &fx.provider(false), None).unwrap();
        assert!(again.duplicate);
        assert_eq!(fx.zcode_iids(true), vec!["zcode:7".to_string()]);
    }

    #[test]
    fn capture_reports_when_there_is_no_usable_login() {
        let fx = Fixture::new();
        let none = capture(&fx.db, &fx.provider(false), None).unwrap();
        assert!(!none.ok);
        assert_eq!(none.iid, None);

        fx.write_live(
            &json!({ "oauth:bigmodel:access_token": "opaque-token-without-any-id-0000" }),
        );
        let unknown = capture(&fx.db, &fx.provider(false), None).unwrap();
        assert!(!unknown.ok);
        assert!(unknown.message.contains("识别不出"), "{}", unknown.message);
    }

    /// 切换的全部副作用：目标登录写进客户端、当前登录自动存档、中继密钥跟着走并回填进库。
    #[test]
    fn switch_writes_the_target_preserves_the_live_login_and_passes_the_relay_key() {
        let fx = Fixture::new();
        let mut live_a = creds("bigmodel", "a", "tok-a-000000", "甲");
        live_a[RELAY_KEY] = json!("relay-hash");
        let target_b = creds("bigmodel", "b", "tok-b-000000", "乙");
        fx.write_live(&live_a);
        seed(&fx.db, "zcode:b", "乙", &target_b, 10);

        let report = switch(&fx.db, &fx.provider(false), "zcode:b", false).unwrap();
        assert!(report.switched);
        assert!(!report.already_active);
        assert!(!report.killed);
        assert!(!report.hot);
        assert_eq!(
            report.preserved_as.as_deref(),
            Some("甲"),
            "客户端里登着的号先存档"
        );
        assert_eq!(report.name, "乙");

        // 客户端：目标的登录 + 当前登录的中继密钥
        let written = fx.live();
        assert_eq!(written["zcodejwttoken"], "tok-b-000000");
        assert_eq!(written[RELAY_KEY], "relay-hash");
        // 库里：存档出来的甲，加上回填了中继密钥的乙
        let mut iids = fx.zcode_iids(true);
        iids.sort();
        assert_eq!(iids, vec!["zcode:a".to_string(), "zcode:b".to_string()]);
        let back = fx.credential("zcode:b");
        assert_eq!(
            back.meta_json("credentials").unwrap()[RELAY_KEY],
            "relay-hash"
        );
        assert_eq!(back.token, "tok-b-000000");
    }

    #[test]
    fn switch_to_the_live_account_reports_already_active_and_syncs_the_fresher_token() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:a",
            "甲",
            &creds("bigmodel", "a", "tok-old-0000000", "甲"),
            10,
        );
        fx.write_live(&creds("bigmodel", "a", "tok-new-0000000", "甲"));
        let before = std::fs::read(fx.live_path()).unwrap();

        let report = switch(&fx.db, &fx.provider(false), "zcode:a", true).unwrap();
        assert!(!report.switched);
        assert!(report.already_active);
        assert_eq!(report.preserved_as, None);
        assert_eq!(
            std::fs::read(fx.live_path()).unwrap(),
            before,
            "客户端文件不该被重写"
        );
        assert_eq!(
            fx.credential("zcode:a").token,
            "tok-new-0000000",
            "客户端续过的令牌回写进库"
        );
    }

    /// 客户端在运行、没开热切换：不带 force 直接拒绝，客户端文件一个字节不动。
    #[test]
    fn switch_refuses_while_the_client_is_running_unless_forced() {
        let fx = Fixture::new();
        fx.write_live(&creds("bigmodel", "a", "tok-a-000000", "甲"));
        seed(
            &fx.db,
            "zcode:b",
            "乙",
            &creds("bigmodel", "b", "tok-b-000000", "乙"),
            10,
        );
        let before = std::fs::read(fx.live_path()).unwrap();

        let err = switch(&fx.db, &fx.provider(true), "zcode:b", false).unwrap_err();
        assert_eq!(err.kind, ErrorKind::ClientRunning);
        assert_eq!(std::fs::read(fx.live_path()).unwrap(), before);
    }

    /// 热切换：客户端不关，直接换登录文件。
    #[test]
    fn hot_switch_rewrites_the_login_without_restarting_the_client() {
        let fx = Fixture::new();
        settings::set(
            &fx.db,
            ZcodeSettings {
                hot_switch: true,
                ..ZcodeSettings::default()
            },
        )
        .unwrap();
        fx.write_live(&creds("bigmodel", "a", "tok-a-000000", "甲"));
        seed(
            &fx.db,
            "zcode:b",
            "乙",
            &creds("bigmodel", "b", "tok-b-000000", "乙"),
            10,
        );

        let report = switch(&fx.db, &fx.provider(true), "zcode:b", false).unwrap();
        assert!(report.switched);
        assert!(report.hot);
        assert!(!report.killed);
        assert_eq!(fx.live()["zcodejwttoken"], "tok-b-000000");
        assert_eq!(fx.zcode_iids(true).len(), 2, "当前登录同样先存档");
    }

    #[test]
    fn switch_rejects_unknown_or_secretless_rows() {
        let fx = Fixture::new();
        fx.write_live(&creds("bigmodel", "a", "tok-a-000000", "甲"));
        let err = switch(&fx.db, &fx.provider(false), "zcode:nobody", false).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);

        repo::upsert_identity(
            &fx.db,
            &AccountIdentity {
                iid: "zcode:bare".into(),
                platform: "zcode".into(),
                platform_label: "ZCode".into(),
                account_id: "bare".into(),
                name: "没有凭据".into(),
                requires_checkin: false,
                ..Default::default()
            },
            1,
        )
        .unwrap();
        let err = switch(&fx.db, &fx.provider(false), "zcode:bare", false).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Invalid);
        assert_eq!(
            fx.live()["zcodejwttoken"],
            "tok-a-000000",
            "失败路径不碰客户端文件"
        );
    }

    /// 热切换的校验：写完读两次都是目标才算数；被客户端改回去就判失败。
    #[test]
    fn swap_verification_rejects_a_write_that_the_client_puts_back() {
        let target = json!({ "zcodejwttoken": "tok-target-000000" });
        let old = json!({ "zcodejwttoken": "tok-old-00000000" });
        let pauses = std::cell::Cell::new(0usize);
        let pause = |_: Duration| pauses.set(pauses.get() + 1);

        // 写成功，但客户端随后把旧登录写回
        let mut writes = 0;
        let outcome = swap_verified_with(
            || {
                writes += 1;
                Ok(())
            },
            || Some(old.clone()),
            &target,
            &pause,
        );
        assert!(outcome.is_err());
        assert_eq!(writes, 3, "退避三次都写不进去才放弃");

        // 写本身失败：错误原样上抛
        let outcome = swap_verified_with(
            || Err(AppError::new(ErrorKind::WriteFailed, "磁盘只读")),
            || Some(target.clone()),
            &target,
            &pause,
        );
        assert_eq!(
            outcome.unwrap_err().map(|e| e.kind),
            Some(ErrorKind::WriteFailed)
        );

        // 两次读都是目标才算成功
        let mut reads = 0;
        let outcome = swap_verified_with(
            || Ok(()),
            || {
                reads += 1;
                Some(target.clone())
            },
            &target,
            &pause,
        );
        assert!(outcome.is_ok(), "两读一致应成功：{outcome:?}");
        assert_eq!(reads, 2);
    }

    #[test]
    fn state_reports_the_client_the_live_login_and_its_library_row() {
        let fx = Fixture::new();
        let idle = state(&fx.db, &fx.provider(false)).unwrap();
        assert!(!idle.zcode_running);
        assert!(!idle.live_logged_in);
        assert_eq!(idle.active_iid, None);

        // 昵称本身就是手机号：状态里的名字要脱敏
        fx.write_live(&creds("bigmodel", "a", "tok-a-000000", "13800000000"));
        let unsaved = state(&fx.db, &fx.provider(true)).unwrap();
        assert!(unsaved.zcode_running);
        assert!(unsaved.live_logged_in);
        assert!(!unsaved.live_in_library, "登录了但没保存");
        assert_eq!(unsaved.active_iid, None);
        assert_eq!(unsaved.live_name.as_deref(), Some("138****0000"));

        capture(&fx.db, &fx.provider(false), None).unwrap();
        let saved = state(&fx.db, &fx.provider(true)).unwrap();
        assert!(saved.live_in_library);
        assert_eq!(saved.active_iid.as_deref(), Some("zcode:a"));
        assert!(!saved.hot_switch && !saved.auth_proxy_on);
    }

    #[test]
    fn the_login_fingerprint_follows_the_file() {
        let fx = Fixture::new();
        assert_eq!(fingerprint_of(&fx.live_path()), None);
        fx.write_live(&creds("bigmodel", "a", "tok-a-000000", "甲"));
        let first = fingerprint_of(&fx.live_path()).unwrap();
        assert_eq!(first.len, std::fs::metadata(fx.live_path()).unwrap().len());
        assert_eq!(
            fingerprint_of(&fx.live_path()),
            Some(first.clone()),
            "文件没变指纹不变"
        );

        fx.write_live(&creds("bigmodel", "a", "tok-b-000000", "甲"));
        let second = fingerprint_of(&fx.live_path()).unwrap();
        assert_ne!(first, second);

        let sample = sample(&fx.provider(false));
        assert!(!sample.running);
        assert_eq!(sample.fingerprint, Some(second));
    }

    /// 浏览器授权登录拿到的凭据：库里已有这个号就更新那一行，不按登录族后缀再建一行。
    #[test]
    fn import_login_updates_the_existing_row_of_the_same_account() {
        let fx = Fixture::new();
        seed(
            &fx.db,
            "zcode:7@zai_cn",
            "旧名",
            &creds("zai_cn", "7", "tok-old-0000000", "旧名"),
            10,
        );
        let ident = Identity {
            family: Family::Bigmodel,
            user_key: "7".into(),
            name: "慎静".into(),
            email: "shen@example.com".into(),
        };
        let mut credential = Credential {
            token: "tok-new-0000000".into(),
            ..Default::default()
        };
        credential.put(
            "credentials",
            creds("bigmodel", "7", "tok-new-0000000", "慎静"),
        );

        let result = import_login(
            &fx.db,
            &fx.provider(false),
            &ident,
            &credential,
            Some(4_102_444_800_000),
        )
        .unwrap();
        assert!(result.ok && result.duplicate);
        assert_eq!(
            result.iid.as_deref(),
            Some("zcode:7@zai_cn"),
            "沿用已有的 iid"
        );
        assert_eq!(fx.zcode_iids(true), vec!["zcode:7@zai_cn".to_string()]);
        assert_eq!(fx.credential("zcode:7@zai_cn").token, "tok-new-0000000");
        assert!(repo::identity(&fx.db, "zcode:7@zai_cn")
            .unwrap()
            .unwrap()
            .expires_at
            .is_some());
        assert!(!fx.live_path().exists(), "授权登录不改动客户端当前登录");

        // 库里没有的号才新建
        let fresh = Identity {
            family: Family::Zai,
            user_key: "9".into(),
            name: "国际".into(),
            email: String::new(),
        };
        let result = import_login(&fx.db, &fx.provider(false), &fresh, &credential, None).unwrap();
        assert!(!result.duplicate);
        assert_eq!(result.iid.as_deref(), Some("zcode:9@zai"));
    }

    #[test]
    fn visible_targets_follow_the_visible_rows_and_the_given_filter() {
        let fx = Fixture::new();
        for iid in ["zcode:a", "zcode:b", "zcode:c"] {
            seed(&fx.db, iid, iid, &json!({ "foo": "bar" }), 1);
        }
        repo::set_enabled(&fx.db, "zcode:c", false).unwrap();
        repo::upsert_identity(
            &fx.db,
            &AccountIdentity {
                iid: "qoder:z".into(),
                platform: "qoder".into(),
                platform_label: "Qoder".into(),
                account_id: "z".into(),
                name: "别的平台".into(),
                requires_checkin: true,
                has_secret: true,
                ..Default::default()
            },
            1,
        )
        .unwrap();

        let all = visible_targets(&fx.db, None, false).unwrap();
        assert_eq!(all.len(), 3, "只看 ZCode 行");
        assert_eq!(
            visible_targets(&fx.db, Some(&[]), true).unwrap().len(),
            2,
            "空数组等同全部"
        );
        let picked = visible_targets(
            &fx.db,
            Some(&["zcode:c".into(), "zcode:none".into()]),
            false,
        )
        .unwrap();
        assert_eq!(
            picked
                .iter()
                .map(|row| row.iid.as_str())
                .collect::<Vec<_>>(),
            vec!["zcode:c"]
        );
    }

    /// 授权登录入口（详情页「重新授权」走的那条）拿到同一账号的新凭据：库里已有这个号就
    /// 更新原行。老记录的 iid 是早期按另一种标识拼出来的，按 iid 查库查不到，不能当成新账号。
    #[test]
    fn browser_login_updates_the_original_row_of_the_same_account() {
        let fx = Fixture::new();
        let mut legacy = serde_json::Map::new();
        legacy.insert("oauth:active_provider".into(), json!("zai"));
        legacy.insert("zcodejwttoken".into(), json!("tok-old-0000000"));
        legacy.insert("oauth:zai:access_token".into(), json!("old-access"));
        legacy.insert(
            "oauth:zai:user_info".into(),
            json!(json!({ "user_id": "u-7", "email": "7@example.com" }).to_string()),
        );
        seed(
            &fx.db,
            "zcode:10000001@zai",
            "国际号",
            &Value::Object(legacy),
            10,
        );

        // `zcode_credential` 打出来的凭据包：user_info 来自登录回包的 user
        let mut fresh = serde_json::Map::new();
        fresh.insert("oauth:active_provider".into(), json!("zai"));
        fresh.insert("zcodejwttoken".into(), json!("tok-new-0000000"));
        fresh.insert("oauth:zai:access_token".into(), json!("new-access"));
        fresh.insert(
            "oauth:zai:user_info".into(),
            json!(json!({ "user_id": "u-7", "id": "u-7" }).to_string()),
        );
        let mut credential = Credential {
            token: "tok-new-0000000".into(),
            ..Default::default()
        };
        credential.put("credentials", Value::Object(fresh));

        let outcome = crate::app::accounts::login::store_zcode_login(
            &fx.db,
            &fx.provider(false),
            &credential,
            None,
            "10000001@zai",
            "ZCode z.ai",
            "国际号",
        )
        .unwrap();
        assert_eq!(outcome.iid, "zcode:10000001@zai", "沿用库里这一行的 iid");
        assert_eq!(
            fx.zcode_iids(true),
            vec!["zcode:10000001@zai".to_string()],
            "同一个号不能多出一行"
        );
        assert_eq!(fx.credential("zcode:10000001@zai").token, "tok-new-0000000");
    }
}
