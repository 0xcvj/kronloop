//! `memory index rebuild --bot <slug>`.
use super::memory_common::{owner_only, print_json, retry_on_busy};
use crate::cli::IndexCmd;
use crate::memory_ops;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, cmd: IndexCmd, json: bool) -> anyhow::Result<()> {
    let IndexCmd::Rebuild(args) = cmd;
    owner_only("rebuilding the memory index")?;
    let bot = memory_ops::layout2_bot(&rt.repo, &args.bot).await?;
    retry_on_busy(|| async {
        let _lock = memory_ops::exclusive(&rt.dirs, &bot.id, "rebuild")?;
        rt.repo.rebuild_memory_index(&rt.dirs, &bot).await
    })
    .await?;
    let n = rt.repo.list_entities(&bot.id, None, true).await?.len();
    if json {
        return print_json(&serde_json::json!({ "entities": n }));
    }
    println!("rebuilt the index of {}: {n} entries", bot.slug);
    Ok(())
}
