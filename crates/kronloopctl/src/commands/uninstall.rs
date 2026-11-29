//! `kronloopctl uninstall [--delete-data] [--yes]`: removes every Kronloop
//! unit and timer of this user through the scheduler driver (the same
//! `uninstall` call `job delete` and `job disable` use), never by deleting
//! unit files here. Enabled jobs are then switched off like `job disable`
//! does (a normal job update with its audit row), so the database never
//! claims a job is scheduled when it has no unit. The data folder stays
//! unless `--delete-data`, which needs the word `delete` typed on a terminal,
//! or `--yes` without one. Prints how to remove the program itself.
use crate::cli::UninstallArgs;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::audit::job_events;
use kronloop_core::job::JobPatch;
use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

fn usage(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UsageError::new(message))
}

pub async fn run(rt: &Runtime, args: UninstallArgs) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("uninstalling Kronloop")?;
    let tty = std::io::stdin().is_terminal();
    let data = rt.dirs.data.clone();
    if args.delete_data {
        check_deletable(&data)?;
    }

    // Every unit the scheduler has, plus every enabled job (its unit may be
    // one `list` can't read). `uninstall` is a no-op for a job without one.
    let jobs = rt.repo.list_jobs(false).await?;
    let installed = tokio::task::block_in_place(|| rt.scheduler.list())?;
    let mut targets: BTreeMap<String, String> = installed
        .into_iter()
        .map(|e| (e.job_uuid, e.name))
        .collect();
    let enabled: Vec<_> = jobs
        .iter()
        .filter(|j| j.enabled && j.deleted_at.is_none())
        .collect();
    for job in &enabled {
        targets
            .entry(job.id.clone())
            .or_insert_with(|| job.name.clone());
    }

    println!("Kronloop uninstall");
    if targets.is_empty() {
        println!("No Kronloop timers are installed for your user.");
    } else {
        let mut names: Vec<&str> = targets.values().map(String::as_str).collect();
        names.sort_unstable();
        println!(
            "This stops and removes {} Kronloop timer(s) and service(s): {}.",
            targets.len(),
            names.join(", ")
        );
    }
    if !enabled.is_empty() {
        println!(
            "{} enabled job(s) are switched off; their settings and history stay.",
            enabled.len()
        );
    }
    if args.delete_data {
        println!(
            "The data folder {} is DELETED: jobs, prompts, run logs, Kronbots and the secrets file.",
            data.display()
        );
        let names = rt.repo.list_known_secret_names().await?;
        if kronloop_core::secrets::store_kind(&rt.repo).await?
            == kronloop_core::secrets::StoreKind::Keyring
            && !names.is_empty()
        {
            println!(
                "Secrets in the system keyring are not deleted ({}): to remove them, stop now and run `kronloopctl secret delete <NAME> --yes` for each.",
                names.join(", ")
            );
        }
    } else {
        println!("The data folder {} is kept.", data.display());
    }

    if !args.yes {
        if !tty {
            return Err(usage(
                "no terminal to ask on: pass --yes (and --delete-data to delete the data folder too)",
            ));
        }
        if !super::secret::confirm("Uninstall?")? {
            println!("Nothing changed.");
            return Ok(());
        }
    }
    if args.delete_data && tty && !typed_delete()? {
        println!("Nothing changed.");
        return Ok(());
    }

    // 1. The units, through the driver.
    let mut failed: BTreeMap<String, String> = BTreeMap::new();
    for (id, name) in &targets {
        if let Err(e) = tokio::task::block_in_place(|| rt.scheduler.uninstall(id)) {
            failed.insert(id.clone(), format!("{name}: {e:#}"));
        }
    }
    let removed = targets.len() - failed.len();
    if failed.is_empty() {
        if let Err(e) = tokio::task::block_in_place(|| rt.scheduler.remove_shared_units()) {
            failed.insert(String::new(), format!("shared scheduler files: {e:#}"));
        }
    }

    // 2. The database: a job whose unit is gone is switched off, like
    // `job disable`. A job whose unit could not be removed stays enabled.
    let mut switched_off = Vec::new();
    for job in &enabled {
        if failed.contains_key(&job.id) {
            continue;
        }
        let patch = JobPatch {
            enabled: Some(false),
            ..Default::default()
        };
        match rt.repo.update_job(&rt.dirs, &job.id, patch).await {
            Ok(updated) => {
                job_events::emit_job_disable(&*rt.audit_sink, &updated.id, &rt.ctx);
                switched_off.push(updated.name);
            }
            Err(e) => {
                failed.insert(job.id.clone(), format!("{}: switch off: {e}", job.name));
            }
        }
    }

    println!();
    println!("Removed {removed} timer(s) and service(s).");
    switched_off.sort();
    if !switched_off.is_empty() {
        println!(
            "Switched off {} job(s): {}. To schedule one again after reinstalling: kronloopctl job enable <NAME>",
            switched_off.len(),
            switched_off.join(", ")
        );
    }
    if !failed.is_empty() {
        for line in failed.values() {
            eprintln!("could not remove: {line}");
        }
        println!("The data folder {} is kept.", data.display());
        anyhow::bail!(
            "{} item(s) could not be removed; fix the scheduler (systemctl --user status) and run uninstall again",
            failed.len()
        );
    }

    // 3. The data folder.
    if args.delete_data {
        rt.repo.pool.close().await;
        std::fs::remove_dir_all(&data)
            .map_err(|e| anyhow::anyhow!("delete {}: {e}", data.display()))?;
        println!("Deleted the data folder {}.", data.display());
    } else {
        println!("Your data is kept in {}.", data.display());
        println!("To delete it too: rm -rf {}", shell_word(&data));
    }

    // 4. The program itself.
    let exe = std::env::current_exe()?;
    println!("To remove the program: {}", removal_line(&exe));
    Ok(())
}

/// Refuses a data folder that doesn't look like Kronloop's (no database), or
/// one whose deletion would take much more with it.
fn check_deletable(data: &Path) -> anyhow::Result<()> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    if data.parent().is_none() || home.as_deref() == Some(data) {
        return Err(usage(format!(
            "refusing to delete {}: not a Kronloop data folder",
            data.display()
        )));
    }
    if !data.join("kronloop.db").is_file() {
        return Err(usage(format!(
            "refusing to delete {}: it holds no kronloop.db",
            data.display()
        )));
    }
    Ok(())
}

/// The second confirmation for `--delete-data` on a terminal.
fn typed_delete() -> anyhow::Result<bool> {
    eprint!("Type delete to delete the data folder: ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(answer.trim() == "delete")
}

/// A path as one shell word.
fn shell_word(path: &Path) -> String {
    let raw = path.display().to_string();
    if raw
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+~".contains(c))
    {
        raw
    } else {
        format!("'{}'", raw.replace('\'', "'\\''"))
    }
}

/// How to remove the program, from where this binary runs: the package
/// manager for `/usr/bin` (the .deb or .rpm), the app bundle on macOS,
/// otherwise the two files a tarball (or a build) put side by side.
fn removal_line(exe: &Path) -> String {
    let dir = exe.parent().unwrap_or_else(|| Path::new("."));
    if dir == Path::new("/usr/bin") {
        return "sudo apt remove kronloop   (.rpm: sudo dnf remove Kronloop)".into();
    }
    if exe.to_string_lossy().contains(".app/Contents/") {
        return "move Kronloop.app to the Trash".into();
    }
    format!(
        "rm {} {}",
        shell_word(&dir.join("kronloopctl")),
        shell_word(&dir.join("kronloop-run"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_line_follows_the_install() {
        assert_eq!(
            removal_line(Path::new("/usr/bin/kronloopctl")),
            "sudo apt remove kronloop   (.rpm: sudo dnf remove Kronloop)"
        );
        assert_eq!(
            removal_line(Path::new("/home/me/.local/bin/kronloopctl")),
            "rm /home/me/.local/bin/kronloopctl /home/me/.local/bin/kronloop-run"
        );
        assert_eq!(
            removal_line(Path::new("/opt/my tools/kronloopctl")),
            "rm '/opt/my tools/kronloopctl' '/opt/my tools/kronloop-run'"
        );
        assert_eq!(
            removal_line(Path::new(
                "/Applications/Kronloop.app/Contents/MacOS/kronloopctl"
            )),
            "move Kronloop.app to the Trash"
        );
    }

    #[test]
    fn only_a_kronloop_data_folder_is_deletable() {
        let td = tempfile::tempdir().unwrap();
        assert!(check_deletable(td.path()).is_err(), "no database");
        std::fs::write(td.path().join("kronloop.db"), "").unwrap();
        assert!(check_deletable(td.path()).is_ok());
        assert!(check_deletable(Path::new("/")).is_err());
    }
}
