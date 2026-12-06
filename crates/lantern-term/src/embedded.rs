//! Searchlight-style embedded colour codes in message text: a backslash and two letters
//! (`\LR`, `\no`, ...), case-insensitive. `\NO` returns to the normal text colour, `\IV`
//! swaps foreground and background, `\BI` (blink) is accepted and ignored, and `\\` is a
//! backslash. Anything else after a backslash is printed as-is.

use crate::color::{Attr, Color};

/// Split `line` into runs of text with the colour each is shown in, starting from (and
/// returning to, on `\NO`) `normal`. Codes are removed from the text.
pub fn segments(line: &str, normal: Attr) -> Vec<(Attr, String)> {
    let mut out: Vec<(Attr, String)> = Vec::new();
    let mut attr = normal;
    let mut text = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            text.push(ch);
            continue;
        }
        if chars.peek() == Some(&'\\') {
            chars.next();
            text.push('\\');
            continue;
        }
        let mut ahead = chars.clone();
        let code: String = ahead.by_ref().take(2).collect();
        let Some(next) = apply(&code, attr, normal) else {
            text.push(ch);
            continue;
        };
        chars = ahead;
        if next != attr && !text.is_empty() {
            out.push((attr, std::mem::take(&mut text)));
        }
        attr = next;
    }
    if !text.is_empty() {
        out.push((attr, text));
    }
    out
}

/// The text with all codes removed.
pub fn strip(line: &str) -> String {
    segments(line, Attr::default())
        .into_iter()
        .map(|(_, t)| t)
        .collect()
}

fn apply(code: &str, attr: Attr, normal: Attr) -> Option<Attr> {
    let fg = |c| Some(Attr { fg: c, ..attr });
    match code.to_ascii_uppercase().as_str() {
        "BK" => fg(Color::Black),
        "BL" => fg(Color::Blue),
        "GR" => fg(Color::Green),
        "CY" => fg(Color::Cyan),
        "RD" => fg(Color::Red),
        "MG" => fg(Color::Magenta),
        "BR" => fg(Color::Brown),
        "GY" => fg(Color::LightGray),
        "DG" => fg(Color::DarkGray),
        "LB" => fg(Color::LightBlue),
        "LG" => fg(Color::LightGreen),
        "LC" => fg(Color::LightCyan),
        "LR" => fg(Color::LightRed),
        "LM" => fg(Color::LightMagenta),
        "YE" => fg(Color::Yellow),
        "WH" => fg(Color::White),
        "NO" => Some(normal),
        "BI" => Some(attr),
        "IV" => Some(Attr {
            fg: attr.bg,
            bg: low(attr.fg),
        }),
        _ => None,
    }
}

/// Backgrounds are the eight low-intensity colours.
fn low(c: Color) -> Color {
    match c {
        Color::DarkGray => Color::Black,
        Color::LightBlue => Color::Blue,
        Color::LightGreen => Color::Green,
        Color::LightCyan => Color::Cyan,
        Color::LightRed => Color::Red,
        Color::LightMagenta => Color::Magenta,
        Color::Yellow => Color::Brown,
        Color::White => Color::LightGray,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: Attr = Attr::new(Color::LightGray, Color::Black);

    #[test]
    fn colours_and_normal() {
        assert_eq!(
            segments(r"\lrControl-C\no (^C) aborts", NORMAL),
            vec![
                (Attr::fg(Color::LightRed), "Control-C".to_owned()),
                (NORMAL, " (^C) aborts".to_owned()),
            ]
        );
    }

    #[test]
    fn inverse_from_the_manual() {
        // "\BL\IV\WH This text will be printed white-on-blue. \NO"
        let s = segments(r"\BL\IV\WH white on blue \NO", NORMAL);
        assert_eq!(
            s[0],
            (
                Attr::new(Color::White, Color::Blue),
                " white on blue ".to_owned()
            )
        );
    }

    #[test]
    fn literal_backslashes_and_unknown_codes() {
        assert_eq!(
            strip(r"C:\\SLBBS and \xx and \ at end\"),
            r"C:\SLBBS and \xx and \ at end\"
        );
        assert_eq!(strip(r"\BIblink\no"), "blink");
    }
}
