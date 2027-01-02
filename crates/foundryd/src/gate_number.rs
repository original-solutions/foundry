use foundry_proto::factory::{IssueKey, RunId};

pub(crate) fn suffix(k: u32) -> String {
    format!("-g{k}")
}

pub(crate) fn read(repo: &str, name: &str) -> Option<(RunId, u32)> {
    let (build, k) = name.rsplit_once("-g")?;
    let (issue, attempt) = build.rsplit_once('-')?;
    let (_, issue) = issue.rsplit_once('/')?;
    let run = RunId::new(repo, issue.parse::<IssueKey>().ok()?, attempt.parse().ok()?).ok()?;
    Some((run, k.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::{read, suffix};

    const REPO: &str = "original-solutions/foundry";

    #[test]
    fn the_run_and_number_read_are_the_ones_written_and_no_other_workspace_has_them() {
        for (build, run) in [
            ("fac/3022-1", "original-solutions__foundry__3022__1"),
            ("fac/ISS-123-4", "original-solutions__foundry__ISS-123__4"),
        ] {
            let name = format!("{build}{}", suffix(12));
            assert_eq!(read(REPO, &name), Some((run.parse().unwrap(), 12)));
        }
        for name in [
            "fac/3022-1",
            "fac/3022-1-v2",
            "fac/3022-1-s2",
            "fac/G-g1-1-a2",
            "gate #3022 · 1-2",
            "fac/3022-1-g",
            "fac/3022-g2",
        ] {
            assert_eq!(read(REPO, name), None, "{name}");
        }
    }
}
