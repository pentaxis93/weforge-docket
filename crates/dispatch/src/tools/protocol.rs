//! The protocol a harness speaks to a session's tool server: JSON-RPC messages,
//! one per line, over standard input and output. The subset served is what
//! the harnesses send: initialize, the initialized notification, tools/list,
//! tools/call and ping.

use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

/// The protocol versions the server speaks, latest first. The subset served
/// is the same in each.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// A tool as the harness lists it.
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// A tool's answer: accepted text, or every problem found.
pub struct CallResult {
    pub text: String,
    pub is_error: bool,
}

/// What the loop serves: the session's tools, their calls, and the record of
/// every message.
pub trait Handler {
    fn tools(&self) -> Vec<Tool>;
    fn call(&mut self, name: &str, arguments: Value) -> CallResult;
    fn log(&mut self, line: &Value);
}

/// Reads one message per line until the input ends, answering each request
/// and logging every message in both directions, each answer with its
/// outcome and duration.
///
/// # Errors
///
/// Returns the failure to read the input or write an answer.
pub fn serve(
    input: impl BufRead,
    mut output: impl Write,
    handler: &mut impl Handler,
) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let started = Instant::now();
        let (message, reply) = match serde_json::from_str::<Value>(&line) {
            Ok(message) => {
                handler.log(&json!({"direction": "in", "message": message}));
                let reply = answer(&message, handler);
                (message, reply)
            }
            Err(error) => (
                Value::Null,
                Some(error_reply(
                    &Value::Null,
                    -32700,
                    &format!("the line is not JSON: {error}"),
                )),
            ),
        };
        if let Some(reply) = reply {
            handler.log(&answered(&message, &reply, started.elapsed()));
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// The log line of an answer: the reply with the method and tool it
/// answers, its outcome and how long it took.
fn answered(message: &Value, reply: &Value, duration: Duration) -> Value {
    let method = message["method"].as_str();
    let outcome = if reply.get("error").is_some() {
        "error"
    } else if method != Some("tools/call") {
        "answered"
    } else if reply["result"]["isError"] == true {
        "refused"
    } else {
        "accepted"
    };
    let mut line = json!({
        "direction": "out",
        "message": reply,
        "method": method,
        "outcome": outcome,
        "duration_ms": u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
    });
    if method == Some("tools/call") {
        line["tool"] = message["params"]["name"].clone();
    }
    line
}

fn answer(message: &Value, handler: &mut impl Handler) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message["method"].as_str().unwrap_or_default();
    let id = match id {
        Some(id) if !id.is_null() => id,
        _ => return None,
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            // The client's version when the server speaks it, and otherwise
            // the latest the server speaks, for the client to accept or
            // disconnect.
            let asked = params["protocolVersion"].as_str();
            let version = PROTOCOL_VERSIONS
                .iter()
                .find(|version| Some(**version) == asked)
                .unwrap_or(&PROTOCOL_VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "dispatch", "version": env!("CARGO_PKG_VERSION")},
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            let tools: Vec<Value> = handler
                .tools()
                .into_iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": tool.input_schema,
                    })
                })
                .collect();
            json!({"tools": tools})
        }
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default().to_string();
            let arguments = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(arguments) if arguments.is_object() => arguments.clone(),
                Some(_) => {
                    return Some(error_reply(
                        &id,
                        -32602,
                        "the tool's arguments must be a JSON object",
                    ));
                }
            };
            let known = handler.tools().iter().any(|tool| tool.name == name);
            let result = if known {
                handler.call(&name, arguments)
            } else {
                CallResult {
                    text: format!("no tool named {name} in this session"),
                    is_error: true,
                }
            };
            json!({
                "content": [{"type": "text", "text": result.text}],
                "isError": result.is_error,
            })
        }
        other => {
            return Some(error_reply(
                &id,
                -32601,
                &format!("no method named {other}"),
            ));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn error_reply(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::io::Cursor;

    struct Recording {
        lines: Vec<Value>,
    }

    impl Handler for Recording {
        fn tools(&self) -> Vec<Tool> {
            vec![Tool {
                name: "echo".into(),
                description: "Answers with its arguments.".into(),
                input_schema: json!({"type": "object", "additionalProperties": false}),
            }]
        }

        fn call(&mut self, name: &str, arguments: Value) -> CallResult {
            assert_eq!(name, "echo");
            CallResult {
                text: arguments.to_string(),
                is_error: false,
            }
        }

        fn log(&mut self, line: &Value) {
            self.lines.push(line.clone());
        }
    }

    fn run(lines: &[Value]) -> (Vec<Value>, Recording) {
        let input = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let mut handler = Recording { lines: Vec::new() };
        let mut output = Vec::new();
        serve(Cursor::new(input), &mut output, &mut handler).unwrap();
        let replies = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (replies, handler)
    }

    #[test]
    fn the_loop_answers_initialize_list_call_and_ping() {
        let (replies, _) = run(&[
            json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "echo", "arguments": {"a": 1}}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}),
        ]);
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["id"], 0);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(replies[0]["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "dispatch");
        assert_eq!(replies[1]["result"]["tools"][0]["name"], "echo");
        assert_eq!(
            replies[1]["result"]["tools"][0]["inputSchema"]["type"],
            "object"
        );
        assert_eq!(
            replies[1]["result"]["tools"][0]["description"],
            "Answers with its arguments."
        );
        assert_eq!(replies[2]["result"]["content"][0]["type"], "text");
        assert_eq!(replies[2]["result"]["content"][0]["text"], "{\"a\":1}");
        assert_eq!(replies[2]["result"]["isError"], false);
        assert_eq!(replies[3]["result"], json!({}));
        assert!(replies.iter().all(|reply| reply["jsonrpc"] == "2.0"));
    }

    #[test]
    fn initialize_answers_a_supported_version() {
        let initialize = |version: Value| {
            let (replies, _) = run(&[
                json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": version}}),
            ]);
            replies[0]["result"]["protocolVersion"].clone()
        };
        for version in PROTOCOL_VERSIONS {
            assert_eq!(initialize(json!(version)), *version);
        }
        assert_eq!(initialize(json!("2099-01-01")), PROTOCOL_VERSIONS[0]);
        assert_eq!(initialize(json!(7)), PROTOCOL_VERSIONS[0]);
        let (replies, _) = run(&[json!({"jsonrpc": "2.0", "id": 0, "method": "initialize"})]);
        assert_eq!(
            replies[0]["result"]["protocolVersion"],
            PROTOCOL_VERSIONS[0]
        );
    }

    #[test]
    fn notifications_get_no_reply_and_unknown_methods_an_error() {
        let (replies, _) = run(&[
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "method": "foo"}),
            json!({"jsonrpc": "2.0", "id": 1, "method": "bar"}),
        ]);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(replies[0]["error"]["code"], -32601);
    }

    #[test]
    fn bad_arguments_and_bad_json_are_errors_not_panics() {
        let input = format!(
            "{}\n{{\n{}\n",
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "echo", "arguments": []}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
        );
        let mut handler = Recording { lines: Vec::new() };
        let mut output = Vec::new();
        serve(Cursor::new(input), &mut output, &mut handler).unwrap();
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[0]["error"]["code"], -32602);
        assert_eq!(replies[1]["error"]["code"], -32700);
        assert_eq!(replies[1]["id"], Value::Null);
        assert_eq!(replies[2]["result"], json!({}));
    }

    #[test]
    fn an_unknown_tool_is_an_error_result() {
        let (replies, _) = run(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "nope", "arguments": {}}}),
        ]);
        assert_eq!(replies[0]["result"]["isError"], true);
        assert_eq!(
            replies[0]["result"]["content"][0]["text"],
            "no tool named nope in this session"
        );
    }

    #[test]
    fn a_call_without_arguments_passes_an_empty_object() {
        let (replies, _) = run(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "echo"}}),
        ]);
        assert_eq!(replies[0]["result"]["content"][0]["text"], "{}");
    }

    #[test]
    fn every_message_is_logged_in_order() {
        let (_, handler) = run(&[
            json!({"jsonrpc": "2.0", "id": 0, "method": "ping"}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        ]);
        let directions: Vec<&str> = handler
            .lines
            .iter()
            .map(|line| line["direction"].as_str().unwrap())
            .collect();
        assert_eq!(directions, ["in", "out", "in"]);
        assert_eq!(handler.lines[0]["message"]["method"], "ping");
        assert_eq!(handler.lines[1]["message"]["id"], 0);
    }

    #[test]
    fn each_answer_is_logged_with_its_outcome_and_duration() {
        let (_, handler) = run(&[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "echo", "arguments": {}}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "nope", "arguments": {}}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "bar"}),
        ]);
        let answers: Vec<&Value> = handler
            .lines
            .iter()
            .filter(|line| line["direction"] == "out")
            .collect();
        let outcomes: Vec<&str> = answers
            .iter()
            .map(|line| line["outcome"].as_str().unwrap())
            .collect();
        assert_eq!(outcomes, ["accepted", "refused", "error"]);
        assert!(answers.iter().all(|line| line["duration_ms"].is_number()));
        assert_eq!(answers[0]["tool"], "echo");
        assert_eq!(answers[2]["method"], "bar");
    }
}
