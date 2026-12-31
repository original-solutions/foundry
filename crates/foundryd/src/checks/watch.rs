use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use foundry_proto::factory::{CheckSecret, HeldCheck};

use super::folder::{self, Entry};
use super::kept::{self, Copy};
use super::package::Package;
use crate::lock::lock;
use crate::sandbox::SANDBOX_REASON;
use crate::secrets::plugin_secret;

pub(crate) const NOT_LINUX: &str = "checks run on Linux only";

#[derive(Default)]
pub(crate) struct CheckWatch {
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    copies: HashMap<PathBuf, Known>,
    problems: BTreeSet<String>,
}

struct Known {
    entries: Vec<Entry>,
    package: Result<Package, String>,
}

impl CheckWatch {
    pub(crate) fn held(&self, home: &Path, secrets: &[String]) -> Vec<HeldCheck> {
        let mut seen = lock(&self.seen);
        let mut problems = BTreeSet::new();
        let mut copies = HashMap::new();
        let mut held = Vec::new();
        let kept = kept::copies(home).unwrap_or_else(|error| {
            problems.insert(format!("the kept checks cannot be read: {error}"));
            Vec::new()
        });
        for copy in kept {
            let (package, known) = checked(&copy, seen.copies.remove(&copy.folder));
            match package {
                Ok(package) => held.push(reported(&copy, package, secrets)),
                Err(why) => {
                    problems.insert(format!("{} {} is not used: {why}", copy.name, copy.digest));
                }
            }
            if let Some(known) = known {
                copies.insert(copy.folder, known);
            }
        }
        for problem in problems.difference(&seen.problems) {
            tracing::warn!("a check kept on this machine: {problem}");
        }
        *seen = Seen { copies, problems };
        held
    }
}

fn checked(copy: &Copy, known: Option<Known>) -> (Result<Package, String>, Option<Known>) {
    let entries = match folder::entries(&copy.folder) {
        Ok(entries) => entries,
        Err(why) => return (Err(why), None),
    };
    if let Some(known) = known
        && known.entries == entries
    {
        return (known.package.clone(), Some(known));
    }
    let package =
        folder::digest_of(&copy.folder, &entries).and_then(|digest| copy.verified_as(&digest));
    let known = entries.iter().all(Entry::settled).then(|| Known {
        entries,
        package: package.clone(),
    });
    (package, known)
}

fn reported(copy: &Copy, package: Package, secrets: &[String]) -> HeldCheck {
    HeldCheck {
        secrets: package
            .secrets
            .into_iter()
            .map(|name| CheckSecret {
                set: secrets.contains(&plugin_secret(&package.name, &name)),
                name,
            })
            .collect(),
        name: package.name,
        version: package.version,
        digest: copy.digest.clone(),
        minutes: package.minutes,
        network: package.network,
    }
}

pub(crate) fn unable(linux: bool, sandbox: bool) -> Option<String> {
    if !linux {
        Some(NOT_LINUX.to_owned())
    } else if !sandbox {
        Some(SANDBOX_REASON.to_owned())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::kept::tests::add_package;
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, Instant};

    fn digests(watch: &CheckWatch, home: &Path) -> Vec<String> {
        let held = watch.held(home, &[]);
        held.into_iter().map(|check| check.digest).collect()
    }

    fn settle(watch: &CheckWatch, home: &Path) {
        let began = Instant::now();
        while lock(&watch.seen).copies.is_empty() {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(100));
            watch.held(home, &[]);
        }
    }

    #[test]
    fn a_kept_check_is_reported_with_whether_each_secret_is_set() {
        let home = tempfile::tempdir().unwrap();
        let watch = CheckWatch::default();
        assert!(watch.held(home.path(), &[]).is_empty());
        let copy = add_package(home.path(), "acme", "1");
        let expected = |set| HeldCheck {
            name: "acme".into(),
            version: "1".into(),
            digest: copy.digest.clone(),
            minutes: 10,
            network: true,
            secrets: vec![CheckSecret {
                name: "ACME_KEY".into(),
                set,
            }],
        };
        assert_eq!(watch.held(home.path(), &[]), [expected(false)]);
        let others = ["plugin:other:ACME_KEY".to_owned(), "ACME_KEY".to_owned()];
        assert_eq!(watch.held(home.path(), &others), [expected(false)]);
        let names = ["plugin:acme:ACME_KEY".to_owned()];
        assert_eq!(watch.held(home.path(), &names), [expected(true)]);
    }

    #[test]
    fn a_change_by_hand_is_seen_before_and_after_the_digest_is_remembered() {
        let home = tempfile::tempdir().unwrap();
        let copy = add_package(home.path(), "acme", "1");
        let other = add_package(home.path(), "other", "1");
        let watch = CheckWatch::default();
        assert_eq!(digests(&watch, home.path()).len(), 2);
        assert!(lock(&watch.seen).copies.is_empty());
        fs::write(other.folder.join("lib/rules"), "nonE\n").unwrap();
        assert_eq!(
            digests(&watch, home.path()),
            std::slice::from_ref(&copy.digest)
        );

        settle(&watch, home.path());
        assert_eq!(
            digests(&watch, home.path()),
            std::slice::from_ref(&copy.digest)
        );
        let rules = copy.folder.join("lib/rules");
        let kept = fs::metadata(&rules).unwrap().modified().unwrap();
        fs::write(&rules, "nonE\n").unwrap();
        fs::File::options()
            .write(true)
            .open(&rules)
            .unwrap()
            .set_modified(kept)
            .unwrap();
        assert!(digests(&watch, home.path()).is_empty());
        fs::write(&rules, "none\n").unwrap();
        assert_eq!(
            digests(&watch, home.path()),
            std::slice::from_ref(&copy.digest)
        );
        fs::set_permissions(&rules, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(digests(&watch, home.path()).is_empty());
    }

    #[test]
    fn a_machine_says_why_it_cannot_run_checks() {
        assert_eq!(unable(true, true), None);
        assert_eq!(unable(true, false).as_deref(), Some(SANDBOX_REASON));
        assert_eq!(unable(false, true).as_deref(), Some(NOT_LINUX));
    }
}
