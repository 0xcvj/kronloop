use crate::{cli::KronbotMemory, runtime::Runtime};
use kronloop_core::audit::kronbot_events;

pub async fn run(rt: &Runtime, args: KronbotMemory, json: bool) -> anyhow::Result<()> {
    let bot = rt.repo.get_kronbot(&args.slug).await?;
    if bot.memory_layout == 2 {
        // Layout 2 never goes through the MEMORY.md paths (they would recreate it).
        println!(
            "{} uses layout 2 memory: see `kronloopctl memory show --bot {}` (and `kronloopctl memory --help`)",
            bot.slug, bot.slug
        );
        return Ok(());
    }
    if let Some(id) = args.revert {
        let target = rt.repo.get_memory_revision(&id).await?;
        if target.kronbot_id != bot.id {
            anyhow::bail!("revision does not belong to this Kronbot");
        }
        let revision = rt.repo.revert_memory(&rt.dirs, &id).await?;
        kronbot_events::emit_kronbot_memory_revert(
            &*rt.audit_sink,
            &bot.id,
            &revision.id,
            &id,
            &rt.ctx,
        );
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
                    if revision.over_limit {
                        "\tover budget"
                    } else {
                        ""
                    }
                );
            }
        }
    } else if let Some(path) = args.set_file {
        let content = super::kronbot_settings::read_text(&path)?;
        let revision = rt
            .repo
            .write_memory_manual(&rt.dirs, &bot.id, &content)
            .await?;
        if let Some(r) = &revision {
            kronbot_events::emit_kronbot_memory_set(&*rt.audit_sink, &bot.id, &r.id, &rt.ctx);
        }
        match (json, revision) {
            (true, r) => println!("{}", serde_json::to_string(&r)?),
            (false, Some(r)) => println!("Memory replaced; manual revision {}", r.id),
            (false, None) => println!("Memory unchanged; no revision recorded"),
        }
    } else if args.history {
        print!(
            "{}",
            kronloop_core::kronbot::memory::read_history(&rt.dirs, &bot.id)?
        );
    } else {
        rt.dirs.ensure_kronbot(&bot.id)?;
        print!(
            "{}",
            kronloop_core::kronbot::memory::read_memory(&rt.dirs, &bot.id)?
        );
    }
    Ok(())
}
