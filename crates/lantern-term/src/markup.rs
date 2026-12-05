//! Colour markup for strings-table text.
//!
//! `{role}` switches to a theme colour, e.g. `"Press [{alternate}ENTER{normal}]:"`.
//! Roles: normal, inverse, command, highlight, heading, input, special, error,
//! alternate, prompt, area. `{{` and `}}` are literal braces. Anything else in braces is
//! printed as-is.

use crate::color::Attr;
use crate::terminal::Terminal;
use crate::theme::Theme;

pub fn role(theme: &Theme, name: &str) -> Option<Attr> {
    Some(match name {
        "normal" => theme.normal,
        "inverse" => theme.inverse,
        "command" => theme.command,
        "highlight" => theme.highlight,
        "heading" => theme.heading,
        "input" => theme.input,
        "special" => theme.special,
        "error" => theme.error,
        "alternate" => theme.alternate,
        "prompt" => theme.prompt,
        "area" => theme.area,
        _ => return None,
    })
}

/// Escape text so it prints literally through [`render`] (for user-supplied values).
pub fn escape(s: &str) -> String {
    s.replace('{', "{{").replace('}', "}}")
}

/// Visible length of marked-up text (tags removed).
pub fn visible_len(theme: &Theme, s: &str) -> usize {
    let mut n = 0;
    walk(theme, s, |seg| {
        if let Segment::Text(t) = seg {
            n += t.chars().count();
        }
    });
    n
}

/// Strip markup, returning plain text.
pub fn plain(theme: &Theme, s: &str) -> String {
    let mut out = String::new();
    walk(theme, s, |seg| {
        if let Segment::Text(t) = seg {
            out.push_str(&t);
        }
    });
    out
}

/// Print marked-up text, starting in `base` colour.
pub fn render(term: &mut Terminal, theme: &Theme, base: Attr, s: &str) {
    term.color(base);
    walk(theme, s, |seg| match seg {
        Segment::Text(t) => term.print(&t),
        Segment::Color(a) => term.color(a),
    });
}

enum Segment {
    Text(String),
    Color(Attr),
}

fn walk(theme: &Theme, s: &str, mut f: impl FnMut(Segment)) {
    let mut text = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                text.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                text.push('}');
            }
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for n in chars.by_ref() {
                    if n == '}' {
                        closed = true;
                        break;
                    }
                    name.push(n);
                }
                match (closed, role(theme, &name)) {
                    (true, Some(attr)) => {
                        if !text.is_empty() {
                            f(Segment::Text(std::mem::take(&mut text)));
                        }
                        f(Segment::Color(attr));
                    }
                    _ => {
                        text.push('{');
                        text.push_str(&name);
                        if closed {
                            text.push('}');
                        }
                    }
                }
            }
            _ => text.push(c),
        }
    }
    if !text.is_empty() {
        f(Segment::Text(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_length() {
        let t = Theme::default();
        let s = "Press [{alternate}ENTER{normal}]: {{x}} {unknown}";
        assert_eq!(plain(&t, s), "Press [ENTER]: {x} {unknown}");
        assert_eq!(visible_len(&t, s), "Press [ENTER]: {x} {unknown}".len());
        assert_eq!(plain(&t, &escape("a{b}")), "a{b}");
    }
}
