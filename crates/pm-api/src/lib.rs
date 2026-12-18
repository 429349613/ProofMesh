//! HTTP and MCP transports.
mod access;
mod collaboration;
mod creation;
mod error;
mod mcp;
mod notes;
mod planner;
mod tasks;

use access::Member;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, header},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use error::ApiError;
use pm_core::{
    auth::Auth,
    creation::{Creation, CreationStore},
    notes::{NoteStore, Notes},
    planner::{Planner, PlannerStore},
    tasks::{TaskStore, Tasks},
};
use serde_json::{Value, json};
use std::sync::Arc;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn delimiter() -> pm_core::Result<String> {
    let mut nonce = [0u8; 16];
    getrandom::getrandom(&mut nonce).map_err(|_| pm_core::Error::Internal)?;
    Ok(format!("PM_UNTRUSTED_{}", hex::encode(nonce)))
}

struct Api {
    auth: Auth,
    notes: Notes,
    tasks: Tasks,
    planner: Planner,
    creation: Creation,
    public_dashboard: bool,
}

pub struct Options {
    pub public_dashboard: bool,
    pub planner_can_create_tasks: bool,
}

pub fn router<S: NoteStore + TaskStore + PlannerStore + CreationStore + 'static>(
    auth: Auth,
    store: Arc<S>,
    options: Options,
) -> Router {
    let creation = Creation {
        store: store.clone(),
        roster: auth.roster.clone(),
        startup: options.planner_can_create_tasks,
    };
    let notes = Notes {
        store: store.clone(),
        roster: auth.roster.clone(),
    };
    let planner = Planner {
        store: store.clone(),
        roster: auth.roster.clone(),
    };
    Router::new()
        .merge(planner::routes())
        .route("/api/web/bootstrap", get(bootstrap))
        .route("/api/runtime", get(runtime))
        .route("/api/health", get(health))
        .route(
            "/api/admin/settings",
            get(creation::settings).post(creation::configure),
        )
        .route("/api/tasks", get(tasks::catalogue).post(creation::create))
        .route("/api/tasks/{task_id}", get(tasks::detail))
        .route("/api/tasks/{task_id}/credits", get(tasks::credits))
        .route(
            "/api/tasks/{task_id}/proposals",
            get(collaboration::proposals),
        )
        .route(
            "/api/tasks/{task_id}/explorations",
            get(collaboration::explorations),
        )
        .route("/api/tasks/{task_id}/merged", get(tasks::merged))
        .route(
            "/api/tasks/{task_id}/verifications",
            get(tasks::verifications),
        )
        .route(
            "/api/tasks/{task_id}/notes",
            get(notes::list).post(notes::post),
        )
        .route("/mcp", post(mcp::handle))
        .fallback(|| async { ApiError(pm_core::Error::NotFound("unknown route")) })
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(no_store))
        .with_state(Arc::new(Api {
            auth,
            notes,
            tasks: Tasks(store),
            planner,
            creation,
            public_dashboard: options.public_dashboard,
        }))
}

async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert("x-proofmesh-version", HeaderValue::from_static(VERSION));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn bootstrap() -> Json<Value> {
    Json(json!({
        "version":VERSION, "github_enabled":false, "github_bound":false,
        "github_username":null, "installer_origin":null, "tokenless_workbench":false
    }))
}

async fn runtime(State(api): State<Arc<Api>>, headers: HeaderMap) -> Result<Json<Value>, ApiError> {
    if !api.public_dashboard || access::credential(&headers).is_some() {
        match access::identify(&api, &headers).await {
            Ok(actor) => actor.require_participant()?,
            Err(pm_core::Error::Unauthorized) if api.public_dashboard => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Json(json!({
        "service": "ProofMesh", "version": VERSION, "api_mode": "headless",
        "database_backend": "postgresql", "auth_required": true,
        "github_login": false, "public_dashboard": api.public_dashboard,
        "endpoints": {"runtime":"/api/runtime","health":"/api/health","tasks":"/api/tasks","mcp":"/mcp"}
    })))
}

async fn health(Member(actor): Member) -> Json<Value> {
    Json(json!({
        "ok": true, "service": "ProofMesh", "version": VERSION,
        "api_mode": "headless", "database_backend":"postgresql",
        "role": actor.primary(), "roles": actor.roles(), "member_id": actor.member_id(),
        "planner_can_approve_replan":false, "planner_configures_exploration":false
    }))
}
