//! Run a child process with its stdin/stdout connected to a caller's session.
//!
//! Used for file-transfer programs (`sz`/`rz`) and native doors. The child runs in its
//! own process group so everything it starts can be killed together, and it is always
//! killed when the bridge ends early: caller hung up, time limit, idle limit, too much
//! input, or the server cancelled it. It first gets SIGHUP, which is what a dropped
//! carrier looks like to a door (games save and exit on it), then SIGTERM, then SIGKILL.

use std::future::Future;
use std::io;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use nix::sys::signal::{killpg, Signal};
use nix::unistd::Pid;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::Instant;

/// How long a child gets to save and exit after SIGHUP before SIGTERM.
const HUP_GRACE: Duration = Duration::from_secs(2);
/// How long a child gets to exit after SIGTERM before SIGKILL.
const TERM_GRACE: Duration = Duration::from_secs(1);
/// How long to keep forwarding output after the child exits (data still in the pipe).
const DRAIN_TIME: Duration = Duration::from_secs(2);

/// Limits for one bridged run.
#[derive(Debug, Clone)]
pub struct Limits {
    /// Wall-clock limit for the whole run.
    pub wall: Duration,
    /// End the run if no bytes move in either direction for this long.
    pub idle: Duration,
    /// End the run if the caller sends more than this many bytes.
    pub max_input: Option<u64>,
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
    mut cmd: Command,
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
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = cmd.spawn()?;
    let mut guard = GroupGuard {
        pgid: child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .map(Pid::from_raw),
    };
    let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("child pipes missing"));
    };
    if let Some(stderr) = child.stderr.take() {
        let label = label.to_owned();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = line.trim();
                if !line.is_empty() {
                    tracing::debug!(program = %label, "{line}");
                }
            }
        });
    }

    let start = Instant::now();
    let counters = Counters::new(start);
    let end = tokio::select! {
        e = pump_in(reader, &mut stdin, &counters, limits.max_input) => e,
        () = pump_out(&mut stdout, writer, &counters, false) => End::Disconnected,
        status = child.wait() => End::Exited(status.ok().and_then(|s: ExitStatus| s.code())),
        () = tokio::time::sleep_until(start + limits.wall) => End::TimedOut,
        () = counters.idle(limits.idle) => End::Idle,
        () = cancel => End::Cancelled,
    };
    drop(stdin);

    match end {
        End::Exited(_) => {
            // Forward whatever the child wrote just before exiting.
            let _ =
                tokio::time::timeout(DRAIN_TIME, pump_out(&mut stdout, writer, &counters, true))
                    .await;
            // Anything the child left running in its group goes too.
            guard.signal(Signal::SIGKILL);
        }
        _ => stop(&mut child, &guard).await,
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
    Ok(report)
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
async fn pump_in<R>(
    reader: &mut R,
    stdin: &mut ChildStdin,
    counters: &Counters,
    max: Option<u64>,
) -> End
where
    R: AsyncRead + Unpin + ?Sized,
{
    let mut buf = [0u8; 8192];
    let mut stdin_open = true;
    loop {
        let n = match reader.read(&mut buf).await {
            Ok(0) | Err(_) => return End::Disconnected,
            Ok(n) => n,
        };
        counters.touch();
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
async fn pump_out<W>(
    stdout: &mut ChildStdout,
    writer: &mut W,
    counters: &Counters,
    stop_at_eof: bool,
) where
    W: AsyncWrite + Unpin + ?Sized,
{
    let mut buf = [0u8; 8192];
    loop {
        let n = match stdout.read(&mut buf).await {
            Ok(0) | Err(_) if stop_at_eof => return,
            Ok(0) | Err(_) => return std::future::pending().await,
            Ok(n) => n,
        };
        counters.touch();
        counters.bytes_out.fetch_add(n as u64, Ordering::Relaxed);
        if writer.write_all(&buf[..n]).await.is_err() || writer.flush().await.is_err() {
            return;
        }
    }
}
