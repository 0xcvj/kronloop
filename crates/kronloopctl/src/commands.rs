use crate::cli::{Cli, Cmd, JobCmd};

pub async fn dispatch(cli: Cli) -> anyhow::Result<()> {
    let _ = crate::runtime::Runtime::bootstrap(cli.data_dir.clone(), cli.agent.clone()).await?;
    match cli.command {
        Cmd::Job { action } => match action {
            JobCmd::Add(_)     => anyhow::bail!("not implemented yet"),
            JobCmd::List(_)    => anyhow::bail!("not implemented yet"),
            JobCmd::Get(_)     => anyhow::bail!("not implemented yet"),
            JobCmd::Update(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Delete(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Enable(_)  => anyhow::bail!("not implemented yet"),
            JobCmd::Disable(_) => anyhow::bail!("not implemented yet"),
            JobCmd::RunNow(_)  => anyhow::bail!("not implemented yet"),
        }
    }
}
