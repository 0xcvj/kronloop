pub mod job_add;
pub mod job_delete;
pub mod job_get;
pub mod job_list;
pub mod job_run_now;
pub mod job_toggle;
pub mod job_update;
pub mod reconcile;
pub mod resolve;

use crate::cli::{Cli, Cmd, JobCmd};

pub async fn dispatch(cli: Cli) -> anyhow::Result<()> {
    let rt = crate::runtime::Runtime::bootstrap(cli.data_dir.clone(), cli.agent.clone()).await?;
    let json = cli.json;
    match cli.command {
        Cmd::Job { action } => match action {
            JobCmd::Add(a) => job_add::run(&rt, a, json).await,
            JobCmd::List(a) => job_list::run(&rt, a, json).await,
            JobCmd::Get(a) => job_get::run(&rt, a, json).await,
            JobCmd::Update(a) => job_update::run(&rt, a, json).await,
            JobCmd::Delete(a) => job_delete::run(&rt, a).await,
            JobCmd::Enable(a) => job_toggle::enable(&rt, a).await,
            JobCmd::Disable(a) => job_toggle::disable(&rt, a).await,
            JobCmd::RunNow(a) => job_run_now::run(&rt, a).await,
        },
        Cmd::Reconcile => reconcile::run(&rt, json).await,
    }
}
