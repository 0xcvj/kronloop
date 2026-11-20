//! `memory notes` (list) and `memory note` (add an owner note).
use super::kronbot_settings::read_text;
use super::memory_common::{owner_only, print_json, time};
use crate::cli::{MemNote, MemNotes};
use crate::memory_ops;
use crate::runtime::Runtime;
use kronloop_core::memory::notes::{NewNote, NoteKind, NoteOrigin, NoteState};
use kronloop_core::memory::{Author, Rank, Trust};

pub async fn list(rt: &Runtime, args: MemNotes, json: bool) -> anyhow::Result<()> {
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    let state = if args.pending {
        Some(NoteState::Pending)
    } else if args.conflicts {
        Some(NoteState::Conflict)
    } else if args.quarantined {
        Some(NoteState::Quarantined)
    } else {
        None
    };
    let notes = rt.repo.list_notes(&bot.id, state).await?;
    if json {
        return print_json(&serde_json::to_value(&notes)?);
    }
    for n in notes {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            n.id,
            n.state.as_str(),
            n.kind.as_str(),
            n.rank.as_str(),
            time(n.created_at),
            n.text.replace('\n', " ")
        );
    }
    Ok(())
}

pub async fn add(rt: &Runtime, args: MemNote, json: bool) -> anyhow::Result<()> {
    owner_only("adding an owner note")?;
    let bot = memory_ops::bot(&rt.repo, &args.bot).await?;
    let text = read_text(&args.file)?;
    let text = text.trim_end_matches('\n');
    let note = rt
        .repo
        .add_note(NewNote {
            bot_id: &bot.id,
            kind: NoteKind::Fact,
            text,
            about: None,
            author: Author::Owner,
            rank: Rank::Owner,
            trust: Trust::Owner,
            origin: NoteOrigin::Owner,
            run_id: None,
        })
        .await?;
    // Confirm from the store, not from what was sent.
    let stored = rt
        .repo
        .list_notes(&bot.id, None)
        .await?
        .into_iter()
        .find(|n| n.id == note.id)
        .ok_or_else(|| anyhow::anyhow!("the note was not stored"))?;
    if json {
        return print_json(&serde_json::to_value(&stored)?);
    }
    println!(
        "added note {} (rank {}, {}, {} chars)",
        stored.id,
        stored.rank.as_str(),
        stored.state.as_str(),
        stored.text.chars().count()
    );
    Ok(())
}
