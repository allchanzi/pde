pub mod discovery;
pub mod dotenv;
pub mod interpolate;
pub mod model;
pub mod parser;
pub mod request;
pub mod scripts;

pub use discovery::{discover, resolve_root, retain_changed};
pub use dotenv::{
    is_gitignored_file as dotenv_file_is_gitignored, store_file as store_dotenv_file,
};
pub use interpolate::MissingVar;
pub use interpolate::VarContext;
pub use interpolate::{process_env_name, process_env_references};
pub use model::{
    BodyMode, Collection, Entry, Environment, Mapping, MappingTarget, Method, Node, Request,
    RequestExample,
};
pub use request::{PreparedRequest, prepare};
pub use scripts::{
    apply_mapping, mapping_expr_to_string, parse_mapping_expr, render_post_response_block,
    store_collection_mappings, store_request_mappings,
};

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

/// Rewrite the `vars` and `vars:secret` blocks of an environment file; other blocks
/// (`color`, Bruno v4 `externalSecrets`, …) are kept as written.
pub fn store_environment(path: &Path, vars: &[Entry], secret_vars: &[String]) -> Result<()> {
    let mut block = String::from("vars {\n");
    for entry in vars {
        if entry.value.contains(['\n', '\r']) {
            bail!(
                "{} contains a newline and cannot be saved to a .bru file",
                entry.name
            );
        }
        block.push_str("  ");
        block.push_str(if entry.enabled { "" } else { "~" });
        block.push_str(&entry.name);
        block.push_str(": ");
        block.push_str(&entry.value);
        block.push('\n');
    }
    block.push('}');
    let secret = if secret_vars.is_empty() {
        String::new()
    } else {
        format!("vars:secret [\n  {}\n]", secret_vars.join("\n  "))
    };

    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    let out = scripts::replace_block(&raw, "vars", block);
    let out = scripts::replace_block(&out, "vars:secret", secret);
    fs::write(path, out).with_context(|| format!("writing {}", path.display()))
}
