//! 各平台账号扫描与登录态写回。一家一个文件，扫描产物统一是 `ScannedAccount`。
//!
//! 共同约定（三条都是真金白银换来的）：
//!   - 找不到客户端目录 = 返回 `Ok(0)`，**不是错误**（没装就该没账号）
//!   - `source` 只留文件名，绝不落绝对路径（里面有 Windows 用户名）
//!   - 凭据走回调立刻入库，**不收集成集合**：内存里同时存在的明文 token 永远只有一个
//!
//! P0 曾在 `app/mod.rs` 定过一个 `Provider::scan(&self, ctx) -> Vec<Account>` 的签名，
//! P2 实现时确认它不可用——`Account` 按契约 17 不含 token，返回 `Vec<Account>`
//! 就带不出凭据；改成 `Vec<ScannedAccount>` 又会把全部明文攒在内存里。
//! 所以扫描改成回调式，签名在这里重定；`status` / `checkin` 留给 P3 在同一个模块里定。

use crate::app::accounts::credential::{Credential, CredentialUpdate};
use crate::app::accounts::{is_intl_account, AccountIdentity};
use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::net::Http;
use crate::types::{ActionResult, CreditSnapshot, CredentialShape, StatusResult};
use async_trait::async_trait;

pub mod codebuddy;
pub mod doubao;
pub mod hints;
pub mod ima;
pub mod qoder;
pub mod trae;
pub mod workbuddy;
pub mod zclaim;
pub mod zcode;

pub use doubao::DoubaoProvider;
pub use ima::ImaProvider;
pub use qoder::QoderProvider;
pub use trae::TraeProvider;
pub use workbuddy::WorkBuddyProvider;
pub use zcode::ZCodeProvider;

#[derive(Debug)]
/// 切换登录的结果。`backup` 是写前备份的位置，界面要能告诉用户「后悔了去哪找」。
pub struct SwitchOutcome {
    pub message: String,
}

/// 扫描产物：身份信息 + 已序列化的凭据包。
/// **凭据必须在回调里立刻加密入库**，不要收集成集合。
pub struct ScannedAccount {
    pub identity: AccountIdentity,
    pub secret: Vec<u8>,
}

impl ScannedAccount {
    pub fn new(identity: AccountIdentity, credential: &Credential) -> Result<Self> {
        Ok(Self {
            identity,
            secret: credential.to_bytes()?,
        })
    }
}

/// 扫描回调。用 `&mut dyn` 而不是泛型：`scan_all` 要能遍历一个异构 Provider 列表。
pub type Sink<'a> = dyn FnMut(ScannedAccount) -> Result<()> + 'a;

#[async_trait]
pub trait Provider: Send + Sync {
    /// 新平台适配指南（三段式，按需覆盖）：
    /// 1. **必实现**：`platform` / `label` / `scan` / `current_id` —— 没有默认实现；
    /// 2. **签到与积分**（`requires_checkin` / `live_credit` / `cooldown_hours` /
    ///    `status` / `credits` / `checkin`）：有默认「不支持」，按平台玩法覆盖；
    /// 3. **猫猫旅行**（`travel_*`）：WorkBuddy 国内版专属，其余平台保持默认即可。
    /// 实现不了的接口保持默认「Unsupported」，调用方按 `ErrorKind::Unsupported` 降级，
    /// 不要 panic 或返回假数据。
    ///
    /// 平台键，与 `accounts.platform` 一致
    fn platform(&self) -> &'static str;
    fn label(&self) -> &'static str;
    /// 扫描并逐个交出账号，返回条数。缺客户端返回 0。
    fn scan(&self, sink: &mut Sink<'_>) -> Result<usize>;
    /// 客户端**当前**登录的 account_id；读不到返回 None（客户端没装/没登录）。
    fn current_id(&self) -> Option<String>;

    /// 本平台凭据的形态与口径。**静态声明，不做 I/O**，必填。
    ///
    /// 各平台的登录态不是一回事（档案包 / 粘贴 Cookie / 设备绑定只读 / 短期令牌），
    /// 由各家自己回答，`accounts::login_state` 据此算结论，界面只渲染。
    /// 不给默认实现：新平台必须显式想清楚自己的凭据是什么，别继承一个错的口径。
    fn credential_shape(&self) -> CredentialShape;

    fn keep_local_credential(&self, local: &Credential, scanned: &Credential, now: i64) -> bool {
        crate::app::accounts::scan::keeps_local(local.expires_ms(), scanned.expires_ms(), now)
    }

    fn save_login_profile(&self) -> Result<()> {
        Ok(())
    }

    /// 有没有可重扫的**本地登录态**。
    ///
    /// 「客户端没装」和「平台根本没这个入口」是两件事：前者重扫一次还能扫到，
    /// 后者重扫一万次也不会有结果（豆包的 Cookie 在 Chromium 加密库里，不解析）。
    /// 刷新凭据据此给出正确结论，而不是笼统地说「已是最新」。
    fn scannable(&self) -> bool {
        true
    }

    /// 保存的凭据本身就能换发新令牌（而不是靠重扫客户端）。
    ///
    /// 目前只有 ima：它的 refresh token 可以直接换 access token，且不需要客户端在场。
    /// 为真时刷新流程会直接拿库里的凭据问平台并写回，不再重扫客户端。
    fn refreshes_credential(&self) -> bool {
        false
    }

    /// 没得重扫时给用户的一句话（下一步该做什么）。文案留在平台适配器里，
    /// 业务层不出现平台特有的说法。
    fn refresh_unsupported(&self) -> String {
        format!(
            "{} 没有可重扫的客户端登录态，刷新不了；请在客户端里重新登录后点「刷新账号状态」",
            self.label()
        )
    }

    // ---- 以下是 P3 加的接口：默认实现一律「不支持」，各家按需覆盖 ----
    /// 平台本身有没有签到玩法。WorkBuddy 国际版与 ZCode 都没有，只查积分。
    fn requires_checkin(&self) -> bool {
        true
    }
    /// 平台自己会返回「发放批次」（Trae / WorkBuddy）。这类平台**不写台账**（契约 5）。
    fn live_credit(&self) -> bool {
        false
    }
    /// 契约 4 的冷却口径：`0` = 自然日（次日 0 点可签），`24` = 上次签到 + 24h（Qoder）。
    /// 活动制平台的下次可签时刻由接口下发，这个值只做接口没给时的本地推算兜底。
    fn cooldown_hours(&self) -> u32 {
        0
    }
    /// 定时积分刷新对该平台的**最小间隔**（分钟）。`0` = 跟随全局「积分刷新」任务。
    ///
    /// 只约束定时轮询，不约束用户手动点「刷新积分」：用户要看最新数字时，等 30 分钟
    /// 是不可接受的；而定时轮询的节奏由接口性质决定——余额接口可以 5 分钟一问，
    /// 活动面板接口（一次返回整块任务/奖励）问这么勤只会招风控。
    fn credits_min_interval_minutes(&self) -> u64 {
        0
    }
    /// 界面上的节奏说明（为什么是这个间隔）。空 = 跟随全局，不需要额外解释。
    fn credits_interval_note(&self) -> &'static str {
        ""
    }
    /// 查签到状态。会顺带读余额。
    async fn status(&self, _cred: &Credential, _http: &dyn Http) -> Result<StatusResult> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持查询签到状态", self.label()),
        ))
    }
    /// 只查积分，**不碰签到状态**（高频刷新走这条，避免无意义地打签到接口）。
    async fn credits(&self, _cred: &Credential, _http: &dyn Http) -> Result<CreditSnapshot> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持查询积分", self.label()),
        ))
    }
    /// 查积分，同时把「刷新接口换到的新令牌」交回调用方写库。
    ///
    /// 默认实现没有新令牌（`None`）：绝大多数平台要么靠重扫客户端更新凭据，
    /// 要么根本不换发令牌。只有 `refreshes_credential()` 为真的平台才覆盖它。
    async fn credits_with_update(
        &self,
        cred: &Credential,
        http: &dyn Http,
    ) -> Result<(CreditSnapshot, Option<CredentialUpdate>)> {
        Ok((self.credits(cred, http).await?, None))
    }
    /// 真正调用签到接口。调用方负责幂等（当日去重表）。
    async fn checkin(&self, _cred: &Credential, _http: &dyn Http) -> Result<ActionResult> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持签到", self.label()),
        ))
    }

    /// 平台奖励积分明细（WorkBuddy 个人中心的「套餐与积分」）。默认不支持。
    /// 放在 trait 里是为了让通用层不再直接 new 某个具体 Provider。
    async fn credit_rewards(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
    ) -> Result<crate::app::providers::workbuddy::RewardCredits> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持奖励积分明细", self.label()),
        ))
    }

    /// 可领取的活动套餐（ZCode）。默认不支持，其他平台不需要实现。
    async fn claim_plans(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
    ) -> Result<Vec<crate::app::providers::zclaim::ClaimPlan>> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 没有可领取的活动套餐", self.label()),
        ))
    }

    /// 领取一个活动套餐（ZCode）。默认不支持。
    async fn claim_plan(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
        _plan_id: &str,
    ) -> Result<crate::app::providers::zclaim::ClaimOutcome> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持领取活动套餐", self.label()),
        ))
    }

    // ---- 猫猫旅行（WorkBuddy 国内版专属；其他平台保持「不支持」）----
    /// 平台是否有猫猫旅行玩法。默认没有，平台适配器按需覆盖。
    fn travel_supported(&self) -> bool {
        false
    }
    async fn travel_status(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
    ) -> Result<crate::app::activity::TravelStatus> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持猫猫旅行", self.label()),
        ))
    }
    async fn travel_config(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
    ) -> Result<crate::app::activity::TravelConfig> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持猫猫旅行", self.label()),
        ))
    }
    async fn travel_records(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
    ) -> Result<Vec<crate::app::activity::TravelRecord>> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持猫猫旅行", self.label()),
        ))
    }
    async fn travel_claim(&self, _cred: &Credential, _http: &dyn Http) -> Result<ActionResult> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持猫猫旅行", self.label()),
        ))
    }
    async fn travel_depart(
        &self,
        _cred: &Credential,
        _http: &dyn Http,
        _location_id: i64,
    ) -> Result<ActionResult> {
        Err(AppError::new(
            ErrorKind::Unsupported,
            format!("{} 暂不支持猫猫旅行", self.label()),
        ))
    }
}

/// 平台登记表（架构评审 C4）：**客户端平台键** → Provider 构造，全库唯一分支点。
/// `all` / `for_iid` / `for_platform` 共用；新增平台只改这一处，三边不会再漂移。
fn make(client_key: &str) -> Option<Box<dyn Provider>> {
    match client_key {
        "qoder" => Some(Box::new(QoderProvider::new(false))),
        "qoder_intl" => Some(Box::new(QoderProvider::new(true))),
        "workbuddy" => Some(Box::new(WorkBuddyProvider::new(false))),
        "workbuddy_intl" => Some(Box::new(WorkBuddyProvider::new(true))),
        "zcode" => Some(Box::new(ZCodeProvider::new())),
        "trae" => Some(Box::new(TraeProvider::new())),
        // 豆包没有可读的本地登录态：账号靠「粘贴 Cookie」添加（accounts::cookie），
        // 扫描恒为 0。列在这里是为了让「刷新积分」能找到实现（豆包不签到）。
        "doubao" => Some(Box::new(DoubaoProvider::new())),
        "ima" => Some(Box::new(ImaProvider::new())),
        _ => None,
    }
}

/// 全部 Provider。顺序 = 扫描顺序 = 新账号首次入表时的排序。
pub fn all() -> Vec<Box<dyn Provider>> {
    [
        "qoder",
        "qoder_intl",
        "workbuddy",
        "workbuddy_intl",
        "zcode",
        "trae",
        "doubao",
        "ima",
    ]
    .iter()
    .filter_map(|key| make(key))
    .collect()
}

/// 按 iid 的平台前缀找回对应 Provider（只读用途：判断「是不是当前账号」等）。
/// WorkBuddy 两版共用 `workbuddy` 前缀，先经 `client_key_of` 换算再查登记表。
pub fn for_iid(iid: &str) -> Option<Box<dyn Provider>> {
    platform_of(iid)?;
    make(client_key_of(iid))
}

/// 按**客户端平台键**找回 Provider（`accounts::add` 用的是这套键：
/// `workbuddy` / `workbuddy_intl` 分开）。
pub fn for_platform(platform: &str) -> Option<Box<dyn Provider>> {
    make(platform)
}

/// iid 的平台前缀。
pub fn platform_of(iid: &str) -> Option<&str> {
    iid.split(':').next().filter(|s| !s.is_empty())
}

/// iid → **客户端**平台键（`accounts::add` 的 `process_names` / `client_exe` 用同一套键）。
///
/// 和 `platform_of` 的区别只有 WorkBuddy：两个版本共用 `workbuddy` 前缀，靠账号 id 的
/// `@intl` 后缀区分。直接拿前缀去关/启客户端会落到国内版——关错版本、启动错版本。
pub fn client_key_of(iid: &str) -> &str {
    match platform_of(iid) {
        Some("workbuddy") if is_intl_account(iid) => "workbuddy_intl",
        Some(key) => key,
        None => "",
    }
}

/// **切换登录的统一入口**：按平台分发到各自的实现。
/// 一家一个函数，不做巨型 match——每家的写入面差异太大（信封 / 档案包 / 整份 JSON）。
///
/// 对外承诺的范围（只对 WorkBuddy 含 CodeBuddy 系、ZCode 开放）由 `app::features`
/// 从能力表裁出，调用方 `accounts::switch` 在关客户端之前就会拒绝范围外的平台；
/// 这里的分支保留是为了适配器仍能通过编译期检查与单测覆盖。
pub fn switch(
    iid: &str,
    account_id: &str,
    name: &str,
    cred: &crate::app::accounts::credential::Credential,
) -> Result<SwitchOutcome> {
    match platform_of(iid) {
        Some("qoder") => qoder::switch_to(&QoderProvider::new(false), account_id, name, cred),
        Some("qoder_intl") => qoder::switch_to(&QoderProvider::new(true), account_id, name, cred),
        Some("workbuddy") => workbuddy::switch_to(
            &WorkBuddyProvider::new(is_intl_account(iid)),
            account_id,
            name,
        ),
        Some("zcode") => zcode::switch_to(&ZCodeProvider::new(), account_id, name, cred),
        Some("trae") => Err(crate::app::error::AppError::new(
            ErrorKind::Unsupported,
            "Trae 的登录态是设备绑定的加密格式，无法安全写回。请在 Trae 客户端里手动切换账号。",
        )),
        _ => Err(crate::app::error::AppError::new(
            ErrorKind::Unsupported,
            "这个平台不支持切换登录",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iid_routes_to_the_right_variant() {
        assert_eq!(for_iid("qoder_intl:abc").unwrap().platform(), "qoder_intl");
        assert_eq!(
            for_iid("workbuddy:abc@intl").unwrap().label(),
            "WorkBuddy 国际版"
        );
        assert_eq!(
            for_iid("workbuddy:abc").unwrap().label(),
            "WorkBuddy 国内版"
        );
        assert!(for_iid("unknown:abc").is_none());
    }

    #[test]
    fn client_key_keeps_the_edition_apart() {
        // 关/启客户端必须按版本走：只拿平台前缀会把国际版操作到国内版上
        assert_eq!(client_key_of("workbuddy:abc@intl"), "workbuddy_intl");
        assert_eq!(client_key_of("workbuddy:abc"), "workbuddy");
        assert_eq!(client_key_of("qoder_intl:abc"), "qoder_intl");
        assert_eq!(client_key_of(""), "");
    }

    #[test]
    fn trae_refuses_to_switch() {
        let cred = crate::app::accounts::credential::Credential::default();
        let err = switch("trae:u1", "u1", "n", &cred).unwrap_err();
        assert!(matches!(
            err.kind,
            crate::app::error::ErrorKind::Unsupported
        ));
    }
}
