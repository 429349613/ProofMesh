//! Stateless JSON-RPC. Discovery lists only implemented tools; unknown calls
//! cannot reach a second service or a different authorization policy.
use std::sync::Arc;

use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use pm_core::Error;
use serde_json::{Value, json};

use crate::{Api, VERSION, access::Participant, error::bad_json};
mod schema;
mod tools;

const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

fn error(id: &Value, code: i32, message: &str) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})).into_response()
}

pub(super) async fn handle(
    Participant(actor): Participant,
    State(api): State<Arc<Api>>,
    input: Result<Json<Value>, JsonRejection>,
) -> Response {
    let message = match input {
        Ok(Json(value)) => value,
        Err(err) if err.status() == StatusCode::BAD_REQUEST => {
            return (
                StatusCode::BAD_REQUEST,
                error(&Value::Null, -32700, "Parse error"),
            )
                .into_response();
        }
        Err(err) => return bad_json(err),
    };
    let (Some("2.0"), Some(method)) = (message["jsonrpc"].as_str(), message["method"].as_str())
    else {
        return error(&Value::Null, -32600, "Invalid Request");
    };
    // A notification has no reply and cannot trigger a tool mutation.
    let Some(id) = message.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    if !id.is_string() && !id.is_i64() && !id.is_u64() {
        return error(&Value::Null, -32600, "Invalid request id");
    }
    let mut params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return error(id, -32602, "Expected object params");
    }
    let result = match method {
        "initialize" => {
            let version = params["protocolVersion"]
                .as_str()
                .filter(|v| VERSIONS.contains(v))
                .unwrap_or(VERSIONS[0]);
            json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},
                   "serverInfo":{"name":"ProofMesh","version":VERSION}})
        }
        "ping" => json!({}),
        "tools/list" => schema::tools(&actor),
        "tools/call" => {
            if let Some(object) = params.as_object_mut() {
                object.remove("_meta");
                object.entry("arguments").or_insert_with(|| json!({}));
            }
            let Ok(tool) = serde_json::from_value(params) else {
                return error(id, -32602, "Unknown tool or invalid arguments");
            };
            let (failed, text) = match tools::call(&api, &actor, tool).await {
                Ok(payload) => (false, payload.to_string()),
                Err(Error::Forbidden(message)) => return error(id, -32003, message),
                Err(error) => (true, error.to_string()),
            };
            json!({"isError":failed, "content":[{"type":"text","text":text}]})
        }
        _ => return error(id, -32601, "Method not found"),
    };
    Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
}
