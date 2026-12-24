//! Notifications on this computer.

use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::parse::clean;

const LIMIT: Duration = Duration::from_secs(10);
const TITLE: &str = "Haldir";

/// The text is an argument of a fixed script, never a part of it.
const SCRIPT: [&str; 3] =
    ["on run argv", "display notification (item 2 of argv) with title (item 1 of argv)", "end run"];

pub async fn notify(text: &str) -> Result<(), String> {
    let mut command;
    if cfg!(target_os = "macos") {
        command = Command::new("osascript");
        for line in SCRIPT {
            command.args(["-e", line]);
        }
        command.args([TITLE, text]);
    } else {
        // The text may hold markup, the title may not.
        let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        command = Command::new("notify-send");
        command.args(["--app-name", "Haldir Dashboard", "--", TITLE, &text]);
    }
    let program = command.as_std().get_program().to_string_lossy().into_owned();
    command.stdin(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(LIMIT, command.output()).await;
    let output = output.map_err(|_| format!("`{program}` did not finish"))?;
    let output = output.map_err(|err| format!("`{program}` cannot start: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&output.stderr);
    Err(format!("`{program}` failed: {}", clean(why.trim(), 200)))
}
