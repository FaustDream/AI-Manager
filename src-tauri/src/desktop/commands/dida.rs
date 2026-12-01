// dida 的 IPC 命令：只做转接，业务在 app/dida。

use super::*;

pub async fn dida_state(state: &AppState) -> crate::app::dida::DidaState {
    state.dida.state().await
}

pub async fn dida_token_set(
    state: &AppState,
    token: String,
) -> std::result::Result<crate::app::dida::DidaState, String> {
    state.dida.set_token(&token).await.map_err(err_text)
}

pub async fn dida_token_clear(
    state: &AppState,
) -> std::result::Result<crate::app::dida::DidaState, String> {
    state.dida.clear_token().await.map_err(err_text)
}

// 转接层参数与 IPC 字段一一对应，不另造承载结构。
pub async fn dida_task_create(
    state: &AppState,
    title: String,
    project_id: String,
    content: Option<String>,
    due_date: Option<String>,
    priority: Option<u8>,
    is_all_day: Option<bool>,
) -> std::result::Result<crate::app::dida::DidaTask, String> {
    state
        .dida
        .create_task(
            &title,
            &project_id,
            content.as_deref(),
            due_date.as_deref(),
            priority,
            is_all_day.unwrap_or(false),
        )
        .await
        .map_err(err_text)
}

pub async fn dida_tasks(
    state: &AppState,
    project_id: String,
) -> std::result::Result<Vec<crate::app::dida::DidaTask>, String> {
    state.dida.list_tasks(&project_id).await.map_err(err_text)
}

#[allow(clippy::too_many_arguments)]
pub async fn dida_task_update(
    state: &AppState,
    task_id: String,
    project_id: String,
    title: String,
    content: Option<String>,
    due_date: Option<String>,
    priority: Option<u8>,
    is_all_day: Option<bool>,
) -> std::result::Result<crate::app::dida::DidaTask, String> {
    state
        .dida
        .update_task(
            &task_id,
            &project_id,
            &title,
            content.as_deref(),
            due_date.as_deref(),
            priority,
            is_all_day.unwrap_or(false),
        )
        .await
        .map_err(err_text)
}

pub async fn dida_task_complete(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> std::result::Result<(), String> {
    state
        .dida
        .complete_task(&project_id, &task_id)
        .await
        .map_err(err_text)
}

pub async fn dida_task_delete(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> std::result::Result<(), String> {
    state
        .dida
        .delete_task(&project_id, &task_id)
        .await
        .map_err(err_text)
}

/// 新建或更新任务的全量入口：子任务、父子关系、时间、提醒、重复、标签都走这里。
/// 旧的 dida_task_create / dida_task_update 保留给只写基础字段的调用点。
pub async fn dida_task_save(
    state: &AppState,
    input: crate::app::dida::DidaTaskInput,
) -> std::result::Result<crate::app::dida::DidaTask, String> {
    state.dida.save_task(input).await.map_err(err_text)
}

pub async fn dida_task_detail(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> std::result::Result<crate::app::dida::DidaTask, String> {
    state
        .dida
        .task_detail(&project_id, &task_id)
        .await
        .map_err(err_text)
}

pub async fn dida_tasks_completed(
    state: &AppState,
    project_ids: Vec<String>,
    from: String,
    to: String,
) -> std::result::Result<Vec<crate::app::dida::DidaTask>, String> {
    state
        .dida
        .completed_tasks(&project_ids, &from, &to)
        .await
        .map_err(err_text)
}

pub async fn dida_tasks_undone(
    state: &AppState,
) -> std::result::Result<Vec<crate::app::dida::DidaTask>, String> {
    state.dida.undone_tasks().await.map_err(err_text)
}

/// 批量完成 / 移动共用 (清单, 任务) 对数组。
pub async fn dida_tasks_complete_many(
    state: &AppState,
    pairs: Vec<(String, String)>,
) -> std::result::Result<usize, String> {
    state.dida.complete_many(&pairs).await.map_err(err_text)
}

pub async fn dida_tasks_move(
    state: &AppState,
    pairs: Vec<(String, String)>,
    to_project_id: String,
) -> std::result::Result<usize, String> {
    state
        .dida
        .move_many(&pairs, &to_project_id)
        .await
        .map_err(err_text)
}

pub async fn dida_task_assign(
    state: &AppState,
    project_id: String,
    task_id: String,
    username: String,
) -> std::result::Result<(), String> {
    state
        .dida
        .assign_task(&project_id, &task_id, &username)
        .await
        .map_err(err_text)
}

pub async fn dida_task_unassign(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> std::result::Result<(), String> {
    state
        .dida
        .unassign_task(&project_id, &task_id)
        .await
        .map_err(err_text)
}

pub async fn dida_project_members(
    state: &AppState,
    project_id: String,
) -> std::result::Result<Vec<crate::app::dida::DidaMember>, String> {
    state
        .dida
        .project_members(&project_id)
        .await
        .map_err(err_text)
}

/// 清单弹窗静态选项：纯本地常量，不联网。
pub async fn dida_list_options(
    _state: &AppState,
) -> crate::app::dida::DidaListOptions {
    crate::app::dida::Service::list_options()
}

/// 新建或更新清单。
pub async fn dida_project_save(
    state: &AppState,
    input: crate::app::dida::DidaProjectInput,
) -> std::result::Result<crate::app::dida::DidaProject, String> {
    state.dida.save_project(input).await.map_err(err_text)
}

/// 一次取回清单、文件夹、任务、笔记与区间内已完成任务。
pub async fn dida_snapshot(
    state: &AppState,
    from: String,
    to: String,
) -> std::result::Result<crate::app::dida::DidaSnapshot, String> {
    Ok(state.dida.snapshot(&from, &to).await)
}

pub async fn dida_view_get(state: &AppState) -> crate::app::dida::DidaView {
    state.dida.view_get().await
}

pub async fn dida_view_set(
    state: &AppState,
    view: crate::app::dida::DidaView,
) -> std::result::Result<crate::app::dida::DidaView, String> {
    state.dida.view_set(view).await.map_err(err_text)
}

/// 恢复进行中：先详情后更新，保留原任务字段。
pub async fn dida_task_reopen(
    state: &AppState,
    project_id: String,
    task_id: String,
) -> std::result::Result<crate::app::dida::DidaTask, String> {
    state
        .dida
        .reopen_task(&project_id, &task_id)
        .await
        .map_err(err_text)
}
