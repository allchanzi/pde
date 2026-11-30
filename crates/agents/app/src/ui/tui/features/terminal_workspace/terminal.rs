use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(crate) const SCROLLBACK: usize = 2000;
#[derive(Default)]
struct Replies {
    bytes: Vec<u8>,
}
impl vt100::Callbacks for Replies {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let reply = match (i1, first, c) {
            (None, 5, 'n') => "\x1b[0n".to_owned(),
            (None | Some(b'?'), 6, 'n') => {
                let (row, col) = screen.cursor_position();
                format!(
                    "\x1b[{}{};{}R",
                    if i1.is_some() { "?" } else { "" },
                    row + 1,
                    col + 1
                )
            }
            (None, 0, 'c') => "\x1b[?1;2c".to_owned(),
            (Some(b'>'), 0, 'c') => "\x1b[>0;0;0c".to_owned(),
            (None, 18, 't') => {
                let (rows, cols) = screen.size();
                format!("\x1b[8;{rows};{cols}t")
            }
            // Report no Kitty keyboard enhancements; the child can use legacy xterm input.
            (Some(b'?'), 0, 'u') => "\x1b[?0u".to_owned(),
            _ => String::new(),
        };
        if self.bytes.len() + reply.len() <= 16 * 1024 {
            self.bytes.extend(reply.bytes());
        }
    }
    fn unhandled_escape(&mut self, _: &mut vt100::Screen, _: Option<u8>, _: Option<u8>, b: u8) {
        if b == b'Z' {
            self.bytes.extend_from_slice(b"\x1b[?1;2c");
        }
    }
}

pub(crate) struct Terminal {
    parser: vt100::Parser<Replies>,
}
impl Terminal {
    pub fn new(rows: u16, cols: u16) -> Self {
        Self {
            parser: vt100::Parser::new_with_callbacks(
                rows.max(1),
                cols.max(1),
                SCROLLBACK,
                Replies::default(),
            ),
        }
    }
    pub fn process(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.process(bytes);
        std::mem::take(&mut self.parser.callbacks_mut().bytes)
    }
    pub fn draw(&self, frame: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, cursor: bool) {
        frame.render_widget(
            tui_term::widget::PseudoTerminal::new(self.screen())
                .cursor(tui_term::widget::Cursor::default().visibility(false)),
            area,
        );
        let (row, col) = self.screen().cursor_position();
        if cursor && !self.screen().hide_cursor() && row < area.height && col < area.width {
            frame.set_cursor_position((area.x + col, area.y + row));
        }
    }
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }
    pub fn size(&self) -> (u16, u16) {
        self.screen().size()
    }
    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(rows.max(1), cols.max(1));
    }
    pub fn scroll(&mut self, delta: isize) {
        let offset = self
            .screen()
            .scrollback()
            .saturating_add_signed(delta)
            .min(SCROLLBACK);
        self.parser.screen_mut().set_scrollback(offset);
    }
    /// The mouse wheel over the assistant view, at a 0-based cell inside it.
    /// Full-screen programs (Claude Code, Codex) draw on the alternate screen,
    /// which has no history of its own, so the wheel goes to the program:
    /// as mouse reports when it asked for them, otherwise as arrow keys, like
    /// xterm's alternateScroll. Plain output scrolls Fleetui's history and
    /// returns nothing to send.
    /// Full-screen programs (alternate screen or mouse reporting) scroll
    /// themselves, so the wheel must reach them instead of local history.
    pub fn owns_wheel(&self) -> bool {
        let screen = self.screen();
        screen.alternate_screen() || screen.mouse_protocol_mode() != vt100::MouseProtocolMode::None
    }
    pub fn wheel(&mut self, up: bool, column: u16, row: u16) -> Option<Vec<u8>> {
        use vt100::{MouseProtocolEncoding as Encoding, MouseProtocolMode as Protocol};
        let screen = self.screen();
        if screen.mouse_protocol_mode() != Protocol::None {
            let button = if up { 64u16 } else { 65 };
            let (x, y) = (column.saturating_add(1), row.saturating_add(1));
            return Some(match screen.mouse_protocol_encoding() {
                Encoding::Sgr => format!("\x1b[<{button};{x};{y}M").into_bytes(),
                Encoding::Utf8 => {
                    let mut bytes = b"\x1b[M".to_vec();
                    for value in [button + 32, x + 32, y + 32] {
                        let ch = char::from_u32(u32::from(value)).unwrap_or(' ');
                        bytes.extend(ch.to_string().as_bytes());
                    }
                    bytes
                }
                Encoding::Default => {
                    let cell = |value: u16| (value.min(223) + 32) as u8;
                    vec![0x1b, b'[', b'M', cell(button), cell(x), cell(y)]
                }
            });
        }
        if screen.alternate_screen() {
            let code = if up { KeyCode::Up } else { KeyCode::Down };
            let key = encode_key(
                KeyEvent::new(code, KeyModifiers::NONE),
                screen.application_cursor(),
            )?;
            return Some(key.repeat(3));
        }
        self.scroll(if up { 3 } else { -3 });
        None
    }
    pub fn snapshot(&mut self) -> Vec<String> {
        let offset = self.screen().scrollback();
        self.parser.screen_mut().set_scrollback(SCROLLBACK);
        let available = self.screen().scrollback();
        let mut lines = Vec::new();
        let height = self.size().0 as usize;
        let mut remaining = available;
        while remaining > 0 {
            self.parser.screen_mut().set_scrollback(remaining);
            lines.extend(
                self.screen()
                    .rows(0, self.size().1)
                    .take(remaining.min(height)),
            );
            remaining = remaining.saturating_sub(height);
        }
        self.parser.screen_mut().set_scrollback(0);
        lines.extend(self.screen().rows(0, self.size().1));
        self.parser.screen_mut().set_scrollback(offset);
        lines
    }
    pub fn live(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
    }
    pub fn paste(&self, text: &str) -> Vec<u8> {
        if self.screen().bracketed_paste() {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        } else {
            text.as_bytes().to_vec()
        }
    }
    pub fn key(&self, key: KeyEvent) -> Option<Vec<u8>> {
        encode_key(key, self.screen().application_cursor())
    }
}
pub(crate) fn escape_input(key: KeyEvent) -> bool {
    // Crossterm decodes the legacy GS byte (Ctrl+]) as Ctrl+5.
    key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char(']' | '5'))
}
pub(crate) fn encode_key(key: KeyEvent, application: bool) -> Option<Vec<u8>> {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    let letter = match key.code {
        KeyCode::Up => Some('A'),
        KeyCode::Down => Some('B'),
        KeyCode::Right => Some('C'),
        KeyCode::Left => Some('D'),
        KeyCode::Home => Some('H'),
        KeyCode::End => Some('F'),
        _ => None,
    };
    if let Some(letter) = letter {
        return Some(
            if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}")
            } else if application {
                format!("\x1bO{letter}")
            } else {
                format!("\x1b[{letter}")
            }
            .into_bytes(),
        );
    }
    let number = match key.code {
        KeyCode::Insert => Some(2),
        KeyCode::Delete => Some(3),
        KeyCode::PageUp => Some(5),
        KeyCode::PageDown => Some(6),
        KeyCode::F(n @ 5..=12) => Some([15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize]),
        _ => None,
    };
    if let Some(number) = number {
        return Some(
            if modifier > 1 {
                format!("\x1b[{number};{modifier}~")
            } else {
                format!("\x1b[{number}~")
            }
            .into_bytes(),
        );
    }
    if let KeyCode::F(n @ 1..=4) = key.code {
        let letter = (b'P' + n - 1) as char;
        return Some(
            if modifier > 1 {
                format!("\x1b[1;{modifier}{letter}")
            } else {
                format!("\x1bO{letter}")
            }
            .into_bytes(),
        );
    }
    let mut bytes = match key.code {
        KeyCode::Char(c) if ctrl && (c.is_ascii_alphabetic() || ('@'..='_').contains(&c)) => {
            vec![(c.to_ascii_uppercase() as u8) & 0x1f]
        }
        KeyCode::Char(' ' | '2') if ctrl => vec![0],
        KeyCode::Char('3') if ctrl => vec![0x1b],
        KeyCode::Char(c @ '4'..='7') if ctrl => vec![c as u8 - b'4' + 0x1c],
        KeyCode::Char('8') if ctrl => vec![0x7f],
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Null => vec![0],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        _ => return None,
    };
    if alt {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_queries_modes_and_scrollback() {
        let mut terminal = Terminal::new(3, 20);
        for byte in "\x1b[31mžluťoučký\x1b[0m".bytes() {
            terminal.process(&[byte]);
        }
        assert!(terminal.screen().contents().contains("žluťoučký"));
        assert_eq!(terminal.process(b"\x1b[6n"), b"\x1b[1;10R");
        assert_eq!(terminal.process(b"\x1b[c"), b"\x1b[?1;2c");
        terminal.process(b"\x1b[?2004h");
        assert_eq!(terminal.paste("hi"), b"\x1b[200~hi\x1b[201~");
        for _ in 0..SCROLLBACK + 50 {
            terminal.process(b"line\r\n");
        }
        terminal.scroll(isize::MAX);
        assert!(terminal.screen().scrollback() <= SCROLLBACK);
        terminal.live();
        terminal.process(b"\x1b[?1049hALT\x1b[?1049l");
        assert!(!terminal.screen().alternate_screen());
        terminal.resize(0, 0);
        assert_eq!(terminal.size(), (1, 1));
    }
    #[test]
    fn control_and_modified_keys() {
        let terminal = Terminal::new(24, 80);
        assert_eq!(
            terminal
                .key(KeyEvent::new(KeyCode::Null, KeyModifiers::NONE))
                .unwrap(),
            vec![0]
        );
        assert_eq!(
            terminal
                .key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
                .unwrap(),
            vec![3]
        );
        assert!(escape_input(KeyEvent::new(
            KeyCode::Char(']'),
            KeyModifiers::CONTROL
        )));
        assert_eq!(
            terminal
                .key(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL))
                .unwrap(),
            b"\x1b[1;5D"
        );
        assert_eq!(
            terminal
                .key(KeyEvent::new(KeyCode::Char('ž'), KeyModifiers::NONE))
                .unwrap(),
            "ž".as_bytes()
        );
    }
    #[test]
    fn wheel_reaches_full_screen_assistants_and_scrolls_plain_history() {
        let mut terminal = Terminal::new(10, 40);
        assert!(!terminal.owns_wheel());
        terminal.process(b"\x1b[?1049h");
        assert!(terminal.owns_wheel());
        assert_eq!(
            terminal.wheel(true, 0, 0),
            Some(b"\x1b[A\x1b[A\x1b[A".to_vec())
        );
        terminal.process(b"\x1b[?1h");
        assert_eq!(
            terminal.wheel(false, 0, 0),
            Some(b"\x1bOB\x1bOB\x1bOB".to_vec())
        );
        terminal.process(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(terminal.wheel(true, 4, 2), Some(b"\x1b[<64;5;3M".to_vec()));
        terminal.process(b"\x1b[?1006l");
        assert_eq!(
            terminal.wheel(false, 0, 0),
            Some(vec![0x1b, b'[', b'M', 97, 33, 33])
        );
        let mut plain = Terminal::new(5, 40);
        for line in 0..30 {
            plain.process(format!("line {line}\r\n").as_bytes());
        }
        assert_eq!(plain.wheel(true, 0, 0), None);
        assert_eq!(plain.screen().scrollback(), 3);
    }
}
