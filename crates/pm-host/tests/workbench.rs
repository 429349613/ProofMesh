#[path = "workbench/collaboration.rs"]
mod collaboration;
mod common;
#[path = "workbench/creation.rs"]
mod creation;
#[path = "workbench/identity.rs"]
mod identity;
#[path = "workbench/planner.rs"]
mod planner;
#[path = "workbench/policy.rs"]
mod policy;
#[path = "workbench/protocol.rs"]
mod protocol;
#[path = "workbench/quota.rs"]
mod quota;
#[path = "workbench/tasks.rs"]
mod tasks;

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use common::Fixture;
use pm_core::auth::{Actor, Auth, Role, Roster};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const ALICE: &str = "test-alice-access";
const OWNER: &str = "test-owner-access";
const PLANNER: &str = "test-planner-access";
const CO: &str = "test-co-access";
const ADMIN: &str = "test-admin-access";
const WORKER: &str = "test-verifier-access";
const HOST: &str = "test-local-host";
const NOTES: &str = "/api/tasks/T/notes";

async fn setup() -> (Fixture, Router) {
    let mut db = Fixture::new().await;
    db.store.migrate().await.unwrap();
    db.store.check_schema().await.unwrap();
    sqlx::raw_sql(r#"
        INSERT INTO tasks(task_id,module_name,frozen_statement,imports,backend,owner_planner,co_planners)
        VALUES ('T','Example','synthetic task','[]','lean','owner','["co"]'),
               ('U','Other','synthetic task','[]','lean',NULL,'[]');
        INSERT INTO nodes(node_id,task_id,statement,imports)
        VALUES ('nodeT','T','synthetic node','[]'),('nodeU','U','synthetic node','[]');
        INSERT INTO member_presence(member_key, role, harness, model_id, last_seen_at)
        VALUES ('alice','prover','test-harness','test-model',1);
    "#).execute(&mut db.sql).await.unwrap();
    let mut roster = Roster::default();
    roster.register(HOST.into(), Actor::host()).unwrap();
    for (token, name, role) in [
        (ALICE, "alice", Role::Prover),
        (OWNER, "owner", Role::Planner),
        (CO, "co", Role::Planner),
        (PLANNER, "outsider", Role::Planner),
        (ADMIN, "admin", Role::Admin),
        (WORKER, "worker", Role::DraftVerifier),
    ] {
        roster
            .register(
                token.to_string(),
                Actor::member(name.into(), vec![role]).unwrap(),
            )
            .unwrap();
    }
    let auth = Auth {
        accounts: db.store.clone(),
        roster: Arc::new(roster),
        github_sessions: true,
        github_enforced: false,
    };
    let app = pm_api::router(
        auth,
        db.store.clone(),
        pm_api::Options {
            public_dashboard: true,
            planner_can_create_tasks: true,
        },
    );
    (db, app)
}

async fn send(app: &Router, request: Request<Body>) -> (u16, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(
        response.headers()["x-proofmesh-version"],
        env!("CARGO_PKG_VERSION")
    );
    if status == StatusCode::UNAUTHORIZED {
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "Bearer");
    }
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status.as_u16(), json)
}

async fn request(app: &Router, token: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut builder = Request::builder().uri(path);
    if !token.is_empty() {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(value) => builder
            .method(Method::POST)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(value.to_string())),
        None => builder.body(Body::empty()),
    };
    send(app, request.unwrap()).await
}

async fn tool(app: &Router, token: &str, name: &str, args: Value) -> Value {
    let message = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":args}});
    let (status, body) = request(app, token, "/mcp", Some(message)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], 9);
    body
}

fn result(body: &Value) -> Value {
    assert_eq!(body["result"]["isError"], false, "{body}");
    serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn web_and_mcp_round_trip_notes_and_agree_on_authority() {
    let (mut db, app) = setup().await;
    let (code, body) = request(
        &app,
        ALICE,
        NOTES,
        Some(json!({
            "kind":"proof_idea","content":"  数学\u{200b}提示\n\tOK  ","node_id":"nodeT"
        })),
    )
    .await;
    assert_eq!(code, 201, "{body}");
    assert_eq!(body["note_id"], body["note"]["note_id"]);
    assert_eq!(body["note"]["author_member"], "alice");
    assert_eq!(body["note"]["authority"], "member");
    assert_eq!(body["note"]["content"], "数学提示\n\tOK");
    let feed = result(&tool(&app, OWNER, "list_notes", json!({"task_id":"T"})).await);
    assert_eq!(feed["notes"][0]["note_id"], body["note_id"]);
    let fence = feed["untrusted_data_delimiter"].as_str().unwrap();
    assert_eq!(
        feed["notes"][0]["content"],
        format!("<{fence}>\n数学提示\n\tOK\n</{fence}>")
    );

    let broadcast = result(
        &tool(
            &app,
            CO,
            "post_note",
            json!({
                "task_id":"T","kind":"planner_broadcast","content":"co-planner message"
            }),
        )
        .await,
    );
    assert_eq!(broadcast["authority"], "planner");
    let (code, feed) = request(&app, ALICE, NOTES, None).await;
    assert_eq!(code, 200);
    assert_eq!(feed["notes"][1], broadcast);
    assert_eq!(feed["latest_note_id"], broadcast["note_id"]);
    assert_ne!(feed["untrusted_data_delimiter"], fence);
    let page = request(
        &app,
        ALICE,
        &format!("{NOTES}?kind=proof_idea&node_id=nodeT"),
        None,
    )
    .await
    .1;
    assert_eq!(page["notes"].as_array().unwrap().len(), 1);
    assert_eq!(page["latest_note_id"], broadcast["note_id"]);
    let (harness, model, action): (String, String, String) = sqlx::query_as(
        "SELECT harness,model_id,last_action FROM member_presence WHERE member_key='alice'",
    )
    .fetch_one(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(
        (harness.as_str(), model.as_str(), action.as_str()),
        ("test-harness", "test-model", "post_note")
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn unauthorized_malformed_or_out_of_scope_writes_never_reach_storage() {
    let (mut db, app) = setup().await;
    for (token, expected) in [("", 401), ("not-known", 401), (WORKER, 403)] {
        assert_eq!(
            request(&app, token, &format!("{NOTES}?limit=no"), None)
                .await
                .0,
            expected
        );
        assert_eq!(
            request(&app, token, NOTES, Some(json!({}))).await.0,
            expected
        );
        assert_eq!(
            request(&app, token, "/mcp", Some(json!({}))).await.0,
            expected
        );
    }
    for (input, expected) in [
        (json!({"content":"text", "node_id":"nodeU"}), 400),
        (json!({"content":"text", "node_id":"unknown"}), 404),
        (json!({"content":"text", "authority":"planner"}), 400),
        (json!({"content":"text", "task_id":"U"}), 400),
        (json!({"content":"text", "author_member":"owner"}), 400),
        (json!({"content":"text", "kind":"planner_broadcast"}), 403),
        (json!({"content":"text", "kind":"unknown"}), 400),
        (json!({"content":"\u{202E}\u{0}  "}), 400),
        (json!({"content":format!("disallowed {OWNER}")}), 400),
        (json!({"content":format!("pm_web_{}", "x".repeat(43))}), 400),
        (json!({"content":"测".repeat(683)}), 400),
    ] {
        let (status, response) = request(&app, ALICE, NOTES, Some(input)).await;
        assert_eq!(status, expected, "{response}");
        assert!(!response.to_string().contains(OWNER));
    }
    let other = json!({"content":"test","kind":"planner_broadcast"});
    assert_eq!(request(&app, PLANNER, NOTES, Some(other)).await.0, 403);
    let denied = tool(
        &app,
        PLANNER,
        "post_note",
        json!({"task_id":"T","content":"x","kind":"planner_broadcast"}),
    )
    .await;
    assert_eq!(denied["error"]["code"], -32003);
    let bad_node = tool(
        &app,
        OWNER,
        "post_note",
        json!({"task_id":"T","content":"x","node_id":"nodeU"}),
    )
    .await;
    assert_eq!(bad_node["result"]["isError"], true);
    let forged = tool(
        &app,
        ALICE,
        "post_note",
        json!({"task_id":"T","content":"x","author_member":"owner"}),
    )
    .await;
    assert_eq!(forged["error"]["code"], -32602);
    for (q, code) in [
        ("node_id=nodeU", 400),
        ("node_id=missing", 404),
        ("since_id=-1", 400),
        ("limit=51", 400),
        ("limit=0", 400),
        ("limit=10&limit=2", 400),
        ("unknown=1", 400),
        ("kind=unknown", 400),
    ] {
        assert_eq!(
            request(&app, ALICE, &format!("{NOTES}?{q}"), None).await.0,
            code,
            "{q}"
        );
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_notes")
        .fetch_one(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(count, 0);
    db.cleanup().await;
}
