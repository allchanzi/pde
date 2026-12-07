use std::{env, path::Path};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    layout::{Constraint, Direction, Layout, Position, Rect},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};

use workspace_core::create_project::{
    CreateProjectSpec, LayoutPane, LayoutPreset, LayoutRow, LayoutTab, ai_command,
    available_multiplexers, command_available, command_tab, default_capabilities_enabled,
    default_path, editor_tab, full_development_available, full_development_layout, ide_tab,
    load_layout, load_project, monitor_tab, percentages, program_name,
};

use crate::ui::tui::{
    app::Effect,
    shared::{
        finder::{BranchCache, Finder, FinderStep, complete, complete_folder, expand_home},
        selection::PickerSearch,
        ui::theme::UiTheme,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Path,
    BaseBranch,
    Multiplexer,
    Capabilities,
    Layout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfirmState {
    Editing,
    ConfirmCreate,
    ConfirmDiscard,
}

/// The user-editable values, compared with the opening state to detect unsaved work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FormDraft {
    name: String,
    path: String,
    base_branch: String,
    selected_multiplexer: usize,
    enable_rtui: bool,
    enable_pantsui: bool,
    layout: Vec<LayoutTab>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutEditMode {
    Navigate,
    EditCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapabilityChoice {
    Rtui,
    Pantsui,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewPaneChoice {
    EmptyPane,
    FullDevelopment,
    EditorTab,
    IdeTab,
    GitTab,
    DockerTab,
    RtuiTab,
    PantsuiTab,
    K9sTab,
    MonitorTab,
}

#[derive(Debug, Clone, Default)]
struct NewPanePickerState {
    selected: usize,
    search: PickerSearch,
}

const NEW_PANE_CHOICES: [NewPaneChoice; 10] = [
    NewPaneChoice::EmptyPane,
    NewPaneChoice::FullDevelopment,
    NewPaneChoice::EditorTab,
    NewPaneChoice::IdeTab,
    NewPaneChoice::GitTab,
    NewPaneChoice::DockerTab,
    NewPaneChoice::RtuiTab,
    NewPaneChoice::PantsuiTab,
    NewPaneChoice::K9sTab,
    NewPaneChoice::MonitorTab,
];

#[derive(Debug)]
pub struct CreateProjectState {
    edit_slug: Option<String>,
    extra_capabilities: Vec<String>,
    field: Field,
    name: String,
    path: String,
    base_branch: String,
    multiplexers: Vec<String>,
    selected_multiplexer: usize,
    available_rtui: bool,
    available_pantsui: bool,
    available_full_development: bool,
    enable_rtui: bool,
    enable_pantsui: bool,
    selected_capability: CapabilityChoice,
    layout: Vec<LayoutTab>,
    selected_tab: usize,
    selected_row: usize,
    selected_pane: usize,
    pending_n: bool,
    pending_delete: bool,
    new_pane_picker: Option<NewPanePickerState>,
    finder: Option<Box<Finder>>,
    /// Editing a project whose layout file pde cannot read; saving keeps it unless changed.
    layout_unknown: bool,
    /// Ghost completion of the Path or Base branch field, accepted with [→].
    suggestion: Option<String>,
    branches: BranchCache,
    layout_mode: LayoutEditMode,
    confirm: ConfirmState,
    baseline: FormDraft,
}

include!("interaction.rs");
include!("help.rs");
include!("actions.rs");
include!("navigation.rs");
include!("presets.rs");
include!("ui.rs");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_search_works_in_create_and_edit_without_firing_shortcut_letters() {
        for edit_slug in [None, Some("existing-project".to_string())] {
            let mut state = CreateProjectState::new();
            state.edit_slug = edit_slug;
            state.available_full_development = true;
            state.field = Field::Layout;
            let original = state.layout.clone();
            let press = |state: &mut CreateProjectState, code| {
                state
                    .handle_key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE))
                    .unwrap()
            };
            press(&mut state, KeyCode::Char('o'));
            press(&mut state, KeyCode::Char('/'));
            assert_eq!(state.status_label(), "SEARCH");
            for character in "full-development".chars() {
                assert_eq!(press(&mut state, KeyCode::Char(character)), Effect::None);
                assert_eq!(state.layout, original);
                assert!(state.new_pane_picker.is_some());
            }
            assert_eq!(press(&mut state, KeyCode::Enter), Effect::None);
            assert_eq!(state.status_label(), "NORMAL");
            assert_eq!(state.layout, original);
            let index = state.new_pane_picker.as_ref().unwrap().selected;
            assert_eq!(
                state.available_presets()[index],
                NewPaneChoice::FullDevelopment
            );
            press(&mut state, KeyCode::Enter);
            assert!(state.new_pane_picker.is_none());
            assert_eq!(state.layout, full_development_layout());
        }
    }

    #[test]
    fn preset_search_esc_closes_the_picker_and_descriptions_are_searchable() {
        let mut state = CreateProjectState::new();
        state.available_full_development = true;
        state.field = Field::Layout;
        state.open_new_pane_picker();
        for character in "/jq? /".chars() {
            assert_eq!(
                state.handle_new_pane_picker_key(KeyCode::Char(character)),
                Effect::None
            );
        }
        assert_eq!(
            state.new_pane_picker.as_ref().unwrap().search.input(),
            Some("jq? /")
        );
        assert_eq!(state.handle_new_pane_picker_key(KeyCode::Esc), Effect::None);
        assert!(
            state.new_pane_picker.is_none(),
            "one Esc closes, even while typing"
        );
        state.open_new_pane_picker();
        for character in "/tabs by role".chars() {
            state.handle_new_pane_picker_key(KeyCode::Char(character));
        }
        state.handle_new_pane_picker_key(KeyCode::Enter);
        let index = state.new_pane_picker.as_ref().unwrap().selected;
        assert_eq!(
            state.available_presets()[index],
            NewPaneChoice::FullDevelopment
        );
        state.handle_new_pane_picker_key(KeyCode::Esc);
        assert!(state.new_pane_picker.is_none());
        assert_eq!(state.field, Field::Layout);
        assert_eq!(state.layout.len(), 1);
    }

    #[test]
    fn preset_picker_scrolls_to_search_results_and_displays_no_match_feedback() {
        let mut state = CreateProjectState::new();
        state.field = Field::Layout;
        state.available_pantsui = true;
        state.open_new_pane_picker();
        for character in "/pants".chars() {
            state.handle_new_pane_picker_key(KeyCode::Char(character));
        }
        state.handle_new_pane_picker_key(KeyCode::Enter);
        let theme = UiTheme::load(Path::new("/nonexistent-theme"));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 16)).unwrap();
        terminal
            .draw(|frame| {
                render(frame, frame.area(), &state, &theme, true, "");
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("PantsUI tab"), "{text}");
        assert!(text.contains("/pants"), "{text}");
        assert!(text.contains("[/] search"), "{text}");
        let selected = state.new_pane_picker.as_ref().unwrap().selected;
        for character in "/missing-preset".chars() {
            state.handle_new_pane_picker_key(KeyCode::Char(character));
        }
        state.handle_new_pane_picker_key(KeyCode::Enter);
        terminal
            .draw(|frame| {
                render(frame, frame.area(), &state, &theme, true, "");
            })
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("No match for \"missing-preset\""), "{text}");
        assert_eq!(state.new_pane_picker.as_ref().unwrap().selected, selected);
    }

    #[test]
    fn path_and_branch_fields_suggest_and_open_the_finder() {
        let root = env::temp_dir().join(format!("pde-form-finder-{}", std::process::id()));
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        let mut state = CreateProjectState::new();
        let press = |state: &mut CreateProjectState, code| {
            state
                .handle_key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE))
                .unwrap()
        };
        let ctrl_f = KeyEvent::new(KeyCode::Char('f'), crossterm::event::KeyModifiers::CONTROL);
        state.field = Field::Path;
        state.path = format!("{}/al", root.display());
        press(&mut state, KeyCode::Char('p'));
        assert_eq!(state.suggestion, Some(format!("{}/alpha", root.display())));
        press(&mut state, KeyCode::Right);
        assert_eq!(state.path, format!("{}/alpha", root.display()));
        assert_eq!(state.suggestion, None);
        state.handle_key(ctrl_f).unwrap();
        assert_eq!(state.status_label(), "NORMAL");
        press(&mut state, KeyCode::Enter);
        assert!(state.finder.is_none());
        assert_eq!(state.path, format!("{}/alpha", root.display()));
        press(&mut state, KeyCode::Tab);
        assert_eq!(state.field, Field::BaseBranch);
        state.handle_key(ctrl_f).unwrap();
        assert!(
            state.finder.is_some(),
            "branch finder opens even outside a repository"
        );
        press(&mut state, KeyCode::Enter);
        assert!(state.finder.is_none());
        assert_eq!(
            state.base_branch, "main",
            "an empty branch list keeps the value"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn editing_requires_an_existing_folder_and_warns_about_an_unreadable_layout() {
        let mut state = CreateProjectState::new();
        state.edit_slug = Some("project".into());
        state.name = "Project".into();
        state.multiplexers = vec!["zellij".into()];
        state.path = "/nonexistent/pde-project".into();
        assert_eq!(
            state.request_confirmation(),
            Effect::Message("Project folder does not exist: /nonexistent/pde-project".into())
        );
        assert_eq!(state.confirm, ConfirmState::Editing);
        state.path = env::temp_dir().display().to_string();
        state.request_confirmation();
        assert_eq!(state.confirm, ConfirmState::ConfirmCreate);
        let theme = UiTheme::load(Path::new("/nonexistent-theme"));
        let text = |state: &CreateProjectState| {
            state
                .lines(&theme)
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(
            text(&state).contains("Layout · 1 tab"),
            "edit shows the layout too"
        );
        assert!(!text(&state).contains("could not be read"));
        state.layout_unknown = true;
        assert!(text(&state).contains("could not be read"));
    }

    #[test]
    fn layout_overview_names_each_tab_and_its_programs() {
        let summaries: Vec<_> = full_development_layout()
            .iter()
            .chain([&monitor_tab()])
            .map(tab_summary)
            .collect();
        assert_eq!(
            summaries,
            [
                "shell",
                "nvim │ codex / shell",
                "gtui │ lazygit",
                "factory",
                "rtui",
                "pantsui",
                "sentui │ lazydocker │ k9s",
                "network-ports / htop",
            ]
        );
        assert_eq!(
            program_name("a-very-long-program-name --flag"),
            "a-very-long-progr…"
        );
    }

    #[test]
    fn multiplexer_choice_is_submitted_and_required() {
        let mut state = CreateProjectState::new();
        state.name = "Example".into();
        state.multiplexers = vec!["tmux".into(), "zellij".into()];
        state.field = Field::Multiplexer;
        state
            .handle_key(KeyEvent::new(
                KeyCode::Right,
                crossterm::event::KeyModifiers::NONE,
            ))
            .unwrap();
        let Effect::CreateProjectSubmit(spec) = state.submit() else {
            panic!("expected submit")
        };
        assert_eq!(spec.multiplexer, "zellij");
        state.multiplexers.clear();
        assert!(matches!(state.request_confirmation(), Effect::Message(_)));
        assert_eq!(state.confirm, ConfirmState::Editing);
    }

    #[test]
    fn editing_visits_layout_before_review_and_preserves_other_capabilities() {
        let mut state = CreateProjectState::new();
        state.edit_slug = Some("original-slug".into());
        state.name = "Renamed".into();
        state.path = env::temp_dir().display().to_string();
        state.multiplexers = vec!["tmux".into()];
        state.extra_capabilities = vec!["requests".into()];
        state.field = Field::Capabilities;
        state.next_field();
        assert_eq!(state.confirm, ConfirmState::Editing);
        assert_eq!(state.field, Field::Layout);
        state.next_field();
        assert_eq!(state.confirm, ConfirmState::ConfirmCreate);
        state.handle_confirm_key(KeyCode::Char('n'));
        assert_eq!(state.confirm, ConfirmState::Editing);
        let Effect::CreateProjectSubmit(spec) = state.handle_confirm_key(KeyCode::Char('y')) else {
            panic!("expected submission")
        };
        assert_eq!(spec.edit_slug.as_deref(), Some("original-slug"));
        assert!(spec.capabilities.contains(&"requests".to_string()));
    }

    #[test]
    fn question_mark_is_text_in_text_fields_and_help_elsewhere() {
        let mut state = CreateProjectState::new();
        let press = |state: &mut CreateProjectState, code| {
            state
                .handle_key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE))
                .unwrap()
        };
        assert_eq!(press(&mut state, KeyCode::Char('?')), Effect::None);
        assert_eq!(state.name, "?");
        state.field = Field::Capabilities;
        assert_eq!(press(&mut state, KeyCode::Char('?')), Effect::ToggleHelp);
    }

    #[test]
    fn esc_closes_a_clean_form_and_asks_before_discarding_changes() {
        let mut state = CreateProjectState::new();
        let press = |state: &mut CreateProjectState, code| {
            state
                .handle_key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE))
                .unwrap()
        };
        assert_eq!(press(&mut state, KeyCode::Esc), Effect::CloseCreateProject);
        press(&mut state, KeyCode::Char('x'));
        assert_eq!(press(&mut state, KeyCode::Esc), Effect::None);
        assert_eq!(state.status_label(), "CONFIRM");
        assert_eq!(press(&mut state, KeyCode::Char('n')), Effect::None);
        assert_eq!(state.name, "x");
        assert_eq!(state.status_label(), "INSERT");
        press(&mut state, KeyCode::Esc);
        assert_eq!(press(&mut state, KeyCode::Esc), Effect::None);
        assert_eq!(state.confirm, ConfirmState::Editing);
        press(&mut state, KeyCode::Esc);
        assert_eq!(
            press(&mut state, KeyCode::Char('y')),
            Effect::CloseCreateProject
        );
    }

    #[test]
    fn full_development_replaces_layout_when_creating_and_editing() {
        for edit_slug in [None, Some("existing-project".to_string())] {
            let mut state = CreateProjectState::new();
            state.edit_slug = edit_slug.clone();
            state.available_full_development = true;
            state.multiplexers = vec!["tmux".into()];
            state.field = Field::Layout;
            state.add_preset_tab(ide_tab());
            let press = |state: &mut CreateProjectState, code| {
                state
                    .handle_key(KeyEvent::new(code, crossterm::event::KeyModifiers::NONE))
                    .unwrap()
            };
            press(&mut state, KeyCode::Char('o'));
            press(&mut state, KeyCode::Char('f'));
            assert!(state.new_pane_picker.is_none());
            assert_eq!(
                (state.selected_tab, state.selected_row, state.selected_pane),
                (0, 0, 0)
            );
            let Effect::CreateProjectSubmit(spec) = state.submit() else {
                panic!("expected submission")
            };
            assert_eq!(spec.edit_slug, edit_slug);
            let tabs: Vec<_> = spec
                .layout
                .iter()
                .map(|tab| {
                    let commands: Vec<_> = tab
                        .rows
                        .iter()
                        .flat_map(|row| &row.panes)
                        .map(|pane| pane.command.as_str())
                        .collect();
                    (tab.name.as_str(), commands)
                })
                .collect();
            let names: Vec<_> = tabs.iter().map(|(name, _)| *name).collect();
            assert_eq!(
                names,
                [
                    "terminal",
                    "ide",
                    "forge",
                    "factory",
                    "api",
                    "package-manager",
                    "observation",
                ]
            );
            assert_eq!(tabs[2].1, ["gtui", "lazygit"]);
            assert_eq!(tabs[3].1, ["factory"]);
            assert_eq!(tabs[6].1, ["sentui", "lazydocker", "k9s"]);
            assert!(tabs.iter().all(|(_, commands)| !commands.contains(&"ntui")));
            assert_ne!(state.draft(), state.baseline);
            press(&mut state, KeyCode::Char('o'));
            press(&mut state, KeyCode::Char('f'));
            assert_eq!(state.layout, spec.layout);
        }
    }

    #[test]
    fn full_development_requires_all_tools() {
        let mut state = CreateProjectState::new();
        state.available_full_development = false;
        let layout = state.layout.clone();
        state.open_new_pane_picker();
        assert!(
            !state
                .available_presets()
                .contains(&NewPaneChoice::FullDevelopment)
        );
        assert!(matches!(
            state.handle_new_pane_picker_key(KeyCode::Char('f')),
            Effect::Message(_)
        ));
        assert_eq!(state.layout, layout);
        assert!(state.new_pane_picker.is_some());
    }

    #[test]
    fn missing_capabilities_cannot_be_enabled_or_added_by_shortcut() {
        let mut state = CreateProjectState::new();
        state.available_rtui = false;
        state.available_pantsui = false;
        state.enable_rtui = false;
        state.enable_pantsui = false;
        state.toggle_capability(CapabilityChoice::Rtui);
        state.toggle_capability(CapabilityChoice::Pantsui);
        assert!(state.capabilities().is_empty());
        let tabs = state.layout.len();
        assert!(matches!(
            state.apply_new_pane_choice(NewPaneChoice::RtuiTab),
            Effect::Message(_)
        ));
        assert_eq!(state.layout.len(), tabs);
        assert!(!state.available_presets().contains(&NewPaneChoice::RtuiTab));
    }
}
