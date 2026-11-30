//! Process helpers: resolve the user's login-shell PATH (GUI apps on macOS/Linux
//! don't inherit it), locate binaries, and build commands that don't flash a
//! console window on Windows.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static PATH_ENV: OnceLock<OsString> = OnceLock::new();

/// PATH used for every spawned process.
pub fn path_env() -> &'static OsString {
    PATH_ENV.get_or_init(compute_path)
}

#[cfg(unix)]
fn compute_path() -> OsString {
    let current = std::env::var_os("PATH").unwrap_or_default();
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    let out = std::process::Command::new(&shell)
        .args(["-ilc", "printf '__ORION_PATH__%s__ORION_END__' \"$PATH\""])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let mut parts: Vec<PathBuf> = Vec::new();
    if let Ok(out) = out {
        let s = String::from_utf8_lossy(&out.stdout);
        if let (Some(a), Some(b)) = (s.find("__ORION_PATH__"), s.find("__ORION_END__")) {
            let p = &s[a + "__ORION_PATH__".len()..b];
            parts.extend(std::env::split_paths(p));
        }
    }
    parts.extend(std::env::split_paths(&current));
    if let Some(home) = dirs::home_dir() {
        for extra in [".local/bin", ".claude/local", ".npm-global/bin", ".bun/bin", ".cargo/bin"] {
            parts.push(home.join(extra));
        }
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        parts.push(PathBuf::from(extra));
    }
    let mut seen = std::collections::HashSet::new();
    parts.retain(|p| seen.insert(p.clone()));
    std::env::join_paths(parts).unwrap_or(current)
}

#[cfg(windows)]
fn compute_path() -> OsString {
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut parts: Vec<PathBuf> = std::env::split_paths(&current).collect();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        parts.push(PathBuf::from(appdata).join("npm"));
    }
    if let Some(home) = dirs::home_dir() {
        parts.push(home.join(".local").join("bin"));
    }
    std::env::join_paths(parts).unwrap_or(current)
}

/// Resolve a program name (or explicit path) to an executable path.
pub fn resolve(program: &str) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.is_absolute() {
        return p.exists().then(|| p.to_path_buf());
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    which::which_in(program, Some(path_env()), cwd).ok()
}

fn program_path(program: &str) -> PathBuf {
    resolve(program).unwrap_or_else(|| PathBuf::from(program))
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A blocking command with PATH set and no console window.
pub fn command(program: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(program_path(program));
    cmd.env("PATH", path_env());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// An async command with PATH set and no console window.
pub fn tokio_command(program: &str) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program_path(program));
    cmd.env("PATH", path_env());
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Normalise a path for comparison and display: forward slashes, no trailing slash.
pub fn norm(p: impl AsRef<Path>) -> String {
    let s = p.as_ref().to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if s.is_empty() { "/".into() } else { s }
}
