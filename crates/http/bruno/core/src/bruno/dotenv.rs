use std::collections::{HashMap, HashSet};
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

/// Load the collection's `.env` file (Bruno keeps secrets here, gitignored). The file
/// is optional; a missing or unreadable file yields an empty map. Keys are exposed to
/// requests as `process.env.<key>`, matching Bruno's `{{process.env.X}}` references.
pub fn load(dir: &Path) -> HashMap<String, String> {
    match fs::read_to_string(dir.join(".env")) {
        Ok(raw) => parse(&raw),
        Err(_) => HashMap::new(),
    }
}

/// Write a dotenv file relative to the collection root with private permissions.
/// Comments, blank lines and unchanged entries keep their place; removed keys are
/// dropped and new keys are appended. The file is replaced atomically.
pub fn store_file(dir: &Path, relative: &Path, values: &HashMap<String, String>) -> Result<()> {
    let path = dir.join(relative);
    if fs::symlink_metadata(&path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
    {
        bail!(
            "refusing to write secret data through symlink {}",
            path.display()
        );
    }
    let current = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Never overwrite a file we could not read: it would lose everything in it.
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };

    let mut out = String::new();
    let mut written = HashSet::new();
    for item in items(&current) {
        match item {
            Item::Other(line) => {
                out.push_str(line);
                out.push('\n');
            }
            Item::Pair { key, export, .. } => {
                let Some(value) = values.get(key) else {
                    continue;
                };
                if written.insert(key.to_string()) {
                    out.push_str(if export { "export " } else { "" });
                    push_entry(&mut out, key, value);
                }
            }
        }
    }
    let mut keys = values
        .keys()
        .filter(|key| !written.contains(*key))
        .collect::<Vec<_>>();
    keys.sort_by_key(|key| key.to_lowercase());
    for key in keys {
        push_entry(&mut out, key, &values[key]);
    }

    let temporary = path.with_file_name(format!(
        ".{}.rtui-{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(out.as_bytes())?;
            file.sync_all()
        })
        .with_context(|| format!("writing {}", temporary.display()))
        // A leftover temporary file from an earlier crash may keep an old mode.
        .and_then(|()| restrict_permissions(&temporary))
        .and_then(|()| {
            fs::rename(&temporary, &path).with_context(|| format!("replacing {}", path.display()))
        });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn push_entry(out: &mut String, key: &str, value: &str) {
    out.push_str(key);
    out.push('=');
    out.push_str(&quote_value(value));
    out.push('\n');
}

/// Check the repository's effective ignore rules before declaring a dotenv file
/// (relative to the collection root) safe.
pub fn is_gitignored_file(dir: &Path, relative: &Path) -> bool {
    let ignored_by_git = Command::new("git")
        .current_dir(dir)
        .arg("check-ignore")
        .arg("--quiet")
        .arg("--")
        .arg(relative)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success());
    if let Ok(ignored) = ignored_by_git {
        return ignored;
    }

    // Useful outside a Git checkout or on a machine without Git. This fallback only
    // recognizes the common explicit patterns and honours later negations.
    let Ok(raw) = fs::read_to_string(dir.join(".gitignore")) else {
        return false;
    };
    let mut ignored = false;
    for line in raw.lines().map(str::trim) {
        let (negated, pattern) = line
            .strip_prefix('!')
            .map(|pattern| (true, pattern))
            .unwrap_or((false, line));
        if gitignore_pattern_matches(pattern, relative) {
            ignored = !negated;
        }
    }
    ignored
}

/// The explicit patterns the fallback recognizes: the exact path, its file name, and
/// the common `.env*` / `*.env` wildcards.
fn gitignore_pattern_matches(pattern: &str, relative: &Path) -> bool {
    let path = relative.to_string_lossy();
    let name = relative
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let pattern = pattern.strip_prefix("**/").unwrap_or(pattern);
    if pattern == name || pattern.strip_prefix('/') == Some(path.as_ref()) || pattern == path {
        return true;
    }
    (pattern == ".env*" && name.starts_with(".env"))
        || (pattern == "*.env" && name.ends_with(".env"))
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .with_context(|| format!("setting private permissions on {}", path.display()))
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

/// Parse the contents of a `.env` file. Supports `KEY=VALUE` lines, `#` comments, an
/// optional `export ` prefix, and single/double-quoted values. Double-quoted values
/// honour `\n`, `\r`, `\t`, `\\` and `\"` escapes; unquoted values drop a trailing
/// ` # comment`. Later assignments to the same key win.
pub fn parse(input: &str) -> HashMap<String, String> {
    items(input)
        .into_iter()
        .filter_map(|item| match item {
            Item::Pair { key, raw, .. } => Some((key.to_string(), parse_value(&raw))),
            Item::Other(_) => None,
        })
        .collect()
}

enum Item<'a> {
    /// `raw` is the trimmed value text; a multi-line double-quoted value has its
    /// lines joined with `\n`.
    Pair {
        key: &'a str,
        raw: String,
        export: bool,
    },
    /// A comment, blank or unparseable line, kept as written.
    Other(&'a str),
}

fn items(input: &str) -> Vec<Item<'_>> {
    let mut items = Vec::new();
    let mut lines = input.lines();
    while let Some(original) = lines.next() {
        let line = original.trim();
        if line.is_empty() || line.starts_with('#') {
            items.push(Item::Other(original));
            continue;
        }
        let (export, line) = match line.strip_prefix("export ") {
            Some(rest) => (true, rest.trim_start()),
            None => (false, line),
        };
        let Some((key, raw_value)) = line.split_once('=') else {
            items.push(Item::Other(original));
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            items.push(Item::Other(original));
            continue;
        }
        let mut raw = raw_value.trim().to_string();
        // `KEY="first line` continues until a line that ends the quote (PEM keys).
        if raw.starts_with('"') && !closes_quote(&raw[1..]) {
            for next in lines.by_ref() {
                raw.push('\n');
                raw.push_str(next);
                if closes_quote(next) {
                    break;
                }
            }
        }
        items.push(Item::Pair { key, raw, export });
    }
    items
}

/// Whether `text` ends with a `"` that is not escaped by a backslash.
fn closes_quote(text: &str) -> bool {
    let text = text.trim_end();
    let Some(before) = text.strip_suffix('"') else {
        return false;
    };
    before.chars().rev().take_while(|ch| *ch == '\\').count() % 2 == 0
}

fn parse_value(raw: &str) -> String {
    if let Some(inner) = strip_quotes(raw, '"') {
        return unescape(inner);
    }
    if let Some(inner) = strip_quotes(raw, '\'') {
        return inner.to_string();
    }
    strip_inline_comment(raw).trim_end().to_string()
}

/// Return the content inside a matching pair of `quote` characters, or `None` if `raw`
/// is not wrapped in them.
fn strip_quotes(raw: &str, quote: char) -> Option<&str> {
    let mut chars = raw.chars();
    if raw.chars().count() >= 2 && chars.next() == Some(quote) && chars.next_back() == Some(quote) {
        Some(chars.as_str())
    } else {
        None
    }
}

/// Trim a trailing inline comment introduced by ` #` (whitespace then hash) so values
/// that legitimately contain `#` (tokens, URL fragments) are left intact.
fn strip_inline_comment(raw: &str) -> &str {
    match raw.find(" #") {
        Some(index) => &raw[..index],
        None => raw,
    }
}

fn unescape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars();

    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }

    out
}

fn quote_value(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
            .replace('"', "\\\"")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_pairs_skipping_comments_and_blanks() {
        let env = parse("# comment\n\nAPI_KEY=abc123\nexport TOKEN = xyz\n");
        assert_eq!(env.get("API_KEY").map(String::as_str), Some("abc123"));
        assert_eq!(env.get("TOKEN").map(String::as_str), Some("xyz"));
    }

    #[test]
    fn handles_quotes_escapes_and_inline_comments() {
        let env =
            parse("DQ=\"line1\\nline2\"\nSQ='raw\\nvalue'\nBARE=plain # trailing\nHASH=ab#cd\n");
        assert_eq!(env.get("DQ").map(String::as_str), Some("line1\nline2"));
        // Single quotes are literal: no escape expansion.
        assert_eq!(env.get("SQ").map(String::as_str), Some("raw\\nvalue"));
        assert_eq!(env.get("BARE").map(String::as_str), Some("plain"));
        // A `#` without preceding whitespace is part of the value.
        assert_eq!(env.get("HASH").map(String::as_str), Some("ab#cd"));
    }

    #[test]
    fn store_keeps_comments_and_multiline_values() {
        let dir = std::env::temp_dir().join(format!("rtui-dotenv-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let original =
            "# prod creds\nexport API_KEY=old\nKEY=\"-----BEGIN\nabc\n-----END\"\nGONE=x\n";
        fs::write(dir.join(".env"), original).unwrap();
        let mut values = parse(original);
        assert_eq!(values["KEY"], "-----BEGIN\nabc\n-----END");
        values.insert("API_KEY".into(), "new".into());
        values.remove("GONE");
        values.insert("ADDED".into(), "1".into());
        store_file(&dir, Path::new(".env"), &values).unwrap();
        let stored = fs::read_to_string(dir.join(".env")).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            stored,
            "# prod creds\nexport API_KEY=\"new\"\nKEY=\"-----BEGIN\\nabc\\n-----END\"\nADDED=\"1\"\n"
        );
        assert_eq!(parse(&stored), values);
    }

    #[test]
    fn last_assignment_wins_and_empty_keys_ignored() {
        let env = parse("X=1\nX=2\n=novalue\n");
        assert_eq!(env.get("X").map(String::as_str), Some("2"));
        assert_eq!(env.len(), 1);
    }

    #[test]
    fn store_round_trips_through_parse() {
        let dir = std::env::temp_dir().join(format!("requests-tui-dotenv-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let values = HashMap::from([
            ("API_KEY".to_string(), "abc123".to_string()),
            ("TOKEN".to_string(), "line1\nline2".to_string()),
        ]);
        store_file(&dir, Path::new(".env"), &values).unwrap();
        let loaded = load(&dir);
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(loaded, values);
    }

    #[test]
    fn fallback_ignore_patterns_cover_custom_env_files() {
        let stage = Path::new(".env.stage");
        assert!(gitignore_pattern_matches(".env*", stage));
        assert!(gitignore_pattern_matches(".env.stage", stage));
        assert!(gitignore_pattern_matches("/.env.stage", stage));
        assert!(!gitignore_pattern_matches(".env", stage));
        assert!(!gitignore_pattern_matches("*.env", stage));
        assert!(gitignore_pattern_matches("*.env", Path::new("stage.env")));
        assert!(gitignore_pattern_matches("**/.env", Path::new(".env")));
    }

    #[cfg(unix)]
    #[test]
    fn store_restricts_file_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("rtui-dotenv-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        store_file(
            &dir,
            Path::new(".env"),
            &HashMap::from([("TOKEN".into(), "secret".into())]),
        )
        .unwrap();
        let mode = fs::metadata(dir.join(".env")).unwrap().permissions().mode() & 0o777;
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(mode, 0o600);
    }
}
