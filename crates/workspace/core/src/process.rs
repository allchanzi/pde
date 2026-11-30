use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::Event;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExternalCommand {
    PdeUpdate(Vec<String>),
    Projects(Vec<String>),
    Program { program: String, args: Vec<String> },
}

impl ExternalCommand {
    pub fn script_path<'a>(&'a self, root: &'a Path) -> std::path::PathBuf {
        match self {
            Self::PdeUpdate(_) => root.join("bin/pde-update"),
            Self::Projects(_) => root.join("bin/core/pde/projects"),
            Self::Program { program, .. } => program.into(),
        }
    }

    pub fn args(&self) -> &[String] {
        match self {
            Self::PdeUpdate(args) | Self::Projects(args) | Self::Program { args, .. } => args,
        }
    }
}

/// Runs the command on the caller's terminal (interactive: attach, open).
pub fn run(root: &Path, command: &ExternalCommand) -> Result<std::process::ExitStatus> {
    let script = command.script_path(root);
    Command::new(&script)
        .args(command.args())
        .status()
        .with_context(|| format!("failed to run {}", script.display()))
}

/// Runs the command without a terminal and reports each output line as it arrives.
pub fn run_streaming(
    root: &Path,
    command: &ExternalCommand,
    mut on_event: impl FnMut(Event),
) -> Result<ExitStatus> {
    let script = command.script_path(root);
    let mut child = Command::new(&script)
        .args(command.args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to run {}", script.display()))?;
    let (sender, events) = mpsc::channel();
    let readers = [
        forward_lines(child.stdout.take(), false, sender.clone()),
        forward_lines(child.stderr.take(), true, sender),
    ];
    for event in events {
        on_event(event);
    }
    for reader in readers.into_iter().flatten() {
        let _ = reader.join();
    }
    child
        .wait()
        .with_context(|| format!("failed to wait for {}", script.display()))
}

fn forward_lines(
    pipe: Option<impl Read + Send + 'static>,
    stderr: bool,
    sender: mpsc::Sender<Event>,
) -> Option<thread::JoinHandle<()>> {
    let pipe = pipe?;
    Some(thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if sender.send(Event::Output { line, stderr }).is_err() {
                break;
            }
        }
    }))
}

/// Rejects values a script would read as a flag. Front ends taking untrusted input call this.
pub fn check_arg<'a>(label: &str, value: &'a str) -> Result<&'a str> {
    if value.trim().is_empty() {
        bail!("{label} is required");
    }
    if value.starts_with('-') {
        bail!("{label} must not start with '-'");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_reports_stdout_and_stderr_lines() {
        let command = ExternalCommand::Program {
            program: "sh".into(),
            args: vec!["-c".into(), "echo out; echo err >&2; exit 3".into()],
        };
        let mut events = vec![];
        let status = run_streaming(Path::new("."), &command, |event| events.push(event)).unwrap();
        assert_eq!(status.code(), Some(3));
        assert!(events.contains(&Event::Output {
            line: "out".into(),
            stderr: false
        }));
        assert!(events.contains(&Event::Output {
            line: "err".into(),
            stderr: true
        }));
    }

    #[test]
    fn flags_and_empty_values_are_rejected() {
        assert!(check_arg("slug", "--force").is_err());
        assert!(check_arg("slug", " ").is_err());
        assert_eq!(check_arg("slug", "demo").unwrap(), "demo");
    }
}
