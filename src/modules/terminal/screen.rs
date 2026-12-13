//! Terminal grid and VT parser (subset sufficient for shells, vim and htop).

use std::collections::VecDeque;

use vte::{Params, Perform};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
    pub reverse: bool,
}

#[derive(Clone, Copy)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: Style::default(),
        }
    }
}

pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    cells: Vec<Cell>,
    pub cursor_x: usize,
    pub cursor_y: usize,
    pub cursor_visible: bool,
    style: Style,
    scroll_top: usize,
    scroll_bottom: usize,
    saved_cursor: Option<(usize, usize, Style)>,
    alt_saved: Option<(Vec<Cell>, usize, usize, Style)>,
    history: VecDeque<Vec<Cell>>,
    view_offset: usize,
    last_char: char,
    /// Bytes the terminal must write back to the PTY (DSR/DA replies).
    output: Vec<u8>,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols * rows],
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: true,
            style: Style::default(),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            saved_cursor: None,
            alt_saved: None,
            history: VecDeque::new(),
            view_offset: 0,
            last_char: ' ',
            output: Vec::new(),
        }
    }

    /// Drains the pending PTY replies (cursor reports, device attributes).
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        let mut cells = vec![Cell::default(); cols * rows];
        for row in 0..rows.min(self.rows) {
            for col in 0..cols.min(self.cols) {
                cells[row * cols + col] = self.cells[row * self.cols + col];
            }
        }
        self.cells = cells;
        self.cols = cols;
        self.rows = rows;
        self.history.clear();
        self.view_offset = 0;
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.cursor_x = self.cursor_x.min(cols - 1);
        self.cursor_y = self.cursor_y.min(rows - 1);
    }

    pub fn cell(&self, row: usize, col: usize) -> Cell {
        if row < self.rows && col < self.cols {
            self.cells[row * self.cols + col]
        } else {
            Cell::default()
        }
    }

    /// Cell lookup honoring the scrollback viewport.
    pub fn cell_view(&self, row: usize, col: usize) -> Cell {
        if self.view_offset == 0 || self.history.is_empty() {
            return self.cell(row, col);
        }
        let line = self.history.len() - self.view_offset + row;
        if line < self.history.len() {
            self.history[line].get(col).copied().unwrap_or_default()
        } else {
            self.cell(line - self.history.len(), col)
        }
    }

    pub fn scroll_view(&mut self, lines: i32) {
        if lines > 0 {
            self.view_offset = (self.view_offset + lines as usize).min(self.history.len());
        } else {
            self.view_offset = self.view_offset.saturating_sub((-lines) as usize);
        }
    }

    pub fn view_offset(&self) -> usize {
        self.view_offset
    }

    fn cell_mut(&mut self, row: usize, col: usize) -> &mut Cell {
        &mut self.cells[row * self.cols + col]
    }

    fn blank_row(&mut self, row: usize) {
        let start = row * self.cols;
        for cell in &mut self.cells[start..start + self.cols] {
            *cell = Cell::default();
        }
    }

    fn reset(&mut self) {
        self.cells.fill(Cell::default());
        self.history.clear();
        self.view_offset = 0;
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.style = Style::default();
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.alt_saved = None;
    }

    fn put_char(&mut self, ch: char) {
        self.view_offset = 0;
        if self.cursor_x >= self.cols {
            self.cursor_x = 0;
            self.linefeed();
        }
        let style = self.style;
        let cell = self.cell_mut(self.cursor_y, self.cursor_x);
        cell.ch = ch;
        cell.style = style;
        self.cursor_x += 1;
        if self.cursor_x >= self.cols {
            self.cursor_x = self.cols - 1;
        }
    }

    fn linefeed(&mut self) {
        if self.cursor_y == self.scroll_bottom {
            self.scroll_up(1);
        } else if self.cursor_y + 1 < self.rows {
            self.cursor_y += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_y == self.scroll_top {
            self.scroll_down(1);
        } else {
            self.cursor_y = self.cursor_y.saturating_sub(1);
        }
    }

    fn scroll_up(&mut self, count: usize) {
        let width = self.cols;
        for _ in 0..count.min(self.rows) {
            if self.scroll_top == 0
                && self.scroll_bottom + 1 == self.rows
                && self.alt_saved.is_none()
            {
                self.history.push_back(self.cells[..width].to_vec());
                if self.history.len() > 1000 {
                    self.history.pop_front();
                }
                self.view_offset = 0;
            }
            let start = self.scroll_top * width;
            let end = (self.scroll_bottom + 1) * width;
            self.cells.copy_within(start + width..end, start);
            for cell in &mut self.cells[end - width..end] {
                *cell = Cell::default();
            }
        }
    }

    fn scroll_down(&mut self, count: usize) {
        let width = self.cols;
        for _ in 0..count.min(self.rows) {
            let start = self.scroll_top * width;
            let end = (self.scroll_bottom + 1) * width;
            self.cells.copy_within(start..end - width, start + width);
            for cell in &mut self.cells[start..start + width] {
                *cell = Cell::default();
            }
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let row = self.cursor_y;
        match mode {
            0 => {
                for col in self.cursor_x..self.cols {
                    *self.cell_mut(row, col) = Cell::default();
                }
            }
            1 => {
                for col in 0..=self.cursor_x.min(self.cols - 1) {
                    *self.cell_mut(row, col) = Cell::default();
                }
            }
            _ => self.blank_row(row),
        }
    }

    fn erase_display(&mut self, mode: usize) {
        match mode {
            0 => {
                self.erase_line(0);
                for row in self.cursor_y + 1..self.rows {
                    self.blank_row(row);
                }
            }
            1 => {
                self.erase_line(1);
                for row in 0..self.cursor_y {
                    self.blank_row(row);
                }
            }
            _ => self.cells.fill(Cell::default()),
        }
    }

    fn erase_chars(&mut self, count: usize) {
        let row = self.cursor_y;
        for col in self.cursor_x..(self.cursor_x + count).min(self.cols) {
            *self.cell_mut(row, col) = Cell::default();
        }
    }

    fn insert_chars(&mut self, count: usize) {
        let row = self.cursor_y;
        let count = count.min(self.cols - self.cursor_x);
        let start = row * self.cols + self.cursor_x;
        let end = row * self.cols + self.cols;
        self.cells.copy_within(start..end - count, start + count);
        for cell in &mut self.cells[start..start + count] {
            *cell = Cell::default();
        }
    }

    fn delete_chars(&mut self, count: usize) {
        let row = self.cursor_y;
        let count = count.min(self.cols - self.cursor_x);
        let start = row * self.cols + self.cursor_x;
        let end = row * self.cols + self.cols;
        self.cells.copy_within(start + count..end, start);
        for cell in &mut self.cells[end - count..end] {
            *cell = Cell::default();
        }
    }

    fn insert_lines(&mut self, count: usize) {
        if self.cursor_y < self.scroll_top || self.cursor_y > self.scroll_bottom {
            return;
        }
        let width = self.cols;
        for _ in 0..count.min(self.scroll_bottom - self.cursor_y + 1) {
            let start = self.cursor_y * width;
            let end = (self.scroll_bottom + 1) * width;
            self.cells.copy_within(start..end - width, start + width);
            for cell in &mut self.cells[start..start + width] {
                *cell = Cell::default();
            }
        }
    }

    fn delete_lines(&mut self, count: usize) {
        if self.cursor_y < self.scroll_top || self.cursor_y > self.scroll_bottom {
            return;
        }
        let width = self.cols;
        for _ in 0..count.min(self.scroll_bottom - self.cursor_y + 1) {
            let start = self.cursor_y * width;
            let end = (self.scroll_bottom + 1) * width;
            self.cells.copy_within(start + width..end, start);
            for cell in &mut self.cells[end - width..end] {
                *cell = Cell::default();
            }
        }
    }

    fn save_cursor(&mut self) {
        self.saved_cursor = Some((self.cursor_x, self.cursor_y, self.style));
    }

    fn restore_cursor(&mut self) {
        if let Some((x, y, style)) = self.saved_cursor {
            self.cursor_x = x.min(self.cols - 1);
            self.cursor_y = y.min(self.rows - 1);
            self.style = style;
        }
    }

    fn set_mode(&mut self, params: &Params, intermediates: &[u8], enable: bool) {
        if !intermediates.contains(&b'?') {
            return;
        }
        for slice in params.iter() {
            for value in slice {
                match value {
                    25 => self.cursor_visible = enable,
                    47 | 1047 | 1049 => {
                        if enable {
                            if self.alt_saved.is_none() {
                                self.alt_saved = Some((
                                    self.cells.clone(),
                                    self.cursor_x,
                                    self.cursor_y,
                                    self.style,
                                ));
                                self.cells.fill(Cell::default());
                                self.cursor_x = 0;
                                self.cursor_y = 0;
                            }
                        } else if let Some((cells, x, y, style)) = self.alt_saved.take()
                            && cells.len() == self.cells.len()
                        {
                            self.cells = cells;
                            self.cursor_x = x.min(self.cols - 1);
                            self.cursor_y = y.min(self.rows - 1);
                            self.style = style;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn sgr(&mut self, params: &Params) {
        let nums: Vec<u16> = params
            .iter()
            .flat_map(|slice| slice.iter().copied())
            .collect();
        if nums.is_empty() {
            self.style = Style::default();
            return;
        }
        let mut index = 0;
        while index < nums.len() {
            match nums[index] {
                0 => self.style = Style::default(),
                1 => self.style.bold = true,
                4 => self.style.underline = true,
                7 => self.style.reverse = true,
                22 => self.style.bold = false,
                24 => self.style.underline = false,
                27 => self.style.reverse = false,
                30..=37 => self.style.fg = Color::Indexed((nums[index] - 30) as u8),
                39 => self.style.fg = Color::Default,
                40..=47 => self.style.bg = Color::Indexed((nums[index] - 40) as u8),
                49 => self.style.bg = Color::Default,
                90..=97 => self.style.fg = Color::Indexed((nums[index] - 90 + 8) as u8),
                100..=107 => self.style.bg = Color::Indexed((nums[index] - 100 + 8) as u8),
                38 | 48 => {
                    let target_fg = nums[index] == 38;
                    if index + 2 < nums.len() && nums[index + 1] == 5 {
                        let color = Color::Indexed(nums[index + 2] as u8);
                        if target_fg {
                            self.style.fg = color;
                        } else {
                            self.style.bg = color;
                        }
                        index += 2;
                    } else if index + 4 < nums.len() && nums[index + 1] == 2 {
                        let color = Color::Rgb(
                            nums[index + 2] as u8,
                            nums[index + 3] as u8,
                            nums[index + 4] as u8,
                        );
                        if target_fg {
                            self.style.fg = color;
                        } else {
                            self.style.bg = color;
                        }
                        index += 4;
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    fn csi(&mut self, params: &Params, intermediates: &[u8], action: char) {
        let first = param(params, 0, 1);
        let second = param(params, 1, 1);
        match action {
            'A' => self.cursor_y = self.cursor_y.saturating_sub(first),
            'B' => self.cursor_y = (self.cursor_y + first).min(self.rows - 1),
            'C' => self.cursor_x = (self.cursor_x + first).min(self.cols - 1),
            'D' => self.cursor_x = self.cursor_x.saturating_sub(first),
            'E' => {
                self.cursor_x = 0;
                self.cursor_y = (self.cursor_y + first).min(self.rows - 1);
            }
            'F' => {
                self.cursor_x = 0;
                self.cursor_y = self.cursor_y.saturating_sub(first);
            }
            'G' => self.cursor_x = (first - 1).min(self.cols - 1),
            'd' => self.cursor_y = (first - 1).min(self.rows - 1),
            'H' | 'f' => {
                self.cursor_y = (first - 1).min(self.rows - 1);
                self.cursor_x = (second - 1).min(self.cols - 1);
            }
            'J' => self.erase_display(param(params, 0, 0)),
            'K' => self.erase_line(param(params, 0, 0)),
            'L' => self.insert_lines(first),
            'M' => self.delete_lines(first),
            'P' => self.delete_chars(first),
            '@' => self.insert_chars(first),
            'S' => self.scroll_up(first),
            'T' => self.scroll_down(first),
            'X' => self.erase_chars(first),
            'm' => self.sgr(params),
            'h' => self.set_mode(params, intermediates, true),
            'l' => self.set_mode(params, intermediates, false),
            'r' => {
                let top = first.min(self.rows);
                let bottom = param(params, 1, self.rows).min(self.rows);
                if top < bottom {
                    self.scroll_top = top - 1;
                    self.scroll_bottom = bottom - 1;
                    self.cursor_x = 0;
                    self.cursor_y = 0;
                }
            }
            's' => self.save_cursor(),
            'u' => self.restore_cursor(),
            'I' => {
                let mut x = self.cursor_x;
                for _ in 0..first {
                    let next = ((x / 8) + 1) * 8;
                    x = next.min(self.cols - 1);
                    if x >= self.cols - 1 {
                        break;
                    }
                }
                self.cursor_x = x;
            }
            'Z' => {
                let mut x = self.cursor_x;
                for _ in 0..first {
                    x = if x.is_multiple_of(8) {
                        x.saturating_sub(8)
                    } else {
                        (x / 8) * 8
                    };
                }
                self.cursor_x = x;
            }
            'b' => {
                // REP: repeat the last printed character.
                let count = first.min(self.cols * self.rows);
                let ch = self.last_char;
                for _ in 0..count {
                    self.put_char(ch);
                }
            }
            'n' => match param(params, 0, 0) {
                6 => {
                    // DSR: report a 1-based cursor position.
                    let report = format!("\x1b[{};{}R", self.cursor_y + 1, self.cursor_x + 1);
                    self.output.extend_from_slice(report.as_bytes());
                }
                5 => self.output.extend_from_slice(b"\x1b[0n"),
                _ => {}
            },
            // DA: answer as a VT100 with advanced video option.
            'c' => self.output.extend_from_slice(b"\x1b[?1;2c"),
            // Tab clear, window ops and cursor style are safe to ignore.
            'g' | 't' | 'q' => {}
            _ => {}
        }
    }
}

impl Perform for Screen {
    fn print(&mut self, c: char) {
        self.last_char = c;
        self.put_char(c);
    }

    fn execute(&mut self, byte: u8) {
        self.view_offset = 0;
        match byte {
            b'\n' => self.linefeed(),
            b'\r' => self.cursor_x = 0,
            0x08 => self.cursor_x = self.cursor_x.saturating_sub(1),
            b'\t' => {
                let next = ((self.cursor_x / 8) + 1) * 8;
                self.cursor_x = next.min(self.cols - 1);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        self.csi(params, intermediates, action);
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, byte: u8) {
        match byte {
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.linefeed(),
            b'M' => self.reverse_index(),
            b'E' => {
                self.cursor_x = 0;
                self.linefeed();
            }
            b'c' => self.reset(),
            _ => {}
        }
    }
}

fn param(params: &Params, index: usize, default: usize) -> usize {
    params
        .iter()
        .nth(index)
        .and_then(|slice| slice.first())
        .map(|value| *value as usize)
        .filter(|value| *value > 0)
        .unwrap_or(default)
}
