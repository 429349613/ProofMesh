use super::*;

fn server(entries: &[(&str, &str)]) -> ConfigResult<Server> {
    Server::load(&|key| {
        entries
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.to_string())
    })
}

#[test]
fn bind_is_loopback_unless_explicitly_enabled() {
    let default = server(&[]).unwrap();
    assert_eq!(
        default.bind,
        "127.0.0.1:8787".parse::<SocketAddr>().unwrap()
    );
    assert!(!default.github_sessions && !default.github_enforced);
    assert!(default.api.planner_can_create_tasks);
    for bind in ["0.0.0.0:9876", "[::]:9876"] {
        let addr = ("PROOFMESH_RUST_BIND", bind);
        assert!(server(&[addr]).is_err());
        assert!(server(&[addr, ("PROOFMESH_RUST_ALLOW_PUBLIC_BIND", "yes")]).is_ok());
    }
    assert!(server(&[("PROOFMESH_RUST_PUBLIC_DASHBOARD", "unknown")]).is_err());
    assert!(
        !server(&[("PROOFMESH_RUST_PLANNER_CAN_CREATE_TASKS", "off")])
            .unwrap()
            .api
            .planner_can_create_tasks
    );
}

#[test]
fn configured_schema_is_explicit_and_cannot_disagree_across_aliases() {
    assert!(Database::load(&|_| None).is_err());
    let public =
        Database::load(&|key| (key == "PROOFMESH_DATABASE_URL").then(|| "placeholder".into()))
            .unwrap();
    assert_eq!(public.schema, "public");
    let schemas = |name: &str| {
        Some(
            match name {
                "PROOFMESH_DB_SCHEMA" => "second",
                "PROOFMESH_RUST_PG_SCHEMA" => "first",
                _ => "placeholder",
            }
            .to_owned(),
        )
    };
    assert!(Database::load(&schemas).is_err());
}

#[test]
fn legacy_json_and_explicit_rosters_do_not_mix_and_errors_are_redacted() {
    let json = r#"{"test-token":{"member_id":"eve","roles":["planner","trusted_verifier"]}}"#;
    let legacy = ("PROOFMESH_TOKENS", json);
    assert!(server(&[legacy]).unwrap().roster.has_planner("eve"));
    let settings = server(&[
        legacy,
        (
            "PROOFMESH_RUST_MEMBER_TOKENS",
            "ann:test-token:planner;bob:another-test:verifier",
        ),
    ])
    .unwrap();
    assert!(settings.roster.has_planner("ann"));
    assert!(!settings.roster.has_planner("eve"));
    for invalid in [
        "bad:test-token:unknown",
        "bad:test-token:planner,prover",
        "bad:test-token:admin;other:test-token:prover",
    ] {
        let error = server(&[("PROOFMESH_RUST_MEMBER_TOKENS", invalid)])
            .err()
            .unwrap();
        assert_eq!(error, INVALID_MEMBER);
        assert!(!error.contains("test-token"));
    }
    assert!(server(&[legacy, ("PROOFMESH_TOKEN", "test-token")]).is_err());
}
