//! User-facing action catalog shared by the menu and help.
use crate::presentation::texts;
pub(crate) use crate::presentation::texts::MENU;

pub(crate) fn matches(query: &str) -> Vec<usize> {
    // Keep existing navigation stable and Exit as the last item.
    (0..12)
        .chain(13..MENU.len())
        .chain([12])
        .filter(|index| {
            let entry = MENU[*index];
            let text =
                format!("{} {} {}", entry.title, entry.command, entry.aliases).to_lowercase();
            query
                .split_whitespace()
                .all(|word| text.contains(&word.to_lowercase()))
        })
        .collect()
}

pub(crate) fn reason(
    index: usize,
    session: bool,
    active: bool,
    resume: bool,
    detail: bool,
) -> Option<&'static str> {
    match index {
        0 if !session => Some(texts::UNAVAILABLE_NO_SESSION),
        6 if session => Some(texts::UNAVAILABLE_CHANGE_PROJECT),
        8 if active => Some(texts::UNAVAILABLE_ACTIVE),
        9 if !session => Some(texts::UNAVAILABLE_NO_PREVIOUS),
        9 if active => Some(texts::UNAVAILABLE_ACTIVE),
        9 if !resume => Some(texts::UNAVAILABLE_NO_ID),
        10 | 11 if !active => Some(texts::UNAVAILABLE_NO_PROCESS),
        16 if !detail => Some(texts::UNAVAILABLE_NO_DETAIL),
        _ => None,
    }
}
