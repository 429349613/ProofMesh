//! Scores are derived from the current tree, independently of time or tokens.
use regex::Regex;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use super::{CreditNode, Member, canonical};
use crate::{Error, Result};

// For split detection only. Treat comments as whitespace. An unbalanced
// delimiter falls back to tokenizing the original statement.
fn without_comments(source: &str) -> Cow<'_, str> {
    if !source.contains("--") && !source.contains("/-") {
        return Cow::Borrowed(source);
    }
    let mut chars = source.chars().peekable();
    let mut out = String::with_capacity(source.len());
    let mut depth = 0usize;
    while let Some(ch) = chars.next() {
        match (ch, chars.peek().copied()) {
            ('/', Some('-')) => {
                depth += 1;
                chars.next();
                out.push(' ');
            }
            ('-', Some('/')) => {
                if depth == 0 {
                    return Cow::Borrowed(source);
                }
                depth -= 1;
                chars.next();
            }
            ('-', Some('-')) if depth == 0 => {
                chars.by_ref().take_while(|&c| c != '\n').for_each(drop);
                out.push(' ');
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    if depth == 0 {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(source)
    }
}

fn template(source: &str) -> String {
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\pL\pN_]+|[^\s\x1c-\x1f\pL\pN_]").unwrap());
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Nd}+$").unwrap());
    let mut signature = String::new();
    for word in TOKEN.find_iter(&without_comments(source)) {
        let token = word.as_str();
        signature.push_str(if NUMBER.is_match(token) { "0" } else { token });
        signature.push(' ');
    }
    signature
}

pub(super) fn score(nodes: &[CreditNode], people: &mut HashMap<String, Member>) -> Result<()> {
    let index: HashMap<_, _> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut siblings: HashMap<&str, Vec<&str>> = HashMap::new();
    for child in nodes {
        if let Some(parent) = child.parent.as_deref().and_then(|id| index.get(id))
            && parent.status == "DECOMPOSED"
            && parent.contributor.is_some()
        {
            siblings
                .entry(&parent.id)
                .or_default()
                .push(&child.statement);
        }
    }
    let repeated: HashSet<_> = siblings
        .into_iter()
        .filter_map(|(id, children)| {
            if children.len() < 2 {
                return None;
            }
            let first = template(children[0]);
            children[1..]
                .iter()
                .all(|s| template(s) == first)
                .then_some(id)
        })
        .collect();

    for leaf in nodes.iter().filter(|node| node.status == "VERIFIED") {
        let Some(solver) = leaf
            .contributor
            .as_deref()
            .map(canonical)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let points = match leaf.difficulty.as_str() {
            "chore" => 2.,
            "normal" => 6.,
            "hard" => 14.,
            _ => return Err(Error::Storage),
        };
        people.entry(solver.into()).or_default().impact_score += points;
        let mut ancestor = leaf.parent.as_deref();
        let mut share = points / 5.;
        let mut seen = HashSet::new();
        while let Some(node) = ancestor.and_then(|id| index.get(id)) {
            if !seen.insert(&node.id) || share == 0.0 {
                break;
            }
            if node.status == "DECOMPOSED"
                && !repeated.contains(node.id.as_str())
                && let Some(author) = node
                    .contributor
                    .as_deref()
                    .map(canonical)
                    .filter(|s| !s.is_empty())
            {
                let credit = if author == solver { share / 4. } else { share };
                people.entry(author.into()).or_default().impact_score += credit;
            }
            share *= 0.5;
            ancestor = node.parent.as_deref();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_templates_ignore_comments_and_only_decimal_literals() {
        assert_eq!(
            template("n ≥ 12 -- first"),
            template("n /- nested /- x -/ -/ ≥ ３")
        );
        assert_ne!(template("n1 ≥ 2"), template("n2 ≥ 2"));
        assert_ne!(template("n ≥ 1"), template("n ≤ 1"));
        assert_eq!(without_comments("n /- unclosed"), "n /- unclosed");
    }
}
