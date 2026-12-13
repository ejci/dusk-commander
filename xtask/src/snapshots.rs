//! `cargo xtask ui-snapshots [--update] [--no-build] [name…]`: layer 3 of the UI tests
//! (`docs/testing.md`). Plays every scenario in `ui-snapshots/scenarios/` in the real app
//! (release build), saves a picture at each `snapshot` step, and compares it with the
//! baseline in `ui-snapshots/baselines/`. `--update` accepts the new pictures as baselines.
//!
//! Fixtures are rebuilt for every run at a fixed path with fixed dates, the configuration and
//! support folders are throwaway, Docker sees only a dead test engine, and the Trash and the
//! pasteboard are redirected, `HOME` is a fixture folder, and hand-offs to other apps are
//! off, so a run never touches the user's files, settings or clipboard.
//! The window opens behind the app in use and doesn't take the keyboard.
//!
//! Results: `target/ui-snapshots/report.html` shows baseline, new picture and differences
//! side by side.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Fixtures live here, so the paths shown in pictures are the same on every run.
const ROOT: &str = "/tmp/duskc-ui-snapshots";
/// A pixel differs when a channel moves more than this (out of 255).
const CHANNEL_TOLERANCE: u8 = 40;
/// A picture fails when more than this share of its pixels differ.
const MAX_DIFFERENT: f64 = 0.002;
/// Every file in the fixtures has this modification time (`touch -t`).
const FIXED_TIME: &str = "202401151030";
const FIXED_DATE: &str = "2024-01-15T10:30:00+0000";
/// "Now" for the app, so "2 years ago" stays true (`DUSKC_FIXED_NOW`).
const FIXED_NOW: &str = "2026-06-01T12:00:00+00:00";

pub fn run(args: &[String]) -> Result<(), String> {
    let update = args.iter().any(|a| a == "--update");
    let build = !args.iter().any(|a| a == "--no-build");
    let only: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();

    let scenarios = list_scenarios(&only)?;
    if scenarios.is_empty() {
        return Err("no scenarios matched".into());
    }
    let binary = if build {
        build_release()?
    } else {
        std::fs::canonicalize("target/release/duskc").map_err(|e| format!("target/release/duskc: {e}"))?
    };
    let root = PathBuf::from(ROOT);
    let _ = std::fs::remove_dir_all(&root);
    make_fixtures(&root)?;

    let out = PathBuf::from("target/ui-snapshots");
    let actual = out.join("actual");
    let diffs = out.join("diff");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&actual).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&diffs).map_err(|e| e.to_string())?;
    let actual = std::fs::canonicalize(&actual).map_err(|e| e.to_string())?;
    let baselines = PathBuf::from("ui-snapshots/baselines");
    std::fs::create_dir_all(&baselines).map_err(|e| e.to_string())?;

    let mut results = Vec::new();
    for scenario in &scenarios {
        let name = scenario.file_stem().unwrap().to_string_lossy().into_owned();
        print!("{name}: ");
        let pictures = play(&binary, &Stage::tests(&root), scenario, &name, &actual)?;
        println!("{} picture{}", pictures.len(), if pictures.len() == 1 { "" } else { "s" });
        for picture in pictures {
            let base = baselines.join(&picture);
            let new = actual.join(&picture);
            let outcome = if update {
                std::fs::copy(&new, &base).map_err(|e| e.to_string())?;
                Outcome::Updated
            } else if !base.exists() {
                Outcome::New
            } else {
                compare(&base, &new, &diffs.join(&picture))?
            };
            println!("  {picture}: {}", outcome.label());
            results.push((picture, outcome));
        }
    }
    write_report(&out.join("report.html"), &results, &baselines, &actual, &diffs)?;
    let failed = results.iter().filter(|(_, o)| o.failed()).count();
    println!("\nreport: {}", std::fs::canonicalize(out.join("report.html")).map_err(|e| e.to_string())?.display());
    if failed > 0 {
        return Err(format!(
            "{failed} of {} pictures differ or are new; look at the report, then `cargo xtask ui-snapshots --update` to accept",
            results.len()
        ));
    }
    println!("all {} pictures match", results.len());
    Ok(())
}

enum Outcome {
    Same(f64),
    Different(f64),
    Size((u32, u32), (u32, u32)),
    New,
    Updated,
}

impl Outcome {
    fn failed(&self) -> bool {
        matches!(self, Outcome::Different(_) | Outcome::Size(..) | Outcome::New)
    }

    fn label(&self) -> String {
        match self {
            Outcome::Same(r) => format!("same ({:.3}% of pixels moved)", r * 100.),
            Outcome::Different(r) => format!("DIFFERENT ({:.3}% of pixels)", r * 100.),
            Outcome::Size(a, b) => format!("DIFFERENT size: baseline {}x{}, now {}x{}", a.0, a.1, b.0, b.1),
            Outcome::New => "NEW (no baseline yet)".into(),
            Outcome::Updated => "baseline updated".into(),
        }
    }
}

fn list_scenarios(only: &[&String]) -> Result<Vec<PathBuf>, String> {
    scenarios_in(Path::new("ui-snapshots/scenarios"), only)
}

pub(crate) fn scenarios_in(dir: &Path, only: &[&String]) -> Result<Vec<PathBuf>, String> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "scenario"))
        .filter(|p| {
            only.is_empty() || only.iter().any(|o| p.file_stem().is_some_and(|s| s.to_string_lossy() == o.as_str()))
        })
        .collect();
    out.sort();
    Ok(out)
}

/// `.` is the fixture root itself.
fn fixture_dir(fx: &Path, name: &str) -> PathBuf {
    if name == "." { fx.to_path_buf() } else { fx.join(name) }
}

/// Where a scenario plays: its folders, and how its pictures are taken.
pub(crate) struct Stage {
    /// Configuration, support, Trash and Docker folders for the runs.
    pub root: PathBuf,
    /// The folder `left` / `right` names are in.
    pub fx: PathBuf,
    /// `HOME` for the app.
    pub home: PathBuf,
    /// Pictures for the docs: full resolution, relative dates, transparent corners.
    pub showcase: bool,
}

impl Stage {
    fn tests(root: &Path) -> Self {
        Stage { root: root.to_path_buf(), fx: root.join("fx"), home: root.join("home"), showcase: false }
    }
}

pub(crate) fn build_release() -> Result<PathBuf, String> {
    println!("building the release app…");
    let status =
        Command::new("cargo").args(["build", "-q", "-p", "duskc", "--release"]).status().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("build failed".into());
    }
    std::fs::canonicalize("target/release/duskc").map_err(|e| format!("target/release/duskc: {e}"))
}

/// Runs one scenario in the app; returns the pictures it saved.
pub(crate) fn play(
    binary: &Path,
    stage: &Stage,
    scenario: &Path,
    name: &str,
    out: &Path,
) -> Result<Vec<String>, String> {
    let root = &stage.root;
    let text = std::fs::read_to_string(scenario).map_err(|e| e.to_string())?;
    let mut left = "files".to_string();
    let mut right = "files".to_string();
    let mut size = "1100x700".to_string();
    let mut appearance = "dark".to_string();
    let mut settings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        let (word, rest) = line.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
        match word {
            "left" => left = rest.to_string(),
            "right" => right = rest.to_string(),
            "size" => size = rest.to_string(),
            "appearance" => appearance = rest.to_string(),
            "set" => {
                // `set panes.folder_sizes = true`
                let (key, value) = rest.split_once('=').ok_or(format!("{name}: `set` needs key = value"))?;
                let (section, key) = key.trim().split_once('.').ok_or(format!("{name}: `set` needs section.key"))?;
                settings.entry(section.to_string()).or_default().push(format!("{} = {}", key.trim(), value.trim()));
            }
            _ => {}
        }
    }
    let fx = &stage.fx;
    settings.entry("general".into()).or_default().extend([
        "restore_session = false".to_string(),
        format!("start_left = \"{}\"", fixture_dir(fx, &left).display()),
        format!("start_right = \"{}\"", fixture_dir(fx, &right).display()),
        format!("appearance = \"{appearance}\""),
    ]);
    if !stage.showcase {
        settings.entry("panes".into()).or_default().push("date_format = \"iso\"".into());
    }
    let mut config = String::from("schema_version = 1\n");
    for (section, lines) in &settings {
        let _ = writeln!(config, "\n[{section}]");
        for l in lines {
            let _ = writeln!(config, "{l}");
        }
    }
    let cfg = root.join(format!("run/{name}/config"));
    let sup = root.join(format!("run/{name}/support"));
    for d in [&cfg, &sup] {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(cfg.join("config.toml"), config).map_err(|e| e.to_string())?;
    fixture_logs(&sup.join("Logs"), &stage.home)?;
    let scenario_out = out.join(format!(".{name}"));
    std::fs::create_dir_all(&scenario_out).map_err(|e| e.to_string())?;

    let mut command = Command::new(binary);
    if stage.showcase {
        command.env("DUSKC_SCENARIO_SHOWCASE", "1");
    }
    let mut child = command
        .current_dir(fx)
        .env("DUSKC_CONFIG_DIR", &cfg)
        .env("DUSKC_SUPPORT_DIR", &sup)
        .env("DUSKC_SCENARIO", std::fs::canonicalize(scenario).map_err(|e| e.to_string())?)
        .env("DUSKC_SCENARIO_OUT", &scenario_out)
        .env("DUSKC_SCENARIO_SIZE", &size)
        .env("DUSKC_TRASH_DIR", root.join("trash"))
        .env("DUSKC_PASTEBOARD", "duskc-ui-snapshots")
        .env("DUSKC_NO_HANDOFF", "1")
        .env("DUSKC_FIXED_NOW", FIXED_NOW)
        .env("DUSKC_FIXED_SYSTEM_INFO", "Dusk Commander=1.0.0;macOS=26.1 (25B78);Mac=Mac16,1 (aarch64);Memory=32 GB")
        .env("TZ", "UTC")
        // A fixture home: global AI config, SSH hosts and the like come from fixtures.
        .env("HOME", &stage.home)
        .env("DUSKC_DOCKER_DISCOVERY", "config")
        .env("DOCKER_CONFIG", root.join("docker"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            return Err(format!("{name}: the app did not finish within 90 s"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Ok(error) = std::fs::read_to_string(scenario_out.join("error.txt")) {
        return Err(format!("{name}: {error}"));
    }
    if !scenario_out.join("done").exists() {
        return Err(format!("{name}: the app quit before the scenario finished (crash?)"));
    }
    let mut pictures = Vec::new();
    for entry in std::fs::read_dir(&scenario_out).map_err(|e| e.to_string())?.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.ends_with(".png") {
            let target = format!("{name}--{file}");
            std::fs::rename(entry.path(), out.join(&target)).map_err(|e| e.to_string())?;
            pictures.push(target);
        }
    }
    let _ = std::fs::remove_dir_all(&scenario_out);
    pictures.sort();
    Ok(pictures)
}

struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn read_png(path: &Path) -> Result<Picture, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| format!("{}: {e}", path.display()))?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(format!("{}: unexpected indexed colour", path.display())),
    };
    Ok(Picture { width: info.width, height: info.height, rgba })
}

fn write_png(path: &Path, p: &Picture) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), p.width, p.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&p.rgba).map_err(|e| e.to_string())
}

/// Compares two pictures; writes a difference picture (the new one dimmed, changed pixels red).
fn compare(base: &Path, new: &Path, diff_path: &Path) -> Result<Outcome, String> {
    let a = read_png(base)?;
    let b = read_png(new)?;
    if (a.width, a.height) != (b.width, b.height) {
        return Ok(Outcome::Size((a.width, a.height), (b.width, b.height)));
    }
    let mut diff = Picture { width: b.width, height: b.height, rgba: Vec::with_capacity(b.rgba.len()) };
    let mut different = 0usize;
    for (pa, pb) in a.rgba.chunks(4).zip(b.rgba.chunks(4)) {
        let moved = pa.iter().zip(pb).take(3).any(|(x, y)| x.abs_diff(*y) > CHANNEL_TOLERANCE);
        if moved {
            different += 1;
            diff.rgba.extend([255, 0, 0, 255]);
        } else {
            let grey = ((pb[0] as u32 + pb[1] as u32 + pb[2] as u32) / 3 / 3) as u8;
            diff.rgba.extend([grey, grey, grey, 255]);
        }
    }
    let ratio = different as f64 / (a.width as f64 * a.height as f64);
    if different > 0 {
        write_png(diff_path, &diff)?;
    }
    Ok(if ratio > MAX_DIFFERENT { Outcome::Different(ratio) } else { Outcome::Same(ratio) })
}

fn write_report(
    path: &Path,
    results: &[(String, Outcome)],
    baselines: &Path,
    actual: &Path,
    diffs: &Path,
) -> Result<(), String> {
    let abs = |p: &Path| std::fs::canonicalize(p).map(|p| p.display().to_string()).unwrap_or_default();
    let mut html = String::from(
        "<!doctype html><meta charset=utf-8><title>UI snapshots</title><style>body{font:13px -apple-system;margin:20px;background:#1c1c1e;color:#ddd}h2{font-size:14px;margin:28px 0 6px}.bad{color:#ff6b6b}.ok{color:#7bd88f}.row{display:flex;gap:10px}.row div{flex:1}img{width:100%;border:1px solid #444}small{color:#999}</style><h1>UI snapshots</h1>",
    );
    for (name, outcome) in results {
        let class = if outcome.failed() { "bad" } else { "ok" };
        let _ = write!(html, "<h2 class={class}>{name}: {}</h2><div class=row>", outcome.label());
        for (label, file) in
            [("baseline", baselines.join(name)), ("now", actual.join(name)), ("differences", diffs.join(name))]
        {
            if file.exists() {
                let _ = write!(html, "<div><small>{label}</small><img src=\"file://{}\"></div>", abs(&file));
            }
        }
        html.push_str("</div>");
    }
    std::fs::write(path, html).map_err(|e| e.to_string())
}

pub(crate) fn write(root: &Path, rel: &str, text: &str) -> Result<(), String> {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))
}

fn git(dir: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new("git")
        .args(["-c", "user.name=Dusk Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_AUTHOR_DATE", FIXED_DATE)
        .env("GIT_COMMITTER_DATE", FIXED_DATE)
        .current_dir(dir)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr))) }
}

/// A log with a few problems and a crash report from the day before "now", for Report a Bug.
fn fixture_logs(dir: &Path, home: &Path) -> Result<(), String> {
    let log = format!(
        "2026-05-31T11:58:02Z  INFO duskc: app launched\n\
         2026-05-31T11:59:40Z  WARN dusk_vfs::local: listing took 2.4 s path={home}/Projects/web/node_modules\n\
         2026-05-31T12:00:01Z ERROR dusk_ui::jump: no match for typed path\n",
        home = home.display()
    );
    write(dir, "duskc.log", &log)?;
    let crash = "Dusk Commander 1.0.0 crashed\nthread: main\npanicked at crates/dusk_ui/src/jump.rs:479:46:\nindex out of bounds: the len is 0 but the index is 0\n\nbacktrace:\n   0: std::panicking::begin_panic_handler\n   1: dusk_ui::jump::Jump::render_row\n             at ./crates/dusk_ui/src/jump.rs:479:46\n   2: gpui::window::Window::draw\n";
    // 2026-05-31 12:00 UTC: a day before FIXED_NOW.
    write(dir, "crash-1780228800.log", crash)
}

/// The folders scenarios open: `fx/files`, `fx/web` (a pnpm project in Git), `fx/rs`
/// (a Cargo project), plus a dead Docker engine.
fn make_fixtures(root: &Path) -> Result<(), String> {
    let fx = root.join("fx");
    write(&fx, "files/a.txt", "alpha\nbeta\ngamma\n")?;
    write(&fx, "files/b.txt", "alpha\nBETA\ngamma\ndelta\n")?;
    write(&fx, "files/readme.md", "# Fixture\n\nA folder for UI snapshots.\n\n- one\n- two\n")?;
    write(&fx, "files/data.json", "{\n  \"name\": \"fixture\",\n  \"items\": [1, 2, 3]\n}\n")?;
    write(&fx, "files/main.rs", "fn main() {\n    println!(\"hello\");\n}\n")?;
    write(&fx, "files/sub/inner.txt", "inside\n")?;
    write(&fx, "files/.env", "API_KEY=not-a-real-key\n")?;
    // A second copy with differences, for folder compare.
    write(&fx, "files-b/a.txt", "alpha\nbeta\ngamma\n")?;
    write(&fx, "files-b/b.txt", "alpha\nbeta\ngamma\n")?;
    write(&fx, "files-b/c.txt", "only here\n")?;
    write(&fx, "files-b/sub/inner.txt", "inside\n")?;

    let lock = |react: &str, dep: &str| {
        format!(
            "lockfileVersion: '9.0'\n\npackages:\n\n  react@{react}:\n    resolution: {{integrity: sha512-a}}\n\n  {dep}:\n    resolution: {{integrity: sha512-c}}\n"
        )
    };
    write(
        &fx,
        "web/package.json",
        "{\n  \"name\": \"web\",\n  \"packageManager\": \"pnpm@9.12.0\",\n  \"scripts\": { \"dev\": \"vite\", \"hello\": \"echo hello\", \"build\": \"vite build\" },\n  \"dependencies\": { \"react\": \"^18.2.0\", \"zod\": \"^3.23.0\" },\n  \"devDependencies\": { \"vite\": \"^5.4.0\" }\n}\n",
    )?;
    write(&fx, "web/.nvmrc", "22.11.0\n")?;
    write(&fx, "web/.gitignore", "node_modules\ndist\n")?;
    write(&fx, "web/src/main.ts", "export const answer = 42;\n")?;
    write(&fx, "web/pnpm-lock.yaml", &lock("18.2.0", "loose-envify@1.4.0"))?;
    write(
        &fx,
        "web/node_modules/react/package.json",
        "{\"name\":\"react\",\"version\":\"18.2.0\",\"description\":\"React\",\"license\":\"MIT\"}",
    )?;
    write(&fx, "web/dist/index.js", "console.log(1)\n")?;
    let web = fx.join("web");
    git(&web, &["init", "-q"])?;
    git(&web, &["add", "-A"])?;
    git(&web, &["commit", "-qm", "First commit"])?;
    write(&fx, "web/pnpm-lock.yaml", &lock("18.3.1", "zod@3.23.8"))?;
    git(&web, &["commit", "-qam", "Bump react, add zod"])?;
    write(&fx, "web/pnpm-lock.yaml", &lock("18.3.1", "zod@3.24.1"))?;
    write(&fx, "web/notes.txt", "untracked\n")?;

    write(&fx, "web/CLAUDE.md", "# Web\n\nUse pnpm. Run `pnpm test` before committing.\n")?;
    write(&fx, "web/AGENTS.md", "# Web\n\nUse pnpm.\n")?;
    write(&fx, "web/.claude/settings.json", "{\n  \"permissions\": { \"allow\": [\"Bash(pnpm test)\"] }\n}\n")?;
    write(&fx, "web/.claude/commands/release.md", "---\ndescription: Cut a release\n---\nBump the version.\n")?;
    write(root, "home/.claude/CLAUDE.md", "# Global\n\nBe brief.\n")?;
    write(
        &fx,
        "rs/Cargo.toml",
        "[package]\nname = \"rs\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nserde = \"1\"\n",
    )?;
    write(&fx, "rs/src/main.rs", "fn main() {}\n")?;
    write(&fx, "rs/target/debug/rs", &"0".repeat(20_000))?;

    // Fixed modification times everywhere, so dates in pictures never change.
    let status = Command::new("find")
        .env("TZ", "UTC")
        .arg(&fx)
        .args(["-not", "-path", "*/.git/*", "-exec", "touch", "-h", "-t", FIXED_TIME, "{}", "+"])
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("touch failed".into());
    }

    // Docker: one engine whose socket is a plain file, so the view shows its error state.
    let docker = root.join("docker");
    let dead = docker.join("dead.sock");
    write(&docker, "dead.sock", "")?;
    let meta =
        format!("{{\"Name\":\"test-engine\",\"Endpoints\":{{\"docker\":{{\"Host\":\"unix://{}\"}}}}}}", dead.display());
    write(&docker, "contexts/meta/test/meta.json", &meta)?;
    std::fs::create_dir_all(root.join("trash")).map_err(|e| e.to_string())
}
