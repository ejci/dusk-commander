//! M5 exit criterion: file names with shell metacharacters can't inject commands, in argv
//! templates or in `shell = true` mode (SPEC §2.6, §5).

use std::path::{Path, PathBuf};

use dusk_core::IoRuntime;
use dusk_core::custom_commands::{Placeholders, run};

/// Names that would run `touch <marker>` if any of them reached a shell unquoted.
const HOSTILE: &[&str] = &[
    "a; touch pwned1",
    "$(touch pwned2)",
    "`touch pwned3`",
    "b' ; touch pwned4 ; '",
    "c\" ; touch pwned5 ; \"",
    "d && touch pwned6",
    "e | touch pwned7",
    "f\ntouch pwned8",
    "-rf",
    "g > pwned9",
];

fn setup() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    IoRuntime::init();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let files: Vec<PathBuf> = HOSTILE
        .iter()
        .map(|n| {
            let p = root.join(n);
            std::fs::write(&p, b"1\n").unwrap();
            p
        })
        .collect();
    (dir, root, files)
}

fn assert_no_markers(root: &Path) {
    let names: Vec<String> =
        std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!names.iter().any(|n| n.starts_with("pwned")), "a command was injected: {names:?}");
    assert_eq!(names.len(), HOSTILE.len(), "files appeared or vanished: {names:?}");
}

#[test]
fn argv_templates_pass_names_as_whole_arguments() {
    let (_dir, root, files) = setup();
    let values = Placeholders { dir: Some(root.clone()), selected: files.clone(), ..Default::default() };
    // `wc -l -- <files>` would fail if any name were split; `--` keeps `-rf` a file name.
    let argv =
        values.expand_argv(&["/usr/bin/wc".into(), "-l".into(), "--".into(), "{selected_files}".into()]).unwrap();
    assert_eq!(argv.len(), 3 + HOSTILE.len());
    let done = IoRuntime::handle().block_on(run(argv, root.clone())).unwrap();
    assert_eq!(done.code, Some(0), "{:?}", done.last_line);
    assert!(done.last_line.unwrap().contains(&format!("{} total", HOSTILE.len())));
    // `{name}` inside a larger argument stays one argument too.
    for f in &files {
        let values = Placeholders { dir: Some(root.clone()), file: Some(f.clone()), ..Default::default() };
        let argv = values.expand_argv(&["/bin/echo".into(), "x{name}x".into()]).unwrap();
        assert_eq!(argv.len(), 2);
        let done = IoRuntime::handle().block_on(run(argv, root.clone())).unwrap();
        assert_eq!(done.code, Some(0));
    }
    assert_no_markers(&root);
}

#[test]
fn shell_mode_quotes_every_value() {
    let (_dir, root, files) = setup();
    let values = Placeholders { dir: Some(root.clone()), selected: files.clone(), ..Default::default() };
    let line = values.expand_shell("cat -- {selected_files} | wc -l").unwrap();
    let done = IoRuntime::handle().block_on(run(vec!["/bin/sh".into(), "-c".into(), line], root.clone())).unwrap();
    assert_eq!(done.code, Some(0), "{:?}", done.last_line);
    assert_eq!(done.last_line.as_deref(), Some(HOSTILE.len().to_string().as_str()));
    for f in &files {
        let values = Placeholders { dir: Some(root.clone()), file: Some(f.clone()), ..Default::default() };
        let line = values.expand_shell("test -f {file} && echo ok {name}").unwrap();
        let done = IoRuntime::handle().block_on(run(vec!["/bin/sh".into(), "-c".into(), line], root.clone())).unwrap();
        assert_eq!(done.code, Some(0), "{f:?}: {:?}", done.last_line);
    }
    assert_no_markers(&root);
}

/// M9 Command Runner: lines stream as they come (stderr marked), a waiting prompt is
/// reported, and Stop ends the command and what it started.
#[test]
fn output_streams_prompts_show_and_stop_works() {
    use dusk_core::custom_commands::{RunEvent, start};
    IoRuntime::init();
    let rt = IoRuntime::handle();
    let sh = |script: &str| vec!["/bin/sh".into(), "-c".into(), script.into()];
    let dir = std::env::temp_dir();

    rt.block_on(async {
        let (_, mut rx) =
            start(sh("echo one; echo two >&2; printf '\\033[32mgreen\\033[0m\\n'; exit 3"), dir.clone()).await.unwrap();
        let mut lines = Vec::new();
        let mut exit = None;
        while let Some(e) = rx.recv().await {
            match e {
                RunEvent::Line { text, stderr } => lines.push((text, stderr)),
                RunEvent::Exited(f) => exit = Some(f),
                RunEvent::Prompt { .. } => {}
            }
        }
        lines.sort(); // stdout and stderr are read separately
        assert_eq!(lines, vec![("green".into(), false), ("one".into(), false), ("two".into(), true)]);
        let exit = exit.unwrap();
        assert_eq!(exit.code, Some(3));
        assert_eq!(exit.last_line.as_deref(), Some("two"));

        // A partial line left waiting (as `read` with a prompt would) is reported.
        let (running, mut rx) = start(sh("printf 'Continue? [y/N] '; sleep 30"), dir.clone()).await.unwrap();
        let mut prompt = None;
        while let Some(e) = rx.recv().await {
            match e {
                RunEvent::Prompt { text, .. } => {
                    prompt = Some(text);
                    let started = std::time::Instant::now();
                    running.stop();
                    // Stop ends the shell and its `sleep` long before 30 s.
                    while let Some(e) = rx.recv().await {
                        if let RunEvent::Exited(f) = e {
                            assert_eq!(f.code, None, "killed by a signal");
                            assert!(started.elapsed() < std::time::Duration::from_secs(5));
                            break;
                        }
                    }
                    break;
                }
                RunEvent::Exited(_) => break,
                _ => {}
            }
        }
        assert_eq!(prompt.as_deref(), Some("Continue? [y/N] "));
    });
}
