//! Text cleanup for output that comes from processes and APIs.

/// Removes ANSI escapes and control characters that would corrupt the screen.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    // CSI: parameters until a final byte in @..~
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                } else if chars.peek() == Some(&']') {
                    // OSC: until BEL or ST
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\t' => out.push_str("    "),
            '\r' => {}
            c if c.is_control() && c != '\n' => {}
            c => out.push(c),
        }
    }
    out
}

/// Smartcase substring match: case-insensitive unless the query has an
/// uppercase letter (same rule as `tuikit::smart_contains` in the TUI search).
pub fn smart_contains(text: &str, query: &str) -> bool {
    if query.chars().any(char::is_uppercase) {
        text.contains(query)
    } else {
        text.to_lowercase().contains(&query.to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smartcase_matches() {
        assert!(smart_contains("Payments", "pay"));
        assert!(!smart_contains("payments", "Pay"));
    }

    #[test]
    fn strips_escapes() {
        assert_eq!(sanitize("\u{1b}[32mok\u{1b}[0m\r"), "ok");
        assert_eq!(sanitize("a\u{1b}]0;title\u{7}b"), "ab");
    }
}
