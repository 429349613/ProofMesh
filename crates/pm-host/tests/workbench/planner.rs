use super::*;

const GUIDANCE: &str = "/api/tasks/T/nodes/nodeT/guidance";
const ROUTING: &str = "/api/tasks/T/nodes/nodeT/routing";
const RELEASE: &str = "/api/tasks/T/nodes/nodeT/release";
const REVIEW: &str = "/api/tasks/T/nodes/nodeT/review-count-counterexample";

async fn lease(db: &mut Fixture) {
    sqlx::raw_sql(
        "UPDATE nodes SET status='LEASED',draft_checkpoint='checkpoint',claimed_by='agent',
         lease_epoch=7,lease_expires_at=extract(epoch FROM now())+3600,
         initial_activity_deadline_at=2,max_verify_attempts=10 WHERE node_id='nodeT';
         INSERT INTO contribution_sessions(task_id,node_id,agent_id,member_key,lease_epoch,started_at,last_activity_at,outcome)
         VALUES ('T','nodeT','old','alice',6,1,4,'ACTIVE'),
                ('T','nodeT','agent','alice',7,1,5,'ACTIVE'),
                ('T','nodeT','agent','alice',7,1,6,'CHECKPOINT');",
    ).execute(&mut db.sql).await.unwrap();
}

async fn check_release(db: &mut Fixture, expected: &str) {
    let row: (String, i32, String, bool) = sqlx::query_as(
        "SELECT status,lease_epoch,draft_checkpoint,claimed_by IS NULL AND lease_expires_at IS NULL
         AND initial_activity_deadline_at IS NULL AND max_verify_attempts IS NULL
         FROM nodes WHERE node_id='nodeT'",
    )
    .fetch_one(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(row, (expected.into(), 7, "checkpoint".into(), true));
    let sessions: Vec<(i32, String, f64, bool)> = sqlx::query_as(
        "SELECT lease_epoch,outcome,active_seconds,ended_at IS NOT NULL
         FROM contribution_sessions ORDER BY session_id",
    )
    .fetch_all(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(
        sessions,
        vec![
            (6, "ACTIVE".into(), 0., false),
            (7, "FORCE_RELEASED".into(), 4., true),
            (7, "CHECKPOINT".into(), 0., false)
        ]
    );
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn planner_scope_applies_to_every_node_action_and_transport() {
    let (mut db, app) = setup().await;
    lease(&mut db).await;
    for (url, name, mut patch) in [
        (
            GUIDANCE,
            "set_node_guidance",
            json!({"guidance":"try induction"}),
        ),
        (ROUTING, "set_node_routing", json!({"min_tier":"A"})),
        (RELEASE, "force_release_node", json!({"reason":"inactive"})),
        (
            REVIEW,
            "review_count_counterexample",
            json!({"failure_id":1,"decision":"confirm","review_note":"checked"}),
        ),
    ] {
        for token in [ALICE, WORKER, PLANNER] {
            assert_eq!(request(&app, token, url, Some(patch.clone())).await.0, 403);
        }
        assert_eq!(
            request(&app, ADMIN, &url.replace("/T/", "/U/"), Some(patch.clone()))
                .await
                .0,
            404
        );
        patch["node_id"] = json!("nodeT");
        assert_eq!(request(&app, ADMIN, url, Some(patch.clone())).await.0, 400);
        for token in [ALICE, PLANNER] {
            let body = tool(&app, token, name, patch.clone()).await;
            assert_eq!(body["error"]["code"], -32003, "{name}: {body}");
        }
        patch["task_id"] = json!("U");
        assert_eq!(
            tool(&app, ADMIN, name, patch).await["result"]["isError"],
            true
        );
    }
    let state: (String, String, Option<String>) = sqlx::query_as(
        "SELECT status, planner_guidance, min_tier FROM nodes WHERE node_id='nodeT'",
    )
    .fetch_one(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(state, ("LEASED".into(), "".into(), None));
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn guidance_and_routing_round_trip_preserves_omitted_fields() {
    let (db, app) = setup().await;
    for token in [HOST, ADMIN, CO, OWNER] {
        let (status, body) = request(
            &app,
            token,
            GUIDANCE,
            Some(json!({"guidance":"  中文\u{200b}\n说明  "})),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["planner_guidance"], "中文\n说明");
    }
    let (status, body) = request(
        &app,
        CO,
        ROUTING,
        Some(json!({"difficulty":"hard","min_tier":"A","preferred_tier":"S"})),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let route = tool(
        &app,
        OWNER,
        "set_node_routing",
        json!({"node_id":"nodeT","min_tier":null}),
    )
    .await;
    assert_eq!(
        result(&route),
        json!({"node_id":"nodeT","min_tier":null,"preferred_tier":"S","difficulty":"hard"})
    );
    for (url, patch) in [
        (ROUTING, json!({"preferred_tier":"s"})),
        (ROUTING, json!({"difficulty":"medium"})),
        (GUIDANCE, json!({"guidance":OWNER})),
        (GUIDANCE, json!({"guidance":"试".repeat(1400)})),
    ] {
        let (status, body) = request(&app, CO, url, Some(patch)).await;
        assert_eq!(status, 400, "{body}");
        assert!(!body.to_string().contains(OWNER));
    }
    let detail = request(&app, ALICE, "/api/tasks/T", None).await.1;
    assert_eq!(detail["nodes"][0]["planner_guidance"], "中文\n说明");
    assert_eq!(detail["nodes"][0]["preferred_tier"], "S");
    let clear = request(&app, CO, ROUTING, Some(json!({"preferred_tier":""}))).await;
    assert_eq!(clear.0, 200);
    assert!(clear.1["preferred_tier"].is_null());
    let clear = tool(&app, OWNER, "set_node_guidance", json!({"node_id":"nodeT"})).await;
    assert_eq!(result(&clear)["planner_guidance"], "");
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn only_one_concurrent_release_can_close_the_current_session() {
    let (mut db, app) = setup().await;
    lease(&mut db).await;
    let (web, rpc) = tokio::join!(
        request(&app, CO, RELEASE, Some(json!({"reason":"stuck"}))),
        tool(
            &app,
            OWNER,
            "force_release_node",
            json!({"node_id":"nodeT"})
        )
    );
    assert!(matches!(web.0, 200 | 400), "{web:?}");
    assert_eq!(rpc["result"]["isError"], web.0 == 200, "{rpc}");
    if web.0 == 200 {
        assert_eq!(web.1["reason"], "stuck");
    } else {
        assert_eq!(result(&rpc)["status"], "OPEN");
    }
    check_release(&mut db, "OPEN").await;
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn batch_dispatch_is_atomic_across_tasks_and_audits_each_target_once() {
    let (mut db, app) = setup().await;
    lease(&mut db).await;
    let dispatch = "set_node_dispatch";
    let mut args = json!({"node_ids":["nodeU","nodeT","nodeT"],"paused":true,"reason":"待补库",
                        "category":"MISSING_IMPORT","force_release":true});
    let denied = tool(&app, PLANNER, dispatch, args.clone()).await;
    assert_eq!(denied["error"]["code"], -32003, "{denied}");
    args["task_id"] = json!("U");
    assert_eq!(
        tool(&app, OWNER, dispatch, args.clone()).await["result"]["isError"],
        true
    );
    args.as_object_mut().unwrap().remove("task_id");
    let before: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM dispatch_events),count(*) FROM nodes WHERE dispatch_paused=1",
    )
    .fetch_one(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(before, (0, 0));
    let response = tool(&app, CO, dispatch, args).await;
    assert_eq!(
        result(&response),
        json!({"node_ids":["nodeT","nodeU"],"paused":true,
                   "force_released":true,"released_node_ids":["nodeT"]})
    );
    check_release(&mut db, "OPEN").await;
    let detail = request(&app, CO, "/api/tasks/T", None).await.1;
    assert_eq!(detail["nodes"][0]["pause_category"], "MISSING_IMPORT");
    assert_eq!(detail["nodes"][0]["pause_reason"], "待补库");
    assert_eq!(detail["paused_count"], 1);
    let resume = tool(
        &app,
        PLANNER,
        dispatch,
        json!({"task_id":"U","node_ids":["nodeU"],"paused":false}),
    )
    .await;
    assert_eq!(result(&resume)["paused"], false);
    let reset:bool=sqlx::query_scalar("SELECT dispatch_paused=0 AND pause_category='' AND pause_reason='' AND dispatch_pause_origin='' FROM nodes WHERE node_id='nodeU'")
        .fetch_one(&mut db.sql).await.unwrap();
    assert!(reset);
    let events: Vec<(String, String, i32)> =
        sqlx::query_as("SELECT node_id,actor,paused FROM dispatch_events ORDER BY event_id")
            .fetch_all(&mut db.sql)
            .await
            .unwrap();
    assert_eq!(
        events,
        vec![
            ("nodeT".into(), "co".into(), 1),
            ("nodeU".into(), "co".into(), 1),
            ("nodeU".into(), "outsider".into(), 0)
        ]
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn counterexample_review_is_versioned_idempotent_and_posts_one_blocker() {
    let (mut db, app) = setup().await;
    lease(&mut db).await;
    sqlx::raw_sql(r#"INSERT INTO negative_cache(id,node_id,version,failure_class,strategy_fingerprint,tried_approach,
          lean_error_digest,verifiable_fact,recommended_action,model_family,compiler_fact,compiler_digest,count_counterexample)
          SELECT i,'nodeT',CASE WHEN i=1 THEN 0 ELSE 1 END,'count','','','','','','','','',
            '{"disposition":"PENDING","instance":"n=4","lhs_lower_bound":2,"rhs_upper_bound":"1","reproduction":"demo","private_extra":"hidden"}'
          FROM generate_series(1,3) AS s(i)"#)
        .execute(&mut db.sql).await.unwrap();
    let report = |id| json!({"failure_id":id,"decision":"confirm","review_note":"复核通过"});
    assert_eq!(request(&app, OWNER, REVIEW, Some(report(1))).await.0, 400);
    let mut dismiss = report(2);
    dismiss["decision"] = json!("dismiss");
    assert_eq!(
        request(&app, OWNER, REVIEW, Some(dismiss)).await.1["status"],
        "LEASED"
    );
    assert_eq!(request(&app, CO, REVIEW, Some(report(2))).await.0, 409);
    let (status, first) = request(&app, CO, REVIEW, Some(report(3))).await;
    assert_eq!(status, 200, "{first}");
    assert_eq!(first["status"], "NEEDS_REPLAN");
    assert_eq!(first["disposition"], "CONFIRMED");
    let replay = tool(
        &app,
        ADMIN,
        "review_count_counterexample",
        json!({
            "node_id":"nodeT","failure_id":3,"decision":"confirm","review_note":"not a replacement"
        }),
    )
    .await;
    assert_eq!(result(&replay), first);
    check_release(&mut db, "NEEDS_REPLAN").await;
    let (status, detail) = request(&app, ALICE, "/api/tasks/T", None).await;
    assert_eq!(status, 200, "{detail}");
    let evidence = &detail["nodes"][0]["count_counterexamples"];
    assert_eq!(evidence.as_array().unwrap().len(), 2);
    assert_eq!(evidence[0]["lhs_lower_bound"], "2");
    assert_eq!(evidence[0]["failure_id"], 3);
    assert_eq!(evidence[0]["review_note"], "复核通过");
    assert_eq!(evidence[0]["reviewed_by"], "co");
    assert_eq!(evidence[1]["disposition"], "DISMISSED");
    assert!(evidence[0].get("private_extra").is_none());
    let notes = request(&app, ALICE, NOTES, None).await.1;
    assert_eq!(notes["notes"].as_array().unwrap().len(), 1);
    assert_eq!(notes["notes"][0]["kind"], "blocker");
    assert_eq!(notes["notes"][0]["authority"], "planner");
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn maintenance_and_rollback_prevent_partial_changes_even_for_admin() {
    let (mut db, app) = setup().await;
    lease(&mut db).await;
    sqlx::query("INSERT INTO host_maintenance(singleton,enabled) VALUES(1,1)")
        .execute(&mut db.sql)
        .await
        .unwrap();
    for url in [RELEASE, "/api/tasks/T/policy", GUIDANCE, ROUTING] {
        assert_eq!(request(&app, ADMIN, url, Some(json!({}))).await.0, 503);
    }
    let pause = json!({"node_ids":["nodeT"],"paused":true,"reason":"test","force_release":true});
    let rpc = tool(&app, ADMIN, "set_node_dispatch", pause.clone()).await;
    assert_eq!(
        rpc["result"]["content"][0]["text"],
        "service under maintenance"
    );
    // Force a database failure after the session and node have been updated.
    sqlx::raw_sql(
        "UPDATE host_maintenance SET enabled=0;
        ALTER TABLE dispatch_events ADD CONSTRAINT test_abort CHECK (reason<>'test')",
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    let fail = tool(&app, CO, "set_node_dispatch", pause).await;
    assert_eq!(fail["result"]["content"][0]["text"], "storage unavailable");
    let state:bool=sqlx::query_scalar(
        "SELECT status='LEASED' AND dispatch_paused=0 AND
         (SELECT count(*) FROM contribution_sessions WHERE outcome='ACTIVE')=2 FROM nodes WHERE node_id='nodeT'"
    ).fetch_one(&mut db.sql).await.unwrap();
    assert!(state);
    db.cleanup().await;
}
