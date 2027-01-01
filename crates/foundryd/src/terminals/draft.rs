const PASTE: &[u8] = b"\x1b[200~";
const PASTED: &[u8] = b"\x1b[201~";
const LEAVES_THE_BOX: &[u8] = &[
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x08, 0x0b, 0x0c, 0x0f, 0x14, 0x15, 0x17, 0x7f,
];
const ANSWERS: &[u8] = b"123456789yna";
const PAD_KEY: u8 = 0x7e;
const BEGINS_A_CONVERSATION: &[&[u8]] = &[b"/clear", b"/reset", b"/new", b"/resume", b"/continue"];
const LONGEST_NAME: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Held {
    #[default]
    Clear,
    Unseen,
    Typed,
    Sent,
    SentThenTyped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    BeforeThis,
    Prompt,
    Command,
    NewConversation,
    Unknown,
}

#[derive(Debug, Default)]
pub(super) struct Draft {
    held: Held,
    line: Option<Line>,
    command: Vec<u8>,
    waiting: Vec<Line>,
    pasting: bool,
    escaped: bool,
    asked: Option<Held>,
    resting: Option<usize>,
    rests: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Text,
    Backslash,
    Move,
    Pick,
    Answer,
    Enter,
    Esc,
}

impl Draft {
    pub(super) fn unknown() -> Self {
        Self {
            held: Held::Unseen,
            ..Self::default()
        }
    }

    pub(super) fn held(&self) -> Held {
        self.held
    }

    pub(super) fn is_clear(&self) -> bool {
        self.held == Held::Clear && self.waiting.is_empty()
    }

    pub(super) fn asking(&mut self) {
        self.asked = Some(self.held);
    }

    pub(super) fn answered(&mut self) {
        self.asked = None;
    }

    pub(super) fn prompted(&mut self) {
        self.pasting = false;
        self.asked = None;
        self.resting = None;
        let taken = self
            .waiting
            .iter()
            .position(|line| matches!(line, Line::Prompt | Line::Unknown));
        match taken {
            Some(at) => drop(self.waiting.drain(..=at)),
            None if matches!(
                self.waiting.first(),
                Some(Line::Command | Line::NewConversation)
            ) =>
            {
                self.waiting.remove(0);
            }
            None => {}
        }
        self.release();
    }

    pub(super) fn handled(&mut self) {
        let at = |kind| self.waiting.iter().position(|line| *line == kind);
        let began = at(Line::NewConversation)
            .or_else(|| at(Line::Command))
            .or_else(|| at(Line::Unknown));
        if let Some(at) = began {
            let chosen = self.waiting[at + 1..]
                .iter()
                .take_while(|line| **line == Line::Unknown)
                .count();
            self.waiting.drain(..=at + chosen);
            self.resting = self
                .resting
                .map(|lines| lines.saturating_sub(at + chosen + 1));
        }
        self.release();
    }

    fn release(&mut self) {
        if self.waiting.iter().any(|line| *line != Line::Prompt) {
            return;
        }
        self.held = match self.held {
            Held::Sent => Held::Clear,
            Held::SentThenTyped => Held::Typed,
            held => held,
        };
    }

    pub(super) fn settled(&mut self) -> Option<u64> {
        if self.waiting.is_empty() {
            return None;
        }
        self.rests += 1;
        self.resting = Some(self.waiting.len());
        Some(self.rests)
    }

    pub(super) fn roused(&mut self) {
        self.resting = None;
    }

    pub(super) fn rested(&mut self, rest: u64) {
        if self.rests != rest {
            return;
        }
        let Some(lines) = self.resting.take() else {
            return;
        };
        let ahead = self
            .waiting
            .iter()
            .position(|line| !matches!(line, Line::BeforeThis | Line::Prompt));
        let leftover = match (ahead, self.held) {
            (Some(ahead), _) => ahead.min(lines),
            (None, Held::Clear | Held::Typed) => lines,
            (None, _) => return,
        };
        let mut at = 0;
        self.waiting.retain(|line| {
            at += 1;
            at > leftover || *line != Line::Prompt
        });
    }

    pub(super) fn sent(&mut self) {
        self.enter(Line::Prompt);
    }

    fn follow_what_came_before(&mut self) {
        if self.held == Held::Unseen {
            self.waiting.push(Line::BeforeThis);
        }
    }

    fn enter(&mut self, line: Line) {
        self.follow_what_came_before();
        let name = self.command.split(u8::is_ascii_whitespace).next();
        let begins = name.is_some_and(|name| BEGINS_A_CONVERSATION.contains(&name));
        self.waiting.push(match line {
            Line::Command if begins => Line::NewConversation,
            line => line,
        });
        self.forget_line();
        self.held = Held::Sent;
    }

    fn forget_line(&mut self) {
        self.line = None;
        self.command.clear();
    }

    pub(super) fn typed(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        while !rest.is_empty() {
            if self.pasting {
                match find(rest, PASTED) {
                    Some(at) => {
                        self.pasted(&rest[..at]);
                        self.pasting = false;
                        rest = &rest[at + PASTED.len()..];
                    }
                    None => {
                        self.pasted(rest);
                        return;
                    }
                }
                continue;
            }
            if let Some(pasted) = rest.strip_prefix(PASTE) {
                (self.pasting, self.escaped) = (true, false);
                rest = pasted;
                continue;
            }
            let (key, length) = read(rest, bytes.len() == 1);
            self.press(key, rest[0]);
            rest = &rest[length..];
        }
    }

    fn pasted(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.text(*byte);
        }
    }

    fn press(&mut self, key: Key, byte: u8) {
        let escaped = std::mem::take(&mut self.escaped);
        if let Some(before) = self.asked {
            match key {
                Key::Enter if !escaped => {
                    if matches!(before, Held::Clear | Held::Sent) {
                        self.forget_line();
                    }
                    self.held = before;
                    self.asked = None;
                    return;
                }
                Key::Esc => {
                    self.asked = None;
                    return;
                }
                Key::Answer if self.held == before => {
                    self.asked = None;
                    return;
                }
                Key::Pick if self.held == before => return,
                _ => {}
            }
        }
        match key {
            Key::Move | Key::Esc => {}
            Key::Text | Key::Pick | Key::Answer => self.text(byte),
            Key::Backslash => {
                self.text(byte);
                self.escaped = true;
            }
            Key::Enter if escaped => self.text(byte),
            Key::Enter => {
                if !matches!(self.held, Held::Clear | Held::Sent) {
                    self.enter(self.line.unwrap_or(Line::Unknown));
                }
            }
        }
    }

    fn text(&mut self, byte: u8) {
        self.line = match (self.line, byte) {
            (line, b' ' | b'\n' | b'\r') => line,
            (None, b'/') | (Some(Line::Command), _) => Some(Line::Command),
            (Some(Line::Unknown), _) | (_, b'/' | 0..=0x1f) => Some(Line::Unknown),
            _ => Some(Line::Prompt),
        };
        if self.line == Some(Line::Command) && self.command.len() < LONGEST_NAME {
            self.command.push(byte);
        }
        self.follow_what_came_before();
        self.held = match self.held {
            Held::Clear | Held::Unseen | Held::Typed => Held::Typed,
            Held::Sent | Held::SentThenTyped => Held::SentThenTyped,
        };
    }
}

fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|part| part == wanted)
}

fn read(bytes: &[u8], alone: bool) -> (Key, usize) {
    match bytes[0] {
        0x1b => escape(bytes),
        b'\r' => (Key::Enter, 1),
        b'\t' | b' ' => (Key::Pick, 1),
        b'\\' => (Key::Backslash, 1),
        byte if LEAVES_THE_BOX.contains(&byte) => (Key::Move, 1),
        byte if alone && ANSWERS.contains(&byte) => (Key::Answer, 1),
        _ => (Key::Text, 1),
    }
}

fn escape(bytes: &[u8]) -> (Key, usize) {
    match bytes.get(1) {
        None | Some(0x1b) => (Key::Esc, 1),
        Some(b'[') => control(bytes),
        Some(b'O') => match bytes.get(2) {
            Some(b'A' | b'B') => (Key::Pick, 3),
            Some(b'C' | b'D' | b'F' | b'H') => (Key::Move, 3),
            Some(b'M') => (Key::Enter, 3),
            Some(_) => (Key::Text, 3),
            None => (Key::Text, 2),
        },
        Some(b']' | b'P' | b'_' | b'^') => {
            let bell = find(bytes, b"\x07").map(|at| at + 1);
            let closed = find(&bytes[1..], b"\x1b\\").map(|at| at + 3);
            let end = bell.into_iter().chain(closed).min().unwrap_or(bytes.len());
            (Key::Move, end)
        }
        Some(0x7f | b'b' | b'f') => (Key::Move, 2),
        Some(_) => (Key::Text, 2),
    }
}

fn control(bytes: &[u8]) -> (Key, usize) {
    let body = &bytes[2..];
    let Some(at) = body.iter().position(|byte| (0x40..=0x7e).contains(byte)) else {
        return (Key::Text, bytes.len());
    };
    let (parameters, length) = (&body[..at], at + 3);
    let key = match body[at] {
        b'M' if parameters.is_empty() => return (Key::Move, (length + 3).min(bytes.len())),
        b'A' | b'B' => Key::Pick,
        b'C' | b'D' | b'F' | b'H' | b'I' | b'M' | b'O' | b'R' | b'Z' | b'c' | b'm' | b'n'
        | b't' | b'y' => Key::Move,
        b'u' if parameters.starts_with(b"?") => Key::Move,
        b'u' if matches!(parameters, b"13" | b"13;1") => Key::Enter,
        PAD_KEY
            if matches!(
                parameters.split(|byte| *byte == b';').next(),
                Some(b"1" | b"3" | b"4" | b"5" | b"6" | b"7" | b"8")
            ) =>
        {
            Key::Move
        }
        _ => Key::Text,
    };
    (key, length)
}

#[cfg(test)]
#[path = "draft_tests.rs"]
mod tests;
