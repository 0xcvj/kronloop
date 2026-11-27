//! `memory health`: exit code 0 ok, 1 needs a look, 3 error / quarantined;
//! 2 (as every command) means the command itself failed.
use super::memory_common::print_json;
use crate::cli::MemHealth;
use crate::memory_ops;
use crate::runtime::Runtime;
use kronloop_core::health::Level;

pub fn exit_code(level: &Level) -> i32 {
    match level {
        Level::Ok => 0,
        Level::Warn => 1,
        Level::Error => crate::exit::EX_HEALTH_ERROR,
    }
}

pub async fn run(rt: &Runtime, args: MemHealth, json: bool) -> anyhow::Result<()> {
    let bot_id = match &args.bot {
        Some(b) => Some(memory_ops::bot(&rt.repo, b).await?.id),
        None => None,
    };
    let now = chrono::Utc::now().timestamp_millis();
    let all = rt
        .repo
        .memory_health(&rt.dirs, bot_id.as_deref(), now)
        .await?;
    let worst = all.iter().map(|h| exit_code(&h.level)).max().unwrap_or(0);
    if json {
        print_json(&serde_json::to_value(&all)?)?;
    } else {
        for h in &all {
            let level = serde_json::to_value(&h.level)?;
            println!(
                "{}\t{}\t{}",
                h.slug,
                level.as_str().unwrap_or_default(),
                if h.lines.is_empty() {
                    "fine".to_string()
                } else {
                    h.lines.join("; ")
                }
            );
        }
        if all.is_empty() {
            println!("no Kronbots");
        }
    }
    if worst != 0 {
        use std::io::Write as _;
        std::io::stdout().flush()?;
        std::process::exit(worst);
    }
    Ok(())
}
