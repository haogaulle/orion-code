//! Open a path with an external application (VS Code, file manager…).

use crate::bail;
use crate::error::Result;
use crate::store::Opener;

pub fn reveal(path: &str) -> Result<()> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let p = if cfg!(windows) { path.replace('/', "\\") } else { path.to_string() };
    crate::proc::command(program).arg(p).spawn()?;
    Ok(())
}

pub fn open_with(opener: &Opener, path: &str) -> Result<()> {
    let p = if cfg!(windows) { path.replace('/', "\\") } else { path.to_string() };
    if crate::proc::resolve(&opener.program).is_none() {
        bail!("找不到程序「{}」，请在设置中配置 {} 的启动命令", opener.program, opener.name);
    }
    let args: Vec<String> = opener.args.iter().map(|a| a.replace("{path}", &p)).collect();
    let mut cmd = crate::proc::command(&opener.program);
    cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn()?;
    Ok(())
}

/// Open a web link in the default browser (or mail client). Only http(s) and
/// mailto are allowed, so a link in an agent reply can never launch a program.
pub fn open_url(url: &str) -> Result<()> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")) {
        bail!("不支持的链接：{}", url);
    }
    if url.chars().any(|c| c.is_control()) {
        bail!("链接包含非法字符");
    }
    let mut cmd = if cfg!(windows) {
        // Hands the URL to the registered protocol handler without going through cmd.exe,
        // so `&` and friends in query strings need no escaping.
        let mut c = crate::proc::command("rundll32");
        c.arg("url.dll,FileProtocolHandler").arg(url);
        c
    } else {
        let mut c = crate::proc::command(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        c.arg(url);
        c
    };
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn()?;
    Ok(())
}
