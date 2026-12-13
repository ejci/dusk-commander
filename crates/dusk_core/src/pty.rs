//! Embedded terminal (SPEC §2.6, M11): a shell on a PTY (`portable-pty`) whose screen is kept
//! by `alacritty_terminal`. Output is read on a thread of its own: each chunk is scanned for the
//! shell-integration marks Dusk Commander follows (OSC 7 directory, OSC 133 prompt/command)
//! and then fed to the screen model. The UI only draws the screen and writes keys.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub use alacritty_terminal;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::mpsc;

/// What the terminal tells its view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// The screen changed (sent once until [`Terminal::take_dirty`] is called).
    Wakeup,
    /// The title a program set (`None`: back to the default).
    Title(Option<String>),
    /// OSC 7: the shell's directory.
    Cwd(PathBuf),
    /// OSC 133 A: a prompt is shown; the shell waits for a command.
    Prompt,
    /// OSC 133 C: a command started.
    CommandStarted,
    /// OSC 133 D: a command finished, with its exit code if given.
    CommandFinished(Option<i32>),
    Bell,
    /// A program asked to put text on the clipboard (OSC 52; pasting from it is never allowed).
    Copy(String),
    /// The shell ended, with its exit code.
    Exited(Option<u32>),
}

/// The screen size in cells, and a cell's size in pixels (for programs that ask).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub rows: u16,
    pub cols: u16,
    pub cell_w: u16,
    pub cell_h: u16,
}

impl Size {
    fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.cols,
            pixel_width: self.cols.saturating_mul(self.cell_w),
            pixel_height: self.rows.saturating_mul(self.cell_h),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows as usize
    }
    fn screen_lines(&self) -> usize {
        self.rows as usize
    }
    fn columns(&self) -> usize {
        self.cols as usize
    }
}

/// Input for the program, written by its own thread so a program that isn't reading never
/// blocks the caller. Unbounded: nothing typed or pasted is ever dropped.
type Writer = std::sync::mpsc::Sender<Vec<u8>>;

const WRITER_CHUNK: usize = 16 * 1024;
const MAX_OSC52_BYTES: usize = 64 * 1024;

fn spawn_writer(mut writer: Box<dyn Write + Send>) -> Result<Writer, String> {
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new()
        .name("duskc-pty-wr".into())
        .spawn(move || {
            while let Ok(chunk) = rx.recv() {
                if writer.write_all(&chunk).is_err() {
                    break;
                }
                while let Ok(more) = rx.try_recv() {
                    if writer.write_all(&more).is_err() {
                        return;
                    }
                }
                let _ = writer.flush();
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(tx)
}

/// Passes the screen model's requests on: replies go back to the program, the rest to the view.
#[derive(Clone)]
pub struct Listener {
    tx: mpsc::UnboundedSender<TermEvent>,
    writer: Writer,
    size: Arc<Mutex<Size>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let reply = |s: String| {
            let _ = self.writer.send(s.into_bytes());
        };
        match event {
            Event::PtyWrite(s) => reply(s),
            Event::TextAreaSizeRequest(format) => {
                let s = *self.size.lock().unwrap_or_else(|e| e.into_inner());
                reply(format(WindowSize {
                    num_lines: s.rows,
                    num_cols: s.cols,
                    cell_width: s.cell_w,
                    cell_height: s.cell_h,
                }))
            }
            Event::Title(t) => {
                let _ = self.tx.send(TermEvent::Title(Some(t)));
            }
            Event::ResetTitle => {
                let _ = self.tx.send(TermEvent::Title(None));
            }
            Event::Bell => {
                let _ = self.tx.send(TermEvent::Bell);
            }
            Event::ClipboardStore(_, text)
                if !text.is_empty() && text.len() <= MAX_OSC52_BYTES && !text.contains('\0') =>
            {
                let _ = self.tx.send(TermEvent::Copy(text));
            }
            _ => {}
        }
    }
}

/// How to start a terminal.
#[derive(Debug, Clone)]
pub struct Spawn {
    pub cwd: PathBuf,
    pub size: Size,
    /// The shell (empty: `$SHELL`, else `/bin/zsh`). Started as a login shell.
    pub shell: Option<PathBuf>,
    /// A program to run instead of the shell (an agent, `docker exec`), as argv.
    pub argv: Option<Vec<OsString>>,
    /// Where [`install_shell_integration`] put its files; `None` turns integration off.
    pub integration: Option<PathBuf>,
    pub scrollback: usize,
    /// Extra environment for the program.
    pub env: Vec<(OsString, OsString)>,
}

/// A running terminal. Dropping it hangs up the program.
pub struct Terminal {
    pub term: Arc<FairMutex<Term<Listener>>>,
    writer: Writer,
    backend: Backend,
    size: Arc<Mutex<Size>>,
    dirty: Arc<AtomicBool>,
    busy_cache: AtomicU8,
}

enum Backend {
    /// A local program on a PTY.
    Pty {
        master: Mutex<Box<dyn MasterPty + Send>>,
        killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
        pid: Option<u32>,
    },
    /// A program elsewhere (a shell in a container) behind byte streams.
    Remote(Arc<dyn RemoteControl>),
}

/// Resizing and hanging up a [`Remote`] program.
pub trait RemoteControl: Send + Sync {
    fn resize(&self, rows: u16, cols: u16);
    fn hang_up(&self);
}

/// A program the terminal talks to through streams instead of a local PTY.
pub struct Remote {
    /// Its output; reading ends (`Ok(0)`) when it exits.
    pub output: Box<dyn Read + Send>,
    pub input: Box<dyn Write + Send>,
    pub control: Arc<dyn RemoteControl>,
    /// Blocks for the exit code once the output has ended.
    pub wait: Box<dyn FnOnce() -> Option<u32> + Send>,
}

/// Starts a terminal on a [`Remote`] program.
pub fn attach(
    remote: Remote,
    size: Size,
    scrollback: usize,
) -> Result<(Terminal, mpsc::UnboundedReceiver<TermEvent>), String> {
    let writer = spawn_writer(remote.input)?;
    let (tx, rx) = mpsc::unbounded_channel();
    let size_cell = Arc::new(Mutex::new(size));
    let listener = Listener { tx: tx.clone(), writer: writer.clone(), size: size_cell.clone() };
    let config = Config { scrolling_history: scrollback, ..Config::default() };
    let term = Arc::new(FairMutex::new(Term::new(config, &size, listener)));
    let dirty = Arc::new(AtomicBool::new(false));
    read_output(remote.output, remote.wait, term.clone(), dirty.clone(), tx)?;
    remote.control.resize(size.rows, size.cols);
    Ok((
        Terminal {
            term,
            writer,
            backend: Backend::Remote(remote.control),
            size: size_cell,
            dirty,
            busy_cache: AtomicU8::new(0),
        },
        rx,
    ))
}

/// A blocking reader over chunks arriving on a channel (ends when the sender is dropped).
pub struct ChannelReader {
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
    at: usize,
}

impl ChannelReader {
    pub fn new(rx: std::sync::mpsc::Receiver<Vec<u8>>) -> Self {
        ChannelReader { rx, pending: Vec::new(), at: 0 }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at >= self.pending.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.pending = chunk;
                    self.at = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.pending.len() - self.at);
        buf[..n].copy_from_slice(&self.pending[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// A writer that hands each write to a channel (never blocks).
pub struct ChannelWriter(pub mpsc::UnboundedSender<Vec<u8>>);

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.send(buf.to_vec()).map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Starts a terminal (blocking for a moment: call it off the UI thread).
pub fn spawn(opts: Spawn) -> Result<(Terminal, mpsc::UnboundedReceiver<TermEvent>), String> {
    let pair = native_pty_system().openpty(opts.size.pty()).map_err(|e| format!("Couldn't open a terminal: {e}"))?;
    let mut cmd = match &opts.argv {
        Some(argv) if !argv.is_empty() => CommandBuilder::from_argv(argv.clone()),
        _ => {
            let shell = shell_path(opts.shell.as_deref());
            let mut cmd = CommandBuilder::new(&shell);
            let name = shell.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if matches!(name.as_str(), "zsh" | "bash" | "fish" | "sh" | "ksh" | "dash" | "nu") {
                cmd.arg("-l"); // a login shell, as Terminal.app starts it: PATH from path_helper
            }
            if name == "zsh"
                && let Some(dir) = &opts.integration
            {
                if let Some(orig) = std::env::var_os("ZDOTDIR") {
                    cmd.env("DUSKC_ZDOTDIR", orig);
                }
                cmd.env("ZDOTDIR", dir.join("zsh"));
            }
            cmd
        }
    };
    cmd.cwd(&opts.cwd);
    for (k, v) in &opts.env {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TERM_PROGRAM", "DuskCommander");
    cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    if std::env::var_os("LANG").is_none() {
        // Apps started from Finder get no locale; shells then mangle non-ASCII text.
        cmd.env("LANG", "en_US.UTF-8");
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| format!("Couldn't start the shell: {e}"))?;
    drop(pair.slave);
    let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    let writer = spawn_writer(pair.master.take_writer().map_err(|e| e.to_string())?)?;
    let (tx, rx) = mpsc::unbounded_channel();
    let size = Arc::new(Mutex::new(opts.size));
    let listener = Listener { tx: tx.clone(), writer: writer.clone(), size: size.clone() };
    let config = Config { scrolling_history: opts.scrollback, ..Config::default() };
    let term = Arc::new(FairMutex::new(Term::new(config, &opts.size, listener)));
    let dirty = Arc::new(AtomicBool::new(false));
    let pid = child.process_id();
    let killer = child.clone_killer();
    let wait = Box::new(move || child.wait().ok().map(|s| s.exit_code()));
    read_output(reader, wait, term.clone(), dirty.clone(), tx)?;
    let backend = Backend::Pty { master: Mutex::new(pair.master), killer: Mutex::new(killer), pid };
    Ok((Terminal { term, writer, backend, size, dirty, busy_cache: AtomicU8::new(1) }, rx))
}

fn read_output(
    mut reader: Box<dyn Read + Send>,
    wait: Box<dyn FnOnce() -> Option<u32> + Send>,
    term: Arc<FairMutex<Term<Listener>>>,
    dirty: Arc<AtomicBool>,
    tx: mpsc::UnboundedSender<TermEvent>,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name("duskc-pty".into())
        .spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            let mut parser: Processor = Processor::new();
            let mut marks = MarkScanner::default();
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break, // EIO once the shell is gone
                };
                let chunk = &buf[..n];
                for mark in marks.feed(chunk) {
                    let _ = tx.send(mark);
                }
                parser.advance(&mut *term.lock(), chunk);
                if !dirty.swap(true, Ordering::AcqRel) {
                    let _ = tx.send(TermEvent::Wakeup);
                }
            }
            let _ = tx.send(TermEvent::Exited(wait()));
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

impl Terminal {
    /// Sends input (keys, pasted text) to the program without blocking the caller.
    pub fn write(&self, bytes: &[u8]) {
        for chunk in bytes.chunks(WRITER_CHUNK) {
            if self.writer.send(chunk.to_vec()).is_err() {
                break;
            }
        }
    }

    pub fn size(&self) -> Size {
        *self.size.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn resize(&self, size: Size) {
        {
            let mut current = self.size.lock().unwrap_or_else(|e| e.into_inner());
            if *current == size {
                return;
            }
            *current = size;
        }
        match &self.backend {
            Backend::Pty { master, .. } => {
                let _ = master.lock().unwrap_or_else(|e| e.into_inner()).resize(size.pty());
            }
            Backend::Remote(control) => control.resize(size.rows, size.cols),
        }
        self.term.lock().resize(size);
    }

    /// Whether the screen changed since the last call (the next change sends a new Wakeup).
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn pid(&self) -> Option<u32> {
        match &self.backend {
            Backend::Pty { pid, .. } => *pid,
            Backend::Remote(_) => None,
        }
    }

    /// The program runs elsewhere (a container), not on this Mac.
    pub fn is_remote(&self) -> bool {
        matches!(self.backend, Backend::Remote(_))
    }

    /// Whether a program other than the shell has the terminal (`None`: can't tell).
    /// Asks the PTY for its foreground process group (one non-blocking `tcgetpgrp`) and
    /// updates [`Self::cached_busy`].
    pub fn busy(&self) -> Option<bool> {
        let Backend::Pty { master, pid, .. } = &self.backend else {
            self.busy_cache.store(0, Ordering::Relaxed);
            return None;
        };
        let shell = (*pid)? as libc::pid_t;
        let leader = master.lock().unwrap_or_else(|e| e.into_inner()).process_group_leader();
        let val = leader.map(|l| l != shell);
        self.busy_cache.store(
            match val {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            },
            Ordering::Relaxed,
        );
        val
    }

    /// Lock-free cached busy state for UI renders.
    pub fn cached_busy(&self) -> Option<bool> {
        match self.busy_cache.load(Ordering::Relaxed) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    /// The shell's directory, asked of the system (for shells without OSC 7).
    pub fn shell_cwd(&self) -> Option<PathBuf> {
        process_cwd(self.pid()? as libc::pid_t)
    }

    /// Ends the program (SIGHUP, as closing a terminal window does).
    pub fn kill(&self) {
        match &self.backend {
            Backend::Pty { killer, .. } => {
                let _ = killer.lock().unwrap_or_else(|e| e.into_inner()).kill();
            }
            Backend::Remote(control) => control.hang_up(),
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.kill();
    }
}

fn shell_path(configured: Option<&Path>) -> PathBuf {
    if let Some(p) = configured.filter(|p| !p.as_os_str().is_empty()) {
        return p.to_path_buf();
    }
    std::env::var_os("SHELL").filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| "/bin/zsh".into())
}

/// A process's current directory (macOS `proc_pidinfo`).
fn process_cwd(pid: libc::pid_t) -> Option<PathBuf> {
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: `info` is a properly sized, writable buffer for this flavor.
    let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) };
    if n != size {
        return None;
    }
    let raw = &info.pvi_cdir.vip_path;
    // SAFETY: c_char and u8 have the same layout.
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast(), raw.len() * raw[0].len()) };
    let end = bytes.iter().position(|b| *b == 0)?;
    (end > 0).then(|| PathBuf::from(OsStr::from_bytes(&bytes[..end])))
}

/// Text for the shell: `cd` to `dir`, quoted, with a leading space (kept out of history where
/// `HIST_IGNORE_SPACE` is set), ending in Return. Returns `None` if `dir` contains ASCII
/// control bytes that the PTY line discipline would interpret before shell quoting runs.
pub fn cd_command(dir: &Path) -> Option<Vec<u8>> {
    let bytes = dir.as_os_str().as_bytes();
    if bytes.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let mut out = b" cd -- ".to_vec();
    out.extend(shell_quote(bytes));
    out.push(b'\r');
    Some(out)
}

/// POSIX single quoting (`'` becomes `'\''`).
pub fn shell_quote(s: &[u8]) -> Vec<u8> {
    let mut out = vec![b'\''];
    for &b in s {
        if b == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

/// Pasted text as the program wants it: in bracketed-paste mode wrapped (with any end marker
/// inside removed, so pasted text can't end the paste early), else newlines as Return.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let clean = text.replace("\x1b[201~", "");
        let mut out = b"\x1b[200~".to_vec();
        out.extend(clean.as_bytes());
        out.extend(b"\x1b[201~");
        out
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

// ---- Shell integration ----

const ZSHENV: &str = r#"# Dusk Commander shell integration (written by the app; changes are overwritten).
# Restores your ZDOTDIR, reads your own .zshenv, then reports prompts (OSC 133) and the current
# folder (OSC 7) so the terminal can follow the file pane only while the shell is idle.
if [[ -n "${DUSKC_ZDOTDIR-}" ]]; then
  ZDOTDIR="$DUSKC_ZDOTDIR"
else
  unset ZDOTDIR
fi
unset DUSKC_ZDOTDIR
[[ -f "${ZDOTDIR:-$HOME}/.zshenv" ]] && builtin source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive ]]; then
  _duskc_precmd() {
    local ret=$?
    builtin emulate -L zsh -o no_multibyte
    local p="$PWD" out="" i c hex
    for ((i = 1; i <= $#p; i++)); do
      c=${p[i]}
      if [[ "$c" == [a-zA-Z0-9._~/-] ]]; then
        out+="$c"
      else
        builtin printf -v hex '%%%02X' "'$c"
        out+="$hex"
      fi
    done
    builtin printf '\e]133;D;%s\a\e]7;file://%s%s\a\e]133;A\a' "$ret" "${HOST}" "$out"
  }
  _duskc_preexec() { builtin printf '\e]133;C\a'; }
  autoload -Uz add-zsh-hook
  add-zsh-hook precmd _duskc_precmd
  add-zsh-hook preexec _duskc_preexec
fi
"#;

/// Writes the shell-integration files under `dir` (only when they differ) and returns `dir`.
pub fn install_shell_integration(dir: &Path) -> std::io::Result<PathBuf> {
    let zsh = dir.join("zsh");
    std::fs::create_dir_all(&zsh)?;
    let file = zsh.join(".zshenv");
    if std::fs::read(&file).ok().as_deref() != Some(ZSHENV.as_bytes()) {
        std::fs::write(&file, ZSHENV)?;
    }
    Ok(dir.to_path_buf())
}

/// Finds OSC 7 and OSC 133 sequences in output, across chunk boundaries.
#[derive(Default)]
pub struct MarkScanner {
    state: ScanState,
    buf: Vec<u8>,
}

#[derive(Default, PartialEq, Eq)]
enum ScanState {
    #[default]
    Text,
    Esc,
    Osc,
    OscEsc,
}

/// OSC payloads longer than this are not marks and are skipped.
const MAX_OSC: usize = 4096;

impl MarkScanner {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TermEvent> {
        let mut out = Vec::new();
        for &b in bytes {
            self.state = match self.state {
                ScanState::Text => {
                    if b == 0x1b {
                        ScanState::Esc
                    } else {
                        ScanState::Text
                    }
                }
                ScanState::Esc => {
                    if b == b']' {
                        self.buf.clear();
                        ScanState::Osc
                    } else if b == 0x1b {
                        ScanState::Esc
                    } else {
                        ScanState::Text
                    }
                }
                ScanState::Osc => match b {
                    0x07 => {
                        out.extend(parse_mark(&self.buf));
                        ScanState::Text
                    }
                    0x1b => ScanState::OscEsc,
                    _ => {
                        if self.buf.len() < MAX_OSC {
                            self.buf.push(b);
                        }
                        ScanState::Osc
                    }
                },
                ScanState::OscEsc => {
                    if b == b'\\' {
                        out.extend(parse_mark(&self.buf));
                        ScanState::Text
                    } else if b == b']' {
                        self.buf.clear();
                        ScanState::Osc
                    } else {
                        ScanState::Text
                    }
                }
            };
        }
        out
    }
}

fn local_hostname() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        let mut buf = [0u8; 256];
        // SAFETY: `buf` is valid writable memory of `buf.len()` bytes.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0 {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..end]).into_owned()
        } else {
            String::new()
        }
    })
}

fn is_local_osc7_host(host: &str) -> bool {
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let local = local_hostname();
    if local.is_empty() {
        return false;
    }
    fn strip(h: &str) -> &str {
        h.strip_suffix(".local").unwrap_or(h)
    }
    host.eq_ignore_ascii_case(local) || strip(host).eq_ignore_ascii_case(strip(local))
}

fn parse_mark(payload: &[u8]) -> Option<TermEvent> {
    if let Some(rest) = payload.strip_prefix(b"7;") {
        let rest = rest.strip_prefix(b"file://")?;
        let slash = rest.iter().position(|b| *b == b'/')?;
        let host = std::str::from_utf8(&rest[..slash]).ok()?;
        if !is_local_osc7_host(host) {
            return None;
        }
        let decoded = percent_decode(&rest[slash..]);
        if decoded.contains(&0) {
            return None;
        }
        return Some(TermEvent::Cwd(PathBuf::from(OsStr::from_bytes(&decoded))));
    }
    let rest = payload.strip_prefix(b"133;")?;
    match rest.first()? {
        b'A' => Some(TermEvent::Prompt),
        b'C' => Some(TermEvent::CommandStarted),
        b'D' => {
            let code = rest
                .get(2..)
                .and_then(|c| std::str::from_utf8(c).ok())
                .and_then(|c| c.split(';').next().and_then(|c| c.trim().parse().ok()));
            Some(TermEvent::CommandFinished(code))
        }
        _ => None,
    }
}

fn percent_decode(s: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'%'
            && let (Some(h), Some(l)) = (s.get(i + 1).copied().and_then(hex), s.get(i + 2).copied().and_then(hex))
        {
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_across_chunks_and_terminators() {
        let mut s = MarkScanner::default();
        let mut got = s.feed(b"hello\x1b]133;D;1\x07\x1b]7;file://localhost/Users/me/My%20Dir");
        got.extend(s.feed(b"\x1b\\ text \x1b]133;A\x07ls\r\n\x1b]133;C\x07\x1b]0;title\x07"));
        assert_eq!(
            got,
            vec![
                TermEvent::CommandFinished(Some(1)),
                TermEvent::Cwd("/Users/me/My Dir".into()),
                TermEvent::Prompt,
                TermEvent::CommandStarted,
            ]
        );
        // Raw (unencoded) paths work too.
        assert_eq!(s.feed(b"\x1b]7;file:///tmp/a b\x07"), vec![TermEvent::Cwd("/tmp/a b".into())]);
        // Remote OSC 7 hosts never drive the local file pane.
        assert!(s.feed(b"\x1b]7;file://other-host.invalid/etc\x07").is_empty());
    }

    #[test]
    fn quoting_and_paste() {
        assert_eq!(cd_command(Path::new("/tmp/it's here")), Some(b" cd -- '/tmp/it'\\''s here'\r".to_vec()));
        assert_eq!(cd_command(Path::new("/tmp/bad\x03dir")), None);
        assert_eq!(cd_command(Path::new("/tmp/bad\x15dir")), None);
        assert_eq!(cd_command(Path::new("/tmp/bad\rdir")), None);
        assert_eq!(cd_command(Path::new("/tmp/bad\x1bdir")), None);
        assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec());
        assert_eq!(paste_bytes("x\x1b[201~y", true), b"\x1b[200~xy\x1b[201~".to_vec());
    }

    /// A real shell on a PTY: output reaches the screen, the integration marks arrive, and the
    /// directory is followed.
    #[test]
    fn shell_reports_prompt_and_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let integration = install_shell_integration(&tmp.path().join("integration")).unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let work = tmp.path().join("work dir");
        std::fs::create_dir_all(&work).unwrap();
        let (term, mut rx) = spawn(Spawn {
            cwd: tmp.path().to_path_buf(),
            size: Size { rows: 24, cols: 80, cell_w: 8, cell_h: 16 },
            shell: Some("/bin/zsh".into()),
            argv: None,
            integration: Some(integration),
            scrollback: 1000,
            // No user zsh files, so the prompt is predictable.
            env: vec![("HOME".into(), home.clone().into_os_string())],
        })
        .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let wait_for = |rx: &mut mpsc::UnboundedReceiver<TermEvent>, want: &dyn Fn(&TermEvent) -> bool| {
            rt.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    while let Some(e) = rx.recv().await {
                        if want(&e) {
                            return e;
                        }
                    }
                    panic!("terminal closed");
                })
                .await
                .expect("timed out")
            })
        };
        wait_for(&mut rx, &|e| *e == TermEvent::Prompt);
        assert_eq!(term.busy(), Some(false));
        term.write(&cd_command(&work).unwrap());
        let TermEvent::Cwd(cwd) = wait_for(&mut rx, &|e| matches!(e, TermEvent::Cwd(p) if p.ends_with("work dir")))
        else {
            unreachable!()
        };
        assert_eq!(cwd.canonicalize().unwrap(), work.canonicalize().unwrap());
        assert_eq!(term.shell_cwd().map(|p| p.canonicalize().unwrap()), Some(work.canonicalize().unwrap()));
        term.write(b"echo duskc-$((40+2))\r");
        wait_for(&mut rx, &|e| *e == TermEvent::CommandFinished(Some(0)));
        let screen = {
            let t = term.term.lock();
            let grid = t.grid();
            (0..grid.screen_lines())
                .map(|l| {
                    let row = &grid[alacritty_terminal::index::Line(l as i32)];
                    (0..grid.columns()).map(|c| row[alacritty_terminal::index::Column(c)].c).collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(screen.contains("duskc-42"), "{screen}");
        term.resize(Size { rows: 30, cols: 100, cell_w: 8, cell_h: 16 });
        assert_eq!(term.term.lock().grid().columns(), 100);
        term.write(b"exit 3\r");
        assert_eq!(wait_for(&mut rx, &|e| matches!(e, TermEvent::Exited(_))), TermEvent::Exited(Some(3)));
    }
}
