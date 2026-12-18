use super::*;

const TASKS: &str = "/api/tasks";
const SETTINGS: &str = "/api/admin/settings";
const KEY: &str = "planner_can_create_tasks";

fn input() -> Value {
    json!({
        "module_name":"Example.Case",
        "frozen_statement":"theorem demo_goal (n : ℕ) : n = n",
        "imports":["Mathlib","Mathlib"],"allowed_imports":["Std","Lean"],
        "co_planners":["co"], "tags":["example"]
    })
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn create_root_has_consistent_ids_imports_defaults_and_no_implicit_verification() {
    let (db, app) = setup().await;
    let (status, body) = request(&app, OWNER, TASKS, Some(input())).await;
    assert_eq!(status, 201, "{body}");
    let id = body["task_id"].as_str().unwrap();
    assert!(id.starts_with("task_"));
    assert_eq!(body["priority"], 10);
    assert_eq!(body["tags"], json!(["example"]));
    assert_eq!(body["owner_planner"], "owner");
    assert_eq!(body["co_planners"], json!(["co"]));
    assert_eq!(body["dispatch_enabled"], true);
    assert_eq!(body["status"], "ACTIVE");
    assert_eq!(body["backend"], "lean");
    assert_eq!(body["imports"], json!(["Mathlib"]));
    let root = &body["nodes"][0];
    assert!(root["node_id"].as_str().unwrap().starts_with("root_"));
    assert_eq!(root["statement"], body["frozen_statement"]);
    assert_eq!(root["status"], "OPEN");
    assert_eq!(
        request(&app, CO, &format!("{TASKS}/{id}"), None).await.1,
        body
    );
    let merge = result(&tool(&app, OWNER, "get_merged_proof", json!({"task_id":id})).await);
    assert_eq!(merge["compiler_checked"], false);
    assert_eq!(merge["allowed_imports"], json!(["Lean", "Mathlib", "Std"]));
    let mut explicit = input();
    explicit["task_id"] = json!("New");
    explicit["root_node_id"] = json!("New.root");
    explicit["dispatch_enabled"] = json!(false);
    let task = result(&tool(&app, ADMIN, "create_task", explicit).await);
    assert_eq!(task["owner_planner"], Value::Null);
    assert_eq!(task["dispatch_enabled"], false);
    let detail = request(&app, ALICE, "/api/tasks/New", None).await.1;
    assert_eq!(detail["nodes"][0]["node_id"], "New.root");
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn invalid_or_conflicting_creation_never_leaves_an_orphan() {
    let (mut db, app) = setup().await;
    assert_eq!(request(&app, ALICE, TASKS, Some(input())).await.0, 403);
    assert_eq!(
        tool(&app, ALICE, "create_task", input()).await["error"]["code"],
        -32003
    );
    for (key, value) in [
        ("priority", json!(null)),
        ("module_name", json!("bad/name")),
        ("module_name", json!("Flat")),
        ("frozen_statement", json!(" \t")),
        ("shared_prelude", json!(ADMIN)),
        ("frozen_statement", json!("abc\u{202e}def")),
        ("imports", json!(["../../path"])),
        ("owner_planner", json!("alice")),
        ("task_id", json!("invalid/id")),
        ("backend", json!("unverified")),
        ("glue_proof", json!("any")),
        ("child_specs", json!([])),
        ("root_node_id", json!("")),
    ] {
        let mut bad = input();
        bad[key] = value;
        let (code, err) = request(&app, OWNER, TASKS, Some(bad)).await;
        assert_eq!(code, 400, "{key}: {err}");
        assert!(!err.to_string().contains(ADMIN));
    }
    for (key, value) in [("task_id", "T"), ("root_node_id", "nodeT")] {
        let mut conflict = input();
        conflict[key] = json!(value);
        assert_eq!(request(&app, ADMIN, TASKS, Some(conflict)).await.0, 409);
    }
    let counts: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM tasks), (SELECT count(*) FROM nodes)")
            .fetch_one(&mut db.sql)
            .await
            .unwrap();
    assert_eq!(counts, (2, 2));
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn operator_setting_has_one_concurrent_winner_and_controls_both_transports() {
    let (db, app) = setup().await;
    let patch = |expected, value| json!({"key":KEY,"expected":expected,"value":value});
    let disable = patch(0, json!(false));
    for token in [ALICE, CO, OWNER] {
        assert_eq!(request(&app, token, SETTINGS, None).await.0, 403);
        assert_eq!(
            request(&app, token, SETTINGS, Some(disable.clone()))
                .await
                .0,
            403
        );
    }
    assert_eq!(
        request(&app, ADMIN, SETTINGS, Some(json!({"key":KEY,"expected":0})))
            .await
            .0,
        400
    );
    let current = request(&app, ADMIN, SETTINGS, None).await.1;
    assert_eq!(
        current[KEY],
        json!({"value":true,"startup":true,"overridden":false,"version":0})
    );
    let (a, b) = tokio::join!(
        request(&app, ADMIN, SETTINGS, Some(disable.clone())),
        request(&app, HOST, SETTINGS, Some(disable))
    );
    assert!(matches!((a.0, b.0), (200, 409) | (409, 200)), "{a:?} {b:?}");
    assert_eq!(request(&app, OWNER, TASKS, Some(input())).await.0, 403);
    assert_eq!(
        tool(&app, PLANNER, "create_task", input()).await["error"]["code"],
        -32003
    );
    assert_eq!(request(&app, ADMIN, TASKS, Some(input())).await.0, 201);
    let reset = request(&app, ADMIN, SETTINGS, Some(patch(1, Value::Null))).await;
    assert_eq!(
        reset.1,
        json!({"value":true,"startup":true,"overridden":false,"version":2})
    );
    assert_eq!(request(&app, OWNER, TASKS, Some(input())).await.0, 201);
    db.cleanup().await;
}
