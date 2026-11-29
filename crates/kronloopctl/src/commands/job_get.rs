use crate::cli::JobGet;
use crate::commands::resolve::job_by_ident;
use crate::runtime::Runtime;

pub async fn run(rt: &Runtime, args: JobGet, json: bool) -> anyhow::Result<()> {
    let j = job_by_ident(&rt.repo, &args.ident).await?;
    if json {
        // Secret-named env values never reach the output.
        let shown = super::secret_env::for_output(rt, &j).await?;
        println!("{}", serde_json::to_string(&shown)?);
    } else {
        let env_mode = match j.env_mode {
            kronloop_core::job::EnvMode::Inherit => "inherit",
            kronloop_core::job::EnvMode::Clean => "clean",
        };
        let memory_access = match j.memory_access {
            kronloop_core::job::MemoryAccess::Write => "write",
            kronloop_core::job::MemoryAccess::Read => "read",
        };
        println!(
            "id:            {}\nname:          {}\ncron:          {}\nenabled:       {}\nrun_once:      {}\nenv_mode:      {}\nmemory_access: {}",
            j.id, j.name, j.cron, j.enabled, j.run_once, env_mode, memory_access,
        );
        let bot = match j.kronbot_id.as_deref() {
            Some(id) => rt.repo.get_kronbot(id).await.ok(),
            None => None,
        };
        println!(
            "Runtime:     {}",
            super::kronbot_settings::job_runtime_label(&j, bot.as_ref())
        );
        println!("Permissions: {}", super::job_update::Permissions::label(&j));
        if !j.box_folders.is_empty() {
            println!("Folders:     {}", j.box_folders.join(", "));
        }
    }
    Ok(())
}
