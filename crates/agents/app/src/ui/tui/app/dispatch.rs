//! Coordinates lifecycle and PTY traffic; features never call one another.
use super::*;
use crate::contracts::transport::Launch;
use crate::features::{
    agent_observability::Observation, agent_session,
    terminal_workspace::Terminal as WorkspaceTerminal,
};
use crate::{
    Result,
    contracts::{config::Config, provider::Provider},
};

fn observation_conversation(
    provider: Provider,
    resume: Option<&str>,
    identity: &str,
) -> Option<String> {
    provider
        .client()
        .session_id_is_conversation()
        .then(|| resume.unwrap_or(identity).to_owned())
}

pub(super) struct Session {
    process: agent_session::Session,
    pub terminal: WorkspaceTerminal,
    pub observation: Observation,
    pub diagnostic: String,
}
impl Session {
    pub fn start(config: Config, version: String, rows: u16, cols: u16) -> Result<Self> {
        let provider = config.launch.provider.ok_or("choose a provider first")?;
        if let Some(resume) = config.launch.resume.as_deref() {
            provider.client().before_resume(resume)?;
        }
        let journal = agent_session::Session::prepare((&config).into(), version.clone())?;
        let mut observation = Observation::new(
            &config.launch,
            &version,
            agent_session::state_directory().ok(),
        );
        let expected = observation_conversation(
            provider,
            config.launch.resume.as_deref(),
            journal.identity(),
        );
        let additions = observation.prepare_launch(expected);
        let provider_args = provider
            .argv(&config.launch, journal.identity())
            .into_iter()
            .map(|s| {
                s.into_string()
                    .map_err(|_| "provider arguments must be UTF-8")
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut args = additions.args;
        args.extend(provider_args);
        let launch = Launch {
            program: provider.program().into(),
            args,
            cwd: config.launch.cwd,
            rows,
            cols,
            observation_socket: additions.socket,
        };
        let process = agent_session::Session::start(journal, launch)?;
        Ok(Self {
            process,
            terminal: WorkspaceTerminal::new(rows, cols),
            observation,
            diagnostic: String::new(),
        })
    }
    /// Attach to a session a supervisor still runs, with its own config.
    pub fn attach(
        recent: &agent_session::Recent,
        version: &str,
        rows: u16,
        cols: u16,
    ) -> Result<Self> {
        let id = recent
            .id
            .as_deref()
            .ok_or("this conversation was not started by Factory")?;
        let mut process = agent_session::Session::attach(id)?;
        process.resize(rows, cols)?;
        let launch = Config::from(recent.config.clone()).launch;
        let mut observation =
            Observation::new(&launch, version, agent_session::state_directory().ok());
        observation.follow(recent.resume_id().map(str::to_owned));
        Ok(Self {
            process,
            terminal: WorkspaceTerminal::new(rows, cols),
            observation,
            diagnostic: String::new(),
        })
    }
    /// Leave the agent running for the next Factory to attach to.
    pub fn detach(self) {
        self.process.detach();
    }
    pub fn state(&self) -> crate::contracts::State {
        self.process.state()
    }
    pub fn input(&self, bytes: Vec<u8>) -> Result<()> {
        self.process.input(bytes)
    }
    pub fn stop(&mut self) -> Result<()> {
        self.process.stop()
    }
    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<()> {
        self.process.resize(rows, cols)?;
        self.terminal.resize(rows, cols);
        Ok(())
    }
    pub fn tick(&mut self) -> Result<()> {
        self.observation.tick();
        self.process.tick(|bytes| self.terminal.process(bytes))?;
        for datagram in self.process.take_observed() {
            self.observation.feed(datagram);
        }
        // Another client may have set the PTY size; draw at that size.
        let (rows, cols) = self.process.pty_size();
        if self.terminal.size() != (rows, cols) {
            self.terminal.resize(rows, cols);
        }
        self.diagnostic.clone_from(&self.process.diagnostic);
        if let Some(id) = self.resumable_id() {
            self.process.record_conversation(&id)?;
        }
        Ok(())
    }
    pub fn provider(&self) -> Provider {
        self.process.provider()
    }
    pub fn resumable_id(&self) -> Option<String> {
        if self
            .process
            .provider()
            .client()
            .session_id_is_conversation()
        {
            self.process.resume().map(str::to_owned).or_else(|| {
                self.observation
                    .snapshot()
                    .connected
                    .then(|| self.process.identity().to_owned())
            })
        } else {
            self.observation.conversation_id()
        }
    }
}

/// Finish `Navigation::open_chat`: show the live view or explain why not.
/// Start the agent terminal for `config.launch`, sized for a terminal of `area`.
fn start_session(
    config: &Config,
    versions: &crate::clients::Versions,
    area: ratatui::layout::Size,
    history: bool,
) -> std::result::Result<Session, String> {
    let provider = config.launch.provider.ok_or("Choose a provider first.")?;
    let version = versions[provider.index()].clone()?;
    let (rows, cols) = ui::dimensions_for(
        ratatui::layout::Rect::new(0, 0, area.width, area.height),
        history,
        true,
    );
    Session::start(config.clone(), version, rows, cols).map_err(|e| {
        if config.ui.vim {
            e.to_string()
        } else {
            format!(
                "Could not start the assistant. Check the CLI, project and permissions. Technical details: {e}"
            )
        }
    })
}

fn after_chat(action: Action, session: Option<&mut Session>, message: &mut String) {
    match action {
        Action::Live => {
            if let Some(session) = session {
                session.terminal.live();
            }
            message.clear();
        }
        Action::Notice(notice) => *message = notice,
        _ => {}
    }
}

/// Rows in Home's "Recent sessions" panel.
const HOME_SESSIONS: usize = 8;

/// Route inputs and outputs while continuing background poll under overlays/freeze.
pub(super) fn run(
    mut config: Config,
    mut versions: crate::clients::Versions,
    recovered: usize,
) -> Result<()> {
    let signal = Arc::new(AtomicBool::new(false));
    let mut registrations = Vec::new();
    for number in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        registrations.push(signal_hook::flag::register(number, Arc::clone(&signal))?);
    }
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A caught layout panic in the map must not tear the terminal down.
        if crate::features::communication_map::laying_out() {
            return;
        }
        HostTerminal::restore();
        previous_hook(info);
    }));
    // Owner of every design-workflow child process; separate from the PTY session.
    let mut jobs = agent_session::Jobs::default();
    let mut nav = Navigation::default();
    let result = (|| -> Result<()> {
        let _guard = HostTerminal::enter()?;
        let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        let mut session: Option<Session> = None;
        nav.vim = config.ui.vim;
        nav.editor = vim::Workspace::configured(
            config.ui.vim_window_prefix,
            config.ui.vim_escape_prefix,
            config.ui.vim_leader,
        );
        nav.menu_key = config.ui.menu_key;
        nav.help_key = config.ui.help_key;
        let mut selection = selection::Selection::default();
        let mut preview = Some(observation::Observation::new(
            &config.launch,
            versions[config.launch.provider.unwrap_or_default().index()]
                .as_deref()
                .unwrap_or("unavailable"),
            agent_session::state_directory().ok(),
        ));
        let mut theme = Theme::load();
        let mut quit_confirmation = false;
        // Hosts without focus reporting never send FocusLost; assume focused.
        let mut host_focused = true;
        let mut quitting = false;
        // Set when the host terminal closes; the session then gets a bounded
        // time to stop because nobody can see or answer Factory any more.
        let mut hung_up: Option<std::time::Instant> = None;
        let mut message = if recovered == 0 {
            String::new()
        } else {
            format!("Recovered {recovered} interrupted journal(s).")
        };
        // Home lists recent sessions; re-read the journals each time Home appears.
        // Transcripts can be many MB, so they are read off the UI thread.
        let mut home_listed = false;
        let mut recent_loader: Option<std::sync::mpsc::Receiver<Vec<agent_session::Recent>>> = None;
        loop {
            if session.is_some() {
                home_listed = false;
            } else if !home_listed {
                home_listed = true;
                let journals = crate::contracts::config::JournalConfig::from(&config);
                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                std::thread::spawn(move || {
                    let _ = sender.send(agent_session::recent(HOME_SESSIONS, &journals));
                });
                recent_loader = Some(receiver);
            }
            if let Some(recent) = recent_loader.as_ref().and_then(|r| r.try_recv().ok()) {
                recent_loader = None;
                nav.ux.recent = recent;
                let focus = nav.ux.startup_focus;
                if focus >= ux::SESSION_FOCUS && focus - ux::SESSION_FOCUS >= nav.ux.recent.len() {
                    nav.ux.startup_focus = match nav.ux.recent.len() {
                        0 => 0,
                        n => ux::SESSION_FOCUS + n - 1,
                    };
                }
            }
            nav.has_session = session.is_some();
            // shortcut: folders are comma-separated, so a path with a comma cannot be added.
            nav.project_path = std::iter::once(&config.launch.cwd)
                .chain(&config.launch.folders)
                .map(|f| f.to_string_lossy())
                .collect::<Vec<_>>()
                .join(", ");
            if nav.ux.setup.settings.is_some() && nav.ux.setup.settings_draft.is_none() {
                nav.ux.setup.settings_draft = Some(config.clone());
            }
            nav.process_active = session.as_ref().is_some_and(|s| s.state().active());
            nav.can_resume = session.as_ref().is_some_and(|s| s.resumable_id().is_some());
            nav.inspector.plain_language = true;
            nav.provider = config.launch.provider.unwrap_or_default();
            if nav.mode() == Mode::Insert
                && session
                    .as_ref()
                    .is_some_and(|session| !session.state().active())
            {
                nav.set_mode(Mode::Normal);
            }
            if (signal.load(Ordering::Relaxed) || hung_up.is_some()) && !quitting {
                quitting = true;
                if let Some(s) = session.as_mut() {
                    s.stop()?;
                }
            }
            if let Some(preview) = preview.as_mut() {
                preview.tick();
            }
            if let Some(s) = session.as_mut() {
                s.tick()?;
                // The user sees the agent when its terminal has focus in Factory.
                let watching = s.state().active()
                    && !nav.help
                    && !nav.workflow_visible
                    && nav.ux.menu.is_none()
                    && !nav.editor.map.active
                    && (nav.mode() == Mode::Insert
                        || (nav.vim
                            && nav.mode() == Mode::Normal
                            && nav.editor.focus == vim::Focus::Terminal));
                if watching && host_focused {
                    s.observation.mark_seen();
                }
                let alerts = s.observation.take_alerts();
                if let Some(alert) = alerts.last()
                    && !(watching && host_focused)
                    && let Some(delivery) = notify::Delivery::parse(&config.ui.notify)
                {
                    let (title, body) =
                        notify::message(s.observation.snapshot().provider.program(), alert);
                    if let Err(error) = notify::send(delivery, &title, &body) {
                        message = format!("Notification failed: {error}");
                    }
                }
                let area = terminal.size()?;
                let rect = ratatui::layout::Rect::new(0, 0, area.width, area.height);
                let (rows, cols) = if nav.vim {
                    nav.editor.pty_size(rect, nav.inspector.open)
                } else {
                    ui::dimensions_for(rect, nav.inspector.show_history(), true)
                };
                if let Err(error) = s.resize(rows, cols) {
                    message = error.to_string();
                }
            }
            for signal in workflow::pump(&mut nav, &mut jobs) {
                match signal {
                    workflow::Signal::Clipboard(text) => {
                        if let Err(error) = host_terminal::copy_text(&text) {
                            message = format!("Clipboard request failed: {error}");
                        }
                    }
                    workflow::Signal::Implement(text) => {
                        let live = nav.has_session && nav.process_active;
                        match session.as_mut() {
                            Some(s) if live => {
                                nav.close_workflow();
                                let after = nav.open_chat(None);
                                after_chat(after, Some(&mut *s), &mut message);
                                // Pasted, not submitted: the user reads it and presses Enter.
                                if let Err(error) = s.input(s.terminal.paste(&text)) {
                                    message = format!(
                                        "Could not paste the implementation prompt: {error}"
                                    );
                                } else {
                                    message = "Implementation prompt pasted into the assistant. Read it and press Enter to start.".into();
                                }
                            }
                            _ => {
                                if let Err(error) = host_terminal::copy_text(&text) {
                                    message = format!("Clipboard request failed: {error}");
                                }
                            }
                        }
                    }
                    workflow::Signal::Chat {
                        provider,
                        model,
                        cwd,
                        resume,
                    } => {
                        if session.as_ref().is_some_and(|s| s.state().active()) {
                            message = "Factory runs one agent terminal: end its session first, then open the job's chat.".into();
                            continue;
                        }
                        config.launch = config::LaunchParameters {
                            cwd,
                            provider: Some(provider),
                            model,
                            prompt: None,
                            resume: Some(resume),
                            ..config.launch.clone()
                        };
                        match start_session(
                            &config,
                            &versions,
                            terminal.size()?,
                            nav.inspector.show_history(),
                        ) {
                            Ok(started) => {
                                session = Some(started);
                                preview = None;
                                nav.has_session = true;
                                nav.close_workflow();
                                nav.set_mode(if config.ui.vim {
                                    Mode::Normal
                                } else {
                                    Mode::Insert
                                });
                                message = "The job's conversation continues here.".into();
                            }
                            Err(error) => message = error,
                        }
                    }
                    workflow::Signal::Notify(text) => {
                        // Status only: completion never moves focus.
                        if !nav.workflow_visible || !host_focused {
                            message = format!("Design workflow: {text}");
                        }
                        if !host_focused
                            && let Some(delivery) = notify::Delivery::parse(&config.ui.notify)
                            && let Err(error) =
                                notify::send(delivery, "Factory design workflow", &text)
                        {
                            message = format!("Notification failed: {error}");
                        }
                    }
                }
            }
            if quitting
                && (session.as_ref().is_none_or(|s| !s.state().active())
                    || hung_up.is_some_and(|since| since.elapsed() > Duration::from_secs(5)))
            {
                break;
            }
            if hung_up.is_some() {
                // Nothing to draw to or read from; keep stopping the session.
                std::thread::sleep(Duration::from_millis(16));
                continue;
            }
            let version = config.launch.provider.map(|p| &versions[p.index()]);
            let compatibility = match (config.launch.provider, version) {
                (Some(p), Some(Ok(v))) => format!("{v}: {}", p.compatibility(v)),
                (_, Some(Err(error))) => error.clone(),
                _ => format!(
                    "Select provider: {}",
                    Provider::ALL
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("{} {}", i + 1, p.short_name()))
                        .collect::<Vec<_>>()
                        .join(" / ")
                ),
            };
            if nav.vim
                && nav.mode() != Mode::Insert
                && nav
                    .editor
                    .terminal
                    .lines
                    .iter()
                    .all(|s| s.trim().is_empty())
                && let Some(s) = session.as_mut()
            {
                nav.editor.terminal.screen(
                    s.terminal.snapshot(),
                    s.terminal.size().0,
                    s.terminal.screen().cursor_position(),
                );
            }
            if !nav.editor.map.active
                || nav.editor.map.last_draw.elapsed() >= Duration::from_millis(50)
                || quit_confirmation
            {
                terminal.draw(|f| {
                    render::draw(
                        f,
                        render::Render {
                            config: &config,
                            session: session.as_ref(),
                            preview: preview.as_ref().map(|o| o.snapshot()),
                            nav: &mut nav,
                            selection: &mut selection,
                            theme: &theme,
                            message: &message,
                            compatibility: &compatibility,
                            quit_confirmation,
                            versions: &versions,
                        },
                    )
                })?;
            }
            // Buffered events first; only then wait on the terminal itself.
            match host_terminal::host_input(Duration::ZERO) {
                host_terminal::HostInput::HungUp => {
                    hung_up = Some(std::time::Instant::now());
                    continue;
                }
                _ if event::poll(Duration::ZERO)? => {}
                _ => match host_terminal::host_input(Duration::from_millis(16)) {
                    host_terminal::HostInput::HungUp => {
                        hung_up = Some(std::time::Instant::now());
                        continue;
                    }
                    // Resize arrives through crossterm's signal pipe, not the terminal.
                    _ if !event::poll(Duration::ZERO)? => continue,
                    _ => {}
                },
            }
            let mut event = event::read()?;
            match event {
                Event::FocusGained => {
                    host_focused = true;
                    continue;
                }
                Event::FocusLost => {
                    host_focused = false;
                    continue;
                }
                _ => {}
            }
            if let Event::Mouse(mouse) = event
                && mouse.kind == MouseEventKind::Up(MouseButton::Left)
                && !selection.dragged()
                && mouse.row == 0
                && !nav.workflow_visible
                && terminal.size()?.width >= 30
                && mouse.column >= terminal.size()?.width - 26
                && mouse.column < terminal.size()?.width - 14
                && nav.ux.menu.is_none()
                && !quit_confirmation
                && !nav.help
                && nav.ux.setup.form.is_none()
                && nav.ux.setup.settings.is_none()
            {
                selection.clear();
                event = Event::Key(shortcuts::event('m'));
            }
            if let Event::Mouse(mouse) = event
                && !selection.dragged()
                && !nav.copy_mode
                && mouse.kind == MouseEventKind::Up(MouseButton::Left)
                && nav.ux.menu.is_some()
                && nav.ux.setup.form.is_none()
                && nav.ux.setup.settings.is_none()
                && !nav.help
                && let Some(item) = ui::menu_item_at(
                    terminal.size()?,
                    mouse.column,
                    mouse.row,
                    nav.ux.menu_scroll,
                    &nav.ux.menu_query,
                )
            {
                nav.ux.menu = Some(item);
                selection.clear();
                event = Event::Key(crossterm::event::KeyEvent::new(
                    KeyCode::Enter,
                    KeyModifiers::NONE,
                ));
            }
            if !selection.dragged()
                && !nav.copy_mode
                && session.is_none()
                && nav.ux.menu.is_none()
                && nav.ux.setup.form.is_none()
                && nav.ux.setup.settings.is_none()
                && !nav.inspector.open
                && !nav.editor.map.active
                && !nav.help
                && !nav.workflow_visible
                && let Event::Mouse(mouse) = event
                && mouse.kind == MouseEventKind::Up(MouseButton::Left)
                && let Some(item) = ui::startup_item_at(
                    terminal.size()?,
                    mouse.column,
                    mouse.row,
                    nav.ux.startup_focus,
                    nav.ux.recent.len(),
                )
            {
                nav.ux.startup_focus = item;
                selection.clear();
                event = Event::Key(crossterm::event::KeyEvent::new(
                    KeyCode::Enter,
                    KeyModifiers::NONE,
                ));
            }
            if matches!(event, Event::Resize(_, _)) {
                selection.clear();
            }
            if session.is_none() && ui::startup_too_small(terminal.size()?) {
                if let Event::Key(key) = event
                    && key.kind == KeyEventKind::Press
                    && (key.code == KeyCode::Char('q')
                        || (key.modifiers.contains(KeyModifiers::CONTROL)
                            && key.code == KeyCode::Char('c')))
                {
                    break;
                }
                continue;
            }
            if quitting {
                continue;
            }
            if let Event::Mouse(mouse) = &event {
                // Workflow: a plain click selects/activates, the wheel scrolls,
                // and a drag still selects screen text for copying.
                if nav.workflow_visible
                    && nav.ux.menu.is_none()
                    && nav.ux.setup.form.is_none()
                    && nav.ux.setup.settings.is_none()
                    && !nav.help
                {
                    if let Some(workflow) = nav.workflow.as_mut() {
                        match mouse.kind {
                            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                                selection.clear();
                                workflow.wheel(
                                    mouse.column,
                                    mouse.row,
                                    mouse.kind == MouseEventKind::ScrollDown,
                                );
                            }
                            _ => {
                                if selection.mouse(*mouse) {
                                    workflow.click(mouse.column, mouse.row);
                                }
                            }
                        }
                    }
                    continue;
                }
                let mut mouse = *mouse;
                if !nav.help
                    && !selection.dragged()
                    && mouse.kind == MouseEventKind::Up(MouseButton::Left)
                    && (nav.ux.menu.is_some()
                        || (!config.ui.vim
                            && !nav.workflow_visible
                            && mouse.row == 0
                            && mouse.column >= terminal.size()?.width.saturating_sub(13)))
                {
                    selection.clear();
                    if nav.ux.menu.is_some() {
                        if let Some(item) = ui::menu_item_at(
                            terminal.size()?,
                            mouse.column,
                            mouse.row,
                            nav.ux.menu_scroll,
                            &nav.ux.menu_query,
                        ) {
                            nav.ux.menu = Some(item);
                        }
                    } else {
                        nav.open_menu();
                    }
                    continue;
                }
                if nav.ux.menu.is_some()
                    || nav.ux.setup.form.is_some()
                    || nav.ux.setup.settings.is_some()
                    || nav.help
                {
                    if matches!(
                        mouse.kind,
                        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
                    ) && nav.help
                    {
                        nav.ux.help_scroll = if mouse.kind == MouseEventKind::ScrollDown {
                            nav.ux.help_scroll.saturating_add(3).min(65535)
                        } else {
                            nav.ux.help_scroll.saturating_sub(3)
                        };
                    }
                    selection.mouse(mouse);
                    continue;
                }
                if selection.mouse(mouse) {
                    mouse.kind = MouseEventKind::Down(MouseButton::Left);
                } else if matches!(
                    mouse.kind,
                    MouseEventKind::Down(MouseButton::Left)
                        | MouseEventKind::Drag(MouseButton::Left)
                        | MouseEventKind::Up(MouseButton::Left)
                ) {
                    continue;
                }
                if nav.editor.map.active {
                    let after = match nav.editor.map.mouse(mouse) {
                        crate::contracts::MapAction::Recorded(agent) => nav.open_chat(Some(agent)),
                        crate::contracts::MapAction::MainChat => nav.open_chat(None),
                        crate::contracts::MapAction::None => Action::None,
                    };
                    after_chat(after, session.as_mut(), &mut message);
                    continue;
                }
                if nav.vim {
                    // TERMINAL is left only from the keyboard (Ctrl+n). The
                    // wheel scrolls the live assistant view; other mouse
                    // input is ignored so it cannot steal focus.
                    let position = ratatui::layout::Position::new(mouse.column, mouse.row);
                    // A full-screen assistant (Claude Code) has no local
                    // history: the wheel over it always goes to the program,
                    // switching to the live TERMINAL view if needed.
                    if nav.mode() != Mode::Insert
                        && nav.process_active
                        && nav.editor.in_terminal_region(position)
                        && matches!(
                            mouse.kind,
                            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                        )
                        && let Some(s) = session.as_mut()
                        && s.terminal.owns_wheel()
                    {
                        let after = nav.open_chat(None);
                        after_chat(after, Some(&mut *s), &mut message);
                    }
                    if nav.mode() == Mode::Insert && nav.editor.focus == vim::Focus::Terminal {
                        if let Some(s) = session.as_mut()
                            && nav.editor.in_terminal_region(position)
                            && matches!(
                                mouse.kind,
                                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                            )
                        {
                            let (column, row) = nav.editor.terminal_cell(position);
                            if let Some(bytes) = s.terminal.wheel(
                                mouse.kind == MouseEventKind::ScrollUp,
                                column,
                                row,
                            ) && let Err(error) = s.input(bytes)
                            {
                                message = error.to_string();
                            }
                        }
                        continue;
                    }
                    if nav.mode() == Mode::Insert
                        && let Some(s) = session.as_mut()
                    {
                        nav.editor.terminal.screen(
                            s.terminal.snapshot(),
                            s.terminal.size().0,
                            s.terminal.screen().cursor_position(),
                        );
                    }
                    vim::mouse(&mut nav, mouse);
                    continue;
                }
                if !quit_confirmation
                    && !nav.help
                    && nav.inspector.show_history()
                    && mouse.kind == MouseEventKind::Down(MouseButton::Left)
                {
                    let size = terminal.size()?;
                    let area = ui::panels_for(
                        ratatui::layout::Rect::new(0, 0, size.width, size.height),
                        true,
                        !config.ui.vim && session.is_some(),
                    )[4];
                    if area.contains(ratatui::layout::Position::new(mouse.column, mouse.row)) {
                        nav.set_mode(Mode::Inspect);
                        if let Some(tab) =
                            ui::inspector_tab_at(area, mouse.column, mouse.row, !config.ui.vim)
                        {
                            nav.inspector.reset_tab(tab);
                        }
                    }
                }
                if !quit_confirmation
                    && !nav.help
                    && nav.inspector.show_history()
                    && mouse.kind == MouseEventKind::Down(MouseButton::Left)
                {
                    let size = terminal.size()?;
                    let area = ui::panels_for(
                        ratatui::layout::Rect::new(0, 0, size.width, size.height),
                        true,
                        !config.ui.vim && session.is_some(),
                    )[4];
                    if area.contains(ratatui::layout::Position::new(mouse.column, mouse.row))
                        && !nav.inspector.detail_rect.is_some_and(|rect| {
                            rect.contains(ratatui::layout::Position::new(mouse.column, mouse.row))
                        })
                        && let Some((_, index)) = nav
                            .inspector
                            .event_rows
                            .iter()
                            .find(|(row, _)| *row == mouse.row)
                    {
                        nav.inspector.selected = *index;
                        nav.inspector.selected_event = None;
                        nav.inspector.open_selected();
                        nav.set_mode(if nav.inspector.main_agent.is_some() {
                            Mode::Normal
                        } else {
                            Mode::Inspect
                        });
                    }
                }
                if !quit_confirmation
                    && !nav.help
                    && matches!(
                        mouse.kind,
                        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
                    )
                {
                    let size = terminal.size()?;
                    let areas = ui::panels_for(
                        ratatui::layout::Rect::new(0, 0, size.width, size.height),
                        nav.inspector.show_history(),
                        !config.ui.vim && session.is_some(),
                    );
                    let position = ratatui::layout::Position::new(mouse.column, mouse.row);
                    let down = mouse.kind == MouseEventKind::ScrollDown;
                    if nav.inspector.open && areas[4].contains(position) {
                        nav.set_mode(Mode::Inspect);
                        if nav
                            .inspector
                            .detail_rect
                            .is_some_and(|area| area.contains(position))
                        {
                            nav.inspector.data_scroll = if down {
                                nav.inspector
                                    .data_scroll
                                    .saturating_add(3)
                                    .min(nav.inspector.max_data_scroll)
                            } else {
                                nav.inspector.data_scroll.saturating_sub(3)
                            };
                        } else {
                            nav.inspector.wheel(down);
                        }
                    } else if areas[1].contains(position)
                        && let Some(s) = session.as_mut()
                    {
                        if nav.inspector.main_agent.is_some() {
                            nav.inspector.main_scroll = if down {
                                nav.inspector
                                    .main_scroll
                                    .saturating_add(3)
                                    .min(nav.inspector.max_main_scroll)
                            } else {
                                nav.inspector.main_scroll.saturating_sub(3)
                            };
                        } else {
                            let inner = ratatui::widgets::Block::bordered().inner(areas[1]);
                            let column = position.x.saturating_sub(inner.x);
                            let row = position.y.saturating_sub(inner.y);
                            if let Some(bytes) = s.terminal.wheel(!down, column, row) {
                                // A full-screen assistant scrolls its own chat.
                                if let Err(error) = s.input(bytes) {
                                    message = error.to_string();
                                }
                            } else if !config.ui.vim {
                                nav.set_mode(if s.terminal.screen().scrollback() == 0 {
                                    Mode::Insert
                                } else {
                                    Mode::Scrollback
                                });
                            }
                        }
                    }
                }
                continue;
            }
            if let Event::Paste(text) = &event {
                if nav.help {
                    if let Some(query) = nav.ux.help_state.search.as_mut() {
                        query.extend(text.chars().filter(|ch| !ch.is_control()).take(256));
                    }
                    continue;
                }
                if nav.ux.setup.form.is_some() {
                    if !nav.copy_mode
                        && !selection.frozen()
                        && !quit_confirmation
                        && (!nav.vim || nav.ux.setup.insert)
                    {
                        nav.ux.setup.insert_path(text);
                    }
                    continue;
                }
                if nav.ux.setup.settings.is_some() {
                    continue;
                }
                if nav.ux.menu.is_some()
                    && nav.ux.setup.form.is_none()
                    && nav.ux.setup.settings.is_none()
                {
                    if nav.ux.menu_search {
                        nav.ux
                            .menu_query
                            .extend(text.chars().filter(|ch| !ch.is_control()).take(256));
                        nav.ux.menu = Some(
                            ux::menu_matches(&nav.ux.menu_query)
                                .first()
                                .copied()
                                .unwrap_or(0),
                        );
                    }
                    continue;
                }
                if nav.workflow_visible {
                    // Bracketed paste is text only; it never triggers workflow actions.
                    if let Some(workflow) = nav.workflow.as_mut() {
                        workflow.paste(text);
                    }
                    continue;
                }
                if nav.editor.map.active {
                    nav.editor.map.paste(text);
                    continue;
                }
                if nav.vim {
                    nav.editor.cancel_prefix();
                    if nav.editor.edit_paste(text) {
                        continue;
                    }
                }
                if !nav.copy_mode
                    && !selection.frozen()
                    && nav.mode() == Mode::Insert
                    && (nav.inspector.main_agent.is_none()
                        || (nav.vim && nav.editor.focus == vim::Focus::Terminal))
                    && !quit_confirmation
                    && !nav.help
                    && nav.ux.menu.is_none()
                    && nav.ux.setup.form.is_none()
                    && nav.ux.setup.settings.is_none()
                    && let Some(s) = session.as_ref()
                {
                    match s.input(s.terminal.paste(text)) {
                        Ok(()) => nav.literal = false,
                        Err(error) => message = error.to_string(),
                    }
                }
                continue;
            }
            let Event::Key(key) = event else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if selection.frozen() && !selection.dragged() {
                selection.clear();
            }
            if selection.active() {
                if shortcuts::matches(key, nav.help_key) {
                    selection.clear();
                    nav.open_help();
                    continue;
                }
                if shortcuts::matches(key, 'y') {
                    selection.clear();
                } else if selection.event(&Event::Key(key)) {
                    continue;
                }
            }
            if quit_confirmation {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Tab
                    | KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::BackTab
                    | KeyCode::Char('h' | 'l') => nav.ux.confirm_end = !nav.ux.confirm_end,
                    KeyCode::Char('y') if !nav.vim => {
                        quitting = !nav.ux.stop_only;
                        quit_confirmation = false;
                        if let Some(session) = session.as_mut() {
                            session.stop()?;
                        }
                    }
                    KeyCode::Enter if nav.ux.confirm_end => {
                        quitting = !nav.ux.stop_only;
                        quit_confirmation = false;
                        if let Some(session) = session.as_mut() {
                            session.stop()?;
                        }
                    }
                    KeyCode::Char('d')
                        if !nav.ux.stop_only
                            && session.as_ref().is_some_and(|s| s.state().active()) =>
                    {
                        quitting = true;
                        quit_confirmation = false;
                        if let Some(running) = session.take() {
                            running.detach();
                        }
                        nav.has_session = false;
                    }
                    KeyCode::Enter | KeyCode::Char('n') | KeyCode::Esc => quit_confirmation = false,
                    _ => {}
                }
                continue;
            }
            if nav.vim
                && nav.editor.needs_terminal_snapshot(&nav)
                && let Some(s) = session.as_mut()
            {
                nav.editor.terminal.screen(
                    s.terminal.snapshot(),
                    s.terminal.size().0,
                    s.terminal.screen().cursor_position(),
                );
            }
            let rows = if nav.vim {
                nav.editor.active_rows()
            } else {
                session.as_ref().map(|s| s.terminal.size().0).unwrap_or(24)
            };
            let act = match nav.key(key, rows) {
                Action::ResumeRecent(index) if session.is_none() => {
                    match nav.ux.recent.get(index) {
                        Some(recent) if recent.running => {
                            let area = terminal.size()?;
                            let (rows, cols) = ui::dimensions_for(
                                ratatui::layout::Rect::new(0, 0, area.width, area.height),
                                nav.inspector.show_history(),
                                true,
                            );
                            let launch = Config::from(recent.config.clone()).launch;
                            let version = versions[launch.provider.unwrap_or_default().index()]
                                .as_deref()
                                .unwrap_or("unavailable")
                                .to_owned();
                            match Session::attach(recent, &version, rows, cols) {
                                Ok(attached) => {
                                    config.launch = launch;
                                    session = Some(attached);
                                    preview = None;
                                    message.clear();
                                    Action::Open
                                }
                                Err(error) => {
                                    message = format!("Could not attach: {error}");
                                    Action::None
                                }
                            }
                        }
                        Some(recent) => match recent.resume_id() {
                            Some(id) => {
                                let launch = Config::from(recent.config.clone()).launch;
                                config.launch = config::LaunchParameters {
                                    prompt: None,
                                    resume: Some(id.to_owned()),
                                    ..launch
                                };
                                preview = Some(observation::Observation::new(
                                    &config.launch,
                                    versions[config.launch.provider.unwrap_or_default().index()]
                                        .as_deref()
                                        .unwrap_or("unavailable"),
                                    agent_session::state_directory().ok(),
                                ));
                                Action::Open
                            }
                            None => {
                                message =
                                    "No conversation ID was recorded for this session.".into();
                                Action::None
                            }
                        },
                        None => Action::None,
                    }
                }
                Action::Restart => match session.as_ref() {
                    Some(ended) if !ended.state().active() => {
                        config.launch.prompt = None;
                        config.launch.resume = ended.resumable_id();
                        session = None;
                        nav.has_session = false;
                        Action::Open
                    }
                    _ => Action::None,
                },
                act => act,
            };
            let cycle_back = matches!(act, Action::CycleSettingBack(_));
            match act {
                // Handled before the match; a session is open otherwise.
                Action::None | Action::ResumeRecent(_) | Action::Restart => {}
                Action::Keys(keys) => {
                    if nav.mode() == Mode::Insert
                        && (!nav.vim || nav.editor.focus == vim::Focus::Terminal)
                        && !nav.editor.map.active
                        && let Some(s) = session.as_ref()
                    {
                        s.input(
                            keys.into_iter()
                                .filter_map(|key| s.terminal.key(key))
                                .flatten()
                                .collect(),
                        )?;
                    }
                }
                Action::Bytes(bytes) => {
                    if (nav.inspector.main_agent.is_none()
                        || (nav.vim && nav.editor.focus == vim::Focus::Terminal))
                        && nav.mode() == Mode::Insert
                        && let Some(s) = session.as_ref()
                    {
                        s.input(bytes)?;
                    }
                }
                Action::Paste(text) => {
                    if nav.editor.focus == vim::Focus::Terminal
                        && let Some(s) = session.as_ref()
                    {
                        s.input(s.terminal.paste(&text))?;
                    }
                }
                Action::Clipboard(text) => {
                    host_terminal::copy_text(&text)?;
                    message = "Clipboard request sent to the terminal.".into();
                }
                Action::Notice(text) => message = text,
                Action::OpenWorkflow => {
                    let project = config.launch.cwd.clone();
                    let same = nav.workflow.as_ref().is_some_and(|w| {
                        project.canonicalize().ok().as_deref() == Some(w.project())
                    });
                    if !same {
                        if nav.workflow.as_ref().is_some_and(|w| w.active_jobs()) {
                            message = "The previous project's workflow still has active jobs; it stays open.".into();
                        } else {
                            match agent_session::state_directory() {
                                Ok(state) => {
                                    // The workflow's jobs run with its team, never this session's model.
                                    let workflow = Provider::default().program();
                                    nav.workflow = Some(
                                        crate::features::design_workflow::DesignWorkflow::open(
                                            state,
                                            project,
                                            workflow.into(),
                                        ),
                                    );
                                }
                                Err(error) => {
                                    message = format!("Design workflow unavailable: {error}");
                                    continue;
                                }
                            }
                        }
                    }
                    if let Some(workflow) = nav.workflow.as_mut() {
                        workflow.show_start();
                        nav.show_workflow();
                    }
                }
                Action::ToggleCopy => {
                    selection.clear();
                }
                Action::Forward(key) => {
                    if nav.inspector.main_agent.is_some()
                        && !(nav.vim && nav.editor.focus == vim::Focus::Terminal)
                    {
                        nav.set_mode(Mode::Normal);
                        message = "Recorded activity is read-only. Return to the main assistant through the menu.".into();
                        continue;
                    }
                    if let Some(s) = session.as_mut() {
                        // Typing after a wheel scroll returns to the live view.
                        s.terminal.live();
                    }
                    if let Some(s) = session.as_ref()
                        && let Some(bytes) = s.terminal.key(key)
                        && let Err(error) = s.input(bytes)
                    {
                        message = error.to_string();
                    }
                }
                Action::Quit => {
                    if nav.vim && nav.editor.notice.starts_with("q!") {
                        message = nav.editor.notice.clone();
                    }
                    if session.as_ref().is_some_and(|s| s.state().active()) || jobs.active() > 0 {
                        nav.ux.stop_only = false;
                        nav.ux.confirm_end = false;
                        quit_confirmation = true;
                        while event::poll(Duration::ZERO)? {
                            let _ = event::read()?;
                        }
                    } else {
                        break;
                    }
                }
                Action::Interrupt => {
                    if let Some(session) = session.as_ref()
                        && session.state().active()
                    {
                        session.input(vec![3])?;
                        message =
                            "Interrupt sent to the assistant. The process may continue running."
                                .into();
                        nav.return_to_assistant();
                    }
                }
                Action::Stop => {
                    if session
                        .as_ref()
                        .is_some_and(|session| session.state().active())
                    {
                        nav.ux.stop_only = true;
                        nav.ux.confirm_end = false;
                        quit_confirmation = true;
                        while event::poll(Duration::ZERO)? {
                            let _ = event::read()?;
                        }
                    }
                }
                Action::RefreshProviders => {
                    home_listed = false;
                    versions = Provider::ALL
                        .map(|provider| provider.version().map_err(|error| error.to_string()));
                    message = "CLI check complete. This does not verify authentication.".into();
                }
                Action::ChangeProject(path) => {
                    if path.is_empty() {
                        nav.ux.setup.form_error = Some("Enter a project directory.".into());
                        continue;
                    }
                    if session.is_some() {
                        message =
                            "To change the project, end the current session and select New session.".into();
                    } else {
                        // The project first, then extra folders; all relative to the current project.
                        let folders: crate::Result<Vec<_>> = path
                            .split(',')
                            .map(str::trim)
                            .filter(|folder| !folder.is_empty())
                            .map(|folder| {
                                crate::features::session_setup::project_directory(
                                    &config.launch.cwd,
                                    folder,
                                )
                            })
                            .collect();
                        match folders {
                            Ok(mut folders) if !folders.is_empty() => {
                                config.launch.cwd = folders.remove(0);
                                config.launch.folders = folders;
                                preview = Some(observation::Observation::new(
                                    &config.launch,
                                    versions[config.launch.provider.unwrap_or_default().index()]
                                        .as_deref()
                                        .unwrap_or("unavailable"),
                                    agent_session::state_directory().ok(),
                                ));
                                nav.close_form();
                                message = "Project changed.".into();
                            }
                            _ => {
                                nav.ux.setup.form_error = Some(
                                    "Could not open the directory. Enter an existing path.".into(),
                                );
                            }
                        }
                    }
                }
                Action::CycleSetting(field) | Action::CycleSettingBack(field) => {
                    let forward = !cycle_back;
                    if field < crate::clients::setting_count() && session.is_some() {
                        message="Permissions are fixed for the current session. Select New session first.".into();
                    } else if nav.ux.setup.settings.is_some() {
                        let draft = nav
                            .ux
                            .setup
                            .settings_draft
                            .get_or_insert_with(|| config.clone());
                        crate::features::session_setup::cycle_setting(draft, field, forward);
                    }
                }
                Action::CycleLaunch(field, forward) => {
                    if session.is_none() {
                        crate::features::session_setup::cycle_setting(&mut config, field, forward);
                    }
                }
                Action::Recorded(agent) => {
                    let after = nav.open_chat(Some(agent));
                    after_chat(after, session.as_mut(), &mut message);
                }
                Action::MainChat => {
                    let after = nav.open_chat(None);
                    after_chat(after, session.as_mut(), &mut message);
                }
                Action::ApplySettings => {
                    if let Some(mut draft) = nav.ux.setup.settings_draft.take() {
                        if session.is_some() {
                            draft.launch.settings = config.launch.settings.clone();
                        }
                        config = draft;
                        nav.vim = config.ui.vim;
                    }
                    nav.close_form();
                    nav.literal = false;
                    message = "Settings applied.".into();
                }
                Action::ResumeSession => {
                    if let Some(current) = session.as_ref() {
                        if !current.state().active() {
                            let id = current.resumable_id();
                            if let Some(id) = id {
                                config.launch.resume = Some(id);
                                session = None;
                                nav.has_session = false;
                                nav.set_mode(Mode::Overview);
                                message =
                                    "Conversation resume is ready. Enter starts a new process."
                                        .into();
                            } else {
                                message = "No supported conversation ID is available.".into();
                            }
                        } else {
                            message = "End the current session first.".into();
                        }
                    }
                }
                Action::ReloadTheme => {
                    theme = Theme::load();
                    message.clear();
                }
                Action::Select(provider) if session.is_none() => {
                    if config.launch.provider == Some(provider) {
                        continue;
                    }
                    config.launch.provider = Some(provider);
                    preview = Some(observation::Observation::new(
                        &config.launch,
                        versions[provider.index()]
                            .as_deref()
                            .unwrap_or("unavailable"),
                        agent_session::state_directory().ok(),
                    ));
                    message.clear();
                }
                Action::New if session.as_ref().is_none_or(|s| !s.state().active()) => {
                    session = None;
                    preview = Some(observation::Observation::new(
                        &config.launch,
                        versions[config.launch.provider.unwrap_or_default().index()]
                            .as_deref()
                            .unwrap_or("unavailable"),
                        agent_session::state_directory().ok(),
                    ));
                    nav.set_mode(Mode::Overview);
                    nav.inspector = input::Inspector::default();
                    nav.editor = vim::Workspace::configured(
                        config.ui.vim_window_prefix,
                        config.ui.vim_escape_prefix,
                        config.ui.vim_leader,
                    );
                    config.launch.resume = None;
                    message = if config.ui.vim {
                        "New session ready. [Enter] starts a new process."
                    } else {
                        "New session ready. Enter starts a new process."
                    }
                    .into();
                }
                Action::Open => {
                    if session.is_none() && config.launch.provider.is_some() {
                        match start_session(
                            &config,
                            &versions,
                            terminal.size()?,
                            nav.inspector.show_history(),
                        ) {
                            Ok(s) => {
                                session = Some(s);
                                preview = None;
                                message.clear();
                            }
                            Err(error) => message = error,
                        }
                    }
                    if session.is_some() {
                        if config.ui.vim {
                            nav.editor.terminal.lines.clear();
                        }
                        nav.set_mode(if config.ui.vim {
                            Mode::Normal
                        } else {
                            Mode::Insert
                        });
                    }
                }
                Action::Scroll(delta) => {
                    if let Some(s) = session.as_mut() {
                        s.terminal.scroll(delta);
                    }
                }
                Action::Live => {
                    if let Some(s) = session.as_mut() {
                        s.terminal.live();
                        message.clear();
                    } else {
                        nav.set_mode(Mode::Normal);
                        nav.literal = false;
                        message = "Start an agent from Providers with [Enter].".into();
                    }
                }
                Action::Select(_) => {
                    message =
                        "Session provider is fixed. [s] stop, then [n] for a new session.".into();
                }
                Action::New => {
                    message = "End the current session first.".into();
                }
            }
        }
        Ok(())
    })();
    // Exit accounts for every owned workflow job, separately from the PTY session.
    for event in jobs.shutdown(Duration::from_secs(3)) {
        if let Some(workflow) = nav.workflow.as_mut() {
            workflow.on_event(event);
        }
    }
    for registration in registrations {
        signal_hook::low_level::unregister(registration);
    }
    result
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    #[test]
    fn claude_journal_identity_and_hook_context_match_launch_and_resume() {
        let mut config =
            Config::parse(["--cwd", "/tmp", "--provider", "claude"].map(Into::into)).unwrap();
        let id = "b53999e4-613a-46f9-8b14-193f5a1b4d16";
        assert_eq!(
            observation_conversation(Provider::Claude, None, id).as_deref(),
            Some(id)
        );
        let args = Provider::Claude.argv(&config.launch, id);
        assert!(args.windows(2).any(|w| w == ["--session-id", id]));
        config.launch.resume = Some("previous-conversation".into());
        let journal_config = crate::contracts::config::JournalConfig::from(&config);
        let restored = Config::from(journal_config);
        let expected =
            observation_conversation(Provider::Claude, restored.launch.resume.as_deref(), id)
                .unwrap();
        let args = Provider::Claude.argv(&restored.launch, id);
        assert!(
            args.windows(2)
                .any(|w| w == ["--resume", expected.as_str()])
        );
        assert!(!args.iter().any(|a| a == "--session-id"));
        assert_eq!(
            observation_conversation(Provider::Codex, Some("codex-conversation"), id),
            None
        );
    }
}
