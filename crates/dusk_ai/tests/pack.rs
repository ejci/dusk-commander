//! M5 exit criterion: secret files stay out of a pack by default, and the content guard finds
//! and redacts secrets in the files that go in (SPEC §2.6).

use std::sync::Arc;

use dusk_ai::pack::{Format, PackOptions, SkipReason, load, plan, render};
use dusk_ai::{Target, TokenLimits};
use dusk_vfs::{CancellationToken, LocalFs, VfsUri};

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

#[test]
fn secrets_stay_out_and_content_is_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("app");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let token = format!("ghp_{}", "aB3dE6gH9jK2mN5p".repeat(3));
    std::fs::write(root.join(".env"), format!("GITHUB_TOKEN={token}\n")).unwrap();
    std::fs::write(root.join("deploy.pem"), "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----\n").unwrap();
    std::fs::write(root.join("Cargo.lock"), "# lock\n").unwrap();
    std::fs::write(root.join("logo.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    std::fs::write(root.join("big.txt"), "x\n".repeat(600)).unwrap();
    std::fs::write(root.join("src/main.rs"), format!("fn main() {{ let t = \"{token}\"; }}\n")).unwrap();
    std::fs::write(root.join("README.md"), "# App\n").unwrap();

    let fs = Arc::new(LocalFs);
    let base = VfsUri::local(root.as_path());
    let options = PackOptions {
        skip_generated: true,
        respect_ignore: true,
        limits: TokenLimits { file_cap: 1000, total_cap: 1 << 20 },
    };
    let targets = vec![Target { uri: base.clone(), is_dir: true }];
    let p = rt().block_on(plan(fs.clone(), base.clone(), targets, options, CancellationToken::new())).unwrap();

    let included: Vec<&str> = p.included.iter().map(|f| f.rel.as_str()).collect();
    assert_eq!(included.len(), 2, "{included:?}");
    assert!(included.contains(&"src/main.rs") && included.contains(&"README.md"));
    let skipped: Vec<(&str, SkipReason)> = p.skipped.iter().map(|s| (s.rel.as_str(), s.reason)).collect();
    assert_eq!(
        skipped,
        vec![
            (".env", SkipReason::Secret),
            ("deploy.pem", SkipReason::Secret),
            ("Cargo.lock", SkipReason::Lockfile),
            ("logo.png", SkipReason::Binary),
            ("big.txt", SkipReason::TooLarge),
        ]
    );

    // The token in main.rs is found; the default copy redacts it.
    assert_eq!(p.findings(), 1);
    let redacted = render("app", &p.included, Format::Xml, true, true);
    assert!(!redacted.contains(&token), "{redacted}");
    assert!(redacted.contains("[REDACTED GitHub token]"));
    assert!(render("app", &p.included, Format::Xml, true, false).contains(&token));

    // "Include once" reads a secret file explicitly; its content is scanned too.
    let env = p.skipped.iter().find(|s| s.rel == ".env").unwrap();
    let loaded = rt().block_on(load(fs, env, 1000, CancellationToken::new())).unwrap();
    assert_eq!(loaded.findings.len(), 1);
    let out = render("app", &[loaded], Format::Markdown, false, true);
    assert!(!out.contains(&token));
}

#[test]
fn gitignore_can_be_turned_off_per_pack() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join(".gitignore"), "build/\n").unwrap();
    std::fs::write(root.join("build/out.txt"), "generated output\n").unwrap();
    std::fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
    let fs = Arc::new(LocalFs);
    let base = VfsUri::local(root.as_path());
    let files = |respect_ignore| {
        let options = PackOptions {
            skip_generated: true,
            respect_ignore,
            limits: TokenLimits { file_cap: 1000, total_cap: 1 << 20 },
        };
        let target = vec![Target { uri: base.clone(), is_dir: true }];
        let p = rt().block_on(plan(fs.clone(), base.clone(), target, options, CancellationToken::new())).unwrap();
        let mut v: Vec<String> = p.included.iter().map(|f| f.rel.clone()).collect();
        v.sort();
        v
    };
    assert_eq!(files(true), [".gitignore", "main.rs"]);
    assert_eq!(files(false), [".gitignore", "build/out.txt", "main.rs"]);
}
