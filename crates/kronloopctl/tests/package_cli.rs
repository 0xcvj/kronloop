//! `scripts/package-cli.sh --bin-dir` (no build) and the `install.sh` it
//! puts in the tarball, against fake binaries in a temp folder. Nothing is
//! built, nothing is installed outside the temp folder, and the fake
//! binaries record it if anything runs them.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn tarball_name() -> String {
    format!("kronloop-cli-{}-x86_64-linux", version())
}

/// Fake `kronloopctl` and `kronloop-run` that write `<td>/ran` when run.
fn fake_bins(td: &TempDir) -> PathBuf {
    let bin = td.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in ["kronloopctl", "kronloop-run"] {
        let p = bin.join(name);
        std::fs::write(
            &p,
            format!(
                "#!/bin/sh\necho {name} >> '{}'\n",
                td.path().join("ran").display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

fn package(td: &TempDir) -> PathBuf {
    let dist = td.path().join("dist");
    let out = Command::new("bash")
        .arg(repo().join("scripts/package-cli.sh"))
        .arg("--bin-dir")
        .arg(fake_bins(td))
        .arg("--out")
        .arg(&dist)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    dist
}

fn unpack(td: &TempDir, dist: &Path) -> PathBuf {
    let into = td.path().join("unpacked");
    std::fs::create_dir_all(&into).unwrap();
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(dist.join(format!("{}.tar.gz", tarball_name())))
        .arg("-C")
        .arg(&into)
        .status()
        .unwrap();
    assert!(status.success());
    into.join(tarball_name())
}

fn install(pkg: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::new("sh")
        .arg(pkg.join("install.sh"))
        .args(args)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("USER", "tester")
        .output()
        .unwrap()
}

#[test]
fn tarball_holds_both_binaries_install_sh_and_readme_with_a_checksum() {
    let td = tempfile::tempdir().unwrap();
    let dist = package(&td);
    let list = Command::new("tar")
        .arg("-tzf")
        .arg(dist.join(format!("{}.tar.gz", tarball_name())))
        .output()
        .unwrap();
    let mut entries: Vec<String> = String::from_utf8_lossy(&list.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    entries.sort();
    let n = tarball_name();
    assert_eq!(
        entries,
        [
            format!("{n}/"),
            format!("{n}/README.txt"),
            format!("{n}/install.sh"),
            format!("{n}/kronloop-run"),
            format!("{n}/kronloopctl"),
        ]
    );

    // Packaging again replaces the line instead of adding one.
    package(&td);
    let sums = std::fs::read_to_string(dist.join("SHA256SUMS")).unwrap();
    let lines: Vec<&str> = sums.lines().collect();
    assert_eq!(lines.len(), 1, "{sums}");
    assert!(lines[0].ends_with(&format!("  {n}.tar.gz")), "{sums}");
    let check = Command::new("sha256sum")
        .args(["-c", "SHA256SUMS"])
        .current_dir(&dist)
        .status()
        .unwrap();
    assert!(check.success());
    assert!(!td.path().join("ran").exists(), "packaging ran a binary");
}

#[test]
fn install_sh_puts_both_binaries_side_by_side_and_runs_nothing() {
    let td = tempfile::tempdir().unwrap();
    let pkg = unpack(&td, &package(&td));
    let home = td.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    // Default: ~/.local/bin.
    let out = install(&pkg, &home, &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let bin = home.join(".local/bin");
    for name in ["kronloopctl", "kronloop-run"] {
        let mode = std::fs::metadata(bin.join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755, "{name}");
    }
    for needle in [
        &format!(
            "Installed kronloopctl and kronloop-run in {}",
            bin.display()
        ),
        "is not on your PATH",
        "kronloopctl setup",
        "sudo loginctl enable-linger tester",
        "kronloopctl doctor",
    ] {
        assert!(text.contains(needle), "missing `{needle}` in:\n{text}");
    }

    // --prefix DIR: DIR/bin; a second install over it is an upgrade.
    let prefix = td.path().join("usr-local");
    for _ in 0..2 {
        let out = install(&pkg, &home, &["--prefix", prefix.to_str().unwrap()]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mut files: Vec<String> = std::fs::read_dir(prefix.join("bin"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, ["kronloop-run", "kronloopctl"], "no temp files left");

    assert!(
        !td.path().join("ran").exists(),
        "install.sh ran a binary: {}",
        std::fs::read_to_string(td.path().join("ran")).unwrap_or_default()
    );
}

#[test]
fn install_sh_refuses_unknown_options() {
    let td = tempfile::tempdir().unwrap();
    let pkg = unpack(&td, &package(&td));
    let out = install(&pkg, td.path(), &["--frobnicate"]);
    assert_eq!(out.status.code(), Some(64));
    let out = install(&pkg, td.path(), &["--prefix"]);
    assert_eq!(out.status.code(), Some(64));
}
