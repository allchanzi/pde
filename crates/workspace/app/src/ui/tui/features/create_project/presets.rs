impl NewPaneChoice {
    fn key(self) -> &'static str {
        match self {
            Self::EmptyPane => "Space",
            Self::FullDevelopment => "f",
            Self::FullDevWorkflow => "w",
            Self::EditorTab => "e",
            Self::IdeTab => "i",
            Self::GitTab => "g",
            Self::DockerTab => "d",
            Self::RtuiTab => "r",
            Self::PantsuiTab => "p",
            Self::K9sTab => "K",
            Self::MonitorTab => "m",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::EmptyPane => "Empty tab",
            Self::FullDevelopment => "full-development",
            Self::FullDevWorkflow => "full-dev-workflow",
            Self::EditorTab => "Editor tab",
            Self::IdeTab => "IDE tab",
            Self::GitTab => "Git tab",
            Self::DockerTab => "Docker tab",
            Self::RtuiTab => "RTUI tab",
            Self::PantsuiTab => "PantsUI tab",
            Self::K9sTab => "K9s tab",
            Self::MonitorTab => "Monitor tab",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::EmptyPane => "New empty tab/tab with one shell pane",
            Self::FullDevelopment => "Replace layout with 10 development tabs",
            Self::FullDevWorkflow => "Connected task, PR/MR review and supervised fixes (10 tabs)",
            Self::EditorTab => "New tab running ${EDITOR:-nvim} .",
            Self::IdeTab => "New tab: editor left, AI top-right, terminal bottom-right",
            Self::GitTab => "New tab running lazygit",
            Self::DockerTab => "New tab running lazydocker",
            Self::RtuiTab => "New tab running rtui .",
            Self::PantsuiTab => "New tab running pantsui",
            Self::K9sTab => "New tab running k9s",
            Self::MonitorTab => "New tab with network monitor and htop/top",
        }
    }
}

impl CreateProjectState {
    fn available_presets(&self) -> Vec<NewPaneChoice> {
        NEW_PANE_CHOICES.into_iter().filter(|choice| match choice {
            NewPaneChoice::EmptyPane => true,
            NewPaneChoice::FullDevelopment | NewPaneChoice::FullDevWorkflow => self.available_full_development,
            NewPaneChoice::EditorTab => command_available(env::var("EDITOR").unwrap_or_else(|_| "nvim".into()).split_whitespace().next().unwrap_or("nvim")),
            NewPaneChoice::IdeTab => command_available(env::var("EDITOR").unwrap_or_else(|_| "nvim".into()).split_whitespace().next().unwrap_or("nvim")) && command_available(env::var("AI_COMMAND_1").unwrap_or_else(|_| "codex".into()).split_whitespace().next().unwrap_or("codex")),
            NewPaneChoice::GitTab => command_available("lazygit"),
            NewPaneChoice::DockerTab => command_available("lazydocker"),
            NewPaneChoice::RtuiTab => self.available_rtui,
            NewPaneChoice::PantsuiTab => self.available_pantsui,
            NewPaneChoice::K9sTab => command_available("k9s"),
            NewPaneChoice::MonitorTab => (command_available("top") || command_available("htop")) && (command_available("network-ports") || command_available("lsof")),
        }).collect()
    }
}
