//! 账号视图：**一行一个 `AccountView`**。
//!
//! 把身份、余额、额度、状态、到期等展示维度合成一个结构体，
//! 加一个展示维度不用再改多处。靠 `apply_identity` **只覆盖身份字段**，
//! 让契约 21（重扫不得清空已获取的余额与状态）变成结构性保证，而不是纪律。

use super::{is_intl_account, uid_of};
use crate::app::providers::codebuddy::CodebuddyTargetStatus;
use serde::Serialize;
use std::collections::BTreeMap;

/// 扫描得到的身份信息。**只含身份，不含任何异步获取的展示数据。**
#[derive(Debug, Clone, Default)]
pub struct AccountIdentity {
    pub iid: String,
    pub platform: String,
    pub platform_label: String,
    pub account_id: String,
    pub name: String,
    pub expires_at: Option<i64>,
    pub source: String,
    pub requires_checkin: bool,
    pub has_secret: bool,
}

/// CodeBuddy 一端（IDE 或插件）的现状。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodebuddyEnd {
    pub installed: bool,
    /// 该端当前有登录（不一定是本账号）
    pub has_login: bool,
    /// 该端当前登录的正是本账号
    pub is_current: bool,
}

/// WorkBuddy 国内版账号在 CodeBuddy 侧的落位（其它平台为 null）。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountCodebuddy {
    /// CodeBuddy 侧的账号标识（与票据里的 uid 相同）
    pub id: String,
    pub ide: CodebuddyEnd,
    pub plugin: CodebuddyEnd,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct AccountView {
    // ---- 身份（重扫覆盖）----
    pub iid: String,
    pub platform: String,
    pub platform_label: String,
    /// 原始昵称。**不要直接显示**——用 `display_name()`，有些平台的昵称就是手机号。
    pub name: String,
    /// 用户手工设置的别名。重扫只覆盖身份字段，别名单独存 kv，不会被平台昵称冲掉。
    pub alias: Option<String>,
    /// 用户标签：筛选与批量操作用（工作号 / 私人号 / 待处理…）
    /// 备注：写「为什么停用」「绑定在哪台机器」这类上下文
    pub note: Option<String>,
    pub source: String,
    pub requires_checkin: bool,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_at: Option<i64>,
    pub has_secret: bool,
    /// 是否参与自动签到/积分轮询。手动单账号操作仍可执行。
    pub enabled: bool,
    /// 最近一次成功拉取状态/积分的时刻
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_ok_at: Option<i64>,
    /// 最近一次失败的时刻与类别（`kind` 与日志里的 ErrorKind 一致）
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_fail_at: Option<i64>,
    pub last_fail_kind: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub sort_order: i64,

    // ---- 状态（异步补齐，重扫不得清空）----
    pub checked_in: Option<bool>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub checked_at: Option<i64>,
    pub balance: Option<f64>,
    /// 额度型平台（ZCode）：窗口名 → **已用**百分比
    pub quota: BTreeMap<String, f64>,
    /// 配额快照时刻。空 = 从没刷过，界面不该把空配额当成「没有额度」
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub quota_at: Option<i64>,
    /// 积分批次里最近的一个到期日与当天到期金额（不是登录凭据的到期）
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub lot_expires_at: Option<i64>,
    pub lot_amount: Option<f64>,
    /// 未来 10 天内到期的批次合计。`None` = 从来没拿到过批次
    /// （与「0」区分：0 是拿到了、但 10 天内没有要过期的）
    pub expiring_10d: Option<f64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub next_at: Option<i64>,
    /// 最近一次查询失败的原因。**有值不代表整行不可用**——余额查不到不该挡住别名。
    pub error: Option<String>,
    /// 登录态：由 `login_state::decorate` 按**各平台自己声明的凭据形态**算出来。
    /// `None` = 这条路径没做装饰（诊断/导出），界面回落旧日期渲染，不猜。
    pub login: Option<crate::types::AccountLoginState>,
    /// WorkBuddy 国内版账号在 CodeBuddy 侧的落点（IDE 与插件各自的登录态）；其它平台为 `None`。
    pub codebuddy: Option<AccountCodebuddy>,
    /// ZCode 账号的额度总览（每套餐每模型的用量行）；没刷过或其它平台为 `None`。
    pub zcode_quota: Option<crate::app::zcode::types::ZcodeQuotaOverview>,
}

impl AccountView {
    /// 展示用昵称。**某些平台的昵称本身就是完整手机号**（实测 ZCode 有账号如此），
    /// 而 AGENTS §6 只写了「界面显示昵称、不显示 uid」——没人想到昵称可能就是 uid。
    /// 这里只改展示，不动库里的原值：脱敏是显示规则，不是数据规则。
    ///
    /// 用户设置的别名优先：手工名字是他自己的叫法，不该被平台昵称或脱敏规则改写。
    pub fn display_name(&self) -> String {
        match self
            .alias
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(alias) => alias.to_string(),
            None => mask_phone(&self.name),
        }
    }

    pub fn new(identity: AccountIdentity, sort_order: i64) -> Self {
        Self {
            iid: identity.iid,
            platform: identity.platform,
            platform_label: identity.platform_label,
            name: identity.name,
            alias: None,
            source: identity.source,
            requires_checkin: identity.requires_checkin,
            expires_at: identity.expires_at,
            has_secret: identity.has_secret,
            enabled: true,
            note: None,
            last_ok_at: None,
            last_fail_at: None,
            last_fail_kind: None,
            sort_order,
            checked_in: None,
            checked_at: None,
            balance: None,
            quota: BTreeMap::new(),
            quota_at: None,
            lot_expires_at: None,
            lot_amount: None,
            expiring_10d: None,
            next_at: None,
            error: None,
            login: None,
            codebuddy: None,
            zcode_quota: None,
        }
    }

    /// **契约 21 的全部实现**：只覆盖身份字段。
    /// 免签到的账号（WorkBuddy 国际版）不参与状态查询，缓存一清就永远停在「—」。
    pub fn apply_identity(&mut self, identity: AccountIdentity) {
        self.platform = identity.platform;
        self.platform_label = identity.platform_label;
        self.name = identity.name;
        self.source = identity.source;
        self.requires_checkin = identity.requires_checkin;
        self.expires_at = identity.expires_at;
        self.has_secret = identity.has_secret;
        // 注意：checked_in / balance / quota / next_at / error 一个都不动
    }

    /// 这一行在 CodeBuddy 侧的账号标识（uid）。只有 WorkBuddy **国内版**有落位：
    /// 国际版与 CodeBuddy 不是一个账号体系，对不上号。
    pub(super) fn codebuddy_uid(&self) -> Option<&str> {
        let account_id = self.iid.strip_prefix("workbuddy:")?;
        (!is_intl_account(account_id)).then(|| uid_of(account_id))
    }
}

/// 把两端现状按 uid 对到各行上（`AccountView.codebuddy` 的唯一填充点）。
///
/// `statuses` 是 `codebuddy::statuses` 的一次完整读取：调用方整批只读一遍再传进来，
/// 这里不再碰盘。`ide` 取 `software` 端、`plugin` 取 `idea` 端；`is_current` 只认 uid 相等——
/// 端上登着别的号时 `has_login` 为真而 `is_current` 为假，界面据此给「切到本账号」。
pub(super) fn apply_codebuddy(rows: &mut [AccountView], statuses: &[CodebuddyTargetStatus]) {
    for row in rows {
        let Some(uid) = row.codebuddy_uid().map(str::to_string) else {
            continue;
        };
        let end = |key: &str| {
            let status = statuses.iter().find(|status| status.key == key);
            let current = status.and_then(|status| status.current_uid.as_deref());
            CodebuddyEnd {
                installed: status.is_some_and(|status| status.installed),
                has_login: current.is_some(),
                is_current: current == Some(uid.as_str()),
            }
        };
        // 先算两端再交出 uid：结构体字段按书写顺序求值，`id: uid` 先 move 会让后面的闭包借不到
        let ide = end("software");
        let plugin = end("idea");
        row.codebuddy = Some(AccountCodebuddy {
            id: uid,
            ide,
            plugin,
        });
    }
}

/// 账号表：一个 `Vec` 承载全部账号。
///
/// 用 `Vec` 而不是 `HashMap` 的理由：账号数 < 100，线性查找比哈希更快，
/// 而且**顺序本身就是展示顺序**（`sort_order`），一举两得。
#[derive(Default)]
pub struct AccountTable {
    rows: Vec<AccountView>,
}

impl AccountTable {
    pub fn merge_scan(&mut self, scanned: Vec<AccountIdentity>) {
        for identity in scanned {
            match self.rows.iter_mut().find(|row| row.iid == identity.iid) {
                Some(row) => row.apply_identity(identity),
                None => {
                    let order = self.rows.len() as i64;
                    self.rows.push(AccountView::new(identity, order));
                }
            }
        }
    }

    /// 不在本次扫描结果里的行保留原样：清掉就意味着「客户端暂时没读到」=
    /// 账号消失，那是数据丢失，不是刷新。
    pub fn rows(&self) -> &[AccountView] {
        &self.rows
    }

    pub fn into_sorted(mut self) -> Vec<AccountView> {
        self.rows.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.iid.cmp(&b.iid))
        });
        self.rows
    }

    pub fn find_mut(&mut self, iid: &str) -> Option<&mut AccountView> {
        self.rows.iter_mut().find(|row| row.iid == iid)
    }
}

/// 纯 11 位手机号中间四位打码。其它形态（含邮箱、昵称）原样返回。
pub fn mask_phone(text: &str) -> String {
    let trimmed = text.trim();
    let is_mobile = trimmed.len() == 11
        && trimmed.starts_with('1')
        && trimmed.chars().all(|c| c.is_ascii_digit());
    if is_mobile {
        format!("{}****{}", &trimmed[..3], &trimmed[7..])
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(iid: &str, name: &str) -> AccountIdentity {
        let (platform, account_id) = iid.split_once(':').unwrap();
        AccountIdentity {
            iid: iid.to_string(),
            platform: platform.to_string(),
            platform_label: platform.to_string(),
            account_id: account_id.to_string(),
            name: name.to_string(),
            requires_checkin: true,
            ..Default::default()
        }
    }

    #[test]
    fn rescan_keeps_async_fields() {
        let mut table = AccountTable::default();
        table.merge_scan(vec![identity("workbuddy:a", "旧名")]);
        {
            let row = table.find_mut("workbuddy:a").unwrap();
            row.balance = Some(12.5);
            row.checked_in = Some(true);
            row.quota.insert("daily".into(), 80.0);
        }

        // 第二次扫描：昵称变了（用户在客户端改了名）
        table.merge_scan(vec![identity("workbuddy:a", "新名")]);
        let row = &table.rows()[0];
        assert_eq!(row.name, "新名", "身份字段必须更新");
        assert_eq!(row.balance, Some(12.5), "契约 21：重扫不得清空余额");
        assert_eq!(row.checked_in, Some(true), "契约 21：重扫不得清空签到态");
        assert_eq!(row.quota.get("daily"), Some(&80.0));
    }

    #[test]
    fn alias_wins_over_platform_name_but_identity_updates_do_not_clear_it() {
        let mut table = AccountTable::default();
        table.merge_scan(vec![identity("zcode:1", "17679130626")]);
        let row = table.find_mut("zcode:1").unwrap();
        row.alias = Some("工作号".into());
        assert_eq!(row.display_name(), "工作号", "别名优先于脱敏昵称");

        table.merge_scan(vec![identity("zcode:1", "新昵称")]);
        let row = &table.rows()[0];
        assert_eq!(row.name, "新昵称", "平台昵称照常更新");
        assert_eq!(row.display_name(), "工作号", "重扫不能清掉手工别名");

        let row = table.find_mut("zcode:1").unwrap();
        row.alias = None;
        assert_eq!(row.display_name(), "新昵称");
    }

    #[test]
    fn scan_adds_new_rows_in_order() {
        let mut table = AccountTable::default();
        table.merge_scan(vec![identity("qoder:1", "A"), identity("trae:2", "B")]);
        let rows = table.into_sorted();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].iid, "qoder:1");
        assert_eq!(rows[1].sort_order, 1);
    }

    #[test]
    fn phone_number_nickname_is_masked() {
        // 实测：ZCode 有个账号的昵称直接就是完整手机号
        assert_eq!(mask_phone("17679130626"), "176****0626");
        assert_eq!(
            mask_phone("1767913062"),
            "1767913062",
            "10 位不是手机号，原样返回"
        );
        assert_eq!(mask_phone("Faust Dream"), "Faust Dream");
        assert_eq!(mask_phone("935411629@qq.com"), "935411629@qq.com");
        assert_eq!(
            mask_phone("159****0626"),
            "159****0626",
            "已脱敏的不要二次处理"
        );
    }

    // ------------------------------------------------------------ CodeBuddy 落位

    use crate::app::clients::Roots;

    fn end_status(key: &str, installed: bool, uid: Option<&str>) -> CodebuddyTargetStatus {
        CodebuddyTargetStatus {
            key: key.into(),
            label: key.into(),
            installed,
            current_name: None,
            current_uid: uid.map(str::to_string),
            edition: None,
        }
    }

    fn end(installed: bool, has_login: bool, is_current: bool) -> CodebuddyEnd {
        CodebuddyEnd {
            installed,
            has_login,
            is_current,
        }
    }

    fn landing(id: &str, ide: CodebuddyEnd, plugin: CodebuddyEnd) -> Option<AccountCodebuddy> {
        Some(AccountCodebuddy {
            id: id.into(),
            ide,
            plugin,
        })
    }

    /// 国内版行按 uid 对号：IDE 端登的就是本账号，插件端装了但登着别人。
    #[test]
    fn codebuddy_landing_maps_each_end_by_uid() {
        let mut rows = vec![
            AccountView::new(identity("workbuddy:u1", "甲"), 0),
            AccountView::new(identity("workbuddy:u2", "乙"), 1),
        ];
        let statuses = vec![
            end_status("software", true, Some("u1")),
            end_status("idea", true, Some("u9")),
        ];

        apply_codebuddy(&mut rows, &statuses);

        assert_eq!(
            rows[0].codebuddy,
            landing("u1", end(true, true, true), end(true, true, false))
        );
        assert_eq!(
            rows[1].codebuddy,
            landing("u2", end(true, true, false), end(true, true, false)),
            "两端登的都不是 u2：有登录，但不是本账号"
        );
    }

    /// 只有 WorkBuddy 国内版有落位：国际版与其它平台一律 None，哪怕 uid 撞得上。
    #[test]
    fn codebuddy_landing_is_only_for_cn_workbuddy() {
        let mut rows = vec![
            AccountView::new(identity("workbuddy:u1@intl", "国际版"), 0),
            AccountView::new(identity("zcode:u1", "ZCode"), 1),
            AccountView::new(identity("workbuddy:u1", "国内版"), 2),
        ];

        apply_codebuddy(
            &mut rows,
            &[
                end_status("software", true, Some("u1")),
                end_status("idea", false, None),
            ],
        );

        assert!(
            rows[0].codebuddy.is_none(),
            "国际版不属于 CodeBuddy 账号体系"
        );
        assert!(rows[1].codebuddy.is_none(), "其它平台不挂落位");
        assert_eq!(
            rows[2].codebuddy,
            landing("u1", end(true, true, true), end(false, false, false))
        );
    }

    /// 装了但没登录：`has_login` / `is_current` 都是假——不能把「装了」说成「登着」。
    #[test]
    fn codebuddy_end_without_login_is_never_current() {
        let mut rows = vec![AccountView::new(identity("workbuddy:u1", "甲"), 0)];

        apply_codebuddy(
            &mut rows,
            &[
                end_status("software", false, None),
                end_status("idea", true, None),
            ],
        );

        assert_eq!(
            rows[0].codebuddy,
            landing("u1", end(false, false, false), end(true, false, false))
        );
    }

    /// 读盘装饰：数据目录是空的（两端都没装）时国内版行仍带落位、各端全 false；
    /// 非国内版行不读盘也不带。两端状态整批只读一遍，由 `decorate_codebuddy` 保证。
    #[tokio::test]
    async fn decorate_codebuddy_on_empty_roots_lands_cn_rows_with_all_false() {
        let base = tempfile::tempdir().unwrap();
        let roots = Roots::at(base.path(), base.path(), base.path());
        let mut rows = vec![
            AccountView::new(identity("workbuddy:u1", "甲"), 0),
            AccountView::new(identity("qoder:1", "乙"), 1),
        ];

        super::super::decorate_codebuddy(&roots, &mut rows).await;

        assert_eq!(
            rows[0].codebuddy,
            landing("u1", end(false, false, false), end(false, false, false))
        );
        assert!(rows[1].codebuddy.is_none());
        // 没有国内版行时一次盘都不该读：空切片照样安全返回
        super::super::decorate_codebuddy(&roots, &mut []).await;
    }
}
