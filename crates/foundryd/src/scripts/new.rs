use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::process::ExitCode;

use super::command::{ended, say};
use crate::checks::package::FILE;
use crate::secrets::is_plugin_name;

const MAIN: &str = "main.py";

pub fn new_command(name: &str) -> ExitCode {
    ended("plugin new", new(name, &mut io::stdout().lock()))
}

pub(super) fn manifest(name: &str) -> String {
    include_str!("new/plugin.json").replace("NAME", name)
}

fn new(name: &str, out: &mut dyn Write) -> Result<(), String> {
    if !is_plugin_name(name) {
        return Err(format!(
            "name: must be {}",
            crate::checks::fields::NAME_RULE
        ));
    }
    let folder = Path::new(name);
    fs::create_dir(folder).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => format!("{name} is already there"),
        _ => format!("{name} cannot be made: {error}"),
    })?;
    if let Err(error) = write(folder, name) {
        let _ = fs::remove_dir_all(folder);
        return Err(format!("{name} cannot be written: {error}"));
    }
    say(
        out,
        &format!(
            "{name}/{FILE} says what the script is, and {name}/{MAIN} is what runs.\n\
             Try it: foundryd plugin try {name}\n\
             Keep it on this machine: foundryd plugin add {name}\n"
        ),
    )
}

fn write(folder: &Path, name: &str) -> io::Result<()> {
    for (file, mode, text) in [
        (FILE, 0o644, manifest(name)),
        (MAIN, 0o755, include_str!("new/main.py").to_owned()),
    ] {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(folder.join(file))?
            .write_all(text.as_bytes())?;
    }
    Ok(())
}
