pub(crate) fn tail_bytes(text: &str, max: usize) -> &str {
    &text[text.ceil_char_boundary(text.len().saturating_sub(max))..]
}

pub(crate) const STDERR_TAIL: usize = 1024;

pub fn stderr_tail(text: &str) -> String {
    let said = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    tail_bytes(&said, STDERR_TAIL).to_owned()
}

pub(crate) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut state = Escape::None;
    for c in text.chars() {
        state = match (state, c) {
            (Escape::Esc, '[') => Escape::Csi,
            (Escape::Esc, ']' | 'P' | 'X' | '^' | '_') => Escape::Str,
            (Escape::Esc | Escape::EscIntermediate, ' '..='/') => Escape::EscIntermediate,
            (Escape::Esc | Escape::EscIntermediate, '0'..='~') => Escape::None,
            (Escape::Csi, ' '..='?') => Escape::Csi,
            (Escape::Csi, '@'..='~') => Escape::None,
            (Escape::Str, '\u{7}' | '\u{9c}') => Escape::None,
            (Escape::Str, c) if c != '\n' && c != '\u{1b}' => Escape::Str,
            (_, '\u{1b}') => Escape::Esc,
            (_, '\u{9b}') => Escape::Csi,
            (_, '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}') => Escape::Str,
            (_, c) if c.is_control() && c != '\t' && c != '\n' => Escape::None,
            (_, c) => {
                out.push(c);
                Escape::None
            }
        };
    }
    out
}

#[derive(Clone, Copy)]
enum Escape {
    None,
    Esc,
    EscIntermediate,
    Csi,
    Str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tail_in_bytes_never_splits_a_character() {
        assert_eq!(tail_bytes("éa", 2), "a");
        assert_eq!(tail_bytes("éa", 3), "éa");
        assert_eq!(tail_bytes("€", 2), "");
        assert_eq!(tail_bytes("short", 1024), "short");
        assert_eq!(tail_bytes("", 0), "");
    }
}
