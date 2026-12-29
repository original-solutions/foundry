use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

pub(super) const LINKS_AT_MOST: usize = 40;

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

pub(super) fn with_links_followed(path: &Path) -> Result<Vec<PathBuf>, String> {
    let mut names = vec![path.to_path_buf()];
    let mut at = 0;
    while let Some(name) = names.get(at).cloned() {
        at += 1;
        let Some(next) = past_its_first_link(&name) else {
            continue;
        };
        if names.contains(&next) {
            continue;
        }
        if names.len() == LINKS_AT_MOST {
            return Err(format!(
                "{} leads through more than {LINKS_AT_MOST} links, so a Codex build's profile \
                 cannot close every name it has.",
                path.display()
            ));
        }
        names.push(next);
    }
    Ok(names)
}

fn past_its_first_link(name: &Path) -> Option<PathBuf> {
    let above: Vec<&Path> = name.ancestors().collect();
    let (link, target) = above
        .into_iter()
        .rev()
        .find_map(|above| Some((above, std::fs::read_link(above).ok()?)))?;
    let rest = name.strip_prefix(link).ok()?;
    Some(without_dots(&link.parent()?.join(target).join(rest)))
}

pub(super) fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        if part == Component::ParentDir {
            plain.pop();
        } else {
            plain.push(part);
        }
    }
    plain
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
