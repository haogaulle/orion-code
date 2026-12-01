//! Integrated terminals: one pseudo-terminal (ConPTY on Windows, a Unix PTY
//! elsewhere) per pane, running the user's shell in a repository or workspace
//! folder. Output is streamed to the frontend over a per-terminal IPC channel.

use crate::bail;
use crate::error::Result;
use parking_lot::Mutex;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tauri::ipc::Channel;

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TermEvent {
    /// Shell output (UTF-8, split only on character boundaries).
    Data { data: String },
    /// The shell exited; the terminal is gone on the Rust side.
    Exit { code: Option<u32> },
}

struct Term {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

#[derive(Default)]
pub struct Terminals {
    map: Mutex<HashMap<String, Arc<Mutex<Term>>>>,
}

impl Terminals {
    fn get(&self, id: &str) -> Result<Arc<Mutex<Term>>> {
        match self.map.lock().get(id) {
            Some(t) => Ok(t.clone()),
            None => bail!("终端已关闭"),
        }
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        let t = self.get(id)?;
        let mut t = t.lock();
        t.writer.write_all(data.as_bytes())?;
        t.writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        let t = self.get(id)?;
        let r = t.lock().master.resize(size(cols, rows));
        r.map_err(|e| format!("调整终端大小失败：{e}").into())
    }

    /// Kill the shell and drop the PTY. Unknown ids are ignored.
    pub fn close(&self, id: &str) {
        let t = self.map.lock().remove(id);
        if let Some(t) = t {
            let _ = t.lock().killer.kill();
        }
    }

    pub fn close_all(&self) {
        let all: Vec<_> = self.map.lock().drain().map(|(_, t)| t).collect();
        for t in all {
            let _ = t.lock().killer.kill();
        }
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows: rows.max(2), cols: cols.max(10), pixel_width: 0, pixel_height: 0 }
}

/// Program and arguments for the shell: the user's setting, or the platform default.
fn shell_command(setting: &str) -> (String, Vec<String>) {
    let setting = setting.trim();
    if !setting.is_empty() {
        return split_shell_setting(setting, |p| Path::new(p).is_file());
    }
    if cfg!(windows) {
        let program = if crate::proc::resolve("pwsh.exe").is_some() { "pwsh.exe" } else { "powershell.exe" };
        (program.into(), vec!["-NoLogo".into()])
    } else {
        let fallback = if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" };
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| fallback.into());
        (shell, vec!["-l".into()])
    }
}

/// Split "program args…". The program may be quoted, or be an unquoted path
/// containing spaces ("C:/Program Files/Git/bin/bash.exe --login"): the longest
/// leading run of words that names an existing file is taken as the program.
fn split_shell_setting(setting: &str, is_file: impl Fn(&str) -> bool) -> (String, Vec<String>) {
    let words = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    if let Some(rest) = setting.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), words(&rest[end + 1..]));
        }
    }
    let all = words(setting);
    for n in (1..=all.len()).rev() {
        let program = all[..n].join(" ");
        if is_file(&program) {
            return (program, all[n..].to_vec());
        }
    }
    let mut it = all.into_iter();
    (it.next().unwrap_or_default(), it.collect())
}

/// Decode as much of `buf` as forms complete UTF-8, keeping a trailing partial
/// character for the next read. Invalid bytes become U+FFFD.
fn take_utf8(buf: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(buf) {
            Ok(s) => {
                out.push_str(s);
                buf.clear();
                return out;
            }
            Err(e) => {
                let good = e.valid_up_to();
                out.push_str(std::str::from_utf8(&buf[..good]).unwrap_or_default());
                match e.error_len() {
                    None => {
                        buf.drain(..good);
                        return out;
                    }
                    Some(n) => {
                        out.push('\u{FFFD}');
                        buf.drain(..good + n);
                    }
                }
            }
        }
    }
}

pub fn open(
    terms: &Arc<Terminals>,
    id: String,
    cwd: &str,
    shell_setting: &str,
    cols: u16,
    rows: u16,
    channel: Channel<TermEvent>,
) -> Result<()> {
    if terms.map.lock().contains_key(&id) {
        bail!("终端 {id} 已存在");
    }
    let dir = if cfg!(windows) { cwd.replace('/', "\\") } else { cwd.to_string() };
    if !Path::new(&dir).is_dir() {
        bail!("目录不存在：{cwd}");
    }
    let (program, args) = shell_command(shell_setting);
    let Some(resolved) = crate::proc::resolve(&program) else {
        bail!("找不到终端程序「{program}」，请在「设置 → 终端」中填写 Shell 的完整路径");
    };

    let pair = native_pty_system().openpty(size(cols, rows)).map_err(|e| format!("创建终端失败：{e}"))?;
    let mut cmd = CommandBuilder::new(resolved);
    cmd.args(&args);
    cmd.cwd(&dir);
    cmd.env("PATH", crate::proc::path_env());
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "OrionCode");
    if cfg!(target_os = "macos") && std::env::var_os("LANG").is_none() {
        // Apps launched from Finder have no locale, which garbles non-ASCII text in zsh.
        cmd.env("LANG", "en_US.UTF-8");
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| format!("启动「{program}」失败：{e}"))?;
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    let killer = child.clone_killer();
    terms.map.lock().insert(id.clone(), Arc::new(Mutex::new(Term { master: pair.master, writer, killer })));

    // Waiter: reap the shell, then drop the PTY. On Windows the output pipe only
    // reaches EOF once the pseudo console is closed, so this also ends the reader.
    let (code_tx, code_rx) = mpsc::channel::<Option<u32>>();
    {
        let terms = terms.clone();
        let id = id.clone();
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|s| s.exit_code());
            let _ = code_tx.send(code);
            let t = terms.map.lock().remove(&id);
            drop(t);
        });
    }

    // Reader: forward output until EOF, then report the exit code.
    std::thread::spawn(move || {
        let mut chunk = [0u8; 16 * 1024];
        let mut pending: Vec<u8> = Vec::new();
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    pending.extend_from_slice(&chunk[..n]);
                    let text = take_utf8(&mut pending);
                    if !text.is_empty() && channel.send(TermEvent::Data { data: text }).is_err() {
                        break;
                    }
                }
            }
        }
        if !pending.is_empty() {
            let _ = channel.send(TermEvent::Data { data: String::from_utf8_lossy(&pending).into_owned() });
        }
        let code = code_rx.recv_timeout(Duration::from_secs(3)).ok().flatten();
        let _ = channel.send(TermEvent::Exit { code });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_split_across_reads() {
        let bytes = "终端ok".as_bytes();
        let mut buf = bytes[..4].to_vec(); // "终" (3 bytes) + first byte of "端"
        assert_eq!(take_utf8(&mut buf), "终");
        assert_eq!(buf.len(), 1);
        buf.extend_from_slice(&bytes[4..]);
        assert_eq!(take_utf8(&mut buf), "端ok");
        assert!(buf.is_empty());
    }

    #[test]
    fn invalid_bytes_are_replaced() {
        let mut buf = vec![b'a', 0xff, b'b'];
        assert_eq!(take_utf8(&mut buf), "a\u{FFFD}b");
        assert!(buf.is_empty());
    }

    #[test]
    fn shell_setting_with_args() {
        let (p, a) = shell_command("bash --noprofile");
        assert_eq!(p, "bash");
        assert_eq!(a, vec!["--noprofile".to_string()]);
    }

    #[test]
    fn shell_path_with_spaces() {
        let bash = "C:/Program Files/Git/bin/bash.exe";
        let is_file = |p: &str| p == bash;
        let (p, a) = split_shell_setting("C:/Program Files/Git/bin/bash.exe --login -i", is_file);
        assert_eq!((p.as_str(), a), (bash, vec!["--login".to_string(), "-i".to_string()]));
        let (p, a) = split_shell_setting("\"C:/Program Files/Git/bin/bash.exe\" --login", |_| false);
        assert_eq!((p.as_str(), a), (bash, vec!["--login".to_string()]));
        let (p, a) = split_shell_setting("wsl.exe -d Ubuntu", |_| false);
        assert_eq!((p.as_str(), a), ("wsl.exe", vec!["-d".to_string(), "Ubuntu".to_string()]));
    }

    #[cfg(unix)]
    #[test]
    fn runs_a_shell_in_a_pty() {
        let pair = native_pty_system().openpty(size(80, 24)).unwrap();
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "printf 'hi-%s' \"$PWD\""]);
        cmd.cwd("/tmp");
        let mut child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut out = String::new();
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            out.push_str(&String::from_utf8_lossy(&buf[..n]));
            if out.contains("hi-/tmp") {
                break;
            }
        }
        assert!(child.wait().unwrap().success());
        assert!(out.contains("hi-/tmp"), "{out}");
    }
}
