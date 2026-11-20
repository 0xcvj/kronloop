//! `memory config [--claude-block file|arg] [--claude-pin on|off]`.
use super::memory_common::{owner_only, print_json};
use crate::cli::MemConfig;
use crate::memory_ops::{self, BLOCK_VIA_KEY, PIN_SETTINGS_KEY};
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: MemConfig, json: bool) -> anyhow::Result<()> {
    if args.claude_block.is_some() || args.claude_pin.is_some() {
        owner_only("changing the memory settings")?;
    }
    if let Some(v) = &args.claude_block {
        rt.repo.settings_set(BLOCK_VIA_KEY, v).await?;
    }
    if let Some(v) = &args.claude_pin {
        rt.repo.settings_set(PIN_SETTINGS_KEY, v).await?;
    }
    let (block, pin) = memory_ops::claude_config(&rt.repo).await?;
    if json {
        return print_json(
            &serde_json::json!({ "claude_block_via": block, "claude_pin_settings": pin }),
        );
    }
    println!("{BLOCK_VIA_KEY} = {block}");
    println!("{PIN_SETTINGS_KEY} = {pin}");
    Ok(())
}
