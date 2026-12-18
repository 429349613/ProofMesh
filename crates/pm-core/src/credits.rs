//! Task-scoped attribution. No global leaderboard or settlement writes.
mod impact;

use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

use crate::{
    Result,
    auth::Actor,
    tasks::{Tasks, validate_task_id},
    text,
};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Attribution {
    pub contributor: String,
    pub model_id: String,
    pub model_family: String,
    pub harness: String,
    pub harness_version: String,
}

pub struct CreditNode {
    pub id: String,
    pub parent: Option<String>,
    pub statement: String,
    pub difficulty: String,
    pub status: String,
    pub contributor: Option<String>,
    pub model_id: String,
    pub model_family: String,
    pub harness: String,
    pub harness_version: String,
}

#[derive(Default, Serialize)]
pub struct Usage {
    pub assisted_handoffs: i64,
    pub useful_replan_triggers: i64,
    pub sessions: i64,
    pub active_seconds: f64,
    pub verify_calls: i64,
    pub research_events: i64,
    pub research_self_reported_tokens: u128,
    pub self_reported_tokens: u128,
}

pub struct Snapshot {
    pub nodes: Vec<CreditNode>,
    pub usage: Vec<(String, Usage)>,
}

#[derive(Default, Serialize)]
pub struct Member {
    pub member: String,
    pub verified_leaves: i64,
    pub accepted_decompositions: i64,
    pub impact_score: f64,
    pub total_score: f64,
    pub share_pct: f64,
    pub active_minutes: f64,
    #[serde(flatten)]
    pub usage: Usage,
}

#[derive(Serialize)]
pub struct Contributor {
    #[serde(flatten)]
    pub identity: Attribution,
    pub verified_leaves: i64,
    pub decompositions: i64,
}

#[derive(Serialize)]
pub struct Credits {
    pub members: Vec<Member>,
    pub primary_model: String,
    pub primary_harness: String,
    pub contributors: Vec<Contributor>,
    pub attribution_markdown: String,
    pub scoring_formula: &'static str,
}

fn canonical(agent: &str) -> &str {
    agent
        .split_once(':')
        .map_or(agent, |(member, _)| member)
        .trim()
}

fn primary(counts: BTreeMap<&str, usize>) -> String {
    counts
        .into_iter()
        .min_by_key(|(name, count)| (std::cmp::Reverse(*count), *name))
        .map_or_else(|| "unknown".to_owned(), |(name, _)| name.into())
}

fn hundredths(n: f64) -> f64 {
    (n * 100.).round_ties_even() / 100.
}

impl Snapshot {
    pub fn report(mut self) -> Result<Credits> {
        let mut people = HashMap::<String, Member>::new();
        for (name, usage) in self.usage {
            people.entry(name).or_default().usage = usage;
        }
        let mut attribution = BTreeMap::<Attribution, (i64, i64)>::new();
        let mut models = BTreeMap::new();
        let mut harnesses = BTreeMap::new();
        self.nodes.retain(|node| node.status != "PRUNED");
        for node in &self.nodes {
            if !matches!(node.status.as_str(), "VERIFIED" | "DECOMPOSED") {
                continue;
            }
            let Some(author) = &node.contributor else {
                continue;
            };
            let member = people.entry(canonical(author).to_owned()).or_default();
            *models.entry(node.model_id.as_str()).or_default() += 1;
            *harnesses.entry(node.harness.as_str()).or_default() += 1;
            let source = Attribution {
                contributor: author.clone(),
                model_id: node.model_id.clone(),
                model_family: node.model_family.clone(),
                harness: node.harness.clone(),
                harness_version: node.harness_version.clone(),
            };
            let counts = attribution.entry(source).or_default();
            if node.status == "VERIFIED" {
                member.verified_leaves += 1;
                counts.0 += 1;
            } else {
                member.accepted_decompositions += 1;
                counts.1 += 1;
            }
        }
        impact::score(&self.nodes, &mut people)?;
        let mut members = Vec::with_capacity(people.len());
        for (name, mut person) in people {
            person.member = name;
            person.impact_score = hundredths(person.impact_score);
            person.total_score = person.impact_score;
            person.usage.active_seconds =
                (10. * person.usage.active_seconds).round_ties_even() / 10.;
            person.active_minutes = hundredths(person.usage.active_seconds / 60.);
            members.push(person);
        }
        members.sort_by(|a, b| {
            b.total_score
                .total_cmp(&a.total_score)
                .then(b.verified_leaves.cmp(&a.verified_leaves))
                .then(b.usage.active_seconds.total_cmp(&a.usage.active_seconds))
                .then(a.member.cmp(&b.member))
        });
        let total = hundredths(members.iter().map(|p| p.total_score).sum());
        let mut lines = vec![String::from("### ProofMesh attribution\n")];
        for person in &mut members {
            if total > 0. {
                person.share_pct = (person.total_score * 1000. / total).round_ties_even() / 10.;
            }
            let name = text::one_line(&person.member);
            lines.push(format!("    {name} | {:.2} pts ({:.1}%) | {} verified leaves, {} decompositions, {} handoffs",
                person.total_score,person.share_pct,person.verified_leaves,person.accepted_decompositions,person.usage.assisted_handoffs));
        }
        if members.is_empty() {
            lines.push("No credited contributions yet.".into());
        }
        let contributors = attribution
            .into_iter()
            .map(
                |(identity, (verified_leaves, decompositions))| Contributor {
                    identity,
                    verified_leaves,
                    decompositions,
                },
            )
            .collect();
        Ok(Credits {
            members,
            contributors,
            primary_model: primary(models),
            primary_harness: primary(harnesses),
            attribution_markdown: lines.join("\n"),
            scoring_formula: "Verified leaves earn 2, 6 or 14 points. Productive ancestors receive 20%, halved per extra level, quartered for the same solver and zero for repeated templates. Time and self-reported tokens are statistics only.",
        })
    }
}

impl Tasks {
    pub async fn credits(&self, actor: &Actor, id: &str) -> Result<Credits> {
        actor.require_participant()?;
        validate_task_id(id)?;
        self.0.credit_snapshot(id).await?.report()
    }
}
