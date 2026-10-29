// Copy to the clipboard: OSC 52 to the terminal, plus the platform tool, because multiplexers
// often drop OSC 52. SCRIBE_CLIPBOARD=osc52 skips the tool (the smoke test uses it).
use std::io::Write;
use std::process::{Command, Stdio};

use base64::Engine;

/// The OSC 52 set-clipboard sequence.
pub fn osc52(text: &str) -> String {
    format!(
        "\x1b]52;c;{}\x07",
        base64::engine::general_purpose::STANDARD.encode(text)
    )
}

/// The platform clipboard command, or None.
pub fn clipboard_tool(env: impl Fn(&str) -> Option<String>) -> Option<(String, Vec<String>)> {
    if env("SCRIBE_CLIPBOARD").as_deref() == Some("osc52") {
        return None;
    }
    if cfg!(target_os = "macos") {
        return Some(("pbcopy".into(), Vec::new()));
    }
    if env("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        return Some(("wl-copy".into(), Vec::new()));
    }
    if env("DISPLAY").is_some_and(|v| !v.is_empty()) {
        return Some((
            "xclip".into(),
            vec!["-selection".into(), "clipboard".into()],
        ));
    }
    None
}

/// Pipe `text` into the clipboard tool. Err says why it did not take it.
pub fn copy_with_tool(text: &str, tool: &(String, Vec<String>)) -> Result<(), String> {
    let (program, args) = tool;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("{program} not found")
            } else {
                format!("{program}: {e}")
            }
        })?;
    let written = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(text.as_bytes()));
    let status = child.wait().map_err(|e| format!("{program}: {e}"))?;
    if let Some(Err(e)) = written {
        return Err(format!("{program}: {e}"));
    }
    if !status.success() {
        return Err(format!("{program} failed ({status})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc52_carries_base64() {
        assert_eq!(osc52("hi"), "\x1b]52;c;aGk=\x07");
        assert_eq!(
            clipboard_tool(|k| (k == "SCRIBE_CLIPBOARD").then(|| "osc52".to_string())),
            None
        );
    }
}
