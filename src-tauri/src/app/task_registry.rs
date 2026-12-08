//! 自动任务的唯一注册表：键、文案、能力列、调度动作在这一张表里定死。
//!
//! 以前任务键散在任务板、账号开关、调度枚举和设置页里，改一个任务要同步四五处；
//! 现在这几处都从本表派生。执行器的分支仍然按调度动作写——那是行为，不是定义。

/// 一个可自动执行的任务。`capability` 指能力矩阵里的列，`schedule_action` 指调度器动作键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskDef {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub capability: &'static str,
    pub schedule_action: &'static str,
    /// 定时任务列表里的名字；与任务页开关文案分开，避免牵动用户已存的规则名
    pub schedule_label: &'static str,
    /// 账号没写过开关时的缺省值。
    ///
    /// 签到是**按需参与**：平台不会因为「有这个号」就免掉风控，默认给所有账号
    /// 跑一轮等于把没打算签的号也一起送进平台接口。其余任务缺省仍为开，
    /// 老账号升级后不会突然少跑积分/状态刷新。
    pub default_enabled: bool,
}

/// 顺序 = 任务页默认开关顺序。
pub const TASKS: &[TaskDef] = &[
    TaskDef {
        key: "checkin",
        label: "签到",
        hint: "只有打开了这项的账号才参与自动签到",
        capability: "checkin",
        schedule_action: "checkin_round",
        schedule_label: "签到轮询",
        default_enabled: false,
    },
    TaskDef {
        key: "credits",
        label: "积分刷新",
        hint: "按平台最小间隔刷新余额与配额",
        capability: "credits",
        schedule_action: "credits_round",
        schedule_label: "积分刷新",
        default_enabled: true,
    },
    TaskDef {
        key: "travel",
        label: "猫猫旅行领取",
        hint: "自动派出并领取奖励；还要在账号详情里打开自动旅行",
        capability: "travel",
        schedule_action: "travel_round",
        schedule_label: "猫猫旅行领取",
        default_enabled: true,
    },
    TaskDef {
        key: "status",
        label: "账号状态刷新",
        hint: "云端校验凭据与校正到期时间",
        capability: "cloud",
        schedule_action: "status_round",
        schedule_label: "账号状态刷新",
        default_enabled: true,
    },
];

/// 账号级开关与解析器共用的键清单，避免两边各写一份。
pub const KEYS: [&str; 4] = ["checkin", "credits", "travel", "status"];

pub fn def(key: &str) -> Option<&'static TaskDef> {
    TASKS.iter().find(|task| task.key == key)
}

pub fn label(key: &str) -> &'static str {
    def(key).map(|task| task.label).unwrap_or("未知任务")
}

/// 账号没写过开关时这项任务算不算开。未知任务按「开」处理，与旧行为一致。
pub fn default_enabled(key: &str) -> bool {
    def(key).map(|task| task.default_enabled).unwrap_or(true)
}

/// 调度动作的展示名。账号任务从注册表取，其余按类型各给一条文案——
/// 合并后的定时任务不再有账号维度，所有类型共用这一张表。
pub fn action_label(action: &str) -> Option<&'static str> {
    match action {
        "catalog_sync" => Some("资料库采集每日上报活跃度"),
        "token_refresh" => Some("令牌刷新"),
        "quota_refresh" => Some("额度刷新"),
        "rotation_round" => Some("凭据批量轮换"),
        "zcode_claim" => Some("ZCode 自动领取"),
        "zcode_quota" => Some("ZCode 额度刷新"),
        "session_scan" => Some("会话扫描"),
        "startup_scan" => Some("启动客户端扫描本地登录态"),
        other => TASKS
            .iter()
            .find(|task| task.schedule_action == other)
            .map(|task| task.schedule_label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_one_definition() {
        assert_eq!(TASKS.len(), KEYS.len());
        for (task, key) in TASKS.iter().zip(KEYS) {
            assert_eq!(task.key, key);
        }
    }

    #[test]
    fn schedule_actions_are_unique() {
        for (index, task) in TASKS.iter().enumerate() {
            assert!(
                !TASKS[index + 1..]
                    .iter()
                    .any(|other| other.schedule_action == task.schedule_action),
                "调度动作「{}」重复",
                task.schedule_action
            );
        }
    }

    /// 签到是唯一按需参与的任务：没打开开关的账号不该被自动轮询打到平台接口。
    #[test]
    fn only_checkin_is_opt_in_by_default() {
        assert!(!default_enabled("checkin"));
        for key in ["credits", "travel", "status"] {
            assert!(default_enabled(key), "{key} 缺省应为开");
        }
        assert!(default_enabled("未知任务"), "未知任务按开处理");
    }
}
