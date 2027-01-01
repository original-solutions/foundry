use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use foundry_proto::ids::MachineId;

use super::*;
use crate::sandbox::CREDENTIALS_REASON;
use crate::sessions::account_choice::Login;
use crate::store::Store;

const FOLDERS: [&str; 7] = [
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".config/gh",
    ".kube",
];

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let home = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for folder in FOLDERS {
            home.file(&format!("{folder}/plain"));
        }
        std::fs::create_dir_all(home.data()).unwrap();
        home
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn data(&self) -> PathBuf {
        self.path().join(".local/share/foundry")
    }

    fn file(&self, name: &str) -> PathBuf {
        let path = self.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "made-up").unwrap();
        path
    }

    fn link(&self, name: &str, target: impl AsRef<Path>) -> PathBuf {
        let path = self.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(target, &path).unwrap();
        path
    }

    fn look(&self) -> Result<(), String> {
        look_in(self.path(), &self.data(), &[])
    }

    fn check(&self) -> LinkCheck {
        LinkCheck::new(
            Some(self.path().as_os_str().to_owned()),
            self.data(),
            Arc::new(Login::new(Vec::new(), None)),
            Arc::default(),
        )
    }
}

fn leads_out(link: &str) -> Result<(), String> {
    Err(format!(
        "the link ~/{link} leads out to a place the sandbox does not close"
    ))
}

fn unreadable(folder: &str) -> Result<(), String> {
    Err(format!(
        "the folder ~/{folder} cannot be read, so a link in it cannot be ruled out"
    ))
}

fn closed_to_the_daemon<T>(folder: &Path, work: impl FnOnce() -> T) -> T {
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    let done = work();
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    done
}

#[test]
fn a_home_with_no_link_and_a_home_with_no_credential_folder_pass() {
    assert_eq!(Home::new().look(), Ok(()));
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        look_in(empty.path(), &empty.path().join("data"), &[]),
        Ok(())
    );
}

#[test]
fn a_link_out_of_each_credential_folder_fails_and_only_the_link_is_named() {
    for folder in FOLDERS {
        let home = Home::new();
        home.link(&format!("{folder}/key"), home.file("dotfiles/hidden-name"));
        assert_eq!(home.look(), leads_out(&format!("{folder}/key")), "{folder}");
    }
}

#[test]
fn a_link_to_a_folder_a_relative_link_and_a_link_deep_inside_fail() {
    for (link, target) in [
        (".aws/sso", "../dotfiles"),
        (".aws/sso/cache/token", "../../../dotfiles/token"),
        (".aws/up", ".."),
    ] {
        let home = Home::new();
        home.file("dotfiles/token");
        home.link(link, target);
        assert_eq!(home.look(), leads_out(link), "{link}");
    }
}

#[test]
fn a_link_through_another_link_is_judged_by_where_it_ends() {
    let home = Home::new();
    home.link("dotfiles-link", home.file("dotfiles/token"));
    home.link(".aws/key", home.path().join("dotfiles-link"));
    assert_eq!(home.look(), leads_out(".aws/key"));

    let home = Home::new();
    home.link("back", home.path().join(".ssh/plain"));
    home.link(".aws/key", home.path().join("back"));
    assert_eq!(home.look(), Ok(()));
}

#[test]
fn a_link_that_stays_inside_a_denied_path_passes() {
    let home = Home::new();
    home.link(".aws/same", "plain");
    home.link(".aws/other", home.path().join(".ssh/plain"));
    home.link(".kube/folder", home.path().join(".gnupg"));
    home.link(".kube/netrc", home.file(".netrc"));
    home.link(".kube/transcript", home.file(".claude/projects/p/a.jsonl"));
    home.link(
        ".kube/secrets",
        home.file(".local/share/foundry/secrets.json"),
    );
    assert_eq!(home.look(), Ok(()));
}

#[test]
fn a_link_to_a_name_that_only_begins_like_a_denied_path_fails() {
    let home = Home::new();
    home.link(".aws/key", home.file(".ssh-backup/key"));
    assert_eq!(home.look(), leads_out(".aws/key"));
}

#[test]
fn a_link_into_an_account_folder_passes_only_for_what_is_denied_there() {
    let home = Home::new();
    let account = home.path().join("accounts/one");
    home.link(".aws/key", home.file("accounts/one/.credentials.json"));
    assert_eq!(home.look(), leads_out(".aws/key"));
    assert_eq!(
        look_in(home.path(), &home.data(), std::slice::from_ref(&account)),
        Ok(())
    );
    home.link(".aws/settings", home.file("accounts/one/settings.json"));
    assert_eq!(
        look_in(home.path(), &home.data(), &[account]),
        leads_out(".aws/settings")
    );
}

#[test]
fn a_link_into_a_part_of_foundrys_home_a_build_may_read_fails() {
    for part in [
        "cache",
        "clones",
        "worktrees",
        "sessions",
        "git-askpass",
        "hub-stage",
        "bin",
    ] {
        let home = Home::new();
        home.link(
            ".aws/key",
            home.file(&format!(".local/share/foundry/{part}/key")),
        );
        assert_eq!(home.look(), leads_out(".aws/key"), "{part}");
    }
}

#[test]
fn a_link_that_leads_to_nothing_passes() {
    let home = Home::new();
    home.link(".aws/gone", home.path().join("nowhere/at/all"));
    home.link(".aws/through-a-file", home.path().join(".ssh/plain/under"));
    home.link(".aws/itself", "itself");
    assert_eq!(home.look(), Ok(()));
}

#[test]
fn a_denied_folder_that_is_itself_a_link_passes_and_is_looked_in() {
    let home = Home::new();
    std::fs::remove_dir_all(home.path().join(".aws")).unwrap();
    home.file("dotfiles/aws/credentials");
    home.link("dotfiles/aws/again", "credentials");
    home.link(".aws", "dotfiles/aws");
    assert_eq!(home.look(), Ok(()));

    home.link("dotfiles/aws/key", home.file("elsewhere/key"));
    assert_eq!(home.look(), leads_out(".aws/key"));
}

#[test]
fn codex_claude_transcripts_and_the_gcloud_virtenv_are_not_searched() {
    let home = Home::new();
    let program = home.file("programs/codex");
    home.link(".codex/packages/current/codex", &program);
    home.link(".claude/projects/p/link", &program);
    home.link(".config/gcloud/virtenv/bin/python", &program);
    assert_eq!(home.look(), Ok(()));
}

#[test]
fn only_gclouds_own_virtenv_is_left_out() {
    let home = Home::new();
    home.link(".aws/virtenv/key", home.file("elsewhere/key"));
    assert_eq!(home.look(), leads_out(".aws/virtenv/key"));

    let home = Home::new();
    home.file("elsewhere/bin/python");
    home.link(".config/gcloud/virtenv", home.path().join("elsewhere"));
    assert_eq!(home.look(), leads_out(".config/gcloud/virtenv"));
}

#[test]
fn a_folder_that_cannot_be_read_fails_with_that_reason() {
    for folder in [".aws", ".aws/sso"] {
        let home = Home::new();
        home.file(&format!("{folder}/plain"));
        let found = closed_to_the_daemon(&home.path().join(folder), || home.look());
        assert_eq!(found, unreadable(folder), "{folder}");
    }
}

#[test]
fn a_folder_behind_one_that_cannot_be_entered_fails_with_that_reason() {
    let home = Home::new();
    let found = closed_to_the_daemon(&home.path().join(".config"), || home.look());
    assert_eq!(found, unreadable(".config/gcloud"));
}

#[test]
fn a_link_that_cannot_be_followed_fails() {
    let home = Home::new();
    let shut = home.path().join("shut");
    home.link(".aws/key", home.file("shut/inner/key"));
    let found = closed_to_the_daemon(&shut, || home.look());
    assert_eq!(
        found,
        Err("the link ~/.aws/key cannot be followed, so where it leads cannot be known".into())
    );
}

#[test]
fn a_credential_file_that_cannot_be_opened_passes_because_none_is_opened() {
    let home = Home::new();
    let key = home.file(".aws/credentials");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o000)).unwrap();
    home.link(".kube/key", &key);
    let pipe = home.path().join(".ssh/pipe");
    nix::unistd::mkfifo(&pipe, nix::sys::stat::Mode::S_IRWXU).unwrap();
    assert_eq!(home.look(), Ok(()));
}

#[test]
fn a_name_that_would_break_a_line_is_shown_without_it() {
    let home = Home::new();
    home.link(".aws/a\nb\u{1b}[31m", home.file("elsewhere/key"));
    assert_eq!(home.look(), leads_out(".aws/a\u{fffd}b\u{fffd}[31m"));
}

#[test]
fn the_same_link_is_named_each_time_when_there_are_several() {
    let home = Home::new();
    let target = home.file("elsewhere/key");
    for name in ["c", "a", "b"] {
        home.link(&format!(".aws/{name}"), &target);
    }
    for _ in 0..3 {
        assert_eq!(home.look(), leads_out(".aws/a"));
    }
}

#[tokio::test]
async fn the_check_puts_its_reason_first_and_passes_once_the_link_is_gone() {
    let home = Home::new();
    let check = home.check();
    assert_eq!(check.run().await, Ok(()));
    let link = home.link(".aws/credentials", home.file("dotfiles/hidden-name"));
    assert_eq!(
        check.run().await,
        Err(format!(
            "{CREDENTIALS_REASON}: the link ~/.aws/credentials leads out to a place the sandbox does not close"
        ))
    );
    std::fs::remove_file(link).unwrap();
    assert_eq!(check.run().await, Ok(()));
}

fn signed_in(home: &Home, account: PathBuf) -> LinkCheck {
    let store = Store::open(home.path().join("foundry.db")).unwrap();
    let login = Login::new(Vec::new(), None);
    login.hold(
        MachineId::random(),
        Arc::new(std::sync::Mutex::new(store)),
        Some(account),
    );
    LinkCheck::new(
        Some(home.path().as_os_str().to_owned()),
        home.data(),
        Arc::new(login),
        Arc::default(),
    )
}

#[tokio::test]
async fn the_check_asks_for_the_account_folders_it_judges_by() {
    let home = Home::new();
    let check = signed_in(&home, home.path().join("accounts/one"));
    home.link(".aws/key", home.file("accounts/one/.credentials.json"));
    assert_eq!(check.run().await, Ok(()));
    home.link(".aws/settings", home.file("accounts/one/settings.json"));
    let why = leads_out(".aws/settings").unwrap_err();
    assert_eq!(
        check.run().await,
        Err(format!("{CREDENTIALS_REASON}: {why}"))
    );
}

#[tokio::test]
async fn account_folders_that_cannot_be_listed_fail_the_check() {
    let home = Home::new();
    let check = signed_in(&home, home.path().join("accounts/one"));
    rusqlite::Connection::open(home.path().join("foundry.db"))
        .unwrap()
        .execute_batch("DROP TABLE settings")
        .unwrap();
    assert_eq!(
        check.run().await,
        Err(format!(
            "{CREDENTIALS_REASON}: its account folders cannot be read"
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_look_that_does_not_end_fails_and_no_second_one_starts_beside_it() {
    let home = Home::new();
    let walking: Arc<tokio::sync::Mutex<()>> = Arc::default();
    let check = LinkCheck::new(
        Some(home.path().as_os_str().to_owned()),
        home.data(),
        Arc::new(Login::new(Vec::new(), None)),
        walking.clone(),
    );
    let held = walking.lock().await;
    assert_eq!(
        check.run().await,
        Err(format!(
            "{CREDENTIALS_REASON}: its credential folders were not read in 30 seconds"
        ))
    );
    drop(held);
    assert_eq!(check.run().await, Ok(()));
}
