//! `foundryd install` and `foundryd uninstall`: the launchd agent on macOS and the systemd
//! unit on Linux. Both keep the daemon running, start it again when it stops, and leave the
//! holders (and so every terminal) alone when the daemon stops.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use nix::unistd::{Uid, User};

use crate::home::make_home;
use crate::update::{self, UpdateError};

/// The launchd label, and so the plist's name.
const LABEL: &str = "io.github.original-solutions.foundryd";

/// The systemd unit's name.
const UNIT_NAME: &str = "foundryd.service";

/// Where `sudo` puts the unit.
const UNIT_PATH: &str = "/etc/systemd/system/foundryd.service";

const FROM_SHELL: [&str; 5] = [
    "PATH",
    "FOUNDRY_GATEWAY_URL",
    "FOUNDRY_GATEWAY_KEYS",
    "FOUNDRY_PORT",
    crate::claude_auth::CONFIG_DIR_VAR,
];

/// The binary that holds a terminal's child; it sits beside `foundryd`.
const HOLDER: &str = "foundry-holder";

/// How long `install` waits for launchd to let go of an agent it was told to remove.
const BOOTOUT_WAIT: Duration = Duration::from_secs(10);

/// How long one `launchctl` call may take.
const LAUNCHCTL_LIMIT: Duration = Duration::from_secs(30);

/// Why an install or uninstall failed.
#[derive(Debug, thiserror::Error)]
enum ServiceError {
    #[error("{}", crate::home::NO_HOME)]
    NoHome,
    #[error("HOME is not set")]
    NoUserHome,
    #[error(
        "run it as the user that will run the service, not root: Claude Code refuses its permission mode as root"
    )]
    Root,
    #[error("cannot tell which user this is")]
    NoUser,
    #[error("{0}")]
    Home(String),
    #[error("{0}")]
    Place(#[from] UpdateError),
    #[error("{what}: {source}")]
    Io { what: String, source: io::Error },
    #[error("{0}")]
    Command(String),
    #[error("this operating system has no supported service manager; only macOS and Linux do")]
    Unsupported,
    #[error(
        "cannot read the existing service file {path} ({why}). Fix it, or remove it and export the variables the service needs, then run install again"
    )]
    Unreadable { path: String, why: String },
}

/// Labels an I/O error with what was being done.
fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> ServiceError {
    let what = what.into();
    move |source| ServiceError::Io { what, source }
}

fn environment(
    lookup: impl Fn(&str) -> Option<String>,
    home: &Path,
    old: &[(String, String)],
) -> (Vec<(String, String)>, Vec<&'static str>) {
    let mut vars = vec![("FOUNDRY_HOME".to_string(), home.display().to_string())];
    let mut kept = Vec::new();
    for name in FROM_SHELL {
        if let Some(value) = lookup(name).filter(|value| !value.is_empty()) {
            vars.push((name.to_string(), value));
        } else if let Some((_, value)) = old
            .iter()
            .find(|(key, value)| key == name && !value.is_empty())
        {
            vars.push((name.to_string(), value.clone()));
            kept.push(name);
        }
    }
    (vars, kept)
}

fn set_var(vars: &mut Vec<(String, String)>, key: &str, value: String) {
    match vars.iter_mut().find(|(name, _)| name == key) {
        Some(slot) => slot.1 = value,
        None => vars.push((key.to_string(), value)),
    }
}

type Reader = fn(&str) -> Vec<(String, String)>;

struct OldService {
    path: PathBuf,
    vars: Vec<(String, String)>,
}

fn old_service(path: &Path, read: Reader) -> Result<OldService, ServiceError> {
    let unreadable = |why: String| ServiceError::Unreadable {
        path: path.display().to_string(),
        why,
    };
    let vars = match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(unreadable(error.to_string())),
        Ok(text) if text.starts_with("bplist") => {
            return Err(unreadable("it is a binary plist".to_string()));
        }
        Ok(text) => {
            let vars = read(&text);
            if !vars.iter().any(|(name, _)| name == "FOUNDRY_HOME") {
                return Err(unreadable("no FOUNDRY_HOME found in it".to_string()));
            }
            vars
        }
    };
    Ok(OldService {
        path: path.to_path_buf(),
        vars,
    })
}

fn unit_source(home: &Path, installed: &Path) -> PathBuf {
    match fs::File::open(installed) {
        Ok(_) => installed.to_path_buf(),
        Err(_) => home.join(UNIT_NAME),
    }
}

fn old_source(macos: bool, home: &Path, unit: &Path) -> Result<(PathBuf, Reader), ServiceError> {
    Ok(if macos {
        (plist_path()?, plist_environment)
    } else {
        (unit_source(home, unit), unit_environment)
    })
}

fn service_file(
    old: &OldService,
    home: &Path,
    lookup: impl Fn(&str) -> Option<String>,
    render: impl FnOnce(&[(String, String)]) -> Result<String, ServiceError>,
) -> Result<(String, String), ServiceError> {
    let (vars, kept) = environment(lookup, home, &old.vars);
    let note = kept
        .iter()
        .map(|name| {
            format!(
                "{name} is not set in this shell; kept it from the existing service file {}. To drop it, remove it there and run install again\n",
                old.path.display()
            )
        })
        .collect();
    Ok((render(&vars)?, note))
}

/// Escapes text for an XML string.
fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn unxml(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest.find(';').map(|end| (&rest[1..end], end + 1));
        let decoded = entity.and_then(|(name, _)| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| name.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        });
        match (decoded, entity) {
            (Some(c), Some((_, len))) => {
                out.push(c);
                rest = &rest[len..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn plist_environment(text: &str) -> Vec<(String, String)> {
    let mut vars = Vec::new();
    let Some(dict) = text
        .split_once("<key>EnvironmentVariables</key>")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix("<dict>"))
        .and_then(|rest| rest.split_once("</dict>"))
        .map(|(dict, _)| dict)
    else {
        return vars;
    };
    let mut rest = dict;
    while let Some((key, after)) = rest
        .split_once("<key>")
        .and_then(|(_, after)| after.split_once("</key>"))
    {
        let after = after.trim_start();
        if let Some(after) = after.strip_prefix("<string/>") {
            set_var(&mut vars, &unxml(key), String::new());
            rest = after;
        } else if let Some((value, after)) = after
            .strip_prefix("<string>")
            .and_then(|after| after.split_once("</string>"))
        {
            set_var(&mut vars, &unxml(key), unxml(value));
            rest = after;
        } else {
            rest = after;
        }
    }
    vars
}

/// The launchd agent. `AbandonProcessGroup` keeps launchd from killing the holders when it
/// stops the daemon.
fn plist(program: &Path, env: &[(String, String)], log: &Path) -> String {
    let program = xml(&program.display().to_string());
    let log = xml(&log.display().to_string());
    let vars: String = env
        .iter()
        .map(|(key, value)| {
            format!(
                "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
                xml(key),
                xml(value)
            )
        })
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
\t<key>Label</key>\n\t<string>{LABEL}</string>\n\
\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{program}</string>\n\t\t<string>run</string>\n\t</array>\n\
\t<key>EnvironmentVariables</key>\n\t<dict>\n{vars}\t</dict>\n\
\t<key>RunAtLoad</key>\n\t<true/>\n\
\t<key>KeepAlive</key>\n\t<true/>\n\
\t<key>AbandonProcessGroup</key>\n\t<true/>\n\
\t<key>ThrottleInterval</key>\n\t<integer>10</integer>\n\
\t<key>StandardOutPath</key>\n\t<string>{log}</string>\n\
\t<key>StandardErrorPath</key>\n\t<string>{log}</string>\n\
</dict>\n\
</plist>\n"
    )
}

/// Quotes text for a systemd value inside double quotes.
fn systemd(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn systemd_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => {
                if let Some(next) = chars.next() {
                    word.get_or_insert_default().push(match next {
                        'n' => '\n',
                        'r' => '\r',
                        't' => '\t',
                        other => other,
                    });
                }
            }
            (Some(open), c) if c == open => quote = None,
            (Some(_), c) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

fn unspecified(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '%' && chars.next() != Some('%') {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

fn unit_environment(text: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    let mut service = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            service = line == "[Service]";
            continue;
        }
        let Some(value) = line
            .split_once('=')
            .filter(|(key, _)| service && key.trim() == "Environment")
            .map(|(_, value)| value.trim())
        else {
            continue;
        };
        if value.is_empty() {
            vars.clear();
            continue;
        }
        for word in systemd_words(value) {
            let Some((key, value)) = word.split_once('=') else {
                continue;
            };
            match unspecified(key).zip(unspecified(value)) {
                Some((key, value)) => set_var(&mut vars, &key, value),
                None => vars.retain(|(name, _)| *name != key),
            }
        }
    }
    vars
}

/// The systemd unit. It runs as `user`, never root, and `KillMode=process` keeps systemd from
/// killing the holders when it stops the daemon.
fn unit(program: &Path, env: &[(String, String)], user: &str) -> Result<String, ServiceError> {
    if user == "root" {
        return Err(ServiceError::Root);
    }
    let program = systemd(&program.display().to_string());
    let vars: String = env
        .iter()
        .map(|(key, value)| format!("Environment=\"{}\"\n", systemd(&format!("{key}={value}"))))
        .collect();
    Ok(format!(
        "[Unit]\n\
Description=Foundry daemon\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
User={user}\n\
ExecStart=\"{program}\" run\n\
{vars}\
Restart=always\n\
RestartSec=10\n\
KillMode=process\n\
OOMPolicy=continue\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n"
    ))
}

/// Puts `exe` and the holder beside it in `versions/<version>` and points `current` there,
/// and records the install: a version lower than the one `current` named is kept by refusing
/// the higher one. Returns the tag a go-back left refused. The version is staged outside the
/// update lock, unless `exe` already runs from it, and renamed in under it. The copy Rust
/// compiles wait behind is always put under the lock, before `current` moves.
fn place(home: &Path, exe: &Path, version: &str) -> Result<Option<String>, UpdateError> {
    let from = exe.parent().unwrap_or(Path::new("."));
    let holder = from.join(HOLDER);
    if !holder.is_file() {
        return Err(UpdateError::Missing(HOLDER));
    }
    let mut refused = None;
    // Runs under the update lock, before `current` moves, so `current` still names the
    // version this install replaces.
    let record = || {
        update::put_hold_copy(home, exe).map_err(|error| {
            io::Error::other(format!(
                "cannot put the copy that Rust compiles wait behind: {error}"
            ))
        })?;
        let before = update::current_version(home);
        refused = update::placed_by_hand(home, version, before.as_deref())?;
        Ok(())
    };
    let in_place = match (
        fs::canonicalize(from),
        fs::canonicalize(home.join("versions").join(version)),
    ) {
        (Ok(from), Ok(target)) => from == target,
        _ => false,
    };
    if in_place {
        update::commit_version(home, version, record)?;
        return Ok(refused);
    }
    let copy = |stage: &Path| {
        for (from, name) in [(exe, "foundryd"), (holder.as_path(), HOLDER)] {
            fs::copy(from, stage.join(name))
                .map_err(update::io_error(format!("cannot copy {}", from.display())))?;
        }
        Ok(())
    };
    update::place_version(home, version, copy, record)?;
    Ok(refused)
}

/// What `install` prints once the version is placed: where, and when it went back to a lower
/// version, which tag is refused.
fn placed_note(home: &Path, version: &str, refused: Option<&str>) -> String {
    let back = refused
        .map(|tag| format!("Went back to {version}; {tag} is refused until a higher tag ships.\n"))
        .unwrap_or_default();
    format!(
        "Placed version {version} in {}\n{back}",
        home.join("versions").display()
    )
}

/// Makes the data directory as `foundryd run` does (and refuses one other users can reach),
/// then places this version. Returns the tag a go-back left refused.
fn stage(home: &Path, exe: &Path, version: &str) -> Result<Option<String>, ServiceError> {
    make_home(home).map_err(|error| ServiceError::Home(error.to_string()))?;
    Ok(place(home, exe, version)?)
}

fn prepare(
    home: &Path,
    exe: &Path,
    version: &str,
    old: &Path,
    read: Reader,
) -> Result<(OldService, Option<String>), ServiceError> {
    let old = old_service(old, read)?;
    Ok((old, stage(home, exe, version)?))
}

/// Runs a `launchctl` call within its limit.
fn launchctl(args: &[&str]) -> Result<(), ServiceError> {
    update::run_bounded(Command::new("launchctl").args(args), LAUNCHCTL_LIMIT)
        .map(|_| ())
        .map_err(|error| ServiceError::Command(error.to_string()))
}

/// `gui/<uid>/<label>`, the launchd name of the agent.
fn launchd_target() -> String {
    format!("gui/{}/{LABEL}", Uid::current())
}

/// Where the launchd agent's plist lives.
fn plist_path() -> Result<PathBuf, ServiceError> {
    let home = std::env::var_os("HOME").ok_or(ServiceError::NoUserHome)?;
    Ok(PathBuf::from(home)
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist")))
}

/// Stops and removes the agent. A failure is ignored: it may not be loaded.
fn bootout() {
    let _ = launchctl(&["bootout", &launchd_target()]);
}

fn write_plist(
    path: &Path,
    home: &Path,
    log: &Path,
    old: &OldService,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, ServiceError> {
    let program = home.join("current/foundryd");
    let (text, note) = service_file(old, home, lookup, |vars| Ok(plist(&program, vars, log)))?;
    for dir in [path.parent(), log.parent()].into_iter().flatten() {
        fs::create_dir_all(dir).map_err(io_error(format!("cannot make {}", dir.display())))?;
    }
    fs::write(path, text).map_err(io_error(format!("cannot write {}", path.display())))?;
    Ok(format!(
        "{note}Installed the launchd agent {}\nIt runs {} and logs to {}",
        path.display(),
        program.display(),
        log.display()
    ))
}

#[cfg(any(target_os = "macos", test))]
pub(crate) const LOG_LIMIT: u64 = 64 * 1024 * 1024;

pub(crate) fn launchd_log(user_home: &Path) -> PathBuf {
    user_home.join("Library/Logs/foundry/foundryd.log")
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn move_aside_if_over(log: &Path, limit: u64) -> io::Result<bool> {
    let size = match fs::metadata(log) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if size <= limit {
        return Ok(false);
    }
    let mut older = log.as_os_str().to_owned();
    older.push(".1");
    fs::rename(log, PathBuf::from(older))?;
    OpenOptions::new().append(true).create(true).open(log)?;
    Ok(true)
}

fn install_macos(home: &Path, old: &OldService) -> Result<String, ServiceError> {
    let user_home = PathBuf::from(std::env::var_os("HOME").ok_or(ServiceError::NoUserHome)?);
    let log = launchd_log(&user_home);
    let path = plist_path()?;
    let message = write_plist(&path, home, &log, old, |n| std::env::var(n).ok())?;
    bootout();
    let started = Instant::now();
    while started.elapsed() < BOOTOUT_WAIT {
        if launchctl(&["print", &launchd_target()]).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    launchctl(&[
        "bootstrap",
        &format!("gui/{}", Uid::current()),
        &path.display().to_string(),
    ])?;
    Ok(message)
}

fn install_linux(home: &Path, old: &OldService) -> Result<String, ServiceError> {
    let user = User::from_uid(Uid::current())
        .ok()
        .flatten()
        .ok_or(ServiceError::NoUser)?
        .name;
    write_unit(home, &user, old, |n| std::env::var(n).ok())
}

fn write_unit(
    home: &Path,
    user: &str,
    old: &OldService,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<String, ServiceError> {
    let program = home.join("current/foundryd");
    let file = home.join(UNIT_NAME);
    let (text, note) = service_file(old, home, lookup, |vars| unit(&program, vars, user))?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&file)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .map_err(io_error(format!("cannot write {}", file.display())))?;
    Ok(format!(
        "{note}Wrote the systemd unit {file}\nInstall and start it with:\n  sudo install -m 644 {file} {UNIT_PATH}\n  sudo systemctl daemon-reload\n  sudo systemctl enable foundryd\n  sudo systemctl restart foundryd",
        file = file.display()
    ))
}

/// The data directory as the service will see it. A relative one is made absolute against
/// this shell's directory: the service starts elsewhere, and would read it from there.
fn service_home(home: Option<PathBuf>) -> Result<PathBuf, ServiceError> {
    let home = home.ok_or(ServiceError::NoHome)?;
    std::path::absolute(home).map_err(|_| ServiceError::NoHome)
}

fn do_install() -> Result<String, ServiceError> {
    let home = service_home(crate::home::home())?;
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return Err(ServiceError::Unsupported);
    }
    if Uid::current().is_root() {
        return Err(ServiceError::Root);
    }
    let exe = std::env::current_exe().map_err(io_error("cannot find this program"))?;
    let version = env!("CARGO_PKG_VERSION");
    let (source, read) = old_source(cfg!(target_os = "macos"), &home, Path::new(UNIT_PATH))?;
    let (old, refused) = prepare(&home, &exe, version, &source, read)?;
    let done = if cfg!(target_os = "macos") {
        install_macos(&home, &old)?
    } else {
        install_linux(&home, &old)?
    };
    Ok(format!(
        "{}{done}",
        placed_note(&home, version, refused.as_deref())
    ))
}

/// Removes `path`; one that is already gone is fine.
fn remove(path: &Path) -> Result<(), ServiceError> {
    crate::removal::gone(fs::remove_file(path))
        .map_err(io_error(format!("cannot remove {}", path.display())))
}

fn do_uninstall() -> Result<String, ServiceError> {
    let home = service_home(crate::home::home())?;
    let kept = format!(
        "The data directory {} and its versions are kept.",
        home.display()
    );
    if cfg!(target_os = "macos") {
        let path = plist_path()?;
        bootout();
        remove(&path)?;
        Ok(format!(
            "Removed the launchd agent {}\n{kept}",
            path.display()
        ))
    } else if cfg!(target_os = "linux") {
        let file = home.join(UNIT_NAME);
        remove(&file)?;
        Ok(format!(
            "Removed {}\nStop and remove the service with:\n  sudo systemctl disable --now foundryd\n  sudo rm {UNIT_PATH}\n  sudo systemctl daemon-reload\n{kept}",
            file.display()
        ))
    } else {
        Err(ServiceError::Unsupported)
    }
}

/// Prints the result and turns it into the exit code.
fn report(command: &str, result: Result<String, ServiceError>) -> ExitCode {
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("foundryd {command}: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `foundryd install`.
pub fn install() -> ExitCode {
    report("install", do_install())
}

/// `foundryd uninstall`.
pub fn uninstall() -> ExitCode {
    report("uninstall", do_uninstall())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt};

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn program() -> PathBuf {
        PathBuf::from("/data/foundry/current/foundryd")
    }

    #[test]
    fn the_plist_spares_child_processes_and_keeps_the_daemon_alive() {
        let text = plist(&program(), &env(&[]), Path::new("/logs/foundryd.log"));

        assert!(
            text.contains("<key>AbandonProcessGroup</key>\n\t<true/>"),
            "{text}"
        );
        assert!(text.contains("<key>KeepAlive</key>\n\t<true/>"), "{text}");
        assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"), "{text}");
        assert!(text.contains("<string>/data/foundry/current/foundryd</string>"));
        assert!(text.contains("<string>run</string>"));
        assert!(text.contains(LABEL));
        assert!(text.contains("<string>/logs/foundryd.log</string>"));
    }

    #[test]
    fn the_plist_carries_the_gateway_url_only_when_it_is_given() {
        let with = plist(
            &program(),
            &env(&[("FOUNDRY_GATEWAY_URL", "https://gw.example")]),
            Path::new("/l"),
        );
        let without = plist(&program(), &env(&[("FOUNDRY_HOME", "/h")]), Path::new("/l"));

        assert!(with.contains("<key>FOUNDRY_GATEWAY_URL</key>"));
        assert!(with.contains("<string>https://gw.example</string>"));
        assert!(!without.contains("FOUNDRY_GATEWAY_URL"));
        assert!(without.contains("<key>FOUNDRY_HOME</key>"));
    }

    #[test]
    fn the_plist_escapes_xml() {
        let text = plist(
            &program(),
            &env(&[("PATH", "/a&b:<c>\"'")]),
            Path::new("/l"),
        );

        assert!(text.contains("/a&amp;b:&lt;c&gt;&quot;&apos;"), "{text}");
    }

    #[test]
    fn the_unit_spares_child_processes_and_runs_as_the_user() {
        let text = unit(&program(), &env(&[]), "foundry").unwrap();

        assert!(text.contains("\nKillMode=process\n"), "{text}");
        assert!(text.contains("\nUser=foundry\n"), "{text}");
        assert!(text.contains("\nRestart=always\n"), "{text}");
        assert!(text.contains("\nExecStart=\"/data/foundry/current/foundryd\" run\n"));
        assert!(text.contains("WantedBy=multi-user.target"));
    }

    fn section<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
        text.lines()
            .skip_while(|line| *line != name)
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter(|line| !line.is_empty())
            .collect()
    }

    #[test]
    fn the_unit_keeps_running_when_the_kernel_kills_one_of_its_processes() {
        let text = unit(&program(), &env(&[]), "foundry").unwrap();

        let service = section(&text, "[Service]");
        for line in [
            "OOMPolicy=continue",
            "KillMode=process",
            "Restart=always",
            "RestartSec=10",
        ] {
            assert!(service.contains(&line), "{line} in [Service]: {text}");
        }
        assert_eq!(text.matches("OOMPolicy").count(), 1, "{text}");
        assert!(
            text.find("\n[Service]\n") < text.find("\n[Install]\n"),
            "{text}"
        );
    }

    #[test]
    fn writing_the_unit_over_one_with_no_oom_policy_adds_it_and_keeps_the_environment() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(UNIT_NAME);
        fs::write(
            &file,
            "[Unit]\n\
Description=Foundry daemon\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
User=foundry\n\
ExecStart=\"/data/foundry/current/foundryd\" run\n\
Environment=\"FOUNDRY_HOME=/data/foundry\"\n\
Environment=\"PATH=/old/bin:/usr/bin\"\n\
Environment=\"FOUNDRY_GATEWAY_URL=https://old.example\"\n\
Environment=\"FOUNDRY_PORT=7444\"\n\
Restart=always\n\
RestartSec=10\n\
KillMode=process\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n",
        )
        .unwrap();
        let old = old_service(&file, unit_environment).unwrap();

        write_unit(home.path(), "foundry", &old, shell(&[])).unwrap();

        let text = fs::read_to_string(&file).unwrap();
        let service = section(&text, "[Service]");
        for line in [
            "OOMPolicy=continue",
            "Environment=\"PATH=/old/bin:/usr/bin\"",
            "Environment=\"FOUNDRY_GATEWAY_URL=https://old.example\"",
            "Environment=\"FOUNDRY_PORT=7444\"",
        ] {
            assert!(service.contains(&line), "{line} in [Service]: {text}");
        }
    }

    #[test]
    fn the_unit_carries_the_gateway_url_only_when_it_is_given() {
        let with = unit(
            &program(),
            &env(&[("FOUNDRY_GATEWAY_URL", "https://gw.example")]),
            "foundry",
        )
        .unwrap();
        let without = unit(&program(), &env(&[("FOUNDRY_HOME", "/h")]), "foundry").unwrap();

        assert!(with.contains("\nEnvironment=\"FOUNDRY_GATEWAY_URL=https://gw.example\"\n"));
        assert!(!without.contains("FOUNDRY_GATEWAY_URL"));
        assert!(without.contains("Environment=\"FOUNDRY_HOME=/h\""));
    }

    #[test]
    fn the_unit_quotes_for_systemd() {
        let text = unit(
            &PathBuf::from("/d/100%/a\"b\\c/foundryd"),
            &env(&[("PATH", "/x%y\"z")]),
            "foundry",
        )
        .unwrap();

        assert!(
            text.contains("ExecStart=\"/d/100%%/a\\\"b\\\\c/foundryd\" run"),
            "{text}"
        );
        assert!(text.contains("Environment=\"PATH=/x%%y\\\"z\""), "{text}");
    }

    #[test]
    fn the_unit_escapes_line_breaks_in_a_value() {
        let text = unit(
            &program(),
            &env(&[("PATH", "/a\nUser=root\r/b")]),
            "foundry",
        )
        .unwrap();

        assert!(
            text.contains("\nEnvironment=\"PATH=/a\\nUser=root\\r/b\"\n"),
            "{text}"
        );
        assert!(!text.lines().any(|line| line == "User=root"), "{text}");
    }

    #[test]
    fn the_unit_refuses_root() {
        let error = unit(&program(), &env(&[]), "root").unwrap_err();

        assert!(error.to_string().contains("root"), "{error}");
    }

    #[test]
    fn the_environment_always_has_home_and_takes_the_listed_variables_when_set() {
        let lookup = |name: &str| match name {
            "PATH" => Some("/usr/bin".to_string()),
            "FOUNDRY_GATEWAY_URL" => Some("https://gw".to_string()),
            "FOUNDRY_PORT" => Some(String::new()),
            "HOME" => Some("/ignored".to_string()),
            _ => None,
        };

        let (vars, kept) = environment(lookup, Path::new("/data"), &[]);

        assert_eq!(
            vars,
            env(&[
                ("FOUNDRY_HOME", "/data"),
                ("PATH", "/usr/bin"),
                ("FOUNDRY_GATEWAY_URL", "https://gw"),
            ])
        );
        assert!(kept.is_empty(), "{kept:?}");
    }

    fn shell(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name: &str| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    fn render_plist(vars: &[(String, String)]) -> Result<String, ServiceError> {
        Ok(plist(&program(), vars, Path::new("/logs/foundryd.log")))
    }

    fn render_unit(vars: &[(String, String)]) -> Result<String, ServiceError> {
        unit(&program(), vars, "foundry")
    }

    const GATEWAY: &str = "https://gw.example/a?b=1&c=<2>%\"x'";

    type Renderer = fn(&[(String, String)]) -> Result<String, ServiceError>;

    fn from_file(
        path: &Path,
        lookup: impl Fn(&str) -> Option<String>,
        read: Reader,
        render: Renderer,
    ) -> (String, String) {
        let old = old_service(path, read).unwrap();
        service_file(&old, Path::new("/data"), lookup, render).unwrap()
    }

    fn kept_line(name: &str, file: impl std::fmt::Display) -> String {
        format!(
            "{name} is not set in this shell; kept it from the existing service file {file}. To drop it, remove it there and run install again\n"
        )
    }

    fn kinds() -> [(&'static str, Reader, Renderer); 2] {
        [
            ("agent.plist", plist_environment, render_plist),
            (UNIT_NAME, unit_environment, render_unit),
        ]
    }

    #[test]
    fn writing_the_unit_keeps_the_old_units_variable_and_says_so() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(UNIT_NAME);
        let old = env(&[
            ("FOUNDRY_HOME", "/old"),
            ("FOUNDRY_GATEWAY_URL", "https://old.example"),
        ]);
        fs::write(&file, render_unit(&old).unwrap()).unwrap();

        let old = old_service(&file, unit_environment).unwrap();

        let message =
            write_unit(home.path(), "foundry", &old, shell(&[("PATH", "/usr/bin")])).unwrap();

        let text = fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("\nEnvironment=\"FOUNDRY_GATEWAY_URL=https://old.example\"\n"),
            "{text}"
        );
        assert!(text.contains("\nEnvironment=\"PATH=/usr/bin\"\n"), "{text}");
        assert!(
            message.starts_with(&format!(
                "{}Wrote the systemd unit {}\n",
                kept_line("FOUNDRY_GATEWAY_URL", file.display()),
                file.display()
            )),
            "{message}"
        );
        assert!(!message.contains("old.example"), "{message}");
    }

    #[test]
    fn writing_the_plist_keeps_the_old_plists_variable_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("LaunchAgents/agent.plist");
        let log = dir.path().join("Logs/foundry/foundryd.log");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = env(&[
            ("FOUNDRY_HOME", "/old"),
            ("FOUNDRY_GATEWAY_URL", "https://old.example"),
        ]);
        fs::write(&path, render_plist(&old).unwrap()).unwrap();

        let old = old_service(&path, plist_environment).unwrap();

        let message = write_plist(
            &path,
            Path::new("/data"),
            &log,
            &old,
            shell(&[("PATH", "/usr/bin")]),
        )
        .unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            plist(
                Path::new("/data/current/foundryd"),
                &env(&[
                    ("FOUNDRY_HOME", "/data"),
                    ("PATH", "/usr/bin"),
                    ("FOUNDRY_GATEWAY_URL", "https://old.example"),
                ]),
                &log
            )
        );
        assert!(log.parent().unwrap().is_dir());
        assert_eq!(
            message,
            format!(
                "{kept}Installed the launchd agent {path}\nIt runs /data/current/foundryd and logs to {log}",
                kept = kept_line("FOUNDRY_GATEWAY_URL", path.display()),
                path = path.display(),
                log = log.display()
            )
        );
    }

    #[test]
    fn an_old_service_file_that_cannot_be_read_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let no_home = env(&[("FOUNDRY_GATEWAY_URL", "https://old")]);
        let cases: [(&str, Vec<u8>, Reader, &str); 6] = [
            (
                "binary.plist",
                b"bplist00\xff\xfe\x00".to_vec(),
                plist_environment,
                "valid UTF-8",
            ),
            (
                "text.plist",
                b"bplist00\x01".to_vec(),
                plist_environment,
                "binary plist",
            ),
            (
                "no-home.plist",
                render_plist(&no_home).unwrap().into_bytes(),
                plist_environment,
                "no FOUNDRY_HOME",
            ),
            (
                "cut.plist",
                b"<plist><dict><key>EnvironmentVariables</key><dict><key>FOUNDRY_HOME".to_vec(),
                plist_environment,
                "no FOUNDRY_HOME",
            ),
            (
                "no-home.service",
                render_unit(&no_home).unwrap().into_bytes(),
                unit_environment,
                "no FOUNDRY_HOME",
            ),
            (
                "locked.service",
                render_unit(&env(&[("FOUNDRY_HOME", "/old")]))
                    .unwrap()
                    .into_bytes(),
                unit_environment,
                "ermission denied",
            ),
        ];
        for (name, contents, read, why) in cases {
            let path = dir.path().join(name);
            fs::write(&path, contents).unwrap();
            if name.starts_with("locked") {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
            }

            let Err(error) = old_service(&path, read) else {
                panic!("{name} was read");
            };

            let message = error.to_string();
            assert!(
                matches!(&error, ServiceError::Unreadable { path: p, why: w } if *p == path.display().to_string() && w.contains(why)),
                "{name}: {message}"
            );
            assert!(
                message.ends_with(
                    "Fix it, or remove it and export the variables the service needs, then run install again"
                ),
                "{name}: {message}"
            );
        }
    }

    #[test]
    fn an_unreadable_old_service_file_stops_install_before_anything_is_placed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("data");
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        binaries(&bin, "one");
        let old = dir.path().join("agent.plist");
        fs::write(&old, b"bplist00\x01").unwrap();

        let refused = prepare(
            &home,
            &bin.join("foundryd"),
            "0.1.0",
            &old,
            plist_environment,
        );

        assert!(matches!(refused, Err(ServiceError::Unreadable { .. })));
        assert!(!home.exists());

        let vars = env(&[
            ("FOUNDRY_HOME", "/old"),
            ("FOUNDRY_GATEWAY_URL", "https://old"),
        ]);
        fs::write(&old, render_plist(&vars).unwrap()).unwrap();

        let (read, back) = prepare(
            &home,
            &bin.join("foundryd"),
            "0.1.0",
            &old,
            plist_environment,
        )
        .unwrap();

        assert_eq!(read.vars, vars);
        assert_eq!(back, None);
        assert!(home.join("versions").is_dir());
    }

    #[test]
    fn the_installed_unit_is_read_when_it_can_be_and_the_home_copy_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("data");
        let installed = dir.path().join("etc/foundryd.service");

        assert_eq!(unit_source(&home, &installed), home.join(UNIT_NAME));

        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, "[Service]\n").unwrap();

        assert_eq!(unit_source(&home, &installed), installed);

        fs::set_permissions(&installed, fs::Permissions::from_mode(0o000)).unwrap();

        assert_eq!(unit_source(&home, &installed), home.join(UNIT_NAME));
    }

    #[test]
    fn install_reads_the_plist_on_macos_and_the_installed_unit_on_linux() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("data");
        let installed = dir.path().join("foundryd.service");
        let vars = env(&[
            ("FOUNDRY_HOME", "/data"),
            ("FOUNDRY_GATEWAY_URL", "https://gw.example"),
        ]);

        assert_eq!(
            old_source(false, &home, &installed).unwrap().0,
            home.join(UNIT_NAME)
        );

        fs::write(&installed, render_unit(&vars).unwrap()).unwrap();

        let (path, read) = old_source(false, &home, &installed).unwrap();

        assert_eq!(path, installed);
        assert_eq!(read(&render_unit(&vars).unwrap()), vars);

        let (path, read) = old_source(true, &home, &installed).unwrap();

        assert_eq!(path, plist_path().unwrap());
        assert!(path.ends_with(format!("Library/LaunchAgents/{LABEL}.plist")));
        assert_eq!(read(&render_plist(&vars).unwrap()), vars);
    }

    #[test]
    fn writing_the_unit_keeps_the_installed_units_variable_and_names_that_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("data");
        fs::create_dir_all(&home).unwrap();
        let installed = dir.path().join("installed.service");
        let copy = env(&[("FOUNDRY_HOME", "/data")]);
        fs::write(home.join(UNIT_NAME), render_unit(&copy).unwrap()).unwrap();
        let live = env(&[
            ("FOUNDRY_HOME", "/data"),
            ("FOUNDRY_GATEWAY_URL", "https://hand.example"),
        ]);
        fs::write(&installed, render_unit(&live).unwrap()).unwrap();
        let old = old_service(&unit_source(&home, &installed), unit_environment).unwrap();

        let message = write_unit(&home, "foundry", &old, shell(&[("PATH", "/usr/bin")])).unwrap();

        let text = fs::read_to_string(home.join(UNIT_NAME)).unwrap();
        assert!(
            text.contains("\nEnvironment=\"FOUNDRY_GATEWAY_URL=https://hand.example\"\n"),
            "{text}"
        );
        assert!(
            message.starts_with(&format!(
                "{}Wrote the systemd unit {}\n",
                kept_line("FOUNDRY_GATEWAY_URL", installed.display()),
                home.join(UNIT_NAME).display()
            )),
            "{message}"
        );
        assert!(!message.contains("hand.example"), "{message}");
    }

    #[test]
    fn an_old_value_holding_a_line_break_is_kept_on_one_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(UNIT_NAME);
        fs::write(
            &path,
            "[Service]\nEnvironment=FOUNDRY_HOME=/old\nEnvironment=\"FOUNDRY_GATEWAY_URL=x\\nUser=root\"\n",
        )
        .unwrap();

        let (text, note) = from_file(&path, shell(&[]), unit_environment, render_unit);

        assert!(
            text.contains("\nEnvironment=\"FOUNDRY_GATEWAY_URL=x\\nUser=root\"\n"),
            "{text}"
        );
        assert!(!text.lines().any(|line| line == "User=root"), "{text}");
        assert!(note.starts_with("FOUNDRY_GATEWAY_URL "), "{note}");
        assert_eq!(note.lines().count(), 1, "{note}");
    }

    #[test]
    fn an_install_keeps_a_variable_the_old_plist_has_and_the_shell_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent.plist");
        let old = env(&[
            ("FOUNDRY_HOME", "/old"),
            ("PATH", "/old/bin"),
            ("FOUNDRY_GATEWAY_URL", GATEWAY),
            ("FOUNDRY_PORT", "4100"),
        ]);
        fs::write(&path, render_plist(&old).unwrap()).unwrap();

        let (text, note) = from_file(
            &path,
            shell(&[("PATH", "/usr/bin")]),
            plist_environment,
            render_plist,
        );

        let want = env(&[
            ("FOUNDRY_HOME", "/data"),
            ("PATH", "/usr/bin"),
            ("FOUNDRY_GATEWAY_URL", GATEWAY),
            ("FOUNDRY_PORT", "4100"),
        ]);
        assert_eq!(text, render_plist(&want).unwrap());
        let file = path.display();
        assert_eq!(
            note,
            kept_line("FOUNDRY_GATEWAY_URL", &file) + &kept_line("FOUNDRY_PORT", &file)
        );
        assert!(!note.contains("gw.example"), "{note}");
        assert!(!note.contains("4100"), "{note}");
    }

    #[test]
    fn an_install_keeps_a_variable_the_old_unit_has_and_the_shell_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(UNIT_NAME);
        let old = env(&[
            ("FOUNDRY_HOME", "/old"),
            ("FOUNDRY_GATEWAY_URL", GATEWAY),
            ("CLAUDE_CONFIG_DIR", "/home/f/.claude 2"),
        ]);
        fs::write(&path, render_unit(&old).unwrap()).unwrap();

        let (text, note) = from_file(
            &path,
            shell(&[("PATH", "/usr/bin")]),
            unit_environment,
            render_unit,
        );

        let want = env(&[
            ("FOUNDRY_HOME", "/data"),
            ("PATH", "/usr/bin"),
            ("FOUNDRY_GATEWAY_URL", GATEWAY),
            ("CLAUDE_CONFIG_DIR", "/home/f/.claude 2"),
        ]);
        assert_eq!(text, render_unit(&want).unwrap());
        let file = path.display();
        assert_eq!(
            note,
            kept_line("FOUNDRY_GATEWAY_URL", &file) + &kept_line("CLAUDE_CONFIG_DIR", &file)
        );
        assert!(!note.contains("gw.example"), "{note}");
    }

    #[test]
    fn a_variable_the_shell_sets_wins_over_the_old_service_file() {
        let dir = tempfile::tempdir().unwrap();
        for (name, read, render) in kinds() {
            let path = dir.path().join(name);
            let old = env(&[
                ("FOUNDRY_HOME", "/old"),
                ("PATH", "/old/bin"),
                ("FOUNDRY_GATEWAY_URL", "https://old"),
            ]);
            fs::write(&path, render(&old).unwrap()).unwrap();

            let (text, note) = from_file(
                &path,
                shell(&[("PATH", "/usr/bin"), ("FOUNDRY_GATEWAY_URL", "https://new")]),
                read,
                render,
            );

            let want = env(&[
                ("FOUNDRY_HOME", "/data"),
                ("PATH", "/usr/bin"),
                ("FOUNDRY_GATEWAY_URL", "https://new"),
            ]);
            assert_eq!(text, render(&want).unwrap(), "{name}");
            assert_eq!(note, "", "{name}");
        }
    }

    #[test]
    fn an_empty_shell_variable_counts_as_unset() {
        let dir = tempfile::tempdir().unwrap();
        for (name, read, render) in kinds() {
            let path = dir.path().join(name);
            let old = env(&[
                ("FOUNDRY_HOME", "/old"),
                ("FOUNDRY_GATEWAY_URL", "https://old"),
            ]);
            fs::write(&path, render(&old).unwrap()).unwrap();

            let (text, note) =
                from_file(&path, shell(&[("FOUNDRY_GATEWAY_URL", "")]), read, render);

            let want = env(&[
                ("FOUNDRY_HOME", "/data"),
                ("FOUNDRY_GATEWAY_URL", "https://old"),
            ]);
            assert_eq!(text, render(&want).unwrap(), "{name}");
            assert!(note.starts_with("FOUNDRY_GATEWAY_URL "), "{name}: {note}");
            assert_eq!(note.lines().count(), 1, "{name}: {note}");
        }
    }

    #[test]
    fn with_no_old_service_file_the_shell_alone_decides() {
        let dir = tempfile::tempdir().unwrap();
        for (name, read, render) in kinds() {
            let path = dir.path().join(name);

            let (text, note) = from_file(
                &path,
                shell(&[("PATH", "/usr/bin"), ("FOUNDRY_PORT", "")]),
                read,
                render,
            );

            let want = env(&[("FOUNDRY_HOME", "/data"), ("PATH", "/usr/bin")]);
            assert_eq!(text, render(&want).unwrap(), "{name}");
            assert_eq!(note, "", "{name}");
            assert!(!path.exists(), "{name}");
        }
    }

    #[test]
    fn an_empty_value_in_the_old_service_file_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(UNIT_NAME);
        fs::write(
            &path,
            "[Service]\nEnvironment=FOUNDRY_HOME=/old\nEnvironment=\"FOUNDRY_GATEWAY_URL=\"\nEnvironment=FOUNDRY_PORT=\n",
        )
        .unwrap();

        let (text, note) = from_file(&path, shell(&[]), unit_environment, render_unit);

        assert_eq!(
            text,
            render_unit(&env(&[("FOUNDRY_HOME", "/data")])).unwrap()
        );
        assert_eq!(note, "");
    }

    #[test]
    fn a_hand_edited_plist_gives_its_variables() {
        let text = "<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict>\
<key>Label</key><string>x</string>\
<key>ProgramArguments</key><array><string>/a</string></array>\
<key>EnvironmentVariables</key>\n  <dict>\n    <key>FOUNDRY_HOME</key>\n    <string>/h</string>\n\
    <key>COUNT</key>\n    <integer>1</integer>\n\
    <key>FOUNDRY_GATEWAY_URL</key>\n    <string>https:&#x2F;&#47;gw/?a=1&amp;b=&lt;2&gt; & c&bogus;</string>\n\
    <key>FOUNDRY_PORT</key>\n    <string/>\n\
  </dict>\n<key>StandardOutPath</key><string>/l</string>\n</dict></plist>\n";

        assert_eq!(
            plist_environment(text),
            env(&[
                ("FOUNDRY_HOME", "/h"),
                ("FOUNDRY_GATEWAY_URL", "https://gw/?a=1&b=<2> & c&bogus;"),
                ("FOUNDRY_PORT", ""),
            ])
        );
    }

    #[test]
    fn a_plist_with_no_environment_gives_none() {
        assert_eq!(plist_environment("<plist><dict></dict></plist>"), env(&[]));
        assert_eq!(plist_environment("bplist00\u{1}"), env(&[]));
    }

    #[test]
    fn a_hand_edited_unit_gives_its_variables_as_systemd_reads_them() {
        let text = "[Unit]\nDescription=x\nEnvironment=FOUNDRY_UNIT_SECTION=1\n\n[Service]\n\
Environment=FOUNDRY_PORT=4100 \"PATH=/a b:/c\"\n\
Environment='CLAUDE_CONFIG_DIR=/c\\'d'\n\
Environment=\"FOUNDRY_GATEWAY_URL=https://old\"\n\
Environment=\"FOUNDRY_GATEWAY_URL=https://gw/100%%\"\n\
Environment=\"FOUNDRY_HOME=/a\"\n\
Environment=\"FOUNDRY_HOME=%h/foundry\"\n\
Environment=\"FOUNDRY_TAB=a\\tb\\nc\"\n";

        assert_eq!(
            unit_environment(text),
            env(&[
                ("FOUNDRY_PORT", "4100"),
                ("PATH", "/a b:/c"),
                ("CLAUDE_CONFIG_DIR", "/c'd"),
                ("FOUNDRY_GATEWAY_URL", "https://gw/100%"),
                ("FOUNDRY_TAB", "a\tb\nc"),
            ])
        );
    }

    #[test]
    fn an_empty_environment_line_resets_the_units_variables() {
        let text = "[Service]\nEnvironment=FOUNDRY_PORT=4100\nEnvironment=\nEnvironment=PATH=/b\n";

        assert_eq!(unit_environment(text), env(&[("PATH", "/b")]));
    }

    #[test]
    fn a_unit_is_read_back_as_it_was_written() {
        let vars = env(&[
            ("FOUNDRY_HOME", "/h"),
            ("PATH", "/x%y\"z\\w 'q'\n\r\t."),
            ("FOUNDRY_GATEWAY_URL", GATEWAY),
        ]);

        assert_eq!(
            unit_environment(&unit(&program(), &vars, "foundry").unwrap()),
            vars
        );
    }

    #[test]
    fn a_plist_is_read_back_as_it_was_written() {
        let vars = env(&[
            ("FOUNDRY_HOME", "/h"),
            ("PATH", "/a&b:<c>\"'"),
            ("FOUNDRY_GATEWAY_URL", GATEWAY),
        ]);

        assert_eq!(
            plist_environment(&plist(&program(), &vars, Path::new("/l"))),
            vars
        );
    }

    #[test]
    fn place_copies_both_binaries_executable_and_points_current() {
        let home = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("foundryd"), "daemon").unwrap();
        fs::write(src.path().join("foundry-holder"), "holder").unwrap();

        place(home.path(), &src.path().join("foundryd"), "0.1.0").unwrap();

        let dir = home.path().join("versions/0.1.0");
        assert_eq!(fs::read_to_string(dir.join("foundryd")).unwrap(), "daemon");
        assert_eq!(
            fs::read_to_string(dir.join("foundry-holder")).unwrap(),
            "holder"
        );
        for name in ["foundryd", "foundry-holder"] {
            let mode = fs::metadata(dir.join(name)).unwrap().permissions().mode();
            assert_eq!(mode & 0o755, 0o755, "{name}");
        }
        assert_eq!(
            fs::read_link(home.path().join("current")).unwrap(),
            PathBuf::from("versions/0.1.0")
        );
    }

    #[test]
    fn place_names_a_missing_holder_and_changes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        fs::write(src.path().join("foundryd"), "daemon").unwrap();

        let error = place(home.path(), &src.path().join("foundryd"), "0.1.0").unwrap_err();

        assert!(error.to_string().contains("foundry-holder"), "{error}");
        assert!(!home.path().join("current").exists());
    }

    #[test]
    fn place_from_inside_the_version_directory_copies_nothing() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("versions/0.1.0");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("foundryd"), "daemon").unwrap();
        fs::write(dir.join("foundry-holder"), "holder").unwrap();

        let inode = fs::metadata(dir.join("foundryd")).unwrap().ino();

        place(home.path(), &dir.join("foundryd"), "0.1.0").unwrap();

        assert_eq!(fs::metadata(dir.join("foundryd")).unwrap().ino(), inode);
        assert_eq!(fs::read_to_string(dir.join("foundryd")).unwrap(), "daemon");
        assert_eq!(
            fs::read_link(home.path().join("current")).unwrap(),
            PathBuf::from("versions/0.1.0")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_plist_passes_plutil() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.plist");
        let text = plist(
            &program(),
            &env(&[("PATH", "/a&b"), ("FOUNDRY_HOME", "/h")]),
            Path::new("/logs/f.log"),
        );
        fs::write(&file, text).unwrap();

        let out = std::process::Command::new("plutil")
            .arg("-lint")
            .arg(&file)
            .output()
            .unwrap();

        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    fn binaries(dir: &Path, daemon: &str) {
        fs::write(dir.join("foundryd"), daemon).unwrap();
        fs::write(dir.join("foundry-holder"), "holder").unwrap();
    }

    #[test]
    fn a_hand_install_of_an_older_version_refuses_the_newer_one() {
        let home = tempfile::tempdir().unwrap();
        let (newer, older) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        binaries(newer.path(), "two");
        binaries(older.path(), "one");

        place(home.path(), &newer.path().join("foundryd"), "0.2.0").unwrap();
        place(home.path(), &older.path().join("foundryd"), "0.1.0").unwrap();

        let state = update::state(home.path()).unwrap();
        assert_eq!(state.refused.as_deref(), Some("v0.2.0"));
        assert_eq!(state.trial, None);
    }

    #[test]
    fn a_data_directory_other_users_can_reach_is_refused_and_nothing_is_written() {
        let home = tempfile::tempdir().unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let src = tempfile::tempdir().unwrap();
        binaries(src.path(), "daemon");

        let error = stage(home.path(), &src.path().join("foundryd"), "0.1.0").unwrap_err();

        assert!(error.to_string().contains("chmod"), "{error}");
        assert!(!home.path().join("versions").exists());
        assert!(!home.path().join("current").exists());
    }

    #[test]
    fn a_private_data_directory_is_made_and_filled() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("new/home");
        let src = tempfile::tempdir().unwrap();
        binaries(src.path(), "daemon");

        stage(&home, &src.path().join("foundryd"), "0.1.0").unwrap();

        assert_eq!(
            fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert!(home.join("current/foundryd").is_file());
    }

    #[test]
    fn placing_from_inside_a_lower_version_goes_back_and_refuses_the_higher() {
        let home = tempfile::tempdir().unwrap();
        let newer = tempfile::tempdir().unwrap();
        binaries(newer.path(), "two");
        place(home.path(), &newer.path().join("foundryd"), "0.2.0").unwrap();
        let old = home.path().join("versions/0.1.0");
        fs::create_dir_all(&old).unwrap();
        binaries(&old, "one");

        let back = place(home.path(), &old.join("foundryd"), "0.1.0").unwrap();

        assert_eq!(back.as_deref(), Some("v0.2.0"));
        assert_eq!(
            fs::read_link(home.path().join("current")).unwrap(),
            PathBuf::from("versions/0.1.0")
        );
        let state = update::state(home.path()).unwrap();
        assert_eq!(state.refused.as_deref(), Some("v0.2.0"));
        assert_eq!(state.trial, None);
    }

    #[test]
    fn place_says_which_tag_a_go_back_left_refused_and_nothing_going_forward() {
        let home = tempfile::tempdir().unwrap();
        let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        binaries(one.path(), "one");
        binaries(two.path(), "two");

        let first = place(home.path(), &one.path().join("foundryd"), "0.1.0").unwrap();
        let forward = place(home.path(), &two.path().join("foundryd"), "0.2.0").unwrap();
        let back = place(home.path(), &one.path().join("foundryd"), "0.1.0").unwrap();

        assert_eq!(first, None);
        assert_eq!(forward, None);
        assert_eq!(back.as_deref(), Some("v0.2.0"));
    }

    #[test]
    fn place_reports_a_higher_refusal_that_was_already_held() {
        let home = tempfile::tempdir().unwrap();
        let (three, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        binaries(three.path(), "three");
        binaries(two.path(), "two");
        place(home.path(), &three.path().join("foundryd"), "0.3.0").unwrap();
        fs::write(
            home.path().join("update.json"),
            r#"{"trial":null,"refused":"v0.4.0"}"#,
        )
        .unwrap();

        let back = place(home.path(), &two.path().join("foundryd"), "0.2.0").unwrap();

        assert_eq!(back.as_deref(), Some("v0.4.0"));
    }

    #[test]
    fn stage_passes_the_refused_tag_on() {
        let home = tempfile::tempdir().unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let (two, one) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        binaries(two.path(), "two");
        binaries(one.path(), "one");

        let first = stage(home.path(), &two.path().join("foundryd"), "0.2.0").unwrap();
        let back = stage(home.path(), &one.path().join("foundryd"), "0.1.0").unwrap();

        assert_eq!(first, None);
        assert_eq!(back.as_deref(), Some("v0.2.0"));
    }

    mod hold_copy {
        use super::*;

        #[test]
        fn an_install_puts_the_copy_of_the_version_it_placed() {
            let home = tempfile::tempdir().unwrap();
            fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let (two, one) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            binaries(two.path(), "two");
            binaries(one.path(), "one");
            let held = || fs::read_to_string(crate::home::hold_copy(home.path())).unwrap();

            stage(home.path(), &two.path().join("foundryd"), "0.2.0").unwrap();
            assert_eq!(held(), "two");
            stage(home.path(), &one.path().join("foundryd"), "0.1.0").unwrap();
            assert_eq!(held(), "one");
        }

        #[test]
        fn an_install_that_cannot_put_the_copy_says_so() {
            let home = tempfile::tempdir().unwrap();
            fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(home.path().join(crate::home::BIN), "in the way").unwrap();
            let one = tempfile::tempdir().unwrap();
            binaries(one.path(), "one");

            let error = stage(home.path(), &one.path().join("foundryd"), "0.1.0").unwrap_err();

            assert!(error.to_string().contains("Rust compiles"), "{error}");
        }

        #[test]
        fn an_install_that_cannot_put_the_copy_leaves_the_installed_version_in_place() {
            let home = tempfile::tempdir().unwrap();
            fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            binaries(one.path(), "one");
            binaries(two.path(), "two");
            stage(home.path(), &one.path().join("foundryd"), "0.1.0").unwrap();
            fs::remove_dir_all(home.path().join(crate::home::BIN)).unwrap();
            fs::write(home.path().join(crate::home::BIN), "in the way").unwrap();

            stage(home.path(), &two.path().join("foundryd"), "0.2.0").unwrap_err();

            assert_eq!(
                fs::read_to_string(home.path().join("current").join("foundryd")).unwrap(),
                "one"
            );
        }
    }

    #[test]
    fn the_placed_note_names_a_go_back_and_says_nothing_otherwise() {
        let home = Path::new("/data");

        let back = placed_note(home, "0.1.0", Some("v0.2.0"));
        let plain = placed_note(home, "0.1.0", None);

        assert!(
            back.contains("Placed version 0.1.0 in /data/versions\n"),
            "{back}"
        );
        assert!(
            back.contains("Went back to 0.1.0; v0.2.0 is refused until a higher tag ships.\n"),
            "{back}"
        );
        assert!(
            plain.contains("Placed version 0.1.0 in /data/versions\n"),
            "{plain}"
        );
        assert!(!plain.contains("Went back"), "{plain}");
    }

    #[test]
    fn a_relative_data_directory_is_made_absolute_for_the_service() {
        let cwd = std::env::current_dir().unwrap();

        let home = service_home(Some(PathBuf::from("data/foundry"))).unwrap();

        assert_eq!(home, cwd.join("data/foundry"));
        assert_eq!(
            service_home(Some(PathBuf::from("/srv/foundry"))).unwrap(),
            PathBuf::from("/srv/foundry")
        );
    }

    #[test]
    fn no_data_directory_or_an_empty_one_is_refused() {
        assert!(matches!(service_home(None), Err(ServiceError::NoHome)));
        assert!(matches!(
            service_home(Some(PathBuf::new())),
            Err(ServiceError::NoHome)
        ));
    }

    #[test]
    fn a_hand_install_clears_the_ready_tag_for_a_version_below_equal_to_and_above_it() {
        for version in ["0.1.0", "0.2.0", "0.3.0"] {
            let home = tempfile::tempdir().unwrap();
            let src = tempfile::tempdir().unwrap();
            binaries(src.path(), version);
            fs::write(home.path().join("update.json"), r#"{"ready":"v0.2.0"}"#).unwrap();

            place(home.path(), &src.path().join("foundryd"), version).unwrap();

            assert_eq!(update::state(home.path()).unwrap().ready, None, "{version}");
        }
    }

    mod gateway_keys {
        use super::*;

        #[test]
        fn an_install_copies_the_key_mode_from_the_shell_beside_the_gateway_url() {
            let lookup = shell(&[
                ("PATH", "/usr/bin"),
                ("FOUNDRY_GATEWAY_URL", "https://gw"),
                ("FOUNDRY_GATEWAY_KEYS", "issued"),
            ]);

            let (vars, kept) = environment(lookup, Path::new("/data"), &[]);

            assert_eq!(
                vars,
                env(&[
                    ("FOUNDRY_HOME", "/data"),
                    ("PATH", "/usr/bin"),
                    ("FOUNDRY_GATEWAY_URL", "https://gw"),
                    ("FOUNDRY_GATEWAY_KEYS", "issued"),
                ])
            );
            assert!(kept.is_empty(), "{kept:?}");
        }

        #[test]
        fn an_install_keeps_the_key_mode_an_existing_service_file_has() {
            let dir = tempfile::tempdir().unwrap();
            for (name, read, render) in kinds() {
                let path = dir.path().join(name);
                let old = env(&[
                    ("FOUNDRY_HOME", "/old"),
                    ("FOUNDRY_GATEWAY_URL", GATEWAY),
                    ("FOUNDRY_GATEWAY_KEYS", "issued-or-static"),
                ]);
                fs::write(&path, render(&old).unwrap()).unwrap();

                let (text, note) = from_file(&path, shell(&[("PATH", "/usr/bin")]), read, render);

                let want = env(&[
                    ("FOUNDRY_HOME", "/data"),
                    ("PATH", "/usr/bin"),
                    ("FOUNDRY_GATEWAY_URL", GATEWAY),
                    ("FOUNDRY_GATEWAY_KEYS", "issued-or-static"),
                ]);
                assert_eq!(text, render(&want).unwrap(), "{name}");
                let file = path.display();
                assert_eq!(
                    note,
                    kept_line("FOUNDRY_GATEWAY_URL", &file)
                        + &kept_line("FOUNDRY_GATEWAY_KEYS", &file),
                    "{name}"
                );
            }
        }

        #[test]
        fn a_key_mode_the_shell_sets_wins_over_the_existing_service_file() {
            let dir = tempfile::tempdir().unwrap();
            for (name, read, render) in kinds() {
                let path = dir.path().join(name);
                let old = env(&[("FOUNDRY_HOME", "/old"), ("FOUNDRY_GATEWAY_KEYS", "static")]);
                fs::write(&path, render(&old).unwrap()).unwrap();

                let (text, note) = from_file(
                    &path,
                    shell(&[("FOUNDRY_GATEWAY_KEYS", "issued")]),
                    read,
                    render,
                );

                let want = env(&[
                    ("FOUNDRY_HOME", "/data"),
                    ("FOUNDRY_GATEWAY_KEYS", "issued"),
                ]);
                assert_eq!(text, render(&want).unwrap(), "{name}");
                assert!(note.is_empty(), "{name}: {note}");
            }
        }
    }

    mod log_bound {
        use std::fs;
        use std::path::Path;

        use super::super::*;

        fn log_of(dir: &Path, bytes: usize) -> std::path::PathBuf {
            let log = dir.join("foundryd.log");
            fs::write(&log, vec![b'x'; bytes]).unwrap();
            log
        }

        #[test]
        fn the_launchd_log_is_under_the_users_library_logs() {
            assert_eq!(
                launchd_log(Path::new("/Users/tom")),
                Path::new("/Users/tom/Library/Logs/foundry/foundryd.log")
            );
        }

        #[test]
        fn the_limit_is_64_mib() {
            assert_eq!(LOG_LIMIT, 64 * 1024 * 1024);
        }

        #[test]
        fn a_log_over_the_limit_is_moved_aside_whole_and_a_new_empty_one_made() {
            let dir = tempfile::tempdir().unwrap();
            let log = log_of(dir.path(), 11);

            assert!(move_aside_if_over(&log, 10).unwrap());

            assert_eq!(
                fs::read(dir.path().join("foundryd.log.1")).unwrap(),
                vec![b'x'; 11]
            );
            assert_eq!(fs::metadata(&log).unwrap().len(), 0);
        }

        #[test]
        fn a_log_at_the_limit_is_left_alone() {
            let dir = tempfile::tempdir().unwrap();
            let log = log_of(dir.path(), 10);

            assert!(!move_aside_if_over(&log, 10).unwrap());

            assert_eq!(fs::read(&log).unwrap(), vec![b'x'; 10]);
            assert!(!dir.path().join("foundryd.log.1").exists());
        }

        #[test]
        fn an_older_copy_is_replaced() {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("foundryd.log.1"), b"older").unwrap();
            let log = log_of(dir.path(), 11);

            assert!(move_aside_if_over(&log, 10).unwrap());

            assert_eq!(
                fs::read(dir.path().join("foundryd.log.1")).unwrap(),
                vec![b'x'; 11]
            );
        }

        #[test]
        fn a_missing_log_makes_nothing() {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("foundryd.log");

            assert!(!move_aside_if_over(&log, 10).unwrap());

            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }
}
