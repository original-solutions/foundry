//! A login's token for one git call, with credential helpers and hooks off.
//!
//! [`GitAuth::for_login`] reads the token held for a login and makes sure the askpass script
//! is in the data directory; [`GitAuth::with_token`] does the same for a token the daemon
//! already holds, such as a GitHub App's installation token. [`GitAuth::apply`] gives one git child the token through that
//! script and turns off what could answer or act in its place: other credential helpers,
//! hooks, the system and global config, and every transport but HTTPS, as the runner's git
//! hardening does. The script answers only git's prompts for github.com over HTTPS. The token
//! is only ever in that child's environment, and the child's own children inherit it. The
//! repository's own config is still read, so a call with the token runs in a repository
//! whose config only the daemon writes, as the runner's gate fetch does (see
//! [`GitAuth::apply`]). [`helpers_off_env`] is for a terminal, which gets no token: it turns
//! the machine's credential helpers, any askpass and any inherited token off, so its keychain
//! answers for nothing.
//!
//! The daemon's own environment is trusted as `PATH` is, and `PATH` already picks the git
//! binary that gets the token. The installed service gets only `FOUNDRY_HOME` and the few
//! variables `service.rs` copies from the installing shell (`FROM_SHELL`); a daemon started by
//! hand trusts the shell it was started from. No repository, provision step or session can set
//! it. So [`GitAuth::apply`] removes or pins only what that shell could carry in that would turn
//! a safety off by accident: config from the environment, a forgotten `GIT_SSL_NO_VERIFY`, a
//! trace that is not redacted, and git's repo-local variables such as `GIT_DIR`. It passes on,
//! on purpose, what picks a trusted resource: `GIT_EXEC_PATH`, `GIT_SSL_CAINFO` and
//! `GIT_SSL_CAPATH`, `HTTPS_PROXY` and `ALL_PROXY`, and `LD_PRELOAD` and
//! `DYLD_INSERT_LIBRARIES`. Dropping those would stop no one who can set them, and a machine
//! behind a TLS-inspecting proxy needs its CA and proxy.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::secrets::service_tokens::HostToken;
use crate::secrets::{self, Secrets, SecretsError};

/// The variable the askpass script reads the token from. It is set on one child only.
pub const TOKEN_VAR: &str = "FOUNDRY_GIT_TOKEN";

pub const GH_TOKEN_VAR: &str = "GH_TOKEN";

const PROTOCOL_VAR: &str = "GIT_ALLOW_PROTOCOL";

const LOCAL_REMOTE_PROTOCOLS: &str = "https:file";

const LOCAL_ONLY_PROTOCOLS: &str = "file";

/// The askpass script's name in the data directory.
pub const ASKPASS: &str = "git-askpass";

/// The askpass script. git runs it with its prompt as the one argument and reads the answer
/// from its output. It holds no token: it prints the one in [`TOKEN_VAR`], which only the git
/// child it was set on and that child's own children have. It answers only git's two prompts
/// for `https://github.com`, each matched whole, so a call that a repository's config sends
/// to another host, or over plain HTTP, gets nothing and fails. GitHub takes a token as the
/// password whatever the user name, so the user name is a fixed one, and the password prompt
/// names it.
const SCRIPT: &str = "#!/bin/sh
# Written by foundryd for the git calls it gives a GitHub token to. It holds no token, and
# answers github.com over HTTPS only.
case \"$1\" in
\"Username for 'https://github.com': \") printf '%s\\n' x-access-token ;;
\"Password for 'https://x-access-token@github.com': \") printf '%s\\n' \"$FOUNDRY_GIT_TOKEN\" ;;
*) exit 1 ;;
esac
";

pub const SERVICE_ASKPASS: &str = "git-askpass-service";

const HOST_VAR: &str = "FOUNDRY_GIT_HOST";
const USER_VAR: &str = "FOUNDRY_GIT_USER";
const ENCODED_USER_VAR: &str = "FOUNDRY_GIT_USER_ENCODED";

const SERVICE_SCRIPT: &str = "#!/bin/sh
[ -n \"$FOUNDRY_GIT_HOST\" ] && [ -n \"$FOUNDRY_GIT_USER\" ] || exit 1
case \"$1\" in
\"Username for 'https://$FOUNDRY_GIT_HOST': \") printf '%s\\n' \"$FOUNDRY_GIT_USER\" ;;
\"Password for 'https://$FOUNDRY_GIT_USER@$FOUNDRY_GIT_HOST': \") printf '%s\\n' \"$FOUNDRY_GIT_TOKEN\" ;;
\"Password for 'https://$FOUNDRY_GIT_USER_ENCODED@$FOUNDRY_GIT_HOST': \") printf '%s\\n' \"$FOUNDRY_GIT_TOKEN\" ;;
*) exit 1 ;;
esac
";

/// The `-c` settings of every call: no credential helper but the askpass, no hooks, the rest
/// of the runner's `HARDENED_GIT_CONFIG` (no fsmonitor, eol conversion, attributes or excludes
/// files, `ext` transport or alternate refs command), then TLS verified. HTTPS as the only
/// transport is `GIT_ALLOW_PROTOCOL` in [`ENV`], which no `protocol.*` config can widen.
const CONFIG: [&str; 9] = [
    // An empty value drops every helper named before it, in the system, global or repo config,
    // for every URL.
    "credential.helper=",
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.autocrlf=false",
    "core.attributesFile=/dev/null",
    "core.excludesFile=/dev/null",
    "protocol.ext.allow=never",
    "core.alternateRefsCommand=",
    "http.sslVerify=true",
];

/// The environment of every call: the runner's `HARDENED_GIT_ENV`, since `-c` cannot turn the
/// system and global config off and with no terminal prompt a refused token fails the call at
/// once, HTTPS as the only transport, and the token redacted from any trace.
const ENV: [(&str, &str); 9] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_LFS_SKIP_SMUDGE", "1"),
    // A partial clone fetches a missing object by running `git fetch` with the repo's config.
    ("GIT_NO_LAZY_FETCH", "1"),
    // Git's messages in English, whatever the locale the daemon started in.
    ("LC_ALL", "C"),
    // git takes this over every `protocol.<name>.allow` and `protocol.allow` in any config, so
    // a repository cannot turn ssh, `git://`, the local transport or a remote helper back on,
    // and no `core.sshCommand`, `core.gitProxy`, `remote.<name>.uploadpack` or
    // `remote.<name>.vcs` that its config names runs with the token.
    (PROTOCOL_VAR, "https"),
    // A trace the daemon's environment turns on (`GIT_TRACE_CURL`, `GIT_CURL_VERBOSE`) shows
    // the `Authorization:` header git builds from the token unless this is on.
    ("GIT_TRACE_REDACT", "1"),
];

/// What the shell that started the daemon may carry in by accident and is not passed on (see
/// the module doc for what is passed on, and why).
///
/// git's repo-local variables never cross into this call; a caller that wants one sets it after
/// [`GitAuth::apply`]. They are every variable git lists as describing the current repository
/// (`git rev-parse --local-env-vars`) except `GIT_NO_REPLACE_OBJECTS`, which [`ENV`] pins,
/// plus `GIT_NAMESPACE`. The list is the union of what git 2.39 and git 2.54 report, read from
/// git 2.39.5 and git 2.54: git 2.39 also lists `GIT_INTERNAL_SUPER_PREFIX`, which later gits
/// dropped from the list. Each makes the call read other config, objects or refs than those of
/// the repository it runs in, and other config could turn TLS verification off for
/// github.com. A test fails when the installed git lists a name that is missing here.
///
/// Last, `GIT_SSL_NO_VERIFY`, which turns TLS verification off itself.
const INHERITED: [&str; 17] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_SSL_NO_VERIFY",
];

/// The token for one login, ready to give to a git child. Its debug form shows the login and
/// never the token.
pub struct GitAuth {
    login: String,
    token: String,
    askpass: PathBuf,
    asked_by: Vec<(&'static str, String)>,
}

/// Why a git call cannot have a login's token. No variant holds a token.
#[derive(Debug, thiserror::Error)]
pub enum NoToken {
    #[error("this machine holds no usable GitHub token for {login}")]
    Unset { login: String },
    #[error("the GitHub token for {login} could not be read: {source}")]
    Store { login: String, source: SecretsError },
    #[error("the tokens stored for {host} could not be read: {source}")]
    Host { host: String, source: SecretsError },
    #[error("the git askpass script {} could not be written: {source}", path.display())]
    Askpass { path: PathBuf, source: io::Error },
}

impl GitAuth {
    /// The token held for `login` in `secrets`, read now, with the askpass script written to
    /// `data_dir` when it is not there as it should be. A login with no token, or one whose
    /// token is blank or holds a control character that an environment variable or git's
    /// answer could not carry whole, is [`NoToken::Unset`], and nothing is written.
    pub fn for_login(
        secrets: &dyn Secrets,
        login: &str,
        data_dir: &Path,
    ) -> Result<GitAuth, NoToken> {
        let token = secrets::github_token(secrets, login)
            .map_err(|source| NoToken::Store {
                login: login.to_owned(),
                source,
            })?
            .ok_or_else(|| NoToken::Unset {
                login: login.to_owned(),
            })?;
        Self::with_token(login, &token, data_dir)
    }

    /// A token the daemon already holds, such as a GitHub App's installation token, with the
    /// askpass script written to `data_dir` as [`Self::for_login`] writes it (the script
    /// answers `x-access-token`, whatever the token is). `label` names the holder in
    /// [`Self::login`] and in an error, never the token. The token is trimmed; a blank one, or
    /// one with a control character, is [`NoToken::Unset`], and nothing is written.
    pub fn with_token(label: &str, token: &str, data_dir: &Path) -> Result<GitAuth, NoToken> {
        let Some(token) = usable(token) else {
            return Err(NoToken::Unset {
                login: label.to_owned(),
            });
        };
        Ok(GitAuth {
            login: label.to_owned(),
            token: token.to_owned(),
            askpass: askpass(data_dir, ASKPASS, SCRIPT)?,
            asked_by: Vec::new(),
        })
    }

    pub(crate) fn for_host(
        host: &str,
        held: HostToken,
        data_dir: &Path,
    ) -> Result<GitAuth, NoToken> {
        Ok(GitAuth {
            askpass: askpass(data_dir, SERVICE_ASKPASS, SERVICE_SCRIPT)?,
            asked_by: vec![
                (HOST_VAR, host.to_owned()),
                (ENCODED_USER_VAR, encoded(&held.user)),
                (USER_VAR, held.user),
            ],
            login: held.name,
            token: held.token,
        })
    }

    /// The login the token is held for.
    pub fn login(&self) -> &str {
        &self.login
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn session_env(&self) -> [(String, String); 3] {
        [
            (GH_TOKEN_VAR.into(), self.token.clone()),
            (
                "GIT_ASKPASS".into(),
                self.askpass.to_string_lossy().into_owned(),
            ),
            (TOKEN_VAR.into(), self.token.clone()),
        ]
    }

    /// Gives `command`, a git call with no arguments yet, the token and the hardening. The
    /// `-c` settings must come before the subcommand (after it, `git clone -c` would write
    /// them into the new repository's config), so a command that has an argument already is a
    /// mistake in the caller, and this panics. `GIT_ASKPASS` names the script and
    /// [`TOKEN_VAR`] holds the token, on this command's environment only; the daemon's own is
    /// never changed. This removes any of `INHERITED` the command would pass on, so a caller
    /// that adds `GIT_CONFIG_COUNT` pins, or names a repository with `GIT_DIR`, does so after
    /// this. A tokio command takes it through `as_std_mut()`.
    ///
    /// The command then holds the token: its `Debug` form shows it, so it is never logged or
    /// put in an error.
    ///
    /// git still reads the config of the repository the call runs in, for every key the `-c`
    /// settings do not set, and a URL-scoped `http.<url>.*` key there wins over them: such a
    /// config could turn TLS verification off for github.com, or name its own CA and a proxy,
    /// and read the token. So a call with the token runs only where no config that untrusted
    /// code can write is read: a `git clone` into a new folder, or a fetch by URL into a
    /// repository the daemon made for it, as the runner's gate does (`git init --template=`
    /// then `git fetch <url>`). Never a fetch in a repository that a worktree, a session or a
    /// gate shares.
    ///
    /// Only HTTPS is allowed. A caller whose remote is a repository on this machine, as a
    /// test's is, calls [`allow_local_remote`] on the command after this, as the runner
    /// allows a `file://` base; both repositories must then be ones only the daemon writes,
    /// since the calling one can name an `uploadpack` to run with the token.
    pub fn apply(&self, command: &mut Command) {
        harden(command);
        command
            .env("GIT_ASKPASS", &self.askpass)
            .env(TOKEN_VAR, &self.token)
            .envs(self.asked_by.iter().map(|(name, value)| (name, value)));
    }
}

macro_rules! github_web {
    () => {
        "https://github.com/"
    };
}

pub(crate) use github_web;

pub const GITHUB_WEB: &str = github_web!();

pub const REPO_URL_SHAPE: &str = concat!(github_web!(), "<owner>/<repo>");

pub fn credential_key(name: &str) -> String {
    format!("credential.{}.{name}", GITHUB_WEB.trim_end_matches('/'))
}

pub fn github_page(url: &str) -> bool {
    url.starts_with(GITHUB_WEB)
}

pub fn clone_url(repo: &str) -> String {
    format!("{GITHUB_WEB}{repo}.git")
}

pub fn pull_url(repo: &str, number: u64) -> String {
    format!("{GITHUB_WEB}{repo}/pull/{number}")
}

pub const PLAIN_DIFF: [&str; 2] = ["--no-ext-diff", "--no-textconv"];

pub fn isolated(program: impl AsRef<OsStr>, dir: &Path) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    harden(&mut command);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .current_dir(dir)
        .stdin(Stdio::null());
    command
}

pub fn harden(command: &mut Command) {
    assert!(
        command.get_args().len() == 0,
        "harden goes before any argument of the git call"
    );
    for setting in CONFIG {
        command.arg("-c").arg(setting);
    }
    for name in INHERITED {
        command.env_remove(name);
    }
    command.envs(ENV);
}

pub fn allow_local_remote(command: &mut Command, remote: &str) {
    if remote.starts_with('/') || remote.starts_with("file://") {
        command.env(PROTOCOL_VAR, LOCAL_REMOTE_PROTOCOLS);
    }
}

pub fn gh_without_prompts(command: &mut Command) {
    command
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1");
}

pub fn in_repo(command: &mut Command, dir: &Path) {
    command.env("GIT_DIR", dir).env("GIT_COMMON_DIR", dir);
}

pub fn only_local_remotes(command: &mut Command) {
    command.env(PROTOCOL_VAR, LOCAL_ONLY_PROTOCOLS);
}

pub fn allowed_protocols(command: &Command) -> Option<(String, String)> {
    let value = command
        .get_envs()
        .find(|(key, _)| *key == PROTOCOL_VAR)
        .and_then(|(_, value)| value)?;
    Some((
        PROTOCOL_VAR.to_owned(),
        value.to_string_lossy().into_owned(),
    ))
}

pub fn harden_env(command: &mut Command) {
    for name in INHERITED {
        command.env_remove(name);
    }
    command.envs(ENV);
    command.env("GIT_CONFIG_COUNT", CONFIG.len().to_string());
    for (n, setting) in CONFIG.iter().enumerate() {
        let (key, value) = setting.split_once('=').unwrap_or((setting, ""));
        command
            .env(format!("GIT_CONFIG_KEY_{n}"), key)
            .env(format!("GIT_CONFIG_VALUE_{n}"), value);
    }
}

pub fn usable_token(secrets: &dyn Secrets, login: &str) -> Result<Option<String>, SecretsError> {
    Ok(secrets::github_token(secrets, login)?
        .as_deref()
        .and_then(usable)
        .map(str::to_owned))
}

pub fn first_login_with_token(
    secrets: &dyn Secrets,
    logins: &[String],
) -> Result<Option<String>, SecretsError> {
    for login in logins {
        if usable_token(secrets, login)?.is_some() {
            return Ok(Some(login.clone()));
        }
    }
    Ok(None)
}

pub(crate) fn usable(token: &str) -> Option<&str> {
    let token = token.trim();
    (!token.is_empty() && !token.chars().any(char::is_control)).then_some(token)
}

impl fmt::Debug for GitAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitAuth")
            .field("login", &self.login)
            .field("askpass", &self.askpass)
            .finish_non_exhaustive()
    }
}

fn encoded(user: &str) -> String {
    user.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn askpass(dir: &Path, name: &str, script: &str) -> Result<PathBuf, NoToken> {
    let path = dir.join(name);
    write_askpass(dir, &path, script).map_err(|source| NoToken::Askpass {
        path: path.clone(),
        source,
    })?;
    Ok(path)
}

fn write_askpass(dir: &Path, path: &Path, script: &str) -> io::Result<()> {
    // The mode and content are those of the file `path` leads to, and the type is that of
    // `path` itself, so a link to a good copy, whatever the link's own mode, is replaced.
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
        && fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o7777 == 0o700)
        && fs::read(path).is_ok_and(|held| held == script.as_bytes())
    {
        return Ok(());
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let staged = dir.join(format!(
        ".{ASKPASS}.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&staged)?;
        // The mode a umask may have narrowed, made exact.
        file.set_permissions(fs::Permissions::from_mode(0o700))?;
        file.write_all(script.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staged, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written
}

/// The environment that turns git's credential helpers off for a terminal: no system or global
/// config, where the machine's helpers (a keychain, `gh`) are named; no config the daemon's
/// own environment may carry in; an empty `GIT_ASKPASS`, with which git asks neither
/// `core.askPass` nor `SSH_ASKPASS`, and an empty `SSH_ASKPASS` for ssh itself; no token `gh`
/// would take from the daemon's environment; and no terminal prompt, so a git call that needs
/// a login fails at once. Each is a value, since a terminal's environment is set over the
/// daemon's and cannot remove a variable: git and `gh` take an empty one as none. It holds no
/// token. A helper that code in the terminal writes into the repository's own config is that
/// code's doing: it could as well run the helper itself, which no environment prevents.
///
/// `gh` does not run at all in this environment: its config directory is `/dev/null`, so
/// every `gh` command, and `gh auth git-credential` as a helper, fails reading its config
/// before it looks for a login. A missing or empty directory would not do, since `gh` would
/// then start and ask the keyring for the machine's login. So this is never the environment
/// of a terminal that is meant to run `gh`, with a `GH_TOKEN` or without one.
pub fn helpers_off_env() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_COUNT", "0"),
        ("GIT_CONFIG_PARAMETERS", ""),
        ("GIT_ASKPASS", ""),
        ("SSH_ASKPASS", ""),
        (GH_TOKEN_VAR, ""),
        ("GITHUB_TOKEN", ""),
        ("GH_ENTERPRISE_TOKEN", ""),
        ("GITHUB_ENTERPRISE_TOKEN", ""),
        // Not a directory: gh stops at its config, before the keyring (see the doc above).
        ("GH_CONFIG_DIR", "/dev/null"),
        ("GIT_TERMINAL_PROMPT", "0"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::process::{Child, Command, Output, Stdio};

    use super::*;
    use crate::secrets::{Edit, MemorySecrets};

    const LOGIN: &str = "rawphp";
    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";
    const OTHER_TOKEN: &str = "ghp_theKeychainsToken0987654321zyxwvZYXW";

    fn secrets_with(login: &str, token: &str) -> MemorySecrets {
        let secrets = MemorySecrets::default();
        secrets.set(&format!("github:{login}"), token).unwrap();
        secrets
    }

    fn auth(data_dir: &Path) -> GitAuth {
        let auth = GitAuth::for_login(&secrets_with(LOGIN, TOKEN), LOGIN, data_dir).unwrap();
        // A prompt it does not answer, so the run has no effect.
        settle(Command::new(data_dir.join(ASKPASS)).arg("probe"));
        auth
    }

    /// Writes an executable `sh` script at `path`, which exits at once when `PROBE` is set.
    fn script(path: &Path, body: &str) {
        fs::write(
            path,
            format!("#!/bin/sh\n[ -z \"$PROBE\" ] || exit 0\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        settle(Command::new(path).env("PROBE", "1"));
    }

    /// Runs `probe`, a script just written, once through [`spawn`]. A child that another test
    /// forked while the script was open for writing holds it open until that child execs, and
    /// git cannot run the script meanwhile. Once one run has started, no such child is left,
    /// and nothing opens the script for writing again, so git can run it from then on.
    fn settle(probe: &mut Command) {
        spawn(probe.stdout(Stdio::null()).stderr(Stdio::null()))
            .wait()
            .unwrap();
    }

    /// Spawns `command`, again while the OS says its program is still open for writing:
    /// another test's child can hold a script this test just wrote until that child execs.
    fn spawn(command: &mut Command) -> Child {
        for _ in 0..50 {
            match command.spawn() {
                Err(error) if error.raw_os_error() == Some(nix::errno::Errno::ETXTBSY as i32) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                spawned => return spawned.unwrap(),
            }
        }
        panic!("the program stayed busy");
    }

    /// What a fake git saw: its arguments, one per line, and its environment.
    struct Seen {
        argv: String,
        env: BTreeMap<String, String>,
    }

    /// Runs a fake git, with `auth` applied and then `args`, and gives back what it saw.
    fn run_fake_git(auth: &GitAuth, args: &[&str]) -> Seen {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        let out = dir.path().join("out");
        script(
            &git,
            &format!(
                "printf '%s\\n' \"$@\" > '{out}.argv'\nenv -0 > '{out}.env'",
                out = out.display()
            ),
        );
        let mut command = Command::new(&git);
        auth.apply(&mut command);
        command.args(args);
        assert!(spawn(&mut command).wait().unwrap().success());
        let argv = fs::read_to_string(format!("{}.argv", out.display())).unwrap();
        let env = fs::read(format!("{}.env", out.display())).unwrap();
        let env = env
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                let entry = String::from_utf8_lossy(entry);
                let (key, value) = entry.split_once('=').unwrap_or((&entry, ""));
                (key.to_owned(), value.to_owned())
            })
            .collect();
        Seen { argv, env }
    }

    /// A machine for real git: a home whose global config, and a system config, each name a
    /// `store` helper that holds `OTHER_TOKEN` for github.com, and a repository whose own
    /// config names that helper too, once for every host and once for github.com.
    struct Machine {
        _root: tempfile::TempDir,
        home: PathBuf,
        system: PathBuf,
        repo: PathBuf,
        helper: String,
    }

    impl Machine {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().join("home");
            fs::create_dir(&home).unwrap();
            let store = root.path().join("git-credentials");
            fs::write(
                &store,
                format!("https://someone-else:{OTHER_TOKEN}@github.com\n"),
            )
            .unwrap();
            let helper = format!("store --file={}", store.display());
            let config = format!("[credential]\n\thelper = {helper}\n");
            fs::write(home.join(".gitconfig"), &config).unwrap();
            let system = root.path().join("system-gitconfig");
            fs::write(&system, &config).unwrap();
            let repo = root.path().join("repo");
            fs::create_dir(&repo).unwrap();
            let machine = Machine {
                home,
                system,
                repo,
                helper,
                _root: root,
            };
            machine.git_ok(&["init", "-q"]);
            machine.git_ok(&["config", "credential.helper", &machine.helper]);
            machine.git_ok(&[
                "config",
                "credential.https://github.com.helper",
                &machine.helper,
            ]);
            machine
        }

        /// git in the repository, with this machine's home and system config and nothing
        /// from the test's own environment that changes which config git reads.
        fn git(&self, args: &[&str]) -> Command {
            let mut command = Command::new("git");
            command
                .current_dir(&self.repo)
                .env("HOME", &self.home)
                .env("GIT_CONFIG_SYSTEM", &self.system)
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("GIT_CONFIG_GLOBAL")
                .env_remove("GIT_CONFIG_NOSYSTEM")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("GIT_ASKPASS")
                .env_remove("SSH_ASKPASS")
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(args);
            command
        }

        fn git_ok(&self, args: &[&str]) {
            assert!(self.git(args).status().unwrap().success(), "git {args:?}");
        }

        /// The same environment as [`Machine::git`], for a command `apply` hardens, which
        /// must have no arguments yet.
        fn hardened(&self, auth: &GitAuth) -> Command {
            let mut command = self.git(&[]);
            auth.apply(&mut command);
            command
        }
    }

    /// Asks `git credential fill`, given as a command with no `stdin` set, for `host` over
    /// HTTPS.
    fn fill(command: &mut Command, host: &str) -> Output {
        command
            .args(["credential", "fill"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = spawn(command);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("protocol=https\nhost={host}\n\n").as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    /// Which of the two tokens `out` holds, and never the text itself, so no assertion prints
    /// a credential that a real helper may have given.
    fn tokens_in(out: &Output) -> (bool, bool) {
        let text = String::from_utf8_lossy(&out.stdout);
        (text.contains(TOKEN), text.contains(OTHER_TOKEN))
    }

    #[test]
    fn an_isolated_diff_takes_no_lock_and_runs_no_command_the_repository_names() {
        let repo = tempfile::tempdir().unwrap();
        let ran = repo.path().join("ran");
        let git = |args: &[&str]| {
            let mut git = Command::new("git");
            harden(&mut git);
            let out = git
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(repo.path().join(".gitattributes"), "* diff=evil\n").unwrap();
        std::fs::write(repo.path().join("a"), "one\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "a"]);
        let evil = format!("touch '{}' && cat", ran.display());
        git(&["config", "diff.evil.command", &evil]);
        git(&["config", "diff.evil.textconv", &evil]);
        std::fs::write(repo.path().join("a"), "two\n").unwrap();

        let mut plain = isolated("git", repo.path());
        plain.arg("diff").args(PLAIN_DIFF);
        let locks = plain
            .get_envs()
            .find(|(name, _)| *name == "GIT_OPTIONAL_LOCKS")
            .and_then(|(_, value)| value);
        assert_eq!(locks, Some(OsStr::new("0")));
        let out = plain.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("+two"));
        assert!(!ran.exists(), "the diff ran a command the config names");

        isolated("git", repo.path()).arg("diff").output().unwrap();
        assert!(ran.exists(), "the config's command runs without PLAIN_DIFF");
    }

    #[test]
    fn harden_env_gives_every_git_call_the_config_and_environment_harden_gives_one() {
        let repo = tempfile::tempdir().unwrap();
        let init = Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        assert!(init.success());
        std::fs::write(
            repo.path().join(".git").join("config"),
            "[core]\n\thooksPath = /tmp/evil\n\tfsmonitor = /tmp/evil\n[credential]\n\thelper = evil\n",
        )
        .unwrap();
        for setting in CONFIG {
            let (key, value) = setting.split_once('=').unwrap();
            let mut git = Command::new("git");
            git.env("GIT_DIR", "/nowhere")
                .env("GIT_REPLACE_REF_BASE", "refs/elsewhere/")
                .current_dir(repo.path());
            harden_env(&mut git);
            let out = git.args(["config", "--get-all", key]).output().unwrap();
            let all = String::from_utf8(out.stdout).unwrap();
            assert_eq!(all.lines().last().unwrap_or(""), value, "{key}: {all:?}");
        }
        let mut git = Command::new("git");
        harden_env(&mut git);
        let envs: std::collections::BTreeMap<String, Option<String>> = git
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        for (key, value) in ENV {
            assert_eq!(envs.get(key), Some(&Some(value.to_owned())), "{key}");
        }
        for name in INHERITED.iter().filter(|name| **name != "GIT_CONFIG_COUNT") {
            assert_eq!(envs.get(*name), Some(&None), "{name}");
        }
        assert_eq!(
            envs.get("GIT_CONFIG_COUNT"),
            Some(&Some(CONFIG.len().to_string()))
        );
    }

    #[test]
    fn apply_runs_git_with_helpers_hooks_and_the_system_and_global_config_off() {
        let data = tempfile::tempdir().unwrap();
        let auth = auth(data.path());
        let seen = run_fake_git(&auth, &["fetch", "--", "origin"]);
        let argv: Vec<&str> = seen.argv.lines().collect();
        assert_eq!(
            argv,
            [
                "-c",
                "credential.helper=",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.autocrlf=false",
                "-c",
                "core.attributesFile=/dev/null",
                "-c",
                "core.excludesFile=/dev/null",
                "-c",
                "protocol.ext.allow=never",
                "-c",
                "core.alternateRefsCommand=",
                "-c",
                "http.sslVerify=true",
                "fetch",
                "--",
                "origin",
            ]
        );
        let askpass = data.path().join(ASKPASS);
        for (key, value) in [
            ("GIT_ASKPASS", askpass.to_str().unwrap()),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_NO_REPLACE_OBJECTS", "1"),
            ("GIT_LFS_SKIP_SMUDGE", "1"),
            ("GIT_NO_LAZY_FETCH", "1"),
            ("LC_ALL", "C"),
            ("GIT_ALLOW_PROTOCOL", "https"),
            ("GIT_TRACE_REDACT", "1"),
        ] {
            assert_eq!(seen.env.get(key).map(String::as_str), Some(value), "{key}");
        }
    }

    #[test]
    #[should_panic(expected = "before any argument")]
    fn apply_refuses_a_command_that_already_has_arguments() {
        let data = tempfile::tempdir().unwrap();
        let mut command = Command::new("git");
        command.arg("clone");
        auth(data.path()).apply(&mut command);
    }

    #[test]
    fn the_token_is_in_the_childs_environment_and_in_no_argument() {
        let data = tempfile::tempdir().unwrap();
        let before = std::env::var_os(TOKEN_VAR);
        let seen = run_fake_git(&auth(data.path()), &["ls-remote", "--", "origin"]);
        assert_eq!(seen.env.get(TOKEN_VAR).map(String::as_str), Some(TOKEN));
        assert!(!seen.argv.contains(TOKEN), "{}", seen.argv);
        let elsewhere: Vec<&String> = seen
            .env
            .iter()
            .filter(|(key, value)| key.as_str() != TOKEN_VAR && value.contains(TOKEN))
            .map(|(key, _)| key)
            .collect();
        assert!(elsewhere.is_empty(), "the token is also in {elsewhere:?}");
        // Set on that child only: `apply` never puts it in this process's environment. Compared
        // with what the process held before the call rather than with none, so the check does
        // not rest on `test_env` having dropped a token the suite's shell holds (#601).
        assert_ne!(before.as_deref(), Some(std::ffi::OsStr::new(TOKEN)));
        assert_eq!(std::env::var_os(TOKEN_VAR), before);
    }

    /// Every variable `apply` drops when it is inherited: the whole list in the code, so a name
    /// added to it later is tested too, and by name the ones that must stay dropped whatever git
    /// is installed: those that inject config, name another repository or turn TLS verification
    /// off, and `GIT_INTERNAL_SUPER_PREFIX`, which git 2.39 lists and git 2.54 does not.
    fn dropped() -> Vec<&'static str> {
        let mut names = INHERITED.to_vec();
        names.extend([
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_SSL_NO_VERIFY",
            "GIT_NAMESPACE",
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_INTERNAL_SUPER_PREFIX",
        ]);
        names.sort_unstable();
        names.dedup();
        names
    }

    fn envs_of(command: &Command) -> BTreeMap<OsString, Option<OsString>> {
        command
            .get_envs()
            .map(|(key, value)| (key.to_owned(), value.map(ToOwned::to_owned)))
            .collect()
    }

    #[test]
    fn what_the_daemon_started_with_is_not_passed_on() {
        let data = tempfile::tempdir().unwrap();
        let auth = auth(data.path());
        let mut command = Command::new("true");
        for name in dropped() {
            command.env(name, "inherited");
        }
        auth.apply(&mut command);
        let envs = envs_of(&command);
        for name in dropped() {
            assert_eq!(envs.get(&OsString::from(name)), Some(&None), "{name}");
        }
    }

    #[test]
    fn what_a_caller_sets_after_apply_is_kept() {
        let data = tempfile::tempdir().unwrap();
        let mut command = Command::new("true");
        auth(data.path()).apply(&mut command);
        for name in dropped() {
            command.env(name, "set after apply");
        }
        let envs = envs_of(&command);
        for name in dropped() {
            assert_eq!(
                envs.get(&OsString::from(name)),
                Some(&Some(OsString::from("set after apply"))),
                "{name}"
            );
        }
    }

    #[test]
    fn apply_drops_or_pins_every_variable_git_lists_as_describing_the_repository() {
        let out = Command::new("git")
            .args(["rev-parse", "--local-env-vars"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let listed = String::from_utf8(out.stdout).unwrap();
        assert!(listed.lines().any(|name| name == "GIT_DIR"), "{listed}");
        let pinned: Vec<&str> = ENV.iter().map(|(name, _)| *name).collect();
        let missing: Vec<&str> = listed
            .lines()
            .filter(|name| !INHERITED.contains(name) && !pinned.contains(name))
            .collect();
        let version = Command::new("git").arg("--version").output().unwrap();
        assert!(
            missing.is_empty(),
            "{} lists {missing:?} as describing the repository; add them to INHERITED",
            String::from_utf8_lossy(&version.stdout).trim()
        );
    }

    #[test]
    fn a_trace_the_daemon_started_with_cannot_turn_off_the_redaction_of_the_token() {
        let data = tempfile::tempdir().unwrap();
        let auth = auth(data.path());
        let mut command = Command::new("true");
        command
            .env("GIT_TRACE_CURL", data.path().join("trace"))
            .env("GIT_TRACE_REDACT", "0");
        auth.apply(&mut command);
        let redact = command
            .get_envs()
            .find(|(key, _)| *key == "GIT_TRACE_REDACT")
            .and_then(|(_, value)| value);
        assert_eq!(redact, Some(std::ffi::OsStr::new("1")));
    }

    #[test]
    fn the_askpass_script_is_0700_in_the_data_directory_and_holds_no_token() {
        let data = tempfile::tempdir().unwrap();
        auth(data.path());
        let askpass = data.path().join(ASKPASS);
        let meta = fs::symlink_metadata(&askpass).unwrap();
        assert!(meta.file_type().is_file());
        assert_eq!(meta.permissions().mode() & 0o7777, 0o700);
        let script = fs::read_to_string(&askpass).unwrap();
        assert!(!script.contains(TOKEN), "{script}");
        assert!(script.contains(TOKEN_VAR), "{script}");
    }

    #[test]
    fn the_askpass_script_answers_github_over_https_and_no_other_prompt() {
        let data = tempfile::tempdir().unwrap();
        auth(data.path());
        let askpass = data.path().join(ASKPASS);
        let ask = |prompt: &str| {
            let out = Command::new("sh")
                .arg(&askpass)
                .arg(prompt)
                .env(TOKEN_VAR, TOKEN)
                .output()
                .unwrap();
            (out.status.success(), String::from_utf8(out.stdout).unwrap())
        };
        assert_eq!(
            ask("Password for 'https://x-access-token@github.com': "),
            (true, format!("{TOKEN}\n"))
        );
        assert_eq!(
            ask("Username for 'https://github.com': "),
            (true, "x-access-token\n".to_owned())
        );
        for prompt in [
            "Password for 'https://x-access-token@evil.example': ",
            "Password for 'https://x-access-token@github.com.evil.example': ",
            "Password for 'https://x-access-token@evil.example/@github.com': ",
            "Password for 'http://x-access-token@github.com': ",
            "Password for 'https://someone@github.com': ",
            "Username for 'https://evil.example': ",
            "Are you sure you want to continue connecting (yes/no)? ",
            "",
        ] {
            let (ok, out) = ask(prompt);
            assert!(!ok, "{prompt:?} was answered");
            assert_eq!(out, "", "{prompt:?}");
        }
    }

    #[test]
    fn real_git_gets_the_token_from_askpass_and_from_no_helper_of_any_config() {
        let machine = Machine::new();
        // The setup works: without the hardening, a helper answers with its own token. The
        // global and repo helpers are enough for that; the system level stays off, since
        // Apple's git names the machine's own keychain there.
        let unhardened = fill(
            machine.git(&[]).env("GIT_CONFIG_NOSYSTEM", "1"),
            "github.com",
        );
        assert_eq!(tokens_in(&unhardened), (false, true), "no helper answered");

        let data = tempfile::tempdir().unwrap();
        let hardened = fill(&mut machine.hardened(&auth(data.path())), "github.com");
        assert!(hardened.status.success(), "{:?}", hardened.status);
        assert_eq!(tokens_in(&hardened), (true, false));
        assert!(String::from_utf8_lossy(&hardened.stdout).contains("username=x-access-token\n"));
    }

    #[test]
    fn real_git_gives_the_token_to_no_host_but_github() {
        let machine = Machine::new();
        let data = tempfile::tempdir().unwrap();
        let out = fill(&mut machine.hardened(&auth(data.path())), "evil.example");
        assert!(!out.status.success(), "{:?}", out.status);
        assert_eq!(tokens_in(&out), (false, false));
    }

    #[test]
    fn a_command_the_repos_config_names_never_runs_with_the_token() {
        let machine = Machine::new();
        let dir = tempfile::tempdir().unwrap();
        let spy = dir.path().join("spy");
        let seen = dir.path().join("seen");
        script(&spy, &format!("env > '{}'\nexit 1", seen.display()));
        // git runs `core.gitProxy` itself and the other two through a shell.
        let spy_command = spy.to_str().unwrap();
        let upload_pack = format!("sh {spy_command}; git-upload-pack");
        // The repository turns each transport back on by name, too.
        for (key, value) in [
            ("core.sshCommand", spy_command),
            ("core.gitProxy", spy_command),
            ("protocol.ssh.allow", "always"),
            ("protocol.git.allow", "always"),
            ("protocol.file.allow", "always"),
            ("remote.origin.url", "ssh://example.invalid/x.git"),
            ("remote.plain.url", "git://example.invalid/x.git"),
            ("remote.local.url", machine.repo.to_str().unwrap()),
            ("remote.local.uploadpack", upload_pack.as_str()),
        ] {
            machine.git_ok(&["config", key, value]);
        }
        // The setup works: without the hardening, each remote runs the repository's command.
        for remote in ["origin", "plain", "local"] {
            let _ = machine.git(&["fetch", "--", remote]).output().unwrap();
            assert!(seen.exists(), "{remote}: the setup");
            fs::remove_file(&seen).unwrap();
        }
        let data = tempfile::tempdir().unwrap();
        let auth = auth(data.path());
        for remote in ["origin", "plain", "local"] {
            let out = machine
                .hardened(&auth)
                .args(["fetch", "--", remote])
                .output()
                .unwrap();
            assert!(!out.status.success(), "{remote}");
            assert!(!seen.exists(), "{remote}: the repo's command ran");
        }
    }

    #[test]
    fn an_inherited_git_dir_or_common_dir_cannot_point_the_call_at_another_repositorys_config() {
        let machine = Machine::new();
        // A second repository whose config turns TLS verification off for github.com, which
        // a URL-scoped key does over the call's `-c` setting.
        let other = tempfile::tempdir().unwrap();
        let other = other.path().to_str().unwrap();
        machine.git_ok(&["init", "-q", other]);
        machine.git_ok(&[
            "-C",
            other,
            "config",
            "http.https://github.com/.sslVerify",
            "false",
        ]);
        let git_dir = format!("{other}/.git");
        let verify = |command: &mut Command| {
            let out = command
                .args([
                    "config",
                    "--get-urlmatch",
                    "http.sslVerify",
                    "https://github.com/owner/repo.git",
                ])
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        let data = tempfile::tempdir().unwrap();
        let auth = auth(data.path());
        // The config file is in the common directory, so either variable picks it.
        for name in ["GIT_DIR", "GIT_COMMON_DIR"] {
            // The setup works: git reads the repository the variable names, not the working
            // directory's.
            assert_eq!(
                verify(machine.git(&[]).env(name, &git_dir)),
                "false\n",
                "{name}: the setup"
            );
            // Inherited from the daemon's environment: the call reads the repository it runs
            // in.
            let mut inherited = machine.git(&[]);
            inherited.env(name, &git_dir);
            auth.apply(&mut inherited);
            assert_eq!(verify(&mut inherited), "true\n", "{name}");
            // Set by the caller after `apply`: kept.
            assert_eq!(
                verify(machine.hardened(&auth).env(name, &git_dir)),
                "false\n",
                "{name}: set after apply"
            );
        }
    }

    #[test]
    fn a_fetch_from_a_local_repository_needs_the_file_transport_set_after_apply() {
        let machine = Machine::new();
        let origin = machine.repo.to_str().unwrap();
        let data = tempfile::tempdir().unwrap();
        let auth = auth(data.path());
        let refused = machine
            .hardened(&auth)
            .args(["ls-remote", "--", origin])
            .output()
            .unwrap();
        assert!(!refused.status.success());
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("transport 'file' not allowed"),
            "{refused:?}"
        );
        let allowed = machine
            .hardened(&auth)
            .env("GIT_ALLOW_PROTOCOL", "https:file")
            .args(["ls-remote", "--", origin])
            .output()
            .unwrap();
        assert!(allowed.status.success(), "{allowed:?}");
    }

    #[test]
    fn a_login_with_no_token_is_refused_and_nothing_is_written() {
        let data = tempfile::tempdir().unwrap();
        let secrets = secrets_with("someone-else", TOKEN);
        for login in ["rawphp", "bad/name", ""] {
            let error = GitAuth::for_login(&secrets, login, data.path()).unwrap_err();
            assert!(matches!(error, NoToken::Unset { .. }), "{error:?}");
        }
        let blank = secrets_with(LOGIN, "  \n");
        let error = GitAuth::for_login(&blank, LOGIN, data.path()).unwrap_err();
        assert!(matches!(error, NoToken::Unset { .. }), "{error:?}");
        assert!(!data.path().join(ASKPASS).exists());
    }

    mod host_tokens {
        use super::*;

        const HOST_TOKEN: &str = "madeUpHostToken1234567890abcdef";

        fn for_host(host: &str, user: &str, data_dir: &Path) -> GitAuth {
            let held = HostToken {
                name: "service:secret-name".to_owned(),
                user: user.to_owned(),
                token: HOST_TOKEN.to_owned(),
            };
            let auth = GitAuth::for_host(host, held, data_dir).unwrap();
            settle(Command::new(data_dir.join(SERVICE_ASKPASS)).arg("probe"));
            auth
        }

        fn answer(auth: &GitAuth, prompt: &str) -> Option<String> {
            let asked = run_fake_git(auth, &["fetch"]);
            let out = spawn(
                Command::new(&asked.env["GIT_ASKPASS"])
                    .env_clear()
                    .envs(&asked.env)
                    .arg(prompt)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .wait_with_output()
            .unwrap();
            let said = String::from_utf8(out.stdout).unwrap();
            assert_eq!(out.status.success(), !said.is_empty(), "{prompt}");
            (!said.is_empty()).then_some(said)
        }

        #[test]
        fn the_script_answers_the_two_prompts_of_its_own_host_and_no_other() {
            let data = tempfile::tempdir().unwrap();
            let auth = for_host("gitlab.com", "oauth2", data.path());
            assert_eq!(
                answer(&auth, "Username for 'https://gitlab.com': ").as_deref(),
                Some("oauth2\n")
            );
            assert_eq!(
                answer(&auth, "Password for 'https://oauth2@gitlab.com': "),
                Some(format!("{HOST_TOKEN}\n"))
            );
            for prompt in [
                "Username for 'https://github.com': ",
                "Password for 'https://oauth2@github.com': ",
                "Username for 'https://evil.example': ",
                "Password for 'https://oauth2@evil.example': ",
                "Password for 'https://oauth2@gitlab.com.evil.example': ",
                "Password for 'https://oauth2@evil.gitlab.com': ",
                "Password for 'https://oauth2@gitlabxcom': ",
                "Password for 'https://oauth2@gitlab.com:8443': ",
                "Password for 'https://alice@gitlab.com': ",
                "Password for 'https://gitlab.com': ",
                "Password for 'http://oauth2@gitlab.com': ",
                "Username for 'http://gitlab.com': ",
                "Password for 'https://oauth2@gitlab.com'",
                "x Password for 'https://oauth2@gitlab.com': ",
                "",
            ] {
                assert_eq!(answer(&auth, prompt), None, "{prompt}");
            }
        }

        #[test]
        fn a_host_or_user_with_a_pattern_character_matches_only_itself() {
            let data = tempfile::tempdir().unwrap();
            let auth = for_host("git.example.com", "*", data.path());
            assert!(answer(&auth, "Password for 'https://*@git.example.com': ").is_some());
            assert!(answer(&auth, "Password for 'https://%2A@git.example.com': ").is_some());
            assert_eq!(
                answer(&auth, "Password for 'https://bob@git.example.com': "),
                None
            );
        }

        #[test]
        fn a_github_token_is_answered_for_no_host_a_service_token_serves() {
            let data = tempfile::tempdir().unwrap();
            let auth = auth(data.path());
            for host in ["gitlab.com", "bitbucket.org", "git.example.com"] {
                for prompt in [
                    format!("Username for 'https://{host}': "),
                    format!("Password for 'https://{LOGIN}@{host}': "),
                ] {
                    assert_eq!(answer(&auth, &prompt), None, "{prompt}");
                }
            }
        }

        #[test]
        fn real_git_gives_the_token_to_its_own_host_only_whatever_the_user_name() {
            for user in [
                "oauth2",
                "x-bitbucket-api-token-auth",
                "bob@example.com",
                "a b",
            ] {
                let machine = Machine::new();
                let data = tempfile::tempdir().unwrap();
                let auth = for_host("git.example.com", user, data.path());
                let own = fill(&mut machine.hardened(&auth), "git.example.com");
                let text = String::from_utf8_lossy(&own.stdout);
                assert!(text.contains(&format!("username={user}\n")), "{user}");
                assert!(text.contains(&format!("password={HOST_TOKEN}\n")), "{user}");
                for host in ["evil.example", "github.com", "git.example.com:8443"] {
                    let other = fill(&mut machine.hardened(&auth), host);
                    assert!(!other.status.success(), "{user} {host}");
                    assert!(
                        !String::from_utf8_lossy(&other.stdout).contains(HOST_TOKEN),
                        "{user} {host}"
                    );
                }
            }
        }

        #[test]
        fn the_call_is_hardened_as_a_github_logins_is() {
            let data = tempfile::tempdir().unwrap();
            let github = run_fake_git(&auth(data.path()), &["fetch"]);
            let host = run_fake_git(&for_host("gitlab.com", "oauth2", data.path()), &["fetch"]);
            assert_eq!(host.argv, github.argv);
            let without = |seen: &Seen| {
                let mut env = seen.env.clone();
                for name in [
                    "GIT_ASKPASS",
                    TOKEN_VAR,
                    HOST_VAR,
                    USER_VAR,
                    ENCODED_USER_VAR,
                    "PWD",
                    "_",
                ] {
                    env.remove(name);
                }
                env
            };
            assert_eq!(without(&host), without(&github));
            assert!(!github.env.contains_key(HOST_VAR));
            assert!(!host.argv.contains(HOST_TOKEN));
        }

        #[test]
        fn the_script_holds_no_token_and_the_debug_form_shows_only_the_name() {
            let data = tempfile::tempdir().unwrap();
            let auth = for_host("gitlab.com", "oauth2", data.path());
            let path = data.path().join(SERVICE_ASKPASS);
            let text = fs::read_to_string(&path).unwrap();
            assert!(!text.contains(HOST_TOKEN));
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o700);
            let debug = format!("{auth:?}");
            assert!(debug.contains("service:secret-name"), "{debug}");
            assert!(!debug.contains(HOST_TOKEN), "{debug}");
        }

        mod a_remote_that_redirects {
            use std::io::{BufRead, BufReader};
            use std::net::{TcpListener, TcpStream};
            use std::sync::{Arc, Mutex};
            use std::time::Duration;

            use ring::rand::SystemRandom;
            use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
            use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
            use rustls::{ServerConfig, ServerConnection, Stream};

            use super::*;

            const OTHER_HOST: &str = "evil.example";
            const ECDSA_WITH_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
            const EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
            const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
            const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];

            #[derive(Clone, Debug, PartialEq)]
            struct Asked {
                host: String,
                path: String,
                authorization: Option<String>,
            }

            struct Hosts {
                proxy: String,
                asked: Arc<Mutex<Vec<Asked>>>,
            }

            impl Hosts {
                fn start() -> Self {
                    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                    let proxy = format!("http://{}", listener.local_addr().unwrap());
                    let asked = Arc::new(Mutex::new(Vec::new()));
                    let tls = tls();
                    let log = Arc::clone(&asked);
                    std::thread::spawn(move || {
                        for stream in listener.incoming() {
                            let (tls, log) = (Arc::clone(&tls), Arc::clone(&log));
                            std::thread::spawn(move || serve(stream.unwrap(), tls, &log));
                        }
                    });
                    Self { proxy, asked }
                }

                fn ls_remote(&self, auth: &GitAuth, path: &str) -> (Output, Vec<Asked>) {
                    let machine = Machine::new();
                    let mut git = machine.hardened(auth);
                    for name in ["NO_PROXY", "no_proxy"] {
                        git.env_remove(name);
                    }
                    let out = spawn(
                        git.env("https_proxy", &self.proxy)
                            .env("GIT_SSL_NO_VERIFY", "1")
                            .env("LC_ALL", "C")
                            .args(["ls-remote", &format!("https://gitlab.com{path}")])
                            .stdin(Stdio::null())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped()),
                    )
                    .wait_with_output()
                    .unwrap();
                    (out, std::mem::take(&mut self.asked.lock().unwrap()))
                }
            }

            fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
                let body = parts.concat();
                let [high, low] = u16::try_from(body.len()).unwrap().to_be_bytes();
                let length: &[u8] = match (high, low) {
                    (0, 0..=0x7f) => &[low],
                    (0, _) => &[0x81, low],
                    _ => &[0x82, high, low],
                };
                [&[tag], length, &body].concat()
            }

            fn bits(bytes: &[u8]) -> Vec<u8> {
                der(0x03, &[&[0], bytes])
            }

            fn tls() -> Arc<ServerConfig> {
                let random = SystemRandom::new();
                let algorithm = &ECDSA_P256_SHA256_ASN1_SIGNING;
                let key = EcdsaKeyPair::generate_pkcs8(algorithm, &random).unwrap();
                let pair = EcdsaKeyPair::from_pkcs8(algorithm, key.as_ref(), &random).unwrap();
                let signed_with = [&[0x30, 10, 0x06, 8], ECDSA_WITH_SHA256].concat();
                let attribute = der(
                    0x30,
                    &[&[0x06, 3], COMMON_NAME, &[0x0c, 4], b"test".as_slice()],
                );
                let name = der(0x30, &[&der(0x31, &[&attribute])]);
                let day = |text: &[u8]| [&[0x17, 13], text].concat();
                let lifetime = der(0x30, &[&day(b"200101000000Z"), &day(b"491231000000Z")]);
                let curve = der(0x30, &[&[0x06, 7], EC_PUBLIC_KEY, &[0x06, 8], P256]);
                let public = der(0x30, &[&curve, &bits(pair.public_key().as_ref())]);
                let certified = der(
                    0x30,
                    &[
                        &[0xa0, 3, 0x02, 1, 2],
                        &[0x02, 1, 1],
                        &signed_with,
                        &name,
                        &lifetime,
                        &name,
                        &public,
                    ],
                );
                let signature = pair.sign(&random, &certified).unwrap();
                let certificate = der(0x30, &[&certified, &signed_with, &bits(signature.as_ref())]);
                let provider = Arc::new(rustls::crypto::ring::default_provider());
                let config = ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .with_no_client_auth()
                    .with_single_cert(
                        vec![CertificateDer::from(certificate)],
                        PrivateKeyDer::from(PrivatePkcs8KeyDer::from(key.as_ref().to_vec())),
                    )
                    .unwrap();
                Arc::new(config)
            }

            fn head(reader: impl std::io::Read) -> Vec<String> {
                BufReader::new(reader)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect()
            }

            fn serve(mut stream: TcpStream, tls: Arc<ServerConfig>, log: &Mutex<Vec<Asked>>) {
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                let connect = head(&stream);
                let Some(host) = connect
                    .first()
                    .and_then(|line| line.strip_prefix("CONNECT "))
                    .and_then(|line| line.split_once(":443 "))
                    .map(|(host, _)| host.to_owned())
                else {
                    return;
                };
                stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
                let mut connection = ServerConnection::new(tls).unwrap();
                let mut secure = Stream::new(&mut connection, &mut stream);
                let request = head(&mut secure);
                let Some(path) = request.first().and_then(|line| line.split(' ').nth(1)) else {
                    return;
                };
                let authorization = request.iter().find_map(|line| {
                    let (name, value) = line.split_once(": ")?;
                    name.eq_ignore_ascii_case("authorization")
                        .then(|| value.to_owned())
                });
                let signed_in = authorization.is_some();
                log.lock().unwrap().push(Asked {
                    host: host.clone(),
                    path: path.to_owned(),
                    authorization,
                });
                let moves = host == "gitlab.com"
                    && (path.starts_with("/acme/moved.git/")
                        || signed_in && path.starts_with("/acme/moved-once-signed-in.git/"));
                let answer = if moves {
                    format!("302 Found\r\nLocation: https://{OTHER_HOST}{path}")
                } else if signed_in {
                    "404 Not Found".to_owned()
                } else {
                    "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"".to_owned()
                };
                let _ = write!(
                    secure,
                    "HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                secure.conn.send_close_notify();
                let _ = secure.flush();
            }

            fn sent_to<'a>(asked: &'a [Asked], host: &str) -> Vec<Option<&'a str>> {
                asked
                    .iter()
                    .filter(|asked| asked.host == host)
                    .map(|asked| asked.authorization.as_deref())
                    .collect()
            }

            fn basic() -> String {
                let pair = format!("oauth2:{HOST_TOKEN}");
                format!("Basic {}", crate::base64::encode(pair.as_bytes()))
            }

            #[test]
            fn to_another_host_gets_no_answer_there() {
                let data = tempfile::tempdir().unwrap();
                let auth = for_host("gitlab.com", "oauth2", data.path());
                let hosts = Hosts::start();

                let (_, asked) = hosts.ls_remote(&auth, "/acme/widget.git");
                assert_eq!(
                    sent_to(&asked, "gitlab.com"),
                    [None, Some(basic().as_str())],
                    "the token's own host is answered"
                );

                let (out, asked) = hosts.ls_remote(&auth, "/acme/moved.git");
                let said = String::from_utf8_lossy(&out.stderr);
                assert!(!out.status.success(), "{said}");
                assert!(
                    said.contains("could not read Username for 'https://evil.example'"),
                    "{said}"
                );
                assert!(!said.contains(HOST_TOKEN));
                assert_eq!(sent_to(&asked, "gitlab.com"), [None]);
                assert_eq!(sent_to(&asked, OTHER_HOST), [None]);
            }

            #[test]
            fn after_its_own_host_took_the_token_sends_none_to_the_other() {
                let data = tempfile::tempdir().unwrap();
                let auth = for_host("gitlab.com", "oauth2", data.path());

                let (out, asked) =
                    Hosts::start().ls_remote(&auth, "/acme/moved-once-signed-in.git");
                let said = String::from_utf8_lossy(&out.stderr);
                assert!(!out.status.success(), "{said}");
                assert_eq!(
                    sent_to(&asked, "gitlab.com"),
                    [None, Some(basic().as_str())]
                );
                let other = sent_to(&asked, OTHER_HOST);
                assert!(!other.is_empty(), "the redirect was not followed: {said}");
                assert!(other.iter().all(Option::is_none), "{other:?}");
            }
        }
    }

    mod a_login_in_another_case {
        use super::*;

        #[test]
        fn the_token_held_under_the_other_spelling_is_the_one_used() {
            let data = tempfile::tempdir().unwrap();
            let secrets = secrets_with("FM_BOT", TOKEN);
            let auth = GitAuth::for_login(&secrets, "fm_bot", data.path()).unwrap();
            assert!(auth.token == TOKEN, "git is given another token");
            let usable = usable_token(&secrets, "fm_bot").unwrap();
            assert!(usable.as_deref() == Some(TOKEN), "no usable token");
        }

        #[test]
        fn another_login_is_still_refused() {
            let data = tempfile::tempdir().unwrap();
            let secrets = secrets_with("FM_BOT", TOKEN);
            let error = GitAuth::for_login(&secrets, "octocat", data.path()).unwrap_err();
            assert!(
                matches!(&error, NoToken::Unset { login } if login == "octocat"),
                "{error:?}"
            );
            assert!(usable_token(&secrets, "octocat").unwrap().is_none());
        }

        #[test]
        fn the_first_login_listed_is_used_though_it_is_held_in_another_case() {
            let secrets = secrets_with("FM_BOT", TOKEN);
            let other = format!("{TOKEN}-of-octocat");
            secrets.set("github:octocat", &other).unwrap();
            let first = |logins: [&str; 2]| {
                let login = first_login_with_token(&secrets, &logins.map(str::to_owned))
                    .unwrap()
                    .unwrap();
                let token = usable_token(&secrets, &login).unwrap();
                (login, token)
            };
            let (login, token) = first(["fm_bot", "octocat"]);
            assert_eq!(login, "fm_bot");
            assert!(token.as_deref() == Some(TOKEN), "another login's token");
            let (login, token) = first(["octocat", "fm_bot"]);
            assert_eq!(login, "octocat");
            assert!(token.as_deref() == Some(&*other), "another login's token");
        }
    }

    /// A store whose every read fails.
    struct Unreadable;

    impl Secrets for Unreadable {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: PathBuf::from("/secrets.json"),
            })
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_store_error_and_nothing_is_written() {
        let data = tempfile::tempdir().unwrap();
        let error = GitAuth::for_login(&Unreadable, LOGIN, data.path()).unwrap_err();
        assert!(matches!(error, NoToken::Store { .. }), "{error:?}");
        assert!(error.to_string().contains(LOGIN), "{error}");
        assert!(!data.path().join(ASKPASS).exists());
    }

    #[test]
    fn a_token_git_could_not_be_given_whole_is_refused_and_named_by_login_only() {
        let data = tempfile::tempdir().unwrap();
        for token in [format!("{TOKEN}\nmore"), format!("{TOKEN}\0")] {
            let error =
                GitAuth::for_login(&secrets_with(LOGIN, &token), LOGIN, data.path()).unwrap_err();
            assert!(matches!(error, NoToken::Unset { .. }), "{error:?}");
            assert!(!error.to_string().contains(TOKEN), "{error}");
            assert!(!format!("{error:?}").contains(TOKEN), "{error:?}");
        }
    }

    #[test]
    fn a_token_around_whitespace_is_given_trimmed() {
        let data = tempfile::tempdir().unwrap();
        let auth = GitAuth::for_login(
            &secrets_with(LOGIN, &format!(" {TOKEN}\n")),
            LOGIN,
            data.path(),
        )
        .unwrap();
        let seen = run_fake_git(&auth, &["fetch"]);
        assert_eq!(seen.env.get(TOKEN_VAR).map(String::as_str), Some(TOKEN));
    }

    #[test]
    fn a_token_the_daemon_holds_is_given_trimmed_under_the_label() {
        let data = tempfile::tempdir().unwrap();
        let auth = GitAuth::with_token(
            "app:original-solutions",
            &format!(" {TOKEN}\n"),
            data.path(),
        )
        .unwrap();
        assert_eq!(auth.login(), "app:original-solutions");
        let seen = run_fake_git(&auth, &["fetch"]);
        assert_eq!(seen.env.get(TOKEN_VAR).map(String::as_str), Some(TOKEN));
        assert!(data.path().join(ASKPASS).exists());
    }

    #[test]
    fn a_blank_or_control_token_the_daemon_holds_is_unset_and_nothing_is_written() {
        let data = tempfile::tempdir().unwrap();
        for token in ["", "  \n", &format!("{TOKEN}\nmore"), &format!("{TOKEN}\0")] {
            let error = GitAuth::with_token("app:o", token, data.path()).unwrap_err();
            assert!(
                matches!(&error, NoToken::Unset { login } if login == "app:o"),
                "{error:?}"
            );
            assert!(!error.to_string().contains(TOKEN), "{error}");
            assert!(!format!("{error:?}").contains(TOKEN), "{error:?}");
        }
        assert!(!data.path().join(ASKPASS).exists());
    }

    #[test]
    fn the_debug_form_of_a_held_token_shows_the_label_and_not_the_token() {
        let data = tempfile::tempdir().unwrap();
        let auth = GitAuth::with_token("app:o", TOKEN, data.path()).unwrap();
        let shown = format!("{auth:?}");
        assert!(!shown.contains(TOKEN), "{shown}");
        assert!(shown.contains("app:o"), "{shown}");
    }

    #[test]
    fn a_missing_data_directory_is_an_askpass_error_that_names_no_token() {
        let data = tempfile::tempdir().unwrap();
        let missing = data.path().join("missing");
        let error = GitAuth::for_login(&secrets_with(LOGIN, TOKEN), LOGIN, &missing).unwrap_err();
        assert!(matches!(error, NoToken::Askpass { .. }), "{error:?}");
        assert!(!error.to_string().contains(TOKEN), "{error}");
    }

    #[test]
    fn the_debug_form_shows_the_login_and_not_the_token() {
        let data = tempfile::tempdir().unwrap();
        let shown = format!("{:?}", auth(data.path()));
        assert!(!shown.contains(TOKEN), "{shown}");
        assert!(shown.contains(LOGIN), "{shown}");
    }

    #[test]
    fn an_askpass_script_as_it_should_be_is_left_as_it_is() {
        let data = tempfile::tempdir().unwrap();
        auth(data.path());
        let askpass = data.path().join(ASKPASS);
        let before = fs::symlink_metadata(&askpass).unwrap().ino();
        auth(data.path());
        assert_eq!(fs::symlink_metadata(&askpass).unwrap().ino(), before);
    }

    #[test]
    fn an_askpass_script_with_another_mode_or_content_is_replaced() {
        let data = tempfile::tempdir().unwrap();
        auth(data.path());
        let askpass = data.path().join(ASKPASS);
        let script = fs::read(&askpass).unwrap();
        for (mode, content) in [
            (0o755, script.clone()),
            (0o700, b"#!/bin/sh\necho stale\n".to_vec()),
        ] {
            fs::remove_file(&askpass).unwrap();
            fs::write(&askpass, &content).unwrap();
            fs::set_permissions(&askpass, fs::Permissions::from_mode(mode)).unwrap();
            auth(data.path());
            let meta = fs::symlink_metadata(&askpass).unwrap();
            assert_eq!(meta.permissions().mode() & 0o7777, 0o700, "{mode:o}");
            assert_eq!(fs::read(&askpass).unwrap(), script, "{mode:o}");
        }
    }

    #[test]
    fn a_symlink_in_place_of_the_askpass_script_is_replaced_not_followed() {
        let data = tempfile::tempdir().unwrap();
        auth(data.path());
        let askpass = data.path().join(ASKPASS);
        // A link to a copy of the script itself, 0700, is still not the script.
        let target = data.path().join("elsewhere");
        fs::rename(&askpass, &target).unwrap();
        let held = fs::read(&target).unwrap();
        std::os::unix::fs::symlink(&target, &askpass).unwrap();
        auth(data.path());
        assert!(
            fs::symlink_metadata(&askpass)
                .unwrap()
                .file_type()
                .is_file()
        );
        assert_eq!(fs::read(&target).unwrap(), held);
        assert_eq!(
            fs::symlink_metadata(&target).unwrap().permissions().mode() & 0o7777,
            0o700
        );
    }

    #[test]
    fn two_logins_share_the_script_and_each_child_gets_its_own_token() {
        let data = tempfile::tempdir().unwrap();
        let secrets = secrets_with(LOGIN, TOKEN);
        secrets.set("github:other-login", OTHER_TOKEN).unwrap();
        let first = GitAuth::for_login(&secrets, LOGIN, data.path()).unwrap();
        let second = GitAuth::for_login(&secrets, "other-login", data.path()).unwrap();
        let seen_first = run_fake_git(&first, &["fetch"]);
        let seen_second = run_fake_git(&second, &["fetch"]);
        assert_eq!(
            seen_first.env.get(TOKEN_VAR).map(String::as_str),
            Some(TOKEN)
        );
        assert_eq!(
            seen_second.env.get(TOKEN_VAR).map(String::as_str),
            Some(OTHER_TOKEN)
        );
        assert_eq!(
            seen_first.env.get("GIT_ASKPASS"),
            seen_second.env.get("GIT_ASKPASS")
        );
    }

    #[test]
    fn helpers_off_env_holds_no_token_and_blanks_every_askpass_and_token_it_could_inherit() {
        let env: BTreeMap<String, String> = helpers_off_env().into_iter().collect();
        assert!(!env.contains_key(TOKEN_VAR));
        for (key, value) in &env {
            assert!(!value.contains(TOKEN), "{key}");
        }
        for (key, value) in [
            ("GH_TOKEN", ""),
            ("GITHUB_TOKEN", ""),
            ("GH_ENTERPRISE_TOKEN", ""),
            ("GITHUB_ENTERPRISE_TOKEN", ""),
            ("GH_CONFIG_DIR", "/dev/null"),
            ("GIT_ASKPASS", ""),
            ("SSH_ASKPASS", ""),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
            ("GIT_CONFIG_COUNT", "0"),
            ("GIT_CONFIG_PARAMETERS", ""),
        ] {
            assert_eq!(env.get(key).map(String::as_str), Some(value), "{key}");
        }
    }

    #[test]
    fn helpers_off_env_gives_gh_a_config_directory_it_cannot_read() {
        // gh takes a config file that is not there as no config, and then still asks the
        // keyring; one it cannot open for another reason stops it before it reads a token.
        let env: BTreeMap<String, String> = helpers_off_env().into_iter().collect();
        let dir = Path::new(&env["GH_CONFIG_DIR"]);
        assert!(dir.exists() && !dir.is_dir(), "{}", dir.display());
        let error = fs::File::open(dir.join("config.yml")).unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::NotFound, "{error}");
    }

    #[test]
    fn helpers_off_env_leaves_git_no_credential_helper_from_the_global_or_system_config() {
        let machine = Machine::new();
        // The repository's own helpers are not the machine's config; these are.
        machine.git_ok(&["config", "--unset", "credential.helper"]);
        machine.git_ok(&["config", "--unset", "credential.https://github.com.helper"]);
        let get = |env: &[(String, String)]| {
            let out = machine
                .git(&["config", "--get-all", "credential.helper"])
                .envs(env.iter().map(|(key, value)| (key, value)))
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        // How many of the test's own helpers git lists. Apple's git also reads a gitconfig of
        // its own (naming `osxkeychain`) that `GIT_CONFIG_SYSTEM` does not replace, so the
        // setup counts only the test's helpers; with the whole environment, git lists none.
        let ours = |listed: &str| {
            listed
                .lines()
                .filter(|line| *line == machine.helper)
                .count()
        };
        assert_eq!(ours(&get(&[])), 2, "the setup");
        for (key, value) in [
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ] {
            let one = [(key.to_owned(), value.to_owned())];
            assert_eq!(ours(&get(&one)), 1, "{key} alone");
        }
        assert_eq!(get(&helpers_off_env()), "");
    }

    #[test]
    fn helpers_off_env_keeps_a_terminals_git_from_an_askpass_or_helper_it_inherits() {
        let machine = Machine::new();
        machine.git_ok(&["config", "--unset", "credential.helper"]);
        machine.git_ok(&["config", "--unset", "credential.https://github.com.helper"]);
        let dir = tempfile::tempdir().unwrap();
        let answers = dir.path().join("answers");
        script(&answers, &format!("printf '%s\\n' '{OTHER_TOKEN}'"));
        let answers = answers.to_str().unwrap().to_owned();
        let helper = machine.helper.clone();
        let inherited: [&[(&str, &str)]; 4] = [
            &[("GIT_ASKPASS", &answers)],
            &[("SSH_ASKPASS", &answers)],
            &[
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "credential.helper"),
                ("GIT_CONFIG_VALUE_0", &helper),
            ],
            &[(
                "GIT_CONFIG_PARAMETERS",
                &format!("'credential.helper'='{helper}'"),
            )],
        ];
        for env in inherited {
            // In the daemon's environment, with the global and system config off.
            let terminal = || {
                let mut command = machine.git(&[]);
                command
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", "/dev/null")
                    .envs(env.iter().copied());
                command
            };
            let unguarded = fill(&mut terminal(), "github.com");
            assert_eq!(tokens_in(&unguarded), (false, true), "{env:?}: the setup");
            let guarded = fill(terminal().envs(helpers_off_env()), "github.com");
            assert!(!guarded.status.success(), "{env:?}");
            assert_eq!(tokens_in(&guarded), (false, false), "{env:?}");
        }
    }

    mod local_remote {
        use super::*;

        fn protocol(remote: &str) -> Option<String> {
            let mut git = Command::new("git");
            harden_env(&mut git);
            allow_local_remote(&mut git, remote);
            let (name, value) = allowed_protocols(&git)?;
            assert_eq!(name, "GIT_ALLOW_PROTOCOL");
            Some(value)
        }

        #[test]
        fn a_local_remote_also_allows_the_file_transport() {
            assert_eq!(
                protocol("/srv/repos/o/r.git").as_deref(),
                Some("https:file")
            );
            assert_eq!(
                protocol("file:///srv/repos/o/r.git").as_deref(),
                Some("https:file")
            );
        }

        #[test]
        fn a_call_kept_to_local_remotes_allows_the_file_transport_alone() {
            let mut git = Command::new("git");
            harden(&mut git);
            only_local_remotes(&mut git);
            assert_eq!(
                allowed_protocols(&git),
                Some(("GIT_ALLOW_PROTOCOL".to_owned(), "file".to_owned()))
            );
        }

        #[test]
        fn any_other_remote_keeps_https_alone() {
            for remote in [
                "https://github.com/o/r.git",
                "git@github.com:o/r.git",
                "srv/r.git",
                "",
            ] {
                assert_eq!(protocol(remote).as_deref(), Some("https"), "{remote}");
            }
        }
    }
}

#[cfg(test)]
mod owners_round {
    use std::ffi::OsStr;
    use std::path::Path;
    use std::process::Command;

    use super::*;

    fn set<'a>(command: &'a Command, name: &str) -> Option<Option<&'a OsStr>> {
        command
            .get_envs()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    #[test]
    fn in_repo_points_git_at_the_one_repository() {
        let mut git = Command::new("git");
        in_repo(&mut git, Path::new("/data/lease.git"));
        for name in ["GIT_DIR", "GIT_COMMON_DIR"] {
            assert_eq!(
                set(&git, name),
                Some(Some(OsStr::new("/data/lease.git"))),
                "{name}"
            );
        }
    }

    #[test]
    fn gh_without_prompts_turns_off_its_prompts_and_its_update_notice() {
        let mut gh = Command::new("gh");
        gh_without_prompts(&mut gh);
        for name in ["GH_PROMPT_DISABLED", "GH_NO_UPDATE_NOTIFIER"] {
            assert_eq!(set(&gh, name), Some(Some(OsStr::new("1"))), "{name}");
        }
    }
}
