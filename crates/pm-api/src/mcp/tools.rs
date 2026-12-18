use crate::{Api, collaboration, notes, tasks::TaskFilter};
use pm_core::{
    auth::Actor,
    collaboration::TimelineQuery,
    creation::CreateTask,
    planner::{Change, Dispatch, Guidance, Release, Review, Routing},
    policy::Policy,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NodeArgs<T> {
    task_id: Option<String>,
    node_id: String,
    #[serde(flatten)]
    body: T,
}

impl<T> NodeArgs<T> {
    async fn apply(
        self,
        api: &Api,
        actor: &Actor,
        change: fn(T) -> Change,
    ) -> pm_core::Result<Value> {
        let result = api
            .planner
            .change(
                actor,
                self.task_id.as_deref(),
                &self.node_id,
                change(self.body),
            )
            .await?;
        Ok(json!(result))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PolicyArgs {
    task_id: String,
    #[serde(flatten)]
    patch: Policy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TimelineArgs {
    task_id: Option<String>,
    #[serde(flatten)]
    query: TimelineQuery,
}

#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum Tool {
    GetTaskCredits {
        task_id: String,
    },
    ListReplanProposals {
        task_id: String,
        status: Option<String>,
    },
    ListExploration(TimelineArgs),
    CreateTask(CreateTask),
    SetNodeGuidance(NodeArgs<Guidance>),
    SetNodeRouting(NodeArgs<Routing>),
    ForceReleaseNode(NodeArgs<Release>),
    ReviewCountCounterexample(NodeArgs<Review>),
    SetNodeDispatch(Dispatch),
    UpdateTaskPolicy(PolicyArgs),
    ListTasks(TaskFilter),
    GetMergedProof {
        task_id: String,
    },
    PostNote {
        task_id: String,
        content: String,
        node_id: Option<String>,
        kind: Option<String>,
    },
    ListNotes {
        task_id: String,
        node_id: Option<String>,
        kind: Option<String>,
        after_note_id: Option<i64>,
        limit: Option<i64>,
    },
}

pub(super) async fn call(api: &Api, actor: &Actor, tool: Tool) -> pm_core::Result<Value> {
    match tool {
        Tool::GetTaskCredits { task_id } => Ok(json!(api.tasks.credits(actor, &task_id).await?)),
        Tool::ListReplanProposals { task_id, status } => {
            collaboration::summaries(api, actor, &task_id, status.as_deref()).await
        }
        Tool::ListExploration(args) => {
            collaboration::feed(api, actor, args.task_id.as_deref(), args.query).await
        }
        Tool::CreateTask(input) => Ok(json!(api.creation.create(actor, input).await?.task)),
        Tool::SetNodeGuidance(args) => args.apply(api, actor, Change::Guidance).await,
        Tool::SetNodeRouting(args) => args.apply(api, actor, Change::Routing).await,
        Tool::ForceReleaseNode(args) => args.apply(api, actor, Change::Release).await,
        Tool::ReviewCountCounterexample(args) => args.apply(api, actor, Change::Review).await,
        Tool::SetNodeDispatch(args) => Ok(json!(api.planner.dispatch(actor, args).await?)),
        Tool::UpdateTaskPolicy(args) => Ok(json!(
            api.planner.policy(actor, &args.task_id, args.patch).await?
        )),
        Tool::ListTasks(filter) => {
            actor.require_planner()?;
            Ok(json!(
                api.tasks
                    .catalogue(actor, filter.managed_only, filter.ready_only)
                    .await?
            ))
        }
        Tool::GetMergedProof { task_id } => Ok(json!(api.tasks.merged(actor, &task_id).await?)),
        Tool::PostNote {
            task_id,
            content,
            node_id,
            kind,
        } => {
            let post = notes::Post {
                content,
                node_id,
                kind,
            };
            let note = notes::publish(api, actor, task_id, post, "proof_idea").await?;
            Ok(json!(note))
        }
        Tool::ListNotes {
            task_id,
            node_id,
            kind,
            after_note_id,
            limit,
        } => {
            let filter = notes::Filter {
                node_id,
                kind,
                since_id: Some(after_note_id.unwrap_or(0)),
                limit: Some(limit.unwrap_or(50)),
            };
            notes::feed(api, actor, task_id, filter).await
        }
    }
}
