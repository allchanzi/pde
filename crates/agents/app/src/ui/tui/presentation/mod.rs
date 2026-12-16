pub(crate) mod markdown;
pub(crate) mod shortcuts;
pub(crate) mod texts;
pub(crate) mod theme;
pub(crate) mod vim_text;

/// `text` within `width` cells, ending in "…" when cut.
pub(crate) fn cut_end(text: &str, width: usize) -> String {
    if ratatui::text::Span::raw(text).width() <= width {
        return text.into();
    }
    let mut out = String::new();
    let mut used = 1;
    for ch in text.chars() {
        let cells = ratatui::text::Span::raw(ch.to_string()).width();
        if used + cells > width {
            break;
        }
        out.push(ch);
        used += cells;
    }
    if width > 0 {
        out.push('…');
    }
    out
}

#[derive(Clone, Copy)]
pub(crate) enum MapContext {
    Map,
    MapOverview,
    MapMessages,
    MapContent,
}
