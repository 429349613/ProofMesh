use async_trait::async_trait;
use pm_core::{
    Error, Result,
    auth::{Actor, Roster},
    creation::{CreationStore, Override, Permission, RootTask, SETTING},
    policy::PAUSE_TAG,
    tasks::Detail,
};
use sqlx::PgConnection;

use crate::{Postgres, policy::check_planners, storage, tasks, write_time};

async fn permission(conn: &mut PgConnection, startup: bool) -> Result<Permission> {
    let record: Option<(String, i64)> =
        sqlx::query_as("SELECT value,version FROM runtime_settings WHERE name=$1")
            .bind(SETTING)
            .fetch_optional(conn)
            .await
            .map_err(storage)?;
    let (value, version) = match record {
        Some((value, v)) => (serde_json::from_str(&value).map_err(|_| Error::Storage)?, v),
        None => (None, 0),
    };
    Ok(Permission::resolve(startup, value, version))
}

#[async_trait]
impl CreationStore for Postgres {
    async fn permission(&self, startup: bool) -> Result<Permission> {
        let mut conn = self.pool.acquire().await.map_err(storage)?;
        permission(&mut conn, startup).await
    }

    async fn set_permission(&self, startup: bool, patch: Override) -> Result<Permission> {
        let mut tx = self.write_transaction().await?;
        // Also serialize against creates when the setting has no row yet.
        sqlx::query("SELECT pg_advisory_xact_lock(714022,1)")
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        let current = permission(&mut tx, startup).await?;
        if current.version != patch.expected {
            return Err(Error::Conflict("setting version changed"));
        }
        if patch.value.is_none() && !current.overridden {
            tx.commit().await.map_err(storage)?;
            return Ok(current);
        }
        let json = serde_json::to_string(&patch.value).map_err(|_| Error::Internal)?;
        let version = sqlx::query_scalar(
            "INSERT INTO runtime_settings(name,value,version) VALUES($1,$2,1)
             ON CONFLICT(name) DO UPDATE SET value=EXCLUDED.value,version=runtime_settings.version+1
             WHERE runtime_settings.version=$3 RETURNING version",
        )
        .bind(SETTING)
        .bind(json)
        .bind(patch.expected)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage)?
        .ok_or(Error::Conflict("setting version changed"))?;
        tx.commit().await.map_err(storage)?;
        Ok(Permission::resolve(startup, patch.value, version))
    }

    async fn create(
        &self,
        actor: &Actor,
        startup: bool,
        roster: &Roster,
        root: RootTask,
    ) -> Result<Detail> {
        let mut tx = self.write_transaction().await?;
        if !actor.is_admin() {
            sqlx::query("SELECT pg_advisory_xact_lock_shared(714022,1)")
                .execute(&mut *tx)
                .await
                .map_err(storage)?;
            if !permission(&mut tx, startup).await?.value {
                return Err(Error::Forbidden("planner task creation disabled"));
            }
        }
        write_time(&mut tx).await?;
        let task = root.task;
        let planners = task
            .co_planners
            .iter()
            .chain(&task.owner_planner)
            .cloned()
            .collect();
        check_planners(&mut tx, planners, roster).await?;
        let imports = serde_json::to_string(&root.imports).map_err(|_| Error::Internal)?;
        let mut tags = task.tags;
        if task.catalogue_paused {
            tags.push(PAUSE_TAG.into());
        }
        let created = sqlx::query(
            "INSERT INTO tasks(task_id,module_name,frozen_statement,imports,backend,allowed_imports,
                shared_prelude,owner_planner,co_planners,priority,tags,dispatch_enabled)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
             ON CONFLICT(task_id) DO NOTHING"
        ).bind(&task.task_id).bind(task.module_name).bind(&root.statement).bind(&imports)
            .bind(task.backend).bind(serde_json::to_string(&root.allowed_imports).map_err(|_| Error::Internal)?)
            .bind(root.shared_prelude).bind(task.owner_planner)
            .bind(serde_json::to_string(&task.co_planners).map_err(|_| Error::Internal)?)
            .bind(task.priority).bind(serde_json::to_string(&tags).map_err(|_| Error::Internal)?)
            .bind(i32::from(task.dispatch_enabled)).execute(&mut *tx).await.map_err(storage)?;
        if created.rows_affected() == 0 {
            return Err(Error::Conflict("task_id already exists"));
        }
        let node = sqlx::query(
            "INSERT INTO nodes(node_id,task_id,statement,imports) VALUES($1,$2,$3,$4)
             ON CONFLICT(node_id) DO NOTHING",
        )
        .bind(root.root)
        .bind(&task.task_id)
        .bind(root.statement)
        .bind(imports)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        if node.rows_affected() == 0 {
            return Err(Error::Conflict("root_node_id already exists"));
        }
        let created = tasks::detail(&mut tx, &task.task_id, false).await?;
        tx.commit().await.map_err(storage)?;
        Ok(created)
    }
}
