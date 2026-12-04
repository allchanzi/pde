//! Out-of-band alerts when the agent needs the user; never touches the PTY.
use crate::contracts::attention::{AgentState, Rollup};
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// OSC 777/9 desktop notification through the host terminal (works over SSH).
    Terminal,
    /// `notify-send` on this machine.
    System,
    /// BEL only: urgency hint / tmux activity flag.
    Bell,
    Off,
}
impl Delivery {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "terminal" => Self::Terminal,
            "system" => Self::System,
            "bell" => Self::Bell,
            "off" => Self::Off,
            _ => return None,
        })
    }
}

fn plain(text: &str, limit: usize) -> String {
    // `;` separates OSC 777 fields; control characters could end the sequence.
    text.chars()
        .filter(|c| !c.is_control())
        .map(|c| if c == ';' { ',' } else { c })
        .take(limit)
        .collect()
}

pub(crate) fn message(provider: &str, alert: &Rollup) -> (String, String) {
    let who = if alert.agent == "main" {
        provider.to_owned()
    } else {
        format!("{provider} subagent {}", alert.agent)
    };
    let title = match alert.state {
        AgentState::Blocked => format!("{who} needs you"),
        _ => format!("{who} finished"),
    };
    let body = if alert.reason.is_empty() {
        "Open Factory to continue".to_owned()
    } else {
        alert.reason.clone()
    };
    (plain(&title, 80), plain(&body, 160))
}

fn sequence(title: &str, body: &str, tmux: bool, osc9: bool) -> String {
    let inner = if osc9 {
        format!("\x1b]9;{title}: {body}\x07")
    } else {
        format!("\x1b]777;notify;{title};{body}\x07")
    };
    if tmux {
        format!("\x1bPtmux;{}\x1b\\", inner.replace('\x1b', "\x1b\x1b"))
    } else {
        inner
    }
}

pub(crate) fn send(delivery: Delivery, title: &str, body: &str) -> io::Result<()> {
    match delivery {
        Delivery::Off => Ok(()),
        Delivery::Bell => {
            let mut out = io::stdout().lock();
            out.write_all(b"\x07")?;
            out.flush()
        }
        Delivery::Terminal => {
            // iTerm2 and Windows Terminal understand OSC 9; VTE, foot, kitty,
            // WezTerm and Ghostty understand OSC 777.
            let osc9 = std::env::var("TERM_PROGRAM").is_ok_and(|p| p == "iTerm.app")
                || std::env::var_os("WT_SESSION").is_some();
            let tmux = std::env::var_os("TMUX").is_some();
            let mut out = io::stdout().lock();
            out.write_all(sequence(title, body, tmux, osc9).as_bytes())?;
            out.flush()
        }
        Delivery::System => {
            let mut child = std::process::Command::new("notify-send")
                .args(["--app-name=factory", "--", title, body])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()?;
            std::thread::spawn(move || child.wait());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_cannot_be_terminated_by_agent_text() {
        let alert = Rollup {
            state: AgentState::Blocked,
            agent: "main".into(),
            reason: "Approval: rm\x07;\x1b]0;evil".into(),
        };
        let (title, body) = message("claude", &alert);
        assert_eq!(title, "claude needs you");
        assert_eq!(body, "Approval: rm,]0,evil");
        assert_eq!(
            sequence(&title, &body, false, false),
            "\x1b]777;notify;claude needs you;Approval: rm,]0,evil\x07"
        );
        assert!(sequence("a", "b", true, true).starts_with("\x1bPtmux;\x1b\x1b]9;a: b"));
        let done = Rollup {
            state: AgentState::Done,
            agent: "child".into(),
            reason: String::new(),
        };
        assert_eq!(message("codex", &done).0, "codex subagent child finished");
        assert_eq!(Delivery::parse("system"), Some(Delivery::System));
        assert_eq!(Delivery::parse("loud"), None);
    }
}
