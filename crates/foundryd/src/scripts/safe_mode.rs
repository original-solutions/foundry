use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::command::{ended, say};

const WISH: &str = "scripts-safe-mode.json";
const TOLD: &str = "scripts-safe-mode-told.json";
const COMMAND: &str = "plugin safe-mode";
const LOOK_EVERY: Duration = Duration::from_millis(100);
const LOOKS: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Wish {
    pub(crate) id: Uuid,
    pub(crate) on: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Told {
    pub(crate) wish: Option<Uuid>,
    pub(crate) accepted: bool,
    pub(crate) here: bool,
    pub(crate) unconfirmed: Vec<String>,
    pub(crate) refused: Option<String>,
}

fn write(home: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    let path = home.join(name);
    let whole = path.with_extension(format!("{}.part", Uuid::new_v4()));
    fs::write(&whole, serde_json::to_vec(value)?)?;
    fs::rename(whole, path)
}

pub(crate) fn wish(home: &Path) -> Option<Wish> {
    let stopped = Wish {
        id: Uuid::nil(),
        on: true,
    };
    match fs::read(home.join(WISH)) {
        Ok(held) => Some(serde_json::from_slice(&held).unwrap_or(stopped)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(_) => Some(stopped),
    }
}

pub(crate) fn asks(home: &Path, on: bool) -> io::Result<Wish> {
    let wish = Wish {
        id: Uuid::new_v4(),
        on,
    };
    write(home, WISH, &wish).map(|()| wish)
}

pub(crate) fn told(home: &Path) -> Told {
    fs::read(home.join(TOLD))
        .ok()
        .and_then(|held| serde_json::from_slice(&held).ok())
        .unwrap_or_default()
}

pub(crate) fn tell(home: &Path, told: &Told) -> io::Result<()> {
    write(home, TOLD, told)
}

fn switch(home: &Path, on: bool, looks: u32, out: &mut dyn Write) -> Result<(), String> {
    let wish = asks(home, on).map_err(|error| format!("the switch cannot be written: {error}"))?;
    let mut seen = Told::default();
    for look in 0..looks {
        if look > 0 {
            thread::sleep(LOOK_EVERY);
        }
        seen = told(home);
        if seen.wish == Some(wish.id) && seen.accepted && seen.here && seen.unconfirmed.is_empty() {
            break;
        }
    }
    let (state, does) = if on {
        ("stopped", "stops")
    } else {
        ("allowed again", "allows")
    };
    if seen.wish != Some(wish.id) {
        return Err(format!(
            "the daemon on this machine did not answer. The switch is kept, and the daemon {does} \
             scripts by it when it next runs"
        ));
    }
    if seen.here {
        say(out, &format!("scripts are {state} on this machine\n"))?;
    }
    if !seen.accepted {
        let why = seen
            .refused
            .unwrap_or_else(|| "the acting coordinator has not answered".to_owned());
        say(
            out,
            &format!("the fleet does not have the switch yet: {why}. This machine tries again\n"),
        )?;
    }
    if !seen.unconfirmed.is_empty() {
        let names = seen.unconfirmed.join(", ");
        return say(out, &format!("not confirmed by: {names}\n"));
    }
    if seen.accepted && seen.here {
        return say(out, &format!("scripts are {state} on every machine\n"));
    }
    if on && !seen.here {
        return Err("a script on this machine has not ended yet".to_owned());
    }
    Ok(())
}

pub fn safe_mode_command(on: bool) -> ExitCode {
    let Some(home) = crate::home::for_command(COMMAND) else {
        return ExitCode::FAILURE;
    };
    ended(COMMAND, switch(&home, on, LOOKS, &mut io::stdout().lock()))
}

#[cfg(test)]
mod tests {
    use tempfile::{TempDir, tempdir};

    use super::*;

    fn said(
        home: &TempDir,
        on: bool,
        answer: impl Fn(Uuid) -> Told + Send + 'static,
    ) -> (Result<(), String>, String) {
        let path = home.path().to_owned();
        let before = wish(&path);
        let daemon = thread::spawn(move || {
            loop {
                match wish(&path) {
                    Some(held) if Some(held) != before => {
                        assert_eq!(held.on, on);
                        return tell(&path, &answer(held.id)).unwrap();
                    }
                    _ => thread::sleep(Duration::from_millis(1)),
                }
            }
        });
        let mut out = Vec::new();
        let done = switch(home.path(), on, 5, &mut out);
        daemon.join().unwrap();
        (done, String::from_utf8(out).unwrap())
    }

    fn all(id: Uuid) -> Told {
        Told {
            wish: Some(id),
            accepted: true,
            here: true,
            unconfirmed: Vec::new(),
            refused: None,
        }
    }

    #[test]
    fn on_and_off_say_what_every_machine_confirmed() {
        let home = tempdir().unwrap();
        for (on, state) in [(true, "stopped"), (false, "allowed again")] {
            let (done, said) = said(&home, on, all);
            done.unwrap();
            assert_eq!(
                said,
                format!(
                    "scripts are {state} on this machine\nscripts are {state} on every machine\n"
                )
            );
        }
    }

    #[test]
    fn the_machines_that_have_not_confirmed_are_named() {
        let home = tempdir().unwrap();
        let (done, said) = said(&home, true, |id| Told {
            unconfirmed: vec!["studio".to_owned(), "w2".to_owned()],
            ..all(id)
        });
        done.unwrap();
        assert_eq!(
            said,
            "scripts are stopped on this machine\nnot confirmed by: studio, w2\n"
        );
    }

    #[test]
    fn a_fleet_that_cannot_be_told_is_said_and_this_machine_is_stopped() {
        let home = tempdir().unwrap();
        let (done, said) = said(&home, true, |id| Told {
            accepted: false,
            refused: Some("no link is open".to_owned()),
            ..all(id)
        });
        done.unwrap();
        assert_eq!(
            said,
            "scripts are stopped on this machine\nthe fleet does not have the switch yet: no link \
             is open. This machine tries again\n"
        );
    }

    #[test]
    fn a_script_that_has_not_ended_here_is_a_failure() {
        let home = tempdir().unwrap();
        let (done, said) = said(&home, true, |id| Told {
            here: false,
            ..all(id)
        });
        assert_eq!(
            done.unwrap_err(),
            "a script on this machine has not ended yet"
        );
        assert_eq!(said, "");
    }

    #[test]
    fn a_daemon_that_does_not_answer_leaves_the_switch_for_its_next_start() {
        let home = tempdir().unwrap();
        tell(home.path(), &all(Uuid::nil())).unwrap();
        let error = switch(home.path(), true, 2, &mut Vec::new()).unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
        assert!(wish(home.path()).unwrap().on);
    }

    #[test]
    fn a_switch_that_cannot_be_read_stops_scripts() {
        let home = tempdir().unwrap();
        assert_eq!(wish(home.path()), None);
        fs::write(home.path().join(WISH), "{").unwrap();
        assert!(wish(home.path()).unwrap().on);
    }
}
