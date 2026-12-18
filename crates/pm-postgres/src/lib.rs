//! PostgreSQL adapters.
mod accounts;
mod collaboration;
mod creation;
mod credits;
mod migrate;
mod notes;
mod planner;
mod policy;
mod tasks;

// SQL errors can contain credentials, query arguments or submitted text.
// Preserve the error category for diagnosis without serializing the values.
fn storage(error: sqlx::Error) -> pm_core::Error {
    if let Some(db) = error.as_database_error() {
        eprintln!("PostgreSQL operation failed (SQLSTATE {:?})", db.code());
    } else {
        eprintln!(
            "PostgreSQL operation failed ({:?})",
            std::mem::discriminant(&error)
        );
    }
    pm_core::Error::Storage
}

use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;

#[derive(Clone)]
pub struct Postgres {
    pool: PgPool,
}

impl Postgres {
    /// The statements that follow a blocking lock must see the latest committed
    /// policy, even if the database has a stricter default isolation level.
    async fn write_transaction(
        &self,
    ) -> pm_core::Result<sqlx::Transaction<'static, sqlx::Postgres>> {
        let mut tx = self.pool.begin().await.map_err(storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        Ok(tx)
    }

    async fn read_snapshot(&self) -> pm_core::Result<sqlx::Transaction<'static, sqlx::Postgres>> {
        let mut tx = self.pool.begin().await.map_err(storage)?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        Ok(tx)
    }

    /// Pin all connections to the same existing schema. Never silently fall
    /// back to public when an isolated schema is missing or inaccessible.
    pub async fn connect(url: &str, schema: &str) -> Result<Self, sqlx::Error> {
        if schema.is_empty() || schema.len() > 63 || schema.contains('\0') {
            return Err(sqlx::Error::Protocol("invalid PostgreSQL schema".into()));
        }
        let schema = schema.to_owned();
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(5))
            .after_connect(move |conn, _| {
                let schema = schema.clone();
                Box::pin(async move {
                    sqlx::query(
                        "SELECT pg_catalog.set_config('search_path', pg_catalog.quote_ident($1), false),
                                pg_catalog.set_config('statement_timeout', '30s', false),
                                pg_catalog.set_config('lock_timeout', '5s', false)"
                    ).bind(&schema).execute(&mut *conn).await?;
                    let selected: Option<String> = sqlx::query_scalar("SELECT pg_catalog.current_schema()::text")
                        .fetch_one(&mut *conn).await?;
                    if selected.as_ref() != Some(&schema) {
                        return Err(sqlx::Error::Protocol("schema missing or inaccessible".into()));
                    }
                    Ok(())
                })
            }).connect(url).await?;
        Ok(Self { pool })
    }
}

async fn write_time(conn: &mut sqlx::PgConnection) -> pm_core::Result<f64> {
    let (now, maintenance): (f64, bool) = sqlx::query_as(
        "SELECT extract(epoch FROM clock_timestamp())::float8,
          EXISTS (SELECT FROM host_maintenance WHERE singleton=1 AND enabled=1)",
    )
    .fetch_one(conn)
    .await
    .map_err(storage)?;
    if maintenance {
        return Err(pm_core::Error::Maintenance);
    }
    Ok(now)
}
