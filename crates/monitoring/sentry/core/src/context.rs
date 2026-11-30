//! Organizations, their projects and environments.

use crate::sentry::{ApiError, ApiResult, Client, Environment, Org, Project, decode};

/// Region URL for org-scoped calls; sentry.io keeps EU orgs on their own host.
pub fn org_base(org: &Org, host: &str) -> String {
    org.links
        .region_url
        .clone()
        .unwrap_or_else(|| host.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

pub fn orgs(c: &Client, host: &str) -> ApiResult<Vec<Org>> {
    let url = format!("{host}/api/0/organizations/");
    c.get(&url, &[]).and_then(|(v, _)| decode(v))
}

pub fn projects(c: &Client, host: &str, org: &Org) -> ApiResult<Vec<Project>> {
    let url = format!(
        "{}/api/0/organizations/{}/projects/",
        org_base(org, host),
        org.slug
    );
    // shortcut: first 100 projects only, page through `next_cursor` when orgs get bigger.
    c.get(&url, &[("per_page", "100".into())])
        .and_then(|(v, _)| decode(v))
}

pub fn environments(
    c: &Client,
    host: &str,
    org: &Org,
    project: &str,
) -> ApiResult<Vec<Environment>> {
    let url = format!(
        "{}/api/0/projects/{}/{project}/environments/",
        org_base(org, host),
        org.slug
    );
    c.get(&url, &[]).and_then(|(v, _)| decode(v))
}

/// The organization with this slug, for front ends that only know the slug.
pub fn find_org(c: &Client, host: &str, slug: &str) -> ApiResult<Org> {
    orgs(c, host)?
        .into_iter()
        .find(|o| o.slug == slug)
        .ok_or_else(|| ApiError::Status(404, format!("no organization {slug}")))
}

pub fn find_project(c: &Client, host: &str, org: &Org, slug: &str) -> ApiResult<Project> {
    projects(c, host, org)?
        .into_iter()
        .find(|p| p.slug == slug)
        .ok_or_else(|| ApiError::Status(404, format!("no project {slug} in {}", org.slug)))
}
