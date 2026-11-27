//! `memory sleep | sleeps | sleep-show | sleep-revert | sleep-apply |
//! sleep-discard | sleep-time | sleep-install` (plan Task 22). The steps live in
//! `memory_ops`, shared with the desktop.
use super::memory_common::{owner_only, print_json, retry_on_busy, time};
use crate::cli::{MemBot, MemSleep, MemSleepId, MemSleepTime, MemSleeps};
use crate::memory_ops::{self, Audit};
use crate::runtime::{Runtime, SchedulerInstaller};
use kronloop_core::memory::sleep::Consolidation;
use kronloop_scheduler::{DriverKind, RealCommandRunner};

fn audit(rt: &Runtime) -> Audit<'_> {
    Audit {
        sink: &*rt.audit_sink,
        ctx: &rt.ctx,
    }
}

pub async fn sleep(rt: &Runtime, args: MemSleep, json: bool) -> anyhow::Result<()> {
    if args.dry_run {
        let work = memory_ops::sleep_dry_run(&rt.repo, &rt.dirs, &args.bot).await?;
        if json {
            return print_json(&work);
        }
        println!("dry run: nothing was started or changed");
        let list = |key: &str| -> Vec<String> {
            work[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|v| match v {
                            serde_json::Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        for n in work["pending_notes"].as_array().into_iter().flatten() {
            println!(
                "note\t{}\t{}",
                n["id"].as_str().unwrap_or(""),
                n["text"].as_str().unwrap_or("")
            );
        }
        for c in work["candidates"].as_array().into_iter().flatten() {
            println!(
                "candidate\t{}\t{} similar\t{}",
                c["id"].as_str().unwrap_or(""),
                c["similar"],
                c["text"].as_str().unwrap_or("")
            );
        }
        for (key, label) in [
            ("duplicate_skills", "duplicate skills"),
            ("over_limit", "over limit"),
            ("overrides", "override"),
            ("review_skills", "skill to review"),
            ("digests_to_polish", "digest to polish"),
        ] {
            for item in list(key) {
                println!("{label}\t{item}");
            }
        }
        if work["needs_model"] == serde_json::Value::Bool(true) {
            println!("a sleep would call the model for this work");
        } else {
            println!("no model work: a sleep would run mechanically");
        }
        return Ok(());
    }
    owner_only("starting a sleep")?;
    let unit = memory_ops::sleep_now(
        &rt.repo,
        &args.bot,
        args.mechanical_only,
        &RealCommandRunner,
        DriverKind::current(),
        &rt.runner_path,
        false,
        &audit(rt),
    )
    .await?;
    if json {
        return print_json(&serde_json::json!({
            "unit": unit, "mechanical_only": args.mechanical_only,
        }));
    }
    println!(
        "sleep started as {unit}{}; see it with `kronloopctl memory sleeps --bot {}`",
        if args.mechanical_only {
            " (mechanical only, no model)"
        } else {
            ""
        },
        args.bot
    );
    Ok(())
}

fn figures(c: &Consolidation) -> String {
    let f = &c.figures;
    format!(
        "notes {}/{} candidates {}/{} files {} changed {} rejected",
        f.notes_resolved,
        f.notes_in,
        f.candidates_resolved,
        f.candidates_in,
        f.files_changed,
        f.files_rejected
    )
}

fn state(c: &Consolidation) -> String {
    serde_json::to_value(c.state)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub async fn list(rt: &Runtime, args: MemSleeps, json: bool) -> anyhow::Result<()> {
    let list = memory_ops::list_sleeps(&rt.repo, &args.bot, args.limit).await?;
    if json {
        return print_json(&serde_json::Value::Array(
            list.iter()
                .map(|c| memory_ops::sleep_json(c, None))
                .collect(),
        ));
    }
    for c in &list {
        let trigger = serde_json::to_value(c.trigger)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        println!(
            "{}\t{}\t{}\t{}\t{}",
            c.id,
            time(c.started_at),
            trigger,
            state(c),
            figures(c)
        );
    }
    Ok(())
}

pub async fn show(rt: &Runtime, args: MemSleepId, json: bool) -> anyhow::Result<()> {
    let (c, revisions) = memory_ops::get_sleep(&rt.repo, &args.id).await?;
    if json {
        return print_json(&memory_ops::sleep_json(&c, Some(&revisions)));
    }
    println!("sleep {} ({})", c.id, state(&c));
    println!("started {}", time(c.started_at));
    if let Some(end) = c.ended_at {
        println!("ended {}", time(end));
    }
    println!("{}", figures(&c));
    let f = &c.figures;
    if let (Some(b), Some(a)) = (f.chars_before, f.chars_after) {
        println!("characters {b} -> {a}");
    }
    if let (Some(b), Some(a)) = (f.test_score_before, f.test_score_after) {
        println!("test score {b:.1} -> {a:.1}");
    }
    if let Some(g) = &f.guard_reason {
        println!("held by guard: {g}");
    }
    if let Some(e) = &f.error {
        println!("error: {e}");
    }
    for r in &revisions {
        println!("\nrevision {} {}", r.id, r.file);
        println!("{}", r.diff);
    }
    Ok(())
}

pub async fn revert(rt: &Runtime, args: MemSleepId, json: bool) -> anyhow::Result<()> {
    owner_only("reverting a sleep")?;
    let a = audit(rt);
    let report =
        retry_on_busy(|| memory_ops::sleep_revert(&rt.repo, &rt.dirs, &args.id, false, &a)).await?;
    if json {
        return print_json(&serde_json::to_value(&report)?);
    }
    println!(
        "reverted sleep {}: {} files back, {} notes pending again",
        args.id,
        report.restored.len(),
        report.notes_reopened
    );
    for p in &report.restored {
        println!("restored\t{p}");
    }
    for p in &report.conflicts {
        println!("conflict\t{p}\t(changed after the sleep; left as it is)");
    }
    Ok(())
}

pub async fn apply(rt: &Runtime, args: MemSleepId, json: bool) -> anyhow::Result<()> {
    owner_only("applying a held sleep")?;
    let a = audit(rt);
    let state =
        retry_on_busy(|| memory_ops::sleep_apply(&rt.repo, &rt.dirs, &args.id, false, &a)).await?;
    if json {
        return print_json(&serde_json::json!({ "id": args.id, "state": state }));
    }
    println!("applied sleep {} (state {:?})", args.id, state);
    Ok(())
}

pub async fn discard(rt: &Runtime, args: MemSleepId, json: bool) -> anyhow::Result<()> {
    owner_only("discarding a held sleep")?;
    let a = audit(rt);
    let state =
        retry_on_busy(|| memory_ops::sleep_discard(&rt.repo, &rt.dirs, &args.id, false, &a))
            .await?;
    if json {
        return print_json(&serde_json::json!({ "id": args.id, "state": state }));
    }
    println!("discarded sleep {}; nothing went live", args.id);
    Ok(())
}

pub async fn time_cmd(rt: &Runtime, args: MemSleepTime, json: bool) -> anyhow::Result<()> {
    owner_only("changing the sleep time")?;
    let installer = SchedulerInstaller(rt.scheduler.as_ref());
    let v = memory_ops::set_sleep_time(
        &rt.repo,
        &args.bot,
        &args.time,
        &installer,
        &rt.runner_path,
        false,
        &audit(rt),
    )
    .await?;
    if json {
        return print_json(&v);
    }
    println!(
        "sleep time of {} is now {}{}",
        args.bot,
        v["time"].as_str().unwrap_or(""),
        if v["installed"] == serde_json::Value::Bool(true) {
            format!("; {} installed again", v["job"].as_str().unwrap_or(""))
        } else {
            "; no sleep schedule is installed for this bot".to_string()
        }
    );
    Ok(())
}

pub async fn install_cmd(rt: &Runtime, args: MemBot, json: bool) -> anyhow::Result<()> {
    owner_only("installing the sleep schedule")?;
    let installer = SchedulerInstaller(rt.scheduler.as_ref());
    let v = memory_ops::install_sleep_schedule(
        &rt.repo,
        &rt.dirs,
        &args.bot,
        &installer,
        &rt.runner_path,
        false,
        &audit(rt),
    )
    .await?;
    if json {
        return print_json(&v);
    }
    let time = v["time"].as_str().unwrap_or("");
    if v["already_installed"] == serde_json::Value::Bool(true) {
        println!(
            "sleep schedule of {} already installed; nothing changed (sleeps at {time})",
            args.bot
        );
    } else {
        let names: Vec<&str> = v["installed"]
            .as_array()
            .map(|a| a.iter().filter_map(|n| n.as_str()).collect())
            .unwrap_or_default();
        println!(
            "installed {} for {}; it sleeps at {time}",
            names.join(" and "),
            args.bot
        );
    }
    Ok(())
}
