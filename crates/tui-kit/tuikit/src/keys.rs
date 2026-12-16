//! One key table per context: the footer hints and the help overlay both render
//! from the same `&[Binding]`, so they cannot drift apart.
use std::borrow::Cow;

use ratatui::{
    style::Modifier,
    text::{Line, Span},
};

use crate::theme::{Role, Theme};

/// Priority of a hint that is never dropped (help, menu).
pub const PINNED: u8 = u8::MAX;

/// A key, what it does, and how much it matters when the footer is short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// The key as shown: `d`, `Enter`, `Space a`.
    pub key: Cow<'static, str>,
    /// What it does, lowercase: `delete`, `open`.
    pub label: Cow<'static, str>,
    /// Higher stays longer in a narrow footer; [`PINNED`] always stays.
    pub priority: u8,
}

impl Binding {
    /// A binding with priority 1.
    pub const fn new(key: &'static str, label: &'static str) -> Self {
        Self {
            key: Cow::Borrowed(key),
            label: Cow::Borrowed(label),
            priority: 1,
        }
    }

    /// The same binding with another priority.
    pub const fn priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    /// The hint: `[d]elete` or `re[n]ame` when the key is a letter of the label
    /// (case must match), otherwise `[Enter] open`.
    pub fn spans(&self, theme: &Theme) -> Vec<Span<'static>> {
        let key = theme.style(Role::Primary).add_modifier(Modifier::BOLD);
        let text = theme.style(Role::Text);
        let bracketed = Span::styled(format!("[{}]", self.key), key);
        let mut chars = self.key.chars();
        let inline = match (chars.next(), chars.next()) {
            (Some(letter), None) => self.label.find(letter),
            _ => None,
        };
        match inline {
            Some(at) => vec![
                Span::styled(self.label[..at].to_owned(), text),
                bracketed,
                Span::styled(self.label[at + self.key.len()..].to_owned(), text),
            ],
            None => vec![bracketed, Span::styled(format!(" {}", self.label), text)],
        }
    }
}

/// The hints that fit in `width` cells, in table order. The lowest priority goes
/// first (the later one on a tie), whole hints only; `…` marks that some went.
/// [`PINNED`] hints stay even when they alone overflow.
pub fn hint_line(bindings: &[Binding], width: usize, theme: &Theme) -> Line<'static> {
    const GAP: &str = "  ";
    let hints: Vec<Vec<Span<'static>>> = bindings.iter().map(|b| b.spans(theme)).collect();
    let cells = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let mut keep = vec![true; hints.len()];
    let used = |keep: &[bool]| {
        let shown: Vec<usize> = (0..hints.len()).filter(|i| keep[*i]).collect();
        let dropped = shown.len() < hints.len();
        shown.iter().map(|i| cells(&hints[*i])).sum::<usize>()
            + (shown.len() + usize::from(dropped)).saturating_sub(1) * GAP.len()
            + usize::from(dropped)
    };
    while used(&keep) > width {
        let lowest = (0..hints.len())
            .filter(|i| keep[*i] && bindings[*i].priority < PINNED)
            .min_by_key(|i| (bindings[*i].priority, usize::MAX - i));
        match lowest {
            Some(index) => keep[index] = false,
            None => break,
        }
    }
    let dropped = keep.contains(&false);
    // The marker sits before the first pinned hint, so help stays at the end.
    let marker_at = (0..hints.len())
        .find(|i| keep[*i] && bindings[*i].priority == PINNED)
        .unwrap_or(hints.len());
    let mut spans = Vec::new();
    for (index, hint) in hints.into_iter().enumerate() {
        if dropped && index == marker_at {
            push_gap(&mut spans, GAP);
            spans.push(Span::styled("…", theme.style(Role::Muted)));
        }
        if keep[index] {
            push_gap(&mut spans, GAP);
            spans.extend(hint);
        }
    }
    if dropped && marker_at == keep.len() {
        push_gap(&mut spans, GAP);
        spans.push(Span::styled("…", theme.style(Role::Muted)));
    }
    Line::from(spans)
}

fn push_gap(spans: &mut Vec<Span<'static>>, gap: &'static str) {
    if !spans.is_empty() {
        spans.push(Span::raw(gap));
    }
}

/// Help overlay rows: keys in an aligned column, then the label.
pub fn help_lines(bindings: &[Binding], theme: &Theme) -> Vec<Line<'static>> {
    let width = bindings
        .iter()
        .map(|b| Span::raw(b.key.as_ref()).width())
        .max()
        .unwrap_or(0);
    bindings
        .iter()
        .map(|b| {
            let pad = width - Span::raw(b.key.as_ref()).width();
            Line::from(vec![
                Span::styled(
                    format!("  {}{}", b.key, " ".repeat(pad + 2)),
                    theme.style(Role::Primary).add_modifier(Modifier::BOLD),
                ),
                Span::styled(b.label.to_string(), theme.style(Role::Text)),
            ])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Depth, Palette};

    const THEME: Theme = Theme {
        depth: Depth::Mono,
        ascii: true,
        palette: Palette::MOCHA,
    };

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    const KEYS: &[Binding] = &[
        Binding::new("d", "delete").priority(5),
        Binding::new("n", "rename").priority(2),
        Binding::new("Enter", "open").priority(9),
        Binding::new("D", "drop"),
        Binding::new("Space", "menu").priority(PINNED),
        Binding::new("?", "help").priority(PINNED),
    ];

    #[test]
    fn mnemonics_bracket_the_key_inside_the_label_when_case_matches() {
        let hint = |key, label| text(&Line::from(Binding::new(key, label).spans(&THEME)));
        assert_eq!(hint("d", "delete"), "[d]elete");
        assert_eq!(hint("n", "rename"), "re[n]ame");
        assert_eq!(hint("D", "delete"), "[D] delete", "case is never faked");
        assert_eq!(hint("Enter", "open"), "[Enter] open");
        assert_eq!(hint("é", "café"), "caf[é]");
    }

    #[test]
    fn narrow_footers_drop_low_priority_whole_and_keep_help() {
        let full = text(&hint_line(KEYS, 200, &THEME));
        assert_eq!(
            full,
            "[d]elete  re[n]ame  [Enter] open  [D] drop  [Space] menu  [?] help"
        );
        for width in 0..full.len() {
            let line = hint_line(KEYS, width, &THEME);
            let out = text(&line);
            assert!(out.ends_with("[Space] menu  [?] help"), "{width}: {out}");
            assert!(line.width() <= width.max(25), "{width}: {out}");
            for word in ["[d]elete", "re[n]ame", "[Enter] open", "[D] drop"] {
                let piece = &word[..word.len() - 1];
                assert_eq!(
                    out.contains(piece),
                    out.contains(word),
                    "cut mid-word: {out}"
                );
            }
        }
        assert_eq!(
            text(&hint_line(KEYS, 50, &THEME)),
            "[d]elete  [Enter] open  …  [Space] menu  [?] help"
        );
    }

    #[test]
    fn help_and_footer_come_from_the_same_table() {
        let help: Vec<String> = help_lines(KEYS, &THEME).iter().map(text).collect();
        assert_eq!(help.len(), KEYS.len());
        assert_eq!(help[0], "  d      delete");
        assert_eq!(help[2], "  Enter  open");
    }
}
