//! Session setup: the Home forms and their drawing. Argument parsing and
//! provider discovery live in core.
pub(crate) use agents_core::features::session_setup::project_directory;

/// `--help` text; client options come from the client registry.
pub(crate) fn help() -> String {
    use crate::{
        clients::{Provider, all_settings},
        presentation::texts,
    };
    let ids: Vec<_> = Provider::ALL.iter().map(|p| p.program()).collect();
    let options: String = all_settings()
        .map(|(_, s)| {
            let choices = match s.options {
                [only] => format!("{only} (default)"),
                [first, middle @ .., last] => {
                    let middle: String = middle.iter().map(|o| format!(", {o}")).collect();
                    format!("{first} (default){middle} or {last}")
                }
                [] => String::new(),
            };
            format!("  {:<31}{choices}\n", format!("{} {}", s.flag, s.metavar))
        })
        .collect();
    let notes: String = Provider::ALL
        .iter()
        .filter_map(|p| p.client().settings_note())
        .map(|note| format!("{note}\n"))
        .collect();
    texts::fill(
        texts::USAGE,
        &[
            ("providers", &ids.join("|")),
            ("client_options", &options),
            ("client_notes", &notes),
        ],
    )
}

mod forms;
pub(crate) use forms::{Forms, cycle_setting};

mod render;
pub(crate) use render::render_forms;
