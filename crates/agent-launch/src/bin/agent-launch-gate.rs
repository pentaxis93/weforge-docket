//! A gate program for the crate's own tests; a caller's binary dispatches
//! `__agent-gate` to `agent_launch::gate_main` the same way.

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match args.split_first() {
        Some((command, rest)) if command == agent_launch::GATE_COMMAND => {
            agent_launch::gate_main(rest)
        }
        _ => {
            eprintln!("usage: agent-launch-gate __agent-gate <fd> -- <argv...>");
            std::process::exit(2)
        }
    }
}
