//! The single declaration of actions. Dispatch, help, which-key, the palette
//! and the footer are all generated from `DEFS`, so a hint never names a key
//! that does something else.
use tuikit::Binding;
use whichkey::{Entry, Keymap, WhichKey};

use forge_core::shared::doc::WorkView;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Palette,
    Help,
    Quit,
    Refresh,
    Find,
    Filters,
    ClearFilters,
    OpenWeb,
    YankUrl,
    MarkIssue,
    CopyIssues,
    SendIssues,
    ClearIssueMarks,
    Activity,
    Settings,
    View(WorkView),
    Diff,
    PinRepo,
    Authenticate,
    AssignProvider(forge_core::shared::identity::Provider),
    /// `Details: <name>` of the current object.
    Section(&'static str),
    /// `Copy <name>` of the current object.
    Copy(&'static str),
    /// A named write action of the current object (Comment, Merge, …).
    Named(&'static str),
    /// `a`: the create action of this context.
    Create,
    /// `e`: Edit, or Edit settings in `[2]`.
    Edit,
    /// `Space n r/p/i`: create from anywhere for the active repository.
    NewRepository,
    NewRequest,
    NewIssue,
    /// `[` / `]`: previous / next tab of `[3]` (Requests, Issues, Branches, CI/CD, Registry).
    Tab(bool),
}

pub struct Def {
    pub command: Command,
    pub label: &'static str,
    /// Words the palette also matches.
    pub synonyms: &'static str,
    /// Direct key in NORMAL, for help and footer.
    pub key: Option<&'static str>,
    /// Footer label, lowercase; `tuikit` brackets the key: `[r]efresh`.
    pub hint: Option<&'static str>,
}

impl Def {
    /// The footer hint of a direct key.
    pub fn binding(&self, priority: u8) -> Option<Binding> {
        Some(Binding::new(self.key?, self.hint?).priority(priority))
    }
}

const fn def(
    command: Command,
    label: &'static str,
    synonyms: &'static str,
    key: Option<&'static str>,
    hint: Option<&'static str>,
) -> Def {
    Def {
        command,
        label,
        synonyms,
        key,
        hint,
    }
}

const fn named(name: &'static str, synonyms: &'static str) -> Def {
    def(Command::Named(name), name, synonyms, None, None)
}

pub const DEFS: &[Def] = &[
    def(
        Command::MarkIssue,
        "Mark/unmark issue",
        "select toggle checkbox task AI agent",
        Some("x"),
        Some("mark"),
    ),
    def(
        Command::CopyIssues,
        "Copy marked issues for AI agent",
        "yank clipboard selected tasks prompt",
        Some("Y"),
        Some("copy marked"),
    ),
    def(
        Command::SendIssues,
        "Send marked issues to factory",
        "fix bug queue temporal inbox agent",
        Some("S"),
        Some("send to factory"),
    ),
    def(
        Command::ClearIssueMarks,
        "Clear issue marks",
        "unselect reset selection",
        Some("X"),
        Some("clear marks"),
    ),
    def(
        Command::Diff,
        "Diff",
        "PR MR changes files",
        Some("d"),
        Some("diff"),
    ),
    def(
        Command::Named("Comment"),
        "Comment",
        "note reply discussion",
        Some("c"),
        Some("comment"),
    ),
    def(
        Command::Named("Merge"),
        "Merge",
        "PR MR land",
        // Shifted: a slip next to `n` (next match) must not open a merge.
        Some("M"),
        Some("merge"),
    ),
    def(
        Command::Named("Pull image"),
        "Pull image",
        "docker podman container registry image",
        Some("p"),
        Some("pull image"),
    ),
    def(Command::Create, "Add", "new create", Some("a"), Some("add")),
    def(
        Command::Edit,
        "Edit",
        "update change settings",
        Some("e"),
        Some("edit"),
    ),
    def(
        Command::Refresh,
        "Refresh",
        "reload update",
        Some("r"),
        Some("refresh"),
    ),
    def(
        Command::OpenWeb,
        "Open web",
        "browser url link",
        Some("o"),
        Some("open web"),
    ),
    def(
        Command::YankUrl,
        "Yank URL",
        "copy url link clipboard",
        Some("y"),
        Some("yank URL"),
    ),
    def(Command::Find, "Find", "search", Some("/"), None),
    def(
        Command::Tab(true),
        "Next tab",
        "requests issues branches CI registry switch view",
        Some("]"),
        None,
    ),
    def(
        Command::Tab(false),
        "Previous tab",
        "requests issues branches CI registry switch view",
        Some("["),
        None,
    ),
    def(
        Command::Filters,
        "Edit filters",
        "filter state author scope dataset",
        Some("F"),
        Some("filters"),
    ),
    def(
        Command::ClearFilters,
        "Clear filters",
        "reset filter",
        None,
        None,
    ),
    def(
        Command::View(WorkView::Overview),
        "View: Overview",
        "summary repository",
        None,
        None,
    ),
    def(
        Command::View(WorkView::Requests),
        "View: Requests",
        "PR MR pull merge requests",
        None,
        None,
    ),
    def(
        Command::View(WorkView::Issues),
        "View: Issues",
        "issue tracker bugs",
        None,
        None,
    ),
    def(
        Command::View(WorkView::Branches),
        "View: Branches",
        "git refs heads",
        None,
        None,
    ),
    def(
        Command::View(WorkView::Cicd),
        "View: CI/CD",
        "pipeline workflow run job deploy environment",
        None,
        None,
    ),
    def(
        Command::View(WorkView::Registry),
        "View: Container Registry",
        "container registry image package ghcr docker",
        None,
        None,
    ),
    def(
        Command::Activity,
        "Activity",
        "operations history log progress cancel",
        None,
        None,
    ),
    def(
        Command::Settings,
        "Settings",
        "hosts config preferences",
        None,
        None,
    ),
    def(
        Command::PinRepo,
        "Pin/unpin repository",
        "favorite star",
        None,
        None,
    ),
    def(
        Command::Authenticate,
        "Authenticate",
        "login auth gh glab",
        None,
        None,
    ),
    def(
        Command::AssignProvider(forge_core::shared::identity::Provider::GitHub),
        "Assign host to GitHub",
        "provider unknown host",
        None,
        None,
    ),
    def(
        Command::AssignProvider(forge_core::shared::identity::Provider::GitLab),
        "Assign host to GitLab",
        "provider unknown host",
        None,
        None,
    ),
    def(
        Command::NewRepository,
        "New repository",
        "create repo",
        None,
        None,
    ),
    def(
        Command::NewRequest,
        "New pull/merge request",
        "create PR MR",
        None,
        None,
    ),
    def(
        Command::NewIssue,
        "New issue",
        "create issue bug",
        None,
        None,
    ),
    named(
        "Edit settings",
        "repository description visibility default branch",
    ),
    named("Clone", "git clone local"),
    named("Checkout", "branch local PR MR"),
    named(
        "Review in editor",
        "full dev workflow inline diff comments editor nvim",
    ),
    named(
        "Prepare agent task",
        "AI agent review threads comments resolve worktree",
    ),
    named("Review", "approve request changes PR"),
    named("Approve", "MR approval GitLab"),
    named("Revoke approval", "unapprove MR GitLab"),
    named("Close", "issue PR MR state"),
    named("Reopen", "issue PR MR state"),
    named("Run pipeline", "dispatch workflow trigger deploy CI"),
    named("Rerun workflow run", "CI rerun GitHub"),
    named("Rerun failed jobs", "CI rerun GitHub"),
    named("Rerun job", "CI rerun GitHub"),
    named("Retry job", "CI retry GitLab"),
    named("Retry failed jobs", "CI pipeline retry GitLab"),
    named("Cancel run", "CI stop GitHub"),
    named("Cancel pipeline", "CI stop GitLab"),
    named("Cancel job", "CI stop GitLab"),
    named("Run manual job", "deploy GitLab manual play environment"),
    named("Download artifact", "CI run artifacts"),
    named("Delete version", "container registry image GHCR remove"),
    named("Delete tag", "container registry image GitLab remove"),
    named("Login to registry", "docker podman auth container"),
    def(
        Command::Help,
        "Help",
        "keys shortcuts",
        Some("?"),
        Some("help"),
    ),
    def(Command::Quit, "Close / quit", "exit", Some("q"), None),
];

/// The Space tree from the specification.
pub fn which_key() -> WhichKey<Command> {
    WhichKey::new(Keymap::new(vec![
        Entry::action(' ', "Actions", Command::Palette),
        Entry::group(
            'v',
            "Views",
            vec![
                Entry::action('o', "Overview", Command::View(WorkView::Overview)),
                Entry::action('r', "Requests", Command::View(WorkView::Requests)),
                Entry::action('i', "Issues", Command::View(WorkView::Issues)),
                Entry::action('b', "Branches", Command::View(WorkView::Branches)),
                Entry::action('c', "CI/CD", Command::View(WorkView::Cicd)),
                Entry::action('g', "Container Registry", Command::View(WorkView::Registry)),
            ],
        ),
        Entry::action('r', "Refresh", Command::Refresh),
        Entry::action('f', "Find", Command::Find),
        Entry::action('F', "Filters", Command::Filters),
        Entry::group(
            'n',
            "New",
            vec![
                Entry::action('r', "Repository", Command::NewRepository),
                Entry::action('p', "Pull/Merge request", Command::NewRequest),
                Entry::action('i', "Issue", Command::NewIssue),
            ],
        ),
        // `a` alone is Add; Activity keeps its letter on Shift.
        Entry::action('A', "Activity", Command::Activity),
        Entry::action(',', "Settings", Command::Settings),
        Entry::action('y', "Yank URL", Command::YankUrl),
        Entry::action('?', "Help", Command::Help).also('h'),
        Entry::action('q', "Close / quit", Command::Quit),
    ]))
}

/// Command of a direct NORMAL key.
pub fn for_key(ch: char) -> Option<Command> {
    let key = ch.to_string();
    DEFS.iter()
        .find(|d| d.key == Some(key.as_str()))
        .map(|d| d.command.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_marking_preserves_existing_menu_and_yank_keys() {
        assert_eq!(for_key('x'), Some(Command::MarkIssue));
        assert_eq!(for_key('Y'), Some(Command::CopyIssues));
        assert_eq!(for_key('S'), Some(Command::SendIssues));
        assert_eq!(for_key('X'), Some(Command::ClearIssueMarks));
        assert_eq!(for_key('y'), Some(Command::YankUrl));
        assert_eq!(for_key(' '), None);
    }

    #[test]
    fn direct_keys_are_unique() {
        let keys: Vec<_> = DEFS.iter().filter_map(|d| d.key).collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(keys.len(), sorted.len());
    }

    #[test]
    fn n_is_never_new_and_r_never_rerun() {
        assert_eq!(for_key('r'), Some(Command::Refresh));
        assert_eq!(for_key('n'), None);
        assert_eq!(for_key('d'), Some(Command::Diff));
        assert_eq!(for_key('m'), None, "merge is never on bare m");
        assert_eq!(for_key('M'), Some(Command::Named("Merge")));
        assert_eq!(for_key('q'), Some(Command::Quit));
    }

    #[test]
    fn brackets_cycle_the_tabs_of_work() {
        assert_eq!(for_key(']'), Some(Command::Tab(true)));
        assert_eq!(for_key('['), Some(Command::Tab(false)));
        assert_eq!(WorkView::Requests.cycle(true), WorkView::Issues);
        assert_eq!(WorkView::Issues.cycle(true), WorkView::Branches);
        assert_eq!(WorkView::Branches.cycle(true), WorkView::Cicd);
        assert_eq!(WorkView::Cicd.cycle(true), WorkView::Registry);
        assert_eq!(WorkView::Registry.cycle(true), WorkView::Requests);
        assert_eq!(WorkView::Requests.cycle(false), WorkView::Registry);
        assert_eq!(WorkView::Overview.cycle(true), WorkView::Requests);
    }

    #[test]
    fn a_is_add_and_activity_is_space_shift_a() {
        assert_eq!(for_key('a'), Some(Command::Create));
        let mut wk = which_key();
        wk.open();
        assert_eq!(wk.press('A'), whichkey::Outcome::Action(Command::Activity));
        wk.open();
        assert_ne!(wk.press('a'), whichkey::Outcome::Action(Command::Activity));
    }

    #[test]
    fn space_tree_reaches_views() {
        let mut wk = which_key();
        wk.open();
        assert_eq!(wk.press('v'), whichkey::Outcome::Pending);
        assert_eq!(
            wk.press('g'),
            whichkey::Outcome::Action(Command::View(WorkView::Registry))
        );
    }
}
