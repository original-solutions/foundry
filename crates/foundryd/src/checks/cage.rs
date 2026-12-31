use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub(super) const FOLDER: &str = "/check";
pub(super) const CHECKOUT: &str = "/checkout";
pub(super) const DIFF: &str = "/diff";
pub(super) const HOME: &str = "/home/check";
pub(super) const TEMP: &str = "/tmp";
pub(super) const PATH: &str = "/usr/local/bin:/usr/bin:/bin";

const STARTER: &str = "/run/foundryd";
const PROXY: &str = "/run/proxy";
const TEMP_BYTES: &str = "1073741824";

const ROOT_FOLDERS: [&str; 6] = ["bin", "sbin", "lib", "lib32", "lib64", "libx32"];

const SYSTEM_FILES: [&str; 6] = [
    "/etc/ld.so.cache",
    "/etc/alternatives",
    "/etc/ssl/certs",
    "/etc/ssl/openssl.cnf",
    "/etc/pki/tls/certs",
    "/etc/pki/ca-trust/extracted",
];

const CLOSED: [&str; 4] = [
    "--unshare-user",
    "--unshare-all",
    "--die-with-parent",
    "--new-session",
];

pub(super) struct Cage<'a> {
    pub folder: &'a Path,
    pub checkout: &'a Path,
    pub diff: &'a Path,
    pub starter: &'a Path,
    pub proxy: Option<&'a Path>,
    pub run: &'a [String],
}

pub(super) fn arguments(cage: &Cage<'_>, root: &Path) -> Vec<OsString> {
    let mut told = Vec::new();
    say(&mut told, CLOSED);
    say(&mut told, ["--ro-bind", "/usr", "/usr"]);
    for name in ROOT_FOLDERS {
        let inside = format!("/{name}");
        if let Some(target) = linked(root, name) {
            say(&mut told, [OsStr::new("--symlink"), target.as_os_str()]);
            say(&mut told, [&inside]);
        } else if root.join(name).is_dir() {
            say(&mut told, ["--ro-bind", &inside, &inside]);
        }
    }
    for file in SYSTEM_FILES {
        say(&mut told, ["--ro-bind-try", file, file]);
    }
    say(&mut told, ["--proc", "/proc", "--dev", "/dev"]);
    for folder in [TEMP, HOME] {
        say(&mut told, ["--size", TEMP_BYTES, "--tmpfs", folder]);
    }
    let own = [
        (cage.folder, FOLDER),
        (cage.checkout, CHECKOUT),
        (cage.diff, DIFF),
        (cage.starter, STARTER),
    ];
    for (from, to) in own
        .into_iter()
        .chain(cage.proxy.map(|socket| (socket, PROXY)))
    {
        say(
            &mut told,
            [OsStr::new("--ro-bind"), from.as_os_str(), OsStr::new(to)],
        );
    }
    say(&mut told, ["--remount-ro", "/", "--chdir", FOLDER]);
    say(&mut told, ["--", STARTER, "check-start"]);
    if cage.proxy.is_some() {
        say(&mut told, ["--proxy", PROXY]);
    }
    say(&mut told, ["--"]);
    say(&mut told, cage.run);
    told
}

fn linked(root: &Path, name: &str) -> Option<PathBuf> {
    let link = root.join(name);
    if !link.is_symlink() {
        return None;
    }
    let target = link.canonicalize().ok()?;
    let inside = target.strip_prefix(root.canonicalize().ok()?).ok()?;
    Some(inside.to_owned())
}

fn say<W: AsRef<OsStr>>(told: &mut Vec<OsString>, words: impl IntoIterator<Item = W>) {
    told.extend(words.into_iter().map(|word| word.as_ref().to_owned()));
}
