//! Buffered terminal output and key input for one caller.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{watch, Notify};
use tokio::time::Instant;

use crate::color::Attr;
use crate::cp437;
use crate::input::{Key, KeyDecoder};
use crate::session::{BoxedReader, BoxedWriter, Charset, Session, TermInfo};

/// How long to wait after a lone ESC for the rest of an escape sequence.
const ESC_TIMEOUT: Duration = Duration::from_millis(80);

/// Reasons the server ends a session from outside the current screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interrupt {
    /// Server shutting down; message for the caller.
    Shutdown(String),
    /// The caller's time limit ran out.
    TimeUp,
    /// The sysop disconnected the caller; message for them.
    Kicked(String),
}

#[derive(Debug, thiserror::Error)]
pub enum TermError {
    #[error("caller disconnected")]
    Disconnected,
    #[error("inactivity timeout")]
    Idle,
    #[error("session interrupted: {0:?}")]
    Interrupted(Interrupt),
    /// Something for this caller arrived (a page, a chat request) while the screen had
    /// asked to be told (see [`Terminal::arm_attention`]). Not an error: the screen
    /// handles the event and carries on.
    #[error("attention")]
    Attention,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type TermResult<T> = Result<T, TermError>;

/// One caller's terminal. Screens write text and read keys; limits (idle time, time
/// remaining, shutdown) are imposed by the server through [`Terminal::set_idle_timeout`]
/// and the interrupt channel, and surface as errors from [`Terminal::read_key`].
pub struct Terminal {
    reader: BoxedReader,
    writer: BoxedWriter,
    info: watch::Receiver<TermInfo>,
    decoder: KeyDecoder,
    out: Vec<u8>,
    ansi: bool,
    attr: Option<Attr>,
    idle_timeout: Option<Duration>,
    last_input: Instant,
    interrupt: watch::Receiver<Option<Interrupt>>,
    eof: bool,
    attention: Option<Arc<Notify>>,
    attention_armed: bool,
    tap: Option<OutputTap>,
}

/// Receives a copy of everything sent to the caller (for the sysop's node monitor).
pub type OutputTap = Box<dyn FnMut(&[u8]) + Send>;

impl Terminal {
    pub fn new(session: Session, interrupt: watch::Receiver<Option<Interrupt>>) -> Terminal {
        let utf8 = session.info.borrow().charset == Charset::Utf8;
        Terminal {
            reader: session.reader,
            writer: session.writer,
            info: session.info,
            decoder: KeyDecoder::new(utf8),
            out: Vec::with_capacity(4096),
            ansi: true,
            attr: None,
            idle_timeout: None,
            last_input: Instant::now(),
            interrupt,
            eof: false,
            attention: None,
            attention_armed: false,
            tap: None,
        }
    }

    /// Mirror all output to `tap` (called with each flushed chunk).
    pub fn set_output_tap(&mut self, tap: OutputTap) {
        self.tap = Some(tap);
    }

    /// Connect the signal the server raises when events arrive for this caller.
    pub fn set_attention(&mut self, notify: Arc<Notify>) {
        self.attention = Some(notify);
    }

    /// While armed, a raised attention signal makes key reads return
    /// [`TermError::Attention`]. Screens arm it only where they can handle events (the
    /// command prompt, waiting for a chat partner, chat itself). Returns the old setting.
    pub fn arm_attention(&mut self, armed: bool) -> bool {
        std::mem::replace(&mut self.attention_armed, armed)
    }

    /// A handle that follows terminal changes (size, charset).
    pub fn info_watch(&self) -> watch::Receiver<TermInfo> {
        self.info.clone()
    }

    pub fn info(&self) -> TermInfo {
        self.info.borrow().clone()
    }

    fn charset(&self) -> Charset {
        self.info.borrow().charset
    }

    /// Whether ANSI colour and cursor control is in use.
    pub fn ansi(&self) -> bool {
        self.ansi
    }

    pub fn set_ansi(&mut self, on: bool) {
        self.ansi = on;
        self.attr = None;
    }

    /// Set by the server, never by screens.
    pub fn set_idle_timeout(&mut self, timeout: Option<Duration>) {
        self.idle_timeout = timeout;
    }

    // ---- output --------------------------------------------------------------------

    /// Write text. `\n` becomes CR LF. Characters are converted for the terminal's charset.
    pub fn print(&mut self, s: &str) {
        let charset = self.charset();
        for (i, part) in s.split('\n').enumerate() {
            if i > 0 {
                self.out.extend_from_slice(b"\r\n");
            }
            match charset {
                Charset::Cp437 => cp437::encode(part, &mut self.out),
                Charset::Utf8 => self.out.extend_from_slice(part.as_bytes()),
            }
        }
    }

    pub fn println(&mut self, s: &str) {
        self.print(s);
        self.out.extend_from_slice(b"\r\n");
    }

    pub fn newline(&mut self) {
        self.out.extend_from_slice(b"\r\n");
    }

    /// Switch colour (no-op without ANSI or if already current).
    pub fn color(&mut self, attr: Attr) {
        if self.ansi && self.attr != Some(attr) {
            self.out.extend_from_slice(attr.sgr().as_bytes());
            self.attr = Some(attr);
        }
    }

    /// Print in a colour.
    pub fn put(&mut self, attr: Attr, s: &str) {
        self.color(attr);
        self.print(s);
    }

    pub fn clear_screen(&mut self) {
        if self.ansi {
            self.out.extend_from_slice(b"\x1b[0m\x1b[2J\x1b[H");
            self.attr = None;
        } else {
            self.out.extend_from_slice(b"\r\n\r\n");
        }
    }

    /// Move the cursor (1-based). Ignored without ANSI.
    pub fn goto(&mut self, row: u16, col: u16) {
        if self.ansi {
            self.out
                .extend_from_slice(format!("\x1b[{row};{col}H").as_bytes());
        }
    }

    /// Move to a column on the current row (1-based).
    pub fn column(&mut self, col: u16) {
        if self.ansi {
            self.out
                .extend_from_slice(format!("\x1b[{col}G").as_bytes());
        }
    }

    pub fn cursor_up(&mut self, n: u16) {
        if self.ansi && n > 0 {
            self.out.extend_from_slice(format!("\x1b[{n}A").as_bytes());
        }
    }

    pub fn clear_eol(&mut self) {
        if self.ansi {
            self.out.extend_from_slice(b"\x1b[K");
        }
    }

    /// Ask the terminal where the cursor is (reply arrives as `Key::CursorReport`).
    pub fn request_cursor_position(&mut self) {
        self.out.extend_from_slice(b"\x1b[6n");
    }

    /// Write CP437 bytes that may contain ANSI escapes (e.g. an .ans file), converting
    /// glyph bytes for UTF-8 terminals. A SAUCE record or EOF (0x1A) ends the data.
    pub fn write_ans(&mut self, data: &[u8]) {
        let data = match data.iter().position(|&b| b == 0x1a) {
            Some(i) => &data[..i],
            None => data,
        };
        match self.charset() {
            Charset::Cp437 => self.out.extend_from_slice(data),
            Charset::Utf8 => {
                let mut in_escape = false;
                let mut buf = [0u8; 4];
                for &b in data {
                    if in_escape {
                        self.out.push(b);
                        if (0x40..=0x7e).contains(&b) && b != b'[' {
                            in_escape = false;
                        }
                        continue;
                    }
                    match b {
                        0x1b => {
                            in_escape = true;
                            self.out.push(b);
                        }
                        b'\r' | b'\n' | 0x08 | b'\t' => self.out.push(b),
                        0x20..=0x7e => self.out.push(b),
                        _ => self
                            .out
                            .extend_from_slice(cp437::to_char(b).encode_utf8(&mut buf).as_bytes()),
                    }
                }
            }
        }
        // The file may have left any colour set.
        self.attr = None;
    }

    /// Send buffered output.
    pub async fn flush(&mut self) -> TermResult<()> {
        if !self.out.is_empty() {
            if let Some(tap) = self.tap.as_mut() {
                tap(&self.out);
            }
            let r = self.writer.write_all(&self.out).await;
            self.out.clear();
            if r.is_err() {
                return Err(TermError::Disconnected);
            }
            if self.writer.flush().await.is_err() {
                return Err(TermError::Disconnected);
            }
        }
        Ok(())
    }

    /// Bytes buffered but not yet flushed (for tests).
    pub fn pending_output(&self) -> &[u8] {
        &self.out
    }

    /// Flush and shut down the write side.
    pub async fn close(&mut self) {
        let _ = self.flush().await;
        let _ = self.writer.shutdown().await;
    }

    // ---- input ---------------------------------------------------------------------

    fn check_interrupt(&mut self) -> TermResult<()> {
        if let Some(i) = self.interrupt.borrow_and_update().clone() {
            return Err(TermError::Interrupted(i));
        }
        Ok(())
    }

    /// Wait for the next key. Flushes output first.
    pub async fn read_key(&mut self) -> TermResult<Key> {
        loop {
            match self.read_key_until(None).await? {
                Some(k) => return Ok(k),
                None => continue,
            }
        }
    }

    /// Wait up to `wait` for a key; `Ok(None)` on timeout. Idle and interrupt rules
    /// still apply.
    pub async fn read_key_timeout(&mut self, wait: Duration) -> TermResult<Option<Key>> {
        self.read_key_until(Some(Instant::now() + wait)).await
    }

    async fn read_key_until(&mut self, until: Option<Instant>) -> TermResult<Option<Key>> {
        self.flush().await?;
        loop {
            self.check_interrupt()?;
            if let Some(k) = self.decoder.next_key() {
                return Ok(Some(k));
            }
            if self.eof {
                return Err(TermError::Disconnected);
            }
            let idle_deadline = self.idle_timeout.map(|t| self.last_input + t);
            let esc_deadline = self
                .decoder
                .has_pending()
                .then(|| Instant::now() + ESC_TIMEOUT);
            let deadline = [idle_deadline, esc_deadline, until]
                .into_iter()
                .flatten()
                .min();
            let mut buf = [0u8; 512];
            let attention = self.attention.clone().filter(|_| self.attention_armed);
            let notified = async {
                match &attention {
                    Some(n) => n.notified().await,
                    None => std::future::pending().await,
                }
            };
            let read = self.reader.read(&mut buf);
            let sleep = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                r = read => match r {
                    Ok(0) | Err(_) => {
                        self.eof = true;
                        self.decoder.flush_pending();
                    }
                    Ok(n) => {
                        self.last_input = Instant::now();
                        self.decoder.feed(&buf[..n]);
                    }
                },
                _ = self.interrupt.changed() => {}
                _ = notified => return Err(TermError::Attention),
                _ = sleep => {
                    let now = Instant::now();
                    if esc_deadline.is_some_and(|d| now >= d) {
                        self.decoder.flush_pending();
                    } else if idle_deadline.is_some_and(|d| now >= d) {
                        return Err(TermError::Idle);
                    } else if until.is_some_and(|d| now >= d) {
                        return Ok(None);
                    }
                }
            }
        }
    }

    /// Drop any keys typed ahead.
    pub fn discard_input(&mut self) {
        while self.decoder.next_key().is_some() {}
    }

    // ---- raw mode (file transfers, doors) -------------------------------------------

    /// Flush pending output and give up the byte stream to something else (a transfer
    /// program or door). Keys typed ahead are dropped. Nothing is mirrored to the output
    /// tap while in raw mode; call [`Terminal::end_raw`] afterwards.
    pub async fn begin_raw(&mut self) -> TermResult<(&mut BoxedReader, &mut BoxedWriter)> {
        self.flush().await?;
        self.decoder.flush_pending();
        self.discard_input();
        Ok((&mut self.reader, &mut self.writer))
    }

    /// Take the stream back after raw mode. Waits until the caller has been quiet for
    /// `quiet` (at most `max`), discarding what arrives: the tail of a transfer (ZMODEM's
    /// "OO", stray CANs) must not be read as keys. The screen's colour state is unknown
    /// afterwards, so the next output sets it again.
    pub async fn end_raw(&mut self, quiet: Duration, max: Duration) {
        self.attr = None;
        self.last_input = Instant::now();
        let until = Instant::now() + max;
        let mut buf = [0u8; 1024];
        loop {
            let now = Instant::now();
            if now >= until {
                break;
            }
            let wait = quiet.min(until - now);
            match tokio::time::timeout(wait, self.reader.read(&mut buf)).await {
                Err(_) => break,
                Ok(Ok(0)) | Ok(Err(_)) => {
                    self.eof = true;
                    break;
                }
                Ok(Ok(_)) => {}
            }
        }
        self.decoder.flush_pending();
        self.discard_input();
    }

    /// A handle that sees server interrupts (shutdown, kick, time up), for raw-mode work
    /// that must stop when the session is interrupted.
    pub fn interrupt_watch(&self) -> watch::Receiver<Option<Interrupt>> {
        self.interrupt.clone()
    }
}
