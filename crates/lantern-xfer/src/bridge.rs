//! Run a child process with its stdin/stdout connected to a caller's session.
//!
//! Used for file-transfer programs (`sz`/`rz`) and native doors. The child runs in its
//! own process group so everything it starts can be killed together, and it is always
//! killed when the bridge ends early: caller hung up, time limit, idle limit, too much
//! input, or the server cancelled it. It first gets SIGHUP, which is what a dropped
//! carrier looks like to a door (games save and exit on it), then SIGTERM, then SIGKILL.

use std::future::Future;
use std::io;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nix::sys::signal::{killpg, Signal};
use nix::unistd::Pid;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::Instant;

/// How long a child gets to save and exit after SIGHUP before SIGTERM.
const HUP_GRACE: Duration = Duration::from_secs(2);
/// How long a child gets to exit after SIGTERM before SIGKILL.
const TERM_GRACE: Duration = Duration::from_secs(1);
/// How long to keep forwarding output after the child exits (data still in the pipe).
const DRAIN_TIME: Duration = Duration::from_secs(2);

/// Rewrites a chunk of the child's output for the caller.
pub type OutputMap = fn(&[u8]) -> Vec<u8>;

/// Limits for one bridged run.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Wall-clock limit for the whole run.
    pub wall: Duration,
    /// End the run if no bytes move in either direction for this long.
    pub idle: Duration,
    /// End the run if the caller sends more than this many bytes.
    pub max_input: Option<u64>,
    /// Rewrite the child's output before it reaches the caller (e.g. CP437 to UTF-8
    /// for a door on a UTF-8 terminal). Must be stateless: it sees arbitrary chunks.
    pub output_map: Option<OutputMap>,
}

/// Why a bridged run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The child exited by itself; `None` if it was killed by a signal.
    Exited(Option<i32>),
    /// The caller's connection closed.
    Disconnected,
    TimedOut,
    Idle,
    TooMuchInput,
    /// The `cancel` future completed (server shutdown, sysop kick, time up).
    Cancelled,
}

impl End {
    pub fn success(self) -> bool {
        self == End::Exited(Some(0))
    }
}

/// What happened during a bridged run.
#[derive(Debug, Clone)]
pub struct Report {
    pub end: End,
    /// Bytes from the caller to the child.
    pub bytes_in: u64,
    /// Bytes from the child to the caller.
    pub bytes_out: u64,
    pub elapsed: Duration,
}

/// Kills the child's whole process group if dropped while armed, so a bridge future
/// that is cancelled (e.g. the session task ends) never leaves processes behind.
struct GroupGuard {
    pgid: Option<Pid>,
}

impl GroupGuard {
    fn signal(&self, sig: Signal) {
        if let Some(pgid) = self.pgid {
            // ESRCH (already gone) is expected and harmless.
            let _ = killpg(pgid, sig);
        }
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        self.signal(Signal::SIGKILL);
    }
}

/// Run `cmd`, bridging its stdin/stdout to `reader`/`writer` until it exits or a limit
/// is hit. Its stderr is logged at debug level under `label`.
///
/// Errors only if the program can't be started; everything after that is a [`Report`].
pub async fn run<R, W, C>(
    cmd: Command,
    label: &str,
    reader: &mut R,
    writer: &mut W,
    limits: &Limits,
    cancel: C,
) -> io::Result<Report>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
    C: Future<Output = ()>,
{
    let (mut child, guard) = spawn(cmd, label)?;
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("child pipes missing"));
    };
    log_lines(child.stderr.take(), label);
    let cancel = std::pin::pin!(cancel);
    Ok(drive(
        &mut child,
        guard,
        label,
        &mut stdout,
        &mut stdin,
        reader,
        writer,
        limits,
        cancel,
        Input::Immediate,
    )
    .await)
}

/// Like [`run`], but the caller is joined to a serial port the child creates as a
/// pseudo-terminal at `port` (DOSEMU's `$_com1 = "pts <path>"`), not to its stdio. The
/// child's stdin is held open (and never written) and its output only logged.
///
/// Waits up to `port_wait` for the port to appear; if it doesn't, the child is killed
/// and an error returned.
#[allow(clippy::too_many_arguments)]
pub async fn run_serial<R, W, C>(
    cmd: Command,
    label: &str,
    port: &Path,
    port_wait: Duration,
    reader: &mut R,
    writer: &mut W,
    limits: &Limits,
    cancel: C,
) -> io::Result<Report>
where
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
    C: Future<Output = ()>,
{
    let (mut child, guard) = spawn(cmd, label)?;
    // Held open: DOSEMU quits at EOF on stdin.
    let _stdin = child.stdin.take();
    log_lines(child.stdout.take(), label);
    log_lines(child.stderr.take(), label);
    let mut cancel = std::pin::pin!(cancel);
    let start = Instant::now();

    // Wait for the port, or for the child to give up first.
    let opened = loop {
        if port.exists() {
            break open_raw(port);
        }
        if start.elapsed() >= port_wait {
            break Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("{} never appeared", port.display()),
            ));
        }
        tokio::select! {
            status = child.wait() => {
                let end = End::Exited(status.ok().and_then(|s| s.code()));
                guard.signal(Signal::SIGKILL);
                return Ok(Report { end, bytes_in: 0, bytes_out: 0, elapsed: start.elapsed() });
            }
            () = cancel.as_mut() => {
                stop(&mut child, &guard).await;
                return Ok(Report { end: End::Cancelled, bytes_in: 0, bytes_out: 0, elapsed: start.elapsed() });
            }
            () = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    };
    let (mut port_r, mut port_w) = match opened {
        Ok(files) => files,
        Err(e) => {
            stop(&mut child, &guard).await;
            return Err(e);
        }
    };
    Ok(drive(
        &mut child,
        guard,
        label,
        &mut port_r,
        &mut port_w,
        reader,
        writer,
        limits,
        cancel,
        Input::AfterFirstOutput,
    )
    .await)
}

/// Open a pseudo-terminal in raw mode, as separate read and write handles (a pending
/// read on one never holds up writes on the other).
fn open_raw(path: &Path) -> io::Result<(tokio::fs::File, tokio::fs::File)> {
    use nix::sys::termios::{cfmakeraw, tcgetattr, tcsetattr, SetArg};
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(nix::libc::O_NOCTTY)
        .open(path)?;
    let mut t = tcgetattr(&file).map_err(io::Error::from)?;
    cfmakeraw(&mut t);
    tcsetattr(&file, SetArg::TCSANOW, &t).map_err(io::Error::from)?;
    let writer = file.try_clone()?;
    Ok((
        tokio::fs::File::from_std(file),
        tokio::fs::File::from_std(writer),
    ))
}

/// Start `cmd` in its own process group, with all stdio piped.
fn spawn(mut cmd: Command, label: &str) -> io::Result<(Child, GroupGuard)> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let child = cmd.spawn()?;
    tracing::debug!(program = %label, pid = child.id(), "started");
    let guard = GroupGuard {
        pgid: child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(Pid::from_raw),
    };
    Ok((child, guard))
}

/// Log a child's output line by line at debug level (and keep the pipe drained).
fn log_lines<S>(stream: Option<S>, label: &str)
where
    S: AsyncRead + Unpin + Send + 'static,
{
    let Some(stream) = stream else { return };
    let label = label.to_owned();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if !line.is_empty() {
                tracing::debug!(program = %label, "{line}");
            }
        }
    });
}

/// Pump between the caller and the child's link (stdio or serial port) until the child
/// exits or a limit is hit; then make sure the whole group is gone.
#[allow(clippy::too_many_arguments)]
async fn drive<LR, LW, R, W, C>(
    child: &mut Child,
    mut guard: GroupGuard,
    label: &str,
    link_r: &mut LR,
    link_w: &mut LW,
    reader: &mut R,
    writer: &mut W,
    limits: &Limits,
    cancel: std::pin::Pin<&mut C>,
    input: Input,
) -> Report
where
    LR: AsyncRead + Unpin,
    LW: AsyncWrite + Unpin,
    R: AsyncRead + Unpin + ?Sized,
    W: AsyncWrite + Unpin + ?Sized,
    C: Future<Output = ()>,
{
    let start = Instant::now();
    let counters = Counters::new(start);
    let end = tokio::select! {
        e = pump_in(reader, link_w, &counters, limits.max_input, input) => e,
        () = pump_out(link_r, writer, &counters, false, limits.output_map) => End::Disconnected,
        status = child.wait() => End::Exited(status.ok().and_then(|s: ExitStatus| s.code())),
        () = tokio::time::sleep_until(start + limits.wall) => End::TimedOut,
        () = counters.idle(limits.idle) => End::Idle,
        () = cancel => End::Cancelled,
    };

    match end {
        End::Exited(_) => {
            // Forward whatever the child wrote just before exiting.
            let _ = tokio::time::timeout(
                DRAIN_TIME,
                pump_out(link_r, writer, &counters, true, limits.output_map),
            )
            .await;
            // Anything the child left running in its group goes too.
            guard.signal(Signal::SIGKILL);
        }
        _ => stop(child, &guard).await,
    }
    guard.pgid = None;
    let _ = writer.flush().await;

    let report = Report {
        end,
        bytes_in: counters.bytes_in.load(Ordering::Relaxed),
        bytes_out: counters.bytes_out.load(Ordering::Relaxed),
        elapsed: start.elapsed(),
    };
    tracing::debug!(program = %label, ?report, "bridge finished");
    report
}

/// SIGHUP the group, then SIGTERM, then SIGKILL, each after a grace period if the child
/// hasn't exited.
async fn stop(child: &mut Child, guard: &GroupGuard) {
    let mut exited = false;
    for (sig, grace) in [(Signal::SIGHUP, HUP_GRACE), (Signal::SIGTERM, TERM_GRACE)] {
        guard.signal(sig);
        if tokio::time::timeout(grace, child.wait()).await.is_ok() {
            exited = true;
            break;
        }
    }
    if !exited {
        guard.signal(Signal::SIGKILL);
        let _ = child.kill().await;
    }
    // Stragglers left in the group.
    guard.signal(Signal::SIGKILL);
}

struct Counters {
    start: Instant,
    /// Milliseconds since `start` of the last byte moved.
    last: AtomicU64,
    bytes_in: AtomicU64,
    bytes_out: AtomicU64,
}

impl Counters {
    fn new(start: Instant) -> Counters {
        Counters {
            start,
            last: AtomicU64::new(0),
            bytes_in: AtomicU64::new(0),
            bytes_out: AtomicU64::new(0),
        }
    }

    fn touch(&self) {
        let ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last.store(ms, Ordering::Relaxed);
    }

    async fn idle(&self, limit: Duration) {
        loop {
            let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
            let due = self.start + last + limit;
            if Instant::now() >= due {
                return;
            }
            tokio::time::sleep_until(due).await;
        }
    }
}

/// Caller → child. Returns only when the caller hangs up or sends too much.
/// When the caller's keys start reaching the child.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Immediate,
    /// Drop what the caller types until the child has written something: keys pressed
    /// while a DOS door boots (an Enter after the menu hotkey, impatient taps) were
    /// meant for the board, and would otherwise answer the door's first prompts.
    AfterFirstOutput,
}

async fn pump_in<R, L>(
    reader: &mut R,
    stdin: &mut L,
    counters: &Counters,
    max: Option<u64>,
    input: Input,
) -> End
where
    R: AsyncRead + Unpin + ?Sized,
    L: AsyncWrite + Unpin,
{
    let mut buf = [0u8; 8192];
    let mut stdin_open = true;
    loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) | Err(_) => return End::Disconnected,
            Ok(n) => n,
        };
        counters.touch();
        if input == Input::AfterFirstOutput && counters.bytes_out.load(Ordering::Relaxed) == 0 {
            tracing::debug!(
                bytes = n,
                "dropped type-ahead before the door's first output"
            );
            continue;
        }
        let total = counters.bytes_in.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        if max.is_some_and(|m| total > m) {
            return End::TooMuchInput;
        }
        // If the child stopped reading, keep draining the caller so a hang-up is still
        // noticed; the child's exit ends the run.
        if stdin_open && (stdin.write_all(&buf[..n]).await.is_err() || stdin.flush().await.is_err())
        {
            stdin_open = false;
        }
    }
}

/// Child → caller. Returns if the caller's side can't be written (hung up). At end of
/// stdout it returns if `stop_at_eof`, otherwise it just stops forwarding and waits
/// (the child's exit ends the run).
async fn pump_out<L, W>(
    stdout: &mut L,
    writer: &mut W,
    counters: &Counters,
    stop_at_eof: bool,
    map: Option<OutputMap>,
) where
    L: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + ?Sized,
{
    let mut buf = [0u8; 8192];
    loop {
        let n = match stdout.read(&mut buf).await {
            Ok(0) | Err(_) if stop_at_eof => return,
            // A pseudo-terminal reads EIO once the other end (DOSEMU) closes it.
            Ok(0) => {
                tracing::debug!("child output ended; waiting for it to exit");
                return std::future::pending().await;
            }
            Err(e) if e.raw_os_error() == Some(nix::libc::EIO) => {
                tracing::debug!("child closed its port; waiting for it to exit");
                return std::future::pending().await;
            }
            Err(e) => {
                tracing::warn!(error = %e, "can't read child output; waiting for it to exit");
                return std::future::pending().await;
            }
            Ok(n) => n,
        };
        counters.touch();
        counters.bytes_out.fetch_add(n as u64, Ordering::Relaxed);
        let mapped;
        let out = match map {
            Some(f) => {
                mapped = f(&buf[..n]);
                &mapped[..]
            }
            None => &buf[..n],
        };
        if writer.write_all(out).await.is_err() || writer.flush().await.is_err() {
            return;
        }
    }
}
