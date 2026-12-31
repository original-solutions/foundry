use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use foundry_proto::factory::CheckSecret;

use super::folder::{self, Entry, Modes};
use super::kept::{self, Copy, Packaged};
use super::package::Package;
use crate::lock::lock;
use crate::sandbox::SANDBOX_REASON;
use crate::secrets::{SecretsError, plugin_secret};

pub(crate) const NOT_LINUX: &str = "checks run on Linux only";
pub(crate) const NOT_READ: &str = "the checks this machine keeps cannot be read";

pub(crate) type CheckWatch = ShelfWatch<Package>;

pub(crate) struct ShelfWatch<P> {
    seen: Mutex<Seen<P>>,
}

impl<P> Default for ShelfWatch<P> {
    fn default() -> Self {
        Self {
            seen: Mutex::new(Seen {
                copies: HashMap::new(),
                problems: BTreeSet::new(),
                failing: None,
            }),
        }
    }
}

struct Seen<P> {
    copies: HashMap<PathBuf, Known<P>>,
    problems: BTreeSet<String>,
    failing: Option<String>,
}

struct Known<P> {
    entries: Vec<Entry>,
    package: Result<P, String>,
}

impl<P: Packaged> ShelfWatch<P> {
    pub(crate) fn held(
        &self,
        home: &Path,
        secrets: Result<&[String], &SecretsError>,
    ) -> Option<Vec<P::Held>> {
        let read = self.read(home, secrets);
        let failing = &mut lock(&self.seen).failing;
        match read {
            Ok(held) => {
                if failing.take().is_some() {
                    tracing::info!(
                        "the {}s kept on this machine can be read again",
                        P::SHELF.noun
                    );
                }
                Some(held)
            }
            Err(why) => {
                if failing.as_ref() != Some(&why) {
                    tracing::warn!("{why}");
                    *failing = Some(why);
                }
                None
            }
        }
    }

    fn read(
        &self,
        home: &Path,
        secrets: Result<&[String], &SecretsError>,
    ) -> Result<Vec<P::Held>, String> {
        let noun = P::SHELF.noun;
        let kept = kept::kept_on(home, &P::SHELF)
            .map_err(|error| format!("the kept {noun}s cannot be read: {error}"))?;
        let mut seen = lock(&self.seen);
        let mut problems: BTreeSet<String> = kept
            .unread
            .iter()
            .map(|unread| format!("{} is not used: {}", unread.name, unread.why))
            .collect();
        let mut copies = HashMap::new();
        let mut packages = Vec::new();
        for copy in kept.copies {
            let (package, known) = checked(&copy, seen.copies.remove(&copy.folder));
            match package {
                Ok(package) => packages.push((copy.digest.clone(), package)),
                Err(why) => {
                    problems.insert(format!("{} {} is not used: {why}", copy.name, copy.digest));
                }
            }
            if let Some(known) = known {
                copies.insert(copy.folder, known);
            }
        }
        for problem in problems.difference(&seen.problems) {
            tracing::warn!("a {noun} kept on this machine: {problem}");
        }
        seen.copies = copies;
        seen.problems = problems;
        let secrets = match secrets {
            Ok(secrets) => secrets,
            Err(error)
                if packages
                    .iter()
                    .any(|(_, package)| !package.secrets().is_empty()) =>
            {
                return Err(format!(
                    "whether the secrets of the kept {noun}s are set cannot be read: {error}"
                ));
            }
            Err(_) => &[],
        };
        Ok(packages
            .into_iter()
            .map(|(digest, package)| reported(digest, package, secrets))
            .collect())
    }
}

fn checked<P: Packaged>(
    copy: &Copy,
    known: Option<Known<P>>,
) -> (Result<P, String>, Option<Known<P>>) {
    let entries = match folder::entries(&copy.folder) {
        Ok(entries) => entries,
        Err(why) => return (Err(why), None),
    };
    if let Some(known) = known
        && known.entries == entries
    {
        return (known.package.clone(), Some(known));
    }
    let package = folder::digest_of(&copy.folder, &entries, Modes::AsTheyAre)
        .and_then(|digest| copy.verified_as(&digest));
    let known = entries.iter().all(Entry::settled).then(|| Known {
        entries,
        package: package.clone(),
    });
    (package, known)
}

fn reported<P: Packaged>(digest: String, package: P, secrets: &[String]) -> P::Held {
    let named = package
        .secrets()
        .iter()
        .map(|name| CheckSecret {
            set: secrets.contains(&plugin_secret(package.name(), name)),
            name: name.clone(),
        })
        .collect();
    package.held(digest, named)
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
    use foundry_proto::factory::HeldCheck;

    use super::super::kept::tests::add_package;
    use super::*;
    use crate::test_log::Logged;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, Instant};

    fn digests(watch: &CheckWatch, home: &Path) -> Vec<String> {
        let held = watch.held(home, Ok(&[])).unwrap();
        held.into_iter().map(|check| check.digest).collect()
    }

    fn settle(watch: &CheckWatch, home: &Path) {
        let began = Instant::now();
        while lock(&watch.seen).copies.is_empty() {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(100));
            watch.held(home, Ok(&[])).unwrap();
        }
    }

    #[test]
    fn a_kept_check_is_reported_with_whether_each_secret_is_set() {
        let home = tempfile::tempdir().unwrap();
        let watch = CheckWatch::default();
        assert!(watch.held(home.path(), Ok(&[])).unwrap().is_empty());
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
        assert_eq!(watch.held(home.path(), Ok(&[])).unwrap(), [expected(false)]);
        let others = ["plugin:other:ACME_KEY".to_owned(), "ACME_KEY".to_owned()];
        assert_eq!(
            watch.held(home.path(), Ok(&others)).unwrap(),
            [expected(false)]
        );
        let names = ["plugin:acme:ACME_KEY".to_owned()];
        assert_eq!(
            watch.held(home.path(), Ok(&names)).unwrap(),
            [expected(true)]
        );
    }

    #[test]
    fn a_secret_list_that_cannot_be_read_fails_only_when_a_check_names_a_secret() {
        let home = tempfile::tempdir().unwrap();
        let watch = CheckWatch::default();
        let unread = SecretsError::Unreadable {
            path: "secrets.json".into(),
        };
        assert_eq!(watch.held(home.path(), Err(&unread)), Some(Vec::new()));
        add_package(home.path(), "acme", "1");
        assert_eq!(watch.held(home.path(), Err(&unread)), None);
        let why = lock(&watch.seen).failing.clone().unwrap();
        assert!(why.contains(&unread.to_string()), "{why}");
        assert_eq!(digests(&watch, home.path()).len(), 1);
        assert_eq!(lock(&watch.seen).failing, None);
    }

    #[test]
    fn a_folder_that_cannot_be_read_hides_only_its_own_check() {
        let home = tempfile::tempdir().unwrap();
        let copy = add_package(home.path(), "acme", "1");
        add_package(home.path(), "closed", "1");
        let watch = CheckWatch::default();
        assert_eq!(digests(&watch, home.path()).len(), 2);
        let closed = home.path().join("plugins/closed");
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        assert_eq!(digests(&watch, home.path()), [copy.digest]);
        assert!(
            lock(&watch.seen)
                .problems
                .iter()
                .any(|problem| problem.starts_with("closed is not used: "))
        );
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(home.path().join("plugins")).unwrap();
        fs::write(home.path().join("plugins"), "").unwrap();
        assert_eq!(watch.held(home.path(), Ok(&[])), None);
        let why = lock(&watch.seen).failing.clone().unwrap();
        assert!(why.contains("the kept checks cannot be read"), "{why}");
    }

    #[test]
    fn checks_that_cannot_be_read_are_warned_of_once_until_they_can_be() {
        const WARNED: &str = "WARN foundryd::checks::watch: the kept checks cannot be read: ";
        const AGAIN: &str = "the checks kept on this machine can be read again";
        let logged = Logged::default();
        let _guard = logged.capture();
        let times = |line: &str| logged.text().matches(line).count();
        let home = tempfile::tempdir().unwrap();
        let plugins = home.path().join("plugins");
        let watch = CheckWatch::default();
        for round in 1..=2 {
            fs::write(&plugins, "").unwrap();
            assert_eq!(watch.held(home.path(), Ok(&[])), None);
            assert_eq!(watch.held(home.path(), Ok(&[])), None);
            assert_eq!((times(WARNED), times(AGAIN)), (round, round - 1));
            fs::remove_file(&plugins).unwrap();
            assert_eq!(watch.held(home.path(), Ok(&[])), Some(Vec::new()));
            assert_eq!(watch.held(home.path(), Ok(&[])), Some(Vec::new()));
            assert_eq!((times(WARNED), times(AGAIN)), (round, round));
        }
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
