use super::*;

fn raw(token: &str, content_type: &str, body: impl Into<Body>) -> Request<Body> {
    Request::post("/mcp")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(body.into())
        .unwrap()
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn mcp_negotiates_versions_preserves_ids_and_does_not_mutate_on_notifications() {
    let (mut db, app) = setup().await;
    for (requested, expected) in [("2025-06-18", "2025-06-18"), ("other", "2025-11-25")] {
        let message = json!({"jsonrpc":"2.0","method":"initialize","id":"req-42","params":{"protocolVersion":requested}});
        let (status, result) = request(&app, ALICE, "/mcp", Some(message)).await;
        assert_eq!(status, 200);
        assert_eq!(result["id"], "req-42");
        assert_eq!(result["result"]["protocolVersion"], expected);
    }
    let notification = json!({"jsonrpc":"2.0","method":"tools/call","params":{
        "name":"post_note","arguments":{"task_id":"T","content":"must not be saved"}
    }});
    assert_eq!(
        request(&app, OWNER, "/mcp", Some(notification.clone())).await,
        (202, Value::Null)
    );
    for invalid_id in [json!(1.5), Value::Null, json!(true), json!([])] {
        let mut message = notification.clone();
        message["id"] = invalid_id;
        let (_, result) = request(&app, OWNER, "/mcp", Some(message)).await;
        assert_eq!(result["error"]["code"], -32600);
        assert!(result["id"].is_null());
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_notes")
        .fetch_one(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(count, 0);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn reject_unsupported_inputs_without_echo_or_fallback() {
    let (db, app) = setup().await;
    let (code, err) = send(&app, raw(ADMIN, "application/json", format!("{{{OWNER}"))).await;
    assert_eq!(code, 400);
    assert_eq!(err["error"]["code"], -32700);
    assert!(!err.to_string().contains(OWNER));
    assert_eq!(send(&app, raw(OWNER, "text/plain", "{}")).await.0, 415);
    assert_eq!(
        send(&app, raw(OWNER, "application/json", "x".repeat(65537)))
            .await
            .0,
        413
    );
    for (message, expected) in [
        (json!([]), -32600),
        (json!({"id":1,"method":"ping"}), -32600),
        (json!({"jsonrpc":"2.0","id":1,"method":"unknown"}), -32601),
        (
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":[]}),
            -32602,
        ),
    ] {
        let (_, reply) = request(&app, ALICE, "/mcp", Some(message)).await;
        assert_eq!(reply["error"]["code"], expected, "{reply}");
    }
    let rejected = tool(&app, ADMIN, "unimplemented_tool", json!({"extra":OWNER})).await;
    assert_eq!(rejected["error"]["code"], -32602);
    assert!(!rejected.to_string().contains(OWNER));
    assert_eq!(
        request(
            &app,
            ADMIN,
            "/api/tasks/T/nodes/nodeT/replan",
            Some(json!({}))
        )
        .await
        .0,
        404
    );
    let hello = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    assert_eq!(request(&app, "", "/mcp", Some(hello.clone())).await.0, 401);
    assert_eq!(request(&app, WORKER, "/mcp", Some(hello)).await.0, 403);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn bootstrap_is_safe_and_bearer_ambiguity_is_denied() {
    let (db, app) = setup().await;
    let (code, bootstrap) = request(&app, "", "/api/web/bootstrap", None).await;
    assert_eq!(code, 200);
    assert_eq!(bootstrap["tokenless_workbench"], false);
    assert_eq!(bootstrap["github_enabled"], false);
    assert_eq!(request(&app, "", "/api/runtime", None).await.0, 200);
    assert_eq!(request(&app, "", "/api/health", None).await.0, 401);
    assert_eq!(request(&app, "", "/api/tasks", None).await.0, 401);
    let duplicate = Request::get("/api/health")
        .header(header::AUTHORIZATION, format!("Bearer {OWNER}"))
        .header(header::AUTHORIZATION, format!("Bearer {ALICE}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, duplicate).await.0, 401);
    let api = pm_api::router(
        Auth {
            accounts: db.store.clone(),
            roster: Arc::new(Roster::default()),
            github_sessions: false,
            github_enforced: false,
        },
        db.store.clone(),
        pm_api::Options {
            public_dashboard: false,
            planner_can_create_tasks: false,
        },
    );
    assert_eq!(request(&api, "", "/api/runtime", None).await.0, 401);
    db.cleanup().await;
}
