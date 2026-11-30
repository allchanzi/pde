//! Operations on one repository that the TUI composes from the slices: the
//! lists of each work view, Enter on a row, and the named actions offered there.
//! Plain functions so the TUI, the CLI and the HTTP API share them.
use std::path::Path;
use std::sync::mpsc::Sender;

use crate::features::context::{self, Checkout, HostEntry};
use crate::features::{branches, cicd, issues, registry, repositories, requests};
use crate::shared::action::{Action, ActionKind, Ctx, Event, OpHandle, Outcome, Spec, Values};
use crate::shared::cli::{self, CliError};
use crate::shared::doc::{Body, Cell, Detail, Open, Page, Row, Section, Tone, WorkView};
use crate::shared::form::Filters;
use crate::shared::identity::{Provider, RepoRef, parse_remote};
use crate::shared::store::Store;

/// Provider of a host: configured CLI hosts, explicit choice, well-known names.
pub fn provider_for(hosts: &[HostEntry], store: &Store, host: &str) -> Option<Provider> {
    hosts
        .iter()
        .find(|h| h.host.host == host)
        .map(|h| h.host.provider)
        .or_else(|| store.host_provider.get(host).copied())
        .or_else(|| Provider::well_known(host))
}

pub fn repo_from_url(hosts: &[HostEntry], store: &Store, url: &str) -> Result<RepoRef, String> {
    let (host, path) = parse_remote(url).ok_or_else(|| format!("Not a repository URL: {url}"))?;
    let provider = provider_for(hosts, store, &host)
        .ok_or_else(|| format!("Unknown host {host}: assign GitHub or GitLab first"))?;
    Ok(RepoRef::new(provider, host, &path))
}

/// The repository of the checkout containing `dir`, chosen like the TUI does
/// at start: the remembered remote, or the only remote identity.
pub fn checkout_repo(dir: &Path, hosts: &[HostEntry], store: &Store) -> Result<RepoRef, String> {
    let checkout = context::checkout(dir)
        .ok_or_else(|| format!("{} is not a git checkout; pass --repo URL", dir.display()))?;
    let identities = checkout.identities();
    let remembered = store
        .checkout_remote
        .get(&checkout.root.display().to_string());
    let chosen = identities
        .iter()
        .find(|r| Some(&r.url) == remembered)
        .or_else(|| (identities.len() == 1).then(|| &identities[0]))
        .ok_or_else(|| match identities.len() {
            0 => "This checkout has no GitHub/GitLab remote; pass --repo URL".to_owned(),
            _ => "Several remote identities; pass --repo URL".to_owned(),
        })?;
    let provider = provider_for(hosts, store, &chosen.host).ok_or_else(|| {
        format!(
            "Unknown host {}: assign GitHub or GitLab in the TUI first",
            chosen.host
        )
    })?;
    Ok(RepoRef::new(provider, chosen.host.clone(), &chosen.path))
}

/// Local checkout of `repo`: a clone gtui made, or the checkout gtui started in.
pub fn local_path_of(store: &Store, checkout: Option<&Checkout>, repo: &RepoRef) -> Option<String> {
    if let Some(path) = store.local_paths.get(&repo.full()) {
        return Some(path.clone());
    }
    let checkout = checkout?;
    checkout
        .remotes
        .iter()
        .any(|r| r.host == repo.host && r.path == repo.path)
        .then(|| checkout.root.display().to_string())
}

pub fn view_filters(provider: Provider, view: WorkView) -> Filters {
    match view {
        WorkView::Overview => Filters::default(),
        WorkView::Requests => requests::filters(provider),
        WorkView::Issues => issues::filters(),
        WorkView::Branches => branches::filters(provider),
        WorkView::Cicd => cicd::filters(provider),
        WorkView::Registry => registry::filters(provider),
    }
}

/// Sets filters by key; unlike [`Filters::set`] an unknown key is an error.
pub fn set_filters(filters: &mut Filters, pairs: &[(String, String)]) -> Result<(), String> {
    for (key, value) in pairs {
        if !filters.fields.iter().any(|f| f.key == key) {
            let known: Vec<&str> = filters.fields.iter().map(|f| f.key).collect();
            return Err(format!(
                "unknown filter {key} (known: {})",
                known.join(", ")
            ));
        }
        filters.set(key, value);
    }
    Ok(())
}

/// Page `page` (1-based) of a work view. Overview has no remote list; see [`overview_rows`].
pub fn load_page(
    view: WorkView,
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
) -> Result<Page, CliError> {
    match view {
        WorkView::Requests => requests::load_page(repo, filters, page, me),
        WorkView::Issues => issues::load_page(repo, filters, page, me),
        WorkView::Branches => branches::load_page(repo, filters, page),
        WorkView::Cicd => cicd::load_page(repo, filters, page),
        WorkView::Registry => registry::load_page(repo, filters, page, me),
        WorkView::Overview => Ok(Page::default()),
    }
}

/// Rows of the Overview view: the repository summary and links to the other views.
pub fn overview_rows(repo: &RepoRef, local_path: Option<&str>) -> Vec<Row> {
    let repo = repo.clone();
    let paths: Vec<String> = local_path.map(str::to_owned).into_iter().collect();
    let item = |key: &str, text: &str, hint: &str| {
        Row::new(
            format!("overview:{key}"),
            text.to_owned(),
            vec![
                Cell::flex(text.to_owned()),
                Cell::fixed(hint.to_owned(), 30, Tone::Muted).optional(1),
            ],
        )
    };
    vec![
        item(
            "summary",
            "Repository summary",
            "description, URL, permissions",
        )
        .open(Open::Load(repositories::summary(repo.clone(), paths)))
        .url(Some(repo.web_url())),
        item(
            "requests",
            repo.provider.requests_title(),
            "review state and checks",
        )
        .open(Open::View(WorkView::Requests)),
        item("issues", "Issues", "issue tracker").open(Open::View(WorkView::Issues)),
        item("branches", "Branches", "remote branches, last commit")
            .open(Open::View(WorkView::Branches)),
        item("cicd", "CI/CD", "runs, jobs, environments").open(Open::View(WorkView::Cicd)),
        item("registry", "Container Registry", "images, versions, tags")
            .open(Open::View(WorkView::Registry)),
    ]
}

/// Actions of a work view itself (New pull request, Run pipeline, …).
pub fn view_actions(view: WorkView, repo: &RepoRef) -> Vec<Action> {
    match view {
        WorkView::Requests => requests::view_actions(repo),
        WorkView::Issues => issues::view_actions(repo),
        WorkView::Cicd => cicd::view_actions(repo),
        _ => Vec::new(),
    }
}

/// Actions of the repository itself, as `[2]` offers them on a repository row.
pub fn repo_actions(repo: &RepoRef) -> Vec<Action> {
    let mut out = repositories::object_actions(repo);
    out.extend(repositories::view_actions());
    out
}

/// Rows of a view and the actions offered on the list itself, for front ends
/// without panels: Overview carries the repository's own actions (as `[2]`).
pub fn list(
    view: WorkView,
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
    local_path: Option<&str>,
) -> Result<(Page, Vec<Action>), CliError> {
    match view {
        WorkView::Overview => Ok((
            Page {
                rows: overview_rows(repo, local_path),
                more: false,
            },
            repo_actions(repo),
        )),
        _ => Ok((
            load_page(view, repo, filters, page, me)?,
            view_actions(view, repo),
        )),
    }
}

/// What [`walk`] reached.
pub struct Walk {
    /// The last detail opened; `None` when nothing was opened.
    pub detail: Option<Detail>,
    /// Named actions there: the picked row's, then the nearest detail's, then
    /// the view's (only on the list itself), first name wins as in the TUI.
    pub actions: Vec<Action>,
}

/// The detail an `Open` leads to, if it is a detail.
pub fn open(open: &Open) -> Result<Option<Detail>, CliError> {
    match open {
        Open::Child(detail) => Ok(Some((**detail).clone())),
        Open::Load(loader) => loader().map(Some),
        _ => Ok(None),
    }
}

/// Follows `path` from a list like Enter does in the TUI: each key picks a row
/// of the current list by its key, or a section of the current detail by name.
/// The last pick is opened only when `open_last` (actions need no detail).
pub fn walk(
    rows: Vec<Row>,
    path: &[String],
    base: Vec<Action>,
    open_last: bool,
) -> Result<Walk, CliError> {
    let mut rows = rows;
    let mut sections: Vec<Section> = Vec::new();
    let mut nearest: Vec<Action> = Vec::new();
    let mut detail = None;
    let mut picked: Vec<Action> = Vec::new();
    for (i, key) in path.iter().enumerate() {
        let last = i + 1 == path.len();
        let (target, row_actions) = if let Some(row) = rows.iter().find(|r| r.key == *key) {
            (row.open.clone(), row.actions.clone())
        } else if let Some(section) = sections.iter().find(|s| s.name == key) {
            (section.open.clone(), Vec::new())
        } else {
            return Err(CliError::NotFound(format!("{key} is not in this list")));
        };
        picked = row_actions;
        if last && !open_last {
            break;
        }
        let Some(next) = open(&target)? else {
            return Err(CliError::Unsupported(format!(
                "{key} does not open a detail ({target:?})"
            )));
        };
        rows = match &next.body {
            Body::List { rows, .. } => rows.clone(),
            Body::Text { .. } => Vec::new(),
        };
        sections = next.sections.clone();
        if !next.actions.is_empty() {
            nearest = next.actions.clone();
        }
        detail = Some(next);
    }
    let mut actions = picked;
    actions.extend(nearest);
    if path.len() <= 1 {
        actions.extend(base);
    }
    let mut seen = Vec::new();
    actions.retain(|a| {
        let fresh = !seen.contains(&a.name);
        seen.push(a.name);
        fresh
    });
    Ok(Walk { detail, actions })
}

/// What an action builder may know, for a front end without TUI state: the
/// CLI account, the local checkout of `repo` and the remembered engine.
pub fn ctx(repo: &RepoRef, hosts: &[HostEntry], store: &Store, dir: &Path) -> Ctx {
    let checkout = context::checkout(dir);
    let local_path = local_path_of(store, checkout.as_ref(), repo);
    let checkout_root = checkout.as_ref().map(|c| c.root.display().to_string());
    let branch = match &local_path {
        Some(path) if Some(path) == checkout_root.as_ref() => {
            checkout.as_ref().and_then(|c| c.branch.clone())
        }
        Some(path) => cli::run_in(
            "git",
            &["rev-parse", "--abbrev-ref", "HEAD"],
            "",
            Some(Path::new(path)),
        )
        .ok()
        .map(|b| b.trim().to_owned()),
        None => None,
    };
    let host = repo.host_ref();
    // shortcut: only the target host's account is looked up (the TUI knows all of them).
    let me = context::account(&host).ok();
    Ctx {
        hosts: hosts
            .iter()
            .filter(|h| h.cli_installed)
            .map(|h| (h.host.clone(), me.clone().filter(|_| h.host == host)))
            .collect(),
        me,
        local_path,
        branch,
        engine: store.engine.clone(),
        cwd: dir.display().to_string(),
    }
}

/// Prepares the action named `name` (reads fresh provider data). `ctx` is only
/// built once the action is known to exist and not be blocked.
pub fn prepare(
    actions: &[Action],
    name: &str,
    ctx: impl FnOnce() -> Ctx,
) -> Result<Spec, CliError> {
    let action = actions
        .iter()
        .find(|a| a.name == name)
        .ok_or_else(|| CliError::NotFound(format!("{name} is not available here")))?;
    if let Some(reason) = &action.blocked {
        return Err(CliError::Unsupported(format!("{name}: {reason}")));
    }
    match &action.kind {
        ActionKind::Form(builder) => builder(&ctx()),
        ActionKind::Handoff(program, _) => Err(CliError::Unsupported(format!(
            "{name} hands the terminal to {program}; run it from the TUI"
        ))),
    }
}

/// Fills `spec` with `values` (keys it does not have are refused), checks it
/// like the form does and executes it. Output goes to `events` as it arrives.
pub fn execute(spec: &Spec, values: &Values, events: Sender<Event>) -> Result<Outcome, CliError> {
    let mut filled = spec.values();
    for (key, value) in &values.0 {
        if !filled.0.contains_key(key) {
            return Err(CliError::Other(format!(
                "{} has no field {key}",
                spec.title
            )));
        }
        filled.0.insert(key.clone(), value.clone());
    }
    spec.validate(&filled).map_err(CliError::Other)?;
    (spec.execute)(&filled, &OpHandle::with_events(events))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::shared::action::{Executor, Field, Style};

    fn repo() -> RepoRef {
        RepoRef::new(Provider::GitHub, "github.com", "team/app")
    }

    #[test]
    fn walk_picks_rows_and_sections() {
        let child = Detail::text("child", "Child", Vec::new()).section(
            "Diff",
            Open::Child(Box::new(Detail::text("diff", "Diff", Vec::new()))),
        );
        let rows = vec![
            Row::new("a", "A", Vec::new())
                .open(Open::Child(Box::new(child)))
                .actions(vec![Action::blocked("Merge", "no")]),
        ];
        let base = vec![Action::blocked("New", "no")];
        let walk = walk(rows.clone(), &["a".into()], base.clone(), false).unwrap();
        assert!(walk.detail.is_none());
        let names: Vec<_> = walk.actions.iter().map(|a| a.name).collect();
        assert_eq!(names, ["Merge", "New"]);
        let walk = walk_to(rows.clone(), &["a", "Diff"]);
        assert_eq!(walk.detail.unwrap().key, "diff");
        assert!(super::walk(rows, &["b".into()], Vec::new(), true).is_err());
    }

    fn walk_to(rows: Vec<Row>, path: &[&str]) -> Walk {
        let path: Vec<String> = path.iter().map(|p| (*p).to_owned()).collect();
        walk(rows, &path, Vec::new(), true).unwrap()
    }

    #[test]
    fn execute_fills_known_fields_only() {
        let execute: Executor = Arc::new(|v: &Values, op: &OpHandle| {
            op.log(&format!("body={}", v.get("body")));
            Ok(Outcome::done("sent"))
        });
        let spec = Spec::new("Comment", Style::Write, "Publish", execute)
            .field(Field::multiline("body", "Comment", "").required());
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(execute_with(&spec, &[], tx.clone()).is_err());
        assert!(execute_with(&spec, &[("nope", "x")], tx.clone()).is_err());
        let outcome = execute_with(&spec, &[("body", "hi")], tx).unwrap();
        assert_eq!(outcome.message, "sent");
        assert_eq!(
            rx.recv().unwrap(),
            Event::Log {
                text: "body=hi".into()
            }
        );
    }

    fn execute_with(
        spec: &Spec,
        pairs: &[(&str, &str)],
        tx: Sender<Event>,
    ) -> Result<Outcome, CliError> {
        let values = Values(
            pairs
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        );
        execute(spec, &values, tx)
    }

    #[test]
    fn overview_needs_no_network() {
        let rows = overview_rows(&repo(), None);
        assert_eq!(rows[0].key, "overview:summary");
        assert_eq!(rows.len(), 6);
    }
}
