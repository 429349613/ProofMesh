use async_trait::async_trait;
use pm_core::{
    Error, Result,
    auth::{Accounts, Actor, GitHubCredential, LegacyAccess, Role},
};
use sqlx::Row;

use crate::{Postgres, storage};

fn member(id: String, json: &str, fallback: Option<&str>) -> Result<Actor> {
    let mut roles: Vec<Role> = serde_json::from_str(json).map_err(|_| Error::Unauthorized)?;
    if roles.is_empty()
        && let Some(role) = fallback
    {
        roles.push(parse_role(role)?);
    }
    Actor::member(id, roles).map_err(|_| Error::Unauthorized)
}

fn parse_role(value: &str) -> Result<Role> {
    serde_json::from_value(value.into()).map_err(|_| Error::Unauthorized)
}

#[async_trait]
impl Accounts for Postgres {
    async fn legacy(&self, digest: &str, configured: Option<&Actor>) -> Result<LegacyAccess> {
        // A policy row still governs static credentials. A revoked database token
        // must never reappear as an identity through the membership join.
        let row = sqlx::query(
            "SELECT t.member_id, t.roles, t.role,
                    p.singleton IS NOT NULL AS enforced,
                    COALESCE(p.legacy_deadline <= extract(epoch FROM clock_timestamp()), false) AS expired,
                    COALESCE(g.legacy_blocked <> 0, false) AS blocked
             FROM (SELECT 1) singleton
             LEFT JOIN github_policy p ON p.singleton = 1
             LEFT JOIN member_tokens t ON $2 AND t.token_hash = $1 AND t.revoked_at IS NULL
             LEFT JOIN github_members g ON lower(g.member_id) = lower(COALESCE($3, t.member_id))"
        )
        .bind(digest).bind(configured.is_none()).bind(configured.and_then(Actor::member_id))
        .fetch_one(&self.pool).await.map_err(storage)?;
        let member = match row.try_get("member_id").map_err(storage)? {
            Some(id) => Some(member(
                id,
                row.try_get("roles").map_err(storage)?,
                row.try_get("role").map_err(storage)?,
            )?),
            None => None,
        };
        Ok(LegacyAccess {
            member,
            enforced: row.try_get("enforced").map_err(storage)?,
            expired: row.try_get("expired").map_err(storage)?,
            blocked: row.try_get("blocked").map_err(storage)?,
        })
    }

    async fn github(&self, digest: &str, kind: GitHubCredential) -> Result<Option<Actor>> {
        let query = match kind {
            GitHubCredential::Session | GitHubCredential::Recovery { .. } => {
                let allowed = !matches!(
                    kind,
                    GitHubCredential::Recovery {
                        enforced_by_host: false
                    }
                );
                sqlx::query_as::<_, (String, String, Option<String>)>(
                    "SELECT m.member_id, m.roles, NULL::text
                 FROM github_sessions s JOIN github_members m USING(github_id)
                 WHERE s.session_hash=$1 AND s.expires_at > extract(epoch FROM clock_timestamp())
                   AND ($2 OR EXISTS(SELECT FROM github_policy WHERE singleton=1))",
                )
                .bind(digest)
                .bind(allowed)
            }
            GitHubCredential::Device => sqlx::query_as(
                "SELECT m.member_id, m.roles, d.role
                 FROM github_devices d JOIN github_members m USING(github_id)
                 WHERE d.token_hash=$1",
            )
            .bind(digest),
        };
        let Some((id, roles, role)) = query.fetch_optional(&self.pool).await.map_err(storage)?
        else {
            return Ok(None);
        };
        let actor = member(id, &roles, None)?;
        Ok(Some(match role {
            None => actor,
            Some(role) => actor.as_device(parse_role(&role)?)?,
        }))
    }
}
