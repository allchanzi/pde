mod selection;
mod terminal;
pub(crate) use selection::Selection;
pub(crate) use terminal::{Terminal, encode_key, escape_input};

#[derive(Clone, Copy, Default)]
pub(crate) enum InputMode {
    Insert,
    #[default]
    Normal,
    Scrollback,
}
