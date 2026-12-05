"""Minimal ANSI-BBS terminal emulator: turns a byte stream into an 80x24 screen grid.

Enough for comparing Lantern's screens with the reference captures: printable CP437 (or
UTF-8) text, CR/LF/BS/TAB, auto-wrap and scrolling, and the CSI sequences BBS software
uses (cursor movement and positioning, erase in display/line, SGR colours, save/restore).
Produces the same (char, fg, bg) grid as screen.py, so screen.to_ans() can write it.
"""
from __future__ import annotations

ANSI_TO_VGA = [0, 4, 2, 6, 1, 5, 3, 7]


class Screen:
    def __init__(self, cols: int = 80, rows: int = 24, utf8: bool = False):
        self.cols, self.rows, self.utf8 = cols, rows, utf8
        self.fg, self.bg, self.bold = 7, 0, False
        self.grid = [[(32, 7, 0) for _ in range(cols)] for _ in range(rows)]
        self.x = self.y = 0
        self.saved = (0, 0)
        self.pending_wrap = False
        self._esc = b""
        self._utf8 = b""

    # -- helpers -------------------------------------------------------------------------
    def _attr_fg(self):
        return self.fg + (8 if self.bold else 0)

    def _scroll(self):
        self.grid.pop(0)
        self.grid.append([(32, 7, 0) for _ in range(self.cols)])

    def _newline(self):
        self.y += 1
        if self.y >= self.rows:
            self.y = self.rows - 1
            self._scroll()

    def _put(self, code: int):
        if self.pending_wrap:
            self.x = 0
            self._newline()
            self.pending_wrap = False
        self.grid[self.y][self.x] = (code, self._attr_fg(), self.bg)
        if self.x == self.cols - 1:
            self.pending_wrap = True
        else:
            self.x += 1

    # -- input ---------------------------------------------------------------------------
    def feed(self, data: bytes):
        for b in data:
            if self._esc:
                self._esc += bytes([b])
                self._escape()
                continue
            if self._utf8:
                self._utf8 += bytes([b])
                try:
                    ch = self._utf8.decode("utf-8")
                except UnicodeDecodeError:
                    if len(self._utf8) >= 4:
                        self._utf8 = b""
                    continue
                self._utf8 = b""
                enc = ch.encode("cp437", errors="replace")
                self._put(enc[0])
                continue
            if b == 0x1B:
                self._esc = b"\x1b"
            elif b == 0x0D:
                self.x = 0
                self.pending_wrap = False
            elif b == 0x0A:
                self._newline()
                self.pending_wrap = False
            elif b == 0x08:
                self.x = max(0, self.x - 1)
                self.pending_wrap = False
            elif b == 0x09:
                self.x = min(self.cols - 1, (self.x // 8 + 1) * 8)
            elif b == 0x07 or b == 0x00:
                pass
            elif b >= 0x80 and self.utf8:
                self._utf8 = bytes([b])
            else:
                self._put(b)

    def _escape(self):
        s = self._esc
        if len(s) == 2 and s[1:] != b"[":
            if s[1:] == b"7":
                self.saved = (self.x, self.y)
            elif s[1:] == b"8":
                self.x, self.y = self.saved
            self._esc = b""
            return
        if len(s) < 3 or not (0x40 <= s[-1] <= 0x7E):
            if len(s) > 32:
                self._esc = b""
            return
        params, final = s[2:-1].decode("latin-1"), chr(s[-1])
        self._esc = b""
        nums = [int(p) if p.isdigit() else 0 for p in params.lstrip("?").split(";")] if params else []
        n = (nums[0] if nums and nums[0] else 1)
        self.pending_wrap = False
        if final == "m":
            for p in nums or [0]:
                if p == 0:
                    self.fg, self.bg, self.bold = 7, 0, False
                elif p == 1:
                    self.bold = True
                elif p == 22:
                    self.bold = False
                elif 30 <= p <= 37:
                    self.fg = ANSI_TO_VGA[p - 30]
                elif p == 39:
                    self.fg = 7
                elif 40 <= p <= 47:
                    self.bg = ANSI_TO_VGA[p - 40]
                elif p == 49:
                    self.bg = 0
        elif final in "Hf":
            r = (nums[0] if len(nums) > 0 and nums[0] else 1) - 1
            c = (nums[1] if len(nums) > 1 and nums[1] else 1) - 1
            self.y, self.x = min(max(r, 0), self.rows - 1), min(max(c, 0), self.cols - 1)
        elif final == "A":
            self.y = max(0, self.y - n)
        elif final == "B":
            self.y = min(self.rows - 1, self.y + n)
        elif final == "C":
            self.x = min(self.cols - 1, self.x + n)
        elif final == "D":
            self.x = max(0, self.x - n)
        elif final == "G":
            self.x = min(max(n - 1, 0), self.cols - 1)
        elif final == "J":
            mode = nums[0] if nums else 0
            blank = (32, 7, self.bg)
            if mode == 2:
                self.grid = [[blank for _ in range(self.cols)] for _ in range(self.rows)]
            elif mode == 0:
                self.grid[self.y][self.x:] = [blank] * (self.cols - self.x)
                for r in range(self.y + 1, self.rows):
                    self.grid[r] = [blank] * self.cols
            elif mode == 1:
                for r in range(0, self.y):
                    self.grid[r] = [blank] * self.cols
                self.grid[self.y][: self.x + 1] = [blank] * (self.x + 1)
        elif final == "K":
            mode = nums[0] if nums else 0
            blank = (32, 7, self.bg)
            row = self.grid[self.y]
            if mode == 0:
                row[self.x:] = [blank] * (self.cols - self.x)
            elif mode == 1:
                row[: self.x + 1] = [blank] * (self.x + 1)
            else:
                self.grid[self.y] = [blank] * self.cols
        elif final == "s":
            self.saved = (self.x, self.y)
        elif final == "u":
            self.x, self.y = self.saved
        # other sequences (e.g. ESC[6n) don't change the screen

    def grid25(self):
        """Grid padded to 25 rows, for screen.to_ans()."""
        return self.grid + [[(32, 7, 0)] * self.cols for _ in range(25 - self.rows)]
