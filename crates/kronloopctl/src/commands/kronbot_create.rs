use super::kronbot_settings::{list, memory_flag, read_text, trust_policy};
use crate::{cli::KronbotCreate, runtime::Runtime};
use kronloop_core::audit::kronbot_events;
use kronloop_core::kronbot::NewKronbot;

pub async fn run(rt: &Runtime, args: KronbotCreate, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("creating a Kronbot")?;
    let instructions = args
        .instructions_file
        .as_deref()
        .map(read_text)
        .transpose()?
        .unwrap_or_default();
    let st = &args.settings;
    let policy = trust_policy(st)?;
    let working_style = st
        .working_style_file
        .as_deref()
        .map(read_text)
        .transpose()?
        .unwrap_or_default();
    let b = rt
        .repo
        .create_kronbot(
            &rt.dirs,
            NewKronbot {
                name: args.name,
                role: args.role,
                instructions,
                working_style,
                default_runtime: super::kronbot_settings::runtime_patch(&st.runtime, None)?
                    .and_then(super::kronbot_settings::RuntimeChoice::for_bot),
                default_model: args.model,
                default_tools: list(&st.tools).flatten(),
                default_secret_keys: list(&st.secrets).flatten().unwrap_or_default(),
                default_cwd: st.cwd.clone().filter(|c| c != "none"),
                memory_enabled: memory_flag(st),
                memory_char_limit: st.memory_limit,
            },
        )
        .await?;
    // New bots start on standard; `--trust-policy strict` is part of the create.
    if let Some(policy) = policy {
        rt.repo.set_trust_policy(&b.id, policy).await?;
    }
    kronbot_events::emit_kronbot_create(&*rt.audit_sink, &b, &rt.ctx);
    if json {
        println!("{}", serde_json::to_string(&b)?);
    } else {
        println!("created Kronbot {} ({})", b.name, b.slug);
    }
    Ok(())
}
