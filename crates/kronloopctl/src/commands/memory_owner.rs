//! `memory owner show | edit --set-file`.
use super::kronbot_settings::read_text;
use super::memory_common::{owner_only, print_json, time};
use crate::cli::OwnerCmd;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, cmd: OwnerCmd, json: bool) -> anyhow::Result<()> {
    match cmd {
        OwnerCmd::Show => {
            let approved = rt.repo.list_owner_profile_revisions(1).await?.pop();
            let text = approved
                .as_ref()
                .map(|r| r.after_text.clone())
                .unwrap_or_default();
            let chars = text.chars().count();
            if json {
                return print_json(&serde_json::json!({
                    "text": text, "chars": chars, "limit": kronloop_core::memory::limits::OWNER_PROFILE_CHARS,
                    "revision": approved,
                }));
            }
            match approved {
                Some(r) => {
                    print!("{text}");
                    if !text.ends_with('\n') {
                        println!();
                    }
                    println!(
                        "--- {chars}/{} characters · saved {} by {}",
                        kronloop_core::memory::limits::OWNER_PROFILE_CHARS,
                        time(r.created_at),
                        r.actor
                    );
                }
                None => println!("no owner profile saved yet (0 characters)"),
            }
            Ok(())
        }
        OwnerCmd::Edit { set_file } => {
            owner_only("saving the owner profile")?;
            let text = read_text(&set_file)?;
            let saved = rt.repo.save_owner_profile(&rt.dirs, &text, "cli").await?;
            // Read back what is now approved.
            let approved = rt
                .repo
                .list_owner_profile_revisions(1)
                .await?
                .pop()
                .filter(|r| r.id == saved.id)
                .ok_or_else(|| anyhow::anyhow!("the owner profile revision was not stored"))?;
            if json {
                return print_json(&serde_json::to_value(&approved)?);
            }
            println!(
                "owner profile saved ({} characters); revision {}",
                approved.after_text.chars().count(),
                approved.id
            );
            Ok(())
        }
    }
}
