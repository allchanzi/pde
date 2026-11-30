use super::{Category, Entry, Evidence, Inventory, Mapping, clean, now};
use crate::clients::json_file;
use crate::contracts::config::LaunchParameters as Config;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
fn entry(category: Category, name: String, source: String, detail: &str) -> Entry {
    Entry {
        category,
        name: clean(&name),
        evidence: Evidence::Configured,
        detail: detail.into(),
        source: clean(&source),
        time: now(),
        agent: "main".into(),
    }
}
pub fn discover(config: &Config, cancel: &AtomicBool, mut result: Inventory) -> Inventory {
    let client = config.provider.unwrap_or_default().client();
    result.notes.push("Inventory is a scoped snapshot, not proof of enablement, connection or current context. Hosted/plugin/managed sources may be absent.".into());
    let roots: BTreeSet<PathBuf> = client.skill_roots(&config.cwd).into_iter().collect();
    let mut visited = BTreeSet::new();
    let mut remaining = 512;
    for root in roots {
        scan_skills(&root, 0, &mut remaining, &mut visited, &mut result, cancel);
    }
    if remaining == 0 {
        result
            .notes
            .push("Local skill scan limited to 512 directory entries.".into());
    }
    let (servers, notes) = client.mcp_servers(&config.cwd, cancel);
    result.notes.extend(notes.iter().map(|note| clean(note)));
    for server in servers {
        result.entries.push(entry(
            Category::Mcp,
            server.name,
            server.source,
            &server.detail,
        ));
    }
    for category in [
        Category::Mcp,
        Category::Skills,
        Category::Agents,
        Category::Knowledge,
    ] {
        if !result.entries.iter().any(|e| e.category == category) {
            let mut unknown = entry(
                category,
                "No inventory evidence".into(),
                "fleetui discovery".into(),
                "UNKNOWN, not proof of absence. Usage requires provider hooks or an explicit integration mapping.",
            );
            unknown.evidence = Evidence::Unknown;
            result.entries.push(unknown);
        }
    }
    result.entries.truncate(512);
    result
}
pub fn mapping_inventory(cwd: &Path) -> Inventory {
    let mut result = Inventory::default();
    let path = cwd.join(".fleetui/observability.json");
    if path.exists() {
        let mappings = json_file(&path)
            .and_then(|v| v.get("integrations").cloned())
            .and_then(|v| serde_json::from_value::<Vec<Mapping>>(v).ok());
        match mappings {
            Some(mappings)
                if mappings.len() <= 128
                    && mappings.iter().all(|m| {
                        !m.name.is_empty()
                            && !m.name.chars().any(char::is_control)
                            && !m.tool.chars().any(char::is_control)
                            && m.name.len() <= 200
                            && m.tool.starts_with("mcp__")
                            && m.tool.len() <= 200
                            && matches!(m.kind.as_str(), "rag" | "a2a")
                            && matches!(
                                m.resource_type.as_str(),
                                "" | "database" | "documents" | "files" | "api"
                            )
                    }) =>
            {
                for mapping in &mappings {
                    result.entries.push(entry(
                        if mapping.kind == "rag" {
                            Category::Knowledge
                        } else {
                            Category::Agents
                        },
                        mapping.name.clone(),
                        path.display().to_string(),
                        &format!(
                            "Declared {} integration via {}; actual use unknown",
                            mapping.kind, mapping.tool
                        ),
                    ));
                }
                result.mappings = mappings;
            }
            _ => result.notes.push(
                "Invalid .fleetui/observability.json; integration mappings were not applied."
                    .into(),
            ),
        }
    }
    result
}
fn scan_skills(
    path: &Path,
    depth: usize,
    remaining: &mut usize,
    visited: &mut BTreeSet<PathBuf>,
    result: &mut Inventory,
    cancel: &AtomicBool,
) {
    if *remaining == 0 || depth > 5 || cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(canonical) = path.canonicalize() else {
        return;
    };
    if !visited.insert(canonical) {
        return;
    }
    let skill = path.join("SKILL.md");
    if skill.is_file() {
        result.entries.push(entry(Category::Skills,path.file_name().unwrap_or_default().to_string_lossy().into_owned(),skill.display().to_string(),"Local skill file discovered; effective enablement, invocation and current context unknown"));
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for child in entries.flatten() {
        if *remaining == 0 {
            break;
        }
        *remaining -= 1;
        if child
            .file_type()
            .is_ok_and(|t| t.is_dir() || t.is_symlink())
        {
            scan_skills(&child.path(), depth + 1, remaining, visited, result, cancel);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "fleetui-discovery-{}",
                super::super::new_id().unwrap()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn mappings_require_explicit_kind_and_do_not_infer_rag_from_server_name() {
        let dir = Directory::new();
        fs::create_dir(dir.0.join(".fleetui")).unwrap();
        let path = dir.0.join(".fleetui/observability.json");
        fs::write(&path,json!({"integrations":[{"name":"Docs","tool":"mcp__docs__search","kind":"rag"},{"name":"Reviewer","tool":"mcp__bridge__send","kind":"a2a"}]}).to_string()).unwrap();
        let inventory = mapping_inventory(&dir.0);
        assert_eq!(inventory.mappings.len(), 2);
        assert_eq!(inventory.entries[0].evidence, Evidence::Configured);
        assert_eq!(inventory.entries[1].category, Category::Agents);
        fs::write(
            &path,
            json!({"integrations":[{"name":"Docs","tool":"mcp__rag__search","kind":"guess"}]})
                .to_string(),
        )
        .unwrap();
        let inventory = mapping_inventory(&dir.0);
        assert!(inventory.mappings.is_empty());
        assert!(!inventory.notes.is_empty());
        fs::write(&path, "invalid JSON").unwrap();
        assert!(mapping_inventory(&dir.0).mappings.is_empty());
    }
    #[test]
    fn local_skill_inventory_is_bounded_and_symlink_cycles_are_safe() {
        let dir = Directory::new();
        let root = dir.0.join("skills");
        fs::create_dir_all(root.join("review")).unwrap();
        fs::write(
            root.join("review/SKILL.md"),
            "---\nname: review\n---\nDo a review",
        )
        .unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let mut inventory = Inventory::default();
        let mut remaining = 10;
        scan_skills(
            &root,
            0,
            &mut remaining,
            &mut BTreeSet::new(),
            &mut inventory,
            &AtomicBool::new(false),
        );
        assert_eq!(inventory.entries.len(), 1);
        assert_eq!(inventory.entries[0].name, "review");
        assert!(inventory.entries[0].detail.contains("context unknown"));
    }
}
