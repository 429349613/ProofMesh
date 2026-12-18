use super::*;

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn proposal_summary_filters_status_and_omits_submitted_code() {
    let (mut db, app) = setup().await;
    sqlx::raw_sql(
       "INSERT INTO replan_proposals(proposal_id,task_id,target_node_id,proposer_member,status,child_specs,
                 glue_proof,rationale,target_version,created_at)
        VALUES ('p','T','nodeT','alice','PENDING','[]','sensitive','new idea',1,1),
               ('q','T','nodeT','alice','REJECTED','[]','sensitive','old idea',1,1),
               ('r','U','nodeU','alice','PENDING','[]','sensitive','other task',1,2)"
    ).execute(&mut db.sql).await.unwrap();
    let url = "/api/tasks/T/proposals";
    let (code, all) = request(&app, ALICE, url, None).await;
    assert_eq!(code, 200, "{all}");
    assert_eq!(all["proposals"].as_array().unwrap().len(), 2);
    assert_eq!(all["proposals"][0]["proposal_id"], "q");
    assert!(!all.to_string().contains("sensitive"));
    let params = json!({"task_id":"T","status":"PENDING"});
    let page = result(&tool(&app, CO, "list_replan_proposals", params).await);
    assert_eq!(page["proposals"].as_array().unwrap().len(), 1);
    let delimiter = page["untrusted_data_delimiter"].as_str().unwrap();
    assert_eq!(
        page["proposals"][0]["rationale"],
        format!("<{delimiter}>\nnew idea\n</{delimiter}>")
    );
    assert_eq!(
        request(&app, CO, &format!("{url}?status=unknown"), None)
            .await
            .0,
        400
    );
    assert_eq!(
        request(&app, CO, "/api/tasks/missing/proposals", None)
            .await
            .0,
        404
    );
    assert_eq!(request(&app, WORKER, url, None).await.0, 403);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn orders_and_events_have_separate_cursors_and_never_cross_tasks() {
    let (mut db, app) = setup().await;
    sqlx::raw_sql(
        "INSERT INTO exploration_settings(task_id,enabled,max_active,draft_limit) VALUES ('T',1,4,5),('U',1,4,5);
         INSERT INTO explorations(work_id,task_id,node_id,version,direction,delegated_by,planner_agent,operations,
                 minutes,token_budget,status,operator,agent,epoch,expires_at,created_at)
         VALUES (1,'T','nodeT',1,'direction','owner','planner','[]',5,100,'LEASED','alice','old',1,2,1),
                (2,'U','nodeU',1,'private','owner','other','[]',5,100,'OPEN',NULL,NULL,0,NULL,1),
                (3,'T','nodeT',0,'old version','owner','planner','[]',5,100,'OPEN',NULL,NULL,0,NULL,1),
                (4,'T','nodeT',1,'pending draft','co','planner','[]',5,100,'LEASED','alice','agent',1,2,1);
         INSERT INTO exploration_events(event_id,work_id,operator,agent,epoch,kind,content,created_at,source_event,target_work,candidate)
         VALUES (1,1,'alice','agent',1,'question','question 1',1,NULL,NULL,NULL),
                (2,2,'alice','agent',1,'observation','private source',1,NULL,NULL,NULL),
                (3,3,'co','planner',1,'handoff','answer',2,1,1,NULL),
                (4,1,'alice','agent',1,'checkpoint','draft',2,2,NULL,NULL),
                (5,4,'alice','agent',1,'candidate','try this',3,NULL,NULL,'{}')",
    ).execute(&mut db.sql).await.unwrap();
    let url = "/api/tasks/T/explorations";
    let (code, all) = request(&app, OWNER, url, None).await;
    assert_eq!(code, 200, "{all}");
    assert_eq!(all["orders"].as_array().unwrap().len(), 3);
    assert_eq!(all["orders"][0]["status"], "OPEN");
    assert!(all["orders"][0]["operator"].is_null());
    assert_eq!(all["orders"][1]["status"], "SUPERSEDED");
    assert_eq!(all["orders"][2]["status"], "CANDIDATE");
    assert!(!all.to_string().contains("private"));
    assert_eq!(all["events"].as_array().unwrap().len(), 4);
    assert!(all["events"][2]["source_event"].is_null());
    let feed = result(
        &tool(
            &app,
            ALICE,
            "list_exploration",
            json!({"work_id":1,"since_id":1,"limit":1}),
        )
        .await,
    );
    assert_eq!(feed["events"].as_array().unwrap().len(), 1);
    assert_eq!(feed["events"][0]["event_id"], 3);
    assert_eq!(feed["events"][0]["source_operator"], "alice");
    for (row, field) in [
        (&feed["orders"][0], "direction"),
        (&feed["events"][0], "source_content"),
        (&feed["events"][0], "content"),
    ] {
        assert!(
            row[field]
                .as_str()
                .unwrap()
                .contains(feed["untrusted_data_delimiter"].as_str().unwrap())
        );
    }
    let page = request(&app, CO, &format!("{url}?after_work_id=1&limit=1"), None)
        .await
        .1;
    assert_eq!(page["orders"][0]["work_id"], 3);
    assert_eq!(page["events"][0]["event_id"], 1);
    for q in [
        "work_id=2",
        "since_id=-1",
        "limit=101",
        "after_work_id=-2",
        "work_id=1&task_id=U",
    ] {
        assert_eq!(request(&app, CO, &format!("{url}?{q}"), None).await.0, 400);
    }
    assert_eq!(request(&app, WORKER, url, None).await.0, 403);
    db.cleanup().await;
}
