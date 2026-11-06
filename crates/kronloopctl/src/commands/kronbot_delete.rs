use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, slug: &str) -> anyhow::Result<()> {
    rt.repo.soft_delete_kronbot(slug).await?;
    Ok(())
}
