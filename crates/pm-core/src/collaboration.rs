//! Participant-facing, read-only projections. Only expose the data needed
//! to discover proposals and follow a work order, never its credentials.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    auth::Actor,
    tasks::{Tasks, validate_task_id},
    text,
};

pub const PROPOSAL_STATES: &[&str] = &["PENDING", "APPROVED", "REJECTED", "SUPERSEDED"];

#[derive(Serialize)]
pub struct Proposal {
    pub proposal_id: String,
    pub task_id: String,
    pub target_node_id: String,
    pub target_version: i32,
    pub proposer_member: String,
    pub proposer_tier: String,
    pub status: String,
    pub rationale: String,
    pub created_at: f64,
}

#[derive(Serialize)]
pub struct Order {
    pub work_id: i64,
    pub node_id: String,
    pub version: i32,
    pub status: String,
    pub direction: String,
    pub delegated_by: String,
    pub planner_agent: String,
    pub operator: Option<String>,
    pub agent: Option<String>,
    pub minutes: i32,
    pub tokens_used: i64,
}

#[derive(Serialize)]
pub struct Event {
    pub event_id: i64,
    pub work_id: i64,
    pub kind: String,
    pub operator: String,
    pub agent: String,
    pub content: String,
    pub source_event: Option<i64>,
    pub source_operator: Option<String>,
    pub source_agent: Option<String>,
    pub source_kind: Option<String>,
    pub source_content: Option<String>,
    pub created_at: f64,
}

pub struct Timeline {
    pub orders: Vec<Order>,
    pub events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TimelineQuery {
    pub work_id: Option<i64>,
    pub since_id: i64,
    pub after_work_id: i64,
    pub limit: i64,
}

impl Default for TimelineQuery {
    fn default() -> Self {
        Self {
            work_id: None,
            since_id: 0,
            after_work_id: 0,
            limit: 30,
        }
    }
}

#[async_trait]
pub trait CollaborationStore: Send + Sync {
    async fn proposals(&self, id: &str, status: Option<&str>) -> Result<Vec<Proposal>>;
    async fn timeline(&self, id: Option<&str>, query: &TimelineQuery) -> Result<Timeline>;
}

impl Tasks {
    pub async fn proposals(
        &self,
        actor: &Actor,
        id: &str,
        status: Option<&str>,
        delimiter: &str,
    ) -> Result<Vec<Proposal>> {
        actor.require_participant()?;
        validate_task_id(id)?;
        if status.is_some_and(|state| !PROPOSAL_STATES.contains(&state)) {
            return Err(Error::Invalid("invalid proposal status"));
        }
        let mut proposals = self.0.proposals(id, status).await?;
        for item in &mut proposals {
            item.rationale = text::fence(&item.rationale, delimiter);
        }
        Ok(proposals)
    }

    pub async fn timeline(
        &self,
        actor: &Actor,
        id: Option<&str>,
        query: TimelineQuery,
        delimiter: &str,
    ) -> Result<Timeline> {
        actor.require_participant()?;
        if let Some(id) = id {
            validate_task_id(id)?;
        } else if query.work_id.is_none() {
            return Err(Error::Invalid("task_id or work_id required"));
        }
        if query.work_id.is_some_and(|id| id <= 0)
            || query.since_id < 0
            || query.after_work_id < 0
            || !(1..=100).contains(&query.limit)
        {
            return Err(Error::Invalid("invalid work order or pagination"));
        }
        let mut timeline = self.0.timeline(id, &query).await?;
        for order in &mut timeline.orders {
            if order.status == "OPEN" {
                order.operator = None;
                order.agent = None;
            }
            order.direction = text::fence(&order.direction, delimiter);
        }
        for event in &mut timeline.events {
            event.content = text::fence(&event.content, delimiter);
            if let Some(source) = &mut event.source_content {
                *source = text::fence(source, delimiter);
            }
        }
        Ok(timeline)
    }
}
