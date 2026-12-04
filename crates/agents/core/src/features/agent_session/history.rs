//! Conversations the provider CLIs store themselves, so Home offers the same
//! history as their own resume pickers (`claude /resume`, `codex resume`),
//! including conversations started outside Factory. Each client reads its own store.
pub use crate::clients::Conversation;
use crate::contracts::provider::Provider;
use std::path::PathBuf;

/// Where each client keeps its configuration and transcripts.
pub struct Stores(Vec<(Provider, PathBuf)>);
impl Stores {
    pub fn from_env() -> Self {
        Self(
            Provider::ALL
                .into_iter()
                .filter_map(|p| Some((p, p.client().home()?)))
                .collect(),
        )
    }
}

/// Newest conversations first, at most `limit`. Unreadable or empty
/// transcripts and non-interactive runs (`claude -p`, `codex exec`, sub-agents)
/// are skipped.
pub fn conversations(stores: &Stores, limit: usize) -> Vec<Conversation> {
    let mut found: Vec<_> = stores
        .0
        .iter()
        .flat_map(|(provider, home)| provider.client().conversations(home, limit))
        .collect();
    found.sort_by_key(|c| std::cmp::Reverse(c.updated));
    found.truncate(limit);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::{
        fs::{self, File},
        path::Path,
        time::UNIX_EPOCH,
    };

    fn write(path: &Path, lines: &[Value]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        fs::write(path, text.join("\n") + "\n").unwrap();
    }
    fn touch(path: &Path, seconds: u64) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn lists_claude_and_codex_conversations_newest_first_with_their_titles() {
        let root = std::env::temp_dir().join(format!(
            "fleetui-history-{}",
            crate::contracts::new_id().unwrap()
        ));
        let claude_home = root.join("claude");
        let claude = claude_home.join("projects");
        let codex = root.join("codex");
        let user = |text: Value| {
            serde_json::json!({"type": "user", "cwd": "/work/a", "entrypoint": "cli",
                "message": {"role": "user", "content": text}})
        };
        let named = claude.join("-work-a/named.jsonl");
        write(
            &named,
            &[
                serde_json::json!({"type": "mode", "cwd": "/work/a", "entrypoint": "cli"}),
                user(serde_json::json!("<command-name>/clear</command-name>")),
                user(serde_json::json!([{"type": "text", "text": "Fix   the\nmap"}])),
                serde_json::json!({"type": "ai-title", "aiTitle": "Map fixes"}),
                serde_json::json!({"type": "custom-title", "customTitle": "My map work"}),
            ],
        );
        touch(&named, 30);
        let plain = claude.join("-work-a/plain.jsonl");
        write(&plain, &[user(serde_json::json!("Explain the journal"))]);
        touch(&plain, 10);
        let empty = claude.join("-work-a/empty.jsonl");
        write(
            &empty,
            &[serde_json::json!({"type": "mode", "cwd": "/work/a"})],
        );
        touch(&empty, 50);
        let headless = claude.join("-work-a/headless.jsonl");
        write(
            &headless,
            &[
                serde_json::json!({"type": "user", "cwd": "/work/a", "entrypoint": "sdk-cli",
                "message": {"content": "scripted"}}),
            ],
        );
        touch(&headless, 60);

        let meta = |id: &str, source: Value| {
            serde_json::json!({"type": "session_meta",
                "payload": {"id": id, "cwd": "/work/b", "source": source}})
        };
        let codex_user = |text: &str| {
            serde_json::json!({"type": "response_item", "payload": {"type": "message",
                "role": "user", "content": [{"type": "input_text", "text": text}]}})
        };
        let day = codex.join("sessions/2026/01/02");
        let indexed = day.join("rollout-a.jsonl");
        write(
            &indexed,
            &[
                meta("thread-a", serde_json::json!("cli")),
                codex_user("hello"),
            ],
        );
        touch(&indexed, 40);
        let unnamed = day.join("rollout-b.jsonl");
        write(
            &unnamed,
            &[
                meta("thread-b", serde_json::json!("vscode")),
                codex_user("<environment_context>…</environment_context>"),
                codex_user("Review pending changes"),
            ],
        );
        touch(&unnamed, 20);
        let agent = day.join("rollout-c.jsonl");
        write(
            &agent,
            &[
                meta("thread-c", serde_json::json!({"subagent": "review"})),
                codex_user("x"),
            ],
        );
        touch(&agent, 70);
        write(
            &codex.join("session_index.jsonl"),
            &[
                serde_json::json!({"id": "thread-a", "thread_name": "Old name"}),
                serde_json::json!({"id": "thread-a", "thread_name": "Generate SSH key"}),
            ],
        );

        let stores = Stores(vec![
            (Provider::Claude, claude_home),
            (Provider::Codex, codex),
        ]);
        let found = conversations(&stores, 10);
        let rows: Vec<(&str, Option<&str>, u64)> = found
            .iter()
            .map(|c| (c.id.as_str(), c.title.as_deref(), c.updated))
            .collect();
        assert_eq!(
            rows,
            [
                ("thread-a", Some("Generate SSH key"), 40),
                ("named", Some("My map work"), 30),
                ("thread-b", Some("Review pending changes"), 20),
                ("plain", Some("Explain the journal"), 10),
            ]
        );
        assert_eq!(found[0].provider, Provider::Codex);
        assert_eq!(found[0].cwd, PathBuf::from("/work/b"));
        assert_eq!(found[1].provider, Provider::Claude);
        assert_eq!(found[1].cwd, PathBuf::from("/work/a"));
        assert_eq!(conversations(&stores, 2).len(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}
