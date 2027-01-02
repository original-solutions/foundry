use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::ActingAs;

use super::{github, lock};
use crate::clock::Clock;
use crate::git_auth::{first_login_with_token, usable_token};
use crate::secrets::Secrets;

#[derive(Clone)]
pub struct Trackers {
    pub(super) secrets: Arc<dyn Secrets>,
    clock: Arc<dyn Clock>,
    pub(super) budgets: Arc<github::Budgets>,
    app_tokens: Arc<github::app::AppTokens>,
    bots: Arc<Bots>,
    mints_failing: Arc<Mutex<BTreeMap<String, Duration>>>,
    pub(super) reached: Arc<Mutex<BTreeMap<String, (bool, Duration)>>>,
    to_install: Arc<Mutex<BTreeMap<String, (u64, String)>>>,
    wall: crate::factory::ledger::WallClock,
    chosen: Arc<Mutex<BTreeMap<String, Chose>>>,
    #[cfg(test)]
    program: Option<PathBuf>,
}

const LISTING: &str = "listing the installation's repositories";

pub(super) const MINT_BACKOFF: Duration = Duration::from_secs(60);

pub(super) const REACH_KEPT: Duration = Duration::from_secs(300);

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Credential {
    App {
        owner: String,
        slug: String,
        token: String,
    },
    Login {
        login: String,
        token: String,
    },
}

impl Credential {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::App { owner, .. } => Trackers::app_label(owner),
            Self::Login { login, .. } => login.clone(),
        }
    }

    fn acting_as(&self) -> ActingAs {
        match self {
            Self::App { slug, .. } => ActingAs::App { slug: slug.clone() },
            Self::Login { login, .. } => ActingAs::Login {
                login: login.clone(),
            },
        }
    }

    fn token(&self) -> &str {
        match self {
            Self::App { token, .. } | Self::Login { token, .. } => token,
        }
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("label", &self.label())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
enum Chose {
    App { owner: String },
    Login { login: String },
}

impl Trackers {
    pub(crate) fn new(secrets: Arc<dyn Secrets>, clock: Arc<dyn Clock>) -> Self {
        let app_tokens = Arc::new(github::app::AppTokens::for_daemon(secrets.clone()));
        Self::with_app_tokens(secrets, clock, app_tokens)
    }

    pub(crate) fn with_app_tokens(
        secrets: Arc<dyn Secrets>,
        clock: Arc<dyn Clock>,
        app_tokens: Arc<github::app::AppTokens>,
    ) -> Self {
        Self {
            secrets,
            clock,
            budgets: Arc::default(),
            app_tokens,
            bots: Arc::default(),
            mints_failing: Arc::default(),
            reached: Arc::default(),
            to_install: Arc::default(),
            wall: Arc::new(crate::wall::system_ms),
            chosen: Arc::default(),
            #[cfg(test)]
            program: None,
        }
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn with_wall(mut self, wall: crate::factory::ledger::WallClock) -> Self {
        self.wall = wall;
        self
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = Some(program.into());
        self
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn budget(&self, label: &str) -> Arc<Mutex<github::LoginBudget>> {
        self.budgets.of(label)
    }

    pub(crate) fn credential(&self, repo: &str, logins: &[String]) -> Option<Credential> {
        let owner = super::repo_owner(repo);
        let chosen = self
            .app_credential(repo, owner)
            .or_else(|| self.login_credential(logins));
        let remember = chosen.as_ref().map(|credential| match credential {
            Credential::App { owner, .. } => Chose::App {
                owner: owner.clone(),
            },
            Credential::Login { login, .. } => Chose::Login {
                login: login.clone(),
            },
        });
        let mut all = lock(&self.chosen);
        match remember {
            Some(chose) => all.insert(repo.to_ascii_lowercase(), chose),
            None => all.remove(&repo.to_ascii_lowercase()),
        };
        drop(all);
        chosen
    }

    fn app_credential(&self, repo: &str, owner: &str) -> Option<Credential> {
        let now = self.clock.now();
        if self.mint_backs_off(owner, now) {
            return None;
        }
        let reach = if self.app_paused(owner, now) {
            Ok(lock(&self.reached)
                .get(&repo.to_ascii_lowercase())
                .is_none_or(|(reached, _)| *reached))
        } else {
            self.reaches(repo, now)
        };
        match reach {
            Ok(true) => self.app_token(owner, now),
            Ok(false) => {
                self.mint_went_well(owner);
                None
            }
            Err(error) => {
                self.mint_failed(owner, &error, now);
                None
            }
        }
    }

    fn app_token(&self, owner: &str, now: Duration) -> Option<Credential> {
        if self.mint_backs_off(owner, now) {
            return None;
        }
        match self.app_tokens.token(owner) {
            Ok(held) => {
                self.mint_went_well(owner);
                self.forget_to_install(owner);
                Some(Credential::App {
                    owner: owner.to_owned(),
                    slug: held
                        .bot
                        .strip_suffix("[bot]")
                        .unwrap_or(&held.bot)
                        .to_owned(),
                    token: held.token,
                })
            }
            Err(error) => {
                if matches!(error, github::app::MintError::NoInstallation { .. }) {
                    self.keep_to_install(owner, owner);
                }
                self.mint_failed(owner, &error, now);
                None
            }
        }
    }

    fn reaches(&self, repo: &str, now: Duration) -> Result<bool, github::app::MintError> {
        let key = repo.to_ascii_lowercase();
        if let Some((reached, at)) = lock(&self.reached).get(&key).copied()
            && now.saturating_sub(at) < REACH_KEPT
        {
            return Ok(reached);
        }
        let owner = super::repo_owner(repo);
        let reached = match self.app_tokens.reaches(repo) {
            Ok(reached) => {
                self.forget_to_install(owner);
                if reached {
                    self.forget_to_install(repo);
                } else {
                    self.keep_to_install(repo, owner);
                }
                reached
            }
            Err(github::app::MintError::RateLimited { call: LISTING, .. }) => {
                let kept = lock(&self.reached).get(&key).map(|(reached, _)| *reached);
                kept.unwrap_or(true)
            }
            Err(error) => {
                if matches!(error, github::app::MintError::NoInstallation { .. }) {
                    self.keep_to_install(owner, owner);
                }
                return Err(error);
            }
        };
        lock(&self.reached).insert(key, (reached, now));
        Ok(reached)
    }

    fn app_label(owner: &str) -> String {
        format!("app:{}", owner.to_ascii_lowercase())
    }

    fn app_paused(&self, owner: &str, now: Duration) -> bool {
        let budget = self.budgets.of(&Self::app_label(owner));
        lock(&budget)
            .spent_until
            .values()
            .any(|spent| now < spent.until)
    }

    fn mint_went_well(&self, owner: &str) {
        lock(&self.mints_failing).remove(&owner.to_ascii_lowercase());
    }

    fn mint_backs_off(&self, owner: &str, now: Duration) -> bool {
        lock(&self.mints_failing)
            .get(&owner.to_ascii_lowercase())
            .is_some_and(|at| now.saturating_sub(*at) < MINT_BACKOFF)
    }

    fn mint_failed(&self, owner: &str, error: &github::app::MintError, now: Duration) {
        if matches!(error, github::app::MintError::NoApp { .. }) {
            self.mint_went_well(owner);
        } else if lock(&self.mints_failing)
            .insert(owner.to_ascii_lowercase(), now)
            .is_none()
        {
            tracing::warn!(
                "factory: no token could be minted for the GitHub App of {owner}, so the factory \
                 uses its logins on {owner}'s projects until one can: {error}"
            );
        }
    }

    fn login_credential(&self, logins: &[String]) -> Option<Credential> {
        let login = match first_login_with_token(&*self.secrets, logins) {
            Ok(found) => found?,
            Err(error) => {
                tracing::warn!(
                    "factory: the tokens of the project's logins could not be read: {error}"
                );
                return None;
            }
        };
        let token = usable_token(&*self.secrets, &login).ok().flatten()?;
        Some(Credential::Login { login, token })
    }

    pub(crate) fn tracker(
        &self,
        repo: &str,
        logins: &[String],
    ) -> Option<(github::GhCli, ActingAs)> {
        let credential = self.credential(repo, logins)?;
        let acting = credential.acting_as();
        let label = credential.label();
        let gh = github::GhCli::new(
            label.clone(),
            credential.token(),
            self.clock.clone(),
            self.budgets.of(&label),
        )
        .with_wall(self.wall.clone());
        #[cfg(test)]
        let gh = match &self.program {
            Some(program) => gh.with_program(program),
            None => gh,
        };
        Some((gh, acting))
    }

    fn keep_to_install(&self, repo_or_owner: &str, owner: &str) {
        let Ok(mark) = self.app_tokens.held_mark(owner) else {
            return;
        };
        if let Some(slug) = self.app_tokens.kept_slug(mark) {
            lock(&self.to_install).insert(repo_or_owner.to_ascii_lowercase(), (mark, slug));
        }
    }

    fn forget_to_install(&self, repo_or_owner: &str) {
        lock(&self.to_install).remove(&repo_or_owner.to_ascii_lowercase());
    }

    pub(crate) fn app_lacks_actions(&self, repo: &str) -> bool {
        self.app_tokens.writes_actions(super::repo_owner(repo)) == Some(false)
    }

    pub(crate) fn app_to_install(&self, repo: &str) -> Option<String> {
        let owner = super::repo_owner(repo);
        let held = match self.app_tokens.held_mark(owner) {
            Ok(mark) => Some(mark),
            Err(github::app::MintError::NoApp { .. }) => {
                self.forget_to_install(owner);
                self.forget_to_install(repo);
                return None;
            }
            Err(_) => None,
        };
        let mut kept = lock(&self.to_install);
        [owner, repo].into_iter().find_map(|name| {
            let name = name.to_ascii_lowercase();
            let (mark, slug) = kept.get(&name).cloned()?;
            if held.is_some_and(|held| held != mark) {
                kept.remove(&name);
                return None;
            }
            Some(slug)
        })
    }

    pub(crate) fn git_token(&self, repo: &str, logins: &[String]) -> Option<(String, String)> {
        let chose = lock(&self.chosen).get(&repo.to_ascii_lowercase()).cloned();
        let served = match chose {
            None => return self.credential(repo, logins).map(given),
            Some(Chose::App { owner }) => self.app_token(&owner, self.clock.now()),
            Some(Chose::Login { login }) => {
                if !crate::secrets::lists_login(logins, &login) {
                    return self.credential(repo, logins).map(given);
                }
                usable_token(&*self.secrets, &login)
                    .ok()
                    .flatten()
                    .map(|token| Credential::Login { login, token })
            }
        };
        served.or_else(|| self.login_credential(logins)).map(given)
    }

    pub(crate) fn review_poster(
        &self,
        repo: &str,
        logins: &[String],
    ) -> Result<github::Poster, github::NoPoster> {
        use github::app::MintError;
        let (owner, name) = repo.split_once('/').unwrap_or((repo, repo));
        let now = self.clock.now();
        let reach = if self.mint_backs_off(owner, now) {
            let kept = lock(&self.reached)
                .get(&repo.to_ascii_lowercase())
                .map(|(reached, _)| *reached);
            if kept != Some(false) {
                return Err(github::NoPoster::Later(github::TrackerError::Other {
                    kind: github::OtherKind::NoAnswer,
                    message: format!(
                        "the GitHub App of {owner} could not mint a token a moment ago, so the \
                         review waits for it"
                    ),
                }));
            }
            Ok(false)
        } else {
            self.reaches(repo, now)
        };
        let minted = reach.and_then(|reached| {
            if reached {
                self.app_tokens.review(owner, name).map(Some)
            } else {
                Ok(None)
            }
        });
        match minted {
            Ok(Some(held)) => {
                self.mint_went_well(owner);
                Ok(github::Poster {
                    login: held.bot,
                    token: held.token,
                })
            }
            Ok(None) | Err(MintError::NoApp { .. } | MintError::NoInstallation { .. }) => {
                self.login_poster(repo, logins)
            }
            Err(error) => {
                self.mint_failed(owner, &error, now);
                Err(github::NoPoster::from(error))
            }
        }
    }

    fn login_poster(
        &self,
        repo: &str,
        logins: &[String],
    ) -> Result<github::Poster, github::NoPoster> {
        let unreadable = |error: crate::secrets::SecretsError| {
            github::NoPoster::Later(github::TrackerError::Other {
                kind: github::OtherKind::NoAnswer,
                message: format!("the tokens of the project's logins could not be read: {error}"),
            })
        };
        let none = || github::NoPoster::Never(format!("no GitHub App or login can post on {repo}"));
        let login = first_login_with_token(&*self.secrets, logins)
            .map_err(unreadable)?
            .ok_or_else(none)?;
        let token = usable_token(&*self.secrets, &login)
            .map_err(unreadable)?
            .ok_or_else(none)?;
        Ok(github::Poster { login, token })
    }

    pub(crate) fn arbiter_posting(
        &self,
        login: &str,
        repo: &str,
        logins: &[String],
    ) -> github::ArbiterPosting {
        let (trackers, login) = (self.clone(), login.to_owned());
        let (repo, logins) = (repo.to_owned(), logins.to_vec());
        Arc::new(move || {
            if login.is_empty() {
                trackers.review_poster(&repo, &logins)
            } else {
                trackers.arbiter_poster(&login)
            }
        })
    }

    pub(crate) fn director_posting(
        &self,
        repo: &str,
        logins: &[String],
    ) -> github::DirectorPosting {
        let (asked, asked_repo, asked_logins) = (self.clone(), repo.to_owned(), logins.to_vec());
        let (trackers, repo, logins) = (self.clone(), repo.to_owned(), logins.to_vec());
        github::DirectorPosting::new(
            move || {
                asked
                    .director_credential(&asked_repo, &asked_logins)
                    .map(|_| ())
            },
            move || trackers.director_poster(&repo, &logins),
        )
    }

    pub(crate) fn ruling_posting(&self) -> github::RulingPosting {
        let trackers = self.clone();
        Arc::new(move |poster| trackers.ruling_poster(poster))
    }

    fn ruling_poster(&self, poster: github::Poster) -> Arc<dyn github::DirectorPoster> {
        let (gh, hider) = self.posting_as(&poster.login, &poster.token);
        Arc::new(github::GhDirector::new(
            &poster.login,
            poster.token,
            hider,
            gh,
        ))
    }

    pub(crate) fn council_posting(&self) -> github::CouncilPosting {
        let trackers = self.clone();
        Arc::new(move |poster| trackers.council_poster(poster))
    }

    fn council_poster(&self, poster: github::Poster) -> Arc<dyn github::CouncilPoster> {
        let (gh, hider) = self.posting_as(&poster.login, &poster.token);
        Arc::new(github::GhCouncil::new(poster, hider, gh))
    }

    fn posting_as(&self, login: &str, token: &str) -> (github::GhCli, github::Hider) {
        let gh = github::GhCli::new(
            login.to_owned(),
            token.to_owned(),
            self.clock.clone(),
            self.budgets.of(login),
        )
        .with_wall(self.wall.clone());
        #[cfg(test)]
        let gh = match &self.program {
            Some(program) => gh.with_program(program),
            None => gh,
        };
        (gh, crate::secrets::hiding(self.secrets.clone()))
    }

    fn director_credential(
        &self,
        repo: &str,
        logins: &[String],
    ) -> Result<Credential, github::NoPoster> {
        if let Some(credential) = self.credential(repo, logins) {
            return Ok(credential);
        }
        let owner = super::repo_owner(repo);
        if self.mint_backs_off(owner, self.clock.now()) {
            return Err(github::NoPoster::Later(github::TrackerError::Other {
                kind: github::OtherKind::NoAnswer,
                message: format!(
                    "the GitHub App of {owner} could not mint a token a moment ago, so the \
                     Director's post waits for it"
                ),
            }));
        }
        match first_login_with_token(&*self.secrets, logins) {
            Ok(None) => Err(github::NoPoster::Never(format!(
                "no GitHub App or login can post on {repo}"
            ))),
            Ok(Some(_)) | Err(_) => Err(github::NoPoster::Later(github::TrackerError::Other {
                kind: github::OtherKind::NoAnswer,
                message: "the secret store could not be read".into(),
            })),
        }
    }

    fn director_poster(
        &self,
        repo: &str,
        logins: &[String],
    ) -> Result<Arc<dyn github::DirectorPoster>, github::NoPoster> {
        let credential = self.director_credential(repo, logins)?;
        let login = match &credential {
            Credential::App { slug, .. } => format!("{slug}[bot]"),
            Credential::Login { login, .. } => login.clone(),
        };
        let (gh, hider) = self.posting_as(&credential.label(), credential.token());
        Ok(Arc::new(github::GhDirector::new(
            &login,
            credential.token().to_owned(),
            hider,
            gh,
        )))
    }

    fn arbiter_poster(&self, login: &str) -> Result<github::Poster, github::NoPoster> {
        match usable_token(&*self.secrets, login) {
            Ok(Some(token)) => Ok(github::Poster {
                login: login.to_owned(),
                token,
            }),
            Ok(None) => Err(github::NoPoster::Missing(format!(
                "the fleet holds no secret github:{login} for the Director"
            ))),
            Err(_) => Err(github::NoPoster::Later(github::TrackerError::Other {
                kind: github::OtherKind::NoAnswer,
                message: "the secret store could not be read".into(),
            })),
        }
    }

    pub fn app_tokens(&self) -> &Arc<github::app::AppTokens> {
        &self.app_tokens
    }

    pub(crate) fn bot(&self, owner: &str) -> Option<String> {
        self.bots.of(owner, self.app_tokens.bot(owner))
    }

    pub(crate) fn known_bot(&self, owner: &str) -> Result<Option<String>, String> {
        let read = self.app_tokens.bot(owner);
        let failed = match &read {
            Ok(_) | Err(github::app::MintError::NoApp { .. }) => None,
            Err(error) => Some(error.to_string()),
        };
        let bot = self.bots.of(owner, read);
        failed.map_or(Ok(bot), Err)
    }

    pub(crate) fn gh(&self, login: &str) -> Option<github::GhCli> {
        let token = match usable_token(&*self.secrets, login) {
            Ok(token) => token?,
            Err(error) => {
                tracing::warn!("factory: the token for {login} could not be read: {error}");
                return None;
            }
        };
        Some(github::GhCli::new(
            login,
            token,
            self.clock.clone(),
            self.budgets.of(login),
        ))
    }
}

fn given(credential: Credential) -> (String, String) {
    let label = credential.label();
    match credential {
        Credential::App { token, .. } | Credential::Login { token, .. } => (label, token),
    }
}

#[derive(Debug, Default)]
pub(crate) struct Bots {
    failing: Mutex<BTreeSet<String>>,
}

impl Bots {
    pub(crate) fn of(
        &self,
        owner: &str,
        read: Result<String, github::app::MintError>,
    ) -> Option<String> {
        match read {
            Ok(bot) => {
                lock(&self.failing).remove(owner);
                Some(bot)
            }
            Err(github::app::MintError::NoApp { .. }) => {
                lock(&self.failing).remove(owner);
                None
            }
            Err(error) => {
                if lock(&self.failing).insert(owner.to_owned()) {
                    tracing::warn!(
                        "factory: the GitHub App bot for {owner} could not be read, so the \
                         factory is its login alone on {owner}'s projects: {error}"
                    );
                }
                None
            }
        }
    }
}

pub(super) fn token_mark_in(secrets: &dyn Secrets, login: &str) -> Result<Option<u64>, String> {
    use std::hash::{Hash, Hasher};
    let token = usable_token(secrets, login).map_err(|e| e.to_string())?;
    Ok(token.map(|token| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        token.hash(&mut hasher);
        hasher.finish()
    }))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod arbiter {
    use std::sync::{Arc, Mutex};

    use super::Trackers;
    use crate::clock::FakeClock;
    use crate::factory::github::{NoPoster, Poster};
    use crate::secrets::{Edit, MemorySecrets, Secrets, SecretsError};

    fn trackers(secrets: impl Secrets + 'static) -> Trackers {
        Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new()))
    }

    struct Recording {
        inner: MemorySecrets,
        read: Arc<Mutex<Vec<String>>>,
    }

    impl Secrets for Recording {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.read.lock().unwrap().push(name.to_owned());
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
    }

    fn both_held() -> (Recording, Arc<Mutex<Vec<String>>>) {
        let inner = MemorySecrets::default();
        inner.set("github:foundry-arbiter", "ghp_arbiter").unwrap();
        inner.set("github:other-bot", "ghp_other").unwrap();
        let read = Arc::new(Mutex::new(Vec::new()));
        (
            Recording {
                inner,
                read: read.clone(),
            },
            read,
        )
    }

    #[test]
    fn the_arbiter_posts_with_the_fleet_secret_of_its_login() {
        let secrets = MemorySecrets::default();
        secrets
            .set("github:foundry-arbiter", "ghp_arbiter")
            .unwrap();
        let poster =
            trackers(secrets).arbiter_posting("foundry-arbiter", REPO, &logins())().unwrap();
        assert_eq!(
            poster,
            Poster {
                login: "foundry-arbiter".into(),
                token: "ghp_arbiter".into(),
            }
        );
    }

    #[test]
    fn the_posting_bound_to_the_settings_login_reads_no_other_login_s_secret() {
        let (secrets, read) = both_held();
        let poster =
            trackers(secrets).arbiter_posting("foundry-arbiter", REPO, &logins())().unwrap();
        assert_eq!(poster.login, "foundry-arbiter");
        let read = read.lock().unwrap().clone();
        assert!(!read.is_empty());
        assert!(
            read.iter().all(|name| name == "github:foundry-arbiter"),
            "{read:?}"
        );
    }

    const REPO: &str = "rawphp/softfac";

    fn logins() -> Vec<String> {
        vec!["other-bot".to_owned()]
    }

    #[test]
    fn a_project_naming_no_director_login_posts_a_ruling_with_its_own_connection() {
        let (secrets, read) = both_held();
        let poster = trackers(secrets).arbiter_posting("", REPO, &logins())().unwrap();
        assert_eq!(
            (poster.login.as_str(), poster.token.as_str()),
            ("other-bot", "ghp_other")
        );
        let read = read.lock().unwrap().clone();
        assert!(
            !read.contains(&"github:foundry-arbiter".to_owned()),
            "{read:?}"
        );
    }

    #[test]
    fn a_project_naming_no_director_login_and_holding_no_login_posts_no_ruling() {
        let secrets = MemorySecrets::default();
        secrets
            .set("github:foundry-arbiter", "ghp_arbiter")
            .unwrap();
        let posting = trackers(secrets).arbiter_posting("", REPO, &logins())();
        assert!(posting.is_err(), "{posting:?}");
    }

    #[test]
    fn a_director_login_with_no_secret_is_a_missing_secret_and_names_it() {
        let secrets = MemorySecrets::default();
        secrets.set("github:other-bot", "ghp_other").unwrap();
        match trackers(secrets).arbiter_posting("foundry-arbiter", REPO, &logins())() {
            Err(NoPoster::Missing(why)) => assert_eq!(
                why,
                "the fleet holds no secret github:foundry-arbiter for the Director"
            ),
            other => panic!("{other:?}"),
        }
    }

    struct Unreadable;

    impl Secrets for Unreadable {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: std::path::PathBuf::from("/secret/ghp_leak"),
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
    fn a_store_that_cannot_be_read_is_a_later_and_quotes_no_error() {
        match trackers(Unreadable).arbiter_posting("foundry-arbiter", REPO, &logins())() {
            Err(NoPoster::Later(error)) => {
                let text = format!("{error:?} {error}");
                assert!(!text.contains("ghp_leak"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::Trackers;
    use crate::clock::FakeClock;
    use crate::factory::github::gh::testing::fake_gh;
    use crate::factory::github::{IssueComment, MARKER, NoPoster};
    use crate::factory::lifecycle::State;
    use crate::secrets::{Edit, MemorySecrets, Secrets, SecretsError};

    const TOKEN: &str = "ghp_softfacTokenValue01234567890";

    fn trackers(secrets: impl Secrets + 'static) -> Trackers {
        Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new()))
    }

    fn logins() -> Vec<String> {
        vec!["softfac-bot".into()]
    }

    fn held() -> MemorySecrets {
        let secrets = MemorySecrets::default();
        secrets.set("github:softfac-bot", TOKEN).unwrap();
        secrets
    }

    struct Recording {
        inner: MemorySecrets,
        read: Arc<Mutex<Vec<String>>>,
    }

    impl Secrets for Recording {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.read.lock().unwrap().push(name.to_owned());
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.inner.update(name, edit)
        }
    }

    fn both_held() -> (Recording, Arc<Mutex<Vec<String>>>) {
        let inner = held();
        inner
            .set("github:other-login", "ghp_otherLoginToken012345")
            .unwrap();
        let read = Arc::new(Mutex::new(Vec::new()));
        (
            Recording {
                inner,
                read: read.clone(),
            },
            read,
        )
    }

    fn fleet() -> MemorySecrets {
        let secrets = held();
        secrets
            .set("github:other-login", "ghp_otherLoginToken012345")
            .unwrap();
        secrets
    }

    struct Unreadable;

    impl Secrets for Unreadable {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Err(SecretsError::Unreadable {
                path: std::path::PathBuf::from("/secret/ghp_leak"),
            })
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }
        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }
    }

    fn recording_gh(dir: &std::path::Path, answer: &str) -> std::path::PathBuf {
        fake_gh(
            dir,
            &format!(
                "d=$(dirname \"$0\")\nprintf '%s' \"$GH_TOKEN\" > \"$d/token\"\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"$d/args\"\n{answer}"
            ),
        )
    }

    #[test]
    fn the_director_posts_as_the_project_s_login_and_shows_no_token() {
        let poster = trackers(held())
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        assert_eq!(poster.login(), "softfac-bot");
        let shown = format!("{poster:?}");
        assert!(shown.contains("softfac-bot"), "{shown}");
        assert!(!shown.contains(TOKEN), "{shown}");
    }

    #[test]
    fn the_posting_bound_to_the_project_s_logins_reads_no_other_login_s_secret() {
        let (secrets, read) = both_held();
        let poster = trackers(secrets)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        assert_eq!(poster.login(), "softfac-bot");
        let read = read.lock().unwrap().clone();
        assert!(!read.is_empty());
        assert!(
            read.iter()
                .all(|name| ["github-app:o", "github:softfac-bot"].contains(&name.as_str())),
            "{read:?}"
        );
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_later_and_quotes_no_error() {
        match trackers(Unreadable)
            .director_posting("o/r", &logins())
            .poster()
        {
            Err(NoPoster::Later(error)) => {
                let text = format!("{error:?} {error}");
                assert!(!text.contains("ghp_leak"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_post_runs_gh_once_with_the_token_in_its_environment_and_the_text_as_given() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            "echo 'https://github.com/o/r/issues/6#issuecomment-41'",
        );
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        let text = "The answer.\n\n<!-- foundry-director 6-1 -->";
        let url = poster.post_comment("o/r", 6.into(), text).unwrap();
        assert_eq!(url, "https://github.com/o/r/issues/6#issuecomment-41");
        assert_eq!(fs::read_to_string(dir.path().join("token")).unwrap(), TOKEN);
        let args = fs::read_to_string(dir.path().join("args")).unwrap();
        assert_eq!(
            args,
            format!(
                "api\nrepos/o/r/issues/6/comments\n--method\nPOST\n--raw-field\nbody={text}\n--jq\n.html_url\n"
            )
        );
        assert!(!args.contains(MARKER), "{args}");
        assert!(!args.contains(TOKEN), "{args}");
    }

    #[test]
    fn a_label_move_reads_the_labels_then_runs_one_edit_from_the_one_label_to_the_other_as_the_project()
     {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            r#"if [ "$1 $2" = "issue view" ]; then echo '{"labels":[{"name":"factory:needs-info"}]}'; fi"#,
        );
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        poster
            .move_label("o/r", 6.into(), State::NeedsInfo, State::Ready)
            .unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("token")).unwrap(), TOKEN);
        assert_eq!(
            fs::read_to_string(dir.path().join("args")).unwrap(),
            "issue\nedit\n6\n--repo\no/r\n--add-label\nfactory:ready\n--remove-label\nfactory:needs-info\n"
        );
    }

    #[test]
    fn the_comments_are_listed_as_the_director_with_id_author_and_text() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            r#"echo '[{"id":7,"user":{"login":"softfac-bot"},"body":"hi","created_at":"2026-12-18T10:00:00Z"}]'"#,
        );
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        let comments = poster.issue_comments("o/r", 6.into()).unwrap();
        assert_eq!(
            comments,
            vec![IssueComment {
                id: 7,
                author: Some("softfac-bot".into()),
                body: "hi".into(),
                created_at: "2026-12-18T10:00:00Z".into(),
            }]
        );
        assert_eq!(fs::read_to_string(dir.path().join("token")).unwrap(), TOKEN);
    }

    mod council {
        use super::*;

        const MARKER: &str = "<!-- foundry-council 6-1 r1 abc -->";
        const POSTER_TOKEN: &str = "ghs_posterTokenValue0123456789";

        fn poster(program: &std::path::Path) -> Arc<dyn crate::factory::github::CouncilPoster> {
            trackers(held()).with_program(program).council_posting()(
                crate::factory::github::Poster {
                    login: "softfac-app[bot]".into(),
                    token: POSTER_TOKEN.into(),
                },
            )
        }

        #[test]
        fn a_record_is_posted_with_the_posters_own_token() {
            let dir = tempfile::tempdir().unwrap();
            let poster = poster(&recording_gh(dir.path(), "echo 77"));
            assert_eq!(poster.login(), "softfac-app[bot]");
            assert_eq!(poster.post("o/r", 12, "the record", MARKER), Ok(77));
            let read = |name: &str| fs::read_to_string(dir.path().join(name)).unwrap();
            assert_eq!(read("token"), POSTER_TOKEN);
            let args = read("args");
            assert!(args.contains("repos/o/r/issues/12/comments"), "{args}");
            assert!(args.contains(MARKER), "{args}");
        }

        #[test]
        fn no_error_or_debug_text_shows_the_posters_token() {
            let dir = tempfile::tempdir().unwrap();
            let poster = poster(&recording_gh(
                dir.path(),
                "echo \"HTTP 401: Bad credentials for $GH_TOKEN\" >&2\nexit 1",
            ));
            let shown = format!(
                "{poster:?} {:?} {:?}",
                poster.post("o/r", 12, "x", MARKER).unwrap_err(),
                poster.marked("o/r", 12, MARKER).unwrap_err()
            );
            assert!(!shown.contains(POSTER_TOKEN), "{shown}");
            assert!(shown.contains("Bad credentials for ***"), "{shown}");
        }
    }

    #[test]
    fn an_error_that_echoes_the_token_has_it_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            "echo \"HTTP 401: Bad credentials for $GH_TOKEN\" >&2\nexit 1",
        );
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        let errors = [
            poster.post_comment("o/r", 6.into(), "x").unwrap_err(),
            poster.issue_comments("o/r", 6.into()).unwrap_err(),
            poster
                .move_label("o/r", 6.into(), State::Stuck, State::Ready)
                .unwrap_err(),
        ];
        for error in errors {
            let text = format!("{error} {error:?}");
            assert!(!text.contains(TOKEN), "{text}");
            assert!(text.contains("Bad credentials for ***"), "{text}");
        }
    }

    #[test]
    fn a_text_holding_another_secret_the_fleet_holds_is_posted_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            "echo 'https://github.com/o/r/issues/6#issuecomment-41'",
        );
        let poster = trackers(fleet())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        poster
            .post_comment("o/r", 6.into(), "it said ghp_otherLoginToken012345 back")
            .unwrap();
        let args = fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(!args.contains("ghp_otherLoginToken012345"), "{args}");
        assert!(args.contains("body=it said "), "{args}");
        assert!(args.contains(" back\n"), "{args}");
    }

    #[test]
    fn an_error_that_echoes_another_secret_the_fleet_holds_has_it_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            "echo 'HTTP 422: Validation Failed ghp_otherLoginToken012345' >&2\nexit 1",
        );
        let poster = trackers(fleet())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        let error = poster.post_comment("o/r", 6.into(), "x").unwrap_err();
        let text = format!("{error} {error:?}");
        assert!(!text.contains("ghp_otherLoginToken012345"), "{text}");
    }

    #[test]
    fn a_url_that_echoes_the_token_has_it_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(dir.path(), "echo \"https://x/$GH_TOKEN\"");
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("o/r", &logins())
            .poster()
            .unwrap();
        assert_eq!(
            poster.post_comment("o/r", 6.into(), "x").unwrap(),
            "https://x/***"
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod project_connection {
    use std::sync::Arc;

    use super::Trackers;
    use crate::clock::FakeClock;
    use crate::factory::github::NoPoster;
    use crate::secrets::{Edit, MemorySecrets, Secrets, SecretsError};

    const REPO: &str = "o/r";
    const NO_CONNECTION: &str = "no GitHub App or login can post on o/r";

    fn trackers(secrets: impl Secrets + 'static) -> Trackers {
        Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new()))
    }

    fn holding(logins: &[&str]) -> Trackers {
        let secrets = MemorySecrets::default();
        for login in logins {
            secrets
                .set(&format!("github:{login}"), &format!("ghp_tokenOf{login}"))
                .unwrap();
        }
        trackers(secrets)
    }

    fn named(logins: &[&str]) -> Vec<String> {
        logins.iter().map(|login| (*login).to_owned()).collect()
    }

    #[test]
    fn the_first_project_login_that_holds_a_token_posts() {
        let posting = holding(&["second", "foundry-director"])
            .director_posting(REPO, &named(&["first", "second"]));
        posting.could_post().unwrap();
        assert_eq!(posting.poster().unwrap().login(), "second");
    }

    #[test]
    fn a_project_none_of_whose_logins_holds_a_token_never_posts_and_names_the_repo() {
        for logins in [named(&[]), named(&["first", "bad login"])] {
            let posting = holding(&["foundry-director"]).director_posting(REPO, &logins);
            match posting.could_post() {
                Err(NoPoster::Never(why)) => assert_eq!(why, NO_CONNECTION),
                other => panic!("{other:?}"),
            }
            match posting.poster() {
                Err(NoPoster::Never(why)) => assert_eq!(why, NO_CONNECTION),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_later_and_quotes_no_error() {
        struct Unreadable;
        impl Secrets for Unreadable {
            fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
                Err(SecretsError::Unreadable {
                    path: std::path::PathBuf::from("/secret/ghp_leak"),
                })
            }
            fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
                unreachable!()
            }
            fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
                unreachable!()
            }
        }
        match trackers(Unreadable)
            .director_posting(REPO, &named(&["first"]))
            .could_post()
        {
            Err(NoPoster::Later(error)) => {
                let text = format!("{error:?} {error}");
                assert!(!text.contains("ghp_leak"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }
}
