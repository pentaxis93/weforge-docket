//! The ledger's Git against the fake forge: creation with two delegates,
//! signed commits, and publication by rebase that never forces.

mod support;

use dispatch::config::Config;
use dispatch::forge::Rad;
use dispatch::ledger::Ledger;
use dispatch::ledger::git::{LedgerGit, Published};
use dispatch::ledger::readme::readme_text;
use std::fs;
use std::path::Path;
use std::process::Command;
use support::{DID, OPERATOR_DID, World, text};

fn config(world: &World) -> Config {
    dispatch::config::load(&world.config).expect("the world loads")
}

fn rad(world: &World, config: &Config) -> Rad {
    let mut rad = Rad::new(config);
    rad.env.extend(world.fake_env());
    rad
}

/// `rad` with a shell prelude in front, run from the checked-in script so no
/// test writes an executable: a file written while another test thread forks
/// can be busy when executed. The prelude sees the arguments and may stop the
/// call; otherwise it passes to the world's fake.
fn scripted_rad(world: &World, rad: &Rad, prelude: &str) -> Rad {
    let mut env = rad.env.clone();
    env.push(("DISPATCH_TEST_RAD".into(), world.bin.join("rad").into()));
    env.push(("DISPATCH_TEST_PRELUDE".into(), prelude.into()));
    Rad {
        bin: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rad-scripted"),
        rad_home: rad.rad_home.clone(),
        env,
    }
}

/// The ledger of a first run.
fn founded(world: &World) -> (LedgerGit, Ledger, Rad) {
    let config = config(world);
    let rad = rad(world, &config);
    let (git, ledger) = LedgerGit::open_or_create(&config, &rad).expect("the ledger is founded");
    (git, ledger, rad)
}

/// Runs plain Git in `directory`, as someone other than the loop.
fn git(directory: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/var/empty",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Operator")
        .env("GIT_AUTHOR_EMAIL", "operator@example.org")
        .env("GIT_COMMITTER_NAME", "Operator")
        .env("GIT_COMMITTER_EMAIL", "operator@example.org")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        text(&output.stderr)
    );
    text(&output.stdout).trim().to_string()
}

/// A clone of the ledger for the operator, who pushes `files` as one commit.
fn operator_pushes(world: &World, rad: &Rad, rid: &str, files: &[(&str, &str)]) {
    let clone = world.root().join("operator");
    if !clone.exists() {
        rad.clone(rid, &clone)
            .expect("the operator clones the ledger");
    }
    for (path, content) in files {
        let path = clone.join(path);
        fs::create_dir_all(path.parent().expect("a file has a directory"))
            .expect("the directory is made");
        fs::write(path, content).expect("the file is written");
    }
    git(&clone, &["add", "-A"]);
    git(
        &clone,
        &["commit", "--quiet", "-m", "Answer the escalation"],
    );
    git(&clone, &["push", "--quiet", "rad", "main"]);
}

fn remote_head(world: &World, rid: &str) -> String {
    git(&world.forge.git_dir(rid), &["rev-parse", "refs/heads/main"])
}

fn remote_subjects(world: &World, rid: &str) -> Vec<String> {
    git(&world.forge.git_dir(rid), &["log", "--format=%s", "main"])
        .lines()
        .map(str::to_string)
        .collect()
}

const ANSWER: &str = "escalations/esc-x/answer-1.md";

#[test]
fn a_first_run_creates_the_ledger_with_two_delegates() {
    let world = World::new();
    let (git, ledger, _) = founded(&world);
    assert_eq!(ledger.root(), world.ledger());
    let rid = git.rid().unwrap();
    let repository = world.forge.repository(&rid).unwrap();
    assert_eq!(repository.name, "weforge-dispatch-ledger");
    assert_eq!(repository.default_branch, "main");
    assert_eq!(repository.delegates, [DID, OPERATOR_DID]);

    let readme = fs::read_to_string(world.ledger().join("README.md")).unwrap();
    assert_eq!(readme, readme_text("dispatch", ""));
    assert!(world.ledger().join("index.md").is_file());
    assert_eq!(remote_subjects(&world, &rid), ["Found the dispatch ledger"]);
    assert_eq!(remote_head(&world, &rid), git_head(&world));
}

fn git_head(world: &World) -> String {
    git(&world.ledger(), &["rev-parse", "HEAD"])
}

#[test]
fn an_existing_checkout_is_reopened_without_founding_another_ledger() {
    let world = World::new();
    let (first, _, _) = founded(&world);
    let (second, _, _) = founded(&world);
    assert_eq!(first.rid().unwrap(), second.rid().unwrap());
    let inits = world
        .rad_calls()
        .iter()
        .filter(|call| call[0] == "init")
        .count();
    assert_eq!(inits, 1);
}

#[test]
fn a_ledger_rad_could_not_initialize_is_removed_so_the_next_run_founds_it_again() {
    let world = World::new();
    let config = config(&world);
    let healthy = rad(&world, &config);
    let refusing = scripted_rad(
        &world,
        &healthy,
        "[ \"$1\" = init ] && { echo refused; exit 1; }",
    );
    let error = LedgerGit::open_or_create(&config, &refusing)
        .unwrap_err()
        .to_string();
    assert!(error.contains("refused"), "{error}");
    assert!(!world.ledger().exists());

    let (git, _, _) = founded(&world);
    assert!(git.rid().is_ok());
}

#[test]
fn a_run_that_could_not_add_the_operator_is_completed_by_the_next() {
    let world = World::new();
    let config = config(&world);
    let healthy = rad(&world, &config);
    let marker = world.root().join("id-failed");
    let flaky = scripted_rad(
        &world,
        &healthy,
        &format!(
            "[ \"$1\" = id ] && [ ! -e '{marker}' ] && {{ : > '{marker}'; echo refused; exit 1; }}",
            marker = marker.display()
        ),
    );

    let error = LedgerGit::open_or_create(&config, &flaky)
        .unwrap_err()
        .to_string();
    assert!(error.contains("refused"), "{error}");
    let rid = healthy.repository_id(&world.ledger()).unwrap();
    assert_eq!(world.forge.repository(&rid).unwrap().delegates, [DID]);

    let (git, _) = LedgerGit::open_or_create(&config, &flaky).unwrap();
    assert_eq!(git.rid().unwrap(), rid);
    assert_eq!(
        world.forge.repository(&rid).unwrap().delegates,
        [DID, OPERATOR_DID]
    );
    LedgerGit::open_or_create(&config, &flaky).unwrap();
    let updates = world
        .rad_calls()
        .iter()
        .filter(|call| call[0] == "id")
        .count();
    // The refused call never reached the fake; a ledger with both delegates
    // is left alone.
    assert_eq!(updates, 1);
}

#[test]
fn a_configured_rid_is_cloned_when_there_is_no_checkout() {
    let world = World::new();
    let (first, _, _) = founded(&world);
    let rid = first.rid().unwrap();
    let elsewhere = world.root().join("elsewhere");
    let path = world.config_with(|table| {
        table["work"]["path"] = elsewhere.display().to_string().into();
        table["ledger"]
            .as_table_mut()
            .unwrap()
            .insert("rid".into(), rid.clone().into());
    });
    let config = dispatch::config::load(&path).unwrap();
    let (cloned, ledger) = LedgerGit::open_or_create(&config, &rad(&world, &config)).unwrap();
    assert_eq!(ledger.root(), elsewhere.join("ledger"));
    assert_eq!(cloned.rid().unwrap(), rid);
    assert!(elsewhere.join("ledger/README.md").is_file());
    assert_eq!(
        world
            .rad_calls()
            .iter()
            .filter(|call| call[0] == "init")
            .count(),
        1
    );
}

#[test]
fn commits_are_signed_by_the_loops_key() {
    let world = World::new();
    let (git_of_ledger, ledger, _) = founded(&world);
    ledger
        .write_index("# The dispatch ledger\n\nOne run.\n")
        .unwrap();
    let sha = git_of_ledger
        .commit_all("Record the night")
        .unwrap()
        .unwrap();

    let signers = world.root().join("allowed-signers");
    fs::write(
        &signers,
        format!("dispatch@weforge.build {}\n", world.agent.public_key),
    )
    .unwrap();
    let allowed = format!("gpg.ssh.allowedSignersFile={}", signers.display());
    let commits = git(&world.ledger(), &["rev-list", "HEAD"]);
    assert_eq!(commits.lines().count(), 2);
    assert!(commits.starts_with(&sha));
    for commit in commits.lines() {
        let verified = Command::new("git")
            .arg("-C")
            .arg(world.ledger())
            .args(["-c", &allowed, "verify-commit", commit])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        let report = text(&verified.stderr);
        assert!(verified.status.success(), "{commit}: {report}");
        assert!(
            report.contains("Good \"git\" signature for dispatch@weforge.build"),
            "{report}"
        );
    }
    let author = git(&world.ledger(), &["log", "-1", "--format=%an <%ae>"]);
    assert_eq!(author, "Dispatch <dispatch@weforge.build>");
}

#[test]
fn commit_all_with_nothing_changed_commits_nothing() {
    let world = World::new();
    let (git_of_ledger, ledger, _) = founded(&world);
    let before = git_head(&world);
    assert_eq!(git_of_ledger.commit_all("Change nothing").unwrap(), None);
    assert_eq!(git_head(&world), before);

    ledger
        .write_index("# The dispatch ledger\n\nChanged.\n")
        .unwrap();
    let sha = git_of_ledger.commit_all("Change the index").unwrap();
    assert_eq!(sha, Some(git_head(&world)));
    assert_eq!(
        git_of_ledger.commit_all("Change nothing again").unwrap(),
        None
    );
}

#[test]
fn publish_pushes_commits_when_the_remote_has_not_moved() {
    let world = World::new();
    let (git_of_ledger, ledger, _) = founded(&world);
    ledger
        .write_index("# The dispatch ledger\n\nOne run.\n")
        .unwrap();
    let sha = git_of_ledger
        .commit_all("Record the night")
        .unwrap()
        .unwrap();
    let published = git_of_ledger.publish().unwrap();
    assert_eq!(published, Published::Pushed { head: sha.clone() });
    assert_eq!(remote_head(&world, &git_of_ledger.rid().unwrap()), sha);
}

#[test]
fn fast_forward_brings_an_operator_commit_in_and_leaves_other_histories_alone() {
    let world = World::new();
    let (git_of_ledger, ledger, rad) = founded(&world);
    let rid = git_of_ledger.rid().unwrap();
    git_of_ledger.fetch().unwrap();
    assert!(
        !git_of_ledger.fast_forward().unwrap(),
        "nothing to bring in"
    );

    operator_pushes(&world, &rad, &rid, &[(ANSWER, "decision: close\n")]);
    git_of_ledger.fetch().unwrap();
    assert!(git_of_ledger.fast_forward().unwrap());
    assert!(world.ledger().join(ANSWER).is_file());
    assert_eq!(git_head(&world), remote_head(&world, &rid));

    ledger
        .write_index("# The dispatch ledger\n\nAhead.\n")
        .unwrap();
    let ahead = git_of_ledger.commit_all("Record the night").unwrap();
    git_of_ledger.fetch().unwrap();
    assert!(!git_of_ledger.fast_forward().unwrap(), "ahead stays ahead");
    assert_eq!(Some(git_head(&world)), ahead);

    operator_pushes(&world, &rad, &rid, &[("notes.md", "a note\n")]);
    git_of_ledger.fetch().unwrap();
    assert!(
        !git_of_ledger.fast_forward().unwrap(),
        "diverged is left to publish"
    );
    assert_eq!(Some(git_head(&world)), ahead);
}

#[test]
fn publish_pushes_nothing_when_the_remote_already_holds_the_head() {
    let world = World::new();
    let (git_of_ledger, ledger, _) = founded(&world);
    ledger
        .write_index("# The dispatch ledger\n\nOne run.\n")
        .unwrap();
    let sha = git_of_ledger
        .commit_all("Record the night")
        .unwrap()
        .unwrap();
    assert_eq!(
        git_of_ledger.publish().unwrap(),
        Published::Pushed { head: sha.clone() }
    );

    // A push now would fail; publication must not attempt one.
    git(
        &world.ledger(),
        &["config", "remote.rad.pushurl", "/nonexistent/ledger.git"],
    );
    assert_eq!(
        git_of_ledger.publish().unwrap(),
        Published::Pushed { head: sha }
    );
}

#[test]
fn publish_rebases_onto_an_operator_commit_and_pushes_both() {
    let world = World::new();
    let (git_of_ledger, ledger, rad) = founded(&world);
    let rid = git_of_ledger.rid().unwrap();
    operator_pushes(
        &world,
        &rad,
        &rid,
        &[(ANSWER, "decision: close\n\nDone.\n")],
    );

    ledger
        .write_index("# The dispatch ledger\n\nOne run.\n")
        .unwrap();
    let before = git_of_ledger
        .commit_all("Record the night")
        .unwrap()
        .unwrap();
    let Published::Pushed { head } = git_of_ledger.publish().unwrap() else {
        panic!("the publication is not a conflict");
    };

    assert_ne!(head, before, "the commit was rebased");
    assert_eq!(remote_head(&world, &rid), head);
    assert_eq!(
        remote_subjects(&world, &rid),
        [
            "Record the night",
            "Answer the escalation",
            "Found the dispatch ledger"
        ]
    );
    // The works' rebased commit is still signed by the loop's key.
    let signers = world.root().join("allowed-signers");
    fs::write(
        &signers,
        format!("dispatch@weforge.build {}\n", world.agent.public_key),
    )
    .unwrap();
    let verified = Command::new("git")
        .arg("-C")
        .arg(world.ledger())
        .arg("-c")
        .arg(format!("gpg.ssh.allowedSignersFile={}", signers.display()))
        .args(["verify-commit", &head])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(verified.status.success(), "{}", text(&verified.stderr));
    // Both files are in the checkout.
    assert!(world.ledger().join(ANSWER).is_file());
    assert!(
        fs::read_to_string(world.ledger().join("index.md"))
            .unwrap()
            .contains("One run.")
    );
}

#[test]
fn a_conflicting_answer_file_stops_publication_without_force() {
    let world = World::new();
    let (git_of_ledger, ledger, rad) = founded(&world);
    let rid = git_of_ledger.rid().unwrap();
    operator_pushes(
        &world,
        &rad,
        &rid,
        &[(ANSWER, "decision: close\n\nDone.\n")],
    );
    let operators = remote_head(&world, &rid);

    let answer = world.ledger().join(ANSWER);
    fs::create_dir_all(answer.parent().unwrap()).unwrap();
    fs::write(&answer, "decision: routine\n\nGo ahead.\n").unwrap();
    ledger
        .write_index("# The dispatch ledger\n\nOne run.\n")
        .unwrap();
    let works = git_of_ledger
        .commit_all("Record the night")
        .unwrap()
        .unwrap();

    let published = git_of_ledger.publish().unwrap();
    assert_eq!(
        published,
        Published::Conflict {
            paths: vec![ANSWER.to_string()]
        }
    );
    assert_eq!(
        remote_head(&world, &rid),
        operators,
        "the remote did not move"
    );
    // The checkout is as it was: the works' commit on top, nothing half-done.
    assert_eq!(git_head(&world), works);
    assert_eq!(git(&world.ledger(), &["status", "--porcelain"]), "");
    assert!(!world.ledger().join(".git/rebase-merge").exists());
    assert!(!world.ledger().join(".git/rebase-apply").exists());
}

#[test]
fn the_readme_tells_a_reader_how_to_read_answer_and_correct() {
    let readme = readme_text("dispatch", "rad:zWorksFixture");
    assert!(readme.starts_with("# The dispatch ledger\n"));
    assert!(readme.contains("rad:zWorksFixture"));
    assert!(readme.contains("## Reading a briefing"));
    assert!(readme.contains("## Answering an escalation"));
    assert!(readme.contains("`decision:` is required"));
    assert!(readme.contains("`corrections/<date>-<n>.md`"));
    assert!(readme.contains("what the criterion for a routine call should have caught"));
    let unknown = readme_text("dispatch", "");
    assert!(unknown.contains("`weforge-dispatch-works`"));
    assert!(!unknown.contains("()"));
}
