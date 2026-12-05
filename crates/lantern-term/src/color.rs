//! Text attributes: the 16-colour PC palette, expressed as ANSI SGR.

/// The 16 PC colours in VGA order (0 = black … 15 = bright white).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Color {
    Black = 0,
    Blue = 1,
    Green = 2,
    Cyan = 3,
    Red = 4,
    Magenta = 5,
    Brown = 6,
    LightGray = 7,
    DarkGray = 8,
    LightBlue = 9,
    LightGreen = 10,
    LightCyan = 11,
    LightRed = 12,
    LightMagenta = 13,
    Yellow = 14,
    White = 15,
}

impl Color {
    fn index(self) -> u8 {
        self as u8
    }

    /// ANSI base colour number (0–7) for this colour's low three bits.
    fn ansi_base(self) -> u8 {
        // VGA order is B-G-R-ish; ANSI is R-G-B.
        const VGA_TO_ANSI: [u8; 8] = [0, 4, 2, 6, 1, 5, 3, 7];
        VGA_TO_ANSI[(self.index() & 7) as usize]
    }

    fn bright(self) -> bool {
        self.index() >= 8
    }

    pub fn from_name(name: &str) -> Option<Color> {
        let c = match name
            .to_ascii_lowercase()
            .replace(['-', '_', ' '], "")
            .as_str()
        {
            "black" => Color::Black,
            "blue" => Color::Blue,
            "green" => Color::Green,
            "cyan" => Color::Cyan,
            "red" => Color::Red,
            "magenta" => Color::Magenta,
            "brown" => Color::Brown,
            "lightgray" | "lightgrey" | "gray" | "grey" => Color::LightGray,
            "darkgray" | "darkgrey" => Color::DarkGray,
            "lightblue" => Color::LightBlue,
            "lightgreen" => Color::LightGreen,
            "lightcyan" => Color::LightCyan,
            "lightred" => Color::LightRed,
            "lightmagenta" => Color::LightMagenta,
            "yellow" => Color::Yellow,
            "white" => Color::White,
            _ => return None,
        };
        Some(c)
    }
}

/// Foreground + background. Backgrounds are limited to the eight low-intensity colours,
/// as on a real PC text screen with blink enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Attr {
    pub fg: Color,
    pub bg: Color,
}

impl Attr {
    pub const fn new(fg: Color, bg: Color) -> Attr {
        Attr { fg, bg }
    }

    pub const fn fg(fg: Color) -> Attr {
        Attr {
            fg,
            bg: Color::Black,
        }
    }

    /// Full SGR sequence that sets exactly this attribute, starting from a reset —
    /// e.g. `ESC[0;1;33;40m` for yellow on black.
    pub fn sgr(self) -> String {
        let mut s = String::from("\x1b[0;");
        if self.fg.bright() {
            s.push_str("1;");
        }
        s.push_str(&format!(
            "{};{}m",
            30 + self.fg.ansi_base(),
            40 + self.bg.ansi_base()
        ));
        s
    }
}

impl Default for Attr {
    fn default() -> Attr {
        Attr::fg(Color::LightGray)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_matches_reference_palette() {
        assert_eq!(Attr::fg(Color::Yellow).sgr(), "\x1b[0;1;33;40m");
        assert_eq!(
            Attr::new(Color::White, Color::Blue).sgr(),
            "\x1b[0;1;37;44m"
        );
        assert_eq!(Attr::fg(Color::LightGray).sgr(), "\x1b[0;37;40m");
        assert_eq!(Attr::fg(Color::Cyan).sgr(), "\x1b[0;36;40m");
        assert_eq!(Attr::fg(Color::LightMagenta).sgr(), "\x1b[0;1;35;40m");
    }

    #[test]
    fn names_parse() {
        assert_eq!(Color::from_name("Light Cyan"), Some(Color::LightCyan));
        assert_eq!(Color::from_name("light_gray"), Some(Color::LightGray));
        assert_eq!(Color::from_name("puce"), None);
    }
}
