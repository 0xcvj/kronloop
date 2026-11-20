//! `memory upgrade [--dismiss-legacy]` and `memory downgrade`.
use super::memory_common::{owner_only, print_json, retry_on_busy};
use crate::cli::{MemBot, MemUpgrade};
use crate::memory_ops;
use crate::runtime::Runtime;

pub async fn upgrade(rt: &Runtime, args: MemUpgrade, json: bool) -> anyhow::Result<()> {
    if args.dismiss_legacy {
        owner_only("dismissing the legacy block")?;
        let bot = memory_ops::layout2_bot(&rt.repo, &args.bot).await?;
        rt.repo.dismiss_legacy_block(&bot.id).await?;
        let on = rt.repo.memory_settings(&bot.id).await?.legacy_block;
        if json {
            return print_json(&serde_json::json!({ "legacy_block": on }));
        }
        if on {
            anyhow::bail!("the legacy block is still on");
        }
        println!(
            "legacy block dismissed for {}; legacy/MEMORY.md is no longer loaded",
            bot.slug
        );
        return Ok(());
    }
    owner_only("upgrading memory")?;
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    let report = retry_on_busy(|| rt.repo.upgrade_to_layout2(&rt.dirs, &bot)).await?;
    let after = rt.repo.get_kronbot(&bot.id).await?;
    if json {
        return print_json(
            &serde_json::json!({ "memory_layout": after.memory_layout, "report": report }),
        );
    }
    println!("upgraded {} to layout {}", after.slug, after.memory_layout);
    if report.playbook_seeded {
        println!("MEMORY.md became playbook.md");
    }
    if report.notes_created > 0 {
        println!("{} pending notes made from MEMORY.md", report.notes_created);
    }
    for step in &report.next_steps {
        println!("next: {step}");
    }
    Ok(())
}

pub async fn downgrade(rt: &Runtime, args: MemBot, json: bool) -> anyhow::Result<()> {
    owner_only("downgrading memory")?;
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    retry_on_busy(|| rt.repo.downgrade_to_layout1(&rt.dirs, &bot)).await?;
    let after = rt.repo.get_kronbot(&bot.id).await?;
    if json {
        return print_json(&serde_json::json!({ "memory_layout": after.memory_layout }));
    }
    println!(
        "downgraded {} to layout {}; MEMORY.md and HISTORY.md are back",
        after.slug, after.memory_layout
    );
    Ok(())
}
