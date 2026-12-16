use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{List, ListItem, ListState, Paragraph},
};
use std::collections::BTreeSet;
use tuikit::{Role, Status, Theme};

use super::model::{TargetItem, TargetStatus};
use super::tree::{TargetTreeView, TreeBadge, TreeNode, TreeRow, flatten_tree, toggle_path};
use crate::ui::tui::{
    entities::Panel,
    shared::ui::{cursor, spinner},
};

pub struct TargetPanel {
    pub items: Vec<TargetItem>,
    pub selected: usize,
    pub tree: TreeNode,
    pub view: TargetTreeView,
    pub cursor: usize,
    pub rows: Vec<TreeRow>,
    pub filter: String,
}

impl TargetPanel {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            selected: 0,
            tree: TreeNode::branch("Targets"),
            view: TargetTreeView::All,
            cursor: 0,
            rows: Vec::new(),
            filter: String::new(),
        }
    }

    pub fn with_items(items: Vec<TargetItem>) -> Self {
        let mut panel = Self {
            tree: super::tree::build_target_tree(&items, TargetTreeView::All, None),
            items,
            selected: 0,
            view: TargetTreeView::All,
            cursor: 0,
            rows: Vec::new(),
            filter: String::new(),
        };
        panel.sync_selection();
        // Start below the root: one stray key on `::` would act on the whole repository.
        panel.move_cursor_to(usize::from(panel.rows.len() > 1));
        panel
    }

    pub fn replace_items(&mut self, items: Vec<TargetItem>) {
        let selected_spec = self.items.get(self.selected).map(|item| item.spec.clone());
        let current_row = self
            .current_row()
            .map(|row| (row.path.clone(), row.spec.clone()));
        self.items = items;
        self.selected = selected_spec
            .and_then(|spec| self.items.iter().position(|item| item.spec == spec))
            .unwrap_or(0);
        self.sync_selection();

        if let Some((path, spec)) = current_row
            && let Some(cursor) = self
                .rows
                .iter()
                .position(|row| row.path == path && row.spec == spec)
        {
            self.cursor = cursor;
            self.sync_selected_to_cursor();
        }
    }

    #[cfg(test)]
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    #[cfg(test)]
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.items.len() {
            self.selected += 1;
        }
    }

    pub fn sync_selection(&mut self) {
        let expanded_paths = expanded_paths(&self.tree);
        for (index, item) in self.items.iter_mut().enumerate() {
            item.status = if index == self.selected {
                TargetStatus::Selected
            } else {
                TargetStatus::Loaded
            };
        }
        let selected_spec = self.items.get(self.selected).map(|item| item.spec.as_str());
        let visible_items = self
            .items
            .iter()
            .filter(|item| {
                self.filter.is_empty() || tuikit::smart_contains(&item.spec, &self.filter)
            })
            .cloned()
            .collect::<Vec<_>>();
        self.tree = super::tree::build_target_tree(&visible_items, self.view, selected_spec);
        restore_expanded_paths(&mut self.tree, &expanded_paths);
        self.rows = flatten_tree(&self.tree);
        if self.cursor >= self.rows.len() {
            self.cursor = self.rows.len().saturating_sub(1);
        }
    }

    pub fn next_view(&mut self) {
        self.view = match self.view {
            TargetTreeView::All => TargetTreeView::Tests,
            TargetTreeView::Tests => TargetTreeView::Cached,
            TargetTreeView::Cached => TargetTreeView::CachedFailures,
            TargetTreeView::CachedFailures => TargetTreeView::Running,
            TargetTreeView::Running => TargetTreeView::NeedsRun,
            TargetTreeView::NeedsRun => TargetTreeView::All,
        };
        self.sync_selection();
    }

    /// Opens every folder holding a match, and keeps the cursor on its row while
    /// that row still shows; otherwise it goes to the first match, never the root.
    pub fn set_filter(&mut self, filter: impl Into<String>) {
        let kept = self
            .current_row()
            .filter(|row| row.path != "." || row.spec.is_some())
            .map(|row| (row.path.clone(), row.spec.clone()));
        self.filter = filter.into();
        self.sync_selection();
        if !self.filter.is_empty() {
            expand_all(&mut self.tree);
            self.rows = flatten_tree(&self.tree);
        }
        let cursor = kept
            .and_then(|(path, spec)| {
                self.rows
                    .iter()
                    .position(|row| row.path == path && row.spec == spec)
            })
            .or_else(|| self.rows.iter().position(|row| row.spec.is_some()))
            .unwrap_or(0);
        self.move_cursor_to(cursor);
    }

    /// Targets the view and the filter let through.
    pub fn match_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| {
                self.view.matches(item)
                    && (self.filter.is_empty() || tuikit::smart_contains(&item.spec, &self.filter))
            })
            .count()
    }

    pub fn toggle_tree(&mut self) {
        if let Some(row) = self.rows.get(self.cursor) {
            let _ = toggle_path(&mut self.tree, &row.path);
            self.rows = flatten_tree(&self.tree);
            if self.cursor >= self.rows.len() {
                self.cursor = self.rows.len().saturating_sub(1);
            }
        }
    }

    pub fn move_cursor_to(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.rows.len().saturating_sub(1));
        self.sync_selected_to_cursor();
    }

    /// Open folders close; anything else moves to its parent, as in nvim-tree.
    pub fn collapse_or_parent(&mut self) {
        let Some(row) = self.current_row() else {
            return;
        };
        if row.has_children && row.expanded {
            self.toggle_tree();
            return;
        }
        let depth = row.depth;
        if let Some(parent) = self.rows[..self.cursor]
            .iter()
            .rposition(|row| row.depth < depth)
        {
            self.move_cursor_to(parent);
        }
    }

    pub fn expand(&mut self) {
        if self
            .current_row()
            .is_some_and(|row| row.has_children && !row.expanded)
        {
            self.toggle_tree();
        }
    }

    pub fn current_row(&self) -> Option<&TreeRow> {
        self.rows.get(self.cursor)
    }

    pub fn scoped_targets(&self) -> Vec<&TargetItem> {
        let Some(row) = self.current_row() else {
            return Vec::new();
        };

        self.items
            .iter()
            .filter(|item| {
                if row.spec.is_some() {
                    item.address_path() == row.path
                } else {
                    path_is_within(item.address_path(), &row.path)
                }
            })
            .collect()
    }

    pub fn scoped_tests(&self) -> Vec<&TargetItem> {
        self.scoped_targets()
            .into_iter()
            .filter(|target| target.is_test)
            .collect()
    }

    pub fn scoped_test_specs(&self) -> Vec<String> {
        self.scoped_tests()
            .into_iter()
            .map(|target| target.spec.clone())
            .collect()
    }

    pub fn visible_test_specs(&self) -> Vec<String> {
        self.items
            .iter()
            .filter(|item| {
                item.is_test
                    && self.view.matches(item)
                    && (self.filter.is_empty() || tuikit::smart_contains(&item.spec, &self.filter))
            })
            .map(|item| item.spec.clone())
            .collect()
    }

    pub fn current_pants_spec(&self) -> Option<String> {
        self.current_row().map(|row| {
            if let Some(spec) = &row.spec {
                spec.clone()
            } else if row.path == "." {
                String::from("::")
            } else {
                format!("{}::", row.path)
            }
        })
    }

    fn sync_selected_to_cursor(&mut self) {
        if let Some(row) = self.current_row()
            && let Some(spec) = &row.spec
            && let Some(index) = self.items.iter().position(|item| item.spec == *spec)
        {
            self.selected = index;
            self.sync_selection();
        }
    }
}

pub fn render(
    frame: &mut Frame<'_>,
    area: Rect,
    panel: &TargetPanel,
    focused: bool,
    loading: Option<usize>,
) {
    let theme = Theme::get();
    let filter = if panel.filter.is_empty() {
        String::new()
    } else {
        match panel.match_count() {
            0 => format!(" · /{} no match", panel.filter),
            count => format!(" · /{} ({count})", panel.filter),
        }
    };
    let title = format!(
        "[{}] {} · {}{filter}",
        Panel::FileExplorer.shortcut(),
        Panel::FileExplorer.title(),
        panel.view.title(),
    );
    let block = panels::frame(&title, focused, area.width, theme);
    if let Some(tick) = loading {
        let text = format!("{} Loading targets…", spinner(tick));
        frame.render_widget(
            Paragraph::new(Span::styled(text, theme.style(Role::Accent))).block(block),
            area,
        );
        return;
    }

    let items = panel
        .rows
        .iter()
        .map(|row| {
            let fold = match (row.has_children, row.expanded) {
                (true, true) => theme.glyph("▾ ", "v "),
                (true, false) => theme.glyph("▸ ", "> "),
                _ => "  ",
            };
            ListItem::new(Line::from(vec![
                Span::raw("  ".repeat(row.depth)),
                Span::raw(fold),
                badge_span(row.badge),
                Span::raw(" "),
                Span::raw(row.label.clone()),
            ]))
        })
        .collect::<Vec<_>>();

    let mut state = ListState::default();
    state.select(Some(panel.cursor));
    let (style, symbol) = cursor(focused);
    let list = List::new(items)
        .block(block)
        .highlight_style(style)
        .highlight_symbol(symbol);

    frame.render_stateful_widget(list, area, &mut state);
}

fn path_is_within(path: &str, scope: &str) -> bool {
    scope == "."
        || path == scope
        || path
            .strip_prefix(scope)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn expanded_paths(tree: &TreeNode) -> BTreeSet<String> {
    fn visit(node: &TreeNode, paths: &mut BTreeSet<String>) {
        if node.expanded && !node.children.is_empty() {
            paths.insert(node.path.clone());
        }
        for child in &node.children {
            visit(child, paths);
        }
    }

    let mut paths = BTreeSet::new();
    visit(tree, &mut paths);
    paths
}

fn restore_expanded_paths(node: &mut TreeNode, paths: &BTreeSet<String>) {
    if paths.contains(&node.path) {
        node.expanded = true;
    }
    for child in &mut node.children {
        restore_expanded_paths(child, paths);
    }
}

fn expand_all(node: &mut TreeNode) {
    node.expanded = !node.children.is_empty();
    node.children.iter_mut().for_each(expand_all);
}

/// The kit status glyph: `✓` passed, `✗` failed, `◐` running, `○` not run.
fn badge_span(badge: TreeBadge) -> Span<'static> {
    let status = match badge {
        TreeBadge::Neutral => return Span::raw(" "),
        TreeBadge::Cached => Status::Done,
        TreeBadge::Failed => Status::Error,
        TreeBadge::Running => Status::Loading,
        TreeBadge::NeedsRun => Status::Idle,
    };
    let theme = Theme::get();
    Span::styled(status.glyph(theme.ascii), theme.style(status.role()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_does_not_move_below_zero() {
        let mut panel = TargetPanel::with_items(vec![TargetItem::new("a"), TargetItem::new("b")]);

        panel.move_up();

        assert_eq!(panel.selected, 0);
    }

    #[test]
    fn selection_does_not_move_past_end() {
        let mut panel = TargetPanel::with_items(vec![TargetItem::new("a"), TargetItem::new("b")]);

        panel.move_down();
        panel.move_down();
        panel.move_down();

        assert_eq!(panel.selected, 1);
    }

    #[test]
    fn sync_selection_marks_selected_item() {
        let mut panel = TargetPanel::with_items(vec![TargetItem::new("a"), TargetItem::new("b")]);

        panel.selected = 1;
        panel.sync_selection();

        assert_eq!(panel.items[0].status, TargetStatus::Loaded);
        assert_eq!(panel.items[1].status, TargetStatus::Selected);
    }

    #[test]
    fn tree_builds_grouped_nodes() {
        let panel = TargetPanel::with_items(vec![
            TargetItem::new("src/lib:lib"),
            TargetItem::new("tests/api:test_api"),
        ]);

        assert_eq!(panel.tree.children.len(), 2);
    }

    #[test]
    fn next_view_cycles() {
        let mut panel = TargetPanel::new();
        panel.next_view();
        assert_eq!(panel.view, TargetTreeView::Tests);
    }

    #[test]
    fn toggle_tree_collapses_root() {
        let mut panel = TargetPanel::with_items(vec![TargetItem::new("src/lib:lib")]);
        panel.move_cursor_to(0);
        panel.toggle_tree();
        assert!(!panel.tree.expanded);
    }

    #[test]
    fn directory_scope_returns_recursive_targets_and_tests() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("src/api:lib"),
            TargetItem::new("src/api/test_users.py:tests").test_target(),
            TargetItem::new("src/other:lib"),
        ]);
        panel.cursor = panel
            .rows
            .iter()
            .position(|row| row.path == "src/api" && row.spec.is_none())
            .expect("src/api branch");

        assert_eq!(
            panel
                .scoped_targets()
                .into_iter()
                .map(|target| target.spec.as_str())
                .collect::<Vec<_>>(),
            vec!["src/api:lib", "src/api/test_users.py:tests"]
        );
        assert_eq!(
            panel.scoped_test_specs(),
            vec![String::from("src/api/test_users.py:tests")]
        );
    }

    #[test]
    fn file_scope_returns_all_owners_for_that_file() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("src/api/users.py:lib"),
            TargetItem::new("src/api/users.py:generated"),
            TargetItem::new("src/api/other.py:lib"),
        ]);
        panel.cursor = panel
            .rows
            .iter()
            .position(|row| row.spec.as_deref() == Some("src/api/users.py:lib"))
            .expect("users.py target");

        assert_eq!(panel.scoped_targets().len(), 2);
    }

    #[test]
    fn prefix_matching_respects_path_boundaries() {
        assert!(path_is_within("src/api/test.py", "src/api"));
        assert!(!path_is_within("src/api_v2/test.py", "src/api"));
    }

    #[test]
    fn replacing_items_preserves_the_current_scope() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("src/api:lib"),
            TargetItem::new("src/api/test_users.py:tests").test_target(),
        ]);
        panel.cursor = panel
            .rows
            .iter()
            .position(|row| row.path == "src/api" && row.spec.is_none())
            .expect("src/api branch");

        panel.replace_items(vec![
            TargetItem::new("src/api:lib"),
            TargetItem::new("src/api/test_users.py:tests")
                .test_target()
                .cached_success(),
        ]);

        assert_eq!(
            panel.current_row().map(|row| row.path.as_str()),
            Some("src/api")
        );
        assert!(panel.current_row().is_some_and(|row| row.spec.is_none()));
    }

    #[test]
    fn filter_limits_visible_tree_rows_without_losing_source_items() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("src/api:lib"),
            TargetItem::new("src/payments:lib"),
        ]);

        panel.set_filter("payments");

        assert!(panel.rows.iter().any(|row| row.label.contains("payments")));
        assert!(!panel.rows.iter().any(|row| row.label.contains("api:lib")));
        assert_eq!(panel.items.len(), 2);
    }

    #[test]
    fn creates_recursive_pants_specs_for_directory_scopes() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("src/api:lib"),
            TargetItem::new("src/api/users.py:lib"),
        ]);
        panel.cursor = panel
            .rows
            .iter()
            .position(|row| row.path == "src/api" && row.spec.is_none())
            .expect("directory row");

        assert_eq!(panel.current_pants_spec().as_deref(), Some("src/api::"));
    }

    #[test]
    fn the_cursor_starts_below_the_root() {
        let panel = TargetPanel::with_items(vec![TargetItem::new("src/a:a")]);
        assert_ne!(panel.current_pants_spec().as_deref(), Some("::"));
        let empty = TargetPanel::with_items(Vec::new());
        assert_eq!(empty.cursor, 0);
    }

    #[test]
    fn filter_opens_folders_with_matches_and_keeps_the_cursor() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("projects/a/ledger/x.py:lib"),
            TargetItem::new("projects/b/ledger/y.py:lib"),
            TargetItem::new("shared/other.py:lib"),
        ]);
        panel.set_filter("ledger");
        let specs = panel
            .rows
            .iter()
            .filter_map(|row| row.spec.as_deref())
            .collect::<Vec<_>>();
        assert_eq!(
            specs,
            ["projects/a/ledger/x.py:lib", "projects/b/ledger/y.py:lib"]
        );
        assert_eq!(panel.match_count(), 2);
        assert_eq!(
            panel.current_pants_spec().as_deref(),
            Some("projects::"),
            "a folder that still shows keeps the cursor"
        );
        panel.move_cursor_to(0);
        panel.set_filter("ledge");
        assert_eq!(
            panel.current_pants_spec().as_deref(),
            Some("projects/a/ledger/x.py:lib"),
            "the root is never the cursor while filtering"
        );

        let second = panel
            .rows
            .iter()
            .position(|row| row.spec.as_deref() == Some("projects/b/ledger/y.py:lib"))
            .unwrap();
        panel.move_cursor_to(second);
        panel.set_filter("y.py");
        assert_eq!(
            panel.current_pants_spec().as_deref(),
            Some("projects/b/ledger/y.py:lib")
        );
        panel.set_filter("");
        assert_eq!(
            panel.current_pants_spec().as_deref(),
            Some("projects/b/ledger/y.py:lib"),
            "clearing keeps the cursor and the open folders"
        );
        panel.set_filter("nothing");
        assert_eq!(panel.match_count(), 0);
    }

    #[test]
    fn visible_test_specs_honor_view_and_text_filter() {
        let mut panel = TargetPanel::with_items(vec![
            TargetItem::new("tests/api/test_users.py:tests").test_target(),
            TargetItem::new("tests/payments/test_cards.py:tests").test_target(),
            TargetItem::new("src/api:lib"),
        ]);
        panel.set_filter("payments");

        assert_eq!(
            panel.visible_test_specs(),
            vec![String::from("tests/payments/test_cards.py:tests")]
        );
    }
}
