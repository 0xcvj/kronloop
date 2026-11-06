use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, json: bool) -> anyhow::Result<()> {
    let bots = rt.repo.list_kronbots().await?;
    if json {
        println!("{}", serde_json::to_string(&bots)?);
    } else if bots.is_empty() {
        println!("No Kronbots yet.");
    } else {
        for b in bots {
            println!("{}\t{}\t{}", b.slug, b.name, b.role);
        }
    }
    Ok(())
}
