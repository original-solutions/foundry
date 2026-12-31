use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use serde_json::json;

use super::*;
use crate::checks::kept::tests::{add_package, package as check};
use crate::checks::kept::{self, Added, CHECKS, Copy, SCRIPTS};
use crate::checks::package::Package;
use crate::scripts::manifest::tests::example;

pub(crate) fn script(folder: &Path, name: &str, version: &str) {
    fs::create_dir_all(folder.join("lib")).unwrap();
    let mut manifest = example();
    manifest["name"] = json!(name);
    manifest["version"] = json!(version);
    fs::write(folder.join("plugin.json"), manifest.to_string()).unwrap();
    fs::write(folder.join("main.py"), "print('{}')\n").unwrap();
    fs::write(folder.join("lib/rules"), "none\n").unwrap();
    fs::set_permissions(folder.join("main.py"), Permissions::from_mode(0o755)).unwrap();
}

pub(crate) fn add_script(home: &Path, name: &str, version: &str) -> Copy {
    let source = tempfile::tempdir().unwrap();
    script(source.path(), name, version);
    add(home, source.path()).unwrap();
    let digest = kept::digest_as::<ScriptManifest>(source.path()).unwrap();
    let kept = kept::kept_on(home, &SCRIPTS).unwrap().copies;
    kept.into_iter().find(|copy| copy.digest == digest).unwrap()
}

fn add(home: &Path, source: &Path) -> Result<Added, String> {
    let shown = ScriptManifest::read(source)?;
    let digest = kept::digest_as::<ScriptManifest>(source)?;
    kept::add(home, source, &shown, &digest)
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn a_script_is_kept_read_only_under_its_name_and_digest() {
    let home = tempfile::tempdir().unwrap();
    let copy = add_script(home.path(), "acme", "1");
    assert_eq!(
        copy.folder,
        home.path().join("scripts/acme").join(&copy.digest)
    );
    assert_eq!(copy.read::<ScriptManifest>().unwrap().version, "1");
    assert_eq!(mode(&copy.folder), 0o500);
    assert_eq!(mode(&copy.folder.join("lib")) & 0o222, 0);
    assert_eq!(mode(&copy.folder.join("lib/rules")) & 0o222, 0);
    assert_eq!(mode(&copy.folder.join("main.py")) & 0o722, 0o500);
    assert_eq!(kept::kept(home.path()).unwrap().copies, []);
    assert_eq!(mode(&home.path().join("scripts")), 0o700);
}

#[test]
fn a_kept_script_that_was_changed_by_hand_is_no_longer_read() {
    let home = tempfile::tempdir().unwrap();
    let copy = add_script(home.path(), "acme", "1");
    let main = copy.folder.join("main.py");
    let was = mode(&main);
    fs::set_permissions(&main, Permissions::from_mode(0o755)).unwrap();
    let changed = Err("it changed since it was added".to_owned());
    assert_eq!(copy.read::<ScriptManifest>(), changed);
    fs::set_permissions(&main, Permissions::from_mode(was)).unwrap();
    assert!(copy.read::<ScriptManifest>().is_ok());
    fs::set_permissions(&main, Permissions::from_mode(0o755)).unwrap();
    fs::write(&main, "print('other')\n").unwrap();
    fs::set_permissions(&main, Permissions::from_mode(was)).unwrap();
    assert_eq!(copy.read::<ScriptManifest>(), changed);
}

#[test]
fn a_second_add_changes_nothing_and_mends_a_copy_that_was_changed() {
    let home = tempfile::tempdir().unwrap();
    let copy = add_script(home.path(), "acme", "1");
    let source = tempfile::tempdir().unwrap();
    script(source.path(), "acme", "1");
    assert_eq!(add(home.path(), source.path()), Ok(Added::Already));

    fs::set_permissions(&copy.folder, Permissions::from_mode(0o700)).unwrap();
    fs::write(copy.folder.join("extra"), "").unwrap();
    fs::set_permissions(&copy.folder, Permissions::from_mode(0o500)).unwrap();
    assert_eq!(add(home.path(), source.path()), Ok(Added::New));
    assert!(copy.read::<ScriptManifest>().is_ok());
    assert_eq!(mode(&copy.folder), 0o500);
    let left: Vec<_> = fs::read_dir(home.path().join("plugins")).unwrap().collect();
    assert_eq!(left.len(), 1, "{left:?}");

    add_script(home.path(), "acme", "2");
    let kept = kept::kept_on(home.path(), &SCRIPTS).unwrap().copies;
    assert_eq!(kept.len(), 2);
}

#[test]
fn a_script_with_a_link_that_leaves_its_folder_is_refused() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    script(source.path(), "acme", "1");
    std::os::unix::fs::symlink("/etc/hosts", source.path().join("hosts")).unwrap();
    let refused = add(home.path(), source.path()).unwrap_err();
    assert!(refused.contains("leaves the folder"), "{refused}");
}

#[test]
fn a_script_and_a_check_cannot_have_the_same_name_whichever_was_first() {
    let home = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    add_package(home.path(), "acme", "1");
    script(source.path(), "acme", "1");
    assert_eq!(
        add(home.path(), source.path()),
        Err(
            "a check named acme is already kept on this machine, and a script and a check \
             cannot have the same name"
                .to_owned()
        )
    );
    assert_eq!(kept::kept_on(home.path(), &SCRIPTS).unwrap().copies, []);

    add_script(home.path(), "other", "1");
    let source = tempfile::tempdir().unwrap();
    check(source.path(), "other", "1");
    let shown = Package::read(source.path()).unwrap();
    let digest = kept::digest_as::<Package>(source.path()).unwrap();
    assert_eq!(
        kept::add(home.path(), source.path(), &shown, &digest),
        Err(
            "a script named other is already kept on this machine, and a script and a check \
             cannot have the same name"
                .to_owned()
        )
    );
    assert_eq!(kept::kept_on(home.path(), &CHECKS).unwrap().copies.len(), 1);
}

#[test]
fn a_name_whose_folder_cannot_be_read_is_still_taken() {
    let home = tempfile::tempdir().unwrap();
    add_package(home.path(), "looks", "1");
    add_script(home.path(), "shows", "1");
    let taken = |shelf: &str, name: &str, add: &dyn Fn() -> Result<Added, String>| {
        let folder = home.path().join(shelf).join(name);
        fs::set_permissions(&folder, Permissions::from_mode(0o000)).unwrap();
        let added = add();
        fs::set_permissions(&folder, Permissions::from_mode(0o700)).unwrap();
        added.unwrap_err()
    };

    let source = tempfile::tempdir().unwrap();
    check(source.path(), "shows", "1");
    let shown = Package::read(source.path()).unwrap();
    let digest = kept::digest_as::<Package>(source.path()).unwrap();
    let refused = taken("scripts", "shows", &|| {
        kept::add(home.path(), source.path(), &shown, &digest)
    });
    assert!(
        refused.starts_with("a script named shows is already kept"),
        "{refused}"
    );

    let source = tempfile::tempdir().unwrap();
    script(source.path(), "looks", "1");
    let refused = taken("plugins", "looks", &|| add(home.path(), source.path()));
    assert!(
        refused.starts_with("a check named looks is already kept"),
        "{refused}"
    );
}

#[test]
fn remove_takes_every_digest_of_a_script_and_leaves_the_others() {
    let home = tempfile::tempdir().unwrap();
    add_script(home.path(), "acme", "1");
    add_script(home.path(), "acme", "2");
    let other = add_script(home.path(), "other", "1");
    let check = add_package(home.path(), "check", "1");
    kept::remove(home.path(), "acme").unwrap();
    assert!(!home.path().join("scripts/acme").exists());
    let kept = kept::kept_on(home.path(), &SCRIPTS).unwrap().copies;
    assert_eq!(kept, [other]);
    assert_eq!(kept::kept(home.path()).unwrap().copies, [check]);
}
