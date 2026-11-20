//! `memory revisions` (list) and `memory revisions revert <rev>`.
use super::memory_common::{owner_only, print_json, retry_on_busy, time};
use crate::cli::{MemRevisions, RevisionsAction};
use crate::memory_ops;
use crate::runtime::Runtime;
use kronloop_core::kronbot::memory::Revision;

pub fn line(r: &Revision) -> String {
    let source = serde_json::to_value(r.source)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let mut out = format!(
        "{}\t{}\t{}\t{}\t{}\t{}",
        r.id,
        source,
        r.file,
        r.author,
        r.source_trust,
        time(r.created_at)
    );
    if !r.suspect.is_empty() {
        out.push_str(&format!("\tsuspect: {}", r.suspect.join(",")));
    }
    if r.r#override {
        out.push_str("\toverride");
    }
    if r.over_limit {
        out.push_str("\tover limit");
    }
    if r.trust_cleared_at.is_some() {
        out.push_str("\ttrusted");
    }
    out
}

pub async fn revert(rt: &Runtime, bot: &str, rev: &str, json: bool) -> anyhow::Result<()> {
    owner_only("reverting memory")?;
    let r = retry_on_busy(|| memory_ops::revert_revision(&rt.repo, &rt.dirs, bot, rev, false))
        .await?;
    if json {
        return print_json(&serde_json::to_value(&r)?);
    }
    println!("reverted {}: {} restored; revision {}", rev, r.file, r.id);
    Ok(())
}

pub async fn run(rt: &Runtime, args: MemRevisions, json: bool) -> anyhow::Result<()> {
    if let Some(RevisionsAction::Revert { rev }) = &args.action {
        return revert(rt, &args.bot, rev, json).await;
    }
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    let revisions: Vec<Revision> = rt
        .repo
        .list_memory_revisions(&bot.id, 1000)
        .await?
        .into_iter()
        .filter(|r| !args.overrides || r.r#override)
        .collect();
    if json {
        return print_json(&serde_json::to_value(&revisions)?);
    }
    for r in &revisions {
        println!("{}", line(r));
    }
    Ok(())
}
