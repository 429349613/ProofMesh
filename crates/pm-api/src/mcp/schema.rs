use pm_core::{
    auth::Actor,
    collaboration::PROPOSAL_STATES,
    notes::{KINDS, MAX_BYTES, MAX_PAGE},
    planner::{CATEGORIES, DIFFICULTIES, TIERS},
};
use serde_json::{Value, json};

fn schema(name: &str, description: &str, required: &[&str], properties: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":{
        "type":"object","additionalProperties":false,"properties":properties,"required":required
    }})
}

pub(super) fn tools(actor: &Actor) -> Value {
    let id = json!({"type":"string","minLength":1,"maxLength":512});
    let mut tools = vec![
        schema(
            "get_task_credits",
            "Read proof attribution and task-scoped member statistics.",
            &["task_id"],
            json!({"task_id":id}),
        ),
        schema(
            "list_replan_proposals",
            "Read task proposal summaries, newest first.",
            &["task_id"],
            json!({"task_id":id,"status":{"type":"string","enum":PROPOSAL_STATES}}),
        ),
        schema(
            "list_exploration",
            "Read orders and events for a task_id or work_id. Page each separately.",
            &[],
            json!({"task_id":id,"work_id":{"type":"integer","minimum":1},
                "since_id":{"type":"integer","minimum":0,"default":0},
                "after_work_id":{"type":"integer","minimum":0,"default":0},
                "limit":{"type":"integer","minimum":1,"maximum":100,"default":30}}),
        ),
        schema(
            "post_note",
            "Post a note. Broadcasts require management rights on the task.",
            &["task_id", "content"],
            json!({
                "task_id":id,"node_id":id,
                "content":{"type":"string","minLength":1,"maxLength":MAX_BYTES},
                "kind":{"type":"string","enum":KINDS,"default":"proof_idea"}
            }),
        ),
        schema(
            "list_notes",
            "List notes in ascending ID order.",
            &["task_id"],
            json!({
                "task_id":id,"node_id":id,"kind":{"type":"string","enum":KINDS},
                "after_note_id":{"type":"integer","minimum":0,"default":0},
                "limit":{"type":"integer","minimum":1,"maximum":MAX_PAGE,"default":50}
            }),
        ),
    ];
    if actor.is_planner() {
        let tier = json!({"anyOf":[{"type":"string","enum":TIERS},{"enum":["",null]}]});
        tools.extend([
            schema("create_task","Create a task with one open root node. No Lean proof is compiled.",
                &["module_name","frozen_statement"],json!({
                    "task_id":id,"root_node_id":id,"module_name":{"type":"string","minLength":1},
                    "frozen_statement":{"type":"string","minLength":1},"shared_prelude":{"type":"string"},
                    "backend":{"type":"string","enum":["lean","mock"],"default":"lean"},
                    "imports":{"type":"array","items":{"type":"string"}},
                    "allowed_imports":{"type":"array","items":{"type":"string"}},
                    "priority":{"type":"integer","minimum":1,"maximum":100,"default":10},
                    "tags":{"type":"array","maxItems":16,"items":{"type":"string","maxLength":64}},
                    "owner_planner":{"type":"string","minLength":1,"maxLength":32},
                    "co_planners":{"type":"array","maxItems":32,"items":{"type":"string","minLength":1,"maxLength":32}},
                    "dispatch_enabled":{"type":"boolean","default":true},"catalogue_paused":{"type":"boolean"}
                })),
            schema("list_tasks","List tasks with optional management and readiness filters.",&[],json!({
                "ready_only":{"type":"boolean","default":false},
                "managed_only":{"type":"boolean","default":false}
            })),
            schema("get_merged_proof","Read merge status, diagnostics and merged source.", &["task_id"],json!({"task_id":id})),
            schema("set_node_guidance","Replace guidance. Omit guidance or pass an empty string to clear.",
                &["node_id"],json!({"node_id":id,"task_id":id,"guidance":{"type":"string","maxLength":4096,"default":""}})),
            schema("set_node_routing","Edit routing. Empty or null tier clears the override.",
                &["node_id"],json!({"node_id":id,"task_id":id,"difficulty":{"type":"string","enum":DIFFICULTIES},
                    "min_tier":tier,"preferred_tier":tier})),
            schema("force_release_node","Release the current lease and retain the checkpoint.",
                &["node_id"],json!({"node_id":id,"task_id":id,"reason":{"type":"string","maxLength":4096}})),
            schema("set_node_dispatch","Pause or resume all selected nodes atomically. Pausing requires a reason.",
                &["node_ids","paused"],json!({
                    "task_id":id,"node_ids":{"type":"array","items":id,"minItems":1,"maxItems":50},
                    "paused":{"type":"boolean"},"reason":{"type":"string","maxLength":512},
                    "category":{"type":"string","enum":CATEGORIES,"default":"MANUAL"},
                    "force_release":{"type":"boolean","default":false}
                })),
            schema("review_count_counterexample","Record an independent review of a current-version counterexample.",
                &["node_id","failure_id","decision","review_note"],json!({
                    "task_id":id,"node_id":id,"failure_id":{"type":"integer","minimum":1},
                    "decision":{"type":"string","enum":["confirm","dismiss"]},
                    "review_note":{"type":"string","minLength":1,"maxLength":2048}
                })),
            schema("update_task_policy","Edit task policy. Member changes require the owner or admin. Use expected_tags with tags.",
                &["task_id"],json!({
                    "task_id":id,"priority":{"type":"integer","minimum":1,"maximum":100},
                    "owner_planner":{"type":["string","null"],"minLength":1,"maxLength":32},
                    "co_planners":{"type":"array","maxItems":32,"items":{"type":"string","minLength":1,"maxLength":32}},
                    "dispatch_enabled":{"type":"boolean"},"catalogue_paused":{"type":"boolean"},
                    "tags":{"type":"array","maxItems":16,"items":{"type":"string","maxLength":64}},
                    "expected_tags":{"type":"array","items":{"type":"string"}},
                    "exploration_enabled":{"type":"boolean"},
                    "exploration_active_limit":{"type":"integer","minimum":0,"maximum":20},
                    "exploration_draft_limit":{"type":["integer","null"],"minimum":0,"maximum":1000}
                })),
        ]);
    }
    json!({"tools":tools})
}
