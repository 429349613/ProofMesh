use async_trait::async_trait;
use pm_core::{
    Error, Result,
    collaboration::{CollaborationStore, Event, Order, Proposal, Timeline, TimelineQuery},
};
use sqlx::{Row, postgres::PgRow};

use crate::{Postgres, storage, tasks::require_task};

fn order(row: PgRow) -> Result<Order> {
    Ok(Order {
        work_id: row.try_get("work_id").map_err(storage)?,
        node_id: row.try_get("node_id").map_err(storage)?,
        version: row.try_get("version").map_err(storage)?,
        status: row.try_get("status").map_err(storage)?,
        direction: row.try_get("direction").map_err(storage)?,
        delegated_by: row.try_get("delegated_by").map_err(storage)?,
        planner_agent: row.try_get("planner_agent").map_err(storage)?,
        operator: row.try_get("operator").map_err(storage)?,
        agent: row.try_get("agent").map_err(storage)?,
        minutes: row.try_get("minutes").map_err(storage)?,
        tokens_used: row.try_get("tokens_used").map_err(storage)?,
    })
}

fn event(row: PgRow) -> Result<Event> {
    Ok(Event {
        event_id: row.try_get("event_id").map_err(storage)?,
        work_id: row.try_get("work_id").map_err(storage)?,
        kind: row.try_get("kind").map_err(storage)?,
        operator: row.try_get("operator").map_err(storage)?,
        agent: row.try_get("agent").map_err(storage)?,
        content: row.try_get("content").map_err(storage)?,
        source_event: row.try_get("source_event").map_err(storage)?,
        source_kind: row.try_get("source_kind").map_err(storage)?,
        source_operator: row.try_get("source_operator").map_err(storage)?,
        source_agent: row.try_get("source_agent").map_err(storage)?,
        source_content: row.try_get("source_content").map_err(storage)?,
        created_at: row.try_get("created_at").map_err(storage)?,
    })
}

#[async_trait]
impl CollaborationStore for Postgres {
    async fn proposals(&self, id: &str, status: Option<&str>) -> Result<Vec<Proposal>> {
        let mut tx = self.read_snapshot().await?;
        require_task(&mut tx, id).await?;
        let rows = sqlx::query(
            "SELECT proposal_id,task_id,target_node_id,target_version,proposer_member,proposer_tier,status,rationale,created_at
             FROM replan_proposals WHERE task_id=$1 AND ($2::text IS NULL OR status=$2)
             ORDER BY created_at DESC,seq DESC"
        ).bind(id).bind(status).fetch_all(&mut *tx).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        rows.into_iter()
            .map(|row| {
                Ok(Proposal {
                    proposal_id: row.try_get("proposal_id").map_err(storage)?,
                    task_id: row.try_get("task_id").map_err(storage)?,
                    target_node_id: row.try_get("target_node_id").map_err(storage)?,
                    target_version: row.try_get("target_version").map_err(storage)?,
                    proposer_member: row.try_get("proposer_member").map_err(storage)?,
                    proposer_tier: row.try_get("proposer_tier").map_err(storage)?,
                    status: row.try_get("status").map_err(storage)?,
                    rationale: row.try_get("rationale").map_err(storage)?,
                    created_at: row.try_get("created_at").map_err(storage)?,
                })
            })
            .collect()
    }

    async fn timeline(&self, scope: Option<&str>, q: &TimelineQuery) -> Result<Timeline> {
        let mut tx = self.read_snapshot().await?;
        let id = if let Some(work) = q.work_id {
            let actual: String =
                sqlx::query_scalar("SELECT task_id FROM explorations WHERE work_id=$1")
                    .bind(work)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(storage)?
                    .ok_or(Error::NotFound("unknown work order"))?;
            if scope.is_some_and(|id| id != actual) {
                return Err(Error::Invalid("work order belongs to another task"));
            }
            actual
        } else {
            let scope = scope.ok_or(Error::Invalid("missing task_id"))?;
            require_task(&mut tx, scope).await?;
            scope.to_owned()
        };
        let orders = sqlx::query(include_str!("orders.sql"))
            .bind(&id)
            .bind(q.after_work_id)
            .bind(q.work_id)
            .bind(q.limit)
            .fetch_all(&mut *tx)
            .await
            .map_err(storage)?;
        // Source events and deliveries must also be scoped to this task. A
        // dangling reference may never pull an unrelated order into the feed.
        let events = sqlx::query(
            "SELECT e.event_id,e.work_id,e.kind,e.operator,e.agent,e.content,e.created_at,
                    ref.event_id AS source_event,ref.operator AS source_operator,ref.agent AS source_agent,
                    ref.kind AS source_kind,ref.content AS source_content
             FROM exploration_events e JOIN explorations w USING(work_id)
             LEFT JOIN exploration_events ref ON ref.event_id=e.source_event
                AND EXISTS(SELECT FROM explorations sw WHERE sw.work_id=ref.work_id AND sw.task_id=w.task_id)
             WHERE w.task_id=$1 AND e.event_id>$2 AND ($3::bigint IS NULL OR e.work_id=$3 OR e.target_work=$3)
             ORDER BY e.event_id LIMIT $4",
        ).bind(&id).bind(q.since_id).bind(q.work_id).bind(q.limit).fetch_all(&mut *tx).await.map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(Timeline {
            orders: orders.into_iter().map(order).collect::<Result<_>>()?,
            events: events.into_iter().map(event).collect::<Result<_>>()?,
        })
    }
}
