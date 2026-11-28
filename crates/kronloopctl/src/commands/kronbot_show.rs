use crate::runtime::Runtime;

pub async fn run(
    rt: &Runtime,
    slug: &str,
    identity_revisions: bool,
    json: bool,
) -> anyhow::Result<()> {
    // Core's RowNotFound propagates to the existing runtime/not-found exit 2.
    let b = rt.repo.get_kronbot(slug).await?;

    if identity_revisions {
        let revisions = rt.repo.list_identity_revisions(&b.id).await?;
        if json {
            println!("{}", serde_json::to_string(&revisions)?);
        } else if revisions.is_empty() {
            println!("No identity revisions for {} ({}).", b.name, b.slug);
        } else {
            for r in &revisions {
                let when = kronloop_core::memory::localtime::rfc3339_local(r.created_at)
                    .unwrap_or_else(|| r.created_at.to_string());
                println!("{}  {:<10}  {}", when, r.actor, r.id);
            }
        }
        return Ok(());
    }

    if json {
        println!("{}", serde_json::to_string(&b)?);
    } else {
        println!(
            "{} ({})\n{}\n\n{}\n\n{}",
            b.name, b.slug, b.role, b.instructions, b.working_style
        );
        let spec = b
            .default_runtime
            .clone()
            .unwrap_or_else(kronloop_core::runtime::RuntimeSpec::claude);
        println!(
            "\nRuntime: {}",
            super::kronbot_settings::runtime_label(&spec, b.default_model.as_deref())
        );
    }
    Ok(())
}
