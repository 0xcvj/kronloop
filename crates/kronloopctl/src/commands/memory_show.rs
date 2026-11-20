//! `memory show` and `memory related` (read only).
use super::memory_common::print_json;
use crate::cli::{MemRelated, MemShow};
use crate::memory_ops;
use crate::runtime::Runtime;
use serde_json::json;

pub async fn run(rt: &Runtime, args: MemShow, json: bool) -> anyhow::Result<()> {
    if args.context {
        return context(rt, &args.bot, args.job.as_deref(), json).await;
    }
    let bot = memory_ops::layout2_bot(&rt.repo, &args.bot).await?;
    if let Some(target) = args.target {
        let rel = memory_ops::resolve_rel(&rt.repo, &bot, &target).await?;
        let text = std::fs::read_to_string(rt.dirs.kronbot_memory_dir(&bot.id).join(&rel))
            .map_err(|e| anyhow::anyhow!("cannot read `{rel}`: {e}"))?;
        if json {
            let entity = rt
                .repo
                .list_entities(&bot.id, None, true)
                .await?
                .into_iter()
                .find(|e| e.path == rel);
            return print_json(&json!({
                "path": rel, "text": text, "entity": entity.as_ref().map(memory_ops::entity_json),
            }));
        }
        print!("{text}");
        return Ok(());
    }
    let entities = rt.repo.list_entities(&bot.id, None, false).await?;
    if json {
        return print_json(&json!(entities
            .iter()
            .map(memory_ops::entity_json)
            .collect::<Vec<_>>()));
    }
    if args.tree {
        let mut dir = String::new();
        for e in &entities {
            let (d, name) = e.path.rsplit_once('/').unwrap_or(("", e.path.as_str()));
            if d != dir {
                dir = d.to_string();
                if !d.is_empty() {
                    println!("{d}/");
                }
            }
            let indent = if d.is_empty() { "" } else { "  " };
            println!("{indent}{name}\t{}\t{}", e.id, e.title);
        }
        return Ok(());
    }
    for e in &entities {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            e.id,
            e.kind.as_str(),
            e.path,
            e.rank.as_str(),
            e.source_trust.as_str(),
            e.title
        );
    }
    Ok(())
}

async fn context(rt: &Runtime, bot: &str, job: Option<&str>, json: bool) -> anyhow::Result<()> {
    let (bot, ctx) = memory_ops::context_preview(&rt.repo, &rt.dirs, bot, job).await?;
    let budget = rt.repo.memory_settings(&bot.id).await?.budget_chars;
    let rendered = ctx.render();
    if json {
        return print_json(&memory_ops::context_json(&ctx, budget));
    }
    println!("block\tchars/cap");
    for b in &ctx.blocks {
        println!(
            "{}\t{}/{}{}",
            b.name,
            b.text.chars().count(),
            b.cap,
            if b.cut { "\tcut" } else { "" }
        );
    }
    for p in &ctx.primed {
        println!(
            "primed\t{}\treason: {}\t{} chars",
            p.entity_id,
            p.reason.as_str(),
            p.chars
        );
    }
    println!("total\t{}/{} chars", ctx.total_chars, budget);
    if ctx.loaded_external {
        println!("note\texternal content is loaded: the run counts as exposed");
    }
    println!("---");
    print!("{rendered}");
    Ok(())
}

pub async fn related(rt: &Runtime, args: MemRelated, json: bool) -> anyhow::Result<()> {
    let bot = memory_ops::layout2_bot(&rt.repo, &args.bot).await?;
    if rt.repo.get_entity(&bot.id, &args.id).await?.is_none() {
        return Err(memory_ops::invalid("id", format!("no memory entry `{}`", args.id)).into());
    }
    let r = rt.repo.related(&bot.id, &args.id).await?;
    if json {
        return print_json(&memory_ops::related_json(&r));
    }
    println!("{}", r.text);
    Ok(())
}
