//! Clipboard and browser. Over SSH the browser is not opened on the remote
//! machine; the URL is shown and copied through OSC 52 instead.
use std::io::Write;
use std::process::{Command, Stdio};

use forge_core::shared::system::over_ssh;

/// How a text reached the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    Tool(&'static str),
    /// Sent as an OSC 52 escape; the terminal decides whether to accept it.
    Terminal,
}

/// Copies `text`. Returns the OSC 52 sequence to write when no tool worked.
pub fn copy(text: &str) -> (Copied, Option<String>) {
    if !over_ssh() {
        let tools: &[(&'static str, &[&str], bool)] = &[
            (
                "wl-copy",
                &[],
                std::env::var_os("WAYLAND_DISPLAY").is_some(),
            ),
            (
                "xclip",
                &["-selection", "clipboard"],
                std::env::var_os("DISPLAY").is_some(),
            ),
            (
                "xsel",
                &["--clipboard", "--input"],
                std::env::var_os("DISPLAY").is_some(),
            ),
            ("pbcopy", &[], cfg!(target_os = "macos")),
        ];
        for (tool, args, usable) in tools {
            if *usable && pipe_to(tool, args, text) {
                return (Copied::Tool(tool), None);
            }
        }
    }
    (Copied::Terminal, Some(osc52(text)))
}

fn pipe_to(program: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    wrote && child.wait().is_ok_and(|status| status.success())
}

pub fn osc52(text: &str) -> String {
    let seq = format!("\u{1b}]52;c;{}\u{7}", base64(text.as_bytes()));
    // tmux needs the escape wrapped to pass it to the outer terminal.
    if std::env::var_os("TMUX").is_some() {
        format!(
            "\u{1b}Ptmux;{}\u{1b}\\",
            seq.replace('\u{1b}', "\u{1b}\u{1b}")
        )
    } else {
        seq
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Opens `url` in the local browser. Returns an explanation when it cannot.
pub fn open_web(url: &str) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(format!("not a web URL: {url}"));
    }
    if over_ssh() {
        return Err("running over SSH: the browser would open on the remote machine".into());
    }
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        // Reap the opener when it exits, or it stays a zombie until gtui quits.
        .map(|mut child| drop(std::thread::spawn(move || child.wait())))
        .map_err(|e| format!("{program}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
