//! Owner of the PTY and its process tree (Linux and macOS). No UI thread performs PTY I/O.
use crate::Result;
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize};
use std::{
    collections::VecDeque,
    io,
    os::fd::RawFd,
    time::{Duration, Instant},
};

const LIMIT: usize = 128 * 1024;
/// How often exited orphans adopted by this subreaper are collected.
const REAP_INTERVAL: Duration = Duration::from_millis(500);
use crate::contracts::transport::{Control, Event};
pub fn size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}
fn nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: fcntl operates on a borrowed, valid descriptor; no ownership transfer.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn read(fd: RawFd, bytes: &mut [u8]) -> io::Result<usize> {
    // SAFETY: the writable slice describes the complete buffer passed to read.
    let n = unsafe { libc::read(fd, bytes.as_mut_ptr().cast(), bytes.len()) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}
fn flush(fd: RawFd, bytes: &mut VecDeque<u8>) -> io::Result<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let (head, _) = bytes.as_slices();
    // SAFETY: head is valid for its length; write only borrows it for this call.
    let n = unsafe { libc::write(fd, head.as_ptr().cast(), head.len()) };
    if n >= 0 {
        bytes.drain(..n as usize);
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    ) {
        Ok(())
    } else {
        Err(error)
    }
}
fn enqueue(output: &mut VecDeque<u8>, event: Event) -> Result<()> {
    output.extend(serde_json::to_vec(&event)?);
    output.push_back(b'\n');
    Ok(())
}
#[cfg(target_os = "linux")]
fn children() -> io::Result<Vec<i32>> {
    std::fs::read_to_string(format!("/proc/self/task/{}/children", std::process::id()))?
        .split_whitespace()
        .map(|s| s.parse().map_err(io::Error::other))
        .collect()
}
/// All descendants, not only direct children: without a subreaper an orphan
/// leaves the tree, so cleanup must see grandchildren while their parent lives.
#[cfg(target_os = "macos")]
fn children() -> io::Result<Vec<i32>> {
    let mut all = Vec::new();
    let mut queue = vec![std::process::id() as libc::pid_t];
    while let Some(parent) = queue.pop() {
        let mut pids = vec![0 as libc::pid_t; 4096];
        let size = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: the buffer is valid for `size` bytes; the call returns the pid count written.
        let n = unsafe { libc::proc_listchildpids(parent, pids.as_mut_ptr().cast(), size) };
        if n < 0 {
            // The parent may exit between listing and descending; its subtree is gone or adopted.
            continue;
        }
        pids.truncate(n as usize);
        queue.extend(&pids);
        all.extend(pids);
    }
    Ok(all)
}
fn signal(pid: i32, sig: i32) -> io::Result<()> {
    // SAFETY: targets are the owned process group or unreaped children of this supervisor.
    if unsafe { libc::kill(pid, sig) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(())
    } else {
        Err(error)
    }
}
/// Reap adopted orphans that already exited. As a child subreaper this
/// process inherits every orphan of the agent's tree; unreaped they stay
/// zombies and count against the user's process limit. The provider itself is
/// left to its `Child` handle.
fn reap_adopted(pid: i32) -> io::Result<()> {
    for descendant in children()? {
        if descendant == pid {
            continue;
        }
        // SAFETY: reap only an identified adopted child, never the provider handle.
        if unsafe { libc::waitpid(descendant, std::ptr::null_mut(), libc::WNOHANG) } < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ECHILD) {
                return Err(error);
            }
        }
    }
    Ok(())
}
fn cleanup(child: &mut dyn Child, pid: i32, status: &mut Option<ExitStatus>) -> Result<()> {
    // macOS has no subreaper: snapshot the tree before signalling, or a descendant
    // in its own session is adopted by launchd once its parent dies and escapes.
    // shortcut: orphans that left the tree before cleanup starts still escape on macOS.
    #[cfg(target_os = "macos")]
    let mut tracked = children()?;
    // portable-pty calls setsid before exec, so pid is also the original PGID.
    if status.is_none() {
        signal(-pid, libc::SIGTERM)?;
    }
    let start = Instant::now();
    loop {
        if status.is_none() {
            *status = child.try_wait()?;
        }
        #[cfg(target_os = "linux")]
        let owned = children()?;
        #[cfg(target_os = "macos")]
        let owned = {
            tracked.extend(children()?);
            tracked.sort_unstable();
            tracked.dedup();
            // SAFETY: signal 0 only probes existence; zombies still answer until reaped.
            tracked.retain(|&p| unsafe { libc::kill(p, 0) } == 0);
            tracked.clone()
        };
        if owned.is_empty() {
            return Ok(());
        }
        let sig = if start.elapsed() < Duration::from_millis(600) {
            libc::SIGTERM
        } else {
            libc::SIGKILL
        };
        for descendant in owned {
            signal(descendant, sig)?;
        }
        reap_adopted(pid)?;
        if start.elapsed() > Duration::from_secs(4) {
            return Err("process cleanup timed out (possibly an uninterruptible child)".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn run() -> Result<()> {
    // SAFETY: Linux prctl changes this process only, before any provider is spawned.
    // macOS has no subreaper: orphans go to launchd; cleanup still kills the process group.
    #[cfg(target_os = "linux")]
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    // Read exactly the launch line; do not buffer and lose subsequent control messages.
    let mut line = Vec::new();
    loop {
        let mut byte = [0];
        if read(0, &mut byte)? == 0 {
            return Err("host disconnected before launch".into());
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > LIMIT {
            return Err("launch configuration too large".into());
        }
    }
    let Control::Start(launch) = serde_json::from_slice(&line)? else {
        return Err("first message must be Start".into());
    };
    // Configure every fallible I/O prerequisite before spawning.
    nonblocking(0)?;
    nonblocking(1)?;
    let pair = portable_pty::native_pty_system().openpty(size(launch.rows, launch.cols))?;
    let fd = pair
        .master
        .as_raw_fd()
        .ok_or("PTY descriptor unavailable on this platform")?;
    nonblocking(fd)?;
    let mut command = CommandBuilder::new(&launch.program);
    command.args(&launch.args);
    command.cwd(&launch.cwd);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    if let Some(path) = &launch.observation_socket {
        command.env("FLEETUI_OBSERVE_SOCKET", path);
    } else {
        command.env_remove("FLEETUI_OBSERVE_SOCKET");
    }
    let mut child = pair.slave.spawn_command(command)?;
    drop(pair.slave);
    let pid = child.process_id().ok_or("child PID unavailable")? as i32;
    let mut output = VecDeque::new();
    let mut input = VecDeque::new();
    let mut controls = Vec::new();
    let mut status = None;
    let mut stopped = false;
    let mut host_gone = false;
    let mut pty_eof = false;
    let mut failure = None;
    enqueue(&mut output, Event::Started(pid as u32))?;
    let mut reaped = Instant::now();
    let result = (|| -> Result<()> {
        loop {
            if reaped.elapsed() >= REAP_INTERVAL {
                reaped = Instant::now();
                // A failed reap must not end the session; cleanup retries it.
                let _ = reap_adopted(pid);
            }
            // Nonblocking syscalls and fixed budgets keep control/Stop responsive under load.
            let mut buffer = [0u8; 4096];
            match read(0, &mut buffer) {
                Ok(0) => {
                    host_gone = true;
                    break;
                }
                Ok(n) => controls.extend_from_slice(&buffer[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.into()),
            }
            if controls.len() > LIMIT {
                return Err("control frame exceeds limit".into());
            }
            while let Some(end) = controls.iter().position(|b| *b == b'\n') {
                let control: Control = serde_json::from_slice(&controls[..end])?;
                controls.drain(..=end);
                match control {
                    Control::Stop => {
                        stopped = true;
                        break;
                    }
                    Control::Input(bytes) => {
                        if input.len() + bytes.len() > LIMIT {
                            return Err(
                                "PTY input backlog exceeded; stopping to preserve byte integrity"
                                    .into(),
                            );
                        }
                        input.extend(bytes);
                    }
                    Control::Resize(rows, cols) => pair.master.resize(size(rows, cols))?,
                    Control::Start(_) => return Err("session already started".into()),
                }
            }
            if stopped {
                break;
            }
            flush(1, &mut output)?;
            if !pty_eof && output.len() < LIMIT {
                match read(fd, &mut buffer) {
                    Ok(0) => pty_eof = true,
                    Ok(n) => enqueue(&mut output, Event::Output(buffer[..n].to_vec()))?,
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => pty_eof = true,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            if !pty_eof {
                flush(fd, &mut input)?;
            }
            status = child.try_wait()?;
            if status.is_some() {
                break;
            }
            let mut pollfds = [
                libc::pollfd {
                    fd: 0,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: 1,
                    events: if output.is_empty() { 0 } else { libc::POLLOUT },
                    revents: 0,
                },
                libc::pollfd {
                    fd: if pty_eof { -1 } else { fd },
                    events: if output.len() < LIMIT && !pty_eof {
                        libc::POLLIN
                    } else {
                        0
                    } | if input.is_empty() { 0 } else { libc::POLLOUT },
                    revents: 0,
                },
            ];
            // SAFETY: pollfds is a valid array for the supplied count and timeout.
            unsafe {
                libc::poll(pollfds.as_mut_ptr(), pollfds.len() as _, 10);
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        failure = Some(error.to_string());
    }
    if let Err(error) = cleanup(&mut *child, pid, &mut status) {
        failure = Some(format!("{}; cleanup: {error}", failure.unwrap_or_default()));
    }
    if host_gone {
        return Ok(());
    }
    // Drain remaining PTY bytes after descendants close the slave, bounded by pipe backpressure.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pty_eof && Instant::now() < deadline {
        flush(1, &mut output)?;
        if output.len() < LIMIT {
            let mut buffer = [0; 4096];
            match read(fd, &mut buffer) {
                Ok(0) => pty_eof = true,
                Ok(n) => enqueue(&mut output, Event::Output(buffer[..n].to_vec()))?,
                Err(e) if e.raw_os_error() == Some(libc::EIO) => pty_eof = true,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(e) => {
                    failure = Some(format!("PTY drain: {e}"));
                    break;
                }
            }
        }
    }
    if !pty_eof {
        failure = Some("PTY output drain timed out".into());
    }
    enqueue(
        &mut output,
        Event::End {
            code: status.as_ref().map(ExitStatus::exit_code),
            signal: status.as_ref().and_then(|s| s.signal().map(str::to_owned)),
            stopped,
            error: failure,
        },
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !output.is_empty() {
        flush(1, &mut output)?;
        if Instant::now() >= deadline {
            return Err("host stopped reading supervisor output".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
