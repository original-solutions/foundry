mod machine;
mod queue;
mod report;
mod request;
mod rules;
pub(crate) mod terminal;
mod turn;
mod wrapper;

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::ExitCode;

pub use report::Waiting;
pub(crate) use rules::Place;

pub fn held_command(mut arguments: impl Iterator<Item = OsString>) -> Option<Vec<OsString>> {
    let program = arguments.next()?;
    (Path::new(&program).file_name() == Some(OsStr::new(crate::home::HOLD)))
        .then(|| arguments.collect())
}

pub fn hold(command: &[OsString]) -> ExitCode {
    wrapper::run(command)
}

pub fn command() -> ExitCode {
    report::command()
}

pub fn waiting(data: &Path) -> Waiting {
    report::waiting(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(arguments: &[&str]) -> Option<Vec<OsString>> {
        held_command(arguments.iter().map(OsString::from))
    }

    #[test]
    fn only_the_name_it_is_started_under_makes_it_the_wrapper() {
        let command = Some(vec!["rustc".into(), "-vV".into()]);
        assert_eq!(held(&["/home/a/bin/foundry-hold", "rustc", "-vV"]), command);
        assert_eq!(held(&["foundry-hold", "rustc", "-vV"]), command);
        assert_eq!(held(&["foundry-hold"]), Some(Vec::new()));
        assert_eq!(held(&["foundryd", "foundry-hold", "rustc"]), None);
        assert_eq!(held(&["/foundry-hold/foundryd", "rustc"]), None);
        assert_eq!(held(&[]), None);
    }
}
