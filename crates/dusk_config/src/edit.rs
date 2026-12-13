//! Comment-preserving writes to `config.toml` (SPEC §2.10): the Settings window and First
//! Launch change one key at a time through `toml_edit`, so comments, ordering and formatting
//! the user wrote stay exactly as they were.

use toml_edit::{DocumentMut, Item, Table, value};

/// A value for one key.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
    /// A list of strings, such as `panes.columns`.
    List(Vec<String>),
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.into())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Str(v)
    }
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum EditError {
    #[error("config.toml can't be read as TOML ({0}); fix it first")]
    Unparseable(String),
    #[error("`{0}` is not a table in config.toml")]
    NotATable(String),
    #[error("the change would make config.toml invalid: {0}")]
    Invalid(String),
}

/// Returns `text` with `key` (dotted, e.g. `general.restore_session`) set to `v`. Missing
/// tables are created. The result is checked against the schema before it is returned.
pub fn set(text: &str, key: &str, v: Value) -> Result<String, EditError> {
    let mut doc: DocumentMut =
        text.parse().map_err(|e: toml_edit::TomlError| EditError::Unparseable(e.message().into()))?;
    let mut parts: Vec<&str> = key.split('.').collect();
    let leaf = parts.pop().expect("split yields at least one part");
    let mut table: &mut Table = doc.as_table_mut();
    let mut path = String::new();
    for part in parts {
        if !path.is_empty() {
            path.push('.');
        }
        path.push_str(part);
        if !table.contains_key(part) {
            let mut t = Table::new();
            t.set_implicit(false);
            table.insert(part, Item::Table(t));
        }
        table = table.get_mut(part).and_then(Item::as_table_mut).ok_or_else(|| EditError::NotATable(path.clone()))?;
    }
    let new = match v {
        Value::Bool(b) => value(b),
        Value::Int(i) => value(i),
        Value::Str(s) => value(s),
        Value::List(items) => value(items.into_iter().collect::<toml_edit::Array>()),
    };
    match table.get_mut(leaf) {
        // Keep the decoration (trailing comment, spacing) of the existing value.
        Some(Item::Value(old)) => {
            let decor = old.decor().clone();
            *old = new.into_value().expect("built from a value");
            *old.decor_mut() = decor;
        }
        _ => {
            table.insert(leaf, new);
        }
    }
    let out = doc.to_string();
    crate::parse_config(&out, std::path::Path::new("config.toml")).map_err(|p| EditError::Invalid(p.message))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMENTED: &str = "# my settings\nschema_version = 1\n\n[general]\n# reopen tabs\nrestore_session = true   # keep this\nshow_hidden = false\n\n# the end\n";

    #[test]
    fn keeps_every_comment() {
        let out = set(COMMENTED, "general.restore_session", false.into()).unwrap();
        assert_eq!(out, COMMENTED.replace("restore_session = true", "restore_session = false"));
    }

    #[test]
    fn adds_missing_tables_and_keys() {
        let out = set(COMMENTED, "keymap.profile", "vim-modal".into()).unwrap();
        assert!(out.starts_with("# my settings\n"));
        assert!(out.contains("# the end\n"));
        assert!(out.contains("[keymap]\nprofile = \"vim-modal\"\n"), "{out}");
        let config = crate::parse_config(&out, std::path::Path::new("c")).unwrap().0;
        assert_eq!(config.keymap.profile, crate::KeymapProfile::VimModal);
    }

    #[test]
    fn writes_lists() {
        let v = Value::List(vec!["modified".into(), "size".into()]);
        let out = set(crate::TEMPLATE, "panes.columns", v).unwrap();
        let config = crate::parse_config(&out, std::path::Path::new("c")).unwrap().0;
        assert_eq!(config.panes.columns, vec![crate::Column::Modified, crate::Column::Size]);
    }

    #[test]
    fn refuses_values_the_schema_rejects() {
        assert!(matches!(set(COMMENTED, "keymap.profile", "emacs".into()), Err(EditError::Invalid(_))));
        assert!(matches!(set("[general\n", "general.show_hidden", true.into()), Err(EditError::Unparseable(_))));
    }

    #[test]
    fn the_template_survives_edits() {
        let out = set(crate::TEMPLATE, "general.appearance", "dark".into()).unwrap();
        let comments = |s: &str| s.lines().filter(|l| l.trim_start().starts_with('#')).count();
        assert_eq!(comments(&out), comments(crate::TEMPLATE));
    }
}
