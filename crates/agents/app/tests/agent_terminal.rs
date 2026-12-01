//! Exercise the private supervisor through the binary, with real PTYs.
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

struct Directory(PathBuf);
impl Directory {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Short base: path-editing tests must fit the field, and macOS's TMPDIR is long.
        let base = Some(std::env::temp_dir())
            .filter(|p| p.as_os_str().len() <= 32)
            .unwrap_or_else(|| "/tmp".into());
        let path = base.join(format!("fleetui-test-{}-{n}", std::process::id()));
        fs::create_dir(&path).unwrap();
        // Canonical, so displayed paths match on macOS where /tmp links to /private/tmp.
        Self(path.canonicalize().unwrap())
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Harness {
    child: Child,
    input: Option<ChildStdin>,
    events: Receiver<Value>,
}
impl Harness {
    fn start(script: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fleetui"))
            .arg("--internal-supervisor")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender
                    .send(serde_json::from_str(&line.unwrap()).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut harness = Self {
            child,
            input: Some(input),
            events,
        };
        harness.send(json!({"Start":{"program":"python3","args":["-u","-c",script],"cwd":"/tmp","rows":24,"cols":80}}));
        let started = harness.next();
        assert!(started.get("Started").is_some(), "{started}");
        harness
    }
    fn send(&mut self, event: Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{event}").unwrap();
        input.flush().unwrap();
    }
    fn next(&self) -> Value {
        self.events
            .recv_timeout(Duration::from_secs(10))
            .expect("supervisor timed out")
    }
    fn until_text(&self, needle: &str) -> String {
        let start = Instant::now();
        let mut text = String::new();
        loop {
            let event = self.next();
            if let Some(bytes) = event.get("Output") {
                text.push_str(&String::from_utf8_lossy(
                    &serde_json::from_value::<Vec<u8>>(bytes.clone()).unwrap(),
                ));
            }
            assert!(
                event.get("End").is_none(),
                "ended before {needle}: {event} {text}"
            );
            if text.contains(needle) {
                return text;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "missing {needle}: {text}"
            );
        }
    }
    fn end(&self) -> Value {
        loop {
            let event = self.next();
            if let Some(end) = event.get("End") {
                return end.clone();
            }
        }
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        self.input.take();
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            while self.events.try_recv().is_ok() {}
            if start.elapsed() > Duration::from_secs(8) {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!("supervisor did not exit");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
fn assert_gone(pid: u32) {
    let start = Instant::now();
    // kill(pid, 0) succeeds for live processes and unreaped zombies alike (Linux and macOS).
    while unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(7),
            "process {pid} survived cleanup"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn real_pty_echo_unicode_ansi_resize_and_nonzero_exit() {
    let mut harness = Harness::start(
        "import os,sys,tty,signal\nhook_cmd=None\nfor idx,arg in enumerate(sys.argv[:-1]):\n if arg=='-c' and sys.argv[idx+1].startswith('hooks.PostToolUse='):\n  hook_cmd=tomllib.loads(sys.argv[idx+1])['hooks']['PostToolUse'][0]['hooks'][0]['command']\ndef emit(event,tool='',skill='',agent='main',session='fake-conversation',target='',parent=''):\n if not hook_cmd: return\n payload={'hook_event_name':event,'session_id':session,'tool_name':tool,'tool_input':{'skill':skill,'command':'echo communication-input','prompt':'Review delegated task','secret':'HIDDEN_SECRET'},'tool_response':{'stdout':'communication-output','secret':'HIDDEN_RESULT','agent_id':target},'tool_use_id':'test-call','agent_id':agent,'agent_type':'reviewer','parent_agent_id':parent}\n subprocess.run(shlex.split(hook_cmd),input=json.dumps(payload).encode(),check=True)\nemit('SessionStart')\ntty.setraw(0)\nsignal.signal(signal.SIGWINCH,lambda *_: print('SIZE',os.get_terminal_size(0),flush=True))\nprint('READY \\x1b[31mžluťoučký\\x1b[0m',flush=True)\nb=os.read(0,4096); print('ECHO',b.hex(),flush=True)\nos.read(0,1); sys.exit(7)",
    );
    let output = harness.until_text("žluťoučký");
    assert!(output.contains("\x1b[31m"));
    harness.send(json!({"Resize":[12,43]}));
    harness.until_text("columns=43, lines=12");
    harness.send(json!({"Input":"ž\u{1b}[1;5D\u{3}".as_bytes()}));
    let echo = harness.until_text("c5be1b5b313b354403");
    assert!(echo.contains("c5be1b5b313b354403"), "{echo}");
    harness.send(json!({"Input":[120]}));
    let end = harness.end();
    assert_eq!(end["code"], 7);
    assert_eq!(end["stopped"], false);
    assert!(end["error"].is_null(), "{end}");
}
#[test]
fn high_output_is_complete_and_zero_exit_is_only_process_exit() {
    let harness = Harness::start("import os\nos.write(1,b'x'*1500000+b'FINAL')");
    let mut count = 0;
    loop {
        let event = harness.next();
        if let Some(bytes) = event.get("Output") {
            count += bytes.as_array().unwrap().len();
        }
        if let Some(end) = event.get("End") {
            assert_eq!(end["code"], 0);
            assert!(end["error"].is_null(), "{end}");
            break;
        }
    }
    assert_eq!(count, 1500005);
}
const ESCAPED: &str = "import os,time,signal\nsignal.signal(signal.SIGHUP,signal.SIG_IGN)\np=os.fork()\nif p==0:\n os.setsid(); signal.signal(signal.SIGTERM,signal.SIG_IGN); os.write(1,('ESCAPED '+str(os.getpid())+' READY\\n').encode()); time.sleep(60)\nelse:\n time.sleep(60)";
#[test]
fn stop_kills_and_reaps_descendant_with_new_session() {
    let mut harness = Harness::start(ESCAPED);
    let text = harness.until_text("READY");
    let pid: u32 = text
        .split("ESCAPED ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    harness.send(json!("Stop"));
    let end = harness.end();
    assert_eq!(end["stopped"], true);
    assert!(end["error"].is_null(), "{end}");
    assert_gone(pid);
}
/// An agent tool that double-forks leaves an orphan; the supervisor adopts it
/// (child subreaper) and must reap it while the session runs, not at its end.
const ORPHAN: &str = "import os,time\np=os.fork()\nif p==0:\n q=os.fork()\n if q==0:\n  time.sleep(0.3); os.write(1,('ORPHAN '+str(os.getpid())+' EXITING\\n').encode()); os._exit(0)\n os._exit(0)\nos.waitpid(p,0)\ntime.sleep(30)";
#[test]
fn exited_orphans_are_reaped_while_the_session_runs() {
    let mut harness = Harness::start(ORPHAN);
    let text = harness.until_text("EXITING");
    let pid: u32 = text
        .split("ORPHAN ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    // A zombie still answers kill(pid, 0), so this fails unless it was reaped.
    assert_gone(pid);
    harness.send(json!("Stop"));
    assert_eq!(harness.end()["stopped"], true);
}
#[test]
fn host_pipe_disconnect_cleans_escaped_descendant() {
    let mut harness = Harness::start(ESCAPED);
    let text = harness.until_text("READY");
    let pid: u32 = text
        .split("ESCAPED ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    harness.input.take();
    assert_gone(pid);
}
#[test]
fn stop_is_responsive_while_pty_writer_is_blocked() {
    let mut harness = Harness::start(
        "import tty,time,os\ntty.setraw(0); print('READY',flush=True); time.sleep(60)",
    );
    harness.until_text("READY");
    for _ in 0..20 {
        harness.send(json!({"Input":vec![120u8;4096]}));
    }
    harness.send(json!("Stop"));
    let end = harness.end();
    assert_eq!(end["stopped"], true);
    assert!(end["error"].is_null(), "{end}");
}

#[test]
fn stop_is_responsive_when_host_stops_reading_output() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fleetui"))
        .arg("--internal-supervisor")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!({"Start":{"program":"python3","args":["-u","-c","import os\nwhile True: os.write(1,b'x'*4096)"],"cwd":"/tmp","rows":24,"cols":80}})).unwrap();
    // Fill both the bounded output buffer and the stdout pipe before sending Stop.
    std::thread::sleep(Duration::from_millis(250));
    writeln!(input, "\"Stop\"").unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let event: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if let Some(end) = event.get("End") {
                sender.send(end.clone()).unwrap();
                break;
            }
        }
    });
    let end = receiver.recv_timeout(Duration::from_secs(8)).unwrap();
    assert_eq!(end["stopped"], true);
    assert!(end["error"].is_null(), "{end}");
    drop(input);
    assert!(child.wait().unwrap().success());
}
#[test]
fn missing_cli_and_invalid_arguments_are_diagnostic() {
    let output = Command::new(env!("CARGO_BIN_EXE_fleetui"))
        .args(["--workflow", "test"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("M1"));
    let output = Command::new(env!("CARGO_BIN_EXE_fleetui"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Alt+e"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_fleetui"))
        .arg("--internal-supervisor")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}",
        json!({"Start":{"program":"/no/such/fleetui-cli","args":[],"cwd":"/tmp","rows":1,"cols":1}})
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
}

struct UiHarness {
    directory: Option<Directory>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    output: Receiver<Vec<u8>>,
    parser: vt100::Parser,
    cwd: PathBuf,
}
impl UiHarness {
    fn start() -> Self {
        Self::with_profile("vim")
    }
    fn with_profile(profile: &str) -> Self {
        Self::configured(profile, false)
    }
    fn configured(profile: &str, fail_observation: bool) -> Self {
        let directory = Directory::new();
        let cwd = directory.0.clone();
        fs::create_dir(cwd.join("themes")).unwrap();
        fs::write(cwd.join("themes/current"), "test-mocha").unwrap();
        fs::write(cwd.join("themes/test-mocha.sh"), "BLUE='#89b4fa'").unwrap();
        fs::create_dir(cwd.join(".fleetui")).unwrap();
        fs::write(cwd.join(".fleetui/observability.json"),json!({"integrations":[{"name":"Project docs","kind":"rag","tool":"mcp__docs__search"},{"name":"Remote reviewer","kind":"a2a","tool":"mcp__bridge__send"}]}).to_string()).unwrap();
        let program = cwd.join("codex");
        fs::write(&program, "#!/usr/bin/env python3\nimport sys,os,tty,time,signal,json,subprocess,shlex,tomllib\nif sys.argv[1:4]==['mcp','list','--json']:\n print(json.dumps([{'name':'docs','enabled':True,'env':{'SECRET':'do-not-expose'}}])); sys.exit(0)\nif '--version' in sys.argv:\n print('codex-cli 0.165.0'); sys.exit(0)\nwith open('spawns','a') as f: f.write(str(os.getpid())+'\\n')\nhook_cmd=None\nfor idx,arg in enumerate(sys.argv[:-1]):\n if arg=='-c' and sys.argv[idx+1].startswith('hooks.PostToolUse='):\n  hook_cmd=tomllib.loads(sys.argv[idx+1])['hooks']['PostToolUse'][0]['hooks'][0]['command']\ndef emit(event,tool='',skill='',agent='main',session='fake-conversation',target='',parent=''):\n if not hook_cmd: return\n payload={'hook_event_name':event,'session_id':session,'tool_name':tool,'tool_input':{'skill':skill,'command':'echo communication-input','prompt':'Review delegated task','secret':'HIDDEN_SECRET'},'tool_response':{'stdout':'communication-output','secret':'HIDDEN_RESULT','agent_id':target},'tool_use_id':'test-call','agent_id':agent,'agent_type':'reviewer','parent_agent_id':parent}\n subprocess.run(shlex.split(hook_cmd),input=json.dumps(payload).encode(),check=True)\nemit('SessionStart')\ntty.setraw(0)\nsignal.signal(signal.SIGWINCH,lambda *_: print('\\rRESIZED:'+str(os.get_terminal_size(0)),flush=True))\nprint('FAKE_READY',flush=True)\nwhile True:\n b=os.read(0,4096)\n if not b: break\n if b==b'e':\n  emit('PreToolUse','mcp__docs__search'); emit('PostToolUse','mcp__docs__search'); emit('PostToolUse','Skill','rust-review'); emit('SubagentStart',agent='child-1',parent='main'); emit('PostToolUse','spawn_agent',target='child-1'); emit('SubagentStart',agent='child-2',parent='child-1'); emit('PostToolUse','spawn_agent',agent='child-1',target='child-2'); emit('PostToolUse','mcp__bridge__send',agent='child-1'); emit('PostToolUse','mcp__foreign__bad',session='foreign'); print('\\rEVENTS_SENT',flush=True)\n if b==b'~':\n  os.write(1,b'\\x1b[6n'); reply=os.read(0,4096); print('\\rTERMINAL_REPLY:'+reply.hex(),flush=True); continue\n if b==b'z': print('\\rSIZE:'+str(os.get_terminal_size(0)),flush=True)\n if b==b'b': time.sleep(.25); print('\\rBACKGROUND_READY',flush=True)\n print('\\rINPUT:'+b.hex(),flush=True)\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        Self::spawn(directory, profile, fail_observation)
    }
    /// Run Fleetui again in the same project and state directory.
    fn reopen(mut self, profile: &str) -> Self {
        let directory = self.directory.take().unwrap();
        drop(self);
        Self::spawn(directory, profile, false)
    }
    fn spawn(directory: Directory, profile: &str, fail_observation: bool) -> Self {
        let cwd = directory.0.clone();
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize {
                rows: 32,
                cols: 120,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        let mut command = portable_pty::CommandBuilder::new(env!("CARGO_BIN_EXE_fleetui"));
        command.args([
            "--cwd",
            cwd.to_str().unwrap(),
            "--provider",
            "codex",
            "--keymap",
            profile,
        ]);
        command.env(
            "PATH",
            format!("{}:{}", cwd.display(), std::env::var("PATH").unwrap()),
        );
        if fail_observation {
            // Short on purpose: long TMPDIRs fall back to /tmp for the socket (macOS limit).
            let missing = format!("/tmp/fleetui-missing-{}", std::process::id());
            assert!(!std::path::Path::new(&missing).exists());
            command.env("TMPDIR", missing);
        }
        command.env("XDG_STATE_HOME", cwd.join("state"));
        command.env("PDE_THEMES_DIR", cwd.join("themes"));
        command.env("TERM", "xterm-256color");
        // Keep clipboard checks in the PTY instead of changing the system clipboard.
        command.env("SSH_TTY", "test-pty");
        command.env_remove("NO_COLOR");
        let child = pair.slave.spawn_command(command).unwrap();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = pair.master.take_writer().unwrap();
        let (sender, output) = mpsc::sync_channel(64);
        std::thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || sender.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            directory: Some(directory),
            child,
            master: pair.master,
            writer,
            output,
            parser: vt100::Parser::new(32, 120, 100),
            cwd,
        }
    }
    fn keys(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        // A click includes button release. A drag is supplied as a full sequence.
        if bytes.starts_with(b"\x1b[<0;")
            && bytes.ends_with(b"M")
            && bytes.iter().filter(|byte| **byte == 0x1b).count() == 1
        {
            let mut release = bytes.to_vec();
            *release.last_mut().unwrap() = b'm';
            self.writer.write_all(&release).unwrap();
        }
        self.writer.flush().unwrap();
    }
    fn until(&mut self, needle: &str) {
        let start = Instant::now();
        loop {
            if self.parser.screen().contents().contains(needle) {
                return;
            }
            let bytes = self
                .output
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|e| {
                    panic!(
                        "missing {needle}: {e}; screen={}",
                        self.parser.screen().contents()
                    )
                });
            self.parser.process(&bytes);
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "missing {needle}; screen={}",
                self.parser.screen().contents()
            );
        }
    }
    #[track_caller]
    fn until_absent(&mut self, needle: &str) {
        let start = Instant::now();
        while self.parser.screen().contents().contains(needle) {
            let bytes = self.output.recv_timeout(Duration::from_secs(10)).unwrap();
            self.parser.process(&bytes);
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "still visible {needle}; screen={}",
                self.parser.screen().contents()
            );
        }
    }
    fn journal(&self) -> Value {
        let path = fs::read_dir(self.cwd.join("state/fleetui"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "json"))
            .unwrap();
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }
}
impl Drop for UiHarness {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
#[test]
fn vim_terminal_prefixes_snapshot_counts_and_resize_preserve_the_session() {
    let mut ui = UiHarness::start();
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("Vim v2");
    ui.keys(b"i");
    ui.until("FAKE_READY");
    let before = ui.journal();
    ui.keys("ž".as_bytes());
    ui.until("INPUT:c5be");
    ui.keys(b"\t");
    ui.until("INPUT:09");
    ui.keys(b"\x1b");
    ui.until("INPUT:1b");
    ui.keys(b"\x03");
    ui.until("INPUT:03");
    ui.keys(b"\x17");
    ui.until("Ctrl+w …");
    ui.keys(b".");
    ui.until("INPUT:17");
    ui.keys(b"\x1cx");
    ui.until("INPUT:1c78");
    ui.keys(b"\x17N");
    ui.until("View frozen");
    ui.keys(b"srRn\r");
    ui.keys(b":help\r");
    ui.until("Fleetui help / Terminal history");
    ui.keys(b"\x1b");
    ui.until_absent("Help · scrollable");
    ui.keys(b"i");
    ui.until("TERMINAL · input");
    ui.keys(b"z");
    // A wide window keeps a 28-column agent list beside the terminal.
    ui.until("columns=90, lines=28");
    ui.until("Agents");
    ui.master
        .resize(portable_pty::PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    ui.parser.screen_mut().set_size(24, 80);
    ui.until("RESIZED:os.terminal_size(columns=78, lines=20)");
    // Ctrl+\ Ctrl+n delivers Ctrl+n; plain Ctrl+n leaves TERMINAL.
    ui.keys(b"\x1c\x0e");
    ui.until("INPUT:0e");
    ui.keys(b"\x0e");
    ui.until("View frozen");
    ui.keys(b" m");
    ui.until("Agents and connections");
    ui.keys(b":");
    ui.until("COMMAND");
    ui.keys(b"terminal\r");
    ui.until("View frozen");
    assert_eq!(ui.journal()["id"], before["id"]);
    assert_eq!(
        fs::read_to_string(ui.cwd.join("spawns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    ui.keys(b":qa\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    wait_ui_exit(&mut ui);
    assert_eq!(ui.journal()["state"], "cancelled");
}

#[test]
fn unexpected_provider_signal_is_recorded() {
    let harness = Harness::start("import os,signal\nos.kill(os.getpid(),signal.SIGUSR1)");
    let end = harness.end();
    assert!(end["signal"].is_string(), "{end}");
    assert_eq!(end["stopped"], false);
    assert!(end["error"].is_null(), "{end}");
}

#[test]
fn catchable_host_signal_stops_agent_and_restores_terminal() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    assert_eq!(
        unsafe { libc::kill(ui.child.process_id().unwrap() as i32, libc::SIGTERM) },
        0
    );
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ui.journal()["state"], "cancelled");
    let flags = ui.master.get_termios().unwrap().local_flags.bits();
    assert_eq!(
        flags & (libc::ICANON | libc::ECHO),
        libc::ICANON | libc::ECHO
    );
}

#[test]
fn journal_write_failure_restores_host_and_closes_supervisor_control() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    let pid: u32 = fs::read_to_string(ui.cwd.join("spawns"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Hook events reach the TUI through the supervisor; let it record the conversation first.
    let start = Instant::now();
    while ui.journal()["conversation"].is_null() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
    let state = ui.cwd.join("state/fleetui");
    let backup = ui.cwd.join("state/journal-backup");
    fs::rename(&state, &backup).unwrap();
    fs::write(&state, "simulate an unavailable journal directory").unwrap();
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::remove_file(&state).unwrap();
    fs::rename(&backup, &state).unwrap();
    assert_gone(pid);
    let flags = ui.master.get_termios().unwrap().local_flags.bits();
    assert_eq!(
        flags & (libc::ICANON | libc::ECHO),
        libc::ICANON | libc::ECHO
    );
}
#[test]
fn killing_the_host_leaves_the_agent_running_until_a_client_stops_it() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    let pid: u32 = fs::read_to_string(ui.cwd.join("spawns"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let host = ui.child.process_id().unwrap();
    assert_eq!(unsafe { libc::kill(host as i32, libc::SIGKILL) }, 0);
    ui.child.wait().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        unsafe { libc::kill(pid as libc::pid_t, 0) },
        0,
        "the agent died with its host"
    );
    let socket = fs::read_dir(ui.cwd.join("state/fleetui"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|e| e == "sock"))
        .expect("the session socket");
    let mut client = Client::connect(&socket);
    client.send(json!("Stop"));
    assert_eq!(client.end()["stopped"], true);
    assert_gone(pid);
}

#[test]
fn vim_agent_details_history_and_80_by_24_remain_read_only() {
    let mut ui = UiHarness::start();
    ui.until("Workspace / Home");
    ui.keys(b"\ri");
    ui.until("FAKE_READY");
    ui.keys(b"e");
    ui.until("EVENTS_SENT");
    let before = ui.journal();
    ui.keys(b"\x17N g");
    ui.until("Agents");
    ui.until("child-1");
    ui.keys(b"\r");
    ui.until("Received assignment");
    ui.keys(b"r");
    ui.until("RAW");
    ui.keys(b"r");
    ui.until("Received assignment");
    ui.keys(b"1");
    ui.until("Tool connections (MCP)");
    ui.keys(b"\x0f");
    ui.until("Received assignment");
    // Detail is independent of the list; Ctrl+w h restores list focus.
    ui.keys(b"\x17h");
    ui.keys(b"j\r");
    ui.until("Agent activity");
    ui.master
        .resize(portable_pty::PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    ui.parser.screen_mut().set_size(24, 80);
    ui.until("NORMAL · detail");
    ui.keys(b"i\x1b[200~never-to-pty\x1b[201~");
    ui.until("This record is read-only");
    ui.keys(b"\x0f");
    ui.until("Communication history");
    ui.keys(b" r");
    ui.until("Assistant terminal");
    ui.keys(b"i");
    ui.until("TERMINAL · input");
    ui.keys(b"z");
    ui.until("INPUT:7a");
    assert!(!ui.parser.screen().contents().contains("never-to-pty"));
    assert_eq!(ui.journal()["id"], before["id"]);
    ui.keys(b"\x17N:qa\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    wait_ui_exit(&mut ui);
    let logs = fs::read_dir(ui.cwd.join("state/fleetui"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .map(|p| fs::read_to_string(p).unwrap())
        .collect::<String>();
    assert!(!logs.contains("HIDDEN_SECRET"));
    assert!(!logs.contains("HIDDEN_RESULT"));
    assert!(logs.contains("child-1"));
}

#[test]
fn malformed_or_disconnected_hook_is_successful_and_silent() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fleetui"))
        .arg("--internal-observe-hook")
        .env("FLEETUI_OBSERVE_SOCKET", "/no/such/fleetui-observer")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"not JSON").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty());
    assert!(output.stderr.is_empty());
}

#[test]
fn vim_paste_does_not_execute_shortcuts_and_visual_copy_is_explicit() {
    let mut ui = UiHarness::start();
    ui.until("Workspace / Home");
    ui.keys(b"\ri");
    ui.until("FAKE_READY");
    ui.keys(b"\x17");
    ui.until("Ctrl+w …");
    ui.keys(b"\x1b[200~:qa\x1b[201~");
    ui.until("INPUT:3a7161");
    ui.keys(b"\x17Ngg0v9ly");
    ui.until("Copied to register");
    ui.keys(b":paste\r");
    ui.keys(b"i");
    ui.until("TERMINAL · input");
    assert!(!ui.parser.screen().contents().contains("Confirmation"));
    ui.keys(b"\x17N:qa\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    wait_ui_exit(&mut ui);
}

#[test]
fn mcp_capture_helper_emits_sanitized_wire_frame_without_provider_output() {
    use std::os::unix::net::UnixDatagram;
    let directory = Directory::new();
    let path = directory.0.join("capture.sock");
    let socket = UnixDatagram::bind(&path).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_fleetui"))
        .arg("--internal-observe-mcp")
        .env("FLEETUI_OBSERVE_SOCKET", &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!({"session_id":"session-a","agent_id":"main","server":"docs","channel":"connection-1","direction":"client_to_server","message":{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"search","arguments":{"query":"hello","password":"hidden-password"},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
    let mut bytes = [0u8; 32768];
    let n = socket.recv(&mut bytes).unwrap();
    let event: Value = serde_json::from_slice(&bytes[..n]).unwrap();
    assert_eq!(event["event"], "McpMessage");
    assert_eq!(event["mcp"]["id"], 7);
    assert_eq!(event["mcp"]["version"], "2026-07-28");
    assert_eq!(event["mcp"]["method"], "tools/call");
    let text = String::from_utf8_lossy(&bytes[..n]);
    assert!(!text.contains("hidden-password"));
    assert!(text.contains("hello"));
}

#[test]
fn pane_copy_mode_keeps_background_output_live_without_forwarding_input() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    // Fake provider delays its reply; enable selection while it is working.
    ui.keys(b"b\x1by");
    ui.until("Text selection");
    ui.keys(b"x\x1b[200~ignored-paste\x1b[201~");
    ui.until("BACKGROUND_READY");
    assert!(ui.parser.screen().contents().contains("Text selection"));
    ui.keys(b"\x1b");
    ui.until("BACKGROUND_READY");
    assert!(!ui.parser.screen().contents().contains("INPUT:78"));
    assert!(!ui.parser.screen().contents().contains("ignored-paste"));
    ui.keys(b"z");
    ui.until("INPUT:7a");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn direct_mouse_selection_highlights_and_emits_clipboard_request_without_agent_input() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    // Drag past the right border; the clipboard must still contain only pane text.
    ui.keys(b"\x1b[<0;2;2M\x1b[<32;1000;2M\x1b[<0;1000;2m");
    ui.until("Text selection");
    ui.keys(b"y");
    let mut raw = Vec::new();
    let expected = b"]52;c;RkFLRV9SRUFEWQ==";
    let start = Instant::now();
    while !raw.windows(expected.len()).any(|part| part == expected) {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "clipboard escape was not emitted"
        );
        let bytes = ui.output.recv_timeout(Duration::from_secs(3)).unwrap();
        ui.parser.process(&bytes);
        raw.extend(bytes);
    }
    assert!(!ui.parser.screen().contents().contains("INPUT:79"));
    ui.until("Clipboard request sent");
    ui.keys(b"\x1b");
    ui.until_absent("Clipboard request sent");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn direct_input_menu_confirmation_and_small_screen_details_are_consistent() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.until("❯ ▶ Start assistant");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.until(" TERMINAL ");
    assert!(!ui.parser.screen().contents().contains("Providers"));
    ui.keys(b"\t");
    ui.until("INPUT:09");
    ui.keys(b"\x1b");
    ui.until("INPUT:1b");
    ui.keys(b"\x03");
    ui.until("INPUT:03");
    let id = ui.journal()["id"].clone();
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b");
    ui.until(" TERMINAL ");
    // Mouse menu button and Activity entry route through the same actions.
    ui.keys(b"\x1b[<0;115;1M");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[<0;40;10M");
    ui.until("Activity · active pane");
    ui.master
        .resize(portable_pty::PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    ui.parser.screen_mut().set_size(24, 80);
    ui.until("[Alt+e Menu]");
    assert!(ui.parser.screen().contents().contains("Activity"));
    ui.keys(b"\x1b");
    ui.until(" TERMINAL ");
    // A confirmation defaults to continuing, including Enter.
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\r");
    ui.until(" TERMINAL ");
    assert!(ui.child.try_wait().unwrap().is_none());
    assert_eq!(ui.journal()["id"], id);
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ui.journal()["state"], "cancelled");
}

#[test]
fn startup_project_form_scrollable_help_and_stop_keep_host_session_consistent() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\x1bi");
    ui.until("Fleetui help");
    ui.keys(b"\x1b[F");
    ui.until("Scrolling:");
    ui.keys(b"\x1b");
    ui.until_absent("Help · scrollable");
    ui.until("Workspace / Home");
    // Tab reaches the project field; the form handles text instead of the provider.
    ui.keys(b"\t\r");
    ui.until("Existing project directory:");
    ui.keys(&vec![0x7f; ui.cwd.to_string_lossy().len()]);
    ui.keys(b"/no/such/fleetui-project\r");
    ui.until("Could not open the directory");
    ui.keys(b"\x1b");
    ui.until_absent("Existing project directory:");
    assert!(!ui.parser.screen().contents().contains("Fleetui menu"));
    ui.until("Workspace / Home");
    // Use the primary start button directly.
    ui.keys(b"\x1b[<0;70;4M"); // Start in the right-hand Actions panel
    ui.until("FAKE_READY");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"jjjjjjjjjjj\r"); // End session
    ui.until("End the session?");
    ui.keys(b"\r");
    ui.until(" TERMINAL ");
    assert!(ui.child.try_wait().unwrap().is_none());
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"jjjjjjjjjjj\r"); // End session
    ui.until("End the session?");
    ui.keys(b"\t\r");
    ui.until("Session ended by the user");
    assert!(ui.child.try_wait().unwrap().is_none());
    assert_eq!(ui.journal()["state"], "cancelled");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open_first_recorded_agent(ui: &mut UiHarness) {
    ui.keys(b"e");
    ui.until("EVENTS_SENT");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[B\x1b[B\r");
    ui.until("Collaborating agents");
    ui.until("child-1");
    ui.keys(b"\r");
    ui.until("Received assignment");
    ui.keys(b"j\r");
    ui.until("Agent activity · child-1");
    ui.until("Recorded activity");
}
fn quit_direct(ui: &mut UiHarness) {
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn interrupt_from_recorded_agent_returns_visibly_to_live_terminal_before_typing() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    open_first_recorded_agent(&mut ui);
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[H");
    for _ in 0..10 {
        ui.keys(b"\x1b[B");
    }
    ui.keys(b"\r");
    ui.until("INPUT:03");
    ui.until(" TERMINAL ");
    assert!(!ui.parser.screen().contents().contains("Recorded activity"));
    assert!(
        !ui.parser
            .screen()
            .contents()
            .contains("Agent activity · child-1")
    );
    ui.keys(b"x");
    ui.until("INPUT:78");
    quit_direct(&mut ui);
}
#[test]
fn activity_before_start_can_return_and_launch_from_startup() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[B\r");
    ui.until("Activity · active pane");
    ui.keys(b"\x1b");
    ui.until_absent("Activity · active pane");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.until(" TERMINAL ");
    assert_eq!(
        fs::read_to_string(ui.cwd.join("spawns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    quit_direct(&mut ui);
}
#[test]
fn recorded_agent_is_visible_at_80_by_24_and_returns_to_preserved_history() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.master
        .resize(portable_pty::PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    ui.parser.screen_mut().set_size(24, 80);
    ui.keys(b"z");
    ui.until("columns=78, lines=20");
    open_first_recorded_agent(&mut ui);
    ui.until("Review delegated task");
    assert!(!ui.parser.screen().contents().contains("child-1 · History"));
    // Tab from the read-only pane returns to history, never to provider input.
    ui.keys(b"\t");
    ui.until("Collaborating agents");
    ui.until("child-1 · History");
    ui.keys(b"\x1b");
    ui.until("TIME UTC");
    ui.keys(b"\x1b");
    ui.until(" TERMINAL ");
    quit_direct(&mut ui);
}

fn wait_ui_exit(ui: &mut UiHarness) {
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn live_map_uses_existing_calls_and_preserves_selection_and_read_only_details() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.keys(b"e");
    ui.until("EVENTS_SENT");
    let before = ui.journal();
    ui.keys(b"\x1bm");
    ui.until("Agents and connections");
    ui.until("docs");
    ui.keys(b"\r3");
    ui.until("[3] Messages");
    ui.until("mcp__docs__search");
    ui.keys(b"\r");
    ui.until("communication-input");
    ui.master
        .resize(portable_pty::PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    ui.parser.screen_mut().set_size(24, 80);
    ui.until("Inspector · ACTIVE");
    ui.keys(b"z\x1b[200~map-must-not-send\x1b[201~");
    ui.keys(b"4");
    ui.until("observation_id");
    ui.keys(b"\x0f");
    ui.until("[3] Messages");
    ui.keys(b"\x1bm");
    ui.until(" TERMINAL ");
    ui.keys(b"z");
    ui.until("INPUT:7a");
    assert!(!ui.parser.screen().contents().contains("map-must-not-send"));
    assert_eq!(before["id"], ui.journal()["id"]);
    assert_eq!(
        fs::read_to_string(ui.cwd.join("spawns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    quit_direct(&mut ui);
}

#[test]
fn contextual_help_at_80_columns_preserves_project_form_and_settings() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.master
        .resize(portable_pty::PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    ui.parser.screen_mut().set_size(24, 80);
    ui.keys(b"\x1bejjjjjj\r"); // Change project
    ui.until("Existing project directory:");
    ui.keys(&vec![0x7f; ui.cwd.to_string_lossy().len()]);
    ui.keys(b"/tmp/unfinished-project");
    ui.until("/tmp/unfinished-project");
    ui.keys(b"\x1bi");
    ui.until("Fleetui help / Change project");
    ui.keys(b"\x1b[200~DO_NOT_EDIT_FORM\x1b[201~");
    ui.keys(b"\x1b");
    ui.until_absent("Help · scrollable");
    ui.until("/tmp/unfinished-project");
    assert!(!ui.parser.screen().contents().contains("DO_NOT_EDIT_FORM"));
    ui.keys(b"\x1b");
    ui.until_absent("Existing project directory:");
    ui.keys(b"\x1be");
    ui.until_absent("Fleetui menu");
    ui.keys(b"\x1bejjjjj\r"); // Session settings
    ui.until("Session settings");
    ui.keys(b"\x1bi");
    ui.until("Fleetui help / Session settings");
    ui.keys(b"\t");
    ui.until("Navigation and input");
    ui.keys(b"\x1b");
    ui.until_absent("Help · scrollable");
    ui.until("Codex files");
    ui.keys(b"\x1b");
    ui.until_absent("Codex files");
    ui.keys(b"\x1be");
    ui.until_absent("Fleetui menu");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.keys(b"x");
    ui.until("INPUT:78");
    quit_direct(&mut ui);
}

#[test]
fn vim_help_and_filtered_actions_do_not_leak_input_to_the_assistant() {
    let mut ui = UiHarness::with_profile("vim");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("[i] Type to assistant");
    ui.keys(b"i");
    ui.until("FAKE_READY");
    ui.until("[Ctrl+w N] Fleetui controls");
    ui.keys(b"\x1bi");
    ui.until("Fleetui help / Assistant input");
    ui.keys(b"\x1b[200~SHOULD_NOT_REACH_PTY\x1b[201~");
    ui.keys(b"\t\t\t\t\t");
    ui.until("Vim command:");
    ui.keys(b"/conversation\r");
    ui.until("Resume conversation");
    ui.keys(b"\x1b");
    ui.until_absent("Help · scrollable");
    ui.until("[Ctrl+w N] Fleetui controls");
    assert!(!ui.parser.screen().contents().contains("INPUT:"));
    ui.keys(b"x");
    ui.until("INPUT:78");
    ui.keys(b"\x1bejjjjjjjjjjjj\r"); // Communication map
    ui.until("Communication map · captured activity");
    ui.until("[Enter] Details");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1be");
    ui.until_absent("Fleetui menu");
    ui.keys(b"\x1be\x1b[F\r"); // End selects Exit Fleetui
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(8));
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn vim_space_shows_which_key_popup_and_question_mark_opens_help() {
    let mut ui = UiHarness::with_profile("vim");
    ui.until("Workspace / Home");
    ui.keys(b" ");
    // The popup is delayed; after waiting it lists every leader key.
    ui.until("Esc cancel");
    ui.until("Knowledge");
    ui.until("Copy / select text");
    ui.keys(b"\x1b");
    ui.until_absent("Esc cancel");
    // Typing the whole sequence quickly works without waiting for the popup.
    ui.keys(b" ?");
    ui.until("Fleetui help");
    ui.keys(b"\x1b");
    ui.until_absent("Fleetui help");
    ui.keys(b"?");
    ui.until("Fleetui help");
}

#[test]
fn settings_apply_and_discard_are_consistent_across_profiles_and_permissions_lock() {
    for profile in ["direct", "vim"] {
        let mut ui = UiHarness::with_profile(profile);
        ui.until("Workspace / Home");
        ui.keys(b"\t\t\r"); // Start -> Change project -> Settings in visual order.
        ui.until("Session settings · draft");
        assert!(!ui.parser.screen().contents().contains("Fleetui menu"));
        ui.keys(b"\r");
        ui.until("‹ workspace-write ›");
        ui.keys(b"\t\t\t\r");
        let proposed = if profile == "direct" {
            "‹ Vim ›"
        } else {
            "‹ direct input ›"
        };
        ui.until(proposed);
        ui.keys(b"\x1b");
        ui.until_absent("Session settings · draft");
        ui.until("❯ ⚙ Session settings");
        ui.keys(b"\r");
        ui.until("‹ read-only ›");
        ui.until(if profile == "direct" {
            "‹ direct input ›"
        } else {
            "‹ Vim ›"
        });
        // Commit permission and profile together. Neither changes before Apply.
        ui.keys(b"\r\t\t\t\r\t");
        ui.until("❯ [ Apply ]");
        ui.keys(b"\r");
        ui.until_absent("Session settings · draft");
        ui.until("❯ ⚙ Session settings");
        ui.keys(b"\x1b[A\x1b[A\r");
        let now_vim = profile == "direct";
        if now_vim {
            ui.until("Vim v2");
            ui.keys(b"i");
        }
        ui.until("FAKE_READY");
        assert_eq!(ui.journal()["config"]["vim"], now_vim);
        assert_eq!(ui.journal()["config"]["codex_sandbox"], "workspace-write");
        ui.keys(b"\x1bejjjjj\r"); // Session settings
        ui.until("Session settings · draft");
        ui.until("[locked: New session required]");
        ui.keys(b"\r");
        ui.until("Permissions are fixed");
        ui.keys(b"\x1b");
        ui.until_absent("Codex files");
        ui.keys(b"\x1be");
        ui.until_absent("Fleetui menu");
        assert_eq!(ui.journal()["config"]["codex_sandbox"], "workspace-write");
        quit_direct(&mut ui);
    }
}

#[test]
fn project_path_errors_preserve_mid_field_cursor_and_help_in_both_profiles() {
    for profile in ["direct", "vim"] {
        let mut ui = UiHarness::with_profile(profile);
        let target = ui.cwd.join("target-project");
        fs::create_dir(&target).unwrap();
        ui.until("Workspace / Home");
        ui.keys(b"\x1b[B\r");
        ui.until("Existing project directory:");
        ui.until(&format!("{}▏", ui.cwd.display()));
        if profile == "vim" {
            ui.keys(b"i");
        }
        ui.keys(&vec![0x7f; ui.cwd.to_string_lossy().len()]);
        let bad = format!("{}/tXarget-project", ui.cwd.display());
        ui.keys(bad.as_bytes());
        let mut motion = b"\x1b[H".to_vec();
        for _ in 0..ui.cwd.to_string_lossy().len() + 2 {
            motion.extend_from_slice(b"\x1b[C");
        }
        ui.keys(&motion);
        ui.keys(if profile == "vim" { b"\r\r" } else { b"\r" });
        ui.until("Could not open the directory");
        ui.until("t▏Xarget-project");
        ui.keys(b"\x1bi");
        ui.until("Fleetui help / Change project");
        ui.keys(b"\x1b[200~NOT_A_PATH_EDIT\x1b[201~");
        ui.keys(b"\x1b");
        ui.until_absent("Fleetui help / Change project");
        ui.until("t▏Xarget-project");
        ui.until("Could not open the directory");
        assert!(!ui.parser.screen().contents().contains("NOT_A_PATH_EDIT"));
        if profile == "vim" {
            ui.keys(b"i");
        }
        ui.keys(b"\x1b[3~");
        ui.until("t▏arget-project");
        ui.keys(if profile == "vim" { b"\r\r" } else { b"\r" });
        ui.until_absent("Existing project directory:");
        assert!(!ui.parser.screen().contents().contains("Fleetui menu"));
        ui.until("❯ ▣ Change project");
        ui.keys(b"\x1b[A\r");
        if profile == "vim" {
            ui.keys(b"i");
        }
        ui.until("FAKE_READY");
        assert_eq!(
            ui.journal()["config"]["cwd"],
            target.to_string_lossy().as_ref()
        );
        quit_direct(&mut ui);
    }
}

#[test]
fn short_startup_scrolls_to_focus_and_tiny_terminal_blocks_start() {
    for profile in ["direct", "vim"] {
        let mut ui = UiHarness::with_profile(profile);
        ui.until("Workspace / Home");
        ui.master
            .resize(portable_pty::PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        ui.parser.screen_mut().set_size(24, 80);
        ui.until("❯ ▶ Start assistant");
        ui.master
            .resize(portable_pty::PtySize {
                rows: 8,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        ui.parser.screen_mut().set_size(8, 80);
        ui.until("❯ ▶ Start assistant");
        ui.keys(b"\x1b[B\x1b[B");
        ui.until("❯ ⚙ Session settings");
        ui.keys(b"\x1b[B");
        ui.until("❯ ↻ Check CLI availability");
        // At this scroll position Settings is on terminal row 5 (SGR coordinates).
        ui.keys(b"\x1b[<0;5;5M");
        ui.until("Session settings · draft");
        ui.keys(b"\x1b");
        ui.until_absent("Codex files");
        ui.until("❯ ⚙ Session settings");
        assert!(!ui.parser.screen().contents().contains("Fleetui menu"));
        ui.keys(b"\x1b[A\x1b[A");
        ui.until("❯ ▶ Start assistant");
        ui.master
            .resize(portable_pty::PtySize {
                rows: 7,
                cols: 39,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        ui.parser.screen_mut().set_size(7, 39);
        ui.until("Enlarge terminal");
        ui.keys(b"\r");
        std::thread::sleep(Duration::from_millis(200));
        while let Ok(bytes) = ui.output.try_recv() {
            ui.parser.process(&bytes);
        }
        assert!(!ui.cwd.join("spawns").exists());
        ui.master
            .resize(portable_pty::PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        ui.parser.screen_mut().set_size(24, 80);
        ui.until("Workspace / Home");
        ui.until("❯ ▶ Start assistant");
        ui.keys(b"\r");
        if profile == "vim" {
            ui.keys(b"i");
        }
        ui.until("FAKE_READY");
        quit_direct(&mut ui);
    }
}

#[test]
fn session_output_round_trips_terminal_protocol_replies_through_app() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.keys(b"~");
    ui.until("TERMINAL_REPLY:1b5b");
    let contents = ui.parser.screen().contents();
    let reply = contents
        .split("TERMINAL_REPLY:")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    assert!(reply.ends_with("52"), "cursor reply must end in R: {reply}");
    ui.keys(b"z");
    ui.until("SIZE:");
    assert_eq!(
        fs::read_to_string(ui.cwd.join("spawns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    quit_direct(&mut ui);
}

#[test]
fn observation_listener_failure_keeps_session_interactive_with_inventory() {
    let mut ui = UiHarness::configured("direct", true);
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    ui.keys(b"z");
    ui.until("SIZE:");
    assert_eq!(ui.journal()["state"], "running");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"jjj\r"); // Tools and resources
    ui.until("Detailed activity is unavailable.");
    ui.until("docs · 0 calls");
    assert_eq!(
        fs::read_to_string(ui.cwd.join("spawns"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    quit_direct(&mut ui);
}

#[test]
fn home_panel_numbers_focus_panels_in_both_profiles() {
    for profile in ["direct", "vim"] {
        let mut ui = UiHarness::with_profile(profile);
        ui.until("[1] Current project");
        ui.until("[2] Actions");
        ui.keys(b"1");
        ui.until("❯ Assistant");
        ui.keys(b"2");
        ui.until("❯ ▶ Start assistant");
    }
}

#[test]
fn home_shows_and_cycles_the_assistants_launch_settings() {
    for profile in ["direct", "vim"] {
        let mut ui = UiHarness::with_profile(profile);
        ui.until("Files");
        ui.until("Approval");
        ui.until("‹ read-only ›");
        ui.keys(b"1j");
        ui.until("❯ Files");
        ui.keys(b"l");
        ui.until("‹ workspace-write ›");
        ui.keys(b"h");
        ui.until("‹ read-only ›");
        ui.keys(b"jj");
        ui.until("❯ ▶ Start assistant");
    }
}
#[test]
fn design_workflow_opens_from_actions_saves_a_brief_and_keeps_help_and_home() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    // Design workflow sits just above Exit.
    ui.keys(b"\x1b[F\x1b[A\r");
    ui.until("Start or continue a design workflow");
    ui.keys(b"\r");
    ui.until("Task description");
    ui.keys(b"\r");
    ui.keys(b"Smoke brief jkar?/ q");
    ui.until("Smoke brief jkar?/ q");
    ui.keys(b"\x1b");
    ui.until_absent("[EDITING]");
    ui.keys(b"\t\t\t\r");
    ui.until("BRIEF SAVED");
    ui.keys(b"\x1bi");
    ui.until("Fleetui help / Design workflow");
    ui.keys(b"\x1b");
    ui.until_absent("Fleetui help");
    ui.until("BRIEF SAVED");
    ui.keys(b"\x1b");
    ui.until("Workspace / Home");
    let root = ui.cwd.join("state/fleetui/workflows");
    let store = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
    let saved = fs::read_to_string(store.join("workflow.json")).unwrap();
    assert!(saved.contains("Smoke brief jkar?/ q"));
    assert!(
        !ui.cwd.join("spawns").exists(),
        "saving a brief starts no provider job"
    );
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    wait_ui_exit(&mut ui);
}
#[test]
fn home_lists_design_workflow_and_enter_opens_it() {
    for profile in ["direct", "vim"] {
        let mut ui = UiHarness::with_profile(profile);
        ui.until("Workspace / Home");
        ui.until("Design workflow");
        // Start → Change project → Settings → Check CLI → Design workflow.
        ui.keys(b"\t\t\t\t\r");
        ui.until("Start or continue a design workflow");
        ui.keys(b"\x1b");
        ui.until("Workspace / Home");
    }
}
#[test]
fn design_workflow_accepts_mouse_clicks_in_the_real_terminal() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\t\t\t\t\r");
    ui.until("Start or continue a design workflow");
    let find = |ui: &UiHarness, needle: &str| -> (u16, u16) {
        let contents = ui.parser.screen().contents();
        for (row, line) in contents.lines().enumerate() {
            if let Some(column) = line.find(needle) {
                let column = line[..column].chars().count();
                return (column as u16 + 1, row as u16 + 1);
            }
        }
        panic!("{needle} not on screen: {contents}");
    };
    // Wait for the whole frame, not only its first line.
    ui.until("▶ New brief");
    let (column, row) = find(&ui, "▶ New brief");
    ui.keys(format!("\x1b[<0;{column};{row}M").as_bytes());
    ui.until("Task description");
    let (column, row) = find(&ui, "Task description");
    ui.keys(format!("\x1b[<0;{column};{row}M").as_bytes());
    ui.until("[EDITING]");
    ui.keys(b"Clicked brief");
    ui.until("Save creates docs/design/clicked-brief.md as a skeleton");
}

/// The journal fixture's session ID: files are named after it, as Fleetui names them.
const DETACHED: &str = "f7789621-8fd8-409e-af29-8caef3e4be9f";
/// A supervisor that outlives its clients, on a socket next to its journal.
struct Detached {
    directory: Directory,
    child: Child,
}
impl Detached {
    fn start() -> Self {
        let directory = Directory::new();
        fs::write(
            directory.0.join(format!("{DETACHED}.json")),
            include_str!("../../core/tests/fixtures/legacy-journal.json"),
        )
        .unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_fleetui"))
            .arg("--internal-supervisor")
            .arg("--socket")
            .arg(directory.0.join(format!("{DETACHED}.sock")))
            .arg("--journal")
            .arg(directory.0.join(format!("{DETACHED}.json")))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "ready");
        Self { directory, child }
    }
    fn attach(&self) -> Client {
        Client::connect(&self.directory.0.join(format!("{DETACHED}.sock")))
    }
    fn journal(&self) -> Value {
        serde_json::from_slice(
            &fs::read(self.directory.0.join(format!("{DETACHED}.json"))).unwrap(),
        )
        .unwrap()
    }
    fn wait(&mut self) {
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "supervisor kept running"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Detached {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
struct Client {
    stream: std::os::unix::net::UnixStream,
    events: Receiver<Value>,
}
impl Drop for Client {
    /// The reader thread holds a clone; close the connection itself.
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}
impl Client {
    fn connect(path: &std::path::Path) -> Self {
        let stream = std::os::unix::net::UnixStream::connect(path).unwrap();
        let reader = stream.try_clone().unwrap();
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                if sender.send(serde_json::from_str(&line).unwrap()).is_err() {
                    break;
                }
            }
        });
        let mut client = Self { stream, events };
        client.send(json!({"Hello":{"protocol":1}}));
        let welcome = client.next();
        assert_eq!(welcome["Welcome"]["protocol"], 1, "{welcome}");
        client
    }
    fn send(&mut self, message: Value) {
        writeln!(self.stream, "{message}").unwrap();
    }
    fn next(&self) -> Value {
        self.events
            .recv_timeout(Duration::from_secs(10))
            .expect("supervisor timed out")
    }
    fn until_text(&self, needle: &str) {
        let mut text = String::new();
        while !text.contains(needle) {
            let event = self.next();
            assert!(event.get("End").is_none(), "ended before {needle}: {text}");
            let bytes = event
                .get("Output")
                .or_else(|| event.get("Snapshot").map(|s| &s["screen"]));
            if let Some(bytes) = bytes {
                text.push_str(&String::from_utf8_lossy(
                    &serde_json::from_value::<Vec<u8>>(bytes.clone()).unwrap(),
                ));
            }
        }
    }
    fn end(&self) -> Value {
        loop {
            if let Some(end) = self.next().get("End") {
                return end.clone();
            }
        }
    }
}

#[test]
fn a_detached_session_survives_its_client_and_another_client_can_drive_it() {
    let mut supervisor = Detached::start();
    let mut first = supervisor.attach();
    let echo = "import sys\nprint('READY')\nfor line in sys.stdin: print('got', line.strip())";
    first.send(json!({"Start":{"program":"python3","args":["-u","-c",echo],"cwd":"/tmp","rows":24,"cols":80}}));
    first.until_text("READY");
    drop(first);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        supervisor.child.try_wait().unwrap().is_none(),
        "the client leaving stopped the session"
    );

    let mut second = supervisor.attach();
    let snapshot = second.next();
    let screen: Vec<u8> = serde_json::from_value(snapshot["Snapshot"]["screen"].clone()).unwrap();
    assert!(
        String::from_utf8_lossy(&screen).contains("READY"),
        "{snapshot}"
    );
    second.send(json!({"Input":b"ping\r".to_vec()}));
    second.until_text("got ping");
    second.send(json!("Stop"));
    assert_eq!(second.end()["stopped"], true);
    supervisor.wait();
    assert!(
        !supervisor
            .directory
            .0
            .join(format!("{DETACHED}.sock"))
            .exists()
    );
    assert_eq!(supervisor.journal()["state"], "cancelled");
}

#[test]
fn a_session_that_ends_with_nobody_attached_is_recorded_in_its_journal() {
    let mut supervisor = Detached::start();
    let mut client = supervisor.attach();
    client.send(json!({"Start":{"program":"python3","args":["-u","-c","import time; print('READY'); time.sleep(0.5)"],"cwd":"/tmp","rows":24,"cols":80}}));
    client.until_text("READY");
    drop(client);
    supervisor.wait();
    assert_eq!(supervisor.journal()["state"], "exited");
    assert!(
        !supervisor
            .directory
            .0
            .join(format!("{DETACHED}.sock"))
            .exists()
    );
}

#[test]
fn terminal_queries_are_answered_while_nobody_is_attached() {
    let mut supervisor = Detached::start();
    let answer = supervisor.directory.0.join("answer");
    let script = format!(
        "import os,sys,time,tty\ntty.setraw(0)\nprint('READY',flush=True)\ntime.sleep(0.5)\nos.write(1,b'\\x1b[6n')\nreply=b''\nwhile not reply.endswith(b'R'): reply+=os.read(0,1)\nopen({:?},'wb').write(reply)",
        answer.display().to_string()
    );
    let mut client = supervisor.attach();
    client.send(json!({"Start":{"program":"python3","args":["-u","-c",script],"cwd":"/tmp","rows":24,"cols":80}}));
    client.until_text("READY");
    drop(client);
    supervisor.wait();
    // Raw mode: the newline after READY does not return the cursor to column 1.
    assert_eq!(fs::read(&answer).unwrap(), b"\x1b[2;6R");
    assert_eq!(supervisor.journal()["state"], "exited");
}

#[test]
fn two_clients_share_a_session_and_the_last_active_one_sets_the_size() {
    let supervisor = Detached::start();
    let mut first = supervisor.attach();
    let echo = "import sys,shutil\nprint('READY')\nfor line in sys.stdin: print('got', line.strip(), shutil.get_terminal_size())";
    first.send(json!({"Start":{"program":"python3","args":["-u","-c",echo],"cwd":"/tmp","rows":24,"cols":80}}));
    first.until_text("READY");
    let mut second = supervisor.attach();
    let events = |client: &Client, want: &str| loop {
        let event = client.next();
        if event.get(want).is_some() {
            return event[want].clone();
        }
    };
    assert_eq!(events(&first, "Clients"), 2);
    second.send(json!({"Resize":[30,100]}));
    assert_eq!(events(&first, "Size"), json!([30, 100]));
    second.send(json!({"Input":b"from-second\r".to_vec()}));
    first.until_text("got from-second os.terminal_size(columns=100, lines=30)");
    // Typing takes the size back to the first client's.
    first.send(json!({"Input":b"from-first\r".to_vec()}));
    second.until_text("got from-first os.terminal_size(columns=80, lines=24)");
    drop(second);
    assert_eq!(events(&first, "Clients"), 1);
    first.send(json!("Stop"));
    assert_eq!(first.end()["stopped"], true);
}

#[test]
fn hook_events_reach_every_client_and_late_clients_get_them_replayed() {
    let mut supervisor = Detached::start();
    let hooks = supervisor.directory.0.join("observe");
    fs::create_dir(&hooks).unwrap();
    fs::set_permissions(&hooks, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = hooks.join("events.sock");
    let mut first = supervisor.attach();
    first.send(json!({"Start":{"program":"python3","args":["-u","-c","import time; print('READY'); time.sleep(30)"],"cwd":"/tmp","rows":24,"cols":80,"observation_socket":socket}}));
    first.until_text("READY");
    std::os::unix::net::UnixDatagram::unbound()
        .unwrap()
        .send_to(b"{\"hook\":1}", &socket)
        .unwrap();
    let observed = |client: &Client| loop {
        if let Some(bytes) = client.next().get("Observed") {
            return serde_json::from_value::<Vec<u8>>(bytes.clone()).unwrap();
        }
    };
    assert_eq!(observed(&first), b"{\"hook\":1}");
    let mut late = supervisor.attach();
    assert_eq!(observed(&late), b"{\"hook\":1}");
    late.send(json!("Stop"));
    assert_eq!(late.end()["stopped"], true);
    supervisor.wait();
    assert!(
        !socket.exists() && !hooks.exists(),
        "the supervisor removes the hook socket"
    );
}

#[test]
fn leaving_with_d_keeps_the_agent_and_home_attaches_to_it_again() {
    let mut ui = UiHarness::with_profile("direct");
    ui.until("Workspace / Home");
    ui.keys(b"\r");
    ui.until("FAKE_READY");
    let pid: u32 = fs::read_to_string(ui.cwd.join("spawns"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("keep the agent running");
    ui.keys(b"d");
    let start = Instant::now();
    while ui.child.try_wait().unwrap().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "Fleetui did not exit"
        );
        while ui.output.try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        unsafe { libc::kill(pid as libc::pid_t, 0) },
        0,
        "leaving stopped the agent"
    );

    let mut ui = ui.reopen("direct");
    ui.until("Workspace / Home");
    ui.until("Running");
    ui.keys(b"3\r");
    // The snapshot redraws the agent's screen in the new Fleetui.
    ui.until("FAKE_READY");
    ui.keys(b"z");
    ui.until("SIZE:");
    ui.keys(b"\x1be");
    ui.until("Fleetui menu");
    ui.keys(b"\x1b[F\r");
    ui.until("Confirmation");
    ui.keys(b"\t\r");
    assert_gone(pid);
}

type WebSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
async fn next_text(ws: &mut WebSocket) -> Value {
    use futures_util::StreamExt;
    loop {
        if let tokio_tungstenite::tungstenite::Message::Text(text) =
            ws.next().await.unwrap().unwrap()
        {
            return serde_json::from_str(&text).unwrap();
        }
    }
}

#[test]
fn a_web_client_lists_sessions_and_drives_one_over_a_websocket() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let mut supervisor = Detached::start();
    let mut first = supervisor.attach();
    let echo = "import sys\nprint('READY')\nfor line in sys.stdin: print('got', line.strip())";
    first.send(json!({"Start":{"program":"python3","args":["-u","-c",echo],"cwd":"/tmp","rows":24,"cols":80}}));
    first.until_text("READY");
    drop(first);
    let token = "f".repeat(64);
    let app = server_kit::protect(
        agents_api::router(None, supervisor.directory.0.clone()),
        &token,
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // Without the token nothing answers, not even the list.
        let mut plain = tokio::net::TcpStream::connect(addr).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        plain
            .write_all(format!("GET /sessions HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        plain.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
        let mut listed = tokio::net::TcpStream::connect(addr).await.unwrap();
        listed
            .write_all(format!("GET /sessions HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        listed.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        assert!(answer.contains(&format!("\"id\":\"{DETACHED}\"")) && answer.contains("\"running\":true"), "{answer}");

        let url = format!("ws://{addr}/sessions/{DETACHED}/attach?token={token}");
        let (mut ws, _) = tokio_tungstenite::connect_async(url.into_client_request().unwrap()).await.unwrap();
        assert_eq!(next_text(&mut ws).await["Welcome"]["protocol"], 1);
        let snapshot = next_text(&mut ws).await;
        let screen: Vec<u8> = serde_json::from_value(snapshot["Snapshot"]["screen"].clone()).unwrap();
        assert!(String::from_utf8_lossy(&screen).contains("READY"));
        ws.send(Message::Binary(b"from-web\r".to_vec().into())).await.unwrap();
        let mut output = Vec::new();
        while !String::from_utf8_lossy(&output).contains("got from-web") {
            if let Message::Binary(bytes) = ws.next().await.unwrap().unwrap() {
                output.extend_from_slice(&bytes);
            }
        }
        ws.send(Message::Text("\"Stop\"".into())).await.unwrap();
        loop {
            let event = next_text(&mut ws).await;
            if let Some(end) = event.get("End") {
                assert_eq!(end["stopped"], true);
                break;
            }
        }
    });
    supervisor.wait();
}
