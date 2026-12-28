const LONGEST: usize = 100;

pub(crate) fn is_version(word: &str) -> bool {
    numbers(word).is_some()
}

pub(crate) fn at_least(version: &str, oldest: &str) -> bool {
    numbers(version) >= numbers(oldest)
}

fn numbers(version: &str) -> Option<([u32; 3], bool)> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+');
    if version.len() > LONGEST || !version.chars().all(allowed) {
        return None;
    }
    let (release, _) = version.split_once('+').unwrap_or((version, ""));
    let (dotted, early) = release.split_once('-').unwrap_or((release, ""));
    let parts: Vec<u32> = dotted
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<_>>()?;
    Some((parts.try_into().ok()?, early.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_version_is_at_least_an_older_one_and_a_release_beats_its_early_build() {
        for (version, oldest) in [
            ("1.6.4", "1.6.4"),
            ("1.10.0", "1.9.9"),
            ("1.6.4+build.7", "1.6.4"),
            ("1.6.4", "1.6.4-rc.1"),
        ] {
            assert!(at_least(version, oldest), "{version} {oldest}");
        }
        for (version, oldest) in [
            ("1.6.3", "1.6.4"),
            ("1.6.4-rc.1", "1.6.4"),
            ("1.6", "1.6.4"),
            ("latest", "1.6.4"),
        ] {
            assert!(!at_least(version, oldest), "{version} {oldest}");
        }
    }

    #[test]
    fn a_word_is_a_version_only_as_three_numbers_of_a_bounded_length() {
        assert!(is_version("1.6.4"));
        assert!(is_version("0.1.0-alpha+7"));
        for word in ["1.6", "1.6.4.1", "v1.6.4", "1.6.x", "(1.6.4)", ""] {
            assert!(!is_version(word), "{word}");
        }
        assert!(!is_version(&format!("1.6.4-{}", "a".repeat(LONGEST))));
    }
}
