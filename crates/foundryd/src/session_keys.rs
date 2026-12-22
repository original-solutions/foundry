use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use foundry_proto::factory::KeysMode;
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::base64::encode_url;
use crate::clock::Clock;
use crate::join::Keys;
use crate::lock::lock;
use crate::secrets::{ISSUED_KEY_PREFIX, ISSUED_KEY_TAIL_AT_LEAST, in_issued_key};

pub const RENEW_UNDER: Duration = Duration::from_secs(900);
pub const RENEW_UNSEEN: Duration = Duration::from_secs(300);
pub const BACK_OFF: Duration = Duration::from_secs(30);

const ISSUE_ROUTE: &str = "/v0/foundry/session-keys";
const REVOKE_ROUTE: &str = "/v0/foundry/session-keys/revoke";
const ANSWER_WITHIN: Duration = Duration::from_secs(5);
const ANSWER_AT_MOST: u64 = 64 * 1024;
const LONGEST_TTL: u64 = 3600;
const TTL_RANGE: std::ops::RangeInclusive<u64> = 1800..=LONGEST_TTL;
const ENDED_KEPT: Duration = Duration::from_secs(LONGEST_TTL);
const REVOKED_MARK: &str = "session-key-revoked-";

pub fn signed_bytes(method: &str, path: &str, time: u64, nonce: &str, body: &[u8]) -> Vec<u8> {
    let mut bytes = Keys::GATEWAY_CONTEXT.as_bytes().to_vec();
    bytes.push(b'\n');
    bytes.extend(request_part(method, path, time, nonce, body));
    bytes
}

fn request_part(method: &str, path: &str, time: u64, nonce: &str, body: &[u8]) -> Vec<u8> {
    let hash: String = digest(&SHA256, body)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!(
        "{}\n{path}\n{time}\n{nonce}\n{hash}",
        method.to_ascii_uppercase()
    )
    .into_bytes()
}

pub struct Signed {
    machine: String,
    time: u64,
    nonce: String,
    signature: String,
}

impl Signed {
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Foundry-Machine", self.machine.clone()),
            ("Foundry-Time", self.time.to_string()),
            ("Foundry-Nonce", self.nonce.clone()),
            ("Foundry-Signature", self.signature.clone()),
        ]
    }
}

impl fmt::Debug for Signed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signed")
            .field("machine", &self.machine)
            .field("time", &self.time)
            .finish_non_exhaustive()
    }
}

pub fn sign(keys: &Keys, method: &str, path: &str, body: &[u8]) -> Signed {
    let time = crate::wall::system_ms() / 1000;
    let mut nonce = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .expect("the system's random source can be read");
    sign_at(keys, method, path, body, time, nonce)
}

fn sign_at(
    keys: &Keys,
    method: &str,
    path: &str,
    body: &[u8],
    time: u64,
    nonce: [u8; 16],
) -> Signed {
    let nonce = encode_url(&nonce);
    let request = request_part(method, path, time, &nonce, body);
    Signed {
        machine: keys.me().to_string(),
        time,
        signature: encode_url(&keys.sign_for_gateway(&request)),
        nonce,
    }
}

pub(crate) fn path_of(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = after.find('/').map_or("/", |at| &after[at..]);
    path.split(['?', '#']).next().unwrap_or("/").to_owned()
}

pub trait Transport: Send + Sync {
    fn post(
        &self,
        url: &str,
        headers: &[(&'static str, String)],
        body: &[u8],
    ) -> Result<Answer, Unreached>;
}

pub struct Answer {
    pub status: u16,
    pub retry_after: Option<Duration>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreached {
    TimedOut,
    Failed,
}

pub struct Http;

impl Transport for Http {
    fn post(
        &self,
        url: &str,
        headers: &[(&'static str, String)],
        body: &[u8],
    ) -> Result<Answer, Unreached> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(ANSWER_WITHIN))
            .http_status_as_error(false)
            .build()
            .into();
        let mut request = agent.post(url).header("Content-Type", "application/json");
        for (name, value) in headers {
            request = request.header(*name, value.as_str());
        }
        let unreached = |error: ureq::Error| match error {
            ureq::Error::Timeout(_) => Unreached::TimedOut,
            _ => Unreached::Failed,
        };
        let mut response = request.send(body).map_err(unreached)?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let body = response
            .body_mut()
            .with_config()
            .limit(ANSWER_AT_MOST)
            .read_to_vec()
            .map_err(unreached)?;
        Ok(Answer {
            status,
            retry_after,
            body,
        })
    }
}

#[derive(Clone)]
pub struct IssuedKey(String);

impl IssuedKey {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for IssuedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IssuedKey(***)")
    }
}

#[derive(Debug, Clone)]
pub struct Issued {
    pub key: IssuedKey,
    pub ttl_seconds: u64,
    pub epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    BadSignature,
    StaleRequest,
    NonceReused,
    NotEnrolled,
    Revoked,
    RateLimited,
    Unavailable,
    BelowEpoch,
    TimedOut,
    Failed { status: Option<u16> },
    Ended,
}

impl Refusal {
    fn leaves_a_key_in_doubt(&self) -> bool {
        matches!(self, Self::TimedOut | Self::Failed { .. })
    }

    pub fn code(&self) -> String {
        match self {
            Self::BadSignature => "bad-signature".to_owned(),
            Self::StaleRequest => "stale-request".to_owned(),
            Self::NonceReused => "nonce-reused".to_owned(),
            Self::NotEnrolled => "not-enrolled".to_owned(),
            Self::Revoked => "revoked".to_owned(),
            Self::RateLimited => "rate-limited".to_owned(),
            Self::Unavailable => "unavailable".to_owned(),
            Self::BelowEpoch => "below-epoch".to_owned(),
            Self::TimedOut => "timed-out".to_owned(),
            Self::Failed { status: None } => "unreachable".to_owned(),
            Self::Failed {
                status: Some(status),
            } => format!("status-{status}"),
            Self::Ended => "ended".to_owned(),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadSignature => f.write_str("the issuer refused the signature (bad-signature)"),
            Self::StaleRequest => f.write_str("the issuer found the request stale (stale-request)"),
            Self::NonceReused => {
                f.write_str("the issuer had seen the request's nonce before (nonce-reused)")
            }
            Self::NotEnrolled => {
                f.write_str("the issuer does not know this machine (not-enrolled)")
            }
            Self::Revoked => f.write_str("the issuer has revoked this machine (revoked)"),
            Self::RateLimited => f.write_str("the issuer is rate limiting this machine (429)"),
            Self::Unavailable => f.write_str("the issuer is unavailable (503)"),
            Self::BelowEpoch => {
                f.write_str("the issuer answered a key from before the last revoke")
            }
            Self::TimedOut => write!(f, "the issuer did not answer within {ANSWER_WITHIN:?}"),
            Self::Failed {
                status: Some(status),
            } => write!(f, "the issuer answered {status}"),
            Self::Failed { status: None } => f.write_str("the issuer could not be reached"),
            Self::Ended => f.write_str("the session has ended"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: Refusal,
    pub retry_after: Option<Duration>,
    pub status: Option<u16>,
    pub code: Option<String>,
    pub key_in_doubt: bool,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.why.fmt(f)?;
        match (self.status, &self.code) {
            (Some(status), Some(code)) => write!(f, " (status {status}, error code {code})"),
            (Some(status), None) => write!(f, " (status {status}, no error code)"),
            (None, _) => Ok(()),
        }
    }
}

impl Refused {
    fn of(why: Refusal, retry_after: Option<Duration>) -> Self {
        Self {
            key_in_doubt: why.leaves_a_key_in_doubt(),
            why,
            retry_after,
            status: None,
            code: None,
        }
    }
}

impl Refused {
    fn answered(status: u16, retry_after: Option<Duration>) -> Self {
        Self {
            status: Some(status),
            ..Self::of(
                Refusal::Failed {
                    status: Some(status),
                },
                retry_after,
            )
        }
    }
}

const ERROR_CODE_AT_MOST: usize = 64;

fn plain_code(code: &str) -> bool {
    (1..=ERROR_CODE_AT_MOST).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[derive(Serialize)]
struct Request<'a> {
    session: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_ttl_seconds: Option<u64>,
}

#[derive(Deserialize)]
struct Grant {
    key: String,
    #[serde(rename = "expires_at")]
    _expires_at: String,
    ttl_seconds: u64,
    epoch: u64,
}

#[derive(Deserialize)]
struct Complaint {
    error: String,
}

fn well_formed(key: &str) -> bool {
    key.strip_prefix(ISSUED_KEY_PREFIX).is_some_and(|tail| {
        tail.len() >= ISSUED_KEY_TAIL_AT_LEAST && tail.bytes().all(in_issued_key)
    })
}

fn call(
    transport: &dyn Transport,
    keys: &Keys,
    gateway: &str,
    route: &str,
    body: &[u8],
) -> Result<Answer, Refused> {
    let url = format!("{}{route}", gateway.trim_end_matches('/'));
    let signed = sign(keys, "POST", &path_of(&url), body);
    transport
        .post(&url, &signed.headers(), body)
        .map_err(|unreached| {
            let why = match unreached {
                Unreached::TimedOut => Refusal::TimedOut,
                Unreached::Failed => Refusal::Failed { status: None },
            };
            Refused::of(why, None)
        })
}

fn complaint(answer: &Answer) -> Refused {
    let code = serde_json::from_slice::<Complaint>(&answer.body)
        .map(|complaint| complaint.error)
        .unwrap_or_default();
    let why = match (answer.status, code.as_str()) {
        (401, "bad-signature") => Refusal::BadSignature,
        (401, "stale-request") => Refusal::StaleRequest,
        (401, "nonce-reused") => Refusal::NonceReused,
        (403, "not-enrolled") => Refusal::NotEnrolled,
        (403, "revoked") => Refusal::Revoked,
        (429, _) => Refusal::RateLimited,
        (503, _) => Refusal::Unavailable,
        (status, _) => Refusal::Failed {
            status: Some(status),
        },
    };
    Refused {
        key_in_doubt: why.leaves_a_key_in_doubt(),
        why,
        retry_after: answer.retry_after,
        status: Some(answer.status),
        code: Some(code).filter(|code| plain_code(code)),
    }
}

pub fn issue(
    transport: &dyn Transport,
    keys: &Keys,
    gateway: &str,
    session: &str,
    min_ttl: Option<u64>,
) -> Result<Issued, Refused> {
    let body = serde_json::to_vec(&Request {
        session,
        min_ttl_seconds: min_ttl,
    })
    .map_err(|_| Refused::of(Refusal::Failed { status: None }, None))?;
    let answer = call(transport, keys, gateway, ISSUE_ROUTE, &body)?;
    let failed = || Refused::answered(answer.status, answer.retry_after);
    if answer.status != 200 {
        return Err(if (200..300).contains(&answer.status) {
            failed()
        } else {
            complaint(&answer)
        });
    }
    let grant: Grant = serde_json::from_slice(&answer.body).map_err(|_| failed())?;
    let acceptable = well_formed(&grant.key)
        && TTL_RANGE.contains(&grant.ttl_seconds)
        && min_ttl.is_none_or(|min| grant.ttl_seconds >= min);
    if !acceptable {
        return Err(failed());
    }
    Ok(Issued {
        key: IssuedKey(grant.key),
        ttl_seconds: grant.ttl_seconds,
        epoch: grant.epoch,
    })
}

pub fn revoke_session(
    transport: &dyn Transport,
    keys: &Keys,
    gateway: &str,
    session: &str,
) -> Result<(), Refused> {
    let body = serde_json::to_vec(&Request {
        session,
        min_ttl_seconds: None,
    })
    .map_err(|_| Refused::of(Refusal::Failed { status: None }, None))?;
    let answer = call(transport, keys, gateway, REVOKE_ROUTE, &body)?;
    match answer.status {
        204 => Ok(()),
        200..=299 => Err(Refused::answered(answer.status, answer.retry_after)),
        _ => Err(complaint(&answer)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoValidKey;

impl fmt::Display for NoValidKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no valid session key is held")
    }
}

struct Held {
    gateway: String,
    key: IssuedKey,
    issued_at: Duration,
    expires: Duration,
    epoch: u64,
}

#[derive(Clone, Copy, Default)]
struct Seen {
    epoch: u64,
    fresh_until: Option<Duration>,
}

fn base(gateway: &str) -> &str {
    gateway.trim_end_matches('/')
}

struct Backoff {
    until: Duration,
    refused: Refused,
}

#[derive(Default)]
struct Answered {
    last: Option<Refusal>,
    revoked: bool,
    marked: bool,
    revokes: u64,
}

#[derive(Default)]
struct State {
    seen: BTreeMap<String, Seen>,
    held: BTreeMap<String, Held>,
    backoff: BTreeMap<String, Backoff>,
    asked: BTreeMap<String, BTreeSet<String>>,
    issuing: BTreeSet<String>,
    ended: BTreeMap<String, Duration>,
    answered: BTreeMap<String, Answered>,
    static_use: BTreeSet<String>,
}

impl State {
    fn seen(&self, gateway: &str) -> Seen {
        self.seen.get(base(gateway)).copied().unwrap_or_default()
    }

    fn see(&mut self, gateway: &str, seen: Seen) {
        self.seen.insert(base(gateway).to_owned(), seen);
        self.held
            .retain(|_, held| base(&held.gateway) != base(gateway) || held.epoch >= seen.epoch);
    }

    fn valid(&self, gateway: &str, session: &str, now: Duration) -> Option<&Held> {
        self.held
            .get(session)
            .filter(|held| base(&held.gateway) == base(gateway) && now < held.expires)
    }

    fn renews(&self, held: &Held, now: Duration) -> bool {
        let unseen = self
            .seen(&held.gateway)
            .fresh_until
            .is_none_or(|fresh_until| now > fresh_until);
        held.expires.saturating_sub(now) <= RENEW_UNDER
            || (unseen && now.saturating_sub(held.issued_at) > RENEW_UNSEEN)
    }

    fn backed_off(&self, gateway: &str, now: Duration) -> Option<Refused> {
        self.backoff
            .get(base(gateway))
            .filter(|backoff| now < backoff.until)
            .map(|backoff| backoff.refused.clone())
    }

    fn end(&mut self, session: &str, now: Duration) {
        self.ended
            .retain(|_, at| now < at.saturating_add(ENDED_KEPT));
        self.ended.insert(session.to_owned(), now);
    }

    fn answered(&mut self, gateway: &str) -> &mut Answered {
        self.answered.entry(base(gateway).to_owned()).or_default()
    }

    fn revokes(&self, gateway: &str) -> u64 {
        self.answered
            .get(base(gateway))
            .map_or(0, |answered| answered.revokes)
    }

    fn begin_issue(&mut self, gateway: &str, session: &str) -> u64 {
        self.issuing.insert(session.to_owned());
        self.asked
            .entry(session.to_owned())
            .or_default()
            .insert(gateway.to_owned());
        self.revokes(gateway)
    }
}

pub struct SessionKeys {
    clock: Arc<dyn Clock>,
    transport: Arc<dyn Transport>,
    keys: Keys,
    state: Mutex<State>,
    settled: Condvar,
    mode: KeysMode,
    data: Option<PathBuf>,
}

fn write_mark(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?
        .sync_all()?;
    sync_parent(path)
}

fn remove_mark(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => sync_parent(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn sync_parent(path: &Path) -> io::Result<()> {
    path.parent()
        .map_or(Ok(()), |dir| File::open(dir).and_then(|dir| dir.sync_all()))
}

struct Issuing<'a> {
    owner: &'a SessionKeys,
    session: &'a str,
}

impl Drop for Issuing<'_> {
    fn drop(&mut self) {
        lock(&self.owner.state).issuing.remove(self.session);
        self.owner.settled.notify_all();
    }
}

impl SessionKeys {
    pub fn new(clock: Arc<dyn Clock>, transport: Arc<dyn Transport>, keys: Keys) -> Self {
        Self {
            clock,
            transport,
            keys,
            state: Mutex::new(State::default()),
            settled: Condvar::new(),
            mode: KeysMode::Static,
            data: None,
        }
    }

    pub fn with_mode(mut self, mode: KeysMode, data: &Path) -> Self {
        self.mode = mode;
        self.data = Some(data.to_owned());
        self
    }

    pub fn mode(&self) -> KeysMode {
        self.mode
    }

    pub fn last_refusal(&self, gateway: &str) -> Option<Refusal> {
        let state = lock(&self.state);
        match state.answered.get(base(gateway)) {
            Some(answered) if !answered.revoked => answered.last.clone(),
            _ => self
                .revoke_stands(&state, gateway)
                .then_some(Refusal::Revoked),
        }
    }

    pub fn refused(&self, gateway: &str) -> Option<String> {
        self.last_refusal(gateway).map(|why| why.code())
    }

    pub fn static_key_allowed(&self, why: &Refusal) -> bool {
        self.mode == KeysMode::IssuedOrStatic && !matches!(why, Refusal::Revoked | Refusal::Ended)
    }

    pub fn static_key_began(&self, id: &str) {
        let mut state = lock(&self.state);
        if !state.ended.contains_key(id) {
            state.static_use.insert(id.to_owned());
        }
    }

    pub fn static_key_ended(&self, id: &str) {
        lock(&self.state).static_use.remove(id);
    }

    pub fn static_key_in_use(&self) -> bool {
        !lock(&self.state).static_use.is_empty()
    }

    fn mark(&self, gateway: &str) -> Option<PathBuf> {
        let hash = encode_url(digest(&SHA256, base(gateway).as_bytes()).as_ref());
        self.data
            .as_ref()
            .map(|data| data.join(format!("{REVOKED_MARK}{hash}")))
    }

    fn revoke_stands(&self, state: &State, gateway: &str) -> bool {
        self.mode == KeysMode::IssuedOrStatic
            && (state
                .answered
                .get(base(gateway))
                .is_some_and(|answered| answered.revoked)
                || self.mark(gateway).is_some_and(|mark| {
                    !matches!(
                        fs::symlink_metadata(mark),
                        Err(error) if error.kind() == io::ErrorKind::NotFound
                    )
                }))
    }

    fn keep_revoke(&self, state: &mut State, gateway: &str) {
        let answered = state.answered(gateway);
        answered.revoked = true;
        if answered.marked {
            return;
        }
        match self.mark(gateway).map(|mark| write_mark(&mark)) {
            Some(Ok(())) => answered.marked = true,
            Some(Err(error)) => tracing::warn!(
                %error,
                "that the gateway revoked this machine could not be kept for a restart"
            ),
            None => {}
        }
    }

    fn forget_revoke(&self, state: &mut State, gateway: &str) {
        let answered = state.answered(gateway);
        answered.revoked = false;
        answered.marked = false;
        if let Some(Err(error)) = self.mark(gateway).map(|mark| remove_mark(&mark)) {
            tracing::warn!(%error, "the mark of a revoke was not removed though a key was issued");
        }
    }

    fn revoke_answered(&self, state: &mut State, gateway: &str) {
        state.answered(gateway).revokes += 1;
        if self.mode == KeysMode::IssuedOrStatic {
            self.keep_revoke(state, gateway);
        }
    }

    fn standing(&self, state: &State, gateway: &str, refused: Refused) -> Refused {
        if refused.why == Refusal::Revoked || !self.revoke_stands(state, gateway) {
            return refused;
        }
        tracing::warn!(
            %refused,
            "a session key was not issued, and the gateway's revoke of this machine stands"
        );
        Refused {
            why: Refusal::Revoked,
            ..refused
        }
    }

    pub fn start(
        &self,
        gateway: &str,
        session: &str,
        min_ttl: Option<u64>,
    ) -> Result<IssuedKey, Refused> {
        let mut state = lock(&self.state);
        while state.issuing.contains(session) {
            state = self.wait(state);
        }
        if state.ended.contains_key(session) {
            return Err(Refused::of(Refusal::Ended, None));
        }
        if let Some(refused) = state.backed_off(gateway, self.clock.now()) {
            return Err(self.standing(&state, gateway, refused));
        }
        let revokes = state.begin_issue(gateway, session);
        drop(state);
        self.fetch(gateway, session, min_ttl, revokes)
            .map(|issued| issued.key)
    }

    pub fn key(&self, gateway: &str, session: &str) -> Result<IssuedKey, NoValidKey> {
        let mut state = lock(&self.state);
        loop {
            if state.ended.contains_key(session) {
                return Err(NoValidKey);
            }
            let now = self.clock.now();
            let held = state.valid(gateway, session, now);
            let plenty = held.is_some_and(|held| !state.renews(held, now));
            let valid = held.map(|held| held.key.clone());
            if plenty {
                return valid.ok_or(NoValidKey);
            }
            if !state.issuing.contains(session) {
                if state.backed_off(gateway, now).is_some() {
                    return valid.ok_or(NoValidKey);
                }
                let revokes = state.begin_issue(gateway, session);
                drop(state);
                return match self.fetch(gateway, session, None, revokes) {
                    Ok(issued) => Ok(issued.key),
                    Err(refused) => {
                        tracing::warn!(%refused, "a session key was not issued");
                        let state = lock(&self.state);
                        if state.ended.contains_key(session) {
                            return Err(NoValidKey);
                        }
                        state
                            .valid(gateway, session, self.clock.now())
                            .map(|held| held.key.clone())
                            .ok_or(NoValidKey)
                    }
                };
            }
            if valid.is_some() {
                return valid.ok_or(NoValidKey);
            }
            state = self.wait(state);
        }
    }

    pub fn pool_read(&self, gateway: &str, keys_epoch: u64, fresh_until: Duration) {
        lock(&self.state).see(
            gateway,
            Seen {
                epoch: keys_epoch,
                fresh_until: Some(fresh_until),
            },
        );
    }

    pub fn pool_unanswered(&self, gateway: &str) {
        if let Some(seen) = lock(&self.state).seen.get_mut(base(gateway)) {
            seen.fresh_until = None;
        }
    }

    pub fn end(&self, session: &str) {
        lock(&self.state).end(session, self.clock.now());
        self.revoke(session);
    }

    fn revoke(&self, session: &str) {
        let gateways = {
            let mut state = lock(&self.state);
            while state.issuing.contains(session) {
                state = self.wait(state);
            }
            state.held.remove(session);
            state.asked.remove(session).unwrap_or_default()
        };
        for gateway in gateways {
            if let Err(refused) = revoke_session(&*self.transport, &self.keys, &gateway, session) {
                tracing::warn!(%refused, "a session's keys were not revoked at the issuer");
                if refused.why == Refusal::Revoked {
                    self.revoke_answered(&mut lock(&self.state), &gateway);
                }
            }
        }
    }

    pub fn track(&self, gateway: &str, session: &str) {
        let mut state = lock(&self.state);
        if state.ended.contains_key(session) {
            return;
        }
        state
            .asked
            .entry(session.to_owned())
            .or_default()
            .insert(gateway.to_owned());
    }

    pub fn start_failed(&self, session: &str, refused: &Refused) {
        if refused.key_in_doubt {
            self.revoke(session);
        } else if refused.why != Refusal::Ended {
            lock(&self.state).asked.remove(session);
        }
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.settled
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn fetch(
        &self,
        gateway: &str,
        session: &str,
        min_ttl: Option<u64>,
        revokes: u64,
    ) -> Result<Issued, Refused> {
        let _issuing = Issuing {
            owner: self,
            session,
        };
        let ask = || issue(&*self.transport, &self.keys, gateway, session, min_ttl);
        let revoked = |issued: &Issued| {
            let epoch = lock(&self.state).seen(gateway).epoch;
            issued.epoch < epoch
        };
        let mut result = ask();
        if result.as_ref().is_ok_and(revoked) {
            result = ask();
        }
        let now = self.clock.now();
        let mut state = lock(&self.state);
        let seen = state.seen(gateway);
        if result
            .as_ref()
            .is_ok_and(|issued| issued.epoch < seen.epoch)
        {
            result = Err(Refused::of(Refusal::BelowEpoch, None));
        }
        match result {
            Ok(issued) => {
                if state.revokes(gateway) == revokes {
                    state.backoff.remove(base(gateway));
                    state.answered(gateway).last = None;
                    self.forget_revoke(&mut state, gateway);
                }
                if state.ended.contains_key(session) {
                    return Err(Refused::of(Refusal::Ended, None));
                }
                state.see(
                    gateway,
                    Seen {
                        epoch: issued.epoch,
                        ..seen
                    },
                );
                state.held.insert(
                    session.to_owned(),
                    Held {
                        gateway: gateway.to_owned(),
                        key: issued.key.clone(),
                        issued_at: now,
                        expires: now.saturating_add(Duration::from_secs(issued.ttl_seconds)),
                        epoch: issued.epoch,
                    },
                );
                Ok(issued)
            }
            Err(refused) => {
                if refused.why == Refusal::Revoked {
                    self.revoke_answered(&mut state, gateway);
                } else if self.revoke_stands(&state, gateway) {
                    self.keep_revoke(&mut state, gateway);
                }
                let refused = self.standing(&state, gateway, refused);
                state.answered(gateway).last = Some(refused.why.clone());
                state.backoff.insert(
                    base(gateway).to_owned(),
                    Backoff {
                        until: now.saturating_add(refused.retry_after.unwrap_or(BACK_OFF)),
                        refused: refused.clone(),
                    },
                );
                if state.ended.contains_key(session) {
                    return Err(Refused::of(Refusal::Ended, None));
                }
                Err(refused)
            }
        }
    }
}

pub fn enroll_line(keys: &Keys) -> String {
    format!("{} {}", keys.me(), keys.public_key().hex())
}

pub fn show_command() -> ExitCode {
    let Some(home) = crate::home::home() else {
        eprintln!("foundryd keys show: set FOUNDRY_HOME or HOME");
        return ExitCode::FAILURE;
    };
    let keys = crate::secrets::for_this_machine(&home)
        .map_err(|error| error.to_string())
        .and_then(|secrets| Keys::open(secrets).map_err(|error| error.to_string()));
    match keys {
        Ok(keys) => {
            println!("{}", enroll_line(&keys));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("foundryd keys show: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use ring::signature::{ED25519, UnparsedPublicKey};

    use super::*;
    use crate::clock::FakeClock;
    use crate::secrets::MemorySecrets;
    use crate::test_log::Logged;

    const GATEWAY: &str = "https://gw.example";
    const SENTINEL_MESSAGE: &str = "sentinel-message-text-7f3a";
    const FRESH_FOR: Duration = Duration::from_secs(30);

    fn machine_keys() -> Keys {
        Keys::open(Arc::new(MemorySecrets::default())).unwrap()
    }

    fn fsk(c: char) -> String {
        format!("fsk_{}", c.to_string().repeat(43))
    }

    fn issued_body(key: &str, ttl: u64, epoch: u64) -> Vec<u8> {
        format!(
            r#"{{"key":"{key}","expires_at":"2026-12-20T12:00:00Z","ttl_seconds":{ttl},"epoch":{epoch}}}"#
        )
        .into_bytes()
    }

    fn answer(status: u16, body: Vec<u8>) -> Result<Answer, Unreached> {
        Ok(Answer {
            status,
            retry_after: None,
            body,
        })
    }

    fn issued(c: char, ttl: u64) -> Result<Answer, Unreached> {
        answer(200, issued_body(&fsk(c), ttl, 1))
    }

    fn refusal(status: u16, code: &str) -> Result<Answer, Unreached> {
        answer(
            status,
            format!(r#"{{"error":"{code}","message":"{SENTINEL_MESSAGE}"}}"#).into_bytes(),
        )
    }

    fn after(status: u16, code: &str, retry: Option<u64>) -> Result<Answer, Unreached> {
        Ok(Answer {
            status,
            retry_after: retry.map(Duration::from_secs),
            body: format!(r#"{{"error":"{code}","message":"{SENTINEL_MESSAGE}"}}"#).into_bytes(),
        })
    }

    #[derive(Clone)]
    struct Call {
        url: String,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    }

    impl Call {
        fn header(&self, name: &str) -> &str {
            &self.headers.iter().find(|(n, _)| *n == name).unwrap().1
        }

        fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).unwrap()
        }
    }

    #[derive(Default)]
    struct Stub {
        calls: Mutex<Vec<Call>>,
        answers: Mutex<VecDeque<Result<Answer, Unreached>>>,
    }

    impl Stub {
        fn answering(answers: Vec<Result<Answer, Unreached>>) -> Arc<Self> {
            let stub = Self::default();
            *stub.answers.lock().unwrap() = answers.into();
            Arc::new(stub)
        }

        fn queue(&self, answers: Vec<Result<Answer, Unreached>>) {
            self.answers.lock().unwrap().extend(answers);
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn count(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    impl Transport for Stub {
        fn post(
            &self,
            url: &str,
            headers: &[(&'static str, String)],
            body: &[u8],
        ) -> Result<Answer, Unreached> {
            self.calls.lock().unwrap().push(Call {
                url: url.to_owned(),
                headers: headers.to_vec(),
                body: body.to_vec(),
            });
            self.answers
                .lock()
                .unwrap()
                .pop_front()
                .expect("the stub has an answer queued for this call")
        }
    }

    fn cache(stub: &Arc<Stub>) -> (SessionKeys, Arc<FakeClock>) {
        let clock = Arc::new(FakeClock::new());
        let transport: Arc<dyn Transport> = stub.clone();
        let keys = SessionKeys::new(clock.clone(), transport, machine_keys());
        (keys, clock)
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn verifies(keys: &Keys, signature: &[u8], message: &[u8]) -> bool {
        let public = (0..keys.public_key().hex().len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&keys.public_key().hex()[i..i + 2], 16).unwrap())
            .collect::<Vec<u8>>();
        UnparsedPublicKey::new(&ED25519, public)
            .verify(message, signature)
            .is_ok()
    }

    const NONCE: &str = "AAECAwQFBgcICQoLDA0ODw";

    #[test]
    fn the_signed_bytes_are_the_recorded_vector() {
        let body = br#"{"session":"s-1"}"#;
        let bytes = signed_bytes(
            "post",
            "/base/v0/foundry/session-keys",
            1_766_000_000,
            NONCE,
            body,
        );
        let expected = "foundry-gateway-v1\nPOST\n/base/v0/foundry/session-keys\n1766000000\nAAECAwQFBgcICQoLDA0ODw\n9cbb78e3b67e67ce8bf502d5b10597a630ee00d310c8adc32a4f9b89981d83b3";
        assert_eq!(bytes, expected.as_bytes());
    }

    #[test]
    fn an_empty_body_hashes_the_empty_string() {
        let bytes = signed_bytes("get", "/p", 5, "n", b"");
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "foundry-gateway-v1\nGET\n/p\n5\nn\ne3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn the_nonce_of_sixteen_counting_bytes_is_the_recorded_text() {
        let bytes: Vec<u8> = (0..16).collect();
        assert_eq!(encode_url(&bytes), NONCE);
    }

    #[test]
    fn the_path_keeps_what_the_gateway_url_carries_before_the_route() {
        assert_eq!(
            path_of("https://gw.example/base/v0/foundry/session-keys"),
            "/base/v0/foundry/session-keys"
        );
        assert_eq!(
            path_of("http://127.0.0.1:8317/v0/foundry/session-keys"),
            "/v0/foundry/session-keys"
        );
        assert_eq!(
            path_of("https://gw.example:8443/v0/foundry/session-keys/revoke?x=1#f"),
            "/v0/foundry/session-keys/revoke"
        );
    }

    #[test]
    fn a_request_goes_to_the_gateway_url_with_its_trailing_slash_trimmed() {
        let stub = Stub::answering(vec![issued('a', 3000), issued('b', 3000)]);
        let keys = machine_keys();
        issue(&*stub, &keys, "https://gw.example/base/", "s-1", None).unwrap();
        issue(&*stub, &keys, "http://127.0.0.1:8317", "s-1", None).unwrap();
        let calls = stub.calls();
        assert_eq!(
            calls[0].url,
            "https://gw.example/base/v0/foundry/session-keys"
        );
        assert_eq!(
            calls[1].url,
            "http://127.0.0.1:8317/v0/foundry/session-keys"
        );
    }

    #[test]
    fn a_signed_request_carries_four_headers_that_verify() {
        let keys = machine_keys();
        let body = br#"{"session":"s-1"}"#;
        let nonce: [u8; 16] = std::array::from_fn(|i| i as u8);
        let signed = sign_at(
            &keys,
            "post",
            "/v0/foundry/session-keys",
            body,
            1_766_000_000,
            nonce,
        );
        let headers = signed.headers();
        let names: Vec<_> = headers.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "Foundry-Machine",
                "Foundry-Time",
                "Foundry-Nonce",
                "Foundry-Signature"
            ]
        );
        let value = |name: &str| headers.iter().find(|(n, _)| *n == name).unwrap().1.clone();
        assert_eq!(value("Foundry-Machine"), keys.me().to_string());
        assert_eq!(value("Foundry-Time"), "1766000000");
        assert_eq!(value("Foundry-Nonce"), NONCE);
        let signature = crate::base64::decode(&value("Foundry-Signature"))
            .or_else(|| {
                let mut padded = value("Foundry-Signature");
                while !padded.len().is_multiple_of(4) {
                    padded.push('=');
                }
                crate::base64::decode(&padded.replace('-', "+").replace('_', "/"))
            })
            .unwrap();
        assert_eq!(signature.len(), 64);
        assert!(!value("Foundry-Signature").contains('='));
        let message = signed_bytes(
            "post",
            "/v0/foundry/session-keys",
            1_766_000_000,
            NONCE,
            body,
        );
        assert!(verifies(&keys, &signature, &message));
        let other = String::from_utf8(message).unwrap().replacen(
            "foundry-gateway-v1",
            "foundry link proof",
            1,
        );
        assert!(!verifies(&keys, &signature, other.as_bytes()));
    }

    #[test]
    fn a_signature_does_not_verify_over_another_body() {
        let keys = machine_keys();
        let signed = sign_at(&keys, "POST", "/p", b"one", 7, [0; 16]);
        let headers = signed.headers();
        let value = headers
            .iter()
            .find(|(n, _)| *n == "Foundry-Signature")
            .unwrap()
            .1
            .clone();
        let mut padded = value.replace('-', "+").replace('_', "/");
        while !padded.len().is_multiple_of(4) {
            padded.push('=');
        }
        let signature = crate::base64::decode(&padded).unwrap();
        assert!(verifies(
            &keys,
            &signature,
            &signed_bytes("POST", "/p", 7, &encode_url(&[0; 16]), b"one")
        ));
        assert!(!verifies(
            &keys,
            &signature,
            &signed_bytes("POST", "/p", 7, &encode_url(&[0; 16]), b"two")
        ));
    }

    #[test]
    fn sign_draws_a_fresh_nonce_of_twenty_two_characters() {
        let keys = machine_keys();
        let one = sign(&keys, "POST", "/p", b"");
        let two = sign(&keys, "POST", "/p", b"");
        let nonce = |signed: &Signed| {
            signed
                .headers()
                .iter()
                .find(|(n, _)| *n == "Foundry-Nonce")
                .unwrap()
                .1
                .clone()
        };
        assert_eq!(nonce(&one).len(), 22);
        assert_ne!(nonce(&one), nonce(&two));
        let time: u64 = one
            .headers()
            .iter()
            .find(|(n, _)| *n == "Foundry-Time")
            .unwrap()
            .1
            .parse()
            .unwrap();
        assert!(time > 1_700_000_000);
    }

    #[test]
    fn issue_sends_the_route_the_body_and_the_four_headers() {
        let stub = Stub::answering(vec![issued('a', 3000), issued('b', 3600)]);
        let keys = machine_keys();
        issue(&*stub, &keys, GATEWAY, "s-1", None).unwrap();
        issue(&*stub, &keys, GATEWAY, "s-1", Some(3600)).unwrap();
        let calls = stub.calls();
        assert_eq!(calls[0].url, "https://gw.example/v0/foundry/session-keys");
        assert_eq!(calls[0].body, br#"{"session":"s-1"}"#);
        assert_eq!(
            calls[1].body,
            br#"{"session":"s-1","min_ttl_seconds":3600}"#
        );
        for call in &calls {
            for name in [
                "Foundry-Machine",
                "Foundry-Time",
                "Foundry-Nonce",
                "Foundry-Signature",
            ] {
                assert!(!call.header(name).is_empty(), "{name}");
            }
            assert_eq!(call.header("Foundry-Machine"), keys.me().to_string());
        }
    }

    #[test]
    fn the_signature_of_a_call_covers_the_path_and_the_body_it_sent() {
        let stub = Stub::answering(vec![issued('a', 3000)]);
        let keys = machine_keys();
        issue(&*stub, &keys, "https://gw.example/base", "s-1", None).unwrap();
        let call = &stub.calls()[0];
        let time: u64 = call.header("Foundry-Time").parse().unwrap();
        let message = signed_bytes(
            "POST",
            "/base/v0/foundry/session-keys",
            time,
            call.header("Foundry-Nonce"),
            &call.body,
        );
        let mut padded = call
            .header("Foundry-Signature")
            .replace('-', "+")
            .replace('_', "/");
        while !padded.len().is_multiple_of(4) {
            padded.push('=');
        }
        let signature = crate::base64::decode(&padded).unwrap();
        assert!(verifies(&keys, &signature, &message));
    }

    #[test]
    fn a_200_maps_to_the_key_its_lifetime_and_its_epoch() {
        let stub = Stub::answering(vec![answer(200, issued_body(&fsk('k'), 2400, 7))]);
        let got = issue(&*stub, &machine_keys(), GATEWAY, "s-1", None).unwrap();
        assert_eq!(got.key.expose(), fsk('k'));
        assert_eq!(got.ttl_seconds, 2400);
        assert_eq!(got.epoch, 7);
    }

    fn refused_by(answer: Result<Answer, Unreached>, min_ttl: Option<u64>) -> Refused {
        let stub = Stub::answering(vec![answer]);
        issue(&*stub, &machine_keys(), GATEWAY, "s-1", min_ttl).unwrap_err()
    }

    #[test]
    fn every_answer_of_the_contract_maps_to_its_refusal() {
        let cases = [
            (refusal(401, "bad-signature"), Refusal::BadSignature),
            (refusal(401, "stale-request"), Refusal::StaleRequest),
            (refusal(401, "nonce-reused"), Refusal::NonceReused),
            (refusal(403, "not-enrolled"), Refusal::NotEnrolled),
            (refusal(403, "revoked"), Refusal::Revoked),
            (refusal(429, "rate-limited"), Refusal::RateLimited),
            (refusal(503, "unavailable"), Refusal::Unavailable),
            (
                refusal(401, "something-new"),
                Refusal::Failed { status: Some(401) },
            ),
            (
                refusal(403, "something-new"),
                Refusal::Failed { status: Some(403) },
            ),
            (
                refusal(500, "bad-signature"),
                Refusal::Failed { status: Some(500) },
            ),
            (refusal(404, "nope"), Refusal::Failed { status: Some(404) }),
            (
                answer(500, b"<html>".to_vec()),
                Refusal::Failed { status: Some(500) },
            ),
            (
                answer(401, b"".to_vec()),
                Refusal::Failed { status: Some(401) },
            ),
            (answer(429, b"".to_vec()), Refusal::RateLimited),
            (answer(503, b"".to_vec()), Refusal::Unavailable),
            (Err(Unreached::TimedOut), Refusal::TimedOut),
            (Err(Unreached::Failed), Refusal::Failed { status: None }),
        ];
        for (given, expected) in cases {
            let refused = refused_by(given, None);
            assert_eq!(refused.why, expected);
        }
    }

    #[test]
    fn a_retry_after_rides_on_any_refusal() {
        let refused = refused_by(after(429, "rate-limited", Some(60)), None);
        assert_eq!(refused.why, Refusal::RateLimited);
        assert_eq!(refused.retry_after, Some(secs(60)));
        let refused = refused_by(after(500, "x", Some(5)), None);
        assert_eq!(refused.retry_after, Some(secs(5)));
        assert_eq!(refused_by(refusal(503, "x"), None).retry_after, None);
    }

    #[test]
    fn a_lifetime_outside_the_range_is_a_failed_issue() {
        for ttl in [1799, 3601, 0] {
            let refused = refused_by(answer(200, issued_body(&fsk('a'), ttl, 1)), None);
            assert_eq!(refused.why, Refusal::Failed { status: Some(200) }, "{ttl}");
        }
        for ttl in [1800, 3600] {
            let stub = Stub::answering(vec![answer(200, issued_body(&fsk('a'), ttl, 1))]);
            assert!(issue(&*stub, &machine_keys(), GATEWAY, "s", None).is_ok());
        }
    }

    #[test]
    fn a_lifetime_under_the_minimum_asked_is_a_failed_issue() {
        let refused = refused_by(answer(200, issued_body(&fsk('a'), 3000, 1)), Some(3600));
        assert_eq!(refused.why, Refusal::Failed { status: Some(200) });
        let stub = Stub::answering(vec![answer(200, issued_body(&fsk('a'), 3600, 1))]);
        assert!(issue(&*stub, &machine_keys(), GATEWAY, "s", Some(3600)).is_ok());
    }

    #[test]
    fn a_200_with_a_bad_key_or_body_is_a_failed_issue() {
        let bad_keys = [
            "sk-not-this-form".to_owned(),
            format!("fsk_{}", "a".repeat(42)),
            format!("xfsk_{}", "a".repeat(43)),
            format!("fsk_{}!", "a".repeat(43)),
            String::new(),
        ];
        for key in bad_keys {
            let refused = refused_by(answer(200, issued_body(&key, 3000, 1)), None);
            assert_eq!(refused.why, Refusal::Failed { status: Some(200) }, "{key}");
        }
        for body in [&b"not json"[..], b"{}", br#"{"key":"x"}"#, b""] {
            let refused = refused_by(answer(200, body.to_vec()), None);
            assert_eq!(refused.why, Refusal::Failed { status: Some(200) });
        }
    }

    #[test]
    fn a_longer_key_is_accepted_and_any_other_2xx_is_a_failed_issue() {
        let long = format!("fsk_{}", "aB_-".repeat(20));
        let stub = Stub::answering(vec![answer(200, issued_body(&long, 3000, 1))]);
        assert!(issue(&*stub, &machine_keys(), GATEWAY, "s", None).is_ok());
        let refused = refused_by(answer(201, issued_body(&fsk('a'), 3000, 1)), None);
        assert_eq!(refused.why, Refusal::Failed { status: Some(201) });
        let refused = refused_by(answer(204, Vec::new()), None);
        assert_eq!(refused.why, Refusal::Failed { status: Some(204) });
    }

    #[test]
    fn revoke_session_sends_its_route_and_takes_204() {
        let stub = Stub::answering(vec![answer(204, Vec::new())]);
        let keys = machine_keys();
        revoke_session(&*stub, &keys, "https://gw.example/", "s-1").unwrap();
        let call = &stub.calls()[0];
        assert_eq!(
            call.url,
            "https://gw.example/v0/foundry/session-keys/revoke"
        );
        assert_eq!(call.body, br#"{"session":"s-1"}"#);
        assert_eq!(call.header("Foundry-Machine"), keys.me().to_string());
    }

    #[test]
    fn revoke_session_reads_anything_but_204_as_a_failure() {
        for (given, expected) in [
            (
                answer(500, Vec::new()),
                Refusal::Failed { status: Some(500) },
            ),
            (
                answer(200, Vec::new()),
                Refusal::Failed { status: Some(200) },
            ),
            (
                answer(202, Vec::new()),
                Refusal::Failed { status: Some(202) },
            ),
            (refusal(403, "revoked"), Refusal::Revoked),
            (Err(Unreached::TimedOut), Refusal::TimedOut),
            (Err(Unreached::Failed), Refusal::Failed { status: None }),
        ] {
            let stub = Stub::answering(vec![given]);
            let refused = revoke_session(&*stub, &machine_keys(), GATEWAY, "s").unwrap_err();
            assert_eq!(refused.why, expected);
        }
    }

    #[test]
    fn a_key_with_more_than_900_seconds_left_is_answered_as_held() {
        let stub = Stub::answering(vec![issued('a', 1800)]);
        let (keys, clock) = cache(&stub);
        let first = keys.start(GATEWAY, "s-1", None).unwrap();
        assert_eq!(first.expose(), fsk('a'));
        clock.advance(secs(899));
        keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 1);
    }

    #[test]
    fn a_key_with_900_seconds_left_or_fewer_is_renewed() {
        let stub = Stub::answering(vec![
            issued('a', 1800),
            issued('b', 1800),
            issued('c', 1800),
        ]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(900));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
        assert_eq!(stub.count(), 2);
        clock.advance(secs(899));
        keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
        clock.advance(secs(2));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('c'));
        assert_eq!(stub.count(), 3);
        assert!(
            stub.calls()
                .iter()
                .all(|c| c.json() == serde_json::json!({"session": "s-1"}))
        );
    }

    #[test]
    fn the_deadline_is_the_clock_at_arrival_plus_the_lifetime() {
        let stub = Stub::answering(vec![issued('a', 3600), issued('b', 3600)]);
        let (keys, clock) = cache(&stub);
        clock.advance(secs(10_000));
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(2699));
        keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        clock.advance(secs(2));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
    }

    #[test]
    fn a_renewal_that_fails_while_the_held_key_is_valid_answers_the_held_key() {
        let stub = Stub::answering(vec![issued('a', 1800), refusal(503, "unavailable")]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1000));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn a_renewal_that_fails_with_no_valid_key_answers_no_valid_key() {
        let stub = Stub::answering(vec![issued('a', 1800), refusal(503, "unavailable")]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1800));
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(NoValidKey.to_string(), "no valid session key is held");
    }

    #[test]
    fn a_session_that_holds_nothing_is_issued_a_key_on_request() {
        let stub = Stub::answering(vec![issued('a', 3000)]);
        let (keys, _) = cache(&stub);
        assert_eq!(keys.key(GATEWAY, "adopted").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 1);
        assert_eq!(keys.key(GATEWAY, "adopted").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 1);
    }

    #[test]
    fn a_session_that_holds_nothing_and_is_refused_gets_no_valid_key() {
        let stub = Stub::answering(vec![refusal(503, "unavailable")]);
        let (keys, _) = cache(&stub);
        assert!(keys.key(GATEWAY, "adopted").is_err());
    }

    #[test]
    fn a_429_with_retry_after_holds_off_the_issuer_for_that_long() {
        let stub = Stub::answering(vec![
            issued('a', 1800),
            after(429, "rate-limited", Some(60)),
        ]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1000));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        clock.advance(secs(59));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
        stub.queue(vec![issued('b', 1800)]);
        clock.advance(secs(1));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('b'));
        assert_eq!(stub.count(), 3);
    }

    #[test]
    fn a_503_with_no_retry_after_holds_off_for_thirty_seconds() {
        let stub = Stub::answering(vec![refusal(503, "unavailable")]);
        let (keys, clock) = cache(&stub);
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(stub.count(), 1);
        assert!(keys.key(GATEWAY, "s-1").is_err());
        clock.advance(secs(29));
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(stub.count(), 1);
        stub.queue(vec![issued('a', 3000)]);
        clock.advance(secs(1));
        assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn a_timeout_and_a_failed_issue_begin_a_back_off_too() {
        for first in [
            Err(Unreached::TimedOut),
            Err(Unreached::Failed),
            answer(200, b"x".to_vec()),
        ] {
            let stub = Stub::answering(vec![first]);
            let (keys, clock) = cache(&stub);
            assert!(keys.key(GATEWAY, "s-1").is_err());
            clock.advance(secs(29));
            assert!(keys.key(GATEWAY, "s-1").is_err());
            assert_eq!(stub.count(), 1);
        }
    }

    #[test]
    fn a_start_during_back_off_gets_the_refusal_that_began_it() {
        let stub = Stub::answering(vec![refusal(403, "revoked")]);
        let (keys, clock) = cache(&stub);
        let first = keys.start(GATEWAY, "s-1", None).unwrap_err();
        assert_eq!(first.why, Refusal::Revoked);
        let again = keys.start(GATEWAY, "s-2", Some(3600)).unwrap_err();
        assert_eq!(again.why, Refusal::Revoked);
        assert_eq!(stub.count(), 1);
        clock.advance(secs(30));
        stub.queue(vec![issued('a', 3000)]);
        assert!(keys.start(GATEWAY, "s-2", None).is_ok());
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn a_start_begins_a_back_off_on_a_refusal_with_its_retry_after() {
        let stub = Stub::answering(vec![after(429, "rate-limited", Some(90))]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap_err();
        clock.advance(secs(89));
        let again = keys.start(GATEWAY, "s-1", None).unwrap_err();
        assert_eq!(again.why, Refusal::RateLimited);
        assert_eq!(again.retry_after, Some(secs(90)));
        assert_eq!(stub.count(), 1);
    }

    #[test]
    fn a_back_off_on_one_gateway_does_not_block_another() {
        let stub = Stub::answering(vec![refusal(503, "unavailable"), issued('a', 3000)]);
        let (keys, _) = cache(&stub);
        assert!(keys.key(GATEWAY, "s-1").is_err());
        assert_eq!(
            keys.start("https://other.example", "s-2", None)
                .unwrap()
                .expose(),
            fsk('a')
        );
        assert_eq!(stub.count(), 2);
        assert!(keys.start(GATEWAY, "s-3", None).is_err());
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn end_sends_one_revoke_to_the_gateway_the_key_came_from_and_drops_the_key() {
        let stub = Stub::answering(vec![issued('a', 3000), answer(204, Vec::new())]);
        let (keys, _) = cache(&stub);
        keys.start("https://gw.example/base", "s-1", None).unwrap();
        keys.end("s-1");
        let calls = stub.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[1].url,
            "https://gw.example/base/v0/foundry/session-keys/revoke"
        );
        assert_eq!(calls[1].body, br#"{"session":"s-1"}"#);
        assert!(lock(&keys.state).held.is_empty());
    }

    #[test]
    fn end_of_a_session_that_holds_nothing_sends_nothing() {
        let stub = Stub::answering(vec![]);
        let (keys, _) = cache(&stub);
        keys.end("s-1");
        assert_eq!(stub.count(), 0);
    }

    #[test]
    fn a_failing_revoke_is_logged_with_its_status_and_not_retried() {
        let stub = Stub::answering(vec![issued('a', 3000), answer(500, Vec::new())]);
        let (keys, _) = cache(&stub);
        keys.start(GATEWAY, "s-1", None).unwrap();
        let logged = Logged::default();
        let _guard = logged.capture();
        keys.end("s-1");
        assert_eq!(stub.count(), 2);
        assert!(logged.text().contains("500"), "{}", logged.text());
        keys.end("s-1");
        assert_eq!(stub.count(), 2);
    }

    #[test]
    fn across_a_whole_life_only_the_two_routes_are_called_with_only_their_fields() {
        let stub = Stub::answering(vec![
            issued('a', 1800),
            issued('b', 1800),
            answer(204, Vec::new()),
        ]);
        let (keys, clock) = cache(&stub);
        keys.start(GATEWAY, "s-1", Some(1800)).unwrap();
        keys.key(GATEWAY, "s-1").unwrap();
        clock.advance(secs(1000));
        keys.key(GATEWAY, "s-1").unwrap();
        keys.end("s-1");
        let calls = stub.calls();
        assert_eq!(calls.len(), 3);
        for call in &calls {
            assert!(
                call.url == "https://gw.example/v0/foundry/session-keys"
                    || call.url == "https://gw.example/v0/foundry/session-keys/revoke",
                "{}",
                call.url
            );
            let body = call.json();
            for name in body.as_object().unwrap().keys() {
                assert!(name == "session" || name == "min_ttl_seconds", "{name}");
            }
            assert_eq!(body["session"], "s-1");
        }
        assert_eq!(calls[0].json()["min_ttl_seconds"], 1800);
        assert!(calls[1].json().get("min_ttl_seconds").is_none());
    }

    #[test]
    fn nothing_the_issuer_sent_or_the_machine_signed_reaches_a_log_or_a_display() {
        let key = fsk('Z');
        let stub = Stub::answering(vec![
            answer(200, issued_body(&key, 1800, 1)),
            after(429, "rate-limited", Some(60)),
            answer(
                500,
                format!(r#"{{"error":"x","message":"{SENTINEL_MESSAGE} {key}"}}"#).into_bytes(),
            ),
            refusal(403, "revoked"),
            answer(
                500,
                format!(r#"{{"message":"{SENTINEL_MESSAGE}"}}"#).into_bytes(),
            ),
        ]);
        let logged = Logged::default();
        let _guard = logged.capture();
        let (held, clock) = cache(&stub);
        let first = held.start(GATEWAY, "s-1", None).unwrap();
        clock.advance(secs(1000));
        held.key(GATEWAY, "s-1").unwrap();
        clock.advance(secs(61));
        held.key(GATEWAY, "s-1").unwrap();
        clock.advance(secs(61));
        held.key(GATEWAY, "s-1").unwrap();
        held.end("s-1");
        let other = machine_keys();
        let signed = sign(&other, "POST", "/p", b"{}");
        let signature = signed
            .headers()
            .iter()
            .find(|(n, _)| *n == "Foundry-Signature")
            .unwrap()
            .1
            .clone();
        let nonce = signed
            .headers()
            .iter()
            .find(|(n, _)| *n == "Foundry-Nonce")
            .unwrap()
            .1
            .clone();
        let refusals = [
            Refusal::BadSignature,
            Refusal::StaleRequest,
            Refusal::NonceReused,
            Refusal::NotEnrolled,
            Refusal::Revoked,
            Refusal::RateLimited,
            Refusal::Unavailable,
            Refusal::TimedOut,
            Refusal::Failed { status: Some(500) },
            Refusal::Failed { status: None },
        ];
        let mut shown = String::new();
        for why in refusals {
            let refused = Refused {
                key_in_doubt: false,
                why: why.clone(),
                retry_after: Some(secs(3)),
                status: Some(500),
                code: Some("upstream-broke".into()),
            };
            shown.push_str(&format!("{why} {why:?} {refused} {refused:?}\n"));
        }
        shown.push_str(&format!("{NoValidKey} {NoValidKey:?}\n"));
        let issued = Issued {
            key: first.clone(),
            ttl_seconds: 1800,
            epoch: 1,
        };
        shown.push_str(&format!("{issued:?} {first:?} {signed:?}\n"));
        shown.push_str(&logged.text());
        for secret in [
            key.as_str(),
            &key[4..],
            SENTINEL_MESSAGE,
            nonce.as_str(),
            signature.as_str(),
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
        assert!(!logged.text().is_empty());
    }

    #[test]
    fn a_refusal_names_only_its_code_or_status() {
        let refused = Refused {
            key_in_doubt: false,
            why: Refusal::BadSignature,
            retry_after: None,
            status: Some(401),
            code: Some("bad-signature".into()),
        };
        assert_eq!(
            refused.to_string(),
            "the issuer refused the signature (bad-signature) (status 401, error code bad-signature)"
        );
        let refused = Refused {
            key_in_doubt: false,
            why: Refusal::Failed { status: Some(500) },
            retry_after: None,
            status: Some(500),
            code: None,
        };
        assert_eq!(
            refused.to_string(),
            "the issuer answered 500 (status 500, no error code)"
        );
    }

    mod static_key_use {
        use super::*;

        #[test]
        fn the_static_key_is_in_use_until_the_last_session_counted_ends() {
            let (keys, _) = cache(&Stub::answering(vec![]));
            assert!(!keys.static_key_in_use());

            keys.static_key_began("a");
            keys.static_key_began("b");
            keys.static_key_began("b");
            assert!(keys.static_key_in_use());

            keys.static_key_ended("a");
            assert!(keys.static_key_in_use());
            keys.static_key_ended("b");
            assert!(!keys.static_key_in_use());
            keys.static_key_ended("b");
            assert!(!keys.static_key_in_use());
        }
    }

    mod refusal_log_line {
        use super::*;

        fn refused_by(status: u16, body: &str) -> Refused {
            complaint(&Answer {
                status,
                body: body.as_bytes().to_vec(),
                retry_after: None,
            })
        }

        #[test]
        fn an_unlisted_refusal_names_its_status_and_error_code_and_never_the_body() {
            for (status, body, code) in [
                (
                    403,
                    r#"{"error":"suspended","detail":"body-sentinel-77"}"#,
                    "suspended",
                ),
                (
                    500,
                    r#"{"error":"upstream-broke","detail":"body-sentinel-77"}"#,
                    "upstream-broke",
                ),
                (
                    429,
                    r#"{"error":"rate-limited","detail":"body-sentinel-77"}"#,
                    "rate-limited",
                ),
                (
                    503,
                    r#"{"error":"draining","detail":"body-sentinel-77"}"#,
                    "draining",
                ),
            ] {
                let shown = refused_by(status, body).to_string();

                assert!(shown.contains(&format!("status {status}")), "{shown}");
                assert!(shown.contains(&format!("error code {code}")), "{shown}");
                assert!(!shown.contains("body-sentinel-77"), "{shown}");
            }
        }

        #[test]
        fn a_body_with_no_plain_error_code_is_named_as_having_none() {
            for body in [
                "body-sentinel-77",
                r#"{"detail":"body-sentinel-77"}"#,
                r#"{"error":"body sentinel-77 with spaces"}"#,
                &format!(r#"{{"error":"{}"}}"#, "x".repeat(65)),
            ] {
                let shown = refused_by(418, body).to_string();

                assert_eq!(shown, "the issuer answered 418 (status 418, no error code)");
            }
        }

        #[test]
        fn no_answer_names_no_status() {
            let refused = Refused::of(Refusal::TimedOut, None);

            assert_eq!(refused.status, None);
            assert_eq!(refused.code, None);
            assert_eq!(refused.to_string(), Refusal::TimedOut.to_string());
        }
    }

    #[test]
    fn the_enroll_line_is_the_machine_id_and_its_public_key() {
        let keys = machine_keys();
        let line = enroll_line(&keys);
        let (me, hex) = line.split_once(' ').unwrap();
        assert_eq!(me, keys.me().to_string());
        assert_eq!(hex, keys.public_key().hex());
        assert_eq!(hex.len(), 64);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(!line.contains('\n'));
    }

    mod refusals_and_the_opt_in {
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use std::sync::OnceLock;

        use super::*;

        const OTHER: &str = "https://user:pass-word-9c1@other.example/gw";
        const MODES: [KeysMode; 3] = [KeysMode::Issued, KeysMode::IssuedOrStatic, KeysMode::Static];

        type Refusing = (fn() -> Result<Answer, Unreached>, Refusal, &'static str);

        const REFUSING: [Refusing; 10] = [
            (
                || refusal(401, "bad-signature"),
                Refusal::BadSignature,
                "bad-signature",
            ),
            (
                || refusal(401, "stale-request"),
                Refusal::StaleRequest,
                "stale-request",
            ),
            (
                || refusal(401, "nonce-reused"),
                Refusal::NonceReused,
                "nonce-reused",
            ),
            (
                || refusal(403, "not-enrolled"),
                Refusal::NotEnrolled,
                "not-enrolled",
            ),
            (|| refusal(403, "revoked"), Refusal::Revoked, "revoked"),
            (
                || refusal(429, "rate-limited"),
                Refusal::RateLimited,
                "rate-limited",
            ),
            (
                || refusal(503, "unavailable"),
                Refusal::Unavailable,
                "unavailable",
            ),
            (|| Err(Unreached::TimedOut), Refusal::TimedOut, "timed-out"),
            (
                || Err(Unreached::Failed),
                Refusal::Failed { status: None },
                "unreachable",
            ),
            (
                || refusal(500, SENTINEL_MESSAGE),
                Refusal::Failed { status: Some(500) },
                "status-500",
            ),
        ];

        fn in_mode(stub: &Arc<Stub>, mode: KeysMode, data: &Path) -> (SessionKeys, Arc<FakeClock>) {
            let (keys, clock) = cache(stub);
            (keys.with_mode(mode, data), clock)
        }

        fn opted(stub: &Arc<Stub>, data: &Path) -> (SessionKeys, Arc<FakeClock>) {
            in_mode(stub, KeysMode::IssuedOrStatic, data)
        }

        fn refused(keys: &SessionKeys, gateway: &str) -> Refusal {
            keys.start(gateway, "s-1", None).unwrap_err().why
        }

        fn marks(data: &Path) -> Vec<std::path::PathBuf> {
            std::fs::read_dir(data)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect()
        }

        #[test]
        fn the_opt_in_allows_the_static_key_after_every_refusal_but_revoked() {
            for (answer, why, _) in REFUSING {
                let data = tempfile::tempdir().unwrap();
                let (keys, _) = opted(&Stub::answering(vec![answer()]), data.path());
                let got = refused(&keys, GATEWAY);
                assert_eq!(got, why);
                assert_eq!(
                    keys.static_key_allowed(&got),
                    why != Refusal::Revoked,
                    "{why:?}"
                );
            }
        }

        #[test]
        fn an_ended_session_is_never_given_the_static_key() {
            let data = tempfile::tempdir().unwrap();
            let (keys, _) = opted(&Stub::answering(vec![]), data.path());
            keys.end("s-1");
            let why = refused(&keys, GATEWAY);
            assert_eq!(why, Refusal::Ended);
            assert!(!keys.static_key_allowed(&why));
        }

        #[test]
        fn without_the_opt_in_no_refusal_allows_the_static_key() {
            for mode in [KeysMode::Issued, KeysMode::Static] {
                for (answer, why, _) in REFUSING {
                    let data = tempfile::tempdir().unwrap();
                    let (keys, _) = in_mode(&Stub::answering(vec![answer()]), mode, data.path());
                    let got = refused(&keys, GATEWAY);
                    assert_eq!(got, why);
                    assert!(!keys.static_key_allowed(&got), "{mode:?} {why:?}");
                }
            }
        }

        #[test]
        fn session_keys_given_no_mode_allow_no_static_key() {
            let (keys, _) = cache(&Stub::answering(vec![]));
            for (_, why, _) in REFUSING {
                assert!(!keys.static_key_allowed(&why), "{why:?}");
            }
        }

        #[test]
        fn revoked_holds_across_the_back_off_and_each_later_failure_until_a_key_is_issued() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![refusal(403, "revoked")]);
            let (keys, clock) = opted(&stub, data.path());
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            assert_eq!(stub.count(), 1);
            let mut asked = 1;
            for (answer, why, _) in REFUSING {
                clock.advance(BACK_OFF);
                stub.queue(vec![answer()]);
                let got = refused(&keys, GATEWAY);
                asked += 1;
                assert_eq!(stub.count(), asked);
                assert_eq!(got, Refusal::Revoked, "{why:?}");
                assert!(!keys.static_key_allowed(&got));
                assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked, "{why:?}");
                assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
            }
            clock.advance(BACK_OFF);
            stub.queue(vec![issued('a', 3000), refusal(503, "unavailable")]);
            keys.start(GATEWAY, "s-1", None).unwrap();
            assert_eq!(marks(data.path()), Vec::<std::path::PathBuf>::new());
            let after = keys.start(GATEWAY, "s-2", None).unwrap_err().why;
            assert_eq!(after, Refusal::Unavailable);
            assert!(keys.static_key_allowed(&after));
        }

        #[test]
        fn revoked_holds_across_a_restart_until_a_key_is_issued() {
            let data = tempfile::tempdir().unwrap();
            let (keys, _) = opted(&Stub::answering(vec![refusal(403, "revoked")]), data.path());
            refused(&keys, GATEWAY);
            drop(keys);

            let stub = Stub::answering(vec![
                refusal(503, "unavailable"),
                Err(Unreached::TimedOut),
                issued('a', 3000),
            ]);
            let (keys, clock) = opted(&stub, data.path());
            assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
            for _ in 0..2 {
                let got = refused(&keys, GATEWAY);
                assert_eq!(got, Refusal::Revoked);
                assert!(!keys.static_key_allowed(&got));
                clock.advance(BACK_OFF);
            }
            keys.start(GATEWAY, "s-1", None).unwrap();
            assert_eq!(keys.refused(GATEWAY), None);
            drop(keys);

            let (keys, _) = opted(
                &Stub::answering(vec![refusal(503, "unavailable")]),
                data.path(),
            );
            assert_eq!(keys.refused(GATEWAY), None);
            let got = refused(&keys, GATEWAY);
            assert_eq!(got, Refusal::Unavailable);
            assert!(keys.static_key_allowed(&got));
        }

        #[test]
        fn the_mark_keeps_its_name_so_a_later_build_still_finds_it() {
            const MARK: &str = "session-key-revoked-ik-fLEptfaU8YX7ygFGhXubxpjftbj8JXXxDTGOjHZI";
            let written = tempfile::tempdir().unwrap();
            let (keys, _) = opted(
                &Stub::answering(vec![refusal(403, "revoked")]),
                written.path(),
            );
            refused(&keys, GATEWAY);
            assert_eq!(marks(written.path()), [written.path().join(MARK)]);

            for url in [GATEWAY.to_owned(), format!("{GATEWAY}/")] {
                let kept = tempfile::tempdir().unwrap();
                std::fs::write(kept.path().join(MARK), "").unwrap();
                let stub = Stub::answering(vec![refusal(503, "unavailable")]);
                let (keys, _) = opted(&stub, kept.path());
                assert_eq!(keys.refused(&url).as_deref(), Some("revoked"), "{url}");
                let got = refused(&keys, &url);
                assert_eq!(got, Refusal::Revoked, "{url}");
                assert!(!keys.static_key_allowed(&got), "{url}");
            }
        }

        #[test]
        fn a_mark_holds_for_its_own_gateway_alone() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                refusal(403, "revoked"),
                refusal(503, "unavailable"),
                issued('a', 3000),
                refusal(503, "unavailable"),
            ]);
            let (keys, clock) = opted(&stub, data.path());
            assert_eq!(refused(&keys, OTHER), Refusal::Revoked);
            let got = refused(&keys, GATEWAY);
            assert_eq!(got, Refusal::Unavailable);
            assert!(keys.static_key_allowed(&got));
            clock.advance(BACK_OFF);
            keys.start(GATEWAY, "s-1", None).unwrap();
            assert_eq!(refused(&keys, OTHER), Refusal::Revoked);
            drop(keys);
            let (keys, _) = opted(&Stub::answering(vec![]), data.path());
            assert_eq!(keys.refused(GATEWAY), None);
        }

        #[test]
        fn a_trailing_slash_names_the_same_gateway() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![refusal(403, "revoked"), refusal(503, "unavailable")]);
            let (keys, _) = opted(&stub, data.path());
            refused(&keys, GATEWAY);
            assert_eq!(refused(&keys, &format!("{GATEWAY}/")), Refusal::Revoked);
        }

        #[test]
        fn the_mark_is_private_and_holds_nothing_of_the_url_or_the_answer() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![refusal(403, "revoked"), refusal(503, "unavailable")]);
            let (keys, clock) = opted(&stub, data.path());
            let logged = Logged::default();
            {
                let _capture = logged.capture();
                refused(&keys, OTHER);
                clock.advance(BACK_OFF);
                refused(&keys, OTHER);
            }
            let marks = marks(data.path());
            assert_eq!(marks.len(), 1, "{marks:?}");
            let mode = std::fs::metadata(&marks[0]).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let name = marks[0].file_name().unwrap().to_str().unwrap();
            let text = std::fs::read_to_string(&marks[0]).unwrap();
            let log = logged.text();
            assert!(log.contains("(503)"), "{log}");
            for hidden in ["pass-word-9c1", "other.example", SENTINEL_MESSAGE] {
                for (at, held) in [("name", name), ("file", &text), ("log", &log)] {
                    assert!(!held.contains(hidden), "the {at} holds {hidden}: {held}");
                }
            }
        }

        #[test]
        fn without_the_opt_in_no_mark_is_kept_and_none_is_read() {
            let marked = tempfile::tempdir().unwrap();
            let (keys, _) = opted(
                &Stub::answering(vec![refusal(403, "revoked")]),
                marked.path(),
            );
            refused(&keys, GATEWAY);
            for mode in [KeysMode::Issued, KeysMode::Static] {
                let data = tempfile::tempdir().unwrap();
                let stub =
                    Stub::answering(vec![refusal(403, "revoked"), refusal(503, "unavailable")]);
                let (keys, clock) = in_mode(&stub, mode, data.path());
                refused(&keys, GATEWAY);
                assert_eq!(marks(data.path()), Vec::<std::path::PathBuf>::new());
                clock.advance(BACK_OFF);
                assert_eq!(refused(&keys, GATEWAY), Refusal::Unavailable);

                let stub = Stub::answering(vec![refusal(503, "unavailable")]);
                let (keys, _) = in_mode(&stub, mode, marked.path());
                assert_eq!(keys.refused(GATEWAY), None);
                assert_eq!(refused(&keys, GATEWAY), Refusal::Unavailable);
            }
        }

        #[test]
        fn a_key_issued_in_issued_mode_takes_the_mark_away() {
            let data = tempfile::tempdir().unwrap();
            let (keys, _) = opted(&Stub::answering(vec![refusal(403, "revoked")]), data.path());
            refused(&keys, GATEWAY);
            let (keys, _) = in_mode(
                &Stub::answering(vec![issued('a', 3000)]),
                KeysMode::Issued,
                data.path(),
            );
            keys.start(GATEWAY, "s-1", None).unwrap();
            assert_eq!(marks(data.path()), Vec::<std::path::PathBuf>::new());
        }

        #[test]
        fn revoked_holds_in_memory_when_the_mark_cannot_be_written_and_is_written_once_it_can() {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            let stub = Stub::answering(vec![
                refusal(403, "revoked"),
                refusal(503, "unavailable"),
                refusal(503, "unavailable"),
            ]);
            let (keys, clock) = opted(&stub, &data);
            let logged = Logged::default();
            {
                let _capture = logged.capture();
                refused(&keys, GATEWAY);
            }
            assert!(
                logged.text().contains("could not be kept"),
                "{}",
                logged.text()
            );
            clock.advance(BACK_OFF);
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            std::fs::create_dir(&data).unwrap();
            clock.advance(BACK_OFF);
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            assert_eq!(marks(&data).len(), 1);
        }

        #[test]
        fn a_mark_that_cannot_be_looked_for_counts_as_standing() {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("data");
            std::fs::write(&data, "a file, not a directory").unwrap();
            let (keys, _) = opted(&Stub::answering(vec![refusal(503, "unavailable")]), &data);
            let got = refused(&keys, GATEWAY);
            assert_eq!(got, Refusal::Revoked);
            assert!(!keys.static_key_allowed(&got));
        }

        #[test]
        fn the_code_of_each_refusal_is_reported_while_it_stands() {
            for mode in MODES {
                for (answer, _, code) in REFUSING {
                    let data = tempfile::tempdir().unwrap();
                    let stub = Stub::answering(vec![answer(), issued('a', 3000)]);
                    let (keys, clock) = in_mode(&stub, mode, data.path());
                    assert_eq!(keys.refused(GATEWAY), None);
                    refused(&keys, GATEWAY);
                    assert_eq!(keys.refused(GATEWAY).as_deref(), Some(code));
                    clock.advance(BACK_OFF * 10);
                    assert_eq!(keys.refused(GATEWAY).as_deref(), Some(code));
                    keys.start(GATEWAY, "s-1", None).unwrap();
                    assert_eq!(keys.refused(GATEWAY), None);
                }
            }
        }

        fn below_epoch(c: char) -> Result<Answer, Unreached> {
            answer(200, issued_body(&fsk(c), 3600, 1))
        }

        #[test]
        fn a_key_below_the_known_epoch_is_a_refusal_the_opt_in_alone_falls_back_from() {
            for mode in MODES {
                let data = tempfile::tempdir().unwrap();
                let stub = Stub::answering(vec![below_epoch('a'), below_epoch('b')]);
                let (keys, clock) = in_mode(&stub, mode, data.path());
                keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
                let got = refused(&keys, GATEWAY);
                assert_eq!(got, Refusal::BelowEpoch, "{mode:?}");
                assert_eq!(
                    keys.static_key_allowed(&got),
                    mode == KeysMode::IssuedOrStatic,
                    "{mode:?}"
                );
                assert_eq!(keys.refused(GATEWAY).as_deref(), Some("below-epoch"));
                assert_eq!(marks(data.path()).len(), 0, "{mode:?}");
            }
        }

        #[test]
        fn a_key_below_the_known_epoch_leaves_the_revoke_standing() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                refusal(403, "revoked"),
                below_epoch('a'),
                below_epoch('b'),
            ]);
            let (keys, clock) = opted(&stub, data.path());
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            clock.advance(BACK_OFF);
            let got = refused(&keys, GATEWAY);
            assert_eq!(stub.count(), 3);
            assert_eq!(got, Refusal::Revoked);
            assert!(!keys.static_key_allowed(&got));
            assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
            assert_eq!(marks(data.path()).len(), 1);
        }

        #[test]
        fn a_revoke_answered_to_the_second_ask_is_kept_as_a_revoke() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![below_epoch('a'), refusal(403, "revoked")]);
            let (keys, clock) = opted(&stub, data.path());
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            let got = refused(&keys, GATEWAY);
            assert_eq!(got, Refusal::Revoked);
            assert!(!keys.static_key_allowed(&got));
            assert_eq!(marks(data.path()).len(), 1);
        }

        #[test]
        fn a_refused_renewal_is_reported_and_marked_as_a_refused_start_is() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![issued('a', 1800), refusal(403, "revoked")]);
            let (keys, clock) = opted(&stub, data.path());
            keys.start(GATEWAY, "s-1", None).unwrap();
            clock.advance(secs(1000));
            keys.key(GATEWAY, "s-1").unwrap();
            assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
            assert_eq!(marks(data.path()).len(), 1);
            clock.advance(BACK_OFF);
            stub.queue(vec![issued('b', 3000)]);
            keys.key(GATEWAY, "s-1").unwrap();
            assert_eq!(keys.refused(GATEWAY), None);
            assert_eq!(marks(data.path()).len(), 0);
        }

        struct EndsMidIssue {
            stub: Arc<Stub>,
            keys: OnceLock<Arc<SessionKeys>>,
        }

        impl Transport for EndsMidIssue {
            fn post(
                &self,
                url: &str,
                headers: &[(&'static str, String)],
                body: &[u8],
            ) -> Result<Answer, Unreached> {
                if let Some(keys) = self.keys.get()
                    && self.stub.count() == 1
                {
                    lock(&keys.state).end("s-1", Duration::ZERO);
                }
                self.stub.post(url, headers, body)
            }
        }

        #[test]
        fn a_key_issued_as_its_session_ends_still_clears_the_refusal() {
            let data = tempfile::tempdir().unwrap();
            let transport = Arc::new(EndsMidIssue {
                stub: Stub::answering(vec![refusal(403, "revoked"), issued('a', 3000)]),
                keys: OnceLock::new(),
            });
            let clock = Arc::new(FakeClock::new());
            let keys = Arc::new(
                SessionKeys::new(clock.clone(), transport.clone(), machine_keys())
                    .with_mode(KeysMode::IssuedOrStatic, data.path()),
            );
            assert!(transport.keys.set(keys.clone()).is_ok());
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            clock.advance(BACK_OFF);
            assert_eq!(refused(&keys, GATEWAY), Refusal::Ended);
            assert_eq!(keys.refused(GATEWAY), None);
            assert_eq!(marks(data.path()).len(), 0);
        }

        #[test]
        fn a_refusal_is_reported_for_its_own_gateway_alone() {
            for mode in MODES {
                for (answer, _, code) in REFUSING {
                    let data = tempfile::tempdir().unwrap();
                    let stub = Stub::answering(vec![answer(), issued('a', 3000)]);
                    let (keys, _) = in_mode(&stub, mode, data.path());
                    refused(&keys, GATEWAY);
                    assert_eq!(keys.refused(OTHER), None, "{mode:?} {code}");
                    keys.start(OTHER, "s-2", None).unwrap();
                    assert_eq!(keys.refused(OTHER), None);
                    for same in [GATEWAY.to_owned(), format!("{GATEWAY}/")] {
                        assert_eq!(keys.refused(&same).as_deref(), Some(code), "{mode:?}");
                    }
                }
            }
        }

        #[test]
        fn a_gateway_not_asked_since_the_start_is_revoked_only_by_its_own_mark() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![refusal(403, "revoked"), issued('a', 3000)]);
            refused(&opted(&stub, data.path()).0, GATEWAY);
            let (keys, _) = opted(&stub, data.path());
            keys.start(OTHER, "s-2", None).unwrap();
            assert_eq!(keys.refused(OTHER), None);
            assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
        }

        #[test]
        fn a_mark_already_kept_is_not_written_again() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                refusal(403, "revoked"),
                refusal(503, "unavailable"),
                issued('a', 3000),
                refusal(403, "revoked"),
            ]);
            let (keys, clock) = opted(&stub, data.path());
            refused(&keys, GATEWAY);
            let mark = marks(data.path()).remove(0);
            std::fs::remove_file(&mark).unwrap();
            clock.advance(BACK_OFF);
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            assert_eq!(marks(data.path()).len(), 0);
            clock.advance(BACK_OFF);
            keys.start(GATEWAY, "s-1", None).unwrap();
            refused(&keys, GATEWAY);
            assert_eq!(marks(data.path()), [mark]);
        }

        type Meanwhile = Box<dyn FnOnce(&SessionKeys) + Send>;

        struct AnswersLate {
            stub: Arc<Stub>,
            keys: OnceLock<Arc<SessionKeys>>,
            meanwhile: Mutex<Option<Meanwhile>>,
        }

        impl Transport for AnswersLate {
            fn post(
                &self,
                url: &str,
                headers: &[(&'static str, String)],
                body: &[u8],
            ) -> Result<Answer, Unreached> {
                let meanwhile = self.meanwhile.lock().unwrap().take();
                if let Some(meanwhile) = meanwhile {
                    meanwhile(self.keys.get().unwrap());
                }
                self.stub.post(url, headers, body)
            }
        }

        fn late(
            stub: &Arc<Stub>,
            mode: KeysMode,
            data: &Path,
        ) -> (Arc<AnswersLate>, Arc<FakeClock>) {
            let transport = Arc::new(AnswersLate {
                stub: stub.clone(),
                keys: OnceLock::new(),
                meanwhile: Mutex::new(None),
            });
            let clock = Arc::new(FakeClock::new());
            let keys = SessionKeys::new(clock.clone(), transport.clone(), machine_keys())
                .with_mode(mode, data);
            assert!(transport.keys.set(Arc::new(keys)).is_ok());
            (transport, clock)
        }

        #[test]
        fn a_held_key_that_expires_while_its_renewal_fails_is_never_answered() {
            for (waits, holds) in [(899, true), (900, false)] {
                let data = tempfile::tempdir().unwrap();
                let stub = Stub::answering(vec![issued('a', 1800), Err(Unreached::TimedOut)]);
                let (transport, clock) = late(&stub, KeysMode::Issued, data.path());
                let keys = transport.keys.get().unwrap();
                keys.start(GATEWAY, "s-1", None).unwrap();
                clock.advance(Duration::from_secs(900));
                let slow = clock.clone();
                *transport.meanwhile.lock().unwrap() =
                    Some(Box::new(move |_| slow.advance(Duration::from_secs(waits))));
                let answered = keys.key(GATEWAY, "s-1");
                assert_eq!(answered.is_ok(), holds, "{waits}");
                assert_eq!(stub.count(), 2, "{waits}");
            }
        }

        fn a_revoke_outlives_the_key_asked_for_before_it(meanwhile: Meanwhile, stub: &Arc<Stub>) {
            let data = tempfile::tempdir().unwrap();
            let (transport, clock) = late(stub, KeysMode::IssuedOrStatic, data.path());
            let keys = transport.keys.get().unwrap();
            *transport.meanwhile.lock().unwrap() = Some(meanwhile);
            keys.start(GATEWAY, "s-2", None).unwrap();
            assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
            assert_eq!(marks(data.path()).len(), 1);
            clock.advance(BACK_OFF);
            stub.queue(vec![refusal(503, "unavailable")]);
            let got = refused(keys, GATEWAY);
            assert_eq!(got, Refusal::Revoked);
            assert!(!keys.static_key_allowed(&got));
            clock.advance(BACK_OFF);
            stub.queue(vec![issued('b', 3000)]);
            keys.start(GATEWAY, "s-3", None).unwrap();
            assert_eq!(keys.refused(GATEWAY), None);
            assert_eq!(marks(data.path()).len(), 0);
        }

        #[test]
        fn a_key_asked_for_before_a_refused_start_lands_after_it_and_leaves_the_revoke() {
            let stub = Stub::answering(vec![refusal(403, "revoked"), issued('a', 3000)]);
            a_revoke_outlives_the_key_asked_for_before_it(
                Box::new(|keys| assert_eq!(refused(keys, GATEWAY), Refusal::Revoked)),
                &stub,
            );
        }

        #[test]
        fn a_key_asked_for_before_a_refused_start_leaves_the_refusal_and_its_back_off() {
            for mode in MODES {
                let data = tempfile::tempdir().unwrap();
                let stub = Stub::answering(vec![refusal(403, "revoked"), issued('a', 3000)]);
                let (transport, _) = late(&stub, mode, data.path());
                let keys = transport.keys.get().unwrap();
                *transport.meanwhile.lock().unwrap() = Some(Box::new(|keys| {
                    refused(keys, GATEWAY);
                }));
                keys.start(GATEWAY, "s-2", None).unwrap();
                assert_eq!(
                    keys.refused(GATEWAY).as_deref(),
                    Some("revoked"),
                    "{mode:?}"
                );
                assert_eq!(refused(keys, GATEWAY), Refusal::Revoked, "{mode:?}");
                assert_eq!(stub.count(), 2, "{mode:?}");
            }
        }

        #[test]
        fn a_session_ended_while_its_key_is_refused_is_ended_and_the_refusal_is_kept() {
            for mode in MODES {
                for (answer, why, code) in REFUSING {
                    let data = tempfile::tempdir().unwrap();
                    let stub = Stub::answering(vec![answer()]);
                    let (transport, _) = late(&stub, mode, data.path());
                    let keys = transport.keys.get().unwrap();
                    *transport.meanwhile.lock().unwrap() = Some(Box::new(|keys| {
                        lock(&keys.state).end("s-1", Duration::ZERO);
                    }));
                    let got = refused(keys, GATEWAY);
                    assert_eq!(got, Refusal::Ended, "{mode:?} {code}");
                    assert!(!keys.static_key_allowed(&got));
                    assert_eq!(keys.refused(GATEWAY).as_deref(), Some(code), "{mode:?}");
                    let kept = mode == KeysMode::IssuedOrStatic && why == Refusal::Revoked;
                    assert_eq!(marks(data.path()).len(), usize::from(kept));
                    let next = keys.start(GATEWAY, "s-2", None).unwrap_err().why;
                    assert_eq!(next, why, "{mode:?}");
                    assert_eq!(stub.count(), 1, "{mode:?} {code}");
                }
            }
        }

        #[test]
        fn a_key_asked_for_before_a_refused_end_lands_after_it_and_leaves_the_revoke() {
            let stub = Stub::answering(vec![
                issued('z', 3000),
                refusal(403, "revoked"),
                issued('a', 3000),
            ]);
            a_revoke_outlives_the_key_asked_for_before_it(
                Box::new(|keys| {
                    keys.start(GATEWAY, "s-0", None).unwrap();
                    keys.end("s-0");
                }),
                &stub,
            );
        }

        #[test]
        fn a_revoke_answered_to_an_ended_session_holds_for_the_next_start_and_a_restart() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                issued('a', 3000),
                refusal(403, "revoked"),
                refusal(503, "unavailable"),
                refusal(503, "unavailable"),
            ]);
            let (keys, _) = opted(&stub, data.path());
            keys.start(GATEWAY, "s-0", None).unwrap();
            keys.end("s-0");
            assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
            let (restarted, _) = opted(&stub, data.path());
            for keys in [keys, restarted] {
                assert_eq!(keys.refused(GATEWAY).as_deref(), Some("revoked"));
                let got = refused(&keys, GATEWAY);
                assert_eq!(got, Refusal::Revoked);
                assert!(!keys.static_key_allowed(&got));
            }
        }

        #[test]
        fn a_revoke_answered_to_an_ended_session_holds_inside_an_earlier_back_off() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                issued('a', 3000),
                refusal(503, "unavailable"),
                refusal(403, "revoked"),
            ]);
            let (keys, _) = opted(&stub, data.path());
            keys.start(GATEWAY, "s-0", None).unwrap();
            assert_eq!(refused(&keys, GATEWAY), Refusal::Unavailable);
            keys.end("s-0");
            assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            assert_eq!(stub.count(), 3);
        }

        #[test]
        fn an_ended_session_answered_otherwise_or_without_the_opt_in_keeps_no_revoke() {
            for mode in MODES {
                for (answer, why, _) in REFUSING {
                    if mode == KeysMode::IssuedOrStatic && why == Refusal::Revoked {
                        continue;
                    }
                    let data = tempfile::tempdir().unwrap();
                    let stub = Stub::answering(vec![issued('a', 3000), answer()]);
                    let (keys, _) = in_mode(&stub, mode, data.path());
                    keys.start(GATEWAY, "s-0", None).unwrap();
                    keys.end("s-0");
                    assert_eq!(keys.refused(GATEWAY), None, "{mode:?} {why:?}");
                    assert_eq!(marks(data.path()).len(), 0, "{mode:?} {why:?}");
                }
            }
        }

        #[test]
        fn a_mark_that_cannot_be_removed_is_logged_and_still_holds_the_revoke() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                refusal(403, "revoked"),
                issued('a', 3000),
                refusal(503, "unavailable"),
                refusal(503, "unavailable"),
            ]);
            let (keys, clock) = opted(&stub, data.path());
            refused(&keys, GATEWAY);
            let mark = marks(data.path()).remove(0);
            std::fs::remove_file(&mark).unwrap();
            std::fs::create_dir(&mark).unwrap();
            clock.advance(BACK_OFF);
            let logged = Logged::default();
            {
                let _capture = logged.capture();
                keys.start(GATEWAY, "s-1", None).unwrap();
            }
            assert!(
                logged.text().contains("was not removed"),
                "{}",
                logged.text()
            );
            assert_eq!(keys.refused(GATEWAY), None);
            let (restarted, _) = opted(&stub, data.path());
            assert_eq!(restarted.refused(GATEWAY).as_deref(), Some("revoked"));
            for keys in [keys, restarted] {
                assert_eq!(refused(&keys, GATEWAY), Refusal::Revoked);
            }
        }

        #[test]
        fn the_static_key_is_in_use_from_the_first_began_to_the_last_ended() {
            let (keys, _) = cache(&Stub::answering(vec![]));
            assert!(!keys.static_key_in_use());
            keys.static_key_began("s-1");
            keys.static_key_began("s-1");
            keys.static_key_began("r-1");
            assert!(keys.static_key_in_use());
            keys.static_key_ended("s-1");
            keys.static_key_ended("never-began");
            assert!(keys.static_key_in_use());
            keys.static_key_ended("r-1");
            assert!(!keys.static_key_in_use());
        }
    }

    mod ended_and_coalesced {
        use std::sync::mpsc;

        use super::*;

        const OTHER: &str = "https://other.example";

        struct Gated {
            stub: Arc<Stub>,
            entered: Mutex<mpsc::Sender<()>>,
            release: Mutex<mpsc::Receiver<()>>,
        }

        impl Transport for Gated {
            fn post(
                &self,
                url: &str,
                headers: &[(&'static str, String)],
                body: &[u8],
            ) -> Result<Answer, Unreached> {
                if url.ends_with(ISSUE_ROUTE) {
                    self.entered.lock().unwrap().send(()).unwrap();
                    self.release.lock().unwrap().recv().unwrap();
                }
                self.stub.post(url, headers, body)
            }
        }

        struct Rig {
            keys: SessionKeys,
            clock: Arc<FakeClock>,
            entered: mpsc::Receiver<()>,
            release: mpsc::Sender<()>,
        }

        fn gated(stub: &Arc<Stub>) -> Rig {
            let (entered_tx, entered) = mpsc::channel();
            let (release, release_rx) = mpsc::channel();
            let transport: Arc<dyn Transport> = Arc::new(Gated {
                stub: stub.clone(),
                entered: Mutex::new(entered_tx),
                release: Mutex::new(release_rx),
            });
            let clock = Arc::new(FakeClock::new());
            let keys = SessionKeys::new(clock.clone(), transport, machine_keys());
            Rig {
                keys,
                clock,
                entered,
                release,
            }
        }

        fn until(what: impl Fn() -> bool) {
            let deadline = std::time::Instant::now() + secs(5);
            while !what() {
                assert!(std::time::Instant::now() < deadline, "waited too long");
                std::thread::yield_now();
            }
        }

        #[test]
        fn a_key_asked_after_end_is_no_valid_key_and_issues_nothing() {
            let stub = Stub::answering(vec![issued('a', 3000), answer(204, Vec::new())]);
            let (keys, _) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.end("s-1");
            assert_eq!(keys.key(GATEWAY, "s-1").unwrap_err(), NoValidKey);
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_start_after_end_is_refused_as_ended_and_issues_nothing() {
            let stub = Stub::answering(vec![]);
            let (keys, _) = cache(&stub);
            keys.end("s-1");
            let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
            assert_eq!(refused.why, Refusal::Ended);
            assert_eq!(refused.to_string(), "the session has ended");
            assert_eq!(stub.count(), 0);
        }

        #[test]
        fn an_issue_in_flight_when_its_session_ends_is_revoked_after_it_lands_and_not_held() {
            let stub = Stub::answering(vec![issued('a', 3000), answer(204, Vec::new())]);
            let rig = gated(&stub);
            std::thread::scope(|scope| {
                let asking = scope.spawn(|| rig.keys.key(GATEWAY, "s-1"));
                rig.entered.recv().unwrap();
                let ending = scope.spawn(|| rig.keys.end("s-1"));
                until(|| lock(&rig.keys.state).ended.contains_key("s-1"));
                std::thread::sleep(Duration::from_millis(200));
                let sent_before_the_issue_landed = stub.count();
                rig.release.send(()).unwrap();
                let asked = asking.join().unwrap();
                ending.join().unwrap();
                assert_eq!(sent_before_the_issue_landed, 0);
                assert_eq!(asked.unwrap_err(), NoValidKey);
            });
            let calls = stub.calls();
            assert_eq!(calls.len(), 2);
            assert!(calls[0].url.ends_with("/v0/foundry/session-keys"));
            assert!(calls[1].url.ends_with("/v0/foundry/session-keys/revoke"));
            assert!(lock(&rig.keys.state).held.is_empty());
        }

        #[test]
        fn end_revokes_a_session_whose_issue_was_rejected_or_never_answered() {
            let stub = Stub::answering(vec![
                issued('a', 100),
                answer(204, Vec::new()),
                Err(Unreached::TimedOut),
                answer(204, Vec::new()),
            ]);
            let (keys, _) = cache(&stub);
            assert!(keys.start(GATEWAY, "s-1", None).is_err());
            keys.end("s-1");
            assert!(keys.start(OTHER, "s-2", None).is_err());
            keys.end("s-2");
            let calls = stub.calls();
            assert_eq!(calls.len(), 4);
            assert_eq!(
                calls[1].url,
                format!("{GATEWAY}/v0/foundry/session-keys/revoke")
            );
            assert_eq!(calls[1].body, br#"{"session":"s-1"}"#);
            assert_eq!(
                calls[3].url,
                format!("{OTHER}/v0/foundry/session-keys/revoke")
            );
            assert_eq!(calls[3].body, br#"{"session":"s-2"}"#);
        }

        #[test]
        fn a_session_refused_without_asking_the_issuer_is_not_revoked() {
            let stub = Stub::answering(vec![refusal(503, "unavailable")]);
            let (keys, _) = cache(&stub);
            assert!(keys.start(GATEWAY, "s-1", None).is_err());
            assert!(keys.start(GATEWAY, "s-2", None).is_err());
            stub.queue(vec![answer(204, Vec::new())]);
            keys.end("s-2");
            assert_eq!(stub.count(), 1);
        }

        #[test]
        fn askers_in_the_renewal_window_share_one_issue_and_answer_the_held_key_meanwhile() {
            let stub = Stub::answering(vec![
                issued('a', 1800),
                issued('b', 1800),
                issued('c', 1800),
            ]);
            let rig = gated(&stub);
            rig.release.send(()).unwrap();
            rig.keys.start(GATEWAY, "s-1", None).unwrap();
            rig.entered.recv().unwrap();
            rig.clock.advance(secs(1000));
            std::thread::scope(|scope| {
                let renewing = scope.spawn(|| rig.keys.key(GATEWAY, "s-1"));
                rig.entered.recv().unwrap();
                let meanwhile = scope.spawn(|| rig.keys.key(GATEWAY, "s-1"));
                let second = rig.entered.recv_timeout(Duration::from_millis(300));
                rig.release.send(()).unwrap();
                rig.release.send(()).unwrap();
                assert!(second.is_err(), "a second issue was sent");
                assert_eq!(meanwhile.join().unwrap().unwrap().expose(), fsk('a'));
                assert_eq!(renewing.join().unwrap().unwrap().expose(), fsk('b'));
            });
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn an_asker_with_no_valid_key_waits_for_the_issue_in_flight() {
            let stub = Stub::answering(vec![issued('a', 3000), issued('b', 3000)]);
            let rig = gated(&stub);
            std::thread::scope(|scope| {
                let first = scope.spawn(|| rig.keys.key(GATEWAY, "adopted"));
                rig.entered.recv().unwrap();
                let waiting = scope.spawn(|| rig.keys.key(GATEWAY, "adopted"));
                let second = rig.entered.recv_timeout(Duration::from_millis(300));
                rig.release.send(()).unwrap();
                rig.release.send(()).unwrap();
                assert!(second.is_err(), "a second issue was sent");
                assert_eq!(first.join().unwrap().unwrap().expose(), fsk('a'));
                assert_eq!(waiting.join().unwrap().unwrap().expose(), fsk('a'));
            });
            assert_eq!(stub.count(), 1);
        }

        #[test]
        fn a_key_held_from_another_gateway_is_not_answered_and_both_are_revoked_at_end() {
            let stub = Stub::answering(vec![
                issued('a', 3000),
                issued('b', 3000),
                answer(204, Vec::new()),
                answer(204, Vec::new()),
            ]);
            let (keys, _) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            assert_eq!(keys.key(OTHER, "s-1").unwrap().expose(), fsk('b'));
            assert_eq!(
                stub.calls()[1].url,
                format!("{OTHER}/v0/foundry/session-keys")
            );
            keys.end("s-1");
            let mut revoked: Vec<String> =
                stub.calls()[2..].iter().map(|c| c.url.clone()).collect();
            revoked.sort();
            assert_eq!(
                revoked,
                vec![
                    format!("{GATEWAY}/v0/foundry/session-keys/revoke"),
                    format!("{OTHER}/v0/foundry/session-keys/revoke"),
                ]
            );
        }

        fn renewal_ended_midway(
            renewal: Result<Answer, Unreached>,
        ) -> Result<IssuedKey, NoValidKey> {
            let stub = Stub::answering(vec![issued('a', 1800), renewal, answer(204, Vec::new())]);
            let rig = gated(&stub);
            rig.release.send(()).unwrap();
            rig.keys.start(GATEWAY, "s-1", None).unwrap();
            rig.entered.recv().unwrap();
            rig.clock.advance(secs(1000));
            let asked = std::thread::scope(|scope| {
                let asking = scope.spawn(|| rig.keys.key(GATEWAY, "s-1"));
                rig.entered.recv().unwrap();
                let ending = scope.spawn(|| rig.keys.end("s-1"));
                until(|| lock(&rig.keys.state).ended.len() == 1);
                rig.release.send(()).unwrap();
                let asked = asking.join().unwrap();
                ending.join().unwrap();
                asked
            });
            assert_eq!(stub.count(), 3);
            assert!(lock(&rig.keys.state).held.is_empty());
            asked
        }

        #[test]
        fn a_renewal_that_lands_after_end_answers_no_valid_key_not_the_held_key() {
            let asked = renewal_ended_midway(issued('b', 1800));
            assert_eq!(asked.unwrap_err(), NoValidKey);
        }

        #[test]
        fn a_renewal_refused_after_end_answers_no_valid_key_not_the_held_key() {
            let asked = renewal_ended_midway(refusal(503, "unavailable"));
            assert_eq!(asked.unwrap_err(), NoValidKey);
        }

        #[test]
        fn a_start_while_an_issue_is_in_flight_sends_its_own_only_after_that_one_lands() {
            let stub = Stub::answering(vec![
                issued('a', 3000),
                issued('b', 3000),
                answer(204, Vec::new()),
            ]);
            let rig = gated(&stub);
            std::thread::scope(|scope| {
                let asking = scope.spawn(|| rig.keys.key(GATEWAY, "s-1"));
                rig.entered.recv().unwrap();
                let starting = scope.spawn(|| rig.keys.start(GATEWAY, "s-1", None));
                let sent_early = rig.entered.recv_timeout(Duration::from_millis(300)).is_ok();
                rig.release.send(()).unwrap();
                if !sent_early {
                    rig.entered.recv().unwrap();
                }
                let ending = scope.spawn(|| rig.keys.end("s-1"));
                until(|| lock(&rig.keys.state).ended.len() == 1);
                std::thread::sleep(Duration::from_millis(200));
                let sent_before_the_start_landed = stub.count();
                rig.release.send(()).unwrap();
                let asked = asking.join().unwrap();
                let started = starting.join().unwrap();
                ending.join().unwrap();
                assert!(
                    !sent_early,
                    "the start sent its issue while another was in flight"
                );
                assert_eq!(sent_before_the_start_landed, 1);
                assert_eq!(asked.unwrap().expose(), fsk('a'));
                assert_eq!(started.unwrap_err().why, Refusal::Ended);
            });
            let calls = stub.calls();
            assert_eq!(calls.len(), 3);
            assert!(calls[1].url.ends_with("/v0/foundry/session-keys"));
            assert!(calls[2].url.ends_with("/v0/foundry/session-keys/revoke"));
            assert!(lock(&rig.keys.state).held.is_empty());
        }

        #[test]
        fn an_ended_session_is_forgotten_an_hour_after_it_ended() {
            let stub = Stub::answering(vec![]);
            let (keys, clock) = cache(&stub);
            keys.end("s-1");
            clock.advance(secs(3599));
            keys.end("s-2");
            assert_eq!(lock(&keys.state).ended.len(), 2);
            assert_eq!(keys.key(GATEWAY, "s-1").unwrap_err(), NoValidKey);
            assert_eq!(stub.count(), 0);
            clock.advance(secs(1));
            keys.end("s-3");
            assert_eq!(lock(&keys.state).ended.len(), 2);
            stub.queue(vec![issued('a', 3000)]);
            assert_eq!(keys.key(GATEWAY, "s-1").unwrap().expose(), fsk('a'));
        }

        #[test]
        fn every_key_well_formed_accepts_is_hidden_whole_by_redact() {
            use crate::secrets::{ISSUED_KEY_PREFIX, ISSUED_KEY_TAIL_AT_LEAST, redact};
            let alphabet: Vec<char> = (b'A'..=b'Z')
                .chain(b'a'..=b'z')
                .chain(b'0'..=b'9')
                .chain(*b"-_")
                .map(char::from)
                .collect();
            for start in 0..alphabet.len() {
                for extra in [0, 1, 20] {
                    let tail: String = alphabet
                        .iter()
                        .cycle()
                        .skip(start)
                        .take(ISSUED_KEY_TAIL_AT_LEAST + extra)
                        .collect();
                    let key = format!("{ISSUED_KEY_PREFIX}{tail}");
                    assert!(well_formed(&key), "{key}");
                    assert_eq!(redact(&format!("({key})")), "(***)", "{key}");
                    let short = &key[..key.len() - extra - 1];
                    assert!(!well_formed(short), "{short}");
                    assert_eq!(redact(short), short);
                }
            }
            for odd in ['.', '+', '/', '=', ' '] {
                let key = format!(
                    "{ISSUED_KEY_PREFIX}{}{odd}",
                    "a".repeat(ISSUED_KEY_TAIL_AT_LEAST)
                );
                assert!(!well_formed(&key), "{key}");
            }
        }
    }

    mod pool_epoch {
        use super::*;

        const OTHER: &str = "https://other.example";

        fn at_epoch(c: char, epoch: u64) -> Result<Answer, Unreached> {
            answer(200, issued_body(&fsk(c), 3600, epoch))
        }

        fn key(keys: &SessionKeys, gateway: &str, session: &str) -> String {
            keys.key(gateway, session).unwrap().expose().to_owned()
        }

        #[test]
        fn a_reading_with_a_higher_epoch_drops_every_key_of_that_gateway_and_no_other() {
            let stub = Stub::answering(vec![
                at_epoch('a', 1),
                at_epoch('b', 1),
                at_epoch('c', 1),
                at_epoch('d', 2),
                at_epoch('e', 2),
            ]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.start(GATEWAY, "s-2", None).unwrap();
            keys.start(OTHER, "s-3", None).unwrap();
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            assert_eq!(key(&keys, OTHER, "s-3"), fsk('c'));
            assert_eq!(stub.count(), 3);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('d'));
            assert_eq!(key(&keys, GATEWAY, "s-2"), fsk('e'));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('d'));
            assert_eq!(stub.count(), 5);
        }

        #[test]
        fn a_key_a_higher_epoch_dropped_is_not_answered_when_the_issue_after_it_fails() {
            let stub = Stub::answering(vec![at_epoch('a', 1), refusal(503, "unavailable")]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            assert!(keys.key(GATEWAY, "s-1").is_err());
            assert!(keys.key(GATEWAY, "s-1").is_err());
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_reading_with_the_same_or_a_lower_epoch_drops_nothing() {
            let stub = Stub::answering(vec![at_epoch('a', 2)]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            for epoch in [2, 1] {
                keys.pool_read(GATEWAY, epoch, clock.now() + FRESH_FOR);
                assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            }
            assert_eq!(stub.count(), 1);
        }

        #[test]
        fn a_gateway_that_starts_its_epochs_again_has_its_new_keys_held() {
            let stub = Stub::answering(vec![at_epoch('a', 7), at_epoch('b', 0)]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.pool_read(GATEWAY, 7, clock.now() + FRESH_FOR);
            keys.pool_read(GATEWAY, 0, clock.now() + FRESH_FOR);
            keys.start(GATEWAY, "s-2", None).unwrap();
            assert_eq!(key(&keys, GATEWAY, "s-2"), fsk('b'));
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_slash_at_the_end_of_the_url_names_the_same_gateway() {
            let slashed = format!("{GATEWAY}/");
            let stub = Stub::answering(vec![at_epoch('a', 1), at_epoch('b', 2)]);
            let (keys, clock) = cache(&stub);
            keys.start(&slashed, "s-1", None).unwrap();
            keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
            clock.advance(secs(600));
            keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
            assert_eq!(key(&keys, &slashed, "s-1"), fsk('a'));
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            assert_eq!(key(&keys, &slashed, "s-1"), fsk('b'));
        }

        #[test]
        fn an_issue_answer_with_a_higher_epoch_drops_the_older_keys_of_its_gateway() {
            let stub = Stub::answering(vec![
                at_epoch('a', 1),
                at_epoch('b', 1),
                at_epoch('c', 2),
                at_epoch('d', 2),
            ]);
            let (keys, _) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.start(OTHER, "s-2", None).unwrap();
            keys.start(GATEWAY, "s-3", None).unwrap();
            assert_eq!(key(&keys, OTHER, "s-2"), fsk('b'));
            assert_eq!(key(&keys, GATEWAY, "s-3"), fsk('c'));
            assert_eq!(stub.count(), 3);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('d'));
            assert_eq!(stub.count(), 4);
        }

        #[test]
        fn an_issue_answer_with_the_same_epoch_drops_no_other_sessions_key() {
            let stub = Stub::answering(vec![at_epoch('a', 2), at_epoch('b', 2)]);
            let (keys, _) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.start(GATEWAY, "s-2", None).unwrap();
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            assert_eq!(key(&keys, GATEWAY, "s-2"), fsk('b'));
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_key_issued_below_the_known_epoch_is_asked_for_once_more_and_never_held() {
            let stub = Stub::answering(vec![
                at_epoch('a', 1),
                at_epoch('b', 2),
                at_epoch('c', 1),
                at_epoch('d', 1),
                at_epoch('e', 2),
            ]);
            let (keys, clock) = cache(&stub);
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            assert_eq!(keys.start(GATEWAY, "s-1", None).unwrap().expose(), fsk('b'));
            assert_eq!(stub.count(), 2);
            assert!(keys.key(GATEWAY, "s-2").is_err());
            assert_eq!(stub.count(), 4);
            clock.advance(secs(29));
            assert!(keys.key(GATEWAY, "s-2").is_err());
            assert!(keys.start(GATEWAY, "s-3", None).is_err());
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
            assert_eq!(stub.count(), 4);
            clock.advance(secs(1));
            assert_eq!(key(&keys, GATEWAY, "s-2"), fsk('e'));
            assert_eq!(key(&keys, GATEWAY, "s-2"), fsk('e'));
            assert_eq!(stub.count(), 5);
        }

        #[test]
        fn a_start_answered_twice_below_the_known_epoch_is_refused_and_says_why() {
            let stub = Stub::answering(vec![at_epoch('a', 1), at_epoch('b', 1)]);
            let (keys, clock) = cache(&stub);
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
            assert_eq!(
                refused.to_string(),
                "the issuer answered a key from before the last revoke"
            );
            assert!(!refused.to_string().contains(&fsk('b')));
            assert_eq!(stub.count(), 2);
            let again = keys.start(GATEWAY, "s-1", None).unwrap_err();
            assert_eq!(again.why, refused.why);
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_second_issue_call_that_fails_is_refused_and_backs_off() {
            let stub = Stub::answering(vec![at_epoch('a', 1), refusal(503, "unavailable")]);
            let (keys, clock) = cache(&stub);
            keys.pool_read(GATEWAY, 2, clock.now() + FRESH_FOR);
            let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
            assert_eq!(refused.why, Refusal::Unavailable);
            assert_eq!(stub.count(), 2);
            assert!(keys.key(GATEWAY, "s-1").is_err());
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_back_off_holds_and_ends_for_the_gateway_with_or_without_its_slash() {
            let slashed = format!("{GATEWAY}/");
            for (first, second) in [(GATEWAY, slashed.as_str()), (slashed.as_str(), GATEWAY)] {
                let stub = Stub::answering(vec![after(429, "rate-limited", Some(60))]);
                let (keys, clock) = cache(&stub);
                keys.start(first, "s-1", None).unwrap_err();
                let refused = keys.start(second, "s-2", None).unwrap_err();
                assert_eq!(refused.why, Refusal::RateLimited);
                assert_eq!(stub.count(), 1);
                clock.advance(secs(60));
                stub.queue(vec![issued('a', 3000)]);
                keys.start(second, "s-2", None).unwrap();
                assert_eq!(stub.count(), 2);
            }
        }

        #[test]
        fn with_no_reading_a_key_is_renewed_more_than_five_minutes_after_its_issue() {
            let stub = Stub::answering(vec![at_epoch('a', 1), at_epoch('b', 1)]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            clock.advance(secs(300));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            assert_eq!(stub.count(), 1);
            clock.advance(secs(1));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
            clock.advance(secs(300));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_reading_keeps_a_key_until_it_is_stale() {
            let stub = Stub::answering(vec![at_epoch('a', 1), at_epoch('b', 1)]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            clock.advance(secs(1200));
            keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
            clock.advance(FRESH_FOR);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            assert_eq!(stub.count(), 1);
            clock.advance(secs(1));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
        }

        #[test]
        fn a_reading_the_gateway_did_not_answer_stops_keeping_a_key_at_once() {
            let stub = Stub::answering(vec![at_epoch('a', 1), at_epoch('b', 1)]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            clock.advance(secs(301));
            keys.pool_read(GATEWAY, 1, clock.now() + FRESH_FOR);
            keys.pool_unanswered(OTHER);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            keys.pool_unanswered(GATEWAY);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_reading_of_another_gateway_drops_no_key_and_counts_as_no_reading() {
            let stub = Stub::answering(vec![at_epoch('a', 1), at_epoch('b', 1)]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            keys.pool_read(OTHER, 9, clock.now() + FRESH_FOR);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            clock.advance(secs(301));
            keys.pool_read(OTHER, 9, clock.now() + FRESH_FOR);
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
            assert_eq!(stub.count(), 2);
        }

        #[test]
        fn a_five_minute_renewal_that_fails_answers_the_held_key_and_backs_off() {
            let stub = Stub::answering(vec![at_epoch('a', 1), refusal(503, "unavailable")]);
            let (keys, clock) = cache(&stub);
            keys.start(GATEWAY, "s-1", None).unwrap();
            clock.advance(secs(301));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            clock.advance(secs(29));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('a'));
            assert_eq!(stub.count(), 2);
            stub.queue(vec![at_epoch('b', 1)]);
            clock.advance(secs(1));
            assert_eq!(key(&keys, GATEWAY, "s-1"), fsk('b'));
        }

        struct Raises {
            stub: Arc<Stub>,
            keys: Mutex<Option<std::sync::Weak<SessionKeys>>>,
        }

        impl Transport for Raises {
            fn post(
                &self,
                url: &str,
                headers: &[(&'static str, String)],
                body: &[u8],
            ) -> Result<Answer, Unreached> {
                let answer = self.stub.post(url, headers, body);
                if let Some(keys) = self.keys.lock().unwrap().take() {
                    keys.upgrade()
                        .unwrap()
                        .pool_read(GATEWAY, 2, secs(1000) + FRESH_FOR);
                }
                answer
            }
        }

        fn raised_midway(during: Result<Answer, Unreached>) -> Result<IssuedKey, NoValidKey> {
            let stub = Stub::answering(vec![issued('a', 1800), during, at_epoch('c', 2)]);
            let clock = Arc::new(FakeClock::new());
            let transport = Arc::new(Raises {
                stub: stub.clone(),
                keys: Mutex::new(None),
            });
            let keys = Arc::new(SessionKeys::new(
                clock.clone(),
                transport.clone(),
                machine_keys(),
            ));
            keys.start(GATEWAY, "s-1", None).unwrap();
            clock.advance(secs(1000));
            *transport.keys.lock().unwrap() = Some(Arc::downgrade(&keys));
            keys.key(GATEWAY, "s-1")
        }

        #[test]
        fn a_key_dropped_while_its_renewal_fails_is_not_answered() {
            assert!(raised_midway(refusal(503, "unavailable")).is_err());
        }

        #[test]
        fn an_epoch_raised_while_an_issue_is_in_flight_asks_again_and_answers_the_new_key() {
            let key = raised_midway(at_epoch('b', 1)).unwrap();
            assert_eq!(key.expose(), fsk('c'));
        }
    }

    fn serve_once(reply: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(secs(5))).unwrap();
            let mut seen = Vec::new();
            let mut buf = [0_u8; 1024];
            while !String::from_utf8_lossy(&seen).contains("\r\n\r\n{") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => seen.extend_from_slice(&buf[..n]),
                }
            }
            stream.write_all(reply.as_bytes()).unwrap();
            String::from_utf8_lossy(&seen).into_owned()
        });
        (url, handle)
    }

    #[test]
    fn the_http_transport_sends_the_headers_and_reads_status_retry_after_and_body() {
        let (url, handle) = serve_once(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 9\r\nConnection: close\r\n\r\n{\"a\":\"b\"}",
        );
        let got = Http
            .post(
                &format!("{url}/v0/foundry/session-keys"),
                &[
                    ("Foundry-Machine", "m-1".to_owned()),
                    ("Foundry-Nonce", "n-1".to_owned()),
                ],
                b"{\"session\":\"s\"}",
            )
            .unwrap();
        assert_eq!(got.status, 429);
        assert_eq!(got.retry_after, Some(secs(60)));
        assert_eq!(got.body, b"{\"a\":\"b\"}");
        let request = handle.join().unwrap().to_ascii_lowercase();
        assert!(
            request.starts_with("post /v0/foundry/session-keys http/1.1"),
            "{request}"
        );
        assert!(request.contains("foundry-machine: m-1"));
        assert!(request.contains("foundry-nonce: n-1"));
        assert!(request.contains("content-type: application/json"));
    }

    #[test]
    fn the_http_transport_reads_a_retry_after_that_is_not_seconds_as_none() {
        let (url, handle) = serve_once(
            "HTTP/1.1 503 Service Unavailable\r\nRetry-After: Wed, 21 Oct 2026 07:28:00 GMT\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        let got = Http.post(&format!("{url}/x"), &[], b"{}").unwrap();
        assert_eq!(got.status, 503);
        assert_eq!(got.retry_after, None);
        handle.join().unwrap();
    }

    #[test]
    fn the_http_transport_reports_a_refused_connection_as_failed() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let got = Http.post(&format!("http://127.0.0.1:{port}/x"), &[], b"{}");
        assert!(matches!(got, Err(Unreached::Failed)));
    }

    #[test]
    fn the_http_transport_gives_up_after_five_seconds_with_no_answer_as_timed_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let (done, finished) = std::sync::mpsc::channel::<()>();
        let silent = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0_u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = finished.recv();
        });
        let began = std::time::Instant::now();
        let got = Http.post(&url, &[], b"{}");
        let waited = began.elapsed();
        done.send(()).unwrap();
        silent.join().unwrap();
        assert!(matches!(got, Err(Unreached::TimedOut)), "{:?}", got.err());
        assert!(waited >= Duration::from_millis(4500), "{waited:?}");
        assert!(waited < secs(10), "{waited:?}");
    }

    mod a_key_the_issuer_may_hold {
        use super::*;

        fn revoked_once(stub: &Stub, session: &str) {
            let calls = stub.calls();
            let revokes: Vec<_> = calls
                .iter()
                .filter(|call| call.url.ends_with("/v0/foundry/session-keys/revoke"))
                .collect();
            assert_eq!(revokes.len(), 1);
            assert_eq!(
                revokes[0].url,
                format!("{GATEWAY}/v0/foundry/session-keys/revoke")
            );
            assert_eq!(
                revokes[0].body,
                format!(r#"{{"session":"{session}"}}"#).as_bytes()
            );
        }

        #[test]
        fn a_tracked_session_is_revoked_once_at_its_end_with_no_issue() {
            let stub = Stub::answering(vec![answer(204, Vec::new())]);
            let (keys, _) = cache(&stub);
            keys.track(GATEWAY, "s-1");
            keys.track(GATEWAY, "s-1");
            assert_eq!(stub.count(), 0);
            keys.end("s-1");
            assert_eq!(stub.count(), 1);
            revoked_once(&stub, "s-1");
            keys.end("s-1");
            assert_eq!(stub.count(), 1);
        }

        #[test]
        fn the_static_key_begun_for_an_ended_round_is_not_counted_in_use() {
            let stub = Stub::answering(vec![]);
            let (keys, _) = cache(&stub);
            keys.end("r-1");
            keys.static_key_ended("r-1");
            keys.static_key_began("r-1");
            assert!(!keys.static_key_in_use());
            keys.static_key_began("r-2");
            assert!(keys.static_key_in_use());
        }

        #[test]
        fn a_session_tracked_after_its_end_is_not_revoked_again() {
            let stub = Stub::answering(vec![]);
            let (keys, _) = cache(&stub);
            keys.end("s-1");
            keys.track(GATEWAY, "s-1");
            keys.end("s-1");
            assert_eq!(stub.count(), 0);
        }

        #[test]
        fn a_start_with_no_usable_answer_is_revoked_once_when_it_fails() {
            for (answered, why) in [
                (Err(Unreached::TimedOut), Refusal::TimedOut),
                (Err(Unreached::Failed), Refusal::Failed { status: None }),
                (refusal(500, "boom"), Refusal::Failed { status: Some(500) }),
                (
                    answer(200, b"{}".to_vec()),
                    Refusal::Failed { status: Some(200) },
                ),
            ] {
                let stub = Stub::answering(vec![answered, answer(204, Vec::new())]);
                let (keys, _) = cache(&stub);
                let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
                assert_eq!(refused.why, why);
                keys.start_failed("s-1", &refused);
                assert_eq!(stub.count(), 2, "{why:?}");
                revoked_once(&stub, "s-1");
                keys.end("s-1");
                assert_eq!(stub.count(), 2, "{why:?}");
                assert_eq!(keys.key(GATEWAY, "s-1").unwrap_err(), NoValidKey);
            }
        }

        #[test]
        fn a_start_that_failed_and_went_on_with_the_static_key_is_counted_in_use() {
            for (answered, why) in [
                (Err(Unreached::TimedOut), Refusal::TimedOut),
                (Err(Unreached::Failed), Refusal::Failed { status: None }),
            ] {
                let stub = Stub::answering(vec![answered, answer(204, Vec::new())]);
                let (keys, _) = cache(&stub);
                let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
                assert_eq!(refused.why, why);
                keys.start_failed("s-1", &refused);
                revoked_once(&stub, "s-1");

                keys.static_key_began("s-1");
                assert!(keys.static_key_in_use(), "{why:?}");

                keys.static_key_ended("s-1");
                assert!(!keys.static_key_in_use(), "{why:?}");
                keys.end("s-1");
                assert_eq!(stub.count(), 2, "{why:?}");
            }
        }

        #[test]
        fn a_start_with_no_usable_answer_while_a_revoke_stands_is_still_revoked_once() {
            let data = tempfile::tempdir().unwrap();
            let stub = Stub::answering(vec![
                refusal(403, "revoked"),
                Err(Unreached::TimedOut),
                answer(204, Vec::new()),
            ]);
            let (keys, clock) = cache(&stub);
            let keys = keys.with_mode(KeysMode::IssuedOrStatic, data.path());
            let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
            keys.start_failed("s-1", &refused);
            assert_eq!(stub.count(), 1);
            clock.advance(BACK_OFF);

            let refused = keys.start(GATEWAY, "s-2", None).unwrap_err();
            assert_eq!(refused.why, Refusal::Revoked);
            keys.start_failed("s-2", &refused);

            assert_eq!(stub.count(), 3);
            revoked_once(&stub, "s-2");
        }

        #[test]
        fn a_start_the_issuer_refused_outright_sends_no_revoke_then_or_at_its_end() {
            for (answered, why) in [
                (refusal(503, "unavailable"), Refusal::Unavailable),
                (refusal(403, "not-enrolled"), Refusal::NotEnrolled),
                (refusal(403, "revoked"), Refusal::Revoked),
                (refusal(429, "slow-down"), Refusal::RateLimited),
                (refusal(401, "bad-signature"), Refusal::BadSignature),
            ] {
                let stub = Stub::answering(vec![answered]);
                let (keys, _) = cache(&stub);
                let refused = keys.start(GATEWAY, "s-1", None).unwrap_err();
                assert_eq!(refused.why, why);
                keys.start_failed("s-1", &refused);
                keys.end("s-1");
                assert_eq!(stub.count(), 1, "{why:?}");
            }
        }
    }
}

#[cfg(test)]
mod issued_keys_hidden_by_form {
    use crate::secrets::{Hider, MemorySecrets, Secrets, hide_known, redact};

    fn key(shape: &str, length: usize) -> String {
        let tail: String = shape.chars().cycle().take(length).collect();
        format!("fsk_{tail}")
    }

    fn letters_only() -> String {
        key("abcDEF_-ghiJKL", 43)
    }

    fn mixed() -> String {
        key("aB3_-xY9Qz", 43)
    }

    #[test]
    fn redact_hides_a_key_with_no_digits() {
        let held = letters_only();
        let shown = redact(&format!("the key is {held} ok"));
        assert!(!shown.contains(&held[4..]), "{shown}");
        assert_eq!(shown, "the key is *** ok");
    }

    #[test]
    fn redact_hides_a_mixed_key() {
        let held = mixed();
        assert_eq!(redact(&held), "***");
        assert_eq!(redact(&format!("[{held}]")), "[***]");
    }

    #[test]
    fn redact_hides_the_whole_run_of_a_longer_key() {
        let held = key("abcDEF_-ghiJKL", 60);
        assert_eq!(redact(&held), "***");
        assert_eq!(redact(&format!("{held} after")), "*** after");
    }

    #[test]
    fn redact_hides_a_key_next_to_punctuation() {
        let held = letters_only();
        assert_eq!(redact(&format!("key={held},")), "key=***,");
        assert_eq!(redact(&format!("(\"{held}\")")), "(\"***\")");
        assert_eq!(redact(&format!("{held}.")), "***.");
    }

    #[test]
    fn redact_hides_two_keys_in_one_text() {
        let (one, two) = (letters_only(), mixed());
        assert_eq!(redact(&format!("{one} and {two}")), "*** and ***");
    }

    #[test]
    fn redact_leaves_a_key_one_character_short() {
        let short = key("abcDEF_-ghiJKL", 42);
        assert_eq!(redact(&short), short);
    }

    #[test]
    fn redact_leaves_other_text_with_the_prefix_alone() {
        assert_eq!(redact("fsk_"), "fsk_");
        assert_eq!(redact("fsk_ and fsk_a"), "fsk_ and fsk_a");
        assert_eq!(redact("xfsk"), "xfsk");
    }

    #[test]
    fn redact_still_hides_a_url_password_beside_a_key() {
        let held = letters_only();
        let shown = redact(&format!("https://bot:pw@host/x {held}"));
        assert_eq!(shown, "https://***@host/x ***");
    }

    #[test]
    fn a_hider_with_no_values_hides_a_key() {
        let hider = Hider::from_values(&[]);
        let held = mixed();
        assert_eq!(hider.hide(&format!("a {held} b")), "a *** b");
        let held = letters_only();
        assert_eq!(hider.hide(&format!("a {held} b")), "a *** b");
        let long = format!("{} {held} {}", "word ".repeat(4000), "tail ".repeat(4000));
        assert!(!hider.hide(&long).contains(&held[4..]));
    }

    #[test]
    fn a_hider_with_values_hides_a_key_it_does_not_hold() {
        let held = letters_only();
        let hider = Hider::from_values(&["sk-something-else".to_owned()]);
        let long = format!("{} {held} {}", "word ".repeat(4000), "tail ".repeat(4000));
        assert!(!hider.hide(&long).contains(&held[4..]));
        assert!(!hider.hide(&format!("x {held}")).contains(&held[4..]));
    }

    #[test]
    fn hide_known_hides_a_key_the_store_does_not_hold() {
        let store = MemorySecrets::default();
        store.set("gateway", "sk-gateway-key").unwrap();
        for held in [letters_only(), mixed()] {
            let shown = hide_known(&format!("failed with {held} here"), &store);
            assert!(!shown.contains(&held[4..]), "{shown}");
            assert_eq!(shown, "failed with *** here");
        }
        let empty = MemorySecrets::default();
        assert_eq!(hide_known(&letters_only(), &empty), "***");
    }
}
