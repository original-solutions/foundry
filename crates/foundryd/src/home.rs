use std::ffi::OsString;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 7433;

pub const NO_HOME: &str = "set FOUNDRY_HOME or HOME to say where the data directory is";

pub(crate) const BIN: &str = "bin";

pub(crate) const HOLD: &str = "foundry-hold";

pub(crate) fn hold_copy(home: &Path) -> PathBuf {
    home.join(BIN).join(HOLD)
}

pub fn home() -> Option<PathBuf> {
    home_from(std::env::var_os("FOUNDRY_HOME"), std::env::var_os("HOME"))
}

pub fn for_command(command: &str) -> Option<PathBuf> {
    let home = home();
    if home.is_none() {
        eprintln!("foundryd {command}: set FOUNDRY_HOME or HOME");
    }
    home
}

fn home_from(foundry_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    match foundry_home {
        Some(home) => Some(home.into()),
        None => home.map(|h| PathBuf::from(h).join(".local/share/foundry")),
    }
}

pub fn port() -> Result<u16, String> {
    port_from(std::env::var_os("FOUNDRY_PORT"))
}

fn port_from(value: Option<OsString>) -> Result<u16, String> {
    let Some(value) = value else {
        return Ok(DEFAULT_PORT);
    };
    value
        .to_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| {
            format!(
                "FOUNDRY_PORT is not a port number: {}",
                value.to_string_lossy()
            )
        })
}

#[derive(Debug, thiserror::Error)]
pub enum HomeError {
    #[error("{what}: {source}")]
    Io { what: String, source: io::Error },
    #[error(
        "the data directory {} is open to other users (mode {mode:o}); run `chmod 700 {}`",
        .home.display(),
        .home.display()
    )]
    Open { home: PathBuf, mode: u32 },
}

pub(crate) fn make_home(home: &Path) -> Result<(), HomeError> {
    let io_error = |doing: &str, source| HomeError::Io {
        what: format!("cannot {doing} {}", home.display()),
        source,
    };
    crate::private_folder::make(home).map_err(|error| io_error("make", error))?;
    let mode = std::fs::metadata(home)
        .map_err(|error| io_error("read", error))?
        .permissions()
        .mode()
        & 0o777;
    if mode & 0o077 != 0 {
        return Err(HomeError::Open {
            home: home.to_owned(),
            mode,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(text: &str) -> Option<OsString> {
        Some(OsString::from(text))
    }

    #[test]
    fn foundry_home_wins_over_home() {
        assert_eq!(
            home_from(os("/data/foundry"), os("/home/tom")),
            Some(PathBuf::from("/data/foundry"))
        );
    }

    #[test]
    fn without_foundry_home_the_data_directory_is_under_home() {
        assert_eq!(
            home_from(None, os("/home/tom")),
            Some(PathBuf::from("/home/tom/.local/share/foundry"))
        );
    }

    #[test]
    fn with_neither_set_there_is_no_data_directory() {
        assert_eq!(home_from(None, None), None);
    }

    #[test]
    fn the_port_defaults_to_7433() {
        assert_eq!(port_from(None), Ok(7433));
    }

    #[test]
    fn the_port_is_foundry_port_when_set() {
        assert_eq!(port_from(os("7500")), Ok(7500));
    }

    #[test]
    fn a_port_that_is_not_a_number_names_foundry_port() {
        let error = port_from(os("not-a-port")).unwrap_err();
        assert!(error.contains("FOUNDRY_PORT"), "{error}");
        assert!(error.contains("not-a-port"), "{error}");
    }

    #[test]
    fn the_data_directory_is_made_private() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("a/b");

        make_home(&home).unwrap();

        let mode = std::fs::metadata(&home).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_wider_existing_data_directory_is_refused_and_left_as_it_is() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        std::fs::create_dir(&home).unwrap();
        for wider in [0o755, 0o750, 0o701] {
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(wider)).unwrap();

            let error = make_home(&home).unwrap_err().to_string();

            assert!(error.contains(&home.display().to_string()), "{error}");
            assert!(error.contains("chmod 700"), "{error}");
            let mode = std::fs::metadata(&home).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, wider, "{wider:o}");
        }
    }

    #[test]
    fn an_existing_private_data_directory_is_used() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();

        make_home(&home).unwrap();
    }
}
