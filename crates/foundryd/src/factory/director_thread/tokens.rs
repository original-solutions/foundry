pub const CHARS_A_TOKEN: usize = 4;

pub fn estimated_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_A_TOKEN)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    mod director_thread {
        use super::super::estimated_tokens;

        #[test]
        fn four_characters_are_a_token_and_a_part_of_one_counts_whole() {
            for (text, tokens) in [("", 0), ("a", 1), ("abcd", 1), ("abcde", 2)] {
                assert_eq!(estimated_tokens(text), tokens, "{text:?}");
            }
        }

        #[test]
        fn characters_are_counted_and_not_bytes() {
            assert_eq!(estimated_tokens("éééé"), 1);
        }
    }
}
