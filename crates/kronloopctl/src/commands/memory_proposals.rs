//! `memory proposals`: list, approve, reject.
use super::memory_common::{owner_only, print_json, retry_on_busy, time};
use crate::cli::MemProposals;
use crate::memory_ops;
use crate::runtime::Runtime;
use kronloop_core::memory::proposals::{Proposal, ProposalState};

pub async fn run(rt: &Runtime, args: MemProposals, json: bool) -> anyhow::Result<()> {
    if let Some(id) = &args.approve {
        owner_only("approving a proposal")?;
        let p = retry_on_busy(|| rt.repo.approve_proposal(&rt.dirs, id, "cli")).await?;
        return decided(&p, json, "approved");
    }
    if let Some(id) = &args.reject {
        owner_only("rejecting a proposal")?;
        let p = rt.repo.reject_proposal(id, "cli").await?;
        return decided(&p, json, "rejected");
    }
    let bot_id = match &args.bot {
        Some(b) => Some(memory_ops::bot(&rt.repo, b).await?.id),
        None => None,
    };
    let list = rt
        .repo
        .list_proposals(bot_id.as_deref(), Some(ProposalState::Proposed))
        .await?;
    if json {
        return print_json(&serde_json::to_value(&list)?);
    }
    for p in &list {
        let files: Vec<&str> = p.base_hashes.keys().map(String::as_str).collect();
        println!(
            "{}\t{}\t{}\t{}",
            p.id,
            p.kind.as_str(),
            time(p.created_at),
            files.join(",")
        );
    }
    Ok(())
}

/// Prints the decision as stored; a superseded approval is a refusal.
fn decided(p: &Proposal, json: bool, wanted: &str) -> anyhow::Result<()> {
    if p.state == ProposalState::Superseded {
        if json {
            print_json(&serde_json::to_value(p)?)?;
        }
        return Err(memory_ops::invalid(
            "proposal",
            format!(
                "proposal {} is superseded: a file changed since it was held; nothing was written",
                p.id
            ),
        )
        .into());
    }
    if json {
        return print_json(&serde_json::to_value(p)?);
    }
    println!("{wanted} proposal {} (state {})", p.id, p.state.as_str());
    Ok(())
}
