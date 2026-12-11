//! Every user-facing text of Factory's own screens, in one place.
//! Client-specific labels live with each client in `crate::clients`.
//! `{name}` placeholders are filled with `fill`.

/// Replaces each `{name}` in `template` with its value.
pub(crate) fn fill(template: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    values
        .iter()
        .fold(template.to_owned(), |text, (name, value)| {
            text.replace(&format!("{{{name}}}"), &value.to_string())
        })
}

pub(crate) const USAGE: &str = r"factory — M0 agent terminal (Linux)
Usage: factory [--cwd DIR] [--provider {providers}] [--model MODEL]
  --add-dir DIR                  Extra folder the agent may use (repeatable)
  --prompt TEXT                  Optional initial prompt; otherwise type in agent CLI
{client_options}  --resume ID                    Resume provider conversation in a NEW process
  --workflow                     Not supported until M1
--files, --bash, --network and --mcp apply only with --mode custom.
{client_notes}Input: direct by default; text, Tab, Esc, Ctrl+c go to the assistant.
       Alt+e opens Actions, Alt+i help, Alt+m map, Alt+y text selection in the active pane.
       --keymap direct|vim       Input profile (vim is default)
       --menu-key alt-e --help-key alt-i   Alt-letter shortcuts (except Alt+m/y).
       Direct: Ctrl+v/q quotes the next key. Vim v2: Ctrl+w N leaves TERMINAL.
       --vim-window-prefix ctrl-w --vim-escape-prefix ctrl-\ --vim-leader ' '
Theme: PDE_THEMES_DIR or PDE_ROOT; defaults to PDE Catppuccin Mocha.
       --footer-style powerline|plain   Footer separators (default: powerline).
Alerts: --notify terminal|system|bell|off   When the agent needs you or finishes
       while you look elsewhere (default: terminal, OSC 777/9).
";

// Actions menu, also listed in help. Order is the action index used by the app.
#[derive(Clone, Copy)]
pub(crate) struct MenuEntry {
    pub title: &'static str,
    pub description: &'static str,
    pub command: &'static str,
    pub aliases: &'static str,
}
pub(crate) const MENU: [MenuEntry; 18] = [
    MenuEntry {
        title: "Back to assistant",
        description: "Open the main terminal. In Vim NORMAL, press i to type.",
        command: "terminal",
        aliases: "live input type",
    },
    MenuEntry {
        title: "Activity",
        description: "Inspect captured events, then open a record to see its input and result.",
        command: "activity",
        aliases: "events timeline history",
    },
    MenuEntry {
        title: "Collaborating agents",
        description: "Read assignments, public messages and recorded activity. Subagent records are read-only.",
        command: "agents",
        aliases: "subagent task assignment",
    },
    MenuEntry {
        title: "Tools and resources",
        description: "Inspect MCP sources and captured calls. Configuration alone does not prove a connection.",
        command: "tools",
        aliases: "mcp server resource connection",
    },
    MenuEntry {
        title: "Copy / select text",
        description: "Drag inside the active pane. Copy with y/Ctrl+c; Alt+y or Esc returns.",
        command: "",
        aliases: "clipboard yank selection",
    },
    MenuEntry {
        title: "Session settings",
        description: "Set permissions before starting a session, or choose the input profile. Changes in either profile require Apply.",
        command: "settings",
        aliases: "permissions sandbox keymap profile",
    },
    MenuEntry {
        title: "Change project",
        description: "Enter an existing directory. End the session and choose New session before changing projects.",
        command: "",
        aliases: "directory folder cwd",
    },
    MenuEntry {
        title: "Check CLI again",
        description: "Check installed provider CLIs again. This does not verify login.",
        command: "",
        aliases: "refresh login authentication provider",
    },
    MenuEntry {
        title: "New session",
        description: "Prepare a new session. Enter starts the provider; the old conversation is not automatically resumed.",
        command: "new",
        aliases: "start restart",
    },
    MenuEntry {
        title: "Resume conversation",
        description: "Prepare a new process using the previous provider's supported conversation ID.",
        command: "",
        aliases: "restore continue",
    },
    MenuEntry {
        title: "Interrupt current activity (Ctrl+c)",
        description: "Send Ctrl+c to the live assistant. It may continue running; this does not end the session.",
        command: "",
        aliases: "cancel interrupt",
    },
    MenuEntry {
        title: "End session",
        description: "Stop the process and its descendants after confirmation. Keep Factory open; existing edits are not undone.",
        command: "stop",
        aliases: "stop terminate",
    },
    MenuEntry {
        title: "Exit Factory",
        description: "Exit the application. An active process requires confirmation; Continue is selected by default.",
        command: "qa",
        aliases: "quit close exit",
    },
    MenuEntry {
        title: "Communication map",
        description: "Select an agent, resource or connection; open Messages and then a record to inspect input/output.",
        command: "map",
        aliases: "graph topology network",
    },
    MenuEntry {
        title: "Skills and procedures",
        description: "Inspect configured procedures and captured invocations; their current context residency may be unknown.",
        command: "skills",
        aliases: "capabilities",
    },
    MenuEntry {
        title: "Knowledge sources",
        description: "Inspect explicitly mapped knowledge integrations and captured usage.",
        command: "knowledge",
        aliases: "rag documents retrieval",
    },
    MenuEntry {
        title: "Technical data / raw",
        description: "Toggle captured raw data in an open detail. Redaction and capture limits still apply.",
        command: "raw",
        aliases: "json payload input output",
    },
    MenuEntry {
        title: "Design workflow",
        description: "New brief, existing document or the saved workflow: draft, three independent reviews, decisions, revision and explicit approval. Jobs keep running when the view is closed.",
        command: "workflow",
        aliases: "design document review approve brief egm",
    },
];

// Why a menu action is unavailable.
pub(crate) const UNAVAILABLE_NO_SESSION: &str =
    "Start a session first; Enter starts it from Open project.";
pub(crate) const UNAVAILABLE_CHANGE_PROJECT: &str =
    "Choose New session before changing the project.";
pub(crate) const UNAVAILABLE_ACTIVE: &str = "End the current session first.";
pub(crate) const UNAVAILABLE_NO_PREVIOUS: &str = "There is no previous session to resume.";
pub(crate) const UNAVAILABLE_NO_ID: &str =
    "No supported conversation ID is available; choose New session.";
pub(crate) const UNAVAILABLE_NO_PROCESS: &str = "There is no active process.";
pub(crate) const UNAVAILABLE_NO_DETAIL: &str = "Open a record's detail first.";

// Main screen and Home.
pub(crate) const STATE_IDLE: &str = "Session has not started yet";
pub(crate) const STATE_STARTING: &str = "Process starting";
pub(crate) const STATE_RUNNING: &str = "Process running";
pub(crate) const STATE_STOPPING: &str = "Process stopping";
pub(crate) const STATE_EXITED: &str = "Process exited without a reported error";
pub(crate) const STATE_FAILED: &str = "Process exited with an error";
pub(crate) const STATE_CANCELLED: &str = "Session ended by the user";
pub(crate) const STATE_INTERRUPTED: &str = "Session interrupted";
pub(crate) const TOO_SMALL: &str = "Enlarge terminal\nMinimum: 40 × 8\n[q]uit";
pub(crate) const JUST_NOW: &str = "just now";
pub(crate) const MINUTES_AGO: &str = "{n}m ago";
pub(crate) const HOURS_AGO: &str = "{n}h ago";
pub(crate) const DAYS_AGO: &str = "{n}d ago";
pub(crate) const RECENT_RUNNING: &str = "Running";
pub(crate) const RECENT_SAVED: &str = "Saved";
pub(crate) const RECENT_EXITED: &str = "Exited";
pub(crate) const RECENT_ENDED: &str = "Ended";
pub(crate) const RECENT_FAILED: &str = "Failed";
pub(crate) const RECENT_INTERRUPTED: &str = "Interrupted";
pub(crate) const RECENT_STOPPED: &str = "Stopped";
pub(crate) const HOME_BRAND: &str = "FLEETUI";
pub(crate) const HOME_SUBTITLE: &str = " Workspace / Home";
pub(crate) const HOME_PROJECT: &str = "Agent";
pub(crate) const HOME_ACTIONS: &str = "Actions";
pub(crate) const HOME_SESSIONS: &str = "Recent sessions";
pub(crate) const CLI_AVAILABLE: &str = "Available";
pub(crate) const CLI_UNAVAILABLE: &str = "Unavailable";
pub(crate) const HOME_PROVIDER: &str = "Provider";
pub(crate) const HOME_FOLDERS: &str = "Folders";
pub(crate) const HOME_MODE: &str = "Mode";
pub(crate) const HOME_MODE_CUSTOM: &str = "  policies in Session settings";
pub(crate) const HOME_CLI_STATUS: &str = "CLI status";
pub(crate) const HOME_START: &str = "Start assistant";
pub(crate) const HOME_CHANGE_PROJECT: &str = "Change folders";
pub(crate) const HOME_SETTINGS_ACTION: &str = "Session settings";
pub(crate) const HOME_CHECK_CLI: &str = "Check CLI availability";
pub(crate) const HOME_WORKFLOW: &str = "Design workflow";
pub(crate) const HOME_NO_SESSIONS: &str = "  No sessions yet. Started sessions appear here.";
pub(crate) const ENDED_NEXT: &str =
    "→ New session or Resume conversation (when a supported ID is available).";
pub(crate) const MENU_BUTTON: &str = "Menu";
pub(crate) const FOCUS_SELECTION: &str = "Text selection · input paused; assistant continues";
pub(crate) const FOCUS_RECORDED: &str = "Recorded activity · read-only";
pub(crate) const FOCUS_TYPING: &str = "Typing to the assistant";
pub(crate) const FOCUS_HISTORY: &str = "History · new output continues in the background";
pub(crate) const FOCUS_CONTROLS: &str = "Factory controls";
pub(crate) const COPY_HINT: &str = "Drag in active pane · [y/Ctrl+c] Copy · [Alt+y/Esc] Back";
pub(crate) const LITERAL_HINT: &str = "The next key goes literally to the assistant";
pub(crate) const WORKSPACE_HINTS: &str = "[{help}] Help   [{menu}] Menu   [Alt+y] Copy";
pub(crate) const CONFIRM_END: &str = "End the session?";
pub(crate) const CONFIRM_EXIT_JOBS: &str = "Exit Factory and stop its active jobs?";
pub(crate) const CONFIRM_EXIT: &str = "Exit Factory and end the active session?";
pub(crate) const CONFIRM_JOBS: &str =
    "{n} design workflow job(s) will be stopped and recorded as stopped.";
pub(crate) const CONFIRM_STOP_NOTE: &str =
    "The process and its descendants will stop. Existing changes will not be undone.";
pub(crate) const CONFIRM_CONTINUE: &str = "Continue session";
pub(crate) const CONFIRM_END_SESSION: &str = "End session";
pub(crate) const CONFIRM_KEYS: &str = "[h/l/Tab] Select · [Enter] Confirm · [Esc] Return";
pub(crate) const CONFIRM_DETACH_KEY: &str =
    "[d] Exit and keep the agent running: it is listed on Home, Enter attaches again";
pub(crate) const CONFIRM_TITLE: &str = " Confirmation ";
pub(crate) const MENU_NO_MATCH: &str = "No matching action";

// Folders form: the project, then extra folders.
pub(crate) const PROJECT_FORM_TITLE: &str = " Folders ";
pub(crate) const PROJECT_FORM_LABEL: &str =
    "Project directory, then extra folders, separated by commas:";
pub(crate) const PROJECT_FORM_INSERT: &str =
    "INSERT · Enter/Ctrl+c finishes editing · Esc discards\n←/→ Home/End Delete edit the path";
pub(crate) const PROJECT_FORM_NORMAL: &str =
    "NORMAL · [i] Edit · [Enter] Apply\n[Esc] Discard and return";
pub(crate) const PROJECT_FORM_DIRECT: &str =
    "[Enter] Apply · [Esc] Discard\n←/→ Home/End Delete edit the path";

// Session settings form: the shared launch settings, then each client's note.
pub(crate) const SETTINGS_TITLE: &str = " Session settings · draft ";
pub(crate) const SETTINGS_CONTROLS: &str = "Controls";
pub(crate) const PROFILE_VIM: &str = "Vim";
pub(crate) const PROFILE_DIRECT: &str = "direct input";
pub(crate) const SETTINGS_LOCKED: &str = "  [locked: New session required]";
pub(crate) const SETTINGS_CUSTOM_ONLY: &str = "  [used in custom mode]";
pub(crate) const SETTINGS_APPLY: &str = "[ Apply ]";
pub(crate) const SETTINGS_KEYS: &str =
    "j/k or ↑/↓: select · h/l or ←/→: change option · Enter: Apply · Esc: discard";
pub(crate) const SETTINGS_DRAFT: &str = "Draft changes take effect only after Apply.";

/// Help pages and contextual key hints.
pub(crate) mod help {
    pub(crate) const VIM_CONTROLS_HINT: &str = "[{prefix} N] Factory controls";
    pub(crate) const CONTROLS_HINT: &str = "[{menu}] Factory controls";
    pub(crate) const NEW_SESSION_HINT: &str = "[{menu}] New / resume session";
    pub(crate) const BACK_HINT: &str = "[{back}] Back";
    pub(crate) const ACTIONS_HINT: &str = "[{menu}] Actions";
    pub(crate) const HELP_HINT: &str = "[{help}] Help";
    pub(crate) const MENU_ACTIONS_BACK_TO_ASSISTANT: &str =
        "{menu} Actions -> Back to assistant, then i to type.";
    pub(crate) const MENU_ACTIONS_BACK_TO_ASSISTANT_2: &str =
        "{menu} Actions -> Back to assistant enables input.";
    pub(crate) const FLEETUI_HELP_CONTEXT: &str = "Factory help / {context}";
    pub(crate) const RETURN_TO_FLEETUI_CTRL_N: &str = "Return to Factory: Ctrl+n. Mouse and wheel stay in TERMINAL. To send Ctrl+n to the assistant: {escape}, then Ctrl+n.";
    pub(crate) const RETURN_TO_FLEETUI_MENU_OPENS: &str =
        "Return to Factory: {menu} opens Actions; Esc still belongs to the assistant.";
    pub(crate) const J_K_SELECTS_AN_EVENT: &str =
        "j/k selects an event; Enter opens input/output; {back} restores the previous selection.";
    pub(crate) const I_GOES_TO_THE_AGENT: &str = "i goes to the agent's chat (main: live terminal; others: recorded, Esc returns to the map). 2 Overview, 3 Messages, 4 Technical; [ and ] switch inspector tabs; 1 focuses the map. {back} returns.";
    pub(crate) const SELECTED_ACTION_ACTION: &str = "Selected action: {action}";
    pub(crate) const UNAVAILABLE_REASON: &str = "Unavailable: {reason}";
    pub(crate) const MENU_ACTIONS_BACK_TO_ASSISTANT_3: &str = "{menu} Actions -> Back to assistant returns to the main terminal (Vim: NORMAL; press i to type). Actions -> Design workflow returns here with your position kept.";
    pub(crate) const J_K_MOVES_SEARCHES_TEXT: &str =
        "j/k moves; / searches text in Vim; {back} goes back from records.";
    pub(crate) const BACK_TO_ASSISTANT_TERMINAL: &str = "Back to assistant: {terminal}";
    pub(crate) const MENU_ACTIONS_LISTS_EVERY_ACTION: &str =
        "{menu} Actions lists every action, including unavailable actions with a reason.";
    pub(crate) const VIM_COMMAND_COMMAND: &str = "Vim command: :{command}";
    pub(crate) const ACTIVE_PROFILE_PROFILE: &str = "Active profile: {profile}";
    pub(crate) const VIM_TERMINAL_EXIT_CTRL_N: &str =
        "Vim terminal exit: Ctrl+n (or {window} N); {escape} Ctrl+n sends Ctrl+n to the assistant.";
    pub(crate) const VIM_WINDOWS_WINDOW_H_J: &str =
        "Vim windows: {window} h/j/k/l; w/W cycle; p previous; c closes a helper window.";
    pub(crate) const VIM_LEADER_LEAD_THEN_WAIT: &str =
        "Vim leader ({lead}, then wait for the key popup): {keys}.";
    pub(crate) const VIM_TERMINAL_WINDOW_SENDS_THE: &str = "Vim TERMINAL: {window} . sends the window prefix; {window} {escape} sends the escape prefix.";
    pub(crate) const HELP_SCROLLABLE_CONTEXT_TOPIC: &str =
        " Help · scrollable · {context} / {topic} ";
    pub(crate) const SEARCH_INPUT_ENTER_FIND_ESC: &str =
        "Search: {input}▏ · Enter find · Esc close help";
    pub(crate) const CLOSE_HELP_HINT: &str = "[{help}] Close help";
    pub(crate) const OPEN_PROJECT: &str = "Open project";
    pub(crate) const ASSISTANT_INPUT: &str = "Assistant input";
    pub(crate) const TERMINAL_HISTORY: &str = "Terminal history";
    pub(crate) const RECORD_LIST: &str = "Record list";
    pub(crate) const READ_ONLY_DETAIL: &str = "Read-only detail";
    pub(crate) const COMMUNICATION_MAP: &str = "Communication map";
    pub(crate) const MAP_OVERVIEW: &str = "Map / Overview";
    pub(crate) const MAP_MESSAGES: &str = "Map / Messages";
    pub(crate) const MAP_MESSAGE_CONTENT: &str = "Map / Message content";
    pub(crate) const ACTIONS: &str = "Actions";
    pub(crate) const CHANGE_PROJECT: &str = "Change project";
    pub(crate) const SESSION_SETTINGS: &str = "Session settings";
    pub(crate) const DESIGN_WORKFLOW: &str = "Design workflow";
    pub(crate) const ENTER_ACTIVATE_TAB_SELECT_1: &str =
        "[Enter] Activate  [Tab/↑↓] Select  [1-3] Panel";
    pub(crate) const I_TYPE_TO_ASSISTANT: &str = "[i] Type to assistant";
    pub(crate) const ENTER_TYPE_TO_ASSISTANT: &str = "[Enter] Type to assistant";
    pub(crate) const ENTER_START_THE_ASSISTANT_AGAIN: &str = "[Enter] Start the assistant again";
    pub(crate) const ENTER_OPEN_RECORD: &str = "[Enter] Open record";
    pub(crate) const ENTER_DETAILS: &str = "[Enter] Details";
    pub(crate) const I_GO_TO_CHAT: &str = "[i] Go to chat";
    pub(crate) const ENTER_INPUT_OUTPUT: &str = "[Enter] Input/output";
    pub(crate) const I_EDIT_ENTER_APPLY_ESC: &str = "[i] Edit  [Enter] Apply  [Esc] Discard";
    pub(crate) const ENTER_APPLY_ESC_DISCARD: &str = "[Enter] Apply  [Esc] Discard";
    pub(crate) const TAB_SELECT_ENTER_CHANGE_APPLY: &str =
        "[Tab] Select  [Enter] Change / Apply  [Esc] Discard";
    pub(crate) const ENTER_RUN_ACTION: &str = "[Enter] Run action";
    pub(crate) const I_CHAT: &str = "[i] Chat";
    pub(crate) const C_CONNECTIONS: &str = "[c] Connections";
    pub(crate) const J_K_SCROLL: &str = "[j/k] Scroll";
    pub(crate) const RETURN_TO_OPEN_PROJECT_USING: &str =
        "Return to Open project using Back from records; Enter starts the assistant.";
    pub(crate) const CHOOSE_A_PROJECT_AND_PROVIDER: &str = "Choose a project and provider. Enter activates the focused control; Start assistant creates a process.";
    pub(crate) const KEYS_GO_TO_THE_ASSISTANT: &str =
        "Keys go to the assistant. Its Esc, Tab and Ctrl+c are preserved.";
    pub(crate) const THE_VIEW_IS_FROZEN_THE: &str =
        "The view is frozen. The process can continue in the background.";
    pub(crate) const LIST_ABOUT: &str =
        "1–5 switches categories. Select a record, then Enter opens captured data.";
    pub(crate) const DETAIL_ABOUT: &str =
        "1–5 switches categories; r toggles raw details. This record is read-only.";
    pub(crate) const SELECT_AN_AGENT_SOURCE_OR: &str =
        "Select an agent, source or connection. Enter inspects it; i opens the agent's chat.";
    pub(crate) const READ_THE_SELECTED_OBJECT_S: &str =
        "Read the selected object's summary. i opens the agent's chat; 3 shows its messages.";
    pub(crate) const SELECT_A_CAPTURED_EVENT_ENTER: &str =
        "Select a captured event; Enter opens its input and result.";
    pub(crate) const CAPTURED_MESSAGE_CONTENT_IS_READ: &str =
        "Captured message content is read-only and may be incomplete or redacted.";
    pub(crate) const FIND_AN_ACTION_BY_NAME: &str =
        "Find an action by name, command or synonym. Enter runs the selected action.";
    pub(crate) const ENTER_AN_EXISTING_DIRECTORY_HELP: &str =
        "Enter an existing directory. Help preserves your unfinished path.";
    pub(crate) const PERMISSIONS_ARE_FIXED_FOR_AN: &str =
        "Permissions are fixed for an existing session. Help preserves pending settings.";
    pub(crate) const DRAFT_REVIEW_DECIDE_REVISE_AND: &str = "Draft, review, decide, revise and approve a design document. Help keeps your place and unfinished text.";
    pub(crate) const I_EDITS_LEFT_RIGHT_HOME: &str = "i edits; Left/Right, Home/End and Delete move/edit the path. Esc leaves INSERT; Enter in NORMAL applies. Esc again discards and returns.";
    pub(crate) const EDIT_THE_CURRENT_PATH_WITH: &str = "Edit the current path with Left/Right, Home/End, Backspace or Delete; paste inserts at the cursor. Enter applies; Esc discards.";
    pub(crate) const TAB_ARROWS_SELECT_ENTER_CHANGES: &str = "Tab/arrows select; Enter changes the draft; select Apply to save, including profile changes. Esc discards. Locked permissions require a new session.";
    pub(crate) const MAP_KEYS: &str = "h/j/k/l or arrows select by position; Tab/Shift+Tab step through objects; 1 map, 2 details; i opens the selected agent's chat; c lists connections; t shows or hides tools; x expands children (on a tool: every tool on its own card); / finds a name.";
    pub(crate) const SEARCH_TYPE_OR_BACKSPACE_TO: &str = "SEARCH: type or Backspace to edit the filter; arrows select, Enter runs a match. j/k selects; Esc closes, also while typing. Empty results cannot run an action.";
    pub(crate) const TAB_SHIFT_TAB_AND_UP: &str = "Tab/Shift+Tab and Up/Down follow screen order: Assistant → Start → Change project → Settings → Check CLI → Design workflow. j/k work like Down/Up; Left/Right (h/l) changes the provider only on Assistant. Start is focused initially.";
    pub(crate) const CLOSE_THIS_DIALOG_BEFORE_OPENING: &str =
        "Close this dialog before opening Actions.";
    pub(crate) const TAB_NEXT_HELP_TOPIC_SEARCHES: &str =
        "Tab: next help topic. / searches this topic; n/N repeats.";
    pub(crate) const ESC_CLOSES_HELP_AND_RESTORES: &str =
        "Esc closes help and restores the previous view unchanged.";
    pub(crate) const SCROLLING_J_K_ARROWS_CTRL: &str =
        "Scrolling: j/k, arrows, Ctrl+u/d, Ctrl+b/f, gg/G, Home/End.";
    pub(crate) const NAVIGATION_AND_INPUT: &str = "Navigation and input";
    pub(crate) const DIRECT_INPUT: &str = "direct input";
    pub(crate) const VIM_READ_ONLY_TEXT_J: &str = "Vim read-only text: j/k, counts, gg/G, / search, n/N next/previous, ? help. Ctrl+o back; Ctrl+i (Tab) forward.";
    pub(crate) const DIRECT_RECORDS_ENTER_OPENS_ESC: &str = "Direct records: Enter opens; Esc returns; Tab switches focus. TERMINAL Esc belongs to the assistant.";
    pub(crate) const DIRECT_CTRL_V_OR_CTRL: &str =
        "Direct: Ctrl+v or Ctrl+q sends the next key literally, including reserved Alt shortcuts.";
    pub(crate) const FORM_FIELDS_TAB_ARROWS_SELECT: &str =
        "Form fields: Tab/arrows select. In a Vim project form, i edits and Esc leaves editing.";
    pub(crate) const MAP_FIND_AN_MCP_RESULT: &str = "Map / find an MCP result";
    pub(crate) const ALT_M_TOGGLES_MAP_TERMINAL: &str =
        "Alt+m toggles Map / Terminal. Select a source or connection with h/j/k/l or a click.";
    pub(crate) const ENTER_OPENS_OVERVIEW_OPENS_MESSAGES: &str =
        "Enter opens Overview; ] opens Messages; j/k selects; Enter opens input/output.";
    pub(crate) const MAP_CHAT: &str = "i (or a click on [i] Go to chat) opens the selected agent's chat: the main agent's live terminal, or another agent's recorded conversation full-height. Esc there returns to the map.";
    pub(crate) const CTRL_O_RESTORES_THE_PREVIOUS: &str =
        "Ctrl+o restores the previous map view; Esc closes content or detail.";
    pub(crate) const MAP_TABS: &str = "1 focuses the map; 2 Overview, 3 Messages, 4 Technical open inspector tabs. [ and ] switch tabs. Tab/Shift+Tab step through map objects. c connections, t tools (Bash, Read… as their own objects), x children or all tools, a all, I configured sources, m reduce motion (outside details).";
    pub(crate) const A_SHORT_ARROW_PULSE_MEANS: &str = "A short arrow pulse means a captured event. An unfinished call does not prove ongoing network traffic.";
    pub(crate) const HOOK_EVENTS_AND_PROTOCOL_CAPTURES: &str = "Hook events and protocol captures are separate evidence. Missing results may mean missing observations.";
    pub(crate) const COPY_VISIBLE_TEXT: &str = "Copy visible text";
    pub(crate) const ALT_Y_FREEZES_THE_DISPLAY: &str = "Drag to select inside the active pane, then y/Ctrl+c copies without borders or neighbouring panes. Alt+y enters copy mode; Alt+y/Esc returns.";
    pub(crate) const DIRECT_DRAG_SELECTION_Y_OR: &str =
        "Direct drag selection: y or Ctrl+c requests clipboard copy through OSC 52; Esc cancels.";
    pub(crate) const VIM_TEXT_V_V_SELECTS: &str = "Vim text: v/V selects, y/yy/y$ copies to Factory's internal register. \"+y requests the system clipboard.";
    pub(crate) const VIM_PASTE_EXPLICITLY_SENDS_THE: &str = "Vim :paste explicitly sends the internal register to the main terminal. Multiline text requires preview confirmation.";
    pub(crate) const OSC_52_SUPPORT_DEPENDS_ON: &str = "OSC 52 support depends on the host terminal. A copy request does not confirm a successful clipboard write.";
    pub(crate) const INTERRUPT_STOP_AND_RESTORE: &str = "Interrupt, stop and restore";
    pub(crate) const CTRL_C_IN_TERMINAL_SENDS: &str =
        "Ctrl+c in TERMINAL sends an interrupt to the assistant. It may keep running.";
    pub(crate) const END_SESSION_STOPS_THE_PROCESS: &str =
        "End session stops the process and its descendants after confirmation; Factory stays open.";
    pub(crate) const EXIT_FLEETUI_ALSO_REQUIRES_CONFIRMATION: &str = "Exit Factory also requires confirmation when a process is active. Continue is selected by default.";
    pub(crate) const STOPPING_DOES_NOT_UNDO_EDITS: &str = "Stopping does not undo edits already made. A successful process exit does not prove task completion.";
    pub(crate) const NEW_SESSION_PREPARES_A_FRESH: &str = "New session prepares a fresh process. Resume is only available with a supported conversation ID.";
    pub(crate) const PROVIDER_CLI_AVAILABILITY_DOES_NOT: &str =
        "Provider CLI availability does not verify login. Authenticate using the provider's CLI.";
    pub(crate) const ALL_ACTIONS: &str = "All actions";
    pub(crate) const NO_MATCH_IN_THIS_TOPIC: &str = "No match in this topic.";
    pub(crate) const ESC_CLOSE_HELP: &str = "[Esc] Close help";
    pub(crate) const SEARCH: &str = "[/] Search";
    pub(crate) const ESC_ENTER_FINISH_EDITING: &str = "[Esc/Enter] Finish editing";
}

#[cfg(test)]
mod tests {
    #[test]
    fn fill_replaces_every_placeholder() {
        assert_eq!(
            super::fill("{a} and {a}, {b}", &[("a", &"x"), ("b", &2)]),
            "x and x, 2"
        );
    }
}
