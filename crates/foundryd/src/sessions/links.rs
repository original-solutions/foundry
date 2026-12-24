use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::claude::{self, Login, NOT_SEARCHED, searched_credentials};
use crate::process::PROBE_LIMIT;
use crate::sandbox::CREDENTIALS_REASON;

#[cfg(test)]
mod tests;

pub(super) const OPENED: [&str; 6] = [
    claude::CACHE,
    "clones",
    "worktrees",
    "sessions",
    crate::git_auth::ASKPASS,
    crate::skills::hub::STAGE,
];

const NOT_FINISHED: &str = "the look for links in its credential folders did not finish";

#[derive(Clone)]
pub(crate) struct LinkCheck {
    home: Option<OsString>,
    data: PathBuf,
    login: Arc<Login>,
    walking: Arc<tokio::sync::Mutex<()>>,
}

impl LinkCheck {
    pub(crate) fn new(
        home: Option<OsString>,
        data: PathBuf,
        login: Arc<Login>,
        walking: Arc<tokio::sync::Mutex<()>>,
    ) -> Self {
        Self {
            home,
            data,
            login,
            walking,
        }
    }

    pub(crate) async fn run(&self) -> Result<(), String> {
        tokio::time::timeout(PROBE_LIMIT, self.look())
            .await
            .unwrap_or_else(|_| {
                Err(format!(
                    "its credential folders were not read in {} seconds",
                    PROBE_LIMIT.as_secs()
                ))
            })
            .map_err(|why| format!("{CREDENTIALS_REASON}: {why}"))
    }

    async fn look(&self) -> Result<(), String> {
        let home = crate::skills::hub::service_home(self.home.clone())
            .ok_or("its home folder is not known")?;
        let accounts = self.login.config_dirs().await.map_err(|error| {
            tracing::debug!(%error, "the account folders cannot be read");
            "its account folders cannot be read"
        })?;
        let data = self.data.clone();
        let walking = self.walking.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _walking = walking;
            look_in(&home, &data, &accounts)
        })
        .await
        .unwrap_or_else(|_| Err(NOT_FINISHED.to_owned()))
    }
}

struct Closed {
    paths: Vec<PathBuf>,
    data: Option<PathBuf>,
    opened: Vec<PathBuf>,
}

impl Closed {
    fn of(home: &Path, data: &Path, accounts: &[PathBuf]) -> Self {
        let real = |path: PathBuf| std::fs::canonicalize(path).ok();
        Self {
            paths: claude::credential_paths(home, accounts)
                .into_iter()
                .filter_map(real)
                .collect(),
            data: real(data.to_path_buf()),
            opened: OPENED
                .iter()
                .filter_map(|part| real(data.join(part)))
                .collect(),
        }
    }

    fn holds(&self, target: &Path) -> bool {
        let under = |path: &PathBuf| target.starts_with(path);
        !self.opened.iter().any(under) && self.paths.iter().chain(&self.data).any(under)
    }
}

fn look_in(home: &Path, data: &Path, accounts: &[PathBuf]) -> Result<(), String> {
    let closed = Closed::of(home, data, accounts);
    for folder in searched_credentials() {
        let shown = PathBuf::from(folder);
        match std::fs::canonicalize(home.join(folder)) {
            Ok(real) => look_in_folder(shown, real, &closed)?,
            Err(error) if leads_to_nothing(&error) => {}
            Err(_) => return Err(unreadable(&shown)),
        }
    }
    Ok(())
}

fn look_in_folder(shown: PathBuf, real: PathBuf, closed: &Closed) -> Result<(), String> {
    let mut folders = vec![(shown, real)];
    while let Some((shown, real)) = folders.pop() {
        let entries = match std::fs::read_dir(&real) {
            Err(error) if leads_to_nothing(&error) => continue,
            read => read.and_then(Iterator::collect::<io::Result<Vec<_>>>),
        };
        let mut entries = entries.map_err(|_| unreadable(&shown))?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let shown_entry = shown.join(entry.file_name());
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) if leads_to_nothing(&error) => continue,
                Err(_) => return Err(unreadable(&shown)),
            };
            if kind.is_symlink() {
                judge(&shown_entry, &entry.path(), closed)?;
            } else if kind.is_dir() && !left_out(&shown_entry) {
                folders.push((shown_entry, entry.path()));
            }
        }
    }
    Ok(())
}

fn judge(shown: &Path, link: &Path, closed: &Closed) -> Result<(), String> {
    match std::fs::canonicalize(link) {
        Ok(target) if closed.holds(&target) => Ok(()),
        Ok(_) => Err(format!(
            "the link {} leads out to a place the sandbox does not close",
            in_home(shown)
        )),
        Err(error) if leads_to_nothing(&error) => Ok(()),
        Err(_) => Err(format!(
            "the link {} cannot be followed, so where it leads cannot be known",
            in_home(shown)
        )),
    }
}

fn left_out(shown: &Path) -> bool {
    NOT_SEARCHED.iter().any(|path| shown == Path::new(path))
}

fn leads_to_nothing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    ) || error.raw_os_error() == Some(nix::libc::ELOOP)
}

fn unreadable(folder: &Path) -> String {
    format!(
        "the folder {} cannot be read, so a link in it cannot be ruled out",
        in_home(folder)
    )
}

fn in_home(shown: &Path) -> String {
    let shown: String = shown
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_control() { '\u{fffd}' } else { c })
        .collect();
    format!("~/{shown}")
}
