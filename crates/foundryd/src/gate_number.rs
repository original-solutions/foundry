pub(crate) fn suffix(k: u32) -> String {
    format!("-g{k}")
}

pub(crate) fn read(name: &str) -> Option<u32> {
    let (_, k) = name.rsplit_once("-g")?;
    k.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{read, suffix};

    #[test]
    fn the_number_read_is_the_one_written_and_no_other_workspace_has_one() {
        assert_eq!(read(&format!("fac/3022-1{}", suffix(12))), Some(12));
        for name in [
            "fac/3022-1",
            "fac/3022-1-v2",
            "fac/3022-1-s2",
            "fac/G-g1-1-a2",
            "gate #3022 · 1-2",
            "fac/3022-1-g",
        ] {
            assert_eq!(read(name), None, "{name}");
        }
    }
}
