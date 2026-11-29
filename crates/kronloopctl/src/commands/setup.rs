//! `kronloopctl setup`: the first command on a desktop or a server. Picks the
//! secret store (only on the user's answer, or `--secrets X --yes` without a
//! terminal), explains the Claude login for unattended runs, then runs
//! `doctor`. Running it again is safe: it shows the store in use and asks
//! before changing it.
use super::{doctor, secret};
use crate::cli::SetupArgs;
use crate::exit::UsageError;
use crate::runtime::Runtime;
use kronloop_core::secrets::{self, StoreKind};
use std::io::{BufRead, IsTerminal, Write};
use std::time::Duration;

fn usage(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(UsageError::new(message))
}

pub async fn run(rt: &Runtime, args: SetupArgs, json: bool) -> anyhow::Result<()> {
    if json {
        return Err(usage(
            "setup has no --json output; use `kronloopctl doctor --json`",
        ));
    }
    crate::memory_ops::refuse_here("running setup")?;
    let tty = std::io::stdin().is_terminal();

    println!("Kronloop setup");
    println!(
        "This checks where your job secrets are kept, Claude Code, the scheduler and your jobs."
    );
    println!("It changes nothing without asking you.");
    if running_as_root() {
        println!();
        println!(
            "Note: you are running setup as root. Jobs run as your own user, so run it as that user, without sudo."
        );
    }

    // 1. The secret store.
    let current = secrets::store_kind(&rt.repo).await?;
    let names = rt.repo.list_known_secret_names().await?;
    let (recommended, why) = recommend(rt).await;
    println!();
    println!("Where should Kronloop keep job secrets?");
    println!("  keyring  The system keyring. For a desktop: it unlocks when you log in.");
    println!("           Jobs that need a secret wait while it is locked.");
    println!("  file     A secrets file in the data folder, for servers nobody logs into.");
    println!("           Mode 0600: only your user can read it, like a Docker .env file.");
    println!(
        "The file belongs to your user, not root: jobs run as you, so they can read it."
    );
    println!();
    println!("In use now: {}", secret::describe(current, rt));
    println!("Recommended here: {} ({why})", recommended.as_str());

    let choice = match args.secrets.as_deref() {
        Some(value) => StoreKind::parse(value)?,
        None if tty => ask_store(current, recommended)?,
        None => {
            return Err(usage(
                "no terminal to ask on: pass --secrets keyring|file (and --yes to change the store)",
            ))
        }
    };
    choice.check_supported()?;
    if choice == current {
        println!("Keeping the {}.", secret::describe(current, rt));
    } else {
        let move_secrets = args.move_secrets
            || (!names.is_empty()
                && tty
                && !args.yes
                && secret::confirm(&format!(
                    "Copy your {} secret(s) ({}) to the new store?",
                    names.len(),
                    names.join(", ")
                ))?);
        secret::switch(rt, choice, move_secrets, args.yes, false).await?;
    }

    // 2. The Claude login for unattended runs (E4).
    println!();
    println!("Claude login for unattended runs");
    println!(
        "  Jobs use your Claude Code login. It can end, and using Claude Code doesn't extend it."
    );
    println!("  To keep jobs running, give them a token of their own:");
    println!("    1. claude setup-token");
    println!(
        "    2. kronloopctl secret set {}   (paste the token)",
        doctor::TOKEN_SECRET
    );
    println!(
        "    3. kronloopctl job update <JOB> --secrets {}   (list the job's other secrets too)",
        doctor::TOKEN_SECRET
    );
    println!("  Don't give a job ANTHROPIC_API_KEY: its runs then bill your API account, not your subscription.");

    // 3. Doctor, then the next steps.
    println!();
    println!("Checking (kronloopctl doctor):");
    let checks = doctor::collect(rt).await?;
    doctor::print_text(&checks);

    let mut missing: Vec<&str> = checks
        .iter()
        .filter(|c| c.check == "job_secret")
        .filter_map(|c| c.fix.as_deref())
        .collect();
    missing.sort_unstable();
    missing.dedup();
    println!();
    println!("Next steps:");
    for fix in missing {
        println!("  {fix}");
    }
    println!("  Moving jobs from another machine: kronloopctl import <FILE>");
    println!("  Check again any time: kronloopctl doctor");
    doctor::exit_for(&checks)
}

/// `file` on Linux when no unlocked keyring can be reached, else `keyring`.
async fn recommend(rt: &Runtime) -> (StoreKind, &'static str) {
    if !cfg!(target_os = "linux") {
        return (StoreKind::Keyring, "the system keychain unlocks when you log in");
    }
    let dirs = rt.dirs.clone();
    let probe = tokio::task::spawn_blocking(move || {
        let backend = secrets::open_store(StoreKind::Keyring, &dirs).ok()?;
        Some(match backend.get("__kronloop_setup_probe") {
            Ok(_) => true,
            Err(e) => !e.is_backend_unavailable(),
        })
    });
    match tokio::time::timeout(Duration::from_secs(3), probe).await {
        Ok(Ok(Some(true))) => (StoreKind::Keyring, "an unlocked keyring answered"),
        _ => (StoreKind::File, "no unlocked keyring answered"),
    }
}

/// Asks for the store on a terminal; Enter keeps the recommendation.
fn ask_store(current: StoreKind, recommended: StoreKind) -> anyhow::Result<StoreKind> {
    loop {
        eprint!(
            "Store to use [keyring/file] (Enter = {}, now {}): ",
            recommended.as_str(),
            current.as_str()
        );
        std::io::stderr().flush()?;
        let mut answer = String::new();
        if std::io::stdin().lock().read_line(&mut answer)? == 0 {
            return Err(usage("no answer: pass --secrets keyring|file"));
        }
        match answer.trim() {
            "" => return Ok(recommended),
            value => match StoreKind::parse(value) {
                Ok(kind) => return Ok(kind),
                Err(_) => eprintln!("Type keyring or file."),
            },
        }
    }
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(unix))]
fn running_as_root() -> bool {
    false
}
