//! Code page 437 <-> Unicode.
//!
//! Internally all text is UTF-8. Conversion to CP437 happens only when writing to a
//! terminal that negotiated CP437 (most BBS clients). Bytes 0x00–0x1F map to the IBM
//! graphic characters (☺, ♥, ↑, …) — callers decide whether a byte is a control code or
//! a glyph before converting.

/// Unicode for each CP437 byte, using the glyph interpretation for 0x00–0x1F and 0x7F.
pub const TABLE: [char; 256] = [
    '\u{0000}', '☺', '☻', '♥', '♦', '♣', '♠', '•', '◘', '○', '◙', '♂', '♀', '♪', '♫', '☼', '►',
    '◄', '↕', '‼', '¶', '§', '▬', '↨', '↑', '↓', '→', '←', '∟', '↔', '▲', '▼', ' ', '!', '"', '#',
    '$', '%', '&', '\'', '(', ')', '*', '+', ',', '-', '.', '/', '0', '1', '2', '3', '4', '5', '6',
    '7', '8', '9', ':', ';', '<', '=', '>', '?', '@', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I',
    'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '[', '\\',
    ']', '^', '_', '`', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o',
    'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', '{', '|', '}', '~', '⌂', 'Ç', 'ü', 'é',
    'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ', 'ô', 'ö', 'ò',
    'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿',
    '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕', '╣', '║', '╗',
    '╝', '╜', '╛', '┐', '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦', '╠', '═', '╬',
    '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐', '▀', 'α', 'ß',
    'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩', '≡', '±', '≥', '≤', '⌠',
    '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{00A0}',
];

/// Glyph for a CP437 byte.
pub fn to_char(b: u8) -> char {
    TABLE[b as usize]
}

/// CP437 byte for a character: control characters pass through unchanged, printable ASCII
/// maps to itself, everything else is looked up; characters with no CP437 form become `?`.
pub fn from_char(c: char) -> u8 {
    let cp = c as u32;
    if cp < 0x80 {
        return cp as u8;
    }
    // Small tables; a linear scan of the upper half is fast enough for terminal output.
    TABLE[0x80..]
        .iter()
        .position(|&t| t == c)
        .map(|i| (i + 0x80) as u8)
        .or_else(|| {
            TABLE[1..0x20]
                .iter()
                .position(|&t| t == c)
                .map(|i| (i + 1) as u8)
        })
        .or(match c {
            '⌂' => Some(0x7F),
            '\u{00A0}' => Some(0xFF),
            // Common look-alikes callers might type or that appear in strings tables.
            '’' | '‘' => Some(b'\''),
            '“' | '”' => Some(b'"'),
            '–' | '—' => Some(b'-'),
            '…' => Some(b'.'),
            _ => None,
        })
        .unwrap_or(b'?')
}

/// Encode a UTF-8 string as CP437 bytes.
pub fn encode(s: &str, out: &mut Vec<u8>) {
    out.extend(s.chars().map(from_char));
}

/// Decode CP437 text (no control-code interpretation) into a String.
pub fn decode(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| to_char(b)).collect()
}

/// Convert a CP437 terminal stream (text plus ANSI escapes) to UTF-8, leaving escape
/// sequences and the usual control codes (CR, LF, BS, TAB, BEL) alone. Used to mirror a
/// caller's screen to the sysop console.
pub fn stream_to_utf8(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 4);
    let mut in_escape = false;
    let mut buf = [0u8; 4];
    for &b in data {
        if in_escape {
            out.push(b);
            // CSI parameters continue until a final byte; a bare ESC x is two bytes.
            if (0x40..=0x7e).contains(&b) && b != b'[' {
                in_escape = false;
            }
            continue;
        }
        match b {
            0x1b => {
                in_escape = true;
                out.push(b);
            }
            0x00 | 0x07 | 0x08 | b'\t' | b'\n' | b'\r' => out.push(b),
            0x20..=0x7e => out.push(b),
            _ => out.extend_from_slice(to_char(b).encode_utf8(&mut buf).as_bytes()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn stream_conversion_keeps_escapes() {
        let s = super::stream_to_utf8(b"\x1b[1;33m\xdb\x19\r\n\x1b[0m");
        assert_eq!(String::from_utf8(s).unwrap(), "\x1b[1;33m█↓\r\n\x1b[0m");
    }

    use super::*;

    #[test]
    fn ascii_and_box_drawing_round_trip() {
        for b in 0x20..=0xFEu8 {
            assert_eq!(from_char(to_char(b)), b, "byte {b:#x}");
        }
    }

    #[test]
    fn controls_pass_through() {
        let mut out = Vec::new();
        encode("\x1b[0m\r\n", &mut out);
        assert_eq!(out, b"\x1b[0m\r\n");
    }

    #[test]
    fn glyphs_for_low_bytes_encode_to_low_bytes() {
        assert_eq!(from_char('↑'), 0x18);
        assert_eq!(from_char('↓'), 0x19);
        assert_eq!(from_char('█'), 0xDB);
    }

    #[test]
    fn unmappable_becomes_question_mark() {
        assert_eq!(from_char('😀'), b'?');
        assert_eq!(from_char('’'), b'\'');
    }
}
