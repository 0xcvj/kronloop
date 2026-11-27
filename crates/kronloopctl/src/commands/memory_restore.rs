//! `memory restore --at <RFC 3339>`.
use super::memory_common::{owner_only, print_json, retry_on_busy};
use crate::cli::MemRestore;
use crate::exit::UsageError;
use crate::memory_ops;
use crate::runtime::Runtime;

/// For `--json`: the instant in UTC, milliseconds (unchanged for machines).
pub fn rfc3339_ms(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| ms.to_string())
}

/// For people: device time with its offset, milliseconds, so the undo line
/// can be pasted back as `--at` exactly.
fn local_ms(ms: i64) -> String {
    kronloop_core::memory::localtime::rfc3339_local_ms(ms).unwrap_or_else(|| ms.to_string())
}

pub async fn run(rt: &Runtime, args: MemRestore, json: bool) -> anyhow::Result<()> {
    owner_only("restoring memory")?;
    let at = chrono::DateTime::parse_from_rfc3339(&args.at)
        .map_err(|e| {
            UsageError::new(format!(
                "--at `{}` is not an RFC 3339 time (e.g. 2026-11-20T09:00:00Z): {e}",
                args.at
            ))
        })?
        .timestamp_millis();
    let bot = memory_ops::layout2_bot(&rt.repo, &args.bot).await?;
    let report = retry_on_busy(|| rt.repo.restore_at(&rt.dirs, &bot, at)).await?;
    if json {
        return print_json(&serde_json::json!({
            "at": rfc3339_ms(report.at),
            "undo_at": report.undo_at.map(rfc3339_ms),
            "report": report,
        }));
    }
    println!(
        "restored {} to {}: {} file(s) written back, {} archived, {} revision(s)",
        bot.slug,
        local_ms(report.at),
        report.restored.len(),
        report.archived.len(),
        report.revisions.len()
    );
    for path in &report.restored {
        println!("restored\t{path}");
    }
    for (live, archived) in &report.archived {
        println!("archived\t{live} -> {archived}");
    }
    if !report.notes_after.is_empty() {
        println!(
            "{} note(s) written after that time are kept",
            report.notes_after.len()
        );
    }
    match report.undo_at {
        Some(undo) => println!(
            "undo: kronloopctl memory restore --bot {} --at {}",
            bot.slug,
            local_ms(undo)
        ),
        None => println!("nothing changed"),
    }
    Ok(())
}

/// `memory recover --bot B`: one more try to put back what a run's commit
/// could not. Fails (exit 2) when a file still cannot be put back.
pub async fn recover(rt: &Runtime, args: crate::cli::MemBot, json: bool) -> anyhow::Result<()> {
    owner_only("retrying a put-back")?;
    let out = memory_ops::recover(&rt.repo, &rt.dirs, &args.bot, false).await?;
    let failing: Vec<&String> = out.iter().flat_map(|r| r.still_failing.iter()).collect();
    if json {
        print_json(&serde_json::to_value(&out)?)?;
    } else {
        for r in &out {
            for file in &r.put_back {
                println!("put back {file} (run {})", r.run_id);
            }
        }
        if out.is_empty() {
            println!("nothing waits to be put back");
        }
    }
    if !failing.is_empty() {
        let names: Vec<&str> = failing.iter().map(|s| s.as_str()).collect();
        anyhow::bail!(
            "put-back failed again for {}; fix its permissions and try again",
            names.join(", ")
        );
    }
    Ok(())
}
