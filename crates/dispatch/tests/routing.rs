//! Routing a patch by the diff between two commits of a throwaway repository.

use dispatch::routing::{Routing, Verdict};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Git free of the user's and the system's configuration.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.org",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A repository with one commit, holding `base/seed.txt`.
fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a tempdir");
    git(dir.path(), &["init", "--quiet"]);
    write(dir.path(), "base/seed.txt", b"seed\n");
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "--quiet", "-m", "base"]);
    dir
}

fn write(root: &Path, path: &str, contents: &[u8]) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("the path has a parent"))
        .expect("the directory is created");
    fs::write(path, contents).expect("the file is written");
}

/// Commits `files` on top of the repository's one commit and checks the
/// change against the default routing; returns the verdict.
fn verdict(dir: &tempfile::TempDir, files: &[(&str, Vec<u8>)]) -> Verdict {
    for (path, contents) in files {
        write(dir.path(), path, contents);
    }
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "--quiet", "-m", "change"]);
    let routing = Routing {
        patterns: ["contracts/", "**/Cargo.toml", ".claude/"]
            .map(String::from)
            .to_vec(),
        size_bound: 400,
    };
    routing
        .check(dir.path(), "HEAD~1", "HEAD")
        .expect("the diff is routed")
}

#[test]
fn a_binary_change_under_a_routed_path_hits() {
    let dir = repository();
    let verdict = verdict(&dir, &[("contracts/blob.bin", vec![0, 1, 2, 0, 255])]);
    assert_eq!(
        verdict,
        Verdict::Hit {
            paths: vec!["contracts/blob.bin".to_string()]
        }
    );
}

#[test]
fn a_change_over_the_size_bound_is_too_large() {
    let dir = repository();
    let lines = "line\n".repeat(401);
    let verdict = verdict(&dir, &[("src/big.txt", lines.into_bytes())]);
    assert_eq!(verdict, Verdict::TooLarge { changed_lines: 401 });
}

#[test]
fn a_change_at_the_size_bound_is_clear() {
    let dir = repository();
    let lines = "line\n".repeat(400);
    let verdict = verdict(&dir, &[("src/big.txt", lines.into_bytes())]);
    assert_eq!(verdict, Verdict::Clear { changed_lines: 400 });
}

#[test]
fn a_clear_change_reports_its_size() {
    let dir = repository();
    let verdict = verdict(
        &dir,
        &[
            ("src/a.txt", b"one\ntwo\n".to_vec()),
            ("base/seed.txt", b"other\n".to_vec()),
            ("src/blob.bin", vec![0, 1, 2]),
        ],
    );
    // two added, one added and one removed, a binary file counting none
    assert_eq!(verdict, Verdict::Clear { changed_lines: 4 });
}

#[test]
fn a_hit_wins_over_the_size_and_lists_every_hitting_path_sorted() {
    let dir = repository();
    let lines = "line\n".repeat(500).into_bytes();
    let verdict = verdict(
        &dir,
        &[
            ("src/big.txt", lines),
            ("crates/x/Cargo.toml", b"a\n".to_vec()),
            (".claude/settings.json", b"{}\n".to_vec()),
            ("contracts/z.md", b"z\n".to_vec()),
            ("crates/contracts/x.md", b"not routed\n".to_vec()),
        ],
    );
    assert_eq!(
        verdict,
        Verdict::Hit {
            paths: vec![
                ".claude/settings.json".to_string(),
                "contracts/z.md".to_string(),
                "crates/x/Cargo.toml".to_string(),
            ]
        }
    );
}

#[test]
fn paths_with_spaces_tabs_newlines_and_non_ascii_characters_are_matched_exactly() {
    let dir = repository();
    let verdict = verdict(
        &dir,
        &[
            ("contracts/a b\tc\nd.md", b"x\n".to_vec()),
            ("contracts/caf\u{e9}.md", b"x\n".to_vec()),
            ("src/caf\u{e9} \u{2603}.txt", b"x\n".to_vec()),
        ],
    );
    assert_eq!(
        verdict,
        Verdict::Hit {
            paths: vec![
                "contracts/a b\tc\nd.md".to_string(),
                "contracts/caf\u{e9}.md".to_string(),
            ]
        }
    );
}

#[test]
fn a_revision_git_does_not_know_is_an_error() {
    let dir = repository();
    let routing = Routing {
        patterns: Vec::new(),
        size_bound: 400,
    };
    let error = routing
        .check(dir.path(), "HEAD", "no-such-revision")
        .unwrap_err()
        .to_string();
    assert!(error.contains("no-such-revision"), "{error}");
}
