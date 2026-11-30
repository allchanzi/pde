//! `[1] Context`: organizations, their projects, environment and period.

use crate::ui::tui::shared::list::Cursor;
use sentry_core::sentry::{Org, Project};

pub struct OrgNode {
    pub org: Org,
    pub projects: Option<Vec<Project>>,
    pub expanded: bool,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Org(usize),
    Project(usize, usize),
    Environment,
    Period,
}

#[derive(Default)]
pub struct Context {
    pub orgs: Vec<OrgNode>,
    pub loading: bool,
    pub error: Option<String>,
    pub cursor: Cursor,
}

impl Context {
    pub fn set_orgs(&mut self, orgs: Vec<Org>) {
        let single = orgs.len() == 1;
        self.orgs = orgs
            .into_iter()
            .map(|org| OrgNode {
                org,
                projects: None,
                expanded: single,
                loading: false,
                error: None,
            })
            .collect();
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (o, node) in self.orgs.iter().enumerate() {
            rows.push(Row::Org(o));
            if node.expanded {
                rows.extend(
                    (0..node.projects.as_ref().map_or(0, Vec::len)).map(|p| Row::Project(o, p)),
                );
            }
        }
        rows.extend([Row::Environment, Row::Period]);
        rows
    }

    pub fn current(&self) -> Option<Row> {
        self.rows().get(self.cursor.index).copied()
    }

    pub fn org_index(&self, slug: &str) -> Option<usize> {
        self.orgs.iter().position(|n| n.org.slug == slug)
    }

    /// Text of a row; `active` is the (org, project) slug pair in use.
    pub fn row_text(
        &self,
        row: Row,
        active: Option<(&str, &str)>,
        environment: &str,
        period: &str,
    ) -> String {
        match row {
            Row::Org(o) => {
                let node = &self.orgs[o];
                let mark = if node.expanded { "-" } else { "+" };
                let state = if node.loading {
                    "  loading…".to_owned()
                } else if let Some(error) = &node.error {
                    format!("  {error}")
                } else if node.expanded && node.projects.as_ref().is_some_and(Vec::is_empty) {
                    "  no projects".to_owned()
                } else {
                    String::new()
                };
                format!("{mark} {}{state}", node.org.slug)
            }
            Row::Project(o, p) => {
                let (org, project) = (
                    &self.orgs[o].org.slug,
                    &self.orgs[o].projects.as_ref().expect("row exists")[p].slug,
                );
                let star = if active == Some((org.as_str(), project.as_str())) {
                    "*"
                } else {
                    " "
                };
                format!("  {star} {project}")
            }
            Row::Environment => format!("Environment: {environment}"),
            Row::Period => format!("Period: last {period}"),
        }
    }
}
