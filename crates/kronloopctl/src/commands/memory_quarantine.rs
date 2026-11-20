//! `memory quarantine` and `memory release`.
use super::memory_common::{owner_only, print_json, retry_on_busy, time};
use crate::cli::{MemBot, MemQuarantine};
use crate::memory_ops;
use crate::runtime::{Runtime, SchedulerInstaller};

pub async fn quarantine(rt: &Runtime, args: MemQuarantine, json: bool) -> anyhow::Result<()> {
    owner_only("quarantining a bot")?;
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    let installer = SchedulerInstaller(rt.scheduler.as_ref());
    retry_on_busy(|| {
        rt.repo
            .quarantine(&rt.dirs, &bot.id, &args.reason, args.stop_jobs, &installer)
    })
    .await?;
    let after = rt.repo.get_kronbot(&bot.id).await?;
    if json {
        return print_json(&serde_json::to_value(&after)?);
    }
    match after.quarantined_at {
        Some(at) => println!(
            "{} quarantined at {}{}",
            after.slug,
            time(at),
            if args.stop_jobs {
                "; its jobs are stopped"
            } else {
                ""
            }
        ),
        None => anyhow::bail!("{} is not quarantined", after.slug),
    }
    Ok(())
}

pub async fn release(rt: &Runtime, args: MemBot, json: bool) -> anyhow::Result<()> {
    owner_only("releasing a quarantine")?;
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    rt.repo.release_quarantine(&bot.id, "cli").await?;
    let after = rt.repo.get_kronbot(&bot.id).await?;
    if json {
        return print_json(&serde_json::to_value(&after)?);
    }
    if after.quarantined_at.is_some() {
        anyhow::bail!("{} is still quarantined", after.slug);
    }
    println!("{} released; its strikes are cleared", after.slug);
    Ok(())
}
