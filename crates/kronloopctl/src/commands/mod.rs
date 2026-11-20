pub mod job_add;
pub mod job_delete;
pub mod job_get;
pub mod job_list;
pub mod job_run_now;
pub mod job_toggle;
pub mod job_update;
pub mod reconcile;
pub mod resolve;

pub mod kronbot_create;
pub mod kronbot_delete;
pub mod kronbot_job_update;
pub mod kronbot_list;
pub mod kronbot_memory;
pub mod kronbot_settings;
pub mod kronbot_show;
pub mod kronbot_update;

use crate::cli::{Cli, Cmd, JobCmd, KronbotCmd};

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
            KronbotCmd::Delete { slug } => kronbot_delete::run(&rt, &slug).await,
        },
        Cmd::Job { action } => match action {
            JobCmd::Add(a) => job_add::run(&rt, a, json).await,
            JobCmd::List(a) => job_list::run(&rt, a, json).await,
            JobCmd::Get(a) => job_get::run(&rt, a, json).await,
            JobCmd::Update(a) if a.kronbot.is_some() => kronbot_job_update::run(&rt, a, json).await,
            JobCmd::Update(a) => job_update::run(&rt, a, json).await,
            JobCmd::Delete(a) => job_delete::run(&rt, a).await,
            JobCmd::Enable(a) => job_toggle::enable(&rt, a).await,
            JobCmd::Disable(a) => job_toggle::disable(&rt, a).await,
            JobCmd::RunNow(a) => job_run_now::run(&rt, a).await,
        },
        Cmd::Reconcile => reconcile::run(&rt, json).await,
    }
}
