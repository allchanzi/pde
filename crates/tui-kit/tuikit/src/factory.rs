//! Hand-off of a task to Factory, the agents' design workflow, as a new workflow.

/// Largest brief `factory brief` accepts is 64 KiB; longer text is cut with a note.
const FACTORY_BRIEF: usize = 60 * 1024;

/// Starts a new Factory workflow in `project` from `brief` (`factory brief`); the
/// project's previous workflow is archived by Factory. Ok is Factory's reply, Err its error.
pub fn ship_to_factory(project: &std::path::Path, brief: &str) -> Result<String, String> {
    let brief = fit(brief, FACTORY_BRIEF);
    let out = std::process::Command::new("factory")
        // The subcommand goes first: factory reads a leading option as its TUI's.
        .arg("brief")
        .arg("--project")
        .arg(project)
        // `=` keeps a brief starting with `-` a value.
        .args(["--yes", &format!("--brief={brief}")])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("Could not run factory: {e}"))?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        Err(text(&out.stderr))
    }
}

/// `brief` cut to at most `max` bytes at a char boundary, plus a note when cut.
fn fit(brief: &str, max: usize) -> String {
    if brief.len() <= max {
        return brief.to_owned();
    }
    let mut end = max;
    while !brief.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… (cut to fit Factory's brief limit)\n", &brief[..end])
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_briefs_are_cut_at_a_char_boundary() {
        assert_eq!(super::fit("abc", 3), "abc");
        assert!(super::fit("a▶b", 2).starts_with("a\n… (cut"));
    }
}
