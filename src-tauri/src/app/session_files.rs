//! 会话存储的原始清单：把各平台放会话的库文件、正文文件、相关文件夹**原样**列出来。
//!
//! 这里不解析正文、不归一成会话行，也不判断状态——`sessions` 那套索引负责这些。
//! 这一层只回答「东西到底落在哪些路径」，让用户能看见、能删。
//!
//! 扫描按显式根目录表走，不做整盘递归：漏一个平台好补，扫错一个盘代价太大。

use crate::app::clients::Roots;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// 单个落盘条目。路径是绝对路径，界面据此显示并可交给删除接口。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct SessionFileEntry {
    pub platform: String,
    /// `会话库` / `会话正文` / `附属记录` / `日志`，只用于分组展示
    pub group: String,
    pub path: String,
    pub name: String,
    /// `file` 或 `dir`
    pub kind: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size: i64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub modified: i64,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct SessionFileReport {
    pub entries: Vec<SessionFileEntry>,
    /// 实际存在的根目录数
    pub roots: usize,
    pub errors: Vec<String>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct SessionFileDeleteReport {
    pub deleted: Vec<String>,
    pub errors: Vec<String>,
}

/// 一个根目录：文件直接列它本身，目录连它带子节点一起列。
struct Spec {
    platform: &'static str,
    group: &'static str,
    path: PathBuf,
    is_file: bool,
}

fn spec(platform: &'static str, group: &'static str, path: PathBuf, is_file: bool) -> Spec {
    Spec {
        platform,
        group,
        path,
        is_file,
    }
}

/// 各平台会话落点的唯一事实来源。删除时的路径白名单也走这里。
fn specs(roots: &Roots) -> Vec<Spec> {
    let mut out = Vec::new();

    for (label, intl) in [("WorkBuddy 国内版", false), ("WorkBuddy 国际版", true)] {
        let base = roots.workbuddy(intl);
        out.push(spec(label, "会话库", base.join("workbuddy.db"), true));
        for (group, sub) in [
            ("会话正文", "projects"),
            ("会话正文", "sessions"),
            ("附属记录", "memory"),
            ("附属记录", "file-history"),
            ("附属记录", "audit-log"),
            ("附属记录", "space-history"),
            ("日志", "logs"),
        ] {
            out.push(spec(label, group, base.join(sub), false));
        }
    }

    // CodeBuddy IDE / 插件共用 `%LOCALAPPDATA%\CodeBuddyExtension\Data`
    let cb = roots.codebuddy();
    let cb_home = roots.home.join(".codebuddy");
    out.push(spec("CodeBuddy", "会话库", cb_home.join("codebuddy.db"), true));
    out.push(spec("CodeBuddy", "会话正文", cb, false));
    out.push(spec("CodeBuddy", "附属记录", cb_home.join("projects"), false));
    out.push(spec("CodeBuddy", "日志", cb_home.join("logs"), false));

    for (label, intl) in [("Qoder CN", false), ("Qoder 国际版", true)] {
        out.push(spec(label, "会话库", roots.qoder(intl).join("main.sqlite"), true));
        let plugin = roots.qoder_plugin(intl);
        out.push(spec(label, "会话正文", plugin.join("cache").join("projects"), false));
    }

    for (label, cn) in [("Trae CN", true), ("Trae 国际版", false)] {
        let base = roots.trae(cn);
        out.push(spec(label, "会话库", base.join("User").join("globalStorage").join("state.vscdb"), true));
        out.push(spec(label, "会话正文", base.join("User").join("workspaceStorage"), false));
        out.push(spec(label, "会话正文", base.join("ModularData").join("ai-agent"), false));
        out.push(spec(label, "附属记录", roots.home.join(if cn { ".trae-cn" } else { ".trae" }).join("memory"), false));
    }

    let mars = roots.trae_plugin();
    out.push(spec("Trae CN 插件", "会话正文", mars.join("ai-chat").join("AppData"), false));
    out.push(spec("Trae CN 插件", "日志", mars.join("logs"), false));

    let zcode = roots.zcode().join("cli");
    out.push(spec("ZCode", "会话库", zcode.join("db").join("db.sqlite"), true));
    for (group, sub) in [
        ("会话正文", "rollout"),
        ("附属记录", "agents"),
        ("附属记录", "artifacts"),
        ("附属记录", "exec"),
        ("附属记录", "memories"),
        ("日志", "log"),
    ] {
        out.push(spec("ZCode", group, zcode.join(sub), false));
    }

    let doubao = roots
        .localappdata
        .join("Doubao")
        .join("User Data")
        .join("Default")
        .join(".doubao")
        .join("agent_mode")
        .join("workspace");
    out.push(spec("豆包", "会话正文", doubao.join("conversation"), false));
    out.push(spec("豆包", "附属记录", doubao.join("experience"), false));

    out
}

/// 单个根目录最多列多少条：够看清结构，又不至于被一次升级留下的海量日志拖死。
const MAX_ENTRIES_PER_ROOT: usize = 600;
const MAX_DEPTH: usize = 6;

pub fn scan(roots: &Roots) -> SessionFileReport {
    let mut report = SessionFileReport::default();
    for item in specs(roots) {
        if item.is_file {
            if !item.path.is_file() {
                continue;
            }
            report.roots += 1;
            push(&item.path, item.platform, item.group, &mut report.entries);
            continue;
        }
        if !item.path.is_dir() {
            continue;
        }
        report.roots += 1;
        let mut budget = MAX_ENTRIES_PER_ROOT;
        walk(
            &item.path,
            item.platform,
            item.group,
            0,
            &mut budget,
            &mut report.entries,
        );
    }
    report
}

fn walk(
    path: &Path,
    platform: &'static str,
    group: &'static str,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<SessionFileEntry>,
) {
    if *budget == 0 {
        return;
    }
    push(path, platform, group, out);
    *budget -= 1;
    if depth >= MAX_DEPTH || !path.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for child in children {
        walk(&child, platform, group, depth + 1, budget, out);
        if *budget == 0 {
            break;
        }
    }
}

fn push(path: &Path, platform: &'static str, group: &'static str, out: &mut Vec<SessionFileEntry>) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    out.push(SessionFileEntry {
        platform: platform.to_string(),
        group: group.to_string(),
        path: path.to_string_lossy().to_string(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        kind: if meta.is_dir() { "dir" } else { "file" }.to_string(),
        size: if meta.is_dir() { 0 } else { meta.len() as i64 },
        modified: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    });
}

/// 删除：路径必须落在上面那张根目录表里，且不是根目录本身——
/// 界面上能点到的都是扫描结果，但入参终究来自 HTTP，不能信。
///
/// `data_dir` 是回收站落点：生产传 `paths::data_dir()`，测试传临时目录。
/// 不在这里直接读全局数据目录——单元测试并行跑，全局覆盖会互相踩。
pub fn delete(roots: &Roots, paths: &[String], data_dir: &Path) -> SessionFileDeleteReport {
    let mut report = SessionFileDeleteReport::default();
    let allowed = specs(roots);
    let stamp = chrono::Local::now()
        .format("%Y%m%d-%H%M%S%.3f")
        .to_string();
    let trash = data_dir.join("trash").join("session-files").join(stamp);

    for (index, raw) in paths.iter().enumerate() {
        let path = PathBuf::from(raw);
        if !permitted(&path, &allowed) {
            report
                .errors
                .push(format!("{raw}：不在会话存储目录内，未删除"));
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            report.errors.push(format!("{raw}：无法识别名称，未删除"));
            continue;
        };
        let saved = trash.join(format!("{index:03}-{name}"));
        let copied = if path.is_dir() {
            copy_tree(&path, &saved)
        } else {
            std::fs::create_dir_all(&saved.parent().unwrap_or(&saved))
                .and_then(|_| std::fs::copy(&path, &saved).map(|_| ()))
        };
        let copied = copied.map_err(|e| e.to_string());
        if let Err(e) = copied {
            report
                .errors
                .push(format!("{raw}：备份到回收站失败，未删除：{e}"));
            continue;
        }
        let removed = if path.is_dir() {
            crate::app::fsx::remove_path(&path)
        } else {
            std::fs::remove_file(&path).map_err(|e| crate::app::error::AppError::new(
                crate::app::error::ErrorKind::Io,
                e.to_string(),
            ))
        };
        match removed {
            Ok(()) => report.deleted.push(raw.clone()),
            Err(e) => report.errors.push(format!(
                "{raw}：删除失败（副本在 {}）：{}",
                saved.display(),
                e.message
            )),
        }
    }
    report
}

fn permitted(path: &Path, specs: &[Spec]) -> bool {
    if !path.is_absolute() {
        return false;
    }
    for item in specs {
        if item.is_file {
            if path == item.path {
                return true;
            }
        } else if path.starts_with(&item.path) && path != item.path {
            return true;
        }
    }
    false
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots(dir: &Path) -> Roots {
        Roots::at(
            dir.join("home"),
            dir.join("appdata"),
            dir.join("local"),
        )
    }

    #[test]
    fn scan_lists_files_and_folders_without_parsing() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let base = roots.workbuddy(false);
        std::fs::create_dir_all(base.join("projects").join("p1")).unwrap();
        std::fs::write(base.join("projects").join("p1").join("s1.jsonl"), "{\"role\":\"user\"}").unwrap();
        std::fs::write(base.join("workbuddy.db"), "db").unwrap();

        let report = scan(&roots);
        let paths: Vec<&str> = report.entries.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.iter().any(|p| p.ends_with("workbuddy.db")), "{paths:?}");
        assert!(paths.iter().any(|p| p.ends_with("projects")), "{paths:?}");
        assert!(paths.iter().any(|p| p.ends_with("s1.jsonl")), "{paths:?}");
        let file = report
            .entries
            .iter()
            .find(|e| e.name == "s1.jsonl")
            .unwrap();
        assert_eq!(file.kind, "file");
        assert_eq!(file.platform, "WorkBuddy 国内版");
        assert_eq!(file.group, "会话正文");
        assert!(file.size > 0);
    }

    #[test]
    fn delete_moves_to_trash_and_refuses_outside_paths() {
        let dir = tempfile::tempdir().unwrap();
        let roots = roots(dir.path());
        let session = roots.workbuddy(false).join("projects").join("s1.jsonl");
        std::fs::create_dir_all(session.parent().unwrap()).unwrap();
        std::fs::write(&session, "原始正文").unwrap();

        let report = delete(
            &roots,
            &[
                session.to_string_lossy().to_string(),
                dir.path().join("outside.txt").to_string_lossy().to_string(),
            ],
            dir.path(),
        );
        assert_eq!(report.deleted.len(), 1);
        assert_eq!(report.errors.len(), 1);
        assert!(!session.exists());
        let trash = dir.path().join("trash").join("session-files");
        let saved = std::fs::read_dir(trash)
            .unwrap()
            .flatten()
            .next()
            .unwrap()
            .path()
            .join("000-s1.jsonl");
        assert_eq!(std::fs::read_to_string(saved).unwrap(), "原始正文");
    }
}
