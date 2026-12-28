//! Secrets in a 0600 file, on every OS.
//!
//! [`Secrets`] is the one interface and [`FileSecrets`] backs it: [`for_this_machine`] gives
//! the file `secrets.json` in the data directory. Earlier releases kept a Mac's secrets in the
//! login keychain. The first open on such a Mac with no update on trial copies them into the
//! file; none is made while an update is on trial, so an automatic rollback never runs an older
//! release on a keychain the file has moved on from. The keychain items are
//! never deleted, so a release that reads only the keychain still finds them. A secret's value
//! never reaches an error message: errors name the secret or the file, never what it holds.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
#[cfg(any(target_os = "macos", test))]
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use foundry_proto::factory::HostKind;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};

use crate::file_stamp::FileStamp;
use crate::lock::lock;

/// How long a set or an update waits on the secrets lock with no other change getting through
/// before it gives up with [`SecretsError::Locked`]. A waiter behind holders that keep finishing
/// waits on; one behind a holder that is stuck gives up.
pub const LOCK_WAIT: Duration = Duration::from_secs(5);

/// `text` with the user and password of every URL in it hidden: `https://user:token@host`
/// becomes `https://***@host`. A git address with no scheme, `git@host:repo`, holds no secret
/// and is left as it is.
///
/// The authority runs from `://` to the first `/`, `?`, `#` or whitespace, or to the next `://`,
/// and everything before its last `@` is hidden, quotes included, since a password can hold a
/// quote. A URL quoted in text keeps its quotes when a path or a space follows its host. Text
/// after a closing quote is hidden too when an `@` follows it before any of those.
pub fn redact(text: &str) -> String {
    let text = &issued_keys_hidden(text);
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        out.push_str(before);
        // Never past the next `://`, so the loop still reads the URL that follows.
        let authority = after
            .find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace())
            .unwrap_or(after.len())
            .min(after.find("://").unwrap_or(after.len()));
        match after[..authority].rfind('@') {
            Some(user_end) => {
                out.push_str("***");
                out.push_str(&after[user_end..authority]);
            }
            None => out.push_str(&after[..authority]),
        }
        rest = &after[authority..];
    }
    out.push_str(rest);
    out
}

pub(crate) const ISSUED_KEY_PREFIX: &str = "fsk_";
pub(crate) const ISSUED_KEY_TAIL_AT_LEAST: usize = 43;

pub(crate) fn in_issued_key(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn issued_keys_hidden(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(ISSUED_KEY_PREFIX) {
        let (before, after) = rest.split_at(at + ISSUED_KEY_PREFIX.len());
        let run = after.bytes().take_while(|b| in_issued_key(*b)).count();
        if run >= ISSUED_KEY_TAIL_AT_LEAST {
            out.push_str(&before[..at]);
            out.push_str("***");
            rest = &after[run..];
        } else {
            out.push_str(before);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Named secrets, such as the gateway key or this machine's key.
pub trait Secrets: Send + Sync {
    /// The secret called `name`, or `None` when none is set.
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError>;
    /// Sets the secret called `name`, replacing any value it had.
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError>;
    /// Changes the secret called `name` in one step: `edit` is given its value now and returns
    /// the value to set, or `None` to leave the store as it is. No other change to the store,
    /// from this process or another, lands between the read and the write.
    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError>;
    fn remove(&self, _name: &str) -> Result<Option<String>, SecretsError> {
        Err(SecretsError::CannotRemove)
    }
    /// The names of the secrets held, sorted, and never a value. The default, for a store that
    /// cannot list its names, gives [`SecretsError::CannotList`]; a store that can list but
    /// fails to read gives its read error. Neither is ever taken for an empty store: the held
    /// record then writes nothing.
    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Err(SecretsError::CannotList)
    }
    /// Every secret held, names and values, read in one go, so all of them come from one
    /// state of the store. [`hide_known`] reads this once per call. The default, for a store
    /// that cannot list its names, gives [`SecretsError::CannotList`], and an error is never
    /// taken for an empty store: [`hide_known`] then fails closed.
    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        Err(SecretsError::CannotList)
    }
    /// The values [`hide_known`] hides, none of them empty, from one read of the store. The
    /// default is the gateway keys, the Vims token, every `github:*` token and every
    /// `github-app:*` App the store holds now, an App's private key in each form
    /// [`app_key_values`] gives. [`Kept`] adds the values it saw replaced, in the same forms, and
    /// the values live sessions were given.
    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        known_values(self)
    }
    fn hider(&self) -> Result<Arc<Hider>, SecretsError> {
        Ok(Arc::new(Hider::from_values(&self.hidden()?)))
    }
    /// Notes that the session `holder` was given `values`, which stay hidden until
    /// [`release`](Secrets::release), whether or not the store still holds them. The default
    /// keeps nothing.
    fn hold(&self, _holder: &str, _values: Vec<String>) {}
    /// Lets go of what [`hold`](Secrets::hold) noted for `holder`. The default does nothing.
    fn release(&self, _holder: &str) {}
    fn last_gateway_url(&self) -> Option<Option<String>> {
        None
    }
}

/// What [`Secrets::update`] does to a secret: given its value now, the value to set, or `None`
/// to set nothing.
pub type Edit<'a> = Box<dyn FnOnce(Option<String>) -> Option<String> + 'a>;

#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    #[error(
        "the secrets file {} can be read or written by others (mode {mode:o}); make it 0600",
        path.display()
    )]
    TooOpen { path: PathBuf, mode: u32 },
    #[error("the secrets file {} does not hold secrets in the expected form", path.display())]
    Unreadable { path: PathBuf },
    #[error("the secrets file {}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(
        "no change has got through the secrets lock {} for {} s; another process may be stuck \
         holding it; try again",
        path.display(),
        LOCK_WAIT.as_secs()
    )]
    Locked { path: PathBuf },
    #[error(
        "the secrets are still in the login keychain, and they are not copied while an update is \
         on trial; once that update has rolled back, install this version by hand and answer the \
         keychain prompts (docs/install.md)"
    )]
    NotMoved,
    #[error("this secret store cannot list its names")]
    CannotList,
    #[error("this secret store cannot remove a secret")]
    CannotRemove,
    // The owner is a login, never a value; what is held is never quoted.
    #[error(
        "the GitHub App held as {GITHUB_APP_PREFIX}{owner} is not an App ID line followed by its \
         private key; set it again with `foundryd secret set {GITHUB_APP_PREFIX}{owner}`"
    )]
    AppUnreadable { owner: String },
    #[error("the keychain could not {action} the secret {name}: {reason}")]
    Keychain {
        action: &'static str,
        name: String,
        reason: String,
    },
}

/// The secret the model gateway's key is held under: sessions send it as
/// `ANTHROPIC_AUTH_TOKEN`.
pub const GATEWAY: &str = "gateway";

/// The secret the gateway's management key is held under.
pub const GATEWAY_MANAGEMENT: &str = "gateway-management";

pub const GATEWAY_URL: &str = "gateway-url";
pub const NOTIFY_WEBHOOK: &str = "notify-webhook";

pub(crate) const KEYS_SECRET: &str = "machine-keys";

pub(crate) const IDENTITY_SECRET: &str = "machine";

/// The secret the machine's Vims access token is held under. The factory passes it to `vims`
/// in the child's environment only (`factory::vims`).
pub const VIMS: &str = "vims";

/// The host a secret called `name` is the access token of: `vims` is Vims's. The one place a
/// host's token is named by its kind; the protocol it needs is [`HostKind::since`].
pub fn host_token(name: &str) -> Option<HostKind> {
    (name == VIMS).then_some(HostKind::Vims)
}

fn clearable(name: &str) -> bool {
    [GATEWAY, GATEWAY_MANAGEMENT, GATEWAY_URL].contains(&name)
}

fn storable(name: &str) -> bool {
    name == GATEWAY
        || name == GATEWAY_MANAGEMENT
        || name == GATEWAY_URL
        || name == NOTIFY_WEBHOOK
        || host_token(name).is_some()
        || name.strip_prefix(GITHUB_PREFIX).is_some_and(is_login)
}

/// The prefix of the secret a GitHub token is held under: `github:<login>`.
pub const GITHUB_PREFIX: &str = "github:";

pub(crate) const PROVIDER_KEY_PREFIX: &str = "provider-key:";

pub(crate) const PROVIDER_URL_PREFIX: &str = "provider-url:";

/// The prefix of the secret a GitHub App is held under: `github-app:<owner>`, where the owner is
/// the account (a login) the App is installed on. It holds the App ID on its first line and the
/// App's PKCS#1 private key, PEM, on the lines after it.
pub const GITHUB_APP_PREFIX: &str = "github-app:";

/// The first line of the PEM private key a GitHub App is held with: PKCS#1, as GitHub makes it.
const RSA_KEY_BEGIN: &str = "-----BEGIN RSA PRIVATE KEY-----";

/// The last line of that key.
const RSA_KEY_END: &str = "-----END RSA PRIVATE KEY-----";

/// The secret the machine's default GitHub login is held under. It holds a login, not a token.
pub const GITHUB_DEFAULT: &str = "github-default";

/// What [`hide_known`] gives when the secret store cannot be read: nothing of the text can be
/// told safe, so none of it is shown.
pub const HIDDEN_UNREADABLE: &str = "[hidden: the secret store could not be read]";

/// The longest GitHub login. A 40-character string is a legacy token, never a login.
pub const LOGIN_MAX: usize = 39;

/// What [`is_login`] takes, in words, for every message that refuses a login and for the help
/// of `secret set`. A test ties it to [`LOGIN_MAX`].
pub const LOGIN_RULE: &str = "letters, digits, - and _, at most 39 characters";

/// Whether `login` is a GitHub login as foundry takes it: letters, digits, `-` and `_`, not empty and
/// at most 39 characters (GitHub's own limit).
pub fn is_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= LOGIN_MAX
        && login
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn lists_login(logins: &[String], login: &str) -> bool {
    logins
        .iter()
        .any(|listed| listed.eq_ignore_ascii_case(login))
}

/// The logins a GitHub token is held for, sorted. A `github:` name whose rest is no login is
/// not listed.
pub fn github_logins(secrets: &dyn Secrets) -> Result<Vec<String>, SecretsError> {
    let mut logins: Vec<String> = secrets
        .names()?
        .iter()
        .filter_map(|name| name.strip_prefix(GITHUB_PREFIX))
        .filter(|login| is_login(login))
        .map(str::to_owned)
        .collect();
    logins.sort();
    Ok(logins)
}

/// The token held for `login`: `None` when none is set, and for a `login` that is none, which
/// reads nothing.
pub fn github_token(secrets: &dyn Secrets, login: &str) -> Result<Option<String>, SecretsError> {
    if !is_login(login) {
        return Ok(None);
    }
    secrets.get(&format!("{GITHUB_PREFIX}{login}"))
}

/// A GitHub App this machine holds for one owner: its ID and its PKCS#1 private key, PEM, as
/// [`set_from`] stored them. Its debug form shows the ID and never the key.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct GithubApp {
    pub app_id: u64,
    pub private_key: String,
}

impl std::fmt::Debug for GithubApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubApp")
            .field("app_id", &self.app_id)
            .field("private_key", &"[hidden]")
            .finish()
    }
}

impl GithubApp {
    /// The key as `ring` signs with it: `None` unless [`Self::private_key`] is one PEM block
    /// armoured `-----BEGIN RSA PRIVATE KEY-----` whose base64 body is a PKCS#1 RSA key that
    /// `ring` loads. Why it did not load is never said: the reason could quote the key.
    pub fn key_pair(&self) -> Option<ring::signature::RsaKeyPair> {
        let der = pkcs1_der(&self.private_key)?;
        ring::signature::RsaKeyPair::from_der(&der).ok()
    }

    /// The App as it is held: the ID on the first line, the key on the lines after it.
    fn held(&self) -> String {
        format!("{}\n{}", self.app_id, self.private_key)
    }

    /// The App held as `value`: `None` when its first line is no App ID.
    fn from_held(value: &str) -> Option<Self> {
        let (id, key) = value.split_once('\n').unwrap_or((value, ""));
        Some(Self {
            app_id: app_id(id)?,
            private_key: key.to_owned(),
        })
    }
}

/// An App ID: digits only, at least one, and within a `u64`.
fn app_id(line: &str) -> Option<u64> {
    if line.is_empty() || !line.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    line.parse().ok()
}

/// The DER bytes inside a PEM PKCS#1 private key: its lines, line endings and blank lines aside,
/// must be the RSA armour around a base64 body and nothing else.
fn pkcs1_der(pem: &str) -> Option<Vec<u8>> {
    let lines: Vec<&str> = pem
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.is_empty())
        .collect();
    let (first, rest) = lines.split_first()?;
    let (last, body) = rest.split_last()?;
    if *first != RSA_KEY_BEGIN || *last != RSA_KEY_END || body.is_empty() {
        return None;
    }
    crate::base64::decode(&body.concat())
}

/// The owners a GitHub App is held for, sorted. A `github-app:` name whose rest is no login is
/// not listed.
pub fn github_app_owners(secrets: &dyn Secrets) -> Result<Vec<String>, SecretsError> {
    let mut owners: Vec<String> = secrets
        .names()?
        .iter()
        .filter_map(|name| name.strip_prefix(GITHUB_APP_PREFIX))
        .filter(|owner| is_login(owner))
        .map(str::to_owned)
        .collect();
    owners.sort();
    Ok(owners)
}

/// The GitHub App held for `owner`: `None` when none is set, and for an `owner` that is no
/// login, which reads nothing. A held value whose first line is no App ID, which only a hand
/// edit of the store could leave, is [`SecretsError::AppUnreadable`], which quotes none of it.
/// Whether its key loads is not checked here: [`GithubApp::key_pair`] says.
pub fn github_app(secrets: &dyn Secrets, owner: &str) -> Result<Option<GithubApp>, SecretsError> {
    if !is_login(owner) {
        return Ok(None);
    }
    let Some(value) = secrets.get(&format!("{GITHUB_APP_PREFIX}{owner}"))? else {
        return Ok(None);
    };
    GithubApp::from_held(&value)
        .map(Some)
        .ok_or_else(|| SecretsError::AppUnreadable {
            owner: owner.to_owned(),
        })
}

/// This machine's default GitHub login: `None` when none is stored and when what is stored is
/// no login, and the store's error when it cannot be read.
pub fn try_github_default(secrets: &dyn Secrets) -> Result<Option<String>, SecretsError> {
    Ok(secrets.get(GITHUB_DEFAULT)?.filter(|login| is_login(login)))
}

/// This machine's default GitHub login: `None` when none is stored, when what is stored is no
/// login, and when the store cannot be read (which is logged).
pub fn github_default(secrets: &dyn Secrets) -> Option<String> {
    match try_github_default(secrets) {
        Ok(login) => login,
        Err(error) => {
            tracing::warn!(%error, "the default GitHub login could not be read");
            None
        }
    }
}

/// `text` with the gateway keys, the Vims token, every `github:*` token and every `github-app:*`
/// App this store holds now hidden as `***` (whatever follows the prefix, a login or not), read
/// at this call so a secret set after the daemon started is hidden too, and then the passwords
/// of URLs as [`redact`] hides them. An App's private key is hidden in each of the forms
/// [`app_key_values`] gives. When
/// the store cannot be read, none of `text` is shown: [`HIDDEN_UNREADABLE`] is given instead.
///
/// A held value of at least [`SPLIT_MIN`] characters is hidden also when gaps sit inside it,
/// as a tool that wraps to the terminal's width or colours part of a word leaves them, and is
/// then matched on its characters that are no gap: each gap at most [`GAP_MAX`] characters of
/// space, tab, LF, CR, VT, FF and NEL, the other C0 and C1 controls and DEL, the bidi and
/// zero-width characters U+200B to U+200F, U+202A to U+202E, U+2066 to U+2069 and U+FEFF
/// ([`is_gap`]; no other white space, bidi or zero-width character), and whole escape
/// sequences. Any other value is hidden only whole.
/// Only the span from the value's first character to its last becomes `***`; every other line
/// and character of `text` stays as it was, and [`redact`] then reads the lines as they came.
pub fn hide_known(text: &str, secrets: &dyn Secrets) -> String {
    match secrets.hider() {
        Ok(hider) => hider.hide(text),
        Err(error) => {
            tracing::warn!(%error, "text hidden: the secret store could not be read");
            HIDDEN_UNREADABLE.to_owned()
        }
    }
}

pub fn if_read(text: &str, hidden: String) -> Option<String> {
    (hidden != HIDDEN_UNREADABLE || text == HIDDEN_UNREADABLE).then_some(hidden)
}

#[derive(Clone)]
pub struct Hider {
    whole: Patterns,
    split: Patterns,
    min_bytes: usize,
}

impl Hider {
    pub fn from_secrets(secrets: &dyn Secrets) -> Result<Arc<Self>, SecretsError> {
        secrets.hider()
    }

    pub fn from_values(values: &[String]) -> Self {
        let whole = Patterns::new(values.iter().cloned());
        let split = Patterns::new(
            values
                .iter()
                .filter(|value| value.chars().count() >= SPLIT_MIN)
                .map(|value| value.chars().filter(|c| !is_gap(*c)).collect()),
        );
        let min_bytes = whole
            .all
            .iter()
            .chain(&split.all)
            .map(|pattern| pattern.bytes)
            .min()
            .unwrap_or(usize::MAX);
        Self {
            whole,
            split,
            min_bytes,
        }
    }

    pub fn hide(&self, text: &str) -> String {
        if text.len() < self.min_bytes {
            return redact(text);
        }
        redact(&hide_with_patterns(text, &self.whole, &self.split, &mut 0))
    }
}

#[derive(Clone)]
struct Patterns {
    all: Vec<Pattern>,
    ascii: [Vec<usize>; 128],
    other: HashMap<char, Vec<usize>>,
}

impl Patterns {
    fn new(values: impl Iterator<Item = String>) -> Self {
        let mut patterns = Self {
            all: Vec::new(),
            ascii: std::array::from_fn(|_| Vec::new()),
            other: HashMap::new(),
        };
        for value in values.collect::<BTreeSet<String>>() {
            let Some(first) = value.chars().next() else {
                continue;
            };
            let starting = match patterns.ascii.get_mut(first as usize) {
                Some(starting) => starting,
                None => patterns.other.entry(first).or_default(),
            };
            starting.push(patterns.all.len());
            patterns.all.push(Pattern::new(&value));
        }
        patterns
    }

    fn starting_with(&self, c: char) -> &[usize] {
        match self.ascii.get(c as usize) {
            Some(starting) => starting,
            None => self.other.get(&c).map_or(&[], Vec::as_slice),
        }
    }
}

/// A held value this many characters long, or longer, is hidden also with gaps inside it. A
/// shorter one could too easily be put together from pieces of text that merely sit near each
/// other, so it is hidden only whole.
const SPLIT_MIN: usize = 16;

/// The most characters one gap inside a held value may hold.
const GAP_MAX: usize = 32;

/// `text` with each span that holds one of the held values as `***`, read in one pass. Every value is
/// looked for whole. One of at least [`SPLIT_MIN`] characters is looked for also as its
/// characters that are no gap, with gaps between them ([`Split`]). Spans that overlap are hidden
/// as one. `work` counts the characters read and the matchers' steps, so a test can bound them.
fn hide_with_patterns(text: &str, whole: &Patterns, split: &Patterns, work: &mut usize) -> String {
    let mut matched = vec![0; whole.all.len()];
    let mut matching: Vec<usize> = Vec::new();
    let mut splits: Vec<Option<Split<'_>>> = split.all.iter().map(|_| None).collect();
    let mut splitting: Vec<usize> = Vec::new();
    let mut escape_end = 0;
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (at, c) in text.char_indices() {
        *work += 1;
        let end = at + c.len_utf8();
        for &i in whole.starting_with(c) {
            *work += 1;
            if matched[i] == 0 {
                matching.push(i);
            }
        }
        matching.retain(|&i| {
            let pattern = &whole.all[i];
            matched[i] = pattern.next(matched[i], c, work);
            if matched[i] == pattern.value.len() {
                spans.push((end - pattern.bytes, end));
            }
            matched[i] > 0
        });
        if split.all.is_empty() {
            continue;
        }
        for &i in split.starting_with(c) {
            *work += 1;
            let split = splits[i].get_or_insert_with(|| Split::from_pattern(&split.all[i]));
            if split.is_idle() {
                split.wake(at, escape_end);
                splitting.push(i);
            }
        }
        let escape = if is_gap(c) {
            escape(&text[at..], work)
        } else {
            None
        };
        if let Some((bytes, _)) = escape {
            escape_end = at + bytes;
        }
        splitting.retain(|&i| {
            splits[i].as_mut().is_some_and(|split| {
                split.read(at, c, escape, &mut spans, work);
                !split.is_idle()
            })
        });
    }
    spans.sort_unstable();
    let mut hidden = String::with_capacity(text.len());
    // How much of `text` is in `hidden`, shown or hidden.
    let mut done = 0;
    for (start, end) in spans {
        if start >= done {
            hidden.push_str(&text[done..start]);
            hidden.push_str("***");
        }
        done = done.max(end);
    }
    hidden.push_str(&text[done..]);
    hidden
}

/// Finds one value in a text with gaps between its characters, every way the gaps can be read
/// at once. An escape's introducer is a gap character itself, and the characters after it may
/// be the value's own (`ESC a`, `CSI 9 j`), so at each introducer every partial match goes on
/// both ways: with the introducer alone as a gap, and with the whole sequence as one. Partial
/// matches of the same length are one, the one with the shorter gap since its last character
/// kept, so there is at most one for each length from none to the whole value, and the text
/// is read once. Each holds the places of the characters it has matched and no others, so
/// what a `Split` holds is bounded by its value, never by the text. Each character costs a
/// step for each partial match, and a fork also copies the places each one holds.
struct Split<'a> {
    pattern: &'a Pattern,
    /// The partial matches at the character being read.
    states: Vec<State>,
    scratch: Vec<State>,
    /// For each length from none to the whole value, where in `states` the partial match of
    /// that length is, if there is one.
    at_length: Vec<Option<usize>>,
    /// Partial matches that took a whole escape sequence as a gap, with the byte offset of
    /// the character after it, where they go on.
    waiting: Vec<(usize, State)>,
}

/// One partial match of a [`Split`].
#[derive(Clone)]
struct State {
    /// The byte offset of each character of the value it has matched, in order: as many as
    /// it has matched.
    kept: VecDeque<usize>,
    /// The characters of gap since the last character it kept.
    gap: usize,
}

impl<'a> Split<'a> {
    fn from_pattern(pattern: &'a Pattern) -> Self {
        let mut at_length = vec![None; pattern.value.len() + 1];
        at_length[0] = Some(0);
        Self {
            pattern,
            states: vec![State {
                kept: VecDeque::new(),
                gap: 0,
            }],
            scratch: Vec::new(),
            at_length,
            waiting: Vec::new(),
        }
    }

    fn is_idle(&self) -> bool {
        self.waiting.is_empty() && matches!(&self.states[..], [state] if state.kept.is_empty())
    }

    fn wake(&mut self, at: usize, escape_end: usize) {
        if escape_end > at {
            let state = State {
                kept: VecDeque::new(),
                gap: 0,
            };
            self.waiting.push((escape_end, state));
        }
    }

    /// Reads `c`, at byte `at`, where `escape` is the whole escape sequence that starts there,
    /// if any, and adds the span of each match that ends with it to `spans`.
    fn read(
        &mut self,
        at: usize,
        c: char,
        escape: Option<(usize, usize)>,
        spans: &mut Vec<(usize, usize)>,
        work: &mut usize,
    ) {
        let mut i = 0;
        while i < self.waiting.len() {
            *work += 1;
            if self.waiting[i].0 == at {
                let (_, state) = self.waiting.swap_remove(i);
                self.insert(state, work);
            } else {
                i += 1;
            }
        }
        let mut states = std::mem::take(&mut self.scratch);
        std::mem::swap(&mut states, &mut self.states);
        for state in &states {
            self.at_length[state.kept.len()] = None;
        }
        for mut state in states.drain(..) {
            *work += 1;
            if is_gap(c) {
                if let Some((bytes, chars)) = escape {
                    *work += state.kept.len();
                    self.waiting
                        .push((at + bytes, gapped(state.clone(), chars)));
                }
                state = gapped(state, 1);
            } else {
                let pattern = self.pattern;
                let matched = pattern.next(state.kept.len(), c, work);
                state.gap = 0;
                if matched > 0 {
                    state.kept.push_back(at);
                }
                while state.kept.len() > matched {
                    *work += 1;
                    state.kept.pop_front();
                }
                if matched == pattern.value.len() {
                    spans.push((state.kept[0], at + c.len_utf8()));
                }
            }
            self.insert(state, work);
        }
        self.scratch = states;
    }

    /// Adds `state` to the partial matches, as one with any of the same length, found in one
    /// step. `work` counts the partial matches looked at.
    fn insert(&mut self, state: State, work: &mut usize) {
        *work += 1;
        let length = state.kept.len();
        match self.at_length[length] {
            Some(i) if state.gap < self.states[i].gap => self.states[i] = state,
            Some(_) => {}
            None => {
                self.at_length[length] = Some(self.states.len());
                self.states.push(state);
            }
        }
    }

    /// How many places of matched characters the partial matches hold, waiting ones too.
    #[cfg(test)]
    fn held(&self) -> usize {
        let waiting = self.waiting.iter().map(|(_, state)| state.kept.len());
        let states = self.states.iter().map(|state| state.kept.len());
        waiting.chain(states).sum()
    }
}

/// `state` after a gap of `chars` more characters: a gap longer than [`GAP_MAX`] ends its
/// partial match.
fn gapped(mut state: State, chars: usize) -> State {
    state.gap += chars;
    if state.gap > GAP_MAX {
        state.kept.clear();
        state.gap = 0;
    }
    state
}

/// Whether `c` may sit in a gap inside a held value: space, the C0 and C1 controls (tab, LF,
/// CR, VT, FF and NEL among them) and DEL, and the bidi and zero-width characters U+200B to
/// U+200F, U+202A to U+202E, U+2066 to U+2069 and U+FEFF. The
/// introducer of an escape sequence is one, and a whole sequence is a gap of its own length
/// ([`escape`]).
fn is_gap(c: char) -> bool {
    matches!(
        c,
        ' ' | '\u{0}'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// The length, in bytes and in characters, of the whole ECMA-48 escape sequence `rest` starts
/// with: a control sequence (`ESC [` or CSI), a control string (`ESC ]`, `P`, `X`, `^`, `_`
/// or their C1 forms, ended by BEL, ST or `ESC \`), or an escape with its intermediates.
/// `None` when `rest` starts with none, or with one not whole within [`GAP_MAX`] characters,
/// which no gap could hold. `work` counts the characters read.
fn escape(rest: &str, work: &mut usize) -> Option<(usize, usize)> {
    #[derive(Clone, Copy)]
    enum Part {
        Start,
        Esc,
        Intermediates,
        Csi { intermediates: bool },
        Text,
        TextEsc,
    }
    let mut part = Part::Start;
    for (read, (at, c)) in rest.char_indices().take(GAP_MAX).enumerate() {
        *work += 1;
        let whole = Some((at + c.len_utf8(), read + 1));
        part = match (part, c) {
            (Part::Start, '\u{1b}') => Part::Esc,
            (Part::Start, '\u{9b}') | (Part::Esc, '[') => Part::Csi {
                intermediates: false,
            },
            (Part::Start, '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}')
            | (Part::Esc, ']' | 'P' | 'X' | '^' | '_') => Part::Text,
            (Part::Esc | Part::Intermediates, '\u{20}'..='\u{2f}') => Part::Intermediates,
            (Part::Esc | Part::Intermediates, '\u{30}'..='\u{7e}') => return whole,
            (
                Part::Csi {
                    intermediates: false,
                },
                '\u{30}'..='\u{3f}',
            ) => part,
            (Part::Csi { .. }, '\u{20}'..='\u{2f}') => Part::Csi {
                intermediates: true,
            },
            (Part::Csi { .. }, '\u{40}'..='\u{7e}') => return whole,
            (Part::Text, '\u{7}' | '\u{9c}') | (Part::TextEsc, '\\') => return whole,
            (Part::Text, '\u{1b}') => Part::TextEsc,
            (Part::Text, '\u{8}'..='\u{d}') => part,
            (Part::Text, c) if !matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}') => part,
            _ => return None,
        };
    }
    None
}

/// One value to find in a stream of characters, each read once (Knuth, Morris and Pratt): a
/// match never goes back in the text, only along the value.
#[derive(Clone)]
struct Pattern {
    value: Vec<char>,
    /// The value's length in bytes.
    bytes: usize,
    /// For each `i`, the length of the longest start of the value, shorter than `i + 1`, that
    /// `value[..=i]` ends with.
    back: Vec<usize>,
}

impl Pattern {
    /// The pattern of `value`, which is not empty.
    fn new(value: &str) -> Self {
        let value: Vec<char> = value.chars().collect();
        let mut back = vec![0; value.len()];
        let mut k = 0;
        for i in 1..value.len() {
            while k > 0 && value[i] != value[k] {
                k = back[k - 1];
            }
            if value[i] == value[k] {
                k += 1;
            }
            back[i] = k;
        }
        Self {
            bytes: value.iter().map(|c| c.len_utf8()).sum(),
            value,
            back,
        }
    }

    /// How many of the value's first characters a stream ends with, when it ended with
    /// `matched` of them (the whole value, at most) and then `c`. `work` counts the steps.
    fn next(&self, mut matched: usize, c: char, work: &mut usize) -> usize {
        if matched == self.value.len() {
            matched = self.back[matched - 1];
        }
        loop {
            *work += 1;
            if self.value[matched] == c {
                return matched + 1;
            }
            if matched == 0 {
                return 0;
            }
            matched = self.back[matched - 1];
        }
    }
}

fn known_values_from_entries(entries: &BTreeMap<String, String>) -> Vec<String> {
    let mut values = Vec::new();
    for (name, value) in entries {
        if !value.is_empty() && is_hidden_name(name) {
            values.extend(hidden_forms(name, value.clone()));
        }
    }
    values
}

/// The values of the secrets `hide_known` hides, none of them empty, from one read of the
/// store.
fn known_values<S: Secrets + ?Sized>(secrets: &S) -> Result<Vec<String>, SecretsError> {
    Ok(known_values_from_entries(&secrets.entries()?))
}

/// Whether the secret called `name` is one [`hide_known`] hides.
fn is_hidden_name(name: &str) -> bool {
    name == GATEWAY
        || name == GATEWAY_MANAGEMENT
        || name == NOTIFY_WEBHOOK
        || host_token(name).is_some()
        || name.starts_with(GITHUB_PREFIX)
        || name.starts_with(GITHUB_APP_PREFIX)
        || name.starts_with(PROVIDER_KEY_PREFIX)
}

/// The forms of `value`, held as the secret `name`, that [`hide_known`] hides: the value
/// itself, and for a GitHub App the forms of its private key [`app_key_values`] gives.
fn hidden_forms(name: &str, value: String) -> Vec<String> {
    let mut forms = if name.starts_with(GITHUB_APP_PREFIX) {
        app_key_values(&value)
    } else {
        Vec::new()
    };
    forms.push(value);
    forms
}

/// The forms of a held App's private key [`hide_known`] hides besides the held value itself:
/// the key from its first line to its last, the key with its line breaks written as `\n`, its
/// base64 body with nothing between its runs, and each run of the body, and each 64 characters
/// of it (a PEM line), of at least [`SPLIT_MIN`] characters. Whatever sits around the key's
/// characters as gaps (other line breaks, spaces, controls) is matched by [`Hider::hide`]
/// already.
///
/// The body is read from the base64 itself, never from the shape of the armour: the key is cut
/// at white space and at `-`, which standard base64 never holds, and the armour's label words
/// ([`ARMOUR_WORDS`]) are left out. What is left is every run of base64 however the armour was
/// written, short of dashes, with too many, on one line with the body, or not at all. Read from
/// what is held, whether or not it is an App that loads, so a hand-edited value is hidden too.
/// One with fewer than [`SPLIT_MIN`] characters of body holds no key and gives no form: only the
/// held value itself is hidden (across gaps when it is [`SPLIT_MIN`] characters or more).
fn app_key_values(value: &str) -> Vec<String> {
    // A value with no line after the ID holds no key; it is still hidden as held.
    let key = value.split_once('\n').map_or("", |(_, key)| key);
    let runs: Vec<&str> = key
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|run| !run.is_empty() && !ARMOUR_WORDS.contains(run))
        .collect();
    let body = runs.concat();
    if body.chars().count() < SPLIT_MIN {
        return Vec::new();
    }
    let lines: Vec<&str> = key
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let chars: Vec<char> = body.chars().collect();
    let pem_lines = chars
        .chunks(PEM_LINE)
        .map(|line| line.iter().collect::<String>());
    let mut values: Vec<String> = runs
        .iter()
        .map(|run| (*run).to_owned())
        .chain(pem_lines)
        .filter(|part| part.chars().count() >= SPLIT_MIN)
        .collect();
    values.extend([key.trim().to_owned(), lines.join("\\n"), body]);
    values.sort_unstable();
    values.dedup();
    values
}

/// How many base64 characters a PEM line holds (RFC 7468).
const PEM_LINE: usize = 64;

/// The words of a PEM armour's label (`-----BEGIN RSA PRIVATE KEY-----` and its kin), which are
/// no part of a key's body. None is as long as a multiple of four characters, so no line of a
/// key wrapped at such a width can be one. A key wrapped at a width that is no multiple of four
/// may hold a line equal to one; such a line, nine characters at most, is then left out of the
/// body forms.
const ARMOUR_WORDS: [&str; 10] = [
    "BEGIN",
    "END",
    "RSA",
    "EC",
    "DSA",
    "OPENSSH",
    "ENCRYPTED",
    "PRIVATE",
    "PUBLIC",
    "KEY",
];

/// A store that remembers, for this process, what [`hide_known`] must go on hiding after the
/// store has let it go: each secret value a [`set`](Secrets::set) or an
/// [`update`](Secrets::update) replaced, and the values live sessions were given
/// ([`hold`](Secrets::hold)). A replaced key was given to sessions that still run, and a restart
/// adopts those sessions, so their given values are held again from their given files. Nothing
/// here is written anywhere.
pub struct Kept<S: Secrets> {
    inner: S,
    replaced: Mutex<Vec<String>>,
    held: Mutex<BTreeMap<String, Vec<String>>>,
    url: Mutex<Option<Option<String>>>,
}

impl<S: Secrets> Kept<S> {
    /// `inner`, remembering what is replaced in it and held from now on.
    pub fn new(inner: S) -> Self {
        Self {
            inner,
            replaced: Mutex::new(Vec::new()),
            held: Mutex::new(BTreeMap::new()),
            url: Mutex::new(None),
        }
    }

    fn read_url(&self, name: &str, value: Option<String>) {
        if name == GATEWAY_URL {
            *lock(&self.url) = Some(value);
        }
    }

    /// Remembers `old`, the value `name` held before a change, when it is one to hide, in each
    /// form [`hidden_forms`] gives.
    fn replaced(&self, name: &str, old: Option<String>, new: Option<&str>) {
        let Some(old) = old.filter(|old| !old.is_empty() && is_hidden_name(name)) else {
            return;
        };
        if new == Some(old.as_str()) {
            return;
        }
        let mut replaced = lock(&self.replaced);
        for form in hidden_forms(name, old) {
            if !replaced.contains(&form) {
                replaced.push(form);
            }
        }
    }
}

impl<S: Secrets> Secrets for Kept<S> {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        let value = self.inner.get(name)?;
        self.read_url(name, value.clone());
        Ok(value)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.update(name, Box::new(|_| Some(value.to_owned())))
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        let mut change = None;
        self.inner.update(
            name,
            Box::new(|old| {
                let new = edit(old.clone());
                change = Some((old, new.clone()));
                new
            }),
        )?;
        if let Some((old, new)) = change {
            self.read_url(name, new.clone().or_else(|| old.clone()));
            self.replaced(name, old, new.as_deref());
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<Option<String>, SecretsError> {
        let old = self.inner.remove(name)?;
        self.replaced(name, old.clone(), None);
        Ok(old)
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.inner.names()
    }

    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        self.inner.entries()
    }

    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        let mut values = self.inner.hidden()?;
        let replaced = lock(&self.replaced);
        values.extend(replaced.iter().cloned());
        let held = lock(&self.held);
        values.extend(
            held.values()
                .flatten()
                .filter(|value| !value.is_empty())
                .cloned(),
        );
        values.sort();
        values.dedup();
        Ok(values)
    }

    fn hider(&self) -> Result<Arc<Hider>, SecretsError> {
        let empty = {
            let replaced = lock(&self.replaced);
            let held = lock(&self.held);
            replaced.is_empty() && held.is_empty()
        };
        if empty {
            return self.inner.hider();
        }
        Ok(Arc::new(Hider::from_values(&self.hidden()?)))
    }

    fn hold(&self, holder: &str, values: Vec<String>) {
        lock(&self.held).insert(holder.to_owned(), values);
    }

    fn release(&self, holder: &str) {
        lock(&self.held).remove(holder);
    }

    fn last_gateway_url(&self) -> Option<Option<String>> {
        lock(&self.url).clone()
    }
}

/// A shared store is the store it shares, so a [`Kept`] over an `Arc<dyn Secrets>` is the one
/// every holder of that `Arc` goes through.
impl<S: Secrets + ?Sized> Secrets for Arc<S> {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        (**self).get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        (**self).set(name, value)
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        (**self).update(name, edit)
    }

    fn remove(&self, name: &str) -> Result<Option<String>, SecretsError> {
        (**self).remove(name)
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        (**self).names()
    }

    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        (**self).entries()
    }

    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        (**self).hidden()
    }

    fn hider(&self) -> Result<Arc<Hider>, SecretsError> {
        (**self).hider()
    }

    fn hold(&self, holder: &str, values: Vec<String>) {
        (**self).hold(holder, values);
    }

    fn release(&self, holder: &str) {
        (**self).release(holder);
    }

    fn last_gateway_url(&self) -> Option<Option<String>> {
        (**self).last_gateway_url()
    }
}

/// The secret store this machine uses: the file `secrets.json` in `home`, readable only by the
/// service user, on every OS.
///
/// On macOS, when that file does not exist, the secrets a keychain-era release stored are first
/// copied into it from the login keychain ([`move_secrets`]), except while an update is on
/// trial, which gives [`SecretsError::NotMoved`] instead. Each
/// keychain read can bring up a prompt, which this call waits on. A failed read gives an error
/// and writes nothing, so the caller stops rather than start with an empty store, and the next
/// start tries again. The keychain items are left as they were. In a debug build
/// `FOUNDRY_SECRETS=file` skips the keychain, which is how tests keep out of it. A release
/// build ignores it.
pub fn for_this_machine(home: &Path) -> Result<Arc<dyn Secrets>, SecretsError> {
    open(home, keychain().as_deref())
}

/// Whether `path` exists; an error other than its absence is passed on.
fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The keychain a keychain-era release kept a Mac's secrets in: on macOS, unless this debug
/// run skips it with `FOUNDRY_SECRETS=file`; elsewhere none.
fn keychain() -> Option<Box<dyn OldStore>> {
    #[cfg(target_os = "macos")]
    if !skips_keychain(std::env::var_os("FOUNDRY_SECRETS").as_deref(), OVERRIDE) {
        return Some(Box::new(Keychain { service: "foundry" }));
    }
    None
}

/// The file store `secrets.json` in `home`, after [`move_secrets`] from `old` when there is
/// one. While an update is on trial ([`crate::update::trial_on`]) `old` is never read: the file
/// is used when an earlier copy made it, and the open is refused otherwise. The daemon,
/// `foundryd join` and `foundryd secret set` all open the store here, so none of them copies
/// during a trial, and the release a rollback goes back to finds the keychain still the one
/// store.
fn open(home: &Path, old: Option<&dyn OldStore>) -> Result<Arc<dyn Secrets>, SecretsError> {
    let secrets = FileSecrets::new(home.join("secrets.json"));
    if let Some(old) = old {
        if crate::update::trial_on(home) {
            if !exists(&secrets.path).map_err(|e| secrets.io(e))? {
                return Err(SecretsError::NotMoved);
            }
        } else {
            // Every keychain write a keychain-era release makes holds this lock, so none lands
            // between the copy's reads and the file it writes.
            let _locked = lock_file(&home.join("secrets.lock"), LOCK_WAIT)?;
            move_secrets(old, &secrets)?;
        }
    }
    Ok(Arc::new(secrets))
}

/// Whether this build takes `FOUNDRY_SECRETS`: only a debug build, so a release Mac always
/// copies its identity and keys out of the keychain.
#[cfg(any(target_os = "macos", test))]
const OVERRIDE: bool = cfg!(debug_assertions);

/// Whether a `FOUNDRY_SECRETS` value skips the keychain: only exactly `file`, and only when
/// `taken` (the build takes the override).
#[cfg(any(target_os = "macos", test))]
fn skips_keychain(choice: Option<&OsStr>, taken: bool) -> bool {
    taken && choice == Some(OsStr::new("file"))
}

/// The names a keychain-era release stored: the machine's identity, its key table and the two
/// gateway keys.
const KEYCHAIN_NAMES: [&str; 4] = [IDENTITY_SECRET, KEYS_SECRET, GATEWAY, GATEWAY_MANAGEMENT];

/// A store secrets are copied out of, as far as the copy needs it: the login keychain, or a
/// fake in tests. It is only read.
trait OldStore {
    /// The secret called `name`, or `None` when the store holds none.
    fn read(&self, name: &str) -> Result<Option<String>, SecretsError>;
}

/// Copies every one of [`KEYCHAIN_NAMES`] that `old` holds into `new`, once: only while `new`'s
/// file does not exist, and under its lock, so two processes starting at once copy them once.
/// Every read comes first; any failure returns before anything is written, and the secrets are
/// written in one go. `old` is left as it was. When `old` holds none, nothing is written.
fn move_secrets(old: &dyn OldStore, new: &FileSecrets) -> Result<(), SecretsError> {
    let _locked = new.lock()?;
    if exists(&new.path).map_err(|e| new.io(e))? {
        return Ok(());
    }
    let mut found = BTreeMap::new();
    for name in KEYCHAIN_NAMES {
        if let Some(value) = old.read(name)? {
            found.insert(name.to_owned(), value);
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    new.write(&found)
}

#[derive(Debug, thiserror::Error)]
pub enum SetError {
    #[error(
        "the name is not a secret to set here; the names are {GATEWAY}, {GATEWAY_MANAGEMENT}, \
         {GATEWAY_URL}, {NOTIFY_WEBHOOK}, {VIMS} and {GITHUB_PREFIX}<login>, where a login is \
         {LOGIN_RULE}, and {GITHUB_APP_PREFIX}<owner>, where the owner is a login too"
    )]
    // No field: the refused name may be a token pasted in place of a login, so it is never quoted.
    UnknownName,
    #[error("no value on stdin for {name}")]
    NoValue { name: String },
    // What was read is never quoted: the line may be part of the key.
    #[error(
        "the first line on stdin for {name} is not a GitHub App ID, which is digits only; \
         nothing was stored"
    )]
    AppId { name: String },
    #[error(
        "the lines after the App ID on stdin for {name} are not a PKCS#1 private key that loads \
         (PEM, from {RSA_KEY_BEGIN} to {RSA_KEY_END}); nothing was stored"
    )]
    AppKey { name: String },
    #[error("cannot read stdin for {name}: {source}")]
    Stdin { name: String, source: io::Error },
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
}

/// Why [`store_value`] stored nothing. Each text is fixed: none holds the name or the value as
/// sent, which may be a token pasted in the wrong place.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The name is none of those that can be stored.
    #[error(
        "the name is not a secret to store here; the names are {GATEWAY}, {GATEWAY_MANAGEMENT}, \
         {GATEWAY_URL}, {NOTIFY_WEBHOOK}, {VIMS} and {GITHUB_PREFIX}<login>, where a login is \
         {LOGIN_RULE}"
    )]
    UnknownName,
    /// The value is empty or only white space.
    #[error("the value is blank")]
    Blank,
    /// The value holds a line break.
    #[error("the value holds a line break")]
    LineBreak,
    /// The value holds a control character.
    #[error("the value holds a control character")]
    Control,
    #[error("the gateway URL must be an http or https URL with a host, on one line")]
    NotUrl,
    #[error("the notification webhook must be an http or https URL with a host, on one line")]
    WebhookNotUrl,
    #[error("only {GATEWAY}, {GATEWAY_MANAGEMENT} and {GATEWAY_URL} can be cleared")]
    NotClearable,
    /// The store failed; the cause names the store, never the value.
    #[error("the secret store could not store it")]
    Store(#[source] SecretsError),
}

/// Refuses a `value` that is blank, holds a line break or holds a control character.
pub(crate) fn check_value(value: &str) -> Result<(), StoreError> {
    if value.trim().is_empty() {
        Err(StoreError::Blank)
    } else if value.contains(['\n', '\r']) {
        Err(StoreError::LineBreak)
    } else if value.chars().any(char::is_control) {
        Err(StoreError::Control)
    } else {
        Ok(())
    }
}

/// Stores `value` as the secret `name`, one that is [`storable`]. A `value` that is blank, or
/// holds a line break or a control character, is refused, and so are a `gateway-url` or
/// `notify-webhook` that is no web URL and any other name, and nothing is stored. No refusal
/// holds the name or the value.
pub fn store_value(secrets: &dyn Secrets, name: &str, value: &str) -> Result<String, StoreError> {
    if !storable(name) {
        return Err(StoreError::UnknownName);
    }
    check_value(value)?;
    if name == GATEWAY_URL && !is_web_url(value) {
        return Err(StoreError::NotUrl);
    }
    if name == NOTIFY_WEBHOOK && !is_web_url(value) {
        return Err(StoreError::WebhookNotUrl);
    }
    let name = held_name(secrets, name)?;
    secrets.set(&name, value).map_err(StoreError::Store)?;
    Ok(name)
}

pub fn store_confirmed(secrets: &dyn Secrets, login: &str, token: &str) -> Result<(), StoreError> {
    let name = format!("{GITHUB_PREFIX}{login}");
    if !storable(&name) {
        return Err(StoreError::UnknownName);
    }
    check_value(token)?;
    let held = match github_logins(secrets) {
        Ok(held) => held,
        Err(SecretsError::CannotList) => Vec::new(),
        Err(cause) => return Err(StoreError::Store(cause)),
    };
    secrets.set(&name, token).map_err(StoreError::Store)?;
    for same in held {
        if same == login || !same.eq_ignore_ascii_case(login) {
            continue;
        }
        if let Err(error) = secrets.set(&format!("{GITHUB_PREFIX}{same}"), token) {
            tracing::warn!(login = %same, %error, "a login held in another case kept its old token");
        }
    }
    Ok(())
}

fn held_name(secrets: &dyn Secrets, name: &str) -> Result<String, StoreError> {
    let Some(login) = name.strip_prefix(GITHUB_PREFIX) else {
        return Ok(name.to_owned());
    };
    let held = match github_logins(secrets) {
        Ok(held) => held,
        Err(SecretsError::CannotList) => return Ok(name.to_owned()),
        Err(cause) => return Err(StoreError::Store(cause)),
    };
    if held.iter().any(|held| held == login) {
        return Ok(name.to_owned());
    }
    let Some(same) = held.iter().find(|held| held.eq_ignore_ascii_case(login)) else {
        return Ok(name.to_owned());
    };
    if try_github_default(secrets)
        .map_err(StoreError::Store)?
        .as_deref()
        == Some(login)
    {
        return Ok(name.to_owned());
    }
    Ok(format!("{GITHUB_PREFIX}{same}"))
}

pub fn clear_value(secrets: &dyn Secrets, name: &str) -> Result<(), StoreError> {
    if !clearable(name) {
        return Err(StoreError::NotClearable);
    }
    secrets.set(name, "").map_err(StoreError::Store)
}

pub(crate) fn is_web_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = host.split(':').next().unwrap_or_default();
    !host.is_empty() && !value.contains(char::is_whitespace)
}

/// `foundryd secret set <name>`: reads one line from stdin, or all of it for a GitHub App, and
/// stores it in this machine's secret store. It never prints the value.
pub fn set_command(name: &str) -> ExitCode {
    let result = match crate::home::home() {
        Some(home) => for_this_machine(&home)
            .map_err(SetError::from)
            .and_then(|secrets| set_from(&*secrets, name, io::BufReader::new(io::stdin()))),
        None => {
            eprintln!("foundryd secret set: set FOUNDRY_HOME or HOME");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(stored) => {
            println!("{}", stored_message(&stored));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("foundryd secret set: {error}");
            ExitCode::FAILURE
        }
    }
}

pub fn clear_command(name: &str) -> ExitCode {
    let Some(home) = crate::home::home() else {
        eprintln!("foundryd secret clear: set FOUNDRY_HOME or HOME");
        return ExitCode::FAILURE;
    };
    let cleared = if clearable(name) {
        for_this_machine(&home)
            .map_err(StoreError::Store)
            .and_then(|secrets| clear_value(&*secrets, name))
    } else {
        Err(StoreError::NotClearable)
    };
    match cleared {
        Ok(()) => {
            println!("{}", cleared_message(name));
            ExitCode::SUCCESS
        }
        Err(StoreError::Store(why)) => {
            eprintln!("foundryd secret clear: {why}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("foundryd secret clear: {error}");
            ExitCode::FAILURE
        }
    }
}

fn cleared_message(name: &str) -> String {
    if name == GATEWAY_MANAGEMENT {
        format!(
            "foundryd secret clear {name}: cleared; in static key mode a running foundryd keeps \
             checking the gateway with a management key it already holds until its next restart"
        )
    } else {
        format!("foundryd secret clear {name}: cleared; no restart is needed")
    }
}

/// What `secret set` prints once `name` is stored: the gateway's management key is read by the
/// next gateway check in static key mode alone, and every other secret, a GitHub token or App
/// and the Vims token among them, at each use, so it needs no restart.
fn stored_message(name: &str) -> String {
    if name == GATEWAY_MANAGEMENT {
        // The gateway reader keeps a key the gateway takes, and reads the store again while it
        // holds none or once the gateway refuses the one it holds.
        format!(
            "foundryd secret set {name}: stored; in static key mode a running foundryd checks \
             the gateway with it next, unless it already holds a key the gateway takes"
        )
    } else {
        format!("foundryd secret set {name}: stored; no restart is needed")
    }
}

/// `foundryd github default <login>`: stores `login` as this machine's default GitHub login.
/// A `login` that is none is refused and nothing is stored.
pub fn github_default_command(login: &str) -> ExitCode {
    if !is_login(login) {
        // The argument is not echoed: it may be a token pasted in place of a login.
        eprintln!(
            "foundryd github default: the argument is not a GitHub login; a login is {LOGIN_RULE}"
        );
        return ExitCode::FAILURE;
    }
    let Some(home) = crate::home::home() else {
        eprintln!("foundryd github default: set FOUNDRY_HOME or HOME");
        return ExitCode::FAILURE;
    };
    match for_this_machine(&home).and_then(|secrets| secrets.set(GITHUB_DEFAULT, login)) {
        Ok(()) => {
            println!("foundryd github default: {login} is this machine's default login");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("foundryd github default: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Stores the first line of `input` as the secret `name`, without its line ending. Only a
/// [`storable`] name and a `github-app:<owner>` App can be set: the name is checked before
/// `input` is read, so any other name leaves the store untouched, and the machine's own
/// identity and key table stay out of reach.
///
/// A `github-app:<owner>` App is read to the end of `input`: its first line is the App ID,
/// digits only, and the lines after it are the App's PKCS#1 private key, PEM. One whose ID is
/// not digits, or whose key `ring` cannot load, is refused with an error that quotes none of
/// it, and nothing is stored. The App is stored as its ID line and the key's lines, LF-ended.
pub fn set_from(
    secrets: &dyn Secrets,
    name: &str,
    mut input: impl BufRead,
) -> Result<String, SetError> {
    if name.starts_with(GITHUB_APP_PREFIX) {
        return set_app_from(secrets, name, input).map(|()| name.to_owned());
    }
    if !storable(name) {
        return Err(SetError::UnknownName);
    }
    let mut line = String::new();
    input
        .read_line(&mut line)
        .map_err(|source| SetError::Stdin {
            name: name.to_owned(),
            source,
        })?;
    let line = line.strip_suffix('\n').unwrap_or(&line);
    let value = line.strip_suffix('\r').unwrap_or(line);
    if value.is_empty() {
        return Err(SetError::NoValue {
            name: name.to_owned(),
        });
    }
    store_value(secrets, name, value).map_err(|error| match error {
        // The cause names the file, its mode or the lock: the CLI shows it.
        StoreError::Store(why) => SetError::Secrets(why),
        other => SetError::Store(other),
    })
}

/// [`set_from`] for a `github-app:<owner>` name: reads `input` to its end.
fn set_app_from(secrets: &dyn Secrets, name: &str, mut input: impl Read) -> Result<(), SetError> {
    let owner = name.strip_prefix(GITHUB_APP_PREFIX).unwrap_or_default();
    if !is_login(owner) {
        return Err(SetError::UnknownName);
    }
    let mut all = String::new();
    input
        .read_to_string(&mut all)
        .map_err(|source| SetError::Stdin {
            name: name.to_owned(),
            source,
        })?;
    if all.trim().is_empty() {
        return Err(SetError::NoValue {
            name: name.to_owned(),
        });
    }
    let mut lines = all
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let app_id = lines
        .next()
        .and_then(app_id)
        .ok_or_else(|| SetError::AppId {
            name: name.to_owned(),
        })?;
    let key: Vec<&str> = lines.filter(|line| !line.is_empty()).collect();
    let app = GithubApp {
        app_id,
        private_key: key.join("\n"),
    };
    if app.key_pair().is_none() {
        return Err(SetError::AppKey {
            name: name.to_owned(),
        });
    }
    Ok(secrets.set(name, &app.held())?)
}

type Entries = BTreeMap<String, String>;

#[derive(Clone)]
struct CachedFile {
    stamp: FileStamp,
    entries: Arc<BTreeMap<String, String>>,
    hidden: Arc<Vec<String>>,
    hider: Arc<Hider>,
}

/// Secrets in one JSON file that only its owner may read or write. The file is created 0600,
/// and one that others can read or write is refused, at read and before a write.
///
/// A set or an update holds an exclusive lock on the file `<path>.lock` from its read to its
/// write, so two stores over one file, in one process or two (the daemon and `foundryd join`),
/// never lose each other's secrets.
pub struct FileSecrets {
    path: PathBuf,
    cache: Mutex<Option<CachedFile>>,
}

impl FileSecrets {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            cache: Mutex::new(None),
        }
    }

    fn read_cached(&self) -> Result<Option<CachedFile>, SecretsError> {
        let stamp = match fs::metadata(&self.path) {
            Ok(meta) => Some(FileStamp::of(&meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(self.io(error)),
        };
        let mut cache = lock(&self.cache);
        if let Some(cached) = cache.as_ref().filter(|cached| Some(cached.stamp) == stamp) {
            return Ok(Some(cached.clone()));
        }
        *cache = None;
        let read = self.read_stamped()?.map(|(entries, stamp)| {
            let hidden = Arc::new(known_values_from_entries(&entries));
            CachedFile {
                stamp,
                hider: Arc::new(Hider::from_values(&hidden)),
                hidden,
                entries: Arc::new(entries),
            }
        });
        *cache = read.clone().filter(|cached| cached.stamp.settled());
        Ok(read)
    }

    /// `<path><suffix>`, beside the secrets file.
    fn beside(&self, suffix: &str) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(suffix);
        PathBuf::from(name)
    }

    /// Takes the lock every set and update holds, waiting until [`LOCK_WAIT`] passes with no
    /// other holder taking it. It is released when the value is dropped.
    fn lock(&self) -> Result<Flock<File>, SecretsError> {
        lock_file(&self.beside(".lock"), LOCK_WAIT)
    }

    /// Every secret in the file, or none when there is no file yet.
    fn read(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        Ok(self
            .read_stamped()?
            .map(|(entries, _)| entries)
            .unwrap_or_default())
    }

    fn read_stamped(&self) -> Result<Option<(Entries, FileStamp)>, SecretsError> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(self.io(error)),
        };
        // The mode of the file opened, not of whatever the path names a moment later.
        let stamp = FileStamp::of(&file.metadata().map_err(|e| self.io(e))?);
        if stamp.mode() & 0o077 != 0 {
            return Err(SecretsError::TooOpen {
                path: self.path.clone(),
                mode: stamp.mode(),
            });
        }
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(|e| self.io(e))?;
        // A parse error can quote what it could not parse, so it is not passed on.
        let entries = serde_json::from_str(&text).map_err(|_| SecretsError::Unreadable {
            path: self.path.clone(),
        })?;
        Ok(Some((entries, stamp)))
    }

    /// Writes `secrets` to a new 0600 file beside the old one, then moves it into place, so
    /// a crash leaves either the old file or the new one.
    /// The caller holds [`FileSecrets::lock`], so no other writer uses the temporary file.
    fn write(&self, secrets: &BTreeMap<String, String>) -> Result<(), SecretsError> {
        let temporary = self.beside(".tmp");
        // A leftover temporary file keeps its own mode when opened, so it is removed first.
        crate::removal::gone(fs::remove_file(&temporary)).map_err(|error| self.io(error))?;
        let text = serde_json::to_string(secrets).map_err(|_| SecretsError::Unreadable {
            path: self.path.clone(),
        })?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(|e| self.io(e))?;
        file.write_all(text.as_bytes()).map_err(|e| self.io(e))?;
        file.sync_all().map_err(|e| self.io(e))?;
        fs::rename(&temporary, &self.path).map_err(|e| self.io(e))?;
        // The rename is durable only once the directory that records it is.
        if let Some(dir) = self.path.parent() {
            File::open(dir)
                .and_then(|dir| dir.sync_all())
                .map_err(|e| self.io(e))?;
        }
        *lock(&self.cache) = None;
        Ok(())
    }

    fn io(&self, source: io::Error) -> SecretsError {
        SecretsError::Io {
            path: self.path.clone(),
            source,
        }
    }
}

impl Secrets for FileSecrets {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        Ok(self
            .read_cached()?
            .and_then(|cached| cached.entries.get(name).cloned()))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        let value = value.to_owned();
        self.update(name, Box::new(|_| Some(value)))
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        let _locked = self.lock()?;
        let mut secrets = self.read()?;
        let Some(value) = edit(secrets.get(name).cloned()) else {
            return Ok(());
        };
        secrets.insert(name.to_owned(), value);
        self.write(&secrets)
    }

    fn remove(&self, name: &str) -> Result<Option<String>, SecretsError> {
        let _locked = self.lock()?;
        let mut secrets = self.read()?;
        let Some(old) = secrets.remove(name) else {
            return Ok(None);
        };
        self.write(&secrets)?;
        Ok(Some(old))
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Ok(self
            .read_cached()?
            .map(|cached| cached.entries.keys().cloned().collect())
            .unwrap_or_default())
    }

    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        Ok(self
            .read_cached()?
            .map(|cached| cached.entries.as_ref().clone())
            .unwrap_or_default())
    }

    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        Ok(self
            .read_cached()?
            .map(|cached| cached.hidden.as_ref().clone())
            .unwrap_or_default())
    }

    fn hider(&self) -> Result<Arc<Hider>, SecretsError> {
        Ok(match self.read_cached()? {
            Some(cached) => cached.hider,
            None => Arc::new(Hider::from_values(&[])),
        })
    }
}

/// An exclusive lock on the file at `path`, made 0600 with its directory (0700, as `foundryd
/// run` wants the data directory) if needed, held until
/// the value is dropped. It is a `flock`, so it holds between processes, and between two opens
/// of the file in one process. Each holder stamps the file's modified time as it takes it, and
/// a waiter counts a new stamp as progress: it gives [`SecretsError::Locked`] only once `wait`
/// passes with no new holder, so a stuck process stalls nobody for long and busy ones fail
/// nobody.
fn lock_file(path: &Path, wait: Duration) -> Result<Flock<File>, SecretsError> {
    let io = |source: io::Error| SecretsError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        crate::private_folder::make(dir).map_err(io)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(io)?;
    let stamp = |file: &File| file.metadata().and_then(|m| m.modified()).ok();
    let mut seen = stamp(&file);
    let mut deadline = Instant::now() + wait;
    loop {
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(locked) => {
                locked.set_modified(SystemTime::now()).map_err(io)?;
                return Ok(locked);
            }
            Err((held, Errno::EWOULDBLOCK)) => {
                let now = stamp(&held);
                if now != seen {
                    seen = now;
                    deadline = Instant::now() + wait;
                } else if Instant::now() >= deadline {
                    return Err(SecretsError::Locked {
                        path: path.to_owned(),
                    });
                }
                file = held;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err((_, errno)) => return Err(io(errno.into())),
        }
    }
}

/// The generic passwords a keychain-era release stored in the login keychain, one per name,
/// under `service`: only read, by [`move_secrets`].
#[cfg(target_os = "macos")]
struct Keychain {
    service: &'static str,
}

/// `errSecItemNotFound`: the keychain holds no such item.
#[cfg(target_os = "macos")]
const NOT_FOUND: i32 = -25300;

#[cfg(target_os = "macos")]
impl OldStore for Keychain {
    fn read(&self, name: &str) -> Result<Option<String>, SecretsError> {
        let failed = |reason: String| SecretsError::Keychain {
            action: "read",
            name: name.to_owned(),
            reason,
        };
        match security_framework::passwords::get_generic_password(self.service, name) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| failed("it is not UTF-8".into())),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(failed(error.to_string())),
        }
    }
}

/// A PKCS#1 RSA key made for tests and held by no App, as `secret set github-app:` takes it.
/// `.github/secret_scanning.yml` names its file, so GitHub's secret scanning passes it over.
#[cfg(test)]
pub(crate) fn test_app_pem() -> String {
    include_str!("fixtures/app-key.pem").trim_end().to_owned()
}

/// The base64 lines of [`test_app_pem`], the armour left out.
#[cfg(test)]
pub(crate) fn test_app_key_lines() -> Vec<String> {
    test_app_pem()
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .map(str::to_owned)
        .collect()
}

/// Secrets held in memory only: the fake other modules' tests use.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemorySecrets(Mutex<BTreeMap<String, String>>);

#[cfg(test)]
impl Secrets for MemorySecrets {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        Ok(self.lock().get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.lock().insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        let mut secrets = self.lock();
        if let Some(value) = edit(secrets.get(name).cloned()) {
            secrets.insert(name.to_owned(), value);
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> Result<Option<String>, SecretsError> {
        Ok(self.lock().remove(name))
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Ok(self.lock().keys().cloned().collect())
    }

    fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
        Ok(self.lock().clone())
    }
}

#[cfg(test)]
impl MemorySecrets {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        lock(&self.0)
    }
}

/// The fake keychain the move's tests use.
#[cfg(test)]
impl OldStore for MemorySecrets {
    fn read(&self, name: &str) -> Result<Option<String>, SecretsError> {
        Ok(self.lock().get(name).cloned())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn hide_values(text: &str, values: &[String], work: &mut usize) -> String {
        let hider = Hider::from_values(values);
        hide_with_patterns(text, &hider.whole, &hider.split, work)
    }

    fn file() -> (tempfile::TempDir, FileSecrets) {
        let dir = tempfile::tempdir().unwrap();
        let secrets = FileSecrets::new(dir.path().join("secrets.json"));
        (dir, secrets)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn redact_hides_a_password_that_holds_a_quote() {
        for text in [
            "https://bot:pa\"ss@github.com/o/r",
            "https://bot:pa'ss@github.com/o/r",
        ] {
            let shown = redact(text);
            for part in ["bot", "pa", "ss"] {
                assert!(!shown.contains(part), "{text} → {shown}");
            }
            assert!(shown.contains("@github.com/o/r"), "{text} → {shown}");
        }
    }

    #[test]
    fn redact_keeps_the_quotes_around_a_url_quoted_in_text() {
        let shown = redact("see \"https://u:p@host/x\" now");
        assert!(!shown.contains("u:p"), "{shown}");
        assert_eq!(shown, "see \"https://***@host/x\" now");
        let shown = redact("see 'https://u:p@host' now");
        assert_eq!(shown, "see 'https://***@host' now");
        assert_eq!(redact("'https://host/x'"), "'https://host/x'");
        assert_eq!(redact("'https://h' by a@b.com"), "'https://h' by a@b.com");
        assert_eq!(
            redact("\"https://host\" and 'https://h'"),
            "\"https://host\" and 'https://h'"
        );
    }

    /// The next `://` ends a URL's authority, so a URL quoted right after another is read as one
    /// and its password hidden.
    #[test]
    fn redact_hides_the_password_of_a_url_quoted_right_after_another() {
        assert_eq!(
            redact("[\"https://a.example\",\"https://u:p@b.example\"]"),
            "[\"https://a.example\",\"https://***@b.example\"]"
        );
        assert_eq!(
            redact("['https://x@a','https://u:p@b']"),
            "['https://***@a','https://***@b']"
        );
    }

    /// A URL that follows another, with an `@` between them and no `/`, `?`, `#` or whitespace,
    /// is still read as a URL: the first one's authority never takes in the second's `://`.
    #[test]
    fn redact_hides_the_password_of_a_url_after_an_at_sign_and_another_url() {
        for (text, kept) in [
            ("{\"a\":\"https://h\",\"b\":\"x@y,https://u:p@z/\"}", "@z/"),
            (
                "[\"https://a.example\",\"ops@x.io;https://u:hunter2@b.example/r\"]",
                "@b.example/r",
            ),
            ("'https://h',bot@x,https://u:p@y/", "@y/"),
            ("\"https://a\"@x,https://u:p@h/r", "@h/r"),
            (
                "url=\"https://a\",user=bob@corp,remote=https://bob:tok@github.com/o/r",
                "@github.com/o/r",
            ),
            ("https://x@a,https://u:p@b/r", "@b/r"),
        ] {
            let shown = redact(text);
            for secret in ["u:p", "hunter2", "bob:tok"] {
                assert!(!shown.contains(secret), "{text} → {shown}");
            }
            assert!(
                shown.contains(&format!("https://***{kept}")),
                "{text} → {shown}"
            );
        }
    }

    /// A quote before the last `@` may be in the password, so it is hidden with it. Text after a
    /// quoted URL, up to an `@` with no `/`, `?`, `#` or whitespace before it, is hidden too.
    #[test]
    fn redact_hides_up_to_an_at_sign_after_a_quoted_url() {
        assert_eq!(
            redact("{\"url\":\"https://h\",\"by\":\"a@b\"}"),
            "{\"url\":\"https://***@b\"}"
        );
        assert_eq!(redact("'https://h'x@y"), "'https://***@y");
        assert_eq!(redact("'https://u@h',x@y/r"), "'https://***@y/r");
    }

    #[test]
    fn the_login_rule_gives_the_limit_and_is_what_a_refusal_says() {
        assert!(
            LOGIN_RULE.contains(&format!("at most {LOGIN_MAX} characters")),
            "{LOGIN_RULE}"
        );
        let refused = set_from(
            &MemorySecrets::default(),
            "github:bad/name",
            "x\n".as_bytes(),
        );
        let text = refused.unwrap_err().to_string();
        assert!(text.contains(LOGIN_RULE), "{text}");
    }

    #[test]
    fn a_list_holds_a_login_whatever_its_case_and_only_whole() {
        let logins = ["Octocat".to_owned(), "softfac-bot".to_owned()];
        assert!(lists_login(&logins, "octocat"));
        assert!(lists_login(&logins, "SOFTFAC-BOT"));
        assert!(!lists_login(&logins, "octo"));
        assert!(!lists_login(&[], "octocat"));
    }

    #[test]
    fn is_login_takes_39_characters_and_refuses_40() {
        assert!(is_login(&"a".repeat(39)));
        assert!(!is_login(&"a".repeat(40)));
    }

    #[test]
    fn set_from_refuses_a_40_hex_login_before_reading_stdin() {
        struct NoRead;
        impl io::Read for NoRead {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("stdin was read");
            }
        }
        let (_dir, secrets) = file();
        let name = format!(
            "{GITHUB_PREFIX}{}",
            "0123456789abcdef".repeat(3).get(..40).unwrap()
        );
        let result = set_from(&secrets, &name, io::BufReader::new(NoRead));
        assert!(matches!(result, Err(SetError::UnknownName)), "{result:?}");
        assert_eq!(secrets.names().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_secret_set_is_got_back() {
        let (_dir, secrets) = file();
        assert_eq!(secrets.get("gateway").unwrap(), None);
        secrets.set("gateway", "sk-one").unwrap();
        secrets.set("management", "sk-two").unwrap();
        secrets.set("gateway", "sk-three").unwrap();
        assert_eq!(secrets.get("gateway").unwrap().as_deref(), Some("sk-three"));
        assert_eq!(
            secrets.get("management").unwrap().as_deref(),
            Some("sk-two")
        );
    }

    #[test]
    fn the_file_is_created_0600() {
        let (dir, secrets) = file();
        secrets.set("gateway", "sk-one").unwrap();
        assert_eq!(mode(&dir.path().join("secrets.json")), 0o600);
    }

    #[test]
    fn the_file_is_created_0600_whatever_mode_a_leftover_temporary_file_had() {
        let (dir, secrets) = file();
        let leftover = dir.path().join("secrets.json.tmp");
        fs::write(&leftover, "{}").unwrap();
        fs::set_permissions(&leftover, fs::Permissions::from_mode(0o644)).unwrap();
        secrets.set("gateway", "sk-one").unwrap();
        assert_eq!(mode(&dir.path().join("secrets.json")), 0o600);
    }

    #[test]
    fn a_file_others_can_read_or_write_is_refused_at_read() {
        for wider in [0o640, 0o604, 0o620, 0o602, 0o644] {
            let (dir, secrets) = file();
            secrets.set("gateway", "sk-one").unwrap();
            let path = dir.path().join("secrets.json");
            fs::set_permissions(&path, fs::Permissions::from_mode(wider)).unwrap();
            let error = secrets.get("gateway").unwrap_err();
            assert!(
                matches!(error, SecretsError::TooOpen { .. }),
                "{wider:o}: {error}"
            );
            assert!(error.to_string().contains("0600"), "{error}");
            assert!(secrets.set("other", "x").is_err(), "{wider:o}: set");
        }
    }

    #[test]
    fn an_unreadable_file_names_no_secret_in_its_error() {
        let (dir, secrets) = file();
        secrets.set("gateway", "sk-one").unwrap();
        let path = dir.path().join("secrets.json");
        // serde_json quotes a string of the wrong type in its error.
        let leaked = "\"sk-leaked\"";
        assert!(
            serde_json::from_str::<BTreeMap<String, String>>(leaked)
                .unwrap_err()
                .to_string()
                .contains("sk-leaked")
        );
        fs::write(&path, leaked).unwrap();
        let error = secrets.get("gateway").unwrap_err();
        assert!(!error.to_string().contains("sk-leaked"), "{error}");
        assert!(!format!("{error:?}").contains("sk-leaked"), "{error:?}");
    }

    #[test]
    fn a_missing_directory_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/secrets.json");
        FileSecrets::new(&path).set("gateway", "sk-one").unwrap();
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn two_stores_over_one_file_lose_none_of_each_others_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let writers: Vec<_> = (0..4)
            .map(|w| {
                let path = path.clone();
                std::thread::spawn(move || {
                    // Each writer is its own store, as the daemon and `foundryd join` are.
                    let secrets = FileSecrets::new(path);
                    for i in 0..25 {
                        secrets.set(&format!("w{w}-{i}"), "x").unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let secrets = FileSecrets::new(&path);
        for w in 0..4 {
            for i in 0..25 {
                assert!(
                    secrets.get(&format!("w{w}-{i}")).unwrap().is_some(),
                    "w{w}-{i}"
                );
            }
        }
    }

    #[test]
    fn two_stores_updating_one_secret_at_once_lose_no_update() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let writers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let secrets = FileSecrets::new(path);
                    for _ in 0..25 {
                        let add_one = |count: Option<String>| {
                            let count: u32 = count.map_or(0, |c| c.parse().unwrap());
                            Some((count + 1).to_string())
                        };
                        secrets.update("count", Box::new(add_one)).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let count = FileSecrets::new(&path).get("count").unwrap();
        assert_eq!(count.as_deref(), Some("100"));
    }

    #[test]
    fn an_update_that_sets_nothing_leaves_the_store_as_it_was() {
        let (dir, secrets) = file();
        secrets
            .update(
                "gateway",
                Box::new(|value| {
                    assert_eq!(value, None);
                    None
                }),
            )
            .unwrap();
        assert!(!dir.path().join("secrets.json").exists());
        secrets.set("gateway", "sk-one").unwrap();
        secrets
            .update(
                "gateway",
                Box::new(|value| {
                    assert_eq!(value.as_deref(), Some("sk-one"));
                    None
                }),
            )
            .unwrap();
        assert_eq!(secrets.get("gateway").unwrap().as_deref(), Some("sk-one"));
    }

    #[test]
    fn a_lock_held_past_the_wait_gives_locked_and_changes_nothing() {
        let (dir, secrets) = file();
        secrets.set("gateway", "sk-one").unwrap();
        let held = lock_file(&dir.path().join("secrets.json.lock"), LOCK_WAIT).unwrap();
        let started = Instant::now();
        let failed = secrets.update("gateway", Box::new(|_| Some("sk-two".into())));
        assert!(started.elapsed() >= LOCK_WAIT);
        let error = failed.unwrap_err();
        assert!(matches!(error, SecretsError::Locked { .. }), "{error:?}");
        assert!(!error.to_string().contains("sk-"), "{error}");
        drop(held);
        assert_eq!(secrets.get("gateway").unwrap().as_deref(), Some("sk-one"));
    }

    #[test]
    fn a_waiter_behind_holders_that_keep_taking_the_lock_waits_on() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.lock");
        let held = lock_file(&path, LOCK_WAIT).unwrap();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| lock_file(&path, Duration::from_millis(500)).map(drop));
            // Past the wait in all, but each step stamps the lock as a new holder taking it does.
            for _ in 0..8 {
                std::thread::sleep(Duration::from_millis(200));
                held.set_modified(SystemTime::now()).unwrap();
            }
            drop(held);
            waiting.join().unwrap().unwrap();
        });
    }

    #[test]
    fn taking_the_lock_stamps_it_as_progress_for_waiters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.lock");
        drop(lock_file(&path, LOCK_WAIT).unwrap());
        let first = fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        drop(lock_file(&path, LOCK_WAIT).unwrap());
        assert_ne!(fs::metadata(&path).unwrap().modified().unwrap(), first);
    }

    #[test]
    fn a_lock_let_go_within_the_wait_is_taken() {
        let (dir, secrets) = file();
        let held = lock_file(&dir.path().join("secrets.json.lock"), LOCK_WAIT).unwrap();
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        secrets.set("gateway", "sk-one").unwrap();
        letting_go.join().unwrap();
        assert_eq!(secrets.get("gateway").unwrap().as_deref(), Some("sk-one"));
    }

    #[test]
    fn the_in_memory_fake_updates_what_it_holds() {
        let secrets = MemorySecrets::default();
        secrets.update("n", Box::new(|_| Some("1".into()))).unwrap();
        secrets
            .update("n", Box::new(|n| Some(format!("{}2", n.unwrap()))))
            .unwrap();
        secrets.update("n", Box::new(|_| None)).unwrap();
        assert_eq!(secrets.get("n").unwrap().as_deref(), Some("12"));
    }

    #[test]
    fn the_in_memory_fake_keeps_what_is_set() {
        let secrets = MemorySecrets::default();
        assert_eq!(secrets.get("gateway").unwrap(), None);
        secrets.set("gateway", "sk-one").unwrap();
        assert_eq!(secrets.get("gateway").unwrap().as_deref(), Some("sk-one"));
    }

    /// Touches the real keychain, which may ask a person to allow it: a background service
    /// cannot answer that, so this runs only by hand.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn the_keychain_reads_what_a_keychain_era_release_stored() {
        use security_framework::passwords::{delete_generic_password, set_generic_password};
        let keychain = Keychain {
            service: "foundry-test",
        };
        let name = format!("probe-{}", uuid::Uuid::new_v4());
        assert_eq!(keychain.read(&name).unwrap(), None);
        set_generic_password("foundry-test", &name, b"sk-one").unwrap();
        assert_eq!(keychain.read(&name).unwrap().as_deref(), Some("sk-one"));
        delete_generic_password("foundry-test", &name).unwrap();
    }

    /// The store every machine uses is `secrets.json` under home. The file exists before the
    /// call, so on macOS nothing is moved and the real keychain is never touched.
    #[test]
    fn this_machine_keeps_secrets_in_secrets_json_under_home() {
        let dir = tempfile::tempdir().unwrap();
        let held = FileSecrets::new(dir.path().join("secrets.json"));
        held.set("gateway", "sk-one").unwrap();
        let store = for_this_machine(dir.path()).unwrap();
        assert_eq!(store.get("gateway").unwrap().as_deref(), Some("sk-one"));
        store.set("gateway-management", "sk-two").unwrap();
        assert_eq!(
            held.get("gateway-management").unwrap().as_deref(),
            Some("sk-two")
        );
    }

    /// On macOS as on Linux, a `secrets.json` others can read or write is refused at read.
    #[test]
    fn this_machine_refuses_a_secrets_json_others_can_read() {
        for wider in [0o640, 0o604, 0o644] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("secrets.json");
            FileSecrets::new(&path).set("gateway", "sk-one").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(wider)).unwrap();
            let store = for_this_machine(dir.path()).unwrap();
            let error = store.get("gateway").unwrap_err();
            assert!(
                matches!(error, SecretsError::TooOpen { .. }),
                "{wider:o}: {error}"
            );
        }
    }

    /// A keychain stand-in whose reads of `failing` fail, as a denied keychain prompt does.
    struct Denying {
        inner: MemorySecrets,
        failing: &'static str,
    }

    impl Denying {
        fn reads(inner: MemorySecrets, failing: &'static str) -> Self {
            Self { inner, failing }
        }
    }

    impl OldStore for Denying {
        fn read(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == self.failing {
                return Err(SecretsError::Keychain {
                    action: "read",
                    name: name.to_owned(),
                    reason: "denied".into(),
                });
            }
            OldStore::read(&self.inner, name)
        }
    }

    /// The names are the ones `join` and the gateway keep their secrets under.
    #[test]
    fn the_names_copied_are_the_four_foundry_stores() {
        assert_eq!(
            KEYCHAIN_NAMES,
            ["machine", "machine-keys", "gateway", "gateway-management"]
        );
    }

    fn old_store(names: &[&str]) -> MemorySecrets {
        let old = MemorySecrets::default();
        for name in names {
            Secrets::set(&old, name, &format!("value-of-{name}")).unwrap();
        }
        old
    }

    fn held_in(old: &MemorySecrets) -> Vec<String> {
        old.lock().keys().cloned().collect()
    }

    /// The move only copies: a keychain-era release, after a rollback or a go-back by hand,
    /// must still find its identity and keys in the keychain.
    #[test]
    fn the_move_copies_all_four_secrets_and_leaves_the_keychain_as_it_was() {
        let (dir, new) = file();
        let old = old_store(&KEYCHAIN_NAMES);
        Secrets::set(&old, "unrelated", "kept").unwrap();
        move_secrets(&old, &new).unwrap();
        for name in KEYCHAIN_NAMES {
            let expected = format!("value-of-{name}");
            assert_eq!(
                new.get(name).unwrap().as_deref(),
                Some(&*expected),
                "{name}"
            );
        }
        let mut all = KEYCHAIN_NAMES.map(str::to_owned).to_vec();
        all.push("unrelated".into());
        all.sort();
        assert_eq!(held_in(&old), all);
        assert_eq!(new.get("unrelated").unwrap(), None);
        assert_eq!(mode(&dir.path().join("secrets.json")), 0o600);
    }

    #[test]
    fn the_move_takes_only_the_secrets_the_keychain_holds() {
        let (_dir, new) = file();
        let old = old_store(&["machine", GATEWAY]);
        move_secrets(&old, &new).unwrap();
        assert_eq!(
            new.get("machine").unwrap().as_deref(),
            Some("value-of-machine")
        );
        assert_eq!(
            new.get(GATEWAY).unwrap().as_deref(),
            Some("value-of-gateway")
        );
        assert_eq!(new.get("machine-keys").unwrap(), None);
        assert_eq!(new.get(GATEWAY_MANAGEMENT).unwrap(), None);
        assert_eq!(held_in(&old), ["gateway", "machine"]);
    }

    #[test]
    fn the_move_writes_no_file_when_the_keychain_holds_none() {
        let (dir, new) = file();
        move_secrets(&MemorySecrets::default(), &new).unwrap();
        assert!(!dir.path().join("secrets.json").exists());
    }

    #[test]
    fn a_failed_read_moves_nothing_and_names_the_secret_not_its_value() {
        for failing in KEYCHAIN_NAMES {
            let (dir, new) = file();
            let old = Denying::reads(old_store(&KEYCHAIN_NAMES), failing);
            let error = move_secrets(&old, &new).unwrap_err();
            assert!(error.to_string().contains(failing), "{error}");
            assert!(!error.to_string().contains("value-of-"), "{error}");
            assert!(!dir.path().join("secrets.json").exists(), "{failing}");
            assert_eq!(
                held_in(&old.inner),
                held_in(&old_store(&KEYCHAIN_NAMES)),
                "{failing}"
            );
        }
    }

    #[test]
    fn an_existing_secrets_json_is_left_alone_and_stops_the_move() {
        let (dir, new) = file();
        new.set(GATEWAY, "sk-file").unwrap();
        let before = fs::read(dir.path().join("secrets.json")).unwrap();
        let old = old_store(&KEYCHAIN_NAMES);
        move_secrets(&old, &new).unwrap();
        assert_eq!(fs::read(dir.path().join("secrets.json")).unwrap(), before);
        assert_eq!(held_in(&old), held_in(&old_store(&KEYCHAIN_NAMES)));
    }

    #[test]
    fn the_move_makes_a_missing_data_directory_private() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        let new = FileSecrets::new(home.join("secrets.json"));
        move_secrets(&old_store(&[GATEWAY]), &new).unwrap();
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&home.join("secrets.json")), 0o600);
    }

    #[test]
    fn a_failed_write_gives_the_error_and_leaves_the_keychain_as_it_was() {
        let (dir, new) = file();
        // A directory where the temporary file goes: removing it fails, so the write does.
        fs::create_dir(dir.path().join("secrets.json.tmp")).unwrap();
        let old = old_store(&KEYCHAIN_NAMES);
        assert!(move_secrets(&old, &new).is_err());
        assert!(!dir.path().join("secrets.json").exists());
        assert_eq!(held_in(&old), held_in(&old_store(&KEYCHAIN_NAMES)));
    }

    #[test]
    fn the_move_waits_on_the_secrets_lock_and_moves_nothing_while_another_holds_it() {
        let (dir, new) = file();
        let held = lock_file(&dir.path().join("secrets.json.lock"), LOCK_WAIT).unwrap();
        let old = old_store(&KEYCHAIN_NAMES);
        let started = Instant::now();
        let error = move_secrets(&old, &new).unwrap_err();
        assert!(started.elapsed() >= LOCK_WAIT);
        assert!(matches!(error, SecretsError::Locked { .. }), "{error:?}");
        assert!(!dir.path().join("secrets.json").exists());
        drop(held);
    }

    #[test]
    fn opening_with_a_keychain_and_no_file_copies_its_secrets_into_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let old = old_store(&KEYCHAIN_NAMES);
        let store = open(dir.path(), Some(&old)).unwrap();
        assert_eq!(
            store.get("machine").unwrap().as_deref(),
            Some("value-of-machine")
        );
        let file = FileSecrets::new(dir.path().join("secrets.json"));
        assert_eq!(
            file.get("machine-keys").unwrap().as_deref(),
            Some("value-of-machine-keys")
        );
    }

    /// The daemon, `join` and `secret set` all stop on this error rather than start with an
    /// empty store and make a new identity.
    #[test]
    fn opening_when_a_keychain_read_fails_gives_the_error_and_writes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let old = Denying::reads(old_store(&KEYCHAIN_NAMES), "machine");
        let error = match open(dir.path(), Some(&old)) {
            Ok(_) => panic!("opened a store although the keychain read failed"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("machine"), "{error}");
        assert!(!dir.path().join("secrets.json").exists());
    }

    #[test]
    fn opening_with_no_keychain_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = open(dir.path(), None).unwrap();
        assert_eq!(store.get("machine").unwrap(), None);
        assert!(!dir.path().join("secrets.json").exists());
    }

    /// A keychain stand-in that must not be read at all.
    struct Untouchable;

    impl OldStore for Untouchable {
        fn read(&self, name: &str) -> Result<Option<String>, SecretsError> {
            panic!("{name} was read from the keychain");
        }
    }

    /// `dir` with an update on trial, as `update.json` records one.
    fn on_trial(dir: &Path) {
        fs::write(
            dir.join("update.json"),
            r#"{"trial": {"version": "0.2.0", "previous": "0.1.0", "starts": 1}}"#,
        )
        .unwrap();
    }

    /// No copy is made during a trial, so an automatic rollback never leaves an older release
    /// on a keychain that the file has moved on from.
    #[test]
    fn during_a_trial_the_keychain_is_never_read_and_the_open_is_refused_with_no_file() {
        let dir = tempfile::tempdir().unwrap();
        on_trial(dir.path());

        let error = open(dir.path(), Some(&Untouchable))
            .err()
            .expect("no copy during a trial");

        assert!(matches!(error, SecretsError::NotMoved), "{error}");
        assert!(!dir.path().join("secrets.json").exists());
    }

    #[test]
    fn during_a_trial_the_file_an_earlier_copy_made_is_used() {
        let dir = tempfile::tempdir().unwrap();
        on_trial(dir.path());
        FileSecrets::new(dir.path().join("secrets.json"))
            .set(GATEWAY, "sk-copied")
            .unwrap();

        let store = open(dir.path(), Some(&Untouchable)).unwrap();

        assert_eq!(store.get(GATEWAY).unwrap().as_deref(), Some("sk-copied"));
    }

    /// A machine with no keychain, such as Linux, takes its updates with no file yet.
    #[test]
    fn during_a_trial_a_machine_with_no_keychain_opens_with_no_file() {
        let dir = tempfile::tempdir().unwrap();
        on_trial(dir.path());

        let store = open(dir.path(), None).unwrap();

        assert_eq!(store.get("machine").unwrap(), None);
        assert!(!dir.path().join("secrets.json").exists());
    }

    /// When it cannot tell whether a trial is on, it does not copy.
    #[test]
    fn an_unreadable_update_state_refuses_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("update.json"), "not json").unwrap();

        let error = open(dir.path(), Some(&Untouchable))
            .err()
            .expect("no copy when the trial cannot be read");

        assert!(matches!(error, SecretsError::NotMoved), "{error}");
    }

    /// A keychain-era release's keychain writes hold `secrets.lock`, so the copy waits on it.
    #[test]
    fn the_copy_waits_on_the_keychain_era_lock_and_copies_nothing_while_another_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let held = lock_file(&dir.path().join("secrets.lock"), LOCK_WAIT).unwrap();

        let error = open(dir.path(), Some(&old_store(&KEYCHAIN_NAMES)))
            .err()
            .expect("the lock is held");

        assert!(matches!(error, SecretsError::Locked { .. }), "{error:?}");
        assert!(!dir.path().join("secrets.json").exists());
        drop(held);
    }

    /// `foundryd secret set` can run before the first `foundryd run`, which refuses a data
    /// directory other users can reach.
    #[test]
    fn a_set_makes_a_missing_data_directory_private() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("a/home");
        FileSecrets::new(home.join("secrets.json"))
            .set("gateway", "sk-one")
            .unwrap();
        assert_eq!(mode(&home), 0o700);
        assert_eq!(mode(&parent.path().join("a")), 0o700);
    }

    #[test]
    fn only_the_exact_word_file_skips_the_keychain() {
        use std::ffi::OsStr;
        assert!(skips_keychain(Some(OsStr::new("file")), true));
        for choice in [None, Some(OsStr::new("keychain")), Some(OsStr::new("File"))] {
            assert!(!skips_keychain(choice, true), "{choice:?}");
        }
    }

    /// A release build has no override, so a variable copied from the tests into a service
    /// file cannot stop a Mac moving its identity and keys out of the keychain.
    #[test]
    fn a_release_build_ignores_foundry_secrets() {
        use std::ffi::OsStr;
        for choice in [None, Some(OsStr::new("file"))] {
            assert!(!skips_keychain(choice, false), "{choice:?}");
        }
    }

    /// `FOUNDRY_SECRETS=file` in a debug build, the one the tests run, skips the move.
    #[cfg(debug_assertions)]
    #[test]
    fn this_debug_build_takes_foundry_secrets() {
        use std::ffi::OsStr;
        assert!(skips_keychain(Some(OsStr::new("file")), OVERRIDE));
    }

    /// The same in a release build, which ignores it. CI runs this one with debug assertions off,
    /// as in a release build.
    #[cfg(not(debug_assertions))]
    #[test]
    fn this_release_build_ignores_foundry_secrets() {
        use std::ffi::OsStr;
        assert!(!OVERRIDE);
        assert!(!skips_keychain(Some(OsStr::new("file")), OVERRIDE));
    }

    /// What `set_from` stored under `name`, read back from a file store.
    fn stored(secrets: &FileSecrets, name: &str) -> Option<String> {
        secrets.get(name).unwrap()
    }

    #[test]
    fn set_from_stores_the_line_without_its_newline() {
        let (_dir, secrets) = file();
        set_from(&secrets, GATEWAY, "sk-one\n".as_bytes()).unwrap();
        set_from(&secrets, GATEWAY_MANAGEMENT, "sk-two\r\n".as_bytes()).unwrap();
        assert_eq!(stored(&secrets, "gateway").as_deref(), Some("sk-one"));
        assert_eq!(
            stored(&secrets, "gateway-management").as_deref(),
            Some("sk-two")
        );
    }

    #[test]
    fn set_from_keeps_only_the_first_line() {
        let (_dir, secrets) = file();
        set_from(&secrets, GATEWAY, "sk-one\nsk-two\n".as_bytes()).unwrap();
        assert_eq!(stored(&secrets, "gateway").as_deref(), Some("sk-one"));
    }

    #[test]
    fn set_from_refuses_an_empty_value_and_stores_nothing() {
        let (_dir, secrets) = file();
        for input in ["", "\n", "\r\n"] {
            let error = set_from(&secrets, GATEWAY, input.as_bytes()).unwrap_err();
            assert!(error.to_string().contains("no value on stdin"), "{error}");
        }
        assert_eq!(stored(&secrets, "gateway"), None);
    }

    #[test]
    fn set_from_refuses_a_blank_or_control_value_and_stores_nothing() {
        let (_dir, secrets) = file();
        for name in [GATEWAY, "github:octocat", VIMS] {
            for (input, blank) in [("   \n", true), ("a\tb\n", false), ("a\0b\n", false)] {
                let error = set_from(&secrets, name, input.as_bytes()).unwrap_err();
                match (&error, blank) {
                    (SetError::Store(StoreError::Blank), true)
                    | (SetError::Store(StoreError::Control), false) => {}
                    _ => panic!("{name} {input:?}: {error:?}"),
                }
                let text = error.to_string();
                assert!(blank || !text.contains(input.trim()), "{text}");
                assert_eq!(stored(&secrets, name), None, "{name} {input:?}");
            }
        }
    }

    #[test]
    fn set_from_names_why_the_store_failed() {
        let (dir, secrets) = file();
        secrets.set(GATEWAY, "sk-one").unwrap();
        let path = dir.path().join("secrets.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let error = set_from(&secrets, GATEWAY, "sk-new-value\n".as_bytes()).unwrap_err();
        assert!(matches!(error, SetError::Secrets(_)), "{error:?}");
        let text = error.to_string();
        assert!(text.contains("644") && text.contains("0600"), "{text}");
        assert!(!text.contains("sk-new-value"), "{text}");
    }

    #[test]
    fn set_from_refuses_any_other_name_and_stores_nothing() {
        let (_dir, secrets) = file();
        for name in [
            "machine",
            "machine-keys",
            "other",
            "Vims",
            "vims:me",
            "vims-token",
        ] {
            let error = set_from(&secrets, name, "x\n".as_bytes()).unwrap_err();
            let text = error.to_string();
            assert!(!text.contains(name), "{text}");
            assert!(text.contains("gateway-management"), "{text}");
            assert_eq!(stored(&secrets, name), None);
        }
    }

    #[test]
    fn set_from_refuses_a_bad_name_before_it_reads_stdin() {
        struct Unreadable;
        impl io::Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("stdin was read");
            }
        }
        let secrets = MemorySecrets::default();
        let input = io::BufReader::new(Unreadable);
        assert!(set_from(&secrets, "machine", input).is_err());
    }

    #[test]
    fn set_from_stores_the_vims_token() {
        let (_dir, secrets) = file();
        set_from(&secrets, VIMS, "vims_tok\n".as_bytes()).unwrap();
        assert_eq!(VIMS, "vims");
        assert_eq!(stored(&secrets, "vims").as_deref(), Some("vims_tok"));
    }

    #[test]
    fn the_refusal_of_an_unknown_name_names_vims() {
        let (_dir, secrets) = file();
        let error = set_from(&secrets, "other", "x\n".as_bytes()).unwrap_err();
        assert!(error.to_string().contains(", vims and github:"), "{error}");
    }

    #[test]
    fn set_from_accepts_a_github_login() {
        let (_dir, secrets) = file();
        for login in ["octocat", "a-b-1", "A9"] {
            let name = format!("github:{login}");
            set_from(&secrets, &name, "ghp_x\n".as_bytes()).unwrap();
            assert_eq!(stored(&secrets, &name).as_deref(), Some("ghp_x"), "{name}");
        }
    }

    #[test]
    fn set_from_refuses_a_bad_login_before_it_reads_stdin() {
        struct Unreadable;
        impl io::Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("stdin was read");
            }
        }
        let (_dir, secrets) = file();
        for name in [
            "github:bad/name",
            "github:",
            "github:\u{fc}",
            "github:a b",
            "github-default",
        ] {
            let input = io::BufReader::new(Unreadable);
            let error = set_from(&secrets, name, input).unwrap_err();
            assert!(matches!(error, SetError::UnknownName), "{name}");
            assert!(error.to_string().contains("github:<login>"), "{error}");
            if name != "github:" {
                assert!(!error.to_string().contains(name), "{error}");
            }
            assert_eq!(stored(&secrets, name), None, "{name}");
        }
        assert!(secrets.names().unwrap().is_empty());
    }

    #[test]
    fn names_lists_what_was_set_sorted_and_no_value() {
        let (_dir, secrets) = file();
        assert!(secrets.names().unwrap().is_empty());
        secrets.set("gateway", "value-one").unwrap();
        secrets.set("github:octocat", "value-two").unwrap();
        secrets.set("github:alice", "value-three").unwrap();
        let names = secrets.names().unwrap();
        assert_eq!(names, ["gateway", "github:alice", "github:octocat"]);
        let text = names.join(" ");
        assert!(!text.contains("value-"), "{text}");
    }

    #[test]
    fn names_of_an_open_file_is_an_error_not_an_empty_list() {
        let (dir, secrets) = file();
        secrets.set("gateway", "sk-one").unwrap();
        let path = dir.path().join("secrets.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            secrets.names().unwrap_err(),
            SecretsError::TooOpen { .. }
        ));
    }

    #[test]
    fn the_in_memory_fake_lists_its_names() {
        let secrets = MemorySecrets::default();
        secrets.set("b", "1").unwrap();
        secrets.set("a", "2").unwrap();
        assert_eq!(secrets.names().unwrap(), ["a", "b"]);
    }

    #[test]
    fn github_logins_lists_only_valid_github_names() {
        let (_dir, secrets) = file();
        for name in [
            "gateway",
            "github:zed",
            "github:octocat",
            "github:bad/name",
            "github:",
            "github-default",
        ] {
            secrets.set(name, "v").unwrap();
        }
        assert_eq!(github_logins(&secrets).unwrap(), ["octocat", "zed"]);
    }

    #[test]
    fn github_token_gets_the_token_and_none_for_unset_or_invalid() {
        let (_dir, secrets) = file();
        secrets.set("github:octocat", "ghp_tok").unwrap();
        secrets.set("github:bad/name", "ghp_other").unwrap();
        assert_eq!(
            github_token(&secrets, "octocat").unwrap().as_deref(),
            Some("ghp_tok")
        );
        assert_eq!(github_token(&secrets, "nobody").unwrap(), None);
        assert_eq!(github_token(&secrets, "bad/name").unwrap(), None);
        assert_eq!(github_token(&secrets, "").unwrap(), None);
    }

    #[test]
    fn github_default_is_none_until_stored_then_the_login() {
        let (_dir, secrets) = file();
        assert_eq!(github_default(&secrets), None);
        secrets.set(GITHUB_DEFAULT, "octocat").unwrap();
        assert_eq!(github_default(&secrets).as_deref(), Some("octocat"));
    }

    #[test]
    fn github_default_is_none_for_a_stored_value_that_is_no_login() {
        let (_dir, secrets) = file();
        for value in ["bad/name", "", "ghp_a b"] {
            secrets.set(GITHUB_DEFAULT, value).unwrap();
            assert_eq!(github_default(&secrets), None, "{value:?}");
        }
    }

    #[test]
    fn github_default_is_not_a_name_secret_set_takes() {
        let (_dir, secrets) = file();
        assert!(set_from(&secrets, GITHUB_DEFAULT, "octocat\n".as_bytes()).is_err());
        assert_eq!(stored(&secrets, GITHUB_DEFAULT), None);
    }

    /// A store whose every read fails.
    struct CannotGet;
    impl Secrets for CannotGet {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: "secrets.json".into(),
            })
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
    }

    #[test]
    fn try_github_default_gives_the_login_none_for_no_login_and_the_error_of_a_failed_read() {
        let (_dir, secrets) = file();
        assert_eq!(try_github_default(&secrets).unwrap(), None);
        secrets.set(GITHUB_DEFAULT, "octocat").unwrap();
        assert_eq!(
            try_github_default(&secrets).unwrap().as_deref(),
            Some("octocat")
        );
        for value in ["bad/name", "", "ghp_a b"] {
            secrets.set(GITHUB_DEFAULT, value).unwrap();
            assert_eq!(try_github_default(&secrets).unwrap(), None, "{value:?}");
        }
        assert!(matches!(
            try_github_default(&CannotGet),
            Err(SecretsError::Unreadable { .. })
        ));
        assert_eq!(github_default(&CannotGet), None);
    }

    #[test]
    fn hide_known_hides_the_gateway_keys_and_every_github_token() {
        let (_dir, secrets) = file();
        secrets.set(GATEWAY, "gw-key-1").unwrap();
        secrets.set(GATEWAY_MANAGEMENT, "gm-key-2").unwrap();
        // The shorter token sorts first by name, so only the longest-first order hides both.
        secrets.set("github:alice", "ghp_abc").unwrap();
        secrets.set("github:zed", "ghp_abcdef").unwrap();
        let text = "a gw-key-1 b gm-key-2 c ghp_abc d ghp_abcdef e";
        assert_eq!(hide_known(text, &secrets), "a *** b *** c *** d *** e");
    }

    #[test]
    fn hide_known_hides_the_vims_token() {
        let (_dir, secrets) = file();
        secrets.set(VIMS, "vims-key-3").unwrap();
        assert_eq!(hide_known("a vims-key-3 b", &secrets), "a *** b");
    }

    #[test]
    fn hide_known_hides_the_notify_webhook() {
        let (_dir, secrets) = file();
        let url = "https://hooks.example/services/T0/hook-path-9";
        secrets.set(NOTIFY_WEBHOOK, url).unwrap();
        assert_eq!(hide_known(&format!("a {url} b"), &secrets), "a *** b");
    }

    #[test]
    fn hide_known_hides_a_token_stored_under_a_name_that_is_no_login() {
        let (_dir, secrets) = file();
        secrets.set("github:bad/name", "ghp_odd_name").unwrap();
        assert_eq!(
            hide_known("carrying ghp_odd_name", &secrets),
            "carrying ***"
        );
    }

    /// A store that implements only what the trait requires.
    struct CannotList;
    impl Secrets for CannotList {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
    }

    /// A store that lists its names and reads each one, but cannot be read whole.
    struct CannotReadWhole;
    impl Secrets for CannotReadWhole {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            Ok(())
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            Ok(())
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            Ok(vec!["github:octocat".into()])
        }
        fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: "secrets.json".into(),
            })
        }
    }

    #[test]
    fn a_text_hidden_with_no_store_to_read_is_none_and_the_placeholder_itself_was_read() {
        assert_eq!(
            if_read("carrying ghp_x", HIDDEN_UNREADABLE.to_owned()),
            None
        );
        assert_eq!(
            if_read("carrying ghp_x", "carrying ***".to_owned()),
            Some("carrying ***".to_owned())
        );
        assert_eq!(
            if_read(HIDDEN_UNREADABLE, HIDDEN_UNREADABLE.to_owned()),
            Some(HIDDEN_UNREADABLE.to_owned())
        );
    }

    #[test]
    fn hide_known_fails_closed_when_the_store_cannot_be_read_whole() {
        assert_eq!(
            hide_known("carrying ghp_x", &CannotReadWhole),
            HIDDEN_UNREADABLE
        );
    }

    /// The in-memory store, read only whole: reading one secret, or the names alone, panics.
    #[derive(Default)]
    struct WholeOnly {
        inner: MemorySecrets,
        reads: AtomicUsize,
    }
    impl Secrets for WholeOnly {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            panic!("{name} was read on its own");
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            panic!("the names were listed on their own");
        }
        fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.inner.entries()
        }
    }

    #[test]
    fn hide_known_reads_the_store_once_per_call() {
        let secrets = WholeOnly::default();
        secrets.set(GATEWAY, "gw-key-1").unwrap();
        secrets.set(GATEWAY_MANAGEMENT, "gm-key-2").unwrap();
        secrets.set("github:alice", "ghp_one").unwrap();
        secrets.set("github:zed", "ghp_two").unwrap();
        secrets.set("machine", "machine-own").unwrap();
        let text = "gw-key-1 gm-key-2 ghp_one ghp_two machine-own";
        assert_eq!(hide_known(text, &secrets), "*** *** *** *** machine-own");
        assert_eq!(secrets.reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_store_that_cannot_list_fails_closed() {
        assert!(CannotList.names().is_err());
        assert_eq!(hide_known("carrying ghp_x", &CannotList), HIDDEN_UNREADABLE);
        assert!(github_logins(&CannotList).is_err());
    }

    #[test]
    fn hide_known_hides_a_token_set_after_the_store_was_opened() {
        let (dir, daemon) = file();
        daemon.set(GATEWAY, "gw-key-1").unwrap();
        let text = "pushing with ghp_late now";
        assert_eq!(hide_known(text, &daemon), text);
        let cli = FileSecrets::new(dir.path().join("secrets.json"));
        set_from(&cli, "github:octocat", "ghp_late\n".as_bytes()).unwrap();
        assert_eq!(hide_known(text, &daemon), "pushing with *** now");
    }

    #[test]
    fn hide_known_leaves_a_commit_id_and_a_pull_request_url_alone() {
        let (_dir, secrets) = file();
        secrets.set("github:octocat", "ghp_abc").unwrap();
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let url = "https://github.com/original-solutions/foundry/pull/134";
        let text = format!("commit {commit} is in {url}");
        assert_eq!(commit.len(), 40);
        assert_eq!(hide_known(&text, &secrets), text);
    }

    #[test]
    fn hide_known_hides_a_url_password_as_redact_does() {
        let (_dir, secrets) = file();
        let text = "clone https://user:pw123@github.com/x/y.git";
        assert_eq!(hide_known(text, &secrets), redact(text));
        assert!(!hide_known(text, &secrets).contains("pw123"));
    }

    #[test]
    fn hide_known_with_an_empty_stored_value_hides_nothing() {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, "").unwrap();
        secrets.set("github:octocat", "").unwrap();
        assert_eq!(hide_known("plain text", &secrets), "plain text");
    }

    #[test]
    fn hide_known_with_an_unreadable_store_gives_the_fixed_text_never_the_input() {
        let logged = crate::test_log::Logged::everywhere();
        let (dir, secrets) = file();
        secrets.set("github:octocat", "ghp_unreadable").unwrap();
        let path = dir.path().join("secrets.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let text = "carrying ghp_unreadable";
        let hidden = hide_known(text, &secrets);
        assert_eq!(hidden, HIDDEN_UNREADABLE);
        assert!(!hidden.contains("ghp_unreadable"));
        let text = logged.text();
        assert!(text.contains("could not be read"), "{text}");
        assert!(!text.contains("ghp_unreadable"), "{text}");
    }

    /// A 40-character token, as a classic `ghp_` one is.
    const TOKEN: &str = "ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8";

    /// A store holding `TOKEN` for `octocat`.
    fn holding_token() -> MemorySecrets {
        let secrets = MemorySecrets::default();
        secrets.set("github:octocat", TOKEN).unwrap();
        secrets
    }

    /// `TOKEN` with `gap` after its 20th character, in a text with lines of its own around it,
    /// is hidden, and only that span is replaced.
    fn hidden_across(gap: &str) {
        let secrets = holding_token();
        let (head, tail) = TOKEN.split_at(20);
        let text = format!("before\r\n\tline\nexport T={head}{gap}{tail} # set\nafter\u{7}\n");
        assert_eq!(
            hide_known(&text, &secrets),
            "before\r\n\tline\nexport T=*** # set\nafter\u{7}\n",
            "{gap:?}"
        );
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_space() {
        hidden_across(" ");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_tab() {
        hidden_across("\t");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_line_feed() {
        hidden_across("\n");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_carriage_return() {
        hidden_across("\r");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_crlf() {
        hidden_across("\r\n");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_vertical_tab() {
        hidden_across("\u{b}");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_form_feed() {
        hidden_across("\u{c}");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_next_line() {
        hidden_across("\u{85}");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_bell() {
        hidden_across("\u{7}");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_zero_width_character() {
        hidden_across("\u{200b}");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_colour_sequence() {
        hidden_across("\u{1b}[31m");
    }

    #[test]
    fn hide_known_hides_a_token_split_by_the_other_gap_characters() {
        // DEL, the C0 and C1 controls, the bidi and zero-width ranges at both ends, and the
        // other whole escape sequences: an 8-bit CSI, a character set, a two-character escape
        // and an OSC hyperlink.
        for gap in [
            "\u{7f}",
            "\u{0}",
            "\u{1f}",
            "\u{80}",
            "\u{9f}",
            "\u{200f}",
            "\u{202a}",
            "\u{202e}",
            "\u{2066}",
            "\u{2069}",
            "\u{feff}",
            "\u{9b}1;32m",
            "\u{1b}(B",
            "\u{1b}7",
            "\u{1b}]8;;http://x\u{7}",
            "\u{1b}]8;;\u{1b}\\",
            "\u{1b}]8;;http://x\n\u{7}",
            "\u{1b}]0;t\tx\u{1b}\\",
            "\u{1b}[1 q",
            " \u{1b}[0m\n  ",
        ] {
            hidden_across(gap);
        }
    }

    #[test]
    fn hide_known_hides_a_token_with_two_gaps_inside_it() {
        let secrets = holding_token();
        let text = format!(
            "x {}\u{1b}[31m{}\u{1b}[0m{} y",
            &TOKEN[..10],
            &TOKEN[10..25],
            &TOKEN[25..]
        );
        assert_eq!(hide_known(&text, &secrets), "x *** y");
    }

    #[test]
    fn hide_known_hides_a_93_character_token_wrapped_twice() {
        let secrets = MemorySecrets::default();
        let token = format!("github_pat_{}", "A1b2C3d4E5".repeat(9).get(..82).unwrap());
        assert_eq!(token.len(), 93);
        secrets.set("github:octocat", &token).unwrap();
        let text = format!(
            "$ env\nGH_TOKEN={}\n{}\n{}\nHOME=/home/me\n",
            &token[..31],
            &token[31..71],
            &token[71..]
        );
        assert_eq!(
            hide_known(&text, &secrets),
            "$ env\nGH_TOKEN=***\nHOME=/home/me\n"
        );
    }

    #[test]
    fn hide_known_hides_a_token_wrapped_with_an_indent() {
        hidden_across("\n    ");
    }

    #[test]
    fn hide_known_hides_the_gateway_keys_across_a_gap_too() {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, "sk-gw-0123456789abcdef").unwrap();
        secrets
            .set(GATEWAY_MANAGEMENT, "sk-gm-0123456789abcdef")
            .unwrap();
        let text = "a sk-gw-01234\n56789abcdef b sk-gm-0123456789\tabcdef c";
        assert_eq!(hide_known(text, &secrets), "a *** b *** c");
    }

    #[test]
    fn hide_known_matches_across_a_gap_of_32_characters_and_no_more() {
        let secrets = holding_token();
        let (head, tail) = TOKEN.split_at(20);
        let gap = " ".repeat(32);
        assert_eq!(
            hide_known(&format!("<{head}{gap}{tail}>"), &secrets),
            "<***>"
        );
        // An escape sequence counts each of its characters.
        let gap = format!("\u{1b}[{}1m", "1;".repeat(14));
        assert_eq!(gap.chars().count(), 32);
        assert_eq!(
            hide_known(&format!("<{head}{gap}{tail}>"), &secrets),
            "<***>"
        );
        for gap in [" ".repeat(33), format!("\u{1b}[{}m", "1;".repeat(15))] {
            let text = format!("<{head}{gap}{tail}>");
            assert_eq!(hide_known(&text, &secrets), text, "{gap:?}");
        }
    }

    #[test]
    fn hide_known_does_not_match_across_a_character_that_is_no_gap() {
        let secrets = holding_token();
        let (head, tail) = TOKEN.split_at(20);
        // `|` prefixes a line, and is no gap; nor is a no-break space or a line separator. A
        // control sequence with a parameter after an intermediate is not one whole sequence.
        for gap in [
            "\n| ",
            "\u{a0}",
            "\u{2028}",
            "\u{1b}[31",
            "\u{1b}[1 1q",
            "x",
        ] {
            let text = format!("{head}{gap}{tail}");
            assert_eq!(hide_known(&text, &secrets), text, "{gap:?}");
        }
    }

    #[test]
    fn hide_known_hides_a_value_shorter_than_16_characters_only_whole() {
        let secrets = MemorySecrets::default();
        secrets.set("github:short", "ghp_0123456789a").unwrap();
        secrets.set("github:edge", "ghp_abcdefghijkl").unwrap();
        assert_eq!("ghp_0123456789a".len(), 15);
        assert_eq!("ghp_abcdefghijkl".len(), 16);
        let split = "a ghp_01234\n56789a b";
        assert_eq!(hide_known(split, &secrets), split);
        assert_eq!(hide_known("a ghp_0123456789a b", &secrets), "a *** b");
        assert_eq!(hide_known("a ghp_abcd\nefghijkl b", &secrets), "a *** b");
    }

    #[test]
    fn hide_known_hides_a_value_with_gap_characters_of_its_own_across_other_gaps() {
        let secrets = MemorySecrets::default();
        // At least 16 characters, counting its own spaces: matched across gaps, on the
        // characters of it that are no gap.
        secrets.set(GATEWAY, "a key with spaces in it").unwrap();
        secrets
            .set(GATEWAY_MANAGEMENT, "a b c d e f g h i")
            .unwrap();
        assert_eq!("a b c d e f g h i".len(), 17);
        assert_eq!(hide_known("[a key with spaces in it]", &secrets), "[***]");
        assert_eq!(
            hide_known("[a key with\n  spaces in it]", &secrets),
            "[***]"
        );
        assert_eq!(
            hide_known("[a key\u{7}with spaces in it]", &secrets),
            "[***]"
        );
        assert_eq!(hide_known("[a b c d e f g h i]", &secrets), "[***]");
        assert_eq!(hide_known("[a b c d\ne f g h i]", &secrets), "[***]");
        // A value of gap characters only is hidden whole, and nothing else of it.
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, &" ".repeat(20)).unwrap();
        assert_eq!(
            hide_known(&format!("[{}]", " ".repeat(20)), &secrets),
            "[***]"
        );
        assert_eq!(hide_known("[a b]", &secrets), "[a b]");
    }

    #[test]
    fn hide_known_leaves_lines_that_only_join_into_a_url_password_as_they_are() {
        let secrets = holding_token();
        let text = "fetching https://registry.example.com\nadmin@example.com wrote\r\n\tok\u{7}";
        assert_eq!(hide_known(text, &secrets), text);
        // A URL password on one line is still hidden, beside a split token.
        let (head, tail) = TOKEN.split_at(20);
        let text = format!("https://u:pw123@h/x\n{head}\n{tail}\n");
        assert_eq!(hide_known(&text, &secrets), "https://***@h/x\n***\n");
    }

    #[test]
    fn hide_known_leaves_a_pull_request_link_a_commit_id_and_an_unheld_key_whole() {
        let secrets = holding_token();
        secrets.set(GATEWAY, "sk-0123456789abcdefABCDEF").unwrap();
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let key = "Zx9-Qw8_Er7Ty6Ui5Op4As3Df2Gh1J";
        assert_eq!((commit.len(), key.len()), (40, 30));
        let text = format!(
            "see https://github.com/original-solutions/foundry/pull/134\n\
             at {commit}\nwith {key}\n and ghp_A1b2C3d4E5\n"
        );
        assert_eq!(hide_known(&text, &secrets), text);
    }

    #[test]
    fn hide_known_hides_a_value_near_the_end_of_64_kb_in_one_pass() {
        // Near misses all through: the token's head, and a long run of the one character a
        // value repeats, each cut short by a gap or a stray escape. A matcher that went back
        // to the next place a match could start would read each run once for each of its
        // characters.
        let value = format!("{}b", "a".repeat(63));
        let (head, _) = TOKEN.split_at(39);
        let runs = "a".repeat(40);
        let mut text = String::new();
        let mut n = 0;
        while text.len() < 64 * 1024 - 300 {
            text.push_str([head, runs.as_str()][n % 2]);
            text.push_str(
                [
                    "\n  ",
                    "\u{1b}[1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;\n",
                    " ",
                    "\u{1b}[1;2;3;",
                    "\u{1b}",
                ][n % 5],
            );
            n += 1;
        }
        text.push_str(&format!(
            "\nT={}\n{}\nV={}\u{1b}[0m{}\nend",
            &TOKEN[..12],
            &TOKEN[12..],
            &value[..30],
            &value[30..]
        ));
        assert!(text.len() <= 64 * 1024);
        let values = vec![
            TOKEN.to_owned(),
            value.clone(),
            "sk-0123456789abcdefABCDEF".to_owned(),
            "short1".to_owned(),
        ];
        let mut work = 0;
        let hidden = hide_values(&text, &values, &mut work);
        assert!(
            hidden.ends_with("\nT=***\nV=***\nend"),
            "{}",
            &hidden[hidden.len() - 80..]
        );
        assert!(!hidden.contains(TOKEN));
        // Each character is read a bounded number of times for each value: linear in the text,
        // never a pass per place a match could start.
        let bound = 6 * text.chars().count() * (values.len() + 1);
        assert!(work <= bound, "{work} steps for {} characters", text.len());
    }

    #[test]
    fn hide_known_hides_a_token_split_by_a_lone_escape_or_c1_introducer() {
        // A lone ESC or C1 control is a gap of its own, even where the characters after it
        // could also be read as the rest of an escape sequence: `ESC I`, `CSI 9 j`.
        for at in [20, 21] {
            let secrets = holding_token();
            let (head, tail) = TOKEN.split_at(at);
            for gap in ["\u{1b}", "\u{9b}", "\u{1b}\u{1b}", " \u{1b}"] {
                let text = format!("<{head}{gap}{tail}>");
                assert_eq!(hide_known(&text, &secrets), "<***>", "{at} {gap:?}");
            }
            // A C1 string introducer with a terminator after the token.
            for gap in ["\u{90}", "\u{98}", "\u{9d}", "\u{9e}", "\u{9f}"] {
                for end in ["\u{7}", "\u{9c}", "\u{1b}\\"] {
                    let text = format!("<{head}{gap}{tail}{end}>");
                    assert_eq!(
                        hide_known(&text, &secrets),
                        format!("<***{end}>"),
                        "{at} {gap:?} {end:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn hide_known_hides_a_token_with_a_whole_sequence_and_a_lone_introducer_inside_it() {
        // Each gap read its own way: `ESC K` after a colour sequence is a lone ESC before the
        // token's `K`, though it could be read as a whole two-character escape.
        let secrets = holding_token();
        for (a, b) in [(14, 24), (10, 30)] {
            let (one, two, three) = (&TOKEN[..a], &TOKEN[a..b], &TOKEN[b..]);
            for sequence in ["\u{1b}[31m", "\u{1b}(B", "\u{1b}]8;;x\u{7}", "\u{9b}0m"] {
                for lone in ["\u{1b}", "\u{9b}", "\u{1b}[0m\u{1b}"] {
                    for text in [
                        format!("<{one}{sequence}{two}{lone}{three}>"),
                        format!("<{one}{lone}{two}{sequence}{three}>"),
                    ] {
                        assert_eq!(hide_known(&text, &secrets), "<***>", "{text:?}");
                    }
                }
                let text = format!("<{one}{sequence}{two}\u{90}{three}\u{7}>");
                assert_eq!(hide_known(&text, &secrets), "<***\u{7}>", "{text:?}");
            }
        }
    }

    #[test]
    fn hide_known_caps_each_gap_inside_a_token_not_their_sum() {
        let secrets = holding_token();
        // Three gaps of 31 characters each, after 40 characters of gap before the token.
        let g = format!("{}\u{1b}[38;5;208m", " ".repeat(20));
        assert_eq!(g.chars().count(), 31);
        let lead = " \n".repeat(20);
        let text = format!(
            "{lead}<{}{g}{}{g}{}{g}{}>",
            &TOKEN[..10],
            &TOKEN[10..20],
            &TOKEN[20..30],
            &TOKEN[30..]
        );
        assert_eq!(hide_known(&text, &secrets), format!("{lead}<***>"));
        // 31 characters of gap right before the token, and an indented wrap inside it.
        let text = format!("{}{}\n    {}", " ".repeat(31), &TOKEN[..20], &TOKEN[20..]);
        assert_eq!(
            hide_known(&text, &secrets),
            format!("{}***", " ".repeat(31))
        );
    }

    #[test]
    fn hide_known_counts_spaces_and_an_escape_in_one_gap_together() {
        let secrets = holding_token();
        let (head, tail) = TOKEN.split_at(20);
        assert_eq!(tail.as_bytes()[0], b'I');
        // 27 spaces and a 5-character colour sequence: 32 characters.
        let gap = format!("{}\u{1b}[31m", " ".repeat(27));
        assert_eq!(
            hide_known(&format!("<{head}{gap}{tail}>"), &secrets),
            "<***>"
        );
        // 28 spaces and the same sequence: 33.
        let text = format!("<{head}{}\u{1b}[31m{tail}>", " ".repeat(28));
        assert_eq!(hide_known(&text, &secrets), text);
        // 31 spaces and a lone ESC before `I`, which also reads as the escape `ESC I`: 32.
        let gap = format!("{}\u{1b}", " ".repeat(31));
        assert_eq!(
            hide_known(&format!("<{head}{gap}{tail}>"), &secrets),
            "<***>"
        );
        let text = format!("<{head}{}\u{1b}{tail}>", " ".repeat(32));
        assert_eq!(hide_known(&text, &secrets), text);
    }

    #[test]
    fn a_split_keeps_only_the_characters_a_partial_match_can_still_use() {
        // Texts that keep a partial match alive all the way through, and log-like text with
        // near misses, each with the token split near the end.
        let token_lines = format!("{TOKEN}\n").repeat(1500);
        let long_escape = format!("{}\u{1b}]{}\u{7}x", &TOKEN[..39], "y".repeat(25));
        for (name, filler) in [
            ("g", "g".to_owned()),
            ("g space", "g ".to_owned()),
            ("ghp_", "ghp_".to_owned()),
            ("tokens", token_lines),
            ("escape", long_escape),
            (
                "log",
                "2026-11-24 compiling foundryd ghp_A1b2 \u{1b}[32mok\u{1b}[0m\n".to_owned(),
            ),
        ] {
            let mut text = String::new();
            while text.len() < 64 * 1024 - 200 {
                text.push_str(&filler);
            }
            text.push_str(&format!("\nT={}\n{}\n", &TOKEN[..20], &TOKEN[20..]));
            let pattern = Pattern::new(TOKEN);
            let mut split = Split::from_pattern(&pattern);
            let (mut spans, mut work, mut most) = (Vec::new(), 0, 0);
            for (at, c) in text.char_indices() {
                let escape = if is_gap(c) {
                    escape(&text[at..], &mut work)
                } else {
                    None
                };
                split.read(at, c, escape, &mut spans, &mut work);
                most = most.max(split.held());
            }
            assert!(
                spans.contains(&(text.len() - 42, text.len() - 1)),
                "{name}: {spans:?}"
            );
            assert!(most <= 2 * TOKEN.len(), "{name}: {most} characters held");
        }
    }

    #[test]
    fn hide_known_keeps_the_reading_with_the_shorter_gap_when_two_meet() {
        // At `\u{9d}a\u{7}` the partial match `aaaaaaaa` goes on two ways and both reach the
        // same length: past the whole control string (a gap of 3), and with the lone C1
        // introducer as the gap and the string's `a` as one of its own (a gap of 1 since). Only
        // the second leaves room for 31 more characters of gap within 32.
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, "aaaaaaaabcdefghi").unwrap();
        let text = format!("<aaaaaaaa\u{9d}a\u{7}{}bcdefghi>", " ".repeat(31));
        assert_eq!(hide_known(&text, &secrets), "<a***>");
        let text = format!("<aaaaaaaa\u{9d}a\u{7}{}bcdefghi>", " ".repeat(32));
        assert_eq!(hide_known(&text, &secrets), text);
    }

    #[test]
    fn hide_known_hides_a_value_that_overlaps_itself() {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, "ghp_abcghp_abcghp_xyz0").unwrap();
        secrets
            .set(GATEWAY_MANAGEMENT, "abcabcabcabcabcabc")
            .unwrap();
        // The text starts with a partial match that is the value's own start, again.
        assert_eq!(
            hide_known("ghp_abcghp_abcghp_abcghp_abcghp_xyz0", &secrets),
            "ghp_abcghp_abc***"
        );
        assert_eq!(
            hide_known("ghp_abcghp_abcghp_abcghp_a\nbcghp_xyz0.", &secrets),
            "ghp_abcghp_abc***."
        );
        // Two matches that overlap are hidden as one.
        assert_eq!(hide_known("<abcabcabcabcabcabcabc>", &secrets), "<***>");
        assert_eq!(hide_known("<abcabcabc\tabcabcabcabc>", &secrets), "<***>");
    }

    #[test]
    fn hide_known_hides_held_values_that_hold_or_overlap_each_other_as_one_span() {
        // A held value that is the start of another, and one that is its end.
        let secrets = holding_token();
        let (head, tail) = TOKEN.split_at(20);
        secrets.set("github:head", head).unwrap();
        secrets.set("github:tail", tail).unwrap();
        for text in [
            format!("<{TOKEN}>"),
            format!("<{head}\n{tail}>"),
            format!("<{}\u{1b}[31m{}>", &TOKEN[..10], &TOKEN[10..]),
            format!("<{}\n{}\n{}>", &TOKEN[..15], &TOKEN[15..25], &TOKEN[25..]),
        ] {
            assert_eq!(hide_known(&text, &secrets), "<***>", "{text:?}");
        }
        assert_eq!(
            hide_known(&format!("<{head}> <{tail}>"), &secrets),
            "<***> <***>"
        );
        let text = format!(
            "<{}\n{}> <{}\t{}>",
            &head[..8],
            &head[8..],
            &tail[..9],
            &tail[9..]
        );
        assert_eq!(hide_known(&text, &secrets), "<***> <***>");
        // Two held values that overlap in the text are one span, and nothing of either is left.
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY, "Aa1Bb2Cc3Dd4Ee5Ff6Gg").unwrap();
        secrets
            .set(GATEWAY_MANAGEMENT, "Ff6Gg7Hh8Ii9Jj0Kk1Ll")
            .unwrap();
        for text in [
            "<Aa1Bb2Cc3Dd4Ee5Ff6Gg7Hh8Ii9Jj0Kk1Ll>",
            "<Aa1Bb2Cc3Dd4Ee5Ff\n6Gg7Hh8Ii9Jj0Kk1Ll>",
            "<Aa1Bb2Cc3\tDd4Ee5Ff6Gg7Hh8Ii9Jj0K\u{1b}[0mk1Ll>",
        ] {
            assert_eq!(hide_known(text, &secrets), "<***>", "{text:?}");
        }
    }

    #[test]
    fn hide_known_replaces_exactly_the_matched_span_wherever_the_gap_falls() {
        // Every place a gap can fall inside the token, beside characters the token starts or
        // ends with, gap characters, escape sequences and characters of more than one byte:
        // the token goes whole and nothing around it does.
        let secrets = holding_token();
        for at in 1..TOKEN.len() {
            let (head, tail) = TOKEN.split_at(at);
            for gap in ["\n", " \u{1b}[31m", "\u{200b}"] {
                for (before, after) in [
                    ("gg", "88"),
                    (" \n", "\r\n "),
                    ("é", "€"),
                    ("\u{1b}[0m", "\u{1b}[0m"),
                ] {
                    let text = format!("{before}{head}{gap}{tail}{after}");
                    assert_eq!(
                        hide_known(&text, &secrets),
                        format!("{before}***{after}"),
                        "{text:?}"
                    );
                }
            }
        }
        // The opposite failure: with any one of its characters changed, the token is no match,
        // and nothing is hidden.
        for at in 0..TOKEN.len() {
            let mut changed = TOKEN.to_owned();
            changed.replace_range(at..=at, "#");
            let (head, tail) = changed.split_at(20);
            for gap in ["", "\n", " \u{1b}[31m"] {
                let text = format!("gg{head}{gap}{tail}88");
                assert_eq!(hide_known(&text, &secrets), text, "{text:?}");
            }
        }
    }

    #[test]
    fn hide_known_logs_nothing_of_what_it_hides() {
        let logged = crate::test_log::Logged::default();
        let _guard = logged.capture();
        let secrets = holding_token();
        let (head, tail) = TOKEN.split_at(20);
        let text = format!("a {head}\u{1b}[31m{tail} b {TOKEN} c ghp_A1b2C3d4E5");
        assert_eq!(hide_known(&text, &secrets), "a *** b *** c ghp_A1b2C3d4E5");
        assert_eq!(logged.text(), "");
    }

    #[test]
    fn hide_known_reads_64_kb_of_gap_characters_in_bounded_work() {
        let values = vec![TOKEN.to_owned()];
        for unit in [
            " ",
            "\n",
            "\u{7}",
            "\u{1b}",
            "\u{9b}",
            "\u{1b}[",
            "\u{1b}[1;",
            "\u{1b}]",
            "\u{1b}]8;;x",
            "\u{90}",
            "\u{200b}",
        ] {
            let mut text = String::new();
            while text.len() < 64 * 1024 - 100 {
                text.push_str(unit);
            }
            text.push_str(&format!("\n{}\n{}\n", &TOKEN[..20], &TOKEN[20..]));
            let mut work = 0;
            let hidden = hide_values(&text, &values, &mut work);
            assert!(hidden.ends_with("\n***\n"), "{unit:?}");
            let bound = 8 * text.chars().count() * (values.len() + 1);
            assert!(work <= bound, "{unit:?}: {work} steps");
        }
    }

    /// A held App's key forms keep the work linear in the text, as any value does: each form
    /// is one more value, never a cost that grows with the text.
    #[test]
    fn hide_known_reads_64_kb_with_an_app_held_in_bounded_work() {
        let held = format!("5972789\n{}", test_app_pem());
        let mut values = vec![TOKEN.to_owned()];
        values.extend(hidden_forms("github-app:acme", held));
        // Each line of the key and each 64 characters of its body, the key, the key with its
        // breaks written as `\n`, its body and the value as held: no more forms than that.
        let lines = test_app_key_lines();
        let forms_max = 2 * lines.len() + 4;
        assert!(values.len() <= forms_max + 1, "{} forms", values.len() - 1);
        let line = &lines[3];
        for unit in [" ", "\n", "\u{1b}[", "a", "MIIE", &line[..20]] {
            let mut text = String::new();
            while text.len() < 64 * 1024 - 100 {
                text.push_str(unit);
            }
            text.push_str(&format!("\n{line}\n"));
            let mut work = 0;
            let hidden = hide_values(&text, &values, &mut work);
            assert!(hidden.ends_with("\n***\n"), "{unit:?}");
            let bound = 8 * text.chars().count() * (forms_max + 2);
            assert!(work <= bound, "{unit:?}: {work} steps");
        }
    }

    /// The steps `hide_values` takes on `text`, and the most places of matched characters
    /// that each value's [`Split`] holds at once, summed over the values.
    fn work_and_held(text: &str, values: &[String]) -> (usize, usize) {
        let mut work = 0;
        hide_values(text, values, &mut work);
        let mut held = 0;
        for value in values {
            let pattern = Pattern::new(value);
            let mut split = Split::from_pattern(&pattern);
            let (mut spans, mut steps, mut most) = (Vec::new(), 0, 0);
            for (at, c) in text.char_indices() {
                let escape = if is_gap(c) {
                    escape(&text[at..], &mut steps)
                } else {
                    None
                };
                split.read(at, c, escape, &mut spans, &mut steps);
                most = most.max(split.held());
            }
            held += most;
        }
        (work, held)
    }

    #[test]
    fn partial_matches_that_fork_at_every_escape_keep_the_work_linear_in_the_text() {
        // Each `ESC x` reads two ways: a lone ESC before the value's own `x`, and a whole
        // two-character escape. A value that repeats itself, or one the text spells out with an
        // ESC before each character, so keeps a partial match of nearly every length alive.
        let spelled: String = TOKEN.chars().flat_map(|c| ['\u{1b}', c]).collect();
        let tokens: Vec<String> = (0..50)
            .map(|i| format!("ghp_{i:02}A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7"))
            .collect();
        for (name, unit, values) in [
            ("a", "\u{1b}a".to_owned(), vec!["a".repeat(64)]),
            ("ab", "\u{1b}a\u{1b}b".to_owned(), vec!["ab".repeat(32)]),
            ("csi", "\u{9b}a".to_owned(), vec!["a".repeat(64)]),
            ("spelled", spelled, vec![TOKEN.to_owned()]),
            ("tokens", "\u{1b}g\u{1b}h\u{1b}p\u{1b}_".to_owned(), tokens),
        ] {
            let fill = |bytes: usize| {
                let mut text = String::new();
                while text.len() + unit.len() <= bytes {
                    text.push_str(&unit);
                }
                text
            };
            let (short, long) = (fill(16 * 1024), fill(64 * 1024));
            let (short_work, short_held) = work_and_held(&short, &values);
            let (long_work, long_held) = work_and_held(&long, &values);
            let (short_chars, long_chars) = (short.chars().count(), long.chars().count());
            // Four times the characters is about four times the work.
            assert!(
                long_work * short_chars <= short_work * long_chars * 11 / 10,
                "{name}: {short_work} steps for {short_chars}, {long_work} for {long_chars}"
            );
            // What the matchers hold is bounded by the values, never by the text.
            assert_eq!(long_held, short_held, "{name}");
            let most: usize = values
                .iter()
                .map(|value| (value.chars().count() + 1).pow(2))
                .sum();
            assert!(short_held <= most, "{name}: {short_held} held");
            // A character costs at most each value's length squared: a fork copies the places
            // each partial match holds.
            assert!(
                long_work <= long_chars * most,
                "{name}: {long_work} steps for {long_chars} characters"
            );
        }
    }

    #[test]
    fn a_character_costs_work_in_proportion_to_the_partial_matches_held_not_their_square() {
        // Forks at `ESC a` keep a partial match of nearly every length of `a`s alive. One more
        // `a` moves each of them on once, and finds each its place among the others in a step.
        let pattern = Pattern::new(&"a".repeat(64));
        let mut split = Split::from_pattern(&pattern);
        let text = "\u{1b}a".repeat(100);
        let (mut spans, mut work) = (Vec::new(), 0);
        for (at, c) in text.char_indices() {
            let escape = if is_gap(c) {
                escape(&text[at..], &mut work)
            } else {
                None
            };
            split.read(at, c, escape, &mut spans, &mut work);
        }
        let held = split.states.len() + split.waiting.len();
        assert!(held >= 64, "{held} partial matches");
        let before = work;
        split.read(text.len(), 'a', None, &mut spans, &mut work);
        assert!(
            work - before <= 6 * (held + 1),
            "{} steps for {held} partial matches",
            work - before
        );
    }

    /// What `secret set github-app:<owner>` reads: the App ID line, then the key.
    fn app_input(id: &str, key: &str) -> String {
        format!("{id}\n{key}\n")
    }

    #[test]
    fn set_from_stores_a_github_app_read_to_the_end_of_stdin() {
        let (_dir, secrets) = file();
        let pem = test_app_pem();
        set_from(
            &secrets,
            "github-app:original-solutions",
            app_input("5972789", &pem).as_bytes(),
        )
        .unwrap();
        let app = github_app(&secrets, "original-solutions").unwrap().unwrap();
        assert_eq!(app.app_id, 5_972_789);
        assert_eq!(app.private_key, pem);
        assert!(app.key_pair().is_some());
    }

    #[test]
    fn set_from_takes_a_github_app_written_with_crlf_and_stores_it_as_lines() {
        let (_dir, secrets) = file();
        let pem = test_app_pem();
        let input = app_input("5972789", &pem).replace('\n', "\r\n");
        set_from(&secrets, "github-app:acme", input.as_bytes()).unwrap();
        let app = github_app(&secrets, "acme").unwrap().unwrap();
        assert_eq!(app.app_id, 5_972_789);
        assert_eq!(app.private_key, pem);
    }

    #[test]
    fn set_from_refuses_a_github_app_whose_id_is_not_digits_quoting_nothing() {
        let (_dir, secrets) = file();
        let pem = test_app_pem();
        for id in [
            "59a2789",
            "",
            "-1",
            " 5972789",
            "5972789 ",
            "+5972789",
            "99999999999999999999999",
        ] {
            let input = app_input(id, &pem);
            let error = set_from(&secrets, "github-app:acme", input.as_bytes()).unwrap_err();
            assert!(matches!(error, SetError::AppId { .. }), "{id:?}: {error}");
            let text = error.to_string();
            assert!(text.contains("digits"), "{text}");
            if !id.trim().is_empty() {
                assert!(!text.contains(id.trim()), "{text}");
            }
            for line in test_app_key_lines() {
                assert!(!text.contains(&line[..16]), "{text}");
            }
        }
        assert!(secrets.names().unwrap().is_empty());
    }

    #[test]
    fn set_from_refuses_a_github_app_key_ring_cannot_load_quoting_nothing() {
        let (_dir, secrets) = file();
        let pem = test_app_pem();
        let lines = test_app_key_lines();
        // Valid base64 whose bytes are no key: the body with one line dropped.
        let short: String = pem.replacen(&format!("{}\n", lines[3]), "", 1);
        let pkcs8 = pem.replace("RSA PRIVATE KEY", "PRIVATE KEY");
        let no_end: String = pem.lines().take(10).collect::<Vec<_>>().join("\n");
        let not_base64 = pem.replacen(&lines[2], &"!".repeat(64), 1);
        for key in [
            short,
            pkcs8,
            no_end,
            not_base64,
            String::new(),
            "hello".into(),
        ] {
            let input = app_input("5972789", &key);
            let error = set_from(&secrets, "github-app:acme", input.as_bytes()).unwrap_err();
            assert!(matches!(error, SetError::AppKey { .. }), "{error}");
            let text = error.to_string();
            assert!(!text.contains("5972789"), "{text}");
            for line in &lines {
                assert!(!text.contains(&line[..16]), "{text}");
            }
        }
        assert!(secrets.names().unwrap().is_empty());
    }

    #[test]
    fn set_from_refuses_an_empty_github_app() {
        let (_dir, secrets) = file();
        for input in ["", "\n", "\r\n"] {
            let error = set_from(&secrets, "github-app:acme", input.as_bytes()).unwrap_err();
            assert!(error.to_string().contains("no value on stdin"), "{error}");
        }
        assert!(secrets.names().unwrap().is_empty());
    }

    #[test]
    fn set_from_refuses_a_github_app_of_a_bad_owner_before_it_reads_stdin() {
        struct Unreadable;
        impl io::Read for Unreadable {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("stdin was read");
            }
        }
        let (_dir, secrets) = file();
        for name in [
            "github-app:",
            "github-app:bad/name",
            "github-app:a b",
            "github-apps:x",
        ] {
            let input = io::BufReader::new(Unreadable);
            let error = set_from(&secrets, name, input).unwrap_err();
            assert!(matches!(error, SetError::UnknownName), "{name}");
            assert!(error.to_string().contains("github-app:<owner>"), "{error}");
        }
        assert!(secrets.names().unwrap().is_empty());
    }

    #[test]
    fn set_from_keeps_reading_one_line_for_every_other_name() {
        let (_dir, secrets) = file();
        set_from(&secrets, "github:octocat", "ghp_x\nsecond\n".as_bytes()).unwrap();
        assert_eq!(stored(&secrets, "github:octocat").as_deref(), Some("ghp_x"));
    }

    #[test]
    fn github_app_owners_lists_only_held_apps_of_valid_owners_sorted() {
        let (_dir, secrets) = file();
        for name in [
            "github:octocat",
            "github-app:zed",
            "github-app:original-solutions",
            "github-app:bad/name",
            "github-app:",
            "github-default",
        ] {
            secrets.set(name, "1\nkey").unwrap();
        }
        assert_eq!(
            github_app_owners(&secrets).unwrap(),
            ["original-solutions", "zed"]
        );
        assert_eq!(github_logins(&secrets).unwrap(), ["octocat"]);
        assert!(github_app_owners(&CannotList).is_err());
    }

    #[test]
    fn github_app_reads_one_owners_app_and_none_for_unset_or_invalid() {
        let (_dir, secrets) = file();
        secrets.set("github-app:acme", "42\nthe key").unwrap();
        secrets.set("github-app:bad/name", "43\nthe key").unwrap();
        let app = github_app(&secrets, "acme").unwrap().unwrap();
        assert_eq!(app.app_id, 42);
        assert_eq!(app.private_key, "the key");
        assert!(app.key_pair().is_none());
        assert_eq!(github_app(&secrets, "nobody").unwrap(), None);
        assert_eq!(github_app(&secrets, "bad/name").unwrap(), None);
        assert_eq!(github_app(&secrets, "").unwrap(), None);
    }

    #[test]
    fn a_held_app_that_is_no_id_and_key_is_an_error_naming_the_owner_not_the_value() {
        let (_dir, secrets) = file();
        secrets
            .set("github-app:acme", "not-an-id\nsecret-key-part")
            .unwrap();
        let error = github_app(&secrets, "acme").unwrap_err();
        let text = error.to_string();
        assert!(
            matches!(error, SecretsError::AppUnreadable { .. }),
            "{text}"
        );
        assert!(text.contains("acme"), "{text}");
        assert!(!text.contains("not-an-id"), "{text}");
        assert!(!text.contains("secret-key-part"), "{text}");
    }

    #[test]
    fn a_github_apps_debug_form_holds_no_key() {
        let app = GithubApp {
            app_id: 7,
            private_key: test_app_pem(),
        };
        let debug = format!("{app:?}");
        assert!(debug.contains('7'), "{debug}");
        for line in test_app_key_lines() {
            assert!(!debug.contains(&line[..16]), "{debug}");
        }
    }

    fn holding_app() -> MemorySecrets {
        let secrets = MemorySecrets::default();
        secrets
            .set("github-app:acme", &format!("5972789\n{}", test_app_pem()))
            .unwrap();
        secrets
    }

    /// No base64 line of the key, nor any 16 characters of one, is left in `hidden`.
    fn holds_no_key(hidden: &str) {
        for line in test_app_key_lines() {
            for window in line.as_bytes().windows(16) {
                let window = std::str::from_utf8(window).unwrap();
                assert!(!hidden.contains(window), "{window} in {hidden}");
            }
        }
    }

    #[test]
    fn hide_known_hides_a_held_apps_whole_key() {
        let secrets = holding_app();
        let pem = test_app_pem();
        let hidden = hide_known(&format!("before {pem} after"), &secrets);
        assert_eq!(hidden, "before *** after");
    }

    #[test]
    fn hide_known_hides_a_held_apps_key_with_its_line_breaks_changed() {
        let secrets = holding_app();
        let pem = test_app_pem();
        // Written with `\n`, as JSON and a debug form write it, the key is one span.
        let escaped = pem.replace('\n', "\\n");
        assert_eq!(
            hide_known(&format!("key: {escaped} end"), &secrets),
            "key: *** end"
        );
        for changed in [
            pem.replace('\n', "\r\n"),
            pem.replace('\n', " "),
            pem.replace('\n', "\n    "),
            pem.replace('\n', ""),
            // As a JSON string or a Rust debug form writes it.
            pem.replace('\n', "\\n"),
            serde_json::to_string(&pem).unwrap(),
            format!("{pem:?}"),
        ] {
            let hidden = hide_known(&format!("key: {changed} end"), &secrets);
            holds_no_key(&hidden);
            assert!(hidden.starts_with("key: "), "{hidden}");
            assert!(hidden.ends_with(" end"), "{hidden}");
        }
    }

    #[test]
    fn hide_known_hides_the_key_body_without_its_armour() {
        let secrets = holding_app();
        let body = test_app_key_lines().join("");
        let hidden = hide_known(&format!("body {body} done"), &secrets);
        assert_eq!(hidden, "body *** done");
        let wrapped = test_app_key_lines().join("\n");
        let hidden = hide_known(&format!("body {wrapped} done"), &secrets);
        assert_eq!(hidden, "body *** done");
    }

    #[test]
    fn hide_known_hides_any_single_base64_line_of_the_key_of_16_characters_or_more() {
        let secrets = holding_app();
        let lines = test_app_key_lines();
        let last = lines.last().unwrap();
        assert!(last.len() >= 16 && last.len() < 64, "{last}");
        for line in &lines {
            let hidden = hide_known(&format!("line {line} seen"), &secrets);
            assert_eq!(hidden, "line *** seen", "{line}");
        }
    }

    #[test]
    fn hide_known_leaves_text_beside_a_held_app_alone() {
        let secrets = holding_app();
        let text = "app 5972789 for acme at -----BEGIN RSA PRIVATE KEY----- in docs";
        assert_eq!(hide_known(text, &secrets), text);
    }

    #[test]
    fn hide_known_hides_the_key_of_an_app_held_under_a_name_that_is_no_login() {
        let secrets = MemorySecrets::default();
        secrets
            .set("github-app:bad/name", &format!("1\n{}", test_app_pem()))
            .unwrap();
        let line = &test_app_key_lines()[5];
        assert_eq!(hide_known(&format!("a {line} b"), &secrets), "a *** b");
    }

    /// A held value with no base64 body, which only a hand edit could leave, holds no key: it
    /// adds no form of one, so `hide_known` hides only the held value itself (across gaps when
    /// it is 16 characters or more).
    #[test]
    fn a_held_app_value_with_no_key_body_gives_no_key_form() {
        for value in [
            "1",
            "1 ",
            "1\n",
            "1\n\n",
            "1\n\n-----BEGIN RSA PRIVATE KEY-----\n",
            "1\n-----BEGIN RSA PRIVATE KEY-----\n-----END RSA PRIVATE KEY-----",
        ] {
            let values = app_key_values(value);
            assert!(values.is_empty(), "{value:?}: {values:?}");
        }
    }

    #[test]
    fn a_held_app_with_no_key_body_leaves_armour_not_after_its_id_alone() {
        let text = "app 1 for acme: -----BEGIN RSA PRIVATE KEY----- and -----END RSA PRIVATE KEY----- \
                    in the docs";
        for held in [
            "1\n\n-----BEGIN RSA PRIVATE KEY-----\n",
            "1\n-----BEGIN RSA PRIVATE KEY-----\n-----END RSA PRIVATE KEY-----",
        ] {
            let secrets = MemorySecrets::default();
            secrets.set("github-app:acme", held).unwrap();
            assert_eq!(hide_known(text, &secrets), text, "{held:?}");
        }
    }

    /// A hand-edited key on one line, its armour and body run together, is still a key: every
    /// form of it is hidden, also in text that leaves out the held ID.
    #[test]
    fn hide_known_hides_a_held_key_written_on_one_line() {
        let pem = test_app_pem();
        for glue in [" ", ""] {
            let one_line = pem.lines().collect::<Vec<_>>().join(glue);
            let secrets = MemorySecrets::default();
            secrets
                .set("github-app:acme", &format!("1\n{one_line}"))
                .unwrap();
            holds_no_key(&hide_known(&format!("quoted: {one_line} end"), &secrets));
            for line in test_app_key_lines() {
                assert_eq!(
                    hide_known(&format!("line {line} seen"), &secrets),
                    "line *** seen",
                    "{glue:?}"
                );
            }
        }
    }

    /// A body too short to be split matched is no key form: the held value is still hidden
    /// whole, but its few characters are not hidden wherever they appear.
    #[test]
    fn a_held_app_with_a_short_body_hides_no_fragment_of_it() {
        let secrets = MemorySecrets::default();
        secrets.set("github-app:acme", "1\nab").unwrap();
        assert!(app_key_values("1\nab").is_empty());
        assert_eq!(hide_known("a tab of ab", &secrets), "a tab of ab");
    }

    /// Every base64 line of `held`'s key is hidden on its own, and its body joined with nothing
    /// between leaves no 16 characters of the key.
    fn hides_each_line_and_the_body(held: &str, lines: &[String]) {
        let secrets = MemorySecrets::default();
        secrets.set("github-app:acme", held).unwrap();
        for line in lines {
            assert_eq!(
                hide_known(&format!("line {line} seen"), &secrets),
                "line *** seen",
                "{held:?}"
            );
        }
        holds_no_key(&hide_known(
            &format!("body {} end", lines.concat()),
            &secrets,
        ));
    }

    /// A hand edit that leaves the armour short of dashes, or with too many, leaves the key a
    /// key: every line of it is still hidden.
    #[test]
    fn hide_known_hides_every_line_of_a_held_key_whose_armour_is_malformed() {
        let lines = test_app_key_lines();
        let body = lines.join("\n");
        let (begin, end) = ("BEGIN RSA PRIVATE KEY", "END RSA PRIVATE KEY");
        for key in [
            format!("-----{begin}\n{body}\n-----{end}-----"),
            format!("-----{begin}-----\n{body}\n{end}-----"),
            format!("----{begin}----\n{body}\n----{end}----"),
            format!("------{begin}------\n{body}\n------{end}------"),
            format!("{begin}\n{body}\n{end}"),
        ] {
            hides_each_line_and_the_body(&format!("1\n{key}"), &lines);
        }
    }

    /// `secret set` takes a key wrapped at any width; each of its lines is hidden as it is.
    #[test]
    fn hide_known_hides_every_line_of_a_held_key_wrapped_at_76() {
        let joined = test_app_key_lines().concat();
        let chars: Vec<char> = joined.chars().collect();
        let lines: Vec<String> = chars.chunks(76).map(|line| line.iter().collect()).collect();
        let key = format!(
            "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----",
            lines.join("\n")
        );
        let app = GithubApp {
            app_id: 1,
            private_key: key.clone(),
        };
        assert!(app.key_pair().is_some());
        hides_each_line_and_the_body(&format!("1\n{key}"), &lines);
    }

    /// A body of 16 characters is a key form and one of 15 is not; a run of the body shorter than
    /// 16, such as a key's last line, is hidden only as part of the body.
    #[test]
    fn a_held_keys_forms_start_at_16_characters_of_body() {
        let secrets = MemorySecrets::default();
        secrets
            .set(
                "github-app:acme",
                "1\n-----BEGIN RSA PRIVATE KEY-----\nABCDEFGHIJKLMNOP\nAw==\n-----END RSA PRIVATE KEY-----",
            )
            .unwrap();
        assert_eq!(hide_known("x ABCDEFGHIJKLMNOP y", &secrets), "x *** y");
        assert_eq!(hide_known("x ABCDEFGHIJKLMNOPAw== y", &secrets), "x *** y");
        assert_eq!(
            hide_known("padding Aw== stays", &secrets),
            "padding Aw== stays"
        );

        assert!(!app_key_values("1\nABCDEFGHIJKLMNOP").is_empty());
        assert!(app_key_values("1\nABCDEFGHIJKLMNO").is_empty());
        let fifteen = MemorySecrets::default();
        fifteen
            .set("github-app:acme", "1\nABCDEFGHIJKLMNO")
            .unwrap();
        assert_eq!(
            hide_known("x ABCDEFGHIJKLMNO y", &fifteen),
            "x ABCDEFGHIJKLMNO y"
        );
    }

    /// Armour opened and never closed holds no key: its label is no form.
    #[test]
    fn a_held_app_with_unclosed_armour_hides_no_label() {
        for held in [
            "1\n-----BEGIN RSA PRIVATE KEY",
            "1\n-----BEGIN RSA PRIVATE KEY----",
        ] {
            assert!(app_key_values(held).is_empty(), "{held:?}");
            let secrets = MemorySecrets::default();
            secrets.set("github-app:acme", held).unwrap();
            let text = "expected -----BEGIN RSA PRIVATE KEY-----";
            assert_eq!(hide_known(text, &secrets), text, "{held:?}");
        }
    }

    #[test]
    fn storing_an_app_a_token_the_gateway_key_or_the_vims_token_needs_no_restart() {
        // The Vims token is read from the store at each call to `vims` (`factory::vims::SignedIn`).
        for name in ["github-app:acme", "github:octocat", GATEWAY, VIMS] {
            assert_eq!(
                stored_message(name),
                format!("foundryd secret set {name}: stored; no restart is needed")
            );
        }
        assert_eq!(
            stored_message(GATEWAY_MANAGEMENT),
            "foundryd secret set gateway-management: stored; in static key mode a running \
             foundryd checks the gateway with it next, unless it already holds a key the \
             gateway takes"
        );
    }

    #[test]
    fn the_refusal_of_an_unknown_name_names_github_app() {
        let (_dir, secrets) = file();
        let error = set_from(&secrets, "other", "x\n".as_bytes()).unwrap_err();
        assert!(error.to_string().contains("github-app:<owner>"), "{error}");
    }

    #[test]
    fn host_token_names_the_host_a_secret_is_the_token_of() {
        assert_eq!(host_token(VIMS), Some(HostKind::Vims));
        assert_eq!(host_token("vims"), Some(HostKind::Vims));
        for other in [
            "",
            "Vims",
            "vims ",
            GATEWAY,
            GATEWAY_MANAGEMENT,
            "github:vims",
        ] {
            assert_eq!(host_token(other), None, "{other:?}");
        }
    }

    #[test]
    fn store_value_stores_the_four_names_and_refuses_the_rest_with_no_value_in_the_text() {
        let secrets = MemorySecrets::default();
        for name in [GATEWAY, GATEWAY_MANAGEMENT, "github:octocat", VIMS] {
            store_value(&secrets, name, "sk-ok").unwrap();
            assert_eq!(secrets.get(name).unwrap().as_deref(), Some("sk-ok"));
        }
        let bad_names = [
            "machine",
            GITHUB_DEFAULT,
            "github:ghp_0123456789abcdefghijABCDEFGHIJ012345",
            "github:a.b",
        ];
        let bad_values = ["", "  ", "a\nb", "a\tb", "a\0b", "a\rb"];
        for name in bad_names {
            let error = store_value(&secrets, name, "tok-secret-7").unwrap_err();
            assert!(matches!(error, StoreError::UnknownName), "{name}");
            let text = error.to_string();
            assert!(
                !text.contains("tok-secret-7") && !text.contains(name),
                "{text}"
            );
            assert_eq!(secrets.get(name).unwrap(), None);
        }
        for value in bad_values {
            let error = store_value(&secrets, "github:new", value).unwrap_err();
            let text = error.to_string();
            assert!(!text.is_empty());
            assert!(
                value.trim().is_empty() || !text.contains(value),
                "{text} holds the value"
            );
            assert_eq!(secrets.get("github:new").unwrap(), None, "{value:?}");
        }
        let error = store_value(&secrets, VIMS, "a\nb").unwrap_err();
        assert!(matches!(error, StoreError::LineBreak));
        assert_eq!(secrets.get(VIMS).unwrap().as_deref(), Some("sk-ok"));
        let error = store_value(&secrets, "github:ghp_x.y", "a\nb").unwrap_err();
        assert!(!error.to_string().contains("ghp_x"));
    }

    #[test]
    fn kept_hidden_includes_a_replaced_value_and_a_held_one_until_released() {
        let kept = Kept::new(MemorySecrets::default());
        kept.set(GATEWAY, "old-key-1").unwrap();
        kept.set(GATEWAY, "new-key-2").unwrap();
        kept.update("github:a", Box::new(|_| Some("ghp_old".into())))
            .unwrap();
        kept.update("github:a", Box::new(|_| Some("ghp_new".into())))
            .unwrap();
        kept.hold("s1", vec!["given-1".into()]);
        let hidden = kept.hidden().unwrap();
        for value in ["old-key-1", "new-key-2", "ghp_old", "ghp_new", "given-1"] {
            assert!(hidden.iter().any(|held| held == value), "{value}");
        }
        kept.release("s1");
        let hidden = kept.hidden().unwrap();
        assert!(!hidden.iter().any(|held| held == "given-1"));
        assert!(hidden.iter().any(|held| held == "old-key-1"), "kept on");
        assert_eq!(kept.get(GATEWAY).unwrap().as_deref(), Some("new-key-2"));
    }

    #[test]
    fn hide_known_hides_a_replaced_value() {
        let kept = Kept::new(MemorySecrets::default());
        kept.set(GATEWAY, "old-key-1").unwrap();
        kept.set(GATEWAY, "new-key-2").unwrap();
        kept.hold("s1", vec!["given-9".into()]);
        assert_eq!(
            hide_known("a old-key-1 b new-key-2 c given-9", &kept),
            "a *** b *** c ***"
        );
    }

    /// The test App key is the one `.github/secret_scanning.yml` names by its public key's
    /// SHA-256: another key written over the fixture fails here.
    #[test]
    fn the_test_app_key_is_the_one_the_secret_scanning_exception_names() {
        let app = GithubApp {
            app_id: 1,
            private_key: test_app_pem(),
        };
        let public = app.key_pair().unwrap().public().as_ref().to_vec();
        let digest = ring::digest::digest(&ring::digest::SHA256, &public);
        let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let exception = include_str!("../../../.github/secret_scanning.yml");
        assert!(exception.contains(&format!("sha256:{hex}")), "sha256:{hex}");
    }

    /// A replaced App's key stays hidden in every form a held one is, each line alone too.
    #[test]
    fn hide_known_hides_a_replaced_apps_key_in_each_form() {
        let kept = Kept::new(MemorySecrets::default());
        kept.set("github-app:acme", &format!("5972789\n{}", test_app_pem()))
            .unwrap();
        kept.set("github-app:acme", "42\nanother key").unwrap();
        for line in test_app_key_lines() {
            assert_eq!(
                hide_known(&format!("line {line} seen"), &kept),
                "line *** seen"
            );
        }
        let body = test_app_key_lines().concat();
        assert_eq!(
            hide_known(&format!("body {body} done"), &kept),
            "body *** done"
        );
    }
}

#[cfg(test)]
mod gateway_url {
    use super::*;

    #[test]
    fn a_clear_empties_the_gateway_url_and_refuses_any_other_name() {
        let secrets = MemorySecrets::default();
        secrets.set(GATEWAY_URL, "http://gw.test").unwrap();
        secrets.set("vims", "v-kept").unwrap();
        for name in ["vims", "github:octocat", "nope"] {
            let refused = clear_value(&secrets, name).unwrap_err();
            assert!(matches!(refused, StoreError::NotClearable), "{name}");
            assert_eq!(
                refused.to_string(),
                "only gateway, gateway-management and gateway-url can be cleared"
            );
        }
        assert_eq!(secrets.get("vims").unwrap().as_deref(), Some("v-kept"));
        clear_value(&secrets, GATEWAY_URL).unwrap();
        assert_eq!(secrets.get(GATEWAY_URL).unwrap().as_deref(), Some(""));
    }

    struct Failing {
        inner: MemorySecrets,
        fail: std::sync::atomic::AtomicBool,
    }

    impl Secrets for Failing {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                });
            }
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
    }

    #[test]
    fn a_kept_store_remembers_the_gateway_url_it_last_read_or_wrote() {
        let kept = Kept::new(Failing {
            inner: MemorySecrets::default(),
            fail: false.into(),
        });
        assert_eq!(kept.last_gateway_url(), None);
        assert_eq!(MemorySecrets::default().last_gateway_url(), None);

        kept.get(GATEWAY).unwrap();
        assert_eq!(kept.last_gateway_url(), None);
        kept.get(GATEWAY_URL).unwrap();
        assert_eq!(kept.last_gateway_url(), Some(None));

        kept.set(GATEWAY_URL, "http://gw.test").unwrap();
        assert_eq!(kept.last_gateway_url(), Some(Some("http://gw.test".into())));
        let shared: Arc<dyn Secrets> = Arc::new(kept);
        assert_eq!(
            shared.last_gateway_url(),
            Some(Some("http://gw.test".into()))
        );

        clear_value(&shared, GATEWAY_URL).unwrap();
        assert_eq!(shared.last_gateway_url(), Some(Some(String::new())));
    }

    #[test]
    fn a_failed_read_leaves_what_a_kept_store_remembers() {
        let kept = Kept::new(Failing {
            inner: MemorySecrets::default(),
            fail: false.into(),
        });
        kept.set(GATEWAY_URL, "http://gw.test").unwrap();
        kept.inner
            .fail
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(kept.get(GATEWAY_URL).is_err());
        assert_eq!(kept.last_gateway_url(), Some(Some("http://gw.test".into())));
    }

    #[test]
    fn a_gateway_url_is_a_name_to_store_and_is_not_hidden() {
        assert_eq!(GATEWAY_URL, "gateway-url");
        assert!(storable(GATEWAY_URL));
        assert!(!is_hidden_name(GATEWAY_URL));
    }

    #[test]
    fn an_http_or_https_url_on_one_line_is_stored() {
        let secrets = MemorySecrets::default();
        for url in [
            "http://gw.test",
            "https://gw.test/v1",
            "http://10.0.0.7:8080",
            "HTTPS://Gw.Test/",
        ] {
            store_value(&secrets, GATEWAY_URL, url).unwrap();
            assert_eq!(secrets.get(GATEWAY_URL).unwrap().as_deref(), Some(url));
        }
    }

    #[test]
    fn anything_else_is_refused_with_one_fixed_text_and_stores_nothing() {
        let secrets = MemorySecrets::default();
        for url in [
            "ftp://gw.test",
            "gw.test",
            "http://",
            "https://",
            "https:///path",
            "http://gw test",
            "http:/gw.test",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "http://@",
            "https://:443",
            "http://user@:8080/v1",
        ] {
            let error = store_value(&secrets, GATEWAY_URL, url).unwrap_err();
            assert!(matches!(error, StoreError::NotUrl), "{url}: {error:?}");
            assert_eq!(
                error.to_string(),
                "the gateway URL must be an http or https URL with a host, on one line"
            );
            assert_eq!(secrets.get(GATEWAY_URL).unwrap(), None, "{url}");
        }
        for (url, why) in [
            ("", "blank"),
            ("http://gw.test\nx", "line"),
            ("http://gw.test\tx", "control"),
        ] {
            assert!(store_value(&secrets, GATEWAY_URL, url).is_err(), "{why}");
        }
        assert_eq!(secrets.get(GATEWAY_URL).unwrap(), None);
    }

    #[test]
    fn the_unknown_name_text_names_the_gateway_url() {
        assert!(StoreError::UnknownName.to_string().contains(GATEWAY_URL));
        assert!(SetError::UnknownName.to_string().contains(GATEWAY_URL));
    }

    #[test]
    fn the_command_line_stores_a_gateway_url_and_refuses_a_bad_one() {
        let secrets = MemorySecrets::default();
        set_from(&secrets, GATEWAY_URL, "https://gw.test\n".as_bytes()).unwrap();
        assert_eq!(
            secrets.get(GATEWAY_URL).unwrap().as_deref(),
            Some("https://gw.test")
        );
        assert!(set_from(&secrets, GATEWAY_URL, "gw.test\n".as_bytes()).is_err());
        assert_eq!(
            secrets.get(GATEWAY_URL).unwrap().as_deref(),
            Some("https://gw.test")
        );
    }
}

#[cfg(test)]
mod clearing_gateway_keys_tests;

#[cfg(test)]
mod perf_secrets_cache {
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    use super::*;

    fn kept_as_settled(secrets: &FileSecrets) {
        let read = secrets.read_cached().unwrap().unwrap();
        *secrets.cache.lock().unwrap() = Some(read.clone());
        let again = secrets.read_cached().unwrap().unwrap();
        assert!(Arc::ptr_eq(&again.entries, &read.entries));
    }

    #[test]
    fn file_secrets_cache_invalidates_on_change_mode_and_removal_and_hider_matches_hide_known() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let secrets = FileSecrets::new(&path);
        let tok = "ghp_cache0test0token0value0123456789";
        let gw = "gw-secret-key-9876543210abcdef";
        secrets.set("github:acme", tok).unwrap();
        secrets.set(GATEWAY, gw).unwrap();
        secrets
            .set("github-app:acme", &format!("42\n{}", test_app_pem()))
            .unwrap();

        let hider = Hider::from_secrets(&secrets).unwrap();
        kept_as_settled(&secrets);
        let h1 = secrets.hider().unwrap();
        let h2 = secrets.hider().unwrap();
        assert!(Arc::ptr_eq(&h1, &h2));
        let samples = [
            "ok".to_owned(),
            format!("https://user:pass@example.com/repo and {tok}"),
            format!("wrapped {} {}", &tok[..12], &tok[12..]),
            format!("gateway={gw}"),
            format!("pem {}", test_app_key_lines()[0]),
        ];
        for sample in &samples {
            assert_eq!(hider.hide(sample), hide_known(sample, &secrets));
        }

        kept_as_settled(&secrets);
        let updated = "ghp_replaced0externally0123456789abc";
        let tmp = dir.path().join("ext.json");
        fs::write(
            &tmp,
            serde_json::to_string(&BTreeMap::from([("github:acme", updated)])).unwrap(),
        )
        .unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).unwrap();
        fs::rename(&tmp, &path).unwrap();
        assert_eq!(
            secrets.get("github:acme").unwrap().as_deref(),
            Some(updated)
        );
        assert_eq!(hide_known(&format!("new {updated}"), &secrets), "new ***");

        kept_as_settled(&secrets);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            secrets.hidden(),
            Err(SecretsError::TooOpen { .. })
        ));

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        kept_as_settled(&secrets);
        fs::remove_file(&path).unwrap();
        assert!(secrets.hidden().unwrap().is_empty());
    }

    #[test]
    fn a_later_rewrite_in_place_to_a_value_as_long_is_read_and_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let secrets = FileSecrets::new(&path);
        let old = "ghp_rotate0in0place0old0value0123456";
        let new = "ghp_rotate0in0place0new0value0654321";
        secrets.set("github:acme", old).unwrap();
        assert_eq!(secrets.get("github:acme").unwrap().as_deref(), Some(old));
        assert_eq!(hide_known(&format!("t {old}"), &secrets), "t ***");
        kept_as_settled(&secrets);
        let ino = fs::metadata(&path).unwrap().ino();
        let len = fs::metadata(&path).unwrap().len();

        std::thread::sleep(std::time::Duration::from_millis(20));
        let rewritten = fs::read_to_string(&path).unwrap().replace(old, new);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, rewritten.as_bytes()).unwrap();
        drop(file);
        assert_eq!(fs::metadata(&path).unwrap().ino(), ino);
        assert_eq!(fs::metadata(&path).unwrap().len(), len);

        assert_eq!(secrets.get("github:acme").unwrap().as_deref(), Some(new));
        assert_eq!(hide_known(&format!("t {new}"), &secrets), "t ***");
    }

    #[test]
    fn a_kept_shared_store_reuses_the_file_hider_until_a_value_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let file = Arc::new(FileSecrets::new(&path));
        file.set("github:acme", "ghp_shared0test0token0value0123456789")
            .unwrap();
        kept_as_settled(&file);
        let secrets = Kept::new(file as Arc<dyn Secrets>);
        let h1 = secrets.hider().unwrap();
        let h2 = secrets.hider().unwrap();
        assert!(Arc::ptr_eq(&h1, &h2));

        let given = "gho_given0session0value0abcdef0123456";
        assert_eq!(h2.hide(given), given);
        secrets.hold("session-1", vec![given.to_owned()]);
        assert_eq!(secrets.hider().unwrap().hide(given), "***");
    }

    #[test]
    fn a_file_changed_too_recently_for_its_stamp_to_tell_a_rewrite_is_read_again_each_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let secrets = FileSecrets::new(&path);
        secrets
            .set("github:acme", "ghp_settle0old0value0123456789")
            .unwrap();
        assert!(secrets.get("github:acme").unwrap().is_some());
        assert!(secrets.cache.lock().unwrap().is_none());
        assert!(!FileStamp::of(&fs::metadata(&path).unwrap()).settled());
    }

    #[test]
    fn hider_hides_a_text_exactly_as_long_as_a_held_value_and_redacts_a_shorter_one() {
        let values = vec![
            "ghp_cache0test0token0value0123456789".to_owned(),
            "a b c d e f g h i j k l m n o p".to_owned(),
        ];
        let hider = Hider::from_values(&values);
        for value in &values {
            assert_eq!(hider.hide(value), "***", "{value}");
            let kept: String = value.chars().filter(|c| !is_gap(*c)).collect();
            if value.chars().count() >= SPLIT_MIN {
                assert_eq!(hider.hide(&kept), "***", "{kept}");
            }
        }
        let url = "a://u:p@h";
        assert!(url.len() < hider.min_bytes);
        assert_ne!(hider.hide(url), url);
        assert_eq!(hider.hide(url), redact(url));
    }
}

#[cfg(test)]
#[path = "secrets/login_case_tests.rs"]
mod login_case;

#[cfg(test)]
mod login_underscore_tests;

#[cfg(test)]
#[path = "secrets/notify_webhook_tests.rs"]
mod notify_webhook;

#[cfg(test)]
#[path = "secrets/provider_keys_tests.rs"]
mod provider_keys;

#[cfg(test)]
mod hider_index_equivalence {
    use std::collections::BTreeSet;

    use super::*;

    const RESPONSE_BYTES: usize = 87_444;

    struct ReferenceSplit<'a> {
        pattern: &'a Pattern,
        states: Vec<State>,
        at_length: Vec<Option<usize>>,
        waiting: Vec<(usize, State)>,
    }

    impl<'a> ReferenceSplit<'a> {
        fn new(pattern: &'a Pattern) -> Self {
            let mut at_length = vec![None; pattern.value.len() + 1];
            at_length[0] = Some(0);
            Self {
                pattern,
                states: vec![State {
                    kept: VecDeque::new(),
                    gap: 0,
                }],
                at_length,
                waiting: Vec::new(),
            }
        }

        fn read(
            &mut self,
            at: usize,
            c: char,
            escape: Option<(usize, usize)>,
            spans: &mut Vec<(usize, usize)>,
            work: &mut usize,
        ) {
            let mut i = 0;
            while i < self.waiting.len() {
                *work += 1;
                if self.waiting[i].0 == at {
                    let (_, state) = self.waiting.swap_remove(i);
                    self.insert(state, work);
                } else {
                    i += 1;
                }
            }
            let states = std::mem::take(&mut self.states);
            for state in &states {
                self.at_length[state.kept.len()] = None;
            }
            for mut state in states {
                *work += 1;
                if is_gap(c) {
                    if let Some((bytes, chars)) = escape {
                        *work += state.kept.len();
                        self.waiting
                            .push((at + bytes, gapped(state.clone(), chars)));
                    }
                    state = gapped(state, 1);
                } else {
                    let matched = self.pattern.next(state.kept.len(), c, work);
                    state.gap = 0;
                    state.kept.push_back(at);
                    while state.kept.len() > matched {
                        *work += 1;
                        state.kept.pop_front();
                    }
                    if matched == self.pattern.value.len() {
                        spans.push((state.kept[0], at + c.len_utf8()));
                    }
                }
                self.insert(state, work);
            }
        }

        fn insert(&mut self, state: State, work: &mut usize) {
            *work += 1;
            let length = state.kept.len();
            match self.at_length[length] {
                Some(i) if state.gap < self.states[i].gap => self.states[i] = state,
                Some(_) => {}
                None => {
                    self.at_length[length] = Some(self.states.len());
                    self.states.push(state);
                }
            }
        }
    }

    struct Reference {
        whole: Vec<Pattern>,
        split: Vec<Pattern>,
    }

    impl Reference {
        fn new(values: &[String]) -> Self {
            let whole = values
                .iter()
                .filter(|value| !value.is_empty())
                .map(|value| Pattern::new(value))
                .collect();
            let split = values
                .iter()
                .filter(|value| value.chars().count() >= SPLIT_MIN)
                .map(|value| value.chars().filter(|c| !is_gap(*c)).collect::<String>())
                .filter(|kept| !kept.is_empty())
                .map(|kept| Pattern::new(&kept))
                .collect();
            Self { whole, split }
        }

        fn hide(&self, text: &str, work: &mut usize) -> String {
            let mut whole: Vec<(&Pattern, usize)> = self.whole.iter().map(|p| (p, 0)).collect();
            let mut split: Vec<ReferenceSplit<'_>> =
                self.split.iter().map(ReferenceSplit::new).collect();
            let mut spans = Vec::new();
            for (at, c) in text.char_indices() {
                *work += 1;
                let end = at + c.len_utf8();
                for (pattern, matched) in &mut whole {
                    *matched = pattern.next(*matched, c, work);
                    if *matched == pattern.value.len() {
                        spans.push((end - pattern.bytes, end));
                    }
                }
                let escape = if !split.is_empty() && is_gap(c) {
                    escape(&text[at..], work)
                } else {
                    None
                };
                for split in &mut split {
                    split.read(at, c, escape, &mut spans, work);
                }
            }
            spans.sort_unstable();
            let mut hidden = String::with_capacity(text.len());
            let mut done = 0;
            for (start, end) in spans {
                if start >= done {
                    hidden.push_str(&text[done..start]);
                    hidden.push_str("***");
                }
                done = done.max(end);
            }
            hidden.push_str(&text[done..]);
            redact(&hidden)
        }
    }

    struct Both {
        hider: Hider,
        reference: Reference,
    }

    impl Both {
        fn new(values: &[String]) -> Self {
            Self {
                hider: Hider::from_values(values),
                reference: Reference::new(values),
            }
        }

        fn hide(&self, text: &str) -> String {
            let hidden = self.hider.hide(text);
            assert_eq!(hidden, self.reference.hide(text, &mut 0), "{text:?}");
            hidden
        }
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).unwrap() % limit
        }

        fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
            from[self.below(from.len())]
        }

        fn base64(&mut self, length: usize) -> String {
            const ALPHABET: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            (0..length)
                .map(|_| char::from(ALPHABET[self.below(64)]))
                .collect()
        }

        fn hex(&mut self, length: usize) -> String {
            (0..length)
                .map(|_| char::from(b"0123456789abcdef"[self.below(16)]))
                .collect()
        }
    }

    fn app(seed: u64) -> String {
        let mut random = Random(seed);
        let mut body = format!("MIIEpAIBAAKCAQEA{}", random.base64(48));
        for _ in 1..23 {
            body.push('\n');
            body.push_str(&random.base64(64));
        }
        body.push('\n');
        body.push_str(&random.base64(38));
        format!(
            "{}\n-----BEGIN RSA PRIVATE KEY-----\n{body}==\n-----END RSA PRIVATE KEY-----",
            597_000 + seed
        )
    }

    fn tokens() -> Vec<String> {
        (0..5)
            .map(|seed| format!("ghp_{}", Random(100 + seed).hex(36)))
            .collect()
    }

    fn machine_values() -> Vec<String> {
        let mut values = Vec::new();
        for seed in 1..=3 {
            let held = app(seed);
            assert_eq!(held.lines().count(), 1 + 1 + 24 + 1);
            values.extend(hidden_forms("github-app:acme", held));
        }
        values.extend(tokens());
        values
    }

    fn odd_values() -> Vec<String> {
        [
            "hunter2",
            "pa ss",
            "\nlead",
            "abcabcabd",
            "abcabcabcabcabcabd",
            "abcabcabcabcabcabcabd",
            "cabdabcabcabcabcXY",
            "aaaaaaaaaaaaaaaa",
            "aaaaaaaaaaaaaaaab",
            "aaaaaaaabcdefghi",
            "aaaaaaaabcdefghi",
            "aaaa aaaabcdefghi",
            "abababababababab",
            "clé-privée-été-où-ça",
            "été",
            "日本語日本語日本語日本語日本語日本",
            "🔑🔑key🔑🔑key🔑🔑key🔑🔑",
            "]a\\]a\\]a\\]a\\]a\\]a\\",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    fn response() -> String {
        let mut random = Random(7);
        let mut text = String::from("{\"runs\":[");
        while text.len() < RESPONSE_BYTES {
            let state = random.pick(&["Building", "PrOpen", "Merged", "Gate", "Queued"]);
            let area = random.pick(&["Settings", "Kanban", "MIIE pool", "GitHub Apps", "Vims"]);
            text.push_str(&format!(
                "{{\"id\":\"{}-{}\",\"issue\":{},\"title\":\"fix: {area} shows the run\'s state\",\
                 \"state\":\"{state}\",\"head\":\"{}\",\"at\":17{},\
                 \"url\":\"https://github.com/acme/widgets/pull/{}\",\"note\":null}},",
                random.hex(8),
                random.hex(12),
                random.below(3000),
                random.hex(40),
                random.below(1_000_000_000),
                random.below(3000),
            ));
        }
        text.push_str("{}]}");
        text
    }

    fn separated(value: &str, every: usize, by: &str) -> String {
        let mut text = String::new();
        for (i, c) in value.chars().enumerate() {
            if i > 0 && i % every == 0 {
                text.push_str(by);
            }
            text.push(c);
        }
        text
    }

    const GAPS: [&str; 16] = [
        " ",
        "\n",
        "\r\n",
        "\n    ",
        "\t",
        "\u{0}",
        "\u{85}",
        "\u{200b}",
        "\u{feff}",
        "\u{202a}\u{2066}",
        "\u{1b}[0m",
        "\u{1b}[1;32m\n\u{1b}[0m",
        "\u{9b}31m",
        "\u{1b}]8;;a\u{7}",
        "\u{1b}]a\u{1b}\\",
        "\u{1b}(B",
    ];

    #[test]
    fn a_response_without_secrets_costs_a_bounded_number_of_steps_for_each_character() {
        let values = machine_values();
        let distinct: BTreeSet<&String> = values.iter().collect();
        let split = distinct
            .iter()
            .filter(|value| value.chars().count() >= SPLIT_MIN)
            .count();
        assert!(distinct.len() + split >= 90, "{} values", distinct.len());
        let hider = Hider::from_values(&values);
        let text = response();
        let chars = text.chars().count();

        let mut reference_work = 0;
        let expected = Reference::new(&values).hide(&text, &mut reference_work);
        assert!(
            reference_work > 180 * chars,
            "{reference_work} steps for {chars} characters"
        );

        let mut work = 0;
        let hidden = hide_with_patterns(&text, &hider.whole, &hider.split, &mut work);
        assert_eq!(hidden, text);
        assert_eq!(redact(&hidden), expected);
        assert!(work <= 20 * chars, "{work} steps for {chars} characters");
    }

    #[test]
    fn a_held_value_named_twice_costs_no_more_than_once() {
        let once = machine_values();
        let twice = [once.clone(), once.clone()].concat();
        let text = &response()[..8 * 1024];
        let steps = |values: &[String]| {
            let hider = Hider::from_values(values);
            let mut work = 0;
            hide_with_patterns(text, &hider.whole, &hider.split, &mut work);
            work
        };
        assert_eq!(steps(&twice), steps(&once));
    }

    #[test]
    fn a_whole_value_at_the_start_middle_and_end_is_hidden_as_the_reference_hides_it() {
        let machine = Both::new(&machine_values());
        let odd = Both::new(&odd_values());
        let response = response();
        let (before, after) = (&response[..100], &response[100..200]);
        let app = hidden_forms("github-app:acme", app(2));
        let machine_cases = app
            .into_iter()
            .chain(tokens())
            .map(|value| (&machine, value));
        let odd_cases = odd_values().into_iter().map(|value| (&odd, value));
        for (both, value) in machine_cases.chain(odd_cases) {
            let hidden = both.hide(&format!("{value}{before}{value}{after}{value}"));
            assert_eq!(hidden.matches("***").count(), 3, "{hidden:?}");
            assert!(hidden.starts_with("***"), "{hidden:?}");
            assert!(hidden.ends_with("***"), "{hidden:?}");
            assert_eq!(both.hide(&value), "***");
        }
    }

    #[test]
    fn a_value_split_by_gaps_is_hidden_as_the_reference_hides_it() {
        let mut values = tokens();
        values.extend(odd_values());
        let app = hidden_forms("github-app:acme", app(1));
        let line = app.iter().find(|form| form.len() == PEM_LINE).unwrap();
        let long: Vec<String> = values[4..]
            .iter()
            .chain([line])
            .filter(|value| value.chars().count() >= SPLIT_MIN)
            .cloned()
            .collect();
        values.extend(app.clone());
        let both = Both::new(&values);
        for value in long {
            let kept: String = value.chars().filter(|c| !is_gap(*c)).collect();
            for gap in GAPS {
                for every in [1, 7] {
                    let text = format!("a{}b", separated(&kept, every, gap));
                    assert!(both.hide(&text).contains("***"), "{text:?}");
                }
            }
        }
        for value in &app {
            for gap in ["\n", "\u{1b}[0m\r\n"] {
                assert!(both.hide(&separated(value, 80, gap)).contains("***"));
            }
        }
        for short in ["hunter2", "été"] {
            let text = separated(short, 2, " ");
            assert_eq!(both.hide(&text), text);
        }
    }

    #[test]
    fn a_value_begun_inside_an_escape_still_open_starts_where_the_reference_starts_it() {
        for first in ["a", "m"] {
            let value = format!("{}z", first.repeat(15));
            let both = Both::new(std::slice::from_ref(&value));
            let text = format!("\u{1b}{first}\u{9d}{first}\u{1b}\\{}z", first.repeat(14));
            assert_eq!(both.hide(&text), format!("\u{1b}{first}\u{9d}***"));
        }
    }

    #[test]
    fn an_escape_read_both_ways_is_hidden_as_the_reference_hides_it() {
        let both = Both::new(&odd_values());
        let spelled = |value: &str, by: &str| -> String {
            value
                .chars()
                .flat_map(|c| [by, &c.to_string()].concat().chars().collect::<Vec<_>>())
                .collect()
        };
        for value in [
            "aaaaaaaaaaaaaaaab",
            "abababababababab",
            "cabdabcabcabcabcXY",
        ] {
            for by in ["\u{1b}", "\u{9b}", "\u{1b}[", "\u{9d}"] {
                both.hide(&spelled(value, by));
                both.hide(&format!("{}{value}", spelled(value, by)));
            }
            assert!(both.hide(&spelled(value, "\u{1b}")).contains("***"));
        }
        let control = format!("<aaaaaaaa\u{9d}a\u{7}{}bcdefghi>", " ".repeat(31));
        assert_eq!(both.hide(&control), "<a***>");
        for start in ["\u{1b}]a", "\u{9d}]a\\", "\u{1b}]]a"] {
            both.hide(&format!("{start}\u{1b}\\]a\\]a\\]a\\]a\\]a\\]a\\"));
            both.hide(&format!("{start}\u{7}{}", "a".repeat(20)));
        }
    }

    #[test]
    fn overlapping_and_restarted_matches_are_hidden_as_the_reference_hides_them() {
        let both = Both::new(&odd_values());
        for (text, hidden) in [
            ("abcabcabcabcabcabcabd", "***"),
            ("abcabcabcabd", "abc***"),
            ("xabcabcabcabcabcabcabcabdx", "xabc***x"),
            ("hunterhunter2", "hunter***"),
            ("hunthunter22", "hunt***2"),
            ("étété", "***"),
            ("éété", "é***"),
            ("aaaaaaaaaaaaaaaaaaaab", "***"),
            ("cabdabcabcabcabcXabcabcabd", "cabdabcabcabcabcX***"),
            ("pa pa ss", "pa ***"),
        ] {
            assert_eq!(both.hide(text), hidden, "{text:?}");
        }
    }

    #[test]
    fn a_gap_longer_than_the_most_is_shown_as_the_reference_shows_it() {
        let both = Both::new(&odd_values());
        for (head, tail) in [
            ("aaaaaaaa", "bcdefghi"),
            ("a", "aaaaaaabcdefghi"),
            ("clé-privée", "-été-où-ça"),
            ("日", "本語日本語日本語日本語日本語日本"),
        ] {
            for unit in [" ", "\u{200b}", "\u{0}"] {
                let near = format!("<{head}{}{tail}>", unit.repeat(GAP_MAX));
                assert_eq!(both.hide(&near), "<***>", "{near:?}");
                let far = format!("<{head}{}{tail}>", unit.repeat(GAP_MAX + 1));
                assert!(!both.hide(&far).starts_with("<***>"), "{far:?}");
                both.hide(&format!("{far}{near}"));
            }
            let escapes = "\u{1b}[0m".repeat(9);
            both.hide(&format!("<{head}{escapes}{tail}>"));
        }
    }

    #[test]
    fn texts_made_from_pieces_of_the_values_are_hidden_as_the_reference_hides_them() {
        let values = odd_values();
        let both = Both::new(&values);
        let mut random = Random(2409);
        let breaks = [
            " ",
            "\n",
            "\u{1b}",
            "\u{9d}",
            "\u{9b}",
            "\u{7}",
            "\\",
            "]",
            "[",
            "a",
            "b",
            "é",
            "\u{200b}",
            "\u{1b}\\",
            "\u{1b}]",
            "\u{1b}[0m",
            "日",
        ];
        let mut hidden = 0;
        for _ in 0..1500 {
            let mut text = String::new();
            let rate = 1 + random.below(24);
            for _ in 0..1 + random.below(4) {
                let value: Vec<char> = values[random.below(values.len())].chars().collect();
                let from = random.below(value.len()) * random.below(2);
                for c in &value[from..] {
                    while random.below(rate + 1) == 0 {
                        text.push_str(random.pick(&breaks));
                    }
                    if random.below(40) > 0 {
                        text.push(*c);
                    }
                }
            }
            hidden += usize::from(both.hide(&text).contains("***"));
        }
        assert!((300..1500).contains(&hidden), "{hidden} texts hide a value");
    }
}
