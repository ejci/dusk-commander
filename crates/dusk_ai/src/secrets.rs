//! Secrets in Copy as LLM Context (SPEC §2.6): file names that are left out by default, and a
//! content scan of the packed text (AWS keys, GitHub tokens, private key blocks, JWTs, ...)
//! with one-click redaction.
//!
//! A [`Finding`] holds a byte range into the scanned text and never a copy of the secret, so
//! nothing here can end up in a log.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;

/// Whether a file name is a secret by convention: `.env*`, keys and certificates, credential
/// files. Templates such as `.env.example` are not.
pub fn is_secret_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const TEMPLATES: &[&str] = &[".example", ".sample", ".template", ".dist", ".defaults"];
    if lower == ".env" || lower.starts_with(".env.") {
        return !TEMPLATES.iter().any(|t| lower.ends_with(t));
    }
    if lower.ends_with(".env") {
        let stem = lower.strip_suffix(".env").unwrap_or("");
        return !TEMPLATES.iter().any(|t| stem == &t[1..] || stem.ends_with(t));
    }
    const NAMES: &[&str] = &[
        ".npmrc",
        ".pypirc",
        ".netrc",
        "_netrc",
        ".git-credentials",
        ".htpasswd",
        ".pgpass",
        "credentials",
        "credentials.json",
        "credentials.yml",
        "credentials.yaml",
        "kubeconfig",
        "secrets.json",
        "secrets.yml",
        "secrets.yaml",
        "id_rsa",
        "id_dsa",
        "id_ecdsa",
        "id_ed25519",
        "id_ecdsa_sk",
        "id_ed25519_sk",
    ];
    const EXTENSIONS: &[&str] =
        &[".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".asc", ".gpg", ".ovpn", ".tfstate"];
    NAMES.contains(&lower.as_str())
        || EXTENSIONS.iter().any(|e| lower.ends_with(e))
        || lower.ends_with(".tfvars")
        || lower.starts_with("service-account") && lower.ends_with(".json")
}

/// What kind of secret a [`Finding`] looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    PrivateKey,
    AwsAccessKey,
    AwsSecretKey,
    GitHubToken,
    GitLabToken,
    SlackToken,
    StripeKey,
    GoogleApiKey,
    OpenAiKey,
    AnthropicKey,
    Jwt,
    /// `password = "..."`, `api_key: "..."` with a random-looking value.
    Assignment,
}

impl SecretKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::PrivateKey => "private key",
            Self::AwsAccessKey => "AWS access key",
            Self::AwsSecretKey => "AWS secret key",
            Self::GitHubToken => "GitHub token",
            Self::GitLabToken => "GitLab token",
            Self::SlackToken => "Slack token",
            Self::StripeKey => "Stripe key",
            Self::GoogleApiKey => "Google API key",
            Self::OpenAiKey => "OpenAI key",
            Self::AnthropicKey => "Anthropic key",
            Self::Jwt => "JWT",
            Self::Assignment => "password or key",
        }
    }
}

/// A suspected secret: `range` is the part to redact, `line` is 1-based.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: SecretKind,
    pub range: std::ops::Range<usize>,
    pub line: usize,
}

struct Rule {
    kind: SecretKind,
    re: Regex,
    /// The capture group to redact (0 = the whole match).
    group: usize,
    /// Minimum Shannon entropy (bits per char) of the redacted part, to skip placeholders.
    min_entropy: f64,
    /// The redacted part must contain a digit (unquoted values: keeps code such as
    /// `token = self.next_token_from_stream()` from counting).
    needs_digit: bool,
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |kind, pattern: &str, group, min_entropy| Rule {
        kind,
        re: Regex::new(pattern).expect("secret patterns compile"),
        group,
        min_entropy,
        needs_digit: false,
    };
    vec![
        rule(
            SecretKind::PrivateKey,
            r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----[\s\S]*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----",
            0,
            0.0,
        ),
        rule(SecretKind::AwsAccessKey, r"\b(?:AKIA|ASIA|ABIA|ACCA)[0-9A-Z]{16}\b", 0, 3.0),
        rule(
            SecretKind::AwsSecretKey,
            r#"(?i)aws.{0,24}(?:secret|private).{0,24}?[=:]\s*["']?([A-Za-z0-9/+]{40})(?:["'\s]|$)"#,
            1,
            4.0,
        ),
        rule(SecretKind::GitHubToken, r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}\b", 0, 3.0),
        rule(SecretKind::GitHubToken, r"\bgithub_pat_[A-Za-z0-9_]{60,}\b", 0, 3.0),
        rule(SecretKind::GitLabToken, r"\bglpat-[A-Za-z0-9_-]{20,}\b", 0, 3.0),
        rule(SecretKind::SlackToken, r"\bxox[abposr]-[A-Za-z0-9-]{10,}\b", 0, 3.0),
        rule(SecretKind::StripeKey, r"\b(?:sk|rk)_live_[A-Za-z0-9]{20,}\b", 0, 3.0),
        rule(SecretKind::GoogleApiKey, r"\bAIza[0-9A-Za-z_-]{35}\b", 0, 3.0),
        rule(SecretKind::AnthropicKey, r"\bsk-ant-[A-Za-z0-9_-]{32,}\b", 0, 3.5),
        rule(SecretKind::OpenAiKey, r"\bsk-(?:proj-|svcacct-|admin-)?[A-Za-z0-9_-]{32,}\b", 0, 3.5),
        rule(SecretKind::Jwt, r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{16,}\b", 0, 3.0),
        rule(
            SecretKind::Assignment,
            r#"(?i)\b[a-z0-9_.-]*(?:password|passwd|pwd|secret|api[_-]?key|access[_-]?key|auth[_-]?token|client[_-]?secret|private[_-]?key|token)[a-z0-9_.-]*["']?\s*[:=]\s*["']([^"'\s]{12,})["']"#,
            1,
            3.5,
        ),
        rule(
            SecretKind::Assignment,
            r#"(?i)\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis|rediss|amqp|amqps|https?)://[^/\s:@]+:([^/\s@]{8,})@"#,
            1,
            3.0,
        ),
        Rule {
            needs_digit: true,
            ..rule(
                SecretKind::Assignment,
                r#"(?im)\b[a-z0-9_.-]*(?:password|passwd|pwd|secret|api[_-]?key|access[_-]?key|auth[_-]?token|client[_-]?secret|private[_-]?key|token)\s*[:=]\s*([A-Za-z0-9_+/=.~!@$%^&*-]{16,})(?:[\s;,#]|$)"#,
                1,
                3.7,
            )
        },
    ]
});

/// Shannon entropy in bits per character.
fn entropy(s: &str) -> f64 {
    let mut counts = [0u32; 256];
    for b in s.bytes() {
        counts[b as usize] += 1;
    }
    let n = s.len() as f64;
    counts.iter().filter(|&&c| c > 0).map(|&c| c as f64 / n).map(|p| -p * p.log2()).sum()
}

/// Suspected secrets in `text`, in order, without overlaps.
pub fn scan(text: &str) -> Vec<Finding> {
    let mut found: Vec<(SecretKind, std::ops::Range<usize>)> = Vec::new();
    for rule in RULES.iter() {
        for caps in rule.re.captures_iter(text) {
            let Some(m) = caps.get(rule.group) else { continue };
            if entropy(m.as_str()) < rule.min_entropy
                || (rule.needs_digit && !m.as_str().bytes().any(|b| b.is_ascii_digit()))
            {
                continue;
            }
            found.push((rule.kind, m.range()));
        }
    }
    // Earlier rules are more specific: keep the first finding that covers a range.
    let mut intervals: BTreeMap<usize, usize> = BTreeMap::new();
    let mut kept: Vec<(SecretKind, std::ops::Range<usize>)> = Vec::new();
    for (kind, range) in found {
        if range.start >= range.end {
            continue;
        }
        let overlap = intervals.range(..range.end).next_back().is_some_and(|(_, &end)| end > range.start);
        if !overlap {
            intervals.insert(range.start, range.end);
            kept.push((kind, range));
        }
    }
    kept.sort_by_key(|(_, r)| r.start);
    let mut line = 1;
    let mut pos = 0;
    kept.into_iter()
        .map(|(kind, range)| {
            line += text[pos..range.start].bytes().filter(|&b| b == b'\n').count();
            pos = range.start;
            Finding { kind, range, line }
        })
        .collect()
}

/// `text` with every finding replaced by `[REDACTED <kind>]`.
pub fn redact(text: &str, findings: &[Finding]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for f in findings {
        if f.range.start < pos {
            continue;
        }
        out.push_str(&text[pos..f.range.start]);
        out.push_str("[REDACTED ");
        out.push_str(f.kind.label());
        out.push(']');
        pos = f.range.end;
    }
    out.push_str(&text[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_names() {
        for n in [
            ".env",
            ".env.local",
            ".ENV.production",
            "prod.env",
            "server.pem",
            "AuthKey.p8",
            "id_ed25519",
            ".npmrc",
            "prod.tfvars",
            "cert.p12",
        ] {
            assert!(is_secret_name(n), "{n}");
        }
        for n in [
            ".env.example",
            ".env.sample",
            "example.env",
            "id_ed25519.pub",
            "main.rs",
            "environment.ts",
            "keyboard.rs",
            ".envrc",
        ] {
            assert!(!is_secret_name(n), "{n}");
        }
    }

    #[test]
    fn finds_unquoted_env_and_connection_url_secrets() {
        let unquoted = format!("API_KEY={}\n", "Qx9mR4pK2vN7bW3zT8cL");
        assert_eq!(scan(&unquoted).len(), 1);
        let url = format!("DATABASE_URL=postgres://app:{}@db.internal:5432/prod\n", "s9V!k2P#x7Qm");
        assert_eq!(scan(&url).len(), 1);
        // Code is not a secret.
        assert!(scan("let token = self.next_token_from_stream();\n").is_empty());
        assert!(scan("access_key: request_context_access_key_name,\n").is_empty());
    }

    // Test values are assembled at run time so this file doesn't trip secret scanners.
    fn fake(prefix: &str, body: &str, n: usize) -> String {
        format!("{prefix}{}", body.repeat(n))
    }

    #[test]
    fn finds_and_redacts_common_secrets() {
        let aws = fake("AKIA", "Q7ZK3M9P", 2);
        let gh = fake("ghp_", "aB3dE6gH9jK2mN5p", 3);
        let jwt = format!(
            "{}.{}.{}",
            fake("eyJ", "hbGciOiJIUzI1", 2),
            fake("eyJ", "zdWIiOiIxMjM0", 2),
            fake("", "SflKxwRJSMeKKF2QT4", 2)
        );
        let key =
            format!("-----BEGIN {0} KEY-----\nMIIEow{1}\n-----END {0} KEY-----", "RSA PRIVATE", "IBAAK".repeat(8));
        let text = format!(
            "fn main() {{}}\nlet id = \"{aws}\";\ntoken: {gh}\nAuthorization: Bearer {jwt}\n{key}\npassword = \"{}\"\n",
            "Xk9#vR2$mQ7!pL4z"
        );
        let found = scan(&text);
        let kinds: Vec<SecretKind> = found.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            vec![
                SecretKind::AwsAccessKey,
                SecretKind::GitHubToken,
                SecretKind::Jwt,
                SecretKind::PrivateKey,
                SecretKind::Assignment
            ]
        );
        assert_eq!(found.iter().map(|f| f.line).collect::<Vec<_>>(), vec![2, 3, 4, 5, 8]);
        let clean = redact(&text, &found);
        for secret in [&aws, &gh, &jwt, "MIIEow", "Xk9#vR2$mQ7!pL4z"] {
            assert!(!clean.contains(secret), "{secret} left in {clean}");
        }
        assert!(clean.contains("let id = \"[REDACTED AWS access key]\";"));
        assert!(clean.contains("password = \"[REDACTED password or key]\""));
        assert!(clean.starts_with("fn main() {}\n"));
    }

    #[test]
    fn placeholders_are_not_secrets() {
        let text = "password = \"changeme-changeme\"\napi_key: \"xxxxxxxxxxxxxxxxxxxx\"\ntoken = \"${TOKEN}\"\nlet secret = config.secret;\n";
        assert_eq!(scan(text), vec![]);
    }
}
