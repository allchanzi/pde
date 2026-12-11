use super::*;
pub(super) struct HostTerminal;
impl HostTerminal {
    pub(super) fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let guard = Self;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture,
            crossterm::event::EnableFocusChange
        )?;
        crate::features::communication_map::detect_graphics();
        Ok(guard)
    }
    pub(super) fn restore() {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            crossterm::event::DisableFocusChange,
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}
/// What the host terminal offers before crossterm is asked to read it.
#[derive(Debug, PartialEq)]
pub(super) enum HostInput {
    Ready,
    Idle,
    /// The terminal is gone (pane or window closed, SSH dropped).
    HungUp,
}
/// Wait up to `timeout` for input on the terminal crossterm reads.
///
/// crossterm 0.29 retries a read that returns EOF or EIO forever, so after a
/// hang-up `event::poll` never returns and Factory spins at full CPU. Checking
/// readiness here first keeps a closed terminal from reaching crossterm.
pub(super) fn host_input(timeout: std::time::Duration) -> HostInput {
    use std::os::fd::AsRawFd;
    // crossterm reads stdin when it is a terminal, otherwise /dev/tty.
    static TTY: std::sync::OnceLock<Option<std::fs::File>> = std::sync::OnceLock::new();
    let fd = if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
        libc::STDIN_FILENO
    } else {
        match TTY.get_or_init(|| std::fs::File::open("/dev/tty").ok()) {
            Some(file) => file.as_raw_fd(),
            None => return HostInput::HungUp,
        }
    };
    poll_input(fd, timeout)
}
fn poll_input(fd: std::os::fd::RawFd, timeout: std::time::Duration) -> HostInput {
    let mut entry = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    match unsafe { libc::poll(&mut entry, 1, millis) } {
        0 => HostInput::Idle,
        n if n < 0 => HostInput::Idle,
        _ if entry.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 => {
            HostInput::HungUp
        }
        _ => HostInput::Ready,
    }
}
impl Drop for HostTerminal {
    fn drop(&mut self) {
        Self::restore();
    }
}

use std::io::Write;
pub(crate) fn copy_text(text: &str) -> io::Result<()> {
    if text.len() > 65536 {
        return Err(io::Error::other("Selection exceeds 64 KiB"));
    }
    let mut output = io::stdout().lock();
    output.write_all(osc52(text, std::env::var_os("TMUX").is_some()).as_bytes())?;
    output.flush()
}
fn osc52(text: &str, tmux: bool) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        encoded.push(TABLE[(a >> 2) as usize] as char);
        encoded.push(TABLE[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        encoded.push(if chunk.len() > 1 {
            TABLE[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            TABLE[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    let sequence = format!("\x1b]52;c;{encoded}\x07");
    if tmux {
        format!("\x1bPtmux;{}\x1b\\", sequence.replace('\x1b', "\x1b\x1b"))
    } else {
        sequence
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_closed_terminal_is_reported_instead_of_reaching_crossterm() {
        // openpty descriptors are inheritable; no test may spawn a child meanwhile.
        let _serial = crate::contracts::process_test_lock();
        let (mut master, mut slave) = (0, 0);
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(opened, 0);
        let wait = std::time::Duration::from_millis(10);
        assert_eq!(poll_input(slave, wait), HostInput::Idle);
        // The pty starts in canonical mode: a line is readable once complete.
        assert_eq!(unsafe { libc::write(master, b"x\n".as_ptr().cast(), 2) }, 2);
        assert_eq!(poll_input(slave, wait), HostInput::Ready);
        unsafe { libc::close(master) };
        assert_eq!(poll_input(slave, wait), HostInput::HungUp);
        unsafe { libc::close(slave) };
    }
    #[test]
    fn clipboard_encoding_is_utf8_and_tmux_passthrough_escapes_control_prefixes() {
        assert_eq!(osc52("hello", false), "\x1b]52;c;aGVsbG8=\x07");
        assert_eq!(osc52("ž", false), "\x1b]52;c;xb4=\x07");
        assert_eq!(
            osc52("hello", true),
            "\x1bPtmux;\x1b\x1b]52;c;aGVsbG8=\x07\x1b\\"
        );
    }
}
