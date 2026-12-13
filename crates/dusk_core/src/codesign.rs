//! Code signing, Gatekeeper and quarantine for the Detail tab (SPEC M8): what `codesign`
//! and `spctl` say about an app, a bundle, an installer, a disk image or a Mach-O binary,
//! and the `com.apple.quarantine` attribute. Read-only, except [`remove_quarantine`], which
//! the UI runs only after a confirmation. Local items only.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use dusk_vfs::CancellationToken;

const QUARANTINE: &str = "com.apple.quarantine";
const BUNDLES: &[&str] =
    &["app", "appex", "framework", "bundle", "plugin", "xpc", "kext", "prefpane", "saver", "qlgenerator"];

/// What kind of item, which decides how Gatekeeper assesses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    App,
    Bundle,
    Installer,
    DiskImage,
    Binary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signature {
    Unsigned,
    /// Signed without an identity (`codesign -s -`, most locally built tools).
    AdHoc,
    /// The certificate chain, leaf first (`Developer ID Application: Name (TEAM)`, …).
    Signed {
        authority: Vec<String>,
        team: Option<String>,
    },
    /// `codesign` couldn't read it.
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gatekeeper {
    pub accepted: bool,
    /// `Notarized Developer ID`, `Apple System`, `Mac App Store`, `no usable signature`, …
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quarantine {
    /// The app that downloaded it (`Safari`, `Google Chrome`, …).
    pub agent: String,
    pub when: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeInfo {
    pub kind: Kind,
    pub signature: Signature,
    pub identifier: Option<String>,
    pub hardened_runtime: bool,
    /// The notarization ticket is stapled to the item.
    pub stapled: bool,
    /// `None` while not assessed (binaries outside a bundle aren't).
    pub gatekeeper: Option<Gatekeeper>,
    pub quarantine: Option<Quarantine>,
}

/// Whether an item may carry a signature, judged from its name and mode only (no I/O), so
/// the Detail tab asks `codesign` only about likely candidates.
pub fn worth_checking(name: &str, is_dir: bool, mode: Option<u32>) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if is_dir {
        return ext == "app" || BUNDLES.contains(&ext.as_str());
    }
    matches!(ext.as_str(), "pkg" | "mpkg" | "dmg" | "dylib" | "so") || mode.is_some_and(|m| m & 0o111 != 0)
}

/// Which kind `path` is, from its name and (for plain files) its first bytes; `None` for
/// anything that carries no code signature.
pub fn kind_of(path: &Path, is_dir: bool) -> Option<Kind> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if is_dir {
        return match ext.as_str() {
            "app" => Some(Kind::App),
            e if BUNDLES.contains(&e) => Some(Kind::Bundle),
            _ => None,
        };
    }
    match ext.as_str() {
        "pkg" | "mpkg" => return Some(Kind::Installer),
        "dmg" => return Some(Kind::DiskImage),
        _ => {}
    }
    let mut magic = [0u8; 4];
    use std::io::Read as _;
    use std::os::macos::fs::MetadataExt as _;
    let md = std::fs::metadata(path).ok()?;
    if md.st_flags() & 0x4000_0000 != 0 {
        return None;
    }
    std::fs::File::open(path).ok()?.read_exact(&mut magic).ok()?;
    match u32::from_be_bytes(magic) {
        // 64- and 32-bit Mach-O either way round, and universal binaries.
        0xfeedfacf | 0xcffaedfe | 0xfeedface | 0xcefaedfe | 0xcafebabe => Some(Kind::Binary),
        _ => None,
    }
}

/// Runs a system tool with `args` (argv, no shell) and returns its exit status and output
/// (stdout and stderr together; both tools write their reports to stderr).
async fn run(tool: &str, args: &[&std::ffi::OsStr], cancel: &CancellationToken) -> Option<(bool, String)> {
    let child = tokio::process::Command::new(tool)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = tokio::select! {
        r = tokio::time::timeout(Duration::from_secs(120), child) => r.ok()?.ok()?,
        _ = cancel.cancelled() => return None,
    };
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Some((out.status.success(), text))
}

/// Reads the signature, asks Gatekeeper, and reads the quarantine attribute. `None` when
/// the item carries no signature or `cancel` fires.
pub async fn inspect(path: PathBuf, is_dir: bool, cancel: CancellationToken) -> Option<CodeInfo> {
    let kind = {
        let p = path.clone();
        tokio::task::spawn_blocking(move || kind_of(&p, is_dir)).await.ok()??
    };
    let p = path.as_os_str();
    let (_, display) = run("/usr/bin/codesign", &["--display".as_ref(), "--verbose=2".as_ref(), p], &cancel).await?;
    let mut info = parse_display(&display, kind);
    let assess: Option<&[&str]> = match kind {
        Kind::App => Some(&["--assess", "--type", "execute", "-vv"]),
        Kind::Installer => Some(&["--assess", "--type", "install", "-vv"]),
        Kind::DiskImage => Some(&["--assess", "--type", "open", "--context", "context:primary-signature", "-vv"]),
        Kind::Bundle | Kind::Binary => None,
    };
    if let Some(flags) = assess {
        let mut args: Vec<&std::ffi::OsStr> = flags.iter().map(|f| f.as_ref()).collect();
        args.push(p);
        let (accepted, text) = run("/usr/sbin/spctl", &args, &cancel).await?;
        info.gatekeeper = Some(parse_assessment(accepted, &text));
    }
    if matches!(kind, Kind::Installer | Kind::DiskImage) && !info.stapled {
        // `codesign` doesn't report tickets on installers and disk images; `stapler` does.
        let validate = ["validate".as_ref(), "-q".as_ref(), p];
        info.stapled = run("/usr/bin/xcrun", &[&["stapler".as_ref()][..], &validate[..]].concat(), &cancel)
            .await
            .is_some_and(|(ok, _)| ok);
    }
    info.quarantine = tokio::task::spawn_blocking(move || quarantine(&path)).await.ok().flatten();
    Some(info)
}

/// Parses `codesign --display --verbose=2`.
pub fn parse_display(text: &str, kind: Kind) -> CodeInfo {
    let mut info = CodeInfo {
        kind,
        signature: Signature::Unsigned,
        identifier: None,
        hardened_runtime: false,
        stapled: false,
        gatekeeper: None,
        quarantine: None,
    };
    if text.contains("is not signed at all") {
        return info;
    }
    let (mut authority, mut team, mut adhoc) = (Vec::new(), None, false);
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "Identifier" => info.identifier = Some(value.to_string()),
            "Authority" => authority.push(value.to_string()),
            "TeamIdentifier" if value != "not set" => team = Some(value.to_string()),
            "Signature" if value == "adhoc" => adhoc = true,
            "Notarization Ticket" => info.stapled = value == "stapled",
            _ => {}
        }
        if line.starts_with("CodeDirectory") && (line.contains("runtime)") || line.contains(",runtime")) {
            info.hardened_runtime = true;
        }
    }
    info.signature = if adhoc {
        Signature::AdHoc
    } else if !authority.is_empty() {
        Signature::Signed { authority, team }
    } else if info.identifier.is_some() {
        Signature::AdHoc
    } else {
        let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("no signature information");
        let reason = first.split_once(": ").map(|(_, r)| r).unwrap_or(first);
        Signature::Unknown(reason.trim().to_string())
    };
    info
}

/// Parses `spctl --assess -vv`: `path: accepted` / `path: rejected`, then `source=…`.
pub fn parse_assessment(accepted: bool, text: &str) -> Gatekeeper {
    let source = text
        .lines()
        .find_map(|l| l.strip_prefix("source="))
        .map(str::to_string)
        .or_else(|| text.lines().find_map(|l| l.rsplit_once(": ").map(|(_, r)| r.to_string())))
        .unwrap_or_default();
    Gatekeeper { accepted, source }
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

/// The quarantine attribute (`0083;675a1b2c;Safari;UUID`).
pub fn quarantine(path: &Path) -> Option<Quarantine> {
    let (p, name) = (c_path(path)?, CString::new(QUARANTINE).ok()?);
    let mut buf = [0u8; 512];
    // SAFETY: valid C strings and a buffer of the given length.
    let n = unsafe {
        libc::getxattr(p.as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, libc::XATTR_NOFOLLOW)
    };
    (n >= 0).then(|| parse_quarantine(&String::from_utf8_lossy(&buf[..n as usize])))
}

pub fn parse_quarantine(value: &str) -> Quarantine {
    let mut parts = value.split(';');
    let _flags = parts.next();
    let when = parts
        .next()
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .filter(|&s| s > 0)
        .map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
    let agent = parts.next().unwrap_or_default().trim().to_string();
    Quarantine { agent, when }
}

/// Removes the quarantine attribute from the item and, in a bundle or folder, from
/// everything inside (links themselves, never what they point to). Returns how many items
/// had it. Blocking — call on the I/O runtime.
pub fn remove_quarantine(root: &Path) -> Result<usize, String> {
    let name = CString::new(QUARANTINE).map_err(|e| e.to_string())?;
    let mut removed = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Some(p) = c_path(&path) else { continue };
        // SAFETY: valid C strings.
        let r = unsafe { libc::removexattr(p.as_ptr(), name.as_ptr(), libc::XATTR_NOFOLLOW) };
        if r == 0 {
            removed += 1;
        } else {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ENOATTR) && path == root {
                return Err(err.to_string());
            }
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
            && let Ok(rd) = std::fs::read_dir(&path)
        {
            stack.extend(rd.flatten().map(|e| e.path()));
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codesign_output() {
        let text = "Executable=/Applications/Foo.app/Contents/MacOS/Foo\nIdentifier=com.foo.app\nFormat=app bundle with Mach-O universal (x86_64 arm64)\nCodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=27+7 location=embedded\nAuthority=Developer ID Application: Foo Inc (ABCDE12345)\nAuthority=Developer ID Certification Authority\nAuthority=Apple Root CA\nNotarization Ticket=stapled\nTeamIdentifier=ABCDE12345\n";
        let info = parse_display(text, Kind::App);
        assert_eq!(info.identifier.as_deref(), Some("com.foo.app"));
        assert!(info.hardened_runtime && info.stapled);
        assert_eq!(
            info.signature,
            Signature::Signed {
                authority: vec![
                    "Developer ID Application: Foo Inc (ABCDE12345)".into(),
                    "Developer ID Certification Authority".into(),
                    "Apple Root CA".into()
                ],
                team: Some("ABCDE12345".into()),
            }
        );
        let adhoc = parse_display(
            "Identifier=duskc\nCodeDirectory v=20400 size=1 flags=0x20002(adhoc,linker-signed)\nSignature=adhoc\nTeamIdentifier=not set\n",
            Kind::Binary,
        );
        assert_eq!(adhoc.signature, Signature::AdHoc);
        assert!(!adhoc.hardened_runtime);
        assert_eq!(
            parse_display("/tmp/x: code object is not signed at all\n", Kind::Binary).signature,
            Signature::Unsigned
        );
    }

    #[test]
    fn parses_assessment_and_quarantine() {
        let g = parse_assessment(
            true,
            "/Applications/Foo.app: accepted\nsource=Notarized Developer ID\norigin=Developer ID Application: Foo\n",
        );
        assert_eq!(g, Gatekeeper { accepted: true, source: "Notarized Developer ID".into() });
        let g = parse_assessment(false, "/tmp/x.app: rejected\n");
        assert_eq!(g.source, "rejected");
        let q = parse_quarantine("0083;675a1b2c;Safari;8F3C7A2E-0000");
        assert_eq!(q.agent, "Safari");
        assert_eq!(q.when, Some(SystemTime::UNIX_EPOCH + Duration::from_secs(0x675a1b2c)));
    }

    #[test]
    fn removes_quarantine_inside_a_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("T.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        let inner = app.join("Contents/Info.plist");
        std::fs::write(&inner, "x").unwrap();
        let name = CString::new(QUARANTINE).unwrap();
        let value = b"0083;675a1b2c;Dusk Test;";
        for p in [&app, &inner] {
            let c = c_path(p).unwrap();
            // SAFETY: valid C strings and buffer.
            let r = unsafe { libc::setxattr(c.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
            assert_eq!(r, 0);
        }
        assert_eq!(quarantine(&app).unwrap().agent, "Dusk Test");
        assert_eq!(kind_of(&app, true), Some(Kind::App));
        assert_eq!(kind_of(&inner, false), None);
        assert_eq!(remove_quarantine(&app).unwrap(), 2);
        assert!(quarantine(&app).is_none() && quarantine(&inner).is_none());
    }

    #[tokio::test]
    async fn inspects_a_system_binary() {
        let info = inspect("/bin/ls".into(), false, CancellationToken::new()).await.unwrap();
        assert_eq!(info.kind, Kind::Binary);
        assert!(matches!(info.signature, Signature::Signed { .. }), "{:?}", info.signature);
        assert_eq!(info.identifier.as_deref(), Some("com.apple.ls"));
    }
}
