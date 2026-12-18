use crate::{storage, tasks::require_task};
use pm_core::{
    Error, Result,
    credits::{CreditNode, Snapshot, Usage},
};
use sqlx::{PgConnection, Row, postgres::PgRow};

fn node(row: PgRow) -> Result<CreditNode> {
    Ok(CreditNode {
        id: row.try_get("node_id").map_err(storage)?,
        parent: row.try_get("parent_node_id").map_err(storage)?,
        status: row.try_get("status").map_err(storage)?,
        statement: row.try_get("statement").map_err(storage)?,
        difficulty: row.try_get("difficulty").map_err(storage)?,
        contributor: row.try_get("contributor").map_err(storage)?,
        model_id: row.try_get("model_id").map_err(storage)?,
        model_family: row.try_get("model_family").map_err(storage)?,
        harness: row.try_get("harness").map_err(storage)?,
        harness_version: row.try_get("harness_version").map_err(storage)?,
    })
}

fn usage(row: PgRow) -> Result<(String, Usage)> {
    let tokens = |key: &str| {
        row.try_get::<&str, _>(key)
            .map_err(storage)?
            .parse::<u128>()
            .map_err(|_| Error::Storage)
    };
    Ok((
        row.try_get("member").map_err(storage)?,
        Usage {
            assisted_handoffs: row.try_get("handoffs").map_err(storage)?,
            useful_replan_triggers: row.try_get("triggers").map_err(storage)?,
            sessions: row.try_get("sessions").map_err(storage)?,
            active_seconds: row.try_get("seconds").map_err(storage)?,
            verify_calls: row.try_get("calls").map_err(storage)?,
            research_events: row.try_get("events").map_err(storage)?,
            research_self_reported_tokens: tokens("research_tokens")?,
            self_reported_tokens: tokens("tokens")?,
        },
    ))
}

pub(super) async fn snapshot(conn: &mut PgConnection, id: &str) -> Result<Snapshot> {
    require_task(conn, id).await?;
    let nodes = sqlx::query(
        "SELECT node_id,parent_node_id,status,difficulty,contributor,model_id,
                CASE WHEN parent_node_id IS NOT NULL THEN statement ELSE '' END AS statement,
                COALESCE(model_family,'unknown') AS model_family,
                COALESCE(harness,'unknown') AS harness,harness_version
         FROM nodes WHERE task_id=$1 AND status<>'PRUNED' ORDER BY seq",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(storage)?;
    let activity = sqlx::query(include_str!("usage.sql"))
        .bind(id)
        .fetch_all(conn)
        .await
        .map_err(storage)?;
    Ok(Snapshot {
        nodes: nodes.into_iter().map(node).collect::<Result<_>>()?,
        usage: activity.into_iter().map(usage).collect::<Result<_>>()?,
    })
}
