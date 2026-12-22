//! Gateway health and account cooldown.
//!
//! With a URL, this machine reads the gateway every [`READ_EVERY`]. In the issued key modes it
//! sends `GET <gateway URL>/v0/foundry/pool`, signed with its own key. In static key mode it
//! sends CLIProxyAPI's `GET <gateway URL>/v0/management/auth-files`, with the management key (the
//! secret [`GATEWAY_MANAGEMENT`]) as a bearer token. The gateway is unhealthy while it does not
//! answer, or answers with no account free, and healthy once one is. Health is this machine's
//! own read, so the item it raises shows on this machine's list only.
//!
//! In static key mode the key is read from the store once and kept, and again only while it is not
//! set, so a key set with `foundryd secret set` counts from the next read, and after the
//! gateway refuses it, when it is sent again once it has changed or after [`RETRY_REFUSED`]. A
//! store that cannot read it (a secrets file others can read, say) is not asked again, so it
//! never prompts every few seconds, until a key is stored through this machine's API
//! ([`Reader::stored`]) or [`RETRY_UNREADABLE`] has passed, so a key stored with the command line
//! is read again without a restart. A read of the key
//! that has not ended within [`READ_EVERY`] (on a disk that does not answer, say) raises the
//! item until it ends, and no other read starts meanwhile. Neither the key nor a password in the
//! URL reaches an item or a log line.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use foundry_proto::factory::{GatewayUrlSource, KeysMode};
use serde::Deserialize;
use tokio::time::MissedTickBehavior;

use crate::clock::Clock;
use crate::join::Keys;
use crate::raise::{Fleet, Item, Kind, Source};
use crate::secrets::{GATEWAY, GATEWAY_MANAGEMENT, GATEWAY_URL, Secrets, SecretsError, redact};
use crate::session_keys::{SessionKeys, path_of, sign};

/// How often the gateway is read.
pub const READ_EVERY: Duration = Duration::from_secs(10);

/// How long a refused key waits before it is sent again unchanged. CLIProxyAPI bans an address
/// after five refused keys and forgets a refusal after two idle hours, so this never adds up to
/// a ban, and a gateway fixed to take the key is seen within it.
pub const RETRY_REFUSED: Duration = Duration::from_secs(3 * 60 * 60);

/// How long a key the store could not read waits before the store is asked again, so a key
/// stored with `foundryd secret set` is seen without a restart and a store that stays broken
/// never prompts every few seconds.
pub const RETRY_UNREADABLE: Duration = Duration::from_secs(5 * 60);

/// How long the gateway has to answer a read.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(5);

/// What one read of the gateway found.
#[derive(Clone, Debug, PartialEq)]
pub enum Health {
    /// It answered with an account free.
    Healthy,
    /// It cannot be read: the management key is not set.
    NotSet,
    /// The management key could not be read from the secret store; the log says why.
    KeyUnreadable,
    /// It did not answer with its accounts, for this reason.
    Unanswered(String),
    /// It refused the management key: it answered 401.
    KeyRefused,
    /// A read of the management key has not ended within [`READ_EVERY`]: on a disk that does
    /// not answer, say. The gateway's own answer is given up on sooner, after
    /// [`ANSWER_WITHIN`].
    KeyReadStuck,
    UrlUnreadable,
    /// It answered with no account that is not disabled.
    NoAccounts,
    /// Every account that is not disabled is cooling down. `free_in` is how long until the
    /// first is free again, when the gateway said.
    CoolingDown {
        accounts: Option<usize>,
        free_in: Option<Duration>,
    },
}

/// The part of CLIProxyAPI's auth-files answer this reads.
#[derive(Deserialize)]
struct AuthFiles {
    files: Vec<AuthFile>,
}

#[derive(Deserialize)]
struct AuthFile {
    #[serde(default)]
    disabled: bool,
    /// The account's unexpired cooldowns. `null` when the gateway does not know them.
    #[serde(default)]
    cooldowns: Option<Vec<Cooldown>>,
}

#[derive(Deserialize)]
struct Cooldown {
    #[serde(default)]
    remaining_seconds: Option<u64>,
}

/// Health from the gateway's answer `files`: healthy while one account that is not disabled
/// has no cooldown.
fn judged(files: &[AuthFile]) -> Health {
    let usable: Vec<&AuthFile> = files.iter().filter(|f| !f.disabled).collect();
    if usable.is_empty() {
        return Health::NoAccounts;
    }
    if usable
        .iter()
        .any(|f| f.cooldowns.as_ref().is_none_or(Vec::is_empty))
    {
        return Health::Healthy;
    }
    // An account is free once its last cooldown ends; the first to be free counts.
    let free_in = usable
        .iter()
        .filter_map(|f| {
            f.cooldowns
                .iter()
                .flatten()
                .map(|c| c.remaining_seconds)
                .collect::<Option<Vec<u64>>>()?
                .into_iter()
                .max()
        })
        .min()
        .map(Duration::from_secs);
    Health::CoolingDown {
        accounts: Some(usable.len()),
        free_in,
    }
}

pub const STALE_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub enum Pool {
    NoGateway,
    Spent {
        horizon: Option<Duration>,
        no_accounts: bool,
    },
    Free,
    Unknown {
        reason: String,
    },
}

fn unknown(reason: &str) -> Pool {
    Pool::Unknown {
        reason: reason.to_owned(),
    }
}

pub trait PoolView: Send + Sync {
    fn pool(&self, now: Duration) -> Pool;
}

impl PoolView for Reader {
    fn pool(&self, now: Duration) -> Pool {
        Reader::pool(self, now)
    }
}

impl PoolView for Pool {
    fn pool(&self, _now: Duration) -> Pool {
        self.clone()
    }
}

/// The most of the gateway's own reason an item shows.
const REASON_AT_MOST: usize = 200;

/// The part of an error answer from the gateway this reads.
#[derive(Deserialize)]
struct Refusal {
    error: String,
}

/// Reads the gateway at `url` with the management key `key`. Blocks for up to
/// [`ANSWER_WITHIN`].
pub fn read(url: &str, key: &str) -> Health {
    let endpoint = format!("{}/v0/management/auth-files", url.trim_end_matches('/'));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(ANSWER_WITHIN))
        .http_status_as_error(false)
        .build()
        .into();
    let answer = agent
        .get(&endpoint)
        .header("Authorization", format!("Bearer {key}"))
        .call();
    let why = match answer {
        Ok(response) if response.status() == 401 => return Health::KeyRefused,
        Ok(mut response) if response.status().is_success() => {
            match response.body_mut().read_json::<AuthFiles>() {
                Ok(answer) => return judged(&answer.files),
                Err(_) => "its answer is not a list of accounts".to_owned(),
            }
        }
        // CLIProxyAPI says why in `error`: remote management disabled, an address banned
        // after failed keys, and so on.
        Ok(mut response) => {
            let status = response.status().as_u16();
            match response.body_mut().read_json::<Refusal>() {
                Ok(refusal) => {
                    // Hidden before the cut, so a secret across it cannot show in part.
                    let hidden = redact(&refusal.error).replace(key, "***");
                    let reason: String = hidden.chars().take(REASON_AT_MOST).collect();
                    format!("it answered {status}: {reason}")
                }
                Err(_) => format!("it answered {status}"),
            }
        }
        Err(error) => error.to_string(),
    };
    Health::Unanswered(redact(&why).replace(key, "***"))
}

const POOL_ROUTE: &str = "/v0/foundry/pool";
const POOL_VERSION: u64 = 1;
const POOL_ANSWER_AT_MOST: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolReading {
    pub keys_epoch: u64,
    pub enrolled_machines: Vec<String>,
}

#[derive(Deserialize)]
struct PoolAnswer {
    version: u64,
    keys_epoch: u64,
    enrolled_machines: Vec<String>,
    fleet: PoolFleet,
}

#[derive(Deserialize)]
struct PoolFleet {
    state: PoolState,
    horizon: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PoolState {
    Free,
    Saturated,
    NoAccounts,
}

impl PoolAnswer {
    fn judged(self) -> Option<(PoolReading, Health)> {
        if self.version != POOL_VERSION {
            return None;
        }
        let health = match self.fleet.state {
            PoolState::Free => Health::Healthy,
            PoolState::NoAccounts => Health::NoAccounts,
            PoolState::Saturated => Health::CoolingDown {
                accounts: None,
                free_in: match self.fleet.horizon {
                    Some(horizon) => Some(until(&horizon)?),
                    None => None,
                },
            },
        };
        let reading = PoolReading {
            keys_epoch: self.keys_epoch,
            enrolled_machines: self.enrolled_machines,
        };
        Some((reading, health))
    }
}

fn until(horizon: &str) -> Option<Duration> {
    let at = horizon.parse::<jiff::Timestamp>().ok()?.as_millisecond();
    let at = u64::try_from(at).unwrap_or(0);
    Some(Duration::from_millis(
        at.saturating_sub(crate::wall::system_ms()),
    ))
}

fn read_pool(url: &str, keys: &Keys) -> Result<(PoolReading, Health), String> {
    let endpoint = format!("{}{POOL_ROUTE}", url.trim_end_matches('/'));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(ANSWER_WITHIN))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let mut request = agent.get(&endpoint);
    for (name, value) in sign(keys, "GET", &path_of(&endpoint), b"").headers() {
        request = request.header(name, value);
    }
    let mut response = request.call().map_err(|error| redact(&error.to_string()))?;
    if response.status() != 200 {
        return Err(format!("it answered {}", response.status().as_u16()));
    }
    response
        .body_mut()
        .with_config()
        .limit(POOL_ANSWER_AT_MOST)
        .read_json::<PoolAnswer>()
        .ok()
        .and_then(PoolAnswer::judged)
        .ok_or_else(|| "its answer is not a pool reading".to_owned())
}

/// Reads the gateway at `url` with the management key `key` as the secret store
/// gave it.
pub fn check(url: &str, key: Result<Option<&str>, &SecretsError>) -> Health {
    match key {
        Ok(Some(key)) if !key.is_empty() => read(url, key),
        Ok(_) => Health::NotSet,
        Err(error) => {
            tracing::warn!("gateway: the secret {GATEWAY_MANAGEMENT} cannot be read: {error}");
            Health::KeyUnreadable
        }
    }
}

/// The management key as the reader holds it.
enum Key {
    /// Not read yet, or not set when last read: read it next time.
    Unread,
    Held(String),
    /// The gateway refused this key at `at`. It is read again each time and sent again once it
    /// has changed, or unchanged after [`RETRY_REFUSED`], since CLIProxyAPI bans an address
    /// after five refused keys.
    Refused {
        key: String,
        at: Instant,
    },
    /// The secret store could not read it at `at`; not asked again until [`Reader::stored`]
    /// clears it, or [`RETRY_UNREADABLE`] has passed.
    Unreadable {
        at: Instant,
    },
}

type Kept = (Health, Duration);

struct PoolSource {
    keys: Keys,
    session_keys: Arc<SessionKeys>,
}

/// This machine's reader of the gateway, and the newest health it read.
pub struct Reader {
    install: Option<String>,
    url: Mutex<Option<String>>,
    secrets: Arc<dyn Secrets>,
    key: Mutex<Key>,
    /// [`RETRY_REFUSED`], shorter in tests.
    retry_refused: Duration,
    /// [`RETRY_UNREADABLE`], shorter in tests.
    retry_unreadable: Duration,
    /// [`READ_EVERY`], shorter in tests: how long a read runs before it counts as stuck.
    read_within: Duration,
    /// A read that had not ended when last waited on. The next wait is on it, not a new read.
    pending: tokio::sync::Mutex<Option<tokio::task::JoinHandle<Option<Kept>>>>,
    /// `None` until the first read ends.
    health: Mutex<Option<(Health, Duration)>>,
    pool_reading: Mutex<Option<(String, PoolReading)>>,
    pool_source: Option<PoolSource>,
    clock: Arc<dyn Clock>,
}

impl Reader {
    /// Reads the gateway at `url` (`FOUNDRY_GATEWAY_URL`), else the stored `gateway-url`, with the management key in `secrets`.
    pub fn new(url: Option<String>, secrets: Arc<dyn Secrets>) -> Self {
        let install = gateway_url(url);
        Self {
            url: Mutex::new(install.clone()),
            install,
            secrets,
            key: Mutex::new(Key::Unread),
            retry_refused: RETRY_REFUSED,
            retry_unreadable: RETRY_UNREADABLE,
            read_within: READ_EVERY,
            pending: tokio::sync::Mutex::new(None),
            health: Mutex::new(None),
            pool_reading: Mutex::new(None),
            pool_source: None,
            clock: crate::clock::system(),
        }
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub fn with_keys(mut self, mode: KeysMode, keys: Keys, session_keys: Arc<SessionKeys>) -> Self {
        self.pool_source = match mode {
            KeysMode::Issued | KeysMode::IssuedOrStatic => Some(PoolSource { keys, session_keys }),
            KeysMode::Static => None,
        };
        self
    }

    pub fn pool_reading(&self) -> Option<PoolReading> {
        self.pool_reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(_, reading)| reading.clone())
    }

    pub fn pool_epoch(&self) -> Option<(String, u64)> {
        self.pool_reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(url, reading)| (url.clone(), reading.keys_epoch))
    }

    fn keep_reading(&self, reading: Option<(String, PoolReading)>) {
        *self
            .pool_reading
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = reading;
    }

    /// The newest health read, or `None` before the first read ends.
    pub fn health(&self) -> Option<Health> {
        self.health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(health, _)| health.clone())
    }

    pub fn install_set(&self) -> bool {
        self.install.is_some()
    }

    fn url(&self) -> Option<String> {
        self.url
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn pool(&self, now: Duration) -> Pool {
        let kept = self
            .health
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some((Health::UrlUnreadable, _)) = kept {
            return unknown("the gateway URL cannot be read");
        }
        if self.url().is_none() {
            return Pool::NoGateway;
        }
        let Some((health, read_at)) = kept else {
            return unknown("the gateway has not been read yet");
        };
        let age = now.saturating_sub(read_at);
        if age > STALE_AFTER {
            return unknown(&format!(
                "the gateway's last reading is {} seconds old",
                age.as_secs()
            ));
        }
        match health {
            Health::Healthy => Pool::Free,
            Health::NoAccounts => Pool::Spent {
                horizon: None,
                no_accounts: true,
            },
            Health::CoolingDown { free_in, .. } => Pool::Spent {
                horizon: free_in.map(|free_in| free_in.saturating_sub(age)),
                no_accounts: false,
            },
            Health::Unanswered(_) => unknown("the gateway does not answer"),
            Health::NotSet => unknown("the gateway's management key is not set"),
            Health::KeyUnreadable => unknown("the gateway's management key cannot be read"),
            Health::KeyRefused => unknown("the gateway refused the management key"),
            Health::KeyReadStuck => {
                unknown("reading the gateway's management key has not finished")
            }
            Health::UrlUnreadable => unknown("the gateway URL cannot be read"),
        }
    }

    /// Reads the gateway once and keeps what it found. A read still running after `read_within`
    /// is kept as [`Health::Unanswered`] for the pool, [`Health::KeyReadStuck`] in static key
    /// mode, and the next call waits on it again and starts no read of its own until it ends.
    pub async fn read_once(self: &Arc<Self>) {
        let mut pending = self.pending.lock().await;
        let mut read = pending.take().unwrap_or_else(|| {
            let reader = Arc::clone(self);
            tokio::task::spawn_blocking(move || reader.read_blocking())
        });
        let kept = match tokio::time::timeout(self.read_within, &mut read).await {
            Ok(Ok(kept)) => kept,
            Ok(Err(error)) => {
                tracing::warn!("gateway: the read did not finish: {error}");
                return;
            }
            Err(_) => {
                *pending = Some(read);
                let Some(url) = self.url() else {
                    return;
                };
                let health = match &self.pool_source {
                    Some(source) => {
                        source.session_keys.pool_unanswered(&url);
                        Health::Unanswered("the read has not finished".to_owned())
                    }
                    None => Health::KeyReadStuck,
                };
                Some((health, self.clock.now()))
            }
        };
        *self.health.lock().unwrap_or_else(PoisonError::into_inner) = kept;
    }

    fn read_blocking(&self) -> Option<(Health, Duration)> {
        let url = match self.read_url() {
            Ok(url) => url?,
            Err(error) => {
                tracing::warn!("gateway: the secret {GATEWAY_URL} cannot be read: {error}");
                return Some((Health::UrlUnreadable, self.clock.now()));
            }
        };
        Some(match &self.pool_source {
            Some(source) => self.read_pool_as(source, &url),
            None => (self.read_key_then_gateway(&url), self.clock.now()),
        })
    }

    fn read_pool_as(&self, source: &PoolSource, url: &str) -> Kept {
        let read = read_pool(url, &source.keys);
        let read_at = self.clock.now();
        let health = match read {
            Ok((reading, health)) => {
                let keys_epoch = reading.keys_epoch;
                self.keep_reading(Some((url.to_owned(), reading)));
                source
                    .session_keys
                    .pool_read(url, keys_epoch, read_at + STALE_AFTER);
                health
            }
            Err(why) => {
                source.session_keys.pool_unanswered(url);
                Health::Unanswered(why)
            }
        };
        (health, read_at)
    }

    fn read_url(&self) -> Result<Option<String>, SecretsError> {
        let read = url_now(self.install.clone(), Some(&*self.secrets))?.map(|(url, _)| url);
        let mut url = self.url.lock().unwrap_or_else(PoisonError::into_inner);
        if *url != read {
            *self.key.lock().unwrap_or_else(PoisonError::into_inner) = Key::Unread;
            self.keep_reading(None);
            url.clone_from(&read);
        }
        Ok(read)
    }

    /// One read: the key as held, read from the store when it is not, then the gateway.
    fn read_key_then_gateway(&self, url: &str) -> Health {
        let mut held = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        let key = match &*held {
            Key::Held(key) => Ok(Some(key.clone())),
            Key::Unreadable { at } if at.elapsed() < self.retry_unreadable => {
                return Health::KeyUnreadable;
            }
            Key::Unread | Key::Unreadable { .. } | Key::Refused { .. } => {
                self.secrets.get(GATEWAY_MANAGEMENT)
            }
        };
        if let (Key::Refused { key: refused, at }, Ok(Some(key))) = (&*held, &key)
            && refused == key
            && at.elapsed() < self.retry_refused
        {
            return Health::KeyRefused;
        }
        let health = check(url, key.as_ref().map(Option::as_deref));
        *held = match (key, &health) {
            (_, Health::KeyUnreadable) => Key::Unreadable { at: Instant::now() },
            (Ok(Some(key)), Health::KeyRefused) => Key::Refused {
                key,
                at: Instant::now(),
            },
            (Ok(Some(key)), _) if !key.is_empty() => Key::Held(key),
            _ => Key::Unread,
        };
        health
    }

    /// Reads the gateway every [`READ_EVERY`], the first at once. A read waits for the one
    /// before it, so a slow gateway or secret store never piles reads up.
    pub async fn run(self: Arc<Self>) {
        let mut every = tokio::time::interval(READ_EVERY);
        every.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            self.read_once().await;
        }
    }

    /// Notes that `value` was just stored as the management key, so the next read takes it
    /// rather than the key held. Clears the cache back to [`Key::Unread`] when it is
    /// [`Key::Unreadable`], or holds a different key in [`Key::Held`] or [`Key::Refused`]. An
    /// equal [`Key::Refused`] stays on its backoff, since the gateway bans an address after five
    /// refused keys. Gives whether it cleared the cache.
    pub fn stored(&self, value: &str) -> bool {
        let mut held = self.key.lock().unwrap_or_else(PoisonError::into_inner);
        let clear = match &*held {
            Key::Unread => false,
            Key::Unreadable { .. } => true,
            Key::Held(key) | Key::Refused { key, .. } => key != value,
        };
        if clear {
            *held = Key::Unread;
        }
        clear
    }

    /// The URL as an item may show it, with any password hidden.
    fn shown_url(&self) -> String {
        redact(self.url().as_deref().unwrap_or_default())
    }
}

const CANNOT_CHECK: &str = "The gateway cannot be checked";

const NOT_REVOKED: &str = "Removed machine not revoked at the gateway";

impl Source for Reader {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        self.unhealthy(fleet)
            .into_iter()
            .chain(self.not_revoked(fleet))
            .collect()
    }
}

impl Reader {
    fn not_revoked(&self, fleet: &Fleet) -> Vec<Item> {
        let Some(reading) = self.pool_reading() else {
            return Vec::new();
        };
        let enrolled: Vec<uuid::Uuid> = reading
            .enrolled_machines
            .iter()
            .filter_map(|id| uuid::Uuid::parse_str(id.trim()).ok())
            .collect();
        fleet
            .settings
            .removed()
            .filter(|removed| enrolled.contains(&removed.0))
            .map(|removed| {
                fleet.item_detailed(
                    Kind::RemovedMachineNotRevoked,
                    removed,
                    fleet.me,
                    NOT_REVOKED.to_owned(),
                    format!("machine {removed} was removed but is still enrolled; revoke it on the gateway"),
                    format!(
                        "Revoke machine {removed} on the gateway; this clears at the next pool reading \
                         that does not list it"
                    ),
                )
            })
            .collect()
    }

    fn unhealthy(&self, fleet: &Fleet) -> Option<Item> {
        let (title, detail, todo) = match self.health() {
            None | Some(Health::Healthy | Health::NotSet) => return None,
            Some(Health::KeyUnreadable) => (
                CANNOT_CHECK.to_owned(),
                Some(format!("the secret {GATEWAY_MANAGEMENT} could not be read")),
                format!(
                    "See the daemon log for why and fix it. The key is read again within 5 \
                     minutes, or at once when one is stored with `POST /api/machines/{}/secrets`",
                    fleet.me
                ),
            ),
            Some(Health::KeyRefused) => (
                format!("The gateway at {} refused the management key", self.shown_url()),
                Some("it answered 401".to_owned()),
                format!(
                    "Run `foundryd secret set {GATEWAY_MANAGEMENT}` with the right key; if the \
                     gateway was fixed to take this one, it is sent again within three hours"
                ),
            ),
            Some(Health::KeyReadStuck) => (
                CANNOT_CHECK.to_owned(),
                Some(format!(
                    "reading the secret {GATEWAY_MANAGEMENT} has not finished"
                )),
                "See the daemon log, and check that the disk holding foundry's data directory \
                 answers"
                    .to_owned(),
            ),
            Some(Health::UrlUnreadable) => (
                CANNOT_CHECK.to_owned(),
                Some(format!("the secret {GATEWAY_URL} could not be read")),
                "See the daemon log for why and fix it. Sessions on this machine are refused until \
                 it can be read"
                    .to_owned(),
            ),
            Some(Health::Unanswered(why)) => (
                format!("The gateway at {} does not answer", self.shown_url()),
                Some(why),
                "Check that the gateway runs and that this machine can reach it".to_owned(),
            ),
            Some(Health::NoAccounts) => (
                format!("The gateway at {} has no account to use", self.shown_url()),
                None,
                "Add an account to the gateway, or enable one".to_owned(),
            ),
            Some(Health::CoolingDown { accounts, free_in }) => {
                let soonest = free_in.map_or_else(String::new, |wait| {
                    format!("; the first is free again in {}", minutes(wait))
                });
                let who = accounts.map_or_else(
                    || "Every account is cooling down".to_owned(),
                    |accounts| {
                        format!("Every account of the gateway is cooling down ({accounts} of them)")
                    },
                );
                (
                    format!("{who}{soonest}"),
                    None,
                    "Wait for one to come back, or add an account to the gateway".to_owned(),
                )
            }
        };
        Some(match detail {
            Some(detail) => fleet.item_detailed(
                Kind::GatewayUnhealthy,
                fleet.me,
                fleet.me,
                title,
                detail,
                todo,
            ),
            None => fleet.item(Kind::GatewayUnhealthy, fleet.me, fleet.me, title, todo),
        })
    }
}

const STATIC_KEY_RISK: &str = "a key in a session's environment can be copied and spends the whole \
                               pool until it is replaced everywhere";

pub struct SessionKeyItems {
    keys: Arc<crate::session_keys::SessionKeys>,
    gateway: Arc<Reader>,
}

impl SessionKeyItems {
    pub fn new(keys: Arc<crate::session_keys::SessionKeys>, gateway: Arc<Reader>) -> Self {
        Self { keys, gateway }
    }
}

fn refusal_told(why: crate::session_keys::Refusal) -> (String, String) {
    use crate::session_keys::Refusal;
    let (detail, todo) = match why {
        Refusal::NotEnrolled => (
            "this machine is not enrolled with the gateway",
            "Run `foundryd keys show` on this machine and enroll the line it prints on the gateway",
        ),
        Refusal::Revoked => (
            "the gateway has revoked this machine",
            "If this machine should run sessions, enroll it on the gateway again",
        ),
        Refusal::StaleRequest => (
            "this machine's clock is more than 2 minutes off the gateway's",
            "Set this machine's clock right, or the gateway's if that is the one that is wrong",
        ),
        other => {
            return (
                format!("the gateway did not issue a session key: {other}"),
                "See the daemon log, and check the gateway".to_owned(),
            );
        }
    };
    (detail.to_owned(), todo.to_owned())
}

impl Source for SessionKeyItems {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        let last = self
            .gateway
            .url()
            .and_then(|url| self.keys.last_refusal(&url));
        let refused = last.map(|why| {
            let (detail, todo) = refusal_told(why);
            fleet.item_detailed(
                Kind::GatewayRefusesKeys,
                fleet.me,
                fleet.me,
                "Gateway refuses session keys".to_owned(),
                detail,
                todo,
            )
        });
        let in_use = self.keys.static_key_in_use().then(|| {
            fleet.item_detailed(
                Kind::StaticKeyInUse,
                fleet.me,
                fleet.me,
                "Sessions use the static gateway key".to_owned(),
                STATIC_KEY_RISK.to_owned(),
                "Fix what stops the gateway issuing session keys to this machine, then end the \
                 sessions that started with the static key"
                    .to_owned(),
            )
        });
        refused.into_iter().chain(in_use).collect()
    }
}

/// `wait` in whole minutes, rounded up, as `1 minute` or `12 minutes`.
fn minutes(wait: Duration) -> String {
    let minutes = wait.as_secs().div_ceil(60).max(1);
    if minutes == 1 {
        "1 minute".to_owned()
    } else {
        format!("{minutes} minutes")
    }
}

pub(crate) fn url_now(
    install: Option<String>,
    secrets: Option<&dyn Secrets>,
) -> Result<Option<(String, GatewayUrlSource)>, SecretsError> {
    url_from(install, secrets).or_else(|error| {
        let held_none = secrets
            .and_then(Secrets::last_gateway_url)
            .is_some_and(|last| gateway_url(last).is_none());
        if !held_none {
            return Err(error);
        }
        tracing::warn!(
            "the secret {GATEWAY_URL} cannot be read, and it held no URL when last read, so no gateway URL is used: {error}"
        );
        Ok(None)
    })
}

pub(crate) fn url_from(
    install: Option<String>,
    secrets: Option<&dyn Secrets>,
) -> Result<Option<(String, GatewayUrlSource)>, SecretsError> {
    if let Some(url) = gateway_url(install) {
        return Ok(Some((url, GatewayUrlSource::Install)));
    }
    let Some(secrets) = secrets else {
        return Ok(None);
    };
    Ok(gateway_url(secrets.get(GATEWAY_URL)?).map(|url| (url, GatewayUrlSource::Stored)))
}

pub(crate) fn gateway_url(url: Option<String>) -> Option<String> {
    url.filter(|url| !url.is_empty())
}

#[derive(Clone)]
pub struct Gateway {
    pub base_url: String,
    pub key: String,
}

impl Gateway {
    pub(crate) fn env(&self) -> [(String, String); 2] {
        [
            ("ANTHROPIC_BASE_URL".to_string(), self.base_url.clone()),
            ("ANTHROPIC_AUTH_TOKEN".to_string(), self.key.clone()),
        ]
    }
}

pub(crate) fn issued_env(base_url: &str, key: &str) -> [(String, String); 3] {
    [
        ("ANTHROPIC_BASE_URL".to_owned(), base_url.to_owned()),
        ("ANTHROPIC_AUTH_TOKEN".to_owned(), key.to_owned()),
        ("ANTHROPIC_API_KEY".to_owned(), String::new()),
    ]
}

impl fmt::Debug for Gateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gateway")
            .field("base_url", &self.base_url)
            .field("key", &"<redacted>")
            .finish()
    }
}

#[derive(Debug)]
pub(crate) struct Missing {
    pub(crate) said: String,
    pub(crate) log: String,
}

pub(crate) fn gateway(
    url: Option<String>,
    key: Result<Option<String>, SecretsError>,
) -> Result<Option<Gateway>, Missing> {
    let Some(base_url) = gateway_url(url) else {
        return Ok(None);
    };
    let (said, log) = match key.map(gateway_key) {
        Ok(Some(key)) => return Ok(Some(Gateway { base_url, key })),
        Ok(None) => {
            let text =
                format!("the secret {GATEWAY} is not set (run `foundryd secret set {GATEWAY}`)");
            (text.clone(), text)
        }
        Err(error) => (
            format!("the secret {GATEWAY} could not be read; see the daemon log"),
            format!("the secret {GATEWAY} cannot be read: {error}"),
        ),
    };
    Err(Missing {
        said: format!("sessions cannot start: {said}"),
        log: format!("sessions cannot start: {log}"),
    })
}

pub(crate) fn stored_gateway(
    url: Option<String>,
    secrets: Option<&dyn Secrets>,
) -> Result<Option<Gateway>, Missing> {
    let url = match url_now(url, secrets) {
        Ok(Some((url, _))) => url,
        Ok(None) => return Ok(None),
        Err(error) => {
            return Err(Missing {
                said: format!(
                    "sessions cannot start: the secret {GATEWAY_URL} could not be read; see the daemon log"
                ),
                log: format!(
                    "sessions cannot start: the secret {GATEWAY_URL} cannot be read: {error}"
                ),
            });
        }
    };
    let key = secrets.map_or(Ok(None), |secrets| secrets.get(GATEWAY));
    gateway(Some(url), key)
}

pub(crate) fn gateway_key(key: Option<String>) -> Option<String> {
    key.filter(|key| !key.is_empty())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axum::Router;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::get;
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::SharedSettings;

    use super::*;
    use crate::secrets::FileSecrets;

    const KEY: &str = "mgmt-key-0123456789abcdef";

    /// A gateway that answers `files` to a read with the right key, and 401 to any other.
    async fn gateway(files: serde_json::Value) -> String {
        changing(files).await.0
    }

    async fn changing(files: serde_json::Value) -> (String, Arc<Mutex<serde_json::Value>>) {
        let answer = Arc::new(Mutex::new(files));
        let served = answer.clone();
        let app = Router::new().route(
            "/v0/management/auth-files",
            get(move |headers: HeaderMap| {
                let files = served.lock().unwrap().clone();
                async move {
                    let auth = headers.get("authorization").and_then(|v| v.to_str().ok());
                    if auth != Some(&format!("Bearer {KEY}")) {
                        return (StatusCode::UNAUTHORIZED, format!("bad key {auth:?}"))
                            .into_response();
                    }
                    axum::Json(serde_json::json!({ "observed_at": "now", "files": files }))
                        .into_response()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), answer)
    }

    /// An address nothing listens on.
    fn refusing() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        format!("http://{addr}")
    }

    fn account(cooldowns: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "name": "claude-a.json", "disabled": false, "cooldowns": cooldowns })
    }

    fn cooling(remaining: u64) -> serde_json::Value {
        account(serde_json::json!([{
            "scope": "credential",
            "reason": "quota",
            "retry_at": "2026-11-20T13:00:00Z",
            "remaining_seconds": remaining
        }]))
    }

    struct Machine {
        _home: tempfile::TempDir,
        secrets: Arc<dyn Secrets>,
        me: MachineId,
    }

    impl Machine {
        fn new(key: Option<&str>) -> Self {
            let home = tempfile::tempdir().unwrap();
            let secrets: Arc<dyn Secrets> =
                Arc::new(FileSecrets::new(home.path().join("secrets.json")));
            if let Some(key) = key {
                secrets.set(GATEWAY_MANAGEMENT, key).unwrap();
            }
            Self {
                _home: home,
                secrets,
                me: MachineId::random(),
            }
        }

        /// The items a reader of `url` raises after one read.
        async fn items(&self, url: Option<String>) -> Vec<Item> {
            let reader = Arc::new(Reader::new(url, self.secrets.clone()));
            reader.read_once().await;
            reader.items(&self.fleet())
        }

        fn fleet(&self) -> Fleet {
            Fleet {
                me: self.me,
                records: Vec::new(),
                settings: SharedSettings::default(),
                online: BTreeSet::from([self.me]),
            }
        }
    }

    fn one(items: &[Item]) -> &Item {
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].kind, Kind::GatewayUnhealthy);
        &items[0]
    }

    #[tokio::test]
    async fn a_gateway_that_refuses_the_connection_raises_gateway_unhealthy() {
        let machine = Machine::new(Some(KEY));
        let url = refusing();
        let items = machine.items(Some(url.clone())).await;
        let item = one(&items);
        assert_eq!(item.id, format!("gateway_unhealthy:{}", machine.me));
        assert_eq!(item.machine, machine.me);
        assert!(item.what.contains(&url), "{}", item.what);
        assert!(item.what.contains("does not answer"), "{}", item.what);
    }

    #[tokio::test]
    async fn a_gateway_with_every_account_cooling_down_raises_gateway_unhealthy() {
        let machine = Machine::new(Some(KEY));
        let url = gateway(serde_json::json!([cooling(600), cooling(90)])).await;
        let items = machine.items(Some(url)).await;
        let item = one(&items);
        assert!(
            item.what.contains("cooling down (2 of them)"),
            "{}",
            item.what
        );
        assert!(
            item.what.contains("free again in 2 minutes"),
            "{}",
            item.what
        );
    }

    #[tokio::test]
    async fn a_gateway_that_answers_with_an_account_free_clears_gateway_unhealthy() {
        let machine = Machine::new(None);
        let (url, files) = changing(serde_json::json!([cooling(600), cooling(90)])).await;
        let reader = Arc::new(Reader::new(Some(url), machine.secrets.clone()));
        reader.read_once().await;
        assert!(reader.items(&machine.fleet()).is_empty());

        machine.secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
        reader.read_once().await;
        let items = reader.items(&machine.fleet());
        let item = one(&items);
        assert!(item.what.contains("cooling down"), "{}", item.what);

        *files.lock().unwrap() = serde_json::json!([
            cooling(600),
            account(serde_json::json!([])),
            account(serde_json::Value::Null),
        ]);
        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::Healthy));
        assert!(reader.items(&machine.fleet()).is_empty());
    }

    #[tokio::test]
    async fn a_gateway_that_takes_the_connection_and_never_answers_is_unhealthy() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let held = tokio::spawn(async move {
            let mut open = Vec::new();
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                open.push(socket);
            }
        });
        let read = tokio::task::spawn_blocking(move || read(&url, KEY));
        let health = tokio::time::timeout(ANSWER_WITHIN + Duration::from_secs(3), read)
            .await
            .expect("the read gave up in time")
            .unwrap();
        held.abort();
        assert!(matches!(health, Health::Unanswered(_)), "{health:?}");
    }

    /// A secret store that counts its reads, and fails them while `fail` is set.
    struct Counting {
        inner: FileSecrets,
        reads: std::sync::atomic::AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
    }

    impl Secrets for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name != crate::secrets::GATEWAY_URL {
                self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(SecretsError::Io {
                    path: "secrets.json".into(),
                    source: std::io::ErrorKind::PermissionDenied.into(),
                });
            }
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
    }

    fn counting(home: &tempfile::TempDir) -> Arc<Counting> {
        Arc::new(Counting {
            inner: FileSecrets::new(home.path().join("secrets.json")),
            reads: Default::default(),
            fail: Default::default(),
        })
    }

    fn reads(secrets: &Counting) -> usize {
        secrets.reads.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn the_key_is_read_once_and_again_only_after_the_gateway_refuses_it() {
        let home = tempfile::tempdir().unwrap();
        let secrets = counting(&home);
        secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
        let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
        let reader = Arc::new(Reader::new(Some(url.clone()), secrets.clone()));
        for _ in 0..3 {
            reader.read_once().await;
        }
        assert_eq!(reader.health(), Some(Health::Healthy));
        assert_eq!(reads(&secrets), 1);

        secrets
            .set(GATEWAY_MANAGEMENT, "a-wrong-key-0123456789")
            .unwrap();
        let reader = Arc::new(Reader::new(Some(url), secrets.clone()));
        reader.read_once().await;
        assert!(
            matches!(reader.health(), Some(Health::KeyRefused)),
            "{:?}",
            reader.health()
        );
        secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::Healthy));
        assert_eq!(reads(&secrets), 3);
    }

    /// A gateway that answers every read with `status` and `body`, and counts the reads.
    async fn answering(
        status: StatusCode,
        body: serde_json::Value,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = hits.clone();
        let app = Router::new().route(
            "/v0/management/auth-files",
            get(move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = body.clone();
                async move { (status, axum::Json(body)).into_response() }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), hits)
    }

    #[tokio::test]
    async fn a_refused_key_is_not_sent_again_until_it_changes() {
        let (url, hits) = answering(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "invalid management key" }),
        )
        .await;
        let machine = Machine::new(Some("a-wrong-key-0123456789"));
        let reader = Arc::new(Reader::new(Some(url), machine.secrets.clone()));
        for _ in 0..3 {
            reader.read_once().await;
        }
        assert_eq!(reader.health(), Some(Health::KeyRefused));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        machine
            .secrets
            .set(GATEWAY_MANAGEMENT, "another-key-0123456789")
            .unwrap();
        reader.read_once().await;
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_gateway_that_refuses_for_another_reason_says_why() {
        for reason in [
            "remote management disabled",
            "IP banned due to too many failed attempts. Try again in 29m",
        ] {
            let (url, _) = answering(
                StatusCode::FORBIDDEN,
                serde_json::json!({ "error": reason }),
            )
            .await;
            let machine = Machine::new(Some(KEY));
            let items = machine.items(Some(url)).await;
            let item = one(&items);
            assert!(item.what.contains("it answered 403"), "{}", item.what);
            assert!(item.what.contains(reason), "{}", item.what);
            assert!(
                !item.what.contains("refused the management key"),
                "{}",
                item.what
            );
        }
    }

    #[tokio::test]
    async fn a_gateways_answer_never_shows_the_key() {
        let echo = format!("bad key {KEY} for https://tom:hunter2@gw");
        let (url, _) = answering(
            StatusCode::BAD_GATEWAY,
            serde_json::json!({ "error": echo }),
        )
        .await;
        let machine = Machine::new(Some(KEY));
        let text = serde_json::to_string(one(&machine.items(Some(url)).await)).unwrap();
        assert!(!text.contains(KEY) && !text.contains("hunter2"), "{text}");
    }

    #[tokio::test]
    async fn a_secret_across_the_cut_of_the_gateways_reason_never_shows() {
        // Each cut lands inside the secret, so cutting before hiding would show most of it.
        for echo in [
            format!("{}{KEY}", "x".repeat(REASON_AT_MOST - KEY.len() + 1)),
            format!(
                "{} https://tom:hunter2@gw/x",
                "x".repeat(REASON_AT_MOST - " https://tom:hunt".len())
            ),
        ] {
            let (url, _) = answering(
                StatusCode::BAD_GATEWAY,
                serde_json::json!({ "error": echo }),
            )
            .await;
            let machine = Machine::new(Some(KEY));
            let text = serde_json::to_string(one(&machine.items(Some(url)).await)).unwrap();
            assert!(!text.contains(&KEY[..6]), "{text}");
            assert!(!text.contains("hunt"), "{text}");
        }
    }

    #[tokio::test]
    async fn a_refused_key_is_sent_again_after_a_long_wait_and_clears_once_accepted() {
        let status = Arc::new(std::sync::atomic::AtomicU16::new(401));
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let app = Router::new().route(
            "/v0/management/auth-files",
            get({
                let (status, hits) = (status.clone(), hits.clone());
                move || {
                    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let status = status.load(std::sync::atomic::Ordering::SeqCst);
                    async move {
                        let files =
                            serde_json::json!({ "files": [account(serde_json::json!([]))] });
                        (StatusCode::from_u16(status).unwrap(), axum::Json(files)).into_response()
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let machine = Machine::new(Some(KEY));
        let mut reader = Reader::new(Some(url), machine.secrets.clone());
        reader.retry_refused = Duration::from_millis(300);
        let reader = Arc::new(reader);

        reader.read_once().await;
        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::KeyRefused));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        let item = reader.items(&machine.fleet());
        assert!(!one(&item).todo.contains("restart"), "{}", item[0].todo);

        // The gateway is fixed to take the same key.
        status.store(200, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(400)).await;
        reader.read_once().await;
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(reader.health(), Some(Health::Healthy));
    }

    /// A secret store whose reads wait until `answered` is set, as one on a disk that does
    /// not answer does.
    struct Prompting {
        inner: FileSecrets,
        answered: std::sync::atomic::AtomicBool,
        reads: std::sync::atomic::AtomicUsize,
    }

    impl Secrets for Prompting {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // Bounded, so a failed test does not leave the runtime waiting on this thread.
            let deadline = Instant::now() + Duration::from_secs(30);
            while !self.answered.load(std::sync::atomic::Ordering::SeqCst)
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
    }

    #[tokio::test]
    async fn a_key_read_that_does_not_end_raises_the_item_and_starts_no_other_read() {
        let home = tempfile::tempdir().unwrap();
        let secrets = Arc::new(Prompting {
            inner: FileSecrets::new(home.path().join("secrets.json")),
            answered: Default::default(),
            reads: Default::default(),
        });
        secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
        let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
        let mut reader = Reader::new(Some(url), secrets.clone());
        reader.read_within = Duration::from_millis(200);
        let reader = Arc::new(reader);
        let machine = Machine::new(Some(KEY));

        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::KeyReadStuck));
        let item = reader.items(&machine.fleet());
        assert!(
            one(&item).what.contains("has not finished"),
            "{}",
            item[0].what
        );
        assert!(item[0].todo.contains("daemon log"), "{}", item[0].todo);
        assert!(item[0].todo.contains("disk"), "{}", item[0].todo);
        // The next tick waits on the same read rather than starting another behind it, which
        // would only queue on the key and hold a thread of the blocking pool.
        assert!(
            reader.pending.try_lock().unwrap().is_some(),
            "the stuck read is kept"
        );
        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::KeyReadStuck));
        assert_eq!(secrets.reads.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Someone answers the prompt: that read ends and its health is kept.
        secrets
            .answered
            .store(true, std::sync::atomic::Ordering::SeqCst);
        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::Healthy));
        assert_eq!(secrets.reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(reader.pending.try_lock().unwrap().is_none());
    }

    #[test]
    fn a_gateway_answer_is_given_up_on_before_a_read_counts_as_stuck() {
        // So a read still running after READ_EVERY is the key read, not the gateway.
        assert!(ANSWER_WITHIN < READ_EVERY);
    }

    #[test]
    fn a_refused_key_is_retried_rarely_enough_never_to_be_banned() {
        // CLIProxyAPI bans an address after 5 refused keys and forgets one after 2 idle hours.
        assert!(RETRY_REFUSED > Duration::from_secs(2 * 60 * 60));
    }

    #[tokio::test]
    async fn a_key_the_store_cannot_read_is_not_asked_for_again() {
        let home = tempfile::tempdir().unwrap();
        let secrets = counting(&home);
        secrets
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let reader = Arc::new(Reader::new(Some(refusing()), secrets.clone()));
        for _ in 0..3 {
            reader.read_once().await;
        }
        assert_eq!(reader.health(), Some(Health::KeyUnreadable));
        assert_eq!(reads(&secrets), 1);
        let machine = Machine::new(None);
        let items = reader.items(&machine.fleet());
        assert!(!one(&items).todo.contains("restart"), "{}", items[0].todo);
        let todo = &items[0].todo;
        // It names the route that stores a key now, not a page that cannot store one yet.
        let route = format!("`POST /api/machines/{}/secrets`", machine.fleet().me);
        assert!(todo.contains(&route), "{todo}");
        assert!(!todo.contains("Settings"), "{todo}");
        assert!(!todo.contains("again from the command line"), "{todo}");
    }

    #[tokio::test]
    async fn an_unreadable_key_is_read_again_after_its_bound_and_the_item_clears() {
        let home = tempfile::tempdir().unwrap();
        let secrets = counting(&home);
        secrets
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut reader = Reader::new(Some(refusing()), secrets.clone());
        reader.retry_unreadable = Duration::from_millis(300);
        let reader = Arc::new(reader);
        reader.read_once().await;
        reader.read_once().await;
        assert_eq!(reads(&secrets), 1, "not read again before the bound");
        let machine = Machine::new(None);
        let items = reader.items(&machine.fleet());
        assert!(!one(&items).todo.contains("restart"), "{}", items[0].todo);
        assert!(items[0].todo.contains("5 minutes"), "{}", items[0].todo);

        // The key is stored again with the daemon's command, which tells the reader nothing.
        secrets
            .fail
            .store(false, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(400)).await;
        reader.read_once().await;
        assert_eq!(reads(&secrets), 2, "read again after the bound");
        assert_ne!(reader.health(), Some(Health::KeyUnreadable));
        assert!(!matches!(
            *reader.key.lock().unwrap(),
            Key::Unreadable { .. }
        ));
    }

    #[test]
    fn the_unreadable_bound_is_minutes_not_seconds() {
        assert_eq!(RETRY_UNREADABLE, Duration::from_secs(5 * 60));
    }

    #[tokio::test]
    async fn stored_clears_an_unreadable_key_and_the_next_read_asks_the_store_again() {
        let home = tempfile::tempdir().unwrap();
        let secrets = counting(&home);
        secrets
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let reader = Arc::new(Reader::new(Some(refusing()), secrets.clone()));
        reader.read_once().await;
        reader.read_once().await;
        assert_eq!(reads(&secrets), 1);
        secrets
            .fail
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(reader.stored(KEY));
        assert!(matches!(*reader.key.lock().unwrap(), Key::Unread));
        reader.read_once().await;
        assert_eq!(reads(&secrets), 2);
    }

    #[test]
    fn stored_clears_a_held_key_that_differs_and_keeps_one_that_is_equal() {
        let machine = Machine::new(None);
        let reader = Reader::new(Some(refusing()), machine.secrets.clone());
        *reader.key.lock().unwrap() = Key::Held("old-key-0123456789".into());
        assert!(!reader.stored("old-key-0123456789"));
        assert!(matches!(*reader.key.lock().unwrap(), Key::Held(_)));
        assert!(reader.stored("new-key-0123456789"));
        assert!(matches!(*reader.key.lock().unwrap(), Key::Unread));
        assert!(!reader.stored("new-key-0123456789"), "nothing to clear");
    }

    #[test]
    fn stored_keeps_an_equal_refused_key_on_its_backoff_and_clears_a_different_one() {
        let machine = Machine::new(None);
        let reader = Reader::new(Some(refusing()), machine.secrets.clone());
        let at = Instant::now();
        *reader.key.lock().unwrap() = Key::Refused {
            key: "refused-key-0123456789".into(),
            at,
        };
        assert!(!reader.stored("refused-key-0123456789"));
        assert!(matches!(
            *reader.key.lock().unwrap(),
            Key::Refused { at: kept, .. } if kept == at
        ));
        assert!(reader.stored("other-key-0123456789"));
        assert!(matches!(*reader.key.lock().unwrap(), Key::Unread));
    }

    #[test]
    fn the_items_never_tell_the_person_to_restart_foundryd() {
        let machine = Machine::new(None);
        let reader = Reader::new(Some(refusing()), machine.secrets.clone());
        for health in [Health::KeyUnreadable, Health::KeyRefused] {
            *reader.health.lock().unwrap() = Some((health, Duration::ZERO));
            let items = reader.items(&machine.fleet());
            assert!(!one(&items).todo.contains("restart"), "{}", items[0].todo);
        }
    }

    #[tokio::test]
    async fn a_disabled_account_is_not_free() {
        let machine = Machine::new(Some(KEY));
        let disabled = serde_json::json!({ "name": "b.json", "disabled": true, "cooldowns": [] });
        let url = gateway(serde_json::json!([cooling(60), disabled.clone()])).await;
        let item = machine.items(Some(url)).await;
        assert!(one(&item).what.contains("(1 of them)"), "{}", item[0].what);

        let url = gateway(serde_json::json!([disabled])).await;
        let item = machine.items(Some(url)).await;
        assert!(one(&item).what.contains("no account"), "{}", item[0].what);
    }

    #[tokio::test]
    async fn the_management_key_is_sent_and_a_refused_key_never_shows() {
        let machine = Machine::new(Some("not-the-key-abcdef0123"));
        let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
        let items = machine.items(Some(url)).await;
        let item = one(&items);
        assert!(item.what.contains("it answered 401"), "{}", item.what);
        let text = serde_json::to_string(item).unwrap();
        assert!(!text.contains("not-the-key"), "{text}");
    }

    #[tokio::test]
    async fn a_url_with_no_management_key_lists_no_item_and_sends_no_request() {
        let (url, asked) = answering(StatusCode::UNAUTHORIZED, serde_json::json!({})).await;
        let machine = Machine::new(None);
        let reader = Arc::new(Reader::new(Some(url), machine.secrets.clone()));
        reader.read_once().await;
        reader.read_once().await;
        assert_eq!(reader.health(), Some(Health::NotSet));
        assert!(reader.items(&machine.fleet()).is_empty());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    mod removed_machine {
        use foundry_proto::settings::{Machine as Member, SettingKey, Stamp, StampKey};
        use serde_json::json;

        use super::*;
        use crate::clock::FakeClock;
        use crate::session_keys::Http;

        const TITLE: &str = "Removed machine not revoked at the gateway";
        const GATEWAY: &str = "https://gw.example";

        struct Rig {
            reader: Reader,
            clock: Arc<FakeClock>,
            me: MachineId,
            kept: MachineId,
            removed: MachineId,
            machine: Machine,
        }

        impl Rig {
            fn new() -> Self {
                let machine = Machine::new(Some(KEY));
                let clock = Arc::new(FakeClock::new());
                let reader = Reader::new(Some(refusing()), machine.secrets.clone())
                    .with_clock(clock.clone());
                Self {
                    reader,
                    clock,
                    me: machine.me,
                    kept: MachineId::random(),
                    removed: MachineId::random(),
                    machine,
                }
            }

            fn fleet(&self, coordinator: bool) -> Fleet {
                let member = |id: MachineId, name: &str| Member {
                    id,
                    name: name.to_owned(),
                    address: "100.64.0.1".to_owned(),
                    key: Default::default(),
                };
                let mut settings = SharedSettings {
                    machines: vec![member(self.me, "here"), member(self.kept, "there")],
                    priority: if coordinator {
                        vec![self.me, self.kept]
                    } else {
                        vec![self.kept, self.me]
                    },
                    ..SharedSettings::default()
                };
                for id in [self.me, self.kept, self.removed] {
                    settings.stamps.insert(
                        StampKey::Setting(SettingKey::Machine(id)),
                        Stamp {
                            seq: 1,
                            by: self.me,
                        },
                    );
                }
                assert_eq!(settings.removed().collect::<Vec<_>>(), vec![self.removed]);
                Fleet {
                    me: self.me,
                    records: Vec::new(),
                    settings,
                    online: BTreeSet::from([self.me, self.kept]),
                }
            }

            fn enrolled(&self, machines: &[MachineId]) {
                *self.reader.pool_reading.lock().unwrap() = Some((
                    GATEWAY.to_owned(),
                    PoolReading {
                        keys_epoch: 7,
                        enrolled_machines: machines.iter().map(ToString::to_string).collect(),
                    },
                ));
            }

            fn health(&self, health: Option<Health>, at: Duration) {
                *self.reader.health.lock().unwrap() = health.map(|health| (health, at));
            }

            fn raised(&self, coordinator: bool) -> Vec<Item> {
                self.raised_by(&self.reader, coordinator)
            }

            fn raised_by(&self, reader: &Reader, coordinator: bool) -> Vec<Item> {
                reader
                    .items(&self.fleet(coordinator))
                    .into_iter()
                    .filter(|item| item.kind == Kind::RemovedMachineNotRevoked)
                    .collect()
            }

            fn reader_in(&self, mode: KeysMode, url: &str) -> Arc<Reader> {
                let keys = Keys::open(self.machine.secrets.clone()).unwrap();
                let session_keys = Arc::new(SessionKeys::new(
                    self.clock.clone(),
                    Arc::new(Http),
                    keys.clone(),
                ));
                Arc::new(
                    Reader::new(Some(url.to_owned()), self.machine.secrets.clone())
                        .with_clock(self.clock.clone())
                        .with_keys(mode, keys, session_keys),
                )
            }
        }

        struct PoolStub {
            url: String,
            pool: Mutex<(StatusCode, String)>,
            asked: Mutex<Vec<String>>,
        }

        impl PoolStub {
            async fn listing(machines: &[MachineId]) -> Arc<Self> {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let stub = Arc::new(Self {
                    url: format!("http://{}", listener.local_addr().unwrap()),
                    pool: Mutex::new((StatusCode::OK, Self::body(1, machines))),
                    asked: Mutex::default(),
                });
                let served = stub.clone();
                let app = Router::new().fallback(move |request: axum::extract::Request| {
                    let path = request.uri().path().to_owned();
                    served
                        .asked
                        .lock()
                        .unwrap()
                        .push(format!("{} {path}", request.method()));
                    let pool = served.pool.lock().unwrap().clone();
                    async move {
                        if path == POOL_ROUTE {
                            pool
                        } else {
                            let files = json!({ "files": [account(json!([]))] });
                            (StatusCode::OK, files.to_string())
                        }
                    }
                });
                tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
                stub
            }

            fn body(version: u64, machines: &[MachineId]) -> String {
                let machines: Vec<String> = machines.iter().map(ToString::to_string).collect();
                json!({
                    "version": version,
                    "keys_epoch": 7,
                    "enrolled_machines": machines,
                    "fleet": { "state": "free", "horizon": null },
                })
                .to_string()
            }

            fn answers(&self, status: StatusCode, body: &str) {
                *self.pool.lock().unwrap() = (status, body.to_owned());
            }

            fn only_asked(&self, request: &str) {
                let asked = self.asked.lock().unwrap();
                assert!(!asked.is_empty());
                assert!(asked.iter().all(|asked| asked == request), "{asked:?}");
            }
        }

        #[test]
        fn a_removed_machine_the_pool_lists_raises_the_item_on_this_machine_coordinator_or_not() {
            let rig = Rig::new();
            rig.health(Some(Health::Healthy), rig.clock.now());
            rig.enrolled(&[rig.me, rig.kept, rig.removed]);
            for coordinator in [true, false] {
                let items = rig.raised(coordinator);
                assert_eq!(items.len(), 1, "{items:?}");
                let item = &items[0];
                assert_eq!(
                    item.id,
                    format!("removed_machine_not_revoked:{}", rig.removed)
                );
                assert_eq!(item.machine, rig.me);
                assert_eq!(item.title.as_deref(), Some(TITLE));
                let removed = rig.removed.to_string();
                let detail = format!(
                    "machine {removed} was removed but is still enrolled; revoke it on the gateway"
                );
                assert_eq!(item.detail.as_deref(), Some(detail.as_str()));
                assert_eq!(item.what, format!("{TITLE}: {detail}"));
                assert!(item.todo.contains(&removed), "{}", item.todo);
                assert!(item.todo.contains("Revoke"), "{}", item.todo);
                assert!(item.todo.contains("gateway"), "{}", item.todo);
            }
        }

        #[test]
        fn each_removed_machine_the_pool_lists_raises_its_own_item_past_an_entry_that_is_no_id() {
            let rig = Rig::new();
            let other = MachineId::random();
            let mut fleet = rig.fleet(true);
            fleet.settings.stamps.insert(
                StampKey::Setting(SettingKey::Machine(other)),
                Stamp { seq: 1, by: rig.me },
            );
            *rig.reader.pool_reading.lock().unwrap() = Some((
                GATEWAY.to_owned(),
                PoolReading {
                    keys_epoch: 7,
                    enrolled_machines: vec![
                        rig.removed.to_string(),
                        "not-a-uuid".to_owned(),
                        other.to_string(),
                    ],
                },
            ));
            let raised: BTreeSet<String> = rig
                .reader
                .items(&fleet)
                .into_iter()
                .map(|item| item.id)
                .collect();
            let expected =
                [rig.removed, other].map(|id| format!("removed_machine_not_revoked:{id}"));
            assert_eq!(raised, BTreeSet::from(expected));
        }

        #[test]
        fn the_id_the_gateway_wrote_in_capitals_still_names_the_removed_machine() {
            let rig = Rig::new();
            rig.health(Some(Health::Healthy), rig.clock.now());
            *rig.reader.pool_reading.lock().unwrap() = Some((
                GATEWAY.to_owned(),
                PoolReading {
                    keys_epoch: 7,
                    enrolled_machines: vec![rig.removed.to_string().to_uppercase()],
                },
            ));
            assert_eq!(rig.raised(true).len(), 1);
        }

        #[test]
        fn the_first_fresh_parsed_reading_without_the_machine_clears_it() {
            let rig = Rig::new();
            rig.health(Some(Health::Healthy), rig.clock.now());
            rig.enrolled(&[rig.me, rig.removed]);
            assert_eq!(rig.raised(true).len(), 1);
            rig.enrolled(&[rig.me]);
            assert!(rig.raised(true).is_empty());
            assert!(rig.raised(false).is_empty());
        }

        #[test]
        fn no_reading_yet_an_unanswered_one_and_a_stale_one_leave_it_raised() {
            let rig = Rig::new();
            rig.enrolled(&[rig.removed]);
            rig.health(None, Duration::ZERO);
            assert_eq!(rig.raised(true).len(), 1);
            for why in ["it answered 401", "the body is not JSON", "version 2"] {
                rig.health(Some(Health::Unanswered(why.to_owned())), rig.clock.now());
                assert_eq!(rig.raised(true).len(), 1, "{why}");
                assert_eq!(rig.reader.items(&rig.fleet(true)).len(), 2, "{why}");
            }
            rig.health(Some(Health::Healthy), rig.clock.now());
            rig.clock.advance(STALE_AFTER + Duration::from_secs(1));
            assert_eq!(rig.raised(true).len(), 1);
            for health in [
                Health::NotSet,
                Health::KeyUnreadable,
                Health::KeyRefused,
                Health::KeyReadStuck,
                Health::UrlUnreadable,
                Health::NoAccounts,
                Health::CoolingDown {
                    accounts: Some(1),
                    free_in: None,
                },
            ] {
                rig.health(Some(health.clone()), rig.clock.now());
                assert_eq!(rig.raised(true).len(), 1, "{health:?}");
            }
        }

        #[test]
        fn a_removed_machine_the_pool_never_lists_raises_nothing() {
            let rig = Rig::new();
            rig.health(Some(Health::Healthy), rig.clock.now());
            rig.enrolled(&[rig.me, rig.kept]);
            assert!(rig.raised(true).is_empty());
            assert!(rig.raised(false).is_empty());
        }

        #[tokio::test]
        async fn an_issued_or_static_machine_raises_it_as_an_issued_one_does_and_sends_no_revoke() {
            for mode in [KeysMode::Issued, KeysMode::IssuedOrStatic] {
                let rig = Rig::new();
                let stub = PoolStub::listing(&[rig.me, rig.kept, rig.removed]).await;
                let reader = rig.reader_in(mode, &stub.url);
                let raised = || {
                    let count = rig.raised_by(&reader, true).len();
                    assert_eq!(rig.raised_by(&reader, false).len(), count, "{mode:?}");
                    count
                };
                assert_eq!(raised(), 0, "{mode:?}");
                reader.read_once().await;
                assert_eq!(reader.health(), Some(Health::Healthy), "{mode:?}");
                assert_eq!(raised(), 1, "{mode:?}");
                for (status, body) in [
                    (StatusCode::UNAUTHORIZED, "{}".to_owned()),
                    (StatusCode::OK, "not JSON".to_owned()),
                    (StatusCode::OK, PoolStub::body(2, &[rig.me, rig.kept])),
                ] {
                    stub.answers(status, &body);
                    reader.read_once().await;
                    assert!(
                        matches!(reader.health(), Some(Health::Unanswered(_))),
                        "{mode:?} {status} {body}"
                    );
                    assert_eq!(raised(), 1, "{mode:?} {status} {body}");
                }
                rig.clock.advance(STALE_AFTER + Duration::from_secs(1));
                assert_eq!(raised(), 1, "{mode:?}");
                stub.answers(StatusCode::OK, &PoolStub::body(1, &[rig.me, rig.kept]));
                reader.read_once().await;
                assert_eq!(raised(), 0, "{mode:?}");
                stub.only_asked("GET /v0/foundry/pool");
            }
        }

        #[tokio::test]
        async fn a_static_machine_reads_no_pool_never_raises_it_and_sends_no_revoke() {
            let rig = Rig::new();
            let stub = PoolStub::listing(&[rig.me, rig.kept, rig.removed]).await;
            let reader = rig.reader_in(KeysMode::Static, &stub.url);
            reader.read_once().await;
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::Healthy));
            assert_eq!(reader.pool_reading(), None);
            assert!(reader.items(&rig.fleet(true)).is_empty());
            assert!(reader.items(&rig.fleet(false)).is_empty());
            stub.only_asked("GET /v0/management/auth-files");
        }
    }

    mod pool_reading {
        use super::*;
        use crate::clock::FakeClock;

        fn reading(
            url: Option<String>,
            secrets: Arc<dyn Secrets>,
        ) -> (Arc<Reader>, Arc<FakeClock>) {
            let clock = Arc::new(FakeClock::new());
            let reader = Reader::new(url, secrets).with_clock(clock.clone());
            (Arc::new(reader), clock)
        }

        fn keep(reader: &Reader, health: Health, at: Duration) {
            *reader.health.lock().unwrap() = Some((health, at));
        }

        fn unknown(pool: Pool) -> String {
            match pool {
                Pool::Unknown { reason } => reason,
                other => panic!("{other:?}"),
            }
        }

        #[tokio::test]
        async fn no_url_is_no_gateway_whether_or_not_a_key_is_stored_and_whatever_was_read() {
            for key in [Some(KEY), None] {
                for url in [None, Some(String::new())] {
                    let machine = Machine::new(key);
                    let (reader, clock) = reading(url, machine.secrets.clone());
                    assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
                    reader.read_once().await;
                    keep(&reader, Health::Healthy, clock.now());
                    assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
                    keep(&reader, Health::NoAccounts, clock.now());
                    assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
                    keep(
                        &reader,
                        Health::CoolingDown {
                            accounts: Some(1),
                            free_in: None,
                        },
                        clock.now(),
                    );
                    assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
                }
            }
        }

        #[tokio::test]
        async fn a_url_with_no_read_yet_is_unknown() {
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(refusing()), machine.secrets.clone());
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "the gateway has not been read yet"
            );
        }

        #[tokio::test]
        async fn a_url_with_no_management_key_is_unknown_and_never_no_gateway() {
            let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let machine = Machine::new(None);
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::NotSet));
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "the gateway's management key is not set"
            );
        }

        #[tokio::test]
        async fn a_refused_key_and_an_unanswering_gateway_are_unknown_with_a_fixed_reason() {
            let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let machine = Machine::new(Some("not-the-key-abcdef0123"));
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "the gateway refused the management key"
            );

            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(refusing()), machine.secrets.clone());
            reader.read_once().await;
            assert!(matches!(reader.health(), Some(Health::Unanswered(_))));
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "the gateway does not answer"
            );
        }

        #[tokio::test]
        async fn an_error_answer_that_echoes_the_key_and_a_body_never_reaches_the_reason() {
            let app = Router::new().route(
                "/v0/management/auth-files",
                get(|| async {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        axum::Json(serde_json::json!({
                            "error": format!("exploded with {KEY} and BODY-MARKER-77")
                        })),
                    )
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            assert!(matches!(reader.health(), Some(Health::Unanswered(_))));
            let reason = unknown(reader.pool(clock.now()));
            assert!(!reason.contains(KEY), "{reason}");
            assert!(!reason.contains("BODY-MARKER"), "{reason}");
            assert!(!reason.contains("500"), "{reason}");
        }

        #[tokio::test]
        async fn an_unreadable_key_and_a_stuck_key_read_are_unknown_with_a_fixed_reason() {
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(refusing()), machine.secrets.clone());
            keep(&reader, Health::KeyUnreadable, clock.now());
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "the gateway's management key cannot be read"
            );
            keep(&reader, Health::KeyReadStuck, clock.now());
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "reading the gateway's management key has not finished"
            );
            keep(
                &reader,
                Health::Unanswered(format!("it answered 500: {KEY}")),
                clock.now(),
            );
            let reason = unknown(reader.pool(clock.now()));
            assert!(!reason.contains(KEY), "{reason}");
        }

        #[tokio::test]
        async fn every_account_cooling_down_is_spent_with_the_horizon_less_the_time_since_the_read()
        {
            let url = gateway(serde_json::json!([cooling(600), cooling(90)])).await;
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            clock.advance(Duration::from_secs(1000));
            reader.read_once().await;
            assert_eq!(
                reader.pool(clock.now()),
                Pool::Spent {
                    horizon: Some(Duration::from_secs(90)),
                    no_accounts: false
                }
            );
            clock.advance(Duration::from_secs(20));
            assert_eq!(
                reader.pool(clock.now()),
                Pool::Spent {
                    horizon: Some(Duration::from_secs(70)),
                    no_accounts: false
                }
            );
        }

        #[tokio::test]
        async fn a_cooldown_that_has_run_out_since_the_read_is_spent_with_no_time_left() {
            let url = gateway(serde_json::json!([cooling(10)])).await;
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            clock.advance(Duration::from_secs(25));
            assert_eq!(
                reader.pool(clock.now()),
                Pool::Spent {
                    horizon: Some(Duration::ZERO),
                    no_accounts: false
                }
            );
        }

        #[tokio::test]
        async fn a_cooldown_with_no_time_given_is_spent_with_no_horizon() {
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(refusing()), machine.secrets.clone());
            keep(
                &reader,
                Health::CoolingDown {
                    accounts: Some(2),
                    free_in: None,
                },
                clock.now(),
            );
            assert_eq!(
                reader.pool(clock.now()),
                Pool::Spent {
                    horizon: None,
                    no_accounts: false
                }
            );
        }

        #[tokio::test]
        async fn no_enabled_account_is_spent_with_no_accounts_and_one_free_is_free() {
            let machine = Machine::new(Some(KEY));
            let disabled =
                serde_json::json!({ "name": "b.json", "disabled": true, "cooldowns": [] });
            let url = gateway(serde_json::json!([disabled])).await;
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            assert_eq!(
                reader.pool(clock.now()),
                Pool::Spent {
                    horizon: None,
                    no_accounts: true
                }
            );

            let url = gateway(serde_json::json!([
                cooling(600),
                account(serde_json::json!([]))
            ]))
            .await;
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            assert_eq!(reader.pool(clock.now()), Pool::Free);
        }

        #[tokio::test]
        async fn a_reading_is_fresh_at_29_and_30_seconds_and_stale_at_31() {
            let machine = Machine::new(Some(KEY));
            let (reader, _clock) = reading(Some(refusing()), machine.secrets.clone());
            let cooling = Health::CoolingDown {
                accounts: Some(1),
                free_in: Some(Duration::from_secs(600)),
            };
            for (age, spent) in [(29, true), (30, true), (31, false)] {
                keep(&reader, cooling.clone(), Duration::from_secs(100));
                let pool = reader.pool(Duration::from_secs(100 + age));
                assert_eq!(matches!(pool, Pool::Spent { .. }), spent, "{age}: {pool:?}");
            }
            keep(&reader, cooling, Duration::from_secs(100));
            assert_eq!(
                unknown(reader.pool(Duration::from_secs(131))),
                "the gateway's last reading is 31 seconds old"
            );
            keep(&reader, Health::NoAccounts, Duration::from_secs(100));
            assert!(matches!(
                reader.pool(Duration::from_secs(130)),
                Pool::Spent { .. }
            ));
            assert!(matches!(
                reader.pool(Duration::from_secs(131)),
                Pool::Unknown { .. }
            ));
            keep(&reader, Health::Healthy, Duration::from_secs(100));
            assert_eq!(reader.pool(Duration::from_secs(130)), Pool::Free);
            assert!(matches!(
                reader.pool(Duration::from_secs(131)),
                Pool::Unknown { .. }
            ));
        }

        #[tokio::test]
        async fn an_hours_sleep_between_reads_makes_the_reading_stale() {
            let url = gateway(serde_json::json!([cooling(7200)])).await;
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(url), machine.secrets.clone());
            reader.read_once().await;
            assert!(matches!(reader.pool(clock.now()), Pool::Spent { .. }));
            clock.advance(Duration::from_secs(3600));
            assert_eq!(
                unknown(reader.pool(clock.now())),
                "the gateway's last reading is 3600 seconds old"
            );
            reader.read_once().await;
            assert!(matches!(reader.pool(clock.now()), Pool::Spent { .. }));
        }

        #[tokio::test]
        async fn a_parked_read_that_ends_is_stamped_when_the_gateway_answered_not_when_collected() {
            let home = tempfile::tempdir().unwrap();
            let secrets = Arc::new(Prompting {
                inner: FileSecrets::new(home.path().join("secrets.json")),
                answered: Default::default(),
                reads: Default::default(),
            });
            secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
            let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let clock = Arc::new(FakeClock::new());
            let mut reader = Reader::new(Some(url), secrets.clone()).with_clock(clock.clone());
            reader.read_within = Duration::from_millis(200);
            let reader = Arc::new(reader);

            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::KeyReadStuck));
            secrets
                .answered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            while !reader
                .pending
                .try_lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_finished()
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            clock.advance(STALE_AFTER + Duration::from_secs(1));
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::Healthy));
            assert!(
                matches!(reader.pool(clock.now()), Pool::Unknown { .. }),
                "{:?}",
                reader.pool(clock.now())
            );
        }

        #[tokio::test]
        async fn the_pool_view_of_a_reader_and_of_a_fixed_pool_answers_the_same_pool() {
            let machine = Machine::new(Some(KEY));
            let (reader, clock) = reading(Some(refusing()), machine.secrets.clone());
            keep(&reader, Health::Healthy, clock.now());
            let view: &dyn PoolView = &*reader;
            assert_eq!(view.pool(clock.now()), Pool::Free);
            let fixed: &dyn PoolView = &Pool::NoGateway;
            assert_eq!(fixed.pool(Duration::from_secs(5)), Pool::NoGateway);
        }
    }

    mod optional_gateway {
        use super::*;

        #[tokio::test]
        async fn no_url_raises_no_item_and_reads_no_key_whether_the_key_is_set_or_not() {
            for key in [Some(KEY), None] {
                for url in [None, Some(String::new())] {
                    let home = tempfile::tempdir().unwrap();
                    let secrets = counting(&home);
                    if let Some(key) = key {
                        secrets.set(GATEWAY_MANAGEMENT, key).unwrap();
                    }
                    let reader = Arc::new(Reader::new(url, secrets.clone()));
                    reader.read_once().await;
                    assert_eq!(reader.health(), None);
                    assert!(reader.items(&Machine::new(key).fleet()).is_empty());
                    assert_eq!(reads(&secrets), 0);
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn with_no_url_the_health_task_keeps_running_and_reads_nothing() {
            let home = tempfile::tempdir().unwrap();
            let secrets = counting(&home);
            secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
            let reader = Arc::new(Reader::new(None, secrets.clone()));

            let ran = tokio::time::timeout(READ_EVERY * 30, reader.clone().run()).await;

            assert!(ran.is_err(), "the health task returned");
            assert_eq!(reads(&secrets), 0);
            assert_eq!(reader.health(), None);
        }
    }

    mod stored_url {
        use super::*;
        use crate::clock::FakeClock;
        use crate::secrets::GATEWAY_URL;

        #[tokio::test]
        async fn with_no_install_url_the_stored_one_is_read_and_a_cleared_one_is_no_gateway() {
            let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let machine = Machine::new(Some(KEY));
            let clock = Arc::new(FakeClock::new());
            let reader =
                Arc::new(Reader::new(None, machine.secrets.clone()).with_clock(clock.clone()));
            assert!(!reader.install_set());
            assert_eq!(reader.pool(clock.now()), Pool::NoGateway);

            machine.secrets.set(GATEWAY_URL, &url).unwrap();
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::Healthy));
            assert_eq!(reader.pool(clock.now()), Pool::Free);

            machine.secrets.set(GATEWAY_URL, "").unwrap();
            reader.read_once().await;
            assert_eq!(reader.health(), None);
            assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
            assert!(reader.items(&machine.fleet()).is_empty());
        }

        #[tokio::test]
        async fn the_install_url_wins_over_a_stored_one() {
            let healthy = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let machine = Machine::new(Some(KEY));
            machine.secrets.set(GATEWAY_URL, &healthy).unwrap();
            let install = refusing();
            let reader = Arc::new(Reader::new(Some(install.clone()), machine.secrets.clone()));
            assert!(reader.install_set());
            reader.read_once().await;
            assert!(
                matches!(reader.health(), Some(Health::Unanswered(_))),
                "{:?}",
                reader.health()
            );
            let items = reader.items(&machine.fleet());
            assert!(one(&items).what.contains(&install), "{}", one(&items).what);
        }

        #[tokio::test]
        async fn an_item_names_the_stored_url_it_read() {
            let machine = Machine::new(Some(KEY));
            let url = refusing();
            machine.secrets.set(GATEWAY_URL, &url).unwrap();
            let items = machine.items(None).await;
            assert!(one(&items).what.contains(&url), "{}", one(&items).what);
        }

        fn kept_reader(
            home: &tempfile::TempDir,
            clock: &Arc<FakeClock>,
        ) -> (Arc<Counting>, Arc<dyn Secrets>, Arc<Reader>) {
            let counting = counting(home);
            let secrets: Arc<dyn Secrets> = Arc::new(crate::secrets::Kept::new(counting.clone()));
            secrets.set(GATEWAY_MANAGEMENT, KEY).unwrap();
            let reader = Arc::new(Reader::new(None, secrets.clone()).with_clock(clock.clone()));
            (counting, secrets, reader)
        }

        fn agrees_with_sessions(secrets: &Arc<dyn Secrets>, reader: &Reader, clock: &FakeClock) {
            let sessions = stored_gateway(None, Some(&**secrets));
            match (reader.pool(clock.now()), sessions) {
                (Pool::NoGateway, Ok(None))
                | (Pool::Unknown { .. }, Err(_))
                | (Pool::Free, Ok(Some(_))) => {}
                (pool, sessions) => panic!(
                    "the pool is {pool:?} while sessions get {:?}",
                    sessions.map(|gateway| gateway.is_some())
                ),
            }
        }

        #[tokio::test]
        async fn a_store_that_cannot_be_read_after_a_stored_url_is_unknown_and_raised_as_sessions_refuse()
         {
            let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let home = tempfile::tempdir().unwrap();
            let clock = Arc::new(FakeClock::new());
            let (counting, secrets, reader) = kept_reader(&home, &clock);
            secrets.set(GATEWAY_URL, &url).unwrap();
            reader.read_once().await;
            assert_eq!(reader.pool(clock.now()), Pool::Free);

            counting
                .fail
                .store(true, std::sync::atomic::Ordering::SeqCst);
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::UrlUnreadable));
            assert_eq!(
                reader.pool(clock.now()),
                unknown("the gateway URL cannot be read")
            );
            let items = reader.items(&Machine::new(None).fleet());
            assert_eq!(
                one(&items).what,
                "The gateway cannot be checked: the secret gateway-url could not be read"
            );
            agrees_with_sessions(&secrets, &reader, &clock);
        }

        #[tokio::test]
        async fn a_store_readable_again_drops_the_item_and_follows_the_url_it_holds() {
            let url = gateway(serde_json::json!([account(serde_json::json!([]))])).await;
            let home = tempfile::tempdir().unwrap();
            let clock = Arc::new(FakeClock::new());
            let (counting, secrets, reader) = kept_reader(&home, &clock);
            secrets.set(GATEWAY_URL, &url).unwrap();
            secrets
                .set(crate::secrets::GATEWAY, "a-gateway-key")
                .unwrap();
            reader.read_once().await;
            let fail = |on: bool| counting.fail.store(on, std::sync::atomic::Ordering::SeqCst);

            fail(true);
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::UrlUnreadable));

            fail(false);
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::Healthy));
            assert_eq!(reader.pool(clock.now()), Pool::Free);
            assert!(reader.items(&Machine::new(None).fleet()).is_empty());
            agrees_with_sessions(&secrets, &reader, &clock);

            fail(true);
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::UrlUnreadable));

            crate::secrets::clear_value(&*secrets, GATEWAY_URL).unwrap();
            fail(false);
            reader.read_once().await;
            assert_eq!(reader.health(), None);
            assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
            assert!(reader.items(&Machine::new(None).fleet()).is_empty());
            agrees_with_sessions(&secrets, &reader, &clock);
        }

        #[tokio::test]
        async fn a_store_that_cannot_be_read_before_any_read_is_unknown_as_sessions_refuse() {
            let home = tempfile::tempdir().unwrap();
            let clock = Arc::new(FakeClock::new());
            let counting = counting(&home);
            counting
                .fail
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let secrets: Arc<dyn Secrets> = Arc::new(crate::secrets::Kept::new(counting));
            let reader = Arc::new(Reader::new(None, secrets.clone()).with_clock(clock.clone()));
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::UrlUnreadable));
            assert_eq!(
                reader.pool(clock.now()),
                unknown("the gateway URL cannot be read")
            );
            agrees_with_sessions(&secrets, &reader, &clock);
        }

        #[tokio::test]
        async fn a_store_that_cannot_be_read_after_no_url_was_read_is_no_gateway_as_sessions_have()
        {
            let home = tempfile::tempdir().unwrap();
            let clock = Arc::new(FakeClock::new());
            let (counting, secrets, reader) = kept_reader(&home, &clock);
            reader.read_once().await;
            assert_eq!(reader.pool(clock.now()), Pool::NoGateway);

            counting
                .fail
                .store(true, std::sync::atomic::Ordering::SeqCst);
            reader.read_once().await;
            assert_eq!(reader.health(), None);
            assert_eq!(reader.pool(clock.now()), Pool::NoGateway);
            assert!(reader.items(&Machine::new(None).fleet()).is_empty());
            agrees_with_sessions(&secrets, &reader, &clock);
        }
    }

    #[tokio::test]
    async fn a_password_in_the_url_never_shows() {
        let machine = Machine::new(Some(KEY));
        let url = refusing().replace("http://", "http://tom:hunter2@");
        let items = machine.items(Some(url)).await;
        let text = serde_json::to_string(one(&items)).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[test]
    fn nothing_is_raised_before_the_first_read() {
        let machine = Machine::new(Some(KEY));
        let reader = Reader::new(Some(refusing()), machine.secrets.clone());
        assert_eq!(reader.health(), None);
        assert!(reader.items(&machine.fleet()).is_empty());
    }

    mod session_key_items {
        use super::*;
        use crate::clock::FakeClock;
        use crate::join::Keys;
        use crate::secrets::MemorySecrets;
        use crate::session_keys::{Answer, BACK_OFF, Refusal, SessionKeys, Transport, Unreached};

        const URL: &str = "https://user:pass-word-9c1@gw.example";
        const RISK: &str = "a key in a session's environment can be copied and spends the whole \
                            pool until it is replaced everywhere";

        type Answered = Result<(u16, String), Unreached>;

        struct Answers(Mutex<Option<Answered>>);

        impl Transport for Answers {
            fn post(
                &self,
                _: &str,
                _: &[(&'static str, String)],
                _: &[u8],
            ) -> Result<Answer, Unreached> {
                let answer = self.0.lock().unwrap().clone().expect("an answer set");
                answer.map(|(status, body)| Answer {
                    status,
                    retry_after: None,
                    body: body.into_bytes(),
                })
            }
        }

        struct Rig {
            answers: Arc<Answers>,
            clock: Arc<FakeClock>,
            keys: Arc<SessionKeys>,
            source: SessionKeyItems,
            machine: Machine,
        }

        fn rig() -> Rig {
            rig_at(Arc::new(Reader::new(
                Some(URL.to_owned()),
                Arc::new(MemorySecrets::default()),
            )))
        }

        fn rig_at(gateway: Arc<Reader>) -> Rig {
            let answers = Arc::new(Answers(Mutex::new(None)));
            let clock = Arc::new(FakeClock::new());
            let keys = Arc::new(SessionKeys::new(
                clock.clone(),
                answers.clone(),
                Keys::open(Arc::new(MemorySecrets::default())).unwrap(),
            ));
            Rig {
                answers,
                clock,
                source: SessionKeyItems::new(keys.clone(), gateway),
                keys,
                machine: Machine::new(None),
            }
        }

        impl Rig {
            fn items(&self) -> Vec<Item> {
                self.source.items(&self.machine.fleet())
            }

            fn refused(&self, answer: Result<(u16, &str), Unreached>) -> Refusal {
                *self.answers.0.lock().unwrap() = Some(answer.map(|(status, code)| {
                    let body = serde_json::json!({ "error": code, "message": "body-text-4e" });
                    (status, body.to_string())
                }));
                self.clock.advance(BACK_OFF);
                self.keys.start(URL, "s-1", None).unwrap_err().why
            }

            fn answers_a_key_at_epoch_one(&self) {
                let body = serde_json::json!({
                    "key": format!("fsk_{}", "a".repeat(43)),
                    "expires_at": "2026-12-22T12:00:00Z",
                    "ttl_seconds": 3000,
                    "epoch": 1,
                });
                *self.answers.0.lock().unwrap() = Some(Ok((200, body.to_string())));
            }

            fn issued(&self) {
                self.answers_a_key_at_epoch_one();
                self.clock.advance(BACK_OFF);
                self.keys.start(URL, "s-1", None).unwrap();
            }
        }

        #[test]
        fn nothing_is_raised_before_the_first_answer() {
            assert_eq!(rig().items(), Vec::new());
        }

        #[test]
        fn a_refused_key_raises_the_item_with_its_reason_until_a_key_is_issued() {
            let rig = rig();
            rig.refused(Ok((403, "not-enrolled")));
            let items = rig.items();
            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            let me = rig.machine.me;
            assert_eq!(item.kind, Kind::GatewayRefusesKeys);
            assert_eq!(item.id, format!("gateway_refuses_keys:{me}"));
            assert_eq!(item.machine, me);
            assert_eq!(item.title.as_deref(), Some("Gateway refuses session keys"));
            assert!(item.todo.contains("foundryd keys show"), "{}", item.todo);
            rig.clock.advance(BACK_OFF * 100);
            assert_eq!(rig.items(), items);
            rig.issued();
            assert_eq!(rig.items(), Vec::new());
        }

        #[test]
        fn each_refusal_names_its_reason_and_what_to_do_and_nothing_secret() {
            type Case<'a> = (Result<(u16, &'a str), Unreached>, &'a str, &'a str);
            let cases: [Case; 10] = [
                (Ok((401, "bad-signature")), "bad-signature", "daemon log"),
                (Ok((401, "stale-request")), "clock", "clock"),
                (Ok((401, "nonce-reused")), "nonce-reused", "daemon log"),
                (
                    Ok((403, "not-enrolled")),
                    "not enrolled",
                    "foundryd keys show",
                ),
                (Ok((403, "revoked")), "revoked this machine", "enroll"),
                (Ok((429, "rate-limited")), "rate limiting", "daemon log"),
                (Ok((503, "unavailable")), "unavailable", "daemon log"),
                (Err(Unreached::TimedOut), "did not answer", "daemon log"),
                (Err(Unreached::Failed), "could not be reached", "daemon log"),
                (Ok((500, "unheard-of")), "answered 500", "daemon log"),
            ];
            for (answer, reason, todo) in cases {
                let rig = rig();
                let why = rig.refused(answer);
                let items = rig.items();
                assert_eq!(items.len(), 1, "{why:?}");
                let detail = items[0].detail.clone().unwrap();
                assert!(detail.contains(reason), "{why:?}: {detail}");
                assert!(items[0].todo.contains(todo), "{why:?}: {}", items[0].todo);
                assert_eq!(
                    items[0].what,
                    format!("Gateway refuses session keys: {detail}")
                );
                let named_clock = format!("{detail} {}", items[0].todo).contains("clock");
                assert_eq!(named_clock, why == Refusal::StaleRequest, "{why:?}");
                let shown = serde_json::to_string(&items).unwrap();
                for hidden in ["pass-word-9c1", "gw.example", "body-text-4e", "unheard-of"] {
                    assert!(!shown.contains(hidden), "{shown}");
                }
            }
        }

        #[test]
        fn a_key_from_before_the_last_revoke_names_the_revoke_and_the_daemon_log() {
            let rig = rig();
            rig.keys
                .pool_read(URL, 2, rig.clock.now() + Duration::from_secs(3600));
            rig.answers_a_key_at_epoch_one();
            let why = rig.keys.start(URL, "s-1", None).unwrap_err().why;
            assert_eq!(why, Refusal::BelowEpoch);
            let items = rig.items();
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].kind, Kind::GatewayRefusesKeys);
            let detail = items[0].detail.clone().unwrap();
            assert!(detail.contains("before the last revoke"), "{detail}");
            assert!(items[0].todo.contains("daemon log"), "{}", items[0].todo);
            let shown = serde_json::to_string(&items).unwrap();
            for hidden in ["clock", "fsk_", "pass-word-9c1", "gw.example"] {
                assert!(!shown.contains(hidden), "{hidden}: {shown}");
            }
        }

        #[test]
        fn a_refusal_is_raised_only_while_its_own_gateway_is_in_use() {
            let secrets = Arc::new(MemorySecrets::default());
            let gateway = Arc::new(Reader::new(None, secrets.clone()));
            let rig = rig_at(gateway.clone());
            rig.refused(Ok((403, "revoked")));
            for (stored, raised) in [(URL, 1), ("", 0), ("https://other.example/gw", 0), (URL, 1)] {
                secrets.set(GATEWAY_URL, stored).unwrap();
                gateway.read_url().unwrap();
                assert_eq!(rig.items().len(), raised, "{stored}");
            }
        }

        #[test]
        fn the_reason_follows_the_last_failed_issue() {
            let rig = rig();
            rig.refused(Ok((401, "stale-request")));
            rig.refused(Ok((503, "unavailable")));
            let items = rig.items();
            assert_eq!(items.len(), 1);
            let detail = items[0].detail.clone().unwrap();
            assert!(detail.contains("unavailable"), "{detail}");
            assert!(!detail.contains("clock"), "{detail}");
        }

        #[test]
        fn the_static_key_item_stands_from_the_first_session_to_the_last_one_ended() {
            let rig = rig();
            rig.keys.static_key_began("s-1");
            rig.keys.static_key_began("round-1");
            let items = rig.items();
            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            let me = rig.machine.me;
            assert_eq!(item.kind, Kind::StaticKeyInUse);
            assert_eq!(item.id, format!("static_key_in_use:{me}"));
            assert_eq!(item.machine, me);
            assert_eq!(
                item.title.as_deref(),
                Some("Sessions use the static gateway key")
            );
            assert_eq!(item.detail.as_deref(), Some(RISK));
            rig.keys.static_key_ended("s-1");
            assert_eq!(rig.items(), items);
            rig.keys.static_key_ended("round-1");
            assert_eq!(rig.items(), Vec::new());
        }

        #[test]
        fn both_items_stand_at_once_and_a_key_issued_clears_only_the_refusal() {
            let rig = rig();
            rig.refused(Ok((503, "unavailable")));
            rig.keys.static_key_began("s-1");
            let kinds = |items: Vec<Item>| items.iter().map(|item| item.kind).collect::<Vec<_>>();
            assert_eq!(
                kinds(rig.items()),
                [Kind::GatewayRefusesKeys, Kind::StaticKeyInUse]
            );
            rig.issued();
            assert_eq!(kinds(rig.items()), [Kind::StaticKeyInUse]);
        }
    }

    mod signed_pool {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use axum::extract::Request;
        use foundry_proto::factory::KeysMode;
        use serde_json::json;

        use super::*;
        use crate::clock::FakeClock;
        use crate::join::Keys;
        use crate::secrets::MemorySecrets;
        use crate::session_keys::{Answer, SessionKeys, Transport, Unreached, signed_bytes};

        const SIGNED: [KeysMode; 2] = [KeysMode::Issued, KeysMode::IssuedOrStatic];

        struct Asked {
            method: String,
            path: String,
            headers: HeaderMap,
        }

        impl Asked {
            fn header(&self, name: &str) -> String {
                self.headers[name].to_str().unwrap().to_owned()
            }
        }

        struct Stub {
            url: String,
            answer: Mutex<(u16, String)>,
            asked: Mutex<Vec<Asked>>,
        }

        impl Stub {
            async fn answering(status: u16, body: impl ToString) -> Arc<Self> {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let stub = Arc::new(Self {
                    url: format!("http://{}", listener.local_addr().unwrap()),
                    answer: Mutex::new((status, body.to_string())),
                    asked: Mutex::default(),
                });
                let served = stub.clone();
                let app = Router::new().fallback(move |request: Request| {
                    served.asked.lock().unwrap().push(Asked {
                        method: request.method().to_string(),
                        path: request.uri().to_string(),
                        headers: request.headers().clone(),
                    });
                    let (status, body) = served.answer.lock().unwrap().clone();
                    async move { (StatusCode::from_u16(status).unwrap(), body) }
                });
                tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
                stub
            }

            fn answers(&self, status: u16, body: impl ToString) {
                *self.answer.lock().unwrap() = (status, body.to_string());
            }
        }

        fn body(epoch: u64, state: &str, horizon: serde_json::Value) -> serde_json::Value {
            json!({
                "version": 1,
                "keys_epoch": epoch,
                "enrolled_machines": ["m-1", "m-2"],
                "fleet": { "state": state, "horizon": horizon },
            })
        }

        fn free(epoch: u64) -> serde_json::Value {
            body(epoch, "free", serde_json::Value::Null)
        }

        fn epoch(epoch: u64) -> Option<PoolReading> {
            Some(PoolReading {
                keys_epoch: epoch,
                enrolled_machines: vec!["m-1".to_owned(), "m-2".to_owned()],
            })
        }

        #[derive(Default)]
        struct NoGatewayKeys {
            inner: MemorySecrets,
            reads: AtomicUsize,
        }

        impl Secrets for NoGatewayKeys {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                if name == GATEWAY || name == GATEWAY_MANAGEMENT {
                    self.reads.fetch_add(1, Ordering::SeqCst);
                    return Err(SecretsError::Io {
                        path: "secrets.json".into(),
                        source: std::io::ErrorKind::PermissionDenied.into(),
                    });
                }
                self.inner.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
                self.inner.set(name, value)
            }
            fn update(
                &self,
                name: &str,
                edit: crate::secrets::Edit<'_>,
            ) -> Result<(), SecretsError> {
                self.inner.update(name, edit)
            }
        }

        struct Issuer {
            asked: AtomicUsize,
            epoch: AtomicUsize,
        }

        impl Transport for Issuer {
            fn post(
                &self,
                _url: &str,
                _headers: &[(&'static str, String)],
                _body: &[u8],
            ) -> Result<Answer, Unreached> {
                let n = self.asked.fetch_add(1, Ordering::SeqCst);
                Ok(Answer {
                    status: 200,
                    retry_after: None,
                    body: json!({
                        "key": format!("fsk_{n:043}"),
                        "expires_at": "2026-12-20T12:00:00Z",
                        "ttl_seconds": 3600,
                        "epoch": self.epoch.load(Ordering::SeqCst),
                    })
                    .to_string()
                    .into_bytes(),
                })
            }
        }

        struct Rig {
            reader: Arc<Reader>,
            clock: Arc<FakeClock>,
            store: Arc<NoGatewayKeys>,
            keys: Keys,
            issuer: Arc<Issuer>,
            session_keys: Arc<SessionKeys>,
        }

        impl Rig {
            fn new(mode: KeysMode, url: Option<&str>) -> Self {
                Self::with(mode, url, |_| {})
            }

            fn with(mode: KeysMode, url: Option<&str>, edit: impl FnOnce(&mut Reader)) -> Self {
                let clock = Arc::new(FakeClock::new());
                let store = Arc::new(NoGatewayKeys::default());
                let keys = Keys::open(store.clone()).unwrap();
                let issuer = Arc::new(Issuer {
                    asked: AtomicUsize::new(0),
                    epoch: AtomicUsize::new(1),
                });
                let session_keys = Arc::new(SessionKeys::new(
                    clock.clone(),
                    issuer.clone(),
                    keys.clone(),
                ));
                let mut reader = Reader::new(url.map(str::to_owned), store.clone())
                    .with_clock(clock.clone())
                    .with_keys(mode, keys.clone(), session_keys.clone());
                edit(&mut reader);
                Self {
                    reader: Arc::new(reader),
                    clock,
                    store,
                    keys,
                    issuer,
                    session_keys,
                }
            }

            async fn read(&self) -> Health {
                self.reader.read_once().await;
                self.reader.health().unwrap()
            }

            fn issued(&self) -> usize {
                self.issuer.asked.load(Ordering::SeqCst)
            }

            fn items(&self) -> Vec<Item> {
                self.reader.items(&Machine::new(None).fleet())
            }
        }

        fn in_seconds(seconds: i64) -> String {
            let now = i64::try_from(crate::wall::system_ms()).unwrap();
            jiff::Timestamp::from_millisecond(now + seconds * 1000)
                .unwrap()
                .to_string()
        }

        fn verifies(keys: &Keys, signature: &str, message: &[u8]) -> bool {
            let mut signature = signature.replace('-', "+").replace('_', "/");
            while !signature.len().is_multiple_of(4) {
                signature.push('=');
            }
            let public_key = keys.public_key();
            let hex = public_key.hex();
            let public: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect();
            ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public)
                .verify(message, &crate::base64::decode(&signature).unwrap())
                .is_ok()
        }

        #[tokio::test]
        async fn a_free_pool_is_healthy_with_no_read_of_a_gateway_key() {
            for mode in SIGNED {
                let stub = Stub::answering(200, free(7)).await;
                let rig = Rig::new(mode, Some(&stub.url));
                assert_eq!(rig.reader.pool_reading(), None);
                assert_eq!(rig.read().await, Health::Healthy);
                assert_eq!(rig.reader.pool_reading(), epoch(7));
                assert_eq!(rig.reader.pool(rig.clock.now()), Pool::Free);
                assert!(rig.items().is_empty());
                assert_eq!(rig.store.reads.load(Ordering::SeqCst), 0);
            }
        }

        #[tokio::test]
        async fn the_read_is_a_get_signed_over_the_path_and_an_empty_body() {
            let stub = Stub::answering(200, free(1)).await;
            for (at, base) in ["", "/", "/gw", "/gw/"].into_iter().enumerate() {
                let rig = Rig::new(KeysMode::Issued, Some(&format!("{}{base}", stub.url)));
                assert_eq!(rig.read().await, Health::Healthy);
                let asked = stub.asked.lock().unwrap();
                assert_eq!(asked.len(), at + 1);
                let asked = &asked[at];
                let path = format!("{}/v0/foundry/pool", base.trim_end_matches('/'));
                assert_eq!((asked.method.as_str(), &asked.path), ("GET", &path));
                assert!(!asked.headers.contains_key("authorization"));
                assert_eq!(asked.header("foundry-machine"), rig.keys.me().to_string());
                let message = signed_bytes(
                    "GET",
                    &path,
                    asked.header("foundry-time").parse().unwrap(),
                    &asked.header("foundry-nonce"),
                    b"",
                );
                assert!(verifies(
                    &rig.keys,
                    &asked.header("foundry-signature"),
                    &message
                ));
            }
        }

        #[tokio::test]
        async fn a_saturated_pool_is_cooling_down_until_its_horizon_with_no_count() {
            for mode in SIGNED {
                let stub = Stub::answering(200, body(1, "saturated", json!(in_seconds(600)))).await;
                let rig = Rig::new(mode, Some(&stub.url));
                let Health::CoolingDown {
                    accounts: None,
                    free_in: Some(free_in),
                } = rig.read().await
                else {
                    panic!("{:?}", rig.reader.health());
                };
                assert!(free_in <= Duration::from_secs(600), "{free_in:?}");
                assert!(free_in > Duration::from_secs(570), "{free_in:?}");
                assert_eq!(rig.reader.pool_reading(), epoch(1));
                let items = rig.items();
                assert_eq!(
                    one(&items).what,
                    "Every account is cooling down; the first is free again in 10 minutes"
                );
                assert_eq!(
                    rig.reader.pool(rig.clock.now()),
                    Pool::Spent {
                        horizon: Some(free_in),
                        no_accounts: false
                    }
                );
            }
        }

        #[tokio::test]
        async fn a_saturated_pool_with_no_horizon_or_a_past_one_says_so() {
            for (horizon, free_in) in [
                (serde_json::Value::Null, None),
                (json!(in_seconds(-60)), Some(Duration::ZERO)),
            ] {
                let stub = Stub::answering(200, body(1, "saturated", horizon)).await;
                let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
                assert_eq!(
                    rig.read().await,
                    Health::CoolingDown {
                        accounts: None,
                        free_in
                    }
                );
            }
        }

        #[tokio::test]
        async fn an_item_with_no_count_and_no_horizon_only_says_every_account_is_cooling_down() {
            let stub = Stub::answering(200, body(1, "saturated", serde_json::Value::Null)).await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            rig.read().await;
            assert_eq!(one(&rig.items()).what, "Every account is cooling down");
        }

        #[tokio::test]
        async fn a_pool_with_no_accounts_is_no_accounts() {
            for mode in SIGNED {
                let stub =
                    Stub::answering(200, body(3, "no_accounts", serde_json::Value::Null)).await;
                let rig = Rig::new(mode, Some(&stub.url));
                assert_eq!(rig.read().await, Health::NoAccounts);
                assert_eq!(rig.reader.pool_reading(), epoch(3));
            }
        }

        fn unusable() -> Vec<(u16, String)> {
            const SAID: &str = "LEAKED";
            let with = |field: &str, value: serde_json::Value| {
                let mut body = free(9);
                body[field] = value;
                body["said"] = json!(SAID);
                body.to_string()
            };
            let without = |field: &str| {
                let mut body = free(9);
                body.as_object_mut().unwrap().remove(field);
                body["said"] = json!(SAID);
                body.to_string()
            };
            let mut unusable = vec![
                (200, body(9, SAID, serde_json::Value::Null).to_string()),
                (200, body(9, "saturated", json!(SAID)).to_string()),
                (200, with("version", json!(2))),
                (200, with("version", json!(0))),
                (200, with("keys_epoch", json!(SAID))),
                (200, with("enrolled_machines", json!(SAID))),
                (200, SAID.to_owned()),
                (200, String::new()),
            ];
            for field in ["version", "keys_epoch", "enrolled_machines", "fleet"] {
                unusable.push((200, without(field)));
            }
            for status in [201, 401, 403, 404, 429, 500, 503] {
                unusable.push((status, with("error", json!(SAID))));
            }
            unusable
        }

        #[tokio::test]
        async fn any_other_answer_is_unanswered_and_leaves_the_kept_reading() {
            let stub = Stub::answering(200, free(7)).await;
            for mode in SIGNED {
                for (status, said) in unusable() {
                    let rig = Rig::new(mode, Some(&stub.url));
                    stub.answers(status, &said);
                    assert!(matches!(rig.read().await, Health::Unanswered(_)), "{said}");
                    assert_eq!(rig.reader.pool_reading(), None);

                    stub.answers(200, free(7));
                    assert_eq!(rig.read().await, Health::Healthy);
                    stub.answers(status, &said);
                    let Health::Unanswered(why) = rig.read().await else {
                        panic!("{status} {said}: {:?}", rig.reader.health());
                    };
                    assert!(!why.is_empty());
                    assert!(!why.contains("LEAKED"), "{why}");
                    assert_eq!(rig.reader.pool_reading(), epoch(7), "{status} {said}");
                    let items = rig.items();
                    assert!(one(&items).what.contains("does not answer"));
                    assert!(!one(&items).what.contains("LEAKED"));
                    let signature = {
                        let asked = stub.asked.lock().unwrap();
                        asked.last().unwrap().header("foundry-signature")
                    };
                    assert!(!why.contains(&signature), "{why}");
                    assert_eq!(rig.store.reads.load(Ordering::SeqCst), 0);
                }
            }
        }

        #[tokio::test]
        async fn a_401_names_its_status_and_is_no_refused_management_key() {
            let stub = Stub::answering(401, "").await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            assert_eq!(
                rig.read().await,
                Health::Unanswered("it answered 401".to_owned())
            );
        }

        #[tokio::test]
        async fn a_gateway_that_cannot_be_reached_is_unanswered() {
            let rig = Rig::new(KeysMode::Issued, Some(&refusing()));
            assert!(matches!(rig.read().await, Health::Unanswered(_)));
            assert_eq!(rig.reader.pool_reading(), None);
        }

        #[tokio::test]
        async fn an_unknown_field_in_the_answer_is_read_past() {
            let mut answer = free(4);
            answer["later"] = json!({ "a": 1 });
            answer["fleet"]["later"] = json!(true);
            let stub = Stub::answering(200, answer).await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            assert_eq!(rig.read().await, Health::Healthy);
        }

        #[tokio::test]
        async fn a_redirect_is_not_followed_with_the_signed_headers() {
            let target = Stub::answering(200, free(1)).await;
            let to = format!("{}/v0/foundry/pool", target.url);
            let app = Router::new().fallback(move || {
                let to = to.clone();
                async move { axum::response::Redirect::temporary(&to) }
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let rig = Rig::new(KeysMode::Issued, Some(&url));
            assert!(matches!(rig.read().await, Health::Unanswered(_)));
            assert!(target.asked.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn static_mode_reads_the_accounts_with_the_management_key_and_keeps_no_reading() {
            let machine = Machine::new(Some(KEY));
            let url = gateway(json!([cooling(600), cooling(90)])).await;
            let rig = Rig::new(KeysMode::Static, None);
            let reader = Arc::new(Reader::new(Some(url), machine.secrets.clone()).with_keys(
                KeysMode::Static,
                rig.keys.clone(),
                rig.session_keys.clone(),
            ));
            reader.read_once().await;
            assert_eq!(
                reader.health(),
                Some(Health::CoolingDown {
                    accounts: Some(2),
                    free_in: Some(Duration::from_secs(90)),
                })
            );
            assert_eq!(reader.pool_reading(), None);
        }

        #[tokio::test]
        async fn static_mode_says_a_refused_key_is_refused() {
            let rig = Rig::new(KeysMode::Static, None);
            let machine = Machine::new(Some("wrong"));
            let reader = Arc::new(
                Reader::new(Some(gateway(json!([])).await), machine.secrets.clone()).with_keys(
                    KeysMode::Static,
                    rig.keys.clone(),
                    rig.session_keys.clone(),
                ),
            );
            reader.read_once().await;
            assert_eq!(reader.health(), Some(Health::KeyRefused));
        }

        #[tokio::test]
        async fn a_higher_epoch_the_pool_reports_makes_the_next_helper_call_take_a_new_key() {
            let stub = Stub::answering(200, free(1)).await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            let url = &stub.url;
            let first = rig.session_keys.start(url, "s-1", None).unwrap();
            rig.read().await;
            let held = rig.session_keys.key(url, "s-1").unwrap();
            assert_eq!(held.expose(), first.expose());
            assert_eq!(rig.issued(), 1);

            stub.answers(200, free(2));
            rig.issuer.epoch.store(2, Ordering::SeqCst);
            rig.read().await;
            let next = rig.session_keys.key(url, "s-1").unwrap();
            assert_ne!(next.expose(), first.expose());
            assert_eq!(rig.issued(), 2);
        }

        #[tokio::test]
        async fn a_fresh_read_keeps_a_key_past_five_minutes_and_an_unanswered_one_renews_it() {
            let stub = Stub::answering(200, free(1)).await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            let url = &stub.url;
            rig.session_keys.start(url, "s-1", None).unwrap();
            rig.clock.advance(Duration::from_secs(301));
            rig.read().await;
            rig.session_keys.key(url, "s-1").unwrap();
            assert_eq!(rig.issued(), 1);

            stub.answers(503, "");
            rig.read().await;
            rig.session_keys.key(url, "s-1").unwrap();
            assert_eq!(rig.issued(), 2);
        }

        #[tokio::test]
        async fn a_read_keeps_a_key_past_five_minutes_until_the_read_is_stale() {
            let stub = Stub::answering(200, free(1)).await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            let url = &stub.url;
            rig.session_keys.start(url, "s-1", None).unwrap();
            rig.clock.advance(Duration::from_secs(301));
            rig.read().await;
            rig.clock.advance(STALE_AFTER);
            rig.session_keys.key(url, "s-1").unwrap();
            assert_eq!(rig.issued(), 1);
            rig.clock.advance(Duration::from_secs(1));
            rig.session_keys.key(url, "s-1").unwrap();
            assert_eq!(rig.issued(), 2);
        }

        #[tokio::test]
        async fn a_session_of_another_gateway_keeps_its_key_and_renews_by_the_five_minute_rule() {
            const OLD: &str = "http://old.example";
            let stub = Stub::answering(200, free(9)).await;
            let rig = Rig::new(KeysMode::Issued, Some(&stub.url));
            let first = rig.session_keys.start(OLD, "s-1", None).unwrap();
            rig.read().await;
            let held = rig.session_keys.key(OLD, "s-1").unwrap();
            assert_eq!(held.expose(), first.expose());

            rig.clock.advance(Duration::from_secs(301));
            rig.read().await;
            let next = rig.session_keys.key(OLD, "s-1").unwrap();
            assert_ne!(next.expose(), first.expose());
            assert_eq!(rig.issued(), 2);
        }

        #[tokio::test]
        async fn a_changed_gateway_url_drops_the_reading_of_the_gateway_before_it() {
            let stub = Stub::answering(200, free(7)).await;
            let rig = Rig::new(KeysMode::Issued, None);
            rig.store.set(GATEWAY_URL, &stub.url).unwrap();
            rig.read().await;
            assert_eq!(rig.reader.pool_reading(), epoch(7));
            rig.store.set(GATEWAY_URL, &refusing()).unwrap();
            assert!(matches!(rig.read().await, Health::Unanswered(_)));
            assert_eq!(rig.reader.pool_reading(), None);
            assert_eq!(rig.reader.pool_epoch(), None);
        }

        #[tokio::test]
        async fn a_read_that_does_not_end_is_unanswered_and_names_no_management_key() {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let rig = Rig::with(KeysMode::Issued, Some(&url), |reader| {
                reader.read_within = Duration::from_millis(50);
            });
            rig.session_keys.start(&url, "s-1", None).unwrap();
            rig.clock.advance(Duration::from_secs(301));
            rig.session_keys
                .pool_read(&url, 1, rig.clock.now() + STALE_AFTER);
            assert!(matches!(rig.read().await, Health::Unanswered(_)));
            let items = rig.items();
            assert!(!one(&items).what.contains(GATEWAY_MANAGEMENT));
            assert!(!one(&items).todo.contains(GATEWAY_MANAGEMENT));
            rig.session_keys.key(&url, "s-1").unwrap();
            assert_eq!(rig.issued(), 2);
        }

        #[tokio::test]
        async fn a_management_key_stored_or_cleared_clears_no_key_the_reader_never_keeps() {
            for mode in SIGNED {
                let stub = Stub::answering(200, free(1)).await;
                let rig = Rig::new(mode, Some(&stub.url));
                rig.read().await;
                assert!(!rig.reader.stored("a-new-key"));
                assert!(!rig.reader.stored(""));
            }
        }
    }

    mod title_and_detail {
        use super::*;

        #[tokio::test]
        async fn an_unanswered_gateway_splits_its_title_from_why() {
            let machine = Machine::new(Some(KEY));
            let url = refusing();
            let items = machine.items(Some(url.clone())).await;
            let item = one(&items);
            let title = item.title.clone().unwrap();
            let detail = item.detail.clone().unwrap();
            assert_eq!(title, format!("The gateway at {url} does not answer"));
            assert!(!detail.is_empty());
            assert_eq!(item.what, format!("{title}: {detail}"));
        }

        #[tokio::test]
        async fn a_gateway_with_no_account_has_its_what_as_its_title_and_no_detail() {
            let machine = Machine::new(Some(KEY));
            let disabled =
                serde_json::json!({ "name": "b.json", "disabled": true, "cooldowns": [] });
            let url = gateway(serde_json::json!([disabled])).await;
            let items = machine.items(Some(url)).await;
            let item = one(&items);
            assert_eq!(item.title.as_deref(), Some(item.what.as_str()));
            assert_eq!(item.detail, None);
        }
    }
}
