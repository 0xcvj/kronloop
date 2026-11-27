//! `memory config [--claude-block file|arg] [--claude-pin on|off]
//! [--notifier none|desktop]` and `memory notify-test`.
use super::memory_common::{owner_only, print_json};
use crate::cli::MemConfig;
use crate::memory_ops::{self, BLOCK_VIA_KEY, PIN_SETTINGS_KEY};
use crate::runtime::Runtime;
use kronloop_core::memory::notifier::NOTIFIER_KEY;

pub async fn run(rt: &Runtime, args: MemConfig, json: bool) -> anyhow::Result<()> {
    if args.claude_block.is_some() || args.claude_pin.is_some() || args.notifier.is_some() {
        owner_only("changing the memory settings")?;
    }
    if let Some(v) = &args.claude_block {
        rt.repo.settings_set(BLOCK_VIA_KEY, v).await?;
    }
    if let Some(v) = &args.claude_pin {
        rt.repo.settings_set(PIN_SETTINGS_KEY, v).await?;
    }
    if let Some(v) = &args.notifier {
        memory_ops::set_notifier(&rt.repo, v, kronloop_core::env_mode::in_run()).await?;
    }
    let (block, pin) = memory_ops::claude_config(&rt.repo).await?;
    let notifier = memory_ops::notifier_setting(&rt.repo).await?;
    if json {
        return print_json(&serde_json::json!({
            "claude_block_via": block,
            "claude_pin_settings": pin,
            "notifier": notifier,
        }));
    }
    println!("{BLOCK_VIA_KEY} = {block}");
    println!("{PIN_SETTINGS_KEY} = {pin}");
    println!("{NOTIFIER_KEY} = {notifier}");
    Ok(())
}

/// One test alert through the configured channel; the failure reason is
/// the error (exit code non-zero).
pub async fn notify_test(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let channel = memory_ops::notify_test(&rt.repo).await?;
    if json {
        return print_json(&serde_json::json!({ "sent": true, "notifier": channel }));
    }
    println!("Test alert sent ({channel}).");
    Ok(())
}
