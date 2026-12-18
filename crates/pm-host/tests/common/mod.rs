use pm_postgres::Postgres;
use sqlx::{Connection, PgConnection, postgres::PgConnectOptions};
use std::sync::Arc;

/// A unique, newly created schema in a dedicated test database. Never use the
/// Host's database URL. Only a schema created by this test can be dropped.
pub struct Fixture {
    pub store: Arc<Postgres>,
    pub sql: PgConnection,
    schema: String,
}

impl Fixture {
    pub async fn new() -> Self {
        let url =
            std::env::var("PROOFMESH_TEST_DATABASE_URL").expect("dedicated PostgreSQL test URL");
        let options: PgConnectOptions = url.parse().unwrap();
        let mut sql = PgConnection::connect_with(&options).await.unwrap();
        let schema: String = sqlx::query_scalar(
            "SELECT 'pm_test_' || replace(pg_catalog.gen_random_uuid()::text, '-', '')",
        )
        .fetch_one(&mut sql)
        .await
        .unwrap();
        assert!(
            schema
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        );
        sqlx::raw_sql(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}"
        ))
        .execute(&mut sql)
        .await
        .unwrap();
        let store = Arc::new(Postgres::connect(&url, &schema).await.unwrap());
        Self { store, sql, schema }
    }

    pub async fn cleanup(mut self) {
        sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", self.schema))
            .execute(&mut self.sql)
            .await
            .unwrap();
    }
}
