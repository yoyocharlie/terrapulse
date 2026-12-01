#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    #[inline]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Quantize each channel to multiples of 8 (32 levels/channel = 32,768 colors).
    /// Visually indistinguishable in terminals while dramatically improving ANSI SGR
    /// run-length compression and dirty-cell diff cache hits.
    #[inline]
    pub const fn quantize(self) -> Self {
        Self {
            r: self.r & 0xF8,
            g: self.g & 0xF8,
            b: self.b & 0xF8,
        }
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: (self.r as f64 + (other.r as f64 - self.r as f64) * t).round() as u8,
            g: (self.g as f64 + (other.g as f64 - self.g as f64) * t).round() as u8,
            b: (self.b as f64 + (other.b as f64 - self.b as f64) * t).round() as u8,
        }
    }

    #[inline]
    pub fn add_clamped(self, dr: f64, dg: f64, db: f64) -> Self {
        Self {
            r: (self.r as f64 + dr).clamp(0.0, 255.0).round() as u8,
            g: (self.g as f64 + dg).clamp(0.0, 255.0).round() as u8,
            b: (self.b as f64 + db).clamp(0.0, 255.0).round() as u8,
        }
    }

    #[inline]
    pub fn scale(self, k: f64) -> Self {
        Self {
            r: (self.r as f64 * k).clamp(0.0, 255.0).round() as u8,
            g: (self.g as f64 * k).clamp(0.0, 255.0).round() as u8,
            b: (self.b as f64 * k).clamp(0.0, 255.0).round() as u8,
        }
    }
}

pub const BG_SPACE: Rgb = Rgb::new(4, 7, 15);
pub const BG_PANEL: Rgb = Rgb::new(8, 12, 22);
pub const BG_PANEL_ALT: Rgb = Rgb::new(13, 20, 35);
pub const BORDER_DIM: Rgb = Rgb::new(34, 49, 76);
pub const BORDER_ACTIVE: Rgb = Rgb::new(56, 189, 248);
pub const TEXT_PRIMARY: Rgb = Rgb::new(226, 236, 248);
pub const TEXT_MUTED: Rgb = Rgb::new(118, 138, 168);
pub const TEXT_DIM: Rgb = Rgb::new(72, 89, 117);
pub const ACCENT_CYAN: Rgb = Rgb::new(56, 189, 248);
pub const ACCENT_TEAL: Rgb = Rgb::new(20, 184, 166);
pub const ACCENT_GOLD: Rgb = Rgb::new(250, 204, 21);
pub const ACCENT_AMBER: Rgb = Rgb::new(251, 146, 60);
pub const ACCENT_RED: Rgb = Rgb::new(248, 113, 113);
pub const ACCENT_GREEN: Rgb = Rgb::new(74, 222, 128);
pub const ACCENT_VIOLET: Rgb = Rgb::new(192, 132, 252);
pub const ACCENT_PINK: Rgb = Rgb::new(244, 114, 182);

/// Braille dot bit masks indexed by [sub_x in 0..2][sub_y in 0..4].
const BRAILLE_BITS: [[u8; 4]; 2] = [
    [0x01, 0x02, 0x04, 0x40], // left column (dots 1, 2, 3, 7)
    [0x08, 0x10, 0x20, 0x80], // right column (dots 4, 5, 6, 8)
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub bg: Rgb,
    pub fg: Rgb,
    pub braille: u8,
    pub priority: u8,
    pub glyph: Option<char>,
    pub bold: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            bg: BG_SPACE,
            fg: TEXT_PRIMARY,
            braille: 0,
            priority: 0,
            glyph: None,
            bold: false,
        }
    }
}

impl Cell {
    #[inline]
    fn resolved_char(self) -> char {
        match self.glyph {
            Some(g) => g,
            None if self.braille != 0 => {
                char::from_u32(0x2800 + self.braille as u32).unwrap_or(' ')
            }
            None => ' ',
        }
    }

    /// Compare two cells purely by their visible appearance (ignoring priority and
    /// fg/bold when the displayed character is blank space).
    #[inline]
    fn visually_eq(self, other: Self) -> bool {
        if self.bg != other.bg {
            return false;
        }
        let ca = self.resolved_char();
        let cb = other.resolved_char();
        if ca != cb {
            return false;
        }
        if ca == ' ' {
            true
        } else {
            self.fg == other.fg && self.bold == other.bold
        }
    }
}

/// High-DPI TrueColor Terminal Canvas with cell-level dirty diffing and fast byte output.
pub struct Canvas {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<Cell>,
    prev_cells: Vec<Cell>,
    has_prev: bool,
    out_buf: Vec<u8>,
}

impl Canvas {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols * rows],
            prev_cells: vec![Cell::default(); cols * rows],
            has_prev: false,
            out_buf: Vec::with_capacity(cols * rows * 16),
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        if self.cols != cols || self.rows != rows {
            self.cols = cols;
            self.rows = rows;
            self.cells.resize(cols * rows, Cell::default());
            self.prev_cells.resize(cols * rows, Cell::default());
            self.has_prev = false;
        }
    }

    #[allow(dead_code)]
    pub fn invalidate(&mut self) {
        self.has_prev = false;
    }

    pub fn clear(&mut self, bg: Rgb) {
        let blank = Cell {
            bg,
            fg: TEXT_PRIMARY,
            braille: 0,
            priority: 0,
            glyph: None,
            bold: false,
        };
        self.cells.fill(blank);
    }

    #[inline]
    pub fn set_bg(&mut self, col: usize, row: usize, bg: Rgb) {
        if col < self.cols && row < self.rows {
            self.cells[row * self.cols + col].bg = bg;
        }
    }

    #[inline]
    pub fn get_bg(&self, col: usize, row: usize) -> Rgb {
        if col < self.cols && row < self.rows {
            self.cells[row * self.cols + col].bg
        } else {
            BG_SPACE
        }
    }

    /// Set a Braille dot clipped strictly to a bounding box of terminal columns/rows.
    #[inline]
    pub fn set_dot_clipped(
        &mut self,
        px: i32,
        py: i32,
        color: Rgb,
        priority: u8,
        max_col: usize,
        max_row: usize,
    ) {
        if px < 0 || py < 0 {
            return;
        }
        let cx = (px as usize) >> 1;
        let cy = (py as usize) >> 2;
        if cx >= max_col || cy >= max_row || cx >= self.cols || cy >= self.rows {
            return;
        }
        let bit = BRAILLE_BITS[(px as usize) & 1][(py as usize) & 3];
        let cell = &mut self.cells[cy * self.cols + cx];
        cell.braille |= bit;
        if priority >= cell.priority {
            cell.fg = color;
            cell.priority = priority;
        }
    }

    /// Bresenham line in Braille subpixel coordinates, clipped to [0..max_col, 0..max_row].
    #[allow(clippy::too_many_arguments)]
    pub fn draw_line_clipped(
        &mut self,
        mut x0: i32,
        mut y0: i32,
        x1: i32,
        y1: i32,
        color: Rgb,
        priority: u8,
        dashed: bool,
        max_col: usize,
        max_row: usize,
    ) {
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut step = 0usize;

        let max_steps = (dx - dy + 2).min(480);
        for _ in 0..max_steps {
            if !dashed || (step & 3) < 2 {
                self.set_dot_clipped(x0, y0, color, priority, max_col, max_row);
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
            step += 1;
        }
    }

    /// Draw a circle outline in Braille subpixel coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_circle_clipped(
        &mut self,
        cx: i32,
        cy: i32,
        radius: f64,
        color: Rgb,
        priority: u8,
        max_col: usize,
        max_row: usize,
    ) {
        if radius < 0.8 {
            self.set_dot_clipped(cx, cy, color, priority, max_col, max_row);
            return;
        }
        let steps = ((radius * std::f64::consts::TAU).ceil() as usize).clamp(10, 48);
        let step_ang = std::f64::consts::TAU / steps as f64;
        for i in 0..steps {
            let a = i as f64 * step_ang;
            let px = cx + (a.cos() * radius).round() as i32;
            let py = cy + (a.sin() * radius).round() as i32;
            self.set_dot_clipped(px, py, color, priority, max_col, max_row);
        }
    }

    /// Fill a rectangular region of cells with a solid background and clear glyphs/braille.
    pub fn fill_rect(&mut self, col: usize, row: usize, w: usize, h: usize, bg: Rgb) {
        let r_end = (row + h).min(self.rows);
        let c_end = (col + w).min(self.cols);
        let blank = Cell {
            bg,
            fg: TEXT_PRIMARY,
            braille: 0,
            priority: 0,
            glyph: None,
            bold: false,
        };
        for r in row..r_end {
            let start = r * self.cols + col;
            let end = r * self.cols + c_end;
            if start < end && end <= self.cells.len() {
                self.cells[start..end].fill(blank);
            }
        }
    }

    #[inline]
    pub fn set_char(
        &mut self,
        col: usize,
        row: usize,
        ch: char,
        fg: Rgb,
        bg: Option<Rgb>,
        bold: bool,
    ) {
        if col < self.cols && row < self.rows {
            let cell = &mut self.cells[row * self.cols + col];
            cell.glyph = Some(ch);
            cell.fg = fg;
            cell.bold = bold;
            if let Some(b) = bg {
                cell.bg = b;
            }
        }
    }

    /// Draw UTF-8 string horizontally, truncated cleanly at `max_width` chars.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        col: usize,
        row: usize,
        text: &str,
        fg: Rgb,
        bg: Option<Rgb>,
        bold: bool,
        max_width: usize,
    ) {
        if row >= self.rows || col >= self.cols || max_width == 0 {
            return;
        }
        let mut x = col;
        let limit = (col + max_width).min(self.cols);
        for ch in text.chars() {
            if x >= limit {
                break;
            }
            self.set_char(x, row, ch, fg, bg, bold);
            x += 1;
        }
    }

    /// Draw a sleek rounded Unicode box with an optional header title.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_box(
        &mut self,
        col: usize,
        row: usize,
        w: usize,
        h: usize,
        title: Option<&str>,
        border_fg: Rgb,
        title_fg: Rgb,
        bg: Rgb,
    ) {
        if w < 2 || h < 2 || col >= self.cols || row >= self.rows {
            return;
        }
        self.fill_rect(col, row, w, h, bg);
        let r_bot = (row + h - 1).min(self.rows - 1);
        let c_right = (col + w - 1).min(self.cols - 1);

        self.set_char(col, row, '╭', border_fg, Some(bg), false);
        self.set_char(c_right, row, '╮', border_fg, Some(bg), false);
        self.set_char(col, r_bot, '╰', border_fg, Some(bg), false);
        self.set_char(c_right, r_bot, '╯', border_fg, Some(bg), false);

        for c in (col + 1)..c_right {
            self.set_char(c, row, '─', border_fg, Some(bg), false);
            self.set_char(c, r_bot, '─', border_fg, Some(bg), false);
        }
        for r in (row + 1)..r_bot {
            self.set_char(col, r, '│', border_fg, Some(bg), false);
            self.set_char(c_right, r, '│', border_fg, Some(bg), false);
        }

        if let Some(t) = title {
            if w > 6 {
                let label = format!(" {} ", t);
                self.draw_text(col + 2, row, &label, title_fg, Some(bg), true, w - 4);
            }
        }
    }

    /// Render ONLY dirty cells relative to the previous frame (or full frame on first draw/resize).
    /// Returns raw ANSI bytes ready for a single `stdout.write_all`.
    pub fn render_diff_ansi(&mut self) -> &[u8] {
        self.out_buf.clear();
        self.out_buf.extend_from_slice(b"\x1b[?2026h");

        let mut last_fg: Option<Rgb> = None;
        let mut last_bg: Option<Rgb> = None;
        let mut last_bold = false;
        let mut cur_r: usize = usize::MAX;
        let mut cur_c: usize = usize::MAX;
        let mut any_changed = false;

        let cols = self.cols;
        let rows = self.rows;
        let use_diff = self.has_prev;
        let mut char_buf = [0u8; 4];

        for r in 0..rows {
            let row_off = r * cols;
            for c in 0..cols {
                let idx = row_off + c;
                let cell = self.cells[idx];
                if use_diff && cell.visually_eq(self.prev_cells[idx]) {
                    continue;
                }
                any_changed = true;

                // Move cursor only if not already positioned at (r, c)
                if cur_r != r || cur_c != c {
                    if cur_r == r && c > cur_c {
                        let gap = c - cur_c;
                        if gap == 1 {
                            let mid = self.cells[row_off + cur_c];
                            if mid.resolved_char() == ' ' && last_bg == Some(mid.bg) {
                                self.out_buf.push(b' ');
                            } else {
                                self.out_buf.extend_from_slice(b"\x1b[C");
                            }
                        } else {
                            self.out_buf.extend_from_slice(b"\x1b[");
                            push_usize(&mut self.out_buf, gap);
                            self.out_buf.push(b'C');
                        }
                    } else {
                        self.out_buf.extend_from_slice(b"\x1b[");
                        push_usize(&mut self.out_buf, r + 1);
                        self.out_buf.push(b';');
                        push_usize(&mut self.out_buf, c + 1);
                        self.out_buf.push(b'H');
                    }
                    cur_r = r;
                    cur_c = c;
                }

                let ch = cell.resolved_char();
                let needs_fg = ch != ' ';
                let bg_chg = last_bg != Some(cell.bg);
                let fg_chg = needs_fg && last_fg != Some(cell.fg);
                let bold_chg = needs_fg && cell.bold != last_bold;

                if bg_chg || fg_chg || bold_chg {
                    self.out_buf.extend_from_slice(b"\x1b[");
                    let mut sep = false;
                    if bold_chg {
                        self.out_buf
                            .extend_from_slice(if cell.bold { b"1" } else { b"22" });
                        last_bold = cell.bold;
                        sep = true;
                    }
                    if bg_chg {
                        if sep {
                            self.out_buf.push(b';');
                        }
                        self.out_buf.extend_from_slice(b"48;2;");
                        push_u8(&mut self.out_buf, cell.bg.r);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.bg.g);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.bg.b);
                        last_bg = Some(cell.bg);
                        sep = true;
                    }
                    if fg_chg {
                        if sep {
                            self.out_buf.push(b';');
                        }
                        self.out_buf.extend_from_slice(b"38;2;");
                        push_u8(&mut self.out_buf, cell.fg.r);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.fg.g);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.fg.b);
                        last_fg = Some(cell.fg);
                    }
                    self.out_buf.push(b'm');
                }

                let encoded = ch.encode_utf8(&mut char_buf);
                self.out_buf.extend_from_slice(encoded.as_bytes());
                cur_c += 1;
            }
        }

        if any_changed {
            self.out_buf.extend_from_slice(b"\x1b[0m\x1b[?2026l");
            self.prev_cells.copy_from_slice(&self.cells);
            self.has_prev = true;
            &self.out_buf
        } else {
            self.out_buf.clear();
            &self.out_buf
        }
    }

    /// Render a standalone newline-delimited full frame for `--snapshot` mode.
    pub fn render_snapshot_ansi(&mut self) -> &[u8] {
        self.out_buf.clear();
        let mut last_fg: Option<Rgb> = None;
        let mut last_bg: Option<Rgb> = None;
        let mut last_bold = false;
        let mut char_buf = [0u8; 4];

        for r in 0..self.rows {
            let row_off = r * self.cols;
            for c in 0..self.cols {
                let cell = self.cells[row_off + c];
                let ch = cell.resolved_char();
                let needs_fg = ch != ' ';
                let bg_chg = last_bg != Some(cell.bg);
                let fg_chg = needs_fg && last_fg != Some(cell.fg);
                let bold_chg = needs_fg && cell.bold != last_bold;

                if bg_chg || fg_chg || bold_chg {
                    self.out_buf.extend_from_slice(b"\x1b[");
                    let mut sep = false;
                    if bold_chg {
                        self.out_buf
                            .extend_from_slice(if cell.bold { b"1" } else { b"22" });
                        last_bold = cell.bold;
                        sep = true;
                    }
                    if bg_chg {
                        if sep {
                            self.out_buf.push(b';');
                        }
                        self.out_buf.extend_from_slice(b"48;2;");
                        push_u8(&mut self.out_buf, cell.bg.r);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.bg.g);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.bg.b);
                        last_bg = Some(cell.bg);
                        sep = true;
                    }
                    if fg_chg {
                        if sep {
                            self.out_buf.push(b';');
                        }
                        self.out_buf.extend_from_slice(b"38;2;");
                        push_u8(&mut self.out_buf, cell.fg.r);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.fg.g);
                        self.out_buf.push(b';');
                        push_u8(&mut self.out_buf, cell.fg.b);
                        last_fg = Some(cell.fg);
                    }
                    self.out_buf.push(b'm');
                }
                let encoded = ch.encode_utf8(&mut char_buf);
                self.out_buf.extend_from_slice(encoded.as_bytes());
            }
            if r + 1 < self.rows {
                self.out_buf.extend_from_slice(b"\x1b[0m\n");
                last_fg = None;
                last_bg = None;
                last_bold = false;
            }
        }
        self.out_buf.extend_from_slice(b"\x1b[0m");
        &self.out_buf
    }
}

#[inline]
fn push_u8(buf: &mut Vec<u8>, v: u8) {
    if v >= 100 {
        buf.push(b'0' + (v / 100));
        buf.push(b'0' + ((v / 10) % 10));
        buf.push(b'0' + (v % 10));
    } else if v >= 10 {
        buf.push(b'0' + (v / 10));
        buf.push(b'0' + (v % 10));
    } else {
        buf.push(b'0' + v);
    }
}

#[inline]
fn push_usize(buf: &mut Vec<u8>, mut v: usize) {
    if v == 0 {
        buf.push(b'0');
        return;
    }
    let mut tmp = [0u8; 20];
    let mut i = 0;
    while v > 0 {
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
        i += 1;
    }
    while i > 0 {
        i -= 1;
        buf.push(tmp[i]);
    }
}
