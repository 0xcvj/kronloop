use crate::cli::JobGet;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: JobGet, json: bool) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    if json {
        println!("{}", serde_json::to_string(&j)?);
    } else {
        println!(
            "id:       {}\nname:     {}\ncron:     {}\nenabled:  {}\nrun_once: {}",
            j.id, j.name, j.cron, j.enabled, j.run_once,
        );
    }
    Ok(())
}
