//! Sub-10ms double-buffered ANSI/VT100 monochrome terminal renderer.

use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnsiColor {
    Default,
    Muted,
    Green,
    Red,
    Yellow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fg: AnsiColor,
    pub bold: bool,
    pub dim: bool,
    pub inverse: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fg: AnsiColor::Default,
            bold: false,
            dim: false,
            inverse: false,
        }
    }
}

impl Style {
    pub const fn normal() -> Self {
        Self { fg: AnsiColor::Default, bold: false, dim: false, inverse: false }
    }
    pub const fn bold() -> Self {
        Self { fg: AnsiColor::Default, bold: true, dim: false, inverse: false }
    }
    pub const fn muted() -> Self {
        Self { fg: AnsiColor::Muted, bold: false, dim: true, inverse: false }
    }
    pub const fn inverse() -> Self {
        Self { fg: AnsiColor::Default, bold: true, dim: false, inverse: true }
    }
    pub const fn green() -> Self {
        Self { fg: AnsiColor::Green, bold: false, dim: false, inverse: false }
    }
    pub const fn red() -> Self {
        Self { fg: AnsiColor::Red, bold: false, dim: false, inverse: false }
    }
    pub const fn yellow() -> Self {
        Self { fg: AnsiColor::Yellow, bold: true, dim: false, inverse: false }
    }

    fn write_sgr(self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"\x1b[0");
        if self.bold {
            out.extend_from_slice(b";1");
        }
        if self.dim {
            out.extend_from_slice(b";2");
        }
        if self.inverse {
            out.extend_from_slice(b";7");
        }
        match self.fg {
            AnsiColor::Default => {}
            AnsiColor::Muted => out.extend_from_slice(b";90"),
            AnsiColor::Green => out.extend_from_slice(b";32"),
            AnsiColor::Red => out.extend_from_slice(b";31"),
            AnsiColor::Yellow => out.extend_from_slice(b";33"),
        }
        out.push(b'm');
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Self { ch: ' ', style: Style::normal() }
    }
}

#[derive(Debug, Clone)]
pub struct Buffer {
    pub width: u16,
    pub height: u16,
    cells: Vec<Cell>,
}

impl Buffer {
    pub fn new(width: u16, height: u16) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        Self { width, height, cells: vec![Cell::default(); len] }
    }

    pub fn clear(&mut self) {
        self.cells.fill(Cell::default());
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        if self.width == width && self.height == height {
            self.clear();
            return;
        }
        self.width = width;
        self.height = height;
        let len = (width as usize).saturating_mul(height as usize);
        self.cells.clear();
        self.cells.resize(len, Cell::default());
    }

    #[inline]
    pub fn set(&mut self, x: u16, y: u16, ch: char, style: Style) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        self.cells[idx] = Cell { ch, style };
    }

    pub fn set_str(&mut self, x: u16, y: u16, max_w: u16, text: &str, style: Style) {
        if y >= self.height || x >= self.width || max_w == 0 {
            return;
        }
        let limit = x.saturating_add(max_w).min(self.width);
        let mut col = x;
        for ch in text.chars() {
            if col >= limit {
                break;
            }
            let safe = if ch.is_control() { ' ' } else { ch };
            self.set(col, y, safe, style);
            col += 1;
        }
    }

    pub fn fill_row(&mut self, x: u16, y: u16, w: u16, style: Style) {
        if y >= self.height {
            return;
        }
        let limit = x.saturating_add(w).min(self.width);
        for col in x..limit {
            self.set(col, y, ' ', style);
        }
    }

    pub fn draw_box(&mut self, x: u16, y: u16, w: u16, h: u16, title: &str, border: Style) {
        if w < 2 || h < 2 || x >= self.width || y >= self.height {
            return;
        }
        let right = x + w - 1;
        let bottom = y + h - 1;
        self.set(x, y, '┌', border);
        self.set(right, y, '┐', border);
        self.set(x, bottom, '└', border);
        self.set(right, bottom, '┘', border);
        for col in (x + 1)..right {
            self.set(col, y, '─', border);
            self.set(col, bottom, '─', border);
        }
        for row in (y + 1)..bottom {
            self.set(x, row, '│', border);
            self.set(right, row, '│', border);
        }
        if !title.is_empty() && w > 4 {
            let label = format!(" {title} ");
            self.set_str(x + 2, y, w.saturating_sub(4), &label, Style::bold());
        }
    }

    pub fn to_plain_text(&self) -> String {
        let mut out = String::with_capacity((self.width as usize + 1) * (self.height as usize));
        for y in 0..self.height {
            let start = (y as usize) * (self.width as usize);
            let row = &self.cells[start..start + self.width as usize];
            let line: String = row.iter().map(|c| c.ch).collect();
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }
}

/// Incremental diff-flushing renderer that emits only cells changed since the previous frame.
pub struct DiffRenderer {
    prev: Option<Buffer>,
    scratch: Vec<u8>,
}

impl Default for DiffRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl DiffRenderer {
    pub fn new() -> Self {
        Self { prev: None, scratch: Vec::with_capacity(16 * 1024) }
    }

    pub fn invalidate(&mut self) {
        self.prev = None;
    }

    pub fn render_to_bytes(&mut self, next: &Buffer) -> &[u8] {
        self.scratch.clear();
        let full = match &self.prev {
            Some(prev) => prev.width != next.width || prev.height != next.height,
            None => true,
        };
        if full {
            self.scratch.extend_from_slice(b"\x1b[2J\x1b[H");
        }
        let mut last_style: Option<Style> = None;
        let mut cursor_x: Option<u16> = None;
        let mut cursor_y: Option<u16> = None;

        for y in 0..next.height {
            for x in 0..next.width {
                let idx = (y as usize) * (next.width as usize) + (x as usize);
                let cell = next.cells[idx];
                if !full
                    && let Some(prev) = &self.prev
                    && prev.cells[idx] == cell
                {
                    continue;
                }
                if cursor_y != Some(y) || cursor_x != Some(x) {
                    let _ = write!(self.scratch, "\x1b[{};{}H", y + 1, x + 1);
                }
                if last_style != Some(cell.style) {
                    cell.style.write_sgr(&mut self.scratch);
                    last_style = Some(cell.style);
                }
                let mut utf8 = [0u8; 4];
                self.scratch.extend_from_slice(cell.ch.encode_utf8(&mut utf8).as_bytes());
                cursor_x = Some(x + 1);
                cursor_y = Some(y);
            }
        }
        self.scratch.extend_from_slice(b"\x1b[0m");
        self.prev = Some(next.clone());
        &self.scratch
    }

    pub fn flush<W: Write>(&mut self, next: &Buffer, mut out: W) -> std::io::Result<()> {
        let bytes = self.render_to_bytes(next);
        out.write_all(bytes)?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn diff_renderer_renders_sub_10ms_and_emits_minimal_incremental_updates() {
        let mut buf = Buffer::new(120, 40);
        buf.draw_box(0, 0, 120, 40, "Taskmaster TUI", Style::muted());
        buf.set_str(2, 2, 60, "run-1234 working (3 pages)", Style::bold());

        let mut renderer = DiffRenderer::new();
        let t0 = Instant::now();
        let first_len = renderer.render_to_bytes(&buf).len();
        let elapsed = t0.elapsed();
        assert!(elapsed.as_millis() < 50, "initial render took {elapsed:?}");
        assert!(first_len > 100);

        // Mutate a single cell and verify incremental diff is tiny.
        buf.set(2, 2, 'R', Style::green());
        let t1 = Instant::now();
        let second_len = renderer.render_to_bytes(&buf).len();
        let diff_elapsed = t1.elapsed();
        assert!(diff_elapsed.as_millis() < 10, "incremental frame took {diff_elapsed:?}");
        assert!(second_len < 64, "incremental update should be tiny, got {second_len} bytes");
    }
}
