//! The text being edited: lines, cursor, insert/overwrite, word wrap. No I/O.

/// What changed, so the screen can redraw as little as possible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Nothing visible changed (cursor may have moved).
    None,
    /// Only this line changed.
    Line(usize),
    /// This line and everything below it changed.
    From(usize),
}

#[derive(Debug, Clone)]
pub struct Buffer {
    lines: Vec<String>,
    row: usize,
    col: usize,
    insert: bool,
    /// Maximum characters per line; typing past it wraps the last word.
    width: usize,
    max_lines: usize,
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Word-wrap one line into pieces no longer than `width` (hard-breaking long words).
fn wrap_line(line: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest: Vec<char> = line.chars().collect();
    while rest.len() > width {
        let brk = rest[..=width]
            .iter()
            .rposition(|&c| c == ' ')
            .filter(|&i| i > 0);
        let (head, skip) = match brk {
            Some(i) => (i, i + 1),
            None => (width, width),
        };
        out.push(
            rest[..head]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_owned(),
        );
        rest.drain(..skip);
    }
    out.push(rest.into_iter().collect());
    out
}

/// Byte offset of char index `i` in `s` (or `s.len()` past the end).
fn byte_at(s: &str, i: usize) -> usize {
    s.char_indices().nth(i).map(|(b, _)| b).unwrap_or(s.len())
}

impl Buffer {
    pub fn new(width: usize, max_lines: usize) -> Buffer {
        Buffer {
            lines: vec![String::new()],
            row: 0,
            col: 0,
            insert: true,
            width: width.max(10),
            max_lines: max_lines.max(1),
        }
    }

    /// Start from existing text (e.g. quoted lines); cursor goes after it.
    pub fn with_lines(width: usize, max_lines: usize, lines: Vec<String>) -> Buffer {
        let mut b = Buffer::new(width, max_lines);
        if !lines.is_empty() {
            b.lines = lines.iter().flat_map(|l| wrap_line(l, b.width)).collect();
            b.lines.truncate(b.max_lines);
            if b.lines.len() < b.max_lines {
                b.lines.push(String::new());
            }
            b.row = b.lines.len() - 1;
            b.col = char_len(&b.lines[b.row]);
        }
        b
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    pub fn insert_mode(&self) -> bool {
        self.insert
    }

    pub fn toggle_insert(&mut self) {
        self.insert = !self.insert;
    }

    /// The finished text: trailing blank lines and trailing spaces removed.
    pub fn text(&self) -> String {
        let mut lines: Vec<&str> = self.lines.iter().map(|l| l.trim_end()).collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }

    fn line_len(&self, row: usize) -> usize {
        char_len(&self.lines[row])
    }

    fn clamp_col(&mut self) {
        self.col = self.col.min(self.line_len(self.row));
    }

    // ---- typing --------------------------------------------------------------------

    /// Type a character. Wraps the current word to a new line when the line is full.
    pub fn type_char(&mut self, c: char) -> Change {
        if c.is_control() {
            return Change::None;
        }
        let row = self.row;
        let len = self.line_len(row);
        let at = byte_at(&self.lines[row], self.col);
        if !self.insert && self.col < len {
            let end = byte_at(&self.lines[row], self.col + 1);
            self.lines[row].replace_range(at..end, c.encode_utf8(&mut [0u8; 4]));
            self.col += 1;
            return self.wrap_if_needed(row);
        }
        if len >= self.width && self.col >= len && c == ' ' {
            // A space at the end of a full line just starts the next line.
            return self.newline_or_none(row);
        }
        self.lines[row].insert(at, c);
        self.col += 1;
        self.wrap_if_needed(row)
    }

    fn newline_or_none(&mut self, row: usize) -> Change {
        if self.lines.len() >= self.max_lines {
            return Change::None;
        }
        self.lines.insert(row + 1, String::new());
        self.row = row + 1;
        self.col = 0;
        Change::From(row)
    }

    /// If `row` is longer than the width, move its last word (or the overflow, if the
    /// line has no spaces) to a new line below.
    fn wrap_if_needed(&mut self, row: usize) -> Change {
        if self.line_len(row) <= self.width {
            return Change::Line(row);
        }
        if self.lines.len() >= self.max_lines {
            // No room: drop the overflow character.
            let keep = byte_at(&self.lines[row], self.width);
            self.lines[row].truncate(keep);
            self.clamp_col();
            return Change::Line(row);
        }
        let line = self.lines[row].clone();
        let chars: Vec<char> = line.chars().collect();
        // Break at the last space within the width, else hard-break at the width.
        let brk = chars[..=self.width.min(chars.len() - 1)]
            .iter()
            .rposition(|&c| c == ' ');
        let (head, tail): (String, String) = match brk {
            Some(i) if i > 0 => (chars[..i].iter().collect(), chars[i + 1..].iter().collect()),
            _ => (
                chars[..self.width].iter().collect(),
                chars[self.width..].iter().collect(),
            ),
        };
        let head_len = char_len(&head);
        let moved_from = chars.len() - char_len(&tail);
        self.lines[row] = head.trim_end().to_owned();
        self.lines.insert(row + 1, tail);
        if self.row == row && self.col >= moved_from {
            self.row = row + 1;
            self.col -= moved_from;
        } else if self.row == row {
            self.col = self.col.min(head_len);
        }
        Change::From(row)
    }

    /// Enter: split the line at the cursor.
    pub fn newline(&mut self) -> Change {
        if self.lines.len() >= self.max_lines {
            return Change::None;
        }
        let row = self.row;
        let at = byte_at(&self.lines[row], self.col);
        let tail = self.lines[row].split_off(at);
        self.lines.insert(row + 1, tail);
        self.row += 1;
        self.col = 0;
        Change::From(row)
    }

    pub fn backspace(&mut self) -> Change {
        if self.col > 0 {
            let row = self.row;
            let start = byte_at(&self.lines[row], self.col - 1);
            let end = byte_at(&self.lines[row], self.col);
            self.lines[row].replace_range(start..end, "");
            self.col -= 1;
            return Change::Line(row);
        }
        if self.row == 0 {
            return Change::None;
        }
        // Join with the previous line.
        let cur = self.lines.remove(self.row);
        self.row -= 1;
        self.col = self.line_len(self.row);
        self.lines[self.row].push_str(&cur);
        let row = self.row;
        let _ = self.wrap_if_needed(row);
        Change::From(row)
    }

    pub fn delete(&mut self) -> Change {
        let row = self.row;
        if self.col < self.line_len(row) {
            let start = byte_at(&self.lines[row], self.col);
            let end = byte_at(&self.lines[row], self.col + 1);
            self.lines[row].replace_range(start..end, "");
            return Change::Line(row);
        }
        if row + 1 < self.lines.len() {
            let next = self.lines.remove(row + 1);
            self.lines[row].push_str(&next);
            let _ = self.wrap_if_needed(row);
            return Change::From(row);
        }
        Change::None
    }

    /// ^T: delete from the cursor to the start of the next word.
    pub fn delete_word(&mut self) -> Change {
        let row = self.row;
        let chars: Vec<char> = self.lines[row].chars().collect();
        if self.col >= chars.len() {
            return self.delete();
        }
        let mut end = self.col;
        while end < chars.len() && chars[end] != ' ' {
            end += 1;
        }
        while end < chars.len() && chars[end] == ' ' {
            end += 1;
        }
        let new: String = chars[..self.col].iter().chain(&chars[end..]).collect();
        self.lines[row] = new;
        Change::Line(row)
    }

    /// ^Y: delete the whole line.
    pub fn delete_line(&mut self) -> Change {
        let row = self.row;
        if self.lines.len() == 1 {
            self.lines[0].clear();
            self.col = 0;
            return Change::Line(0);
        }
        self.lines.remove(row);
        if self.row >= self.lines.len() {
            self.row = self.lines.len() - 1;
        }
        self.clamp_col();
        Change::From(row.min(self.lines.len() - 1))
    }

    /// ^QY: delete to the end of the line.
    pub fn truncate_line(&mut self) -> Change {
        let at = byte_at(&self.lines[self.row], self.col);
        self.lines[self.row].truncate(at);
        Change::Line(self.row)
    }

    /// ^B: re-wrap the paragraph from the cursor line down to the next blank line.
    pub fn reform_paragraph(&mut self) -> Change {
        let start = self.row;
        let mut end = start;
        while end < self.lines.len() && !self.lines[end].trim().is_empty() {
            end += 1;
        }
        if end == start {
            return Change::None;
        }
        let words: Vec<String> = self.lines[start..end]
            .iter()
            .flat_map(|l| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
            .collect();
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        for w in words {
            if cur.is_empty() {
                cur = w;
            } else if char_len(&cur) + 1 + char_len(&w) <= self.width {
                cur.push(' ');
                cur.push_str(&w);
            } else {
                out.push(std::mem::take(&mut cur));
                cur = w;
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        let n = out.len();
        self.lines.splice(start..end, out);
        self.row = (start + n).min(self.lines.len() - 1);
        self.col = 0;
        if self.row == start + n - 1 || self.row < start + n {
            // stay at end of reformed text when it ends the buffer
            self.col = self.line_len(self.row).min(self.col);
        }
        Change::From(start)
    }

    /// Insert lines (e.g. quoted text) above the cursor line.
    pub fn insert_lines(&mut self, lines: &[String]) -> Change {
        let room = self.max_lines.saturating_sub(self.lines.len());
        let take: Vec<String> = lines
            .iter()
            .flat_map(|l| wrap_line(l, self.width))
            .take(room)
            .collect();
        if take.is_empty() {
            return Change::None;
        }
        let row = self.row;
        let n = take.len();
        // If the cursor line is empty, replace it rather than leaving a gap.
        if self.lines[row].is_empty() && self.lines.len() + n <= self.max_lines {
            self.lines.splice(row..row, take);
            self.row = row + n;
            self.col = 0;
        } else {
            self.lines.splice(row..row, take);
            self.row += n;
        }
        Change::From(row)
    }

    // ---- movement ------------------------------------------------------------------

    pub fn left(&mut self) {
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.line_len(self.row);
        }
    }

    pub fn right(&mut self) {
        if self.col < self.line_len(self.row) {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    pub fn up(&mut self) {
        if self.row > 0 {
            self.row -= 1;
            self.clamp_col();
        }
    }

    pub fn down(&mut self) {
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.clamp_col();
        }
    }

    pub fn home(&mut self) {
        self.col = 0;
    }

    pub fn end(&mut self) {
        self.col = self.line_len(self.row);
    }

    pub fn top(&mut self) {
        self.row = 0;
        self.col = 0;
    }

    pub fn bottom(&mut self) {
        self.row = self.lines.len() - 1;
        self.col = self.line_len(self.row);
    }

    pub fn page(&mut self, rows: usize, down: bool) {
        if down {
            self.row = (self.row + rows).min(self.lines.len() - 1);
        } else {
            self.row = self.row.saturating_sub(rows);
        }
        self.clamp_col();
    }

    pub fn word_left(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        if self.col == 0 {
            self.left();
            return;
        }
        let mut i = self.col;
        while i > 0 && chars[i - 1] == ' ' {
            i -= 1;
        }
        while i > 0 && chars[i - 1] != ' ' {
            i -= 1;
        }
        self.col = i;
    }

    pub fn word_right(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        if self.col >= chars.len() {
            self.right();
            return;
        }
        let mut i = self.col;
        while i < chars.len() && chars[i] != ' ' {
            i += 1;
        }
        while i < chars.len() && chars[i] == ' ' {
            i += 1;
        }
        self.col = i;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(width: usize, s: &str) -> Buffer {
        let mut b = Buffer::new(width, 100);
        for c in s.chars() {
            if c == '\n' {
                b.newline();
            } else {
                b.type_char(c);
            }
        }
        b
    }

    #[test]
    fn word_wrap_moves_the_last_word() {
        let b = typed(20, "the quick brown fox jumps over");
        assert_eq!(b.lines(), ["the quick brown fox", "jumps over"]);
        assert_eq!(b.cursor(), (1, 10));
    }

    #[test]
    fn long_words_hard_break() {
        let b = typed(10, "abcdefghijklmno");
        assert_eq!(b.lines(), ["abcdefghij", "klmno"]);
    }

    #[test]
    fn newline_backspace_join() {
        let mut b = typed(40, "hello world");
        b.left();
        b.left();
        b.left();
        b.left();
        b.left();
        b.newline();
        assert_eq!(b.lines(), ["hello ", "world"]);
        assert_eq!(b.cursor(), (1, 0));
        b.backspace();
        assert_eq!(b.lines(), ["hello world"]);
        assert_eq!(b.cursor(), (0, 6));
    }

    #[test]
    fn overwrite_mode() {
        let mut b = typed(40, "cat");
        b.home();
        b.toggle_insert();
        b.type_char('b');
        assert_eq!(b.lines(), ["bat"]);
    }

    #[test]
    fn delete_word_and_line() {
        let mut b = typed(40, "one two three\nsecond");
        b.top();
        b.word_right();
        b.delete_word();
        assert_eq!(b.lines()[0], "one three");
        b.delete_line();
        assert_eq!(b.lines(), ["second"]);
    }

    #[test]
    fn reform_rewraps_paragraph() {
        let mut b = Buffer::with_lines(
            20,
            100,
            vec![
                "a b".into(),
                "c d e f g h i j k l m".into(),
                "".into(),
                "next".into(),
            ],
        );
        b.top();
        b.reform_paragraph();
        assert_eq!(b.lines()[..3], ["a b c d e f g h i j", "k l m", ""]);
        assert_eq!(b.lines()[3], "next");
    }

    #[test]
    fn quote_insertion_and_text_output() {
        let mut b = Buffer::new(79, 100);
        b.insert_lines(&[">quoted".into()]);
        for c in "reply".chars() {
            b.type_char(c);
        }
        b.newline();
        b.newline();
        assert_eq!(b.text(), ">quoted\nreply");
    }

    #[test]
    fn long_lines_wrap_instead_of_truncating() {
        assert_eq!(wrap_line("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        assert_eq!(wrap_line("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
        let b = Buffer::with_lines(10, 100, vec!["one two three four".into()]);
        assert_eq!(b.lines()[..2], ["one two", "three four"]);
    }

    #[test]
    fn max_lines_is_enforced() {
        let mut b = Buffer::new(10, 2);
        b.newline();
        assert_eq!(b.newline(), Change::None);
        assert_eq!(b.lines().len(), 2);
    }

    #[test]
    fn multibyte_characters() {
        let mut b = typed(10, "héllo");
        b.backspace();
        b.left();
        b.delete();
        assert_eq!(b.lines(), ["hél"]);
    }
}
