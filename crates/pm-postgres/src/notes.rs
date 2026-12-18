use async_trait::async_trait;
use pm_core::{
    Error, Result,
    auth::Owners,
    notes::{Note, NoteStore, Page, Query, Submission, Usage},
};
use sqlx::{Row, postgres::PgRow};

use crate::{Postgres, storage};

fn decode(row: PgRow) -> Result<Note> {
    Ok(Note {
        note_id: row.try_get("note_id").map_err(storage)?,
        task_id: row.try_get("task_id").map_err(storage)?,
        node_id: row.try_get("node_id").map_err(storage)?,
        author_member: row.try_get("author_member").map_err(storage)?,
        author_role: row.try_get("author_role").map_err(storage)?,
        kind: row.try_get("kind").map_err(storage)?,
        authority: row.try_get("authority").map_err(storage)?,
        content: row.try_get("content").map_err(storage)?,
        created_at: row.try_get("created_at").map_err(storage)?,
    })
}

#[async_trait]
impl NoteStore for Postgres {
    async fn append(&self, note: &Submission<'_>) -> Result<Note> {
        let draft = &note.draft;
        let scope = &draft.scope;
        let mut tx = self.write_transaction().await?;
        // Lock order is author, optional node, task. The author lock also covers
        // simultaneous requests for *different* tasks in the same minute.
        sqlx::query("SELECT pg_advisory_xact_lock(714021, hashtext($1))")
            .bind(note.author())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        if let Some(id) = &scope.node_id {
            let task: Option<String> =
                sqlx::query_scalar("SELECT task_id FROM nodes WHERE node_id=$1 FOR SHARE")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(storage)?;
            scope.check_node(task.as_deref())?;
        }
        let (owner, co_planners) = sqlx::query_as::<_, (Option<String>, String)>(
            "SELECT owner_planner, co_planners FROM tasks WHERE task_id=$1 FOR NO KEY UPDATE",
        )
        .bind(&scope.task_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage)?
        .ok_or(Error::NotFound("unknown task"))?;
        let owners = Owners {
            owner,
            co_planners: serde_json::from_str(&co_planners).map_err(|_| Error::Storage)?,
        };
        let now = crate::write_time(&mut tx).await?;
        let (total, by_member, recent) = sqlx::query_as::<_, (i64, i64, i64)>(
            "SELECT count(*), count(*) FILTER (WHERE author_member=$2),
                     (SELECT count(*) FROM task_notes
                      WHERE author_member=$2 AND created_at > $3)
                 FROM task_notes WHERE task_id=$1",
        )
        .bind(&scope.task_id)
        .bind(note.author())
        .bind(now - 60.0)
        .fetch_one(&mut *tx)
        .await
        .map_err(storage)?;
        let usage = Usage {
            task: total,
            author_on_task: by_member,
            author_last_minute: recent,
        };
        let authority = note.authority(&owners, &usage)?;
        let role = note.actor.primary().name();
        let row = sqlx::query(
            "INSERT INTO task_notes(task_id,node_id,author_member,author_role,kind,authority,content,created_at)
             VALUES($1,$2,$3,$4,$5,$6,$7,$8)
             RETURNING note_id,task_id,node_id,author_member,author_role,kind,authority,content,created_at"
        ).bind(&scope.task_id).bind(&scope.node_id).bind(note.author()).bind(role)
            .bind(&draft.kind).bind(authority).bind(&draft.content).bind(now)
            .fetch_one(&mut *tx).await.map_err(storage)?;
        let result = decode(row)?;
        sqlx::query(
            "INSERT INTO member_presence(member_key,role,roles,last_seen_at,last_action)
             VALUES($1,$2,$3,$4,'post_note')
             ON CONFLICT(member_key) DO UPDATE SET role=EXCLUDED.role, roles=EXCLUDED.roles,
                 last_seen_at=EXCLUDED.last_seen_at, last_action=EXCLUDED.last_action
             WHERE member_presence.last_seen_at <= EXCLUDED.last_seen_at",
        )
        .bind(note.author())
        .bind(role)
        .bind(serde_json::to_string(note.actor.roles()).map_err(|_| Error::Internal)?)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        Ok(result)
    }

    async fn list(&self, query: &Query) -> Result<Page> {
        let scope = &query.scope;
        // The marker and the page must describe the same committed snapshot.
        let mut tx = self.read_snapshot().await?;
        let (node_task, latest_note_id) = sqlx::query_as::<_, (Option<String>, i64)>(
            "SELECT (SELECT task_id FROM nodes WHERE node_id=$2),
                    COALESCE((SELECT max(note_id) FROM task_notes WHERE task_id=$1),0)
             FROM tasks WHERE task_id=$1",
        )
        .bind(&scope.task_id)
        .bind(&scope.node_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage)?
        .ok_or(Error::NotFound("unknown task"))?;
        scope.check_node(node_task.as_deref())?;
        let order = if query.after.is_some() { "ASC" } else { "DESC" };
        let sql = format!(
            "SELECT note_id,task_id,node_id,author_member,author_role,kind,authority,content,created_at
             FROM task_notes WHERE task_id=$1
                AND ($2::text IS NULL OR node_id=$2)
                AND ($3::text IS NULL OR kind=$3)
                AND ($4::bigint IS NULL OR note_id>$4)
             ORDER BY note_id {order} LIMIT $5"
        );
        let rows = sqlx::query(&sql)
            .bind(&scope.task_id)
            .bind(&scope.node_id)
            .bind(&query.kind)
            .bind(query.after)
            .bind(query.limit)
            .fetch_all(&mut *tx)
            .await
            .map_err(storage)?;
        tx.commit().await.map_err(storage)?;
        let mut notes = rows.into_iter().map(decode).collect::<Result<Vec<_>>>()?;
        if query.after.is_none() {
            notes.reverse();
        }
        Ok(Page {
            latest_note_id,
            notes,
        })
    }
}
