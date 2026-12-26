use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    app::AppState,
    domain::quick_notes::{GroupInput, MemoGroup, MemoGroups, NoteInput, QuickNote},
    error::{AppError, AppResult},
};

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    search: String,
    group_id: Option<Uuid>,
    #[serde(default)]
    ungrouped: bool,
    #[serde(default)]
    offset: u32,
    limit: Option<u32>,
}

#[derive(Deserialize)]
pub struct Revision {
    version: i64,
}

pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ListQuery>,
) -> AppResult<Json<Vec<QuickNote>>> {
    if query.group_id.is_some() && query.ungrouped {
        return Err(AppError::BadRequest("choose one memo group filter".into()));
    }
    let limit = query.limit.unwrap_or(24).clamp(1, 100);
    Ok(Json(
        state
            .store
            .list_quick_notes(
                query.search,
                query.group_id,
                query.ungrouped,
                query.offset,
                limit,
            )
            .await?,
    ))
}

pub async fn read(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<QuickNote>> {
    Ok(Json(state.store.quick_note(id).await?))
}

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<NoteInput>,
) -> AppResult<Json<QuickNote>> {
    Ok(Json(state.store.create_quick_note(input).await?))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(revision): Query<Revision>,
    Json(input): Json<NoteInput>,
) -> AppResult<Json<QuickNote>> {
    Ok(Json(
        state
            .store
            .update_quick_note(id, revision.version, input)
            .await?,
    ))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(revision): Query<Revision>,
) -> AppResult<()> {
    state.store.delete_quick_note(id, revision.version).await
}

pub async fn groups(State(state): State<AppState>) -> AppResult<Json<MemoGroups>> {
    Ok(Json(state.store.memo_groups().await?))
}

#[derive(Deserialize)]
pub struct GroupOrder {
    ids: Vec<Uuid>,
}

pub async fn reorder_groups(
    State(state): State<AppState>,
    Json(order): Json<GroupOrder>,
) -> AppResult<()> {
    state.store.reorder_memo_groups(order.ids).await
}

pub async fn create_group(
    State(state): State<AppState>,
    Json(input): Json<GroupInput>,
) -> AppResult<Json<MemoGroup>> {
    Ok(Json(state.store.save_memo_group(None, input).await?))
}
pub async fn rename_group(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(input): Json<GroupInput>,
) -> AppResult<Json<MemoGroup>> {
    Ok(Json(state.store.save_memo_group(Some(id), input).await?))
}
pub async fn delete_group(State(state): State<AppState>, Path(id): Path<Uuid>) -> AppResult<()> {
    state.store.delete_memo_group(id).await
}
