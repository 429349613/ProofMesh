use super::*;

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn per_member_quota_is_atomic_across_tasks_and_transports() {
    let (mut db, app) = setup().await;
    let mut jobs = tokio::task::JoinSet::new();
    for i in 0..16 {
        let app = app.clone();
        jobs.spawn(async move {
            if i % 2 == 0 {
                let (status, response) =
                    request(&app, ALICE, NOTES, Some(json!({"content":"peer"}))).await;
                if status != 201 {
                    assert_eq!(status, 400, "{response}");
                    assert_eq!(response["error"], "member note quota reached");
                }
                status == 201
            } else {
                let body = tool(
                    &app,
                    ALICE,
                    "post_note",
                    json!({"task_id":"U","content":"peer"}),
                )
                .await;
                if body["result"]["isError"] == true {
                    assert_eq!(
                        body["result"]["content"][0]["text"],
                        "member note quota reached"
                    );
                    false
                } else {
                    assert_eq!(result(&body)["author_member"], "alice");
                    true
                }
            }
        });
    }
    let mut accepted = 0;
    while let Some(job) = jobs.join_next().await {
        accepted += usize::from(job.unwrap());
    }
    assert_eq!(accepted, 5);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_notes")
        .fetch_one(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(count, 5);
    sqlx::query("UPDATE task_notes SET created_at=created_at-61")
        .execute(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(
        request(&app, ALICE, NOTES, Some(json!({"content":"next minute"})))
            .await
            .0,
        201
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn task_and_author_caps_hold_at_the_boundary_for_independent_writers() {
    let (mut db, app) = setup().await;
    sqlx::raw_sql(
        "INSERT INTO task_notes(task_id,author_member,author_role,kind,authority,content,created_at)
         SELECT 'T',CASE WHEN n<=50 THEN 'alice' ELSE 'seed' END,'prover','question','untrusted_peer','seed',0
         FROM generate_series(1,499) n;"
    ).execute(&mut db.sql).await.unwrap();
    let post = || Some(json!({"content":"last slot"}));
    let rejected = request(&app, ALICE, NOTES, post()).await;
    assert_eq!(rejected.1["error"], "member note quota reached");
    let (first, second) = tokio::join!(
        request(&app, OWNER, NOTES, post()),
        request(&app, ADMIN, NOTES, post())
    );
    let mut statuses = [first.0, second.0];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 400]);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_notes")
        .fetch_one(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(count, 500);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn maintenance_and_failed_presence_updates_cannot_leave_partial_writes() {
    let (mut db, app) = setup().await;
    sqlx::query("INSERT INTO host_maintenance(singleton,enabled) VALUES(1,1)")
        .execute(&mut db.sql)
        .await
        .unwrap();
    let post = || Some(json!({"content":"test"}));
    assert_eq!(request(&app, ADMIN, NOTES, post()).await.0, 503);
    sqlx::raw_sql(
        "UPDATE host_maintenance SET enabled=0;
         ALTER TABLE member_presence ADD CHECK (last_action <> 'post_note');",
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    let (status, failure) = request(&app, ALICE, NOTES, post()).await;
    assert_eq!(status, 503);
    assert_eq!(failure, json!({"error":"storage unavailable"}));
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_notes")
        .fetch_one(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(count, 0);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn newest_and_incremental_pages_do_not_reverse_or_skip_notes() {
    let (db, app) = setup().await;
    for i in 1..=7 {
        let (status, _) = request(
            &app,
            OWNER,
            NOTES,
            Some(json!({"content":format!("row {i}")})),
        )
        .await;
        assert_eq!(status, 201);
    }
    let ids = |feed: &Value| {
        feed["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["note_id"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    let latest = request(&app, ALICE, &format!("{NOTES}?limit=2"), None)
        .await
        .1;
    assert_eq!(ids(&latest), [6, 7]);
    let middle = request(&app, ALICE, &format!("{NOTES}?limit=2&since_id=2"), None)
        .await
        .1;
    assert_eq!(ids(&middle), [3, 4]);
    let first = result(&tool(&app, ALICE, "list_notes", json!({"task_id":"T","limit":2})).await);
    assert_eq!(ids(&first), [1, 2]);
    let next = result(
        &tool(
            &app,
            ALICE,
            "list_notes",
            json!({"task_id":"T","limit":2,"after_note_id":2}),
        )
        .await,
    );
    assert_eq!(ids(&next), [3, 4]);
    assert_eq!(next["latest_note_id"], 7);
    db.cleanup().await;
}
