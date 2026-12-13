//! `keymap.toml`: context-scoped overrides on top of the profile chosen in `config.toml`
//! (`keymap.profile`). Which contexts and actions exist is up to `dusk_ui`; this module only
//! reads the file.
//!
//! ```toml
//! schema_version = 1
//!
//! [FilePane]
//! "cmd-k r" = "Reload"      # bind an action (names as in the Command Palette's list)
//! "cmd-r" = false           # remove a built-in binding
//! ```

use std::path::Path;

use crate::{Problem, SCHEMA_VERSION};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyOverride {
    pub context: String,
    pub chord: String,
    /// `None` removes the binding.
    pub action: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeymapFile {
    pub overrides: Vec<KeyOverride>,
}

pub fn parse(text: &str, file: &Path) -> Result<(KeymapFile, Vec<Problem>), Problem> {
    let table: toml::Table = toml::from_str(text).map_err(|e| Problem::from_toml(file, text, &e))?;
    let mut problems = Vec::new();
    let mut overrides = Vec::new();
    match table.get("schema_version") {
        Some(toml::Value::Integer(v)) if *v == SCHEMA_VERSION => {}
        Some(toml::Value::Integer(v)) if *v > SCHEMA_VERSION => {
            return Err(Problem::error(
                file,
                format!("schema_version {v} is newer than this Dusk Commander understands"),
            ));
        }
        Some(other) => problems.push(Problem::warning(file, format!("unexpected schema_version {other}"))),
        None => problems.push(Problem::warning(file, format!("add `schema_version = {SCHEMA_VERSION}` at the top"))),
    }
    for (context, value) in &table {
        if context == "schema_version" {
            continue;
        }
        let Some(bindings) = value.as_table() else {
            problems.push(Problem::warning(file, format!("`{context}` should be a table like [{context}]")));
            continue;
        };
        for (chord, action) in bindings {
            let action = match action {
                toml::Value::String(s) => Some(s.clone()),
                toml::Value::Boolean(false) => None,
                other => {
                    problems.push(Problem::warning(
                        file,
                        format!("[{context}] \"{chord}\": expected an action name or false, got {other}"),
                    ));
                    continue;
                }
            };
            overrides.push(KeyOverride { context: context.clone(), chord: chord.clone(), action });
        }
    }
    Ok((KeymapFile { overrides }, problems))
}

/// Written when the user opens `keymap.toml` from Settings and it doesn't exist yet.
pub const TEMPLATE: &str = r#"# Dusk Commander key bindings. These override the profile chosen in config.toml (keymap.profile).
# Contexts: Workspace, FilePane, QuickSelect, Detail, DirCompare, Docker, DockerLogFilter, Git,
# AiConfig, Scripts, Packages, Terminal, Modal, Palette, TextInput.
# Action names (e.g. "Reload" for the palette's "View: Reload") are listed in
# https://github.com/ejci/dusk-commander/blob/main/docs/reference/commands.md
# A value of false removes a built-in binding. Chords look like "cmd-shift-p" or "cmd-k r".
schema_version = 1

# [FilePane]
# "cmd-k r" = "Reload"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_overrides_and_removals() {
        let text = "schema_version = 1\n[FilePane]\n\"cmd-k r\" = \"Reload\"\n\"cmd-r\" = false\n\"x\" = 3\n";
        let (k, problems) = parse(text, Path::new("keymap.toml")).unwrap();
        assert_eq!(k.overrides.len(), 2);
        assert_eq!(k.overrides[0].action.as_deref(), Some("Reload"));
        assert_eq!(k.overrides[1].action, None);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn template_parses_without_problems() {
        let (k, problems) = parse(TEMPLATE, Path::new("keymap.toml")).unwrap();
        assert!(k.overrides.is_empty());
        assert!(problems.is_empty(), "{problems:?}");
    }
}
