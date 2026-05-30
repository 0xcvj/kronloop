use crate::cli::JobList;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: JobList, json: bool) -> anyhow::Result<()> {
    let jobs = rt.repo.list_jobs(false).await?;
    let filtered: Vec<_> = if args.enabled_only {
        jobs.into_iter().filter(|j| j.enabled).collect()
    } else {
        jobs
    };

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
