pub mod ask;
pub mod job_add;
pub mod job_delete;
pub mod job_get;
pub mod job_list;
pub mod job_run_now;
pub mod job_toggle;
pub mod job_update;
pub mod reconcile;
pub mod resolve;
pub mod runs;
pub mod secret;
pub mod secret_adopt;
pub mod secret_env;

pub mod alerts;
pub mod doctor;
pub mod export;
pub mod import;
pub mod setup;
pub mod transfer;
pub mod uninstall;

pub mod kronbot_create;
pub mod kronbot_delete;
pub mod kronbot_job_update;
pub mod kronbot_list;
pub mod kronbot_memory;
pub mod kronbot_settings;
pub mod kronbot_show;
pub mod kronbot_update;

pub mod memory_common;
pub mod memory_config;
pub mod memory_edit;
pub mod memory_health;
pub mod memory_index;
pub mod memory_notes;
pub mod memory_owner;
pub mod memory_proposals;
pub mod memory_quarantine;
pub mod memory_restore;
pub mod memory_review;
pub mod memory_revisions;
pub mod memory_show;
pub mod memory_sleep;
pub mod memory_test;
pub mod memory_upgrade;

use crate::cli::{Cli, Cmd, JobCmd, KronbotCmd, MemoryCmd};

pub async fn dispatch(cli: Cli) -> anyhow::Result<()> {
    let rt = crate::runtime::Runtime::bootstrap(cli.data_dir.clone(), cli.agent.clone()).await?;
    let json = cli.json;
    match cli.command {
        Cmd::Kronbot { cmd } => match cmd {
            KronbotCmd::Memory(args) => kronbot_memory::run(&rt, args, json).await,
            KronbotCmd::List => kronbot_list::run(&rt, json).await,
            KronbotCmd::Show {
                slug,
                identity_revisions,
            } => kronbot_show::run(&rt, &slug, identity_revisions, json).await,
            KronbotCmd::Create(args) => kronbot_create::run(&rt, args, json).await,
            KronbotCmd::Update(args) => kronbot_update::run(&rt, args, json).await,
            KronbotCmd::Delete { slug } => kronbot_delete::run(&rt, &slug, json).await,
        },
        Cmd::Job { action } => match action {
            JobCmd::Add(a) => job_add::run(&rt, a, json).await,
            JobCmd::List(a) => job_list::run(&rt, a, json).await,
            JobCmd::Get(a) => job_get::run(&rt, a, json).await,
            JobCmd::Update(a) if a.kronbot.is_some() => kronbot_job_update::run(&rt, a, json).await,
            JobCmd::Update(a) => job_update::run(&rt, a, json).await,
            JobCmd::Delete(a) => job_delete::run(&rt, a, json).await,
            JobCmd::Enable(a) => job_toggle::enable(&rt, a, json).await,
            JobCmd::Disable(a) => job_toggle::disable(&rt, a, json).await,
            JobCmd::RunNow(a) => {
                no_json(json, "job run-now")?;
                job_run_now::run(&rt, a).await
            }
        },
        Cmd::Memory { cmd } => match cmd {
            MemoryCmd::Show(a) => memory_show::run(&rt, a, json).await,
            MemoryCmd::Related(a) => memory_show::related(&rt, a, json).await,
            MemoryCmd::Edit(a) => memory_edit::run(&rt, a, json).await,
            MemoryCmd::Notes(a) => memory_notes::list(&rt, a, json).await,
            MemoryCmd::Note(a) => memory_notes::add(&rt, a, json).await,
            MemoryCmd::Revisions(a) => memory_revisions::run(&rt, a, json).await,
            MemoryCmd::Review(a) => memory_review::run(&rt, a, json).await,
            MemoryCmd::Hosts(a) => memory_review::hosts(&rt, a, json).await,
            MemoryCmd::Recover(a) => memory_restore::recover(&rt, a, json).await,
            MemoryCmd::Proposals(a) => memory_proposals::run(&rt, a, json).await,
            MemoryCmd::Owner { cmd } => memory_owner::run(&rt, cmd, json).await,
            MemoryCmd::Upgrade(a) => memory_upgrade::upgrade(&rt, a, json).await,
            MemoryCmd::Downgrade(a) => memory_upgrade::downgrade(&rt, a, json).await,
            MemoryCmd::Quarantine(a) => memory_quarantine::quarantine(&rt, a, json).await,
            MemoryCmd::Release(a) => memory_quarantine::release(&rt, a, json).await,
            MemoryCmd::Restore(a) => memory_restore::run(&rt, a, json).await,
            MemoryCmd::Health(a) => memory_health::run(&rt, a, json).await,
            MemoryCmd::Index { cmd } => memory_index::run(&rt, cmd, json).await,
            MemoryCmd::Config(a) => memory_config::run(&rt, a, json).await,
            MemoryCmd::NotifyTest => memory_config::notify_test(&rt, json).await,
            MemoryCmd::Sleep(a) => memory_sleep::sleep(&rt, a, json).await,
            MemoryCmd::Sleeps(a) => memory_sleep::list(&rt, a, json).await,
            MemoryCmd::SleepShow(a) => memory_sleep::show(&rt, a, json).await,
            MemoryCmd::SleepRevert(a) => memory_sleep::revert(&rt, a, json).await,
            MemoryCmd::SleepApply(a) => memory_sleep::apply(&rt, a, json).await,
            MemoryCmd::SleepDiscard(a) => memory_sleep::discard(&rt, a, json).await,
            MemoryCmd::SleepTime(a) => memory_sleep::time_cmd(&rt, a, json).await,
            MemoryCmd::SleepInstall(a) => memory_sleep::install_cmd(&rt, a, json).await,
            MemoryCmd::Test { cmd } => memory_test::run(&rt, cmd, json).await,
        },
        Cmd::Reconcile => reconcile::run(&rt, json).await,
        Cmd::Setup(a) => setup::run(&rt, a, json).await,
        Cmd::Doctor => doctor::run(&rt, json).await,
        Cmd::Uninstall(a) => {
            no_json(json, "uninstall")?;
            uninstall::run(&rt, a).await
        }
        Cmd::Ask { cmd } => ask::run(&rt, cmd, json).await,
        Cmd::Secret { cmd } => secret::run(&rt, cmd, json).await,
        Cmd::Export(a) => {
            no_json(json, "export")?;
            export::run(&rt, a).await
        }
        Cmd::Import(a) => {
            no_json(json, "import")?;
            import::run(&rt, a).await
        }
        Cmd::Runs(a) => runs::run(&rt, a, json).await,
        Cmd::Logs(a) => {
            no_json(json, "logs")?;
            runs::logs(&rt, a).await
        }
        Cmd::Alerts { cmd } => alerts::run(&rt, cmd, json).await,
    }
}

/// The usage error for a command that has no `--json` output (exit 64).
fn no_json(json: bool, command: &str) -> anyhow::Result<()> {
    if json {
        return Err(anyhow::Error::new(crate::exit::UsageError::new(format!(
            "`{command}` has no --json output"
        ))));
    }
    Ok(())
}
