use crate::{Api, ApiError, access::Participant};
use axum::{
    Json,
    extract::{Path, Query, State, rejection::QueryRejection},
};
use pm_core::{
    Error,
    tasks::{Detail, MergedProof, Summary, Verification},
};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(super) struct TaskFilter {
    pub managed_only: bool,
    pub ready_only: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DetailQuery {
    include_proofs: Option<u8>,
}

pub(super) async fn catalogue(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    query: Result<Query<TaskFilter>, QueryRejection>,
) -> Result<Json<Vec<Summary>>, ApiError> {
    let Query(filter) = query.map_err(|_| Error::Invalid("invalid task catalogue query"))?;
    Ok(Json(
        api.tasks
            .catalogue(&actor, filter.managed_only, filter.ready_only)
            .await?,
    ))
}

pub(super) async fn detail(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    query: Result<Query<DetailQuery>, QueryRejection>,
) -> Result<Json<Detail>, ApiError> {
    let Query(filter) = query.map_err(|_| Error::Invalid("invalid task query"))?;
    let proofs = match filter.include_proofs {
        Some(0) => false,
        Some(1) | None => true,
        _ => return Err(Error::Invalid("include_proofs must be 0 or 1").into()),
    };
    Ok(Json(api.tasks.detail(&actor, &id, proofs).await?))
}

pub(super) async fn merged(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Result<Json<MergedProof>, ApiError> {
    Ok(Json(api.tasks.merged(&actor, &id).await?))
}

pub(super) async fn credits(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Result<Json<pm_core::credits::Credits>, ApiError> {
    Ok(Json(api.tasks.credits(&actor, &id).await?))
}

pub(super) async fn verifications(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Result<Json<Vec<Verification>>, ApiError> {
    Ok(Json(api.tasks.verifications(&actor, &id).await?))
}
