//! The operator's answer to an escalation, as the file the ledger's answering
//! guide describes: `key: value` header lines up to the first blank line, then
//! prose.

use super::revisit;
use crate::ledger::records::Revisit;

/// What the operator decided, and the prose that came with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub decision: Decision,
    /// The prose after the header, without its surrounding blank space.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Decision {
    /// The issue is routine; the prose is its acceptance.
    Routine,
    /// The issue waits until the condition holds; the prose is the reason.
    Defer(Revisit),
    /// The issue belongs to the repository `destination`, a RID.
    Route { destination: String },
    /// The issue is closed with `reason`, the prose.
    Close { reason: String },
    /// The question no longer needs deciding.
    Withdraw,
}

/// The header keys an answer may carry.
const KEYS: [&str; 3] = ["decision", "revisit", "destination"];

/// Reads an answer file, or says what makes it unreadable.
///
/// # Errors
///
/// Returns the problem, one sentence the briefing can show: a header line
/// that is not `key: value`, a key that is not known or appears twice, no
/// `decision:` line, a decision word that is not known, or a decision that
/// lacks what it needs.
pub fn parse(text: &str) -> Result<Answer, String> {
    let mut lines = text.lines();
    let mut header: Vec<(&str, &str)> = Vec::new();
    for line in lines.by_ref() {
        if line.trim().is_empty() {
            break;
        }
        let (key, value) = line
            .split_once(':')
            .ok_or_else(|| format!("header line \"{}\" is not `key: value`", line.trim()))?;
        let key = key.trim();
        if !KEYS.contains(&key) {
            return Err(format!(
                "header \"{key}\" is not one of {}",
                KEYS.join(", ")
            ));
        }
        if header.iter().any(|(seen, _)| *seen == key) {
            return Err(format!("header \"{key}\" appears twice"));
        }
        header.push((key, value.trim()));
    }
    let prose = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    let value = |key: &str| {
        header
            .iter()
            .find(|(seen, _)| *seen == key)
            .map(|(_, value)| *value)
    };
    let decision = match value("decision").ok_or("no decision line")? {
        "routine" if prose.is_empty() => {
            return Err("routine needs the acceptance as prose after the header".to_string());
        }
        "routine" => Decision::Routine,
        "defer" => {
            let condition = value("revisit").ok_or("defer needs a revisit line")?;
            Decision::Defer(revisit::parse_condition(condition)?)
        }
        "route" => {
            let destination = value("destination").ok_or("route needs a destination line")?;
            if destination.strip_prefix("rad:").is_none_or(str::is_empty) {
                return Err(format!(
                    "destination \"{destination}\" is not a repository RID (rad:…)"
                ));
            }
            Decision::Route {
                destination: destination.to_string(),
            }
        }
        "close" if prose.is_empty() => {
            return Err("close needs the reason as prose after the header".to_string());
        }
        "close" => Decision::Close {
            reason: prose.clone(),
        },
        "withdraw" => Decision::Withdraw,
        other => {
            return Err(format!(
                "decision \"{other}\" is not one of routine, defer, route, close, withdraw"
            ));
        }
    };
    Ok(Answer {
        decision,
        text: prose,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guides_example_reads_as_a_deferral() {
        let answer =
            parse("decision: defer\nrevisit: after 2026-12-01\n\nThe release comes first.\n")
                .unwrap();
        assert!(matches!(
            answer.decision,
            Decision::Defer(Revisit::After { .. })
        ));
        assert_eq!(answer.text, "The release comes first.");
    }

    #[test]
    fn a_header_key_the_guide_does_not_name_is_refused() {
        assert_eq!(
            parse("decision: routine\nrevist: after 2026-12-01\n\nYes.\n").unwrap_err(),
            "header \"revist\" is not one of decision, revisit, destination"
        );
        assert_eq!(
            parse("decision: routine\ndecision: close\n\nYes.\n").unwrap_err(),
            "header \"decision\" appears twice"
        );
    }

    #[test]
    fn a_decision_that_lacks_its_prose_or_a_rid_is_refused() {
        assert!(
            parse("decision: routine\n")
                .unwrap_err()
                .contains("acceptance")
        );
        assert!(
            parse("decision: close\n\n  \n")
                .unwrap_err()
                .contains("reason")
        );
        assert!(
            parse("decision: route\ndestination: github.com/x\n")
                .unwrap_err()
                .contains("not a repository RID")
        );
    }
}
