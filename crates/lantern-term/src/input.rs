//! Turning the caller's byte stream into keys.
//!
//! Handles CR/LF/NUL Enter variants, Backspace vs Delete, VT100/ANSI-BBS cursor and
//! function-key sequences, and cursor-position reports (the reply to `ESC[6n`, used for
//! ANSI detection). A lone ESC is ambiguous until the next byte arrives; the decoder holds
//! it and [`KeyDecoder::flush_pending`] resolves it after a short timeout.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Delete,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    /// F1–F12.
    F(u8),
    /// Ctrl+letter, as the upper-case letter (Ctrl-A = `Ctrl('A')`). Excludes keys with
    /// their own variant (Ctrl-H/Backspace, Ctrl-I/Tab, Ctrl-M/Enter).
    Ctrl(char),
    /// Reply to a cursor position request: row, column (1-based).
    CursorReport(u16, u16),
}

#[derive(Debug, Default)]
pub struct KeyDecoder {
    buf: Vec<u8>,
    keys: VecDeque<Key>,
    /// Swallow the LF or NUL that follows a CR.
    after_cr: bool,
    /// Pending UTF-8 multi-byte sequence.
    utf8: Vec<u8>,
    /// Decode bytes >= 0x80 as UTF-8 (true) or CP437 (false).
    pub utf8_input: bool,
    /// Where we are in a stray ZMODEM hex header (see [`Zmodem`]).
    zmodem: Zmodem,
}

/// A terminal that finishes a file transfer late (SyncTERM sends a last header when its
/// transfer window is closed) can put `** ZDLE B <14 hex digits> CR LF XON` on the line
/// after the board has gone back to its prompts. Nobody types Ctrl-X then `B` then hex,
/// so after that start the rest of the header is dropped instead of becoming keys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Zmodem {
    #[default]
    Idle,
    /// Just saw ZDLE (Ctrl-X); it was passed on as a key.
    Zdle,
    /// Inside the header: this many hex digits still to drop.
    Hex(u8),
    /// After the digits: dropping its CR, LF and XON.
    End,
}

impl KeyDecoder {
    pub fn new(utf8_input: bool) -> KeyDecoder {
        KeyDecoder {
            utf8_input,
            ..Default::default()
        }
    }

    /// Feed raw bytes from the caller.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    /// Next decoded key, if any.
    pub fn next_key(&mut self) -> Option<Key> {
        self.keys.pop_front()
    }

    /// True if an escape sequence is partially received.
    pub fn has_pending(&self) -> bool {
        !self.buf.is_empty()
    }

    /// Called when no more bytes arrived shortly after an ESC: treat what we have as an
    /// ESC keypress followed by whatever literal characters came with it.
    pub fn flush_pending(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.buf);
        self.keys.push_back(Key::Esc);
        for &b in &pending[1..] {
            self.push_plain(b);
        }
    }

    fn feed_byte(&mut self, b: u8) {
        match self.zmodem {
            Zmodem::Zdle if b == b'B' => {
                self.zmodem = Zmodem::Hex(14);
                return;
            }
            Zmodem::Hex(n) if b.is_ascii_hexdigit() => {
                self.zmodem = if n > 1 {
                    Zmodem::Hex(n - 1)
                } else {
                    Zmodem::End
                };
                return;
            }
            // Ctrl-X then B, typed by a person: the B is a key after all.
            Zmodem::Hex(14) => {
                self.zmodem = Zmodem::Idle;
                self.push_plain(b'B');
            }
            Zmodem::End if matches!(b, b'\r' | b'\n' | 0x8a | 0x8d | 0x11) => return,
            _ => self.zmodem = Zmodem::Idle,
        }
        if b == 0x18 && self.buf.is_empty() {
            self.zmodem = Zmodem::Zdle;
        }
        if !self.buf.is_empty() {
            self.buf.push(b);
            self.try_sequence();
            return;
        }
        if self.after_cr {
            self.after_cr = false;
            if b == b'\n' || b == 0 {
                return;
            }
        }
        match b {
            0x1b => self.buf.push(b),
            b'\r' => {
                self.after_cr = true;
                self.keys.push_back(Key::Enter);
            }
            b'\n' => self.keys.push_back(Key::Enter),
            0x08 => self.keys.push_back(Key::Backspace),
            0x7f => self.keys.push_back(Key::Backspace),
            b'\t' => self.keys.push_back(Key::Tab),
            0 => {}
            1..=0x1a => self.keys.push_back(Key::Ctrl((b'A' + b - 1) as char)),
            0x1c..=0x1f => {}
            _ => self.push_plain(b),
        }
    }

    fn push_plain(&mut self, b: u8) {
        if b < 0x80 {
            if b >= 0x20 {
                self.keys.push_back(Key::Char(b as char));
            }
            return;
        }
        if !self.utf8_input {
            self.keys.push_back(Key::Char(crate::cp437::to_char(b)));
            return;
        }
        self.utf8.push(b);
        match std::str::from_utf8(&self.utf8) {
            Ok(s) => {
                if let Some(c) = s.chars().next() {
                    self.keys.push_back(Key::Char(c));
                }
                self.utf8.clear();
            }
            Err(e) if e.error_len().is_some() || self.utf8.len() >= 4 => self.utf8.clear(),
            Err(_) => {} // incomplete; wait for more
        }
    }

    /// Try to complete an escape sequence in `buf` (which starts with ESC).
    fn try_sequence(&mut self) {
        let buf = &self.buf;
        if buf.len() < 2 {
            return;
        }
        match buf[1] {
            b'[' => {
                // CSI: parameters (digits, ';', '?') then a final byte 0x40-0x7e.
                let Some(&last) = buf.last() else { return };
                if buf.len() == 2 || !(0x40..=0x7e).contains(&last) {
                    if buf.len() > 16 {
                        self.flush_pending();
                    }
                    return;
                }
                let params = String::from_utf8_lossy(&buf[2..buf.len() - 1]).into_owned();
                let key = decode_csi(&params, last);
                self.buf.clear();
                if let Some(k) = key {
                    self.keys.push_back(k);
                }
            }
            b'O' => {
                if buf.len() < 3 {
                    return;
                }
                let key = match buf[2] {
                    b'A' => Some(Key::Up),
                    b'B' => Some(Key::Down),
                    b'C' => Some(Key::Right),
                    b'D' => Some(Key::Left),
                    b'H' => Some(Key::Home),
                    b'F' => Some(Key::End),
                    b'P' => Some(Key::F(1)),
                    b'Q' => Some(Key::F(2)),
                    b'R' => Some(Key::F(3)),
                    b'S' => Some(Key::F(4)),
                    _ => None,
                };
                self.buf.clear();
                if let Some(k) = key {
                    self.keys.push_back(k);
                }
            }
            0x1b => {
                // ESC ESC: first one was a real ESC.
                self.buf.pop();
                self.flush_pending();
                self.buf.push(0x1b);
            }
            _ => self.flush_pending(),
        }
    }
}

fn decode_csi(params: &str, final_byte: u8) -> Option<Key> {
    let nums: Vec<u16> = params.split(';').filter_map(|p| p.parse().ok()).collect();
    Some(match final_byte {
        b'A' => Key::Up,
        b'B' => Key::Down,
        b'C' => Key::Right,
        b'D' => Key::Left,
        b'H' => Key::Home,
        b'F' | b'K' => Key::End,
        // ANSI-BBS (SyncTERM, many DOS terminals): ESC[V / ESC[U for page up/down.
        b'V' => Key::PageUp,
        b'U' => Key::PageDown,
        b'@' => Key::Insert,
        b'R' if nums.len() == 2 => Key::CursorReport(nums[0], nums[1]),
        b'~' => match nums.first().copied()? {
            1 | 7 => Key::Home,
            2 => Key::Insert,
            3 => Key::Delete,
            4 | 8 => Key::End,
            5 => Key::PageUp,
            6 => Key::PageDown,
            11 => Key::F(1),
            12 => Key::F(2),
            13 => Key::F(3),
            14 => Key::F(4),
            15 => Key::F(5),
            17 => Key::F(6),
            18 => Key::F(7),
            19 => Key::F(8),
            20 => Key::F(9),
            21 => Key::F(10),
            23 => Key::F(11),
            24 => Key::F(12),
            _ => return None,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(input: &[u8]) -> Vec<Key> {
        let mut d = KeyDecoder::new(false);
        d.feed(input);
        d.flush_pending();
        std::iter::from_fn(|| d.next_key()).collect()
    }

    #[test]
    fn stray_zmodem_header_is_not_typed() {
        // What SyncTERM sent after a transfer, as seen at a Lantern prompt.
        assert_eq!(
            keys(b"**\x18B070000000067d4\r\x8a\x11n"),
            vec![
                Key::Char('*'),
                Key::Char('*'),
                Key::Ctrl('X'),
                Key::Char('n')
            ]
        );
        // A real Ctrl-X keypress, and Ctrl-X then B typed by a person, still arrive.
        assert_eq!(keys(b"\x18x"), vec![Key::Ctrl('X'), Key::Char('x')]);
        assert_eq!(
            keys(b"\x18Bye"),
            vec![
                Key::Ctrl('X'),
                Key::Char('B'),
                Key::Char('y'),
                Key::Char('e')
            ]
        );
    }

    #[test]
    fn enter_variants_give_one_enter() {
        assert_eq!(
            keys(b"a\r\nb\r\0c\rd\ne"),
            vec![
                Key::Char('a'),
                Key::Enter,
                Key::Char('b'),
                Key::Enter,
                Key::Char('c'),
                Key::Enter,
                Key::Char('d'),
                Key::Enter,
                Key::Char('e'),
            ]
        );
    }

    #[test]
    fn arrows_and_function_keys() {
        assert_eq!(
            keys(b"\x1b[A\x1bOB\x1b[5~\x1b[V\x1bOP\x1b[15~"),
            vec![
                Key::Up,
                Key::Down,
                Key::PageUp,
                Key::PageUp,
                Key::F(1),
                Key::F(5),
            ]
        );
    }

    #[test]
    fn lone_escape_and_escape_escape() {
        assert_eq!(keys(b"\x1b"), vec![Key::Esc]);
        assert_eq!(keys(b"\x1b\x1b[B"), vec![Key::Esc, Key::Down]);
        assert_eq!(keys(b"\x1bx"), vec![Key::Esc, Key::Char('x')]);
    }

    #[test]
    fn cursor_report() {
        assert_eq!(keys(b"\x1b[24;80R"), vec![Key::CursorReport(24, 80)]);
    }

    #[test]
    fn backspace_and_ctrl() {
        assert_eq!(
            keys(b"\x08\x7f\x03\x19"),
            vec![
                Key::Backspace,
                Key::Backspace,
                Key::Ctrl('C'),
                Key::Ctrl('Y'),
            ]
        );
    }

    #[test]
    fn split_sequences_and_utf8() {
        let mut d = KeyDecoder::new(true);
        d.feed(b"\x1b[");
        assert!(d.next_key().is_none());
        d.feed(b"B\xc3");
        d.feed(b"\xa9");
        assert_eq!(d.next_key(), Some(Key::Down));
        assert_eq!(d.next_key(), Some(Key::Char('é')));
    }

    #[test]
    fn cp437_high_bytes() {
        assert_eq!(keys(&[0x82]), vec![Key::Char('é')]);
    }
}
