//! A node may only be changed after the store has locked its actual task and
//! authorized the caller. Both transports submit the same commands.
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    Error, Result,
    auth::{Actor, Roster},
    policy::Policy,
    tasks::{Task, validate_node_id, validate_task_id},
    text,
};

pub const CATEGORIES: &[&str] = &[
    "MANUAL",
    "HARD_WALL",
    "DUPLICATE_LEMMA",
    "COMPUTE_WALL",
    "MISSING_IMPORT",
];
pub const DIFFICULTIES: &[&str] = &["hard", "normal", "chore"];
pub const TIERS: &[&str] = &["S", "A", "B", "C"];

/// Missing leaves a setting unchanged. Explicit null clears it.
pub(crate) fn present<'de, D, T>(d: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guidance {
    #[serde(default)]
    pub guidance: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routing {
    pub difficulty: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub min_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub preferred_tier: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    #[serde(default)]
    pub reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    pub task_id: Option<String>,
    pub node_ids: Vec<String>,
    pub paused: bool,
    #[serde(default)]
    pub reason: String,
    pub category: Option<String>,
    #[serde(default)]
    pub force_release: bool,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Confirm,
    Dismiss,
}

impl Decision {
    pub fn disposition(self) -> &'static str {
        match self {
            Self::Confirm => "CONFIRMED",
            Self::Dismiss => "DISMISSED",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub failure_id: i64,
    pub decision: Decision,
    pub review_note: String,
}

pub enum Change {
    Guidance(Guidance),
    Routing(Routing),
    Release(Release),
    Review(Review),
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum NodeResult {
    Guidance {
        node_id: String,
        planner_guidance: String,
    },
    Routing {
        node_id: String,
        difficulty: String,
        min_tier: Option<String>,
        preferred_tier: Option<String>,
    },
    Release {
        node_id: String,
        status: &'static str,
        released: bool,
        reason: String,
    },
    Review {
        node_id: String,
        version: i32,
        failure_id: i64,
        disposition: &'static str,
        status: String,
    },
}

#[derive(Serialize)]
pub struct DispatchResult {
    pub node_ids: Vec<String>,
    pub paused: bool,
    pub force_released: bool,
    pub released_node_ids: Vec<String>,
}

fn clean_field(roster: &Roster, input: &mut String, limit: usize) -> Result<()> {
    if input.len() > limit {
        return Err(Error::Invalid("planner text exceeds byte limit"));
    }
    *input = text::clean(roster, input)?;
    Ok(())
}

impl Change {
    fn validate(&mut self, roster: &Roster) -> Result<()> {
        match self {
            Self::Guidance(g) => clean_field(roster, &mut g.guidance, 4096)?,
            Self::Release(r) => clean_field(roster, &mut r.reason, 4096)?,
            Self::Routing(r) => {
                if r.difficulty
                    .as_deref()
                    .is_some_and(|d| !DIFFICULTIES.contains(&d))
                {
                    return Err(Error::Invalid("invalid difficulty"));
                }
                for field in [&mut r.min_tier, &mut r.preferred_tier]
                    .into_iter()
                    .flatten()
                {
                    match field.as_deref() {
                        Some("") => *field = None,
                        Some(tier) if !TIERS.contains(&tier) => {
                            return Err(Error::Invalid("invalid model tier"));
                        }
                        _ => {}
                    }
                }
            }
            Self::Review(r) => {
                clean_field(roster, &mut r.review_note, 2048)?;
                if r.failure_id <= 0 || r.review_note.is_empty() {
                    return Err(Error::Invalid(
                        "positive failure_id and review_note required",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Dispatch {
    fn validate(&mut self, roster: &Roster) -> Result<()> {
        if let Some(id) = &self.task_id {
            validate_task_id(id)?;
        }
        if !(1..=50).contains(&self.node_ids.len()) {
            return Err(Error::Invalid("provide 1 to 50 node IDs"));
        }
        for id in &self.node_ids {
            validate_node_id(id)?;
        }
        self.node_ids.sort_unstable();
        self.node_ids.dedup();
        if self
            .category
            .as_deref()
            .is_some_and(|c| !CATEGORIES.contains(&c))
        {
            return Err(Error::Invalid("invalid pause category"));
        }
        clean_field(roster, &mut self.reason, 512)?;
        if self.paused && self.reason.is_empty() {
            return Err(Error::Invalid("pausing requires a reason"));
        }
        if !self.paused && self.force_release {
            return Err(Error::Invalid("force_release requires paused=true"));
        }
        Ok(())
    }
}

#[async_trait]
pub trait PlannerStore: Send + Sync {
    async fn change(
        &self,
        actor: &Actor,
        task: Option<&str>,
        node: &str,
        change: Change,
    ) -> Result<NodeResult>;
    async fn dispatch(&self, actor: &Actor, batch: Dispatch) -> Result<DispatchResult>;
    async fn policy(&self, actor: &Actor, id: &str, patch: Policy, roster: &Roster)
    -> Result<Task>;
}

pub struct Planner {
    pub store: Arc<dyn PlannerStore>,
    pub roster: Arc<Roster>,
}

impl Planner {
    pub async fn change(
        &self,
        actor: &Actor,
        task: Option<&str>,
        node: &str,
        mut change: Change,
    ) -> Result<NodeResult> {
        actor.require_planner()?;
        if let Some(id) = task {
            validate_task_id(id)?;
        }
        validate_node_id(node)?;
        change.validate(&self.roster)?;
        self.store.change(actor, task, node, change).await
    }

    pub async fn dispatch(&self, actor: &Actor, mut batch: Dispatch) -> Result<DispatchResult> {
        actor.require_planner()?;
        batch.validate(&self.roster)?;
        self.store.dispatch(actor, batch).await
    }

    pub async fn policy(&self, actor: &Actor, id: &str, mut patch: Policy) -> Result<Task> {
        actor.require_planner()?;
        validate_task_id(id)?;
        patch.validate(&self.roster)?;
        self.store.policy(actor, id, patch, &self.roster).await
    }
}
