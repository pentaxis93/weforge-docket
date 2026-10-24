use clap::Parser;
use clap::error::ErrorKind;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args
        .get(1)
        .is_some_and(|arg| arg == agent_launch::GATE_COMMAND)
    {
        agent_launch::gate_main(&args[2..]);
    }

    let cli = match dispatch::cli::Cli::try_parse() {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            error.exit()
        }
        Err(error) => {
            let text = error.to_string();
            eprintln!(
                "dispatch: {}",
                text.trim_start_matches("error: ").trim_end()
            );
            return ExitCode::from(2);
        }
    };
    match dispatch::cli::run(&cli) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("dispatch: {error}");
            ExitCode::from(2)
        }
    }
}
