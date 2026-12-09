use std::fmt::Write as _;
use std::time::Duration;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Cursor, Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    CharsetIndex, Color, CursorShape, CursorStyle, Processor, StandardCharset, Timeout,
};
use bytes::Bytes;
use foundry_holder::scrollback::MAX_LINES;
use foundry_proto::messages::TerminalSize;
use tokio::sync::Semaphore;

const DRAWN_COLS: std::ops::RangeInclusive<u16> = 2..=500;
const DRAWN_ROWS: std::ops::RangeInclusive<u16> = 1..=300;

static REDRAWING: Semaphore = Semaphore::const_new(1);

struct Screen(TerminalSize);

impl Dimensions for Screen {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.0.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.0.cols)
    }
}

#[derive(Default)]
struct NeverHeld;

impl Timeout for NeverHeld {
    fn set_timeout(&mut self, _: Duration) {}

    fn clear_timeout(&mut self) {}

    fn pending_timeout(&self) -> bool {
        false
    }
}

const UNSTYLED: CursorStyle = CursorStyle {
    shape: CursorShape::HollowBlock,
    blinking: false,
};

const PRIVATE_MODES: [(TermMode, u16); 8] = [
    (TermMode::APP_CURSOR, 1),
    (TermMode::MOUSE_REPORT_CLICK, 1000),
    (TermMode::MOUSE_DRAG, 1002),
    (TermMode::MOUSE_MOTION, 1003),
    (TermMode::FOCUS_IN_OUT, 1004),
    (TermMode::UTF8_MOUSE, 1005),
    (TermMode::SGR_MOUSE, 1006),
    (TermMode::BRACKETED_PASTE, 2004),
];

pub async fn redrawn(bytes: Bytes, size: Option<TerminalSize>) -> Bytes {
    redrawn_by(bytes, size, redraw).await
}

async fn redrawn_by(
    bytes: Bytes,
    size: Option<TerminalSize>,
    draw: impl FnOnce(&[u8], TerminalSize) -> Vec<u8> + Send + 'static,
) -> Bytes {
    let Some(size) = size.filter(|size| drawable(*size)) else {
        return bytes;
    };
    let Ok(turn) = REDRAWING.acquire().await else {
        return bytes;
    };
    let kept = bytes.clone();
    let drawing = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        draw(&kept, size)
    });
    match drawing.await {
        Ok(drawn) if drawn.len() < bytes.len() => Bytes::from(drawn),
        Ok(_) => bytes,
        Err(error) => {
            tracing::warn!("terminals: a screen was not redrawn: {error}");
            bytes
        }
    }
}

fn drawable(size: TerminalSize) -> bool {
    DRAWN_COLS.contains(&size.cols) && DRAWN_ROWS.contains(&size.rows)
}

fn config() -> Config {
    Config {
        scrolling_history: MAX_LINES,
        default_cursor_style: UNSTYLED,
        ..Config::default()
    }
}

pub fn redraw(bytes: &[u8], size: TerminalSize) -> Vec<u8> {
    let (whole, unfinished) = bytes.split_at(bytes.len() - unfinished(bytes));
    let mut term = Term::new(config(), &Screen(size), VoidListener);
    let mut parser = Processor::<NeverHeld>::new();
    parser.advance(&mut term, whole);

    let mode = *term.mode();
    let cursor = term.grid().cursor.clone();
    let saved = term.grid().saved_cursor.clone();
    let style = term.cursor_style();
    let last = cursor_cell(term.grid(), &cursor);
    let alternate = mode.contains(TermMode::ALT_SCREEN).then(|| {
        let mut pen = Pen::default();
        pen.grid(term.grid());
        pen.out
    });
    parser.advance(&mut term, b"\x1b[?6h");
    let top = term.grid().cursor.point.line.0;
    parser.advance(&mut term, b"\x1b[9999;1H");
    let bottom = term.grid().cursor.point.line.0;

    let mut pen = Pen::default();
    for index in 0..256 {
        if let Some(c) = term.colors()[index] {
            pen.push(format_args!(
                "\x1b]4;{index};rgb:{:02x}/{:02x}/{:02x}\x1b\\",
                c.r, c.g, c.b
            ));
        }
    }
    for (index, osc) in [(256, 10), (257, 11), (258, 12)] {
        if let Some(c) = term.colors()[index] {
            pen.push(format_args!(
                "\x1b]{osc};rgb:{:02x}/{:02x}/{:02x}\x1b\\",
                c.r, c.g, c.b
            ));
        }
    }
    if let Some(alternate) = alternate {
        term.swap_alt();
        pen.grid(term.grid());
        let under = term.grid().cursor.clone();
        pen.place(&under, 0);
        pen.style(&Cell::default());
        pen.push(format_args!("\x1b[?1049h\x1b[H{alternate}"));
    } else {
        pen.grid(term.grid());
    }
    if (top, bottom) != (0, i32::from(size.rows) - 1) {
        pen.push(format_args!("\x1b[{};{}r", top + 1, bottom + 1));
    }
    pen.place(&saved, 0);
    pen.out.push_str("\x1b7");
    for (flag, number) in PRIVATE_MODES {
        if mode.contains(flag) {
            pen.push(format_args!("\x1b[?{number}h"));
        }
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        pen.out.push_str("\x1b=");
    }
    if mode.contains(TermMode::LINE_FEED_NEW_LINE) {
        pen.out.push_str("\x1b[20h");
    }
    let origin = if mode.contains(TermMode::ORIGIN) {
        pen.out.push_str("\x1b[?6h");
        top
    } else {
        0
    };
    if let Some((cell, column)) = last {
        pen.push(format_args!(
            "\x1b[{};{}H",
            cursor.point.line.0 - origin + 1,
            column + 1
        ));
        pen.cell(&cell);
        pen.style(&cursor.template);
    } else {
        pen.place(&cursor, origin);
    }
    if !mode.contains(TermMode::LINE_WRAP) {
        pen.out.push_str("\x1b[?7l");
    }
    if mode.contains(TermMode::INSERT) {
        pen.out.push_str("\x1b[4h");
    }
    for (index, designator) in [
        (CharsetIndex::G0, '('),
        (CharsetIndex::G1, ')'),
        (CharsetIndex::G2, '*'),
        (CharsetIndex::G3, '+'),
    ] {
        if cursor.charsets[index] == StandardCharset::SpecialCharacterAndLineDrawing {
            pen.push(format_args!("\x1b{designator}0"));
        }
    }
    if style != UNSTYLED {
        let shape = match style.shape {
            CursorShape::Underline => 4,
            CursorShape::Beam => 6,
            _ => 2,
        };
        pen.push(format_args!("\x1b[{} q", shape - u8::from(style.blinking)));
    }
    if !mode.contains(TermMode::SHOW_CURSOR) {
        pen.out.push_str("\x1b[?25l");
    }
    if shifted_out(&mut term, &mut parser) {
        pen.out.push('\x0e');
    }
    let mut out = pen.out.into_bytes();
    out.extend_from_slice(unfinished);
    out
}

fn shifted_out(term: &mut Term<VoidListener>, parser: &mut Processor<NeverHeld>) -> bool {
    parser.advance(term, b"\x1b(B\x1b)0\x1b[1;1H");
    let at = term.grid().cursor.point;
    parser.advance(term, b"q");
    term.grid()[at].c != 'q'
}

fn cursor_cell(grid: &Grid<Cell>, cursor: &Cursor<Cell>) -> Option<(Cell, usize)> {
    if !cursor.input_needs_wrap {
        return None;
    }
    let mut column = cursor.point.column;
    if grid[cursor.point.line][column]
        .flags
        .contains(Flags::WIDE_CHAR_SPACER)
    {
        column -= 1;
    }
    Some((grid[cursor.point.line][column].clone(), column.0))
}

#[derive(Default)]
struct Pen {
    out: String,
    now: Cell,
}

impl Pen {
    fn push(&mut self, what: std::fmt::Arguments<'_>) {
        let _ = self.out.write_fmt(what);
    }

    fn place(&mut self, cursor: &Cursor<Cell>, origin: i32) {
        self.push(format_args!(
            "\x1b[{};{}H",
            cursor.point.line.0 - origin + 1,
            cursor.point.column.0 + 1
        ));
        self.style(&cursor.template);
    }

    fn grid(&mut self, grid: &Grid<Cell>) {
        let last = Column(grid.columns() - 1);
        let (first, end) = (grid.topmost_line().0, grid.bottommost_line().0);
        let mut wrapped = false;
        for line in first..=end {
            let row = &grid[Line(line)];
            let wraps = line < end
                && row[last].flags.contains(Flags::WRAPLINE)
                && !row[last].flags.contains(Flags::WIDE_CHAR_SPACER);
            let used = if wraps {
                grid.columns()
            } else {
                (0..grid.columns())
                    .rfind(|column| !blank(&row[Column(*column)]))
                    .map_or(usize::from(wrapped), |column| column + 1)
            };
            for column in 0..used {
                let cell = &row[Column(column)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                self.cell(cell);
                let wide = cell.flags.contains(Flags::WIDE_CHAR);
                let next = column + 1 + usize::from(wide);
                if (wide || cell.zerowidth().is_some()) && next < used {
                    self.push(format_args!("\x1b[{}G", next + 1));
                }
            }
            if !wraps && line < end {
                self.style(&Cell::default());
                self.out.push_str("\r\n");
            }
            wrapped = wraps;
        }
        self.style(&Cell::default());
    }

    fn cell(&mut self, cell: &Cell) {
        self.style(cell);
        self.out.push(if cell.c == '\t' { ' ' } else { cell.c });
        self.out.extend(cell.zerowidth().into_iter().flatten());
    }

    fn style(&mut self, cell: &Cell) {
        let styled = Flags::all()
            - Flags::WRAPLINE
            - Flags::WIDE_CHAR
            - Flags::WIDE_CHAR_SPACER
            - Flags::LEADING_WIDE_CHAR_SPACER;
        let flags = cell.flags & styled;
        if (flags, cell.fg, cell.bg, cell.underline_color())
            != (
                self.now.flags & styled,
                self.now.fg,
                self.now.bg,
                self.now.underline_color(),
            )
        {
            self.out.push_str("\x1b[0");
            for (flag, code) in [
                (Flags::BOLD, "1"),
                (Flags::DIM, "2"),
                (Flags::ITALIC, "3"),
                (Flags::UNDERLINE, "4"),
                (Flags::DOUBLE_UNDERLINE, "4:2"),
                (Flags::UNDERCURL, "4:3"),
                (Flags::DOTTED_UNDERLINE, "4:4"),
                (Flags::DASHED_UNDERLINE, "4:5"),
                (Flags::INVERSE, "7"),
                (Flags::HIDDEN, "8"),
                (Flags::STRIKEOUT, "9"),
            ] {
                if flags.contains(flag) {
                    self.push(format_args!(";{code}"));
                }
            }
            self.colour(cell.fg, 30);
            self.colour(cell.bg, 40);
            if let Some(colour) = cell.underline_color() {
                self.colour(colour, 50);
            }
            self.out.push('m');
        }
        let link = cell.hyperlink();
        if link != self.now.hyperlink() {
            match &link {
                Some(link) => {
                    self.push(format_args!("\x1b]8;id={};{}\x1b\\", link.id(), link.uri()))
                }
                None => self.out.push_str("\x1b]8;;\x1b\\"),
            }
        }
        self.now = cell.clone();
    }

    fn colour(&mut self, colour: Color, base: u16) {
        match colour {
            Color::Spec(c) => self.push(format_args!(";{};2;{};{};{}", base + 8, c.r, c.g, c.b)),
            Color::Indexed(n) => self.push(format_args!(";{};5;{n}", base + 8)),
            Color::Named(named) => match named as u16 {
                n @ 0..8 => self.push(format_args!(";{}", base + n)),
                n @ 8..16 => self.push(format_args!(";{}", base + 60 + n - 8)),
                _ => {}
            },
        }
    }
}

fn blank(cell: &Cell) -> bool {
    let shows = Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::WIDE_CHAR_SPACER;
    matches!(cell.c, ' ' | '\t')
        && cell.bg == Cell::default().bg
        && !cell.flags.intersects(shows)
        && cell.extra.is_none()
}

fn unfinished(bytes: &[u8]) -> usize {
    let Some(at) = bytes.iter().rposition(|b| *b == 0x1b) else {
        return cut_char(bytes);
    };
    let sequence = &bytes[at..];
    if sequence.len() == 1 {
        let before = &bytes[..at];
        let open = before
            .iter()
            .rposition(|b| *b == 0x1b)
            .filter(|start| open_string(&before[*start..]));
        return bytes.len() - open.unwrap_or(at);
    }
    let open = match sequence[1] {
        b'[' => !sequence[2..].iter().any(|b| (0x40..=0x7e).contains(b)),
        b' '..=b'/' => sequence[1..].iter().all(|b| (b' '..=b'/').contains(b)),
        _ => open_string(sequence),
    };
    if open {
        sequence.len()
    } else {
        cut_char(sequence)
    }
}

fn open_string(sequence: &[u8]) -> bool {
    match sequence.get(1) {
        Some(b']') => !sequence.contains(&0x07),
        Some(b'P' | b'X' | b'^' | b'_') => true,
        _ => false,
    }
}

fn cut_char(bytes: &[u8]) -> usize {
    let tail = &bytes[bytes.len().saturating_sub(3)..];
    for (back, byte) in tail.iter().rev().enumerate() {
        let length = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            0x80..=0xbf => continue,
            _ => return 0,
        };
        return if back + 1 < length { back + 1 } else { 0 };
    }
    0
}

#[cfg(test)]
mod tests;
