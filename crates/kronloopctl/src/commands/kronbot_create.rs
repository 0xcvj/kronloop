use crate::{cli::KronbotCreate, runtime::Runtime};
use kronloop_core::kronbot::NewKronbot;

pub async fn run(rt: &Runtime, args: KronbotCreate, json: bool) -> anyhow::Result<()> {
    let instructions = args
        .instructions_file
        .map(std::fs::read_to_string)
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
                working_style: String::new(),
                default_model: args.model,
                default_tools: None,
                default_secret_keys: vec![],
                default_cwd: None,
                memory_enabled: None,
                memory_char_limit: None,
            },
        )
        .await?;
    if json {
        println!("{}", serde_json::to_string(&b)?);
    } else {
        println!("created Kronbot {} ({})", b.name, b.slug);
    }
    Ok(())
}
