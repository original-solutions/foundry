use super::finding::Severity;

#[must_use]
pub fn score(open: impl IntoIterator<Item = Severity>) -> u8 {
    let (mut blockers, mut actions) = (0_usize, 0_usize);
    for severity in open {
        match severity {
            Severity::Blocker => blockers += 1,
            Severity::Action => actions += 1,
            Severity::Nit => {}
        }
    }
    match (blockers, actions) {
        (2.., _) => 1,
        (1, _) => 2,
        (0, 3..) => 3,
        (0, 1..=2) => 4,
        (0, 0) => 5,
    }
}
