//! Colour roles. Defaults reproduce the reference palette (docs/reference/palette.md);
//! the sysop can override them in config.

use crate::color::{Attr, Color};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// Body text, plain prompts, form labels.
    pub normal: Attr,
    /// Lightbar highlight and blue bars.
    pub inverse: Attr,
    /// Hotkey letters, lightbar descriptions, `[` `]` around the area name.
    pub command: Attr,
    /// Field names in headers (`From:`, `Subject:`).
    pub highlight: Attr,
    /// Screen titles and header values.
    pub heading: Attr,
    /// Echoed input and pre-filled fields.
    pub input: Attr,
    /// Notices such as "Thanks for calling".
    pub special: Attr,
    /// Error messages.
    pub error: Attr,
    /// Area name on row 1, counts and statistics, form field numbers, password dots.
    pub alternate: Attr,
    /// Questions; the unhighlighted part of lightbar items.
    pub prompt: Attr,
    /// Area name inside the command prompt brackets.
    pub area: Attr,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme {
            normal: Attr::fg(Color::LightGray),
            inverse: Attr::new(Color::White, Color::Blue),
            command: Attr::fg(Color::Yellow),
            highlight: Attr::fg(Color::Yellow),
            heading: Attr::fg(Color::White),
            input: Attr::fg(Color::LightGreen),
            special: Attr::fg(Color::Yellow),
            error: Attr::fg(Color::LightRed),
            alternate: Attr::fg(Color::LightMagenta),
            prompt: Attr::fg(Color::LightCyan),
            area: Attr::fg(Color::Cyan),
        }
    }
}
