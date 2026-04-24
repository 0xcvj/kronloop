pub mod commands;
pub mod events;
pub mod state;

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "relay=info".into()),
        )
        .init();

    let rt = tokio::runtime::Runtime::new().expect("tokio rt");
    // Preserve a handle to the tokio runtime so async state initialization
    // inside `setup` can block on it; without this the runtime would drop.
    let handle = rt.handle().clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(move |app| {
            // Initialize AppState here so we can hand the resource resolver
            // (via AppHandle) to `AppState::initialize`, which uses it to
            // locate the bundled `relay-run` sidecar.
            let app_handle = app.handle().clone();
            let state = handle
                .block_on(AppState::initialize(&app_handle))
                .expect("init app state");
            let data_dir = state.dirs.data.clone();
            app.manage(state);
            events::start_watcher(app_handle, &data_dir);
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

    // `rt` is held across the blocking `.run()` call above so the spawned
    // tokio workers stay alive for the app's lifetime; it is dropped here.
    let _ = rt;
}
