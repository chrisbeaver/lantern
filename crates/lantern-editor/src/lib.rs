//! Lantern's message editor.
//!
//! Full-screen layout (reference: docs/reference/behavior.md, "Full-screen editor"):
//! rows 1–3 header (area name on row 1, To/Subject on rows 2–3), row 5 status line
//! (insert/overwrite indicator, command prompts, help prompt), row 6 key bar, text from
//! row 7 down. WordStar-style keys plus arrows; ESC or ^Z opens the editor command bar.
//! Without ANSI a numbered line editor is used instead.

pub mod buffer;

use lantern_term::widgets::{self, BarItem, BarOpts, LineOpts, YesNoLabels};
use lantern_term::{markup, Key, TermResult, Terminal, Theme};

pub use buffer::{Buffer, Change};

/// Columns of text per line (column 80 is left free so lines never auto-wrap).
pub const WIDTH: usize = 79;

const STATUS_ROW: u16 = 5;
const KEYBAR_ROW: u16 = 6;
const TEXT_TOP: u16 = 7;
const MODE_COL: u16 = 41;
const HELP_NEXT_COL: u16 = 50;

/// All wording the editor shows, from the strings table.
#[derive(Debug, Clone)]
pub struct EditorText {
    /// Key bar (row 6), shown in the inverse colour.
    pub key_bar: String,
    pub insert: String,
    pub overwrite: String,
    /// Help pages (F1/^J); each up to four lines of markup.
    pub help_pages: Vec<String>,
    pub help_next: String,
    /// Marked-up prompt before the command bar.
    pub command_prompt: String,
    /// Continue, Abort, Save — in that order.
    pub commands: [BarItem; 3],
    pub abort_confirm: String,
    pub yes_no: YesNoLabels,
    pub quote_title: String,
    pub quote_bar: String,
    pub end_of_listing: String,
    pub no_quote: String,
    pub not_available: String,
    /// Line editor: intro (with `{lines}` filled in by the caller) and finish prompt.
    pub line_intro: String,
    pub line_prompt: String,
}

/// What's drawn above the editing area.
#[derive(Debug, Clone)]
pub struct Header {
    /// Area name shown right-aligned on row 1.
    pub area: String,
    /// Marked-up rows starting at row 2 (To, Subject).
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Save(String),
    Abort,
}

#[derive(Debug, Clone)]
pub struct Options {
    pub max_lines: usize,
}

/// Edit a message. `initial` pre-fills the text; `quote_from` holds the lines of the
/// message being replied to (picked with F4 / ^KG and inserted with a `>` prefix).
pub async fn edit(
    term: &mut Terminal,
    theme: &Theme,
    header: &Header,
    initial: Vec<String>,
    quote_from: Option<&[String]>,
    text: &EditorText,
    opts: &Options,
) -> TermResult<Outcome> {
    if !term.ansi() {
        return line_editor(term, theme, initial, text, opts).await;
    }
    let buf = Buffer::with_lines(WIDTH, opts.max_lines, initial);
    let mut ui = Ui {
        term,
        theme,
        text,
        header,
        buf,
        scroll: 0,
        help_page: None,
    };
    ui.run(quote_from).await
}

struct Ui<'a> {
    term: &'a mut Terminal,
    theme: &'a Theme,
    text: &'a EditorText,
    header: &'a Header,
    buf: Buffer,
    scroll: usize,
    help_page: Option<usize>,
}

impl Ui<'_> {
    fn rows(&self) -> usize {
        usize::from(self.term.info().height.saturating_sub(TEXT_TOP - 1).max(4))
    }

    fn draw_header(&mut self) {
        let theme = self.theme;
        self.term.clear_screen();
        let width = usize::from(self.term.info().width.clamp(40, 80));
        let area_len = self.header.area.chars().count();
        self.term
            .goto(1, (width.saturating_sub(area_len) + 1) as u16);
        self.term.put(theme.alternate, &self.header.area);
        for (i, line) in self.header.lines.iter().enumerate() {
            self.term.goto(2 + i as u16, 1);
            markup::render(self.term, theme, theme.normal, line);
        }
    }

    fn draw_status(&mut self) {
        let theme = self.theme;
        self.term.goto(STATUS_ROW, 1);
        self.term.color(theme.normal);
        self.term.clear_eol();
        self.term.goto(STATUS_ROW, MODE_COL);
        let mode = if self.buf.insert_mode() {
            &self.text.insert
        } else {
            &self.text.overwrite
        };
        self.term.put(theme.heading, mode);
        if self.help_page.is_some() {
            self.term.goto(STATUS_ROW, HELP_NEXT_COL);
            self.term.put(theme.command, &self.text.help_next);
        }
    }

    fn draw_keybar(&mut self) {
        let theme = self.theme;
        self.term.goto(KEYBAR_ROW, 1);
        markup::render(self.term, theme, theme.inverse, &self.text.key_bar);
        self.term.color(theme.normal);
        self.term.clear_eol();
    }

    fn draw_text_from(&mut self, line: usize) {
        let theme = self.theme;
        let rows = self.rows();
        let first = line.max(self.scroll);
        for i in first..self.scroll + rows {
            self.term.goto(TEXT_TOP + (i - self.scroll) as u16, 1);
            self.term.color(theme.normal);
            if let Some(l) = self.buf.lines().get(i) {
                let l = l.clone();
                self.term.print(&l);
            }
            self.term.clear_eol();
        }
    }

    fn draw_all(&mut self) {
        self.draw_header();
        self.draw_status();
        self.draw_keybar();
        self.draw_text_from(0);
    }

    /// Scroll so the cursor row is visible; true if the view moved.
    fn ensure_visible(&mut self) -> bool {
        let rows = self.rows();
        let (row, _) = self.buf.cursor();
        let before = self.scroll;
        if row < self.scroll {
            self.scroll = row.saturating_sub(rows / 2);
        } else if row >= self.scroll + rows {
            self.scroll = row + 1 - rows / 2;
        }
        self.scroll != before
    }

    fn place_cursor(&mut self) {
        let (row, col) = self.buf.cursor();
        self.term
            .goto(TEXT_TOP + (row - self.scroll) as u16, col as u16 + 1);
    }

    fn apply(&mut self, change: Change) {
        if self.ensure_visible() {
            self.draw_text_from(0);
            return;
        }
        match change {
            Change::None => {}
            Change::Line(l) | Change::From(l) if l < self.scroll => self.draw_text_from(0),
            Change::Line(l) => {
                let rows = self.rows();
                if l < self.scroll + rows {
                    let theme = self.theme;
                    self.term.goto(TEXT_TOP + (l - self.scroll) as u16, 1);
                    self.term.color(theme.normal);
                    let text = self.buf.lines()[l].clone();
                    self.term.print(&text);
                    self.term.clear_eol();
                }
            }
            Change::From(l) => self.draw_text_from(l),
        }
    }

    fn show_help(&mut self) {
        let theme = self.theme;
        let pages = self.text.help_pages.len().max(1);
        let page = self.help_page.map(|p| (p + 1) % pages).unwrap_or(0);
        self.help_page = Some(page);
        let body = self.text.help_pages.get(page).cloned().unwrap_or_default();
        for row in 1..=4u16 {
            self.term.goto(row, 1);
            self.term.color(theme.normal);
            self.term.clear_eol();
        }
        for (i, line) in body.lines().take(4).enumerate() {
            self.term.goto(1 + i as u16, 1);
            markup::render(self.term, theme, theme.alternate, line);
        }
        self.draw_status();
    }

    async fn run(&mut self, quote_from: Option<&[String]>) -> TermResult<Outcome> {
        self.ensure_visible();
        self.draw_all();
        loop {
            self.place_cursor();
            let key = self.term.read_key().await?;
            let change = match key {
                Key::Char(c) => self.buf.type_char(c),
                Key::Enter | Key::Ctrl('N') => self.buf.newline(),
                Key::Backspace => self.buf.backspace(),
                Key::Delete | Key::Ctrl('G') => self.buf.delete(),
                Key::Left | Key::Ctrl('S') => self.moved(Buffer::left),
                Key::Right | Key::Ctrl('D') => self.moved(Buffer::right),
                Key::Up | Key::Ctrl('E') => self.moved(Buffer::up),
                Key::Down | Key::Ctrl('X') => self.moved(Buffer::down),
                Key::Ctrl('A') => self.moved(Buffer::word_left),
                Key::Ctrl('F') => self.moved(Buffer::word_right),
                Key::Home => self.moved(Buffer::home),
                Key::End => self.moved(Buffer::end),
                Key::PageUp | Key::Ctrl('R') => {
                    let r = self.rows();
                    self.buf.page(r, false);
                    Change::None
                }
                Key::PageDown | Key::Ctrl('C') => {
                    let r = self.rows();
                    self.buf.page(r, true);
                    Change::None
                }
                Key::Ctrl('T') => self.buf.delete_word(),
                Key::Ctrl('Y') => self.buf.delete_line(),
                Key::Ctrl('B') => self.buf.reform_paragraph(),
                Key::Insert | Key::Ctrl('V') => {
                    self.buf.toggle_insert();
                    self.draw_status();
                    Change::None
                }
                Key::Ctrl('L') => {
                    let (row, _) = self.buf.cursor();
                    Change::Line(row)
                }
                Key::Ctrl('W') => {
                    self.help_page = None;
                    self.draw_all();
                    Change::None
                }
                Key::F(1) | Key::Ctrl('J') => {
                    self.show_help();
                    Change::None
                }
                Key::F(4) => self.quote(quote_from).await?,
                Key::F(5) => return Ok(self.finish_save()),
                Key::Ctrl('Q') => self.ctrl_q().await?,
                Key::Ctrl('K') => match self.term.read_key().await? {
                    Key::Char('s' | 'S') | Key::Ctrl('S') => return Ok(self.finish_save()),
                    Key::Char('g' | 'G') | Key::Ctrl('G') => self.quote(quote_from).await?,
                    _ => {
                        self.status_note(&self.text.not_available.clone());
                        Change::None
                    }
                },
                Key::Esc | Key::Ctrl('Z') => match self.command_bar().await? {
                    Some(outcome) => return Ok(outcome),
                    None => Change::None,
                },
                _ => Change::None,
            };
            self.apply(change);
        }
    }

    fn moved(&mut self, f: fn(&mut Buffer)) -> Change {
        f(&mut self.buf);
        Change::None
    }

    async fn ctrl_q(&mut self) -> TermResult<Change> {
        Ok(match self.term.read_key().await? {
            Key::Char('s' | 'S') | Key::Ctrl('S') => self.moved(Buffer::home),
            Key::Char('d' | 'D') | Key::Ctrl('D') => self.moved(Buffer::end),
            Key::Char('r' | 'R') | Key::Ctrl('R') => self.moved(Buffer::top),
            Key::Char('c' | 'C') | Key::Ctrl('C') => self.moved(Buffer::bottom),
            Key::Char('y' | 'Y') | Key::Ctrl('Y') => self.buf.truncate_line(),
            _ => Change::None,
        })
    }

    fn status_note(&mut self, note: &str) {
        let theme = self.theme;
        self.draw_status();
        self.term.goto(STATUS_ROW, 1);
        markup::render(self.term, theme, theme.error, note);
    }

    fn finish_save(&self) -> Outcome {
        if self.buf.is_empty() {
            Outcome::Abort
        } else {
            Outcome::Save(self.buf.text())
        }
    }

    /// ESC / ^Z: Continue, Abort or Save. `None` = keep editing.
    async fn command_bar(&mut self) -> TermResult<Option<Outcome>> {
        let theme = self.theme;
        self.term.goto(STATUS_ROW, 1);
        self.term.color(theme.normal);
        self.term.clear_eol();
        let opts = BarOpts {
            prompt: &self.text.command_prompt,
            prompt_attr: theme.heading,
            show_desc: false,
        };
        let choice = widgets::lightbar(self.term, theme, &self.text.commands, 0, &opts).await?;
        let result = match choice {
            Some(1) => {
                self.term.goto(STATUS_ROW, 1);
                self.term.clear_eol();
                let sure = widgets::yes_no(
                    self.term,
                    theme,
                    &self.text.abort_confirm,
                    theme.command,
                    &self.text.yes_no,
                    true,
                    false,
                )
                .await?;
                sure.then_some(Outcome::Abort)
            }
            Some(2) => Some(self.finish_save()),
            _ => None,
        };
        if result.is_none() {
            // The lightbar's final newline moved onto the key bar; restore both rows.
            self.draw_status();
            self.draw_keybar();
        }
        Ok(result)
    }

    /// F4 / ^KG: pick lines of the original message to quote.
    async fn quote(&mut self, source: Option<&[String]>) -> TermResult<Change> {
        let Some(lines) = source.filter(|l| !l.is_empty()) else {
            self.status_note(&self.text.no_quote.clone());
            return Ok(Change::None);
        };
        let picked =
            pick_quotes(self.term, self.theme, &self.header.area, lines, self.text).await?;
        let change = self.buf.insert_lines(&picked);
        self.ensure_visible();
        self.help_page = None;
        self.draw_all();
        Ok(change)
    }
}

/// Full-screen list of the original message's lines; Space marks, F4/F5 mark/unmark
/// all, Enter returns the marked lines quoted with `>`, ESC cancels.
async fn pick_quotes(
    term: &mut Terminal,
    theme: &Theme,
    area: &str,
    lines: &[String],
    text: &EditorText,
) -> TermResult<Vec<String>> {
    let height = term.info().height.max(10);
    let top: u16 = 5;
    let rows = usize::from(height - top);
    let mut marked = vec![false; lines.len()];
    let mut cur = 0usize;
    let mut scroll = 0usize;
    let width = usize::from(term.info().width.clamp(40, 80));

    term.clear_screen();
    term.goto(1, (width.saturating_sub(area.chars().count()) + 1) as u16);
    term.put(theme.alternate, area);
    term.goto(2, 1);
    markup::render(term, theme, theme.command, &text.quote_title);
    term.goto(4, 1);
    markup::render(term, theme, theme.inverse, &text.quote_bar);
    term.color(theme.normal);
    term.clear_eol();

    loop {
        if cur < scroll {
            scroll = cur;
        } else if cur >= scroll + rows {
            scroll = cur + 1 - rows;
        }
        for r in 0..rows {
            let i = scroll + r;
            term.goto(top + r as u16, 1);
            term.color(theme.normal);
            term.clear_eol();
            if let Some(line) = lines.get(i) {
                term.put(theme.command, if marked[i] { "*" } else { " " });
                term.put(theme.normal, "│");
                let shown: String = line.chars().take(WIDTH - 2).collect();
                term.print(&shown);
            } else if i == lines.len() {
                term.put(theme.normal, &text.end_of_listing);
            }
        }
        term.goto(top + (cur - scroll) as u16, 2);
        match term.read_key().await? {
            Key::Up | Key::Ctrl('E') => cur = cur.saturating_sub(1),
            Key::Down | Key::Ctrl('X') => cur = (cur + 1).min(lines.len() - 1),
            Key::PageUp => cur = cur.saturating_sub(rows),
            Key::PageDown => cur = (cur + rows).min(lines.len() - 1),
            Key::Char(' ') => {
                marked[cur] = !marked[cur];
                cur = (cur + 1).min(lines.len() - 1);
            }
            Key::F(4) => marked.iter_mut().for_each(|m| *m = true),
            Key::F(5) => marked.iter_mut().for_each(|m| *m = false),
            Key::Enter => {
                return Ok(lines
                    .iter()
                    .zip(&marked)
                    .filter(|(_, m)| **m)
                    .map(|(l, _)| format!(">{l}"))
                    .collect())
            }
            Key::Esc => return Ok(Vec::new()),
            _ => {}
        }
    }
}

/// Numbered-line editor for callers without ANSI.
async fn line_editor(
    term: &mut Terminal,
    theme: &Theme,
    initial: Vec<String>,
    text: &EditorText,
    opts: &Options,
) -> TermResult<Outcome> {
    let mut lines = initial;
    term.newline();
    markup::render(term, theme, theme.normal, &text.line_intro);
    term.newline();
    for (i, l) in lines.iter().enumerate() {
        term.println(&format!("{:>3}: {l}", i + 1));
    }
    loop {
        while lines.len() < opts.max_lines {
            term.print(&format!("{:>3}: ", lines.len() + 1));
            let line = widgets::read_line(term, &LineOpts::text(theme, WIDTH - 5)).await?;
            term.newline();
            if line.trim() == "." {
                break;
            }
            lines.push(line);
        }
        let items = text.commands.to_vec();
        let opts_bar = BarOpts {
            prompt: &text.line_prompt,
            prompt_attr: theme.normal,
            show_desc: false,
        };
        match widgets::lightbar(term, theme, &items, 2, &opts_bar).await? {
            Some(2) => {
                let body = lines.join("\n").trim_end().to_owned();
                return Ok(if body.trim().is_empty() {
                    Outcome::Abort
                } else {
                    Outcome::Save(body)
                });
            }
            Some(1) | None => return Ok(Outcome::Abort),
            _ => {}
        }
    }
}
