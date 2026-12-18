mod common;

use common::Fixture;

#[tokio::test]
#[ignore = "requires PROOFMESH_TEST_DATABASE_URL"]
async fn migration_is_serialized_repeatable_and_detects_drift() {
    let mut db = Fixture::new().await;
    let (left, right) = tokio::join!(db.store.migrate(), db.store.migrate());
    let (left, right) = (left.unwrap(), right.unwrap());
    assert!(left.is_empty() ^ right.is_empty());
    assert_eq!([left, right].concat(), (1..=12).collect::<Vec<_>>());
    assert!(db.store.migrate().await.unwrap().is_empty());

    sqlx::raw_sql(
        "UPDATE schema_migrations SET checksum='' WHERE version=1;
                   UPDATE schema_migrations SET checksum='tampered' WHERE version=12;
                   DROP INDEX task_notes_task;",
    )
    .execute(&mut db.sql)
    .await
    .unwrap();
    let error = db.store.migrate().await.unwrap_err();
    assert!(error.to_string().contains("migration 12"));
    let rolled_back: bool = sqlx::query_scalar(
        "SELECT checksum='' AND to_regclass('task_notes_task') IS NULL
         FROM schema_migrations WHERE version=1",
    )
    .fetch_one(&mut db.sql)
    .await
    .unwrap();
    assert!(rolled_back);
    sqlx::query("UPDATE schema_migrations SET checksum='' WHERE version=12")
        .execute(&mut db.sql)
        .await
        .unwrap();
    assert!(db.store.migrate().await.unwrap().is_empty());
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM schema_migrations WHERE length(checksum)=64")
            .fetch_one(&mut db.sql)
            .await
            .unwrap();
    assert_eq!(count, 12);
    db.cleanup().await;
}
