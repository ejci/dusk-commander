//! `cargo xtask bundle [--release] [--dist]` wraps the `duskc` binary in an app bundle so macOS
//! treats it as a regular app (Dock icon, Accessibility, Full Disk Access).
//!
//! Without `--dist` it builds `target/<profile>/Dusk Commander Dev.app`: its own name, bundle
//! identifier (`ejci.app.duskcommander.dev`) and an icon with a DEV badge, so it can't be confused with
//! the installed app, and macOS keeps its permissions apart. `duskc` sees the identifier and keeps
//! its settings and data in separate folders too. `--dist` builds the real `Dusk Commander.app`
//! (releases, CI). It also writes
//! `Resources/ThirdPartyLicenses.txt`, the license notices of every crate in the binary. Signing and
//! notarization: `packaging/sign-and-notarize.sh` (docs/releasing.md).

use std::path::Path;
use std::process::Command;

/// The bundle's name and identifier.
pub fn names(dist: bool) -> (&'static str, &'static str) {
    if dist {
        ("Dusk Commander", "ejci.app.duskcommander")
    } else {
        ("Dusk Commander Dev", "ejci.app.duskcommander.dev")
    }
}

pub fn run(release: bool, dist: bool) -> Result<(), String> {
    let (name, id) = names(dist);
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
    let bundle = target.join(format!("{name}.app"));
    let app = bundle.join("Contents");
    std::fs::create_dir_all(app.join("MacOS")).map_err(|e| e.to_string())?;
    // A new file, not an overwrite: macOS caches a binary's code signature per file, and
    // rewriting a signed binary in place gets the next launch killed (SIGKILL, exit 137).
    let _ = std::fs::remove_file(app.join("MacOS/duskc"));
    std::fs::copy(target.join("duskc"), app.join("MacOS/duskc")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(app.join("Resources")).map_err(|e| e.to_string())?;
    let svg = if dist { ICON_SVG.into() } else { dev_icon(&target)? };
    make_icns(&svg, &target, &app.join("Resources/Dusk Commander.icns"))?;
    third_party_licenses(&app.join("Resources/ThirdPartyLicenses.txt"))?;
    let version = env!("CARGO_PKG_VERSION");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>{name}</string>
  <key>NSHumanReadableCopyright</key><string>Copyright © 2026 Miroslav Magda. Licensed under the Apache License 2.0.</string>
  <key>CFBundleDisplayName</key><string>{name}</string>
  <key>CFBundleIdentifier</key><string>{id}</string>
  <key>CFBundleExecutable</key><string>duskc</string>
  <key>CFBundleIconFile</key><string>Dusk Commander</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>{version}</string>
  <key>CFBundleVersion</key><string>{version}</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Dusk Commander connects to SFTP servers and container engines on your local network.</string>
  <key>NSAppleEventsUsageDescription</key><string>Dusk Commander asks Finder to open Get Info windows for the items you choose.</string>
  <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
"#
    );
    std::fs::write(app.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    sign_locally(&bundle);
    register(&bundle);
    println!("{}", bundle.display());
    Ok(())
}

const ICON_SVG: &str = "assets/icons/app-icon-obsidian-columns-light.svg";

/// The app icon with an orange DEV badge, for development builds.
fn dev_icon(target: &Path) -> Result<std::path::PathBuf, String> {
    let svg = std::fs::read_to_string(ICON_SVG).map_err(|e| format!("{ICON_SVG}: {e}"))?;
    let end = svg.rfind("</svg>").ok_or("app icon: no </svg>")?;
    let badge = r##"  <rect x="232" y="716" width="560" height="176" rx="44" fill="#F08A24" stroke="#212124" stroke-width="10"/>
  <text x="512" y="848" text-anchor="middle" font-family="Helvetica Neue, Helvetica, Arial, sans-serif" font-weight="800" font-size="136" letter-spacing="14" fill="#FFFFFF">DEV</text>
"##;
    let out = target.join("app-icon-dev.svg");
    std::fs::write(&out, format!("{}{badge}{}", &svg[..end], &svg[end..])).map_err(|e| e.to_string())?;
    Ok(out)
}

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
/// Signs a local build with the Mac's Developer ID certificate, when there is one, so macOS
/// treats every rebuild as the same app: privacy permissions such as Local Network (which macOS
/// grants only to apps with a real signature; without it, SFTP to hosts on the LAN fails with
/// "Undefined error: 0") and Full Disk Access survive rebuilds. No timestamp and no notarization:
/// release builds go through `packaging/sign-and-notarize.sh`. Elsewhere (CI, contributors) the
/// linker's ad-hoc signature stays. `DUSKC_NO_SIGN=1` skips it.
fn sign_locally(app: &Path) {
    if std::env::var_os("DUSKC_NO_SIGN").is_some() || std::env::var_os("CI").is_some() {
        return;
    }
    let Ok(out) = Command::new("security").args(["find-identity", "-v", "-p", "codesigning"]).output() else {
        return;
    };
    let identities = String::from_utf8_lossy(&out.stdout);
    let Some(identity) = identities
        .lines()
        .filter_map(|l| l.split('"').nth(1))
        .find(|name| name.starts_with("Developer ID Application:"))
    else {
        return;
    };
    let signed = exec(
        Command::new("codesign")
            .args(["--force", "--options", "runtime", "--timestamp=none", "--entitlements"])
            .arg("packaging/entitlements.plist")
            .args(["--sign", identity])
            .arg(app),
    );
    match signed {
        Ok(()) => println!("signed with {identity}"),
        Err(e) => eprintln!("xtask: could not sign {} (left ad-hoc): {e}", app.display()),
    }
}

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

/// Writes the license texts of every crate compiled into `duskc` (normal dependencies only,
/// for this Mac's target), as their licenses ask when the binary is distributed.
fn third_party_licenses(out: &Path) -> Result<(), String> {
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::fmt::Write;

    let output = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["metadata", "--format-version", "1", "--filter-platform", "aarch64-apple-darwin"])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("cargo metadata: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let meta: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let packages: HashMap<&str, &serde_json::Value> =
        meta["packages"].as_array().into_iter().flatten().filter_map(|p| Some((p["id"].as_str()?, p))).collect();
    let workspace: HashSet<&str> =
        meta["workspace_members"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect();
    let nodes: HashMap<&str, &serde_json::Value> = meta["resolve"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let root = packages
        .values()
        .find(|p| p["name"] == "duskc" && workspace.contains(p["id"].as_str().unwrap_or("")))
        .and_then(|p| p["id"].as_str())
        .ok_or("cargo metadata: no duskc package")?;

    // Normal (non-dev, non-build) dependencies reachable from duskc.
    let mut seen = HashSet::from([root]);
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        for dep in nodes.get(id).and_then(|n| n["deps"].as_array()).into_iter().flatten() {
            let normal = dep["dep_kinds"].as_array().into_iter().flatten().any(|k| k["kind"].is_null());
            if let (true, Some(pkg)) = (normal, dep["pkg"].as_str())
                && seen.insert(pkg)
            {
                stack.push(pkg);
            }
        }
    }

    let mut crates: BTreeMap<String, (String, Vec<std::path::PathBuf>)> = BTreeMap::new();
    for id in seen {
        if workspace.contains(id) {
            continue;
        }
        let Some(p) = packages.get(id) else { continue };
        let name = format!("{} {}", p["name"].as_str().unwrap_or("?"), p["version"].as_str().unwrap_or("?"));
        let license = p["license"].as_str().unwrap_or("see the license file").to_string();
        let dir = Path::new(p["manifest_path"].as_str().unwrap_or("")).parent().map(Path::to_path_buf);
        let mut files = Vec::new();
        if let Some(dir) = &dir {
            if let Some(f) = p["license_file"].as_str() {
                files.push(dir.join(f));
            }
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let file = entry.file_name().to_string_lossy().to_uppercase();
                if (file.starts_with("LICENSE")
                    || file.starts_with("LICENCE")
                    || file.starts_with("COPYING")
                    || file.starts_with("NOTICE"))
                    && entry.path().is_file()
                    && !files.contains(&entry.path())
                {
                    files.push(entry.path());
                }
            }
        }
        files.sort();
        crates.insert(name, (license, files));
    }

    let mut text = String::from(
        "Dusk Commander includes the following open-source software. Each is distributed under the\n\
         license named, whose text follows.\n",
    );
    let mut missing = Vec::new();
    // The same license text (mostly Apache-2.0 and MIT) appears in hundreds of crates; print each
    // text once and point back to it.
    let mut printed: HashMap<String, String> = HashMap::new();
    for (name, (license, files)) in &crates {
        let _ = write!(text, "\n{}\n{name}\nLicense: {license}\n", "=".repeat(78));
        if files.is_empty() {
            missing.push(name.clone());
            text.push_str(
                "\nThe package includes no license file; the standard text of each license named is at the end.\n",
            );
        }
        for f in files {
            let Ok(body) = std::fs::read_to_string(f) else { continue };
            let body = body.trim_end().to_string();
            let file = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
            match printed.get(&body) {
                Some(first) => {
                    let _ = writeln!(text, "\n--- {file}: the same text as {first} ---");
                }
                None => {
                    let _ = write!(text, "\n--- {file} ---\n{body}\n");
                    printed.insert(body, format!("{file} of {name}"));
                }
            }
        }
    }
    let apache = std::fs::read_to_string("LICENSE").map_err(|e| format!("LICENSE: {e}"))?;
    let _ = write!(
        text,
        "\n{bar}\nStandard license texts\n{bar}\n\n--- MIT ---\n{MIT}\n\n--- Apache-2.0 ---\n{apache}\n\n--- Zlib ---\n{ZLIB}\n\n\
         --- CC0-1.0 ---\nhttps://creativecommons.org/publicdomain/zero/1.0/legalcode\n",
        bar = "=".repeat(78),
        apache = apache.trim_end(),
    );
    std::fs::write(out, text).map_err(|e| e.to_string())?;
    if !missing.is_empty() {
        println!("{} crates ship no license file; they point to the standard texts", missing.len());
    }
    Ok(())
}

const MIT: &str = "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the \"Software\"), to deal in the Software without restriction, including
without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the
following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial
portions of the Software.

THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO
EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
USE OR OTHER DEALINGS IN THE SOFTWARE.";

const ZLIB: &str = "This software is provided 'as-is', without any express or implied warranty. In no event will the
authors be held liable for any damages arising from the use of this software.

Permission is granted to anyone to use this software for any purpose, including commercial applications,
and to alter it and redistribute it freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not claim that you wrote the original
   software. If you use this software in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.
2. Altered source versions must be plainly marked as such, and must not be misrepresented as being the
   original software.
3. This notice may not be removed or altered from any source distribution.";
