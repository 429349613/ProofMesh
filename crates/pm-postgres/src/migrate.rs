//! Explicit migration only. Normal Host startup never issues DDL.
use crate::Postgres;
use sqlx::Error;

include!(concat!(env!("OUT_DIR"), "/schema.rs"));

type Recorded = (i32, String, String);
const VERSIONS: &str = "SELECT version, name, checksum FROM schema_migrations ORDER BY version";

fn validate(recorded: &[Recorded], upgrading: bool) -> Result<(), Error> {
    for (version, name, checksum) in recorded {
        let valid = match *version {
            0 => name == "base-ddl" && checksum.is_empty(),
            v => MIGRATIONS.iter().any(|&(id, expected, hash, _)| {
                id == v
                    && expected == name
                    && ((upgrading && checksum.is_empty()) || checksum == hash)
            }),
        };
        if !valid {
            return Err(Error::Protocol(format!(
                "incompatible schema migration {version}"
            )));
        }
    }
    if !upgrading && recorded.len() != MIGRATIONS.len() + 1 {
        return Err(Error::Protocol("pending schema migrations".into()));
    }
    Ok(())
}

impl Postgres {
    pub async fn check_schema(&self) -> Result<(), Error> {
        let rows = sqlx::query_as::<_, Recorded>(VERSIONS)
            .fetch_all(&self.pool)
            .await?;
        validate(&rows, false)
    }

    /// Keep the v3 advisory lock and baseline. A failed check or SQL fragment rolls
    /// back the entire attempt, including trigger changes and checksum adoption.
    pub async fn migrate(&self) -> Result<Vec<i32>, Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext(current_schema()))")
            .execute(&mut *tx)
            .await?;
        sqlx::raw_sql(BASE).execute(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO schema_migrations(version, name, applied_at, checksum)
             VALUES(0, 'base-ddl', extract(epoch FROM clock_timestamp()), '')
             ON CONFLICT(version) DO NOTHING",
        )
        .execute(&mut *tx)
        .await?;

        let recorded = sqlx::query_as::<_, Recorded>(VERSIONS)
            .fetch_all(&mut *tx)
            .await?;
        validate(&recorded, true)?;

        let mut applied = Vec::new();
        for &(version, name, checksum, sql) in MIGRATIONS {
            if let Some((_, _, hash)) = recorded.iter().find(|row| row.0 == version) {
                if hash.is_empty() {
                    sqlx::query(
                        "UPDATE schema_migrations SET checksum=$1 WHERE version=$2 AND checksum=''",
                    )
                    .bind(checksum)
                    .bind(version)
                    .execute(&mut *tx)
                    .await?;
                }
                continue;
            }
            sqlx::raw_sql(sql).execute(&mut *tx).await?;
            sqlx::query(
                "INSERT INTO schema_migrations(version, name, applied_at, checksum)
                 VALUES($1, $2, extract(epoch FROM clock_timestamp()), $3)",
            )
            .bind(version)
            .bind(name)
            .bind(checksum)
            .execute(&mut *tx)
            .await?;
            applied.push(version);
        }
        if !applied.is_empty() {
            sqlx::raw_sql(TRIGGERS).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(applied)
    }
}
