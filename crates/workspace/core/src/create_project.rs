use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{Event, process::check_arg};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateProjectSpec {
    pub edit_slug: Option<String>,
    pub name: String,
    pub path: String,
    pub base_branch: String,
    pub multiplexer: String,
    pub capabilities: Vec<String>,
    pub layout: Vec<LayoutTab>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutTab {
    pub name: String,
    pub rows: Vec<LayoutRow>,
    #[serde(default)]
    pub preset: Option<LayoutPreset>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutPreset {
    Ide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutRow {
    pub ratio: u16,
    pub panes: Vec<LayoutPane>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutPane {
    pub ratio: u16,
    pub command: String,
}

/// The registered settings of an existing project, as `projects inspect` reports them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub name: String,
    pub path: String,
    pub base_branch: String,
    pub multiplexer: Option<String>,
    pub capabilities: Vec<String>,
}

/// Registers (or, with `edit_slug`, updates) the project and writes its layouts.
pub fn create_project(
    root: &Path,
    spec: &CreateProjectSpec,
    mut progress: impl FnMut(Event),
) -> Result<String> {
    if let Some(slug) = &spec.edit_slug {
        progress(step(format!("Saving project {slug}")));
        let mut args = vec![
            "edit".to_string(),
            slug.clone(),
            "--name".into(),
            spec.name.clone(),
            "--path".into(),
            spec.path.clone(),
            "--base-branch".into(),
            spec.base_branch.clone(),
            "--multiplexer".into(),
            spec.multiplexer.clone(),
            "--clear-capabilities".into(),
        ];
        for capability in &spec.capabilities {
            args.extend(["--capability".into(), capability.clone()]);
        }
        let output = Command::new(root.join("bin/core/pde/projects"))
            .args(args)
            .output()?;
        if !output.status.success() {
            bail!(
                "Cannot save project: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        // An unreadable layout is only replaced when the form changed it from the default.
        if spec.layout != load_layout(slug).unwrap_or_else(default_layout) {
            progress(step("Writing tmux and zellij layouts".into()));
            write_custom_layouts(slug, &spec.layout)?;
        }
        return Ok(slug.clone());
    }
    let slug = slugify(&spec.name);
    let mut args = vec![
        "register".into(),
        spec.name.clone(),
        spec.path.clone(),
        "--slug".into(),
        slug.clone(),
        "--base-branch".into(),
        spec.base_branch.clone(),
        "--multiplexer".into(),
        spec.multiplexer.clone(),
        "--layout-variant".into(),
        "custom".into(),
    ];
    for capability in &spec.capabilities {
        args.push("--capability".into());
        args.push(capability.clone());
    }
    progress(step(format!("Registering project {slug}")));
    let output = Command::new(root.join("bin/core/pde/projects"))
        .args(args)
        .output()
        .context("failed to register project")?;
    if !output.status.success() {
        bail!(
            "project registration failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    progress(step("Writing tmux and zellij layouts".into()));
    write_custom_layouts(&slug, &spec.layout)?;
    Ok(slug)
}

fn step(message: String) -> Event {
    Event::Step { message }
}

pub fn default_layout() -> Vec<LayoutTab> {
    vec![LayoutTab {
        name: "terminal".into(),
        rows: vec![LayoutRow {
            ratio: 1,
            panes: vec![LayoutPane {
                ratio: 1,
                command: String::new(),
            }],
        }],
        preset: None,
    }]
}

pub fn default_path(name: &str) -> String {
    let base = env::var("PDE_PROJECTS_DIR").unwrap_or_else(|_| {
        format!(
            "{}/projects",
            env::var("HOME").unwrap_or_else(|_| ".".into())
        )
    });
    format!("{}/{}", base, slugify(name))
}

fn slugify(value: &str) -> String {
    let slug = value
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "project".into()
    } else {
        slug
    }
}

fn write_custom_layouts(slug: &str, tabs: &[LayoutTab]) -> Result<()> {
    write_zellij_layout(slug, tabs)?;
    write_tmux_layout(slug, tabs)?;
    let path = layout_json_path(slug);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, serde_json::to_string_pretty(tabs)? + "\n")?;
    Ok(())
}

/// The editable layout of a project: saved by pde since layouts are stored, otherwise read back
/// from the zellij layout pde generated. `None` when neither exists or the file was hand-made.
pub fn load_layout(slug: &str) -> Option<Vec<LayoutTab>> {
    if let Ok(json) = fs::read_to_string(layout_json_path(slug)) {
        return serde_json::from_str(&json).ok();
    }
    let kdl = fs::read_to_string(
        home()
            .join(".config/zellij/layouts")
            .join(format!("{slug}.kdl")),
    );
    parse_zellij_layout(&kdl.ok()?)
}

fn layout_json_path(slug: &str) -> PathBuf {
    home()
        .join(".config/pde/layouts")
        .join(format!("{slug}.json"))
}

/// One KDL node of a layout pde wrote: its header line and the nodes inside its braces.
#[derive(Debug, Default)]
struct KdlNode {
    header: String,
    children: Vec<KdlNode>,
}

impl KdlNode {
    fn attr(&self, key: &str) -> Option<String> {
        let start = self.header.find(&format!("{key}=\""))? + key.len() + 1;
        kdl_string(&self.header[start..])
    }
}

/// Reads a quoted KDL string at the start of `text`, undoing `escape_kdl`.
fn kdl_string(text: &str) -> Option<String> {
    let mut chars = text.strip_prefix('"')?.chars();
    let mut value = String::new();
    while let Some(character) = chars.next() {
        match character {
            '"' => return Some(value),
            '\\' => value.push(chars.next()?),
            _ => value.push(character),
        }
    }
    None
}

fn kdl_tree(text: &str) -> KdlNode {
    let mut stack = vec![KdlNode::default()];
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line == "}" {
            if stack.len() > 1 {
                let node = stack.pop().unwrap();
                stack.last_mut().unwrap().children.push(node);
            }
        } else if let Some(header) = line.strip_suffix('{') {
            stack.push(KdlNode {
                header: header.trim().into(),
                children: vec![],
            });
        } else {
            stack.last_mut().unwrap().children.push(KdlNode {
                header: line.into(),
                children: vec![],
            });
        }
    }
    while stack.len() > 1 {
        let node = stack.pop().unwrap();
        stack.last_mut().unwrap().children.push(node);
    }
    stack.pop().unwrap()
}

/// Inverse of `zellij_layout` for the shapes it writes; anything else yields `None`.
fn parse_zellij_layout(text: &str) -> Option<Vec<LayoutTab>> {
    let root = kdl_tree(text);
    let layout = root.children.iter().find(|node| node.header == "layout")?;
    let tabs = layout
        .children
        .iter()
        .filter(|node| node.header.starts_with("tab name="))
        .enumerate()
        .map(|(index, tab)| {
            let [top] = tab.children.as_slice() else {
                return None;
            };
            let name = tab.attr("name")?;
            // Layouts written before tabs were numbered have no prefix.
            let name = name
                .strip_prefix(&format!("{} ", index + 1))
                .map(str::to_string)
                .unwrap_or(name);
            if top.attr("split_direction").as_deref() == Some("vertical")
                && top
                    .children
                    .iter()
                    .any(|child| child.attr("split_direction").is_some())
            {
                return parse_ide_tab(name, top);
            }
            let rows = match top.attr("split_direction").as_deref() {
                None if top.header.starts_with("pane stacked=true") => vec![LayoutRow {
                    ratio: 1,
                    panes: parse_panes(&top.children)?,
                }],
                Some("horizontal") => top
                    .children
                    .iter()
                    .map(parse_row)
                    .collect::<Option<Vec<_>>>()?,
                Some("vertical") => vec![LayoutRow {
                    ratio: 1,
                    panes: parse_panes(&top.children)?,
                }],
                _ => vec![LayoutRow {
                    ratio: 1,
                    panes: vec![LayoutPane {
                        ratio: 1,
                        ..parse_pane(top)?
                    }],
                }],
            };
            let ratios = reduce(rows.iter().map(|row| row.ratio).collect());
            let rows = rows
                .into_iter()
                .zip(ratios)
                .map(|(row, ratio)| LayoutRow { ratio, ..row })
                .collect();
            Some(LayoutTab {
                name,
                rows,
                preset: None,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (!tabs.is_empty()).then_some(tabs)
}

fn parse_ide_tab(name: String, top: &KdlNode) -> Option<LayoutTab> {
    let [editor, side] = top.children.as_slice() else {
        return None;
    };
    let [ai, terminal] = side.children.as_slice() else {
        return None;
    };
    let mut tab = ide_tab();
    tab.name = name;
    tab.rows[0].panes[0].command = parse_pane(editor)?.command;
    tab.rows[0].panes[1].command = parse_pane(ai)?.command;
    tab.rows[1].panes[1].command = parse_pane(terminal)?.command;
    Some(tab)
}

fn parse_row(node: &KdlNode) -> Option<LayoutRow> {
    let ratio = size(node)?;
    let panes = if node.attr("split_direction").as_deref() == Some("vertical") {
        parse_panes(&node.children)?
    } else {
        vec![LayoutPane {
            ratio: 1,
            ..parse_pane(node)?
        }]
    };
    Some(LayoutRow { ratio, panes })
}

fn parse_panes(nodes: &[KdlNode]) -> Option<Vec<LayoutPane>> {
    let panes = nodes.iter().map(parse_pane).collect::<Option<Vec<_>>>()?;
    let ratios = reduce(panes.iter().map(|pane| pane.ratio).collect());
    Some(
        panes
            .into_iter()
            .zip(ratios)
            .map(|(pane, ratio)| LayoutPane { ratio, ..pane })
            .collect(),
    )
}

fn parse_pane(node: &KdlNode) -> Option<LayoutPane> {
    if !node.header.starts_with("pane") || node.attr("split_direction").is_some() {
        return None;
    }
    let command = match (node.attr("command").as_deref(), node.children.as_slice()) {
        (None, []) => String::new(),
        (Some("zsh"), [args]) => kdl_string(args.header.strip_prefix("args \"-lc\" ")?)?
            .strip_suffix("; exec \"$SHELL\" -l")?
            .into(),
        _ => return None,
    };
    Some(LayoutPane {
        ratio: size(node).unwrap_or(1),
        command,
    })
}

fn size(node: &KdlNode) -> Option<u16> {
    node.attr("size")?.strip_suffix('%')?.parse().ok()
}

/// Percentages back to the smallest ratios `percentages` turns into them again,
/// e.g. 50/50 -> 1/1, 33/33/34 -> 1/1/1, 65/35 -> 13/7.
fn reduce(percents: Vec<u16>) -> Vec<u16> {
    let min = u32::from(percents.iter().copied().min().unwrap_or(1).max(1));
    (1..=20)
        .map(|scale| {
            percents
                .iter()
                .map(|percent| ((2 * u32::from(*percent) * scale + min) / (2 * min)).max(1) as u16)
                .collect::<Vec<_>>()
        })
        .find(|ratios| percentages(ratios.iter().copied()) == percents)
        .unwrap_or(percents)
}

/// Swap layouts cycled with [Alt z]: two-pane tabs (4 panes counting the bars) switch between
/// side by side and stacked. Side by side comes first because such tabs start stacked.
const ZELLIJ_SWAP_LAYOUTS: &str = r#"
    tab_template name="ui" {
        pane size=1 borderless=true {
            plugin location="tab-bar"
        }
        children
        pane size=2 borderless=true {
            plugin location="status-bar"
        }
    }
    swap_tiled_layout name="side-by-side" {
        ui exact_panes=4 {
            pane split_direction="vertical" {
                children
            }
        }
    }
    swap_tiled_layout name="stacked" {
        ui exact_panes=4 {
            pane stacked=true {
                children
            }
        }
    }"#;

fn write_zellij_layout(slug: &str, tabs: &[LayoutTab]) -> Result<()> {
    let path = home()
        .join(".config/zellij/layouts")
        .join(format!("{slug}.kdl"));
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, zellij_layout(tabs).join("\n") + "\n")?;
    Ok(())
}

fn zellij_layout(tabs: &[LayoutTab]) -> Vec<String> {
    let mut lines = vec![
        "layout {".to_string(),
        "    default_tab_template {".into(),
        "        pane size=1 borderless=true {".into(),
        "            plugin location=\"tab-bar\"".into(),
        "        }".into(),
        "        children".into(),
        "        pane size=2 borderless=true {".into(),
        "            plugin location=\"status-bar\"".into(),
        "        }".into(),
        "    }".into(),
        "".into(),
    ];
    for (idx, tab) in tabs.iter().enumerate() {
        lines.push(format!(
            "    tab name=\"{}\"{} {{",
            // The tab bar shows names only, so the number says which Alt+N jumps here.
            escape_kdl(&format!("{} {}", idx + 1, tab.name)),
            if idx == 0 { " focus=true" } else { "" }
        ));
        if tab.preset == Some(LayoutPreset::Ide) {
            lines.extend(zellij_ide_tab(tab));
        } else if tab.rows.len() == 1 && tab.rows[0].panes.len() > 1 {
            lines.extend(zellij_stacked(&tab.rows[0]));
        } else if tab.rows.len() > 1 {
            lines.push("        pane split_direction=\"horizontal\" {".into());
            let row_percentages = percentages(tab.rows.iter().map(|row| row.ratio));
            for (row, row_percentage) in tab.rows.iter().zip(row_percentages) {
                lines.extend(zellij_row(row, row_percentage, 12));
            }
            lines.push("        }".into());
        } else {
            lines.extend(zellij_row(&tab.rows[0], 100, 8));
        }
        lines.push("    }".into());
    }
    lines.extend(ZELLIJ_SWAP_LAYOUTS.lines().map(String::from));
    lines.push("}".into());
    lines
}

fn zellij_ide_tab(tab: &LayoutTab) -> Vec<String> {
    let editor = tab
        .rows
        .first()
        .and_then(|row| row.panes.first())
        .map(|pane| pane.command.as_str())
        .unwrap_or("${EDITOR:-nvim} .");
    let ai = tab
        .rows
        .first()
        .and_then(|row| row.panes.get(1))
        .map(|pane| pane.command.as_str())
        .unwrap_or(ai_command());
    let terminal = tab
        .rows
        .get(1)
        .and_then(|row| row.panes.get(1))
        .map(|pane| pane.command.as_str())
        .unwrap_or("");
    let mut lines = vec![
        "        pane split_direction=\"vertical\" {".into(),
        format!(
            "            pane name=\"{}\" command=\"zsh\" size=\"65%\" {{",
            escape_kdl(&program_name(editor))
        ),
        format!(
            "                args \"-lc\" \"{}; exec \\\"$SHELL\\\" -l\"",
            escape_kdl(editor)
        ),
        "            }".into(),
        "            pane split_direction=\"horizontal\" size=\"35%\" {".into(),
        format!(
            "                pane name=\"{}\" command=\"zsh\" size=\"60%\" {{",
            escape_kdl(&program_name(ai))
        ),
        format!(
            "                    args \"-lc\" \"{}; exec \\\"$SHELL\\\" -l\"",
            escape_kdl(ai)
        ),
        "                }".into(),
    ];
    if terminal.trim().is_empty() {
        lines.push("                pane name=\"shell\" size=\"40%\"".into());
    } else {
        lines.extend([
            format!(
                "                pane name=\"{}\" command=\"zsh\" size=\"40%\" {{",
                escape_kdl(&program_name(terminal))
            ),
            format!(
                "                    args \"-lc\" \"{}; exec \\\"$SHELL\\\" -l\"",
                escape_kdl(terminal)
            ),
            "                }".into(),
        ]);
    }
    lines.extend(["            }".into(), "        }".into()]);
    lines
}

/// Panes side by side start stacked (the first open, the others title lines) so they stay
/// usable in a narrow terminal; [Alt z] puts two of them side by side.
fn zellij_stacked(row: &LayoutRow) -> Vec<String> {
    let mut lines = vec!["        pane stacked=true {".to_string()];
    let pane_percentages = percentages(row.panes.iter().map(|pane| pane.ratio));
    for (index, (pane, percentage)) in row.panes.iter().zip(pane_percentages).enumerate() {
        let mut pane_lines = zellij_pane(pane, percentage, 12);
        if index == 0 {
            pane_lines[0] = pane_lines[0].replacen("pane", "pane expanded=true", 1);
        }
        lines.extend(pane_lines);
    }
    lines.push("        }".into());
    lines
}

fn zellij_row(row: &LayoutRow, row_percentage: u16, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    if row.panes.len() > 1 {
        let mut lines = vec![format!(
            "{pad}pane split_direction=\"vertical\" size=\"{row_percentage}%\" {{"
        )];
        let pane_percentages = percentages(row.panes.iter().map(|pane| pane.ratio));
        for (pane, pane_percentage) in row.panes.iter().zip(pane_percentages) {
            lines.extend(zellij_pane(pane, pane_percentage, indent + 4));
        }
        lines.push(format!("{pad}}}"));
        lines
    } else {
        zellij_pane(&row.panes[0], row_percentage, indent)
    }
}

fn zellij_pane(pane: &LayoutPane, percentage: u16, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    if pane.command.is_empty() {
        return vec![format!("{pad}pane name=\"shell\" size=\"{percentage}%\"")];
    }
    vec![
        format!(
            "{pad}pane name=\"{}\" command=\"zsh\" size=\"{percentage}%\" {{",
            escape_kdl(&program_name(&pane.command))
        ),
        format!(
            "{pad}    args \"-lc\" \"{}; exec \\\"$SHELL\\\" -l\"",
            escape_kdl(&pane.command)
        ),
        format!("{pad}}}"),
    ]
}

fn write_tmux_layout(slug: &str, tabs: &[LayoutTab]) -> Result<()> {
    let path = home().join(".config/tmux").join(format!("{slug}.sh"));
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, tmux_layout(tabs).join("\n") + "\n")?;
    Ok(())
}

/// Panes are addressed by the ids tmux prints (`-P -F`), never by number, so the
/// script works whatever `base-index` / `pane-base-index` the user has set.
fn tmux_layout(tabs: &[LayoutTab]) -> Vec<String> {
    const PRINT: &str = "-P -F '#{pane_id}'";
    let mut lines = vec![
        "setup_tmux_layout() {".to_string(),
        "  local session=\"$1\"".into(),
        "  local project_dir=\"$2\"".into(),
        "  local pane first".into(),
    ];
    for (idx, tab) in tabs.iter().enumerate() {
        let name = shell_quote(&tab.name);
        if idx == 0 {
            lines.push(format!(
                "  pane=$(tmux new-session -d {PRINT} -s \"$session\" -n {name} -c \"$project_dir\")"
            ));
            lines.push("  first=\"$pane\"".into());
        } else {
            lines.push(format!(
                "  pane=$(tmux new-window {PRINT} -t \"$session\": -n {name} -c \"$project_dir\")"
            ));
        }
        if tab.preset == Some(LayoutPreset::Ide) {
            lines.extend(tmux_ide_tab(tab));
            continue;
        }
        for (row_idx, row) in tab.rows.iter().enumerate() {
            for (col_idx, pane) in row.panes.iter().enumerate() {
                let direction = match (row_idx, col_idx) {
                    (0, 0) => None,
                    (_, 0) => Some("-v"),
                    _ => Some("-h"),
                };
                if let Some(direction) = direction {
                    lines.push(format!(
                        "  pane=$(tmux split-window {direction} {PRINT} -t \"$pane\" -c \"$project_dir\")"
                    ));
                }
                if !pane.command.is_empty() {
                    lines.push(format!(
                        "  tmux send-keys -t \"$pane\" {} C-m",
                        shell_quote(&pane.command)
                    ));
                }
            }
        }
        lines.push("  tmux select-layout -t \"$pane\" tiled >/dev/null 2>&1 || true".into());
    }
    lines.extend(["  tmux select-window -t \"$first\"".into(), "}".into()]);
    lines
}

fn tmux_ide_tab(tab: &LayoutTab) -> Vec<String> {
    let editor = tab
        .rows
        .first()
        .and_then(|row| row.panes.first())
        .map(|pane| pane.command.as_str())
        .unwrap_or("${EDITOR:-nvim} .");
    let ai = tab
        .rows
        .first()
        .and_then(|row| row.panes.get(1))
        .map(|pane| pane.command.as_str())
        .unwrap_or(ai_command());
    let terminal = tab
        .rows
        .get(1)
        .and_then(|row| row.panes.get(1))
        .map(|pane| pane.command.as_str())
        .unwrap_or("");
    let mut lines = vec![
        format!("  tmux send-keys -t \"$pane\" {} C-m", shell_quote(editor)),
        "  pane=$(tmux split-window -h -p 35 -P -F '#{pane_id}' -t \"$pane\" -c \"$project_dir\")"
            .into(),
        format!("  tmux send-keys -t \"$pane\" {} C-m", shell_quote(ai)),
        "  pane=$(tmux split-window -v -p 40 -P -F '#{pane_id}' -t \"$pane\" -c \"$project_dir\")"
            .into(),
    ];
    if !terminal.trim().is_empty() {
        lines.push(format!(
            "  tmux send-keys -t \"$pane\" {} C-m",
            shell_quote(terminal)
        ));
    }
    lines
}

fn escape_kdl(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}
fn home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn editor_tab() -> LayoutTab {
    command_tab("editor", "${EDITOR:-nvim} .")
}

/// Tabs named by role, so the tool behind a role can change without renaming the tab.
pub fn full_development_layout() -> Vec<LayoutTab> {
    vec![
        command_tab("terminal", ""),
        ide_tab(),
        split_tab("forge", &["gtui", "lazygit"]),
        command_tab("factory", "factory"),
        command_tab("api", "rtui . --changed"),
        command_tab("package-manager", "pantsui"),
        split_tab("observation", &["sentui", "lazydocker", "k9s"]),
    ]
}

/// One row of side-by-side panes.
fn split_tab(name: &str, commands: &[&str]) -> LayoutTab {
    let mut tab = command_tab(name, commands[0]);
    for command in &commands[1..] {
        tab.rows[0].panes.push(LayoutPane {
            ratio: 1,
            command: (*command).into(),
        });
    }
    tab
}

pub fn ide_tab() -> LayoutTab {
    LayoutTab {
        name: "ide".into(),
        preset: Some(LayoutPreset::Ide),
        rows: vec![
            LayoutRow {
                ratio: 3,
                panes: vec![
                    LayoutPane {
                        ratio: 2,
                        command: "${EDITOR:-nvim} .".into(),
                    },
                    LayoutPane {
                        ratio: 1,
                        command: ai_command().into(),
                    },
                ],
            },
            LayoutRow {
                ratio: 2,
                panes: vec![
                    LayoutPane {
                        ratio: 2,
                        command: String::new(),
                    },
                    LayoutPane {
                        ratio: 1,
                        command: String::new(),
                    },
                ],
            },
        ],
    }
}

pub fn monitor_tab() -> LayoutTab {
    LayoutTab {
        name: "monitor".into(),
        preset: None,
        rows: vec![
            LayoutRow {
                ratio: 1,
                panes: vec![LayoutPane {
                    ratio: 1,
                    command: "if command -v network-ports >/dev/null 2>&1; then network-ports; else lsof -nP -iTCP; fi".into(),
                }],
            },
            LayoutRow {
                ratio: 1,
                panes: vec![LayoutPane {
                    ratio: 1,
                    command: "if command -v htop >/dev/null 2>&1; then htop; else top; fi".into(),
                }],
            },
        ],
    }
}

pub fn command_tab(name: &str, command: &str) -> LayoutTab {
    LayoutTab {
        name: name.into(),
        preset: None,
        rows: vec![LayoutRow {
            ratio: 1,
            panes: vec![LayoutPane {
                ratio: 1,
                command: command.into(),
            }],
        }],
    }
}

/// The program a pane command starts, for summaries: `${EDITOR:-nvim} .` -> `nvim`,
/// `if command -v htop ...` -> `htop`, blank -> `shell`.
pub fn program_name(command: &str) -> String {
    if let Some(default) = command
        .split(":-")
        .nth(1)
        .and_then(|rest| rest.split('}').next())
    {
        return default.to_string();
    }
    let name = command
        .split_whitespace()
        .find(|word| !matches!(*word, "if" | "command" | "-v" | "eval" | "exec"))
        .unwrap_or("shell")
        .trim_matches(['"', '\'', ';']);
    match name.chars().count() {
        length if length > 18 => name.chars().take(17).chain(['…']).collect(),
        _ => name.to_string(),
    }
}

pub fn ai_command() -> &'static str {
    "eval \"${AI_COMMAND_1:-codex}\""
}

pub fn load_project(root: &Path, slug: &str) -> Result<ProjectSettings> {
    let output = Command::new(root.join("bin/core/pde/projects"))
        .args(["inspect", slug])
        .output()?;
    if !output.status.success() {
        bail!(
            "Cannot load project: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let project = &value["project"];
    Ok(ProjectSettings {
        name: project["name"].as_str().unwrap_or_default().into(),
        path: project["path"].as_str().unwrap_or_default().into(),
        base_branch: project["base_branch"].as_str().unwrap_or("main").into(),
        multiplexer: project["multiplexer"].as_str().map(str::to_string),
        capabilities: project["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str())
            .map(str::to_string)
            .collect(),
    })
}

pub fn default_capabilities_enabled() -> bool {
    if let Ok(value) = env::var("ENABLE_PANTS") {
        return matches!(value.trim(), "1" | "true" | "TRUE" | "yes" | "YES");
    }

    let home = env::var("HOME").unwrap_or_else(|_| ".".into());
    let prefs_paths = [
        format!("{home}/.config/pde/prefs"),
        format!("{home}/.config/config/prefs"),
        format!("{home}/.config/shell/prefs"),
    ];

    for path in prefs_paths {
        let Ok(contents) = fs::read_to_string(path) else {
            continue;
        };
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, value)) = trimmed.split_once('=') else {
                continue;
            };
            if key.trim() != "ENABLE_PANTS" {
                continue;
            }
            let value = value.trim().trim_matches('\'').trim_matches('"');
            return matches!(value, "1" | "true" | "TRUE" | "yes" | "YES");
        }
    }

    false
}

pub fn command_available(command: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    env::var_os("PATH").is_some_and(|paths| {
        env::split_paths(&paths).any(|dir| {
            fs::metadata(dir.join(command))
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
    })
}

/// Installed multiplexers, in the order the create form offers them.
pub fn available_multiplexers() -> Vec<String> {
    ["tmux", "zellij"]
        .into_iter()
        .filter(|command| command_available(command))
        .map(str::to_string)
        .collect()
}

pub fn full_development_available() -> bool {
    [
        "nvim",
        "factory",
        "gtui",
        "lazygit",
        "rtui",
        "pantsui",
        "lazydocker",
        "sentui",
        "k9s",
    ]
    .into_iter()
    .all(command_available)
}

pub fn percentages(ratios: impl Iterator<Item = u16>) -> Vec<u16> {
    let ratios = ratios.collect::<Vec<_>>();
    if ratios.is_empty() {
        return vec![];
    }
    let total = ratios.iter().copied().map(u32::from).sum::<u32>().max(1);
    let mut percentages = ratios
        .iter()
        .map(|ratio| ((*ratio as u32 * 100) / total).max(1) as u16)
        .collect::<Vec<_>>();
    let sum = percentages.iter().copied().map(u32::from).sum::<u32>();
    match sum.cmp(&100) {
        std::cmp::Ordering::Less => {
            if let Some(last) = percentages.last_mut() {
                *last += (100 - sum) as u16;
            }
        }
        std::cmp::Ordering::Greater => {
            let mut overflow = sum - 100;
            for percentage in percentages.iter_mut().rev() {
                let removable = u32::from(percentage.saturating_sub(1)).min(overflow);
                *percentage -= removable as u16;
                overflow -= removable;
                if overflow == 0 {
                    break;
                }
            }
        }
        std::cmp::Ordering::Equal => {}
    }
    percentages
}

/// Whole-layout presets a project can be created from (the create form's layout picker).
pub const PRESETS: [&str; 2] = ["terminal", "full-development"];

pub fn preset_layout(preset: &str) -> Option<Vec<LayoutTab>> {
    match preset {
        "terminal" => Some(default_layout()),
        // full-dev-workflow: the old name, kept for saved projects and scripts.
        "full-development" | "full-dev-workflow" => Some(full_development_layout()),
        _ => None,
    }
}

/// A new project described by a layout preset, as the CLI and API take it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewProject {
    pub name: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub base_branch: Option<String>,
    #[serde(default)]
    pub multiplexer: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default = "default_preset")]
    pub preset: String,
}

fn default_preset() -> String {
    PRESETS[0].into()
}

/// Fills defaults the way the create form does and applies its validation.
pub fn spec_from_preset(project: NewProject) -> Result<CreateProjectSpec> {
    let multiplexers = available_multiplexers();
    let multiplexer = match project.multiplexer {
        Some(multiplexer) if multiplexers.contains(&multiplexer) => multiplexer,
        Some(multiplexer) => bail!("Multiplexer {multiplexer} is not installed"),
        None => multiplexers
            .into_iter()
            .next()
            .context("Install tmux or zellij before creating a project")?,
    };
    let layout = preset_layout(&project.preset).with_context(|| {
        format!(
            "unknown preset {}; use one of {}",
            project.preset,
            PRESETS.join(", ")
        )
    })?;
    if project.preset != PRESETS[0] && !full_development_available() {
        bail!(
            "The {} preset needs all full-development tools installed",
            project.preset
        );
    }
    let name = check_arg("Project name", project.name.trim())?.to_string();
    let path = project.path.unwrap_or_else(|| default_path(&name));
    check_arg("Project path", path.trim())?;
    let base_branch = project.base_branch.unwrap_or_else(|| "main".into());
    check_arg("Base branch", base_branch.trim())?;
    for capability in &project.capabilities {
        check_arg("Capability", capability)?;
    }
    Ok(CreateProjectSpec {
        edit_slug: None,
        name,
        path: path.trim().into(),
        base_branch: base_branch.trim().into(),
        multiplexer,
        capabilities: project.capabilities,
        layout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmux_layout_targets_pane_ids_not_numbers() {
        let mut grid = command_tab("grid", "a");
        grid.rows[0].panes.push(LayoutPane {
            ratio: 1,
            command: "b".into(),
        });
        grid.rows.push(grid.rows[0].clone());
        let script = tmux_layout(&[command_tab("one", "x"), ide_tab(), grid]).join("\n");
        // Numbers would break when the user's base-index or pane-base-index is 0.
        assert!(!script.contains("\"$session\":1"), "{script}");
        assert!(!script.contains("\"$session\":2"), "{script}");
        assert_eq!(
            script.matches("tmux send-keys -t \"$pane\"").count(),
            1 + 2 + 4
        );
        assert_eq!(script.matches("split-window").count(), 2 + 3);
        assert!(script.contains("tmux select-window -t \"$first\""));
    }

    #[test]
    fn written_zellij_layouts_parse_back_to_the_same_tabs() {
        let mut grid = command_tab("grid \"quoted\"", "echo 'a\\b'");
        grid.rows[0].panes.push(LayoutPane {
            ratio: 1,
            command: String::new(),
        });
        grid.rows[0].ratio = 3;
        grid.rows.push(LayoutRow {
            ratio: 1,
            panes: vec![LayoutPane {
                ratio: 1,
                command: "htop".into(),
            }],
        });
        let mut tabs = full_development_layout();
        tabs.push(grid);
        tabs.push(monitor_tab());
        tabs[1].rows[1].panes[1].command = "make watch".into();
        let text = zellij_layout(&tabs).join("\n");
        assert_eq!(parse_zellij_layout(&text), Some(tabs));
        assert_eq!(reduce(vec![33, 33, 34]), [1, 1, 1]);
        assert_eq!(reduce(vec![33, 67]), [1, 2]);
        assert_eq!(reduce(vec![65, 35]), [13, 7]);
        assert_eq!(
            parse_zellij_layout(
                "layout {\n    tab name=\"x\" {\n        pane command=\"htop\"\n    }\n}"
            ),
            None,
            "hand-made"
        );
        assert_eq!(parse_zellij_layout("not kdl"), None);
    }

    #[test]
    fn zellij_layout_lets_two_pane_tabs_stack() {
        let layout = zellij_layout(&full_development_layout()).join("\n");
        assert!(layout.ends_with("    }\n}"), "{layout}");
        assert_eq!(layout.matches("swap_tiled_layout").count(), 2);
        assert_eq!(layout.matches("ui exact_panes=4").count(), 2);
        assert_eq!(
            layout.matches("\n        pane stacked=true {").count(),
            2,
            "forge and observation start stacked"
        );
        assert_eq!(layout.matches("pane expanded=true name=").count(), 2);
        assert!(
            layout.find("name=\"side-by-side\"") < layout.find("name=\"stacked\""),
            "the first Alt z leaves the stacked start"
        );
        assert_eq!(layout.matches("tab name=").count(), 7);
        assert!(
            layout.contains("tab name=\"7 observation\""),
            "tabs are numbered for Alt+N"
        );
        assert!(
            layout.contains("pane expanded=true name=\"gtui\" command=\"zsh\""),
            "stacked title lines name the program"
        );
        assert!(layout.contains("pane name=\"codex\" command=\"zsh\""));
    }

    #[test]
    fn every_listed_preset_has_a_layout() {
        for preset in PRESETS {
            assert!(preset_layout(preset).is_some(), "{preset}");
        }
        assert!(preset_layout("missing").is_none());
        assert_eq!(
            preset_layout("full-dev-workflow"),
            Some(full_development_layout())
        );
    }
}
