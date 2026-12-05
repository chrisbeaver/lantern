//! Telnet transport for Lantern.
//!
//! [`accept`] negotiates ECHO, SGA, BINARY, NAWS and TTYPE with a new connection, then
//! returns a transport-agnostic [`Session`]: callers read plain data and write plain
//! data, while a background task strips/escapes IAC sequences, answers option
//! negotiation, and keeps the session's [`TermInfo`] current (e.g. window resizes).

mod parser;

use std::time::Duration;

use lantern_term::session::{charset_for_term, Session, TermInfo};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;
use tokio::time::Instant;

pub use parser::{escape_output, opt, Event, Parser, DO, DONT, IAC, SB, SE, WILL, WONT};

/// How long to wait for the client to answer our initial negotiation. Raw TCP clients
/// never answer, so keep this short.
pub const NEGOTIATION_TIMEOUT: Duration = Duration::from_millis(1500);
/// If nothing at all comes back within this time, assume a non-telnet client.
const FIRST_REPLY_TIMEOUT: Duration = Duration::from_millis(400);

/// Our view of option state, so we only answer real changes (avoids negotiation loops).
#[derive(Debug)]
struct Options {
    /// Options we perform (WILL sent and acknowledged).
    local: [bool; 256],
    /// Options the client performs.
    remote: [bool; 256],
}

impl Default for Options {
    fn default() -> Options {
        Options {
            local: [false; 256],
            remote: [false; 256],
        }
    }
}

/// Options we offer to perform.
const LOCAL_SUPPORTED: &[u8] = &[opt::ECHO, opt::SGA, opt::BINARY];
/// Options we want the client to perform.
const REMOTE_SUPPORTED: &[u8] = &[opt::SGA, opt::BINARY, opt::NAWS, opt::TTYPE];

struct Negotiator {
    opts: Options,
    info: TermInfo,
    got_naws: bool,
    got_ttype: bool,
    ttype_requested: bool,
}

impl Negotiator {
    fn new() -> Negotiator {
        Negotiator {
            opts: Options::default(),
            info: TermInfo::default(),
            got_naws: false,
            got_ttype: false,
            ttype_requested: false,
        }
    }

    fn initial_offer() -> Vec<u8> {
        let mut v = Vec::new();
        for &o in LOCAL_SUPPORTED {
            v.extend_from_slice(&[IAC, WILL, o]);
        }
        for &o in REMOTE_SUPPORTED {
            v.extend_from_slice(&[IAC, DO, o]);
        }
        v
    }

    /// Handle one event; returns bytes to send back. Sets `changed` if TermInfo changed.
    fn handle(&mut self, ev: &Event, reply: &mut Vec<u8>, changed: &mut bool) {
        match *ev {
            Event::Negotiate(cmd, o) => {
                let i = o as usize;
                match cmd {
                    DO => {
                        // We offered WILL for everything we support up front, so DO is
                        // an acknowledgement; anything else gets refused.
                        if LOCAL_SUPPORTED.contains(&o) {
                            self.opts.local[i] = true;
                        } else {
                            reply.extend_from_slice(&[IAC, WONT, o]);
                        }
                    }
                    DONT => {
                        if self.opts.local[i] {
                            self.opts.local[i] = false;
                            reply.extend_from_slice(&[IAC, WONT, o]);
                        }
                    }
                    WILL => {
                        let ok = REMOTE_SUPPORTED.contains(&o);
                        if !ok {
                            reply.extend_from_slice(&[IAC, DONT, o]);
                        } else if !self.opts.remote[i] {
                            self.opts.remote[i] = true;
                        }
                        if ok && o == opt::TTYPE && !self.ttype_requested {
                            self.ttype_requested = true;
                            reply.extend_from_slice(&[IAC, SB, opt::TTYPE, 1, IAC, SE]);
                        }
                    }
                    WONT => {
                        if self.opts.remote[i] {
                            self.opts.remote[i] = false;
                            reply.extend_from_slice(&[IAC, DONT, o]);
                        }
                        if o == opt::NAWS {
                            self.got_naws = true;
                        }
                        if o == opt::TTYPE {
                            self.got_ttype = true;
                        }
                    }
                    _ => {}
                }
            }
            Event::Subneg(o, ref data) => match o {
                opt::NAWS if data.len() >= 4 => {
                    let w = u16::from_be_bytes([data[0], data[1]]);
                    let h = u16::from_be_bytes([data[2], data[3]]);
                    self.got_naws = true;
                    if w > 0 && h > 0 && (w, h) != (self.info.width, self.info.height) {
                        self.info.width = w;
                        self.info.height = h;
                        *changed = true;
                    }
                }
                opt::TTYPE if data.first() == Some(&0) => {
                    let name = String::from_utf8_lossy(&data[1..])
                        .trim()
                        .to_ascii_lowercase();
                    self.got_ttype = true;
                    if name != self.info.term_type {
                        self.info.charset = charset_for_term(&name);
                        self.info.term_type = name;
                        *changed = true;
                    }
                }
                _ => {}
            },
            Event::Command(_) => {}
        }
    }

    /// Whether the client sends to us in BINARY mode.
    fn remote_binary(&self) -> bool {
        self.opts.remote[usize::from(opt::BINARY)]
    }

    /// Whether we send to the client in BINARY mode.
    fn local_binary(&self) -> bool {
        self.opts.local[usize::from(opt::BINARY)]
    }

    fn done(&self) -> bool {
        self.got_naws && self.got_ttype
    }
}

/// Negotiate with a freshly accepted telnet connection and return a [`Session`].
///
/// Works with raw TCP clients too: if nothing answers the negotiation within a short
/// time, defaults are used (80x24, CP437).
pub async fn accept<S>(mut stream: S, peer: impl Into<String>) -> std::io::Result<Session>
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let peer = peer.into();
    let mut neg = Negotiator::new();
    let mut parser = Parser::default();
    let mut early_data = Vec::new();

    stream.write_all(&Negotiator::initial_offer()).await?;
    stream.flush().await?;

    let start = Instant::now();
    let mut heard_anything = false;
    let mut buf = [0u8; 1024];
    while !neg.done() {
        let limit = if heard_anything {
            NEGOTIATION_TIMEOUT
        } else {
            FIRST_REPLY_TIMEOUT
        };
        let Some(remaining) = limit.checked_sub(start.elapsed()) else {
            break;
        };
        let n = match tokio::time::timeout(remaining, stream.read(&mut buf)).await {
            Err(_) => break,
            Ok(Ok(0)) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(Ok(n)) => n,
            Ok(Err(e)) => return Err(e),
        };
        heard_anything = true;
        let mut reply = Vec::new();
        let mut changed = false;
        for ev in parser.feed(&buf[..n], &mut early_data) {
            neg.handle(&ev, &mut reply, &mut changed);
        }
        if !reply.is_empty() {
            stream.write_all(&reply).await?;
            stream.flush().await?;
        }
    }
    tracing::debug!(
        %peer,
        info = ?neg.info,
        binary_in = neg.remote_binary(),
        binary_out = neg.local_binary(),
        "telnet negotiation finished"
    );
    parser.set_binary(neg.remote_binary());

    let (info_tx, info_rx) = watch::channel(neg.info.clone());
    let (app, pump_side) = tokio::io::duplex(64 * 1024);
    let (app_r, app_w) = tokio::io::split(app);
    tokio::spawn(pump(stream, pump_side, parser, neg, info_tx, early_data));
    Ok(Session::new(
        Box::new(app_r),
        Box::new(app_w),
        info_rx,
        peer,
    ))
}

/// Move bytes between the socket and the application side until either closes.
async fn pump<S>(
    stream: S,
    app: tokio::io::DuplexStream,
    mut parser: Parser,
    mut neg: Negotiator,
    info_tx: watch::Sender<TermInfo>,
    early_data: Vec<u8>,
) where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (mut net_r, mut net_w) = tokio::io::split(stream);
    let (mut app_r, mut app_w) = tokio::io::split(app);
    if !early_data.is_empty() && app_w.write_all(&early_data).await.is_err() {
        return;
    }
    let mut nbuf = [0u8; 4096];
    let mut abuf = [0u8; 4096];
    let mut pending_cr = false;
    loop {
        tokio::select! {
            r = net_r.read(&mut nbuf) => {
                let n = match r { Ok(0) | Err(_) => break, Ok(n) => n };
                let mut data = Vec::with_capacity(n);
                let mut reply = Vec::new();
                let mut changed = false;
                // Option changes take effect for the bytes after them; applying them at
                // the end of each read is close enough (clients don't flip BINARY
                // mid-stream).
                for ev in parser.feed(&nbuf[..n], &mut data) {
                    neg.handle(&ev, &mut reply, &mut changed);
                }
                parser.set_binary(neg.remote_binary());
                if changed {
                    info_tx.send_replace(neg.info.clone());
                }
                if !reply.is_empty() && net_w.write_all(&reply).await.is_err() {
                    break;
                }
                if !data.is_empty() && app_w.write_all(&data).await.is_err() {
                    break;
                }
            }
            r = app_r.read(&mut abuf) => {
                let n = match r { Ok(0) | Err(_) => break, Ok(n) => n };
                let out = escape_output(&abuf[..n], neg.local_binary(), &mut pending_cr);
                if net_w.write_all(&out).await.is_err() || net_w.flush().await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = net_w.shutdown().await;
    let _ = app_w.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn naws_and_ttype_update_info() {
        let mut neg = Negotiator::new();
        let mut reply = Vec::new();
        let mut changed = false;
        neg.handle(
            &Event::Negotiate(WILL, opt::TTYPE),
            &mut reply,
            &mut changed,
        );
        assert_eq!(reply, vec![IAC, SB, opt::TTYPE, 1, IAC, SE]);
        neg.handle(
            &Event::Subneg(opt::NAWS, vec![0, 132, 0, 50]),
            &mut reply,
            &mut changed,
        );
        neg.handle(
            &Event::Subneg(opt::TTYPE, b"\0XTERM-256COLOR".to_vec()),
            &mut reply,
            &mut changed,
        );
        assert!(changed);
        assert_eq!((neg.info.width, neg.info.height), (132, 50));
        assert_eq!(neg.info.term_type, "xterm-256color");
        assert_eq!(neg.info.charset, lantern_term::Charset::Utf8);
        assert!(neg.done());
    }

    #[test]
    fn unsupported_options_are_refused_once() {
        let mut neg = Negotiator::new();
        let mut reply = Vec::new();
        let mut changed = false;
        neg.handle(&Event::Negotiate(DO, 99), &mut reply, &mut changed);
        neg.handle(&Event::Negotiate(WILL, 98), &mut reply, &mut changed);
        assert_eq!(reply, vec![IAC, WONT, 99, IAC, DONT, 98]);
        // Agreeing to something we offered produces no reply (no loops).
        reply.clear();
        neg.handle(&Event::Negotiate(DO, opt::ECHO), &mut reply, &mut changed);
        neg.handle(&Event::Negotiate(DO, opt::ECHO), &mut reply, &mut changed);
        assert!(reply.is_empty());
    }
}
