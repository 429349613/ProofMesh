use async_trait::async_trait;
use pm_core::{
    Error, Result,
    auth::{Actor, Owners, Roster},
    planner::{
        Change, Decision, Dispatch, DispatchResult, NodeResult, PlannerStore, Review, Routing,
    },
    policy::Policy,
    tasks::Task,
};
use sqlx::PgConnection;

use crate::{Postgres, policy, storage, write_time};

struct Target {
    id: String,
    task: String,
    status: String,
    version: i32,
}

/// Every node writer acquires node locks in a single order, then its task locks.
/// A concurrent change of ownership is observed after waiting on the task.
/// Reviews that can append a blocker serialize with the task's bulletin quota.
async fn lock_targets(
    conn: &mut PgConnection,
    actor: &Actor,
    scope: Option<&str>,
    ids: &[&str],
    blocker: bool,
) -> Result<Vec<Target>> {
    let rows = sqlx::query_as::<_, (String, String, String, i32)>(
        "SELECT node_id, task_id, status, version FROM nodes
         WHERE node_id=ANY($1) ORDER BY node_id FOR NO KEY UPDATE",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await
    .map_err(storage)?;
    if rows.len() != ids.len()
        || rows.is_empty()
        || rows
            .iter()
            .any(|(_, task, _, _)| scope.is_some_and(|s| s != task))
    {
        return Err(Error::NotFound("unknown node in task"));
    }
    let mut tasks: Vec<_> = rows.iter().map(|(_, task, _, _)| task.as_str()).collect();
    tasks.sort_unstable();
    tasks.dedup();
    let lock = if blocker {
        "FOR NO KEY UPDATE"
    } else {
        "FOR SHARE"
    };
    let sql = format!(
        "SELECT owner_planner, co_planners FROM tasks
                       WHERE task_id=ANY($1) ORDER BY task_id {lock}"
    );
    let policies = sqlx::query_as::<_, (Option<String>, String)>(&sql)
        .bind(&tasks)
        .fetch_all(&mut *conn)
        .await
        .map_err(storage)?;
    if policies.len() != tasks.len() {
        return Err(Error::NotFound("unknown task"));
    }
    for (owner, co) in policies {
        Owners {
            owner,
            co_planners: serde_json::from_str(&co).map_err(|_| Error::Storage)?,
        }
        .require_manager(actor)?;
    }
    Ok(rows
        .into_iter()
        .map(|(id, task, status, version)| Target {
            id,
            task,
            status,
            version,
        })
        .collect())
}

/// Preserve the checkpoint and lease epoch. Closing only the matching active
/// session prevents a stale release from rewriting contribution history.
async fn release(
    conn: &mut PgConnection,
    ids: &[&str],
    next: &str,
    now: f64,
) -> Result<Vec<String>> {
    sqlx::query_scalar(
        "WITH released AS (
            UPDATE nodes SET status=$2, claimed_by=NULL, lease_expires_at=NULL
            WHERE node_id=ANY($1) AND status='LEASED'
            RETURNING node_id,lease_epoch
         ), closed AS (
            UPDATE contribution_sessions s
            SET outcome='FORCE_RELEASED', ended_at=$3, active_seconds=GREATEST(0,s.last_activity_at-s.started_at)
            FROM released r WHERE s.node_id=r.node_id AND s.lease_epoch=r.lease_epoch AND s.outcome='ACTIVE'
         )
         SELECT node_id FROM released ORDER BY node_id",
    ).bind(ids).bind(next).bind(now).fetch_all(conn).await.map_err(storage)
}

async fn routing(conn: &mut PgConnection, node_id: String, r: Routing) -> Result<NodeResult> {
    let (difficulty, min_tier, preferred_tier) = sqlx::query_as(
        "UPDATE nodes SET difficulty=COALESCE($2,difficulty),
             min_tier=CASE WHEN $3 THEN $4 ELSE min_tier END,
             preferred_tier=CASE WHEN $5 THEN $6 ELSE preferred_tier END
         WHERE node_id=$1 RETURNING difficulty,min_tier,preferred_tier",
    )
    .bind(&node_id)
    .bind(r.difficulty)
    .bind(r.min_tier.is_some())
    .bind(r.min_tier.flatten())
    .bind(r.preferred_tier.is_some())
    .bind(r.preferred_tier.flatten())
    .fetch_one(conn)
    .await
    .map_err(storage)?;
    Ok(NodeResult::Routing {
        node_id,
        difficulty,
        min_tier,
        preferred_tier,
    })
}

async fn review(
    conn: &mut PgConnection,
    actor: &Actor,
    mut node: Target,
    input: Review,
    now: f64,
) -> Result<NodeResult> {
    let failure_id = input.failure_id;
    let disposition = input.decision.disposition();
    let current: Option<String> = sqlx::query_scalar(
        "SELECT count_counterexample::jsonb->>'disposition' FROM negative_cache
         WHERE node_id=$1 AND version=$2 AND id=$3 AND count_counterexample IS NOT NULL
         FOR UPDATE",
    )
    .bind(&node.id)
    .bind(node.version)
    .bind(failure_id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(storage)?
    .flatten();
    if current.is_none() || node.status == "PRUNED" {
        return Err(Error::Invalid(
            "counterexample does not belong to the active node version",
        ));
    }
    if current.as_deref() == Some("PENDING") {
        if input.decision == Decision::Confirm {
            match node.status.as_str() {
                "LEASED" => {
                    release(conn, &[&node.id], "NEEDS_REPLAN", now).await?;
                }
                "OPEN" => {
                    sqlx::query("UPDATE nodes SET status='NEEDS_REPLAN',claimed_by=NULL,lease_expires_at=NULL WHERE node_id=$1")
                        .bind(&node.id).execute(&mut *conn).await.map_err(storage)?;
                }
                "NEEDS_REPLAN" => {}
                _ => return Err(Error::Invalid("confirmation requires an unresolved leaf")),
            }
            node.status = "NEEDS_REPLAN".into();
            let content = format!(
                "Confirmed count counterexample #{failure_id} on version {}",
                node.version
            );
            sqlx::query(
                "INSERT INTO task_notes(task_id,node_id,author_member,author_role,authority,kind,content,created_at)
                 SELECT $1,$2,'host','admin','authoritative','blocker',$3,$4
                 WHERE (SELECT count(*) FROM task_notes WHERE task_id=$1) < 500",
            ).bind(&node.task).bind(&node.id).bind(content).bind(now)
                .execute(&mut *conn).await.map_err(storage)?;
        }
        let metadata = serde_json::json!({
            "disposition":disposition, "review_note":input.review_note,
            "reviewed_by":actor.label(), "reviewed_at":now
        });
        sqlx::query("UPDATE negative_cache SET count_counterexample=(count_counterexample::jsonb || $2::jsonb)::text WHERE id=$1")
            .bind(failure_id).bind(metadata.to_string()).execute(&mut *conn).await.map_err(storage)?;
    } else if current.as_deref() != Some(disposition) {
        return Err(Error::Conflict("counterexample already reviewed"));
    }
    Ok(NodeResult::Review {
        node_id: node.id,
        version: node.version,
        failure_id,
        disposition,
        status: node.status,
    })
}

#[async_trait]
impl PlannerStore for Postgres {
    async fn change(
        &self,
        actor: &Actor,
        task: Option<&str>,
        node: &str,
        change: Change,
    ) -> Result<NodeResult> {
        let mut tx = self.write_transaction().await?;
        let blocker = matches!(&change, Change::Review(r) if r.decision == Decision::Confirm);
        let target = lock_targets(&mut tx, actor, task, &[node], blocker)
            .await?
            .pop()
            .ok_or(Error::NotFound("unknown node"))?;
        let now = write_time(&mut tx).await?;
        let result = match change {
            Change::Guidance(g) => {
                sqlx::query("UPDATE nodes SET planner_guidance=$2 WHERE node_id=$1")
                    .bind(node)
                    .bind(&g.guidance)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage)?;
                NodeResult::Guidance {
                    node_id: target.id,
                    planner_guidance: g.guidance,
                }
            }
            Change::Routing(r) => routing(&mut tx, target.id, r).await?,
            Change::Release(r) => {
                if release(&mut tx, &[node], "OPEN", now).await?.is_empty() {
                    return Err(Error::Invalid("node is not leased"));
                }
                NodeResult::Release {
                    node_id: target.id,
                    status: "OPEN",
                    released: true,
                    reason: r.reason,
                }
            }
            Change::Review(r) => review(&mut tx, actor, target, r, now).await?,
        };
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn dispatch(&self, actor: &Actor, batch: Dispatch) -> Result<DispatchResult> {
        let mut tx = self.write_transaction().await?;
        let ids: Vec<_> = batch.node_ids.iter().map(String::as_str).collect();
        lock_targets(&mut tx, actor, batch.task_id.as_deref(), &ids, false).await?;
        let now = write_time(&mut tx).await?;
        let released_node_ids = if batch.paused && batch.force_release {
            release(&mut tx, &ids, "OPEN", now).await?
        } else {
            Vec::new()
        };
        sqlx::query(
            "WITH changed AS (
                UPDATE nodes SET dispatch_paused=$2,
                    pause_reason=CASE WHEN $2=1 THEN $3 ELSE '' END,
                    pause_category=CASE WHEN $2=1 THEN $4 ELSE '' END,
                    dispatch_pause_origin=CASE WHEN $2=1 THEN 'MANUAL' ELSE '' END
                WHERE node_id=ANY($1) RETURNING node_id
             )
             INSERT INTO dispatch_events(node_id,actor,paused,category,reason,created_at)
             SELECT node_id,$5,$2,$4,$3,$6 FROM changed ORDER BY node_id",
        )
        .bind(&ids)
        .bind(i32::from(batch.paused))
        .bind(&batch.reason)
        .bind(batch.category.as_deref().unwrap_or("MANUAL"))
        .bind(actor.label())
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(DispatchResult {
            node_ids: batch.node_ids,
            paused: batch.paused,
            force_released: !released_node_ids.is_empty(),
            released_node_ids,
        })
    }

    async fn policy(
        &self,
        actor: &Actor,
        id: &str,
        patch: Policy,
        roster: &Roster,
    ) -> Result<Task> {
        let mut tx = self.write_transaction().await?;
        let result = policy::update(&mut tx, actor, id, patch, roster).await?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }
}
