//! Width-aware text helpers. Widths are terminal cells, so wide (CJK) and
//! combining characters are measured correctly.
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub fn width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Cuts `text` to `max` cells, ending with `…` when something was removed.
pub fn fit(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > max - 1 {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// Shortens a path, owner first, so the last segment (the part that differs)
/// survives: `al…/personal-input-devices`. A last segment that alone is too long
/// ends in `…`.
pub fn shorten_path(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    let Some((head, tail)) = text.rsplit_once('/') else {
        return fit(text, max);
    };
    // Room for at least one head cell and the slash.
    match max.checked_sub(width(tail) + 1) {
        Some(room) if room >= 1 => format!("{}/{tail}", fit(head, room)),
        _ => fit(tail, max),
    }
}

/// Pads with spaces to exactly `cells` (cutting if longer).
pub fn pad(text: &str, cells: usize) -> String {
    let text = fit(text, cells);
    let used = width(&text);
    format!("{text}{}", " ".repeat(cells.saturating_sub(used)))
}

/// Drops `skip` cells from the start, for horizontal scrolling of logs and diffs.
pub fn skip_cells(text: &str, skip: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for ch in text.chars() {
        if used >= skip {
            out.push(ch);
        } else {
            used += ch.width().unwrap_or(0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_and_shortens_by_cells() {
        assert_eq!(fit("payments", 5), "paym…");
        assert_eq!(fit("短い名前です", 5), "短い…");
        assert_eq!(
            shorten_path("allchanges/personal-input-devices", 26),
            "al…/personal-input-devices"
        );
        assert_eq!(
            shorten_path("platform/backend/payments", 13),
            "pla…/payments"
        );
        assert_eq!(
            shorten_path("team/personal-input-devices", 10),
            "personal-…"
        );
        assert_eq!(shorten_path("no-slash-name", 6), "no-sl…");
        assert_eq!(shorten_path("a/b", 3), "a/b");
        assert_eq!(pad("ab", 4), "ab  ");
    }
}
