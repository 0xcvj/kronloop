pub mod commands;
pub mod events;
pub mod state;

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                // Post-rename crate names. The pre-rename directive was
                // "relay=info", which matched nothing after the crates were
                // renamed to kronloop-* — RUST_LOG was the only way to see
                // any info-level log, silently, since 2026-05-30. Covers
                // this binary's own crate plus the two workspace crates it
                // links directly (kronloop-run is a separate process and
                // sets its own filter).
                "kronloop=info,kronloop_core=info,kronloop_scheduler=info".into()
            }),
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
            // Initialize AppState on the shared tokio runtime so async
            // resources (sqlite pool, etc.) are spawned on it.
            let handle_for_state = app.handle().clone();
            let state = handle
                .block_on(AppState::initialize(handle_for_state))
                .expect("init app state");
            // Requests left waiting by a run that is gone (crash, Stop,
            // reboot) become `cancelled`. Logged only; never blocks start-up.
            handle.block_on(commands::ask::cancel_orphans_at_start(&state.repo));
            // Self-heal: drift-aware reconcile of scheduler entries for every
            // enabled job. Recovers from DB-restore-from-backup, fresh installs
            // that imported jobs via SQL, or units left pointing at a stale
            // runner path after a binary rename (the relay-run → kronloop-run
            // 203/EXEC incident), and backfills run rows for exec-layer
            // failures. Errors here must not block startup.
            match handle.block_on(commands::scheduler::reconcile_all(&state)) {
                Ok(n) => tracing::info!("startup reconcile repaired {n} unit(s)"),
                Err(e) => tracing::warn!("startup reconcile failed: {e:?}"),
            }
            let data_dir = state.dirs.data.clone();
            let db_path = state.dirs.db_path();
            let (due_repo, due_dirs, due_runner) = (
                state.repo.clone(),
                state.dirs.clone(),
                state.runner_path.clone(),
            );
            let app_handle = app.handle().clone();
            app.manage(state);
            // One memory due-check per start (spec §7.1: catch up on missed
            // sleeps), in the background: it never blocks or delays start-up,
            // and an error is logged only.
            {
                let _rt = handle.enter();
                commands::memory::spawn_startup_due_check(async move {
                    let now = kronloop_core::memory::sleep::now_ms();
                    kronloop_run::due::run_due_check(&due_repo, &due_dirs, &due_runner, now).await
                });
            }
            events::start_watcher(app_handle.clone(), &data_dir);
            events::start_db_watcher(app_handle, &db_path);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::audit::list_audit_events,
            commands::kronbots::get_memory,
            commands::kronbots::save_memory,
            commands::kronbots::list_memory_revisions,
            commands::kronbots::revert_memory,
            commands::kronbots::list_run_memory_revisions,
            commands::kronbots::list_kronbots,
            commands::kronbots::get_kronbot,
            commands::kronbots::create_kronbot,
            commands::kronbots::update_kronbot,
            commands::kronbots::delete_kronbot,
            commands::jobs::list_jobs,
            commands::jobs::get_job,
            commands::jobs::get_prompt,
            commands::jobs::create_job,
            commands::kronbots::update_job,
            commands::jobs::delete_job,
            commands::runs::list_runs,
            commands::runs::run_now,
            commands::runs::tail_log,
            commands::runs::heatmap,
            commands::scheduler::install_job,
            commands::scheduler::uninstall_job,
            commands::scheduler::list_installed,
            commands::scheduler::repair_entries,
            commands::runtimes::supported_runtimes,
            commands::runtimes::ollama_models,
            commands::system::detect_claude_binary,
            commands::system::health_check,
            commands::system::pick_directory,
            commands::system::prepare_for_uninstall,
            commands::secrets::list_secret_names,
            commands::secrets::get_secret,
            commands::secrets::set_secret,
            commands::secrets::delete_secret,
            commands::secrets::import_env_file,
            commands::memory::memory_context_preview,
            commands::memory::memory_list_entities,
            commands::memory::memory_get_entity,
            commands::memory::memory_save_entity,
            commands::memory::memory_related,
            commands::memory::memory_list_revisions,
            commands::memory::memory_revert_revision,
            commands::memory::memory_trust_revision,
            commands::memory::memory_clear_host,
            commands::memory::memory_seen_hosts,
            commands::memory::memory_recover,
            commands::memory::memory_list_notes,
            commands::memory::memory_add_note,
            commands::memory::memory_review_list,
            commands::memory::memory_list_proposals,
            commands::memory::memory_approve_proposal,
            commands::memory::memory_reject_proposal,
            commands::memory::owner_profile_get,
            commands::memory::owner_profile_save,
            commands::memory::memory_upgrade,
            commands::memory::memory_downgrade,
            commands::memory::memory_dismiss_legacy,
            commands::memory::memory_set_trust_policy,
            commands::memory::memory_quarantine,
            commands::memory::memory_release,
            commands::memory::memory_restore_at,
            commands::memory::memory_health,
            commands::memory::memory_job_collisions,
            commands::memory::memory_sleep_now,
            commands::memory::memory_list_sleeps,
            commands::memory::memory_get_sleep,
            commands::memory::memory_sleep_revert,
            commands::memory::memory_sleep_apply,
            commands::memory::memory_sleep_discard,
            commands::memory::memory_set_sleep_time,
            commands::memory::memory_sleep_install,
            commands::memory::memory_test_history,
            commands::memory::memory_test_failing,
            commands::memory::memory_test_list,
            commands::memory::memory_test_save_question,
            commands::memory::memory_test_retire_question,
            commands::memory::memory_test_import,
            commands::memory::memory_test_export,
            commands::memory::memory_test_run,
            commands::memory::memory_sleep_dry_run,
            commands::memory_notifier::memory_get_notifier,
            commands::memory_notifier::memory_set_notifier,
            commands::memory_notifier::memory_notify_test,
            commands::ask::ask_list_pending,
            commands::ask::ask_list_for_run,
            commands::ask::ask_decide,
            commands::ask::ask_rules_list,
            commands::ask::ask_rule_set_enabled,
            commands::ask::ask_rule_add_pattern,
            commands::ask::ask_rule_remove,
            commands::ask::ask_run_again,
        ])
        .run(tauri::generate_context!())
        .expect("tauri run");

    // `rt` is held across the blocking `.run()` call above so the spawned
    // tokio workers stay alive for the app's lifetime; it is dropped here.
    let _ = rt;
}
