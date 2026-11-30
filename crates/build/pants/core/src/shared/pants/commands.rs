use crate::features::run::model::RunEvent;
use crate::shared::pants::{
    errors::{PantsCommandError, PantsResult},
    models::AllHelpInfo,
};

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;

fn execute_pants_command(cwd: &Path, args: Vec<String>) -> PantsResult<std::process::Output> {
    std::process::Command::new("pants")
        .current_dir(cwd)
        .args(&args)
        .output()
        .map_err(|source| PantsCommandError::ExecutionError {
            command: format!("pants {}", args.join(" ")),
            source,
        })
}

fn execute_checked(cwd: &Path, args: Vec<String>) -> PantsResult<std::process::Output> {
    let command = format!("pants {}", args.join(" "));
    let output = execute_pants_command(cwd, args)?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(PantsCommandError::CommandFailed {
            command,
            status: output
                .status
                .code()
                .map_or_else(|| String::from("signal"), |code| code.to_string()),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        })
    }
}

pub fn pants_help_all(cwd: &Path) -> PantsResult<AllHelpInfo> {
    serde_json::from_slice(&execute_checked(cwd, vec![String::from("help-all")])?.stdout)
        .map_err(PantsCommandError::from)
}

pub fn pants_version(cwd: &Path) -> PantsResult<String> {
    Ok(
        String::from_utf8_lossy(&execute_checked(cwd, vec![String::from("version")])?.stdout)
            .to_string(),
    )
}

pub fn pants_list_targets(cwd: &Path) -> PantsResult<String> {
    Ok(String::from_utf8_lossy(
        &execute_checked(cwd, vec![String::from("list"), String::from("::")])?.stdout,
    )
    .to_string())
}

pub fn pants_list_python_tests(cwd: &Path) -> PantsResult<String> {
    Ok(String::from_utf8_lossy(
        &execute_checked(
            cwd,
            vec![
                String::from("--filter-target-type=python_test"),
                String::from("list"),
                String::from("::"),
            ],
        )?
        .stdout,
    )
    .to_string())
}

/// Runs pants like `execute_pants_command`, reporting each output line as it arrives.
/// Returns the exit status and the full stdout and stderr, exactly as `output()` would.
fn execute_streaming(
    cwd: &Path,
    args: Vec<String>,
    mut on_event: impl FnMut(RunEvent),
) -> PantsResult<(std::process::ExitStatus, String, String)> {
    let command = format!("pants {}", args.join(" "));
    let to_error = |source| PantsCommandError::ExecutionError {
        command: command.clone(),
        source,
    };
    let mut child = Command::new("pants")
        .current_dir(cwd)
        .args(&args)
        // `output()` never let pants read the terminal; keep it that way.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(to_error)?;

    let (tx, rx) = mpsc::channel();
    let readers = [
        forward_lines(child.stdout.take(), false, tx.clone()),
        forward_lines(child.stderr.take(), true, tx),
    ];
    let (mut stdout, mut stderr) = (String::new(), String::new());
    for (is_stderr, line) in rx {
        if is_stderr {
            stderr.push_str(&line);
            on_event(RunEvent::Stderr { line });
        } else {
            stdout.push_str(&line);
            on_event(RunEvent::Stdout { line });
        }
    }
    for reader in readers {
        let _ = reader.join();
    }
    let status = child.wait().map_err(to_error)?;
    on_event(RunEvent::Done {
        success: status.success(),
        exit_code: status.code(),
    });
    Ok((status, stdout, stderr))
}

/// Sends every line (newline kept, invalid UTF-8 replaced) until the pipe closes.
fn forward_lines(
    pipe: Option<impl Read + Send + 'static>,
    is_stderr: bool,
    tx: mpsc::Sender<(bool, String)>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(pipe) = pipe else { return };
        let mut reader = BufReader::new(pipe);
        let mut buffer = Vec::new();
        while matches!(reader.read_until(b'\n', &mut buffer), Ok(read) if read > 0) {
            let line = String::from_utf8_lossy(&buffer).into_owned();
            buffer.clear();
            if tx.send((is_stderr, line)).is_err() {
                return;
            }
        }
    })
}

/// Specs come from the UI, a CLI user or an HTTP client; one starting with `-` would be
/// read by pants as an option, so only addresses are let through.
pub fn check_specs<S: AsRef<str>>(specs: &[S]) -> PantsResult<()> {
    match specs
        .iter()
        .map(AsRef::as_ref)
        .find(|spec| spec.is_empty() || spec.starts_with('-'))
    {
        Some(spec) => Err(PantsCommandError::InvalidRequest(format!(
            "`{spec}` is not a target address"
        ))),
        None => Ok(()),
    }
}

pub fn pants_test_target_streaming(
    cwd: &Path,
    spec: &str,
    on_event: impl FnMut(RunEvent),
) -> PantsResult<(std::process::ExitStatus, String, String)> {
    check_specs(&[spec])?;
    execute_streaming(cwd, vec![String::from("test"), spec.to_string()], on_event)
}

pub fn pants_affected_python_tests(cwd: &Path, spec: &str) -> PantsResult<String> {
    check_specs(&[spec])?;
    Ok(String::from_utf8_lossy(
        &execute_checked(
            cwd,
            vec![
                String::from("dependents"),
                String::from("--transitive"),
                String::from("--closed"),
                spec.to_string(),
            ],
        )?
        .stdout,
    )
    .to_string())
}

pub fn pants_dependencies(cwd: &Path, spec: &str) -> PantsResult<String> {
    check_specs(&[spec])?;
    Ok(String::from_utf8_lossy(
        &execute_checked(cwd, vec![String::from("dependencies"), spec.to_string()])?.stdout,
    )
    .to_string())
}

pub fn pants_goal_streaming(
    cwd: &Path,
    goal: &str,
    specs: &[String],
    on_event: impl FnMut(RunEvent),
) -> PantsResult<(std::process::ExitStatus, String, String)> {
    check_specs(specs)?;
    let mut args = vec![goal.to_string()];
    args.extend_from_slice(specs);
    execute_streaming(cwd, args, on_event)
}

pub fn pants_interactive_goal(cwd: &Path, goal: &str, specs: &[String]) -> PantsResult<bool> {
    check_specs(specs)?;
    let mut args = vec![goal.to_string()];
    args.extend_from_slice(specs);
    std::process::Command::new("pants")
        .current_dir(cwd)
        .args(&args)
        .status()
        .map(|status| status.success())
        .map_err(|source| PantsCommandError::ExecutionError {
            command: format!("pants {}", args.join(" ")),
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_forwarded_line_by_line_keeping_newlines() {
        let (tx, rx) = mpsc::channel();
        forward_lines(Some(std::io::Cursor::new(b"one\ntwo".to_vec())), true, tx)
            .join()
            .unwrap();
        assert_eq!(
            rx.iter().collect::<Vec<_>>(),
            [(true, String::from("one\n")), (true, String::from("two"))]
        );
    }

    #[test]
    fn only_addresses_pass_as_specs() {
        assert!(check_specs(&["src::", "src/a.py:lib", "//:root"]).is_ok());
        assert!(check_specs(&["--pants-config-files=x"]).is_err());
        assert!(check_specs(&[""]).is_err());
    }
}
