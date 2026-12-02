//! Integrated terminals: one pseudo-terminal (ConPTY on Windows, a Unix PTY
//! elsewhere) per pane, running the user's shell in a repository or workspace
//! folder. Output is streamed to the frontend over a per-terminal IPC channel.
//!
//! A terminal can also run a project's run command instead of an interactive
//! shell (`pwsh -Command …`, `bash -lc …`); stopping it sends Ctrl+C and then
//! kills the whole process tree if the project does not exit.

use crate::bail;
use crate::error::Result;
use parking_lot::Mutex;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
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
    /// Process id of the shell / run command, for killing its process tree.
    pid: Option<u32>,
}

/// How long a stopped run gets to exit after Ctrl+C before its process tree is killed.
const STOP_GRACE: Duration = Duration::from_secs(3);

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

    /// Kill the shell (with everything it started) and drop the PTY. Unknown ids are ignored.
    pub fn close(&self, id: &str) {
        let t = self.map.lock().remove(id);
        if let Some(t) = t {
            kill(&mut t.lock());
        }
    }

    pub fn close_all(&self) {
        let all: Vec<_> = self.map.lock().drain().map(|(_, t)| t).collect();
        for t in all {
            kill(&mut t.lock());
        }
    }

    fn alive(&self, id: &str) -> bool {
        self.map.lock().contains_key(id)
    }

    fn wait_gone(&self, id: &str, within: Duration) -> bool {
        let end = Instant::now() + within;
        while self.alive(id) {
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// Stop what runs in a terminal: Ctrl+C first so the project can shut down
    /// cleanly, then, if it is still running after a grace period, kill its
    /// process tree. Blocks until it has exited. Returns false if it was not running.
    pub fn stop(&self, id: &str) -> bool {
        let Some(pid) = self.map.lock().get(id).map(|t| t.lock().pid) else {
            return false;
        };
        let _ = self.write(id, "\x03");
        if self.wait_gone(id, STOP_GRACE) {
            // The command exited, but what it started in the background may linger.
            #[cfg(unix)]
            kill_tree(pid);
            let _ = pid;
            return true;
        }
        let t = self.map.lock().get(id).cloned();
        if let Some(t) = t {
            let mut t = t.lock();
            kill_tree(t.pid);
            let _ = t.killer.kill();
        }
        self.wait_gone(id, Duration::from_secs(2));
        true
    }
}

fn kill(t: &mut Term) {
    kill_tree(t.pid);
    let _ = t.killer.kill();
}

/// Kill a process and everything it started.
#[cfg(windows)]
fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid {
        let _ = crate::proc::command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).output();
    }
}

/// Kill the process group the PTY child leads (it is a session leader, so
/// whatever it started without job control is in that group).
#[cfg(unix)]
fn kill_tree(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) {
        unsafe {
            libc::killpg(pid, libc::SIGKILL);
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

fn program_stem(program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

/// Program and arguments that run `script` (one or more lines) non-interactively
/// in the user's shell, so the terminal ends when the command does.
fn run_command(setting: &str, script: &str) -> (String, Vec<String>) {
    let (program, mut args) = shell_command(setting);
    let custom = !setting.trim().is_empty();
    match program_stem(&program).as_str() {
        "pwsh" | "powershell" => {
            args.retain(|a| !a.eq_ignore_ascii_case("-NoExit"));
            args.extend(["-Command".to_string(), script.to_string()]);
        }
        "cmd" => {
            let line = script.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" & ");
            args.extend(["/D".to_string(), "/S".to_string(), "/C".to_string(), line]);
        }
        "wsl" => args.extend(["--".to_string(), "bash".to_string(), "-lc".to_string(), script.to_string()]),
        _ => {
            // The default Unix shell is started with -l already; a custom one keeps its own flags.
            if custom && !args.iter().any(|a| a == "-l" || a == "--login") {
                args.push("-l".into());
            }
            args.extend(["-c".to_string(), script.to_string()]);
        }
    }
    (program, args)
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

#[allow(clippy::too_many_arguments)]
pub fn open(
    terms: &Arc<Terminals>,
    id: String,
    cwd: &str,
    shell_setting: &str,
    run: Option<&str>,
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
    let (program, args) = match run.map(str::trim).filter(|r| !r.is_empty()) {
        Some(script) => run_command(shell_setting, &script.replace("\r\n", "\n")),
        None => shell_command(shell_setting),
    };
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
    let pid = child.process_id();
    terms.map.lock().insert(id.clone(), Arc::new(Mutex::new(Term { master: pair.master, writer, killer, pid })));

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

    #[test]
    fn run_commands_per_shell() {
        let (_, a) = run_command("pwsh -NoLogo -NoExit", "npm i\nnpm run dev");
        assert_eq!(a, vec!["-NoLogo", "-Command", "npm i\nnpm run dev"]);
        let (_, a) = run_command("cmd.exe", "npm i\n\nnpm run dev");
        assert_eq!(a, vec!["/D", "/S", "/C", "npm i & npm run dev"]);
        let (_, a) = run_command("wsl.exe -d Ubuntu", "make");
        assert_eq!(a, vec!["-d", "Ubuntu", "--", "bash", "-lc", "make"]);
        let (_, a) = run_command("zsh", "make");
        assert_eq!(a, vec!["-l", "-c", "make"]);
        let (_, a) = run_command("bash --login -i", "make");
        assert_eq!(a, vec!["--login", "-i", "-c", "make"]);
    }

    /// Processes of a group that are still running (killed orphans may stay zombies
    /// until whatever adopted them reaps them).
    #[cfg(target_os = "linux")]
    fn live_in_group(pgid: u32) -> Vec<String> {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read_to_string(e.path().join("stat")).ok())
            .filter(|st| {
                // pid (comm) state ppid pgrp …
                let rest = st.rsplit_once(')').map(|x| x.1).unwrap_or("");
                let f: Vec<&str> = rest.split_whitespace().collect();
                f.len() > 2 && f[2] == pgid.to_string() && f[0] != "Z"
            })
            .collect()
    }

    /// A run terminal ends with its command; stopping kills what the command started.
    #[cfg(target_os = "linux")]
    #[test]
    fn stop_kills_the_run_and_its_children() {
        let terms = Arc::new(Terminals::default());
        let (tx, rx) = mpsc::channel::<String>();
        let ch: Channel<TermEvent> = Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(j) = body {
                let _ = tx.send(j);
            }
            Ok(())
        });
        // The child ignores SIGINT, so only the forced kill can stop it.
        let script = "sh -c 'trap \"\" INT; echo started; sleep 30' & wait";
        open(&terms, "t1".into(), "/tmp", "/bin/sh", Some(script), 80, 24, ch).unwrap();
        let t0 = Instant::now();
        while !rx.try_iter().any(|m| m.contains("started")) {
            assert!(t0.elapsed() < Duration::from_secs(5), "run did not start");
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid = terms.map.lock().get("t1").and_then(|t| t.lock().pid).unwrap();
        assert!(terms.stop("t1"));
        assert!(!terms.alive("t1"));
        // Nothing of the group survives.
        std::thread::sleep(Duration::from_millis(200));
        assert!(live_in_group(pid).is_empty(), "{:?}", live_in_group(pid));
        assert!(!terms.stop("t1"));
    }

    /// An ordinary command stops on Ctrl+C, without waiting for the forced kill.
    #[cfg(unix)]
    #[test]
    fn stop_uses_ctrl_c_first() {
        let terms = Arc::new(Terminals::default());
        let ch: Channel<TermEvent> = Channel::new(|_| Ok(()));
        open(&terms, "t2".into(), "/tmp", "/bin/sh", Some("echo hi\nsleep 30\necho never"), 80, 24, ch).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let t0 = Instant::now();
        assert!(terms.stop("t2"));
        assert!(t0.elapsed() < STOP_GRACE, "took {:?}", t0.elapsed());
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
