use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=DISPATCH_REVISION");
    let revision = std::env::var("DISPATCH_REVISION")
        .ok()
        .filter(|revision| !revision.is_empty())
        .or_else(git_revision)
        .unwrap_or_else(|| "unversioned".into());
    println!("cargo:rustc-env=DISPATCH_REVISION={revision}");
}

fn git_revision() -> Option<String> {
    let revision = git(&["rev-parse", "HEAD"])?;
    if let Some(path) = git(&["rev-parse", "--git-path", "HEAD"]) {
        watch(Path::new(&path), false);
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
        if let Some(path) = git(&["rev-parse", "--git-path", &reference]) {
            watch(Path::new(&path), true);
        }
        if let Some(common) = git(&["rev-parse", "--git-common-dir"]) {
            watch(&Path::new(&common).join("packed-refs"), false);
        }
    }
    Some(revision)
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!value.is_empty()).then_some(value)
}

fn watch(path: &Path, allow_missing: bool) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
    if allow_missing || path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}
