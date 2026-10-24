//! The harness command a binding runs, and how each harness is told to start
//! the session's tool server.

use crate::catalog::{Binding, Harness};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The file in an attempt directory that tells Claude Code about the
/// session's tool server.
pub const CLAUDE_TOOLS_CONFIG: &str = "mcp.json";

/// The file in an attempt directory where Codex leaves its closing message.
pub const CODEX_LAST_MESSAGE: &str = "last-message.txt";

/// How a harness starts the session's tool server: the dispatch binary
/// serving one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolServer {
    pub command: PathBuf,
    pub args: Vec<String>,
}

impl ToolServer {
    /// `dispatch tools --session <session>`.
    #[must_use]
    pub fn for_session(dispatch: &Path, session: &Path) -> ToolServer {
        ToolServer {
            command: dispatch.to_path_buf(),
            args: vec![
                "tools".into(),
                "--session".into(),
                session.display().to_string(),
            ],
        }
    }

    /// The configuration Claude Code loads from `mcp.json`.
    #[must_use]
    pub fn claude_config(&self) -> serde_json::Value {
        serde_json::json!({
            "mcpServers": {
                "dispatch": {
                    "type": "stdio",
                    "command": self.command.display().to_string(),
                    "args": self.args,
                }
            }
        })
    }

    /// Codex's `-c` overrides; a JSON string or array reads as the same TOML.
    fn codex_overrides(&self) -> Vec<OsString> {
        let command =
            serde_json::to_string(&self.command.display().to_string()).expect("a path serializes");
        let args = serde_json::to_string(&self.args).expect("arguments serialize");
        vec![
            "-c".into(),
            format!("mcp_servers.dispatch.command={command}").into(),
            "-c".into(),
            format!("mcp_servers.dispatch.args={args}").into(),
            "-c".into(),
            "mcp_servers.dispatch.required=true".into(),
        ]
    }
}

/// The harness command for one attempt; the prompt arrives on standard
/// input. The harness starts the session's tool server and refuses to run
/// without it where it can.
#[must_use]
pub fn argv(binding: &Binding, attempt: &Path, tools: &ToolServer) -> Vec<OsString> {
    match binding.harness {
        Harness::Codex => {
            let mut words: Vec<OsString> = vec![
                "codex".into(),
                "exec".into(),
                "--dangerously-bypass-approvals-and-sandbox".into(),
                "--model".into(),
                binding.model.clone().into(),
                "-c".into(),
                format!("model_reasoning_effort=\"{}\"", binding.effort.as_str()).into(),
                "--json".into(),
                "--output-last-message".into(),
                attempt.join(CODEX_LAST_MESSAGE).into_os_string(),
            ];
            words.extend(tools.codex_overrides());
            words
        }
        Harness::Claude => vec![
            "claude".into(),
            "--print".into(),
            "--dangerously-skip-permissions".into(),
            "--model".into(),
            binding.model.clone().into(),
            "--effort".into(),
            binding.effort.as_str().into(),
            "--output-format".into(),
            "stream-json".into(),
            "--verbose".into(),
            "--mcp-config".into(),
            attempt.join(CLAUDE_TOOLS_CONFIG).into_os_string(),
            "--strict-mcp-config".into(),
        ],
    }
}
