//! Shared by the `kronloopctl` CLI tests: a fake scheduler on PATH.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Fake `systemctl` and `systemd-run` in `<td>/fakebin`: each call is
/// appended to `<td>/systemd.log`; with `FAKE_SYSTEMD_FAIL` set they fail.
/// The binary's PATH is that folder alone (plus links to the few tools the
/// fixtures use: `bash`, `sleep`, `cat`, `sed`), so a real `systemctl` or
/// `systemd-run` can never be found: a test must never install a real unit.
pub fn fake_systemd(td: &TempDir) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = td.path().join("fakebin");
    if bin.is_dir() {
        return bin;
    }
    std::fs::create_dir_all(&bin).unwrap();
    let log = td.path().join("systemd.log");
    for name in ["systemctl", "systemd-run"] {
        let script = format!(
            "#!/bin/sh\necho \"{name} $*\" >> '{}'\nif [ -n \"$FAKE_SYSTEMD_FAIL\" ]; then echo 'fake {name} failure' >&2; exit 1; fi\nexit 0\n",
            log.display()
        );
        let p = bin.join(name);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    for tool in ["bash", "sleep", "cat", "sed"] {
        for dir in ["/usr/bin", "/bin"] {
            let target = Path::new(dir).join(tool);
            if target.exists() {
                std::os::unix::fs::symlink(&target, bin.join(tool)).unwrap();
                break;
            }
        }
    }
    bin
}

/// The environment every CLI test runs with: fake scheduler first and
/// alone on PATH, config and home in the temp folder.
pub fn fake_env(c: &mut assert_cmd::Command, td: &TempDir) {
    let bin = fake_systemd(td);
    c.env("PATH", &bin)
        .env_remove("FAKE_SYSTEMD_FAIL")
        .env("XDG_CONFIG_HOME", td.path().join("config"))
        .env("HOME", td.path().join("home"));
}

/// Every call the fake scheduler got (`systemctl …`, `systemd-run …`).
pub fn systemd_log(td: &TempDir) -> Vec<String> {
    std::fs::read_to_string(td.path().join("systemd.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}
