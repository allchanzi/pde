//! Finder: autocomplete and a searchable picker for text fields holding a folder or a git branch.

use std::path::{Path, PathBuf};

use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::Span,
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use workspace_core::worktree::list_branches;

use super::{selection::PickerSearch, ui::theme::UiTheme};

/// Expands a leading `~` so typed paths can be looked up on disk.
pub fn expand_home(value: &str) -> PathBuf {
    match value.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => PathBuf::from(format!(
            "{}{rest}",
            std::env::var("HOME").unwrap_or_default()
        )),
        _ => PathBuf::from(value),
    }
}

/// Subfolder names of `dir`, visible ones first, case-insensitively sorted.
pub fn folder_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().is_dir())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|name| (name.starts_with('.'), name.to_lowercase()));
    names
}

/// The first candidate that extends `value`, for fish-style ghost text.
pub fn complete(candidates: &[String], value: &str) -> Option<String> {
    candidates
        .iter()
        .find(|candidate| {
            !value.is_empty() && candidate.len() > value.len() && candidate.starts_with(value)
        })
        .cloned()
}

/// Completes the last segment of a typed folder path, keeping the typed prefix (e.g. `~/`).
pub fn complete_folder(value: &str) -> Option<String> {
    let split = value.rfind('/')? + 1;
    let (dir, partial) = value.split_at(split);
    let name = complete(&folder_names(&expand_home(dir)), partial)?;
    Some(format!("{dir}{name}"))
}

/// Branches of the repository at the last asked path; git runs only when the path changes.
#[derive(Debug, Default)]
pub struct BranchCache {
    path: Option<String>,
    branches: Vec<String>,
}

impl BranchCache {
    pub fn get(&mut self, path: &str) -> &[String] {
        if self.path.as_deref() != Some(path) {
            self.branches = list_branches(&expand_home(path)).unwrap_or_default();
            self.path = Some(path.into());
        }
        &self.branches
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FinderStep {
    Stay,
    Help,
    Close,
    Pick(String),
}

/// Popup list of folders (browsable) or branches, with [/] search.
#[derive(Debug, Clone, Default)]
pub struct Finder {
    /// Folder being browsed; `None` lists branches.
    dir: Option<PathBuf>,
    entries: Vec<String>,
    selected: usize,
    search: PickerSearch,
}

impl Finder {
    /// Opens at the nearest existing parent of `value`, with `value` itself highlighted.
    pub fn folders(value: &str) -> Self {
        let path = expand_home(value.trim());
        let mut dir = path.parent().unwrap_or(&path).to_path_buf();
        while !dir.is_dir() {
            if !dir.pop() {
                dir = expand_home("~");
                break;
            }
        }
        let mut finder = Self {
            dir: Some(dir),
            ..Self::default()
        };
        finder.load(path.file_name().and_then(|name| name.to_str()));
        finder
    }

    pub fn branches(branches: &[String], value: &str) -> Self {
        let selected = branches
            .iter()
            .position(|branch| branch == value.trim())
            .unwrap_or(0);
        Self {
            entries: branches.to_vec(),
            selected,
            ..Self::default()
        }
    }

    pub fn searching(&self) -> bool {
        self.search.input().is_some()
    }

    fn load(&mut self, highlight: Option<&str>) {
        self.entries = self.dir.as_deref().map(folder_names).unwrap_or_default();
        self.selected = highlight
            .and_then(|name| self.entries.iter().position(|entry| entry == name))
            .unwrap_or(0);
        self.search = PickerSearch::default();
    }

    pub fn handle_key(&mut self, key: KeyCode) -> FinderStep {
        if self
            .search
            .handle_key(key, &mut self.selected, &self.entries)
        {
            return FinderStep::Stay;
        }
        let picked = self.entries.get(self.selected);
        match (key, &mut self.dir) {
            (KeyCode::Char('?'), _) => return FinderStep::Help,
            (KeyCode::Esc, _) => return FinderStep::Close,
            (KeyCode::Char('j') | KeyCode::Down, _) => {
                self.selected = (self.selected + 1).min(self.entries.len().saturating_sub(1));
            }
            (KeyCode::Char('k') | KeyCode::Up, _) => {
                self.selected = self.selected.saturating_sub(1)
            }
            (KeyCode::Enter, None) => {
                return picked.map_or(FinderStep::Close, |branch| FinderStep::Pick(branch.clone()));
            }
            (KeyCode::Enter, Some(dir)) => {
                let path = picked.map_or_else(|| dir.clone(), |name| dir.join(name));
                return FinderStep::Pick(path.display().to_string());
            }
            (KeyCode::Char('.'), Some(dir)) => return FinderStep::Pick(dir.display().to_string()),
            (KeyCode::Char('l') | KeyCode::Right, Some(dir)) => {
                if let Some(name) = picked {
                    dir.push(name);
                    self.load(None);
                }
            }
            (KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace, Some(dir)) => {
                let child = dir
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(String::from);
                if dir.pop() {
                    self.load(child.as_deref());
                }
            }
            _ => {}
        }
        FinderStep::Stay
    }

    pub fn footer_help(&self) -> &'static str {
        match (self.searching(), &self.dir) {
            (true, _) => "Type search • [Enter] find • [Esc] cancel search",
            (false, Some(_)) => {
                "[Enter] pick folder • [.] pick current • [l/→] open • [h/←] up • [j/k] select • [/] search • [n/N] matches • [Esc] back"
            }
            (false, None) => {
                "[Enter] pick branch • [j/k] select • [/] search • [n/N] matches • [Esc] back"
            }
        }
    }

    pub fn render(
        &self,
        frame: &mut Frame<'_>,
        popup: Rect,
        theme: &UiTheme,
        cursor_enabled: bool,
    ) {
        frame.render_widget(Clear, popup);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(if self.dir.is_some() {
                " Choose folder "
            } else {
                " Choose branch "
            })
            .border_style(theme.focused_border());
        let [info, list, search, shortcuts] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(block.inner(popup));
        frame.render_widget(block, popup);
        let (heading, empty) = match &self.dir {
            Some(dir) => (dir.display().to_string(), "(no subfolders)"),
            None => (
                "Local and origin branches".into(),
                "(no branches: is the path a git repository?)",
            ),
        };
        frame.render_widget(Paragraph::new(Span::styled(heading, theme.title())), info);
        if self.entries.is_empty() {
            frame.render_widget(Paragraph::new(Span::styled(empty, theme.muted())), list);
        } else {
            let slash = if self.dir.is_some() { "/" } else { "" };
            let items = self
                .entries
                .iter()
                .map(|name| ListItem::new(format!("{name}{slash}")));
            frame.render_stateful_widget(
                List::new(items)
                    .highlight_style(theme.selected())
                    .highlight_symbol("> "),
                list,
                &mut ListState::default().with_selected(Some(self.selected)),
            );
        }
        self.search
            .render(frame, search, theme.help_title(), cursor_enabled);
        frame.render_widget(
            Paragraph::new(theme.shortcut_line(self.footer_help())).wrap(Wrap { trim: true }),
            shortcuts,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pde-finder-{name}-{}", std::process::id()));
        for dir in ["alpha", "beta/inner", ".hidden"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("file.txt"), "").unwrap();
        root
    }

    #[test]
    fn folder_finder_browses_searches_and_picks() {
        let root = fixture("browse");
        let mut finder = Finder::folders(&root.join("beta").display().to_string());
        assert_eq!(finder.entries, ["alpha", "beta", ".hidden"]);
        assert_eq!(finder.selected, 1);
        for character in "/alp".chars() {
            finder.handle_key(KeyCode::Char(character));
        }
        assert!(finder.searching());
        finder.handle_key(KeyCode::Enter);
        assert_eq!(finder.selected, 0);
        finder.handle_key(KeyCode::Char('j'));
        finder.handle_key(KeyCode::Char('l'));
        assert_eq!(finder.entries, ["inner"]);
        finder.handle_key(KeyCode::Char('h'));
        assert_eq!(finder.selected, 1);
        assert_eq!(
            finder.handle_key(KeyCode::Enter),
            FinderStep::Pick(root.join("beta").display().to_string())
        );
        assert_eq!(
            finder.handle_key(KeyCode::Char('.')),
            FinderStep::Pick(root.display().to_string())
        );
        assert_eq!(finder.handle_key(KeyCode::Esc), FinderStep::Close);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_completion_extends_the_last_segment_only() {
        let root = fixture("complete");
        let base = format!("{}/", root.display());
        assert_eq!(
            complete_folder(&format!("{base}al")),
            Some(format!("{base}alpha"))
        );
        assert_eq!(
            complete_folder(&format!("{base}beta/i")),
            Some(format!("{base}beta/inner"))
        );
        assert_eq!(
            complete_folder(&format!("{base}.h")),
            Some(format!("{base}.hidden"))
        );
        assert_eq!(
            complete_folder(&format!("{base}alpha")),
            None,
            "already complete"
        );
        assert_eq!(complete_folder(&base), None, "nothing typed yet");
        assert_eq!(
            complete_folder(&format!("{base}fi")),
            None,
            "files are not folders"
        );
        assert_eq!(complete_folder("relative"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn branch_finder_highlights_the_current_value_and_picks() {
        let branches = vec!["develop".to_string(), "main".into(), "release/1".into()];
        assert_eq!(complete(&branches, "rel"), Some("release/1".into()));
        assert_eq!(complete(&branches, "main"), None);
        assert_eq!(complete(&branches, ""), None);
        let mut finder = Finder::branches(&branches, "main");
        assert_eq!(finder.selected, 1);
        assert_eq!(
            finder.handle_key(KeyCode::Char('l')),
            FinderStep::Stay,
            "no folder keys"
        );
        finder.handle_key(KeyCode::Char('j'));
        assert_eq!(
            finder.handle_key(KeyCode::Enter),
            FinderStep::Pick("release/1".into())
        );
        assert_eq!(
            Finder::branches(&[], "main").handle_key(KeyCode::Enter),
            FinderStep::Close
        );
    }
}
