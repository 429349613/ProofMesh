use super::Tool;
use crate::mcp::schema;
use pm_core::auth::{Actor, Role};
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn decode(name: &str, arguments: &Value) -> bool {
    serde_json::from_value::<Tool>(json!({"name":name,"arguments":arguments})).is_ok()
}

#[test]
fn every_advertised_tool_accepts_a_valid_example_and_rejects_forged_authority() {
    let planner = schema::tools(&Actor::host());
    let mut seen = BTreeSet::new();
    for tool in planner["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        assert!(seen.insert(name), "duplicate {name}");
        let input = &tool["inputSchema"];
        assert_eq!(input["additionalProperties"], false);
        assert_eq!(input["type"], "object");
        let mut args = json!({});
        for key in input["required"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            assert!(input["properties"].get(key).is_some(), "{name}.{key}");
            args[key] = match key {
                "node_ids" => json!(["nodeT"]),
                "failure_id" => json!(1),
                "decision" => json!("confirm"),
                "paused" => json!(false),
                "module_name" => json!("Example.Demo"),
                _ => json!("example"),
            };
        }
        if name == "list_exploration" {
            args["task_id"] = json!("T");
        }
        assert!(decode(name, &args), "{name}: {args}");
        for key in input["required"].as_array().unwrap() {
            let mut incomplete = args.clone();
            incomplete
                .as_object_mut()
                .unwrap()
                .remove(key.as_str().unwrap());
            assert!(!decode(name, &incomplete), "{name} allows missing {key}");
        }
        args["actor"] = json!("admin");
        assert!(!decode(name, &args), "{name} accepts unknown fields");
    }
    assert!(seen.contains("update_task_policy"));
    assert!(!seen.contains("review_replan_proposal"));
    assert!(!decode("unknown", &json!({})));
}

#[test]
fn prover_discovery_excludes_all_manager_actions() {
    let actor = Actor::member("p".into(), vec![Role::Prover]).unwrap();
    let catalogue = schema::tools(&actor);
    let names: BTreeSet<_> = catalogue["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        BTreeSet::from([
            "get_task_credits",
            "list_exploration",
            "list_replan_proposals",
            "post_note",
            "list_notes"
        ])
    );
}

#[test]
fn null_and_missing_fields_have_distinct_meanings_for_partial_updates() {
    for (input, expected) in [
        (json!({"task_id":"T"}), None),
        (json!({"task_id":"T","owner_planner":null}), Some(None)),
        (
            json!({"task_id":"T","owner_planner":"o"}),
            Some(Some("o".into())),
        ),
    ] {
        let t: Tool =
            serde_json::from_value(json!({"name":"update_task_policy","arguments":input})).unwrap();
        let Tool::UpdateTaskPolicy(data) = t else {
            panic!()
        };
        assert_eq!(data.patch.owner_planner, expected);
    }
}
