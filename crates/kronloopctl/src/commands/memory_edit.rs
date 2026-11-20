//! `memory edit --set-file`: the owner replaces one knowledge file.
use super::kronbot_settings::read_text;
use super::memory_common::{owner_only, print_json, retry_on_busy};
use crate::cli::MemEdit;
use crate::memory_ops;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: MemEdit, json: bool) -> anyhow::Result<()> {
    owner_only("editing memory as the owner")?;
    let text = read_text(&args.set_file)?;
    let saved = retry_on_busy(|| {
        memory_ops::save_entity(&rt.repo, &rt.dirs, &args.bot, &args.target, &text, false)
    })
    .await?;
    if json {
        return print_json(&serde_json::json!({
            "path": saved.path, "text": saved.text, "revision": saved.revision,
            "flags": saved.report.flags, "held": saved.report.held,
        }));
    }
    match &saved.revision {
        Some(r) => println!(
            "saved {} as the owner; revision {} (author {}, rank {}, trust {})",
            saved.path, r.id, r.author, r.rank, r.source_trust
        ),
        None => println!("{} unchanged; no revision recorded", saved.path),
    }
    Ok(())
}
