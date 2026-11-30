use sentry_core::time::{now, parse_rfc3339};

/// `2m`, `3h`, `4d` since `text`; empty when the time cannot be read.
pub fn ago(text: &str) -> String {
    let Some(then) = parse_rfc3339(text) else {
        return String::new();
    };
    let secs = (now() - then).max(0);
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// Local wall-clock `HH:MM` for status lines; UTC when the offset is unknown.
pub fn clock() -> String {
    let secs = now().rem_euclid(86_400);
    format!("{:02}:{:02} UTC", secs / 3600, secs % 3600 / 60)
}
