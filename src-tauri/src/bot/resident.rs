//! One writer and one set of IM adapters, including while the UI is hidden.
use super::*;
use std::sync::atomic::Ordering;
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

pub fn lock(dir: &Path) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("oc.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(std::io::ErrorKind::WouldBlock.into()),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

pub fn background_launch() -> bool {
    std::env::args_os().any(|arg| arg == "--background")
}

// A second launcher can only request that the single local owner show its UI.
// Never read or interpret data from the marker.
pub fn acquire(dir: &Path) -> std::io::Result<std::fs::File> {
    match lock(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            if !background_launch() {
                match std::fs::File::create_new(dir.join("open.request")) {
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e),
                }
            }
            std::process::exit(0)
        }
        result => result,
    }
}

fn show(app: &AppHandle) -> tauri::Result<()> {
    let window = match app.get_webview_window("main") {
        Some(w) => w,
        None => {
            let w = tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
                .build()?;
            let theme = app.state::<Store>().read(|d| d.settings.theme.clone());
            crate::apply_window_theme(app, &theme);
            w
        }
    };
    window.show()?;
    window.unminimize()?;
    window.set_focus()
}

pub(super) fn enabled(db: &Db) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE name='background' AND value='1')",
        [],
        |r| r.get(0),
    )?)
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let restore = MenuItem::with_id(app, "oc-show", "打开 Orion Code", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "oc-quit", "退出 Orion Code", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&restore, &quit])?;
    let mut builder = TrayIconBuilder::with_id("oc-resident").menu(&menu);
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone())
    }
    let handle = builder
        .on_menu_event(|app, event| match event.id().as_ref() {
            "oc-show" => {
                let _ = show(app);
            }
            "oc-quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    app.manage(handle);
    Ok(())
}

// Linux desktops without an AppIndicator host must still have a way back.
fn park(w: &tauri::Window) -> bool {
    if cfg!(target_os = "linux") {
        w.minimize().is_ok()
    } else {
        w.hide().is_ok()
    }
}

pub fn on_close(w: &tauri::Window) -> bool {
    w.label() == "main"
        && w.try_state::<Bot>()
            .is_some_and(|b| b.tray.load(Ordering::Relaxed) && b.with(enabled).unwrap_or(false))
        && park(w)
}

pub fn start(app: &AppHandle, dir: &Path) -> tauri::Result<()> {
    let bot = app.state::<Bot>();
    let available = cfg!(target_os = "linux") || tray(app).is_ok();
    bot.tray.store(available, Ordering::Relaxed);
    if background_launch() && !(available && bot.with(enabled).unwrap_or(false)) {
        show(app)?;
    }
    let marker = dir.join("open.request");
    let owner = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            if std::fs::remove_file(&marker).is_ok() {
                let handle = owner.clone();
                let _ = owner.run_on_main_thread(move || {
                    let _ = show(&handle);
                });
            }
        }
    });
    let ids = bot
        .with(|db| {
            let mut stmt = db.prepare("SELECT channel FROM autoconnect")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .unwrap_or_default();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for id in ids {
            if let Err(e) = channel::connect(&app, &id) {
                app.state::<Bot>().status.lock().insert(id, e.to_string());
            }
        }
    });
    Ok(())
}

#[test]
fn single_writer() {
    let dir = std::env::temp_dir().join(new());
    let guard = lock(&dir).unwrap();
    assert!(lock(&dir).is_err());
    drop(guard);
    drop(lock(&dir).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}
