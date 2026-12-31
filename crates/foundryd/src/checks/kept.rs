use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use foundry_proto::factory::CheckSecret;
use nix::fcntl::{Flock, FlockArg};

use super::folder::{self, Modes};
use super::package::Package;
use crate::private_folder;
use crate::removal::gone;
use crate::secrets::is_plugin_name;

const LOCK: &str = ".lock";
const PASSING: &str = ".passing-";
const DIGEST_LENGTH: usize = 64;
const READ_ONLY_FOLDER: u32 = 0o500;

#[derive(Debug, PartialEq, Eq)]
pub struct Shelf {
    pub(crate) folder: &'static str,
    pub(crate) noun: &'static str,
    modes: Modes,
}

pub const CHECKS: Shelf = Shelf {
    folder: "plugins",
    noun: "check",
    modes: Modes::AsTheyAre,
};

pub const SCRIPTS: Shelf = Shelf {
    folder: "scripts",
    noun: "script",
    modes: Modes::ReadOnly,
};

const SHELVES: [Shelf; 2] = [CHECKS, SCRIPTS];
const STAGING: &str = CHECKS.folder;

pub trait Packaged: Clone + PartialEq {
    const SHELF: Shelf;
    type Held;

    fn read(folder: &Path) -> Result<Self, String>;
    fn name(&self) -> &str;
    fn version(&self) -> &str;
    fn run(&self) -> &[String];
    fn secrets(&self) -> &[String];
    fn held(self, digest: String, secrets: Vec<CheckSecret>) -> Self::Held;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub name: String,
    pub digest: String,
    pub folder: PathBuf,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub copies: Vec<Copy>,
    pub unread: Vec<Unread>,
}

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.copies.is_empty() && self.unread.is_empty()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unread {
    pub name: String,
    pub why: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Added {
    New,
    Already,
}

impl Copy {
    pub fn verified(&self) -> Result<Package, String> {
        self.read()
    }

    pub fn read<P: Packaged>(&self) -> Result<P, String> {
        self.verified_as(&folder::digest(&self.folder)?)
    }

    pub(super) fn verified_as<P: Packaged>(&self, digest: &str) -> Result<P, String> {
        if digest != self.digest {
            return Err("it changed since it was added".to_owned());
        }
        let package = P::read(&self.folder)?;
        if package.name() != self.name {
            return Err(format!("its plugin.json names {}", package.name()));
        }
        Ok(package)
    }
}

pub fn kept(home: &Path) -> io::Result<Kept> {
    kept_on(home, &CHECKS)
}

pub fn kept_on(home: &Path, shelf: &Shelf) -> io::Result<Kept> {
    let mut kept = Kept::default();
    for (name, folder) in inside(&home.join(shelf.folder), is_plugin_name)? {
        match inside(&folder, is_digest) {
            Ok(digests) => kept
                .copies
                .extend(digests.into_iter().map(|(digest, folder)| Copy {
                    name: name.clone(),
                    digest,
                    folder,
                })),
            Err(error) => kept.unread.push(Unread {
                name,
                why: format!("its folder cannot be read: {error}"),
            }),
        }
    }
    kept.copies
        .sort_by(|a, b| (&a.name, &a.digest).cmp(&(&b.name, &b.digest)));
    kept.unread.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(kept)
}

pub fn digest_as<P: Packaged>(source: &Path) -> Result<String, String> {
    folder::digest_with(source, P::SHELF.modes)
}

pub fn name_is_free<P: Packaged>(home: &Path, name: &str) -> Result<(), String> {
    for other in SHELVES.iter().filter(|shelf| **shelf != P::SHELF) {
        let kept = kept_on(home, other)
            .map_err(|error| format!("the kept {}s cannot be read: {error}", other.noun))?;
        if kept.copies.iter().any(|copy| copy.name == name)
            || kept.unread.iter().any(|unread| unread.name == name)
        {
            return Err(format!(
                "a {} named {name} is already kept on this machine, and a script and a check \
                 cannot have the same name",
                other.noun
            ));
        }
    }
    Ok(())
}

pub fn add<P: Packaged>(
    home: &Path,
    source: &Path,
    shown: &P,
    shown_digest: &str,
) -> Result<Added, String> {
    let _held = lock(home).map_err(|error| unwritten(&error))?;
    name_is_free::<P>(home, shown.name())?;
    let copy = copy_at(home, &P::SHELF, shown.name(), shown_digest);
    if copy.read::<P>().is_ok() {
        return Ok(Added::Already);
    }
    let passing = Passing::new(home).map_err(|error| unwritten(&error))?;
    folder::copy(source, &passing.0, P::SHELF.modes)?;
    let taken = Copy {
        folder: passing.0.clone(),
        ..copy.clone()
    };
    if taken.read().as_ref() != Ok(shown) {
        return Err("the folder changed while it was being added".to_owned());
    }
    place(home, &P::SHELF, &passing, &copy).map_err(|error| unwritten(&error))?;
    Ok(Added::New)
}

pub fn remove(home: &Path, name: &str) -> Result<(), String> {
    if !is_plugin_name(name) {
        return Ok(());
    }
    let unremoved = |error: io::Error| format!("it cannot be removed: {error}");
    let _held = lock(home).map_err(unremoved)?;
    SHELVES.iter().try_for_each(|shelf| {
        let aside = set_aside(home, &home.join(shelf.folder).join(name))
            .map_err(unremoved)?
            .into_path();
        delete(&aside).map_err(|error| {
            format!(
                "it is no longer kept, but its files in {} cannot be deleted: {error}",
                aside.display()
            )
        })
    })
}

fn place(home: &Path, shelf: &Shelf, passing: &Passing, copy: &Copy) -> io::Result<()> {
    let _replaced = set_aside(home, &copy.folder)?;
    let shelf_folder = home.join(shelf.folder);
    let named = shelf_folder.join(&copy.name);
    private_folder::make(&named)?;
    std::fs::rename(&passing.0, &copy.folder)?;
    if shelf.modes == Modes::ReadOnly {
        folder::close(&copy.folder, READ_ONLY_FOLDER)?;
    }
    File::open(&named)?.sync_all()?;
    File::open(shelf_folder)?.sync_all()
}

fn set_aside(home: &Path, folder: &Path) -> io::Result<Passing> {
    let aside = Passing::new(home)?;
    if std::fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir()) {
        private_folder::close_to_others(folder)?;
    }
    gone(std::fs::rename(folder, aside.0.join("old")))?;
    Ok(aside)
}

fn unwritten(error: &io::Error) -> String {
    format!("the copy cannot be written: {error}")
}

fn copy_at(home: &Path, shelf: &Shelf, name: &str, digest: &str) -> Copy {
    Copy {
        name: name.to_owned(),
        digest: digest.to_owned(),
        folder: home.join(shelf.folder).join(name).join(digest),
    }
}

fn is_digest(name: &str) -> bool {
    name.len() == DIGEST_LENGTH
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn inside(folder: &Path, named: fn(&str) -> bool) -> io::Result<Vec<(String, PathBuf)>> {
    let listed = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        listed => listed?,
    };
    let mut found = Vec::new();
    for item in listed {
        let item = item?;
        if let Ok(name) = item.file_name().into_string()
            && named(&name)
            && item.file_type()?.is_dir()
        {
            found.push((name, item.path()));
        }
    }
    Ok(found)
}

fn lock(home: &Path) -> io::Result<Flock<File>> {
    let folder = home.join(STAGING);
    private_folder::make(&folder)?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(folder.join(LOCK))?;
    let held =
        Flock::lock(file, FlockArg::LockExclusive).map_err(|(_, errno)| io::Error::from(errno))?;
    for (_, left) in inside(&folder, |name| name.starts_with(PASSING))? {
        delete_or_warn(&left);
    }
    Ok(held)
}

#[cfg(test)]
mod working {
    use std::cell::RefCell;

    type Seen = Box<dyn FnMut()>;

    thread_local! {
        static SEEN: RefCell<Option<Seen>> = const { RefCell::new(None) };
    }

    pub(super) fn step() {
        SEEN.with_borrow_mut(|seen| {
            if let Some(seen) = seen {
                seen();
            }
        });
    }

    pub(super) fn watch(seen: Option<Seen>) {
        SEEN.set(seen);
    }
}

#[cfg(not(test))]
mod working {
    pub(super) fn step() {}
}

struct Passing(PathBuf);

impl Passing {
    fn new(home: &Path) -> io::Result<Self> {
        working::step();
        let folder = home
            .join(STAGING)
            .join(format!("{PASSING}{}", uuid::Uuid::new_v4()));
        private_folder::make_new(&folder)?;
        Ok(Self(folder))
    }

    fn into_path(mut self) -> PathBuf {
        std::mem::take(&mut self.0)
    }
}

impl Drop for Passing {
    fn drop(&mut self) {
        delete_or_warn(&self.0);
    }
}

fn delete_or_warn(folder: &Path) {
    if let Err(error) = delete(folder) {
        eprintln!(
            "warning: {}, left by a plugin that was replaced, removed or not kept, cannot be \
             deleted: {error}",
            folder.display()
        );
    }
}

pub(crate) fn delete(folder: &Path) -> io::Result<()> {
    working::step();
    if !folder.try_exists()? {
        return Ok(());
    }
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        private_folder::close_to_others(&folder)?;
        for item in std::fs::read_dir(&folder)? {
            let item = item?;
            if item.file_type()?.is_dir() {
                folders.push(item.path());
            }
        }
    }
    gone(std::fs::remove_dir_all(folder))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::rc::Rc;
    use std::time::Duration;

    pub(crate) fn package(folder: &Path, name: &str, version: &str) {
        fs::create_dir_all(folder.join("lib")).unwrap();
        let package = serde_json::json!({
            "name": name,
            "version": version,
            "contract": 1,
            "stage": "review",
            "run": ["./check", "--all"],
            "minutes": 10,
            "network": true,
            "secrets": ["ACME_KEY"]
        });
        fs::write(folder.join("plugin.json"), package.to_string()).unwrap();
        fs::write(folder.join("check"), "#!/bin/sh\n").unwrap();
        fs::write(folder.join("lib/rules"), "none\n").unwrap();
        fs::set_permissions(folder.join("check"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub(crate) fn add_package(home: &Path, name: &str, version: &str) -> Copy {
        let source = tempfile::tempdir().unwrap();
        package(source.path(), name, version);
        let digest = folder::digest(source.path()).unwrap();
        let shown = Package::read(source.path()).unwrap();
        add(home, source.path(), &shown, &digest).unwrap();
        copy_at(home, &CHECKS, name, &digest)
    }

    fn names_under(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|item| item.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_check_is_kept_under_its_name_and_digest_closed_to_others() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(kept(home.path()).unwrap().copies, []);
        let copy = add_package(home.path(), "acme", "1");
        assert_eq!(
            copy.folder,
            home.path().join("plugins/acme").join(&copy.digest)
        );
        assert_eq!(
            kept(home.path()).unwrap().copies,
            std::slice::from_ref(&copy)
        );
        assert_eq!(copy.verified().unwrap().version, "1");
        for folder in [&home.path().join("plugins"), &copy.folder] {
            let mode = fs::metadata(folder).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert_eq!(
            names_under(&home.path().join("plugins")),
            [".lock".to_owned(), "acme".to_owned()]
        );
    }

    #[test]
    fn the_same_folder_twice_changes_nothing_and_another_version_is_kept_beside_it() {
        let home = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        package(source.path(), "acme", "1");
        let digest = folder::digest(source.path()).unwrap();
        let shown = Package::read(source.path()).unwrap();
        let again = || add(home.path(), source.path(), &shown, &digest).unwrap();
        assert_eq!(again(), Added::New);
        let folder = home.path().join("plugins/acme").join(&digest);
        let stamp =
            || crate::file_stamp::FileStamp::of(&fs::metadata(folder.join("plugin.json")).unwrap());
        let before = stamp();
        assert_eq!(again(), Added::Already);
        assert_eq!(stamp(), before);
        add_package(home.path(), "acme", "2");
        assert_eq!(kept(home.path()).unwrap().copies.len(), 2);
    }

    #[test]
    fn what_an_interrupted_add_left_is_not_listed_and_the_next_add_clears_it() {
        let home = tempfile::tempdir().unwrap();
        let left = home.path().join("plugins/.passing-1");
        package(&left, "acme", "1");
        fs::set_permissions(left.join("lib"), fs::Permissions::from_mode(0o555)).unwrap();
        fs::create_dir(home.path().join("plugins/half")).unwrap();
        fs::create_dir(home.path().join("plugins/half/not-a-digest")).unwrap();
        assert_eq!(kept(home.path()).unwrap().copies, []);
        add_package(home.path(), "acme", "1");
        assert!(!left.exists());
    }

    fn held_up<T: Send>(home: &Path, change: impl FnOnce() -> T + Send) -> T {
        let left = home.join("plugins/.passing-x");
        let held = lock(home).unwrap();
        fs::create_dir(&left).unwrap();
        std::thread::scope(|scope| {
            let changing = scope.spawn(change);
            std::thread::sleep(Duration::from_millis(500));
            let waited = !changing.is_finished();
            let untouched = left.exists();
            drop(held);
            let changed = changing.join().unwrap();
            assert!(waited, "it did not wait for the lock");
            assert!(untouched, "it deleted a folder another command was filling");
            assert!(!left.exists());
            changed
        })
    }

    #[test]
    fn add_and_remove_wait_for_a_command_that_holds_the_lock() {
        let home = tempfile::tempdir().unwrap();
        let copy = held_up(home.path(), || add_package(home.path(), "acme", "1"));
        assert_eq!(kept(home.path()).unwrap().copies, [copy]);
        held_up(home.path(), || remove(home.path(), "acme")).unwrap();
        assert_eq!(kept(home.path()).unwrap(), Kept::default());
    }

    fn holds_the_lock_at_every_step(home: &Path, change: impl FnOnce()) {
        let steps = Rc::new(RefCell::new(Vec::new()));
        let (seen, file) = (steps.clone(), home.join("plugins/.lock"));
        working::watch(Some(Box::new(move || {
            let file = File::open(&file).unwrap();
            let taken = Flock::lock(file, FlockArg::LockExclusiveNonblock);
            seen.borrow_mut().push(taken.is_ok());
        })));
        change();
        working::watch(None);
        let free = steps.take();
        assert!(free.len() > 1, "{free:?}");
        assert!(!free.contains(&true), "{free:?}");
    }

    #[test]
    fn add_holds_the_lock_at_every_step() {
        let home = tempfile::tempdir().unwrap();
        holds_the_lock_at_every_step(home.path(), || {
            add_package(home.path(), "acme", "1");
        });
    }

    #[test]
    fn remove_holds_the_lock_at_every_step() {
        let home = tempfile::tempdir().unwrap();
        add_package(home.path(), "acme", "1");
        holds_the_lock_at_every_step(home.path(), || remove(home.path(), "acme").unwrap());
        assert_eq!(kept(home.path()).unwrap(), Kept::default());
    }

    #[test]
    fn a_folder_that_cannot_be_read_hides_no_other_check_and_can_be_removed() {
        let home = tempfile::tempdir().unwrap();
        let copy = add_package(home.path(), "acme", "1");
        add_package(home.path(), "closed", "1");
        let closed = home.path().join("plugins/closed");
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        let found = kept(home.path()).unwrap();
        assert_eq!(found.copies, std::slice::from_ref(&copy));
        assert_eq!(found.unread.len(), 1);
        assert_eq!(found.unread[0].name, "closed");
        remove(home.path(), "closed").unwrap();
        let found = kept(home.path()).unwrap();
        assert_eq!((found.copies, found.unread), (vec![copy], Vec::new()));
    }

    #[test]
    fn a_folder_that_differs_from_what_was_shown_is_not_kept() {
        let home = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        package(source.path(), "acme", "1");
        let digest = folder::digest(source.path()).unwrap();
        let shown = Package::read(source.path()).unwrap();
        fs::write(source.path().join("check"), "other").unwrap();
        let why = add(home.path(), source.path(), &shown, &digest).unwrap_err();
        assert!(why.contains("changed while it was being added"), "{why}");
        assert_eq!(names_under(&home.path().join("plugins")), [".lock"]);
    }

    #[test]
    fn a_kept_copy_changed_by_hand_is_not_verified_until_it_is_added_again() {
        let home = tempfile::tempdir().unwrap();
        let copy = add_package(home.path(), "acme", "1");
        fs::write(copy.folder.join("lib/rules"), "nonE\n").unwrap();
        assert!(copy.verified().unwrap_err().contains("changed"));
        add_package(home.path(), "acme", "1");
        assert!(copy.verified().is_ok());
    }

    #[test]
    fn a_copy_moved_to_another_name_is_not_verified() {
        let home = tempfile::tempdir().unwrap();
        let copy = add_package(home.path(), "acme", "1");
        fs::rename(
            home.path().join("plugins/acme"),
            home.path().join("plugins/other"),
        )
        .unwrap();
        let moved = copy_at(home.path(), &CHECKS, "other", &copy.digest);
        assert!(moved.verified().unwrap_err().contains("names acme"));
    }

    #[test]
    fn remove_takes_every_digest_of_one_name_and_no_other() {
        let home = tempfile::tempdir().unwrap();
        let copy = add_package(home.path(), "acme", "1");
        fs::set_permissions(copy.folder.join("lib"), fs::Permissions::from_mode(0o555)).unwrap();
        add_package(home.path(), "acme", "2");
        let other = add_package(home.path(), "other", "1");
        remove(home.path(), "acme").unwrap();
        remove(home.path(), "acme").unwrap();
        assert_eq!(kept(home.path()).unwrap().copies, [other]);
        assert_eq!(
            names_under(&home.path().join("plugins")),
            [".lock".to_owned(), "other".to_owned()]
        );
    }
}
