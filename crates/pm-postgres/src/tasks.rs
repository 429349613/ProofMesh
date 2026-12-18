use async_trait::async_trait;
use pm_core::{
    Error, Result,
    policy::PAUSE_TAG,
    tasks::{
        Detail, MergedProof, Node, SOURCE_POLICY, Solvability, Summary, Task, TaskStore,
        Verification,
    },
};
use sqlx::{Row, postgres::PgRow};

use crate::{Postgres, storage};

pub(super) async fn require_task(conn: &mut sqlx::PgConnection, id: &str) -> Result<()> {
    sqlx::query("SELECT 1 FROM tasks WHERE task_id=$1")
        .bind(id)
        .fetch_optional(conn)
        .await
        .map_err(storage)?
        .ok_or(Error::NotFound("unknown task"))?;
    Ok(())
}

fn strings(row: &PgRow, column: &str) -> Result<Vec<String>> {
    serde_json::from_str(row.try_get(column).map_err(storage)?).map_err(|_| Error::Storage)
}

pub(crate) fn task(row: &PgRow) -> Result<Task> {
    let mut tags = strings(row, "tags")?;
    let original = tags.len();
    tags.retain(|tag| tag != PAUSE_TAG);
    Ok(Task {
        task_id: row.try_get("task_id").map_err(storage)?,
        module_name: row.try_get("module_name").map_err(storage)?,
        status: row.try_get("status").map_err(storage)?,
        backend: row.try_get("backend").map_err(storage)?,
        owner_planner: row.try_get("owner_planner").map_err(storage)?,
        co_planners: strings(row, "co_planners")?,
        priority: row.try_get("priority").map_err(storage)?,
        catalogue_paused: original != tags.len(),
        tags,
        dispatch_enabled: row.try_get::<i32, _>("dispatch_enabled").map_err(storage)? != 0,
    })
}

fn summary(row: PgRow) -> Result<Summary> {
    let task = task(&row)?;
    let candidates: Vec<(bool, Vec<String>)> =
        serde_json::from_str(row.try_get("candidates").map_err(storage)?)
            .map_err(|_| Error::Storage)?;
    Ok(Summary {
        open_nodes: candidates.len() as i64,
        leased_nodes: row.try_get("leased_nodes").map_err(storage)?,
        verified_leaves: row.try_get("verified_leaves").map_err(storage)?,
        total_leaves: row.try_get("total_leaves").map_err(storage)?,
        needs_replan_nodes: row.try_get("needs_replan_nodes").map_err(storage)?,
        paused_count: row.try_get("paused_count").map_err(storage)?,
        pending_replan_proposals: row.try_get("pending_replan_proposals").map_err(storage)?,
        recent_activity_at: row.try_get("recent_activity_at").map_err(storage)?,
        solvability: Solvability::base_only(&task.status, &candidates),
        task,
    })
}

fn node(row: PgRow) -> Result<Node> {
    let status: String = row.try_get("status").map_err(storage)?;
    let leased = status == "LEASED";
    Ok(Node {
        node_id: row.try_get("node_id").map_err(storage)?,
        parent_node_id: row.try_get("parent_node_id").map_err(storage)?,
        status,
        statement: row.try_get("statement").map_err(storage)?,
        imports: strings(&row, "imports")?,
        depends_on: strings(&row, "depends_on")?,
        version: row.try_get("version").map_err(storage)?,
        dispatch_paused: row.try_get::<i32, _>("dispatch_paused").map_err(storage)? != 0,
        pause_reason: row.try_get("pause_reason").map_err(storage)?,
        pause_category: row.try_get("pause_category").map_err(storage)?,
        planner_guidance: row.try_get("planner_guidance").map_err(storage)?,
        contributor: row.try_get("contributor").map_err(storage)?,
        count_counterexamples: serde_json::from_str(row.try_get("evidence").map_err(storage)?)
            .map_err(|_| Error::Storage)?,
        difficulty: row.try_get("difficulty").map_err(storage)?,
        min_tier: row.try_get("min_tier").map_err(storage)?,
        preferred_tier: row.try_get("preferred_tier").map_err(storage)?,
        claimed_by: if leased {
            row.try_get("claimed_by").map_err(storage)?
        } else {
            None
        },
        lease_expires_at: if leased {
            row.try_get("lease_expires_at").map_err(storage)?
        } else {
            None
        },
        model_id: row.try_get("model_id").map_err(storage)?,
        model_family: row.try_get("model_family").map_err(storage)?,
        harness: row.try_get("harness").map_err(storage)?,
    })
}

pub(super) async fn detail(
    conn: &mut sqlx::PgConnection,
    id: &str,
    include_proofs: bool,
) -> Result<Detail> {
    let row = sqlx::query(
        "SELECT task_id,module_name,status,backend,owner_planner,co_planners,priority,tags,
                    dispatch_enabled,frozen_statement,shared_prelude,imports,merge_version,
                    CASE WHEN $2 THEN merged_source END AS merged_source,
                    CASE WHEN $2 THEN merge_error END AS merge_error
             FROM tasks WHERE task_id=$1",
    )
    .bind(id)
    .bind(include_proofs)
    .fetch_optional(&mut *conn)
    .await
    .map_err(storage)?
    .ok_or(Error::NotFound("unknown task"))?;
    let exploration = crate::policy::settings(conn, id).await?;
    let rows = sqlx::query(include_str!("nodes.sql"))
        .bind(id)
        .fetch_all(&mut *conn)
        .await
        .map_err(storage)?;
    let nodes = rows.into_iter().map(node).collect::<Result<Vec<_>>>()?;
    let paused_count = nodes
        .iter()
        .filter(|node| {
            node.dispatch_paused
                && matches!(node.status.as_str(), "OPEN" | "LEASED" | "NEEDS_REPLAN")
        })
        .count();
    Ok(Detail {
        task: task(&row)?,
        exploration,
        frozen_statement: row.try_get("frozen_statement").map_err(storage)?,
        imports: strings(&row, "imports")?,
        shared_prelude: row.try_get("shared_prelude").map_err(storage)?,
        merge_version: row.try_get("merge_version").map_err(storage)?,
        merged_source: row.try_get("merged_source").map_err(storage)?,
        merge_error: row.try_get("merge_error").map_err(storage)?,
        paused_count,
        nodes,
    })
}

#[async_trait]
impl TaskStore for Postgres {
    async fn credit_snapshot(&self, id: &str) -> Result<pm_core::credits::Snapshot> {
        let mut tx = self.read_snapshot().await?;
        let result = crate::credits::snapshot(&mut tx, id).await?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn catalogue(&self, managed_by: Option<&str>) -> Result<Vec<Summary>> {
        sqlx::query(include_str!("catalogue.sql"))
            .bind(managed_by)
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?
            .into_iter()
            .map(summary)
            .collect()
    }

    async fn detail(&self, id: &str, include_proofs: bool) -> Result<Detail> {
        let mut tx = self.read_snapshot().await?;
        let result = detail(&mut tx, id, include_proofs).await?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn merged(&self, id: &str) -> Result<MergedProof> {
        let row = sqlx::query(
            "SELECT status,backend,module_name,allowed_imports,merged_source,merge_error
                               FROM tasks WHERE task_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        .ok_or(Error::NotFound("unknown task"))?;
        let backend: String = row.try_get("backend").map_err(storage)?;
        let merged_source: Option<String> = row.try_get("merged_source").map_err(storage)?;
        Ok(MergedProof {
            status: row.try_get("status").map_err(storage)?,
            compiler_checked: backend == "lean"
                && merged_source
                    .as_deref()
                    .is_some_and(|source| !source.is_empty()),
            backend,
            module_name: row.try_get("module_name").map_err(storage)?,
            allowed_imports: strings(&row, "allowed_imports")?,
            merged_source,
            merge_error: row.try_get("merge_error").map_err(storage)?,
            merged_source_policy: SOURCE_POLICY,
        })
    }

    async fn verifications(&self, id: &str) -> Result<Vec<Verification>> {
        let mut tx = self.read_snapshot().await?;
        require_task(&mut tx, id).await?;
        let rows = sqlx::query(
            "SELECT v.run_id,v.node_id,v.tier,v.backend,v.ok<>0 AS ok,v.guard_ok<>0 AS guard_ok,
                    v.duration_ms,v.peak_rss_mb,v.verifiable_fact,v.lean_error_digest
             FROM verifications v JOIN nodes n USING(node_id)
             WHERE n.task_id=$1 ORDER BY v.run_id DESC LIMIT 30",
        )
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        rows.into_iter()
            .map(|row| {
                Ok(Verification {
                    run_id: row.try_get("run_id").map_err(storage)?,
                    node_id: row.try_get("node_id").map_err(storage)?,
                    tier: row.try_get("tier").map_err(storage)?,
                    backend: row.try_get("backend").map_err(storage)?,
                    ok: row.try_get("ok").map_err(storage)?,
                    guard_ok: row.try_get("guard_ok").map_err(storage)?,
                    duration_ms: row.try_get("duration_ms").map_err(storage)?,
                    peak_rss_mb: row.try_get("peak_rss_mb").map_err(storage)?,
                    verifiable_fact: row.try_get("verifiable_fact").map_err(storage)?,
                    lean_error_digest: row.try_get("lean_error_digest").map_err(storage)?,
                })
            })
            .collect()
    }
}
