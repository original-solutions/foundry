#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Comment,
    Str,
    Char,
    Word,
}

pub struct Span {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

pub fn lex(source: &str) -> Vec<Span> {
    let bytes = source.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let kind = match (at(i), at(i + 1)) {
            (b'/', b'/') => {
                i = source[i..].find('\n').map_or(bytes.len(), |n| i + n);
                Kind::Comment
            }
            (b'/', b'*') => {
                let mut depth = 0;
                while i < bytes.len() {
                    match (at(i), at(i + 1)) {
                        (b'/', b'*') => {
                            depth += 1;
                            i += 2;
                        }
                        (b'*', b'/') => {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => i += 1,
                    }
                }
                Kind::Comment
            }
            (b'"', _) => {
                i = skip_string(bytes, i + 1);
                Kind::Str
            }
            (b'\'', _) => {
                i = skip_char_or_lifetime(source, i);
                if i == start + 1 {
                    continue;
                }
                Kind::Char
            }
            (c, _) if c == b'_' || c.is_ascii_alphabetic() => {
                while at(i) == b'_' || at(i).is_ascii_alphanumeric() {
                    i += 1;
                }
                let word = i;
                if matches!(&source[start..i], "r" | "br" | "cr") {
                    i = skip_raw_string(bytes, i);
                }
                if i == word { Kind::Word } else { Kind::Str }
            }
            _ => {
                i += 1;
                continue;
            }
        };
        spans.push(Span {
            kind,
            start,
            end: i.min(bytes.len()),
        });
    }
    spans
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_raw_string(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while bytes.get(i) == Some(&b'#') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return start;
    }
    let hashes = i - start;
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' && bytes[i + 1..].iter().take_while(|&&b| b == b'#').count() >= hashes {
            return i + 1 + hashes;
        }
        i += 1;
    }
    i
}

fn skip_char_or_lifetime(source: &str, i: usize) -> usize {
    let rest = &source[i + 1..];
    if let Some(escaped) = rest.strip_prefix('\\') {
        let after = escaped.get(1..).unwrap_or("");
        return i + 3 + after.find('\'').map_or(after.len(), |n| n + 1);
    }
    match rest.chars().next() {
        Some(c) if rest[c.len_utf8()..].starts_with('\'') => i + 1 + c.len_utf8() + 1,
        _ => i + 1,
    }
}
