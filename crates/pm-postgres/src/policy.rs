use pm_core::{
    Error, Result,
    auth::{Actor, Roster},
    policy::{Exploration, PAUSE_TAG, Policy},
    tasks::Task,
};
use sqlx::PgConnection;
use std::collections::BTreeSet;

use crate::{storage, tasks, write_time};

pub(super) async fn settings(conn: &mut PgConnection, id: &str) -> Result<Option<Exploration>> {
    let row = sqlx::query_as::<_, (bool, i32, i32, i32, i64)>(
        "SELECT enabled<>0, max_active, draft_limit, drafts_used,
                (SELECT count(*) FROM exploration_decisions WHERE task_id=$1 AND resolved_by IS NULL)
         FROM exploration_settings WHERE task_id=$1",
    ).bind(id).fetch_optional(conn).await.map_err(storage)?;
    Ok(row.map(
        |(enabled, max_active, draft_limit, drafts_used, pending_decisions)| Exploration {
            enabled,
            max_active,
            draft_limit,
            drafts_used,
            pending_decisions,
        },
    ))
}

/// Only new assignments need to be checked. A revoked collaborator can still
/// be removed, and a routine update cannot accidentally re-add a revoked user.
pub(super) async fn check_planners(
    conn: &mut PgConnection,
    members: BTreeSet<String>,
    roster: &Roster,
) -> Result<()> {
    if members.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = members.into_iter().collect();
    let configured: Vec<_> = ids
        .iter()
        .filter(|id| roster.has_planner(id))
        .map(String::as_str)
        .collect();
    let valid: bool = sqlx::query_scalar(
        "SELECT bool_and(
            EXISTS (SELECT FROM github_members m WHERE m.member_id=id AND m.roles::jsonb ?| ARRAY['admin','planner'])
            OR (
                NOT EXISTS (SELECT FROM github_policy WHERE singleton=1 AND legacy_deadline<=extract(epoch FROM clock_timestamp()))
                AND NOT EXISTS (SELECT FROM github_members WHERE lower(member_id)=lower(id) AND legacy_blocked<>0)
                AND (id=ANY($2) OR EXISTS (
                    SELECT FROM member_tokens t WHERE t.member_id=id AND t.revoked_at IS NULL
                    AND (t.roles::jsonb ?| ARRAY['admin','planner']
                         OR (t.roles::jsonb='[]'::jsonb AND t.role IN ('admin','planner')))
                ))
            )
         ) FROM unnest($1::text[]) AS people(id)"
    ).bind(&ids).bind(&configured).fetch_one(conn).await.map_err(storage)?;
    if !valid {
        return Err(Error::Invalid(
            "new task planners must have active planner or admin membership",
        ));
    }
    Ok(())
}

async fn resume(conn: &mut PgConnection, id: &str) -> Result<()> {
    // Acknowledge failures that arrived while paused as well as the original trip.
    sqlx::query(
        "WITH evidence AS (
            SELECT GREATEST(
                (SELECT max(f.id) FROM negative_cache f JOIN nodes n USING(node_id) WHERE n.task_id=$1),
                (SELECT (value::jsonb->>'paused_through')::bigint FROM runtime_settings WHERE name=$2),
                0::bigint) AS through
         )
         INSERT INTO runtime_settings(name, value, version)
         SELECT $2,jsonb_build_object('paused_through',through,'reset_through',through)::text,1 FROM evidence
         ON CONFLICT(name) DO UPDATE SET value=EXCLUDED.value,version=runtime_settings.version+1",
    ).bind(id).bind(format!("task_breaker_evidence:{id}")).execute(conn).await.map_err(storage)?;
    Ok(())
}

async fn stop_orders(conn: &mut PgConnection, id: &str, actor: &Actor, now: f64) -> Result<()> {
    sqlx::query(
        "UPDATE exploration_grants SET handoff_until=LEAST(handoff_until,$2)
         WHERE work_id IN (SELECT work_id FROM explorations WHERE task_id=$1)",
    )
    .bind(id)
    .bind(now + 300.0)
    .execute(&mut *conn)
    .await
    .map_err(storage)?;
    sqlx::query(
        "WITH stopped AS (
            UPDATE explorations SET status='STOPPED'
            WHERE task_id=$1 AND status IN ('OPEN','LEASED','CANDIDATE','BUDGET_EXHAUSTED')
            RETURNING work_id,epoch
         )
         INSERT INTO exploration_events(work_id,operator,agent,epoch,kind,content,created_at)
         SELECT work_id,$2,'host',epoch,'stopped','Exploration disabled by administrator',$3 FROM stopped",
    ).bind(id).bind(actor.member_id().unwrap_or("admin")).bind(now).execute(conn).await.map_err(storage)?;
    Ok(())
}

pub(super) async fn update(
    conn: &mut PgConnection,
    actor: &Actor,
    id: &str,
    patch: Policy,
    roster: &Roster,
) -> Result<Task> {
    let row = sqlx::query(
        "SELECT task_id,module_name,status,backend,owner_planner,co_planners,priority,tags,dispatch_enabled
         FROM tasks WHERE task_id=$1 FOR NO KEY UPDATE",
    ).bind(id).fetch_optional(&mut *conn).await.map_err(storage)?.ok_or(Error::NotFound("unknown task"))?;
    let mut task = tasks::task(&row)?;
    let prior = settings(conn, id).await?;
    let effects = patch.apply(actor, &mut task, prior.as_ref())?;
    let now = write_time(conn).await?;
    check_planners(conn, effects.check_planners, roster).await?;
    if effects.resume_catalogue {
        resume(conn, id).await?;
    }
    if let Some(next) = effects.exploration {
        sqlx::query(
            "INSERT INTO exploration_settings(task_id,enabled,max_active,draft_limit) VALUES($1,$2,$3,$4)
             ON CONFLICT(task_id) DO UPDATE SET enabled=EXCLUDED.enabled,
             max_active=EXCLUDED.max_active,draft_limit=EXCLUDED.draft_limit",
        ).bind(id).bind(i32::from(next.enabled)).bind(next.max_active).bind(next.draft_limit)
            .execute(&mut *conn).await.map_err(storage)?;
        if !next.enabled && prior.is_some_and(|p| p.enabled) {
            stop_orders(conn, id, actor, now).await?;
        }
    }
    let mut tags: Vec<_> = task.tags.iter().map(String::as_str).collect();
    if task.catalogue_paused {
        tags.push(PAUSE_TAG);
    }
    sqlx::query(
        "UPDATE tasks SET priority=$2,dispatch_enabled=$3,owner_planner=$4,co_planners=$5,tags=$6 WHERE task_id=$1",
    ).bind(id).bind(task.priority).bind(i32::from(task.dispatch_enabled)).bind(&task.owner_planner)
        .bind(serde_json::to_string(&task.co_planners).map_err(|_| Error::Internal)?)
        .bind(serde_json::to_string(&tags).map_err(|_| Error::Internal)?)
        .execute(conn).await.map_err(storage)?;
    Ok(task)
}
