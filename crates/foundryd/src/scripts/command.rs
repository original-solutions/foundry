use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

use foundry_proto::script::{SCRIPT_KIND, ScriptManifest};
use serde_json::Value;

use super::manifest;
use super::starts::{self, Outcome, Start};
use super::trial::{indented, plain};
use crate::checks::kept::{self, CHECKS, Packaged, SCRIPTS, Shelf};
use crate::checks::package::{Package, manifest_in};
use crate::secrets::{self, Secrets, plugin_prefix, plugin_secret};

const AGREED: &str = "This check is given the code, the issue's text and the secrets you set for \
                      it. What it finds is posted on the pull request, and it can put any of \
                      these there.";
pub(super) const NO_SANDBOX: &str =
    "This script runs as you, with no sandbox. It can read and change anything you can.";
const AGREED_NETWORK: &str = "It can also send them to anyone.";

pub fn add_command(folder: &Path, yes: bool) -> ExitCode {
    ran("plugin add", |home, secrets, input, out| {
        add(home, secrets, folder, yes, input, out)
    })
}

pub fn list_command() -> ExitCode {
    ran("plugin list", |home, secrets, _, out| {
        list(home, secrets, out)
    })
}

pub fn remove_command(name: &str, yes: bool) -> ExitCode {
    ran("plugin remove", |home, secrets, input, out| {
        remove(home, secrets, name, yes, input, out)
    })
}

pub fn log_command(name: &str) -> ExitCode {
    ran("plugin log", |home, _, _, out| log(home, name, out))
}

fn ran(
    command: &'static str,
    run: impl FnOnce(&Path, &dyn Secrets, &mut dyn BufRead, &mut dyn Write) -> Result<(), String>,
) -> ExitCode {
    let Some(home) = crate::home::for_command(command) else {
        return ExitCode::FAILURE;
    };
    let done = secrets::for_this_machine(&home)
        .map_err(|error| error.to_string())
        .and_then(|secrets| {
            run(
                &home,
                &*secrets,
                &mut io::stdin().lock(),
                &mut io::stdout().lock(),
            )
        });
    ended(command, done)
}

pub(super) fn ended(command: &str, done: Result<(), String>) -> ExitCode {
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("foundryd {command}: {why}");
            ExitCode::FAILURE
        }
    }
}

struct Asked {
    yes: bool,
    network: Option<bool>,
    agreed: String,
}

fn kept(home: &Path, shelf: &Shelf) -> Result<kept::Kept, String> {
    kept::kept_on(home, shelf)
        .map_err(|error| format!("the kept {}s cannot be read: {error}", shelf.noun))
}

fn is_script(manifest: &[u8]) -> bool {
    serde_json::from_slice::<Value>(manifest).is_ok_and(|manifest| manifest["kind"] == SCRIPT_KIND)
}

fn add(
    home: &Path,
    secrets: &dyn Secrets,
    folder: &Path,
    yes: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    let manifest = manifest_in(folder)?;
    if is_script(&manifest) {
        let script = manifest::parse(&manifest)?;
        let asked = Asked {
            yes,
            network: None,
            agreed: NO_SANDBOX.to_owned(),
        };
        return keep(home, secrets, folder, &script, &asked, input, out);
    }
    let check = Package::parse(&manifest)?;
    let asked = Asked {
        yes,
        network: Some(check.network),
        agreed: if check.network {
            format!("{AGREED} {AGREED_NETWORK}")
        } else {
            AGREED.to_owned()
        },
    };
    keep(home, secrets, folder, &check, &asked, input, out)
}

fn keep<P: Packaged>(
    home: &Path,
    secrets: &dyn Secrets,
    folder: &Path,
    package: &P,
    asked: &Asked,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    let digest = kept::digest_as::<P>(folder)?;
    let (name, version) = (package.name(), package.version());
    kept::name_is_free::<P>(home, name)?;
    if kept(home, &P::SHELF)?
        .copies
        .iter()
        .any(|copy| copy.digest == digest && copy.read::<P>().as_ref() == Ok(package))
    {
        return say(
            out,
            &format!("{name} {version} is already kept as {digest}\n"),
        );
    }
    say(out, &shown(package, &digest, asked))?;
    let question = format!("Keep this {} on this machine?", P::SHELF.noun);
    if !asked.yes && !agreed(&question, input, out)? {
        return Err("nothing was kept".to_owned());
    }
    kept::add(home, folder, package, &digest)?;
    let mut said = format!("{name} {version} is kept as {digest}\n");
    if !package.secrets().is_empty() {
        said.push_str(&unset(package, secrets));
    }
    say(out, &said)
}

fn unset<P: Packaged>(package: &P, secrets: &dyn Secrets) -> String {
    let held = match secrets.names() {
        Ok(held) => held,
        Err(error) => return format!("whether its secrets are set cannot be read: {error}\n"),
    };
    package
        .secrets()
        .iter()
        .map(|secret| (secret, plugin_secret(package.name(), secret)))
        .filter(|(_, stored)| !held.contains(stored))
        .map(|(secret, stored)| format!("set {secret} with `foundryd secret set {stored}`\n"))
        .collect()
}

fn log(home: &Path, name: &str, out: &mut dyn Write) -> Result<(), String> {
    let mut starts = Vec::new();
    if secrets::is_plugin_name(name) {
        starts = starts::last(home, name)
            .map_err(|error| format!("the starts of {name} cannot be read: {error}"))?;
    }
    if starts.is_empty() {
        return Err("no script of that name was started on this machine".to_owned());
    }
    let said: Vec<String> = starts.iter().rev().map(told).collect();
    say(out, &said.join("\n"))
}

fn told(start: &Start) -> String {
    let at = i64::try_from(start.at.0)
        .ok()
        .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
        .map_or_else(String::new, |at| format!("{at:.0}"));
    let (how, log) = match &start.ended {
        None => ("still running".to_owned(), String::new()),
        Some(ended) => {
            let took = ended.at.0.saturating_sub(start.at.0);
            let after = format!("after {}.{} s", took / 1000, took % 1000 / 100);
            let how = match &ended.outcome {
                Outcome::Answered(answer) => format!("answered {after}: {answer}"),
                Outcome::Failed(why) => format!("failed {after}: {why}"),
                Outcome::Stopped => format!("stopped by Foundry {after}"),
            };
            (how, indented(&plain(&ended.log), 2))
        }
    };
    format!(
        "{at}  {} of {}  version {} ({})\n{}\n{log}",
        start.event,
        start.run,
        plain(&start.version),
        start.digest,
        plain(&how),
    )
}

fn shown<P: Packaged>(package: &P, digest: &str, asked: &Asked) -> String {
    let command: Vec<String> = package
        .run()
        .iter()
        .map(|part| format!("{part:?}"))
        .collect();
    let secrets = if package.secrets().is_empty() {
        "none".to_owned()
    } else {
        package.secrets().join(", ")
    };
    let network = match asked.network {
        Some(true) => "network: yes\n",
        Some(false) => "network: no\n",
        None => "",
    };
    format!(
        "name: {}\nversion: {}\ndigest: {digest}\ncommand: {}\n{network}secrets: {secrets}\n\n\
         {}\n",
        package.name(),
        package.version(),
        command.join(" "),
        asked.agreed,
    )
}

fn agreed(question: &str, input: &mut dyn BufRead, out: &mut dyn Write) -> Result<bool, String> {
    say(out, &format!("{question} [y/N] "))?;
    let mut answer = String::new();
    input
        .read_line(&mut answer)
        .map_err(|error| format!("the answer cannot be read: {error}"))?;
    let answer = answer.trim();
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

pub(super) fn say(out: &mut dyn Write, text: &str) -> Result<(), String> {
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| format!("the output cannot be written: {error}"))
}

fn list(home: &Path, secrets: &dyn Secrets, out: &mut dyn Write) -> Result<(), String> {
    let (checks, scripts) = (kept(home, &CHECKS)?, kept(home, &SCRIPTS)?);
    if checks.is_empty() && scripts.is_empty() {
        return say(out, "no checks are kept on this machine\n");
    }
    let held = secrets.names().map_err(|error| error.to_string())?;
    if scripts.is_empty() {
        return say(out, &listed::<Package>(checks, &held));
    }
    let mut said = String::new();
    if !checks.is_empty() {
        said.push_str(&format!("checks:\n{}\n", listed::<Package>(checks, &held)));
    }
    said.push_str("scripts:\n");
    said.push_str(&listed::<ScriptManifest>(scripts, &held));
    say(out, &said)
}

fn listed<P: Packaged>(kept: kept::Kept, held: &[String]) -> String {
    let mut said = String::new();
    for copy in kept.copies {
        let (name, digest) = (&copy.name, &copy.digest);
        match copy.read::<P>() {
            Ok(package) => {
                said.push_str(&format!("{name} {} {digest}\n", package.version()));
                for secret in package.secrets() {
                    let set = held.contains(&plugin_secret(name, secret));
                    let set = if set { "set" } else { "not set" };
                    said.push_str(&format!("  {secret}: {set}\n"));
                }
            }
            Err(why) => said.push_str(&format!("{name} {digest}\n  not used: {why}\n")),
        }
    }
    for kept::Unread { name, why } in kept.unread {
        said.push_str(&format!("{name}\n  not used: {why}\n"));
    }
    said
}

fn remove(
    home: &Path,
    secrets: &dyn Secrets,
    name: &str,
    yes: bool,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    let (checks, scripts) = (kept(home, &CHECKS)?, kept(home, &SCRIPTS)?);
    let digests = checks
        .copies
        .iter()
        .chain(&scripts.copies)
        .filter(|copy| copy.name == name)
        .count();
    let unread = checks
        .unread
        .into_iter()
        .chain(scripts.unread)
        .find(|unread| unread.name == name);
    let prefix = plugin_prefix(name);
    let held: Vec<String> = secrets
        .names()
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|held| held.starts_with(&prefix))
        .collect();
    if digests == 0 && unread.is_none() && held.is_empty() {
        return Err("no check of that name, and no script, is kept on this machine".to_owned());
    }
    let versions = unread.map_or_else(|| format!("{digests} kept"), |unread| unread.why);
    say(
        out,
        &format!("{name}: {versions}, {} of its secrets set\n", held.len()),
    )?;
    if !yes && !agreed("Remove every version of it and its secrets?", input, out)? {
        return Err("nothing was removed".to_owned());
    }
    for secret in &held {
        secrets.remove(secret).map_err(|error| error.to_string())?;
    }
    kept::remove(home, name)?;
    say(out, &format!("{name} is removed\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::digest;
    use crate::checks::kept::tests::{add_package, package};
    use crate::secrets::{MemorySecrets, SecretsError};

    struct Case {
        home: tempfile::TempDir,
        source: tempfile::TempDir,
        secrets: MemorySecrets,
    }

    fn case() -> Case {
        let source = tempfile::tempdir().unwrap();
        package(source.path(), "acme", "1.2.0");
        Case {
            home: tempfile::tempdir().unwrap(),
            source,
            secrets: MemorySecrets::default(),
        }
    }

    impl Case {
        fn add(&self, yes: bool, answer: &str) -> (Result<(), String>, String) {
            let mut out = Vec::new();
            let done = add(
                self.home.path(),
                &self.secrets,
                self.source.path(),
                yes,
                &mut answer.as_bytes(),
                &mut out,
            );
            (done, String::from_utf8(out).unwrap())
        }

        fn list(&self) -> String {
            let mut out = Vec::new();
            list(self.home.path(), &self.secrets, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        }

        fn remove(&self, name: &str, yes: bool, answer: &str) -> Result<(), String> {
            remove(
                self.home.path(),
                &self.secrets,
                name,
                yes,
                &mut answer.as_bytes(),
                &mut Vec::new(),
            )
        }

        fn kept(&self) -> usize {
            super::kept::kept(self.home.path()).unwrap().copies.len()
        }

        fn rewrite(&self, field: &str, value: serde_json::Value) {
            let path = self.source.path().join("plugin.json");
            let mut package: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            package[field] = value;
            std::fs::write(&path, package.to_string()).unwrap();
        }
    }

    #[test]
    fn add_shows_the_check_and_what_is_agreed_to_and_keeps_it_after_a_yes() {
        for answer in ["y\n", "yes\n", "Y\n", " YES \r\n"] {
            let case = case();
            let digest = digest(case.source.path()).unwrap();
            let (done, said) = case.add(false, answer);
            done.unwrap();
            assert_eq!(
                said,
                format!(
                    "name: acme\nversion: 1.2.0\ndigest: {digest}\ncommand: \"./check\" \
                     \"--all\"\nnetwork: yes\nsecrets: ACME_KEY\n\nThis check is given the code, \
                     the issue's text and the secrets you set for it. What it finds is posted on \
                     the pull request, and it can put any of these there. It can also send them \
                     to anyone.\nKeep this check on this machine? [y/N] acme 1.2.0 is kept as \
                     {digest}\nset ACME_KEY with `foundryd secret set plugin:acme:ACME_KEY`\n"
                )
            );
            assert_eq!(case.kept(), 1);
        }
    }

    #[test]
    fn anything_but_a_yes_keeps_nothing() {
        for answer in ["", "\n", "n\n", "no\n", "yep\n", "y y\n"] {
            let case = case();
            let (done, said) = case.add(false, answer);
            assert_eq!(done.unwrap_err(), "nothing was kept", "{answer:?}");
            assert!(said.contains("[y/N]"));
            assert_eq!(case.kept(), 0, "{answer:?}");
        }
    }

    #[test]
    fn yes_answers_for_a_script_and_still_shows_what_is_agreed_to() {
        let case = case();
        let (done, said) = case.add(true, "");
        done.unwrap();
        assert!(!said.contains("[y/N]"), "{said}");
        assert!(said.contains(AGREED), "{said}");
        assert_eq!(case.kept(), 1);
    }

    #[test]
    fn a_secret_that_is_set_is_not_asked_for_again() {
        let case = case();
        case.rewrite("secrets", serde_json::json!(["ACME_KEY", "OTHER_KEY"]));
        case.secrets.set("plugin:acme:ACME_KEY", "v").unwrap();
        let (_, said) = case.add(true, "");
        assert!(!said.contains("set ACME_KEY with"), "{said}");
        assert!(said.contains("set OTHER_KEY with"), "{said}");
    }

    struct UnreadList;

    impl Secrets for UnreadList {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _: &str, _: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: "secrets.json".into(),
            })
        }
    }

    #[test]
    fn add_says_when_it_cannot_read_whether_a_secret_is_set() {
        for (secrets, says) in [(vec!["ACME_KEY"], true), (vec![], false)] {
            let case = case();
            case.rewrite("secrets", serde_json::json!(secrets));
            let mut out = Vec::new();
            let source = case.source.path();
            let home = case.home.path();
            add(home, &UnreadList, source, true, &mut &b""[..], &mut out).unwrap();
            let said = String::from_utf8(out).unwrap();
            assert_eq!(case.kept(), 1);
            assert!(!said.contains("set ACME_KEY with"), "{said}");
            let cannot = said.contains("whether its secrets are set cannot be read: ");
            assert_eq!(cannot, says, "{said}");
        }
    }

    #[test]
    fn a_check_whose_folder_cannot_be_read_is_listed_and_can_be_removed() {
        use std::os::unix::fs::PermissionsExt as _;
        let case = case();
        add_package(case.home.path(), "closed", "1");
        let closed = case.home.path().join("plugins/closed");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let said = case.list();
        assert!(
            said.starts_with("closed\n  not used: its folder cannot be read: "),
            "{said}"
        );
        case.remove("closed", true, "").unwrap();
        assert_eq!(case.list(), "no checks are kept on this machine\n");
    }

    #[test]
    fn a_check_with_no_network_and_no_secrets_says_so_and_sends_nothing_to_anyone() {
        let case = case();
        case.rewrite("network", false.into());
        case.rewrite("secrets", serde_json::json!([]));
        let (_, said) = case.add(true, "");
        assert!(said.contains("network: no\nsecrets: none\n"), "{said}");
        assert!(!said.contains(AGREED_NETWORK), "{said}");
    }

    #[test]
    fn the_command_cannot_write_control_characters_on_the_terminal() {
        let case = case();
        case.rewrite(
            "run",
            serde_json::json!(["a\u{1b}[2J\nnetwork: no", "\u{202e}"]),
        );
        let (_, said) = case.add(true, "");
        assert!(
            said.contains("command: \"a\\u{1b}[2J\\nnetwork: no\" \"\\u{202e}\"\n"),
            "{said}"
        );
    }

    #[test]
    fn adding_what_is_kept_asks_nothing_and_a_package_that_is_wrong_is_refused() {
        let case = case();
        case.add(true, "").0.unwrap();
        let (done, said) = case.add(false, "");
        done.unwrap();
        assert!(said.starts_with("acme 1.2.0 is already kept as "), "{said}");
        assert!(!said.contains("[y/N]"), "{said}");
        case.rewrite("minutes", 31.into());
        let (done, said) = case.add(true, "");
        assert!(done.unwrap_err().contains("minutes"));
        assert_eq!(said, "");
        assert_eq!(case.kept(), 1);
    }

    #[test]
    fn list_shows_each_check_and_whether_its_secrets_are_set() {
        let case = case();
        assert_eq!(case.list(), "no checks are kept on this machine\n");
        let acme = add_package(case.home.path(), "acme", "1").digest;
        let other = add_package(case.home.path(), "other", "2");
        case.secrets.set("plugin:acme:ACME_KEY", "v").unwrap();
        assert_eq!(
            case.list(),
            format!(
                "acme 1 {acme}\n  ACME_KEY: set\nother 2 {}\n  ACME_KEY: not set\n",
                other.digest
            )
        );
        std::fs::write(other.folder.join("check"), "").unwrap();
        assert!(case.list().ends_with(&format!(
            "other {}\n  not used: it changed since it was added\n",
            other.digest
        )));
    }

    #[test]
    fn remove_takes_every_digest_and_the_secrets_of_that_check_only_after_a_yes() {
        let case = case();
        add_package(case.home.path(), "acme", "1");
        add_package(case.home.path(), "acme", "2");
        add_package(case.home.path(), "acme-2", "1");
        for name in [
            "plugin:acme:ACME_KEY",
            "plugin:acme:OLD",
            "plugin:acme-2:K",
            "vims",
        ] {
            case.secrets.set(name, "v").unwrap();
        }
        for answer in ["", "n\n"] {
            assert_eq!(
                case.remove("acme", false, answer).unwrap_err(),
                "nothing was removed"
            );
        }
        assert_eq!(case.kept(), 3);
        assert_eq!(case.secrets.names().unwrap().len(), 4);
        case.remove("acme", false, "y\n").unwrap();
        assert_eq!(case.kept(), 1);
        assert_eq!(case.secrets.names().unwrap(), ["plugin:acme-2:K", "vims"]);
        case.remove("acme-2", true, "").unwrap();
        assert_eq!(case.kept(), 0);
    }

    #[test]
    fn remove_takes_secrets_left_alone_and_refuses_a_name_nothing_is_kept_by() {
        let case = case();
        case.secrets.set("plugin:gone:K", "v").unwrap();
        case.remove("gone", true, "").unwrap();
        assert!(case.secrets.names().unwrap().is_empty());
        for name in ["gone", "", "..", "acme:"] {
            let why = case.remove(name, true, "").unwrap_err();
            assert!(why.contains("no check of that name"), "{why}");
        }
    }
}

#[cfg(test)]
mod script_tests;

#[cfg(test)]
mod log_tests;
