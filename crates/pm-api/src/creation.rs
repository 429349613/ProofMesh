use axum::{Json, extract::State, http::StatusCode};
use pm_core::{
    creation::{CreateTask, Override, Permission, SETTING},
    tasks::Detail,
};
use std::{collections::BTreeMap, sync::Arc};

use crate::{Api, ApiError, access::Participant, error::Input};

pub(super) async fn create(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Input(task): Input<CreateTask>,
) -> Result<(StatusCode, Json<Detail>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(api.creation.create(&actor, task).await?),
    ))
}

pub(super) async fn settings(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
) -> Result<Json<BTreeMap<&'static str, Permission>>, ApiError> {
    Ok(Json(BTreeMap::from([(
        SETTING,
        api.creation.settings(&actor).await?,
    )])))
}

pub(super) async fn configure(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Input(patch): Input<Override>,
) -> Result<Json<Permission>, ApiError> {
    Ok(Json(api.creation.configure(&actor, patch).await?))
}
