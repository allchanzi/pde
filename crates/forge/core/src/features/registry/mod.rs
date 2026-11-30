//! Container Registry slice: GHCR packages/versions and GitLab registry
//! repositories/tags. A container repository is an image path, not the git
//! repository; a tag is a moving name, the digest is the content identity.
mod write;

use std::sync::Arc;

use crate::shared::cli::{self, CliError};
use crate::shared::doc::state_tone;
use crate::shared::doc::{Cell, Detail, Loader, Open, Page, Row, TextLine, Tone};
use crate::shared::form::{Field, Filters};
use crate::shared::identity::{Provider, RepoRef, encode};
use crate::shared::time;

pub const PAGE: usize = 30;

pub fn filters(provider: Provider) -> Filters {
    let scope = Field::choice(
        "scope",
        "Scope",
        &["Linked to repository", "Owner packages"],
    )
    .shown();
    let scope = match provider {
        Provider::GitHub => scope,
        Provider::GitLab => scope.unsupported("GitLab registries belong to the project"),
    };
    Filters::new(vec![scope, Field::text("name", "Image name")])
}

/// Empty state that names what is missing instead of a bare empty table.
pub fn empty_text(filters: &Filters) -> &'static str {
    if filters.get("scope") == "Owner packages" {
        "No container packages for this owner"
    } else {
        "No linked images"
    }
}

/// Registry host of a git host: `ghcr.io` for github.com.
fn ghcr_host(repo: &RepoRef) -> String {
    if repo.host == "github.com" {
        "ghcr.io".into()
    } else {
        format!("containers.{}", repo.host)
    }
}

pub fn load_page(
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
) -> Result<Page, CliError> {
    let result = match repo.provider {
        Provider::GitHub => github_list(repo, filters, page, me),
        Provider::GitLab => gitlab_list(repo, filters, page),
    };
    result.map_err(|error| match error {
        CliError::Permission(_) => {
            CliError::Permission("Package access required (read:packages)".into())
        }
        CliError::NotFound(_) if repo.provider == Provider::GitLab => {
            CliError::NotFound("Registry disabled for this project, or no access".into())
        }
        other => other,
    })
}

/// API prefix of the package owner: the user, an organization or another user.
fn github_owner_base(repo: &RepoRef, me: Option<&str>) -> Result<String, CliError> {
    let owner = repo.owner();
    if me.is_some_and(|me| me.eq_ignore_ascii_case(owner)) {
        return Ok("user".into());
    }
    let user = cli::api_json(repo.provider, &repo.host, &format!("users/{owner}"))?;
    Ok(if cli::s(&user, "type") == "Organization" {
        format!("orgs/{owner}")
    } else {
        format!("users/{owner}")
    })
}

fn github_list(
    repo: &RepoRef,
    filters: &Filters,
    page: usize,
    me: Option<&str>,
) -> Result<Page, CliError> {
    let base = github_owner_base(repo, me)?;
    let items = cli::array(cli::api_json(
        repo.provider,
        &repo.host,
        &format!("{base}/packages?package_type=container&per_page={PAGE}&page={page}"),
    )?)?;
    let more = items.len() >= PAGE;
    let owner_scope = filters.get("scope") == "Owner packages";
    let name = filters.get("name");
    let registry = ghcr_host(repo);
    let rows = items
        .iter()
        .filter(|p| {
            let linked = cli::ps(p, &["repository", "full_name"]);
            owner_scope || linked.eq_ignore_ascii_case(&repo.path)
        })
        .filter(|p| {
            name.is_empty() || crate::shared::text::smart_contains(cli::s(p, "name"), &name)
        })
        .map(|p| {
            let package = cli::s(p, "name").to_owned();
            let owner = cli::ps(p, &["owner", "login"]);
            let owner = if owner.is_empty() {
                repo.owner().to_owned()
            } else {
                owner.to_owned()
            };
            let image = format!(
                "{registry}/{}/{}",
                owner.to_lowercase(),
                package.to_lowercase()
            );
            let linked = cli::ps(p, &["repository", "full_name"]);
            let link = if linked.is_empty() {
                "UNLINKED".to_owned()
            } else {
                format!("{}/{linked}", repo.host)
            };
            let visibility = cli::s(p, "visibility").to_uppercase();
            let loader_repo = repo.clone();
            let loader_base = base.clone();
            let loader_image = image.clone();
            let loader_link = link.clone();
            let loader_package = package.clone();
            let loader: Loader = Arc::new(move || {
                github_versions(
                    &loader_repo,
                    &loader_base,
                    &loader_package,
                    &loader_image,
                    &loader_link,
                )
            });
            let mut cells = vec![
                Cell::middle(format!("{owner}/{package}")),
                Cell::fixed(visibility.clone(), 9, state_tone(&visibility)),
                Cell::fixed(
                    format!("updated {}", time::ago(cli::s(p, "updated_at"))),
                    14,
                    Tone::Muted,
                )
                .optional(1),
            ];
            if owner_scope {
                cells.push(Cell::fixed(
                    link.clone(),
                    20,
                    if linked.is_empty() {
                        Tone::Warn
                    } else {
                        Tone::Muted
                    },
                ));
            }
            Row::new(
                format!("package:{}", cli::num(p, "id").unwrap_or(0)),
                format!("image {image}"),
                cells,
            )
            .url(cli::opt(p, "html_url"))
            .actions(write::image_actions(&image))
            .copy("image reference", image)
            .open(Open::Load(loader))
        })
        .collect();
    Ok(Page { rows, more })
}

fn github_versions(
    repo: &RepoRef,
    base: &str,
    package: &str,
    image: &str,
    link: &str,
) -> Result<Detail, CliError> {
    let versions = cli::array(cli::api_json(
        repo.provider,
        &repo.host,
        &format!(
            "{base}/packages/container/{}/versions?per_page={PAGE}",
            encode(package)
        ),
    )?)?;
    let rows: Vec<Row> = versions
        .iter()
        .map(|v| {
            let id = cli::num(v, "id").unwrap_or(0).to_string();
            let digest = cli::s(v, "name").to_owned();
            let tags: Vec<String> = cli::path(v, &["metadata", "container", "tags"])
                .as_array()
                .map(|t| {
                    t.iter()
                        .filter_map(|t| t.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let detail = version_detail(VersionInfo {
                kind: "version",
                id: id.clone(),
                image: image.to_owned(),
                tags: tags.clone(),
                digest: digest.clone(),
                created: cli::s(v, "updated_at").to_owned(),
                size: None,
                link: link.to_owned(),
                url: cli::opt(v, "html_url"),
                github: true,
            })
            .actions(write::gh_version_actions(repo, base, package, &id, image));
            version_row(&id, &tags, &digest, cli::s(v, "updated_at"), detail)
        })
        .collect();
    Ok(versions_detail(
        image,
        "versions",
        rows,
        "Each row is a GHCR version; one version can carry several tags.",
    ))
}

fn version_row(id: &str, tags: &[String], digest: &str, updated: &str, detail: Detail) -> Row {
    let short = digest
        .strip_prefix("sha256:")
        .map_or(digest.to_owned(), |d| {
            format!("sha256:{}", &d[..d.len().min(12)])
        });
    let tags_text = if tags.is_empty() {
        "untagged".into()
    } else {
        tags.join(", ")
    };
    let mut row = Row::new(
        format!("version:{id}"),
        detail.title.clone(),
        vec![
            Cell::fixed(id, 12, Tone::Accent),
            Cell::flex(tags_text),
            Cell::fixed(short, 20, Tone::Muted).optional(2),
            Cell::fixed(time::ago(updated), 5, Tone::Muted).optional(1),
        ],
    )
    .url(detail.url.clone());
    row.copies = detail.copies.clone();
    row.actions = detail.actions.clone();
    row.open(Open::Child(Box::new(detail)))
}

fn versions_detail(image: &str, noun: &str, rows: Vec<Row>, hint: &str) -> Detail {
    let empty = rows.is_empty();
    let header = vec![
        TextLine::tone(format!("Image: {image}"), Tone::Heading),
        TextLine::tone(
            if empty {
                format!("No {noun} for this image.")
            } else {
                format!("{} {noun} · {hint}", rows.len())
            },
            Tone::Muted,
        ),
    ];
    Detail::list(
        format!("versions:{image}"),
        format!("{image} - {noun}"),
        header,
        rows,
    )
    .copy("image reference", image.to_owned())
}

struct VersionInfo {
    /// `version` (GHCR) or `tag` (GitLab).
    kind: &'static str,
    id: String,
    image: String,
    tags: Vec<String>,
    digest: String,
    created: String,
    size: Option<u64>,
    link: String,
    url: Option<String>,
    github: bool,
}

fn version_detail(info: VersionInfo) -> Detail {
    let digest_known = info.digest.starts_with("sha256:");
    let mut lines = vec![
        TextLine::new(format!("Image: {}", info.image)),
        if info.github {
            TextLine::new(format!(
                "Version ID: {} | Tags: {}",
                info.id,
                if info.tags.is_empty() {
                    "untagged".into()
                } else {
                    info.tags.join(", ")
                }
            ))
        } else {
            TextLine::new(format!("Tag: {}", info.id))
        },
        TextLine::new("Digest:"),
        TextLine::tone(
            if digest_known {
                info.digest.clone()
            } else {
                "Unavailable".into()
            },
            Tone::Accent,
        ),
        TextLine::new(format!(
            "Platform/size: {}",
            match info.size {
                Some(size) => format!("platform unavailable · total size {} bytes", size),
                None => "unavailable from current metadata source".into(),
            }
        )),
        TextLine::new(format!("Updated: {}", time::stamp(&info.created))),
        TextLine::new(format!("Repository link: {}", info.link)),
        TextLine::blank(),
    ];
    if digest_known {
        lines.push(TextLine::tone(
            "Space Space → Copy digest reference / Copy pull command · pull and delete are planned for M1",
            Tone::Muted,
        ));
    } else {
        lines.push(TextLine::tone(
            "Digest unknown: only the tag reference can be copied; Tag can change.",
            Tone::Warn,
        ));
    }
    if info.github && info.tags.len() > 1 {
        lines.push(TextLine::tone(
            format!(
                "Delete version would affect all {} listed tags.",
                info.tags.len()
            ),
            Tone::Warn,
        ));
    }
    let title = if info.github {
        format!("Image version {}", info.id)
    } else {
        format!("Image tag {}", info.id)
    };
    let mut detail = Detail::text(format!("{}:{}", info.kind, info.id), title, lines).url(info.url);
    if digest_known {
        let reference = format!("{}@{}", info.image, info.digest);
        detail = detail
            .copy("digest reference", reference.clone())
            .copy("pull command", format!("docker pull {reference}"));
    }
    if let Some(tag) = info.tags.first() {
        detail = detail.copy(
            "tag reference (Tag can change)",
            format!("{}:{tag}", info.image),
        );
    }
    detail.copy("image reference", info.image)
}

fn gitlab_list(repo: &RepoRef, filters: &Filters, page: usize) -> Result<Page, CliError> {
    let items = cli::array(cli::api_json(
        repo.provider,
        &repo.host,
        &format!(
            "projects/{}/registry/repositories?per_page={PAGE}&page={page}&tags_count=true",
            repo.gl_id()
        ),
    )?)?;
    let more = items.len() >= PAGE;
    let name = filters.get("name");
    let rows = items
        .iter()
        .filter(|r| {
            name.is_empty() || crate::shared::text::smart_contains(cli::s(r, "path"), &name)
        })
        .map(|r| {
            let id = cli::num(r, "id").unwrap_or(0);
            let location = cli::s(r, "location").to_owned();
            let tags =
                cli::num(r, "tags_count").map_or("tags UNKNOWN".into(), |n| format!("{n} tags"));
            let loader_repo = repo.clone();
            let loader_location = location.clone();
            let loader: Loader = Arc::new(move || gitlab_tags(&loader_repo, id, &loader_location));
            Row::new(
                format!("registry:{id}"),
                format!("image {location}"),
                vec![
                    Cell::middle(cli::s(r, "path")),
                    Cell::fixed(tags, 10, Tone::Muted),
                    Cell::fixed(
                        format!("created {}", time::ago(cli::s(r, "created_at"))),
                        14,
                        Tone::Muted,
                    )
                    .optional(1),
                ],
            )
            .url(Some(format!("{}/container_registry/{id}", repo.web_url())))
            .actions(write::image_actions(&location))
            .copy("image reference", location)
            .open(Open::Load(loader))
        })
        .collect();
    Ok(Page { rows, more })
}

fn gitlab_tags(repo: &RepoRef, registry_id: u64, location: &str) -> Result<Detail, CliError> {
    let base = format!(
        "projects/{}/registry/repositories/{registry_id}/tags",
        repo.gl_id()
    );
    let tags = cli::array(cli::api_json(
        repo.provider,
        &repo.host,
        &format!("{base}?per_page=100"),
    )?)?;
    let rows: Vec<Row> = tags
        .iter()
        .map(|t| {
            let name = cli::s(t, "name").to_owned();
            let loader_repo = repo.clone();
            let loader_base = base.clone();
            let loader_location = location.to_owned();
            let loader_name = name.clone();
            let loader: Loader = Arc::new(move || {
                let v = cli::api_json(
                    loader_repo.provider,
                    &loader_repo.host,
                    &format!("{loader_base}/{}", encode(&loader_name)),
                )?;
                Ok(version_detail(VersionInfo {
                    kind: "tag",
                    id: loader_name.clone(),
                    image: loader_location.clone(),
                    tags: vec![loader_name.clone()],
                    digest: cli::s(&v, "digest").to_owned(),
                    created: cli::s(&v, "created_at").to_owned(),
                    size: cli::num(&v, "total_size"),
                    link: loader_repo.full(),
                    url: Some(format!(
                        "{}/container_registry/{registry_id}",
                        loader_repo.web_url()
                    )),
                    github: false,
                })
                .actions(write::gl_tag_actions(
                    &loader_repo,
                    registry_id,
                    &loader_name,
                    &loader_location,
                )))
            });
            Row::new(
                format!("tag:{name}"),
                format!("tag {name}"),
                vec![
                    Cell::fixed(name.clone(), 24, Tone::Accent),
                    Cell::middle(cli::s(t, "location")),
                ],
            )
            .copy("tag reference (Tag can change)", cli::s(t, "location"))
            .actions(write::gl_tag_actions(repo, registry_id, &name, location))
            .open(Open::Load(loader))
        })
        .collect();
    Ok(versions_detail(
        location,
        "tags",
        rows,
        "each row is a GitLab tag; Delete tag removes only that tag.",
    ))
}

/// Parsing helper kept for tests of the GHCR version shape.
#[cfg(test)]
fn tags_of(v: &serde_json::Value) -> Vec<String> {
    cli::path(v, &["metadata", "container", "tags"])
        .as_array()
        .map(|t| {
            t.iter()
                .filter_map(|t| t.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_detail_prefers_digest() {
        let v = json!({"id": 8672, "name": "sha256:abc", "metadata": {"container": {"tags": ["latest", "v1.4.0"]}}});
        let tags = tags_of(&v);
        let detail = version_detail(VersionInfo {
            kind: "version",
            id: "8672".into(),
            image: "ghcr.io/team/payments/api".into(),
            tags,
            digest: "sha256:abc".into(),
            created: String::new(),
            size: None,
            link: "github.com/team/payments".into(),
            url: None,
            github: true,
        });
        let copies: Vec<_> = detail
            .copies
            .iter()
            .map(|(n, v)| (*n, v.as_str()))
            .collect();
        assert!(copies.contains(&(
            "pull command",
            "docker pull ghcr.io/team/payments/api@sha256:abc"
        )));
        assert!(copies.contains(&(
            "tag reference (Tag can change)",
            "ghcr.io/team/payments/api:latest"
        )));
        let crate::shared::doc::Body::Text { lines, .. } = &detail.body else {
            panic!("text");
        };
        assert!(
            lines
                .iter()
                .any(|l| l.text().contains("affect all 2 listed tags"))
        );
    }

    #[test]
    fn ghcr_hosts() {
        let gh = RepoRef::new(Provider::GitHub, "github.com", "team/payments");
        assert_eq!(ghcr_host(&gh), "ghcr.io");
        let ghe = RepoRef::new(Provider::GitHub, "ghe.example.com", "team/payments");
        assert_eq!(ghcr_host(&ghe), "containers.ghe.example.com");
    }
}
