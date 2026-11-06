use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, slug: &str, json: bool) -> anyhow::Result<()> {
    // Core's RowNotFound propagates to the existing runtime/not-found exit 2.
    let b = rt.repo.get_kronbot(slug).await?;
    if json {
        println!("{}", serde_json::to_string(&b)?);
    } else {
        println!(
            "{} ({})\n{}\n\n{}\n\n{}",
            b.name, b.slug, b.role, b.instructions, b.working_style
        );
    }
    Ok(())
}
