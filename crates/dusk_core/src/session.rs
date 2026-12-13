//! Session restore (SPEC §2.1, M3): tabs, locations and which pane is active, saved to
//! `~/Library/Application Support/Dusk Commander/session.json` and reopened at launch. Detail tabs are
//! transient and never saved. Locations are stored as bytes-safe strings: UTF-8 as is,
//! anything else hex-encoded.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use dusk_vfs::{VfsPath, VfsUri};
use serde::{Deserialize, Serialize};

use crate::listing::{ListingOptions, SortColumn};
use crate::trash_log::support_dir;

const VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub version: u32,
    pub left: PaneSession,
    pub right: PaneSession,
    /// The right pane had focus.
    pub right_active: bool,
    /// The main window's frame, in screen points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowFrame>,
}

/// Where the main window was and whether it was zoomed. A full-screen window is saved with
/// the frame it returns to, and reopens in that frame.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowFrame {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

impl Eq for WindowFrame {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSession {
    pub tabs: Vec<TabSession>,
    pub active: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabSession {
    location: Stored,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cursor: Option<Stored>,
    #[serde(default)]
    sort: String,
    #[serde(default = "yes")]
    ascending: bool,
    #[serde(default)]
    show_hidden: bool,
    /// A view shown over the folder (`docker:<engine>[:project]`, `git:changes`,
    /// `git:history`, `ai`), reopened at launch for the visible tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<String>,
}

fn yes() -> bool {
    true
}

/// Bytes stored as text when they are UTF-8, hex otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Stored {
    Text(String),
    Hex { hex: String },
}

impl Stored {
    fn new(bytes: &[u8]) -> Self {
        match std::str::from_utf8(bytes) {
            Ok(s) => Stored::Text(s.to_string()),
            Err(_) => Stored::Hex { hex: bytes.iter().map(|b| format!("{b:02x}")).collect() },
        }
    }

    fn bytes(&self) -> Option<Vec<u8>> {
        match self {
            Stored::Text(s) => Some(s.as_bytes().to_vec()),
            Stored::Hex { hex } => {
                (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect()
            }
        }
    }
}

impl TabSession {
    pub fn new(location: &VfsUri, cursor: Option<&VfsPath>, options: ListingOptions) -> Self {
        Self {
            location: Stored::new(&location.to_bytes()),
            cursor: cursor.map(|c| Stored::new(c.as_bytes())),
            sort: match options.sort {
                SortColumn::Name => "name",
                SortColumn::Size => "size",
                SortColumn::Modified => "modified",
            }
            .into(),
            ascending: options.ascending,
            show_hidden: options.show_hidden,
            view: None,
        }
    }

    pub fn with_view(mut self, view: Option<String>) -> Self {
        self.view = view;
        self
    }

    pub fn view(&self) -> Option<&str> {
        self.view.as_deref()
    }

    /// `None` if the stored location can't be read back (a corrupt or foreign file).
    pub fn location(&self) -> Option<VfsUri> {
        VfsUri::parse(&self.location.bytes()?).ok()
    }

    pub fn cursor(&self) -> Option<VfsPath> {
        self.cursor.as_ref()?.bytes().map(VfsPath::from_bytes)
    }

    pub fn options(&self) -> ListingOptions {
        let sort = match self.sort.as_str() {
            "size" => SortColumn::Size,
            "modified" => SortColumn::Modified,
            _ => SortColumn::Name,
        };
        ListingOptions { sort, ascending: self.ascending, show_hidden: self.show_hidden }
    }
}

impl Session {
    pub fn new(left: PaneSession, right: PaneSession, right_active: bool) -> Self {
        Self { version: VERSION, left, right, right_active, window: None }
    }

    pub fn with_window(mut self, window: Option<WindowFrame>) -> Self {
        self.window = window;
        self
    }
}

pub fn session_file() -> PathBuf {
    support_dir().join("session.json")
}

/// Reads the saved session. Blocking; a missing, unreadable or newer file gives `None`.
pub fn load() -> Option<Session> {
    let text = std::fs::read_to_string(session_file()).ok()?;
    match serde_json::from_str::<Session>(&text) {
        Ok(s) if s.version <= VERSION && !s.left.tabs.is_empty() && !s.right.tabs.is_empty() => Some(s),
        Ok(_) => None,
        Err(e) => {
            tracing::warn!(error = %e, "session.json can't be read; starting fresh");
            None
        }
    }
}

/// Writes the session atomically. Blocking: call from the I/O runtime or at quit.
pub fn save(session: &Session) -> std::io::Result<()> {
    let file = session_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    static NEXT_TMP: AtomicU64 = AtomicU64::new(0);
    let tmp = file.with_file_name(format!(
        ".session.{}.{}.tmp",
        std::process::id(),
        NEXT_TMP.fetch_add(1, Ordering::Relaxed)
    ));
    let text = serde_json::to_string_pretty(session).map_err(std::io::Error::other)?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    if let Err(e) = f.write_all(text.as_bytes()) {
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(f);
    std::fs::rename(&tmp, &file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStrExt as _;

    use super::*;

    #[test]
    fn round_trips_any_bytes() {
        let weird = VfsUri::local(VfsPath::from_bytes(b"/tmp/caf\xe9/x".to_vec()));
        let plain = VfsUri::local(std::path::Path::new("/Users/me/src"));
        let options = ListingOptions { sort: SortColumn::Modified, ascending: false, show_hidden: true };
        let session = Session::new(
            PaneSession {
                tabs: vec![TabSession::new(&weird, Some(&VfsPath::from_bytes(b"\xff".to_vec())), options)],
                active: 0,
            },
            PaneSession {
                tabs: vec![
                    TabSession::new(&plain, None, ListingOptions::default()),
                    TabSession::new(&plain, Some(&VfsPath::from_bytes(b"Cargo.toml".to_vec())), options),
                ],
                active: 1,
            },
            true,
        );
        let json = serde_json::to_string(&session).unwrap();
        assert!(!json.contains("window"), "no frame, no key");
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(back, session);
        // The window frame round-trips, and a file without one still reads.
        let frame = WindowFrame { x: -1440., y: 25., width: 1456., height: 790., maximized: true };
        let framed = session.clone().with_window(Some(frame));
        let back: Session = serde_json::from_str(&serde_json::to_string(&framed).unwrap()).unwrap();
        assert_eq!(back.window, Some(frame));
        assert_eq!(back.left.tabs[0].location(), Some(weird));
        assert_eq!(back.left.tabs[0].cursor().unwrap().as_os_str().as_bytes(), b"\xff");
        assert_eq!(back.left.tabs[0].options(), options);
        assert_eq!(back.right.tabs[1].location(), Some(plain.clone()));
        let archive = VfsUri::archive(plain.join(&VfsPath::from_bytes("a!.zip")), dusk_vfs::ArchiveFormat::Zip)
            .join(&VfsPath::from_bytes("etc"));
        let tab = TabSession::new(&archive, None, options);
        let back: TabSession = serde_json::from_str(&serde_json::to_string(&tab).unwrap()).unwrap();
        assert_eq!(back.location(), Some(archive));
    }
}
