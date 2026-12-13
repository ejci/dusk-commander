//! Syntax highlighting for code previews with `tree-sitter-highlight`. CPU work: call it from
//! `spawn_blocking`, never from the UI thread.

use std::ops::Range;
use std::sync::OnceLock;

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// Highlight classes; each has a theme token (`syntax_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Highlight {
    Keyword,
    String,
    Number,
    Comment,
    Function,
    Type,
    Property,
    Punctuation,
}

/// One line of text with highlighted byte ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyledLine {
    pub text: String,
    pub spans: Vec<(Range<usize>, Highlight)>,
}

/// Capture names we ask tree-sitter for, and the class each one maps to. A configured name
/// matches every capture that starts with it (`function` matches `function.method`).
const NAMES: &[(&str, Highlight)] = &[
    ("keyword", Highlight::Keyword),
    ("string", Highlight::String),
    ("escape", Highlight::String),
    ("number", Highlight::Number),
    ("boolean", Highlight::Number),
    ("constant", Highlight::Number),
    ("comment", Highlight::Comment),
    ("function", Highlight::Function),
    ("constructor", Highlight::Function),
    ("type", Highlight::Type),
    ("tag", Highlight::Type),
    ("property", Highlight::Property),
    ("attribute", Highlight::Property),
    ("label", Highlight::Property),
    ("punctuation", Highlight::Punctuation),
    ("operator", Highlight::Punctuation),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Rust,
    JavaScript,
    TypeScript,
    Tsx,
    Python,
    Json,
    Bash,
    Go,
    C,
    Css,
    Html,
    Toml,
    Yaml,
}

const ALL: [Language; 13] = [
    Language::Rust,
    Language::JavaScript,
    Language::TypeScript,
    Language::Tsx,
    Language::Python,
    Language::Json,
    Language::Bash,
    Language::Go,
    Language::C,
    Language::Css,
    Language::Html,
    Language::Toml,
    Language::Yaml,
];

impl Language {
    /// Picks a language from a file name.
    pub fn detect(file_name: &str) -> Option<Self> {
        let lower = file_name.to_ascii_lowercase();
        match lower.as_str() {
            "cargo.lock" | "pipfile" | "poetry.lock" => return Some(Self::Toml),
            ".bashrc" | ".bash_profile" | ".zshrc" | ".zprofile" | ".profile" | ".zshenv" => return Some(Self::Bash),
            _ => {}
        }
        let ext = lower.rsplit_once('.')?.1;
        Some(match ext {
            "rs" => Self::Rust,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "py" | "pyi" => Self::Python,
            "json" | "jsonc" | "json5" | "webmanifest" => Self::Json,
            "sh" | "bash" | "zsh" | "command" => Self::Bash,
            "go" => Self::Go,
            "c" | "h" => Self::C,
            "css" => Self::Css,
            "html" | "htm" | "xhtml" | "xml" | "plist" => Self::Html,
            "toml" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            _ => return None,
        })
    }

    /// Picks a language from a Markdown code fence (```rust).
    pub fn from_fence(tag: &str) -> Option<Self> {
        let tag = tag.split([',', ' ']).next().unwrap_or_default().to_ascii_lowercase();
        match tag.as_str() {
            "rust" => Some(Self::Rust),
            "javascript" | "jsx" => Some(Self::JavaScript),
            "typescript" => Some(Self::TypeScript),
            "python" => Some(Self::Python),
            "shell" | "console" | "sh" | "bash" | "zsh" => Some(Self::Bash),
            "golang" => Some(Self::Go),
            "yaml" | "yml" => Some(Self::Yaml),
            other => Self::detect(&format!("x.{other}")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Tsx => "TSX",
            Self::Python => "Python",
            Self::Json => "JSON",
            Self::Bash => "Shell",
            Self::Go => "Go",
            Self::C => "C",
            Self::Css => "CSS",
            Self::Html => "HTML",
            Self::Toml => "TOML",
            Self::Yaml => "YAML",
        }
    }

    fn config(self) -> Option<&'static HighlightConfiguration> {
        static CONFIGS: [OnceLock<Option<HighlightConfiguration>>; 13] = [const { OnceLock::new() }; 13];
        let ix = ALL.iter().position(|l| *l == self).expect("every language is in ALL");
        CONFIGS[ix].get_or_init(|| self.build_config()).as_ref()
    }

    fn build_config(self) -> Option<HighlightConfiguration> {
        let ts_js =
            || format!("{}\n{}", tree_sitter_typescript::HIGHLIGHTS_QUERY, tree_sitter_javascript::HIGHLIGHT_QUERY);
        let (language, highlights, injections): (tree_sitter::Language, String, &str) = match self {
            Self::Rust => (tree_sitter_rust::LANGUAGE.into(), tree_sitter_rust::HIGHLIGHTS_QUERY.into(), ""),
            Self::JavaScript => (
                tree_sitter_javascript::LANGUAGE.into(),
                format!("{}\n{}", tree_sitter_javascript::JSX_HIGHLIGHT_QUERY, tree_sitter_javascript::HIGHLIGHT_QUERY),
                "",
            ),
            Self::TypeScript => (tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), ts_js(), ""),
            Self::Tsx => (
                tree_sitter_typescript::LANGUAGE_TSX.into(),
                format!("{}\n{}", tree_sitter_javascript::JSX_HIGHLIGHT_QUERY, ts_js()),
                "",
            ),
            Self::Python => (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.into(), ""),
            Self::Json => (tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY.into(), ""),
            Self::Bash => (tree_sitter_bash::LANGUAGE.into(), tree_sitter_bash::HIGHLIGHT_QUERY.into(), ""),
            Self::Go => (tree_sitter_go::LANGUAGE.into(), tree_sitter_go::HIGHLIGHTS_QUERY.into(), ""),
            Self::C => (tree_sitter_c::LANGUAGE.into(), tree_sitter_c::HIGHLIGHT_QUERY.into(), ""),
            Self::Css => (tree_sitter_css::LANGUAGE.into(), tree_sitter_css::HIGHLIGHTS_QUERY.into(), ""),
            Self::Html => (tree_sitter_html::LANGUAGE.into(), tree_sitter_html::HIGHLIGHTS_QUERY.into(), ""),
            Self::Toml => (tree_sitter_toml_ng::LANGUAGE.into(), tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(), ""),
            Self::Yaml => (tree_sitter_yaml::LANGUAGE.into(), tree_sitter_yaml::HIGHLIGHTS_QUERY.into(), ""),
        };
        match HighlightConfiguration::new(language, self.name(), &highlights, injections, "") {
            Ok(mut config) => {
                let names: Vec<&str> = NAMES.iter().map(|(n, _)| *n).collect();
                config.configure(&names);
                Some(config)
            }
            Err(e) => {
                tracing::warn!(language = self.name(), error = %e, "highlight query failed to compile");
                None
            }
        }
    }
}

/// Splits `source` into lines, highlighted when `language` is known and parses. Tabs become
/// four spaces and lines longer than `max_line` characters are cut.
pub fn highlight(source: &str, language: Option<Language>, max_line: usize) -> Vec<StyledLine> {
    let source = source.replace('\t', "    ").replace("\r\n", "\n");
    let mut lines: Vec<StyledLine> =
        source.split('\n').map(|l| StyledLine { text: l.to_string(), spans: Vec::new() }).collect();
    if source.ends_with('\n') {
        lines.pop();
    }
    if let Some(config) = language.and_then(Language::config) {
        let mut highlighter = Highlighter::new();
        if let Ok(events) = highlighter.highlight(config, source.as_bytes(), None, None, |_| None) {
            let starts: Vec<usize> = std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect();
            let mut stack: Vec<Highlight> = Vec::new();
            for event in events {
                match event {
                    Ok(HighlightEvent::HighlightStart(h)) => stack.push(NAMES[h.0].1),
                    Ok(HighlightEvent::HighlightEnd) => {
                        stack.pop();
                    }
                    Ok(HighlightEvent::Source { start, end }) => {
                        let Some(&class) = stack.last() else { continue };
                        let mut line = starts.partition_point(|&s| s <= start) - 1;
                        let mut from = start;
                        while from < end && line < lines.len() {
                            let line_start = starts[line];
                            let line_end = line_start + lines[line].text.len();
                            let to = end.min(line_end);
                            if to > from {
                                lines[line].spans.push((from - line_start..to - line_start, class));
                            }
                            line += 1;
                            from = starts.get(line).copied().unwrap_or(end);
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }
    for line in &mut lines {
        if line.text.chars().count() > max_line {
            let cut = line.text.char_indices().nth(max_line).map(|(i, _)| i).unwrap_or(line.text.len());
            line.text.truncate(cut);
            line.text.push('…');
            line.spans.retain_mut(|(r, _)| {
                r.end = r.end.min(cut);
                r.start < r.end
            });
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_compiles_its_queries() {
        for lang in ALL {
            assert!(lang.config().is_some(), "{} highlight query failed", lang.name());
        }
    }

    #[test]
    fn rust_gets_keywords_strings_and_comments() {
        let lines = highlight("fn main() {\n    let s = \"hi\"; // greet\n}\n", Some(Language::Rust), 1000);
        assert_eq!(lines.len(), 3);
        let class_of = |line: &StyledLine, text: &str| {
            let at = line.text.find(text).unwrap();
            line.spans.iter().find(|(r, _)| r.start <= at && at < r.end).map(|(_, h)| *h)
        };
        assert_eq!(class_of(&lines[0], "fn"), Some(Highlight::Keyword));
        assert_eq!(class_of(&lines[1], "\"hi\""), Some(Highlight::String));
        assert_eq!(class_of(&lines[1], "// greet"), Some(Highlight::Comment));
    }

    #[test]
    fn multi_line_tokens_are_split_per_line() {
        let lines = highlight("/* a\nb */ x", Some(Language::C), 1000);
        assert_eq!(lines[0].spans, vec![(0..4, Highlight::Comment)]);
        assert_eq!(lines[1].spans.first(), Some(&(0..4, Highlight::Comment)));
    }

    #[test]
    fn detection() {
        assert_eq!(Language::detect("main.RS"), Some(Language::Rust));
        assert_eq!(Language::detect("Cargo.lock"), Some(Language::Toml));
        assert_eq!(Language::detect("README"), None);
        assert_eq!(Language::from_fence("rust,ignore"), Some(Language::Rust));
        assert_eq!(Language::from_fence("ts"), Some(Language::TypeScript));
    }

    #[test]
    fn long_lines_are_cut_on_a_char_boundary() {
        let lines = highlight("ééééé", None, 3);
        assert_eq!(lines[0].text, "ééé…");
    }
}
