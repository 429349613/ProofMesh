//! Resolve credentials once per request. Long-lived credentials may be disabled
//! globally or for a single member by the existing GitHub membership policy.
use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    #[serde(alias = "verifier")]
    DraftVerifier,
    Planner,
    Prover,
    TrustedVerifier,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Planner => "planner",
            Self::Prover => "prover",
            Self::DraftVerifier => "draft_verifier",
            Self::TrustedVerifier => "trusted_verifier",
        }
    }

    fn participant(self) -> bool {
        matches!(self, Self::Admin | Self::Planner | Self::Prover)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    member: Option<String>,
    primary: Role,
    roles: Vec<Role>,
}

pub(crate) fn validate_member_id(id: &str) -> Result<()> {
    if id.len() <= 32
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        Ok(())
    } else {
        Err(Error::Invalid("invalid member_id"))
    }
}

impl Actor {
    /// The only unnamed planner is the explicitly configured host credential.
    pub fn host() -> Self {
        Self {
            member: None,
            primary: Role::Planner,
            roles: vec![Role::Planner],
        }
    }

    pub fn member(id: String, mut roles: Vec<Role>) -> Result<Self> {
        validate_member_id(&id)?;
        roles.sort_unstable();
        roles.dedup();
        let participants = roles.iter().filter(|r| r.participant()).count();
        if roles.is_empty() || participants > 1 || roles.len() - participants > 1 {
            return Err(Error::Invalid("invalid member roles"));
        }
        let primary = roles
            .iter()
            .find(|r| r.participant())
            .copied()
            .unwrap_or(roles[0]);
        Ok(Self {
            member: Some(id),
            primary,
            roles,
        })
    }

    pub fn member_id(&self) -> Option<&str> {
        self.member.as_deref()
    }
    pub fn primary(&self) -> Role {
        self.primary
    }
    pub fn roles(&self) -> &[Role] {
        &self.roles
    }

    pub fn is_planner(&self) -> bool {
        matches!(self.primary, Role::Planner | Role::Admin)
    }

    pub fn is_admin(&self) -> bool {
        self.primary == Role::Admin || self.member.is_none()
    }

    pub fn require_admin(&self) -> Result<()> {
        if self.is_admin() {
            Ok(())
        } else {
            Err(Error::Forbidden("admin required"))
        }
    }

    pub fn label(&self) -> &str {
        self.member_id().unwrap_or(self.primary.name())
    }

    pub fn require_planner(&self) -> Result<()> {
        if self.is_planner() {
            Ok(())
        } else {
            Err(Error::Forbidden("planner role required"))
        }
    }

    pub fn require_participant(&self) -> Result<()> {
        if !self.primary.participant() {
            return Err(Error::Forbidden(
                "verifier role restricted to worker endpoints",
            ));
        }
        Ok(())
    }

    /// A device is scoped to one still-authorized role. Never inherit the
    /// full web identity or upgrade a device to admin.
    pub fn as_device(&self, requested: Role) -> Result<Self> {
        let permitted = match requested {
            Role::Admin => false,
            Role::Planner => matches!(self.primary, Role::Admin | Role::Planner),
            Role::Prover => self.primary.participant(),
            Role::TrustedVerifier => self.primary == Role::Admin || self.roles.contains(&requested),
            Role::DraftVerifier => {
                self.primary == Role::Admin || self.roles.iter().any(|r| !r.participant())
            }
        };
        if !permitted {
            return Err(Error::Unauthorized);
        }
        Self::member(
            self.member.clone().ok_or(Error::Unauthorized)?,
            vec![requested],
        )
    }
}

/// Read from the target task under lock, never from the submitted policy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owners {
    pub owner: Option<String>,
    pub co_planners: Vec<String>,
}

impl Owners {
    pub fn can_manage(&self, actor: &Actor) -> bool {
        actor.is_admin()
            || (actor.is_planner()
                && (self.owner.is_none()
                    || self.owner.as_deref() == actor.member_id()
                    || self
                        .co_planners
                        .iter()
                        .any(|id| Some(id.as_str()) == actor.member_id())))
    }

    pub fn require_manager(&self, actor: &Actor) -> Result<()> {
        if self.can_manage(actor) {
            Ok(())
        } else {
            Err(Error::Forbidden("task owner, co-planner or admin required"))
        }
    }

    pub fn can_change_members(&self, actor: &Actor) -> bool {
        actor.is_admin() || (actor.is_planner() && self.owner.as_deref() == actor.member_id())
    }
}

#[derive(Clone, Copy)]
pub enum GitHubCredential {
    Session,
    Device,
    /// Also check the database policy in the same statement as the session.
    Recovery {
        enforced_by_host: bool,
    },
}

/// One consistent snapshot for either an explicit static identity or a database
/// member token. A revoked token has no member. The database clock determines expiry.
#[derive(Default)]
pub struct LegacyAccess {
    pub member: Option<Actor>,
    pub enforced: bool,
    pub expired: bool,
    pub blocked: bool,
}

#[async_trait]
pub trait Accounts: Send + Sync {
    async fn legacy(&self, digest: &str, configured: Option<&Actor>) -> Result<LegacyAccess>;
    async fn github(&self, digest: &str, kind: GitHubCredential) -> Result<Option<Actor>>;
}

pub fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

#[derive(Default)]
pub struct Roster {
    by_digest: HashMap<String, Actor>,
    // The credential filter must also catch private, non-prefixed static tokens.
    literals: Vec<String>,
}

impl Roster {
    pub fn register(&mut self, token: String, actor: Actor) -> Result<()> {
        if token.trim().is_empty() || token.trim() != token || token.chars().any(char::is_control) {
            return Err(Error::Invalid("invalid static credential"));
        }
        let hash = digest(&token);
        if self.by_digest.contains_key(&hash) {
            return Err(Error::Invalid("duplicate static credential"));
        }
        self.by_digest.insert(hash, actor);
        self.literals.push(token);
        Ok(())
    }

    pub(crate) fn contains_secret(&self, text: &str) -> bool {
        self.literals
            .iter()
            .any(|token| text.contains(token.as_str()))
    }

    pub fn has_planner(&self, id: &str) -> bool {
        self.by_digest
            .values()
            .any(|actor| actor.member_id() == Some(id) && actor.is_planner())
    }
}

pub struct Auth {
    pub accounts: Arc<dyn Accounts>,
    pub roster: Arc<Roster>,
    pub github_sessions: bool,
    pub github_enforced: bool,
}

impl Auth {
    pub async fn authenticate(&self, token: &str) -> Result<Actor> {
        if token.is_empty() {
            return Err(Error::Unauthorized);
        }
        let hash = digest(token);
        let configured = self.roster.by_digest.get(&hash);
        if configured.is_none() {
            let github = if token.starts_with("pm_web_") && self.github_sessions {
                Some(GitHubCredential::Session)
            } else if (token.starts_with("pm_dev_") || token.starts_with("pm_device_"))
                && self.github_sessions
            {
                Some(GitHubCredential::Device)
            } else if token.starts_with("pm_recovery_") {
                Some(GitHubCredential::Recovery {
                    enforced_by_host: self.github_enforced,
                })
            } else {
                None
            };
            if let Some(kind) = github {
                return self
                    .accounts
                    .github(&hash, kind)
                    .await?
                    .ok_or(Error::Unauthorized);
            }
            // Scoped credentials must never fall through to a member token lookup.
            if [
                "pmx_",
                "pm_inst_",
                "pm_agent_",
                "pmo_",
                "pm_web_",
                "pm_dev_",
                "pm_device_",
            ]
            .iter()
            .any(|prefix| token.starts_with(prefix))
            {
                return Err(Error::Unauthorized);
            }
        }
        let access = self.accounts.legacy(&hash, configured).await?;
        if (access.enforced || self.github_enforced) && (access.expired || access.blocked) {
            return Err(Error::Unauthorized);
        }
        configured
            .cloned()
            .or(access.member)
            .ok_or(Error::Unauthorized)
    }
}
