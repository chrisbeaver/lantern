//! Searchlight message text: lines, runs of spaces, and per-line compression flags.
//! See `docs/sl-formats.md`.

use crate::records::cp437_char;

/// The fragments compressed text uses for codes 3-31 (index = code - 3). Codes 13 (CR)
/// and 26 stand for themselves.
const FRAGMENTS: [&str; 29] = [
    "th", "he", "in", "es", "re", "an", "te", "er", "or", "to", "\r", "le", "CR", "se", "ou", "at",
    "is", "nd", "il", "en", "co", "ed", "ti", "\u{1a}", "it", "the", "you", "and", "ing",
];

/// Run of spaces: `RUN n`.
const RUN: u8 = 0x01;
const CR: u8 = 13;
/// Line flag bit: a byte with bit 7 set is a space plus the byte's low 7 bits.
const SPACE_BIT: u8 = 2;
/// Line flag bit: codes 3-31 are fragments.
const FRAGMENTS_BIT: u8 = 4;

/// Decode one message's text (its block chain, concatenated) into lines joined by `\n`.
///
/// Each line is compressed independently: a line that starts with a flag byte (2, 4 or 6)
/// uses the encodings its bits name; a line without one is literal CP437. The
/// subboard's own `compress` setting only says whether lines *may* be compressed, so it
/// isn't needed here. Embedded colour codes (`\lr`, `\no`, ...) are kept as text.
pub fn decode(raw: &[u8]) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut at_start = true;
    let mut flags = 0u8;
    let mut i = 0;
    while i < raw.len() {
        let b = raw[i];
        i += 1;
        if b == CR {
            lines.push(std::mem::take(&mut line));
            at_start = true;
            continue;
        }
        if at_start {
            at_start = false;
            flags = 0;
            if matches!(b, 2 | 4 | 6) {
                flags = b;
                continue;
            }
        }
        if b == RUN {
            let n = raw.get(i).copied().unwrap_or(0);
            i += 1;
            line.extend(std::iter::repeat_n(' ', usize::from(n)));
            continue;
        }
        let code = if flags & SPACE_BIT != 0 && b >= 0x80 {
            line.push(' ');
            b & 0x7f
        } else {
            b
        };
        if flags & FRAGMENTS_BIT != 0 {
            push_code(&mut line, code);
        } else {
            line.push(cp437_char(code));
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    // Trailing spaces and the DOS end-of-file mark (26) aren't text.
    let mut lines: Vec<&str> = lines
        .iter()
        .map(|l| l.trim_end_matches(['\u{1a}', ' ']))
        .collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn push_code(line: &mut String, code: u8) {
    match code {
        CR | 26 => {}
        3..=31 => line.push_str(FRAGMENTS[usize::from(code - 3)]),
        0 => {}
        _ => line.push(cp437_char(code)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Unicode to CP437 (test fixtures only; panics on characters CP437 lacks).
    fn to_cp437(text: &str) -> Vec<u8> {
        text.chars()
            .map(|ch| {
                (0u8..=255)
                    .find(|&b| cp437_char(b) == ch)
                    .unwrap_or_else(|| panic!("{ch:?} not in CP437"))
            })
            .collect()
    }

    /// Encode text the way Searchlight stores it, for test fixtures. Runs of 3+ spaces
    /// become `RUN n`. If `compress`, a line is compressed (flag 6: space bit and
    /// fragments) unless it holds a character of 0x80 or more, which the space bit would
    /// misread; such a line, like any line with `compress` off, is stored literally with
    /// no flag.
    pub(crate) fn encode(text: &str, compress: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for line in text.split('\n') {
            let bytes = to_cp437(line);
            let compress = compress && !bytes.is_empty() && bytes.iter().all(|&b| b < 0x80);
            if compress {
                out.push(6);
            }
            let mut i = 0;
            while i < bytes.len() {
                let spaces = bytes[i..].iter().take_while(|&&c| c == b' ').count();
                if spaces >= 3 {
                    out.extend([RUN, spaces as u8]);
                    i += spaces;
                    continue;
                }
                if !compress {
                    out.push(bytes[i]);
                    i += 1;
                    continue;
                }
                let (space, rest) = if bytes[i] == b' ' && i + 1 < bytes.len() {
                    (true, i + 1)
                } else {
                    (false, i)
                };
                let (code, used) = best_code(&bytes[rest..]);
                if space && code < 0x80 && code != CR {
                    out.push(code | 0x80);
                    i = rest + used;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            out.push(CR);
        }
        out
    }

    fn best_code(rest: &[u8]) -> (u8, usize) {
        let mut best = (rest[0], 1);
        for (n, f) in FRAGMENTS.iter().enumerate() {
            let code = n as u8 + 3;
            if code == CR || code == 26 || f.len() < 2 {
                continue;
            }
            if rest.starts_with(f.as_bytes()) && f.len() > best.1 {
                best = (code, f.len());
            }
        }
        best
    }

    #[test]
    fn decodes_compressed_text() {
        // Hand-built: flag 6, "S" "es" ... using fragments and the space bit.
        let raw = [
            6, b'S', 0x06, b'a', b'r', b'c', b'h', 0xF3, b't', 0x12, b'e', 0xEF, b'f', 0x9C, 0xE1,
            b'r', b't', CR, CR, 6, b'B', b'y', b'e', CR,
        ];
        assert_eq!(decode(&raw), "Sesarch state of the art\n\nBye");
    }

    #[test]
    fn flag_bits_choose_the_encodings() {
        // Flag 4: fragments only, so 0xFE is a literal bullet.
        assert_eq!(decode(&[4, 0xFE, b' ', 0x1D, CR]), "■ you");
        // Flag 2: space bit only, so 9 is a literal TAB, not "te".
        assert_eq!(
            decode(&[2, 9, b'i', b'd', 0xC6, b'r', b'i', CR]),
            "\tid Fri"
        );
        // No flag: literal CP437, box drawing included.
        assert_eq!(decode(&[0xDA, 0xC2, 0xBF, RUN, 2, 0xC0, CR]), "┌┬┐  └");
    }

    #[test]
    fn runs_of_spaces_can_be_thirteen_long() {
        let raw = [6, b'a', RUN, 13, b'b', CR, b'H', b'i', CR];
        assert_eq!(decode(&raw), format!("a{}b\nHi", " ".repeat(13)));
    }

    #[test]
    fn round_trips_through_the_encoder() {
        let text = "Searchlight's state of the art message system\n\
                    provides fast and flexible access.\n\n\
                    \\lrControl-C\\no aborts the output of any display.\n\
                    Name:          Steve\n\
                    ╔═══╗ box";
        for compress in [false, true] {
            let raw = encode(text, compress);
            assert_eq!(decode(&raw), text, "compress={compress}");
        }
    }

    #[test]
    fn trailing_blank_lines_and_eof_markers_go() {
        assert_eq!(decode(&[6, b'x', CR, CR, CR, 26]), "x");
    }
}
