//! A GitHub App's installation tokens: minted from the App this machine holds for an owner
//! (`secrets::github_app`) and kept in memory.
//!
//! [`AppTokens`] is the minter. For an owner it signs a JSON Web Token with the App's key
//! ([`jwt`]), reads `GET /app` for the App's slug once for each App it is given, finds the
//! owner's installation in `GET /app/installations`, and posts
//! `/app/installations/{id}/access_tokens` for a token. It keeps that token, one per owner,
//! until [`RENEW_BEFORE`] its `expires_at`, and then mints another; nothing it mints is written
//! to disk. The daemon makes one minter, with the [`Trackers`](crate::factory::Trackers), so
//! every caller shares what it keeps.
//!
//! No secret leaves through it: the debug forms of a token, a request and the minter hold
//! neither the token, the JWT nor the key, and every [`MintError`] names the owner and, for a
//! refusal, GitHub's status code only, never what GitHub answered.
//!
//! GitHub is reached through [`Http`]: [`UreqHttp`] in the daemon, a script in tests. The
//! factory calls only [`AppTokens::bot`] yet, for who it is on a project; no call is made with
//! a token it mints.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::base64::encode_url;
use crate::factory::ledger::{WallClock, parse_ts};
use crate::lock::lock;
use crate::secrets::{self, GithubApp, Secrets};
use crate::wall::system_ms;

/// GitHub's REST API, which the daemon's minter calls.
pub const API: &str = "https://api.github.com";

/// How long before its `expires_at` a kept token is minted again, so no caller is handed one
/// that runs out during its call.
pub const RENEW_BEFORE: Duration = Duration::from_secs(5 * 60);

/// How far back a JWT's `iat` is put, for a machine whose clock runs ahead of GitHub's.
const ISSUED_BEFORE: u64 = 60;

/// How long after now a JWT expires, in seconds: inside GitHub's limit of ten minutes.
const JWT_LIFE: u64 = 9 * 60;

/// The `Accept` header GitHub's REST API asks for.
const ACCEPT: &str = "application/vnd.github+json";

/// The REST API version every call asks for.
const API_VERSION: &str = "2022-11-28";

/// The most entries one page of a listing asks for: GitHub's limit.
const PER_PAGE: usize = 100;

/// The most pages of one listing read, so an answer that never ends cannot hold a caller.
const PAGES_MAX: usize = 100;

/// How long one call to GitHub may take, connecting and answering.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// An HTTP method the minter uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

/// One call to GitHub's API: its method, its path from the API's root with its query, and the
/// token it is sent with as `Authorization: Bearer`, the App's JWT or an installation token.
/// Its debug form holds no bearer.
pub struct Request {
    pub method: Method,
    pub path: String,
    pub bearer: String,
    pub body: Option<String>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("bearer", &"[hidden]")
            .field("body", &self.body)
            .finish()
    }
}

/// GitHub's answer: its status code and its body. Its debug form gives the body's length only:
/// a minted token is in it.
pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

/// How the minter reaches GitHub's API.
pub trait Http: Send + Sync {
    /// Sends `request` with `Accept: application/vnd.github+json` and
    /// `X-GitHub-Api-Version: 2022-11-28` and gives GitHub's answer, whatever its status. `Err`
    /// says why no answer came, and never holds the bearer.
    fn send(&self, request: &Request) -> Result<Reply, String>;

    /// The root of the API the paths are sent under, such as [`API`].
    fn api(&self) -> &str;
}

/// [`Http`] over `ureq`.
pub struct UreqHttp {
    base: String,
    agent: ureq::Agent,
}

impl UreqHttp {
    /// GitHub's API at [`API`].
    pub fn github() -> Self {
        Self::at(API)
    }

    /// An API at `base`, such as `http://127.0.0.1:8080`, which the paths are put after.
    pub fn at(base: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(ANSWER_WITHIN))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base.trim_end_matches('/').to_owned(),
            agent,
        }
    }
}

impl std::fmt::Debug for UreqHttp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UreqHttp")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl Http for UreqHttp {
    fn send(&self, request: &Request) -> Result<Reply, String> {
        let url = format!("{}{}", self.base, request.path);
        let bearer = format!("Bearer {}", request.bearer);
        let answer = match request.method {
            Method::Get => with_headers(self.agent.get(&url), &bearer).call(),
            Method::Post => match &request.body {
                Some(body) => with_headers(self.agent.post(&url), &bearer)
                    .header("Content-Type", "application/json")
                    .send(body.as_str()),
                None => with_headers(self.agent.post(&url), &bearer).send_empty(),
            },
        };
        // ureq's errors name the URL, never a header; the bearer is taken out all the same.
        let why = |error: ureq::Error| {
            let text = error.to_string();
            if request.bearer.is_empty() {
                text
            } else {
                text.replace(&request.bearer, "***")
            }
        };
        let mut response = answer.map_err(why)?;
        let status = response.status().as_u16();
        let body = response.body_mut().read_to_string().map_err(why)?;
        Ok(Reply { status, body })
    }

    fn api(&self) -> &str {
        &self.base
    }
}

/// `request` with the bearer and the headers GitHub's REST API asks for.
fn with_headers<B>(request: ureq::RequestBuilder<B>, bearer: &str) -> ureq::RequestBuilder<B> {
    request
        .header("Authorization", bearer)
        .header("Accept", ACCEPT)
        .header("X-GitHub-Api-Version", API_VERSION)
}

/// What the minter gives a caller for an owner: the installation token, when it expires as Unix
/// epoch milliseconds, the App's bot login (`<slug>[bot]`), which GitHub names as the author of
/// what the token writes, and the installation's id. Its debug form holds no token.
#[derive(Clone, PartialEq, Eq)]
pub struct AppToken {
    pub token: String,
    pub expires_at: u64,
    pub bot: String,
    pub installation: u64,
}

impl std::fmt::Debug for AppToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppToken")
            .field("token", &"[hidden]")
            .field("expires_at", &self.expires_at)
            .field("bot", &self.bot)
            .field("installation", &self.installation)
            .finish()
    }
}

/// Why no token was given for an owner. Each names the owner and nothing secret: GitHub's
/// answer is never quoted, only its status code.
#[derive(Debug, thiserror::Error)]
pub enum MintError {
    #[error(
        "no GitHub App is held for {owner}; set one with `foundryd secret set github-app:{owner}`"
    )]
    NoApp { owner: String },
    /// The secret store could not be read, or what it holds for the owner is no App. The reason
    /// is the store's error, which names a secret or the file, never a value.
    #[error("the GitHub App for {owner} could not be read: {reason}")]
    Store { owner: String, reason: String },
    #[error(
        "the private key of the GitHub App held for {owner} does not load; set it again with \
         `foundryd secret set github-app:{owner}`"
    )]
    KeyRefused { owner: String },
    #[error("the GitHub App held for {owner} has no installation on the account {owner}")]
    NoInstallation { owner: String },
    #[error("GitHub refused {call} for the GitHub App of {owner}: HTTP {status}")]
    Refused {
        owner: String,
        call: &'static str,
        status: u16,
    },
    /// GitHub's rate limit refused the call: a 429, or a 403 whose body says so. Only the
    /// status is kept, never the body.
    #[error("GitHub's rate limit refused {call} for the GitHub App of {owner}: HTTP {status}")]
    RateLimited {
        owner: String,
        call: &'static str,
        status: u16,
    },
    #[error("GitHub could not be reached for the GitHub App of {owner}: {reason}")]
    Network { owner: String, reason: String },
    #[error("GitHub's answer to {call} for the GitHub App of {owner} could not be read")]
    Answer { owner: String, call: &'static str },
}

/// Installation tokens of the GitHub Apps this machine holds, minted when asked for and kept
/// in memory, one per owner. Make one per daemon: every caller of one minter shares its tokens.
pub struct AppTokens {
    secrets: Arc<dyn Secrets>,
    http: Arc<dyn Http>,
    wall: WallClock,
    /// The token kept for each owner, by the owner's login as the caller and the store name it.
    held: Mutex<HashMap<String, Held>>,
    /// Each App's slug, by the App's fingerprint: read once for an App, whichever owner holds
    /// it and whether or not the mint that read it went on to fail.
    slugs: Mutex<HashMap<u64, String>>,
}

/// What the minter keeps for an owner.
#[derive(Clone)]
struct Held {
    /// A fingerprint of the App the token was minted with, never the App: a token is kept only
    /// while the store holds the same App for the owner.
    app: u64,
    /// Whether the installation is on all the owner's repos (`repository_selection: all`).
    all_repos: bool,
    token: AppToken,
}

impl std::fmt::Debug for AppTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut owners: Vec<String> = lock(&self.held).keys().cloned().collect();
        owners.sort();
        f.debug_struct("AppTokens")
            .field("owners", &owners)
            .finish_non_exhaustive()
    }
}

impl AppTokens {
    /// A minter that reads Apps from `secrets`, calls GitHub through `http` and reads the time
    /// from `wall`, Unix epoch milliseconds.
    pub fn new(secrets: Arc<dyn Secrets>, http: Arc<dyn Http>, wall: WallClock) -> Self {
        Self {
            secrets,
            http,
            wall,
            held: Mutex::default(),
            slugs: Mutex::default(),
        }
    }

    /// The daemon's minter: GitHub's API through `ureq`, and this machine's wall clock.
    pub fn for_daemon(secrets: Arc<dyn Secrets>) -> Self {
        Self::new(secrets, Arc::new(UreqHttp::github()), Arc::new(system_ms))
    }

    /// An installation token for `owner`'s installation of the App held for `owner`: the kept
    /// one while it has more than [`RENEW_BEFORE`] to run and the store holds the same App,
    /// else a new one. `owner` is named as the store names it (`github-app:<owner>`); only the
    /// installation's account is matched to it whatever its case. Blocks on GitHub while it
    /// mints.
    pub fn token(&self, owner: &str) -> Result<AppToken, MintError> {
        Ok(self.current(owner)?.token)
    }

    pub fn review(&self, owner: &str, repo: &str) -> Result<AppToken, MintError> {
        let app = self.app(owner)?;
        let scope = serde_json::json!({
            "repositories": [repo],
            "permissions": {
                "issues": "write",
                "pull_requests": "write",
                "contents": "read",
                "metadata": "read",
            },
        });
        let held = self.mint_scoped(
            owner,
            &app,
            fingerprint(&app),
            (self.wall)(),
            Some(scope.to_string()),
        )?;
        Ok(held.token)
    }

    /// The bot login of the App held for `owner`, `<slug>[bot]`: the author GitHub names for
    /// what the App's tokens write, and so the factory itself on `owner`'s repos. The slug is
    /// read from `GET /app` once for each App and kept, the same slug a mint reads and keeps,
    /// so whichever comes first reads it for both. Nothing is minted. `owner` is named as the
    /// store names it, as for [`Self::token`]. Blocks on GitHub while it reads the slug.
    pub fn bot(&self, owner: &str) -> Result<String, MintError> {
        let app = self.app(owner)?;
        let mark = fingerprint(&app);
        // Looked up before `slug` would, so a kept slug costs no JWT signing.
        let kept = lock(&self.slugs).get(&mark).cloned();
        let slug = match kept {
            Some(slug) => slug,
            None => self.slug(owner, mark, &app_jwt(owner, &app, (self.wall)())?)?,
        };
        Ok(bot_login(&slug))
    }

    /// Whether the installation of the App held for the owner of `repo`, `<owner>/<name>`,
    /// reaches it: yes when the installation is on all the owner's repos, and when it is on
    /// selected ones, yes only if `GET /installation/repositories`, read page by page with the
    /// installation's token at this call, lists it. The owner is named as the store names it,
    /// as for [`Self::token`]; the repo's full name is matched to the listing whatever its case.
    /// A `repo` with no `/` is reached by none.
    ///
    /// Whether the installation is on all repos is read when its token is minted and kept with
    /// the token, so it is as fresh as the kept token: an installation switched from all repos
    /// to selected ones is seen at the next mint, up to about 55 minutes later for GitHub's
    /// hour-long tokens. Until then a repo left off is still said to be reached, and GitHub
    /// refuses the caller's own call to it.
    pub fn reaches(&self, repo: &str) -> Result<bool, MintError> {
        let Some((owner, _)) = repo.split_once('/') else {
            return Ok(false);
        };
        let held = self.current(owner)?;
        if held.all_repos {
            return Ok(true);
        }
        for page in 1..=PAGES_MAX {
            let path = format!("/installation/repositories?per_page={PER_PAGE}&page={page}");
            let listed: Repositories = self.read(
                owner,
                Method::Get,
                &path,
                &held.token.token,
                "listing the installation's repositories",
            )?;
            let names = &listed.repositories;
            if names.iter().any(|r| r.full_name.eq_ignore_ascii_case(repo)) {
                return Ok(true);
            }
            if names.len() < PER_PAGE {
                break;
            }
        }
        Ok(false)
    }

    /// The App the store holds for `owner`.
    fn app(&self, owner: &str) -> Result<GithubApp, MintError> {
        match secrets::github_app(&*self.secrets, owner) {
            Ok(Some(app)) => Ok(app),
            Ok(None) => Err(MintError::NoApp {
                owner: owner.to_owned(),
            }),
            Err(error) => Err(MintError::Store {
                owner: owner.to_owned(),
                reason: error.to_string(),
            }),
        }
    }

    /// What is kept for `owner`, minted now when nothing usable is kept.
    fn current(&self, owner: &str) -> Result<Held, MintError> {
        let app = self.app(owner)?;
        let mark = fingerprint(&app);
        let now = (self.wall)();
        let key = owner.to_owned();
        let renew_before = u64::try_from(RENEW_BEFORE.as_millis()).unwrap_or(u64::MAX);
        let kept = lock(&self.held)
            .get(&key)
            .filter(|held| {
                held.app == mark && now < held.token.expires_at.saturating_sub(renew_before)
            })
            .cloned();
        if let Some(held) = kept {
            return Ok(held);
        }
        let held = self.mint(owner, &app, mark, now)?;
        lock(&self.held).insert(key, held.clone());
        Ok(held)
    }

    /// A new token for `owner`'s installation of `app`, whose fingerprint is `mark`, at `now`
    /// (Unix epoch milliseconds).
    fn mint(&self, owner: &str, app: &GithubApp, mark: u64, now: u64) -> Result<Held, MintError> {
        self.mint_scoped(owner, app, mark, now, None)
    }

    fn mint_scoped(
        &self,
        owner: &str,
        app: &GithubApp,
        mark: u64,
        now: u64,
        scope: Option<String>,
    ) -> Result<Held, MintError> {
        let jwt = app_jwt(owner, app, now)?;
        let slug = self.slug(owner, mark, &jwt)?;
        let installation = self.installation(owner, &jwt)?;
        let call = "minting an installation token";
        let path = format!("/app/installations/{}/access_tokens", installation.id);
        let minted: Minted = self.send(owner, Method::Post, &path, &jwt, scope, call)?;
        let unreadable = || MintError::Answer {
            owner: owner.to_owned(),
            call,
        };
        let expires_at = parse_ts(&minted.expires_at).ok_or_else(unreadable)?;
        if minted.token.is_empty() {
            return Err(unreadable());
        }
        Ok(Held {
            app: mark,
            all_repos: installation.repository_selection == "all",
            token: AppToken {
                token: minted.token,
                expires_at,
                bot: bot_login(&slug),
                installation: installation.id,
            },
        })
    }

    /// The slug of the App whose fingerprint is `mark`: kept from an earlier read, else read
    /// from `GET /app` with its `jwt` and kept.
    fn slug(&self, owner: &str, mark: u64, jwt: &str) -> Result<String, MintError> {
        if let Some(slug) = lock(&self.slugs).get(&mark) {
            return Ok(slug.clone());
        }
        let call = "reading the App";
        let about: AppAnswer = self.read(owner, Method::Get, "/app", jwt, call)?;
        if about.slug.is_empty() {
            return Err(MintError::Answer {
                owner: owner.to_owned(),
                call,
            });
        }
        lock(&self.slugs).insert(mark, about.slug.clone());
        Ok(about.slug)
    }

    /// The App's installation on the account `owner`, read page by page.
    fn installation(&self, owner: &str, jwt: &str) -> Result<Installation, MintError> {
        for page in 1..=PAGES_MAX {
            let path = format!("/app/installations?per_page={PER_PAGE}&page={page}");
            let listed: Vec<Installation> = self.read(
                owner,
                Method::Get,
                &path,
                jwt,
                "listing the App's installations",
            )?;
            let on = |installation: &&Installation| {
                installation
                    .account
                    .as_ref()
                    .is_some_and(|account| account.login.eq_ignore_ascii_case(owner))
            };
            if let Some(found) = listed.iter().find(on) {
                return Ok(found.clone());
            }
            if listed.len() < PER_PAGE {
                break;
            }
        }
        Err(MintError::NoInstallation {
            owner: owner.to_owned(),
        })
    }

    /// GitHub's answer to one call, read as `T`: a status outside 2xx is
    /// [`MintError::Refused`] (or [`MintError::RateLimited`] for a rate limit), and a body that is no `T` is [`MintError::Answer`].
    fn read<T: DeserializeOwned>(
        &self,
        owner: &str,
        method: Method,
        path: &str,
        bearer: &str,
        call: &'static str,
    ) -> Result<T, MintError> {
        self.send(owner, method, path, bearer, None, call)
    }

    fn send<T: DeserializeOwned>(
        &self,
        owner: &str,
        method: Method,
        path: &str,
        bearer: &str,
        body: Option<String>,
        call: &'static str,
    ) -> Result<T, MintError> {
        let request = Request {
            method,
            path: path.to_owned(),
            bearer: bearer.to_owned(),
            body,
        };
        let reply = self
            .http
            .send(&request)
            .map_err(|reason| MintError::Network {
                owner: owner.to_owned(),
                // `Http` keeps the bearer out of its reason; it is taken out here as well, so
                // no transport can put it in an error.
                reason: if bearer.is_empty() {
                    reason
                } else {
                    reason.replace(bearer, "***")
                },
            })?;
        if !(200..300).contains(&reply.status) {
            let owner = owner.to_owned();
            let status = reply.status;
            // Only a rate limit is one: a 429, or a 403 whose body says so.
            let limited = status == 429
                || (status == 403 && reply.body.to_ascii_lowercase().contains("rate limit"));
            return Err(if limited {
                MintError::RateLimited {
                    owner,
                    call,
                    status,
                }
            } else {
                MintError::Refused {
                    owner,
                    call,
                    status,
                }
            });
        }
        serde_json::from_str(&reply.body).map_err(|_| MintError::Answer {
            owner: owner.to_owned(),
            call,
        })
    }
}

/// A fingerprint of `app`, which tells a replaced App from the one a token was minted with.
fn fingerprint(app: &GithubApp) -> u64 {
    let mut hasher = DefaultHasher::new();
    app.hash(&mut hasher);
    hasher.finish()
}

/// The JWT `app`, held for `owner`, signs at `now` (Unix epoch milliseconds), for a call as the
/// App: refused as [`MintError::KeyRefused`] when its key does not load or sign.
fn app_jwt(owner: &str, app: &GithubApp, now: u64) -> Result<String, MintError> {
    let refused = || MintError::KeyRefused {
        owner: owner.to_owned(),
    };
    let key = app.key_pair().ok_or_else(refused)?;
    jwt(&key, app.app_id, now / 1000).ok_or_else(refused)
}

/// The bot login GitHub gives the App whose slug is `slug`: `<slug>[bot]`.
fn bot_login(slug: &str) -> String {
    format!("{slug}[bot]")
}

/// A JSON Web Token for the App `app_id`, signed RS256 with `key` at `now` (Unix epoch
/// seconds): header `{"alg":"RS256","typ":"JWT"}`, claims `iat` a minute before now, `exp` nine
/// minutes after it and `iss` the App ID. `None` when `ring` cannot sign.
fn jwt(key: &RsaKeyPair, app_id: u64, now: u64) -> Option<String> {
    let header = encode_url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = serde_json::json!({
        "iat": now.saturating_sub(ISSUED_BEFORE),
        "exp": now.saturating_add(JWT_LIFE),
        "iss": app_id,
    });
    let claims = encode_url(claims.to_string().as_bytes());
    let signed = format!("{header}.{claims}");
    let mut signature = vec![0; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        signed.as_bytes(),
        &mut signature,
    )
    .ok()?;
    Some(format!("{signed}.{}", encode_url(&signature)))
}

/// The part of `GET /app` the minter reads.
#[derive(Deserialize)]
struct AppAnswer {
    slug: String,
}

/// The part of an installation in `GET /app/installations` the minter reads.
#[derive(Deserialize, Clone)]
struct Installation {
    id: u64,
    account: Option<Account>,
    repository_selection: String,
}

#[derive(Deserialize, Clone)]
struct Account {
    login: String,
}

/// The part of `POST /app/installations/{id}/access_tokens` the minter reads.
#[derive(Deserialize)]
struct Minted {
    token: String,
    expires_at: String,
}

/// The part of a page of `GET /installation/repositories` the minter reads.
#[derive(Deserialize)]
struct Repositories {
    repositories: Vec<Repository>,
}

#[derive(Deserialize)]
struct Repository {
    full_name: String,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    use super::*;
    use crate::factory::ledger::format_ts;
    use crate::secrets::{GithubApp, MemorySecrets, Secrets, test_app_key_lines, test_app_pem};

    /// 2026-11-26T10:23:12Z, in Unix epoch milliseconds.
    const NOW: u64 = 1_795_688_592_000;
    const HOUR: u64 = 3_600_000;

    /// A clock that stands where the test puts it.
    #[derive(Clone)]
    struct Wall(Arc<AtomicU64>);
    impl Wall {
        fn at(ms: u64) -> Self {
            Self(Arc::new(AtomicU64::new(ms)))
        }
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
        fn set(&self, ms: u64) {
            self.0.store(ms, Ordering::SeqCst);
        }
        fn clock(&self) -> crate::factory::ledger::WallClock {
            let wall = self.clone();
            Arc::new(move || wall.now())
        }
    }

    type Script = Box<dyn Fn(&str, &str) -> Result<Reply, String> + Send + Sync>;

    /// GitHub as a script: each request is answered by `script`, given `"METHOD path"` and its
    /// bearer, and kept as `"METHOD path"` with its bearer.
    struct FakeGitHub {
        script: Script,
        calls: Mutex<Vec<(String, String)>>,
        bodies: Mutex<Vec<Option<String>>>,
    }
    impl FakeGitHub {
        fn new(
            script: impl Fn(&str, &str) -> Result<Reply, String> + Send + Sync + 'static,
        ) -> Self {
            Self {
                script: Box::new(script),
                calls: Mutex::default(),
                bodies: Mutex::default(),
            }
        }
        fn bodies(&self) -> Vec<Option<String>> {
            self.bodies.lock().unwrap().clone()
        }
        fn calls(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(call, _)| call.clone())
                .collect()
        }
        fn bearers(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(_, bearer)| bearer.clone())
                .collect()
        }
        fn count(&self, call: &str) -> usize {
            self.calls().iter().filter(|c| *c == call).count()
        }
    }
    impl Http for FakeGitHub {
        fn send(&self, request: &Request) -> Result<Reply, String> {
            let method = match request.method {
                Method::Get => "GET",
                Method::Post => "POST",
            };
            let call = format!("{method} {}", request.path);
            self.calls
                .lock()
                .unwrap()
                .push((call.clone(), request.bearer.clone()));
            self.bodies.lock().unwrap().push(request.body.clone());
            (self.script)(&call, &request.bearer)
        }

        fn api(&self) -> &str {
            "fake"
        }
    }

    fn ok(status: u16, body: &str) -> Result<Reply, String> {
        Ok(Reply {
            status,
            body: body.to_owned(),
        })
    }

    const SLUG: &str = r#"{"id":5972789,"slug":"original-solutions-foundry"}"#;
    const INSTALLATIONS: &str = r#"[
        {"id":11,"account":{"login":"Original-Solutions"},"repository_selection":"all"},
        {"id":12,"account":{"login":"rawphp"},"repository_selection":"selected"}
    ]"#;
    const PAGE_ONE: &str = "GET /app/installations?per_page=100&page=1";
    const MINT_11: &str = "POST /app/installations/11/access_tokens";
    const MINT_12: &str = "POST /app/installations/12/access_tokens";

    /// GitHub with the App installed on original-solutions (all repos) and rawphp (selected:
    /// `rawphp/one` and `rawphp/two`). Each mint answers `ghs_<installation>_<n>`, expiring an
    /// hour after the wall clock's time then.
    fn github(wall: &Wall) -> FakeGitHub {
        let wall = wall.clone();
        let minted = AtomicU64::new(0);
        FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, INSTALLATIONS),
            MINT_11 | MINT_12 => {
                let n = minted.fetch_add(1, Ordering::SeqCst) + 1;
                let id = if call == MINT_11 { 11 } else { 12 };
                let expires = format_ts(wall.now() + HOUR);
                ok(
                    201,
                    &format!(r#"{{"token":"ghs_{id}_{n}","expires_at":"{expires}"}}"#),
                )
            }
            "GET /installation/repositories?per_page=100&page=1" => ok(
                200,
                r#"{"total_count":2,"repositories":[{"full_name":"rawphp/one"},{"full_name":"RawPHP/Two"}]}"#,
            ),
            other => panic!("unexpected call {other}"),
        })
    }

    fn holding(owners: &[&str]) -> Arc<MemorySecrets> {
        let secrets = MemorySecrets::default();
        for owner in owners {
            secrets
                .set(
                    &format!("github-app:{owner}"),
                    &format!("5972789\n{}", test_app_pem()),
                )
                .unwrap();
        }
        Arc::new(secrets)
    }

    fn minter(secrets: Arc<MemorySecrets>, github: Arc<FakeGitHub>, wall: &Wall) -> AppTokens {
        AppTokens::new(secrets, github, wall.clock())
    }

    /// A JWT's part as bytes: base64url without padding, decoded.
    fn part(text: &str) -> Vec<u8> {
        let mut standard: String = text
            .chars()
            .map(|c| match c {
                '-' => '+',
                '_' => '/',
                c => c,
            })
            .collect();
        while !standard.len().is_multiple_of(4) {
            standard.push('=');
        }
        crate::base64::decode(&standard).unwrap()
    }

    /// Whether `jwt` is signed RS256 by the test key, with its claims at `now_secs`.
    fn assert_signed_at(jwt: &str, now_secs: u64) {
        let app = GithubApp {
            app_id: 5_972_789,
            private_key: test_app_pem(),
        };
        let key = app.key_pair().unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3, "{jwt}");
        let header: serde_json::Value = serde_json::from_slice(&part(parts[0])).unwrap();
        assert_eq!(header, serde_json::json!({"alg": "RS256", "typ": "JWT"}));
        let claims: serde_json::Value = serde_json::from_slice(&part(parts[1])).unwrap();
        assert_eq!(
            claims,
            serde_json::json!({"iat": now_secs - 60, "exp": now_secs + 540, "iss": 5_972_789})
        );
        let signed = format!("{}.{}", parts[0], parts[1]);
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public().as_ref())
            .verify(signed.as_bytes(), &part(parts[2]))
            .expect("signed by the App's key");
    }

    #[test]
    fn a_jwt_is_signed_rs256_with_the_key_and_claims_iat_exp_and_iss() {
        let app = GithubApp {
            app_id: 5_972_789,
            private_key: test_app_pem(),
        };
        let key = app.key_pair().unwrap();
        let jwt = jwt(&key, app.app_id, NOW / 1000).unwrap();
        assert_signed_at(&jwt, NOW / 1000);
    }

    #[test]
    fn a_token_is_minted_by_reading_the_app_its_installations_and_posting_for_a_token() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let token = tokens.token("original-solutions").unwrap();
        assert_eq!(token.token, "ghs_11_1");
        assert_eq!(token.expires_at, NOW + HOUR);
        assert_eq!(token.bot, "original-solutions-foundry[bot]");
        assert_eq!(token.installation, 11);
        assert_eq!(github.calls(), ["GET /app", PAGE_ONE, MINT_11]);
        for bearer in github.bearers() {
            assert_signed_at(&bearer, NOW / 1000);
        }
    }

    #[test]
    fn a_review_token_is_minted_for_one_repo_with_only_the_reviews_permissions_and_never_kept() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let kept = tokens.token("original-solutions").unwrap();
        let review = tokens.review("original-solutions", "foundry").unwrap();
        assert_ne!(review.token, kept.token);
        assert_eq!(review.bot, "original-solutions-foundry[bot]");
        assert_eq!(
            github.calls(),
            ["GET /app", PAGE_ONE, MINT_11, "GET /app", PAGE_ONE, MINT_11]
        );
        let bodies = github.bodies();
        assert_eq!(bodies[2], None);
        let body: serde_json::Value =
            serde_json::from_str(bodies[5].as_deref().expect("a scoped mint has a body")).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "repositories": ["foundry"],
                "permissions": {
                    "issues": "write",
                    "pull_requests": "write",
                    "contents": "read",
                    "metadata": "read",
                },
            })
        );
        assert_eq!(tokens.token("original-solutions").unwrap(), kept);
        assert_eq!(github.count(MINT_11), 2);
    }

    #[test]
    fn the_review_poster_of_an_app_repo_is_its_bot_with_a_token_newer_than_the_kept_one() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = holding(&["original-solutions"]);
        let minter = Arc::new(minter(secrets.clone(), github.clone(), &wall));
        let trackers = crate::factory::credential::Trackers::with_app_tokens(
            secrets.clone(),
            Arc::new(crate::clock::FakeClock::new()),
            minter.clone(),
        );
        let repo = "original-solutions/foundry";
        let Some(crate::factory::credential::Credential::App { token: kept, .. }) =
            trackers.credential(repo, &[])
        else {
            panic!("the App is the credential");
        };
        let poster = trackers.review_poster(repo, &[]).unwrap();
        assert_eq!(poster.login, "original-solutions-foundry[bot]");
        assert_ne!(poster.token, kept);
        let minted: serde_json::Value = serde_json::from_str(
            github
                .bodies()
                .last()
                .and_then(Option::as_deref)
                .expect("the review mint has a body"),
        )
        .unwrap();
        assert_eq!(minted["repositories"], serde_json::json!(["foundry"]));
        assert_eq!(minter.token("original-solutions").unwrap().token, kept);
        assert!(!format!("{poster:?}").contains(&poster.token));

        secrets
            .set("github:softfac-bot", "ghp_loginTokenValue0123456789")
            .unwrap();
        let poster = trackers
            .review_poster("acme/thing", &["softfac-bot".into()])
            .unwrap();
        assert_eq!(poster.login, "softfac-bot");
        assert_eq!(poster.token, "ghp_loginTokenValue0123456789");
        assert!(trackers.review_poster("acme/thing", &[]).is_err());
    }

    #[test]
    fn while_the_apps_mints_back_off_a_review_waits_and_never_posts_as_the_login() {
        let wall = Wall::at(NOW);
        let wall_now = wall.clone();
        let failing = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let fails = failing.clone();
        let minted = AtomicU64::new(0);
        let github = Arc::new(FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, INSTALLATIONS),
            MINT_11 if fails.load(Ordering::SeqCst) => ok(502, "{}"),
            MINT_11 => {
                let n = minted.fetch_add(1, Ordering::SeqCst) + 1;
                let expires = format_ts(wall_now.now() + HOUR);
                ok(
                    201,
                    &format!(r#"{{"token":"ghs_11_{n}","expires_at":"{expires}"}}"#),
                )
            }
            other => panic!("unexpected call {other}"),
        }));
        let secrets = holding(&["original-solutions"]);
        secrets
            .set("github:softfac-bot", "ghp_loginTokenValue0123456789")
            .unwrap();
        let clock = Arc::new(crate::clock::FakeClock::new());
        let trackers = crate::factory::credential::Trackers::with_app_tokens(
            secrets.clone(),
            clock.clone(),
            Arc::new(minter(secrets, github, &wall)),
        );
        let repo = "original-solutions/foundry";
        let logins = ["softfac-bot".to_owned()];
        let Some(crate::factory::credential::Credential::Login { .. }) =
            trackers.credential(repo, &logins)
        else {
            panic!("a failed mint falls back to the login for the factory's own calls");
        };
        for _ in 0..2 {
            let Err(crate::factory::github::NoPoster::Later(_)) =
                trackers.review_poster(repo, &logins)
            else {
                panic!("the review waits for the App");
            };
        }
        failing.store(false, Ordering::SeqCst);
        clock.advance(crate::factory::credential::MINT_BACKOFF);
        let poster = trackers.review_poster(repo, &logins).unwrap();
        assert_eq!(poster.login, "original-solutions-foundry[bot]");
    }

    #[test]
    fn while_the_apps_mints_back_off_a_repo_it_does_not_reach_posts_as_the_login() {
        let wall = Wall::at(NOW);
        let wall_now = wall.clone();
        let failing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fails = failing.clone();
        let minted = AtomicU64::new(0);
        let github = Arc::new(FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, INSTALLATIONS),
            MINT_12 if fails.load(Ordering::SeqCst) => ok(502, "{}"),
            MINT_12 => {
                let n = minted.fetch_add(1, Ordering::SeqCst) + 1;
                let expires = format_ts(wall_now.now() + HOUR);
                ok(
                    201,
                    &format!(r#"{{"token":"ghs_12_{n}","expires_at":"{expires}"}}"#),
                )
            }
            "GET /installation/repositories?per_page=100&page=1" => ok(
                200,
                r#"{"total_count":2,"repositories":[{"full_name":"rawphp/one"},{"full_name":"RawPHP/Two"}]}"#,
            ),
            other => panic!("unexpected call {other}"),
        }));
        let secrets = holding(&["rawphp"]);
        secrets
            .set("github:softfac-bot", "ghp_loginTokenValue0123456789")
            .unwrap();
        let trackers = crate::factory::credential::Trackers::with_app_tokens(
            secrets.clone(),
            Arc::new(crate::clock::FakeClock::new()),
            Arc::new(minter(secrets, github, &wall)),
        );
        let logins = ["softfac-bot".to_owned()];
        let Some(crate::factory::credential::Credential::Login { .. }) =
            trackers.credential("rawphp/three", &logins)
        else {
            panic!("the App does not reach rawphp/three");
        };
        failing.store(true, Ordering::SeqCst);
        let Err(crate::factory::github::NoPoster::Later(_)) =
            trackers.review_poster("rawphp/one", &logins)
        else {
            panic!("a failed mint for a repo the App reaches waits");
        };
        let poster = trackers.review_poster("rawphp/three", &logins).unwrap();
        assert_eq!(poster.login, "softfac-bot");
        let Err(crate::factory::github::NoPoster::Later(_)) =
            trackers.review_poster("rawphp/four", &logins)
        else {
            panic!("a repo whose reach is not known waits out the backoff");
        };
    }

    struct LoginsUnreadable(MemorySecrets);

    impl Secrets for LoginsUnreadable {
        fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
            if name.starts_with("github:") {
                return Err(crate::secrets::SecretsError::Unreadable {
                    path: "/secrets.json".into(),
                });
            }
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), crate::secrets::SecretsError> {
            self.0.set(name, value)
        }
        fn update(
            &self,
            name: &str,
            edit: crate::secrets::Edit<'_>,
        ) -> Result<(), crate::secrets::SecretsError> {
            self.0.update(name, edit)
        }
    }

    #[test]
    fn a_login_poster_whose_token_cannot_be_read_now_is_asked_again() {
        let wall = Wall::at(NOW);
        let secrets: Arc<dyn Secrets> = Arc::new(LoginsUnreadable(MemorySecrets::default()));
        let trackers = crate::factory::credential::Trackers::with_app_tokens(
            secrets.clone(),
            Arc::new(crate::clock::FakeClock::new()),
            Arc::new(AppTokens::new(
                secrets,
                Arc::new(github(&wall)),
                wall.clock(),
            )),
        );
        let Err(crate::factory::github::NoPoster::Later(error)) =
            trackers.review_poster("acme/thing", &["softfac-bot".into()])
        else {
            panic!("the review waits for the store");
        };
        assert!(error.to_string().contains("could not be read"), "{error}");
    }

    #[test]
    fn a_review_mint_github_does_not_answer_is_asked_again_and_one_it_refuses_is_not() {
        use crate::factory::github::{NoPoster, OtherKind, TrackerError};
        let owner = || "acme".to_owned();
        let call = "POST /app/installations/{id}/access_tokens";
        let later = [
            MintError::Refused {
                owner: owner(),
                call,
                status: 503,
            },
            MintError::Network {
                owner: owner(),
                reason: "connection reset".into(),
            },
            MintError::Answer {
                owner: owner(),
                call,
            },
            MintError::Store {
                owner: owner(),
                reason: "the keychain is locked".into(),
            },
        ];
        for error in later {
            let NoPoster::Later(TrackerError::Other {
                kind: OtherKind::NoAnswer,
                ..
            }) = NoPoster::from(error)
            else {
                panic!("not asked again");
            };
        }
        let limited = MintError::RateLimited {
            owner: owner(),
            call,
            status: 429,
        };
        assert!(matches!(
            NoPoster::from(limited),
            NoPoster::Later(TrackerError::RateLimited { .. })
        ));
        let never = [
            MintError::Refused {
                owner: owner(),
                call,
                status: 422,
            },
            MintError::NoApp { owner: owner() },
            MintError::KeyRefused { owner: owner() },
            MintError::NoInstallation { owner: owner() },
        ];
        for error in never {
            assert!(matches!(NoPoster::from(error), NoPoster::Never(_)));
        }
    }

    #[test]
    fn the_bot_is_the_apps_slug_kept_from_one_read_until_a_mint_reads_it_again() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        assert_eq!(
            tokens.bot("original-solutions").unwrap(),
            "original-solutions-foundry[bot]"
        );
        assert_eq!(github.calls(), ["GET /app"]);
        assert_signed_at(&github.bearers()[0], NOW / 1000);
        assert_eq!(
            tokens.bot("original-solutions").unwrap(),
            "original-solutions-foundry[bot]"
        );
        assert_eq!(github.calls(), ["GET /app"]);
        let token = tokens.token("original-solutions").unwrap();
        assert_eq!(token.bot, "original-solutions-foundry[bot]");
        assert_eq!(github.calls(), ["GET /app", "GET /app", PAGE_ONE, MINT_11]);
    }

    #[test]
    fn the_bot_after_a_mint_reuses_the_slug_the_mint_read() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        tokens.token("original-solutions").unwrap();
        assert_eq!(
            tokens.bot("original-solutions").unwrap(),
            "original-solutions-foundry[bot]"
        );
        assert_eq!(github.calls(), ["GET /app", PAGE_ONE, MINT_11]);
    }

    #[test]
    fn the_bot_read_once_stands_when_github_fails_after() {
        let wall = Wall::at(NOW);
        let answered = AtomicU64::new(0);
        let github = Arc::new(FakeGitHub::new(move |call, _| {
            assert_eq!(call, "GET /app");
            if answered.fetch_add(1, Ordering::SeqCst) == 0 {
                ok(200, SLUG)
            } else {
                Err("GitHub did not answer".into())
            }
        }));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        for _ in 0..3 {
            assert_eq!(
                tokens.bot("original-solutions").unwrap(),
                "original-solutions-foundry[bot]"
            );
        }
        // The slug is kept from the one read: GitHub is not asked again, so its failures after
        // that cannot make the factory its login alone.
        assert_eq!(github.calls(), ["GET /app"]);
    }

    #[test]
    fn the_bot_of_an_owner_with_no_app_or_an_app_github_refuses_is_a_failure() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        let error = tokens.bot("acme").unwrap_err();
        assert!(matches!(error, MintError::NoApp { .. }), "{error}");
        assert!(github.calls().is_empty());

        let refusing = Arc::new(FakeGitHub::new(|_, _| ok(401, "{}")));
        let tokens = minter(holding(&["acme"]), refusing.clone(), &wall);
        let error = tokens.bot("acme").unwrap_err();
        assert!(
            matches!(error, MintError::Refused { status: 401, .. }),
            "{error}"
        );
        names_only(&error, "acme", &[]);
        // Nothing is kept from a refusal: the next call reads the App again.
        tokens.bot("acme").unwrap_err();
        assert_eq!(refusing.calls(), ["GET /app", "GET /app"]);

        let empty = Arc::new(FakeGitHub::new(|_, _| ok(200, r#"{"id":1,"slug":""}"#)));
        let tokens = minter(holding(&["acme"]), empty, &wall);
        let error = tokens.bot("acme").unwrap_err();
        assert!(matches!(error, MintError::Answer { .. }), "{error}");
    }

    #[test]
    fn the_installation_is_found_by_its_accounts_login_whatever_its_case() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["ORIGINAL-solutions"]), github, &wall);
        assert_eq!(tokens.token("ORIGINAL-solutions").unwrap().installation, 11);
    }

    /// The App is read for the owner as the caller names it, as the store names it: another
    /// case of the login holds no App.
    #[test]
    fn an_app_is_read_for_the_owner_as_named() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let error = tokens.token("Original-Solutions").unwrap_err();
        assert!(matches!(error, MintError::NoApp { .. }), "{error}");
        let error = tokens.reaches("Original-Solutions/foundry").unwrap_err();
        assert!(matches!(error, MintError::NoApp { .. }), "{error}");
        assert!(github.calls().is_empty());
    }

    #[test]
    fn a_token_is_reused_until_five_minutes_before_it_expires_then_minted_again() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let first = tokens.token("original-solutions").unwrap();
        let renew_at = first.expires_at - 5 * 60 * 1000;

        wall.set(renew_at - 1);
        let again = tokens.token("original-solutions").unwrap();
        assert_eq!(again.token, first.token);
        assert_eq!(github.count(MINT_11), 1);
        assert_eq!(github.count("GET /app"), 1);

        wall.set(renew_at);
        let renewed = tokens.token("original-solutions").unwrap();
        assert_eq!(renewed.token, "ghs_11_2");
        assert_eq!(renewed.expires_at, renew_at + HOUR);
        assert_eq!(github.count(MINT_11), 2);
        assert_eq!(github.count("GET /app"), 2);
    }

    #[test]
    fn a_second_owner_is_minted_apart_and_each_keeps_its_own_token() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(
            holding(&["original-solutions", "rawphp"]),
            github.clone(),
            &wall,
        );
        let first = tokens.token("original-solutions").unwrap();
        let second = tokens.token("rawphp").unwrap();
        assert_eq!(second.installation, 12);
        assert_ne!(first.token, second.token);
        assert_eq!(
            tokens.token("original-solutions").unwrap().token,
            first.token
        );
        assert_eq!(tokens.token("rawphp").unwrap().token, second.token);
        assert_eq!(github.count(MINT_11), 1);
        assert_eq!(github.count(MINT_12), 1);
        assert_eq!(github.count("GET /app"), 2);
    }

    #[test]
    fn minting_writes_nothing_to_the_secret_store() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = holding(&["original-solutions"]);
        let before: BTreeMap<String, String> = secrets.entries().unwrap();
        let tokens = minter(secrets.clone(), github, &wall);
        tokens.token("original-solutions").unwrap();
        assert_eq!(secrets.entries().unwrap(), before);
    }

    #[test]
    fn an_installation_on_all_repos_reaches_any_repo_of_its_owner_without_listing() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        assert!(tokens.reaches("original-solutions/foundry").unwrap());
        assert!(tokens.reaches("original-solutions/Anything").unwrap());
        assert_eq!(github.calls(), ["GET /app", PAGE_ONE, MINT_11]);
    }

    /// Whether an installation is on all repos is read with its token and kept with it: a
    /// switch to selected repos is seen at the next mint, not at the next call.
    #[test]
    fn an_installation_on_all_repos_is_read_as_all_until_its_token_is_renewed() {
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let switched = Arc::new(AtomicU64::new(0));
        let switching = switched.clone();
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if switching.load(Ordering::SeqCst) == 0 {
                return (fine.script)(call, bearer);
            }
            match call {
                PAGE_ONE => ok(
                    200,
                    r#"[{"id":11,"account":{"login":"original-solutions"},"repository_selection":"selected"}]"#,
                ),
                "GET /installation/repositories?per_page=100&page=1" => ok(
                    200,
                    r#"{"total_count":1,"repositories":[{"full_name":"original-solutions/other"}]}"#,
                ),
                _ => (fine.script)(call, bearer),
            }
        }));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let first = tokens.token("original-solutions").unwrap();
        assert!(tokens.reaches("original-solutions/foundry").unwrap());
        switched.store(1, Ordering::SeqCst);

        let renew_at = first.expires_at - 5 * 60 * 1000;
        wall.set(renew_at - 1);
        assert!(tokens.reaches("original-solutions/foundry").unwrap());
        assert_eq!(github.count(MINT_11), 1);
        assert_eq!(github.count(PAGE_ONE), 1);

        wall.set(renew_at);
        assert!(!tokens.reaches("original-solutions/foundry").unwrap());
        assert!(tokens.reaches("original-solutions/other").unwrap());
        assert_eq!(github.count(MINT_11), 2);
        assert_eq!(github.count(PAGE_ONE), 2);
    }

    #[test]
    fn a_selected_installation_reaches_only_the_repos_it_lists() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        assert!(tokens.reaches("rawphp/one").unwrap());
        // GitHub lists `RawPHP/Two`: matched whatever the case on either side.
        assert!(tokens.reaches("rawphp/two").unwrap());
        assert!(tokens.reaches("rawphp/TWO").unwrap());
        assert!(!tokens.reaches("rawphp/three").unwrap());
        // The listing is read with the installation's token, not the App's JWT, on each call.
        let calls = github.calls.lock().unwrap().clone();
        let listings: Vec<&(String, String)> = calls
            .iter()
            .filter(|(call, _)| call.starts_with("GET /installation/repositories"))
            .collect();
        assert_eq!(listings.len(), 4);
        assert!(listings.iter().all(|(_, bearer)| bearer == "ghs_12_1"));
    }

    #[test]
    fn a_repo_taken_off_a_selected_installation_is_not_reached_at_the_next_call() {
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let removed = Arc::new(AtomicU64::new(0));
        let removing = removed.clone();
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if call.starts_with("GET /installation/repositories")
                && removing.load(Ordering::SeqCst) == 1
            {
                ok(
                    200,
                    r#"{"total_count":1,"repositories":[{"full_name":"rawphp/two"}]}"#,
                )
            } else {
                (fine.script)(call, bearer)
            }
        }));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        assert!(tokens.reaches("rawphp/one").unwrap());
        removed.store(1, Ordering::SeqCst);
        assert!(!tokens.reaches("rawphp/one").unwrap());
        // Under the same token.
        assert_eq!(github.count(MINT_12), 1);
    }

    #[test]
    fn a_replaced_app_is_minted_for_at_once_though_its_old_token_still_runs() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = holding(&["original-solutions"]);
        let tokens = minter(secrets.clone(), github.clone(), &wall);
        let first = tokens.token("original-solutions").unwrap();
        secrets
            .set(
                "github-app:original-solutions",
                &format!("42\n{}", test_app_pem()),
            )
            .unwrap();
        let second = tokens.token("original-solutions").unwrap();
        assert_ne!(second.token, first.token);
        assert_eq!(github.count(MINT_11), 2);
        // A new App's slug is read again.
        assert_eq!(github.count("GET /app"), 2);
        let jwt = github.bearers().last().cloned().unwrap();
        let claims: serde_json::Value =
            serde_json::from_slice(&part(jwt.split('.').nth(1).unwrap())).unwrap();
        assert_eq!(claims["iss"], 42);
    }

    /// A key replaced under the same App ID, as a rotation stores it, is minted for at once
    /// too: what is kept follows the key, not only the ID. The test key wrapped at another
    /// width stands in for a new key: the held value differs and the key loads.
    #[test]
    fn a_key_replaced_under_the_same_app_id_is_minted_for_at_once() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = holding(&["original-solutions"]);
        let tokens = minter(secrets.clone(), github.clone(), &wall);
        let first = tokens.token("original-solutions").unwrap();
        let body = test_app_key_lines().concat();
        let chars: Vec<char> = body.chars().collect();
        let rewrapped: Vec<String> = chars.chunks(76).map(|line| line.iter().collect()).collect();
        let rotated = format!(
            "-----BEGIN RSA PRIVATE KEY-----\n{}\n-----END RSA PRIVATE KEY-----",
            rewrapped.join("\n")
        );
        assert_ne!(rotated, test_app_pem());
        secrets
            .set(
                "github-app:original-solutions",
                &format!("5972789\n{rotated}"),
            )
            .unwrap();
        let second = tokens.token("original-solutions").unwrap();
        assert_ne!(second.token, first.token);
        assert_eq!(github.count(MINT_11), 2);
        assert_eq!(github.count("GET /app"), 2);
    }

    #[test]
    fn a_selected_installation_is_listed_page_by_page() {
        let wall = Wall::at(NOW);
        let page = |from: usize, to: usize| {
            let names: Vec<String> = (from..to)
                .map(|n| format!(r#"{{"full_name":"rawphp/repo-{n}"}}"#))
                .collect();
            format!(
                r#"{{"total_count":150,"repositories":[{}]}}"#,
                names.join(",")
            )
        };
        let (first, second) = (page(0, 100), page(100, 150));
        let wall_then = wall.clone();
        let github = Arc::new(FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, INSTALLATIONS),
            MINT_12 => ok(
                201,
                &format!(
                    r#"{{"token":"ghs_12","expires_at":"{}"}}"#,
                    format_ts(wall_then.now() + HOUR)
                ),
            ),
            "GET /installation/repositories?per_page=100&page=1" => ok(200, &first),
            "GET /installation/repositories?per_page=100&page=2" => ok(200, &second),
            other => panic!("unexpected call {other}"),
        }));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        assert!(tokens.reaches("rawphp/repo-140").unwrap());
        assert!(!tokens.reaches("rawphp/repo-150").unwrap());
        assert_eq!(
            github.count("GET /installation/repositories?per_page=100&page=3"),
            0
        );
    }

    #[test]
    fn installations_are_listed_page_by_page() {
        let wall = Wall::at(NOW);
        let others: Vec<String> = (0..100)
            .map(|n| {
                format!(
                    r#"{{"id":{},"account":{{"login":"other-{n}"}},"repository_selection":"all"}}"#,
                    1000 + n
                )
            })
            .collect();
        let first = format!("[{}]", others.join(","));
        let wall_then = wall.clone();
        let github = Arc::new(FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, &first),
            "GET /app/installations?per_page=100&page=2" => ok(200, INSTALLATIONS),
            MINT_12 => ok(
                201,
                &format!(
                    r#"{{"token":"ghs_12","expires_at":"{}"}}"#,
                    format_ts(wall_then.now() + HOUR)
                ),
            ),
            other => panic!("unexpected call {other}"),
        }));
        let tokens = minter(holding(&["rawphp"]), github, &wall);
        assert_eq!(tokens.token("rawphp").unwrap().installation, 12);
    }

    /// The text and the debug form of `error` name `owner` and hold no secret.
    fn names_only(error: &MintError, owner: &str, planted: &[&str]) {
        let text = error.to_string();
        let debug = format!("{error:?}");
        for shown in [&text, &debug] {
            assert!(shown.contains(owner), "{shown}");
            for secret in planted {
                assert!(!shown.contains(secret), "{secret} in {shown}");
            }
            for line in test_app_key_lines() {
                assert!(!shown.contains(&line[..16]), "{shown}");
            }
            assert!(!shown.contains("eyJ"), "a JWT in {shown}");
        }
    }

    #[test]
    fn no_app_held_is_its_own_failure_and_calls_nothing() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::NoApp { .. }), "{error}");
        names_only(&error, "acme", &[]);
        assert!(matches!(
            tokens.token("bad/name").unwrap_err(),
            MintError::NoApp { .. }
        ));
        assert!(github.calls().is_empty());
    }

    #[test]
    fn a_key_that_does_not_load_is_its_own_failure_and_calls_nothing() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = MemorySecrets::default();
        let broken = test_app_pem().replacen(&test_app_key_lines()[4], "", 1);
        secrets
            .set("github-app:acme", &format!("5972789\n{broken}"))
            .unwrap();
        let tokens = minter(Arc::new(secrets), github.clone(), &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::KeyRefused { .. }), "{error}");
        names_only(&error, "acme", &[]);
        assert!(github.calls().is_empty());
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_failure_naming_the_owner() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = MemorySecrets::default();
        secrets
            .set("github-app:acme", "not-digits\nthe-key-itself")
            .unwrap();
        let tokens = minter(Arc::new(secrets), github, &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::Store { .. }), "{error}");
        names_only(&error, "acme", &["the-key-itself", "not-digits"]);
    }

    #[test]
    fn no_installation_for_the_owner_is_its_own_failure() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["acme"]), github.clone(), &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::NoInstallation { .. }), "{error}");
        names_only(&error, "acme", &[]);
        assert_eq!(github.count(MINT_11) + github.count(MINT_12), 0);
    }

    #[test]
    fn a_refusal_by_github_gives_its_status_code_only() {
        let planted = "ghs_planted_token_0123456789";
        for refused in ["GET /app", PAGE_ONE, MINT_11] {
            let wall = Wall::at(NOW);
            let fine = github(&wall);
            let github = Arc::new(FakeGitHub::new(move |call, bearer| {
                if call == refused {
                    // GitHub's body is never read into the error, even when it echoes a secret.
                    ok(401, &format!(r#"{{"message":"bad {bearer} {planted}"}}"#))
                } else {
                    (fine.script)(call, bearer)
                }
            }));
            let tokens = minter(holding(&["original-solutions"]), github, &wall);
            let error = tokens.token("original-solutions").unwrap_err();
            assert!(
                matches!(error, MintError::Refused { status: 401, .. }),
                "{refused}: {error}"
            );
            assert!(error.to_string().contains("401"), "{error}");
            names_only(&error, "original-solutions", &[planted]);
        }
    }

    #[test]
    fn a_refused_listing_of_a_selected_installation_gives_its_status_code() {
        let planted = "ghs_planted_token_0123456789";
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if call.starts_with("GET /installation/repositories") {
                ok(403, &format!(r#"{{"message":"{bearer} {planted}"}}"#))
            } else {
                (fine.script)(call, bearer)
            }
        }));
        let tokens = minter(holding(&["rawphp"]), github, &wall);
        let error = tokens.reaches("rawphp/one").unwrap_err();
        assert!(
            matches!(error, MintError::Refused { status: 403, .. }),
            "{error}"
        );
        names_only(&error, "rawphp", &[planted, "ghs_12_1"]);
    }

    #[test]
    fn only_a_rate_limit_is_a_rate_limit() {
        let cases = [
            (429, "{}", true),
            (
                403,
                r#"{"message":"API rate limit exceeded for installation ID 11."}"#,
                true,
            ),
            (
                403,
                r#"{"message":"You have exceeded a secondary RATE LIMIT."}"#,
                true,
            ),
            (
                403,
                r#"{"message":"This installation has been suspended"}"#,
                false,
            ),
            (401, r#"{"message":"rate limit"}"#, false),
        ];
        for (status, body, limited) in cases {
            let wall = Wall::at(NOW);
            let fine = github(&wall);
            let github = Arc::new(FakeGitHub::new(move |call, bearer| {
                if call.starts_with("GET /installation/repositories") {
                    ok(status, body)
                } else {
                    (fine.script)(call, bearer)
                }
            }));
            let tokens = minter(holding(&["rawphp"]), github, &wall);
            let error = tokens.reaches("rawphp/one").unwrap_err();
            let shown = error.to_string();
            if limited {
                assert!(
                    matches!(&error, MintError::RateLimited { status: s, .. } if *s == status),
                    "{status} {body}: {error}"
                );
                assert!(shown.contains("rate limit"), "{shown}");
            } else {
                assert!(
                    matches!(&error, MintError::Refused { status: s, .. } if *s == status),
                    "{status} {body}: {error}"
                );
            }
            assert!(shown.contains(&status.to_string()), "{shown}");
            assert!(!shown.contains("installation ID"), "{shown}");
            assert!(!shown.contains("suspended"), "{shown}");
        }
    }

    #[test]
    fn a_network_failure_is_its_own_failure() {
        let wall = Wall::at(NOW);
        // A transport that echoes what it was sent: the minter takes the bearer out.
        let github = Arc::new(FakeGitHub::new(|_, bearer| {
            Err(format!("the connection failed sending {bearer}"))
        }));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let error = tokens.token("original-solutions").unwrap_err();
        assert!(matches!(error, MintError::Network { .. }), "{error}");
        assert!(
            error.to_string().contains("the connection failed"),
            "{error}"
        );
        let jwt = github.bearers()[0].clone();
        names_only(&error, "original-solutions", &[&jwt]);
    }

    #[test]
    fn a_network_failure_with_a_token_kept_holds_no_token() {
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if call.starts_with("GET /installation/repositories") {
                Err(format!("reset while sending Bearer {bearer}"))
            } else {
                (fine.script)(call, bearer)
            }
        }));
        let tokens = minter(holding(&["rawphp"]), github, &wall);
        let token = tokens.token("rawphp").unwrap();
        let error = tokens.reaches("rawphp/one").unwrap_err();
        assert!(matches!(error, MintError::Network { .. }), "{error}");
        names_only(&error, "rawphp", &[&token.token]);
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_a_failure_that_quotes_none_of_it() {
        let planted = "ghs_planted_token_0123456789";
        for broken in ["GET /app", PAGE_ONE, MINT_11] {
            let wall = Wall::at(NOW);
            let fine = github(&wall);
            let github = Arc::new(FakeGitHub::new(move |call, bearer| {
                if call == broken {
                    ok(
                        200,
                        &format!(r#"{{"token":"{planted}","expires_at":"soon"}}"#),
                    )
                } else {
                    (fine.script)(call, bearer)
                }
            }));
            let tokens = minter(holding(&["original-solutions"]), github, &wall);
            let error = tokens.token("original-solutions").unwrap_err();
            assert!(
                matches!(error, MintError::Answer { .. }),
                "{broken}: {error}"
            );
            names_only(&error, "original-solutions", &[planted]);
        }
    }

    #[test]
    fn an_empty_token_or_an_empty_slug_is_an_answer_that_cannot_be_read() {
        let expires = format_ts(NOW + HOUR);
        let empty_token = format!(r#"{{"token":"","expires_at":"{expires}"}}"#);
        for (empty, body) in [
            ("GET /app", r#"{"id":5972789,"slug":""}"#.to_owned()),
            (MINT_11, empty_token),
        ] {
            let wall = Wall::at(NOW);
            let fine = github(&wall);
            let github = Arc::new(FakeGitHub::new(move |call, bearer| {
                if call == empty {
                    ok(if call == MINT_11 { 201 } else { 200 }, &body)
                } else {
                    (fine.script)(call, bearer)
                }
            }));
            let tokens = minter(holding(&["original-solutions"]), github, &wall);
            let error = tokens.token("original-solutions").unwrap_err();
            assert!(
                matches!(error, MintError::Answer { .. }),
                "{empty}: {error}"
            );
        }
    }

    #[test]
    fn a_failed_mint_keeps_nothing_and_the_next_call_tries_again() {
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let refuse = Arc::new(AtomicU64::new(1));
        let refusing = refuse.clone();
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if call == MINT_11 && refusing.load(Ordering::SeqCst) == 1 {
                ok(502, "{}")
            } else {
                (fine.script)(call, bearer)
            }
        }));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        assert!(tokens.token("original-solutions").is_err());
        refuse.store(0, Ordering::SeqCst);
        assert_eq!(
            tokens.token("original-solutions").unwrap().token,
            "ghs_11_1"
        );
        assert_eq!(github.count(MINT_11), 2);
        assert_eq!(github.count("GET /app"), 2);
    }

    #[test]
    fn the_debug_forms_hold_no_token_jwt_or_key() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let token = tokens.token("original-solutions").unwrap();
        let jwt = github.bearers()[0].clone();
        let request = Request {
            method: Method::Get,
            path: "/app".into(),
            bearer: jwt.clone(),
            body: None,
        };
        for debug in [
            format!("{token:?}"),
            format!("{tokens:?}"),
            format!("{request:?}"),
        ] {
            assert!(!debug.contains("ghs_11_1"), "{debug}");
            assert!(!debug.contains(&jwt), "{debug}");
            for line in test_app_key_lines() {
                assert!(!debug.contains(&line[..16]), "{debug}");
            }
        }
        assert!(format!("{token:?}").contains("original-solutions-foundry[bot]"));
    }

    /// One HTTP request read off a socket: its request line, lower-cased headers and its body.
    fn read_request(stream: &std::net::TcpStream) -> (String, Vec<(String, String)>, String) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut headers = Vec::new();
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap();
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        let length = headers
            .iter()
            .find(|(name, _)| name == "content-length")
            .map_or(0, |(_, value)| value.parse().unwrap());
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (
            line.trim_end().to_owned(),
            headers,
            String::from_utf8(body).unwrap(),
        )
    }

    #[test]
    fn the_http_client_sends_the_bearer_and_githubs_headers_and_gives_any_status() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in ["201 Created", "404 Not Found"] {
                let (mut stream, _) = listener.accept().unwrap();
                seen.push(read_request(&stream));
                let body = r#"{"ok":true}"#;
                write!(
                    stream,
                    "HTTP/1.1 {answer}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            seen
        });
        let http = UreqHttp::at(&base);
        let posted = http
            .send(&Request {
                method: Method::Post,
                path: "/app/installations/11/access_tokens".into(),
                bearer: "the-jwt".into(),
                body: Some(r#"{"repositories":["foundry"]}"#.into()),
            })
            .unwrap();
        assert_eq!(
            (posted.status, posted.body.as_str()),
            (201, r#"{"ok":true}"#)
        );
        let missing = http
            .send(&Request {
                method: Method::Get,
                path: "/app".into(),
                bearer: "the-token".into(),
                body: None,
            })
            .unwrap();
        assert_eq!(missing.status, 404);
        let seen = server.join().unwrap();
        assert_eq!(
            seen[0].0,
            "POST /app/installations/11/access_tokens HTTP/1.1"
        );
        assert_eq!(seen[1].0, "GET /app HTTP/1.1");
        assert_eq!(seen[0].2, r#"{"repositories":["foundry"]}"#);
        assert_eq!(seen[1].2, "");
        for ((_, headers, _), bearer) in seen.iter().zip(["the-jwt", "the-token"]) {
            let header = |name: &str| {
                headers
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.as_str())
            };
            assert_eq!(header("authorization"), Some(&*format!("Bearer {bearer}")));
            assert_eq!(header("accept"), Some("application/vnd.github+json"));
            assert_eq!(header("x-github-api-version"), Some("2022-11-28"));
        }
        let content_type = |at: usize| {
            seen[at]
                .1
                .iter()
                .find(|(n, _)| n == "content-type")
                .map(|(_, v)| v.clone())
        };
        assert_eq!(content_type(0).as_deref(), Some("application/json"));
        assert_eq!(content_type(1), None);
    }

    #[test]
    fn the_http_client_says_why_github_could_not_be_reached_and_no_bearer() {
        // A port nothing listens on: bound, then let go.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let reason = UreqHttp::at(&base)
            .send(&Request {
                method: Method::Get,
                path: "/app".into(),
                bearer: "the-jwt-0123456789".into(),
                body: None,
            })
            .unwrap_err();
        assert!(!reason.is_empty());
        assert!(!reason.contains("the-jwt-0123456789"), "{reason}");
    }

    #[test]
    fn the_daemons_minter_calls_githubs_api_on_this_machines_wall_clock() {
        assert_eq!(API, "https://api.github.com");
        assert_eq!(RENEW_BEFORE, std::time::Duration::from_secs(300));
        let tokens = AppTokens::for_daemon(Arc::new(MemorySecrets::default()));
        assert_eq!(tokens.http.api(), API);
        let system = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        assert!((tokens.wall)().abs_diff(system) < 5_000);
    }

    mod a_renamed_app {
        use super::*;

        const OWNER: &str = "original-solutions";
        const OLD: &str = "original-solutions-foundry[bot]";
        const NEW: &str = "foundry-by-original-solutions[bot]";
        const RENAMED: &str = r#"{"id":5972789,"slug":"foundry-by-original-solutions"}"#;

        type AppRead = Arc<Mutex<Result<(u16, String), String>>>;

        fn github_reading(wall: &Wall) -> (Arc<FakeGitHub>, AppRead) {
            let fine = github(wall);
            let read: AppRead = Arc::new(Mutex::new(Ok((200, SLUG.to_owned()))));
            let reading = read.clone();
            let github = FakeGitHub::new(move |call, bearer| {
                if call != "GET /app" {
                    return (fine.script)(call, bearer);
                }
                reading
                    .lock()
                    .unwrap()
                    .clone()
                    .map(|(status, body)| Reply { status, body })
            });
            (Arc::new(github), read)
        }

        fn answer(read: &AppRead, status: u16, body: &str) {
            *read.lock().unwrap() = Ok((status, body.to_owned()));
        }

        #[test]
        fn is_named_by_the_next_mint_and_by_the_bot_after_it() {
            let wall = Wall::at(NOW);
            let (github, read) = github_reading(&wall);
            let tokens = minter(holding(&[OWNER]), github.clone(), &wall);
            let first = tokens.token(OWNER).unwrap();
            assert_eq!(first.bot, OLD);

            answer(&read, 200, RENAMED);
            let renew_at = first.expires_at - 5 * 60 * 1000;
            wall.set(renew_at - 1);
            assert_eq!(tokens.token(OWNER).unwrap(), first);
            assert_eq!(tokens.bot(OWNER).unwrap(), OLD);
            assert_eq!(github.count("GET /app"), 1);

            wall.set(renew_at);
            let renewed = tokens.token(OWNER).unwrap();
            assert_eq!(renewed.token, "ghs_11_2");
            assert_eq!(renewed.bot, NEW);
            assert_eq!(tokens.bot(OWNER).unwrap(), NEW);
            assert_eq!(github.count("GET /app"), 2);
        }

        #[test]
        fn is_named_by_the_mint_of_a_review_and_of_a_reach() {
            for mint in [
                (|tokens| tokens.review(OWNER, "foundry").map(drop)) as fn(&AppTokens) -> _,
                |tokens| tokens.reaches("original-solutions/foundry").map(drop),
            ] {
                let wall = Wall::at(NOW);
                let (github, read) = github_reading(&wall);
                let tokens = minter(holding(&[OWNER]), github, &wall);
                assert_eq!(tokens.bot(OWNER).unwrap(), OLD);
                answer(&read, 200, RENAMED);
                mint(&tokens).unwrap();
                assert_eq!(tokens.bot(OWNER).unwrap(), NEW);
            }
        }

        #[test]
        fn keeps_its_kept_name_through_a_mint_whose_read_of_it_fails() {
            let failures = [
                Err("GitHub did not answer".to_owned()),
                Ok((401, "{}".to_owned())),
                Ok((429, "{}".to_owned())),
                Ok((200, "not the App".to_owned())),
                Ok((200, r#"{"id":5972789,"slug":""}"#.to_owned())),
            ];
            for failure in failures {
                let wall = Wall::at(NOW);
                let (github, read) = github_reading(&wall);
                let tokens = minter(holding(&[OWNER]), github.clone(), &wall);
                let first = tokens.token(OWNER).unwrap();

                *read.lock().unwrap() = failure.clone();
                wall.set(first.expires_at);
                let renewed = tokens.token(OWNER).unwrap();
                assert_eq!(renewed.token, "ghs_11_2", "{failure:?}");
                assert_eq!(renewed.bot, OLD, "{failure:?}");
                assert_eq!(tokens.bot(OWNER).unwrap(), OLD, "{failure:?}");
                assert_eq!(github.count("GET /app"), 2, "{failure:?}");

                answer(&read, 200, RENAMED);
                wall.set(renewed.expires_at);
                assert_eq!(tokens.token(OWNER).unwrap().bot, NEW, "{failure:?}");
                assert_eq!(tokens.bot(OWNER).unwrap(), NEW, "{failure:?}");
            }
        }

        #[test]
        fn is_not_given_the_kept_name_of_an_app_it_replaced() {
            let wall = Wall::at(NOW);
            let (github, read) = github_reading(&wall);
            let secrets = holding(&[OWNER]);
            let tokens = minter(secrets.clone(), github.clone(), &wall);
            assert_eq!(tokens.token(OWNER).unwrap().bot, OLD);

            secrets
                .set(
                    "github-app:original-solutions",
                    &format!("42\n{}", test_app_pem()),
                )
                .unwrap();
            answer(&read, 401, "{}");
            let error = tokens.token(OWNER).unwrap_err();
            assert!(
                matches!(error, MintError::Refused { status: 401, .. }),
                "{error}"
            );
            assert_eq!(github.count(MINT_11), 1);
        }
    }
}
