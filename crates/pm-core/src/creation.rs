//! Creating a root stores the statement as input. It performs no compilation
//! and cannot create verified nodes, overlays or decompositions.
use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::{
    Error, Result,
    auth::{Actor, Role, Roster},
    policy::Policy,
    tasks::{Detail, Task},
    text,
};

pub const SETTING: &str = "planner_can_create_tasks";

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Permission {
    pub value: bool,
    pub startup: bool,
    pub overridden: bool,
    pub version: i64,
}

impl Permission {
    pub fn resolve(startup: bool, value: Option<bool>, version: i64) -> Self {
        Self {
            value: value.unwrap_or(startup),
            startup,
            overridden: value.is_some(),
            version,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    pub key: String,
    pub expected: i64,
    #[serde(deserialize_with = "Option::<bool>::deserialize")]
    pub value: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTask {
    pub module_name: String,
    pub frozen_statement: String,
    pub task_id: Option<String>,
    pub root_node_id: Option<String>,
    pub backend: Option<String>,
    #[serde(default)]
    pub imports: Vec<String>,
    #[serde(default)]
    pub allowed_imports: Vec<String>,
    #[serde(default)]
    pub shared_prelude: String,
    pub owner_planner: Option<String>,
    #[serde(default)]
    pub co_planners: Vec<String>,
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "default_dispatch")]
    pub dispatch_enabled: bool,
    pub catalogue_paused: Option<bool>,
}

fn default_priority() -> i32 {
    10
}
fn default_dispatch() -> bool {
    true
}

pub struct RootTask {
    pub task: Task,
    pub root: String,
    pub statement: String,
    pub imports: Vec<String>,
    pub allowed_imports: BTreeSet<String>,
    pub shared_prelude: String,
}

fn identifier(prefix: &str, id: Option<String>, roster: &Roster) -> Result<String> {
    let Some(id) = id else {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).map_err(|_| Error::Internal)?;
        return Ok(format!("{prefix}_{}", hex::encode(bytes)));
    };
    let id = id.trim();
    if id.len() > 128
        || !id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'))
    {
        return Err(Error::Invalid("invalid task or root ID"));
    }
    text::reject_secret(roster, id)?;
    Ok(id.to_owned())
}

pub(crate) fn valid_module(name: &str) -> bool {
    name.len() <= 256
        && name.split('.').all(|segment| {
            segment
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

impl CreateTask {
    fn prepare(self, actor: &Actor, roster: &Roster) -> Result<RootTask> {
        actor.require_planner()?;
        let task_id = identifier("task", self.task_id, roster)?;
        let root = identifier("root", self.root_node_id, roster)?;
        if !self.module_name.contains('.') || !valid_module(&self.module_name) {
            return Err(Error::Invalid("expected a qualified Lean module name"));
        }
        if self.frozen_statement.trim().is_empty() {
            return Err(Error::Invalid("frozen_statement is required"));
        }
        // Preserve Lean input exactly. Cleaning source text could change its meaning.
        for field in [
            &self.module_name,
            &self.frozen_statement,
            &self.shared_prelude,
        ] {
            text::validate_source(roster, field)?;
        }
        let backend = self.backend.unwrap_or_else(|| "lean".into());
        if !matches!(backend.as_str(), "lean" | "mock") {
            return Err(Error::Invalid("invalid task backend"));
        }
        let mut imports = Vec::new();
        let mut allowed_imports = BTreeSet::new();
        for name in self.imports {
            if allowed_imports.insert(name.clone()) {
                imports.push(name);
            }
        }
        allowed_imports.extend(self.allowed_imports);
        for name in &allowed_imports {
            if !valid_module(name) {
                return Err(Error::Invalid("invalid Lean import"));
            }
            text::reject_secret(roster, name)?;
        }
        // A named planner owns a new task by default. Admins may create an
        // unowned task. Reuse the normal policy rules for initial assignments.
        let owner = if actor.primary() == Role::Planner {
            actor.member_id().map(str::to_owned)
        } else {
            None
        };
        let mut task = Task {
            task_id,
            module_name: self.module_name,
            backend,
            status: "ACTIVE".into(),
            owner_planner: owner,
            co_planners: vec![],
            priority: default_priority(),
            dispatch_enabled: true,
            tags: vec![],
            catalogue_paused: false,
        };
        let mut policy = Policy {
            priority: Some(self.priority),
            dispatch_enabled: Some(self.dispatch_enabled),
            owner_planner: self.owner_planner.map(Some),
            co_planners: Some(self.co_planners),
            tags: Some(self.tags),
            catalogue_paused: self.catalogue_paused,
            ..Policy::default()
        };
        policy.validate(roster)?;
        policy.apply(actor, &mut task, None)?;
        Ok(RootTask {
            task,
            root,
            statement: self.frozen_statement,
            imports,
            allowed_imports,
            shared_prelude: self.shared_prelude,
        })
    }
}

#[async_trait]
pub trait CreationStore: Send + Sync {
    async fn permission(&self, startup: bool) -> Result<Permission>;
    async fn set_permission(&self, startup: bool, patch: Override) -> Result<Permission>;
    /// Check the current permission and store both records in one transaction.
    async fn create(
        &self,
        actor: &Actor,
        startup: bool,
        roster: &Roster,
        task: RootTask,
    ) -> Result<Detail>;
}

pub struct Creation {
    pub store: Arc<dyn CreationStore>,
    pub startup: bool,
    pub roster: Arc<Roster>,
}

impl Creation {
    pub async fn create(&self, actor: &Actor, input: CreateTask) -> Result<Detail> {
        let root = input.prepare(actor, &self.roster)?;
        self.store
            .create(actor, self.startup, &self.roster, root)
            .await
    }

    pub async fn settings(&self, actor: &Actor) -> Result<Permission> {
        actor.require_admin()?;
        self.store.permission(self.startup).await
    }

    pub async fn configure(&self, actor: &Actor, patch: Override) -> Result<Permission> {
        actor.require_admin()?;
        if patch.key != SETTING || patch.expected < 0 {
            return Err(Error::Invalid("invalid setting or version"));
        }
        self.store.set_permission(self.startup, patch).await
    }
}
