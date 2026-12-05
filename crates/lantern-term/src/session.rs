//! The transport-agnostic connection a node talks to.
//!
//! Telnet and SSH listeners both produce a [`Session`]: a byte stream with transport
//! framing already removed, plus live terminal metadata. Nothing above the transport
//! crates knows which one is in use.

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;

/// Character set the remote terminal expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    Cp437,
    Utf8,
}

/// What we know about the remote terminal. Updated live (e.g. NAWS, SSH window-change).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermInfo {
    pub width: u16,
    pub height: u16,
    /// Terminal type as reported (TTYPE / SSH `TERM`), lower-cased; empty if unknown.
    pub term_type: String,
    pub charset: Charset,
}

impl Default for TermInfo {
    fn default() -> TermInfo {
        TermInfo {
            width: 80,
            height: 24,
            term_type: String::new(),
            charset: Charset::Cp437,
        }
    }
}

/// Pick a charset from a terminal type. Classic BBS clients (SyncTERM, NetRunner, mTelnet,
/// anything announcing itself as ANSI) want CP437; modern terminals want UTF-8. Unknown
/// terminals get CP437, since that is what BBS callers overwhelmingly use.
pub fn charset_for_term(term_type: &str) -> Charset {
    let t = term_type.to_ascii_lowercase();
    const CP437_TERMS: &[&str] = &[
        "ansi",
        "ansi-bbs",
        "pcansi",
        "syncterm",
        "scoansi",
        "cp437",
        "netrunner",
    ];
    if t.is_empty()
        || CP437_TERMS
            .iter()
            .any(|c| t == *c || t.starts_with(&format!("{c}-")))
    {
        Charset::Cp437
    } else if t.contains("xterm")
        || t.contains("utf")
        || t.contains("screen")
        || t.contains("tmux")
        || t.contains("linux")
        || t.contains("vt")
        || t.contains("rxvt")
        || t.contains("kitty")
        || t.contains("alacritty")
        || t.contains("foot")
        || t.contains("wezterm")
    {
        Charset::Utf8
    } else {
        Charset::Cp437
    }
}

pub type BoxedReader = Box<dyn AsyncRead + Send + Unpin>;
pub type BoxedWriter = Box<dyn AsyncWrite + Send + Unpin>;

/// A connected caller, independent of transport.
pub struct Session {
    pub reader: BoxedReader,
    pub writer: BoxedWriter,
    pub info: watch::Receiver<TermInfo>,
    /// Remote address or other identifying text, for logs only.
    pub peer: String,
    /// Set when the transport already authenticated the caller (SSH password auth).
    pub preauth_user: Option<String>,
}

impl Session {
    pub fn new(
        reader: BoxedReader,
        writer: BoxedWriter,
        info: watch::Receiver<TermInfo>,
        peer: impl Into<String>,
    ) -> Session {
        Session {
            reader,
            writer,
            info,
            peer: peer.into(),
            preauth_user: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charset_guess() {
        assert_eq!(charset_for_term("SyncTERM"), Charset::Cp437);
        assert_eq!(charset_for_term("ANSI"), Charset::Cp437);
        assert_eq!(charset_for_term(""), Charset::Cp437);
        assert_eq!(charset_for_term("xterm-256color"), Charset::Utf8);
        assert_eq!(charset_for_term("screen.xterm-256color"), Charset::Utf8);
        assert_eq!(charset_for_term("weird-thing"), Charset::Cp437);
    }
}
