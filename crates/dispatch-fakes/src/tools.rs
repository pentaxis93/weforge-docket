//! A client for a session's tool server, as a harness would run it: started
//! from the launch line's configuration, spoken to one JSON line at a time.

use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

pub struct Client {
    child: Child,
    reader: BufReader<ChildStdout>,
    writer: ChildStdin,
    next_id: u64,
}

impl Client {
    /// The server a harness's launch line configures, started and
    /// initialized; `None` when the line configures no server.
    pub fn from_argv(program: &str, args: &[String]) -> Result<Option<Client>, String> {
        let Some((command, arguments)) = server_from_argv(program, args)? else {
            return Ok(None);
        };
        let mut child = Command::new(&command)
            .args(&arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("cannot start the tool server {command}: {error}"))?;
        let writer = child.stdin.take().ok_or("the tool server has no stdin")?;
        let reader = BufReader::new(child.stdout.take().ok_or("the tool server has no stdout")?);
        let mut client = Client {
            child,
            reader,
            writer,
            next_id: 0,
        };
        client.request(
            "initialize",
            &json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "dispatch-fakes", "version": "0"}}),
        )?;
        client.notify("notifications/initialized")?;
        Ok(Some(client))
    }

    /// Calls a tool and returns whether it refused, and its text.
    pub fn call(&mut self, name: &str, arguments: &Value) -> Result<(bool, String), String> {
        let result = self.request("tools/call", &json!({"name": name, "arguments": arguments}))?;
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        Ok((result["isError"].as_bool().unwrap_or(false), text))
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.writer, "{message}").map_err(|error| error.to_string())?;
        self.writer.flush().map_err(|error| error.to_string())?;
        let mut line = String::new();
        loop {
            line.clear();
            let read = self
                .reader
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if read == 0 {
                return Err(format!("the tool server closed before answering {method}"));
            }
            let reply: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
            if reply["id"] == json!(id) {
                if let Some(error) = reply.get("error") {
                    return Err(format!("{method}: {error}"));
                }
                return Ok(reply["result"].clone());
            }
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), String> {
        let message = json!({"jsonrpc": "2.0", "method": method});
        writeln!(self.writer, "{message}").map_err(|error| error.to_string())?;
        self.writer.flush().map_err(|error| error.to_string())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The server command and arguments a launch line names, read the way each
/// harness reads its own configuration.
fn server_from_argv(
    program: &str,
    args: &[String],
) -> Result<Option<(String, Vec<String>)>, String> {
    if program == "claude" {
        let Some(position) = args.iter().position(|arg| arg == "--mcp-config") else {
            return Ok(None);
        };
        let file = args.get(position + 1).ok_or("--mcp-config names no file")?;
        let config: Value = serde_json::from_slice(
            &fs::read(Path::new(file)).map_err(|error| format!("{file}: {error}"))?,
        )
        .map_err(|error| format!("{file}: {error}"))?;
        let server = &config["mcpServers"]["dispatch"];
        let command = server["command"]
            .as_str()
            .ok_or("mcp.json names no command")?
            .to_string();
        let arguments = server["args"]
            .as_array()
            .map(|args| {
                args.iter()
                    .filter_map(|arg| arg.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(Some((command, arguments)));
    }
    let mut command = None;
    let mut arguments = Vec::new();
    for pair in args.windows(2) {
        if pair[0] != "-c" {
            continue;
        }
        if let Some(value) = pair[1].strip_prefix("mcp_servers.dispatch.command=") {
            command =
                Some(serde_json::from_str::<String>(value).map_err(|error| error.to_string())?);
        } else if let Some(value) = pair[1].strip_prefix("mcp_servers.dispatch.args=") {
            arguments =
                serde_json::from_str::<Vec<String>>(value).map_err(|error| error.to_string())?;
        }
    }
    Ok(command.map(|command| (command, arguments)))
}
