use std::{
    fs,
    path::{Path, PathBuf},
};

/// Crates that only a front end may use: terminal UI, argument parsing, HTTP.
/// (vt100 is only a parser: the supervisor keeps the session's screen with it.)
const UI_CRATES: [&str; 9] = [
    "ratatui",
    "crossterm",
    "tuikit",
    "panels",
    "whichkey",
    "rustline",
    "tui_term",
    "clap",
    "axum",
];
const FEATURES: [&str; 7] = [
    "agent_details",
    "agent_observability",
    "agent_session",
    "communication_map",
    "design_workflow",
    "session_setup",
    "terminal_workspace",
];

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .into()
}

fn sources(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(sources(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
    out
}

/// Source without whitespace, so grouped imports and qualified calls match.
fn compact(path: &Path) -> String {
    let source = fs::read_to_string(path).unwrap();
    source.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// A feature names only itself; the composition root (the TUI app) wires features.
fn check_slice(path: &Path, own: Option<&str>) {
    for file in sources(path) {
        let code = compact(&file);
        let mut forbidden = vec!["app::".to_owned()];
        for feature in FEATURES.iter().filter(|f| Some(**f) != own) {
            forbidden.push(format!("features::{feature}"));
            forbidden.push(format!("super::{feature}"));
        }
        if own.is_none() {
            forbidden.push("features::".into());
        }
        for forbidden in forbidden {
            assert!(
                !code.contains(&forbidden),
                "{} crosses a feature boundary through {forbidden}",
                file.display()
            );
        }
    }
}

#[test]
fn features_depend_only_on_contracts_presentation_and_their_own_modules() {
    let core = crates().join("core/src");
    let tui = crates().join("app/src/ui/tui");
    let mut count = 0;
    for root in [core.join("features"), tui.join("features")] {
        for entry in fs::read_dir(&root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                assert!(FEATURES.contains(&name.as_str()), "unknown feature {name}");
                check_slice(&path, Some(&name));
                count += 1;
            }
        }
    }
    // Every feature exists on at least one side; mixed ones on both.
    assert_eq!(count, 11);
    check_slice(&core.join("contracts"), None);
    check_slice(&tui.join("presentation"), None);
    assert!(core.join("features/design_workflow/engine.rs").is_file());
    assert!(!core.join("features/terminal_workspace").exists());
    // Shared workflow DTOs live in contracts and never name the feature's internals.
    let dto = fs::read_to_string(core.join("contracts/workflow.rs")).unwrap();
    assert!(!dto.contains("design_workflow"));
}

#[test]
fn core_has_no_ui_and_no_front_end() {
    let core = crates().join("core");
    let manifest = fs::read_to_string(core.join("Cargo.toml")).unwrap();
    for file in sources(&core.join("src")) {
        let code = compact(&file);
        for name in UI_CRATES {
            assert!(
                !code.contains(&format!("{name}::")),
                "{} uses UI crate {name}",
                file.display()
            );
        }
        for front in ["presentation::", "ui::tui", "agents_api"] {
            assert!(
                !code.contains(front),
                "{} names front end {front}",
                file.display()
            );
        }
    }
    for name in UI_CRATES.map(|n| n.replace('_', "-")) {
        assert!(
            !manifest
                .lines()
                .any(|l| l.starts_with(&format!("{name} ")) || l.starts_with(&format!("{name}."))),
            "agents-core depends on {name}"
        );
    }
    // The API is a front end over core only: no TUI crates, no binary crate.
    let api = crates().join("api");
    let manifest = fs::read_to_string(api.join("Cargo.toml")).unwrap();
    for name in [
        "ratatui",
        "crossterm",
        "tuikit",
        "panels",
        "whichkey",
        "rustline",
        "clap",
    ] {
        assert!(!manifest.contains(name), "agents-api depends on {name}");
    }
    for file in sources(&api.join("src")) {
        let code = compact(&file);
        assert!(
            !code.contains("agents::"),
            "{} names the binary",
            file.display()
        );
        assert!(!code.contains("ratatui::") && !code.contains("crossterm::"));
    }
}

#[test]
fn only_client_modules_know_which_clients_exist() {
    let clients = crates().join("core/src/clients");
    for file in sources(&crates()) {
        if file.starts_with(&clients)
            || file.to_string_lossy().ends_with("_tests.rs")
            || file
                .components()
                .any(|c| c.as_os_str() == "tests" || c.as_os_str() == "target")
        {
            continue;
        }
        let source = fs::read_to_string(&file).unwrap();
        // Test modules and test helpers may pick a client as a fixture.
        let code = source.split("#[cfg(test)]").next().unwrap();
        let code = code.split("#[cfg(any(test,").next().unwrap();
        for (number, line) in code.lines().enumerate() {
            assert!(
                !(line.contains("Provider::Codex") || line.contains("Provider::Claude")),
                "{}:{} names a client; move the behaviour into crates/agents/core/src/clients",
                file.display(),
                number + 1
            );
        }
    }
}
