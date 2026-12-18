//! Policy changes are computed against the locked task. A form may echo all
//! fields, including fields the caller can see but cannot modify.
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    auth::{Actor, Owners, Roster, validate_member_id},
    planner::present,
    tasks::Task,
    text,
};

pub const PAUSE_TAG: &str = "goldbach:catalogue-paused";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Exploration {
    pub enabled: bool,
    pub max_active: i32,
    pub draft_limit: i32,
    pub drafts_used: i32,
    pub pending_decisions: i64,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub priority: Option<i32>,
    pub dispatch_enabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub owner_planner: Option<Option<String>>,
    pub co_planners: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub expected_tags: Option<Vec<String>>,
    pub catalogue_paused: Option<bool>,
    pub exploration_enabled: Option<bool>,
    pub exploration_active_limit: Option<i32>,
    pub exploration_draft_limit: Option<i32>,
}

pub struct Effects {
    pub check_planners: BTreeSet<String>,
    pub exploration: Option<Exploration>,
    pub resume_catalogue: bool,
}

fn gap_id(id: &str) -> bool {
    id.strip_prefix("L-").is_some_and(|tail| {
        tail.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    })
}

fn member(roster: &Roster, value: &mut String) -> Result<()> {
    *value = value.trim().to_owned();
    validate_member_id(value)?;
    text::reject_secret(roster, value)
}

impl Policy {
    pub(crate) fn validate(&mut self, roster: &Roster) -> Result<()> {
        if self.priority.is_some_and(|n| !(1..=100).contains(&n)) {
            return Err(Error::Invalid("priority must be between 1 and 100"));
        }
        if self.expected_tags.is_some() && self.tags.is_none() {
            return Err(Error::Invalid("expected_tags requires tags"));
        }
        if let Some(tags) = &mut self.tags {
            let mut seen = BTreeSet::new();
            for tag in tags.iter_mut() {
                *tag = text::clean(roster, tag)?;
                if tag.len() > 64 || tag.contains(['\n', '\t']) || tag == PAUSE_TAG {
                    return Err(Error::Invalid("invalid or reserved task tag"));
                }
            }
            tags.retain(|tag| !tag.is_empty() && seen.insert(tag.clone()));
            if tags.len() > 16 {
                return Err(Error::Invalid("at most 16 tags allowed"));
            }
        }
        if let Some(Some(id)) = &mut self.owner_planner {
            member(roster, id)?;
        }
        if let Some(ids) = &mut self.co_planners {
            for id in ids.iter_mut() {
                member(roster, id)?;
            }
            let mut seen = BTreeSet::new();
            ids.retain(|id| seen.insert(id.clone()));
            if ids.len() > 32 {
                return Err(Error::Invalid("at most 32 co_planners allowed"));
            }
        }
        if self.exploration_enabled.is_none()
            && (self.exploration_active_limit.is_some() || self.exploration_draft_limit.is_some())
        {
            return Err(Error::Invalid(
                "exploration_enabled required with exploration limits",
            ));
        }
        Ok(())
    }

    fn settings(&self, actor: &Actor, prior: Option<&Exploration>) -> Result<Option<Exploration>> {
        let Some(enabled) = self.exploration_enabled else {
            return Ok(None);
        };
        // An unconfigured task is displayed by the workbench as disabled / 0 / blank.
        if prior.is_none()
            && !enabled
            && self.exploration_active_limit.unwrap_or(0) == 0
            && self.exploration_draft_limit.is_none()
        {
            return Ok(None);
        }
        let mut next = prior.cloned().unwrap_or(Exploration {
            enabled: false,
            max_active: 8,
            draft_limit: 32,
            drafts_used: 0,
            pending_decisions: 0,
        });
        next.enabled = enabled;
        next.max_active = self.exploration_active_limit.unwrap_or(next.max_active);
        next.draft_limit = self.exploration_draft_limit.unwrap_or(next.draft_limit);
        if Some(&next) == prior {
            return Ok(None);
        }
        if !actor.is_admin() {
            return Err(Error::Forbidden("admin required to configure exploration"));
        }
        if !(0..=20).contains(&next.max_active) || !(0..=1000).contains(&next.draft_limit) {
            return Err(Error::Invalid("exploration limit out of range"));
        }
        Ok(Some(next))
    }

    pub fn apply(
        self,
        actor: &Actor,
        task: &mut Task,
        prior: Option<&Exploration>,
    ) -> Result<Effects> {
        let owners = Owners {
            owner: task.owner_planner.clone(),
            co_planners: task.co_planners.clone(),
        };
        owners.require_manager(actor)?;
        let exploration = self.settings(actor, prior)?;
        let enabled = exploration.as_ref().or(prior).is_some_and(|s| s.enabled);
        let owner = self.owner_planner.unwrap_or_else(|| owners.owner.clone());
        let collaborators = self
            .co_planners
            .unwrap_or_else(|| owners.co_planners.clone());
        let old: BTreeSet<_> = owners.co_planners.iter().collect();
        let new: BTreeSet<_> = collaborators.iter().collect();
        let change_owner = owner != owners.owner;
        let mut check_planners = BTreeSet::new();
        if change_owner || old != new {
            if !owners.can_change_members(actor) {
                return Err(Error::Forbidden(
                    "only the task owner or admin may change planners",
                ));
            }
            check_planners.extend(new.difference(&old).map(|id| (**id).clone()));
        }
        if change_owner || (enabled && exploration.is_some()) {
            check_planners.extend(owner.iter().cloned());
        }
        if enabled && owner.is_none() && (change_owner || exploration.is_some()) {
            return Err(Error::Invalid("enabled exploration requires a named owner"));
        }
        if self
            .expected_tags
            .as_ref()
            .is_some_and(|expected| expected != &task.tags)
        {
            return Err(Error::Conflict("task tags changed during catalogue sync"));
        }
        let resume_catalogue = task.catalogue_paused && self.catalogue_paused == Some(false);
        if let Some(paused) = self.catalogue_paused {
            if !actor.is_admin() {
                return Err(Error::Forbidden("admin required for catalogue pause"));
            }
            if !gap_id(&task.task_id) {
                return Err(Error::Invalid(
                    "catalogue pause requires a Goldbach gap task",
                ));
            }
            task.catalogue_paused = paused;
        }
        task.owner_planner = owner;
        if old != new {
            task.co_planners = collaborators;
        }
        task.priority = self.priority.unwrap_or(task.priority);
        task.dispatch_enabled = self.dispatch_enabled.unwrap_or(task.dispatch_enabled);
        if let Some(tags) = self.tags {
            task.tags = tags;
        }
        Ok(Effects {
            check_planners,
            exploration,
            resume_catalogue,
        })
    }
}
