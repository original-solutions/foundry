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
