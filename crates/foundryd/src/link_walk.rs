use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) const MOST_LINKS: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Walked {
    pub links: Vec<PathBuf>,
    pub end: Option<PathBuf>,
}

pub(crate) enum Step<'a> {
    Up,
    Into(&'a Path, &'a io::Result<Metadata>),
}

pub(crate) fn walk(
    from: &Path,
    path: &Path,
    mut allows: impl FnMut(Step<'_>) -> bool,
) -> io::Result<Walked> {
    let refused = || io::Error::other("has a part that may not be followed");
    let mut end = from.to_path_buf();
    let mut links = Vec::new();
    let mut left = parts(path);
    while let Some(part) = left.pop() {
        if part == ".." {
            if !allows(Step::Up) {
                return Err(refused());
            }
            end.pop();
            continue;
        }
        let next = end.join(part);
        let found = std::fs::symlink_metadata(&next);
        if !allows(Step::Into(&next, &found)) {
            return Err(refused());
        }
        if !found.is_ok_and(|found| found.is_symlink()) {
            end = next;
            continue;
        }
        if links.len() == MOST_LINKS {
            return Ok(Walked { links, end: None });
        }
        left.extend(parts(&target(&next)?));
        links.push(next);
    }
    Ok(Walked {
        links,
        end: Some(end),
    })
}

pub(crate) fn target(link: &Path) -> io::Result<PathBuf> {
    std::fs::read_link(link)
}

fn parts(path: &Path) -> Vec<OsString> {
    let parts = path.components().rev();
    parts.map(|part| part.as_os_str().to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_gives_each_link_it_passed_and_where_the_path_ends() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::os::unix::fs::symlink("two", root.join("one")).unwrap();
        std::os::unix::fs::symlink("deep/gone", root.join("two")).unwrap();

        let walked = walk(root, Path::new("one/../file"), |_| true).unwrap();

        let links = vec![root.join("one"), root.join("two")];
        let end = Some(root.join("deep/file"));
        assert_eq!(walked, Walked { links, end });
    }

    #[test]
    fn a_walk_past_the_last_link_followed_gives_the_links_and_no_end() {
        let dir = tempfile::tempdir().unwrap();
        let round = dir.path().join("round");
        std::os::unix::fs::symlink("round", &round).unwrap();

        let walked = walk(dir.path(), Path::new("round"), |_| true).unwrap();

        let links = vec![round; MOST_LINKS];
        assert_eq!(walked, Walked { links, end: None });
    }

    #[test]
    fn a_walk_stops_at_a_step_that_is_not_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = Path::new("a/../b");

        for refuse_up in [true, false] {
            let walked = walk(dir.path(), path, |step| match step {
                Step::Up => !refuse_up,
                Step::Into(at, _) => refuse_up || !at.ends_with("b"),
            });

            assert!(walked.is_err(), "{refuse_up}");
        }
    }
}
