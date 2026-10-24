//! The pre-exec gate: `<fd> -- <argv…>`.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::Command;

/// Reads `release\n` from `fd`, then executes the harness in place. Exits 111
/// without running it when the launcher's end closes first or the arguments
/// are malformed, and 127 when the harness cannot be executed.
pub fn gate_main(args: &[OsString]) -> ! {
    let fd = args
        .first()
        .and_then(|value| value.to_str()?.parse::<i32>().ok());
    let (Some(fd), Some(separator)) = (fd, args.get(1)) else {
        refuse("usage: __agent-gate <fd> -- <argv...>")
    };
    if separator != "--" || args.len() < 3 {
        refuse("usage: __agent-gate <fd> -- <argv...>");
    }
    let Some(mut release) = crate::sys::inherited(fd) else {
        std::process::exit(111);
    };
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < 16 && !line.ends_with(b"\n") {
        match release.read(&mut byte) {
            Ok(0) | Err(_) => std::process::exit(111),
            Ok(_) => line.push(byte[0]),
        }
    }
    drop(release);
    if line != b"release\n" {
        std::process::exit(111);
    }
    let error = Command::new(&args[2]).args(&args[3..]).exec();
    eprintln!(
        "agent gate: cannot execute {}: {error}",
        args[2].to_string_lossy()
    );
    std::process::exit(127)
}

fn refuse(message: &str) -> ! {
    eprintln!("agent gate: {message}");
    std::process::exit(111)
}
