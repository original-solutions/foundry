pub const CHARS_A_TOKEN: usize = 4;

pub fn estimated_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_A_TOKEN)
}
