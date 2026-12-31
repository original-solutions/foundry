use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{MachineId, TerminalId};
use foundry_proto::settings::Project;
use futures::StreamExt as _;
use serde::Serialize;
use serde_yaml_ng::Value;
use uuid::Uuid;

use crate::factory::github_repo;
use crate::git_auth::{GH_TOKEN_VAR, gh_without_prompts, github_page};
use crate::github_http::{Http, Method, Reply, Request};
use crate::lock::lock;
use crate::private_folder;
use crate::process::output_within;
use crate::secrets::{Secrets, store_confirmed};
use crate::sign_in_terminal::{
    Cancelled, DEADLINE, GITHUB_SIGN_INS, Holds, KEPT, SAY_FIRST, TOO_LATE, Watch, close,
    remove_folder, watch,
};
use crate::store::Store;
use crate::sync::on_store;
use crate::terminals::{TerminalError, Terminals};

const HOST: &str = "github.com";

const GH_CONFIG_DIR_VAR: &str = "GH_CONFIG_DIR";

const NO_EXPIRING: &str = "--no-expiring";

const EXPIRING_KEYS: [&str; 4] = [
    "refreshable_oauth_token",
    "refresh_token",
    "expires_at",
    "expires_in",
];

const ASKED_AT_ONCE: usize = 8;

pub const WHICH_ACCOUNT: &str = "GitHub signs in the account your browser is signed in to. To use a different account, open the link in a private window.";

pub const NO_GH: &str = "GitHub CLI (gh) is not installed on this machine. Install it from https://cli.github.com, then start the sign-in again.";

pub const NOT_FINISHED: &str = "The sign-in ended before GitHub signed anyone in, so nothing was stored. Start it again and finish the login in your browser.";

pub const UNREACHABLE: &str = "GitHub could not be reached from this machine, so nothing was stored. Check the machine's connection, then start the sign-in again.";

pub const NOT_CHECKED: &str = "GitHub did not confirm which account signed in, so nothing was stored. Start the sign-in again; if it fails again, this machine's daemon log says why.";

pub const NO_SETTINGS: &str = "GitHub signed the account in, but this machine could not read its own settings, so nothing was stored. Start the sign-in again; if it fails again, this machine's daemon log says why.";

pub const EXPIRING: &str = "GitHub gave this sign-in a token that expires. Foundry does not refresh one, so nothing was stored. Make a token on GitHub and paste it here instead.";

pub const NOT_STORED: &str = "The login worked, but its token could not be stored on this machine. Start the sign-in again; if it fails again, this machine's daemon log says why.";

#[derive(Clone, Copy, Debug)]
struct Timing {
    deadline: Duration,
    kept: Duration,
    help: Duration,
    repos: Duration,
}

impl Timing {
    const DAEMON: Self = Self {
        deadline: DEADLINE,
        kept: KEPT,
        help: Duration::from_secs(10),
        repos: Duration::from_secs(60),
    };
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Repo {
    pub project: String,
    pub repo: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    SignedIn {
        login: String,
        no_push: Vec<Repo>,
        unchecked: Vec<Repo>,
    },
    Failed {
        reason: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum SignInError {
    #[error("{NO_GH}")]
    NoGh,
    #[error("the sign-in's folder could not be made: {0}")]
    Folder(io::ErrorKind),
    #[error("gh could not be run: {0}")]
    Gh(io::ErrorKind),
    #[error(transparent)]
    Terminal(#[from] TerminalError),
}

struct Entry {
    terminal: TerminalId,
    outcome: Outcome,
    cancelled: bool,
    storing: bool,
}

struct Inner {
    me: MachineId,
    dir: PathBuf,
    gh: PathBuf,
    store: Arc<Mutex<Store>>,
    terminals: Arc<dyn Holds>,
    secrets: Arc<dyn Secrets>,
    http: Arc<dyn Http>,
    timing: Timing,
    entries: Mutex<HashMap<Uuid, Entry>>,
}

#[derive(Clone)]
pub struct SignIns {
    inner: Arc<Inner>,
}

enum Credential {
    Missing,
    Unreadable,
    Expiring,
    Token { login: String, token: Arc<str> },
}

pub fn sweep(home: &Path) {
    let dir = home.join(GITHUB_SIGN_INS);
    if let Err(error) = crate::removal::gone(std::fs::remove_dir_all(&dir)) {
        tracing::warn!(folder = %dir.display(), %error, "the GitHub sign-in folders left behind were not deleted");
    }
}

impl SignIns {
    pub fn new(
        me: MachineId,
        home: &Path,
        gh: PathBuf,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        secrets: Arc<dyn Secrets>,
        http: Arc<dyn Http>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                me,
                dir: home.join(GITHUB_SIGN_INS),
                gh,
                store,
                terminals,
                secrets,
                http,
                timing: Timing::DAEMON,
                entries: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn me(&self) -> MachineId {
        self.inner.me
    }

    pub async fn start(&self) -> Result<(Uuid, TerminalId), SignInError> {
        let inner = self.inner.clone();
        tokio::spawn(inner.start())
            .await
            .unwrap_or(Err(SignInError::Folder(io::ErrorKind::Other)))
    }

    pub fn outcome(&self, id: Uuid) -> Option<Outcome> {
        lock(&self.inner.entries)
            .get(&id)
            .map(|entry| entry.outcome.clone())
    }

    pub async fn cancel(&self, id: Uuid) -> Cancelled {
        let terminal = match lock(&self.inner.entries).get_mut(&id) {
            None => return Cancelled::Unknown,
            Some(entry) if matches!(entry.outcome, Outcome::Failed { .. }) => {
                return Cancelled::Ended;
            }
            Some(entry) if entry.storing => return Cancelled::TooLate,
            Some(entry) => {
                entry.cancelled = true;
                entry.terminal
            }
        };
        close(self.inner.terminals.as_ref(), terminal).await
    }
}

fn failed(reason: &str) -> Outcome {
    Outcome::Failed {
        reason: reason.to_owned(),
    }
}

fn sign_in_argv(gh: &Path, no_expiring: bool) -> Vec<String> {
    let gh = gh.display().to_string();
    let mut argv: Vec<String> = [
        "sh",
        "-c",
        SAY_FIRST,
        WHICH_ACCOUNT,
        "env",
        "-u",
        GH_TOKEN_VAR,
        "-u",
        "GITHUB_TOKEN",
        "-u",
        "GH_DEBUG",
        "-u",
        "DEBUG",
        gh.as_str(),
        "auth",
        "login",
        "--hostname",
        HOST,
        "--git-protocol",
        "https",
        "--web",
        "--skip-ssh-key",
        "--scopes",
        "workflow",
        "--insecure-storage",
    ]
    .map(str::to_owned)
    .into();
    if no_expiring {
        argv.push(NO_EXPIRING.to_owned());
    }
    argv
}

fn expires(value: &Value) -> bool {
    match value {
        Value::Mapping(held) => held.iter().any(|(key, value)| {
            key.as_str().is_some_and(|key| EXPIRING_KEYS.contains(&key)) || expires(value)
        }),
        Value::Sequence(held) => held.iter().any(expires),
        _ => false,
    }
}

fn credential(text: &str) -> Credential {
    let Ok(hosts) = serde_yaml_ng::from_str::<Value>(text) else {
        return Credential::Unreadable;
    };
    let Some(host) = hosts.get(HOST) else {
        return Credential::Missing;
    };
    if expires(host) {
        return Credential::Expiring;
    }
    let Some(login) = host.get("user").and_then(Value::as_str) else {
        return Credential::Missing;
    };
    let token = host.get("oauth_token").or_else(|| {
        host.get("users")
            .and_then(|users| users.get(login))
            .and_then(|user| user.get("oauth_token"))
    });
    match token.and_then(Value::as_str) {
        Some(token) if !token.is_empty() => Credential::Token {
            login: login.to_owned(),
            token: token.into(),
        },
        _ => Credential::Missing,
    }
}

fn read_credential(dir: &Path) -> Credential {
    match std::fs::read_to_string(dir.join("hosts.yml")) {
        Ok(text) => credential(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Credential::Missing,
        Err(_) => Credential::Unreadable,
    }
}

fn field<T>(body: &str, read: impl FnOnce(&serde_json::Value) -> Option<T>) -> Option<T> {
    serde_json::from_str(body).ok().and_then(|body| read(&body))
}

fn on_github(project: &Project) -> Option<Repo> {
    if !github_page(&project.repo) {
        return None;
    }
    github_repo(&project.repo).map(|repo| Repo {
        project: project.name.clone(),
        repo,
    })
}

impl Inner {
    async fn start(self: Arc<Self>) -> Result<(Uuid, TerminalId), SignInError> {
        let id = Uuid::new_v4();
        let dir = self.dir.join(id.to_string());
        let made = dir.clone();
        tokio::task::spawn_blocking(move || private_folder::make_own(&made))
            .await
            .map_err(|_| SignInError::Folder(io::ErrorKind::Other))?
            .map_err(|error| SignInError::Folder(error.kind()))?;
        let terminal = match self.open(&dir).await {
            Ok(terminal) => terminal,
            Err(error) => {
                remove_folder(dir).await;
                return Err(error);
            }
        };
        lock(&self.entries).insert(
            id,
            Entry {
                terminal,
                outcome: Outcome::Pending,
                cancelled: false,
                storing: false,
            },
        );
        tokio::spawn(async move {
            let deadline = self.timing.deadline;
            let outcome = match watch(self.terminals.as_ref(), terminal, deadline).await {
                Watch::Ended => self.finish(id, dir).await,
                Watch::Late => {
                    remove_folder(dir).await;
                    failed(TOO_LATE)
                }
            };
            if let Some(entry) = lock(&self.entries).get_mut(&id) {
                entry.outcome = outcome;
            }
            tokio::time::sleep(self.timing.kept).await;
            lock(&self.entries).remove(&id);
        });
        Ok((id, terminal))
    }

    async fn open(&self, dir: &Path) -> Result<TerminalId, SignInError> {
        let mut help = tokio::process::Command::new(&self.gh);
        help.args(["auth", "login", "--help"])
            .env(GH_CONFIG_DIR_VAR, dir)
            .stdin(std::process::Stdio::null());
        gh_without_prompts(help.as_std_mut());
        let env: Vec<(String, String)> = help
            .as_std()
            .get_envs()
            .filter_map(|(name, value)| {
                Some((
                    name.to_string_lossy().into_owned(),
                    value?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        let no_expiring = match output_within(&mut help, self.timing.help).await {
            Some(Ok(help)) => [help.stdout, help.stderr]
                .iter()
                .any(|text| String::from_utf8_lossy(text).contains(NO_EXPIRING)),
            Some(Err(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Err(SignInError::NoGh);
            }
            Some(Err(error)) => return Err(SignInError::Gh(error.kind())),
            None => false,
        };
        let argv = sign_in_argv(&self.gh, no_expiring);
        Ok(self.terminals.hold(&argv, &env).await?)
    }

    fn cancelled(&self, id: Uuid) -> bool {
        lock(&self.entries)
            .get(&id)
            .is_none_or(|entry| entry.cancelled)
    }

    fn begins_storing(&self, id: Uuid) -> bool {
        match lock(&self.entries).get_mut(&id) {
            Some(entry) if !entry.cancelled => {
                entry.storing = true;
                true
            }
            _ => false,
        }
    }

    async fn ask(&self, path: String, bearer: Arc<str>) -> Result<Reply, String> {
        let http = self.http.clone();
        tokio::task::spawn_blocking(move || {
            http.send(&Request {
                method: Method::Get,
                path,
                bearer: bearer.as_ref().to_owned(),
                body: None,
            })
        })
        .await
        .unwrap_or_else(|_| Err("the call did not finish".to_owned()))
    }

    async fn finish(&self, id: Uuid, dir: PathBuf) -> Outcome {
        let from = dir.clone();
        let read = tokio::task::spawn_blocking(move || read_credential(&from)).await;
        remove_folder(dir).await;
        match read.unwrap_or(Credential::Unreadable) {
            Credential::Missing => {
                if self.cancelled(id) || self.ask("/meta".to_owned(), "".into()).await.is_ok() {
                    failed(NOT_FINISHED)
                } else {
                    failed(UNREACHABLE)
                }
            }
            Credential::Unreadable => {
                tracing::warn!(sign_in = %id, "the login gh wrote could not be read");
                failed(NOT_CHECKED)
            }
            Credential::Expiring => failed(EXPIRING),
            Credential::Token { login, token } => self
                .signed_in(id, &login, token)
                .await
                .unwrap_or_else(failed),
        }
    }

    async fn signed_in(
        &self,
        id: Uuid,
        written: &str,
        token: Arc<str>,
    ) -> Result<Outcome, &'static str> {
        let user = self
            .ask("/user".to_owned(), token.clone())
            .await
            .map_err(|error| {
                tracing::warn!(sign_in = %id, %error, "GitHub could not be asked who signed in");
                UNREACHABLE
            })?;
        let login = field(&user.body, |body| {
            body.get("login")?.as_str().map(str::to_owned)
        })
        .filter(|login| user.status == 200 && login.eq_ignore_ascii_case(written));
        let Some(login) = login else {
            tracing::warn!(sign_in = %id, status = user.status, "GitHub did not confirm who signed in");
            return Err(NOT_CHECKED);
        };
        let settings = on_store(&self.store, |store| store.settings())
            .await
            .map_err(|error| {
                tracing::warn!(sign_in = %id, %error, "the projects to check could not be read");
                NO_SETTINGS
            })?;
        let repos = settings.projects.iter().filter_map(on_github).collect();
        let (no_push, unchecked) = self.access(repos, token.clone()).await;
        if !self.begins_storing(id) {
            return Err(NOT_FINISHED);
        }
        let (secrets, name) = (self.secrets.clone(), login.clone());
        let stored =
            tokio::task::spawn_blocking(move || store_confirmed(secrets.as_ref(), &name, &token))
                .await;
        match stored {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                let cause = std::error::Error::source(&error).map(ToString::to_string);
                tracing::warn!(sign_in = %id, %error, cause, "the login's token could not be stored");
                return Err(NOT_STORED);
            }
            Err(_) => return Err(NOT_STORED),
        }
        Ok(Outcome::SignedIn {
            login,
            no_push,
            unchecked,
        })
    }

    async fn access(&self, repos: Vec<Repo>, token: Arc<str>) -> (Vec<Repo>, Vec<Repo>) {
        let until = tokio::time::Instant::now() + self.timing.repos;
        let paths: Vec<String> = repos
            .iter()
            .map(|repo| format!("/repos/{}", repo.repo))
            .collect();
        let mut asked = futures::stream::iter(paths)
            .enumerate()
            .map(|(at, path)| {
                let answer = self.can_push(path, token.clone());
                async move { (at, answer.await) }
            })
            .buffer_unordered(ASKED_AT_ONCE);
        let mut answers = HashMap::new();
        while let Ok(Some((at, answer))) = tokio::time::timeout_at(until, asked.next()).await {
            answers.insert(at, answer);
        }
        let (mut no_push, mut unchecked) = (Vec::new(), Vec::new());
        for (at, repo) in repos.into_iter().enumerate() {
            match answers.get(&at).copied().flatten() {
                Some(true) => {}
                Some(false) => no_push.push(repo),
                None => unchecked.push(repo),
            }
        }
        (no_push, unchecked)
    }

    async fn can_push(&self, path: String, token: Arc<str>) -> Option<bool> {
        let reply = self.ask(path, token).await.ok()?;
        if reply.status != 200 {
            return None;
        }
        field(&reply.body, |body| {
            body.get("permissions")?.get("push")?.as_bool()
        })
    }
}

#[cfg(test)]
pub(crate) mod a_terminal_that_sticks {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    use bytes::Bytes;
    use futures::future::BoxFuture;
    use futures::stream;
    use tempfile::TempDir;

    use super::*;
    use crate::secrets::MemorySecrets;
    use crate::sign_in_terminal::Watched;
    use crate::terminals::Output;

    struct NobodyAsks;

    impl Http for NobodyAsks {
        fn send(&self, request: &Request) -> Result<Reply, String> {
            panic!("a cancelled sign-in asked GitHub for {}", request.path)
        }

        fn api(&self) -> &str {
            "http://github.test"
        }
    }

    pub(crate) struct Terminal {
        ended: tokio::sync::watch::Sender<bool>,
        stuck: AtomicBool,
    }

    impl Terminal {
        pub(crate) fn sticks(&self, stuck: bool) {
            self.stuck.store(stuck, Ordering::SeqCst);
        }

        pub(crate) fn is_open(&self) -> bool {
            !*self.ended.borrow()
        }
    }

    impl Holds for Terminal {
        fn hold<'a>(
            &'a self,
            _argv: &'a [String],
            _env: &'a [(String, String)],
        ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
            Box::pin(async { Ok(TerminalId::random()) })
        }
    }

    impl Watched for Terminal {
        fn attach(&self, _id: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
            let mut ended = self.ended.subscribe();
            Box::pin(async move {
                let output: Output = stream::once(async move {
                    let _ = ended.wait_for(|ended| *ended).await;
                    Ok(Bytes::new())
                })
                .boxed();
                Ok(output)
            })
        }

        fn close(&self, id: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
            Box::pin(async move {
                if self.stuck.load(Ordering::SeqCst) {
                    return Err(TerminalError::Refused {
                        id,
                        reason: "its holder does not answer".into(),
                    });
                }
                self.ended.send_replace(true);
                Ok(())
            })
        }
    }

    pub(crate) struct Rig {
        _data: TempDir,
        pub(crate) terminal: Arc<Terminal>,
        pub(crate) sign_ins: SignIns,
    }

    impl Rig {
        pub(crate) fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Store::open(data.path().join("foundry.db")).unwrap();
            let store = Arc::new(Mutex::new(store));
            let gh = data.path().join("gh");
            std::fs::write(&gh, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            let terminal = Arc::new(Terminal {
                ended: tokio::sync::watch::Sender::new(false),
                stuck: false.into(),
            });
            let mut sign_ins = SignIns::new(
                me,
                &data.path().join("home"),
                gh,
                store.clone(),
                Arc::new(Terminals::new(
                    me,
                    store,
                    data.path(),
                    "a-holder-nobody-runs-here".into(),
                )),
                Arc::new(MemorySecrets::default()),
                Arc::new(NobodyAsks),
            );
            Arc::get_mut(&mut sign_ins.inner).unwrap().terminals = terminal.clone();
            Self {
                _data: data,
                terminal,
                sign_ins,
            }
        }

        pub(crate) async fn ended(&self, id: Uuid) -> Outcome {
            tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    match self.sign_ins.outcome(id).expect("the sign-in is known") {
                        Outcome::Pending => tokio::time::sleep(Duration::from_millis(10)).await,
                        outcome => return outcome,
                    }
                }
            })
            .await
            .expect("the sign-in ends within the wait")
        }
    }

    #[tokio::test]
    async fn a_cancel_says_it_is_still_open_and_the_next_one_ends_it() {
        let rig = Rig::new();
        let (id, _) = rig.sign_ins.start().await.unwrap();
        rig.terminal.sticks(true);

        for _ in 0..2 {
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::StillOpen);
            assert!(rig.terminal.is_open());
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        }
        rig.terminal.sticks(false);

        assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
        assert!(!rig.terminal.is_open());
        assert_eq!(rig.ended(id).await, failed(NOT_FINISHED));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt as _;

    use foundry_proto::ids::ProjectId;
    use tempfile::TempDir;

    use super::*;
    use crate::secrets::{Edit, MemorySecrets, SecretsError};
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(20);

    const TOKEN: &str = "gho_SignInFixtureToken0123456789abcdef";

    const NEXT_TOKEN: &str = "gho_NextFixtureToken9876543210fedcba";

    const REFRESH: &str = "ghr_RefreshFixtureToken0123456789abcd";

    type Answer = Result<(u16, String), String>;

    #[derive(Default)]
    struct FakeApi {
        answers: Mutex<BTreeMap<String, Answer>>,
        slow: Mutex<BTreeMap<String, Duration>>,
        seen: Mutex<Vec<(String, String)>>,
    }

    impl FakeApi {
        fn says(&self, path: &str, status: u16, body: &serde_json::Value) {
            lock(&self.answers).insert(path.to_owned(), Ok((status, body.to_string())));
        }

        fn down(&self, path: &str) {
            lock(&self.answers).insert(path.to_owned(), Err("connection refused".into()));
        }

        fn seen(&self) -> Vec<(String, String)> {
            lock(&self.seen).clone()
        }
    }

    impl Http for FakeApi {
        fn send(&self, request: &Request) -> Result<Reply, String> {
            lock(&self.seen).push((request.path.clone(), request.bearer.clone()));
            let slow = lock(&self.slow).get(&request.path).copied();
            if let Some(slow) = slow {
                std::thread::sleep(slow);
            }
            match lock(&self.answers).get(&request.path) {
                Some(Ok((status, body))) => Ok(Reply {
                    status: *status,
                    body: body.clone(),
                }),
                Some(Err(why)) => Err(why.clone()),
                None => Ok(Reply {
                    status: 404,
                    body: r#"{"message":"Not Found"}"#.into(),
                }),
            }
        }

        fn api(&self) -> &str {
            "http://github.test"
        }
    }

    struct FullStore;

    impl Secrets for FullStore {
        fn get(&self, _name: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }

        fn set(&self, _name: &str, _value: &str) -> Result<(), SecretsError> {
            Err(SecretsError::Io {
                path: "secrets".into(),
                source: io::Error::from(io::ErrorKind::StorageFull),
            })
        }

        fn update(&self, _name: &str, _edit: Edit<'_>) -> Result<(), SecretsError> {
            Err(SecretsError::CannotList)
        }
    }

    struct SlowStore {
        held: Arc<MemorySecrets>,
        begun: std::sync::atomic::AtomicBool,
    }

    impl Secrets for SlowStore {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.held.get(name)
        }

        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.begun.store(true, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_secs(1));
            self.held.set(name, value)
        }

        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.held.update(name, edit)
        }

        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.held.names()
        }
    }

    async fn until(mut holds: impl FnMut() -> bool) {
        tokio::time::timeout(WAIT, async {
            while !holds() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("it holds within the wait");
    }

    fn holder() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        exe.parent()
            .and_then(Path::parent)
            .unwrap()
            .join("foundry-holder")
    }

    fn hosts(login: &str, token: &str) -> String {
        format!(
            "github.com:\n    git_protocol: https\n    users:\n        {login}:\n            oauth_token: {token}\n    oauth_token: {token}\n    user: {login}\n"
        )
    }

    fn expiring_hosts(login: &str) -> String {
        format!(
            "github.com:\n    git_protocol: https\n    users:\n        {login}:\n            refreshable_oauth_token:\n                access_token: {TOKEN}\n                refresh_token: {REFRESH}\n                expires_in: 28800\n    user: {login}\n"
        )
    }

    struct Rig {
        data: TempDir,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        secrets: Arc<MemorySecrets>,
        api: Arc<FakeApi>,
        sign_ins: SignIns,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            use std::io::Write as _;
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals").join("held"))
            else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
                }
            }
        }
    }

    impl Rig {
        fn new() -> Self {
            let data = tempfile::Builder::new()
                .prefix("fg")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let me = MachineId::random();
            let store = Store::open(data.path().join("foundry.db")).unwrap();
            let store = Arc::new(Mutex::new(store));
            let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder()));
            let bin = data.path().join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let gh = bin.join("gh");
            std::fs::write(
                &gh,
                "#!/bin/sh\n\
                 here=$(dirname \"$0\")\n\
                 [ \"$1 $2\" = 'auth login' ] || exit 2\n\
                 case \"$*\" in\n\
                 *--help*)\n\
                   if [ -f \"$here/slow-help\" ]; then sleep 30; fi\n\
                   if [ -f \"$here/help\" ]; then cat \"$here/help\"; fi\n\
                   exit 0 ;;\n\
                 esac\n\
                 printf '%s\\n%s\\n%s\\n' \"$*\" \"$GH_CONFIG_DIR\" \"$GH_PROMPT_DISABLED\" > \"$here/login-seen\"\n\
                 printf 'First copy your one-time code: ABCD-1234\\n'\n\
                 while [ ! -f \"$here/go\" ]; do sleep 0.05; done\n\
                 if [ -f \"$here/hosts\" ]; then cp \"$here/hosts\" \"$GH_CONFIG_DIR/hosts.yml\"; exit 0; fi\n\
                 exit 1\n",
            )
            .unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            let secrets = Arc::new(MemorySecrets::default());
            let api = Arc::new(FakeApi::default());
            let sign_ins = SignIns::new(
                me,
                &data.path().join("home"),
                gh,
                store.clone(),
                terminals.clone(),
                secrets.clone(),
                api.clone(),
            );
            Self {
                data,
                store,
                terminals,
                secrets,
                api,
                sign_ins,
            }
        }

        fn timed(&mut self, change: impl FnOnce(&mut Timing)) {
            change(&mut Arc::get_mut(&mut self.sign_ins.inner).unwrap().timing);
        }

        fn projects(&self, projects: &[(&str, &str)]) {
            let mut store = lock(&self.store);
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects = projects
                .iter()
                .map(|(name, repo)| Project {
                    id: ProjectId::random(),
                    name: (*name).to_owned(),
                    repo: (*repo).to_owned(),
                })
                .collect();
            store.apply_settings(settings).unwrap();
        }

        fn bin(&self, name: &str) -> PathBuf {
            self.data.path().join("bin").join(name)
        }

        fn folders(&self) -> PathBuf {
            self.data.path().join("home").join(GITHUB_SIGN_INS)
        }

        fn folder(&self, id: Uuid) -> PathBuf {
            self.folders().join(id.to_string())
        }

        fn signs_in(&self, login: &str, token: &str) {
            std::fs::write(self.bin("hosts"), hosts(login, token)).unwrap();
            self.api
                .says("/user", 200, &serde_json::json!({ "login": login }));
        }

        fn go(&self) {
            std::fs::write(self.bin("go"), "").unwrap();
        }

        fn held(&self) -> BTreeMap<String, String> {
            self.secrets.entries().unwrap()
        }

        async fn ended(&self, id: Uuid) -> Outcome {
            tokio::time::timeout(WAIT, async {
                loop {
                    match self.sign_ins.outcome(id) {
                        Some(Outcome::Pending) => {}
                        Some(outcome) => return outcome,
                        None => panic!("the sign-in is not known"),
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the sign-in ends within the wait")
        }

        async fn run(&self) -> (Uuid, Outcome) {
            let (id, _) = self.sign_ins.start().await.unwrap();
            self.go();
            (id, self.ended(id).await)
        }

        async fn shown(&self, terminal: TerminalId, wanted: &str) -> String {
            tokio::time::timeout(WAIT, async {
                loop {
                    let text = self
                        .terminals
                        .tail(terminal, 64 * 1024)
                        .await
                        .unwrap_or_default();
                    if text.contains(wanted) {
                        return text;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("{wanted:?} is shown within the wait"))
        }
    }

    fn repo(project: &str, repo: &str) -> Repo {
        Repo {
            project: project.into(),
            repo: repo.into(),
        }
    }

    fn reason(outcome: &Outcome) -> &str {
        match outcome {
            Outcome::Failed { reason } => reason,
            other => panic!("the sign-in failed, not {other:?}"),
        }
    }

    mod the_terminal {
        use super::*;

        #[tokio::test]
        async fn it_runs_gh_in_a_private_folder_of_the_sign_in() {
            let rig = Rig::new();
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            let text = rig.shown(terminal, "ABCD-1234").await;
            assert!(
                text.replace("\r\n", "").contains("private window"),
                "{text}"
            );
            let seen = std::fs::read_to_string(rig.bin("login-seen")).unwrap();
            assert_eq!(
                seen.lines().collect::<Vec<_>>(),
                [
                    "auth login --hostname github.com --git-protocol https --web --skip-ssh-key --scopes workflow --insecure-storage",
                    rig.folder(id).to_str().unwrap(),
                    "1",
                ]
            );
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&rig.folder(id)), 0o700);
            assert_eq!(mode(&rig.folders()), 0o700);
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
        }

        #[tokio::test]
        async fn a_gh_that_can_refuse_an_expiring_token_is_asked_to() {
            let rig = Rig::new();
            std::fs::write(
                rig.bin("help"),
                "      --no-expiring   Ask for one that lasts\n",
            )
            .unwrap();
            let (_, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "ABCD-1234").await;
            let seen = std::fs::read_to_string(rig.bin("login-seen")).unwrap();
            assert!(
                seen.lines()
                    .next()
                    .unwrap()
                    .ends_with(" --insecure-storage --no-expiring"),
                "{seen}"
            );
        }

        #[tokio::test]
        async fn a_gh_whose_help_does_not_answer_still_signs_in() {
            let mut rig = Rig::new();
            rig.timed(|timing| timing.help = Duration::from_millis(100));
            std::fs::write(rig.bin("slow-help"), "").unwrap();
            rig.signs_in("octocat", TOKEN);
            let (_, outcome) = rig.run().await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
        }

        #[test]
        fn the_machines_own_github_tokens_are_not_handed_to_gh() {
            let dir = tempfile::tempdir().unwrap();
            let gh = dir.path().join("gh");
            std::fs::write(&gh, "#!/bin/sh\nenv\n").unwrap();
            std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
            let argv = sign_in_argv(&gh, false);
            let ran = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .env("GH_TOKEN", "a")
                .env("GITHUB_TOKEN", "b")
                .env("GH_DEBUG", "api")
                .env("DEBUG", "api")
                .env("KEPT", "yes")
                .output()
                .unwrap();
            let env = String::from_utf8(ran.stdout).unwrap();
            assert!(env.contains("KEPT=yes"), "{env}");
            for gone in ["GH_TOKEN=", "GITHUB_TOKEN=", "GH_DEBUG=", "DEBUG="] {
                assert!(!env.lines().any(|line| line.starts_with(gone)), "{env}");
            }
        }
    }

    mod the_token {
        use super::*;

        #[tokio::test]
        async fn it_is_stored_under_the_login_github_spells() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            rig.api
                .says("/user", 200, &serde_json::json!({ "login": "OctoCat" }));
            let (id, outcome) = rig.run().await;
            assert_eq!(
                outcome,
                Outcome::SignedIn {
                    login: "OctoCat".into(),
                    no_push: Vec::new(),
                    unchecked: Vec::new(),
                }
            );
            assert_eq!(
                rig.held(),
                BTreeMap::from([("github:OctoCat".into(), TOKEN.into())])
            );
            assert_eq!(rig.api.seen(), [("/user".into(), TOKEN.into())]);
            assert!(!rig.folder(id).exists());
        }

        #[tokio::test]
        async fn signing_in_again_replaces_that_logins_token_only() {
            let rig = Rig::new();
            rig.secrets.set("github:octocat", TOKEN).unwrap();
            rig.secrets.set("github:hubot", "kept").unwrap();
            rig.signs_in("octocat", NEXT_TOKEN);
            let (_, outcome) = rig.run().await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert_eq!(
                rig.held(),
                BTreeMap::from([
                    ("github:hubot".into(), "kept".into()),
                    ("github:octocat".into(), NEXT_TOKEN.into()),
                ])
            );
        }

        #[tokio::test]
        async fn a_login_held_in_another_case_gets_it_under_both_spellings() {
            let rig = Rig::new();
            rig.secrets.set("github:octocat", TOKEN).unwrap();
            rig.signs_in("OctoCat", NEXT_TOKEN);
            let (_, outcome) = rig.run().await;
            assert_eq!(
                outcome,
                Outcome::SignedIn {
                    login: "OctoCat".into(),
                    no_push: Vec::new(),
                    unchecked: Vec::new(),
                }
            );
            assert_eq!(
                rig.held(),
                BTreeMap::from([
                    ("github:OctoCat".into(), NEXT_TOKEN.into()),
                    ("github:octocat".into(), NEXT_TOKEN.into()),
                ])
            );
        }

        #[tokio::test]
        async fn a_token_gh_wrote_only_under_the_user_is_read() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            std::fs::write(
                rig.bin("hosts"),
                format!("github.com:\n    users:\n        octocat:\n            oauth_token: {TOKEN}\n    user: octocat\n"),
            )
            .unwrap();
            rig.run().await;
            assert_eq!(
                rig.held().get("github:octocat").map(String::as_str),
                Some(TOKEN)
            );
        }

        #[tokio::test]
        async fn an_expiring_one_is_not_stored_and_a_paste_is_asked_for() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            std::fs::write(rig.bin("hosts"), expiring_hosts("octocat")).unwrap();
            let (id, outcome) = rig.run().await;
            assert_eq!(reason(&outcome), EXPIRING);
            assert!(EXPIRING.contains("paste"));
            assert!(rig.held().is_empty());
            assert!(rig.api.seen().is_empty());
            assert!(!rig.folder(id).exists());
        }

        #[test]
        fn an_expiring_one_beside_a_plain_one_still_counts_as_expiring() {
            let text = format!(
                "{}    expires_at: 2026-01-01T00:00:00Z\n",
                hosts("octocat", TOKEN)
            );
            assert!(matches!(credential(&text), Credential::Expiring));
        }

        #[tokio::test]
        async fn it_reaches_no_log_line_and_no_answer() {
            let logged = Logged::everywhere();
            for hosts in [
                hosts("octocat", TOKEN),
                expiring_hosts("octocat"),
                format!("github.com: [{TOKEN}: {TOKEN}"),
            ] {
                let rig = Rig::new();
                rig.signs_in("octocat", TOKEN);
                rig.projects(&[("Foundry", "https://github.com/acme/foundry")]);
                std::fs::write(rig.bin("hosts"), hosts).unwrap();
                let (id, terminal) = rig.sign_ins.start().await.unwrap();
                rig.shown(terminal, "ABCD-1234").await;
                rig.go();
                let outcome = rig.ended(id).await;
                let answer = serde_json::to_string(&outcome).unwrap();
                for secret in [TOKEN, REFRESH] {
                    assert!(!answer.contains(secret));
                    assert!(!format!("{outcome:?}").contains(secret));
                }
                assert!(!rig.folder(id).exists());
            }
            let text = logged.text();
            assert!(text.contains("could not be read"), "{text}");
            assert!(!text.contains(TOKEN) && !text.contains(REFRESH));
        }
    }

    mod a_failure {
        use super::*;

        #[tokio::test]
        async fn no_gh_says_to_install_it_and_leaves_no_folder() {
            let mut rig = Rig::new();
            Arc::get_mut(&mut rig.sign_ins.inner).unwrap().gh = rig.bin("missing");
            let refused = rig.sign_ins.start().await.unwrap_err();
            assert!(matches!(refused, SignInError::NoGh), "{refused:?}");
            assert_eq!(refused.to_string(), NO_GH);
            assert_eq!(std::fs::read_dir(rig.folders()).unwrap().count(), 0);
        }

        #[tokio::test]
        async fn a_gh_that_cannot_run_is_refused_and_leaves_no_folder() {
            let rig = Rig::new();
            std::fs::set_permissions(rig.bin("gh"), std::fs::Permissions::from_mode(0o644))
                .unwrap();
            let refused = rig.sign_ins.start().await.unwrap_err();
            assert!(matches!(refused, SignInError::Gh(_)), "{refused:?}");
            assert_eq!(std::fs::read_dir(rig.folders()).unwrap().count(), 0);
        }

        #[tokio::test]
        async fn a_sign_in_that_ends_without_a_login_stores_nothing() {
            let rig = Rig::new();
            let (id, outcome) = rig.run().await;
            assert_eq!(reason(&outcome), NOT_FINISHED);
            assert!(rig.held().is_empty());
            assert!(!rig.folder(id).exists());
        }

        #[tokio::test]
        async fn a_sign_in_that_ends_without_a_login_while_github_is_down_says_so() {
            let rig = Rig::new();
            rig.api.down("/meta");
            let (_, outcome) = rig.run().await;
            assert_eq!(reason(&outcome), UNREACHABLE);
        }

        #[tokio::test]
        async fn a_sign_in_that_runs_out_is_ended_and_cleaned_up() {
            let mut rig = Rig::new();
            rig.timed(|timing| timing.deadline = Duration::from_millis(300));
            rig.signs_in("octocat", TOKEN);
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            let outcome = rig.ended(id).await;
            assert_eq!(reason(&outcome), TOO_LATE);
            assert!(!rig.folder(id).exists());
            assert!(rig.held().is_empty());
            assert!(rig.terminals.tail(terminal, 1024).await.is_err());
        }

        #[tokio::test]
        async fn a_cancelled_sign_in_is_ended_and_cleaned_up() {
            let rig = Rig::new();
            rig.api.down("/meta");
            rig.signs_in("octocat", TOKEN);
            let (id, terminal) = rig.sign_ins.start().await.unwrap();
            rig.shown(terminal, "ABCD-1234").await;
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            let outcome = rig.ended(id).await;
            assert_eq!(reason(&outcome), NOT_FINISHED);
            assert!(!rig.folder(id).exists());
            assert!(rig.held().is_empty());
            assert!(rig.terminals.tail(terminal, 1024).await.is_err());
        }

        #[tokio::test]
        async fn a_sign_in_cancelled_while_its_login_is_checked_stores_nothing() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            lock(&rig.api.slow).insert("/user".into(), Duration::from_millis(500));
            let (id, _) = rig.sign_ins.start().await.unwrap();
            rig.go();
            until(|| !rig.api.seen().is_empty()).await;
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert_eq!(reason(&rig.ended(id).await), NOT_FINISHED);
            assert!(rig.held().is_empty());
        }

        #[tokio::test]
        async fn a_sign_in_cancelled_while_its_repos_are_checked_stores_nothing() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            rig.projects(&[("Foundry", "https://github.com/acme/foundry")]);
            let path = "/repos/acme/foundry";
            lock(&rig.api.slow).insert(path.into(), Duration::from_secs(1));
            let (id, _) = rig.sign_ins.start().await.unwrap();
            rig.go();
            until(|| rig.api.seen().iter().any(|(seen, _)| seen == path)).await;
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert_eq!(reason(&rig.ended(id).await), NOT_FINISHED);
            assert!(rig.held().is_empty());
        }

        #[tokio::test]
        async fn a_cancel_once_the_token_is_being_stored_is_told_it_is_too_late() {
            let mut rig = Rig::new();
            let slow = Arc::new(SlowStore {
                held: rig.secrets.clone(),
                begun: false.into(),
            });
            Arc::get_mut(&mut rig.sign_ins.inner).unwrap().secrets = slow.clone();
            rig.signs_in("octocat", TOKEN);
            let (id, _) = rig.sign_ins.start().await.unwrap();
            rig.go();
            until(|| slow.begun.load(std::sync::atomic::Ordering::SeqCst)).await;
            assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
            let outcome = rig.ended(id).await;
            assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
            assert_eq!(
                rig.held(),
                BTreeMap::from([("github:octocat".into(), TOKEN.into())])
            );
        }

        #[tokio::test]
        async fn cancelling_a_signed_in_failed_or_unknown_sign_in_changes_nothing() {
            let rig = Rig::new();
            let (failed, why) = rig.run().await;
            assert_eq!(rig.sign_ins.cancel(failed).await, Cancelled::Ended);
            assert_eq!(rig.sign_ins.outcome(failed), Some(why));
            rig.signs_in("octocat", TOKEN);
            let (id, outcome) = rig.run().await;
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::TooLate);
            assert_eq!(rig.sign_ins.outcome(id), Some(outcome));
            assert_eq!(
                rig.sign_ins.cancel(Uuid::new_v4()).await,
                Cancelled::Unknown
            );
        }

        #[tokio::test]
        async fn a_start_its_caller_gave_up_on_is_still_cleaned_up() {
            let mut rig = Rig::new();
            rig.timed(|timing| {
                timing.help = Duration::from_millis(500);
                timing.deadline = Duration::from_millis(300);
            });
            std::fs::write(rig.bin("slow-help"), "").unwrap();
            let folders = || std::fs::read_dir(rig.folders()).map_or(0, Iterator::count);
            let sign_ins = rig.sign_ins.clone();
            let start = tokio::spawn(async move { sign_ins.start().await });
            until(|| folders() == 1).await;
            start.abort();
            assert!(start.await.unwrap_err().is_cancelled());
            until(|| folders() == 0).await;
            assert!(
                rig.bin("login-seen").exists(),
                "the sign-in went on without its caller"
            );
        }

        #[tokio::test]
        async fn settings_that_cannot_be_read_are_the_reason_given() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            rusqlite::Connection::open(rig.data.path().join("foundry.db"))
                .unwrap()
                .execute_batch("DROP TABLE settings")
                .unwrap();
            let (id, outcome) = rig.run().await;
            assert_eq!(reason(&outcome), NO_SETTINGS);
            assert!(rig.held().is_empty());
            assert!(!rig.folder(id).exists());
        }

        #[tokio::test]
        async fn github_unreachable_after_the_login_stores_nothing() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            rig.api.down("/user");
            let (id, outcome) = rig.run().await;
            assert_eq!(reason(&outcome), UNREACHABLE);
            assert!(rig.held().is_empty());
            assert!(!rig.folder(id).exists());
        }

        #[tokio::test]
        async fn a_login_github_does_not_confirm_is_not_stored() {
            for (status, body) in [
                (401, serde_json::json!({ "login": "octocat" })),
                (200, serde_json::json!({ "login": "hubot" })),
                (200, serde_json::json!([])),
            ] {
                let rig = Rig::new();
                rig.signs_in("octocat", TOKEN);
                rig.api.says("/user", status, &body);
                let (_, outcome) = rig.run().await;
                assert_eq!(reason(&outcome), NOT_CHECKED, "{status} {body}");
                assert!(rig.held().is_empty());
            }
        }

        #[tokio::test]
        async fn a_token_that_cannot_be_stored_says_so_without_naming_it() {
            let logged = Logged::everywhere();
            let mut rig = Rig::new();
            Arc::get_mut(&mut rig.sign_ins.inner).unwrap().secrets = Arc::new(FullStore);
            rig.signs_in("octocat", TOKEN);
            let (id, outcome) = rig.run().await;
            assert_eq!(reason(&outcome), NOT_STORED);
            assert_eq!(rig.sign_ins.cancel(id).await, Cancelled::Ended);
            assert!(!rig.folder(id).exists());
            let text = logged.text();
            assert!(text.contains("token could not be stored"), "{text}");
            assert!(!text.contains(TOKEN));
        }
    }

    #[tokio::test]
    async fn a_finished_sign_in_is_forgotten_after_a_while() {
        let mut rig = Rig::new();
        rig.timed(|timing| timing.kept = Duration::from_millis(200));
        let (id, _) = rig.run().await;
        tokio::time::timeout(WAIT, async {
            while rig.sign_ins.outcome(id).is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn folders_a_crash_left_are_swept_and_the_rest_of_the_home_is_not() {
        let home = tempfile::tempdir().unwrap();
        sweep(home.path());
        let left = home
            .path()
            .join(GITHUB_SIGN_INS)
            .join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("hosts.yml"), hosts("octocat", TOKEN)).unwrap();
        std::fs::write(home.path().join("secrets.json"), "{}").unwrap();
        sweep(home.path());
        assert!(!left.exists());
        assert!(home.path().join("secrets.json").exists());
    }

    mod repo_access {
        use super::*;

        fn permits(push: bool) -> serde_json::Value {
            serde_json::json!({ "permissions": { "pull": true, "push": push } })
        }

        #[tokio::test]
        async fn repos_it_cannot_push_to_and_repos_it_cannot_read_are_named() {
            let rig = Rig::new();
            rig.signs_in("octocat", TOKEN);
            rig.projects(&[
                ("Pushed", "https://github.com/acme/pushed"),
                ("Read only", "https://github.com/acme/read-only.git"),
                ("Hidden", "https://github.com/acme/hidden"),
                ("Down", "https://github.com/acme/down"),
                ("Silent", "https://github.com/acme/silent"),
                ("Elsewhere", "https://gitlab.com/acme/elsewhere"),
            ]);
            rig.api.says("/repos/acme/pushed", 200, &permits(true));
            rig.api.says("/repos/acme/read-only", 200, &permits(false));
            rig.api.down("/repos/acme/down");
            rig.api
                .says("/repos/acme/silent", 200, &serde_json::json!({}));
            let (_, outcome) = rig.run().await;
            assert_eq!(
                outcome,
                Outcome::SignedIn {
                    login: "octocat".into(),
                    no_push: vec![repo("Read only", "acme/read-only")],
                    unchecked: vec![
                        repo("Hidden", "acme/hidden"),
                        repo("Down", "acme/down"),
                        repo("Silent", "acme/silent"),
                    ],
                }
            );
            assert_eq!(
                rig.held().get("github:octocat").map(String::as_str),
                Some(TOKEN)
            );
            assert!(rig.api.seen().iter().all(|(_, bearer)| bearer == TOKEN));
            assert_eq!(rig.api.seen().len(), 6);
        }

        #[tokio::test]
        async fn a_repo_github_is_too_slow_to_answer_for_is_unchecked() {
            let mut rig = Rig::new();
            rig.timed(|timing| timing.repos = Duration::from_millis(300));
            rig.signs_in("octocat", TOKEN);
            rig.projects(&[
                ("Slow", "https://github.com/acme/slow"),
                ("Quick", "https://github.com/acme/quick"),
            ]);
            rig.api.says("/repos/acme/quick", 200, &permits(true));
            rig.api.says("/repos/acme/slow", 200, &permits(true));
            lock(&rig.api.slow).insert("/repos/acme/slow".into(), Duration::from_secs(3));
            let (_, outcome) = rig.run().await;
            assert_eq!(
                outcome,
                Outcome::SignedIn {
                    login: "octocat".into(),
                    no_push: Vec::new(),
                    unchecked: vec![repo("Slow", "acme/slow")],
                }
            );
        }
    }

    #[test]
    fn an_outcome_is_answered_by_its_state() {
        let json = |outcome: Outcome| serde_json::to_value(outcome).unwrap();
        assert_eq!(
            json(Outcome::Pending),
            serde_json::json!({ "state": "pending" })
        );
        assert_eq!(
            json(failed("why")),
            serde_json::json!({ "state": "failed", "reason": "why" })
        );
        assert_eq!(
            json(Outcome::SignedIn {
                login: "octocat".into(),
                no_push: vec![repo("Foundry", "acme/foundry")],
                unchecked: Vec::new(),
            }),
            serde_json::json!({
                "state": "signed_in",
                "login": "octocat",
                "no_push": [{ "project": "Foundry", "repo": "acme/foundry" }],
                "unchecked": [],
            })
        );
    }
}
