#[test]
fn version_names_the_program_and_its_revision() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dispatch"))
        .arg("--version")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("dispatch 0.1.0 ("), "{text}");
    assert!(text.trim_end().ends_with(')'));
}

#[test]
fn an_unknown_subcommand_exits_2() {
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_dispatch"))
        .arg("frobnicate")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
