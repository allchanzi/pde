//! The session's terminal screen. The supervisor keeps the one parser that answers
//! the agent's terminal queries, and gives every attaching client a snapshot.
pub const SCROLLBACK: usize = 2000;
/// Answers to the agent's terminal queries, collected while parsing its output.
#[derive(Default)]
pub struct Replies {
    pub bytes: Vec<u8>,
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

pub struct Screen {
    parser: vt100::Parser<Replies>,
}
impl Screen {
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
    /// Parse output; returns the replies to write back to the agent.
    pub fn process(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.parser.process(bytes);
        std::mem::take(&mut self.parser.callbacks_mut().bytes)
    }
    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.screen_mut().set_size(rows.max(1), cols.max(1));
    }
    pub fn size(&self) -> (u16, u16) {
        self.parser.screen().size()
    }
    /// Bytes that turn any terminal into this screen: a full reset, then the
    /// visible contents, cursor and input modes. History is not included.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut bytes = b"\x1bc".to_vec();
        bytes.extend(self.parser.screen().state_formatted());
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_snapshot_redraws_the_screen_and_its_modes_and_queries_are_answered() {
        let mut screen = Screen::new(5, 20);
        assert_eq!(screen.process(b"\x1b[6n"), b"\x1b[1;1R");
        screen.process(b"hello\r\n\x1b[31mred\x1b[0m\x1b[?2004h\x1b[?1h");
        let mut copy = vt100::Parser::new(5, 20, 0);
        copy.process(b"old text that must go");
        copy.process(&screen.snapshot());
        let (original, copied) = (screen.parser.screen(), copy.screen());
        assert_eq!(copied.contents(), original.contents());
        assert_eq!(copied.cursor_position(), original.cursor_position());
        assert!(copied.bracketed_paste() && copied.application_cursor());
        assert_eq!(copied.cell(1, 0).unwrap().fgcolor(), vt100::Color::Idx(1));
    }
}
