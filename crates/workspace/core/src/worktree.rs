use std::{collections::BTreeSet, path::Path, process::Command};

use anyhow::{Result, bail};

use crate::process::ExternalCommand;

/// Local and `origin` branches of the repository at `path`, sorted and deduplicated.
pub fn list_branches(path: &Path) -> Result<Vec<String>> {
    let output = Command::new("git")
        .args([
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/remotes/origin",
        ])
        .current_dir(path)
        .output()?;
    if !output.status.success() {
        bail!(
            "Cannot list branches: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let branches = parse_branches(&String::from_utf8_lossy(&output.stdout));
    if branches.is_empty() {
        bail!("No branches found. Create an initial commit first.");
    }
    Ok(branches)
}

pub fn valid_branch_name(path: &Path, name: &str) -> Result<bool> {
    let name = name.trim();
    Ok(!name.is_empty()
        && Command::new("git")
            .args(["check-ref-format", "--branch", name])
            .current_dir(path)
            .output()?
            .status
            .success())
}

/// Checks an open or create request the way the worktree dialog does.
pub fn check_open(path: &Path, branch: &str, new_branch: Option<&str>) -> Result<()> {
    let branches = list_branches(path)?;
    if !branches.iter().any(|item| item == branch) {
        bail!("Unknown branch {branch}");
    }
    if let Some(name) = new_branch {
        if !valid_branch_name(path, name)? {
            bail!("Enter a valid Git branch name.");
        }
        if branches.iter().any(|item| item == name.trim()) {
            bail!("Branch already exists. Choose a new name or open it from the branch picker.");
        }
    }
    Ok(())
}

/// Opens `branch`, or creates the worktree `new_branch` from `branch` when given.
pub fn open_command(slug: &str, branch: &str, new_branch: Option<&str>) -> ExternalCommand {
    let mut args = vec!["open".into(), slug.into(), "-b".into()];
    if let Some(name) = new_branch {
        args.extend([name.trim().into(), "--from".into(), branch.into()]);
    } else {
        args.push(branch.into());
    }
    ExternalCommand::Projects(args)
}

fn parse_branches(raw: &str) -> Vec<String> {
    raw.lines()
        .filter_map(|line| {
            line.strip_prefix("refs/heads/").or_else(|| {
                line.strip_prefix("refs/remotes/origin/")
                    .filter(|branch| *branch != "HEAD")
            })
        })
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_merge_local_and_origin_without_head() {
        assert_eq!(
            parse_branches(
                "refs/heads/main\nrefs/remotes/origin/main\nrefs/remotes/origin/HEAD\nrefs/remotes/origin/feature/x\n"
            ),
            vec!["feature/x", "main"]
        );
    }
}
