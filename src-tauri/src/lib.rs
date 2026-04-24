pub mod commands;
pub mod events;
pub mod state;

use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "relay=info".into()),
        )
        .init();

    let rt = tokio::runtime::Runtime::new().expect("tokio rt");
    let state = rt.block_on(AppState::initialize()).expect("init app state");
    let data_dir = state.dirs.data.clone();

    tauri::Builder::default()
        .manage(state)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let _ = events::start_watcher(handle, &data_dir);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::jobs::list_jobs,
            commands::jobs::get_job,
            commands::jobs::create_job,
            commands::jobs::update_job,
            commands::jobs::delete_job,
            commands::runs::list_runs,
            commands::runs::run_now,
            commands::runs::tail_log,
            commands::runs::heatmap,
            commands::scheduler::install_job,
            commands::scheduler::uninstall_job,
            commands::scheduler::list_installed,
            commands::scheduler::repair_entries,
            commands::system::detect_claude_binary,
            commands::system::pick_directory,
            commands::system::prepare_for_uninstall,
        ])
        .run(tauri::generate_context!())
        .expect("tauri run");
}
