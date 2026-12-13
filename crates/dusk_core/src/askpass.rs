//! `SSH_ASKPASS` for Dusk Commander (SPEC §2.3): when `ssh` needs a password, a key passphrase, or a
//! yes for an unknown host key, it runs the Dusk Commander binary itself in helper mode. The helper
//! passes the prompt over a private Unix socket to the running app, which shows a dialog,
//! and prints the answer for `ssh`.
//!
//! The socket lives in a folder only this user can open, and every request must carry a
//! random token that only `ssh` processes started by this app have. Answers are wiped from
//! memory after use and never logged.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use dusk_vfs::CancellationToken;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

const SOCKET_ENV: &str = "DUSKC_ASKPASS_SOCKET";
const TOKEN_ENV: &str = "DUSKC_ASKPASS_TOKEN";
/// Set per connection by `dusk_vfs`, so the dialog can name the host.
pub const HOST_ENV: &str = "DUSKC_ASKPASS_HOST";

/// What `ssh` is asking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskKind {
    /// A password, passphrase or PIN: typed into a masked field.
    Secret,
    /// An unknown host key: the prompt shows its fingerprint; the answer is `yes` or `no`.
    HostKey,
    /// A yes/no confirmation (`SSH_ASKPASS_PROMPT=confirm`, e.g. an agent key added with
    /// `-c`).
    Confirm,
    /// Information only, e.g. "touch your security key" (`SSH_ASKPASS_PROMPT=none`); `ssh`
    /// ends it itself.
    Notice,
}

impl AskKind {
    fn byte(self) -> u8 {
        match self {
            Self::Secret => 0,
            Self::HostKey => 1,
            Self::Confirm => 2,
            Self::Notice => 3,
        }
    }

    fn from_byte(b: u8) -> Option<Self> {
        Some(match b {
            0 => Self::Secret,
            1 => Self::HostKey,
            2 => Self::Confirm,
            3 => Self::Notice,
            _ => return None,
        })
    }

    /// From `ssh`'s prompt text and `SSH_ASKPASS_PROMPT`.
    pub fn classify(prompt: &str, hint: Option<&str>) -> Self {
        match hint {
            Some("confirm") => Self::Confirm,
            Some("none") => Self::Notice,
            _ if prompt.contains("(yes/no") && {
                // Every ssh host-key question: unknown host, changed key, and "the host key
                // for X differs from the key for the IP address".
                let p = prompt.to_ascii_lowercase();
                p.contains("authenticity of host")
                    || p.contains("fingerprint")
                    || p.contains("host key")
                    || p.contains("continue connecting")
            } =>
            {
                Self::HostKey
            }
            _ => Self::Secret,
        }
    }
}

/// One question for the user. Send the answer (or `None` to refuse) through `reply`;
/// `gone` fires if `ssh` stopped waiting.
pub struct AskRequest {
    pub host: String,
    pub prompt: String,
    pub kind: AskKind,
    pub reply: oneshot::Sender<Option<Zeroizing<String>>>,
    pub gone: CancellationToken,
}

/// The running bridge: the environment to give `ssh`, and the questions it asks.
pub struct Askpass {
    pub env: Vec<(OsString, OsString)>,
    pub requests: mpsc::UnboundedReceiver<AskRequest>,
    dir: PathBuf,
}

impl Drop for Askpass {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; 24];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Starts the bridge (on the I/O runtime). `program` is the Dusk Commander binary, which `ssh` runs
/// as its askpass helper.
pub async fn start(program: PathBuf) -> io::Result<Askpass> {
    let dir = std::env::temp_dir().join(format!("duskc-askpass-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let socket = dir.join("s");
    let listener = UnixListener::bind(&socket)?;
    let token = random_token()?;
    let (tx, requests) = mpsc::unbounded_channel();
    let expected = token.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (tx, expected) = (tx.clone(), expected.clone());
            tokio::spawn(async move {
                let _ = serve(stream, &expected, tx).await;
            });
        }
    });
    let env = vec![
        ("SSH_ASKPASS".into(), program.into_os_string()),
        ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
        (SOCKET_ENV.into(), socket.into_os_string()),
        (TOKEN_ENV.into(), token.into()),
    ];
    Ok(Askpass { env, requests, dir })
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn read_field(s: &mut UnixStream) -> io::Result<Vec<u8>> {
    let len = s.read_u32().await? as usize;
    if len > 64 * 1024 {
        return Err(io::Error::other("field too long"));
    }
    let mut buf = vec![0u8; len];
    s.read_exact(&mut buf).await?;
    Ok(buf)
}

fn peer_matches_uid(s: &UnixStream) -> bool {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: `getpeereid` writes into valid stack pointers for an open Unix domain socket.
    unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) == 0 && uid == libc::geteuid() }
}

async fn serve(mut s: UnixStream, token: &str, tx: mpsc::UnboundedSender<AskRequest>) -> io::Result<()> {
    if !peer_matches_uid(&s) {
        tracing::warn!("askpass request from another user refused");
        return Ok(());
    }
    let header = tokio::time::timeout(Duration::from_secs(10), async {
        let got = read_field(&mut s).await?;
        if !same(&got, token.as_bytes()) {
            return Ok(None);
        }
        let host = String::from_utf8_lossy(&read_field(&mut s).await?).into_owned();
        let kind = AskKind::from_byte(s.read_u8().await?).ok_or_else(|| io::Error::other("bad kind"))?;
        let prompt = String::from_utf8_lossy(&read_field(&mut s).await?).into_owned();
        Ok::<_, io::Error>(Some((host, kind, prompt)))
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "askpass header timed out"))??;
    let Some((host, kind, prompt)) = header else {
        tracing::warn!("askpass request with a wrong token refused");
        return Ok(());
    };
    let (reply, answer) = oneshot::channel();
    let gone = CancellationToken::new();
    if tx.send(AskRequest { host, prompt, kind, reply, gone: gone.clone() }).is_err() {
        return Ok(());
    }
    let (mut rd, mut wr) = s.into_split();
    let mut probe = [0u8; 1];
    let answer = tokio::select! {
        a = answer => a.ok().flatten(),
        // The helper hung up: ssh gave up or was stopped.
        _ = rd.read(&mut probe) => {
            gone.cancel();
            return Ok(());
        }
    };
    match answer {
        Some(text) => {
            wr.write_u8(1).await?;
            wr.write_u32(text.len() as u32).await?;
            wr.write_all(text.as_bytes()).await?;
        }
        None => wr.write_u8(0).await?,
    }
    wr.flush().await
}

/// Helper mode: when `ssh` runs Dusk Commander as `SSH_ASKPASS`, asks the app and returns the exit
/// code. `None` when this process isn't an askpass helper.
pub fn helper_main() -> Option<i32> {
    let socket = std::env::var_os(SOCKET_ENV)?;
    let token = std::env::var(TOKEN_ENV).ok()?;
    let prompt: String = std::env::args().nth(1).unwrap_or_default();
    let host = std::env::var(HOST_ENV).unwrap_or_default();
    let kind = AskKind::classify(&prompt, std::env::var("SSH_ASKPASS_PROMPT").ok().as_deref());
    Some(match ask(Path::new(&socket), &token, &host, kind, &prompt) {
        Ok(Some(answer)) => {
            let mut out = io::stdout().lock();
            let ok = out.write_all(answer.as_bytes()).and_then(|_| out.write_all(b"\n")).and_then(|_| out.flush());
            if ok.is_ok() { 0 } else { 1 }
        }
        Ok(None) | Err(_) => 1,
    })
}

fn ask(socket: &Path, token: &str, host: &str, kind: AskKind, prompt: &str) -> io::Result<Option<Zeroizing<String>>> {
    let mut s = std::os::unix::net::UnixStream::connect(socket)?;
    let field = |s: &mut std::os::unix::net::UnixStream, b: &[u8]| -> io::Result<()> {
        s.write_all(&(b.len() as u32).to_be_bytes())?;
        s.write_all(b)
    };
    field(&mut s, token.as_bytes())?;
    field(&mut s, host.as_bytes())?;
    s.write_all(&[kind.byte()])?;
    field(&mut s, prompt.as_bytes())?;
    let mut status = [0u8; 1];
    s.read_exact(&mut status)?;
    if status[0] != 1 {
        return Ok(None);
    }
    let mut len = [0u8; 4];
    s.read_exact(&mut len)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > 64 * 1024 {
        return Err(io::Error::other("answer too long"));
    }
    let mut buf = Zeroizing::new(vec![0u8; len]);
    s.read_exact(&mut buf)?;
    Ok(Some(Zeroizing::new(String::from_utf8_lossy(&buf).into_owned())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn classifies_prompts() {
        assert_eq!(AskKind::classify("me@prod's password: ", None), AskKind::Secret);
        assert_eq!(AskKind::classify("Enter passphrase for key '/x': ", None), AskKind::Secret);
        let host_key = "The authenticity of host 'prod' can't be established.\nED25519 key fingerprint is SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(AskKind::classify(host_key, None), AskKind::HostKey);
        let changed_ip = "Warning: the ECDSA host key for 'prod' differs from the key for the IP address '10.0.0.5'\nOffending key for IP in /Users/me/.ssh/known_hosts:12\nMatching host key in /Users/me/.ssh/known_hosts:7\nAre you sure you want to continue connecting (yes/no)? ";
        assert_eq!(AskKind::classify(changed_ip, None), AskKind::HostKey);
        assert_eq!(AskKind::classify("Allow use of key?", Some("confirm")), AskKind::Confirm);
        assert_eq!(AskKind::classify("Confirm user presence", Some("none")), AskKind::Notice);
    }

    #[test]
    fn round_trip_and_wrong_token() {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let mut bridge = rt.block_on(start(PathBuf::from("/bin/false"))).unwrap();
        let env: std::collections::HashMap<_, _> = bridge.env.iter().cloned().collect();
        let socket = PathBuf::from(&env[&OsString::from(SOCKET_ENV)]);
        let token = env[&OsString::from(TOKEN_ENV)].to_string_lossy().into_owned();
        assert_eq!(std::fs::metadata(socket.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);

        let (s2, t2) = (socket.clone(), token.clone());
        let helper = std::thread::spawn(move || ask(&s2, &t2, "prod", AskKind::Secret, "password: "));
        let req = rt.block_on(bridge.requests.recv()).unwrap();
        assert_eq!((req.host.as_str(), req.prompt.as_str(), req.kind), ("prod", "password: ", AskKind::Secret));
        req.reply.send(Some(Zeroizing::new("hunter2".into()))).unwrap();
        assert_eq!(helper.join().unwrap().unwrap().as_deref().map(String::as_str), Some("hunter2"));

        // Refused: the helper gets no answer.
        let (s2, t2) = (socket.clone(), token.clone());
        let helper = std::thread::spawn(move || {
            ask(&s2, &t2, "prod", AskKind::HostKey, "The authenticity of host 'prod' can't be established (yes/no)? ")
        });
        let req = rt.block_on(bridge.requests.recv()).unwrap();
        drop(req.reply);
        assert!(helper.join().unwrap().unwrap().is_none());

        // A wrong token never reaches the app.
        let s2 = socket.clone();
        let helper = std::thread::spawn(move || ask(&s2, "not-the-token", "prod", AskKind::Secret, "x"));
        assert!(helper.join().unwrap().is_err());
        assert!(bridge.requests.try_recv().is_err());
    }
}
