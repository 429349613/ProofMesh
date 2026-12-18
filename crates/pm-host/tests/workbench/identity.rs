use super::*;
use pm_core::auth::digest;

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn static_and_member_tokens_observe_revocation_deadline_and_member_blocks() {
    let (mut db, app) = setup().await;
    let token = "temporary-db-test";
    let health = "/api/health";
    sqlx::query(
        "INSERT INTO member_tokens(token_id,token_hash,token_hint,member_id,role,created_at)
                 VALUES('1',$1,'test','bob','planner',0)",
    )
    .bind(digest(token))
    .execute(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(
        request(&app, token, health, None).await.1["role"],
        "planner"
    );
    assert_eq!(
        request(&app, ALICE, health, None).await.1["member_id"],
        "alice"
    );
    sqlx::raw_sql(
        "UPDATE member_tokens SET revoked_at=1;
         INSERT INTO github_policy(singleton) VALUES(1);
         INSERT INTO github_members(github_id,login,member_id,roles,joined_at,legacy_blocked)
           VALUES(1,'alice','Alice','[]',0,1);",
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(request(&app, token, health, None).await.0, 401);
    assert_eq!(request(&app, ALICE, health, None).await.0, 401);
    assert_eq!(request(&app, OWNER, health, None).await.0, 200);
    sqlx::query("UPDATE github_policy SET legacy_deadline=1")
        .execute(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(request(&app, OWNER, health, None).await.0, 401);
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn cookie_priority_expiry_and_device_grant_revalidation() {
    let (mut db, app) = setup().await;
    let session = format!("pm_web_{}", "s".repeat(43));
    let device = format!("pm_dev_{}", "d".repeat(43));
    sqlx::query(
        r#"INSERT INTO github_members(github_id,login,member_id,roles,joined_at)
                    VALUES(7,'member','member','["admin"]',0)"#,
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    sqlx::query("INSERT INTO github_sessions VALUES($1,7,'member',extract(epoch FROM now())+60)")
        .bind(digest(&session))
        .execute(&mut db.sql)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO github_devices(github_id,name,role,token_hash) VALUES(7,'dev','planner',$1)",
    )
    .bind(digest(&device))
    .execute(&mut db.sql)
    .await
    .unwrap();
    let cookie = || {
        Request::builder().uri("/api/health").header(
            header::COOKIE,
            format!("__Host-proofmesh_session={session}"),
        )
    };
    let cookie_result = send(&app, cookie().body(Body::empty()).unwrap()).await;
    assert_eq!(cookie_result.1["role"], "admin");
    let invalid = cookie()
        .header(header::AUTHORIZATION, "Basic invalid")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, invalid).await.0, 401);
    assert_eq!(
        request(&app, &device, "/api/health", None).await.1["role"],
        "planner"
    );
    sqlx::raw_sql(
        r#"UPDATE github_sessions SET expires_at=1;
                     UPDATE github_members SET roles='["prover"]';"#,
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(request(&app, &device, "/api/health", None).await.0, 401);
    assert_eq!(
        send(&app, cookie().body(Body::empty()).unwrap()).await.0,
        401
    );
    db.cleanup().await;
}

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn recovery_requires_enforcement_and_a_live_session_and_cannot_use_the_legacy_path() {
    let (mut db, app) = setup().await;
    let token = format!("pm_recovery_{}", "x".repeat(43));
    sqlx::raw_sql(
        r#"INSERT INTO github_members(github_id,login,member_id,roles,joined_at)
                      VALUES(8,'dev','dev','["admin"]',0)"#,
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    sqlx::query("INSERT INTO github_sessions VALUES($1,8,'dev',extract(epoch FROM now())+60)")
        .bind(digest(&token))
        .execute(&mut db.sql)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO member_tokens(token_id,token_hash,token_hint,member_id,role,created_at)
                 VALUES('test',$1,'test','legacy','admin',0)",
    )
    .bind(digest(&token))
    .execute(&mut db.sql)
    .await
    .unwrap();
    let url = "/api/health";
    assert_eq!(request(&app, &token, url, None).await.0, 401);
    sqlx::query("INSERT INTO github_policy(singleton,legacy_deadline) VALUES(1,1)")
        .execute(&mut db.sql)
        .await
        .unwrap();
    let (status, body) = request(&app, &token, url, None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["member_id"], "dev");
    sqlx::query("DELETE FROM github_policy")
        .execute(&mut db.sql)
        .await
        .unwrap();
    assert_eq!(request(&app, &token, url, None).await.0, 401);
    sqlx::raw_sql(
        "INSERT INTO github_policy(singleton) VALUES(1); UPDATE github_sessions SET expires_at=1",
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    assert_eq!(request(&app, &token, url, None).await.0, 401);
    db.cleanup().await;
}
