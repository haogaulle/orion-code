mod agent;
mod commands;
mod error;
mod files;
mod git;
mod open;
mod proc;
mod repos;
mod store;
mod terminal;
mod workspace;
mod worktrees;

use std::sync::Arc;
use tauri::Manager;

/// Apply the user's color theme preference ("system" | "light" | "dark") to the native app and main window.
pub fn apply_window_theme(app: &tauri::AppHandle, theme: &str) {
    let t = match store::normalize_theme(theme) {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    };
    app.set_theme(t);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_theme(t);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Resolve the login-shell PATH in the background so agent CLIs are found.
            std::thread::spawn(|| {
                let _ = proc::path_env();
            });
            let dir = app.path().app_data_dir()?;
            let store = store::Store::load(dir)?;
            let theme = store.read(|d| d.settings.theme.clone());
            apply_window_theme(app.handle(), &theme);
            app.manage(store);
            app.manage(Arc::new(agent::Agents::default()));
            app.manage(Arc::new(terminal::Terminals::default()));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_snapshot,
            commands::settings_update,
            commands::agents_check,
            commands::repo_add_local,
            commands::repo_clone,
            commands::repo_remove,
            commands::repo_overview,
            commands::repo_set_run_configs,
            commands::run_config_generate,
            commands::run_config_cancel,
            commands::workspace_create,
            commands::workspace_add_item,
            commands::workspace_remove_item,
            commands::workspace_delete,
            commands::workspace_rename,
            commands::worktree_list,
            commands::worktree_add,
            commands::worktree_action,
            commands::open_path,
            commands::open_url,
            commands::git_branches,
            commands::git_log,
            commands::git_commit_detail,
            commands::git_commit_file_diff,
            commands::git_status,
            commands::git_file_diff,
            commands::git_action,
            commands::scope_changes,
            commands::git_op_state,
            commands::session_create,
            commands::session_detail,
            commands::session_send,
            commands::attachment_save,
            commands::attachment_info,
            commands::attachment_preview,
            commands::skill_list,
            commands::session_stop,
            commands::session_answer,
            commands::session_delete,
            commands::session_patch,
            commands::agent_default_model,
            commands::agent_efforts,
            commands::agent_models,
            commands::session_clear_files,
            commands::session_mark_read,
            commands::commit_message_generate,
            commands::commit_message_cancel,
            commands::commit_message_default_prompt,
            commands::term_open,
            commands::term_write,
            commands::term_resize,
            commands::term_close,
            commands::term_stop,
            commands::fs_list_dir,
            commands::fs_read_file,
            commands::fs_write_file,
            commands::fs_stat,
            commands::fs_create,
            commands::fs_rename,
            commands::fs_delete,
            commands::fs_index,
        ])
        .build(tauri::generate_context!())
        .expect("error while running Orion Code")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                // Don't leave shells (and whatever they started) running after the app quits.
                app.state::<Arc<terminal::Terminals>>().close_all();
            }
        });
}
