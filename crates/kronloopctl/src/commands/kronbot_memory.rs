use crate::{cli::KronbotMemory, runtime::Runtime};

pub async fn run(rt: &Runtime, args: KronbotMemory, json: bool) -> anyhow::Result<()> {
    let bot = rt.repo.get_kronbot(&args.slug).await?;
    if let Some(id) = args.revert {
        let target = rt.repo.get_memory_revision(&id).await?;
        if target.kronbot_id != bot.id {
            anyhow::bail!("revision does not belong to this Kronbot");
        }
        let revision = rt.repo.revert_memory(&rt.dirs, &id).await?;
        if json {
            println!("{}", serde_json::to_string(&revision)?);
        } else {
            println!("Restored memory; revert revision {}", revision.id);
        }
    } else if args.revisions {
        let revisions = rt.repo.list_memory_revisions(&bot.id, 1000).await?;
        if json {
            println!("{}", serde_json::to_string(&revisions)?);
        } else {
            for revision in revisions {
                println!(
                    "{}\t{}\t{}{}",
                    revision.id,
                    serde_json::to_string(&revision.source)?.trim_matches('"'),
                    revision.created_at,
                    if revision.over_budget {
                        "\tover budget"
                    } else {
                        ""
                    }
                );
            }
        }
    } else {
        rt.dirs.ensure_kronbot(&bot.id)?;
        print!(
            "{}",
            std::fs::read_to_string(rt.dirs.kronbot_memory_dir(&bot.id).join("MEMORY.md"))?
        );
    }
    Ok(())
}
