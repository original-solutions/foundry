use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Cursor, Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    CharsetIndex, Color, CursorShape, CursorStyle, NamedColor, Processor, StandardCharset, Timeout,
};
use bytes::Bytes;
use foundry_holder::scrollback::MAX_LINES;
use foundry_proto::messages::TerminalSize;
use ring::digest::{SHA256, digest};
use tokio::sync::{Semaphore, watch};

const DRAWN_COLS: std::ops::RangeInclusive<u16> = 2..=500;
const DRAWN_ROWS: std::ops::RangeInclusive<u16> = 1..=300;
const CACHE_CAPACITY: usize = 32;
const CACHE_BYTES: usize = 8 << 20;

static REDRAWING: Semaphore = Semaphore::const_new(1);
static REDRAW_CACHE: OnceLock<RedrawCache> = OnceLock::new();

const DEFAULT_FG: Color = Color::Named(NamedColor::Foreground);
const DEFAULT_BG: Color = Color::Named(NamedColor::Background);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RedrawKey {
    len: usize,
    digest: [u8; 32],
    cols: u16,
    rows: u16,
}

impl RedrawKey {
    fn of(bytes: &[u8], size: TerminalSize) -> Self {
        let hash = digest(&SHA256, bytes);
        let mut out = [0u8; 32];
        out.copy_from_slice(hash.as_ref());
        Self {
            len: bytes.len(),
            digest: out,
            cols: size.cols,
            rows: size.rows,
        }
    }
}

#[derive(Clone)]
enum CachedRedraw {
    Smaller(Bytes),
    Original,
}

impl CachedRedraw {
    fn or(self, kept: Bytes) -> Bytes {
        match self {
            Self::Smaller(drawn) => drawn,
            Self::Original => kept,
        }
    }

    fn size(&self) -> usize {
        match self {
            Self::Smaller(drawn) => drawn.len(),
            Self::Original => 0,
        }
    }
}

struct CacheState {
    capacity: usize,
    budget: usize,
    held: usize,
    tick: u64,
    entries: HashMap<RedrawKey, (u64, CachedRedraw)>,
    in_flight: HashMap<RedrawKey, watch::Receiver<Option<CachedRedraw>>>,
}

impl CacheState {
    fn new(capacity: usize, budget: usize) -> Self {
        Self {
            capacity,
            budget,
            held: 0,
            tick: 0,
            entries: HashMap::new(),
            in_flight: HashMap::new(),
        }
    }

    fn get(&mut self, key: &RedrawKey) -> Option<CachedRedraw> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let entry = self.entries.get_mut(key)?;
        entry.0 = tick;
        Some(entry.1.clone())
    }

    fn insert(&mut self, key: RedrawKey, value: CachedRedraw) {
        if self.capacity == 0 || value.size() > self.budget {
            return;
        }
        self.tick = self.tick.wrapping_add(1);
        self.held += value.size();
        if let Some((_, old)) = self.entries.insert(key, (self.tick, value)) {
            self.held -= old.size();
        }
        while self.entries.len() > self.capacity || self.held > self.budget {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (t, _))| *t)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some((_, gone)) = self.entries.remove(&oldest) {
                self.held -= gone.size();
            }
        }
    }
}

struct RedrawCache {
    state: Arc<Mutex<CacheState>>,
}

impl RedrawCache {
    fn new(capacity: usize, budget: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(CacheState::new(capacity, budget))),
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .len()
    }

    async fn redrawn_by(
        &self,
        bytes: Bytes,
        size: Option<TerminalSize>,
        draw: impl FnOnce(&[u8], TerminalSize) -> Vec<u8> + Send + 'static,
    ) -> Bytes {
        let Some(size) = size.filter(|size| drawable(*size)) else {
            return bytes;
        };
        let kept = bytes.clone();
        let Ok(key) = tokio::task::spawn_blocking(move || RedrawKey::of(&kept, size)).await else {
            return bytes;
        };
        loop {
            let leading = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(hit) = state.get(&key) {
                    return hit.or(bytes);
                }
                match state.in_flight.get(&key) {
                    Some(waiting) => Err(waiting.clone()),
                    None => {
                        let (tx, rx) = watch::channel(None);
                        state.in_flight.insert(key, rx);
                        Ok(Leading {
                            state: self.state.clone(),
                            key,
                            tx,
                            done: false,
                        })
                    }
                }
            };
            match leading {
                Ok(leading) => return leading.draw(bytes, size, draw).await,
                Err(mut waiting) => {
                    let answer = waiting
                        .wait_for(Option::is_some)
                        .await
                        .map(|done| done.clone());
                    if let Ok(Some(done)) = answer {
                        return done.or(bytes);
                    }
                }
            }
        }
    }
}

struct Leading {
    state: Arc<Mutex<CacheState>>,
    key: RedrawKey,
    tx: watch::Sender<Option<CachedRedraw>>,
    done: bool,
}

impl Leading {
    async fn draw(
        mut self,
        bytes: Bytes,
        size: TerminalSize,
        draw: impl FnOnce(&[u8], TerminalSize) -> Vec<u8> + Send + 'static,
    ) -> Bytes {
        let Ok(turn) = REDRAWING.acquire().await else {
            return bytes;
        };
        let kept = bytes.clone();
        let drawn = tokio::spawn(async move {
            let input = kept.len();
            let drawing = tokio::task::spawn_blocking(move || {
                let _turn = turn;
                draw(&kept, size)
            });
            let (result, cacheable) = match drawing.await {
                Ok(mut drawn) if drawn.len() < input => {
                    drawn.shrink_to_fit();
                    (CachedRedraw::Smaller(Bytes::from(drawn)), true)
                }
                Ok(_) => (CachedRedraw::Original, true),
                Err(error) => {
                    tracing::warn!("terminals: a screen was not redrawn: {error}");
                    (CachedRedraw::Original, false)
                }
            };
            self.done = true;
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.in_flight.remove(&self.key);
                if cacheable {
                    state.insert(self.key, result.clone());
                }
            }
            let _ = self.tx.send(Some(result.clone()));
            result
        });
        match drawn.await {
            Ok(result) => result.or(bytes),
            Err(_) => bytes,
        }
    }
}

impl Drop for Leading {
    fn drop(&mut self) {
        if !self.done {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .in_flight
                .remove(&self.key);
        }
    }
}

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
    REDRAW_CACHE
        .get_or_init(|| RedrawCache::new(CACHE_CAPACITY, CACHE_BYTES))
        .redrawn_by(bytes, size, redraw)
        .await
}

#[cfg(test)]
async fn redrawn_by(
    bytes: Bytes,
    size: Option<TerminalSize>,
    draw: impl FnOnce(&[u8], TerminalSize) -> Vec<u8> + Send + 'static,
) -> Bytes {
    RedrawCache::new(CACHE_CAPACITY, CACHE_BYTES)
        .redrawn_by(bytes, size, draw)
        .await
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
        let mut pen = Pen::new();
        pen.grid(term.grid());
        pen.out
    });
    parser.advance(&mut term, b"\x1b[?6h");
    let top = term.grid().cursor.point.line.0;
    parser.advance(&mut term, b"\x1b[9999;1H");
    let bottom = term.grid().cursor.point.line.0;

    let mut pen = Pen::new();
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
        pen.reset_style();
        pen.out.push_str("\x1b[?1049h\x1b[H");
        pen.out.push_str(&alternate);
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

struct Pen {
    out: String,
    flags: Flags,
    fg: Color,
    bg: Color,
    ul: Option<Color>,
    link: Option<Hyperlink>,
}

const STYLED_FLAGS: Flags = Flags::all()
    .difference(Flags::WRAPLINE)
    .difference(Flags::WIDE_CHAR)
    .difference(Flags::WIDE_CHAR_SPACER)
    .difference(Flags::LEADING_WIDE_CHAR_SPACER);

const SGR_FLAGS: [(Flags, &str); 11] = [
    (Flags::BOLD, ";1"),
    (Flags::DIM, ";2"),
    (Flags::ITALIC, ";3"),
    (Flags::UNDERLINE, ";4"),
    (Flags::DOUBLE_UNDERLINE, ";4:2"),
    (Flags::UNDERCURL, ";4:3"),
    (Flags::DOTTED_UNDERLINE, ";4:4"),
    (Flags::DASHED_UNDERLINE, ";4:5"),
    (Flags::INVERSE, ";7"),
    (Flags::HIDDEN, ";8"),
    (Flags::STRIKEOUT, ";9"),
];

impl Pen {
    fn new() -> Self {
        Self {
            out: String::with_capacity(4096),
            flags: Flags::empty(),
            fg: DEFAULT_FG,
            bg: DEFAULT_BG,
            ul: None,
            link: None,
        }
    }

    fn push(&mut self, what: std::fmt::Arguments<'_>) {
        let _ = self.out.write_fmt(what);
    }

    fn push_usize(&mut self, mut n: usize) {
        let mut buf = [0u8; 20];
        let mut i = buf.len();
        loop {
            i -= 1;
            buf[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        let s = std::str::from_utf8(&buf[i..]).expect("ascii digits");
        self.out.push_str(s);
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
        let cols = grid.columns();
        let last = Column(cols - 1);
        let (first, end) = (grid.topmost_line().0, grid.bottommost_line().0);
        let mut wrapped = false;
        for line in first..=end {
            let row = &grid[Line(line)];
            let wraps = line < end
                && row[last].flags.contains(Flags::WRAPLINE)
                && !row[last].flags.contains(Flags::WIDE_CHAR_SPACER);
            let used = if wraps {
                cols
            } else {
                (0..cols)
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
                    self.out.push_str("\x1b[");
                    self.push_usize(next + 1);
                    self.out.push('G');
                }
            }
            if !wraps && line < end {
                self.reset_style();
                self.out.push_str("\r\n");
            }
            wrapped = wraps;
        }
        self.reset_style();
    }

    fn cell(&mut self, cell: &Cell) {
        self.style(cell);
        self.out.push(if cell.c == '\t' { ' ' } else { cell.c });
        if cell.extra.is_some() {
            self.out.extend(cell.zerowidth().into_iter().flatten());
        }
    }

    fn reset_style(&mut self) {
        if !self.flags.is_empty()
            || self.fg != DEFAULT_FG
            || self.bg != DEFAULT_BG
            || self.ul.is_some()
        {
            self.out.push_str("\x1b[0m");
            self.flags = Flags::empty();
            self.fg = DEFAULT_FG;
            self.bg = DEFAULT_BG;
            self.ul = None;
        }
        if self.link.is_some() {
            self.out.push_str("\x1b]8;;\x1b\\");
            self.link = None;
        }
    }

    fn style(&mut self, cell: &Cell) {
        let flags = cell.flags & STYLED_FLAGS;
        let ul = if cell.extra.is_some() {
            cell.underline_color()
        } else {
            None
        };
        if flags != self.flags || cell.fg != self.fg || cell.bg != self.bg || ul != self.ul {
            self.out.push_str("\x1b[0");
            if !flags.is_empty() {
                for (flag, code) in SGR_FLAGS {
                    if flags.contains(flag) {
                        self.out.push_str(code);
                    }
                }
            }
            self.colour(cell.fg, 30);
            self.colour(cell.bg, 40);
            if let Some(colour) = ul {
                self.colour(colour, 50);
            }
            self.out.push('m');
            self.flags = flags;
            self.fg = cell.fg;
            self.bg = cell.bg;
            self.ul = ul;
        }
        if cell.extra.is_some() || self.link.is_some() {
            let link = cell.hyperlink();
            if link != self.link {
                match &link {
                    Some(link) => {
                        self.out.push_str("\x1b]8;id=");
                        self.out.push_str(link.id());
                        self.out.push(';');
                        self.out.push_str(link.uri());
                        self.out.push_str("\x1b\\");
                    }
                    None => self.out.push_str("\x1b]8;;\x1b\\"),
                }
                self.link = link;
            }
        }
    }

    fn colour(&mut self, colour: Color, base: u16) {
        match colour {
            Color::Spec(c) => {
                self.out.push(';');
                self.push_usize(usize::from(base + 8));
                self.out.push_str(";2;");
                self.push_usize(usize::from(u16::from(c.r)));
                self.out.push(';');
                self.push_usize(usize::from(u16::from(c.g)));
                self.out.push(';');
                self.push_usize(usize::from(u16::from(c.b)));
            }
            Color::Indexed(n) => {
                self.out.push(';');
                self.push_usize(usize::from(base + 8));
                self.out.push_str(";5;");
                self.push_usize(usize::from(u16::from(n)));
            }
            Color::Named(named) => match named as u16 {
                n @ 0..8 => {
                    self.out.push(';');
                    self.push_usize(usize::from(base + n));
                }
                n @ 8..16 => {
                    self.out.push(';');
                    self.push_usize(usize::from(base + 60 + n - 8));
                }
                _ => {}
            },
        }
    }
}

fn blank(cell: &Cell) -> bool {
    let shows = Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT | Flags::WIDE_CHAR_SPACER;
    matches!(cell.c, ' ' | '\t')
        && cell.bg == DEFAULT_BG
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
