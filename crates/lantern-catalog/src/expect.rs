//! Drive interactive programs: wait for text, type an answer.
//!
//! Used for DOS setup programs (run in a pseudo-terminal under `dosemu -t`), and by
//! [`crate::verify`] to play a door the way a caller would.

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::{CatalogError, Result};

/// One step of a script: wait for `expect` (case-insensitive, colour codes ignored), then
/// type `send`. Either may be left out; `wait_secs` pauses first. `nudge` is typed every
/// few seconds while waiting, for intros that vary ("<more>", "[press a key]").
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    #[serde(default)]
    pub expect: Option<String>,
    #[serde(default)]
    pub send: Option<String>,
    #[serde(default)]
    pub wait_secs: Option<f64>,
    #[serde(default)]
    pub nudge: Option<String>,
}

impl Step {
    /// Fill placeholders in both strings.
    pub fn fill(&self, vars: &[(&str, String)]) -> Step {
        let f = |s: &Option<String>| s.as_ref().map(|s| fill(s, vars));
        Step {
            expect: f(&self.expect),
            send: f(&self.send),
            wait_secs: self.wait_secs,
            nudge: f(&self.nudge),
        }
    }
}

/// Replace `{name}` placeholders.
pub fn fill(s: &str, vars: &[(&str, String)]) -> String {
    let mut out = s.to_owned();
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

/// Text as a person would read it: escape sequences removed, CP437 bytes above 127 shown
/// as `?`, lower case.
pub fn plain(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        if b == 0x1b {
            i += 1;
            if raw.get(i) == Some(&b'[') {
                i += 1;
                while i < raw.len() && !(0x40..=0x7e).contains(&raw[i]) {
                    i += 1;
                }
            } else if raw.get(i) == Some(&b']') {
                while i < raw.len() && raw[i] != 0x07 && raw[i] != b'\\' {
                    i += 1;
                }
            } else if matches!(raw.get(i), Some(b'(' | b')' | b'*' | b'+' | b'#' | b'%')) {
                // Character-set and line-size selection: ESC ( B and friends.
                i += 1;
            }
            i += 1;
            continue;
        }
        out.push(if b.is_ascii() {
            b.to_ascii_lowercase() as char
        } else {
            '?'
        });
        i += 1;
    }
    out
}

/// How long a screen must stay unchanged after a keypress to count as the program waiting.
const QUIET: Duration = Duration::from_millis(1500);

/// Types bytes into the program.
type Typist = Box<dyn FnMut(&[u8]) -> std::io::Result<()> + Send>;

const SCREEN_ROWS: std::num::NonZeroU16 = match std::num::NonZeroU16::new(25) {
    Some(n) => n,
    None => std::num::NonZeroU16::MIN,
};
const SCREEN_COLS: std::num::NonZeroU16 = match std::num::NonZeroU16::new(80) {
    Some(n) => n,
    None => std::num::NonZeroU16::MIN,
};

/// What `raw` output leaves on an 80x25 screen, as one line of words (for reports).
pub fn render(raw: &[u8]) -> String {
    let mut p = vt100::Parser::new(SCREEN_ROWS, SCREEN_COLS, 0);
    p.process(raw);
    p.screen()
        .contents()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Output of a running program, and a way to type into it.
pub struct Driver {
    rx: Receiver<Vec<u8>>,
    send: Typist,
    pub transcript: Vec<u8>,
    /// How far into the plain text earlier expects matched.
    seen: usize,
    /// The screen as a terminal would show it. Full-screen programs (DOSEMU's terminal
    /// mode) redraw only what changed, so text can be on screen without ever appearing
    /// whole in the output.
    screen: vt100::Parser,
    /// Transcript length at the last match or keypress: the screen only counts once the
    /// program has said something since, so text left over from before doesn't match.
    fresh_from: usize,
    /// When the program last wrote something, or we last typed: a screen that has been
    /// quiet since is the program waiting at what it shows.
    activity: Instant,
    closed: bool,
}

impl Driver {
    pub fn new(
        rx: Receiver<Vec<u8>>,
        send: impl FnMut(&[u8]) -> std::io::Result<()> + Send + 'static,
    ) -> Driver {
        Driver {
            rx,
            send: Box::new(send),
            transcript: Vec::new(),
            seen: 0,
            screen: vt100::Parser::new(SCREEN_ROWS, SCREEN_COLS, 0),
            fresh_from: 0,
            activity: Instant::now(),
            closed: false,
        }
    }

    /// The screen's text, lower case.
    fn screen_text(&self) -> String {
        self.screen.screen().contents().to_lowercase()
    }

    fn pump(&mut self, until: Instant) {
        while !self.closed {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            match self.rx.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(d) => {
                    self.screen.process(&d);
                    self.transcript.extend_from_slice(&d);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.closed = true,
            }
        }
    }

    /// The next chunk of output, waiting up to `wait` (for proxying a program live).
    pub fn next_chunk(&mut self, wait: Duration) -> Option<Vec<u8>> {
        let before = self.transcript.len();
        if self.pump_one(Instant::now() + wait) {
            Some(self.transcript[before..].to_vec())
        } else {
            None
        }
    }

    /// Type bytes without waiting for a reply.
    pub fn send_raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.fresh_from = self.transcript.len();
        self.activity = Instant::now();
        (self.send)(bytes)
    }

    /// Take one chunk of output (waiting until `until` at most). False if none came.
    fn pump_one(&mut self, until: Instant) -> bool {
        if self.closed {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        match self.rx.recv_timeout(left.min(Duration::from_millis(200))) {
            Ok(d) => {
                self.screen.process(&d);
                self.transcript.extend_from_slice(&d);
                self.activity = Instant::now();
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => {
                self.closed = true;
                false
            }
        }
    }

    /// Wait up to `timeout` for `text`. The output and the screen are checked after every
    /// chunk the program sends, so text that is on screen only for a moment (a message
    /// just before a program exits) still counts.
    pub fn expect(&mut self, text: &str, timeout: Duration) -> Result<()> {
        let want = text.to_lowercase();
        let end = Instant::now() + timeout;
        loop {
            let p = plain(&self.transcript);
            if let Some(i) = p.get(self.seen..).and_then(|rest| rest.find(&want)) {
                self.seen += i + want.len();
                self.fresh_from = self.transcript.len();
                return Ok(());
            }
            // On screen, and either drawn since our last keypress or the program has
            // been quiet a while (an action that changed nothing on screen, like Save).
            let settled = self.activity.elapsed() >= QUIET;
            if (self.transcript.len() > self.fresh_from || settled)
                && self.screen_text().contains(&want)
            {
                self.seen = p.len();
                self.fresh_from = self.transcript.len();
                return Ok(());
            }
            if self.closed || Instant::now() >= end {
                let why = if self.closed {
                    "the program ended"
                } else {
                    "timed out"
                };
                let shown = self.screen_text();
                let shown = if shown.trim().is_empty() {
                    p.chars()
                        .rev()
                        .take(300)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect()
                } else {
                    shown
                };
                return Err(CatalogError::Step(format!(
                    "waiting for {text:?}: {why}. On screen: {:?}",
                    shown.split_whitespace().collect::<Vec<_>>().join(" ")
                )));
            }
            self.pump_one(end);
        }
    }

    /// Wait for `text`, typing `nudge` every 3 seconds until it appears.
    pub fn expect_nudging(&mut self, text: &str, nudge: &str, timeout: Duration) -> Result<()> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match self.expect(text, left.min(Duration::from_secs(3))) {
                Ok(()) => return Ok(()),
                Err(e) if left <= Duration::from_secs(3) || self.closed => return Err(e),
                Err(_) => self.send(nudge)?,
            }
        }
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        self.fresh_from = self.transcript.len();
        self.activity = Instant::now();
        (self.send)(text.as_bytes())
            .map_err(|e| CatalogError::Step(format!("typing {text:?}: {e}")))?;
        self.pump(Instant::now() + Duration::from_millis(300));
        Ok(())
    }

    /// Run a script; each expect may take up to `per_step`.
    pub fn run(&mut self, script: &[Step], per_step: Duration) -> Result<()> {
        for s in script {
            if let Some(w) = s.wait_secs {
                self.pump(Instant::now() + Duration::from_secs_f64(w.max(0.0)));
            }
            match (&s.expect, &s.nudge) {
                (Some(e), Some(n)) => self.expect_nudging(e, n, per_step)?,
                (Some(e), None) => self.expect(e, per_step)?,
                _ => {}
            }
            if let Some(t) = &s.send {
                self.send(t)?;
            }
        }
        Ok(())
    }

    /// Keep collecting output for a while (or until the program closes it).
    pub fn drain(&mut self, d: Duration) {
        self.pump(Instant::now() + d);
    }

    pub fn closed(&self) -> bool {
        self.closed
    }
}

fn reader_thread(mut r: impl Read + Send + 'static, tx: Sender<Vec<u8>>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        return;
                    }
                }
            }
        }
    });
}

/// Process groups of the setup programs running now, so they can be stopped if the
/// installer itself is interrupted (each runs in its own session, so it wouldn't get the
/// installer's Ctrl-C or hang-up).
static RUNNING: std::sync::Mutex<Vec<i32>> = std::sync::Mutex::new(Vec::new());

fn track(pgid: i32, on: bool) {
    if let Ok(mut r) = RUNNING.lock() {
        if on {
            r.push(pgid);
        } else {
            r.retain(|p| *p != pgid);
        }
    }
}

/// Kill every program started with [`spawn_pty`] that is still running (and everything
/// it started). For the installer's Ctrl-C/SIGTERM/SIGHUP handler.
pub fn stop_all() {
    let groups = RUNNING.lock().map(|r| r.clone()).unwrap_or_default();
    for g in groups {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(g),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
}

/// A child process and the driver talking to it.
pub struct Session {
    pub child: Child,
    pub driver: Driver,
}

impl Session {
    /// Stop the child (and anything it started): SIGTERM to its process group, then
    /// SIGKILL.
    pub fn stop(&mut self) {
        let raw = self.child.id() as i32;
        let pid = nix::unistd::Pid::from_raw(raw);
        let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGTERM);
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                // The group may outlive its leader (DOSEMU's wrapper starts the emulator).
                let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
                track(raw, false);
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
        let _ = self.child.wait();
        track(raw, false);
    }

    /// Wait for the child to exit by itself, up to `d`; stop it after that.
    pub fn finish(&mut self, d: Duration) -> Option<std::process::ExitStatus> {
        let end = Instant::now() + d;
        while Instant::now() < end {
            self.driver.drain(Duration::from_millis(200));
            if let Ok(Some(st)) = self.child.try_wait() {
                self.driver.drain(Duration::from_millis(300));
                let raw = self.child.id() as i32;
                let _ = nix::sys::signal::killpg(
                    nix::unistd::Pid::from_raw(raw),
                    nix::sys::signal::Signal::SIGKILL,
                );
                track(raw, false);
                return Some(st);
            }
        }
        self.stop();
        None
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            self.stop();
        }
    }
}

/// Start `cmd` on a new 80x25 pseudo-terminal as its controlling terminal (via
/// util-linux `setsid --ctty`, so no unsafe code is needed), in its own process group.
pub fn spawn_pty(cmd: &[String], cwd: &Path, env: &[(&str, String)]) -> Result<Session> {
    let ws = nix::pty::Winsize {
        ws_row: 25,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let pty = nix::pty::openpty(Some(&ws), None)
        .map_err(|e| CatalogError::Step(format!("openpty: {e}")))?;
    let slave: OwnedFd = pty.slave;
    let mut c = Command::new("setsid");
    c.arg("--ctty")
        .arg("--wait")
        .args(cmd)
        .current_dir(cwd)
        .env("TERM", "xterm")
        .env("COLUMNS", "80")
        .env("LINES", "25")
        .stdin(Stdio::from(slave.try_clone()?))
        .stdout(Stdio::from(slave.try_clone()?))
        .stderr(Stdio::from(slave));
    for (k, v) in env {
        c.env(k, v);
    }
    let child = c
        .spawn()
        .map_err(|e| CatalogError::Missing("setsid (util-linux)".into(), e.to_string()))?;
    // setsid makes the child a session and process-group leader (same id).
    track(child.id() as i32, true);
    let master = std::fs::File::from(pty.master);
    let writer = master.try_clone()?;
    let (tx, rx) = mpsc::channel();
    reader_thread(master, tx);
    let mut w = writer;
    let driver = Driver::new(rx, move |b| {
        w.write_all(b)?;
        w.flush()
    });
    Ok(Session { child, driver })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_strips_escapes() {
        assert_eq!(
            plain(b"\x1b[1;33mHello\x1b[0m \x1b]2;title\x07World\xdb"),
            "hello world?"
        );
        assert_eq!(
            plain(b"REGISTERED\x1b(B TW2002\x1b)0\x1b="),
            "registered tw2002"
        );
    }

    #[test]
    fn matches_text_assembled_by_cursor_moves() {
        let (tx, rx) = mpsc::channel();
        let mut d = Driver::new(rx, |_| Ok(()));
        // "Node editor" drawn in two pieces, as a screen-diffing terminal would.
        tx.send(b"\x1b[5;6Heditor: [X]\x1b[5;1HNode ".to_vec())
            .unwrap();
        d.expect("node editor", Duration::from_secs(2)).unwrap();
        // Still on screen, but nothing new since: no match yet...
        d.send("B").unwrap();
        assert!(d.expect("node editor", Duration::from_millis(500)).is_err());
        // ...until the program has been quiet a while (it saved without redrawing).
        d.expect("node editor", Duration::from_secs(3)).unwrap();
        tx.send(b"\x1b[6;1HPath:".to_vec()).unwrap();
        d.expect("path:", Duration::from_secs(2)).unwrap();
    }

    #[test]
    fn fill_placeholders() {
        let s = Step {
            expect: Some("Node {node}".into()),
            send: Some("{node}\r".into()),
            wait_secs: None,
            nudge: None,
        }
        .fill(&[("node", "3".into())]);
        assert_eq!(s.expect.as_deref(), Some("Node 3"));
        assert_eq!(s.send.as_deref(), Some("3\r"));
    }

    #[test]
    fn drives_a_shell_in_a_pty() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = spawn_pty(
            &[
                "sh".into(),
                "-c".into(),
                "printf 'Name? '; read n; echo \"Hello $n\"; tty -s && echo has-tty".into(),
            ],
            dir.path(),
            &[],
        )
        .unwrap();
        s.driver
            .run(
                &[
                    Step {
                        expect: Some("name?".into()),
                        send: Some("Ada\r".into()),
                        wait_secs: None,
                        nudge: None,
                    },
                    Step {
                        expect: Some("hello ada".into()),
                        ..Step::default()
                    },
                    Step {
                        expect: Some("has-tty".into()),
                        ..Step::default()
                    },
                ],
                Duration::from_secs(10),
            )
            .unwrap();
        assert!(s.finish(Duration::from_secs(5)).is_some());
    }

    #[test]
    fn expect_reports_timeout_with_output() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = spawn_pty(
            &["sh".into(), "-c".into(), "echo nope".into()],
            dir.path(),
            &[],
        )
        .unwrap();
        let e = s
            .driver
            .expect("never", Duration::from_secs(2))
            .unwrap_err();
        assert!(e.to_string().contains("nope"), "{e}");
    }
}
