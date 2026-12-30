use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::link_walk::{MOST_LINKS, walk};

pub(super) type Files = BTreeMap<String, &'static str>;

pub(super) fn around_the_denied(mut files: Files) -> Result<Files, String> {
    let mut denied = BTreeSet::new();
    for (path, _) in files.iter().filter(|(_, access)| **access == "deny") {
        denied.extend(with_links_followed(Path::new(path))?);
    }
    let mut around = Vec::new();
    open_around(Path::new("/"), &denied, &mut around);

    let granted: Vec<String> = files
        .iter()
        .filter(|(_, access)| **access != "deny")
        .map(|(path, _)| path.clone())
        .collect();
    files.retain(|folder, access| {
        *access != "deny"
            || !granted
                .iter()
                .any(|path| Path::new(path).starts_with(folder))
    });
    files.remove(":root");
    files.insert(":minimal".to_owned(), "read");
    for path in around {
        files.entry(path).or_insert("read");
    }
    Ok(files)
}

pub(super) fn with_links_followed(path: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let walked = walk(Path::new("/"), path, |_| true)
        .map_err(|error| format!("{} could not be followed: {error}", path.display()))?;
    let passed = walked.links.len();
    let mut names = BTreeSet::from_iter(walked.links);
    let goes_round = names.len() < passed;
    if walked.end.is_none() && !goes_round {
        return Err(format!(
            "{} leads through more than {MOST_LINKS} links, so a Codex build's profile cannot \
             close every name it has.",
            path.display()
        ));
    }
    names.insert(path.to_path_buf());
    names.extend(walked.end);
    Ok(names)
}

fn open_around(folder: &Path, denied: &BTreeSet<PathBuf>, into: &mut Vec<String>) {
    let held = std::fs::read_dir(folder).into_iter().flatten().flatten();
    for path in held.map(|held| held.path()) {
        let Ok(real) = path.canonicalize() else {
            continue;
        };
        let of_the_system = ["/dev", "/proc"].map(Path::new);
        let mut shut = denied.iter().map(PathBuf::as_path).chain(of_the_system);
        if shut.any(|shut| real.starts_with(shut)) {
            continue;
        }
        if denied.iter().any(|denied| denied.starts_with(&real)) {
            if real == path {
                open_around(&path, denied, into);
            }
            continue;
        }
        let name = path
            .to_str()
            .filter(|name| !name.contains(['*', '?', '[', ']']));
        into.extend(name.map(str::to_owned));
    }
}
