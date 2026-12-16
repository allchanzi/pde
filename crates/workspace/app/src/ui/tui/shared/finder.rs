//! Finder: autocomplete and a searchable picker for text fields holding a folder or a git branch.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::Span,
    widgets::{Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use tuikit::{Binding, PINNED, Theme, smart_contains};
use workspace_core::worktree::list_branches;

use super::{
    selection::PickerSearch,
    ui::theme::{Styles, hints},
};

const SEARCH_KEYS: &[Binding] = &[
    Binding::new("Enter", "find").priority(PINNED),
    Binding::new("Esc", "close").priority(PINNED),
];
const FOLDER_SEARCH_KEYS: &[Binding] = &[
    Binding::new("Enter", "keep matches").priority(PINNED),
    Binding::new("Esc", "close").priority(PINNED),
];
const RESULT_KEYS: &[Binding] = &[
    Binding::new("Enter", "pick folder"),
    Binding::new("l/→", "open"),
    Binding::new("h/←", "back to browsing"),
    Binding::new("j/k", "select"),
    Binding::new("/", "search again"),
    Binding::new("Esc", "close"),
];
const FOLDER_KEYS: &[Binding] = &[
    Binding::new("Enter", "pick folder"),
    Binding::new(".", "pick current"),
    Binding::new("l/→", "open"),
    Binding::new("h/←", "up"),
    Binding::new("j/k", "select"),
    Binding::new("/", "search all folders"),
    Binding::new("Esc", "close"),
];
const BRANCH_KEYS: &[Binding] = &[
    Binding::new("Enter", "pick branch"),
    Binding::new("j/k/↑/↓", "select"),
    Binding::new("gg/G", "first/last"),
    Binding::new("/", "search"),
    Binding::new("n/N", "matches"),
    Binding::new("Esc", "close"),
    Binding::new("?", "help"),
];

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

/// Shows `path` with the home folder as `~`.
fn display_path(path: &Path) -> String {
    let home = expand_home("~");
    match path.strip_prefix(&home) {
        Ok(rest) if !home.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// Deep search covers the home folder, or the browsed folder when it lies outside home.
fn search_root(dir: &Path) -> PathBuf {
    let home = expand_home("~");
    if !home.as_os_str().is_empty() && dir.starts_with(&home) {
        home
    } else {
        dir.to_path_buf()
    }
}

/// Every folder under `root`, shallowest first. Skips hidden and build folders and does not
/// descend into git repositories (the repository itself is listed).
// shortcut: depth 6 and 20k folders, walked synchronously once per finder; index in the background if it lags.
fn folder_index(root: &Path) -> Vec<PathBuf> {
    const SKIP: [&str; 5] = ["node_modules", "target", "vendor", "venv", "__pycache__"];
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(root.to_path_buf(), 0)]);
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with('.')
                || SKIP.contains(&name)
                || !entry.file_type().is_ok_and(|kind| kind.is_dir())
            {
                continue;
            }
            let path = entry.path();
            if depth < 5 && !path.join(".git").exists() {
                queue.push_back((path.clone(), depth + 1));
            }
            found.push(path);
            if found.len() >= 20_000 {
                return found;
            }
        }
    }
    found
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
    /// All folders under the search root, built on the first search.
    index: Option<Vec<PathBuf>>,
    /// Deep search matches shown instead of the browsed folder.
    results: Option<Vec<PathBuf>>,
    /// The first `g` of `gg` (jump to the first entry).
    pending_g: bool,
    title: Option<String>,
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

    /// Replaces the default " Choose folder " / " Choose branch " popup title.
    pub fn titled(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The highlighted entry as shown: a folder name or match, or a branch.
    pub fn highlighted(&self) -> Option<&str> {
        self.entries.get(self.selected).map(String::as_str)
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
        self.results = None;
    }

    /// Filters the whole folder index by the typed query, or returns to browsing.
    fn deep_search(&mut self, cancelled: bool) {
        let Some(dir) = self.dir.clone() else { return };
        match self.search.input() {
            Some(query) if !query.is_empty() => {
                let query = query.to_string();
                let index = self
                    .index
                    .get_or_insert_with(|| folder_index(&search_root(&dir)));
                let results: Vec<PathBuf> = index
                    .iter()
                    .filter(|path| {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .is_some_and(|name| smart_contains(name, &query))
                    })
                    .cloned()
                    .collect();
                self.entries = results.iter().map(|path| display_path(path)).collect();
                self.results = Some(results);
                self.selected = 0;
            }
            Some(_) => self.show_folder(&dir),
            None if cancelled => self.show_folder(&dir),
            // Submitting keeps the matches; [Enter] in search jumped past the first one.
            None => self.selected = 0,
        }
    }

    fn show_folder(&mut self, dir: &Path) {
        self.results = None;
        self.entries = folder_names(dir);
        self.selected = 0;
    }

    pub fn handle_key(&mut self, key: KeyCode) -> FinderStep {
        let typing = self.searching();
        let pending_g = std::mem::take(&mut self.pending_g);
        if self
            .search
            .handle_key(key, &mut self.selected, &self.entries)
        {
            self.deep_search(typing && key == KeyCode::Esc);
            return FinderStep::Stay;
        }
        match key {
            KeyCode::Char('?') => return FinderStep::Help,
            KeyCode::Esc | KeyCode::Char('q') => return FinderStep::Close,
            KeyCode::Char('g') if !pending_g => {
                self.pending_g = true;
                return FinderStep::Stay;
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.selected = 0;
                return FinderStep::Stay;
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.selected = self.entries.len().saturating_sub(1);
                return FinderStep::Stay;
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.selected = (self.selected + 1).min(self.entries.len().saturating_sub(1));
                return FinderStep::Stay;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.selected = self.selected.saturating_sub(1);
                return FinderStep::Stay;
            }
            _ => {}
        }
        let Some(dir) = self.dir.clone() else {
            return match key {
                KeyCode::Enter => self
                    .entries
                    .get(self.selected)
                    .map_or(FinderStep::Close, |branch| FinderStep::Pick(branch.clone())),
                _ => FinderStep::Stay,
            };
        };
        let highlighted = match &self.results {
            Some(results) => results.get(self.selected).cloned(),
            None => self.entries.get(self.selected).map(|name| dir.join(name)),
        };
        match key {
            KeyCode::Enter => {
                return FinderStep::Pick(highlighted.unwrap_or(dir).display().to_string());
            }
            KeyCode::Char('.') => return FinderStep::Pick(dir.display().to_string()),
            KeyCode::Char('l') | KeyCode::Right => {
                if let Some(path) = highlighted {
                    self.dir = Some(path);
                    self.load(None);
                }
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace if self.results.is_some() => {
                self.load(None);
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
                if let Some(parent) = dir.parent() {
                    self.dir = Some(parent.to_path_buf());
                    self.load(dir.file_name().and_then(|name| name.to_str()));
                }
            }
            _ => {}
        }
        FinderStep::Stay
    }

    /// What to type, if anything, and the keys of the current state.
    pub fn footer_help(&self) -> (&'static str, &'static [Binding]) {
        match (self.searching(), &self.dir) {
            (true, Some(_)) => ("Type to search all folders", FOLDER_SEARCH_KEYS),
            (true, None) => ("Type search", SEARCH_KEYS),
            (false, Some(_)) if self.results.is_some() => ("", RESULT_KEYS),
            (false, Some(_)) => ("", FOLDER_KEYS),
            (false, None) => ("", BRANCH_KEYS),
        }
    }

    pub fn render(&self, frame: &mut Frame<'_>, popup: Rect, theme: &Theme, cursor_enabled: bool) {
        frame.render_widget(Clear, popup);
        let title = match (&self.title, &self.dir) {
            (Some(title), _) => title.trim(),
            (None, Some(_)) => "Choose folder",
            (None, None) => "Choose branch",
        };
        let block = panels::frame(title, true, popup.width, theme);
        let [info, list, search, shortcuts] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(block.inner(popup));
        frame.render_widget(block, popup);
        let (heading, empty) = match (&self.dir, &self.results) {
            (Some(dir), Some(results)) => (
                format!(
                    "{} folders found under {}",
                    results.len(),
                    display_path(&search_root(dir))
                ),
                "(no matching folders)",
            ),
            (Some(dir), None) => (display_path(dir), "(no subfolders)"),
            (None, _) => (
                "Local and origin branches".into(),
                "(no branches: is the path a git repository?)",
            ),
        };
        let heading = tuikit::fit(&heading, usize::from(info.width));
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
                    .highlight_style(theme.cursor(true))
                    .highlight_symbol(theme.marker(true)),
                list,
                &mut ListState::default().with_selected(Some(self.selected)),
            );
        }
        self.search
            .render(frame, search, theme.help_title(), cursor_enabled);
        let (text, keys) = self.footer_help();
        frame.render_widget(
            Paragraph::new(hints(text, keys, theme)).wrap(Wrap { trim: true }),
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
        assert_eq!(finder.results, Some(vec![root.join("alpha")]));
        finder.handle_key(KeyCode::Char('h'));
        assert_eq!(
            finder.results, None,
            "[h] leaves results for the browsed folder"
        );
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
    fn folder_search_covers_nested_folders_but_skips_repo_internals_hidden_and_builds() {
        let root = fixture("deep");
        for dir in [
            "beta/wiki-sure",
            "repo/.git",
            "repo/wiki-inside",
            ".hidden/wiki-hidden",
            "node_modules/wiki-module",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let mut finder = Finder::folders(&root.join("alpha").display().to_string());
        for character in "/wiki".chars() {
            finder.handle_key(KeyCode::Char(character));
        }
        assert_eq!(finder.results, Some(vec![root.join("beta/wiki-sure")]));
        assert_eq!(
            finder.entries,
            [root.join("beta/wiki-sure").display().to_string()]
        );
        for _ in 0..4 {
            finder.handle_key(KeyCode::Backspace);
        }
        assert_eq!(
            finder.results, None,
            "an emptied query shows the folder again"
        );
        assert_eq!(
            finder.entries,
            ["alpha", "beta", "node_modules", "repo", ".hidden"]
        );
        for character in "WIKI".chars() {
            finder.handle_key(KeyCode::Char(character));
        }
        assert_eq!(finder.results, Some(vec![]), "smartcase");
        assert_eq!(
            finder.handle_key(KeyCode::Esc),
            FinderStep::Close,
            "one Esc closes, even while typing"
        );
        for character in "/wiki".chars() {
            finder.handle_key(KeyCode::Char(character));
        }
        finder.handle_key(KeyCode::Enter);
        assert!(!finder.searching());
        assert_eq!(finder.selected, 0);
        assert_eq!(
            finder.handle_key(KeyCode::Char('h')),
            FinderStep::Stay,
            "h leaves results for the folder"
        );
        assert_eq!(finder.entries.len(), 5);
        for character in "/wiki".chars() {
            finder.handle_key(KeyCode::Char(character));
        }
        finder.handle_key(KeyCode::Enter);
        assert_eq!(
            finder.handle_key(KeyCode::Enter),
            FinderStep::Pick(root.join("beta/wiki-sure").display().to_string())
        );
        finder.handle_key(KeyCode::Char('l'));
        assert_eq!(finder.dir, Some(root.join("beta/wiki-sure")));
        assert_eq!(finder.results, None);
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
