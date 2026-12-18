use std::{collections::BTreeMap, net::SocketAddr};

use pm_core::auth::{Actor, Role, Roster};
use serde::Deserialize;

type ConfigResult<T> = Result<T, &'static str>;

pub struct Database {
    pub url: String,
    pub schema: String,
}

pub struct Server {
    pub bind: SocketAddr,
    pub api: pm_api::Options,
    pub github_sessions: bool,
    pub github_enforced: bool,
    pub roster: Roster,
}

type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;

pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|s| !s.trim().is_empty())
}

impl Database {
    pub fn load(get: Lookup<'_>) -> ConfigResult<Self> {
        let url = get("PROOFMESH_DATABASE_URL").ok_or("PROOFMESH_DATABASE_URL is required")?;
        let schema = match (get("PROOFMESH_RUST_PG_SCHEMA"), get("PROOFMESH_DB_SCHEMA")) {
            (Some(a), Some(b)) if a != b => return Err("conflicting PostgreSQL schemas"),
            (Some(schema), _) | (_, Some(schema)) => schema,
            _ => "public".into(),
        };
        Ok(Self { url, schema })
    }
}

fn flag(get: Lookup<'_>, key: &'static str, default: bool) -> ConfigResult<bool> {
    match get(key)
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("1" | "true" | "on" | "yes") => Ok(true),
        Some("0" | "false" | "off" | "no") => Ok(false),
        None => Ok(default),
        _ => Err(key),
    }
}

impl Server {
    pub fn load(get: Lookup<'_>) -> ConfigResult<Self> {
        let bind: SocketAddr = get("PROOFMESH_RUST_BIND")
            .as_deref()
            .unwrap_or("127.0.0.1:8787")
            .parse()
            .map_err(|_| "invalid PROOFMESH_RUST_BIND")?;
        if !bind.ip().is_loopback() && !flag(get, "PROOFMESH_RUST_ALLOW_PUBLIC_BIND", false)? {
            return Err("non-loopback bind requires PROOFMESH_RUST_ALLOW_PUBLIC_BIND=1");
        }
        let mut roster = Roster::default();
        if let Some(token) = get("PROOFMESH_RUST_HOST_TOKEN").or_else(|| get("PROOFMESH_TOKEN")) {
            roster
                .register(token, Actor::host())
                .map_err(|_| "invalid host credential")?;
        }
        if let Some(raw) = get("PROOFMESH_RUST_MEMBER_TOKENS") {
            read_members(&mut roster, &raw)?;
        } else if let Some(json) = get("PROOFMESH_TOKENS") {
            read_json(&mut roster, &json)?;
        } else if let Some(path) = get("PROOFMESH_TOKENS_FILE") {
            let file =
                std::fs::File::open(path).map_err(|_| "cannot open PROOFMESH_TOKENS_FILE")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if file
                    .metadata()
                    .map_err(|_| "cannot stat token file")?
                    .permissions()
                    .mode()
                    & 0o077
                    != 0
                {
                    return Err("PROOFMESH_TOKENS_FILE requires private permissions");
                }
            }
            read_json(
                &mut roster,
                &std::io::read_to_string(file).map_err(|_| "cannot read token file")?,
            )?;
        }
        Ok(Self {
            bind,
            roster,
            api: pm_api::Options {
                public_dashboard: flag(get, "PROOFMESH_RUST_PUBLIC_DASHBOARD", true)?,
                planner_can_create_tasks: flag(
                    get,
                    "PROOFMESH_RUST_PLANNER_CAN_CREATE_TASKS",
                    true,
                )?,
            },
            github_sessions: flag(get, "PROOFMESH_RUST_GITHUB_LOGIN", false)?,
            github_enforced: flag(get, "PROOFMESH_RUST_GITHUB_ENFORCED", false)?,
        })
    }
}

const INVALID_MEMBER: &str = "invalid or duplicate static member credential";

fn register(roster: &mut Roster, id: String, roles: Vec<Role>, token: String) -> ConfigResult<()> {
    let actor = Actor::member(id, roles).map_err(|_| INVALID_MEMBER)?;
    roster.register(token, actor).map_err(|_| INVALID_MEMBER)
}

fn read_members(roster: &mut Roster, raw: &str) -> ConfigResult<()> {
    for item in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (left, raw_roles) = item.rsplit_once(':').ok_or(INVALID_MEMBER)?;
        let (member, secret) = left.split_once(':').ok_or(INVALID_MEMBER)?;
        let roles = raw_roles
            .split(',')
            .map(|role| serde_json::from_value(role.trim().into()))
            .collect::<Result<_, _>>()
            .map_err(|_| INVALID_MEMBER)?;
        register(roster, member.trim().into(), roles, secret.trim().into())?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct Entry {
    member_id: String,
    role: Option<Role>,
    #[serde(default)]
    roles: Vec<Role>,
}

fn read_json(roster: &mut Roster, json: &str) -> ConfigResult<()> {
    let entries: BTreeMap<String, Entry> =
        serde_json::from_str(json).map_err(|_| INVALID_MEMBER)?;
    for (token, mut entry) in entries {
        if entry.roles.is_empty() {
            entry.roles.extend(entry.role);
        }
        register(roster, entry.member_id, entry.roles, token)?;
    }
    Ok(())
}
