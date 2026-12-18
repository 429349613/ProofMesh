use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
};
use pm_core::{Error, auth::Actor, collaboration::TimelineQuery, notes::PEER_POLICY};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::{Api, ApiError, access::Participant, delimiter};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProposalFilter {
    status: Option<String>,
}

pub(super) async fn summaries(
    api: &Api,
    actor: &Actor,
    task: &str,
    status: Option<&str>,
) -> pm_core::Result<Value> {
    let delimiter = delimiter()?;
    let proposals = api.tasks.proposals(actor, task, status, &delimiter).await?;
    Ok(json!({
        "task_id":task,"proposals":proposals,"untrusted_data_delimiter":delimiter,"peer_policy":PEER_POLICY
    }))
}

pub(super) async fn feed(
    api: &Api,
    actor: &Actor,
    task: Option<&str>,
    query: TimelineQuery,
) -> pm_core::Result<Value> {
    let delimiter = delimiter()?;
    let timeline = api.tasks.timeline(actor, task, query, &delimiter).await?;
    Ok(json!({
        "orders":timeline.orders,"events":timeline.events,"untrusted_data_delimiter":delimiter,"peer_policy":PEER_POLICY
    }))
}

pub(super) async fn proposals(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    query: Result<Query<ProposalFilter>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(query) = query.map_err(|_| Error::Invalid("invalid proposals query"))?;
    Ok(Json(
        summaries(&api, &actor, &id, query.status.as_deref()).await?,
    ))
}

pub(super) async fn explorations(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    query: Result<Query<TimelineQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(query) = query.map_err(|_| Error::Invalid("invalid explorations query"))?;
    Ok(Json(feed(&api, &actor, Some(&id), query).await?))
}
