//! Rules for user-supplied text crossing the shared workbench boundary.
use regex::Regex;
use std::sync::LazyLock;

use crate::{Error, Result, auth::Roster};

static INVISIBLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[[\p{Cc}\p{Cf}]&&[^\n\t]]").expect("valid Unicode control classes")
});
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"pmi_[A-Za-z0-9_-]{24}|pm[xo]?_[A-Za-z0-9_-]{43}")
        .expect("valid credential pattern")
});

pub(crate) fn reject_secret(roster: &Roster, input: &str) -> Result<()> {
    if CREDENTIAL.is_match(input) || roster.contains_secret(input) {
        Err(Error::Invalid(
            "submitted text contains a ProofMesh credential",
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn clean(roster: &Roster, input: &str) -> Result<String> {
    reject_secret(roster, input)?;
    let text = INVISIBLE.replace_all(input, "");
    reject_secret(roster, &text)?;
    Ok(text.trim().to_owned())
}

pub(crate) fn validate_source(roster: &Roster, input: &str) -> Result<()> {
    reject_secret(roster, input)?;
    if INVISIBLE.is_match(&input.replace("\r\n", "\n")) {
        return Err(Error::Invalid("unexpected control character in source"));
    }
    Ok(())
}

pub(crate) fn fence(input: &str, delimiter: &str) -> String {
    let text = INVISIBLE
        .replace_all(input, "")
        .replace(delimiter, "[delimiter removed]");
    format!("<{delimiter}>\n{text}\n</{delimiter}>")
}

pub(crate) fn one_line(input: &str) -> String {
    INVISIBLE
        .replace_all(input, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
