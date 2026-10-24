//! Plays `rad` under its own name; `claude` and `codex` follow with the
//! harness.

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let program = std::path::Path::new(&args[0])
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    let code = match program.as_str() {
        "rad" => dispatch_fakes::rad::main(&args[1..]),
        other => {
            eprintln!("dispatch-fakes: run as rad, not {other}");
            2
        }
    };
    std::process::exit(code);
}
