//! What a worker gives each tool. The doc comment on each argument type is
//! the tool's description and the doc comment on each field its argument's.

use crate::ledger::records::Revisit;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// File the triage of one issue in this session's scope. Returns the record's
/// path, or every problem found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileTriage {
    /// The issue's full id, as the session lists it.
    pub issue: String,
    /// The outcome of the triage and what it rests on.
    pub outcome: TriageOutcome,
    /// What you read and found that supports the outcome.
    pub evidence: String,
}

/// The five outcomes of a triage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TriageOutcome {
    /// The issue meets the routine line in full and the loop can carry it to
    /// its merge.
    Routine {
        /// What must hold once the issue is done, stated before implementing.
        acceptance: String,
    },
    /// The issue cannot be acted on without an answer the repository does not
    /// hold.
    Clarify {
        /// The one specific question whose answer the issue waits on.
        question: String,
    },
    /// The change belongs to another repository, or to a loop that owns its
    /// class of change.
    Route {
        /// The repository that owns the change, as a RID such as `rad:z…`, or
        /// a loop as `loop:<name>`.
        destination: String,
        /// The title of the issue to open at the destination.
        title: String,
        /// The description of the issue to open at the destination.
        description: String,
    },
    /// The issue is sound but cannot proceed until a fact about the
    /// repositories holds.
    Defer {
        /// Why the issue cannot proceed now.
        reason: String,
        /// The condition under which the issue is judged again.
        revisit: Revisit,
    },
    /// The issue needs the operator's decision before anything proceeds.
    Escalate {
        /// What must be decided, as one sentence.
        decision: String,
        /// The options you see, one sentence each.
        options: Vec<String>,
    },
}

/// Raise an escalation that is not the triage of one issue, or that concerns a
/// patch. Returns its identifier.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileEscalation {
    /// The issue the decision concerns, when it concerns one in this
    /// session's scope.
    #[serde(default)]
    pub issue: Option<String>,
    /// The full id of the patch the decision concerns, when it concerns one.
    #[serde(default)]
    pub patch: Option<String>,
    /// What must be decided, as one sentence.
    pub decision: String,
    /// The options you see, one sentence each.
    pub options: Vec<String>,
    /// What you read and found that makes this the operator's decision.
    pub evidence: String,
}

/// Report what an implementation or ship launch did for one issue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordOutcome {
    /// The issue's full id, as the session lists it.
    pub issue: String,
    /// What the launch did.
    pub result: WorkResult,
    /// Work you found worth its own issue, which the works opens once.
    #[serde(default)]
    pub follow_ups: Vec<FollowUp>,
}

/// What an implementation or ship launch did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkResult {
    /// An implementation opened or revised a patch for the issue.
    Patch {
        /// The patch's full 40-character id.
        patch: String,
        /// The commit the patch's latest revision points at.
        head: String,
    },
    /// A ship launch reviewed the patch's latest revision.
    Reviewed {
        /// The patch's full 40-character id.
        patch: String,
        /// The id of the revision reviewed.
        revision: String,
        /// The commit the reviewed revision points at.
        head: String,
        /// Whether the review accepted or rejected the revision.
        verdict: ReviewVerdict,
        /// The review's message, as recorded on the revision.
        message: String,
    },
    /// The implementation found the issue is not routine after all.
    NotRoutine {
        /// What puts the issue outside the routine line.
        reason: String,
    },
    /// The launch could not finish its work.
    Failed {
        /// What stopped the work.
        reason: String,
    },
}

/// A review's verdict on a revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    /// The revision is ready to merge.
    Accepted,
    /// The revision needs another change before it merges.
    Rejected,
}

/// Work worth its own issue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FollowUp {
    /// The title of the issue to open.
    pub title: String,
    /// The description of the issue to open.
    pub description: String,
}

/// Make the one closing write to an issue the works has resolved: a comment
/// naming the patch and merged commit, and the state solved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolveIssue {
    /// The issue's full id.
    pub issue: String,
    /// The full id of the merged patch.
    pub patch: String,
    /// The commit the patch was merged as.
    pub commit: String,
}

/// A type's JSON Schema as a value, without the `$schema` line and with every
/// nested type written out in place, so a harness that reads no references
/// still sees the whole shape. The tag property of each variant of a tagged
/// enum carries the variant's description, so every property says what it
/// means.
///
/// # Panics
///
/// Panics if the schema cannot serialize to JSON, which a derived schema
/// always can.
#[must_use]
pub fn schema_for<T: JsonSchema>() -> Value {
    let generator = schemars::generate::SchemaSettings::draft2020_12()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator();
    let mut schema =
        serde_json::to_value(generator.into_root_schema_for::<T>()).expect("a schema serializes");
    if let Some(object) = schema.as_object_mut() {
        object.shift_remove("$schema");
    }
    describe_tags(&mut schema);
    schema
}

/// Gives each variant's tag property, the one whose value is a `const`, the
/// variant's own description when it has none.
fn describe_tags(schema: &mut Value) {
    match schema {
        Value::Object(object) => {
            if let Some(Value::Array(variants)) = object.get_mut("oneOf") {
                for variant in variants.iter_mut() {
                    let Some(description) = variant.get("description").cloned() else {
                        continue;
                    };
                    let Some(Value::Object(properties)) = variant.get_mut("properties") else {
                        continue;
                    };
                    for property in properties.values_mut() {
                        if let Value::Object(property) = property
                            && property.contains_key("const")
                            && !property.contains_key("description")
                        {
                            property.insert("description".to_string(), description.clone());
                        }
                    }
                }
            }
            for value in object.values_mut() {
                describe_tags(value);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(describe_tags),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_schemas() -> [Value; 4] {
        [
            schema_for::<FileTriage>(),
            schema_for::<FileEscalation>(),
            schema_for::<RecordOutcome>(),
            schema_for::<ResolveIssue>(),
        ]
    }

    /// Every object schema anywhere in `schema` that lists properties, with
    /// the path to it.
    fn object_schemas<'a>(
        schema: &'a Value,
        path: &str,
        found: &mut Vec<(String, &'a serde_json::Map<String, Value>)>,
    ) {
        match schema {
            Value::Object(object) => {
                if object.get("properties").is_some_and(Value::is_object) {
                    found.push((path.to_string(), object));
                }
                for (key, value) in object {
                    object_schemas(value, &format!("{path}/{key}"), found);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    object_schemas(item, &format!("{path}/{index}"), found);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn every_tool_schema_describes_itself() {
        for schema in tool_schemas() {
            assert!(
                schema["description"]
                    .as_str()
                    .is_some_and(|d| !d.trim().is_empty()),
                "{schema}"
            );
            assert!(schema.get("$schema").is_none());
        }
    }

    #[test]
    fn every_object_in_a_tool_schema_refuses_unknown_fields() {
        for schema in tool_schemas() {
            assert_eq!(
                schema["additionalProperties"],
                serde_json::json!(false),
                "{schema}"
            );
            let mut objects = Vec::new();
            object_schemas(&schema, "", &mut objects);
            for (path, object) in objects {
                assert_eq!(
                    object.get("additionalProperties"),
                    Some(&Value::Bool(false)),
                    "{path} admits unknown fields in {schema}"
                );
            }
        }
    }

    #[test]
    fn every_property_of_every_tool_schema_has_a_description() {
        for schema in tool_schemas() {
            let mut objects = Vec::new();
            object_schemas(&schema, "", &mut objects);
            assert!(!objects.is_empty());
            for (path, object) in objects {
                for (name, property) in object["properties"].as_object().into_iter().flatten() {
                    assert!(
                        property["description"]
                            .as_str()
                            .is_some_and(|d| !d.trim().is_empty()),
                        "{path}/{name} has no description in {schema}"
                    );
                }
            }
        }
    }

    #[test]
    fn tool_schemas_are_inlined_so_a_harness_needs_no_references() {
        for schema in tool_schemas() {
            let text = schema.to_string();
            assert!(!text.contains("\"$ref\""), "{text}");
            assert!(!text.contains("\"$defs\""), "{text}");
        }
        let triage = schema_for::<FileTriage>();
        let outcomes = triage["properties"]["outcome"]["oneOf"].as_array().unwrap();
        assert_eq!(outcomes.len(), 5);
        let defer = &outcomes[3];
        assert_eq!(defer["properties"]["kind"]["const"], "defer");
        let revisit = defer["properties"]["revisit"]["oneOf"].as_array().unwrap();
        assert_eq!(revisit[0]["properties"]["date"]["type"], "string");
    }

    #[test]
    fn a_tag_property_carries_its_variants_description() {
        let triage = schema_for::<FileTriage>();
        let routine = &triage["properties"]["outcome"]["oneOf"][0];
        assert_eq!(routine["properties"]["kind"]["const"], "routine");
        assert_eq!(
            routine["properties"]["kind"]["description"],
            routine["description"]
        );
    }

    #[test]
    fn a_triage_outcome_reads_with_its_kind_tag() {
        let filed: FileTriage = serde_json::from_value(serde_json::json!({
            "issue": "abc",
            "outcome": {"kind": "defer", "reason": "waits", "revisit": {"type": "after", "date": "2026-12-01"}},
            "evidence": "read it",
        }))
        .unwrap();
        assert!(matches!(filed.outcome, TriageOutcome::Defer { .. }));
        let unknown = serde_json::from_value::<FileTriage>(serde_json::json!({
            "issue": "abc",
            "outcome": {"kind": "routine", "acceptance": "a", "extra": 1},
            "evidence": "e",
        }));
        assert!(unknown.is_err());
    }
}
