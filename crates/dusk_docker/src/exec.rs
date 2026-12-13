//! Running small probes inside a container (`bollard` exec, never the `docker` CLI).

use bollard::Docker;
use bollard::exec::{CreateExecOptions, StartExecResults};
use futures_util::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::client::DockerError;

#[derive(Debug, Default)]
pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// `None` when the engine didn't say (it always does for finished execs).
    pub code: Option<i64>,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_string()
    }
}

/// Runs `argv` in `container` and collects its output. Exec arguments travel as JSON strings,
/// so every argument must be UTF-8.
pub async fn run(
    docker: &Docker,
    container: &str,
    argv: &[&str],
    cancel: &CancellationToken,
) -> Result<Output, DockerError> {
    let exec = docker
        .create_exec(
            container,
            CreateExecOptions::<&str> {
                cmd: Some(argv.to_vec()),
                attach_stdout: Some(true),
                attach_stderr: Some(true),
                tty: Some(false),
                ..Default::default()
            },
        )
        .await?;
    let mut out = Output::default();
    let collect = async {
        if let StartExecResults::Attached { mut output, .. } = docker.start_exec(&exec.id, None).await? {
            while let Some(chunk) = output.next().await {
                match chunk? {
                    bollard::container::LogOutput::StdErr { message } => out.stderr.extend_from_slice(&message),
                    other => out.stdout.extend_from_slice(&other.into_bytes()),
                }
            }
        }
        Ok::<_, DockerError>(())
    };
    tokio::select! {
        r = collect => r?,
        _ = cancel.cancelled() => return Err(DockerError::Api("cancelled".into())),
    }
    out.code = docker.inspect_exec(&exec.id).await?.exit_code;
    Ok(out)
}

/// An interactive shell in a container (`e` in the Docker view): a TTY exec through `bollard`,
/// exposed as blocking byte streams so a terminal can drive it from its own thread.
pub struct Shell {
    /// Keys and pasted text for the program.
    pub input: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    /// The latest size asked for; one task applies it, so sizes never land out of order.
    size: tokio::sync::watch::Sender<(u16, u16)>,
    cancel: CancellationToken,
    exit: std::sync::Mutex<Option<std::sync::mpsc::Receiver<Option<i64>>>>,
}

/// The shell started in a container: bash when it has one, else sh.
pub const SHELL_ARGV: [&str; 3] =
    ["/bin/sh", "-c", "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi"];

impl Shell {
    /// Starts [`SHELL_ARGV`] in `container` with a `rows` × `cols` TTY, and returns it with its
    /// output (the TTY merges stdout and stderr; the channel closes when it exits). Call it on
    /// the I/O runtime (it keeps a handle to it for resizing and the stream pumps).
    pub async fn start(
        docker: &Docker,
        container: &str,
        rows: u16,
        cols: u16,
    ) -> Result<(Shell, std::sync::mpsc::Receiver<Vec<u8>>), DockerError> {
        let exec = docker
            .create_exec(
                container,
                CreateExecOptions::<&str> {
                    cmd: Some(SHELL_ARGV.to_vec()),
                    attach_stdin: Some(true),
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    tty: Some(true),
                    env: Some(vec!["TERM=xterm-256color", "COLORTERM=truecolor"]),
                    ..Default::default()
                },
            )
            .await?;
        let StartExecResults::Attached { mut output, mut input } = docker.start_exec(&exec.id, None).await? else {
            return Err(DockerError::Api("the engine didn't attach to the shell".into()));
        };
        let runtime = tokio::runtime::Handle::current();
        let cancel = CancellationToken::new();
        let (out_tx, out_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();
        // Output, then the exit code once it ends (or the shell is hung up).
        let (d, id, c) = (docker.clone(), exec.id.clone(), cancel.clone());
        runtime.spawn(async move {
            loop {
                tokio::select! {
                    chunk = output.next() => match chunk {
                        Some(Ok(chunk)) => {
                            if out_tx.send(chunk.into_bytes().to_vec()).is_err() {
                                break;
                            }
                        }
                        _ => break,
                    },
                    _ = c.cancelled() => break,
                }
            }
            drop(out_tx);
            let code = d.inspect_exec(&id).await.ok().and_then(|i| i.exit_code);
            let _ = exit_tx.send(code);
        });
        let c = cancel.clone();
        runtime.spawn(async move {
            use tokio::io::AsyncWriteExt;
            loop {
                tokio::select! {
                    bytes = in_rx.recv() => match bytes {
                        Some(b) => {
                            if input.write_all(&b).await.is_err() || input.flush().await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    },
                    _ = c.cancelled() => break,
                }
            }
            let _ = input.shutdown().await;
        });
        let (size_tx, mut size_rx) = tokio::sync::watch::channel((rows, cols));
        let (d, id, c) = (docker.clone(), exec.id.clone(), cancel.clone());
        runtime.spawn(async move {
            loop {
                let (height, width) = *size_rx.borrow_and_update();
                let opts = bollard::exec::ResizeExecOptions { height, width };
                if let Err(e) = d.resize_exec(&id, opts).await {
                    tracing::debug!(error = %e, "exec resize failed");
                }
                tokio::select! {
                    changed = size_rx.changed() => if changed.is_err() { break },
                    _ = c.cancelled() => break,
                }
            }
        });
        let shell = Shell { input: in_tx, size: size_tx, cancel, exit: std::sync::Mutex::new(Some(exit_rx)) };
        Ok((shell, out_rx))
    }

    /// Tells the TTY its new size (the shell redraws).
    pub fn resize(&self, rows: u16, cols: u16) {
        self.size.send_replace((rows, cols));
    }

    /// Hangs up: input closes and the streams stop. The shell gets EOF and exits.
    pub fn hang_up(&self) {
        self.cancel.cancel();
    }

    /// Waits for the exit code (blocking; once the output has ended). Later calls return `None`.
    pub fn wait(&self) -> Option<i64> {
        let rx = self.exit.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        rx.recv().ok().flatten()
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
