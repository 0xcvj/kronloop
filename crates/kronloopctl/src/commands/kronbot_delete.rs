use crate::runtime::Runtime;
use kronloop_core::audit::kronbot_events;

pub async fn run(rt: &Runtime, slug: &str, json: bool) -> anyhow::Result<()> {
    crate::memory_ops::refuse_here("deleting a Kronbot")?;
    let bot = rt.repo.get_kronbot(slug).await?;
    rt.repo.soft_delete_kronbot(&bot.id).await?;
    kronbot_events::emit_kronbot_delete(&*rt.audit_sink, &bot, &rt.ctx);
    if json {
        println!(
            "{}",
            serde_json::json!({ "id": bot.id, "slug": bot.slug, "deleted": true })
        );
    }
    Ok(())
}
