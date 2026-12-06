//! Searchlight-style input widgets.
//!
//! Three prompt styles (see docs/reference/behavior.md):
//! - [`command_line`]: one item at a time in a bar, description underneath; letters move
//!   the bar, Enter runs.
//! - [`lightbar`]: all items on one line, current one highlighted; letters run at once.
//! - [`yes_no`]: an inline two-item lightbar.
//!
//! Every widget starts at the beginning of a line and prints its own prompt so it can
//! redraw the line in place. Without ANSI they fall back to plain hotkey prompts.

use crate::color::Attr;
use crate::input::Key;
use crate::markup;
use crate::terminal::{TermResult, Terminal};
use crate::theme::Theme;

/// One selectable item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarItem {
    pub label: String,
    /// Upper-case hotkey.
    pub key: char,
    /// One-line description shown under the bar (may be empty).
    pub desc: String,
}

impl BarItem {
    pub fn new(label: impl Into<String>, key: char, desc: impl Into<String>) -> BarItem {
        BarItem {
            label: label.into(),
            key: key.to_ascii_uppercase(),
            desc: desc.into(),
        }
    }

    /// Index of the hotkey letter within the label: the first exact (upper-case) match,
    /// else the first case-insensitive match, else 0. ("coNtinue" highlights the N.)
    fn hotkey_index(&self) -> usize {
        let chars: Vec<char> = self.label.chars().collect();
        chars
            .iter()
            .position(|&c| c == self.key)
            .or_else(|| {
                chars
                    .iter()
                    .position(|c| c.to_ascii_uppercase() == self.key)
            })
            .unwrap_or(0)
    }
}

fn find_key(items: &[BarItem], c: char, after: usize) -> Option<usize> {
    let c = c.to_ascii_uppercase();
    let n = items.len();
    (1..=n)
        .map(|k| (after + k) % n)
        .find(|&i| items[i].key == c)
}

// ---- line input ------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct LineOpts {
    pub max_len: usize,
    /// Echo this character instead of what was typed (passwords).
    pub mask: Option<char>,
    pub uppercase: bool,
    /// Colour of the echoed text.
    pub attr: Attr,
    /// Text already in the field (shown and editable).
    pub initial: String,
}

impl LineOpts {
    /// Start with `initial` in the field.
    pub fn with_initial(mut self, initial: impl Into<String>) -> LineOpts {
        self.initial = initial.into();
        self
    }

    pub fn text(theme: &Theme, max_len: usize) -> LineOpts {
        LineOpts {
            max_len,
            mask: None,
            uppercase: false,
            attr: theme.input,
            initial: String::new(),
        }
    }

    pub fn password(theme: &Theme, max_len: usize) -> LineOpts {
        LineOpts {
            max_len,
            mask: Some('.'),
            uppercase: false,
            attr: theme.alternate,
            initial: String::new(),
        }
    }
}

/// Read a line of text at the cursor. Enter finishes; Backspace edits; Ctrl-X/Ctrl-Y
/// clear the line. Returns what was typed (untrimmed).
pub async fn read_line(term: &mut Terminal, opts: &LineOpts) -> TermResult<String> {
    let mut s: String = opts.initial.chars().take(opts.max_len).collect();
    term.color(opts.attr);
    if !s.is_empty() {
        let shown: String = match opts.mask {
            Some(m) => std::iter::repeat_n(m, s.chars().count()).collect(),
            None => s.clone(),
        };
        term.print(&shown);
    }
    loop {
        match term.read_key().await? {
            Key::Enter => return Ok(s),
            Key::Backspace | Key::Delete | Key::Left => {
                if s.pop().is_some() {
                    term.print("\x08 \x08");
                }
            }
            Key::Ctrl('X') | Key::Ctrl('Y') => {
                for _ in 0..s.chars().count() {
                    term.print("\x08 \x08");
                }
                s.clear();
            }
            Key::Char(c) if s.chars().count() < opts.max_len && !c.is_control() => {
                let c = if opts.uppercase {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                s.push(c);
                term.color(opts.attr);
                let mut b = [0u8; 4];
                term.print(opts.mask.unwrap_or(c).encode_utf8(&mut b));
            }
            _ => {}
        }
    }
}

/// Print a marked-up prompt (e.g. `Press [{alternate}ENTER{normal}]:`) and wait for Enter.
pub async fn press_enter(term: &mut Terminal, theme: &Theme, prompt: &str) -> TermResult<()> {
    markup::render(term, theme, theme.normal, prompt);
    loop {
        if term.read_key().await? == Key::Enter {
            term.newline();
            return Ok(());
        }
    }
}

// ---- horizontal lightbar ----------------------------------------------------------------

/// Layout: one leading space, items separated by two spaces. Returns each item's start
/// column (0-based, relative to the end of the prompt).
fn bar_positions(items: &[BarItem]) -> Vec<usize> {
    let mut pos = Vec::with_capacity(items.len());
    let mut x = 1;
    for it in items {
        pos.push(x);
        x += it.label.chars().count() + 2;
    }
    pos
}

fn draw_bar_items(term: &mut Terminal, theme: &Theme, items: &[BarItem], sel: usize) {
    for (i, it) in items.iter().enumerate() {
        if i == sel {
            // One plain space separates the highlight from the previous item.
            if i > 0 {
                term.put(theme.normal, " ");
            }
            term.put(theme.inverse, &format!(" {} ", it.label));
        } else {
            let gap = if i == 0 || i == sel + 1 { " " } else { "  " };
            term.put(theme.normal, gap);
            let hk = it.hotkey_index();
            for (j, c) in it.label.chars().enumerate() {
                term.color(if j == hk { theme.command } else { theme.prompt });
                let mut b = [0u8; 4];
                term.print(c.encode_utf8(&mut b));
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct BarOpts<'a> {
    /// Marked-up prompt printed before the items (may be empty).
    pub prompt: &'a str,
    /// Colour the prompt starts in.
    pub prompt_attr: Attr,
    /// Show the highlighted item's description on the next line.
    pub show_desc: bool,
}

/// Horizontal lightbar. Letters choose immediately; Left/Right move; Enter takes the
/// highlighted item; ESC returns `None`. Leaves the cursor on the line after the bar
/// (after the description line, if shown).
pub async fn lightbar(
    term: &mut Terminal,
    theme: &Theme,
    items: &[BarItem],
    default: usize,
    opts: &BarOpts<'_>,
) -> TermResult<Option<usize>> {
    if items.is_empty() {
        return Ok(None);
    }
    let mut sel = default.min(items.len() - 1);
    if !term.ansi() {
        return plain_choice(term, theme, items, sel, opts).await;
    }
    let prompt_len = markup::visible_len(theme, opts.prompt);
    let pos = bar_positions(items);
    loop {
        term.print("\r");
        markup::render(term, theme, opts.prompt_attr, opts.prompt);
        draw_bar_items(term, theme, items, sel);
        term.color(theme.normal);
        term.clear_eol();
        if opts.show_desc {
            term.newline();
            term.put(theme.command, &items[sel].desc);
            term.clear_eol();
            term.cursor_up(1);
        }
        let end = prompt_len + pos[sel] + items[sel].label.chars().count() + 1;
        term.column((end + 1) as u16);
        let key = term.read_key().await?;
        let chosen = match key {
            Key::Left | Key::Up => {
                sel = (sel + items.len() - 1) % items.len();
                None
            }
            Key::Right | Key::Down | Key::Char(' ') => {
                sel = (sel + 1) % items.len();
                None
            }
            Key::Home => {
                sel = 0;
                None
            }
            Key::End => {
                sel = items.len() - 1;
                None
            }
            Key::Enter => Some(Some(sel)),
            Key::Esc => Some(None),
            Key::Char(c) => match find_key(items, c, items.len() - 1) {
                Some(i) => {
                    sel = i;
                    Some(Some(i))
                }
                None => None,
            },
            _ => None,
        };
        if let Some(result) = chosen {
            // Final state: chosen item highlighted, cursor below.
            term.print("\r");
            markup::render(term, theme, opts.prompt_attr, opts.prompt);
            draw_bar_items(term, theme, items, sel);
            term.color(theme.normal);
            term.clear_eol();
            term.newline();
            if opts.show_desc {
                term.clear_eol();
            }
            return Ok(result);
        }
    }
}

/// Non-ANSI fallback: "Prompt [A]gain, [R]eply, ... (Enter = Next): " then one key.
async fn plain_choice(
    term: &mut Terminal,
    theme: &Theme,
    items: &[BarItem],
    sel: usize,
    opts: &BarOpts<'_>,
) -> TermResult<Option<usize>> {
    let mut line = markup::plain(theme, opts.prompt);
    let labels: Vec<String> = items
        .iter()
        .map(|it| {
            let hk = it.hotkey_index();
            it.label
                .chars()
                .enumerate()
                .map(|(j, c)| {
                    if j == hk {
                        format!("[{c}]")
                    } else {
                        c.to_string()
                    }
                })
                .collect()
        })
        .collect();
    line.push(' ');
    line.push_str(&labels.join(" "));
    line.push_str(&format!(" ({}) ", items[sel].label));
    term.print(&line);
    loop {
        match term.read_key().await? {
            Key::Enter => {
                term.newline();
                return Ok(Some(sel));
            }
            Key::Esc => {
                term.newline();
                return Ok(None);
            }
            Key::Char(c) => {
                if let Some(i) = find_key(items, c, items.len() - 1) {
                    term.println(&items[i].label);
                    return Ok(Some(i));
                }
            }
            _ => {}
        }
    }
}

/// Labels for a yes/no prompt, from the strings table.
#[derive(Debug, Clone)]
pub struct YesNoLabels {
    pub yes: String,
    pub no: String,
}

/// Inline Yes/No lightbar after a marked-up prompt. `no_first` puts No on the left (as
/// in the logoff confirmation). ESC answers No.
pub async fn yes_no(
    term: &mut Terminal,
    theme: &Theme,
    prompt: &str,
    prompt_attr: Attr,
    labels: &YesNoLabels,
    default_yes: bool,
    no_first: bool,
) -> TermResult<bool> {
    let yes = BarItem::new(
        labels.yes.clone(),
        labels.yes.chars().next().unwrap_or('Y'),
        "",
    );
    let no = BarItem::new(
        labels.no.clone(),
        labels.no.chars().next().unwrap_or('N'),
        "",
    );
    let (items, yes_idx) = if no_first {
        (vec![no, yes], 1)
    } else {
        (vec![yes, no], 0)
    };
    let default = if default_yes { yes_idx } else { 1 - yes_idx };
    let opts = BarOpts {
        prompt,
        prompt_attr,
        show_desc: false,
    };
    Ok(lightbar(term, theme, &items, default, &opts).await? == Some(yes_idx))
}

// ---- command line -----------------------------------------------------------------------

/// What the caller did at the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAction {
    /// Enter on an item.
    Run(usize),
    /// `?` or F1 on an item: show its help.
    Help(usize),
}

/// The main command prompt: `[AREA] Command: ↓│↑ Item ` with the item's description on
/// the next line. Arrows step through items; a letter jumps to the next item with that
/// hotkey without running it; Enter runs it; `?`/F1 asks for help on it.
pub async fn command_line(
    term: &mut Terminal,
    theme: &Theme,
    prompt: &str,
    items: &[BarItem],
    start: usize,
) -> TermResult<CommandAction> {
    if items.is_empty() {
        // Nothing to choose; wait for any key so we don't spin.
        term.read_key().await?;
        return Ok(CommandAction::Run(0));
    }
    let mut sel = start.min(items.len() - 1);
    if !term.ansi() {
        return plain_command(term, theme, prompt, items).await;
    }
    let prompt_len = markup::visible_len(theme, prompt);
    loop {
        term.print("\r");
        markup::render(term, theme, theme.normal, prompt);
        term.put(theme.inverse, &format!("↓│↑ {} ", items[sel].label));
        term.color(theme.normal);
        term.clear_eol();
        term.newline();
        term.put(theme.command, &items[sel].desc);
        term.color(theme.normal);
        term.clear_eol();
        term.cursor_up(1);
        let bar_len = 4 + items[sel].label.chars().count() + 1;
        term.column((prompt_len + bar_len + 1) as u16);
        match term.read_key().await? {
            Key::Left | Key::Up => sel = (sel + items.len() - 1) % items.len(),
            Key::Right | Key::Down | Key::Char(' ') => sel = (sel + 1) % items.len(),
            Key::Home => sel = 0,
            Key::End => sel = items.len() - 1,
            Key::Enter => {
                // Running a command erases its description line (as the reference does)
                // and leaves the cursor at the start of that now-blank line.
                term.newline();
                term.clear_eol();
                return Ok(CommandAction::Run(sel));
            }
            Key::Char('?') | Key::F(1) => {
                term.newline();
                term.newline();
                return Ok(CommandAction::Help(sel));
            }
            Key::Char(c) => {
                if let Some(i) = find_key(items, c, sel) {
                    sel = i;
                }
            }
            _ => {}
        }
    }
}

async fn plain_command(
    term: &mut Terminal,
    theme: &Theme,
    prompt: &str,
    items: &[BarItem],
) -> TermResult<CommandAction> {
    term.print(&markup::plain(theme, prompt));
    loop {
        match term.read_key().await? {
            Key::Char('?') => {
                term.newline();
                return Ok(CommandAction::Help(0));
            }
            Key::Char(c) => {
                if let Some(i) = find_key(items, c, items.len() - 1) {
                    term.println(&items[i].label);
                    return Ok(CommandAction::Run(i));
                }
            }
            _ => {}
        }
    }
}

// ---- full-screen form -------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Typed as dots; when not being edited it always shows the "hidden" marker.
    Password,
}

#[derive(Debug, Clone)]
pub struct FormField {
    pub label: String,
    pub value: String,
    pub max_len: usize,
    pub kind: FieldKind,
    /// Upper-case letters as they are typed (names).
    pub uppercase: bool,
}

impl FormField {
    pub fn text(label: impl Into<String>, max_len: usize) -> FormField {
        FormField {
            label: label.into(),
            value: String::new(),
            max_len,
            kind: FieldKind::Text,
            uppercase: false,
        }
    }

    pub fn password(label: impl Into<String>, max_len: usize) -> FormField {
        FormField {
            kind: FieldKind::Password,
            ..FormField::text(label, max_len)
        }
    }

    /// Upper-case this field as it is typed.
    pub fn upper(mut self) -> FormField {
        self.uppercase = true;
        self
    }
}

/// Text used by the form, from the strings table.
#[derive(Debug, Clone)]
pub struct FormText {
    /// Left footer bar (how to finish), marked up, drawn in inverse.
    pub done_bar: String,
    /// Right footer bar (how to restore a field), marked up, drawn in inverse.
    pub restore_bar: String,
    /// What a password field shows when it isn't being edited.
    pub hidden: String,
}

/// Column where field labels start (after ` 1. `).
const LABEL_COL: u16 = 5;
/// Column where the input bar starts; the value itself starts one column later.
const BAR_COL: u16 = 36;

/// `Label ......` filling the columns from [`LABEL_COL`] up to the input bar.
fn label_leader(label: &str) -> String {
    let width = usize::from(BAR_COL - LABEL_COL);
    let label: String = label.chars().take(width.saturating_sub(2)).collect();
    let dots = width - label.chars().count() - 1;
    format!("{label} {}", ".".repeat(dots))
}

/// Full-screen form in the layout of Searchlight's options/new-user editors: ` 1. Label
/// ....` rows from `top`, the current field as an inverse bar, two help bars on the bottom
/// row. Up/Down/Tab move (wrapping); Enter moves on and finishes on the last field; ESC
/// finishes anywhere; F2 or ^U restores the value the field had when the cursor arrived;
/// ^Y clears it. The first key typed in a field replaces its value.
pub async fn form(
    term: &mut Terminal,
    theme: &Theme,
    top: u16,
    fields: &mut [FormField],
    text: &FormText,
) -> TermResult<()> {
    if fields.is_empty() {
        return Ok(());
    }
    if !term.ansi() {
        return plain_form(term, theme, fields).await;
    }
    let rows = term.info().height.clamp(20, 60);
    let draw_field = |term: &mut Terminal, i: usize, f: &FormField, active: bool| {
        term.goto(top + i as u16, 1);
        term.put(theme.normal, " ");
        term.put(theme.alternate, &format!("{}.", i + 1));
        term.put(theme.normal, &format!(" {}", label_leader(&f.label)));
        if active {
            let shown = match f.kind {
                FieldKind::Password => ".".repeat(f.value.chars().count()),
                FieldKind::Text => f.value.clone(),
            };
            let width = f.max_len.max(shown.chars().count());
            term.put(theme.inverse, &format!(" {shown:<width$}"));
        } else {
            term.put(theme.normal, " ");
            match f.kind {
                FieldKind::Password => term.put(theme.command, &text.hidden),
                FieldKind::Text => term.put(theme.normal, &f.value),
            }
        }
        term.color(theme.normal);
        term.clear_eol();
    };
    for (i, f) in fields.iter().enumerate() {
        draw_field(term, i, f, false);
    }
    term.goto(rows - 1, 1);
    markup::render(term, theme, theme.inverse, &text.done_bar);
    term.put(theme.normal, " ");
    markup::render(term, theme, theme.inverse, &text.restore_bar);
    term.color(theme.normal);
    term.clear_eol();

    let last = fields.len() - 1;
    let mut cur = 0usize;
    let mut old = fields[0].value.clone();
    let mut fresh = true; // next typed key replaces the value
    loop {
        draw_field(term, cur, &fields[cur], true);
        let len = fields[cur].value.chars().count();
        term.goto(top + cur as u16, BAR_COL + 1 + len as u16);
        let key = term.read_key().await?;
        let field = &mut fields[cur];
        match key {
            Key::Esc => break,
            Key::Enter if cur == last => break,
            Key::Up | Key::Down | Key::Enter | Key::Tab => {
                draw_field(term, cur, field, false);
                cur = if key == Key::Up {
                    (cur + last) % fields.len()
                } else {
                    (cur + 1) % fields.len()
                };
                old = fields[cur].value.clone();
                fresh = true;
            }
            Key::F(2) | Key::Ctrl('U') => {
                field.value = old.clone();
                fresh = true;
            }
            Key::Backspace => {
                field.value.pop();
                fresh = false;
            }
            Key::Ctrl('Y') => {
                field.value.clear();
                fresh = false;
            }
            Key::Char(c) if !c.is_control() => {
                if fresh {
                    field.value.clear();
                    fresh = false;
                }
                if field.value.chars().count() < field.max_len {
                    field.value.push(if field.uppercase {
                        c.to_ascii_uppercase()
                    } else {
                        c
                    });
                }
            }
            _ => {}
        }
    }
    // Leave the finished form on screen, without the cursor bar or the help bars.
    draw_field(term, cur, &fields[cur], false);
    term.goto(rows - 1, 1);
    term.color(theme.normal);
    term.clear_eol();
    Ok(())
}

/// Non-ANSI fallback: one `Label: ` line per field. Enter on an empty line keeps the
/// current value.
async fn plain_form(
    term: &mut Terminal,
    theme: &Theme,
    fields: &mut [FormField],
) -> TermResult<()> {
    for f in fields.iter_mut() {
        term.color(theme.normal);
        term.print(&format!("{}: ", f.label));
        let mut opts = match f.kind {
            FieldKind::Password => LineOpts::password(theme, f.max_len),
            FieldKind::Text => LineOpts::text(theme, f.max_len),
        };
        opts.uppercase = f.uppercase;
        let v = read_line(term, &opts).await?;
        term.newline();
        if !v.is_empty() {
            f.value = v;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_label_leader_reaches_the_input_bar() {
        // ` 1. Real Name ......` ends at column 35; the input bar starts at column 36.
        let l = label_leader("Real Name");
        assert_eq!(l.chars().count(), 31);
        assert!(l.starts_with("Real Name ."));
        assert!(l.ends_with('.'));
        assert_eq!(label_leader(&"x".repeat(40)).chars().count(), 31);
    }

    #[test]
    fn hotkey_positions() {
        assert_eq!(BarItem::new("coNtinue", 'N', "").hotkey_index(), 2);
        assert_eq!(BarItem::new("Again", 'A', "").hotkey_index(), 0);
        assert_eq!(BarItem::new("1-Membr", '1', "").hotkey_index(), 0);
    }

    #[test]
    fn bar_layout_matches_reference() {
        // " Again  Reply  Mail" — one leading space, two between items.
        let items = [
            BarItem::new("Again", 'A', ""),
            BarItem::new("Reply", 'R', ""),
            BarItem::new("Mail", 'M', ""),
        ];
        assert_eq!(bar_positions(&items), vec![1, 8, 15]);
    }

    #[test]
    fn hotkey_search_wraps_from_current() {
        let items = [
            BarItem::new("Help", 'H', ""),
            BarItem::new("Goodbye", 'G', ""),
            BarItem::new("Go", 'G', ""),
        ];
        assert_eq!(find_key(&items, 'g', 0), Some(1));
        assert_eq!(find_key(&items, 'g', 1), Some(2));
        assert_eq!(find_key(&items, 'g', 2), Some(1));
        assert_eq!(find_key(&items, 'x', 0), None);
    }
}
