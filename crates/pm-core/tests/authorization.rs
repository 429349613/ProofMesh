use async_trait::async_trait;
use pm_core::{
    Error, Result,
    auth::{Accounts, Actor, Auth, GitHubCredential, LegacyAccess, Owners, Role, Roster},
};
use std::sync::Arc;

fn member(name: &str, role: Role) -> Actor {
    Actor::member(name.into(), vec![role]).unwrap()
}

#[test]
fn task_manager_matrix_covers_unowned_tasks_and_role_downgrades() {
    let owned = Owners {
        owner: Some("o".into()),
        co_planners: vec!["c".into()],
    };
    let free = Owners::default();
    for (actor, manage, change, unowned, assign) in [
        (Actor::host(), true, true, true, true),
        (member("a", Role::Admin), true, true, true, true),
        (member("o", Role::Planner), true, true, true, false),
        (member("c", Role::Planner), true, false, true, false),
        (member("other", Role::Planner), false, false, true, false),
        (member("o", Role::Prover), false, false, false, false),
        (
            member("c", Role::TrustedVerifier),
            false,
            false,
            false,
            false,
        ),
        (
            member("other", Role::DraftVerifier),
            false,
            false,
            false,
            false,
        ),
    ] {
        assert_eq!(owned.can_manage(&actor), manage, "{actor:?}");
        assert_eq!(owned.can_change_members(&actor), change, "{actor:?}");
        assert_eq!(free.can_manage(&actor), unowned, "{actor:?}");
        assert_eq!(free.can_change_members(&actor), assign, "{actor:?}");
    }
}

#[test]
fn reject_invalid_names_and_ambiguous_roles() {
    for id in [
        "",
        "_leading",
        "a:b",
        "bad/id",
        "x\0",
        "a b",
        &"a".repeat(33),
    ] {
        assert!(Actor::member(id.into(), vec![Role::Admin]).is_err());
    }
    for roles in [
        vec![],
        vec![Role::Planner, Role::Prover],
        vec![Role::DraftVerifier, Role::TrustedVerifier],
    ] {
        assert!(Actor::member("ok".into(), roles).is_err());
    }
    let actor = Actor::member(
        "A-b.1_z".into(),
        vec![Role::TrustedVerifier, Role::Planner, Role::Planner],
    )
    .unwrap();
    assert_eq!(actor.primary(), Role::Planner);
    assert_eq!(actor.roles().len(), 2);
    assert!(!actor.is_admin());
    assert_eq!(
        actor.as_device(Role::TrustedVerifier).unwrap().roles(),
        [Role::TrustedVerifier]
    );
}

#[test]
fn devices_can_narrow_but_never_acquire_admin() {
    let admin = member("root", Role::Admin);
    assert_eq!(admin.as_device(Role::Admin), Err(Error::Unauthorized));
    let planner = admin.as_device(Role::Planner).unwrap();
    assert!(!planner.is_admin());
    assert_eq!(
        planner.as_device(Role::TrustedVerifier),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        member("p", Role::Prover).as_device(Role::Planner),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        Actor::host().as_device(Role::Prover),
        Err(Error::Unauthorized)
    );
}

struct LegacyOnly;

#[async_trait]
impl Accounts for LegacyOnly {
    async fn legacy(&self, _: &str, _: Option<&Actor>) -> Result<LegacyAccess> {
        Ok(LegacyAccess {
            member: Some(member("legacy", Role::Prover)),
            ..LegacyAccess::default()
        })
    }
    async fn github(&self, _: &str, _: GitHubCredential) -> Result<Option<Actor>> {
        Ok(None)
    }
}

#[tokio::test]
async fn scoped_or_disabled_credentials_never_fall_through_to_a_legacy_identity() {
    let mut roster = Roster::default();
    roster
        .register("test-explicit".into(), Actor::host())
        .unwrap();
    assert!(
        roster
            .register("test-explicit".into(), member("alice", Role::Prover))
            .is_err()
    );
    for github_sessions in [true, false] {
        let auth = Auth {
            accounts: Arc::new(LegacyOnly),
            roster: Arc::new(Roster::default()),
            github_sessions,
            github_enforced: false,
        };
        for prefix in [
            "pmx_",
            "pm_inst_",
            "pm_agent_",
            "pmo_",
            "pm_web_",
            "pm_dev_",
            "pm_device_",
            "pm_recovery_",
        ] {
            assert_eq!(
                auth.authenticate(&format!("{prefix}test")).await,
                Err(Error::Unauthorized)
            );
        }
        assert_eq!(
            auth.authenticate("legacy-test").await.unwrap().member_id(),
            Some("legacy")
        );
    }
}
