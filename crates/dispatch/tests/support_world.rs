//! The integration-test world is itself under test: its configuration loads,
//! its fakes answer from its forge and its agent goes away with it.

mod support;

use serde_json::json;
use std::path::Path;
use std::process::Command;
use support::{DID, OPERATOR_DID, WEFORGE_RID, World, text};

#[test]
fn a_worlds_configuration_loads_and_points_at_the_world() {
    let world = World::new();
    let config = dispatch::config::load(&world.config).unwrap();
    assert_eq!(config.identity.did, DID);
    assert_eq!(config.identity.alias, "dispatch");
    assert_eq!(
        config.identity.ssh_auth_sock,
        Some(world.agent.socket.clone())
    );
    assert_eq!(config.work, world.work);
    assert_eq!(config.ledger.operator_did, OPERATOR_DID);
    assert_eq!(config.ledger.rid, None);
    assert_eq!(config.harnesses.rad_bin, world.bin.join("rad"));
    assert_eq!(config.repositories.len(), 1);
    assert_eq!(config.repositories[0].name, "weforge");
    assert_eq!(config.repositories[0].rid, world.weforge_rid());
    assert_eq!(world.ledger(), world.work.join("ledger"));
}

#[test]
fn a_worlds_timer_hour_is_the_hour_it_was_made_in() {
    let world = World::new();
    let config = dispatch::config::load(&world.config).unwrap();
    let now = time::OffsetDateTime::now_utc();
    let hour = i16::from(config.run.timer_hour_utc);
    let behind = (i16::from(now.hour()) - hour).rem_euclid(24);
    assert!(behind <= 1, "{behind} hours behind");
    assert!(config.run.deadline_hours >= 2);
    let date = world.today();
    assert_eq!(date.len(), 10);
    assert!(
        time::Date::parse(
            &date,
            time::macros::format_description!("[year]-[month]-[day]")
        )
        .is_ok()
    );
}

#[test]
fn config_with_writes_an_edited_copy_and_leaves_the_world_as_it_was() {
    let world = World::new();
    let edited = world.config_with(|table| {
        table["run"]["execution_cap"] = 1.into();
    });
    assert_ne!(edited, world.config);
    assert_eq!(
        dispatch::config::load(&edited).unwrap().run.execution_cap,
        1
    );
    assert_eq!(
        dispatch::config::load(&world.config)
            .unwrap()
            .run
            .execution_cap,
        3
    );
    let again = world.config_with(|_| {});
    assert_ne!(again, edited);
}

#[test]
fn the_private_path_holds_the_fakes_and_the_real_tools_and_nothing_else() {
    let world = World::new();
    let mut names: Vec<String> = std::fs::read_dir(&world.bin)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["claude", "codex", "git", "rad", "ssh-add", "ssh-keygen"]
    );
    let output = Command::new(world.bin.join("rad"))
        .args(["self", "--did"])
        .env_clear()
        .envs(world.fake_env())
        .output()
        .unwrap();
    assert_eq!(text(&output.stdout).trim(), DID);
    assert_eq!(
        world.rad_calls(),
        vec![vec!["self".to_string(), "--did".to_string()]]
    );
}

#[test]
fn a_clone_of_the_weforge_repository_has_its_one_commit_on_main() {
    let world = World::new();
    let clone = world.root().join("clone");
    let output = Command::new(world.bin.join("rad"))
        .args(["clone", WEFORGE_RID])
        .arg(&clone)
        .env_clear()
        .envs(world.fake_env())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let log = Command::new(world.bin.join("git"))
        .args(["log", "--format=%s", "main"])
        .current_dir(&clone)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert_eq!(text(&log.stdout).trim(), "Begin weforge");
    assert_eq!(world.forge.identity().unwrap().did, DID);
}

#[test]
fn the_agent_holds_the_identitys_key_and_stops_with_the_world() {
    let world = World::new();
    let listed = Command::new(world.bin.join("ssh-add"))
        .arg("-L")
        .env_clear()
        .env("SSH_AUTH_SOCK", &world.agent.socket)
        .output()
        .unwrap();
    assert_eq!(
        text(&listed.stdout).trim(),
        world.forge.identity().unwrap().ssh_key
    );
    let pid = world.agent.pid();
    assert!(Path::new(&format!("/proc/{pid}")).exists());
    drop(world);
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}

#[test]
fn a_plan_is_written_for_the_harness_to_read() {
    let world = World::new();
    world.plan(json!({"roles": {}}));
    let written = std::fs::read_to_string(world.state.join("plan.json")).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&written).unwrap(),
        json!({"roles": {}})
    );
}
