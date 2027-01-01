use std::io;
use std::path::Path;

use crate::removal::gone;

const BUILD: &str = "build";

#[derive(Debug)]
pub(super) enum LastBuild {
    NeverRan,
    Ran(Option<String>),
}

pub(super) fn take_up(folder: &Path, last: &LastBuild) -> bool {
    let trusted = match last {
        LastBuild::NeverRan => true,
        LastBuild::Ran(None) => false,
        LastBuild::Ran(Some(build)) => {
            std::fs::read_to_string(folder.join(BUILD)).is_ok_and(|kept| kept == *build)
        }
    };
    if !trusted && let Err(error) = remove(folder) {
        tracing::warn!(%error, "what an earlier build kept about half typed lines was not removed");
        return false;
    }
    if let Err(error) = sign(folder) {
        tracing::warn!(%error, "which build keeps what is half typed was not written");
    }
    trusted
}

fn remove(folder: &Path) -> io::Result<()> {
    gone(std::fs::remove_file(folder.join(BUILD)))?;
    gone(std::fs::remove_dir_all(folder))
}

fn sign(folder: &Path) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join(BUILD), env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const THIS: &str = env!("CARGO_PKG_VERSION");

    struct Marks {
        _dir: tempfile::TempDir,
        folder: std::path::PathBuf,
    }

    impl Marks {
        fn kept_by(build: Option<&str>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("clear-lines");
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("mark"), "").unwrap();
            if let Some(build) = build {
                std::fs::write(folder.join(BUILD), build).unwrap();
            }
            Self { _dir: dir, folder }
        }

        fn after(&self, last: &LastBuild) -> bool {
            let trusted = take_up(&self.folder, last);
            assert_eq!(self.folder.join("mark").exists(), trusted);
            assert_eq!(self.build(), THIS);
            trusted
        }

        fn build(&self) -> String {
            std::fs::read_to_string(self.folder.join(BUILD)).unwrap()
        }
    }

    fn ran(build: &str) -> LastBuild {
        LastBuild::Ran(Some(build.to_owned()))
    }

    #[test]
    fn marks_are_trusted_when_the_last_build_that_ran_kept_them() {
        assert!(Marks::kept_by(Some("0.0.1")).after(&ran("0.0.1")));
        assert!(Marks::kept_by(Some(THIS)).after(&ran(THIS)));
        assert!(Marks::kept_by(None).after(&LastBuild::NeverRan));
    }

    #[test]
    fn marks_are_removed_when_another_build_ran_after_the_one_that_kept_them() {
        assert!(!Marks::kept_by(Some(THIS)).after(&ran("0.0.1")));
        assert!(!Marks::kept_by(Some(THIS)).after(&LastBuild::Ran(None)));
        assert!(!Marks::kept_by(None).after(&ran(THIS)));
    }

    #[test]
    fn a_first_start_with_no_folder_makes_one() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("clear-lines");

        assert!(!take_up(&folder, &ran("0.0.1")));

        assert_eq!(std::fs::read_to_string(folder.join(BUILD)).unwrap(), THIS);
    }

    #[test]
    fn marks_that_cannot_be_removed_are_not_trusted_and_not_signed() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("clear-lines");
        std::fs::write(&folder, "not a folder").unwrap();

        assert!(!take_up(&folder, &ran(THIS)));

        assert_eq!(std::fs::read_to_string(&folder).unwrap(), "not a folder");
    }
}
