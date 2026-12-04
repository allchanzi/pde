/// Folder browser for the Path field: lists subfolders of `dir`, searchable with [/].
#[derive(Debug, Clone, Default)]
struct PathPickerState {
    dir: std::path::PathBuf,
    entries: Vec<String>,
    selected: usize,
    search: PickerSearch,
}

impl PathPickerState {
    /// Opens at the nearest existing parent of `path`, with `path` itself highlighted.
    fn open(path: &str) -> Self {
        let path = Path::new(path.trim());
        let mut dir = path.parent().unwrap_or(path).to_path_buf();
        while !dir.is_dir() {
            if !dir.pop() {
                dir = env::var("HOME").unwrap_or_else(|_| "/".into()).into();
                break;
            }
        }
        let mut picker = Self { dir, ..Self::default() };
        picker.load(path.file_name().and_then(|name| name.to_str()));
        picker
    }

    fn load(&mut self, highlight: Option<&str>) {
        self.entries = std::fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| entry.path().is_dir())
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
        self.entries.sort_by_key(|name| (name.starts_with('.'), name.to_lowercase()));
        self.selected = highlight
            .and_then(|name| self.entries.iter().position(|entry| entry == name))
            .unwrap_or(0);
        self.search = PickerSearch::default();
    }

    fn enter(&mut self) {
        if let Some(name) = self.entries.get(self.selected).cloned() {
            self.dir.push(name);
            self.load(None);
        }
    }

    fn up(&mut self) {
        let child = self.dir.file_name().and_then(|name| name.to_str()).map(String::from);
        if self.dir.pop() {
            self.load(child.as_deref());
        }
    }
}

impl CreateProjectState {
    fn open_path_picker(&mut self) -> Effect {
        self.path_picker = Some(Box::new(PathPickerState::open(&self.path)));
        Effect::None
    }

    fn handle_path_picker_key(&mut self, key: KeyCode) -> Effect {
        let Some(picker) = &mut self.path_picker else {
            return Effect::None;
        };
        if picker.search.handle_key(key, &mut picker.selected, &picker.entries) {
            return Effect::None;
        }
        let chosen = match key {
            KeyCode::Char('?') => return Effect::ToggleHelp,
            KeyCode::Esc => None,
            KeyCode::Char('j') | KeyCode::Down => {
                picker.selected = (picker.selected + 1).min(picker.entries.len().saturating_sub(1));
                return Effect::None;
            }
            KeyCode::Char('k') | KeyCode::Up => {
                picker.selected = picker.selected.saturating_sub(1);
                return Effect::None;
            }
            KeyCode::Char('l') | KeyCode::Right => {
                picker.enter();
                return Effect::None;
            }
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
                picker.up();
                return Effect::None;
            }
            KeyCode::Enter => Some(match picker.entries.get(picker.selected) {
                Some(name) => picker.dir.join(name),
                None => picker.dir.clone(),
            }),
            KeyCode::Char('.') => Some(picker.dir.clone()),
            _ => return Effect::None,
        };
        if let Some(path) = chosen {
            self.path = path.display().to_string();
        }
        self.path_picker = None;
        Effect::None
    }
}

fn render_path_picker(
    frame: &mut ratatui::Frame<'_>,
    area: Rect,
    picker: &PathPickerState,
    state: &CreateProjectState,
    theme: &UiTheme,
    cursor_enabled: bool,
) {
    let popup = centered_rect(84, 80, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Choose project folder ")
        .border_style(theme.focused_border());
    let [info, list, search, shortcuts] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(2),
    ])
    .areas(block.inner(popup));
    frame.render_widget(block, popup);
    frame.render_widget(
        Paragraph::new(Span::styled(picker.dir.display().to_string(), theme.title())),
        info,
    );
    if picker.entries.is_empty() {
        frame.render_widget(Paragraph::new(Span::styled("(no subfolders)", theme.muted())), list);
    } else {
        let items = picker.entries.iter().map(|name| ListItem::new(format!("{name}/")));
        frame.render_stateful_widget(
            List::new(items).highlight_style(theme.selected()).highlight_symbol("> "),
            list,
            &mut ListState::default().with_selected(Some(picker.selected)),
        );
    }
    picker.search.render(frame, search, theme.help_title(), cursor_enabled);
    frame.render_widget(
        Paragraph::new(theme.shortcut_line(state.footer_help())).wrap(Wrap { trim: true }),
        shortcuts,
    );
}
