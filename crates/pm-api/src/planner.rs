//! The path is the sole source of target IDs for HTTP requests.
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{MethodRouter, post},
};
use pm_core::{
    planner::{Change, NodeResult},
    policy::Policy,
    tasks::Task,
};
use serde::de::DeserializeOwned;

use crate::{Api, ApiError, access::Participant, error::Input};

pub(super) fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/api/tasks/{task_id}/policy", post(policy))
        .nest(
            "/api/tasks/{task_id}/nodes/{node_id}",
            Router::new()
                .route("/guidance", action(Change::Guidance))
                .route("/routing", action(Change::Routing))
                .route("/release", action(Change::Release))
                .route("/review-count-counterexample", action(Change::Review)),
        )
}

fn action<T: DeserializeOwned + Send + 'static>(change: fn(T) -> Change) -> MethodRouter<Arc<Api>> {
    post(
        move |Participant(actor): Participant,
              State(api): State<Arc<Api>>,
              Path((task, node)): Path<(String, String)>,
              Input(body): Input<T>| async move {
            let result = api
                .planner
                .change(&actor, Some(&task), &node, change(body))
                .await?;
            Ok::<Json<NodeResult>, ApiError>(Json(result))
        },
    )
}

async fn policy(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    Path(task): Path<String>,
    Input(patch): Input<Policy>,
) -> Result<Json<Task>, ApiError> {
    Ok(Json(api.planner.policy(&actor, &task, patch).await?))
}
