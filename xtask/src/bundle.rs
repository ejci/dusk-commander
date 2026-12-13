//! `cargo xtask bundle [--release]` wraps the `duskc` binary in `target/<profile>/Dusk Commander.app` so macOS
//! treats it as a regular app (Dock icon, Accessibility, Full Disk Access). Signing and
//! notarization are added by CI (SPEC §5, M1).

use std::path::Path;
use std::process::Command;

pub fn run(release: bool) -> Result<(), String> {
    let profile = if release { "release" } else { "debug" };
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    build.args(["build", "-p", "duskc"]);
    if release {
        build.arg("--release");
    }
    let status = build.status().map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("cargo build failed".into());
    }

    let target = Path::new("target").join(profile);
    let app = target.join("Dusk Commander.app/Contents");
    std::fs::create_dir_all(app.join("MacOS")).map_err(|e| e.to_string())?;
    // A new file, not an overwrite: macOS caches a binary's code signature per file, and
    // rewriting a signed binary in place gets the next launch killed (SIGKILL, exit 137).
    let _ = std::fs::remove_file(app.join("MacOS/duskc"));
    std::fs::copy(target.join("duskc"), app.join("MacOS/duskc")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(app.join("Resources")).map_err(|e| e.to_string())?;
    make_icns(Path::new(ICON_SVG), &target, &app.join("Resources/Dusk Commander.icns"))?;
    let version = env!("CARGO_PKG_VERSION");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Dusk Commander</string>
  <key>NSHumanReadableCopyright</key><string>Copyright © 2026 Miroslav Magda. Licensed under the Apache License 2.0.</string>
  <key>CFBundleDisplayName</key><string>Dusk Commander</string>
  <key>CFBundleIdentifier</key><string>ejci.app.duskcommander</string>
  <key>CFBundleExecutable</key><string>duskc</string>
  <key>CFBundleIconFile</key><string>Dusk Commander</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Dusk Commander asks Finder to open Get Info windows for the items you choose.</string>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
"#
    );
    std::fs::write(app.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    register(&target.join("Dusk Commander.app"));
    println!("{}", target.join("Dusk Commander.app").display());
    Ok(())
}

const ICON_SVG: &str = "assets/icons/app-icon-obsidian-columns-light.svg";

/// Renders the SVG app icon into every size macOS wants and packs it with `iconutil`.
/// Uses only tools that ship with macOS (`sips`, `iconutil`).
fn make_icns(svg: &Path, target: &Path, out: &Path) -> Result<(), String> {
    let iconset = target.join("Dusk Commander.iconset");
    let _ = std::fs::remove_dir_all(&iconset);
    std::fs::create_dir_all(&iconset).map_err(|e| e.to_string())?;
    let master = target.join("app-icon-1024.png");
    exec(Command::new("sips").args(["-s", "format", "png"]).arg(svg).arg("--out").arg(&master))?;
    for size in [16u32, 32, 128, 256, 512] {
        for scale in [1u32, 2] {
            let px = size * scale;
            let name =
                if scale == 1 { format!("icon_{size}x{size}.png") } else { format!("icon_{size}x{size}@2x.png") };
            exec(
                Command::new("sips")
                    .args(["-z", &px.to_string(), &px.to_string()])
                    .arg(&master)
                    .arg("--out")
                    .arg(iconset.join(name)),
            )?;
        }
    }
    exec(Command::new("iconutil").args(["-c", "icns"]).arg(&iconset).arg("-o").arg(out))
}

/// Tells LaunchServices the bundle changed. Rebuilding replaces it in place, and without
/// this the Dock and Finder keep showing what they cached for the path (such as no icon).
fn register(app: &Path) {
    const LSREGISTER: &str =
        "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
    // A newer modification date on the bundle makes Finder reread its icon.
    let _ = Command::new("touch").arg(app).status();
    if let Err(e) = exec(Command::new(LSREGISTER).arg("-f").arg(app)) {
        eprintln!("xtask: could not register {}: {e}", app.display());
    }
}

fn exec(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("{cmd:?} failed: {}", String::from_utf8_lossy(&out.stderr))) }
}
