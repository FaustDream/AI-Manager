//! 技能与 MCP 的目标平台（P5）。
//!
//! 这一层只做两件事：**路径**（`targets.rs` 的常量表）与 **MCP 配置的读写**
//! （`mcp.rs` 的格式转换）。技能库与部署在 `skills.rs`。
//!
//! 不建数据库表：「这条是不是本工具写的」靠写进配置里的 `_aimanager` 标记判断，
//! 比在本地库记一份 deployed 更经得起用户手动改配置。代价是别人的配置里
//! 不会有这个标记，正好符合契约 16 的诉求。

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub ok: bool,
    pub target: String,
    pub message: String,
    pub path: String,
    /// 目标已有同名但内容不同：需要用户确认后才能覆盖
    pub conflict: bool,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Default, Serialize)]
pub struct DeployReport {
    pub steps: Vec<Step>,
}

impl DeployReport {
    fn push(
        &mut self,
        ok: bool,
        target: &str,
        message: impl Into<String>,
        path: &Path,
        conflict: bool,
    ) {
        self.steps.push(Step {
            ok,
            target: target.to_string(),
            message: message.into(),
            path: path.display().to_string(),
            conflict,
        });
    }

    pub fn done(&self) -> usize {
        self.steps.iter().filter(|s| s.ok).count()
    }

    pub fn failed(&self) -> usize {
        self.steps.iter().filter(|s| !s.ok).count()
    }

    /// 第一条失败原因：日志里必须带得出「为什么」，否则「3 个失败」等于没说。
    pub fn first_error(&self) -> Option<String> {
        self.steps
            .iter()
            .find(|s| !s.ok)
            .map(|s| format!("{}：{}", s.target, s.message))
    }

    pub fn conflicts(&self) -> Vec<&str> {
        self.steps
            .iter()
            .filter(|s| s.conflict)
            .map(|s| s.target.as_str())
            .collect()
    }

    pub fn summary(&self) -> String {
        let mut text = format!("{} 个平台成功", self.done());
        let failed = self.failed();
        if failed > 0 {
            text.push_str(&format!("，{failed} 个失败"));
        }
        let conflicts = self.conflicts();
        if !conflicts.is_empty() {
            text.push_str(&format!(
                "，{} 个冲突（{}）",
                conflicts.len(),
                conflicts.join("、")
            ));
        }
        text
    }
}

pub mod mcp;
pub mod skills;
pub mod targets;

pub use skills::{import_many, ImportReport};

use crate::app::error::{AppError, ErrorKind, Result};
use crate::app::paths;
use crate::contracts::{HubStore, McpEntry, TargetKey};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub struct Hub {
    home: PathBuf,
    appdata: PathBuf,
    /// `%LOCALAPPDATA%`：豆包的技能目录在这一支下（Roaming 里没有）
    localdata: PathBuf,
    data: PathBuf,
    /// MCP 名字清单：不带 `_aimanager` 标记的既有条目也算本工具管的，
    /// 光看标记会把用户已有的条目全判成「别人写的」，那就一条都管不了。
    legacy_mcp: std::collections::HashSet<String>,
}

impl Hub {
    pub fn system() -> Self {
        Self::at(
            paths::home(),
            appdata_dir(),
            localdata_dir(),
            paths::data_dir(),
        )
    }

    pub fn at(home: PathBuf, appdata: PathBuf, localdata: PathBuf, data: PathBuf) -> Self {
        let legacy_mcp = read_legacy_mcp(&data);
        Self {
            home,
            appdata,
            localdata,
            data,
            legacy_mcp,
        }
    }

    /// 这条 MCP 算不算「本工具的」：要么带标记，要么在既有 MCP 名字清单里。
    pub fn owns_mcp(&self, name: &str, body: &serde_json::Value) -> bool {
        mcp::written_by_us(body) || self.legacy_mcp.contains(name)
    }

    pub fn skill_dir(&self, key: TargetKey) -> PathBuf {
        targets::skill_dir(&self.home, &self.appdata, &self.localdata, key)
    }

    /// MCP 配置文件路径。**None = 这个平台没有可写的本地 MCP 配置**（豆包），
    /// 调用方必须跳过，不能退化成「写到家目录」。
    pub fn mcp_path(&self, key: TargetKey) -> Option<PathBuf> {
        targets::mcp_file(&self.home, &self.appdata, &self.localdata, key)
    }

    /// 要写 MCP 时必须拿到路径：没有就明确报「不支持」，而不是静默不写。
    fn require_mcp_path(&self, key: TargetKey) -> crate::app::error::Result<PathBuf> {
        self.mcp_path(key).ok_or_else(|| {
            crate::app::error::AppError::new(
                crate::app::error::ErrorKind::Unsupported,
                format!(
                    "{} 没有可写的本地 MCP 配置（只在应用内管理）",
                    targets::label(key)
                ),
            )
        })
    }

    /// 数据目录（技能库与回收站都在它下面）。
    pub fn data_dir(&self) -> PathBuf {
        self.data.clone()
    }

    /// 技能库：`data/skills/`。
    pub fn skills(&self) -> Vec<crate::app::hub::skills::SkillInfo> {
        skills::scan(self)
    }
}

/// 既有 `data/hub.json` 里 `mcp` 的键：那批条目归我们管。
fn read_legacy_mcp(data: &Path) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let Ok(text) = std::fs::read_to_string(data.join("hub.json")) else {
        return out;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return out;
    };
    if let Some(map) = value.get("mcp").and_then(|v| v.as_object()) {
        out.extend(map.keys().cloned());
    }
    out
}

fn appdata_dir() -> PathBuf {
    std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| paths::home().join("AppData").join("Roaming"))
}

fn localdata_dir() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| paths::home().join("AppData").join("Local"))
}

impl HubStore for Hub {
    fn target_dir(&self, key: TargetKey) -> PathBuf {
        self.skill_dir(key)
    }

    fn to_platform(&self, entry: &McpEntry, key: TargetKey) -> serde_json::Value {
        mcp::to_platform(entry, key)
    }

    fn from_platform(&self, raw: &serde_json::Value, key: TargetKey) -> Result<McpEntry> {
        mcp::from_platform(raw, key)
    }

    /// 契约 16：同名条目存在且没有我们的标记 → 冲突，绝不覆盖。
    fn check_conflict(&self, name: &str, key: TargetKey) -> Result<()> {
        // 没有可写配置文件的平台没有「冲突」可言
        let Some(path) = self.mcp_path(key) else {
            return Ok(());
        };
        let root = mcp::read_config(&path);
        if let Some(body) = mcp::entries_of(&root, key).get(name) {
            if !self.owns_mcp(name, body) {
                return Err(AppError::new(
                    ErrorKind::Conflict,
                    format!("{name} 已存在且不是本工具写入"),
                ));
            }
        }
        Ok(())
    }
}

/// 平台键的字符串形式（文件名与界面 key 共用）。
pub fn key_name(key: TargetKey) -> &'static str {
    targets::key_name(key)
}

/// 把一条 MCP 写进某个平台的配置文件：冲突检测 → 读 → 改 → 写。
pub fn write_entry(hub: &Hub, entry: &McpEntry, key: TargetKey) -> Result<()> {
    hub.check_conflict(&entry.name, key)?;

    let path = hub.require_mcp_path(key)?;
    let mut root = mcp::read_config(&path);
    let body = mcp::to_platform(entry, key);
    let body = mcp::entries_of(&body, key)
        .get(&entry.name)
        .cloned()
        .unwrap_or(serde_json::Value::Null);

    if !root.is_object() {
        root = serde_json::json!({});
    }
    let container = mcp::container(key);
    insert(&mut root, container, &entry.name, body);

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| AppError::new(ErrorKind::Io, format!("建目录失败：{e}")))?;
    }
    let text = serde_json::to_string_pretty(&root)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("序列化失败：{e}")))?;
    crate::app::fsx::write_atomic(&path, text.as_bytes())?;
    Ok(())
}

fn insert(root: &mut serde_json::Value, container: &[&str], name: &str, body: serde_json::Value) {
    let mut node = root;
    for part in container {
        if !node.is_object() {
            *node = serde_json::json!({});
        }
        node = node
            .as_object_mut()
            .expect("上面刚保证是对象")
            .entry(part.to_string())
            .or_insert_with(|| serde_json::json!({}));
    }
    if !node.is_object() {
        *node = serde_json::json!({});
    }
    node.as_object_mut()
        .expect("上面刚保证是对象")
        .insert(name.to_string(), body);
}

/// 从一份平台配置里摘掉同名条目，不检查归属。返回是否真的删掉。
fn drop_entry(root: &mut serde_json::Value, key: TargetKey, name: &str) -> bool {
    let container = mcp::container(key);
    let mut node = root;
    for part in container {
        match node.get_mut(*part) {
            Some(next) => node = next,
            None => return false,
        }
    }
    node.as_object_mut()
        .map(|map| map.remove(name).is_some())
        .unwrap_or(false)
}

/// 从配置文件里拿掉一条（只拿本工具写的，别人的不动）。
pub fn remove_entry(hub: &Hub, name: &str, key: TargetKey) -> Result<bool> {
    hub.check_conflict(name, key)?;
    // 没有配置文件的平台：本来就没有可删的
    let Some(path) = hub.mcp_path(key) else {
        return Ok(false);
    };
    if !path.exists() {
        return Ok(false);
    }
    let mut root = mcp::read_config(&path);
    if !drop_entry(&mut root, key, name) {
        return Ok(false);
    }
    let text = serde_json::to_string_pretty(&root)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("序列化失败：{e}")))?;
    crate::app::fsx::write_atomic(&path, text.as_bytes())?;
    Ok(true)
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
/// 界面需要的全部数据：技能 + MCP + 平台清单。一次读完，避免多次往返。
#[derive(Debug, Clone, Serialize)]
pub struct HubSnapshot {
    pub skills: Vec<SkillRow>,
    pub mcp: Vec<McpRow>,
    pub targets: Vec<TargetInfo>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct SkillRow {
    pub name: String,
    pub description: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub files: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub size: i64,
    pub valid: bool,
    pub reason: String,
    /// 出身：`manual`（手动导入 / 自行创建）或 `official`（收录自某软件）
    pub origin: String,
    /// 收录来源的平台键；手动导入为空。界面据此把「个人」和「收录自 Qoder CN」分开
    pub origin_target: String,
    /// [(平台键, synced|stale|missing)]
    pub states: Vec<(String, &'static str)>,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct McpRow {
    pub name: String,
    pub command: String,
    pub disabled: bool,
    /// 出现在哪些平台的配置里（只有本工具写的才算「部署到」）
    pub targets: Vec<String>,
    /// 该条目实际出现在哪些平台（含非本工具写入的），平台视图按这个过滤
    pub present: Vec<String>,
    /// 有同名条目但不是本工具写的：界面要标出来，避免用户以为可以随便删
    pub foreign: bool,
}

#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export, export_to = "../../src/lib/types/"))]
#[derive(Debug, Clone, Serialize)]
pub struct TargetInfo {
    pub key: String,
    pub label: String,
    pub skill_dir: String,
    pub mcp_file: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub skills: usize,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub mcp: usize,
    /// 平台技能目录里实际存在的技能（分发部署的 + 平台自带的）
    pub installed: Vec<skills::InstalledSkill>,
}

pub fn snapshot(hub: &Hub) -> HubSnapshot {
    let origins = skills::origins(hub);
    let skills = skills::scan(hub)
        .into_iter()
        .map(|info| {
            let origin = origins.get(&info.folder).cloned().unwrap_or_default();
            SkillRow {
                states: skills::states(hub, &info)
                    .into_iter()
                    .map(|(key, state)| (targets::key_name(key).to_string(), state))
                    .collect(),
                origin: if origin.kind.is_empty() {
                    "manual".to_string()
                } else {
                    origin.kind
                },
                origin_target: origin.from,
                name: info.name,
                description: info.description,
                files: info.files,
                size: info.size,
                valid: info.valid,
                reason: info.reason,
            }
        })
        .collect();

    // MCP：按名字合并各平台，记下出现在哪、有没有别人的同名条目
    let mut merged: std::collections::BTreeMap<String, McpRow> = std::collections::BTreeMap::new();
    let mut target_infos = Vec::new();
    for target in targets::TARGETS {
        let key = targets::key_name(target.key);
        // 没有可写 MCP 配置的平台（豆包）：读空对象，不参与合并
        let root = match hub.mcp_path(target.key) {
            Some(path) => mcp::read_config(&path),
            None => serde_json::json!({}),
        };
        let entries = mcp::entries_of(&root, target.key);
        let mut own = 0;
        for (name, body) in &entries {
            let ours = hub.owns_mcp(name, body);
            let entry = merged.entry(name.clone()).or_insert_with(|| {
                // 停用字段各平台的写法不同（ZCode 是 enabled 取反，其余是 disabled），
                // 必须经 from_body 按 style 解析——手拆会把正常条目全显示成「停用」
                let parsed = mcp::from_body(name, body, target.key);
                McpRow {
                    name: name.clone(),
                    command: parsed.command.unwrap_or_default(),
                    disabled: parsed.disabled,
                    targets: Vec::new(),
                    present: Vec::new(),
                    foreign: false,
                }
            });
            // 不管是谁写的，这条都出现在该平台里
            if !entry.present.iter().any(|t| t == key) {
                entry.present.push(key.to_string());
            }
            if ours {
                own += 1;
                if !entry.targets.iter().any(|t| t == key) {
                    entry.targets.push(key.to_string());
                }
            } else {
                entry.foreign = true;
            }
        }
        let skill_count = std::fs::read_dir(hub.skill_dir(target.key))
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().is_dir() && e.path().join("SKILL.md").is_file())
                    .count()
            })
            .unwrap_or(0);
        target_infos.push(TargetInfo {
            key: key.to_string(),
            label: target.label.to_string(),
            skill_dir: hub.skill_dir(target.key).display().to_string(),
            // 没有可写 MCP 配置的平台给空串：界面据此显示「该客户端只在应用内管理 MCP」
            mcp_file: hub
                .mcp_path(target.key)
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
            skills: skill_count,
            mcp: own,
            installed: skills::installed(hub, target.key),
        });
    }

    HubSnapshot {
        skills,
        mcp: merged.into_values().collect(),
        targets: target_infos,
    }
}

/// 技能 / MCP 的变更签名：文件一变，签名就变。
///
/// 为什么不用文件监听：Windows 上网络盘与杀软都可能吞事件，轮询一个只 stat
/// 不读内容的元数据指纹更简单可靠。拆成两段是为了区分「库里变了」和
/// 「平台上变了」——前者要重新分发，后者只需要刷新界面。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Signature {
    /// 技能库 `data/skills` 的指纹
    pub library: u64,
    /// 各平台技能目录 + MCP 配置文件的指纹
    pub targets: u64,
}

/// 采集一次签名。只做元数据 stat，不读文件内容。
pub fn signature(hub: &Hub) -> Signature {
    use std::hash::{Hash, Hasher};
    let library = skills::fingerprint_skill_tree(&skills::library(hub));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for target in targets::TARGETS {
        skills::fingerprint_skill_tree(&hub.skill_dir(target.key)).hash(&mut hasher);
        // 没有可写 MCP 配置的平台（豆包）跳过：路径缺失本身就是稳定状态
        if let Some(path) = hub.mcp_path(target.key) {
            file_fingerprint(&path).hash(&mut hasher);
        }
    }
    Signature {
        library,
        targets: hasher.finish(),
    }
}

/// 单个文件的廉价指纹：只看长度与修改时间，不读内容。
fn file_fingerprint(path: &Path) -> (u64, u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0);
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_millis() as u64)
        .unwrap_or(0);
    (meta.len(), mtime)
}

/// 把一条「软件自带」的 MCP 收进分发库。
///
/// 收录 = 在它所在的平台原位补上归属标记（其余字段原样保留），从此它算本工具管的，
/// 出现在分发库里；再按需写到选中的其他平台。跨平台写入仍走 `mcp_add` 的冲突检查。
pub fn mcp_claim(
    hub: &Hub,
    name: &str,
    source: TargetKey,
    keys: &[TargetKey],
) -> Result<DeployReport> {
    let path = hub.require_mcp_path(source)?;
    let mut root = mcp::read_config(&path);
    let body = mcp::entries_of(&root, source)
        .get(name)
        .cloned()
        .ok_or_else(|| {
            AppError::new(
                ErrorKind::Invalid,
                format!("{} 上没有 MCP 条目 {name}", targets::label(source)),
            )
        })?;
    if !mcp::mark_owned(&mut root, source, name) {
        return Err(AppError::new(
            ErrorKind::Invalid,
            format!("{name} 的配置结构无法识别，没有收录"),
        ));
    }
    let text = serde_json::to_string_pretty(&root)
        .map_err(|e| AppError::new(ErrorKind::Io, format!("序列化失败：{e}")))?;
    crate::app::fsx::write_atomic(&path, text.as_bytes())?;

    let entry = mcp::from_body(name, &body, source);
    let others: Vec<TargetKey> = keys.iter().copied().filter(|k| *k != source).collect();
    let mut report = mcp_add(hub, &entry, &others);
    report.steps.insert(
        0,
        Step {
            ok: true,
            target: targets::key_name(source).to_string(),
            message: "已收录进分发库".to_string(),
            path: path.display().to_string(),
            conflict: false,
        },
    );
    Ok(report)
}

/// 启动前体检：写配置之前先确认 command / 脚本参数 / cwd 在本机真实存在。
///
/// 过去只要配置文件写成功就算「部署成功」，路径写错也照样报绿——到了客户端
/// 才弹 `MODULE_NOT_FOUND`。这一步把失败提前到部署时，并说清是哪个文件不在。
/// 返回人类可读的问题列表，空表示通过。
///
/// 判定边界（宁可漏检，不误报）：
/// - 裸命令（`npx` / `node` / `python` / `uvx`）由客户端自己的 PATH 解析，不校验；
/// - URL、npm scope 包（`@scope/pkg`）、flag 参数都不当本地路径；
/// - 相对路径按 cwd 解析；没写 cwd 就不猜客户端的工作目录，跳过以免误伤。
pub fn preflight(entry: &McpEntry) -> Vec<String> {
    let mut problems = Vec::new();

    if let Some(command) = entry.command.as_deref().filter(|s| !s.trim().is_empty()) {
        if looks_like_local_path(command) {
            let path = resolve_path(command, entry.cwd.as_deref());
            if !path.exists() {
                problems.push(format!("命令不存在：{}", path.display()));
            }
        }
    }

    if let Some(args) = &entry.args {
        for arg in args {
            let relative_script = looks_like_script_name(arg);
            if looks_like_local_path(arg) || (relative_script && entry.cwd.is_some()) {
                let path = resolve_path(arg, entry.cwd.as_deref());
                if !path.exists() {
                    problems.push(format!("脚本/参数不存在：{}", path.display()));
                }
            }
        }
    }

    if let Some(cwd) = entry.cwd.as_deref().filter(|s| !s.trim().is_empty()) {
        let path = resolve_path(cwd, None);
        if !path.is_dir() {
            problems.push(format!("工作目录不存在：{}", path.display()));
        }
    }

    problems
}

/// 这个 token 是不是指向本机文件的路径（而非包名 / URL / 开关）。
fn looks_like_local_path(token: &str) -> bool {
    let t = token.trim();
    if t.is_empty() || t.starts_with('-') || t.starts_with('@') {
        return false;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
    {
        return false;
    }
    t.contains('/') || t.contains('\\')
}

/// 不带路径的脚本文件名（如 `server.py`）——只有配了 cwd 才校验得到。
fn looks_like_script_name(token: &str) -> bool {
    let lower = token.trim().to_ascii_lowercase();
    if lower.contains('/') || lower.contains('\\') {
        return false;
    }
    [".js", ".mjs", ".cjs", ".py", ".ts", ".tsx", ".sh", ".ps1", ".bat", ".cmd"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn resolve_path(token: &str, cwd: Option<&str>) -> PathBuf {
    let path = Path::new(token);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        match cwd {
            Some(base) => Path::new(base).join(path),
            None => path.to_path_buf(),
        }
    }
}

/// 写一条 MCP 到多个平台。冲突的平台不覆盖，交给界面列出来。
pub fn mcp_add(hub: &Hub, entry: &McpEntry, keys: &[TargetKey]) -> DeployReport {
    let mut report = DeployReport::default();
    // 体检不过就一条都不写：部分平台写成功、部分失败比全失败更让人误判。
    let problems = preflight(entry);
    if !problems.is_empty() {
        let message = format!("启动前体检未通过：{}", problems.join("；"));
        for key in keys {
            let name = targets::key_name(*key);
            let path = hub.mcp_path(*key).unwrap_or_default();
            report.push(false, name, message.clone(), &path, false);
        }
        return report;
    }
    for key in keys {
        let name = targets::key_name(*key);
        // 没有配置文件的平台也会落到下面那个 Err 分支（Unsupported），路径留空
        let path = hub.mcp_path(*key).unwrap_or_default();
        match write_entry(hub, entry, *key) {
            Ok(_) => report.push(true, name, "已写入", &path, false),
            Err(e) if e.kind == crate::app::error::ErrorKind::Conflict => {
                report.push(false, name, e.message, &path, true)
            }
            Err(e) => report.push(false, name, e.message, &path, false),
        }
    }
    report
}

/// 把一条**已存在**的 MCP 条目写到更多平台（界面上每行的「部署」）。
/// 源条目优先取 `hub.json` 里的清单配置（改一处即全平台生效）；清单里没有
/// 或配置不完整时才从平台配置读回——优先本工具写入的（带标记、格式归一过），
/// 否则退回任意平台上的同名条目；写入走与粘贴导入相同的冲突检查。
pub fn mcp_deploy(hub: &Hub, name: &str, keys: &[TargetKey]) -> DeployReport {
    match mcp_source_entry(hub, name) {
        Some(entry) => mcp_add(hub, &entry, keys),
        None => {
            let mut report = DeployReport::default();
            report.push(
                false,
                name,
                "清单里没有这条 MCP 的配置，所有平台里也找不到它",
                &std::path::PathBuf::new(),
                false,
            );
            report
        }
    }
}

/// 从 `data/hub.json` 的 `mcp.<name>.config` 取源条目。
///
/// hub.json 里存的是平台无关的原始 config（command / args / env / timeoutMs /
/// disabled），用标准平台的 `from_body` 解析即可；`cwd` / `description` / `type`
/// 这类平台专属字段不在 `McpEntry` 里，读进来自然被忽略。真正落盘时仍由
/// `mcp_add` → `mcp::to_platform` 按目标平台转换，这里不写死任何平台格式。
fn mcp_source_entry_from_hub(hub: &Hub, name: &str) -> Option<McpEntry> {
    let text = std::fs::read_to_string(hub.data.join("hub.json")).ok()?;
    let root: serde_json::Value = serde_json::from_str(&text).ok()?;
    let config = root.get("mcp")?.get(name)?.get("config")?;
    if !config.is_object() {
        return None;
    }
    let entry = mcp::from_body(name, config, TargetKey::QoderCn);
    // 没有 command 说明这份 config 不完整（比如只有 description），
    // 不能拿它去覆盖各平台已有的可用条目，交给平台读回的回退路径。
    if entry.command.is_none() {
        return None;
    }
    Some(entry)
}

fn mcp_source_entry(hub: &Hub, name: &str) -> Option<McpEntry> {
    if let Some(entry) = mcp_source_entry_from_hub(hub, name) {
        return Some(entry);
    }
    let mut fallback = None;
    for target in targets::TARGETS {
        let Some(path) = hub.mcp_path(target.key) else {
            continue;
        };
        let root = mcp::read_config(&path);
        let entries = mcp::entries_of(&root, target.key);
        if let Some(body) = entries.get(name) {
            let entry = mcp::from_body(name, body, target.key);
            if hub.owns_mcp(name, body) {
                return Some(entry);
            }
            if fallback.is_none() {
                fallback = Some(entry);
            }
        }
    }
    fallback
}

/// 从多个平台删掉同一条（只删本工具写的）。
pub fn mcp_remove(hub: &Hub, name: &str, keys: &[TargetKey]) -> DeployReport {
    let mut report = DeployReport::default();
    for key in keys {
        let label = targets::key_name(*key);
        let path = hub.mcp_path(*key).unwrap_or_default();
        match remove_entry(hub, name, *key) {
            Ok(true) => report.push(true, label, "已移除", &path, false),
            Ok(false) => report.push(true, label, "本来就没有", &path, false),
            Err(e) if e.kind == crate::app::error::ErrorKind::Conflict => {
                report.push(false, label, e.message, &path, true)
            }
            Err(e) => report.push(false, label, e.message, &path, false),
        }
    }
    report
}

/// 统一删除：从所有支持本地配置的平台移除同名 MCP，含不是本工具写的条目。
///
/// 与 `mcp_remove` 的区别是这里不做归属检查——用户确认过要删，foreign 条目也在
/// 范围内。改配置文件前先把原文件复制进回收站：备份失败就跳过该平台，
/// 绝不在没有退路的情况下动用户配置。
pub fn mcp_delete(hub: &Hub, name: &str) -> DeployReport {
    let mut report = DeployReport::default();
    for target in targets::TARGETS {
        let key = targets::key_name(target.key);
        let Some(path) = hub.mcp_path(target.key) else {
            report.push(true, key, "没有本地 MCP 配置", &std::path::PathBuf::new(), false);
            continue;
        };
        if !path.exists() {
            report.push(true, key, "本来就没有配置文件", &path, false);
            continue;
        }
        let mut root = mcp::read_config(&path);
        if !mcp::entries_of(&root, target.key).contains_key(name) {
            report.push(true, key, "本来就没有", &path, false);
            continue;
        }
        let stamp = chrono::Local::now()
            .format("%Y%m%d-%H%M%S%.3f")
            .to_string();
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "mcp.json".to_string());
        let saved = hub
            .data_dir()
            .join("trash")
            .join(format!("mcp-configs-{key}"))
            .join(stamp)
            .join(file_name);
        if let Err(e) = std::fs::create_dir_all(saved.parent().unwrap_or(&saved)) {
            report.push(
                false,
                key,
                format!("建回收站目录失败，未删除：{e}"),
                &path,
                false,
            );
            continue;
        }
        if let Err(e) = std::fs::copy(&path, &saved) {
            report.push(
                false,
                key,
                format!("备份原配置失败，未删除：{e}"),
                &path,
                false,
            );
            continue;
        }
        drop_entry(&mut root, target.key, name);
        let text = match serde_json::to_string_pretty(&root) {
            Ok(text) => text,
            Err(e) => {
                report.push(false, key, format!("序列化失败：{e}"), &path, false);
                continue;
            }
        };
        match crate::app::fsx::write_atomic(&path, text.as_bytes()) {
            Ok(()) => report.push(
                true,
                key,
                format!("已移除（原配置备份在 {}）", saved.display()),
                &path,
                false,
            ),
            Err(e) => report.push(
                false,
                key,
                format!("写回配置失败（备份在 {}）：{}", saved.display(), e.message),
                &path,
                false,
            ),
        }
    }
    report
}

/// 解析粘贴进来的 MCP 文本。认三种形状：标准 `mcpServers`、ZCode `mcp.servers`、
/// 单个条目（带 name / command），另外也认数组。
pub fn parse_text(text: &str) -> Result<Vec<McpEntry>> {
    let value: serde_json::Value = serde_json::from_str(text.trim())
        .map_err(|e| AppError::new(ErrorKind::Invalid, format!("JSON 解析失败：{e}")))?;
    let mut out = Vec::new();

    match &value {
        serde_json::Value::Array(items) => {
            for item in items {
                out.extend(entries_of_value(item)?);
            }
        }
        serde_json::Value::Object(map) => {
            if map.contains_key("mcpServers") {
                out.extend(entries_of_value(&value)?);
            } else if map.get("mcp").and_then(|v| v.get("servers")).is_some() {
                out.extend(from_map(
                    map.get("mcp")
                        .and_then(|v| v.get("servers"))
                        .and_then(|v| v.as_object())
                        .cloned()
                        .unwrap_or_default(),
                ));
            } else if map.contains_key("command") || map.contains_key("url") {
                let name = map
                    .get("name")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AppError::new(ErrorKind::Invalid, "单个条目必须带 name"))?;
                out.push(mcp::from_body(name, &value, TargetKey::QoderCn));
            } else {
                // 也可能是 {名字: 条目} 的裸对象
                out.extend(from_map(map.clone()));
            }
        }
        _ => return Err(AppError::new(ErrorKind::Invalid, "这段文本不是 MCP 配置")),
    }
    if out.is_empty() {
        return Err(AppError::new(ErrorKind::Invalid, "没有解析出任何 MCP 条目"));
    }
    Ok(out)
}

fn entries_of_value(value: &serde_json::Value) -> Result<Vec<McpEntry>> {
    let map = value
        .as_object()
        .ok_or_else(|| AppError::new(ErrorKind::Invalid, "配置不是对象"))?;
    let entries = map.get("mcpServers").and_then(|v| v.as_object()).cloned();
    let zcode = map
        .get("mcp")
        .and_then(|v| v.get("servers"))
        .and_then(|v| v.as_object())
        .cloned();
    Ok(from_map(entries.or(zcode).unwrap_or_default()))
}

fn from_map(map: serde_json::Map<String, serde_json::Value>) -> Vec<McpEntry> {
    map.into_iter()
        .filter(|(_, body)| body.is_object())
        .map(|(name, body)| mcp::from_body(&name, &body, TargetKey::QoderCn))
        .collect()
}

pub fn read_entries(hub: &Hub, key: TargetKey) -> Vec<McpEntry> {
    // 没有可写 MCP 配置的平台：读空列表，不是错误
    let Some(path) = hub.mcp_path(key) else {
        return Vec::new();
    };
    let root = mcp::read_config(&path);
    mcp::entries_of(&root, key)
        .into_iter()
        .map(|(name, body)| mcp::from_body(&name, &body, key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub(dir: &std::path::Path) -> Hub {
        Hub::at(
            dir.join("home"),
            dir.join("appdata"),
            dir.join("localdata"),
            dir.join("data"),
        )
    }

    fn entry(name: &str) -> McpEntry {
        McpEntry {
            name: name.into(),
            disabled: false,
            command: Some("npx".into()),
            ..Default::default()
        }
    }

    #[test]
    fn import_many_skips_existing_and_keeps_going() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());

        // 平台侧放两个技能
        for name in ["alpha", "beta"] {
            let folder = hub.skill_dir(TargetKey::QoderCn).join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("SKILL.md"), format!("# {name}\n")).unwrap();
        }
        // 先导入 alpha，第二次批量导入应当跳过它、只收 beta
        let first = skills::import_many(&hub, TargetKey::QoderCn, &["alpha".to_string()]);
        assert_eq!(first.imported, vec!["alpha".to_string()]);
        assert!(first.errors.is_empty());

        let second = skills::import_many(
            &hub,
            TargetKey::QoderCn,
            &["alpha".to_string(), "beta".to_string()],
        );
        assert_eq!(second.imported, vec!["beta".to_string()]);
        assert_eq!(second.errors.len(), 1, "已存在的同名技能要报冲突而不是覆盖");
        assert!(second.summary().contains("1 个失败"));
    }

    /// 收录过的技能变成个人条目后仍要记得出身：分发库靠它区分「个人」与「收录自某软件」。
    #[test]
    fn imported_skill_keeps_its_origin() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        for name in ["built-in", "already"] {
            let folder = hub.skill_dir(TargetKey::QoderCn).join(name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: {name} 的说明\n---\n"),
            )
            .unwrap();
        }
        skills::import(&hub, TargetKey::QoderCn, "already").unwrap();

        let snap = snapshot(&hub);
        let taken = snap
            .skills
            .iter()
            .find(|skill| skill.name == "already")
            .unwrap();
        assert_eq!(taken.origin, "official");
        assert_eq!(taken.origin_target, "qoder_cn");

        // 平台目录里没入库的那条，只能在软件分组里看到，不进分发库
        assert!(!snap.skills.iter().any(|skill| skill.name == "built-in"));
        let group = snap.targets.iter().find(|t| t.key == "qoder_cn").unwrap();
        let builtin = group
            .installed
            .iter()
            .find(|s| s.name == "built-in")
            .unwrap();
        assert!(!builtin.in_library);
        assert_eq!(builtin.description, "built-in 的说明");
    }

    #[test]
    fn write_creates_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        write_entry(&hub, &entry("github"), TargetKey::QoderCn).unwrap();

        let path = hub.mcp_path(TargetKey::QoderCn).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"mcpServers\""));
        assert!(text.contains("github"));
    }

    /// 体检：裸命令交给客户端 PATH，不当成缺文件误报。
    #[test]
    fn preflight_ignores_bare_commands_and_package_names() {
        let bare = McpEntry {
            command: Some("npx".into()),
            args: Some(vec![
                "-y".into(),
                "@modelcontextprotocol/server-github".into(),
                "https://example.com/mcp".into(),
            ]),
            ..Default::default()
        };
        assert!(preflight(&bare).is_empty(), "{:?}", preflight(&bare));
    }

    /// 体检：路径写错的脚本必须被拦下，且报出具体路径——原样复刻 rea 的故障。
    #[test]
    fn preflight_catches_missing_script_and_cwd() {
        let broken = McpEntry {
            name: "rea".into(),
            command: Some("node".into()),
            args: Some(vec![
                "D:/AI Manager/data/mcp-servers/rea/scripts/rea.mjs".into(),
                "mcp".into(),
            ]),
            cwd: Some("D:/AI Manager/data/mcp-servers/rea".into()),
            ..Default::default()
        };
        let problems = preflight(&broken);
        assert!(
            problems.iter().any(|p| p.contains("脚本/参数不存在")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("工作目录不存在")),
            "{problems:?}"
        );
    }

    /// 体检：存在的相对脚本 + 正确 cwd 应放行。
    #[test]
    fn preflight_accepts_existing_relative_script() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("server.js");
        std::fs::write(&script, "// ok").unwrap();
        let good = McpEntry {
            command: Some("node".into()),
            args: Some(vec!["./server.js".into()]),
            cwd: Some(dir.path().display().to_string()),
            ..Default::default()
        };
        assert!(preflight(&good).is_empty(), "{:?}", preflight(&good));
    }

    /// 修复后的 rea 配置（npx 拉包）应通过体检——原样复刻修好的形状，
    /// 防止有人把 cwd 或错误脚本路径改回去时体检失效。
    #[test]
    fn preflight_accepts_npx_based_rea_config() {
        let rea = McpEntry {
            name: "rea".into(),
            command: Some("C:/Toolchain/nodejs/npx.cmd".into()),
            args: Some(vec!["-y".into(), "rea-agents@7.0.0".into(), "mcp".into()]),
            ..Default::default()
        };
        assert!(preflight(&rea).is_empty(), "{:?}", preflight(&rea));
    }

    /// 体检不过时，一条都不写进平台；报告里每个目标都给出失败原因。
    #[test]
    fn mcp_add_blocks_all_platforms_when_preflight_fails() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let broken = McpEntry {
            name: "rea".into(),
            command: Some("node".into()),
            args: Some(vec!["D:/definitely/missing/rea.mjs".into()]),
            ..Default::default()
        };
        let report = mcp_add(&hub, &broken, &[TargetKey::QoderCn, TargetKey::CodeBuddy]);
        assert_eq!(report.done(), 0, "{}", report.summary());
        assert_eq!(report.failed(), 2);
        assert!(report.first_error().unwrap().contains("脚本/参数不存在"));

        let path = hub.mcp_path(TargetKey::QoderCn).unwrap();
        assert!(!path.exists(), "体检失败时不能留下半成品配置");
    }

    #[test]
    fn foreign_entry_is_a_conflict_and_stays_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let path = hub.mcp_path(TargetKey::Trae).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = r#"{"mcpServers":{"github":{"command":"uvx"}}}"#;
        std::fs::write(&path, original).unwrap();

        let error = write_entry(&hub, &entry("github"), TargetKey::Trae).unwrap_err();
        assert_eq!(error.message, "github 已存在且不是本工具写入");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original,
            "冲突时原文件一个字节都不能变"
        );
    }

    /// 收录软件自带的 MCP：只补归属标记，用户自己写的字段一个都不能丢。
    #[test]
    fn claim_takes_over_a_foreign_entry_and_keeps_its_fields() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let path = hub.mcp_path(TargetKey::QoderCn).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"github":{"command":"uvx","url":"http://x","headers":{"X-Token":"t"}}}}"#,
        )
        .unwrap();

        let report = mcp_claim(
            &hub,
            "github",
            TargetKey::QoderCn,
            &[TargetKey::QoderCn, TargetKey::ZCode],
        )
        .unwrap();
        assert_eq!(report.done(), 2, "源平台打标记 + 目标平台写入");

        let raw = mcp::read_config(&path);
        let body = mcp::entries_of(&raw, TargetKey::QoderCn)
            .get("github")
            .cloned()
            .unwrap();
        assert!(mcp::written_by_us(&body));
        assert_eq!(
            body.get("headers")
                .and_then(|v| v.get("X-Token"))
                .and_then(|v| v.as_str()),
            Some("t"),
            "收录只加标记，其余字段原样保留"
        );

        // 收录后它进了分发库：两个平台都算本工具部署的
        let snap = snapshot(&hub);
        let row = snap.mcp.iter().find(|m| m.name == "github").unwrap();
        assert!(!row.foreign);
        assert_eq!(
            row.targets,
            vec!["qoder_cn".to_string(), "zcode".to_string()]
        );
    }

    #[test]
    fn we_can_overwrite_our_own_entry() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        write_entry(&hub, &entry("github"), TargetKey::QoderCn).unwrap();
        let mut changed = entry("github");
        changed.args = Some(vec!["-y".into()]);
        write_entry(&hub, &changed, TargetKey::QoderCn).unwrap();
        let raw = mcp::read_config(&hub.mcp_path(TargetKey::QoderCn).unwrap());
        let parsed = mcp::from_platform(&raw, TargetKey::QoderCn).unwrap();
        assert_eq!(parsed.args, Some(vec!["-y".to_string()]));
    }

    fn write_hub_json(dir: &std::path::Path, value: serde_json::Value) {
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("hub.json"), value.to_string()).unwrap();
    }

    /// 清单里的 config 必须压过平台文件——否则改 hub.json 一处不会全平台生效。
    /// 旧代码只从平台读回，这里会拿到 "npx" 而不是 "from-hub"。
    #[test]
    fn mcp_source_entry_prefers_hub_config() {
        let dir = tempfile::tempdir().unwrap();
        write_hub_json(
            dir.path(),
            serde_json::json!({
                "mcp": {
                    "github": {
                        "config": {
                            "command": "from-hub",
                            "args": ["hub-arg"],
                            "env": {"TOKEN": "hub-token"},
                            "timeoutMs": 12345,
                            "type": "stdio"
                        }
                    }
                }
            }),
        );
        let hub = hub(dir.path());
        // 平台侧放一份内容不同的同名条目；带归属标记，旧逻辑一定会选中它
        write_entry(&hub, &entry("github"), TargetKey::QoderCn).unwrap();

        let got = mcp_source_entry(&hub, "github").unwrap();
        assert_eq!(got.command.as_deref(), Some("from-hub"));
        assert_eq!(got.args, Some(vec!["hub-arg".to_string()]));
        assert_eq!(
            got.env,
            Some(vec![("TOKEN".to_string(), "hub-token".to_string())])
        );
        assert_eq!(got.timeout_ms, Some(12345));
    }

    /// 清单里没有这个 MCP 时，退回原来的「从平台配置读回」路径。
    #[test]
    fn mcp_source_entry_falls_back_when_hub_has_no_config() {
        let dir = tempfile::tempdir().unwrap();
        write_hub_json(dir.path(), serde_json::json!({"mcp": {}}));
        let hub = hub(dir.path());
        write_entry(&hub, &entry("github"), TargetKey::QoderCn).unwrap();

        let got = mcp_source_entry(&hub, "github").unwrap();
        assert_eq!(got.command.as_deref(), Some("npx"));
    }

    /// 清单里有条目但 config 不完整（没有 command）时也不能覆盖平台上的可用条目。
    #[test]
    fn mcp_source_entry_falls_back_when_hub_config_is_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        write_hub_json(
            dir.path(),
            serde_json::json!({"mcp": {"github": {"config": {"description": "还没配好"}}}}),
        );
        let hub = hub(dir.path());
        write_entry(&hub, &entry("github"), TargetKey::QoderCn).unwrap();

        let got = mcp_source_entry(&hub, "github").unwrap();
        assert_eq!(got.command.as_deref(), Some("npx"));
    }

    /// 清单是平台无关的：取出来之后仍要按目标平台各自转换，不能写死某一种格式。
    #[test]
    fn mcp_deploy_converts_hub_config_per_platform() {
        let dir = tempfile::tempdir().unwrap();
        write_hub_json(
            dir.path(),
            serde_json::json!({
                "mcp": {"github": {"config": {
                    "command": "from-hub", "args": ["x"], "timeoutMs": 12345, "type": "stdio"
                }}}
            }),
        );
        let hub = hub(dir.path());
        let report = mcp_deploy(&hub, "github", &[TargetKey::CodeBuddy, TargetKey::ZCode]);
        assert_eq!(report.failed(), 0, "{}", report.summary());

        let cb = mcp::read_config(&hub.mcp_path(TargetKey::CodeBuddy).unwrap());
        let cb_body = mcp::entries_of(&cb, TargetKey::CodeBuddy)
            .get("github")
            .cloned()
            .unwrap();
        assert_eq!(
            cb_body.get("disabled"),
            Some(&serde_json::Value::Bool(false))
        );
        assert!(mcp::written_by_us(&cb_body));

        let zc = mcp::read_config(&hub.mcp_path(TargetKey::ZCode).unwrap());
        let zc_body = mcp::entries_of(&zc, TargetKey::ZCode)
            .get("github")
            .cloned()
            .unwrap();
        assert_eq!(
            zc_body.get("enabled"),
            Some(&serde_json::Value::Bool(true))
        );
        assert_eq!(zc_body.get("type").and_then(|v| v.as_str()), Some("stdio"));
        assert_eq!(zc_body.get("timeoutMs").and_then(|v| v.as_u64()), Some(12345));
    }

    /// 统一删除连 foreign 条目一起清：那批原本会被 `mcp_remove` 当成冲突拒绝。
    #[test]
    fn mcp_delete_takes_foreign_entries_too_and_backs_up_config() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        write_entry(&hub, &entry("github"), TargetKey::QoderCn).unwrap();

        let foreign_path = hub.mcp_path(TargetKey::Trae).unwrap();
        std::fs::create_dir_all(foreign_path.parent().unwrap()).unwrap();
        let original = r#"{"mcpServers":{"github":{"command":"uvx"},"keep":{"command":"npx"}}}"#;
        std::fs::write(&foreign_path, original).unwrap();

        // 原本的 remove 会把它判成冲突
        assert!(mcp_remove(&hub, "github", &[TargetKey::Trae])
            .steps
            .iter()
            .any(|s| !s.ok));

        let report = mcp_delete(&hub, "github");
        assert_eq!(report.failed(), 0, "{}", report.summary());
        let own = mcp::read_config(&hub.mcp_path(TargetKey::QoderCn).unwrap());
        assert!(!mcp::entries_of(&own, TargetKey::QoderCn).contains_key("github"));
        let foreign = mcp::read_config(&foreign_path);
        let left = mcp::entries_of(&foreign, TargetKey::Trae);
        assert!(!left.contains_key("github"));
        assert!(left.contains_key("keep"), "同配置里的其他条目不能动");

        let trash = dir
            .path()
            .join("data")
            .join("trash")
            .join("mcp-configs-trae_intl");
        let batches: Vec<_> = trash.read_dir().unwrap().flatten().collect();
        assert_eq!(batches.len(), 1);
        assert_eq!(
            std::fs::read_to_string(batches[0].path().join("mcp.json")).unwrap(),
            original,
            "原配置原样备份，可捞回"
        );
    }

    // 实时刷新靠签名变化触发：库/平台/MCP 任一处改了都必须被看见，
    // 而且「平台侧改动」不能冒充「库里改动」，否则会误触发自动分发。
    #[test]
    fn signature_tracks_library_edits() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let before = signature(&hub);

        let folder = skills::library(&hub).join("demo");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SKILL.md"), "---\nname: demo\n---\n").unwrap();
        let added = signature(&hub);
        assert_ne!(before.library, added.library, "库里新增技能必须改变库签名");

        // 长度也变：即使 mtime 分辨率不够，指纹也必须能看出内容变了
        std::fs::write(
            folder.join("SKILL.md"),
            "---\nname: demo\ndescription: 改过的描述\n---\n",
        )
        .unwrap();
        let edited = signature(&hub);
        assert_ne!(
            added.library, edited.library,
            "库里技能内容改动必须改变库签名"
        );
    }

    #[test]
    fn signature_separates_platform_side_from_library() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let before = signature(&hub);

        let folder = hub.skill_dir(TargetKey::WorkBuddy).join("demo");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SKILL.md"), "# demo\n").unwrap();
        let after_skill = signature(&hub);
        assert_eq!(
            before.library, after_skill.library,
            "平台侧改动不该动库签名，否则会误触发自动分发"
        );
        assert_ne!(
            before.targets, after_skill.targets,
            "平台侧新增技能必须改变目标签名"
        );

        let mcp = hub.mcp_path(TargetKey::WorkBuddy).unwrap();
        std::fs::create_dir_all(mcp.parent().unwrap()).unwrap();
        std::fs::write(&mcp, r#"{"mcpServers":{}}"#).unwrap();
        let after_mcp = signature(&hub);
        assert_ne!(
            after_skill.targets, after_mcp.targets,
            "MCP 配置改动必须改变目标签名"
        );
    }

    // 技能库里的技能是 git 仓库：git status 之类只动 .git，不是技能内容变了，
    // 不能因此刷新界面或触发自动分发。
    #[test]
    fn signature_ignores_git_noise() {
        let dir = tempfile::tempdir().unwrap();
        let hub = hub(dir.path());
        let folder = skills::library(&hub).join("demo");
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        std::fs::write(folder.join("SKILL.md"), "# demo\n").unwrap();
        std::fs::write(folder.join(".git").join("index"), "v1").unwrap();
        let before = signature(&hub);

        std::fs::write(folder.join(".git").join("index"), "version-2-longer").unwrap();
        let after = signature(&hub);
        assert_eq!(before, after, ".git 变动不是技能内容变动");
    }
}
