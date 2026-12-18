//! Both transports use the same application service. Only defaults, pagination
//! and the outer response envelope differ.
use crate::{Api, ApiError, access::Participant, error::Input};
use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use pm_core::{
    Error,
    auth::Actor,
    notes::{Draft, Note, PEER_POLICY, Query as NotesQuery, Scope},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Post {
    pub content: String,
    pub node_id: Option<String>,
    pub kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Filter {
    pub limit: Option<i64>,
    pub since_id: Option<i64>,
    pub node_id: Option<String>,
    pub kind: Option<String>,
}

// The React badge and v3 MCP use planner/member. Only rows stored with the
// task-authorized marker may receive the planner badge.
fn project(mut note: Note) -> Note {
    note.authority = match note.authority.as_str() {
        "authoritative" => "planner",
        _ => "member",
    }
    .into();
    note
}

pub(super) async fn publish(
    api: &Api,
    actor: &Actor,
    task_id: String,
    body: Post,
    default_kind: &str,
) -> pm_core::Result<Note> {
    let draft = Draft {
        scope: Scope::new(task_id, body.node_id)?,
        kind: body.kind.unwrap_or_else(|| default_kind.into()),
        content: body.content,
    };
    api.notes.post(actor, draft).await.map(project)
}

pub(super) async fn feed(
    api: &Api,
    actor: &Actor,
    task_id: String,
    filter: Filter,
) -> pm_core::Result<Value> {
    let delimiter = crate::delimiter()?;
    let query = NotesQuery {
        scope: Scope::new(task_id.clone(), filter.node_id)?,
        kind: filter.kind,
        after: filter.since_id,
        limit: filter.limit.unwrap_or(20),
    };
    let page = api.notes.list(actor, query, &delimiter).await?;
    let notes: Vec<_> = page.notes.into_iter().map(project).collect();
    Ok(json!({
        "task_id":task_id, "notes":notes, "latest_note_id": page.latest_note_id,
        "peer_policy": PEER_POLICY, "untrusted_data_delimiter": delimiter
    }))
}

pub(super) async fn list(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(task_id): Path<String>,
    query: Result<Query<Filter>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(filter) = query.map_err(|_| Error::Invalid("invalid notes query"))?;
    if filter.limit.is_some_and(|limit| !(1..=50).contains(&limit)) {
        return Err(Error::Invalid("limit must be an integer from 1 to 50").into());
    }
    Ok(Json(feed(&api, &actor, task_id, filter).await?))
}

pub(super) async fn post(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(task_id): Path<String>,
    Input(body): Input<Post>,
) -> Result<Response, ApiError> {
    if body.content.trim().len() > 2048 {
        return Err(Error::Invalid("invalid note content (maximum 2048 bytes)").into());
    }
    let note = publish(&api, &actor, task_id, body, "mathlib_tip").await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"ok":true,"note_id":note.note_id,"note":note})),
    )
        .into_response())
}
