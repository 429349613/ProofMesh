use super::*;

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn task_counts_readiness_and_expired_leases_are_snapshot_projections() {
    let (mut db, app) = setup().await;
    sqlx::raw_sql(r#"
        UPDATE nodes SET status='LEASED',claimed_by='previous',lease_expires_at=1 WHERE node_id='nodeT';
        UPDATE tasks SET tags='["alpha","goldbach:catalogue-paused"]' WHERE task_id='U';
        INSERT INTO nodes(node_id,task_id,statement,imports,depends_on,status) VALUES
          ('shared','T','shared','["Mathlib"]','[]','OPEN'),
          ('blocked','T','missing dependency','[]','["absent"]','OPEN'),
          ('extension','T','custom import','["Custom.Module"]','[]','OPEN'),
          ('dead','T','pruned','[]','[]','PRUNED'),
          ('ready','T','valid dependency','[]','["dep"]','OPEN'),
          ('dep','T','dependency','["Std"]','[]','VERIFIED');
        INSERT INTO node_edges(task_id,parent_id,child_id) VALUES('T','shared','ready');
    "#).execute(&mut db.sql).await.unwrap();
    let (status, list) = request(&app, ALICE, "/api/tasks", None).await;
    assert_eq!(status, 200, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["open_nodes"], 4);
    assert_eq!(list[0]["leased_nodes"], 0);
    assert_eq!(list[0]["total_leaves"], 5);
    assert_eq!(list[0]["verified_leaves"], 1);
    assert_eq!(list[0]["solvability"]["ready_open_nodes"], 2);
    assert_eq!(list[1]["open_nodes"], 0);
    assert_eq!(list[1]["catalogue_paused"], true);
    assert_eq!(list[1]["tags"], json!(["alpha"]));
    let (status, detail) = request(&app, ALICE, "/api/tasks/T?include_proofs=0", None).await;
    assert_eq!(status, 200);
    assert_eq!(detail["nodes"][0]["status"], "OPEN");
    assert!(detail["nodes"][0]["claimed_by"].is_null());
    let stored: String = sqlx::query_scalar("SELECT status FROM nodes WHERE node_id='nodeT'")
        .fetch_one(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(stored, "LEASED");
    assert_eq!(
        request(&app, ALICE, "/api/tasks?managed_only=true", None)
            .await
            .0,
        403
    );
    assert_eq!(
        request(&app, ALICE, "/api/tasks?ready_only=true", None)
            .await
            .1,
        json!([list[0]])
    );
    assert_eq!(
        request(&app, CO, "/api/tasks?managed_only=true", None)
            .await
            .1,
        json!([list[0]])
    );
    assert_eq!(
        request(&app, PLANNER, "/api/tasks?managed_only=true", None)
            .await
            .1,
        json!([])
    );
    assert_eq!(
        result(&tool(&app, OWNER, "list_tasks", json!({})).await),
        list
    );
    assert_eq!(
        tool(&app, ALICE, "list_tasks", json!({})).await["error"]["code"],
        -32003
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn merged_source_and_diagnostics_follow_the_same_visibility_at_both_boundaries() {
    let (mut db, app) = setup().await;
    sqlx::query("UPDATE tasks SET backend='test',merged_source='SOURCE_MARKER',merge_error='DIAGNOSTIC_MARKER' WHERE task_id='T'")
        .execute(&mut db.sql).await.unwrap();
    for (token, url) in [
        (ALICE, "/api/tasks/T"),
        (ALICE, "/api/tasks/T?include_proofs=1"),
        (OWNER, "/api/tasks/T?include_proofs=0"),
        (ADMIN, "/api/tasks"),
    ] {
        let (status, payload) = request(&app, token, url, None).await;
        assert_eq!(status, 200);
        assert!(!payload.to_string().contains("_MARKER"));
    }
    assert_eq!(
        request(&app, ALICE, "/api/tasks/T/merged", None).await.0,
        403
    );
    assert_eq!(
        request(&app, ALICE, "/api/tasks/missing/merged", None)
            .await
            .0,
        403
    );
    assert_eq!(
        request(&app, OWNER, "/api/tasks/missing/merged", None)
            .await
            .0,
        404
    );
    assert_eq!(
        request(&app, OWNER, "/api/tasks/T?include_proofs=2", None)
            .await
            .0,
        400
    );
    let (status, proof) = request(&app, OWNER, "/api/tasks/T/merged", None).await;
    assert_eq!(status, 200);
    assert_eq!(proof["merged_source"], "SOURCE_MARKER");
    assert_eq!(proof["compiler_checked"], false);
    let body = tool(&app, OWNER, "get_merged_proof", json!({"task_id":"T"})).await;
    assert_eq!(result(&body), proof);
    let body = tool(&app, ALICE, "get_merged_proof", json!({"task_id":"T"})).await;
    assert_eq!(body["error"]["code"], -32003);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn verification_list_is_scoped_capped_and_newest_first() {
    let (mut db, app) = setup().await;
    sqlx::query(
        "INSERT INTO verifications(node_id,lease_epoch,tier,backend,ok,guard_ok,duration_ms,
                                   lean_error_digest,verifiable_fact,compiler_checked)
         SELECT CASE WHEN n=33 THEN 'nodeU' ELSE 'nodeT' END,0,'L1','test',0,1,n,'','',0
         FROM generate_series(1,33) n",
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    let (status, runs) = request(&app, ALICE, "/api/tasks/T/verifications", None).await;
    assert_eq!(status, 200, "{runs}");
    let rows = runs.as_array().unwrap();
    assert_eq!(rows.len(), 30);
    assert!(
        rows.iter()
            .all(|r| r["node_id"] == "nodeT" && r["guard_ok"] == true && r["ok"] == false)
    );
    assert_eq!(rows[0]["duration_ms"], 32);
    assert_eq!(rows[29]["duration_ms"], 3);
    assert_eq!(
        request(&app, ALICE, "/api/tasks/missing/verifications", None)
            .await
            .0,
        404
    );
    assert_eq!(
        request(&app, WORKER, "/api/tasks/T/verifications", None)
            .await
            .0,
        403
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn task_credits_isolate_other_tasks_and_count_proof_work_once() {
    let (mut db, app) = setup().await;
    sqlx::raw_sql(
        "UPDATE nodes SET status='DECOMPOSED',contributor='owner:plan',model_id='planner-model' WHERE node_id='nodeT';
         UPDATE nodes SET status='VERIFIED',contributor='unrelated' WHERE node_id='nodeU';
         INSERT INTO nodes(task_id,node_id,parent_node_id,statement,imports,status,contributor,difficulty,model_id)
         VALUES ('T','n1','nodeT','goal A','[]','VERIFIED','alice:api','hard','solver-model'),
                ('T','n2','nodeT','goal B','[]','VERIFIED','owner:cli','normal','solver-model'),
                ('T','n3','nodeT','removed','[]','PRUNED','unrelated','normal','unused');
         INSERT INTO contribution_sessions(task_id,node_id,agent_id,member_key,started_at,last_activity_at,
                active_seconds,verify_calls,saved_checkpoint,reported_total_tokens)
         VALUES ('T','n1','api','co',0,70,60,3,1,18446744073709551615),
                ('T','n1','api','co',0,70,30,1,1,5);
         INSERT INTO exploration_settings(task_id,max_active,draft_limit) VALUES('T',4,5);
         INSERT INTO explorations(task_id,node_id,version,direction,delegated_by,planner_agent,operations,minutes,token_budget,tokens_used,created_at)
         VALUES('T','nodeT',1,'test','owner','planner','[]',5,100,95,1);
         INSERT INTO exploration_events(work_id,operator,agent,epoch,kind,content,tokens_used,created_at)
         SELECT work_id,'co:reader','cli',1,'observation','result',95,1 FROM explorations",
    ).execute(&mut db.sql).await.unwrap();
    let url = "/api/tasks/T/credits";
    let (status, credits) = request(&app, ALICE, url, None).await;
    assert_eq!(status, 200, "{credits}");
    assert_eq!(
        credits,
        result(&tool(&app, CO, "get_task_credits", json!({"task_id":"T"})).await)
    );
    assert!(!credits.to_string().contains("unrelated"));
    assert_eq!(credits["primary_model"], "solver-model");
    let members = &credits["members"];
    assert_eq!(members[0]["member"], "alice");
    assert_eq!(members[0]["total_score"], 14.);
    assert_eq!(members[1]["member"], "owner");
    assert_eq!(members[1]["total_score"], 9.1);
    assert_eq!(members[2]["assisted_handoffs"], 1);
    assert_eq!(members[2]["active_minutes"], 1.5);
    assert_eq!(members[2]["verify_calls"], 4);
    assert_eq!(members[2]["research_events"], 1);
    assert_eq!(members[2]["research_self_reported_tokens"], 95);
    assert_eq!(
        members[2]["self_reported_tokens"].to_string(),
        "18446744073709551715"
    );
    assert_eq!(members[2]["total_score"], 0.);
    assert_eq!(request(&app, WORKER, url, None).await.0, 403);
    assert_eq!(
        request(&app, ALICE, "/api/tasks/missing/credits", None)
            .await
            .0,
        404
    );
    db.cleanup().await;
}
