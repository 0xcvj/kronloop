//! `memory review`: list, trust a revision, revert one, clear a host.
//! `memory hosts`: the first-seen hosts.
use super::memory_common::{owner_only, print_json, time};
use crate::cli::{MemBot, MemReview};
use crate::memory_ops;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: MemReview, json: bool) -> anyhow::Result<()> {
    if let Some(rev) = &args.revert {
        return super::memory_revisions::revert(rt, &args.bot, rev, json).await;
    }
    if let Some(rev) = &args.trust {
        owner_only("trusting a revision")?;
        let r = memory_ops::trust_revision(&rt.repo, &args.bot, rev, false).await?;
        if json {
            return print_json(&serde_json::to_value(&r)?);
        }
        match r.trust_cleared_at {
            Some(at) => println!(
                "trusted {} ({}); label cleared at {}",
                r.id,
                r.file,
                time(at)
            ),
            None => anyhow::bail!("the label of {} was not cleared", r.id),
        }
        return Ok(());
    }
    if let Some(host) = &args.clear_host {
        owner_only("clearing a host")?;
        let known = memory_ops::clear_host(&rt.repo, &args.bot, host, false).await?;
        if json {
            return print_json(&serde_json::json!({ "host": host, "known": known }));
        }
        if !known {
            anyhow::bail!("{host} is not on the known list after clearing");
        }
        println!("{host} is now a known host");
        return Ok(());
    }
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    let (revisions, proposals) = memory_ops::review_list(&rt.repo, &bot).await?;
    if json {
        return print_json(&serde_json::json!({ "revisions": revisions, "proposals": proposals }));
    }
    for r in &revisions {
        println!("revision\t{}", super::memory_revisions::line(r));
    }
    for p in &proposals {
        println!(
            "proposal\t{}\t{}\t{}",
            p.id,
            p.kind.as_str(),
            time(p.created_at)
        );
    }
    if revisions.is_empty() && proposals.is_empty() {
        println!("nothing to review");
    }
    Ok(())
}

/// `memory hosts --bot B`: one line per first-seen host (host, times seen,
/// file of its first revision).
pub async fn hosts(rt: &Runtime, args: MemBot, json: bool) -> anyhow::Result<()> {
    let hosts = memory_ops::seen_hosts(&rt.repo, &args.bot).await?;
    if json {
        return print_json(&serde_json::to_value(&hosts)?);
    }
    for h in &hosts {
        println!(
            "{}\tseen {}\t{}",
            h.host,
            h.times_seen,
            h.file.as_deref().unwrap_or("-")
        );
    }
    if hosts.is_empty() {
        println!("no first-seen hosts");
    }
    Ok(())
}
