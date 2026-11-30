//! Passive Codex transcript adapter: only selected public messages and agent metadata.
use super::{clean, communication};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use crate::contracts::AgentRecord;
fn texts(value: &Value) -> String {
    value
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}
/// Parse progress of one transcript. Transcripts only grow, so each refresh
/// reads just the bytes appended since the last one; the newest messages are
/// at the end and are never cut off by a size limit.
#[derive(Clone, Default)]
pub struct Cursor {
    /// Bytes consumed: always the end of the last complete line.
    offset: u64,
    record: AgentRecord,
    matched: bool,
    active: bool,
    child: bool,
}
/// Cursors by transcript path, carried from one refresh to the next.
pub type Cache = HashMap<PathBuf, Cursor>;
/// Bound the work of one refresh; the rest is read on the next one.
const READ_PER_REFRESH: u64 = 16 * 1024 * 1024;

impl Cursor {
    fn new(expected: &str) -> Self {
        Self {
            record: AgentRecord {
                id: expected.into(),
                ..AgentRecord::default()
            },
            ..Self::default()
        }
    }
    /// Feed complete lines; a trailing partial line is left for the next call.
    fn feed(&mut self, mut reader: impl BufRead) {
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) if line.last() != Some(&b'\n') => break,
                Ok(n) => {
                    self.offset += n as u64;
                    if let Ok(value) = serde_json::from_slice::<Value>(&line) {
                        self.line(&value);
                    }
                }
            }
        }
    }
    fn line(&mut self, value: &Value) {
        let record = &mut self.record;
        let payload = &value["payload"];
        if value["type"] == "session_meta" {
            if payload["id"] == record.id.as_str() {
                self.matched = true;
                record.name = clean(payload["agent_path"].as_str().unwrap_or("main"));
                record.parent = clean(payload["parent_thread_id"].as_str().unwrap_or(""));
                self.child = !record.parent.is_empty();
                self.active = !self.child;
            } else {
                self.active = false;
            }
            return;
        }
        if !self.matched || value["type"] != "response_item" {
            return;
        }
        let text = texts(payload);
        if payload["type"] == "agent_message"
            && text.contains("Message Type: NEW_TASK")
            && self.child
        {
            self.active = true;
            let encrypted = payload["content"].as_array().is_some_and(|blocks| {
                blocks
                    .iter()
                    .any(|block| block["type"] == "encrypted_content")
            });
            record.assignment = if encrypted {
                "Exact assignment unavailable: provider stored encrypted content.".into()
            } else {
                communication::text(
                    text.split_once("Payload:\n")
                        .map(|(_, body)| body)
                        .unwrap_or(&text),
                )
            };
            return;
        }
        if !self.active || payload["type"] != "message" {
            return;
        }
        if payload["role"] == "user" && !self.child {
            let is_user = payload
                .pointer("/internal_chat_message_metadata_passthrough/content_item_kinds")
                .and_then(Value::as_array)
                .is_some_and(|items| items.iter().any(|item| item == "user.text"));
            if is_user && !text.is_empty() {
                record.assignment = communication::text(&text);
            }
        }
        if payload["role"] == "assistant"
            && matches!(
                payload["phase"].as_str(),
                Some("commentary" | "final_answer")
            )
            && !text.is_empty()
        {
            if record.messages.len() == 64 {
                record.messages.remove(0);
            }
            record.last_message_time = clean(value["timestamp"].as_str().unwrap_or("Unavailable"));
            record.messages.push((
                clean(payload["phase"].as_str().unwrap_or("message")),
                communication::text(&text),
            ));
        }
    }
    fn result(&self) -> Option<AgentRecord> {
        self.matched.then(|| self.record.clone())
    }
    /// Continue reading `path` from where the last refresh stopped.
    fn advance(&mut self, path: &Path) -> Option<()> {
        let mut file = fs::File::open(path).ok()?;
        let length = file.metadata().ok()?.len();
        if length < self.offset {
            // Replaced or truncated: start over.
            *self = Self::new(&self.record.id);
        }
        if length > self.offset {
            file.seek(SeekFrom::Start(self.offset)).ok()?;
            self.feed(BufReader::new(file.take(READ_PER_REFRESH)));
        }
        Some(())
    }
}

#[cfg(test)]
pub fn parse(reader: impl BufRead, expected: &str) -> Option<AgentRecord> {
    let mut cursor = Cursor::new(expected);
    // A complete input: its end also ends the last line.
    cursor.feed(reader.chain(&b"\n"[..]));
    cursor.result()
}
fn locate(root: &Path, ids: &[String], depth: usize, budget: &mut usize, found: &mut Vec<PathBuf>) {
    if depth > 4 || *budget == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().take(*budget).collect();
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.file_name()));
    for entry in entries {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            locate(&entry.path(), ids, depth + 1, budget, found);
        } else if kind.is_file()
            && ids.iter().any(|id| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(&format!("{id}.jsonl"))
            })
        {
            found.push(entry.path());
        }
    }
}
/// Records of `ids`, reading only what each transcript appended since `cache`
/// last saw it. Transcripts already located are not searched for again.
pub fn load(ids: Vec<String>, cache: &mut Cache) -> Vec<AgentRecord> {
    let root = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")));
    let Some(root) = root else {
        return Vec::new();
    };
    let ids: Vec<_> = ids
        .into_iter()
        .filter(|id| id.len() == 36 && id.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-'))
        .take(32)
        .collect();
    let named = |path: &Path, id: &str| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .ends_with(&format!("{id}.jsonl"))
    };
    cache.retain(|path, cursor| ids.contains(&cursor.record.id) && path.exists());
    let missing: Vec<String> = ids
        .iter()
        .filter(|id| !cache.keys().any(|path| named(path, id)))
        .cloned()
        .collect();
    if !missing.is_empty() {
        let mut files = Vec::new();
        locate(&root.join("sessions"), &missing, 0, &mut 4096, &mut files);
        for path in files {
            if let Some(id) = missing.iter().find(|id| named(&path, id)) {
                cache.entry(path).or_insert_with(|| Cursor::new(id));
            }
        }
    }
    let mut records: Vec<AgentRecord> = cache
        .iter_mut()
        .filter_map(|(path, cursor)| {
            cursor.advance(path)?;
            cursor.result()
        })
        .collect();
    records.sort_by(|a, b| a.id.cmp(&b.id));
    records
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_transcripts_are_read_to_the_end_and_only_appended_bytes_are_parsed() {
        use std::io::Write as _;
        let path = std::env::temp_dir().join(format!(
            "fleetui-transcript-{}.jsonl",
            crate::contracts::new_id().unwrap()
        ));
        let message = |text: &str| {
            serde_json::json!({"type":"response_item","timestamp":"t","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"text":text}]}}).to_string()
        };
        let mut file = fs::File::create(&path).unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"session_meta","payload":{"id":"main-id"}})
        )
        .unwrap();
        // More than the old 4 MiB / 20 000 line read limit before the newest message.
        let filler =
            serde_json::json!({"type":"event_msg","payload":{"text":"x".repeat(200)}}).to_string();
        for _ in 0..25_000 {
            writeln!(file, "{filler}").unwrap();
        }
        writeln!(file, "{}", message("first")).unwrap();
        // A line still being written is not parsed yet.
        write!(file, "{}", &message("second")[..20]).unwrap();
        file.flush().unwrap();
        assert!(fs::metadata(&path).unwrap().len() > 4 * 1024 * 1024);
        let mut cursor = Cursor::new("main-id");
        cursor.advance(&path).unwrap();
        let texts = |c: &Cursor| {
            c.result()
                .unwrap()
                .messages
                .into_iter()
                .map(|m| m.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&cursor), ["first"]);
        writeln!(file, "{}", &message("second")[20..]).unwrap();
        file.flush().unwrap();
        cursor.advance(&path).unwrap();
        assert_eq!(
            texts(&cursor),
            ["first", "second"],
            "appended once, nothing re-read"
        );
        cursor.advance(&path).unwrap();
        assert_eq!(texts(&cursor).len(), 2);
        let _ = fs::remove_file(&path);
    }
    #[test]
    fn child_record_keeps_identity_and_excludes_inherited_context_and_private_reasoning() {
        let rows = [
            serde_json::json!({"type":"session_meta","payload":{"id":"child","agent_path":"/root/reviewer","parent_thread_id":"parent"}}),
            serde_json::json!({"type":"session_meta","payload":{"id":"parent"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"text":"inherited answer"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"agent_message","content":[{"text":"Message Type: NEW_TASK\nPayload:\n"},{"type":"encrypted_content","encrypted_content":"opaque"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"analysis","content":[{"text":"private reasoning"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","phase":"final_answer","content":[{"text":"review finished"}]}}),
        ];
        let input = rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let record = parse(std::io::Cursor::new(input), "child").unwrap();
        assert_eq!(record.name, "/root/reviewer");
        assert_eq!(record.parent, "parent");
        assert!(record.assignment.contains("encrypted"));
        assert_eq!(
            record.messages,
            [("final_answer".into(), "review finished".into())]
        );
    }
}
