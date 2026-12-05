//! 批量凭据轮换：让客户端挨个登一遍可切换账号，把各家自己续期后的凭据扫回本地库。
//!
//! 客户端同一时刻只留一个登录态，所以「刷新别的账号」没有旁路：只能切过去 →
//! 等客户端自己续期 → 重扫 → 写回，最后再切回起点。这里只做编排，不猜续期协议、
//! 不碰客户端文件格式——写与读分别复用 `switch` 和 `scan_platform`。

use super::{repo, scan::ScanReport, switch::SwitchResult};
use crate::app::clients::Roots;
use crate::app::db::Db;
use crate::app::error::Result;
use crate::app::log;
use crate::app::providers;
use std::collections::HashSet;
use std::time::Duration;

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, serde::Serialize)]
pub struct RotationItem {
    pub iid: String,
    pub name: String,
    pub state: RotationState,
    pub message: String,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RotationState {
    /// 已切过去、等过续期、重扫写回成功
    Switched,
    /// 不支持切换 / 已是当前 / 没有凭据
    Skipped,
    /// 切换或重扫失败
    Failed,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct RotationReport {
    /// 库里账号总数；三档计数之和必须等于它
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub switched: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub failed: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub skipped: usize,
    /// 是否成功回到起点账号；恢复动作不进 items，也不改三档计数
    pub restored: bool,
    /// 轮换前的当前账号 iid（从可切换集合里挑，挑不到就是 None）
    pub origin: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ms: u64,
    pub items: Vec<RotationItem>,
}

/// 轮换配置：间隔全部以毫秒计，便于测试注入而不真睡。
pub struct RotationOptions {
    /// 只轮换名单内的账号；None 表示库里全部可切换账号。
    /// 名单外的可切换账号记为跳过，不碰客户端。
    pub iids: Option<Vec<String>>,
    /// 切号后等待客户端续期的毫秒数（默认 3000）
    pub settle_ms: u64,
    /// 两个账号之间的额外间隔毫秒数（默认 1000）
    pub gap_ms: u64,
    /// 结束后是否恢复到起点账号（默认 true）
    pub restore_origin: bool,
}

impl Default for RotationOptions {
    fn default() -> Self {
        Self {
            iids: None,
            settle_ms: 3000,
            gap_ms: 1000,
            restore_origin: true,
        }
    }
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct RotationPreview {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total: usize,
    /// (iid, 展示名)。ts-rs 的元组 inline() 会 panic，显式给出类型
    #[cfg_attr(feature = "ts", ts(type = "[string, string][]"))]
    pub switchable: Vec<(String, String)>,
    /// 跳过口径：界面据此解释「为什么这个号不在轮换里」
    pub reason: String,
}

/// 跑一轮轮换。sleep 由调用方注入（生产传 |d| std::thread::sleep(d)，测试传空实现）。
///
/// 会关客户端、写登录态、重扫客户端，调用方负责放到阻塞线程里。
pub fn rotate(
    db: &Db,
    roots: &Roots,
    opts: &RotationOptions,
    sleep: impl Fn(Duration),
) -> Result<RotationReport> {
    rotate_with(
        db,
        roots,
        opts,
        sleep,
        &super::switch::switch,
        &super::scan::scan_platform,
        &super::switch::current_iids,
    )
}

/// 真正可测的入口：切换 / 重扫 / 当前账号三个外部世界入口都能替换。
/// 生产路径传的就是上面三个现成函数，测试传记录调用顺序的假实现。
fn rotate_with(
    db: &Db,
    roots: &Roots,
    opts: &RotationOptions,
    sleep: impl Fn(Duration),
    switch_fn: &dyn Fn(&Db, &Roots, &str) -> Result<SwitchResult>,
    scan_fn: &dyn Fn(&Db, &str) -> Result<ScanReport>,
    current_fn: &dyn Fn() -> Vec<String>,
) -> Result<RotationReport> {
    let started = std::time::Instant::now();
    let mut report = RotationReport::default();
    log::item(
        log::Item::marker("批量轮换", "开始")
            .note("逐个切换到可登录账号，等客户端续期后重扫写回"),
    );

    let rows = repo::list(db)?;
    report.total = rows.len();
    // 能力表 + 凭据可用性的唯一判据，和界面上的切换按钮同源。
    let switchable: HashSet<String> = super::switch::switchable_iids(db)?.into_iter().collect();
    let currents: HashSet<String> = current_fn().into_iter().collect();
    // 显式指定名单时，只跑名单 ∩ 可切换。名单外的账号记为跳过但计入 total，
    // 这样三档之和恒等于库里账号数，界面不必为「部分轮换」另算口径。
    let selected: Option<HashSet<&str>> = opts
        .iids
        .as_ref()
        .map(|list| list.iter().map(String::as_str).collect());
    // 恢复目标必须本身可切换：否则切回去的动作必然失败，平白多关一次客户端。
    report.origin = currents
        .iter()
        .find(|iid| switchable.contains(*iid))
        .cloned();

    let mut attempted_any = false;
    for row in &rows {
        let iid = &row.iid;
        if !switchable.contains(iid) {
            // 跳过要说清原因，不然用户只会看到「怎么少了一个号」。
            let message = if currents.contains(iid) {
                "已经是当前登录账号".to_string()
            } else if !row.has_secret {
                "没有保存凭据，无法切换".to_string()
            } else {
                let platform = crate::app::features::platform_of_iid(iid);
                let note = crate::app::features::unavailable_note(
                    platform,
                    crate::app::features::SWITCH,
                );
                if note.is_empty() {
                    "这个平台不支持切换登录".to_string()
                } else {
                    note
                }
            };
            push_item(&mut report, row.iid.clone(), row.display_name(), RotationState::Skipped, message.clone());
            log::item(log::Item::new("批量轮换", iid, log::Outcome::Skip).reason(message));
            continue;
        }
        if selected
            .as_ref()
            .is_some_and(|set| !set.contains(iid.as_str()))
        {
            let message = "不在本次轮换名单内";
            push_item(
                &mut report,
                row.iid.clone(),
                row.display_name(),
                RotationState::Skipped,
                message.to_string(),
            );
            log::item(log::Item::new("批量轮换", iid, log::Outcome::Skip).reason(message));
            continue;
        }
        if currents.contains(iid) {
            let message = "已经是当前登录账号，无需切换";
            push_item(
                &mut report,
                row.iid.clone(),
                row.display_name(),
                RotationState::Skipped,
                message.to_string(),
            );
            log::item(log::Item::new("批量轮换", iid, log::Outcome::Skip).reason(message));
            continue;
        }

        // 间隔只放在两次真实切换之间：跳过的账号没碰客户端，没必要为它等待。
        if attempted_any {
            sleep(Duration::from_millis(opts.gap_ms));
        }
        attempted_any = true;

        // 单个账号失败只记一条，不能中断整批——一个坏号不该让后面的号都续不了。
        let outcome = match switch_fn(db, roots, iid) {
            Ok(_) => {
                // 切完立刻扫会读到旧票据；这里的等待是客户端续期的时间窗。
                sleep(Duration::from_millis(opts.settle_ms));
                match scan_fn(db, &providers::client_key_of(iid)) {
                    Ok(scan) if scan.errors.is_empty() && scan.scanned > 0 => RotationState::Switched,
                    Ok(scan) => {
                        let message = if scan.errors.is_empty() {
                            "重扫没有扫到登录态，凭据未更新".to_string()
                        } else {
                            "重扫客户端失败，凭据未更新".to_string()
                        };
                        return_fail(&mut report, row, &message, "重扫", log::Outcome::Fail, started.elapsed().as_millis() as u64);
                        continue;
                    }
                    Err(_) => {
                        return_fail(&mut report, row, "重扫客户端失败，凭据未更新", "重扫", log::Outcome::Fail, started.elapsed().as_millis() as u64);
                        continue;
                    }
                }
            }
            Err(_) => {
                return_fail(&mut report, row, "切换登录失败，凭据未更新", "切换", log::Outcome::Fail, started.elapsed().as_millis() as u64);
                continue;
            }
        };
        let message = "已切换、等待续期并重扫写回成功";
        push_item(
            &mut report,
            row.iid.clone(),
            row.display_name(),
            outcome,
            message.to_string(),
        );
        log::item(
            log::Item::new("批量轮换", iid, log::Outcome::Ok)
                .step("切换+重扫")
                .reason(message)
                .ms(started.elapsed().as_millis() as u64),
        );
    }

    // 恢复到起点：它不在 items 里，也不改三档计数——那是本轮每个账号的结论。
    if opts.restore_origin {
        if let Some(origin) = &report.origin {
            if attempted_any {
                sleep(Duration::from_millis(opts.gap_ms));
            }
            match switch_fn(db, roots, origin) {
                Ok(_) => report.restored = true,
                Err(_) => log::item(
                    log::Item::new("批量轮换", origin, log::Outcome::Fail)
                        .step("恢复起点账号")
                        .reason("恢复失败，客户端当前不是轮换前的账号")
                        .ms(started.elapsed().as_millis() as u64),
                ),
            }
        }
    }

    report.ms = started.elapsed().as_millis() as u64;
    log::item(
        log::Item::new("批量轮换", report.origin.as_deref().unwrap_or("-"), log::Outcome::Ok)
            .reason(format!(
                "成功 {} / 失败 {} / 跳过 {}，恢复={}",
                report.switched, report.failed, report.skipped, report.restored
            ))
            .ms(report.ms),
    );
    Ok(report)
}

fn push_item(
    report: &mut RotationReport,
    iid: String,
    name: String,
    state: RotationState,
    message: String,
) {
    match state {
        RotationState::Switched => report.switched += 1,
        RotationState::Failed => report.failed += 1,
        RotationState::Skipped => report.skipped += 1,
    }
    report.items.push(RotationItem {
        iid,
        name,
        state,
        message,
    });
}

/// 失败原因只写编排层自己给的结论：不把底层错误串带进日志或报告，
/// 免得某家适配器把凭据内容拼进错误文案时顺着这里漏出去。
fn return_fail(
    report: &mut RotationReport,
    row: &super::AccountView,
    message: &str,
    step: &str,
    outcome: log::Outcome,
    ms: u64,
) {
    push_item(
        report,
        row.iid.clone(),
        row.display_name(),
        RotationState::Failed,
        message.to_string(),
    );
    log::item(
        log::Item::new("批量轮换", &row.iid, outcome)
            .step(step)
            .reason(message)
            .ms(ms),
    );
}

/// 只预览、不切号、不联网。界面据此在开跑前列清「谁会被轮换、谁会被跳过」。
pub fn preview(db: &Db) -> Result<RotationPreview> {
    let switchable: HashSet<String> = super::switch::switchable_iids(db)?.into_iter().collect();
    let rows = repo::list(db)?;
    Ok(RotationPreview {
        total: rows.len(),
        switchable: rows
            .into_iter()
            .filter(|row| switchable.contains(&row.iid))
            .map(|row| {
                let name = row.display_name();
                (row.iid, name)
            })
            .collect(),
        reason: "只轮换能写回客户端的账号（WorkBuddy / ZCode 且本机有完整凭据）；\
                 其余平台、已是当前的账号会被跳过，结束后切回起点账号"
            .to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::accounts::AccountIdentity;
    use crate::app::error::{AppError, ErrorKind};
    use std::cell::RefCell;

    fn seed(db: &Db, iid: &str) {
        let (platform, account_id) = iid.split_once(':').unwrap();
        repo::upsert_identity(
            db,
            &AccountIdentity {
                iid: iid.into(),
                platform: platform.into(),
                platform_label: "Test".into(),
                account_id: account_id.into(),
                name: format!("账号-{platform}"),
                requires_checkin: true,
                ..Default::default()
            },
            1,
        )
        .unwrap();
    }

    /// 有凭据但不一定可切换：用于验证跳过原因走的是能力表分支。
    fn seed_with_secret(db: &Db, iid: &str) {
        seed(db, iid);
        let cred = super::super::credential::Credential {
            token: "test-token".into(),
            ..Default::default()
        };
        repo::set_secret(db, iid, &cred.to_bytes().unwrap(), None).unwrap();
    }

    /// zcode 的预检只要求凭据包里有 `credentials`，不必造真实客户端档案。
    fn seed_switchable(db: &Db, iid: &str) {
        seed(db, iid);
        let mut cred = super::super::credential::Credential {
            token: "test-token".into(),
            ..Default::default()
        };
        cred.put("credentials", serde_json::json!({}));
        repo::set_secret(db, iid, &cred.to_bytes().unwrap(), None).unwrap();
    }

    fn db_at(dir: &tempfile::TempDir) -> Db {
        Db::open_at(&dir.path().join("app.db")).unwrap()
    }

    fn roots_at(dir: &tempfile::TempDir) -> Roots {
        Roots::at(dir.path(), dir.path(), dir.path())
    }

    /// 全是不可切换平台：一条都不该切，也没有恢复目标可切。
    #[test]
    fn all_unswitchable_accounts_are_skipped_without_restore() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = db_at(&dir);
        for iid in ["qoder:a", "trae:b", "doubao:c", "ima:d"] {
            seed_with_secret(&db, iid);
        }
        let switch_calls = RefCell::new(Vec::new());
        let sleep_calls = RefCell::new(Vec::new());
        let report = rotate_with(
            &db,
            &roots_at(&dir),
            &RotationOptions::default(),
            |d| sleep_calls.borrow_mut().push(d),
            &|_, _, iid| {
                switch_calls.borrow_mut().push(iid.to_string());
                Ok(SwitchResult { message: String::new() })
            },
            &|_, _| Ok(ScanReport::default()),
            &|| vec!["qoder:a".to_string()],
        )
        .unwrap();

        assert_eq!(report.total, 4);
        assert_eq!((report.switched, report.failed, report.skipped), (0, 0, 4));
        assert_eq!(report.items.len(), report.total);
        assert!(report.items.iter().all(|i| i.state == RotationState::Skipped));
        assert!(!report.restored);
        assert!(report.origin.is_none());
        assert!(switch_calls.borrow().is_empty());
        assert!(sleep_calls.borrow().is_empty());
        // 有凭据却仍不可切换时，原因必须来自能力表的具体说明，
        // 不能退化成「没有保存凭据」这种与事实不符的话。
        for iid in ["trae:b", "doubao:c", "ima:d"] {
            let item = report.items.iter().find(|i| i.iid == iid).unwrap();
            assert!(
                !item.message.contains("没有保存凭据"),
                "{iid} 的跳过原因不该是「没有保存凭据」：{}",
                item.message
            );
            assert!(!item.message.is_empty(), "{iid} 的跳过原因不该为空");
        }
    }

    /// 混合场景：成功 / 切换失败 / 重扫失败 / 跳过都走一遍，验证失败不中断、
    /// 间隔次数与恢复调用顺序。
    #[test]
    fn mixed_accounts_fail_without_aborting_and_restore_last() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = db_at(&dir);
        for iid in ["zcode:origin", "zcode:a", "zcode:b", "zcode:c"] {
            seed_switchable(&db, iid);
        }
        seed(&db, "qoder:x");

        let switch_calls = RefCell::new(Vec::new());
        let scan_calls = RefCell::new(Vec::new());
        let sleeps = RefCell::new(Vec::new());
        let report = rotate_with(
            &db,
            &roots_at(&dir),
            &RotationOptions::default(),
            |d| sleeps.borrow_mut().push(d),
            &|_, _, iid| {
                switch_calls.borrow_mut().push(iid.to_string());
                if iid == "zcode:b" {
                    Err(AppError::new(ErrorKind::Invalid, "切换失败"))
                } else {
                    Ok(SwitchResult { message: String::new() })
                }
            },
            &|_, key| {
                scan_calls.borrow_mut().push(key.to_string());
                if key == "zcode" && scan_calls.borrow().len() == 2 {
                    Err(AppError::new(ErrorKind::Provider, "重扫失败"))
                } else {
                    let mut scan = ScanReport::default();
                    scan.scanned = 1;
                    Ok(scan)
                }
            },
            &|| vec!["zcode:origin".to_string()],
        )
        .unwrap();

        assert_eq!(report.total, 5);
        assert_eq!(report.switched + report.failed + report.skipped, report.total);
        assert_eq!((report.switched, report.failed, report.skipped), (1, 2, 2));
        assert_eq!(report.origin.as_deref(), Some("zcode:origin"));
        assert!(report.restored);
        assert_eq!(
            report.items.iter().map(|i| i.state).collect::<Vec<_>>(),
            vec![
                RotationState::Skipped, // origin 已是当前
                RotationState::Switched,
                RotationState::Failed,   // 切换失败
                RotationState::Failed,   // 重扫失败
                RotationState::Skipped,  // qoder 不支持
            ]
        );

        // 恢复动作排在所有账号之后，且不在 items 里
        assert_eq!(
            switch_calls.borrow().as_slice(),
            ["zcode:a", "zcode:b", "zcode:c", "zcode:origin"]
        );
        assert_eq!(scan_calls.borrow().as_slice(), ["zcode", "zcode"]);
        // a 切完等续期、c 切完等续期；b/c 与恢复之前各一次 gap：共 2 次 settle + 3 次 gap
        let sleeps = sleeps.borrow();
        assert_eq!(sleeps.len(), 5);
        assert_eq!(
            sleeps.iter().filter(|d| **d == Duration::from_millis(3000)).count(),
            2
        );
        assert_eq!(
            sleeps.iter().filter(|d| **d == Duration::from_millis(1000)).count(),
            3
        );
    }

    /// 关掉恢复：不切回起点，restored 保持 false。
    #[test]
    fn restore_can_be_disabled() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = db_at(&dir);
        seed_switchable(&db, "zcode:origin");
        seed_switchable(&db, "zcode:a");
        let switch_calls = RefCell::new(Vec::new());
        let opts = RotationOptions {
            restore_origin: false,
            ..Default::default()
        };
        let report = rotate_with(
            &db,
            &roots_at(&dir),
            &opts,
            |_| {},
            &|_, _, iid| {
                switch_calls.borrow_mut().push(iid.to_string());
                Ok(SwitchResult { message: String::new() })
            },
            &|_, _| {
                let mut scan = ScanReport::default();
                scan.scanned = 1;
                Ok(scan)
            },
            &|| vec!["zcode:origin".to_string()],
        )
        .unwrap();

        assert!(!report.restored);
        assert_eq!(switch_calls.borrow().as_slice(), ["zcode:a"]);
    }

    /// 指定名单：名单外的可切换账号记为跳过，不切也不扫，三档之和仍等于 total。
    #[test]
    fn only_accounts_in_the_selected_iids_are_rotated() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = db_at(&dir);
        for iid in ["zcode:origin", "zcode:a", "zcode:b"] {
            seed_switchable(&db, iid);
        }
        let switch_calls = RefCell::new(Vec::new());
        let scan_calls = RefCell::new(Vec::new());
        let opts = RotationOptions {
            iids: Some(vec!["zcode:a".into()]),
            ..Default::default()
        };
        let report = rotate_with(
            &db,
            &roots_at(&dir),
            &opts,
            |_| {},
            &|_, _, iid| {
                switch_calls.borrow_mut().push(iid.to_string());
                Ok(SwitchResult { message: String::new() })
            },
            &|_, key| {
                scan_calls.borrow_mut().push(key.to_string());
                let mut scan = ScanReport::default();
                scan.scanned = 1;
                Ok(scan)
            },
            &|| vec!["zcode:origin".to_string()],
        )
        .unwrap();

        assert_eq!(report.total, 3);
        assert_eq!((report.switched, report.failed, report.skipped), (1, 0, 2));
        assert_eq!(report.switched + report.failed + report.skipped, report.total);
        // origin 已是当前（跳过）、b 不在名单内（跳过），只有 a 被切+扫
        assert_eq!(switch_calls.borrow().as_slice(), ["zcode:a", "zcode:origin"]);
        assert_eq!(scan_calls.borrow().as_slice(), ["zcode"]);
        let b = report.items.iter().find(|i| i.iid == "zcode:b").unwrap();
        assert_eq!(b.state, RotationState::Skipped);
        assert!(b.message.contains("名单"));
    }

    /// 预览只读：只列可切换账号，不改库。
    #[test]
    fn preview_lists_only_switchable_accounts_without_mutating_db() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = db_at(&dir);
        seed_switchable(&db, "zcode:a");
        seed(&db, "qoder:b");
        seed(&db, "zcode:no-secret");
        let before = repo::list(&db).unwrap();

        let preview = preview(&db).unwrap();

        assert_eq!(preview.total, 3);
        assert_eq!(
            preview.switchable,
            vec![("zcode:a".to_string(), "账号-zcode".to_string())]
        );
        assert!(!preview.reason.is_empty());
        assert_eq!(repo::list(&db).unwrap().len(), before.len());
        assert!(repo::secret_of(&db, "zcode:no-secret").unwrap().is_none());
    }
}
