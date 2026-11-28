use crate::cli::JobList;
use crate::runtime::Runtime;
use kronloop_core::job::JobKind;

pub async fn run(rt: &Runtime, args: JobList, json: bool) -> anyhow::Result<()> {
    let jobs = rt.repo.list_jobs(false).await?;
    let filtered: Vec<_> = jobs
        .into_iter()
        // System jobs (consolidation / due-check) are hidden unless `--all`.
        .filter(|j| args.all || !matches!(j.kind, JobKind::Consolidation | JobKind::DueCheck))
        .filter(|j| !args.enabled_only || j.enabled)
        .collect();

    if json {
        let v: Vec<_> = filtered
            .iter()
            .map(|j| {
                serde_json::json!({
                    "id": j.id,
                    "name": j.name,
                    "cron": j.cron,
                    "enabled": j.enabled,
                    "run_once": j.run_once,
                    "ask_first": j.ask_first,
                    "boxed": j.boxed,
                    "box_folders": j.box_folders,
                })
            })
            .collect();
        println!("{}", serde_json::to_string(&v)?);
    } else {
        for j in &filtered {
            println!(
                "{:<36}  {:<20}  enabled={}  once={}  cron=\"{}\"",
                j.id, j.name, j.enabled, j.run_once, j.cron
            );
        }
    }
    Ok(())
}
