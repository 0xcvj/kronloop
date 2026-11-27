use super::kronbot_settings::{clearable, list, memory_flag, read_text, trust_policy};
use crate::{cli::KronbotUpdate, runtime::Runtime};
use kronloop_core::audit::kronbot_events;
use kronloop_core::kronbot::KronbotPatch;

pub async fn run(rt: &Runtime, args: KronbotUpdate, json: bool) -> anyhow::Result<()> {
    let st = &args.settings;

    // A Kronbot must not rewrite its own identity from inside one of its runs
    // (KRONLOOP_RUN_ID set). Refuse before touching the row so it stays unchanged.
    let touches_identity = args.name.is_some()
        || args.role.is_some()
        || args.instructions_file.is_some()
        || st.working_style_file.is_some();
    if touches_identity && kronloop_core::env_mode::in_run() {
        return Err(kronloop_core::CoreError::Validation {
            field: "identity".into(),
            message: "identity fields cannot be edited from inside a run".into(),
        }
        .into());
    }
    // Nor grant itself tools or secrets, or change its runtime or cwd.
    let touches_capabilities = st.tools.is_some()
        || st.secrets.is_some()
        || st.cwd.is_some()
        || st.runtime.runtime.is_some()
        || st.runtime.codex_profile.is_some()
        || st.runtime.local_provider.is_some();
    if touches_capabilities && kronloop_core::env_mode::in_run() {
        return Err(kronloop_core::CoreError::Validation {
            field: "capabilities".into(),
            message: "secret keys, tools, runtime and cwd cannot be changed from inside a run"
                .into(),
        }
        .into());
    }
    // Nor loosen its own memory trust policy.
    let policy = trust_policy(st)?;
    if policy.is_some() {
        crate::memory_ops::refuse_in_run(
            kronloop_core::env_mode::in_run(),
            "changing the trust policy",
        )?;
    }

    let bot = rt.repo.get_kronbot(&args.slug).await?;
    let policy_before = rt.repo.memory_settings(&bot.id).await?.trust_policy;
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
    let mut fields = kronbot_events::changed_fields(&bot, &b);
    if let Some(policy) = policy {
        rt.repo.set_trust_policy(&b.id, policy).await?;
        if policy != policy_before {
            fields.push("memory_trust_policy");
        }
    }
    kronbot_events::emit_kronbot_fields(&*rt.audit_sink, &b.id, &fields, &rt.ctx);
    if json {
        println!("{}", serde_json::to_string(&b)?);
    } else {
        println!("updated Kronbot {} ({})", b.name, b.slug);
    }
    Ok(())
}
