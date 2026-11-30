//! Owner of the PTY and its process tree (Linux and macOS). No UI thread performs PTY I/O.
use crate::Result;
use portable_pty::{Child, CommandBuilder, ExitStatus, PtySize};
use std::{
    collections::VecDeque,
    io::{self, Write},
    os::{
        fd::{AsRawFd, RawFd},
        unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const LIMIT: usize = 128 * 1024;
/// Hook datagrams kept for clients that attach later.
const REPLAY: usize = 4 * 1024 * 1024;
/// How often exited orphans adopted by this subreaper are collected.
const REAP_INTERVAL: Duration = Duration::from_millis(500);
use crate::contracts::{
    State,
    transport::{Control, Event, Launch, PROTOCOL},
};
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
fn enqueue(output: &mut VecDeque<u8>, event: &Event) -> Result<()> {
    output.extend(serde_json::to_vec(event)?);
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

/// One attached client: its descriptors, unparsed controls and unsent events.
struct Client {
    input: RawFd,
    output: RawFd,
    /// Keeps a socket client's descriptor open; stdio has none.
    _stream: Option<UnixStream>,
    controls: Vec<u8>,
    pending: VecDeque<u8>,
    /// The size this client last asked for.
    size: Option<(u16, u16)>,
}
impl Client {
    fn socket(stream: UnixStream) -> Self {
        Self {
            input: stream.as_raw_fd(),
            output: stream.as_raw_fd(),
            _stream: Some(stream),
            controls: Vec::new(),
            pending: VecDeque::new(),
            size: None,
        }
    }
    fn send(&mut self, event: &Event) -> Result<()> {
        enqueue(&mut self.pending, event)
    }
}
/// Where control messages come from and events go to.
enum Link {
    /// The host's pipes on fds 0 and 1; the host closing them ends the session,
    /// and a host that stops reading holds back the agent's output.
    Stdio,
    /// A listening socket: clients attach and detach, only `Stop` or the agent's
    /// exit ends the session. A client that falls too far behind is dropped.
    /// The supervisor records the end in the journal.
    Socket {
        listener: UnixListener,
        path: PathBuf,
        journal: PathBuf,
    },
}
fn welcome(pid: Option<u32>) -> Event {
    Event::Welcome {
        protocol: PROTOCOL,
        version: env!("CARGO_PKG_VERSION").into(),
        pid,
    }
}
/// Only the user who runs the supervisor may attach (the socket is also 0600 in a 0700 directory).
fn same_user(stream: &UnixStream) -> bool {
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: cred and len describe a valid ucred buffer for SO_PEERCRED.
        let ok = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        } == 0;
        ok && cred.uid == me
    }
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: uid and gid are valid out-pointers.
        unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) == 0 && uid == me }
    }
}
/// Read one newline-terminated message from a blocking descriptor, without buffering past it.
fn read_line(fd: RawFd) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let mut byte = [0];
        if read(fd, &mut byte)? == 0 {
            return Err("host disconnected before launch".into());
        }
        if byte[0] == b'\n' {
            return Ok(line);
        }
        line.push(byte[0]);
        if line.len() > LIMIT {
            return Err("launch configuration too large".into());
        }
    }
}

/// Supervise one session for the host on stdin and stdout.
pub fn run() -> Result<()> {
    let line = read_line(0)?;
    let Control::Start(launch) = serde_json::from_slice(&line)? else {
        return Err("first message must be Start".into());
    };
    let client = Client {
        input: 0,
        output: 1,
        _stream: None,
        controls: Vec::new(),
        pending: VecDeque::new(),
        size: None,
    };
    supervise(Link::Stdio, vec![client], launch)
}

/// Supervise one session that outlives its clients. Prints `ready` on stdout once
/// `socket` accepts connections; the first client must send `Hello` and `Start`.
pub fn run_detached(socket: &Path, journal: &Path) -> Result<()> {
    let _lock = super::journal::hold(journal)?;
    let listener = UnixListener::bind(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    let result = (|| {
        println!("ready");
        io::stdout().flush()?;
        let first = accept_first(&listener)?;
        let Control::Hello { protocol } = serde_json::from_slice(&read_line(first.as_raw_fd())?)?
        else {
            return Err("first message must be Hello".into());
        };
        let mut reply = serde_json::to_vec(&welcome(None))?;
        reply.push(b'\n');
        (&first).write_all(&reply)?;
        if protocol != PROTOCOL {
            return Err(
                format!("client speaks protocol {protocol}, this supervisor {PROTOCOL}").into(),
            );
        }
        let Control::Start(launch) = serde_json::from_slice(&read_line(first.as_raw_fd())?)? else {
            return Err("second message must be Start".into());
        };
        first.set_nonblocking(true)?;
        listener.set_nonblocking(true)?;
        supervise(
            Link::Socket {
                listener,
                path: socket.to_path_buf(),
                journal: journal.to_path_buf(),
            },
            vec![Client::socket(first)],
            launch,
        )
    })();
    let _ = std::fs::remove_file(socket);
    if let Err(error) = &result {
        // Nobody may be attached to hear it; the journal is where Home looks.
        let _ = super::journal::finish(journal, State::Failed, None, None, Some(error.to_string()));
    }
    result
}
fn accept_first(listener: &UnixListener) -> Result<UnixStream> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match listener.accept() {
            Ok((stream, _)) if same_user(&stream) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        if Instant::now() > deadline {
            return Err("no client connected to start the session".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn broadcast(clients: &mut [Client], event: &Event) -> Result<()> {
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    for client in clients {
        client.pending.extend(&line);
    }
    Ok(())
}
fn is_retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn supervise(link: Link, mut clients: Vec<Client>, launch: Launch) -> Result<()> {
    let stdio = matches!(link, Link::Stdio);
    // SAFETY: Linux prctl changes this process only, before any provider is spawned.
    // macOS has no subreaper: orphans go to launchd; cleanup still kills the process group.
    #[cfg(target_os = "linux")]
    if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    // Configure every fallible I/O prerequisite before spawning.
    for client in &mut clients {
        // The launching client asked for the launch size.
        client.size = Some((launch.rows.max(1), launch.cols.max(1)));
        nonblocking(client.input)?;
        nonblocking(client.output)?;
    }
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
    // Bound before the agent starts, so its first hook finds the socket.
    let hooks = match &launch.observation_socket {
        Some(path) => Some(crate::contracts::hook_socket::HookSocket::bind(path)?),
        None => None,
    };
    let mut replay: VecDeque<Vec<u8>> = VecDeque::new();
    let mut replay_bytes = 0;
    let mut child = pair.slave.spawn_command(command)?;
    drop(pair.slave);
    let mut screen = crate::contracts::screen::Screen::new(launch.rows, launch.cols);
    let pid = child.process_id().ok_or("child PID unavailable")? as i32;
    let mut input = VecDeque::new();
    let mut status = None;
    let mut stopped = false;
    let mut host_gone = false;
    let mut pty_eof = false;
    let mut failure = None;
    broadcast(&mut clients, &Event::Started(pid as u32))?;
    let mut reaped = Instant::now();
    let result = (|| -> Result<()> {
        loop {
            if reaped.elapsed() >= REAP_INTERVAL {
                reaped = Instant::now();
                // A failed reap must not end the session; cleanup retries it.
                let _ = reap_adopted(pid);
            }
            if let Link::Socket { listener, .. } = &link {
                match listener.accept() {
                    Ok((stream, _)) if same_user(&stream) => {
                        stream.set_nonblocking(true)?;
                        let mut client = Client::socket(stream);
                        client.send(&welcome(Some(pid as u32)))?;
                        let (rows, cols) = screen.size();
                        client.send(&Event::Snapshot {
                            rows,
                            cols,
                            screen: screen.snapshot(),
                        })?;
                        for datagram in &replay {
                            client.send(&Event::Observed(datagram.clone()))?;
                        }
                        clients.push(client);
                        let count = clients.len();
                        broadcast(&mut clients, &Event::Clients(count))?;
                    }
                    Ok(_) => {}
                    Err(e) if is_retry(&e) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            // Nonblocking syscalls and fixed budgets keep control/Stop responsive under load.
            let mut buffer = [0u8; 4096];
            let mut gone = Vec::new();
            let mut sized = None;
            for (index, client) in clients.iter_mut().enumerate() {
                match read(client.input, &mut buffer) {
                    Ok(0) => gone.push(index),
                    Ok(n) => client.controls.extend_from_slice(&buffer[..n]),
                    Err(e) if is_retry(&e) => {}
                    // A socket client that vanished (reset) only detaches.
                    Err(_) if !stdio => gone.push(index),
                    Err(e) => return Err(e.into()),
                }
                if client.controls.len() > LIMIT {
                    return Err("control frame exceeds limit".into());
                }
                while let Some(end) = client.controls.iter().position(|b| *b == b'\n') {
                    let control: Control = serde_json::from_slice(&client.controls[..end])?;
                    client.controls.drain(..=end);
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
                            // Each message whole: a paste never interleaves with another client's keys.
                            input.extend(bytes);
                            sized = client.size.or(sized);
                        }
                        Control::Resize(rows, cols) => {
                            client.size = Some((rows.max(1), cols.max(1)));
                            sized = client.size;
                        }
                        Control::Hello { protocol } if protocol != PROTOCOL => {
                            client.send(&Event::Error(format!(
                                "client speaks protocol {protocol}, this supervisor {PROTOCOL}"
                            )))?
                        }
                        Control::Hello { .. } => {}
                        Control::Start(_) => return Err("session already started".into()),
                    }
                }
                if stopped {
                    break;
                }
            }
            if stopped {
                break;
            }
            // The client that acted last decides the size.
            if let Some((rows, cols)) = sized
                && screen.size() != (rows, cols)
            {
                pair.master.resize(size(rows, cols))?;
                screen.resize(rows, cols);
                broadcast(&mut clients, &Event::Size(rows, cols))?;
            }
            for (index, client) in clients.iter_mut().enumerate() {
                if let Err(error) = flush(client.output, &mut client.pending) {
                    if stdio {
                        return Err(error.into());
                    }
                    gone.push(index);
                } else if !stdio && client.pending.len() > LIMIT {
                    // Too far behind: it can attach again for a fresh snapshot.
                    gone.push(index);
                }
            }
            if !gone.is_empty() {
                if stdio {
                    host_gone = true;
                    break;
                }
                gone.sort_unstable();
                gone.dedup();
                for index in gone.into_iter().rev() {
                    clients.remove(index);
                }
                let count = clients.len();
                broadcast(&mut clients, &Event::Clients(count))?;
            }
            if let Some(hooks) = &hooks {
                for _ in 0..16 {
                    let mut datagram = vec![0u8; 32768];
                    match hooks.receive(&mut datagram) {
                        Ok(n) => {
                            datagram.truncate(n);
                            broadcast(&mut clients, &Event::Observed(datagram.clone()))?;
                            replay_bytes += datagram.len();
                            replay.push_back(datagram);
                            while replay_bytes > REPLAY {
                                replay_bytes -= replay.pop_front().map_or(0, |d| d.len());
                            }
                        }
                        Err(e) if is_retry(&e) => break,
                        // Foreign or truncated datagrams are dropped, as the client used to.
                        Err(_) => {}
                    }
                }
            }
            // Stdio keeps the old backpressure; sockets drop slow clients instead.
            let behind = stdio && clients.iter().any(|c| c.pending.len() >= LIMIT);
            if !pty_eof && !behind {
                match read(fd, &mut buffer) {
                    Ok(0) => pty_eof = true,
                    Ok(n) => {
                        // Queries are answered here, once, whoever is attached.
                        let replies = screen.process(&buffer[..n]);
                        if input.len() + replies.len() <= LIMIT {
                            input.extend(replies);
                        }
                        broadcast(&mut clients, &Event::Output(buffer[..n].to_vec()))?
                    }
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => pty_eof = true,
                    Err(e) if is_retry(&e) => {}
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
            let mut pollfds = vec![libc::pollfd {
                fd: if pty_eof { -1 } else { fd },
                events: if behind || pty_eof { 0 } else { libc::POLLIN }
                    | if input.is_empty() { 0 } else { libc::POLLOUT },
                revents: 0,
            }];
            if let Some(hooks) = &hooks {
                pollfds.push(libc::pollfd {
                    fd: hooks.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
            if let Link::Socket { listener, .. } = &link {
                pollfds.push(libc::pollfd {
                    fd: listener.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
            }
            for client in &clients {
                pollfds.push(libc::pollfd {
                    fd: client.input,
                    events: libc::POLLIN,
                    revents: 0,
                });
                pollfds.push(libc::pollfd {
                    fd: client.output,
                    events: if client.pending.is_empty() {
                        0
                    } else {
                        libc::POLLOUT
                    },
                    revents: 0,
                });
            }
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
    if let Some(path) = &launch.observation_socket {
        drop(hooks);
        let _ = std::fs::remove_file(path);
        if let Some(directory) = path.parent() {
            let _ = std::fs::remove_dir(directory);
        }
    }
    if host_gone {
        return Ok(());
    }
    // Drain remaining PTY bytes after descendants close the slave, bounded by pipe backpressure.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pty_eof && Instant::now() < deadline {
        clients.retain_mut(|client| flush(client.output, &mut client.pending).is_ok());
        if !clients.iter().any(|c| c.pending.len() >= LIMIT) {
            let mut buffer = [0; 4096];
            match read(fd, &mut buffer) {
                Ok(0) => pty_eof = true,
                Ok(n) => broadcast(&mut clients, &Event::Output(buffer[..n].to_vec()))?,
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
    let code = status.as_ref().map(ExitStatus::exit_code);
    let signal = status.as_ref().and_then(|s| s.signal().map(str::to_owned));
    if let Link::Socket { journal, path, .. } = &link {
        let state = State::finish(
            stopped,
            failure.is_some(),
            code == Some(0) && signal.is_none(),
        );
        let _ = super::journal::finish(journal, state, code, signal.clone(), failure.clone());
        // No new client can attach to a session that ended.
        let _ = std::fs::remove_file(path);
    }
    broadcast(
        &mut clients,
        &Event::End {
            code,
            signal,
            stopped,
            error: failure,
        },
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while clients.iter().any(|c| !c.pending.is_empty()) {
        clients.retain_mut(|client| flush(client.output, &mut client.pending).is_ok());
        if Instant::now() >= deadline {
            return Err("host stopped reading supervisor output".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
