use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
#[derive(Default)]
pub(crate) struct Forms {
    pub form: Option<String>,
    pub form_cursor: usize,
    pub form_error: Option<String>,
    pub settings: Option<usize>,
    pub settings_draft: Option<crate::contracts::config::Config>,
    pub insert: bool,
}
impl Forms {
    pub fn insert_path(&mut self, text: &str) {
        let Some(path) = self.form.as_mut() else {
            return;
        };
        let mut cursor = self.form_cursor.min(path.len());
        while !path.is_char_boundary(cursor) {
            cursor = cursor.saturating_sub(1);
        }
        for ch in text.chars().filter(|ch| !ch.is_control()) {
            if path.len() + ch.len_utf8() > 4096 {
                break;
            }
            path.insert(cursor, ch);
            cursor += ch.len_utf8();
        }
        self.form_cursor = cursor;
        self.form_error = None;
    }
    pub fn edit_path(&mut self, key: KeyEvent) {
        let Some(path) = self.form.as_mut() else {
            return;
        };
        let mut cursor = self.form_cursor.min(path.len());
        while !path.is_char_boundary(cursor) {
            cursor = cursor.saturating_sub(1);
        }
        let previous = path[..cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        let next = path[cursor..]
            .chars()
            .next()
            .map(|c| cursor + c.len_utf8())
            .unwrap_or(cursor);
        match key.code {
            KeyCode::Left => self.form_cursor = previous,
            KeyCode::Right => self.form_cursor = next,
            KeyCode::Home => self.form_cursor = 0,
            KeyCode::End => self.form_cursor = path.len(),
            KeyCode::Backspace if cursor > 0 => {
                path.drain(previous..cursor);
                self.form_cursor = previous;
                self.form_error = None;
            }
            KeyCode::Delete if next > cursor => {
                path.drain(cursor..next);
                self.form_error = None;
            }
            KeyCode::Char(ch)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert_path(&ch.to_string())
            }
            _ => {}
        }
    }
}
/// Step a setting to its next (or, with `forward == false`, previous) option.
pub(crate) fn cycle_setting(
    config: &mut crate::contracts::config::Config,
    field: usize,
    forward: bool,
) {
    fn step<'a>(options: &[&'a str], current: &str, forward: bool) -> &'a str {
        let len = options.len();
        let index = options.iter().position(|o| *o == current).unwrap_or(0);
        options[if forward {
            (index + 1) % len
        } else {
            (index + len - 1) % len
        }]
    }
    // Fields are every client's settings, then the input profile.
    match crate::clients::setting(field) {
        Some(setting) => {
            let next = step(setting.options, config.launch.setting(setting.key), forward);
            config
                .launch
                .settings
                .insert(setting.key.into(), next.into());
        }
        None if field == crate::clients::setting_count() => config.ui.vim = !config.ui.vim,
        None => {}
    }
}
