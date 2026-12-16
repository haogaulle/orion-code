mod activity;
mod agent;
mod bot;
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

#[cfg(any(windows, test))]
const fn colorref(r: u32, g: u32, b: u32) -> u32 {
    (b << 16) | (g << 8) | r
}

/// Windows 11 DWM caption background and text COLORREFs (`0x00BBGGRR`) matching `--bg2` and `--fg`.
#[cfg(any(windows, test))]
const fn titlebar_colorrefs(is_dark: bool) -> (u32, u32) {
    if is_dark {
        (colorref(0x15, 0x18, 0x21), colorref(0xd8, 0xdc, 0xea))
    } else {
        (colorref(0xf6, 0xf7, 0xf9), colorref(0x1f, 0x23, 0x30))
    }
}

/// Synchronize Windows DWM dark-mode frame attributes and force a proper non-client repaint.
///
/// Works around two Windows / tao quirks:
/// 1. On Windows 11, toggling `DWMWA_USE_IMMERSIVE_DARK_MODE` at runtime can flip caption text/icons
///    while leaving the background cached in the opposite color unless `DWMWA_CAPTION_COLOR` and
///    `DWMWA_TEXT_COLOR` are also set.
/// 2. tao redraws the title bar using `GetActiveWindow() == hwnd`, which is false when WebView2
///    holds keyboard focus, causing `WM_NCACTIVATE(FALSE)` to paint an inactive/inverted title bar.
#[cfg(windows)]
fn apply_windows_titlebar(hwnd: isize, is_dark: bool) {
    use std::ffi::c_void;

    const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;

    const WM_NCACTIVATE: u32 = 0x0086;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_FRAMECHANGED: u32 = 0x0020;
    const RDW_INVALIDATE: u32 = 0x0001;
    const RDW_UPDATENOW: u32 = 0x0100;
    const RDW_FRAME: u32 = 0x0400;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SetWindowPos(
            hwnd: *mut c_void,
            hwnd_insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn RedrawWindow(
            hwnd: *mut c_void,
            lprc_update: *const c_void,
            hrgn_update: *mut c_void,
            flags: u32,
        ) -> i32;
    }

    let hwnd = hwnd as *mut c_void;
    if hwnd.is_null() {
        return;
    }

    let dark: i32 = if is_dark { 1 } else { 0 };
    let (caption_color, text_color) = titlebar_colorrefs(is_dark);

    unsafe {
        if DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        ) < 0
        {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1,
                &dark as *const i32 as *const c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }
        // Supported on Windows 11 (build >= 22000); safely ignored on Windows 10.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption_color as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text_color as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );

        let active = GetForegroundWindow() == hwnd;
        DefWindowProcW(hwnd, WM_NCACTIVATE, usize::from(!active), 0);
        DefWindowProcW(hwnd, WM_NCACTIVATE, usize::from(active), 0);
        let _ = SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = RedrawWindow(
            hwnd,
            std::ptr::null(),
            std::ptr::null_mut(),
            RDW_FRAME | RDW_INVALIDATE | RDW_UPDATENOW,
        );
    }
}

/// Apply the user's color theme preference ("system" | "light" | "dark") to the native app and main window.
pub fn apply_window_theme(app: &tauri::AppHandle, theme: &str) {
    let t = match store::normalize_theme(theme) {
        "dark" => Some(tauri::Theme::Dark),
        "light" => Some(tauri::Theme::Light),
        _ => None,
    };
    #[cfg(not(windows))]
    {
        app.set_theme(t);
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.set_theme(t);
        }
    }
    #[cfg(windows)]
    if let Some(win) = app.get_webview_window("main") {
        // Avoid calling app.set_theme() before win.set_theme() on Windows: tao resolves
        // `window.preferred_theme.or(event_loop.preferred_theme)`, so setting the app theme
        // first triggers a redraw with the stale window theme before switching to the new one.
        let _ = win.set_theme(t);
        let win_clone = win.clone();
        let _ = app.run_on_main_thread(move || {
            let is_dark = match t {
                Some(tauri::Theme::Dark) => true,
                Some(tauri::Theme::Light) => false,
                _ => matches!(win_clone.theme(), Ok(tauri::Theme::Dark)),
            };
            if let Ok(hwnd) = win_clone.hwnd() {
                apply_windows_titlebar(hwnd.0 as isize, is_dark);
            }
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut context = tauri::generate_context!();
    if bot::resident::background_launch() {
        context.config_mut().app.windows[0].create = false;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if bot::resident::on_close(window) {
                    api.prevent_close();
                }
            }
            #[cfg(windows)]
            if let tauri::WindowEvent::ThemeChanged(theme) = event {
                if let Ok(hwnd) = window.hwnd() {
                    apply_windows_titlebar(hwnd.0 as isize, matches!(theme, tauri::Theme::Dark));
                }
            }
            #[cfg(not(windows))]
            let _ = (window, event);
        })
        .setup(|app| {
            // Resolve the login-shell PATH in the background so agent CLIs are found.
            std::thread::spawn(|| {
                let _ = proc::path_env();
            });
            let dir = app.path().app_data_dir()?;
            app.manage(bot::resident::acquire(&dir)?);
            let store = store::Store::load(dir.clone())?;
            app.manage(bot::Bot::open(&dir));
            let theme = store.read(|d| d.settings.theme.clone());
            apply_window_theme(app.handle(), &theme);
            app.manage(store);
            app.manage(Arc::new(agent::Agents::default()));
            app.manage(Arc::new(terminal::Terminals::default()));
            bot::resident::start(app.handle(), &dir)?;
            bot::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bot::bot_command,
            bot::changes::bot_preview,
            bot::changes::bot_execute,
            bot::changes::bot_draft,
            commands::app_snapshot,
            commands::settings_update,
            commands::window_set_theme,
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
            commands::session_search,
            commands::session_send,
            commands::attachment_save,
            commands::attachment_info,
            commands::attachment_preview,
            commands::skill_list,
            commands::session_stop,
            commands::session_answer,
            commands::session_delete,
            commands::session_patch,
            commands::session_add_extra_scopes,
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
        .build(context)
        .expect("error while running Orion Code")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                app.state::<bot::Bot>().close();
                // Don't leave shells (and whatever they started) running after the app quits.
                app.state::<Arc<terminal::Terminals>>().close_all();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titlebar_colorrefs_use_bgr_order() {
        let (dark_bg, dark_fg) = titlebar_colorrefs(true);
        assert_eq!(dark_bg, 0x0021_1815);
        assert_eq!(dark_fg, 0x00ea_dcd8);

        let (light_bg, light_fg) = titlebar_colorrefs(false);
        assert_eq!(light_bg, 0x00f9_f7f6);
        assert_eq!(light_fg, 0x0030_231f);
    }
}
