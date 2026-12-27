use crate::{
    app::AppState,
    domain::{
        AgentRun, Conversation, CreateConversationRequest,
        groups::{ChatGroup, GroupDispatch, SaveGroupRequest},
    },
    error::{AppError, AppResult},
};
use axum::{
    Json,
    extract::{Path, State},
};
use uuid::Uuid;

#[derive(serde::Serialize)]
pub struct GroupSummary {
    #[serde(flatten)]
    group: ChatGroup,
    active_task_count: usize,
}
#[derive(serde::Serialize)]
pub struct GroupConversation {
    #[serde(flatten)]
    conversation: Conversation,
    active_task_count: usize,
}

pub async fn list(State(state): State<AppState>) -> AppResult<Json<Vec<GroupSummary>>> {
    let counts = state.store.active_dispatch_counts(true).await?;
    Ok(Json(
        state
            .store
            .list_groups()
            .await?
            .into_iter()
            .map(|group| {
                let active_task_count = counts.get(&group.id).copied().unwrap_or(0);
                GroupSummary {
                    group,
                    active_task_count,
                }
            })
            .collect(),
    ))
}
pub async fn create(
    State(state): State<AppState>,
    Json(request): Json<SaveGroupRequest>,
) -> AppResult<Json<ChatGroup>> {
    Ok(Json(state.store.save_group(None, request).await?))
}
pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<SaveGroupRequest>,
) -> AppResult<Json<ChatGroup>> {
    Ok(Json(state.store.save_group(Some(id), request).await?))
}
pub async fn delete(State(state): State<AppState>, Path(id): Path<Uuid>) -> AppResult<()> {
    for c in state.store.list_group_conversations(id).await? {
        crate::app::groups::stop(&state, c.id).await?;
    }
    state.store.delete_group(id).await
}
pub async fn conversations(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<GroupConversation>>> {
    let counts = state.store.active_dispatch_counts(false).await?;
    Ok(Json(
        state
            .store
            .list_group_conversations(id)
            .await?
            .into_iter()
            .map(|conversation| {
                let active_task_count = counts.get(&conversation.id).copied().unwrap_or(0);
                GroupConversation {
                    conversation,
                    active_task_count,
                }
            })
            .collect(),
    ))
}
pub async fn create_conversation(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<CreateConversationRequest>,
) -> AppResult<Json<Conversation>> {
    Ok(Json(
        state.store.create_group_conversation(id, request).await?,
    ))
}
pub async fn runs(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<AgentRun>>> {
    let ids = state.store.list_group_conversation_ids(id).await?;
    Ok(Json(state.run_manager.active_for_conversations(&ids)))
}

#[derive(serde::Serialize)]
pub struct GroupSync {
    updated_at: chrono::DateTime<chrono::Utc>,
    message_count: usize,
    revision: String,
    run: Option<AgentRun>,
}

pub async fn sync(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<GroupSync>> {
    let (updated_at, message_count, revision) = state.store.group_sync_state(id).await?;
    Ok(Json(GroupSync {
        updated_at,
        message_count,
        revision,
        run: state.run_manager.active_for_conversation(id),
    }))
}

pub async fn tasks(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<GroupDispatch>>> {
    state
        .store
        .group_for_conversation(id)
        .await?
        .ok_or(AppError::NotFound)?;
    let mut tasks = state.store.list_group_dispatches(Some(id)).await?;
    for task in &mut tasks {
        let run_id = if task.status == "processing" {
            task.coordinator_run_id
        } else {
            task.run_id
        };
        task.phase = run_id
            .and_then(|id| state.run_manager.get(id).ok())
            .and_then(|run| run.phase);
    }
    Ok(Json(tasks))
}
pub async fn cancel_task(
    State(state): State<AppState>,
    Path((conversation_id, id)): Path<(Uuid, Uuid)>,
) -> AppResult<()> {
    if state.store.get_group_dispatch(id).await?.conversation_id != conversation_id {
        return Err(AppError::NotFound);
    }
    crate::app::groups::cancel_dispatch(&state, id).await
}
pub async fn stop(State(state): State<AppState>, Path(id): Path<Uuid>) -> AppResult<()> {
    state
        .store
        .group_for_conversation(id)
        .await?
        .ok_or(AppError::NotFound)?;
    crate::app::groups::stop(&state, id).await
}

pub async fn retry_coordinator(
    State(state): State<AppState>,
    Path((conversation_id, id)): Path<(Uuid, Uuid)>,
) -> AppResult<()> {
    let task = state.store.get_group_dispatch(id).await?;
    if task.conversation_id != conversation_id || task.direct {
        return Err(AppError::NotFound);
    }
    state
        .store
        .set_group_stopped(conversation_id, false)
        .await?;
    state
        .store
        .update_group_dispatch(id, |d| {
            if d.status == "done" && d.coordinator_error.is_some() {
                d.status = "replied".into();
                d.coordinator_error = None;
                d.coordinator_run_id = None;
            }
        })
        .await?;
    Ok(())
}
