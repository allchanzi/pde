//! Layers above the workspace: help, the action palette, filter forms, the
//! activity history and settings. The top layer receives every key.
use tuikit::ScrollPopup;

use super::commands::Command;
use crate::ui::tui::filter_form::FilterForm;
use crate::ui::tui::input::LineInput;
use forge_core::shared::doc::{TextLine, WorkView};

pub enum Overlay {
    Text {
        title: String,
        lines: Vec<TextLine>,
        popup: ScrollPopup,
    },
    Palette(Palette),
    Filter {
        form: FilterForm,
        target: FilterTarget,
    },
    Activity(ActivityView),
    /// A write action's form or confirmation.
    Action(Box<ActionView>),
    /// Quit while operations still run: `[Keep open]` is the default.
    Quit {
        focus: usize,
    },
}

pub struct ActionView {
    pub form: crate::ui::tui::form::Form,
    /// Token of the review job, or the Activity id of the submitted write.
    pub token: u64,
    pub op: Option<u64>,
}

/// Which list a filter form applies to; nested filters never touch the parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterTarget {
    Repos,
    Work(WorkView),
    Detail,
}

pub struct PaletteEntry {
    pub label: String,
    pub synonyms: String,
    pub command: Command,
    /// Why the action cannot run on this target.
    pub blocked: Option<String>,
}

pub struct Palette {
    pub input: LineInput,
    /// Esc with a query switches to BROWSE: j/k move, `/` edits again.
    pub browse: bool,
    pub selected: usize,
    pub entries: Vec<PaletteEntry>,
    /// The target captured when the palette opened.
    pub target: String,
}

impl Palette {
    pub fn new(entries: Vec<PaletteEntry>, target: String) -> Self {
        Self {
            input: LineInput::default(),
            browse: false,
            selected: 0,
            entries,
            target,
        }
    }

    /// Entries matching the query: available ones first, both in declaration order.
    pub fn visible(&self) -> Vec<usize> {
        let query = self.input.value();
        let mut hits: Vec<usize> = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                query.is_empty()
                    || tuikit::smart_contains(&e.label, query)
                    || query.split_whitespace().all(|word| {
                        tuikit::smart_contains(&format!("{} {}", e.label, e.synonyms), word)
                    })
            })
            .collect();
        hits.sort_by_key(|&i| self.entries[i].blocked.is_some());
        hits
    }

    pub fn clamp(&mut self) {
        let n = self.visible().len();
        self.selected = self.selected.min(n.saturating_sub(1));
    }
}

#[derive(Default)]
pub struct ActivityView {
    pub cursor: usize,
    /// Output of one entry, scrolled.
    pub viewing: Option<(usize, ScrollPopup)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str, synonyms: &str, blocked: bool) -> PaletteEntry {
        PaletteEntry {
            label: label.into(),
            synonyms: synonyms.into(),
            command: Command::Help,
            blocked: blocked.then(|| "reason".into()),
        }
    }

    #[test]
    fn synonyms_match_and_available_first() {
        let mut p = Palette::new(
            vec![
                entry("Run pipeline", "dispatch deploy", true),
                entry("View: CI/CD", "pipeline workflow", false),
            ],
            "x".into(),
        );
        for ch in "pipeline".chars() {
            p.input.key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(ch),
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        assert_eq!(p.visible(), vec![1, 0]);
        p.input = LineInput::new("zzz");
        assert!(p.visible().is_empty());
    }
}
