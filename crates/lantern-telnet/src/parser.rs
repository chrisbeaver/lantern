//! Byte-level telnet stream parsing (RFC 854/855) and output escaping.

pub const IAC: u8 = 255;
pub const DONT: u8 = 254;
pub const DO: u8 = 253;
pub const WONT: u8 = 252;
pub const WILL: u8 = 251;
pub const SB: u8 = 250;
pub const SE: u8 = 240;

/// Option codes we care about.
pub mod opt {
    pub const BINARY: u8 = 0;
    pub const ECHO: u8 = 1;
    pub const SGA: u8 = 3;
    pub const TTYPE: u8 = 24;
    pub const NAWS: u8 = 31;
}

/// Max subnegotiation payload we keep; longer ones are truncated (protects memory).
const MAX_SUBNEG: usize = 256;

/// A non-data item found in the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// WILL/WONT/DO/DONT + option.
    Negotiate(u8, u8),
    /// SB option payload SE (IAC IAC inside payload unescaped).
    Subneg(u8, Vec<u8>),
    /// Any other two-byte command (NOP, AYT, BRK, …).
    Command(u8),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Data,
    Iac,
    Negotiate(u8),
    SbOption,
    Sb,
    SbIac,
    /// Saw CR; a following NUL is dropped (CR NUL means bare CR).
    Cr,
}

#[derive(Debug, Default)]
pub struct Parser {
    state: State,
    sb_opt: u8,
    sb_data: Vec<u8>,
    binary: bool,
}

impl Parser {
    /// Set when the client transmits in BINARY mode: CR NUL is then two data bytes,
    /// not a bare CR (needed for file transfers).
    pub fn set_binary(&mut self, on: bool) {
        self.binary = on;
    }

    /// Parse `input`, appending application data to `data` and returning events.
    pub fn feed(&mut self, input: &[u8], data: &mut Vec<u8>) -> Vec<Event> {
        let mut events = Vec::new();
        for &b in input {
            self.state = match self.state {
                State::Data | State::Cr => {
                    let after_cr = self.state == State::Cr;
                    match b {
                        IAC => State::Iac,
                        0 if after_cr && !self.binary => State::Data,
                        b'\r' if !self.binary => {
                            data.push(b);
                            State::Cr
                        }
                        _ => {
                            data.push(b);
                            State::Data
                        }
                    }
                }
                State::Iac => match b {
                    IAC => {
                        data.push(IAC);
                        State::Data
                    }
                    WILL | WONT | DO | DONT => State::Negotiate(b),
                    SB => State::SbOption,
                    _ => {
                        events.push(Event::Command(b));
                        State::Data
                    }
                },
                State::Negotiate(cmd) => {
                    events.push(Event::Negotiate(cmd, b));
                    State::Data
                }
                State::SbOption => {
                    self.sb_opt = b;
                    self.sb_data.clear();
                    State::Sb
                }
                State::Sb => {
                    if b == IAC {
                        State::SbIac
                    } else {
                        if self.sb_data.len() < MAX_SUBNEG {
                            self.sb_data.push(b);
                        }
                        State::Sb
                    }
                }
                State::SbIac => match b {
                    SE => {
                        events.push(Event::Subneg(
                            self.sb_opt,
                            std::mem::take(&mut self.sb_data),
                        ));
                        State::Data
                    }
                    IAC => {
                        if self.sb_data.len() < MAX_SUBNEG {
                            self.sb_data.push(IAC);
                        }
                        State::Sb
                    }
                    // Malformed: treat as end of subnegotiation.
                    _ => State::Data,
                },
            };
        }
        events
    }
}

/// Escape application output for the wire: IAC doubled; unless we transmit in BINARY
/// mode, a CR not followed by LF becomes CR NUL (NVT rule; terminals ignore the NUL).
///
/// `pending_cr` carries a CR that ended the previous chunk, so the rule holds across
/// write boundaries: pass the same flag to every call on one connection.
pub fn escape_output(data: &[u8], binary: bool, pending_cr: &mut bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 8);
    if std::mem::take(pending_cr) && !binary && data.first() != Some(&b'\n') {
        out.push(0);
    }
    for (i, &b) in data.iter().enumerate() {
        match b {
            IAC => out.extend_from_slice(&[IAC, IAC]),
            b'\r' if !binary => {
                out.push(b'\r');
                match data.get(i + 1) {
                    Some(b'\n') => {}
                    Some(_) => out.push(0),
                    None => *pending_cr = true,
                }
            }
            _ => out.push(b),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_and_commands_are_separated() {
        let mut p = Parser::default();
        let mut data = Vec::new();
        let ev = p.feed(
            &[b'h', IAC, DO, 1, b'i', IAC, IAC, IAC, 241, b'!'],
            &mut data,
        );
        assert_eq!(data, vec![b'h', b'i', IAC, b'!']);
        assert_eq!(ev, vec![Event::Negotiate(DO, 1), Event::Command(241)]);
    }

    #[test]
    fn subnegotiation_split_across_reads() {
        let mut p = Parser::default();
        let mut data = Vec::new();
        assert!(p.feed(&[IAC, SB, opt::NAWS, 0, 80], &mut data).is_empty());
        let ev = p.feed(&[0, 24, IAC, SE, b'x'], &mut data);
        assert_eq!(ev, vec![Event::Subneg(opt::NAWS, vec![0, 80, 0, 24])]);
        assert_eq!(data, b"x");
    }

    #[test]
    fn iac_inside_subneg_is_unescaped() {
        let mut p = Parser::default();
        let mut data = Vec::new();
        let ev = p.feed(
            &[IAC, SB, opt::NAWS, 0, IAC, IAC, 0, 24, IAC, SE],
            &mut data,
        );
        assert_eq!(ev, vec![Event::Subneg(opt::NAWS, vec![0, 255, 0, 24])]);
    }

    #[test]
    fn cr_nul_becomes_cr() {
        let mut p = Parser::default();
        let mut data = Vec::new();
        p.feed(b"a\r\0b\r\nc", &mut data);
        assert_eq!(data, b"a\rb\r\nc");
    }

    #[test]
    fn huge_subneg_is_bounded() {
        let mut p = Parser::default();
        let mut data = Vec::new();
        let mut input = vec![IAC, SB, opt::TTYPE];
        input.extend(std::iter::repeat_n(b'x', 10_000));
        input.extend_from_slice(&[IAC, SE]);
        let ev = p.feed(&input, &mut data);
        assert!(matches!(&ev[0], Event::Subneg(_, d) if d.len() == MAX_SUBNEG));
    }

    #[test]
    fn output_escaping() {
        let mut cr = false;
        assert_eq!(
            escape_output(&[b'a', IAC, b'\r', b'\n', b'\r', b'x'], false, &mut cr),
            vec![b'a', IAC, IAC, b'\r', b'\n', b'\r', 0, b'x']
        );
        assert!(!cr);
    }

    #[test]
    fn cr_split_across_writes() {
        let mut cr = false;
        assert_eq!(escape_output(b"a\r", false, &mut cr), b"a\r");
        assert_eq!(escape_output(b"\nb", false, &mut cr), b"\nb");
        assert_eq!(escape_output(b"\r", false, &mut cr), b"\r");
        assert_eq!(escape_output(b"c", false, &mut cr), b"\0c");
    }

    #[test]
    fn binary_mode_is_transparent_except_iac() {
        let mut cr = false;
        assert_eq!(
            escape_output(&[b'\r', 0, b'\r', IAC], true, &mut cr),
            vec![b'\r', 0, b'\r', IAC, IAC]
        );
        assert!(!cr);
        let mut p = Parser::default();
        p.set_binary(true);
        let mut data = Vec::new();
        p.feed(&[b'\r', 0, b'\r', IAC, IAC, b'\r'], &mut data);
        assert_eq!(data, vec![b'\r', 0, b'\r', IAC, b'\r']);
    }
}
