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

/// Shortens `text` in the middle, keeping its start and end (`team/…/payments`).
pub fn middle(text: &str, max: usize) -> String {
    if width(text) <= max {
        return text.to_owned();
    }
    if max < 5 {
        return fit(text, max);
    }
    let keep = max - 1;
    let tail_cells = keep / 2 + keep % 2;
    let head_cells = keep - tail_cells;
    let head = take_cells(text.chars(), head_cells);
    let tail: String = take_cells(text.chars().rev(), tail_cells)
        .chars()
        .rev()
        .collect();
    format!("{head}…{tail}")
}

fn take_cells(chars: impl Iterator<Item = char>, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for ch in chars {
        let w = ch.width().unwrap_or(0);
        if used + w > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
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
        assert_eq!(middle("platform/backend/payments", 13), "platfo…yments");
        assert_eq!(width(&middle("platform/backend/payments", 13)), 13);
        assert_eq!(pad("ab", 4), "ab  ");
    }
}
