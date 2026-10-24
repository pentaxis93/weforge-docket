//! The `dispatch` commands.

use crate::error::{Error, Result};
use crate::tools;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "dispatch",
    about = "The works of WeForge's nightly issue loop",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("DISPATCH_REVISION"), ")")
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run or resume the night's cycle.
    Run {
        #[arg(long)]
        config: PathBuf,
        /// The day to run, as `YYYY-MM-DD`; defaults to today in UTC.
        #[arg(long)]
        date: Option<String>,
    },
    /// Serve a worker's tools over stdio for one session.
    Tools {
        #[arg(long)]
        session: PathBuf,
    },
    /// Render the morning briefing for a day.
    Brief {
        #[arg(long)]
        config: PathBuf,
        /// The day to brief, as `YYYY-MM-DD`.
        #[arg(long)]
        date: String,
    },
    /// Print the ledger's state.
    Inspect {
        #[arg(long)]
        config: PathBuf,
    },
}

/// Runs a parsed command and returns its exit code.
///
/// # Errors
///
/// Returns the command's failure, which `main` reports with exit code 2.
pub fn run(cli: &Cli) -> Result<u8> {
    match &cli.command {
        Command::Tools { session } => {
            tools::Server::open(session)?.serve_stdio()?;
            Ok(0)
        }
        Command::Run { .. } | Command::Brief { .. } | Command::Inspect { .. } => {
            Err(Error::new("not yet"))
        }
    }
}
