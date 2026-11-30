//! Open a path with an external application (VS Code, ChatGPT, file manager…).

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
