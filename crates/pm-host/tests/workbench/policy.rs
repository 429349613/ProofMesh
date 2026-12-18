use super::*;

const POLICY: &str = "/api/tasks/T/policy";
const UPDATE: &str = "update_task_policy";

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn co_planners_can_echo_web_form_but_only_an_owner_or_admin_can_change_members() {
    let (db, app) = setup().await;
    let web = json!({
        "priority":22,"dispatch_enabled":false,"owner_planner":"owner","co_planners":["co"],
        "exploration_enabled":false,"exploration_active_limit":0,"exploration_draft_limit":null
    });
    for token in [WORKER, ALICE, PLANNER] {
        assert_eq!(request(&app, token, POLICY, Some(web.clone())).await.0, 403);
    }
    let (code, saved) = request(&app, CO, POLICY, Some(web)).await;
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["priority"], 22);
    assert_eq!(saved["dispatch_enabled"], false);
    for patch in [
        json!({"owner_planner":null,"priority":3}),
        json!({"co_planners":["outsider","co"]}),
        json!({"owner_planner":"co","co_planners":[]}),
    ] {
        let (status, error) = request(&app, CO, POLICY, Some(patch.clone())).await;
        assert_eq!(status, 403, "{error}");
        let mut args = patch;
        args["task_id"] = json!("T");
        let rpc = tool(&app, CO, UPDATE, args).await;
        assert_eq!(rpc["error"]["code"], -32003, "{rpc}");
    }
    for id in ["alice", "worker", "unknown"] {
        let (status, body) = request(&app, OWNER, POLICY, Some(json!({"owner_planner":id}))).await;
        assert_eq!(status, 400, "{body}");
    }
    let response = tool(
        &app,
        OWNER,
        UPDATE,
        json!({"task_id":"T","co_planners":["co","outsider","co"]}),
    )
    .await;
    let update = result(&response);
    assert_eq!(update["priority"], 22);
    assert_eq!(update["co_planners"], json!(["co", "outsider"]));
    let reordered = tool(
        &app,
        PLANNER,
        UPDATE,
        json!({"task_id":"T","co_planners":["outsider","co"],"priority":3}),
    )
    .await;
    assert_eq!(result(&reordered)["co_planners"], json!(["co", "outsider"]));
    let transfer = tool(
        &app,
        OWNER,
        UPDATE,
        json!({"task_id":"T","owner_planner":"co","co_planners":[]}),
    )
    .await;
    assert_eq!(result(&transfer)["owner_planner"], "co");
    assert_eq!(
        request(&app, OWNER, POLICY, Some(json!({"priority":11})))
            .await
            .0,
        403
    );
    assert_eq!(
        request(&app, CO, POLICY, Some(json!({"co_planners":["owner"]})))
            .await
            .0,
        200
    );
    let detached = tool(
        &app,
        ADMIN,
        UPDATE,
        json!({"task_id":"T","owner_planner":null}),
    )
    .await;
    assert_eq!(result(&detached)["owner_planner"], Value::Null);
    assert_eq!(
        request(&app, PLANNER, POLICY, Some(json!({"priority":11})))
            .await
            .0,
        200
    );
    assert_eq!(
        request(
            &app,
            PLANNER,
            POLICY,
            Some(json!({"owner_planner":"outsider"}))
        )
        .await
        .0,
        403
    );
    assert_eq!(
        request(&app, HOST, POLICY, Some(json!({"owner_planner":"owner"})))
            .await
            .0,
        200
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn revocation_committed_while_a_node_writer_waits_is_observed() {
    let (mut db, app) = setup().await;
    sqlx::raw_sql("BEGIN; UPDATE tasks SET co_planners='[]' WHERE task_id='T';")
        .execute(&mut db.sql)
        .await
        .unwrap();
    let client = app.clone();
    let writer = tokio::spawn(async move {
        tool(
            &client,
            CO,
            "set_node_dispatch",
            json!({"node_ids":["nodeT"],"paused":true,"reason":"pending"}),
        )
        .await
    });
    // Observe the actual lock wait rather than relying on a scheduling delay.
    tokio::time::timeout(std::time::Duration::from_secs(4),async {
        loop {
            let waiting:bool=sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_locks WHERE NOT granted AND pg_backend_pid()=ANY(pg_blocking_pids(pid)))"
            ).fetch_one(&mut db.sql).await.unwrap();
            if waiting { break; }
            tokio::task::yield_now().await;
        }
    }).await.expect("writer waiting for task lock");
    sqlx::query("COMMIT").execute(&mut db.sql).await.unwrap();
    let response = writer.await.unwrap();
    assert_eq!(response["error"]["code"], -32003, "{response}");
    let (code, detail) = request(&app, CO, "/api/tasks/T", None).await;
    assert_eq!(code, 200);
    assert_eq!(detail["nodes"][0]["dispatch_paused"], false);
    assert_eq!(
        request(
            &app,
            CO,
            NOTES,
            Some(json!({"kind":"planner_broadcast","content":"x"}))
        )
        .await
        .0,
        403
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn policy_validation_tag_conflicts_and_reserved_catalogue_state_are_atomic() {
    let (mut db, app) = setup().await;
    for invalid in [
        json!({"priority":101}),
        json!({"priority":0}),
        json!({"priority":true}),
        json!({"unknown":true}),
        json!({"expected_tags":[]}),
        json!({"tags":["goldbach:catalogue-paused"]}),
        json!({"tags":["数".repeat(22)]}),
        json!({"tags":[CO]}),
        json!({"co_planners":["bad/id"]}),
        json!({"catalogue_paused":true}),
    ] {
        let (status, body) = request(&app, ADMIN, POLICY, Some(invalid)).await;
        assert_eq!(status, 400, "{body}");
        assert!(!body.to_string().contains(CO));
    }
    let (a, b) = tokio::join!(
        request(
            &app,
            OWNER,
            POLICY,
            Some(json!({"tags":[" a ","a"],"expected_tags":[], "priority":5}))
        ),
        request(
            &app,
            CO,
            POLICY,
            Some(json!({"tags":["b"],"expected_tags":[], "priority":6}))
        )
    );
    assert!(matches!((a.0, b.0), (200, 409) | (409, 200)), "{a:?} {b:?}");
    let stored = request(&app, ALICE, "/api/tasks/T", None).await.1;
    let (tags, priority) = if a.0 == 200 {
        (json!(["a"]), 5)
    } else {
        (json!(["b"]), 6)
    };
    assert_eq!(stored["tags"], tags);
    assert_eq!(stored["priority"], priority);
    sqlx::raw_sql(r#"
        INSERT INTO tasks(task_id,module_name,frozen_statement,imports,backend,owner_planner,tags)
        VALUES('L-test-7','Gap','synthetic','[]','lean','owner','["blue","goldbach:catalogue-paused"]');
        INSERT INTO runtime_settings(name,value,version) VALUES
        ('task_breaker_evidence:L-test-7','{"paused_through":53,"reset_through":0}',3);
    "#).execute(&mut db.sql).await.unwrap();
    let gap = "/api/tasks/L-test-7/policy";
    let (code, tags) = request(
        &app,
        OWNER,
        gap,
        Some(json!({"tags":["red"],"expected_tags":["blue"]})),
    )
    .await;
    assert_eq!(code, 200, "{tags}");
    assert_eq!(tags["catalogue_paused"], true);
    assert_eq!(tags["tags"], json!(["red"]));
    assert_eq!(
        request(&app, OWNER, gap, Some(json!({"catalogue_paused":false})))
            .await
            .0,
        403
    );
    let (code, task) = request(&app, ADMIN, gap, Some(json!({"catalogue_paused":false}))).await;
    assert_eq!(code, 200, "{task}");
    assert_eq!(task["catalogue_paused"], false);
    let ack:(i64,String)=sqlx::query_as("SELECT version,value::jsonb->>'reset_through' FROM runtime_settings WHERE name='task_breaker_evidence:L-test-7'")
        .fetch_one(&mut db.sql).await.unwrap();
    assert_eq!(ack, (4, "53".into()));
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn changing_exploration_budgets_requires_admin_and_disable_stops_open_orders_once() {
    let (mut db, app) = setup().await;
    let settings = json!({"exploration_enabled":true,"exploration_active_limit":3,"exploration_draft_limit":6});
    assert_eq!(
        request(&app, OWNER, POLICY, Some(settings.clone())).await.0,
        403
    );
    assert_eq!(
        request(&app, HOST, "/api/tasks/U/policy", Some(settings.clone()))
            .await
            .0,
        400
    );
    assert_eq!(
        request(&app, ADMIN, POLICY, Some(settings.clone())).await.0,
        200
    );
    sqlx::raw_sql(
        "UPDATE exploration_settings SET drafts_used=4;
         INSERT INTO explorations(task_id,node_id,version,direction,delegated_by,planner_agent,operations,minutes,token_budget,created_at)
         VALUES('T','nodeT',1,'example','owner','planner','[]',10,10,1);
         INSERT INTO exploration_grants(credential,work_id,epoch,operator,parent_credential,handoff_until)
         SELECT 'test',work_id,epoch,'alice','test-parent',extract(epoch FROM now())+900 FROM explorations;
         INSERT INTO exploration_decisions(task_id,node_id,version,obstacle) VALUES('T','nodeT',1,'unknown')",
    ).execute(&mut db.sql).await.unwrap();
    let mut echo = settings;
    echo["priority"] = json!(88);
    assert_eq!(request(&app, CO, POLICY, Some(echo)).await.0, 200);
    let detail = request(&app, CO, "/api/tasks/T", None).await.1;
    assert_eq!(
        detail["exploration"],
        json!({"enabled":true,"max_active":3,"draft_limit":6,"drafts_used":4,"pending_decisions":1})
    );
    assert_eq!(
        request(&app, OWNER, POLICY, Some(json!({"owner_planner":null})))
            .await
            .0,
        400
    );
    for _ in 0..2 {
        let (status, body) = request(
            &app,
            ADMIN,
            POLICY,
            Some(json!({"exploration_enabled":false})),
        )
        .await;
        assert_eq!(status, 200, "{body}");
    }
    let state:(String,bool,i64,i32)=sqlx::query_as(
        "SELECT status, handoff_until<=extract(epoch FROM clock_timestamp())+300,
          (SELECT count(*) FROM exploration_events WHERE kind='stopped'),drafts_used
         FROM explorations JOIN exploration_grants USING(work_id) JOIN exploration_settings USING(task_id)"
    ).fetch_one(&mut db.sql).await.unwrap();
    assert_eq!(state, ("STOPPED".into(), true, 1, 4));
    db.cleanup().await;
}
