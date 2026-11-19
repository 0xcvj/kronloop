use super::kronbot_settings::{clearable, list, memory_flag, read_text};
use crate::{cli::KronbotUpdate, runtime::Runtime};
use kronloop_core::kronbot::KronbotPatch;

pub async fn run(rt: &Runtime, args: KronbotUpdate, json: bool) -> anyhow::Result<()> {
    let bot = rt.repo.get_kronbot(&args.slug).await?;
    let st = &args.settings;
    let patch = KronbotPatch {
        name: args.name,
        role: args.role,
        instructions: args
            .instructions_file
            .as_deref()
            .map(read_text)
            .transpose()?,
        working_style: st
            .working_style_file
            .as_deref()
            .map(read_text)
            .transpose()?,
        avatar_color: None,
        default_runtime: super::kronbot_settings::runtime_patch(
            &st.runtime,
            bot.default_runtime.as_ref(),
        )?,
        default_model: clearable(&args.model),
        default_tools: list(&st.tools),
        default_secret_keys: list(&st.secrets).map(|o| o.unwrap_or_default()),
        default_cwd: clearable(&st.cwd),
        memory_enabled: memory_flag(st),
        memory_char_limit: st.memory_limit,
    };
    let b = rt
        .repo
        .update_kronbot(&rt.dirs, &bot.id, patch, "cli")
        .await?;
    if json {
        println!("{}", serde_json::to_string(&b)?);
    } else {
        println!("updated Kronbot {} ({})", b.name, b.slug);
    }
    Ok(())
}
