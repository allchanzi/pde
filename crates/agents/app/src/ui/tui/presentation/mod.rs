pub(crate) mod markdown;
pub(crate) mod shortcuts;
pub(crate) mod texts;
pub(crate) mod theme;
pub(crate) mod vim_text;

#[derive(Clone, Copy)]
pub(crate) enum MapContext {
    Map,
    MapOverview,
    MapMessages,
    MapContent,
}
