//! Small screen helpers shared by the message, mail and file screens.

use lantern_term::widgets::{self, BarItem, BarOpts, LineOpts};
use lantern_term::{markup, Attr};

use super::{Caller, FlowResult};

/// A lightbar item whose label and description come from the strings table.
/// The hotkey is the first upper-case letter in the label (`coNtinue` → N), else its
/// first character.
pub fn item(c: &Caller, label_key: &str, desc_key: &str) -> BarItem {
    let label = c.s(label_key);
    let key = label
        .chars()
        .skip(1)
        .find(|ch| ch.is_ascii_uppercase())
        .filter(|_| label.chars().next().is_some_and(|f| f.is_ascii_lowercase()))
        .or_else(|| label.chars().next())
        .unwrap_or('?');
    BarItem::new(label.clone(), key, c.s(desc_key))
}

/// A bar in the inverse colour: the full screen width with `full`, else just the text
/// (table headers are as wide as their text; the file list header spans the screen).
pub fn inverse_bar(c: &mut Caller, text: &str, full: bool) {
    let theme = c.app.theme.clone();
    let width = if full {
        usize::from(c.term.info().width.clamp(40, 80)) - 1
    } else {
        0
    };
    let plain = markup::plain(&theme, text);
    let pad = width.saturating_sub(plain.chars().count());
    markup::render(&mut c.term, &theme, theme.inverse, text);
    c.term.put(theme.inverse, &" ".repeat(pad));
    c.term.color(theme.normal);
    c.term.newline();
}

/// Print a marked-up prompt and read a line of input on the same line.
pub async fn ask(c: &mut Caller, prompt: &str, max_len: usize) -> FlowResult<String> {
    let theme = c.app.theme.clone();
    markup::render(&mut c.term, &theme, theme.normal, prompt);
    let s = widgets::read_line(&mut c.term, &LineOpts::text(&theme, max_len)).await?;
    c.term.newline();
    Ok(s.trim().to_owned())
}

/// Print a prompt on its own line, then read input after the `>` marker.
pub async fn ask_below(c: &mut Caller, prompt: &str, max_len: usize) -> FlowResult<String> {
    c.sayln(prompt);
    let marker = c.s("common.input_marker");
    ask(c, &marker, max_len).await
}

pub async fn yes_no(
    c: &mut Caller,
    prompt: &str,
    prompt_attr: Attr,
    default_yes: bool,
) -> FlowResult<bool> {
    let theme = c.app.theme.clone();
    let labels = c.yes_no_labels();
    Ok(widgets::yes_no(
        &mut c.term,
        &theme,
        prompt,
        prompt_attr,
        &labels,
        default_yes,
        false,
    )
    .await?)
}

/// What the caller chose at a "More..." prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More {
    Continue,
    Stop,
    Tag,
}

/// Counts lines and stops for a "More..." prompt each screenful.
pub struct Pager {
    lines: u16,
    page: u16,
    with_tag: bool,
    new_page: bool,
}

impl Pager {
    /// `used` = rows already on screen above the listing.
    pub fn new(c: &Caller, used: u16, with_tag: bool) -> Pager {
        let height = c.term.info().height.clamp(10, 100);
        Pager {
            lines: used,
            page: height - 1,
            with_tag,
            new_page: false,
        }
    }

    /// Call before printing each line. Returns `Stop` if the caller wants out, `Tag` if
    /// they asked to tag (the caller handles it, then continues).
    pub async fn line(&mut self, c: &mut Caller) -> FlowResult<More> {
        if self.lines < self.page {
            self.lines += 1;
            return Ok(More::Continue);
        }
        let choice = self.prompt(c).await?;
        self.lines = 1;
        Ok(choice)
    }

    /// True once after each More prompt: a new page has begun.
    pub fn take_new_page(&mut self) -> bool {
        std::mem::take(&mut self.new_page)
    }

    /// The prompt shown at the end of a listing too (files list), regardless of count.
    pub async fn prompt(&mut self, c: &mut Caller) -> FlowResult<More> {
        let theme = c.app.theme.clone();
        let mut items = vec![item(c, "pager.continue", "pager.continue_desc")];
        if self.with_tag {
            items.push(item(c, "pager.tag", "pager.tag_desc"));
        }
        items.push(item(c, "pager.stop", "pager.stop_desc"));
        let prompt = c.s("pager.more");
        // The prompt lives on the bottom row, as in the reference, even when a short
        // listing ends higher up.
        let height = c.term.info().height;
        c.term.goto(height, 1);
        let opts = BarOpts {
            prompt: &prompt,
            prompt_attr: theme.command,
            show_desc: false,
        };
        let r = widgets::lightbar(&mut c.term, &theme, &items, 0, &opts).await?;
        // Erase the prompt line so the listing continues cleanly.
        c.term.cursor_up(1);
        c.term.print("\r");
        c.term.clear_eol();
        self.lines = 0;
        self.new_page = true;
        Ok(match r.map(|i| items[i].key) {
            Some(k) if k == items[0].key => More::Continue,
            Some(k) if self.with_tag && k == items[1].key => More::Tag,
            _ => More::Stop,
        })
    }
}

/// Pad or cut text to exactly `width` characters.
pub fn fit(s: &str, width: usize) -> String {
    let mut out: String = s.chars().take(width).collect();
    let n = out.chars().count();
    out.extend(std::iter::repeat_n(' ', width - n));
    out
}

/// `text` followed by dots up to `width` characters (`"SYSOP ......."`).
pub fn dotted(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n + 2 > width {
        return fit(s, width);
    }
    format!("{s} {}", ".".repeat(width - n - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_helpers() {
        assert_eq!(fit("abc", 5), "abc  ");
        assert_eq!(fit("abcdef", 3), "abc");
        assert_eq!(dotted("SYSOP", 10), "SYSOP ....");
        assert_eq!(dotted("A VERY LONG NAME", 8), "A VERY L");
    }
}
