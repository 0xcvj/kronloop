//! Direct checks of the fake-claude / fake-codex fixtures, so the
//! runner tests that drive them can rely on their env contract.
#![cfg(unix)]

#[cfg(feature = "codex")]
use std::io::Write as _;
use std::process::{Command, Stdio};

fn fixture(name: &str) -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.push("tests");
    p.push("fixtures");
    p.push(format!("fake-{name}"));
    p.push(format!("fake-{name}.sh"));
    p
}

#[cfg(feature = "codex")]
fn read_argv(path: &std::path::Path) -> Vec<String> {
    std::fs::read(path)
        .unwrap()
        .split(|b| *b == 0)
        .filter(|b| !b.is_empty())
        .map(|b| String::from_utf8(b.to_vec()).unwrap())
        .collect()
}

#[cfg(feature = "codex")]
fn check_stdin_argv_exit(name: &str) {
    let prefix = format!("FAKE_{}_", name.to_uppercase());
    let tmp = tempfile::tempdir().unwrap();
    let argv_sink = tmp.path().join("argv");
    let stdin_sink = tmp.path().join("stdin");
    let mut child = Command::new(fixture(name))
        .args(["exec", "--flag", "two words"])
        .env(format!("{prefix}ARGV_SINK"), &argv_sink)
        .env(format!("{prefix}STDIN_SINK"), &stdin_sink)
        .env(format!("{prefix}EXIT"), "7")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"memory context\nline two\n")
        .unwrap();
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(7), "{name}: exit code control");
    assert_eq!(
        read_argv(&argv_sink),
        ["exec", "--flag", "two words"],
        "{name}: argv"
    );
    assert_eq!(
        std::fs::read_to_string(&stdin_sink).unwrap(),
        "memory context\nline two\n",
        "{name}: stdin sink"
    );

    // A null stdin must not hang and leaves an empty sink.
    let empty_sink = tmp.path().join("stdin-empty");
    let started = std::time::Instant::now();
    let status = Command::new(fixture(name))
        .env(format!("{prefix}STDIN_SINK"), &empty_sink)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{name}: default exit 0");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    assert_eq!(std::fs::read_to_string(&empty_sink).unwrap(), "");
}

#[cfg(feature = "codex")]
#[test]
fn fake_codex_records_argv_stdin_and_exit() {
    check_stdin_argv_exit("codex");
}

#[test]
fn script_hook_runs_in_fixture_cwd_and_env_on_all_three() {
    let names: &[&str] = &[
        "claude",
        #[cfg(feature = "codex")]
        "codex",
    ];
    for &name in names {
        let prefix = format!("FAKE_{}_", name.to_uppercase());
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("edit.sh");
        std::fs::write(
            &script,
            "printf 'fact one\\n' >> a.md\nprintf '%s\\n' \"$HOOK_VALUE\" > b.md\n",
        )
        .unwrap();
        let status = Command::new(fixture(name))
            .current_dir(tmp.path())
            .env(format!("{prefix}SCRIPT"), &script)
            .env("HOOK_VALUE", "from env")
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{name}: script hook exit");
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("a.md")).unwrap(),
            "fact one\n",
            "{name}: first file"
        );
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("b.md")).unwrap(),
            "from env\n",
            "{name}: second file"
        );

        // A failing script fails the fake run.
        std::fs::write(&script, "false\n").unwrap();
        let status = Command::new(fixture(name))
            .current_dir(tmp.path())
            .env(format!("{prefix}SCRIPT"), &script)
            .stdin(Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success(), "{name}: failing script");
    }
}
