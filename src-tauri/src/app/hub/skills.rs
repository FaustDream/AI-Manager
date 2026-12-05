//! 技能库：`data/skills/<名字>/` 里放一份，部署就是复制到各平台目录。
//!
//! 归属判定只有一条：**库里有同名技能 = 这是我们部署的**。
//! 平台目录里有、库里没有的，一律当用户自己加的，不覆盖、不删除。
//! （设计稿原计划在 `hub_items` 里记 `deployed`，实际不需要——省掉一层同步。）

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::hub::targets;
use crate::app::hub::{DeployReport, Hub};
use crate::contracts::TargetKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// 单个技能最多读这么多文件参与摘要：正常技能只有几十个文件，防的是误放的大目录。
const MAX_FILES: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub files: usize,
    pub size: i64,
    pub digest: String,
    pub updated_at: i64,
    pub valid: bool,
    /// 无效原因（缺 SKILL.md 之类）
    pub reason: String,
}

impl SkillInfo {
    pub fn summary(&self) -> String {
        format!(
            "{} · {} 个文件 · {:.1} KB",
            self.name,
            self.files,
            self.size as f64 / 1024.0
        )
    }
}

pub fn library(hub: &Hub) -> PathBuf {
    data_dir(hub).join("skills")
}

fn data_dir(hub: &Hub) -> PathBuf {
    hub.data_dir()
}

/// 技能的出身：分发视图要区分「个人技能」与「收录自某软件」，而磁盘上的
/// 技能目录长得一模一样——只能另记一份索引。
///
/// 索引落在 `data/skills/.origin.json`：点开头（`scan` 会跳过），也不在某个
/// 技能目录里（部署复制时不会被带进平台）。缺项一律按「个人」处理——
/// 用户自己把目录拷进技能库，本来就是个人技能。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Origin {
    /// `manual`（手动导入 / 自行创建）或 `official`（收录自某软件）
    pub kind: String,
    /// 收录来源的平台键；手动导入为空
    pub from: String,
}

fn origin_file(hub: &Hub) -> PathBuf {
    library(hub).join(".origin.json")
}

pub fn origins(hub: &Hub) -> std::collections::BTreeMap<String, Origin> {
    std::fs::read_to_string(origin_file(hub))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 记一条来源。写盘失败只记 Warn：来源是展示用的旁证，
/// 不能因为它把一次已经成功的导入变成失败。
pub fn set_origin(hub: &Hub, name: &str, kind: &str, from: &str) {
    let mut map = origins(hub);
    map.insert(
        name.to_string(),
        Origin {
            kind: kind.to_string(),
            from: from.to_string(),
        },
    );
    let Ok(text) = serde_json::to_string_pretty(&map) else {
        return;
    };
    if let Err(e) = crate::app::fsx::write_atomic(&origin_file(hub), text.as_bytes()) {
        crate::app::log::log(
            crate::app::log::Level::Warn,
            "hub",
            format!("记录技能来源失败（{name}）：{}", e.message),
        );
    }
}

/// 删一条出身记录。留着会让已删除的技能继续出现在「收录自某软件」的统计里。
pub fn remove_origin(hub: &Hub, name: &str) {
    let mut map = origins(hub);
    if map.remove(name).is_none() {
        return;
    }
    let Ok(text) = serde_json::to_string_pretty(&map) else {
        return;
    };
    if let Err(e) = crate::app::fsx::write_atomic(&origin_file(hub), text.as_bytes()) {
        crate::app::log::log(
            crate::app::log::Level::Warn,
            "hub",
            format!("清理技能来源失败（{name}）：{}", e.message),
        );
    }
}

/// 技能名要能当目录名用：带路径分隔符或通配符的名字会写到技能库外面去。
fn check_name(name: &str) -> Result<()> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']);
    if bad {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("「{name}」不能作为技能名（不要带路径分隔符或 . 开头）"),
        ));
    }
    Ok(())
}

/// 技能目录里 SKILL.md 声明的名字，没有就退回目录名。
fn declared_name(folder: &Path) -> String {
    let text = std::fs::read_to_string(folder.join("SKILL.md")).unwrap_or_default();
    let (meta, _) = frontmatter(&text);
    if meta.trim().is_empty() {
        folder
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    } else {
        meta.trim().to_string()
    }
}

/// 扫库：只认目录，且必须有 SKILL.md。
pub fn scan(hub: &Hub) -> Vec<SkillInfo> {
    let root = library(hub);
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut out: Vec<SkillInfo> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| read_skill(&entry.path()))
        .collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

pub fn find(hub: &Hub, name: &str) -> Option<SkillInfo> {
    let path = library(hub).join(name);
    path.is_dir().then(|| read_skill(&path))
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct InstalledSkill {
    pub name: String,
    /// 在技能库里：state 是与库对账的结果（synced/stale）；
    /// 不在库里（平台自带或用户手工放置）：state = foreign
    pub in_library: bool,
    pub state: String,
    /// SKILL.md 的 description：软件分组里要能一眼看出这条是干什么的
    pub description: String,
}

/// 平台技能目录里**实际存在**的技能（软件分组按这个展示，不列整个库）。
pub fn installed(hub: &Hub, key: TargetKey) -> Vec<InstalledSkill> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(hub.skill_dir(key)) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() || !path.join("SKILL.md").is_file() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        match find(hub, &name) {
            Some(skill) => {
                let state = if digest_dir_cached(&path) == skill.digest {
                    "synced"
                } else {
                    "stale"
                };
                out.push(InstalledSkill {
                    name,
                    in_library: true,
                    state: state.into(),
                    description: skill.description,
                });
            }
            None => out.push(InstalledSkill {
                name,
                in_library: false,
                state: "foreign".into(),
                // 只读一句说明，不算摘要：分组里几十条，逐条算 SHA-256 太贵
                description: description(&path),
            }),
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    out
}

pub fn read_skill(folder: &Path) -> SkillInfo {
    let name = folder
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let updated_at = std::fs::metadata(folder)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let entry = folder.join("SKILL.md");
    if !entry.is_file() {
        return SkillInfo {
            name,
            description: String::new(),
            files: 0,
            size: 0,
            digest: String::new(),
            updated_at,
            valid: false,
            reason: "缺少 SKILL.md".into(),
        };
    }

    let text = std::fs::read_to_string(&entry).unwrap_or_default();
    let (meta_name, description) = frontmatter(&text);
    let (files, size) = walk_stats(folder);
    SkillInfo {
        name: if meta_name.is_empty() {
            name
        } else {
            meta_name
        },
        description,
        files,
        size,
        digest: digest_dir(folder),
        updated_at,
        valid: true,
        reason: String::new(),
    }
}

/// 只取描述，不算摘要：扫描平台自带技能时用——`read_skill` 会把整个目录读一遍算
/// SHA-256，只为在列表里显示一句说明，代价太大。
pub fn description(folder: &Path) -> String {
    let text = std::fs::read_to_string(folder.join("SKILL.md")).unwrap_or_default();
    frontmatter(&text).1
}

/// SKILL.md 的 frontmatter：`---` 之间 `key: value`，只取 name 与 description。
///
/// description 常写成 YAML 块标量（`description: |` + 缩进正文，官方技能里实测就有），
/// 只按单行 `key: value` 读会得到一个字面量 `|`，列表里等于没说明。
fn frontmatter(text: &str) -> (String, String) {
    let mut name = String::new();
    let mut description = String::new();
    // 正在读的块标量键：只有 description 会用到，name 出现块写法也不该吞错字段
    let mut block: Option<&'static str> = None;
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (name, description);
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        let indented = line.starts_with(' ') || line.starts_with('\t');
        if let Some(key) = block {
            if indented {
                if key == "description" && !trimmed.is_empty() {
                    if !description.is_empty() {
                        description.push(' ');
                    }
                    description.push_str(trimmed);
                }
                continue;
            }
            block = None;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        // `|` / `>` 与它们的裁剪指示符形式：值在后续缩进行里
        let block_scalar = matches!(value.as_str(), "|" | ">" | "|-" | ">-" | "|+" | ">+");
        match key.trim() {
            "name" => name = value,
            "description" => {
                description = if block_scalar { String::new() } else { value };
                if block_scalar {
                    block = Some("description");
                }
            }
            _ => {}
        }
    }
    (name, description)
}

fn walk_stats(folder: &Path) -> (usize, i64) {
    let mut files = 0usize;
    let mut size = 0i64;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    files += 1;
                    size += entry.metadata().map(|m| m.len() as i64).unwrap_or(0);
                }
                Err(_) => {}
            }
            if files > MAX_FILES {
                return (files, size);
            }
        }
    }
    (files, size)
}

/// 目录摘要：路径 + 长度 + 内容一起进 SHA-256。用来判断「平台上的副本还是不是库里的那份」。
pub fn digest_dir(folder: &Path) -> String {
    let mut items: Vec<(String, PathBuf)> = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    let rel = path
                        .strip_prefix(folder)
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    items.push((rel, path));
                }
                Err(_) => {}
            }
        }
        if items.len() > MAX_FILES {
            break;
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (rel, path) in items {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        if let Ok(bytes) = std::fs::read(&path) {
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(&bytes);
        }
        hasher.update([0u8]);
    }
    format!("{:x}", hasher.finalize())
}

/// 目录摘要的进程内缓存：轻量指纹没变就直接复用上次的 SHA-256。
/// 快照每次刷新对全部技能 × 平台各算一遍，全量读文件内容太贵；
/// 指纹含 mtime，内容一变指纹就变，不会拿旧摘要冒充新状态。
fn digest_dir_cached(folder: &Path) -> String {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (u64, String)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    let fp = fingerprint(folder);
    if let Ok(guard) = cache.lock() {
        if let Some((seen, digest)) = guard.get(folder) {
            if *seen == fp {
                return digest.clone();
            }
        }
    }
    let digest = digest_dir(folder);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(folder.to_path_buf(), (fp, digest.clone()));
    }
    digest
}

/// 廉价指纹：不读文件内容，只哈希「相对路径 + 大小 + mtime」。
///
/// 同时给「目录摘要缓存」和「实时变更签名」用：前者判断副本是否落后，
/// 后者判断文件有没有被改过，两者要的口径一致。
pub(crate) fn fingerprint(folder: &Path) -> u64 {
    fingerprint_with(folder, false)
}

/// 技能树的指纹：跳过 `.git`。
///
/// 技能库里的技能是 git 仓库，`.git/index` 会随任何 `git status` 变动——
/// 那不代表技能内容变了，不能拿来触发界面刷新与自动分发。
pub(crate) fn fingerprint_skill_tree(folder: &Path) -> u64 {
    fingerprint_with(folder, true)
}

fn fingerprint_with(folder: &Path, skip_git: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut items: Vec<(String, u64, u64)> = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    'outer: while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    let is_git = entry.file_name().to_string_lossy().as_ref() == ".git";
                    if skip_git && is_git {
                        continue;
                    }
                    stack.push(path);
                }
                Ok(_) => {
                    let Ok(meta) = entry.metadata() else { continue };
                    let rel = path
                        .strip_prefix(folder)
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default();
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    items.push((rel, meta.len(), mtime));
                }
                Err(_) => {}
            }
            if items.len() > MAX_FILES {
                break 'outer;
            }
        }
    }
    items.sort();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for item in &items {
        item.hash(&mut hasher);
    }
    hasher.finish()
}

/// 每个平台的状态：`synced` / `stale` / `missing`。
pub fn states(hub: &Hub, skill: &SkillInfo) -> Vec<(TargetKey, &'static str)> {
    targets::TARGETS
        .iter()
        .map(|target| {
            let dest = hub.skill_dir(target.key).join(&skill.name);
            if !dest.exists() {
                (target.key, "missing")
            } else if digest_dir_cached(&dest) == skill.digest {
                (target.key, "synced")
            } else {
                (target.key, "stale")
            }
        })
        .collect()
}

/// 部署到指定平台。内容一样的平台直接跳过，内容不同的报冲突（除非 overwrite）。
pub fn deploy(hub: &Hub, name: &str, keys: &[TargetKey], overwrite: bool) -> Result<DeployReport> {
    let skill = find(hub, name)
        .ok_or_else(|| AppError::new(ErrorKind::Invalid, format!("库里没有技能 {name}")))?;
    if !skill.valid {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("技能 {name} 无效：{}", skill.reason),
        ));
    }
    let digest = if skill.digest.is_empty() {
        digest_dir(&library(hub).join(name))
    } else {
        skill.digest
    };
    let source = library(hub).join(name);
    let mut report = DeployReport::default();

    for key in keys {
        let dest = hub.skill_dir(*key).join(name);
        if dest.exists() {
            let same = digest_dir_cached(&dest) == digest;
            if same {
                report.push(true, targets::key_name(*key), "已是最新", &dest, false);
                continue;
            }
            if !overwrite {
                report.push(
                    false,
                    targets::key_name(*key),
                    "平台已有同名技能，未覆盖",
                    &dest,
                    true,
                );
                continue;
            }
            // 覆盖前先把旧副本备份进回收站（与 remove 同口径）：万一库里那份不对、
            // 或用户手改过平台副本，直接删掉就再无退路。备份失败就不覆盖——
            // 绝在没有退路的情况下删用户的东西。
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f").to_string();
            let saved = crate::app::paths::data_dir()
                .join("trash")
                .join(format!("platform-skills-{}", targets::key_name(*key)))
                .join(&stamp)
                .join(name);
            if copy_tree(&dest, &saved).is_err() {
                report.push(
                    false,
                    targets::key_name(*key),
                    "旧副本备份到回收站失败，未覆盖",
                    &dest,
                    false,
                );
                continue;
            }
            // 备份成功后再挪走旧副本：直接被占用时删不掉，复制会写一半
            if crate::app::fsx::remove_path(&dest).is_err() {
                report.push(
                    false,
                    targets::key_name(*key),
                    "旧副本删不掉（客户端可能在用）",
                    &dest,
                    false,
                );
                continue;
            }
        }
        match copy_tree(&source, &dest) {
            Ok(()) => report.push(true, targets::key_name(*key), "已同步", &dest, false),
            Err(e) => report.push(false, targets::key_name(*key), e.message, &dest, false),
        }
    }
    Ok(report)
}

/// 启动自动同步：把「本工具部署过、但内容落后于库」的平台副本按库版本刷新。
///
/// 判定口径：
/// 「库里有」不等于「应该到处都在」，**missing 不自动铺**，部署到哪些平台
/// 仍由用户在界面里显式选。MCP 不参与：没有中心 MCP 库，无法判断归属。
pub fn sync_all(hub: &Hub) -> DeployReport {
    let mut report = DeployReport::default();
    for skill in scan(hub).into_iter().filter(|s| s.valid) {
        for (key, state) in states(hub, &skill) {
            if state != "stale" {
                continue;
            }
            let one = deploy(hub, &skill.name, &[key], true).unwrap_or_default();
            report.steps.extend(one.steps);
        }
    }
    report
}

/// 从平台移除。只动库里有同名技能的副本（= 我们部署的）。
pub fn remove(hub: &Hub, name: &str, keys: &[TargetKey]) -> DeployReport {
    let ours = library(hub).join(name).is_dir();
    let mut report = DeployReport::default();
    for key in keys {
        let dest = hub.skill_dir(*key).join(name);
        if !ours {
            report.push(
                false,
                targets::key_name(*key),
                "库里没有这个技能，不敢删",
                &dest,
                false,
            );
            continue;
        }
        if !dest.exists() {
            report.push(true, targets::key_name(*key), "本来就没有", &dest, false);
            continue;
        }
        // 先进回收站再删：跨盘符不能 rename，用「复制 + 删除」，
        // 复制失败就直接放弃，绝不在半路上把平台上的副本删掉
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f").to_string();
        let saved = crate::app::paths::data_dir()
            .join("trash")
            .join(format!("platform-skills-{}", targets::key_name(*key)))
            .join(&stamp)
            .join(name);
        match copy_tree(&dest, &saved) {
            Ok(()) => match crate::app::fsx::remove_path(&dest) {
                Ok(()) => report.push(
                    true,
                    targets::key_name(*key),
                    format!("已移到回收站：{}", saved.display()),
                    &dest,
                    false,
                ),
                // 回收站副本已在，但平台上的副本没删掉：必须如实报失败，
                // 否则用户以为删干净了，下次同步又会把它部署回去
                Err(e) => report.push(
                    false,
                    targets::key_name(*key),
                    format!(
                        "平台目录删除失败（副本已存回收站 {}）：{}",
                        saved.display(),
                        e.message
                    ),
                    &dest,
                    false,
                ),
            },
            Err(e) => report.push(
                false,
                targets::key_name(*key),
                format!("备份到回收站失败：{}", e.message),
                &dest,
                false,
            ),
        }
    }
    report
}

/// 统一删除：技能库和所有平台的同名技能一起移走。
///
/// 与 `remove` 不同，这里不要求「库里有才算我们的」——平台自带、用户自己放的
/// 副本也在删除范围内。每一份（含库里那份）都先复制进回收站再删：备份失败就
/// 跳过那一处，绝不在没有退路的情况下删用户的东西。
pub fn delete(hub: &Hub, name: &str) -> Result<DeployReport> {
    check_name(name)?;
    let mut report = DeployReport::default();

    let source = library(hub).join(name);
    if source.is_dir() {
        let saved = trash_path(hub, "library", name);
        match copy_tree(&source, &saved) {
            Ok(()) => match crate::app::fsx::remove_path(&source) {
                Ok(()) => report.push(
                    true,
                    "分发库",
                    format!("已移到回收站：{}", saved.display()),
                    &source,
                    false,
                ),
                Err(e) => report.push(
                    false,
                    "分发库",
                    format!("库中副本删除失败（备份在 {}）：{}", saved.display(), e.message),
                    &source,
                    false,
                ),
            },
            Err(e) => report.push(
                false,
                "分发库",
                format!("库中副本备份到回收站失败，未删除：{}", e.message),
                &source,
                false,
            ),
        }
    } else {
        report.push(true, "分发库", "库里没有", &source, false);
    }

    for target in targets::TARGETS {
        let key = targets::key_name(target.key);
        let dest = hub.skill_dir(target.key).join(name);
        // 只删真正的技能目录：同名但不是技能的文件夹不能顺手带走
        if !dest.is_dir() || !dest.join("SKILL.md").is_file() {
            report.push(true, key, "本来就没有", &dest, false);
            continue;
        }
        let saved = trash_path(hub, &format!("platform-skills-{key}"), name);
        match copy_tree(&dest, &saved) {
            Ok(()) => match crate::app::fsx::remove_path(&dest) {
                Ok(()) => report.push(
                    true,
                    key,
                    format!("已移到回收站：{}", saved.display()),
                    &dest,
                    false,
                ),
                Err(e) => report.push(
                    false,
                    key,
                    format!("平台副本删除失败（备份在 {}）：{}", saved.display(), e.message),
                    &dest,
                    false,
                ),
            },
            Err(e) => report.push(
                false,
                key,
                format!("备份到回收站失败，未删除：{}", e.message),
                &dest,
                false,
            ),
        }
    }

    // 库副本没删掉时留住出身记录，免得技能还在库里却变成了「个人技能」
    if !source.exists() {
        remove_origin(hub, name);
    }
    Ok(report)
}

/// 回收站里一次删除的落点：`data/trash/<tag>/<批次>/<技能名>`。
/// 批次带毫秒，避免同一秒内连续删除两个同名技能互相覆盖备份。
fn trash_path(hub: &Hub, tag: &str, name: &str) -> PathBuf {
    let stamp = chrono::Local::now()
        .format("%Y%m%d-%H%M%S%.3f")
        .to_string();
    hub.data_dir().join("trash").join(tag).join(stamp).join(name)
}

/// 从平台导入一份技能进库（库里已有同名则报错，不覆盖）。
pub fn import(hub: &Hub, key: TargetKey, name: &str) -> Result<SkillInfo> {
    let source = hub.skill_dir(key).join(name);
    if !source.is_dir() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("{} 上没有技能 {name}", targets::label(key)),
        ));
    }
    if !source.join("SKILL.md").is_file() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("{name} 没有 SKILL.md，不像是一个技能"),
        ));
    }
    let dest = library(hub).join(name);
    if dest.exists() {
        return Err(AppError::new(
            ErrorKind::Conflict,
            format!("库里已经有 {name}"),
        ));
    }
    std::fs::create_dir_all(library(hub))
        .map_err(|e| AppError::new(ErrorKind::Io, format!("建技能库失败：{e}")))?;
    copy_tree(&source, &dest)?;
    let info = read_skill(&dest);
    set_origin(hub, &info.name, "official", targets::key_name(key));
    Ok(info)
}

/// 手动导入：把一个本地技能目录整份复制进技能库。
///
/// 目标目录名取 SKILL.md 里声明的 name（没有才退回目录名）：`read_skill` 用
/// frontmatter 的 name 作为技能名，两者不一致时部署会按显示名找不到目录。
pub fn import_local(hub: &Hub, path: &Path) -> Result<SkillInfo> {
    if !path.is_dir() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("{} 不是一个目录", path.display()),
        ));
    }
    if !path.join("SKILL.md").is_file() {
        return Err(AppError::new(
            ErrorKind::Invalid,
            "目录里没有 SKILL.md，不像是一个技能（技能目录的根上必须有它）",
        ));
    }
    let name = declared_name(path);
    check_name(&name)?;
    // 防手滑选到整个盘：正常技能几十个文件，超过上限的目录基本不是技能
    let (files, _) = walk_stats(path);
    if files > MAX_FILES {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("这个目录有 {files} 个以上文件，不像是一个技能，没有导入"),
        ));
    }
    let dest = library(hub).join(&name);
    if dest.exists() {
        return Err(AppError::new(
            ErrorKind::Conflict,
            format!("库里已经有 {name}"),
        ));
    }
    std::fs::create_dir_all(library(hub))
        .map_err(|e| AppError::new(ErrorKind::Io, format!("建技能库失败：{e}")))?;
    copy_tree(path, &dest)?;
    set_origin(hub, &name, "manual", "");
    Ok(read_skill(&dest))
}

/// 手动创建：把一段 SKILL.md 正文落成库里的一个技能。
///
/// 正文没写 frontmatter 就补一段只有 name 的——各软件的技能列表靠它显示名字。
pub fn create(hub: &Hub, name: &str, text: &str) -> Result<SkillInfo> {
    let name = name.trim();
    check_name(name)?;
    if text.trim().is_empty() {
        return Err(AppError::new(ErrorKind::Invalid, "SKILL.md 正文是空的"));
    }
    let dest = library(hub).join(name);
    if dest.exists() {
        return Err(AppError::new(
            ErrorKind::Conflict,
            format!("库里已经有 {name}"),
        ));
    }
    std::fs::create_dir_all(&dest)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("建技能目录失败：{e}")))?;
    let body = if text.trim_start().starts_with("---") {
        text.to_string()
    } else {
        format!("---\nname: {name}\n---\n\n{}", text.trim_start())
    };
    crate::app::fsx::write_atomic(&dest.join("SKILL.md"), body.as_bytes())?;
    set_origin(hub, name, "manual", "");
    Ok(read_skill(&dest))
}

/// 批量导入结果：成功的名字 + 逐条失败原因。
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportReport {
    pub imported: Vec<String>,
    pub errors: Vec<String>,
}

impl ImportReport {
    pub fn summary(&self) -> String {
        let mut text = format!("已导入 {} 个技能", self.imported.len());
        if !self.errors.is_empty() {
            text.push_str(&format!("，{} 个失败", self.errors.len()));
        }
        text
    }
}

/// 一次导入多个：逐条调 `import`，单条失败不影响其余。
pub fn import_many(hub: &Hub, key: TargetKey, names: &[String]) -> ImportReport {
    let mut report = ImportReport::default();
    for name in names {
        match import(hub, key, name) {
            Ok(info) => report.imported.push(info.name),
            Err(e) => report.errors.push(format!("{name}：{}", e.message)),
        }
    }
    report
}

/// 各平台 `skills/` 下现有的技能名，供「从平台导入」挑。
pub fn platform_skills(hub: &Hub) -> Vec<(TargetKey, String)> {
    let mut out = Vec::new();
    for target in targets::TARGETS {
        let Ok(entries) = std::fs::read_dir(hub.skill_dir(target.key)) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path().is_dir() && entry.path().join("SKILL.md").is_file() {
                out.push((target.key, entry.file_name().to_string_lossy().to_string()));
            }
        }
    }
    out
}

fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("建目录失败：{e}")))?;
    let entries = std::fs::read_dir(src)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("读技能目录失败：{e}")))?;
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(|e| {
                AppError::new(ErrorKind::Io, format!("复制 {} 失败：{e}", from.display()))
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub(dir: &Path) -> Hub {
        Hub::at(
            dir.join("home"),
            dir.join("appdata"),
            dir.join("localdata"),
            dir.join("data"),
        )
    }

    fn seed_skill(hub: &Hub, name: &str, body: &str) -> PathBuf {
        let path = library(hub).join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: 测试用\n---\n\n{body}\n"),
        )
        .unwrap();
        path
    }

    #[test]
    fn scan_reads_frontmatter_and_flags_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        seed_skill(&hub, "pdf-reader", "读 PDF");
        std::fs::create_dir_all(library(&hub).join("broken")).unwrap();

        let list = scan(&hub);
        assert_eq!(list.len(), 2);
        let ok = list.iter().find(|s| s.name == "pdf-reader").unwrap();
        assert!(ok.valid);
        assert_eq!(ok.description, "测试用");
        assert!(ok.files >= 1);
        assert!(!ok.digest.is_empty());
        let broken = list.iter().find(|s| !s.valid).unwrap();
        assert!(broken.reason.contains("SKILL.md"));
    }

    /// 官方技能的 description 常是 YAML 块标量，按单行读只会得到一个 `|`。
    #[test]
    fn frontmatter_reads_block_scalar_description() {
        let text = "---\nname: frontend-dev\ndescription: |\n  Builds landing pages,\n  dashboards.\nlicense: MIT\n---\n\n正文";
        let (name, description) = frontmatter(text);
        assert_eq!(name, "frontend-dev");
        assert_eq!(description, "Builds landing pages, dashboards.");
    }

    #[test]
    fn deploy_then_conflict_then_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        seed_skill(&hub, "pdf-reader", "v1");

        let first = deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], false).unwrap();
        assert_eq!(first.done(), 1);
        let dest = hub.skill_dir(TargetKey::QoderCn).join("pdf-reader");
        assert!(dest.join("SKILL.md").is_file());

        // 已是最新：重复部署不复制，也不报冲突
        let again = deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], false).unwrap();
        assert_eq!(again.done(), 1);
        assert!(again.conflicts().is_empty());
        assert!(again.steps[0].message.contains("已是最新"));

        // 平台侧被改过 → 不覆盖，报冲突，内容保持原样
        std::fs::write(dest.join("SKILL.md"), "外面改的").unwrap();
        let conflict = deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], false).unwrap();
        assert_eq!(conflict.done(), 0);
        assert_eq!(conflict.conflicts(), vec!["qoder_cn"]);
        assert_eq!(
            std::fs::read_to_string(dest.join("SKILL.md")).unwrap(),
            "外面改的"
        );

        // 用户确认后覆盖
        let forced = deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], true).unwrap();
        assert_eq!(forced.done(), 1);
        assert!(std::fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("v1"));
    }

    /// 覆盖部署必须先把平台上的旧副本备份进回收站：用户手改的版本不能无退路地被盖掉。
    #[test]
    fn overwrite_deploy_backs_up_old_copy_to_trash() {
        let dir = tempfile::tempdir().unwrap();
        // 回收站落在全局 data_dir：测试注入到临时目录，绝不碰真实数据（红线 2）
        crate::app::paths::set_data_dir_for_test(dir.path());
        let hub = hub(dir.path());
        seed_skill(&hub, "pdf-reader", "v1");
        deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], false).unwrap();

        // 用户在平台侧手改这份副本
        let dest = hub.skill_dir(TargetKey::QoderCn).join("pdf-reader");
        std::fs::write(dest.join("SKILL.md"), "用户手改的内容").unwrap();

        // 强制覆盖：平台副本被刷回库版本
        let forced = deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], true).unwrap();
        assert_eq!(forced.done(), 1);
        assert!(std::fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("v1"));

        // 用户手改的旧副本原样躺在回收站里，可捞回
        let trash = crate::app::paths::data_dir()
            .join("trash")
            .join("platform-skills-qoder_cn");
        let batches: Vec<_> = std::fs::read_dir(&trash)
            .expect("覆盖前应留下回收站批次")
            .flatten()
            .map(|e| e.path())
            .collect();
        assert!(!batches.is_empty(), "覆盖前应有一个回收站批次");
        let backed_up = batches.iter().any(|batch| {
            let file = batch.join("pdf-reader").join("SKILL.md");
            file.is_file()
                && std::fs::read_to_string(&file)
                    .map(|t| t.contains("用户手改的内容"))
                    .unwrap_or(false)
        });
        assert!(backed_up, "用户手改的旧副本应原样备份在回收站里");
    }

    #[test]
    fn remove_only_touches_skills_in_library() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        seed_skill(&hub, "pdf-reader", "v1");
        deploy(&hub, "pdf-reader", &[TargetKey::WorkBuddy], false).unwrap();

        let report = remove(&hub, "pdf-reader", &[TargetKey::WorkBuddy]);
        assert_eq!(report.done(), 1);
        assert!(!hub
            .skill_dir(TargetKey::WorkBuddy)
            .join("pdf-reader")
            .exists());

        // 库里没有的技能：一个字节都不动
        let foreign = hub.skill_dir(TargetKey::TraeCn).join("别人的技能");
        std::fs::create_dir_all(&foreign).unwrap();
        let report = remove(&hub, "别人的技能", &[TargetKey::TraeCn]);
        assert_eq!(report.done(), 0);
        assert!(foreign.exists(), "不是我们部署的不能删");
    }

    #[test]
    fn sync_all_refreshes_stale_but_never_deploys_missing() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        seed_skill(&hub, "pdf-reader", "v1");
        deploy(&hub, "pdf-reader", &[TargetKey::QoderCn], false).unwrap();

        // 库更新 → 自动同步把已部署的平台副本刷成库版本
        std::fs::write(
            library(&hub).join("pdf-reader").join("SKILL.md"),
            "---\nname: pdf-reader\ndescription: 测试用\n---\n\nv2\n",
        )
        .unwrap();
        let report = sync_all(&hub);
        assert_eq!(report.done(), 1, "只刷新已部署的那一个平台");
        assert!(std::fs::read_to_string(
            hub.skill_dir(TargetKey::QoderCn)
                .join("pdf-reader")
                .join("SKILL.md")
        )
        .unwrap()
        .contains("v2"));

        // missing 的平台不会被自动铺——部署目标是用户显式选的
        assert!(!hub.skill_dir(TargetKey::ZCode).join("pdf-reader").exists());

        // 平台自带、库里没有的技能：同步根本看不见它
        let foreign = hub.skill_dir(TargetKey::TraeCn).join("别人的技能");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("SKILL.md"), "---\nname: 别人的技能\n---\n").unwrap();
        let again = sync_all(&hub);
        assert!(again
            .steps
            .iter()
            .all(|s| !s.message.contains("别人的技能")));
    }

    #[test]
    fn import_refuses_to_overwrite_library_copy() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let from_platform = hub.skill_dir(TargetKey::ZCode).join("web-search");
        std::fs::create_dir_all(&from_platform).unwrap();
        std::fs::write(
            from_platform.join("SKILL.md"),
            "---\nname: web-search\n---\n",
        )
        .unwrap();

        let imported = import(&hub, TargetKey::ZCode, "web-search").unwrap();
        assert_eq!(imported.name, "web-search");
        assert!(library(&hub).join("web-search").join("SKILL.md").exists());
        // 从软件收进来的技能，出身记成「收录自 ZCode」
        let origin = origins(&hub).get("web-search").cloned().unwrap();
        assert_eq!(origin.kind, "official");
        assert_eq!(origin.from, "zcode");

        let again = import(&hub, TargetKey::ZCode, "web-search").unwrap_err();
        assert_eq!(again.message, "库里已经有 web-search");
    }

    /// 手动导入本地目录：目标目录名取 SKILL.md 声明的 name，
    /// 否则库里的「显示名」和「目录名」不一致，部署时按显示名找不到目录。
    #[test]
    fn local_folder_import_follows_the_declared_name() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let src = dir.path().join("my-folder");
        std::fs::create_dir_all(src.join("assets")).unwrap();
        std::fs::write(
            src.join("SKILL.md"),
            "---\nname: pdf-reader\ndescription: 读 PDF\n---\n\n正文\n",
        )
        .unwrap();
        std::fs::write(src.join("assets").join("a.txt"), "x").unwrap();

        let info = import_local(&hub, &src).unwrap();
        assert_eq!(info.name, "pdf-reader");
        assert!(library(&hub)
            .join("pdf-reader")
            .join("assets")
            .join("a.txt")
            .is_file());
        assert_eq!(
            origins(&hub).get("pdf-reader").map(|o| o.kind.clone()),
            Some("manual".to_string())
        );

        // 再导一次同名：报冲突，不覆盖
        let again = import_local(&hub, &src).unwrap_err();
        assert_eq!(again.kind, ErrorKind::Conflict);

        // 不是技能目录的路径要说清原因
        let empty = dir.path().join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(import_local(&hub, &empty)
            .unwrap_err()
            .message
            .contains("SKILL.md"));
    }

    #[test]
    fn create_writes_skill_md_and_fills_frontmatter() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let info = create(&hub, "my-skill", "## 用法\n随便写").unwrap();
        assert!(info.valid);
        assert_eq!(info.name, "my-skill");
        let text =
            std::fs::read_to_string(library(&hub).join("my-skill").join("SKILL.md")).unwrap();
        assert!(text.starts_with("---\nname: my-skill\n---"), "{text}");

        // 名字会变成目录名：带路径分隔符的一律拒
        assert!(create(&hub, "../evil", "x").is_err());
        assert!(create(&hub, "dup", "   ").is_err());
    }

    /// 统一删除：库、已部署副本、平台自带的同名副本一次清掉，出身记录也不留。
    #[test]
    fn delete_removes_library_and_every_platform_copy() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        seed_skill(&hub, "pdf-reader", "v1");
        set_origin(&hub, "pdf-reader", "official", "qoder_cn");
        deploy(
            &hub,
            "pdf-reader",
            &[TargetKey::QoderCn, TargetKey::WorkBuddy],
            false,
        )
        .unwrap();
        // 平台自带、库里没有的那份也在删除范围内
        let foreign = hub.skill_dir(TargetKey::TraeCn).join("foreign-skill");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("SKILL.md"), "---\nname: foreign-skill\n---\n").unwrap();

        let report = delete(&hub, "pdf-reader").unwrap();
        assert_eq!(report.failed(), 0, "{}", report.summary());
        assert!(!library(&hub).join("pdf-reader").exists());
        assert!(!hub
            .skill_dir(TargetKey::QoderCn)
            .join("pdf-reader")
            .exists());
        assert!(!hub
            .skill_dir(TargetKey::WorkBuddy)
            .join("pdf-reader")
            .exists());
        assert!(!origins(&hub).contains_key("pdf-reader"));

        let report = delete(&hub, "foreign-skill").unwrap();
        assert_eq!(report.failed(), 0, "{}", report.summary());
        assert!(!foreign.exists(), "平台自带的副本也要删");

        // 每份被删的副本都能在回收站里捞回
        let trash = dir.path().join("data").join("trash");
        for tag in ["library", "platform-skills-qoder_cn", "platform-skills-trae_cn"] {
            assert!(
                trash.join(tag).read_dir().unwrap().next().is_some(),
                "{tag} 下应有回收站副本"
            );
        }
    }

    #[test]
    fn delete_rejects_traversal_name() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        assert!(delete(&hub, "../evil").is_err());
        assert!(delete(&hub, "").is_err());
    }
}
