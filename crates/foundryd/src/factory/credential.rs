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
            wall: Arc::new(crate::wall::system_ms),
            chosen: Arc::default(),
            #[cfg(test)]
            program: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_wall(mut self, wall: crate::factory::ledger::WallClock) -> Self {
        self.wall = wall;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = Some(program.into());
        self
    }

    #[cfg(test)]
    pub(crate) fn budget(&self, label: &str) -> Arc<Mutex<github::LoginBudget>> {
        self.budgets.of(label)
    }

    pub(crate) fn credential(&self, repo: &str, logins: &[String]) -> Option<Credential> {
        let owner = repo.split_once('/').map_or(repo, |(owner, _)| owner);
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
        let reached = match self.app_tokens.reaches(repo) {
            Ok(reached) => reached,
            Err(github::app::MintError::RateLimited { call: LISTING, .. }) => {
                let kept = lock(&self.reached).get(&key).map(|(reached, _)| *reached);
                kept.unwrap_or(true)
            }
            Err(error) => return Err(error),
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

    pub(crate) fn git_token(&self, repo: &str, logins: &[String]) -> Option<(String, String)> {
        let chose = lock(&self.chosen).get(&repo.to_ascii_lowercase()).cloned();
        let served = match chose {
            None => return self.credential(repo, logins).map(given),
            Some(Chose::App { owner }) => self.app_token(&owner, self.clock.now()),
            Some(Chose::Login { login }) => {
                if !logins.iter().any(|l| l.eq_ignore_ascii_case(&login)) {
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

    pub(crate) fn arbiter_posting(&self, login: &str) -> github::ArbiterPosting {
        let (trackers, login) = (self.clone(), login.to_owned());
        Arc::new(move || trackers.arbiter_poster(&login))
    }

    pub(crate) fn director_posting(&self, login: &str) -> github::DirectorPosting {
        let (asked, asked_login) = (self.clone(), login.to_owned());
        let (trackers, login) = (self.clone(), login.to_owned());
        github::DirectorPosting::new(
            move || asked.director_could_post(&asked_login),
            move || trackers.director_poster(&login),
        )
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
        let secrets = self.secrets.clone();
        let hider: github::Hider =
            Arc::new(move |text: &str| crate::secrets::hide_known(text, &*secrets));
        (gh, hider)
    }

    fn director_could_post(&self, login: &str) -> Result<(), github::NoPoster> {
        if login.is_empty() {
            return Err(no_director_login());
        }
        match crate::secrets::github_logins(&*self.secrets) {
            Ok(held) if held.iter().any(|held| held == login) => Ok(()),
            Ok(_) => Err(no_director_secret(login)),
            Err(_) => Err(unreadable_store()),
        }
    }

    fn director_poster(
        &self,
        login: &str,
    ) -> Result<Arc<dyn github::DirectorPoster>, github::NoPoster> {
        if login.is_empty() {
            return Err(no_director_login());
        }
        let token = match usable_token(&*self.secrets, login) {
            Ok(Some(token)) => token,
            Ok(None) => return Err(no_director_secret(login)),
            Err(_) => return Err(unreadable_store()),
        };
        let (gh, hider) = self.posting_as(login, &token);
        Ok(Arc::new(github::GhDirector::new(login, token, hider, gh)))
    }

    fn arbiter_poster(&self, login: &str) -> Result<github::Poster, github::NoPoster> {
        if login.is_empty() {
            return Err(github::NoPoster::Never(
                "the project names no Director login in Settings → Projects".into(),
            ));
        }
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

fn no_director_login() -> github::NoPoster {
    github::NoPoster::Never("the project names no director login in Settings → Projects".into())
}

fn no_director_secret(login: &str) -> github::NoPoster {
    github::NoPoster::Never(format!(
        "the fleet holds no secret github:{login} for the director"
    ))
}

fn unreadable_store() -> github::NoPoster {
    github::NoPoster::Later(github::TrackerError::Other {
        kind: github::OtherKind::NoAnswer,
        message: "the secret store could not be read".into(),
    })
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
        let poster = trackers(secrets).arbiter_posting("foundry-arbiter")().unwrap();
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
        let poster = trackers(secrets).arbiter_posting("foundry-arbiter")().unwrap();
        assert_eq!(poster.login, "foundry-arbiter");
        let read = read.lock().unwrap().clone();
        assert!(!read.is_empty());
        assert!(
            read.iter().all(|name| name == "github:foundry-arbiter"),
            "{read:?}"
        );
    }

    #[test]
    fn a_project_naming_no_director_login_never_posts_a_ruling_and_reads_no_secret() {
        let (secrets, read) = both_held();
        match trackers(secrets).arbiter_posting("")() {
            Err(NoPoster::Never(why)) => assert_eq!(
                why,
                "the project names no Director login in Settings → Projects"
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(*read.lock().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_director_login_with_no_secret_is_a_missing_secret_and_names_it() {
        let secrets = MemorySecrets::default();
        secrets.set("github:tomkaczocha", "ghp_other").unwrap();
        match trackers(secrets).arbiter_posting("foundry-arbiter")() {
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
        match trackers(Unreadable).arbiter_posting("foundry-arbiter")() {
            Err(NoPoster::Later(error)) => {
                let text = format!("{error:?} {error}");
                assert!(!text.contains("ghp_leak"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(test)]
mod director {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use super::Trackers;
    use crate::clock::FakeClock;
    use crate::factory::github::gh::testing::fake_gh;
    use crate::factory::github::{IssueComment, MARKER, NoPoster};
    use crate::factory::lifecycle::State;
    use crate::secrets::{Edit, MemorySecrets, Secrets, SecretsError};

    const TOKEN: &str = "ghp_directorTokenValue0123456789";

    fn trackers(secrets: impl Secrets + 'static) -> Trackers {
        Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new()))
    }

    fn held() -> MemorySecrets {
        let secrets = MemorySecrets::default();
        secrets.set("github:foundry-director", TOKEN).unwrap();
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
    fn the_director_posts_as_the_login_its_setting_names_and_shows_no_token() {
        let poster = trackers(held())
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        assert_eq!(poster.login(), "foundry-director");
        let shown = format!("{poster:?}");
        assert!(shown.contains("foundry-director"), "{shown}");
        assert!(!shown.contains(TOKEN), "{shown}");
    }

    #[test]
    fn the_posting_bound_to_the_settings_login_reads_no_other_login_s_secret() {
        let (secrets, read) = both_held();
        let poster = trackers(secrets)
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        assert_eq!(poster.login(), "foundry-director");
        let read = read.lock().unwrap().clone();
        assert!(!read.is_empty());
        assert!(
            read.iter().all(|name| name == "github:foundry-director"),
            "{read:?}"
        );
    }

    #[test]
    fn a_project_naming_no_director_login_never_posts_and_reads_no_secret() {
        let (secrets, read) = both_held();
        match trackers(secrets).director_posting("").poster() {
            Err(NoPoster::Never(why)) => assert_eq!(
                why,
                "the project names no director login in Settings → Projects"
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(*read.lock().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_director_login_with_no_secret_never_posts_and_names_the_secret() {
        let secrets = MemorySecrets::default();
        secrets.set("github:other-login", "ghp_other").unwrap();
        match trackers(secrets)
            .director_posting("foundry-director")
            .poster()
        {
            Err(NoPoster::Never(why)) => assert_eq!(
                why,
                "the fleet holds no secret github:foundry-director for the director"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_later_and_quotes_no_error() {
        match trackers(Unreadable)
            .director_posting("foundry-director")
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
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        let text = "The answer.\n\n<!-- foundry-director 6-1 -->";
        let url = poster.post_comment("o/r", 6, text).unwrap();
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
    fn a_label_move_reads_the_labels_then_runs_one_edit_from_the_one_label_to_the_other_as_the_director()
     {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(
            dir.path(),
            r#"if [ "$1 $2" = "issue view" ]; then echo '{"labels":[{"name":"factory:needs-info"}]}'; fi"#,
        );
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        poster
            .move_label("o/r", 6, State::NeedsInfo, State::Ready)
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
            r#"echo '[{"id":7,"user":{"login":"foundry-director"},"body":"hi","created_at":"2026-12-18T10:00:00Z"}]'"#,
        );
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        let comments = poster.issue_comments("o/r", 6).unwrap();
        assert_eq!(
            comments,
            vec![IssueComment {
                id: 7,
                author: Some("foundry-director".into()),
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
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        let errors = [
            poster.post_comment("o/r", 6, "x").unwrap_err(),
            poster.issue_comments("o/r", 6).unwrap_err(),
            poster
                .move_label("o/r", 6, State::Stuck, State::Ready)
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
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        poster
            .post_comment("o/r", 6, "it said ghp_otherLoginToken012345 back")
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
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        let error = poster.post_comment("o/r", 6, "x").unwrap_err();
        let text = format!("{error} {error:?}");
        assert!(!text.contains("ghp_otherLoginToken012345"), "{text}");
    }

    #[test]
    fn a_url_that_echoes_the_token_has_it_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let program = recording_gh(dir.path(), "echo \"https://x/$GH_TOKEN\"");
        let poster = trackers(held())
            .with_program(&program)
            .director_posting("foundry-director")
            .poster()
            .unwrap();
        assert_eq!(poster.post_comment("o/r", 6, "x").unwrap(), "https://x/***");
    }
}

#[cfg(test)]
mod director_without_its_token {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::Trackers;
    use crate::clock::FakeClock;
    use crate::factory::github::NoPoster;
    use crate::secrets::{Edit, MemorySecrets, Secrets, SecretsError};

    struct Counting {
        inner: MemorySecrets,
        values: Arc<AtomicUsize>,
    }

    impl Secrets for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.values.fetch_add(1, Ordering::SeqCst);
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.inner.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.values.fetch_add(1, Ordering::SeqCst);
            self.inner.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.inner.names()
        }
        fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
            self.values.fetch_add(1, Ordering::SeqCst);
            self.inner.entries()
        }
        fn hidden(&self) -> Result<Vec<String>, SecretsError> {
            self.values.fetch_add(1, Ordering::SeqCst);
            self.inner.hidden()
        }
    }

    fn counting(held: &[&str]) -> (Trackers, Arc<AtomicUsize>) {
        let inner = MemorySecrets::default();
        for name in held {
            inner.set(name, "ghp_directorTokenValue0123456789").unwrap();
        }
        let values = Arc::new(AtomicUsize::new(0));
        let secrets = Counting {
            inner,
            values: values.clone(),
        };
        (
            Trackers::new(Arc::new(secrets), Arc::new(FakeClock::new())),
            values,
        )
    }

    fn never(answer: Result<(), NoPoster>) -> String {
        match answer {
            Err(NoPoster::Never(reason)) => reason,
            other => panic!("expected a never, got {other:?}"),
        }
    }

    #[test]
    fn a_project_naming_no_director_login_never_posts_and_reads_no_secret_value() {
        let (trackers, values) = counting(&["github:other-login"]);
        assert_eq!(
            never(trackers.director_posting("").could_post()),
            "the project names no director login in Settings → Projects"
        );
        assert_eq!(values.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_director_login_with_no_secret_never_posts_and_reads_no_secret_value() {
        let (trackers, values) = counting(&["github:other-login"]);
        assert_eq!(
            never(trackers.director_posting("foundry-director").could_post()),
            "the fleet holds no secret github:foundry-director for the director"
        );
        assert_eq!(values.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_director_login_whose_secret_is_held_can_post_and_reads_no_secret_value() {
        let (trackers, values) = counting(&["github:foundry-director", "github:other-login"]);
        trackers
            .director_posting("foundry-director")
            .could_post()
            .unwrap();
        assert_eq!(values.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_login_that_is_no_github_login_never_posts_and_names_the_secret() {
        let (trackers, values) = counting(&["github:bad login"]);
        assert_eq!(
            never(trackers.director_posting("bad login").could_post()),
            "the fleet holds no secret github:bad login for the director"
        );
        assert_eq!(values.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_store_that_cannot_list_its_names_is_a_later_and_quotes_no_error() {
        struct Unlistable;
        impl Secrets for Unlistable {
            fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
                unreachable!()
            }
            fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
                unreachable!()
            }
            fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
                unreachable!()
            }
            fn names(&self) -> Result<Vec<String>, SecretsError> {
                Err(SecretsError::Unreadable {
                    path: std::path::PathBuf::from("/secret/ghp_leak"),
                })
            }
        }
        let trackers = Trackers::new(Arc::new(Unlistable), Arc::new(FakeClock::new()));
        match trackers.director_posting("foundry-director").could_post() {
            Err(NoPoster::Later(error)) => {
                let text = format!("{error:?} {error}");
                assert!(!text.contains("ghp_leak"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }
}
