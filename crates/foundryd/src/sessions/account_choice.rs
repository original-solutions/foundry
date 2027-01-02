use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AtLimit, AuthStatusError, FactoryBody, IdentityKey,
    Plan, Provider, SignIn,
};
use foundry_proto::ids::{AccountId, MachineId};
use foundry_proto::record::SessionAccount;
use foundry_proto::settings::SharedSettings;

use crate::accounts::{
    Keys, PROVIDERS, is_at, is_default_login, kept_of, key_name, live_any, live_here, live_of,
    removed_claude, removed_of, url_name,
};
use crate::antigravity::account_signed_in;
use crate::claude_auth::{LoggedOut, logged_in};
use crate::codex_auth;
use crate::grok_auth;
use crate::lock::lock;
use crate::secrets::Secrets;
use crate::store::{Store, StoreError};
use crate::sync::on_store;

use super::{SessionError, codex};

pub const LOGIN_EVERY: Duration = Duration::from_secs(5 * 60);

type Answer = Result<Result<SignIn, AuthStatusError>, LoggedOut>;

fn startable(me: MachineId, provider: Provider) -> impl Fn(&AccountRecord) -> bool {
    let kept = kept_of(me, provider);
    move |record| {
        kept(record)
            && match record.kind {
                AccountKind::Subscription | AccountKind::ApiKey | AccountKind::Endpoint => true,
                AccountKind::Unknown => false,
            }
    }
}

fn fails_by_turn(record: &AccountRecord) -> bool {
    !record.kind.is_subscription() || !record.provider.is_claude()
}

fn status_after(record: &AccountRecord, answer: &Answer) -> Option<AccountStatus> {
    let by_turn = match record.status {
        AccountStatus::AtLimit => true,
        AccountStatus::Failed => fails_by_turn(record),
        _ => false,
    };
    if by_turn {
        return None;
    }
    let status = if login_works(record, answer)? {
        AccountStatus::Ready
    } else {
        AccountStatus::SignedOut
    };
    (status != record.status).then_some(status)
}

fn login_works(record: &AccountRecord, answer: &Answer) -> Option<bool> {
    match answer {
        Ok(Ok(sign_in)) => Some(sign_in.identity == record.identity),
        Err(LoggedOut::NotLoggedIn) => Some(false),
        Ok(Err(_)) | Err(LoggedOut::Unchecked) => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnEnd {
    RateLimited,
    Refused,
    Completed,
}

fn after_turn(
    record: &AccountRecord,
    on: &SessionAccount,
    end: TurnEnd,
    by: &AtLimit,
) -> Option<AccountRecord> {
    if record.identity != on.identity {
        return None;
    }
    let failed = record.status == AccountStatus::Failed && fails_by_turn(record);
    let (status, at_limit) = match end {
        TurnEnd::RateLimited if failed || !record.provider.is_claude() => return None,
        TurnEnd::RateLimited => (AccountStatus::AtLimit, Some(by.clone())),
        TurnEnd::Refused if fails_by_turn(record) => (AccountStatus::Failed, None),
        TurnEnd::Completed if failed || record.status == AccountStatus::AtLimit => {
            (AccountStatus::Ready, None)
        }
        TurnEnd::Refused | TurnEnd::Completed => return None,
    };
    let after = AccountRecord {
        status,
        at_limit,
        ..record.clone()
    };
    (after != *record).then_some(after)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    SignedOut,
    NamedSignedOut,
    DefaultSignedOut,
    AtLimit,
    Failed,
    TurnFailed,
    NoAccount(Provider),
    NoFactoryKey,
    Gone,
    Changed,
    DefaultChanged,
    Disabled,
    Removed,
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::SignedOut | Self::NamedSignedOut | Self::DefaultSignedOut => "account_signed_out",
            Self::AtLimit => "account_at_limit",
            Self::Failed => "account_failed",
            Self::TurnFailed => "account_turn_failed",
            Self::NoAccount(_) | Self::NoFactoryKey => "no_account",
            Self::Gone => "account_gone",
            Self::Changed | Self::DefaultChanged => "account_changed",
            Self::Disabled => "account_disabled",
            Self::Removed => "account_removed",
        }
    }

    pub fn sentence(self, email: &str, machine: &str) -> String {
        match self {
            Self::SignedOut => format!(
                "{email} is signed out on {machine}. Sign in again from Settings › AI accounts, or pick another account."
            ),
            Self::NamedSignedOut => format!("{email} is signed out on {machine}."),
            Self::DefaultSignedOut | Self::DefaultChanged => format!(
                "{email} is not signed in as Claude Code's default login on {machine}, which this session runs on. Run `claude auth login` there as the user foundryd runs as, or start a new session."
            ),
            Self::AtLimit => format!(
                "{email} hit its usage limit on {machine}. Try again, or pick another account."
            ),
            Self::Failed => {
                format!("{email} could not be checked on {machine}; see the daemon log.")
            }
            Self::TurnFailed => format!(
                "{email} has completed no turn on {machine} since it was added or since the vendor refused it. Try again, or check the account with its vendor."
            ),
            Self::NoAccount(Provider::Codex) => format!("No Codex account is on {machine}."),
            Self::NoAccount(Provider::Grok) => format!("No Grok account on {machine}."),
            Self::NoAccount(Provider::Antigravity) => {
                format!("No Antigravity account on {machine}.")
            }
            Self::NoAccount(_) => format!("No Claude account is signed in on {machine}."),
            Self::NoFactoryKey => {
                format!("Codex factory work needs an OpenAI API key or an endpoint on {machine}.")
            }
            Self::Gone => format!(
                "{email} is no longer signed in on {machine}: its sign-in directory is gone. Start a new session to use another account."
            ),
            Self::Changed => format!(
                "{email} is no longer the account signed in at this session's directory on {machine}. Sign in again from Settings › AI accounts, or start a new session."
            ),
            Self::Disabled => format!(
                "{email} is disabled in Settings › AI accounts. Enable it to resume this session on {machine}, or start a new session."
            ),
            Self::Removed => format!(
                "{email} is no longer an account on {machine}. Start a new session to use another account."
            ),
        }
    }

    pub fn refused(self, email: &str, machine: &str) -> SessionError {
        SessionError::Account {
            reason: self.reason(),
            said: self.sentence(email, machine),
        }
    }
}

pub(crate) fn machine_name(settings: &SharedSettings, me: MachineId) -> String {
    listed_name(settings, me).unwrap_or_else(|| "this machine".to_owned())
}

pub(crate) fn listed_name(settings: &SharedSettings, machine: MachineId) -> Option<String> {
    settings
        .machine(machine)
        .filter(|listed| !listed.name.is_empty())
        .map(|listed| listed.name.clone())
}

fn place(settings: &SharedSettings, provider: Provider, identity: &IdentityKey) -> Option<usize> {
    let held = settings.accounts.providers.get(&provider)?;
    held.order.iter().position(|key| key == identity)
}

pub(crate) fn last_resort(record: &AccountRecord, settings: &SharedSettings) -> bool {
    !record.kind.is_subscription() && place(settings, Provider::Claude, &record.identity).is_none()
}

fn chosen<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    provider: Provider,
    pick: Option<&IdentityKey>,
) -> Option<&'a AccountRecord> {
    first_usable(records, settings, me, provider, |record| {
        pick.is_none_or(|pick| *pick == record.identity)
    })
}

fn factory_account<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    machine: MachineId,
    provider: Provider,
    pick: Option<&IdentityKey>,
) -> Option<&'a AccountRecord> {
    first_usable(records, settings, machine, provider, |record| {
        takes_factory_work(provider, record) && pick.is_none_or(|pick| *pick == record.identity)
    })
}

pub(crate) fn takes_factory_work(provider: Provider, record: &AccountRecord) -> bool {
    provider != Provider::Codex || !record.kind.is_subscription()
}

pub(crate) fn factory_candidate<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    machine: MachineId,
    provider: Provider,
) -> Option<&'a AccountRecord> {
    factory_account(records, settings, machine, provider, None)
}

pub(crate) fn usable<'a, 's>(
    records: &'a [AccountRecord],
    settings: &'s SharedSettings,
    me: MachineId,
    provider: Provider,
) -> impl Iterator<Item = &'a AccountRecord> + use<'a, 's> {
    records
        .iter()
        .filter(move |record| startable(me, provider)(record))
        .filter(move |record| barred(settings, provider, &record.identity).is_none())
}

fn first_usable<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    provider: Provider,
    takes: impl Fn(&AccountRecord) -> bool,
) -> Option<&'a AccountRecord> {
    let mut usable: Vec<&AccountRecord> = usable(records, settings, me, provider)
        .filter(|record| takes(record))
        .collect();
    usable.sort_by_key(|record| {
        let at = place(settings, provider, &record.identity);
        let by_key = !record.kind.is_subscription();
        (at.is_none(), at, by_key, record.identity.clone())
    });
    usable.first().copied()
}

fn seen(answer: &Answer, identity: &IdentityKey, another: Refusal) -> Result<(), Refusal> {
    match answer {
        Ok(Ok(sign_in)) if sign_in.identity == *identity => Ok(()),
        Ok(Ok(_)) => Err(another),
        Err(LoggedOut::NotLoggedIn) => Err(Refusal::SignedOut),
        Ok(Err(_)) | Err(LoggedOut::Unchecked) => Err(Refusal::Failed),
    }
}

fn labelled_answer(identity: &IdentityKey, login: Result<(), LoggedOut>) -> Answer {
    login.map(|()| {
        Ok(SignIn {
            identity: identity.clone(),
            email: identity.email().to_owned(),
            plan: Plan::default(),
        })
    })
}

fn barred(
    settings: &SharedSettings,
    provider: Provider,
    identity: &IdentityKey,
) -> Option<Refusal> {
    let held = settings.accounts.providers.get(&provider)?;
    if held.removed.contains(identity) {
        Some(Refusal::Removed)
    } else if held.disabled.contains(identity) {
        Some(Refusal::Disabled)
    } else {
        None
    }
}

fn judged(record: &AccountRecord, try_again: bool) -> Result<(), Refusal> {
    match record.status {
        AccountStatus::Ready => Ok(()),
        AccountStatus::AtLimit if try_again => Ok(()),
        AccountStatus::AtLimit => Err(Refusal::AtLimit),
        AccountStatus::SignedOut => Err(Refusal::SignedOut),
        AccountStatus::Failed if !fails_by_turn(record) => Err(Refusal::Failed),
        AccountStatus::Failed if try_again => Ok(()),
        AccountStatus::Failed => Err(Refusal::TurnFailed),
        AccountStatus::Unknown => Err(Refusal::Failed),
    }
}

pub(crate) fn rule<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    provider: Provider,
    pick: Option<&IdentityKey>,
    try_again: bool,
) -> Result<&'a AccountRecord, (Refusal, String)> {
    let record = chosen(records, settings, me, provider, pick)
        .ok_or((Refusal::NoAccount(provider), String::new()))?;
    judged(record, try_again).map_err(|refusal| (refusal, record.email.clone()))?;
    Ok(record)
}

pub(crate) fn grok_seat_account<'a>(
    records: &'a [AccountRecord],
    settings: &SharedSettings,
    me: MachineId,
    pick: Option<&IdentityKey>,
) -> Result<&'a AccountRecord, (Refusal, String)> {
    let record = usable(records, settings, me, Provider::Grok)
        .filter(|record| pick.is_none_or(|pick| *pick == record.identity))
        .min_by_key(|record| {
            (
                record.status != AccountStatus::Ready,
                record.identity.clone(),
            )
        })
        .ok_or((Refusal::NoAccount(Provider::Grok), String::new()))?;
    grok_judged(record, false).map_err(|refusal| (refusal, record.email.clone()))?;
    Ok(record)
}

pub(crate) fn signed_in_grok(
    records: &[AccountRecord],
    me: MachineId,
) -> impl Iterator<Item = &AccountRecord> {
    let live = live_of(me, Provider::Grok);
    records
        .iter()
        .filter(move |record| live(record) && record.status != AccountStatus::SignedOut)
}

async fn check_antigravity(held: &Held, agy: &[String], record: &AccountRecord) -> Option<bool> {
    let signed_in = account_signed_in(agy, &record.directory).await;
    let login = match signed_in {
        Some(true) => Ok(()),
        Some(false) => Err(LoggedOut::NotLoggedIn),
        None => Err(LoggedOut::Unchecked),
    };
    held.settle(record.id, labelled_answer(&record.identity, login))
        .await;
    signed_in
}

fn grok_judged(record: &AccountRecord, try_again: bool) -> Result<(), Refusal> {
    judged(record, try_again).map_err(|refusal| match refusal {
        Refusal::SignedOut => Refusal::NamedSignedOut,
        other => other,
    })
}

struct Held {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    default_dir: Option<PathBuf>,
    lapsed: Mutex<BTreeSet<AccountId>>,
}

impl Held {
    fn at_default(&self) -> impl Fn(&AccountRecord) -> bool + use<> {
        let dir = self.default_dir.clone();
        move |record| is_default_login(record, dir.as_deref())
    }

    fn is_default_dir(&self) -> impl Fn(&str) -> bool + use<> {
        let dir = self.default_dir.clone();
        move |directory| is_at(directory, dir.as_deref())
    }

    async fn read(&self) -> Result<(Vec<AccountRecord>, SharedSettings), SessionError> {
        Ok(on_store(&self.store, |store| {
            Ok::<_, StoreError>((store.accounts()?, store.settings()?))
        })
        .await?)
    }

    async fn still_chosen(
        &self,
        candidate: &AccountRecord,
        try_again: bool,
    ) -> Result<Result<(), Refusal>, SessionError> {
        let (records, settings) = self.read().await?;
        let ruled = rule(
            &records,
            &settings,
            self.me,
            candidate.provider,
            Some(&candidate.identity),
            try_again,
        );
        Ok(match ruled {
            Ok(record) if record.id == candidate.id => Ok(()),
            Ok(_) | Err((Refusal::NoAccount(_), _)) => Err(Refusal::SignedOut),
            Err((refusal, _)) => Err(refusal),
        })
    }

    async fn directories(&self) -> Vec<(AccountId, PathBuf)> {
        let (me, at_default) = (self.me, self.at_default());
        let read = on_store(&self.store, move |store| store.accounts()).await;
        match read {
            Ok(records) => records
                .into_iter()
                .filter(live_here(me))
                .filter(|record| !at_default(record))
                .map(|record| (record.id, PathBuf::from(record.directory)))
                .collect(),
            Err(error) => {
                tracing::debug!(%error, "the accounts were not read to check their logins");
                Vec::new()
            }
        }
    }

    async fn settle(&self, id: AccountId, answer: Answer) {
        let me = self.me;
        let written = on_store(&self.store, move |store| -> Result<_, StoreError> {
            let held = store
                .accounts()?
                .into_iter()
                .filter(|record| record.id == id)
                .find(|held| live_any(me)(held) || live_of(me, Provider::Antigravity)(held));
            let Some(record) = held else {
                return Ok(None);
            };
            let works = login_works(&record, &answer);
            if let Some(status) = status_after(&record, &answer) {
                store.write_own_factory(
                    me,
                    FactoryBody::Account(AccountRecord { status, ..record }),
                )?;
            }
            Ok(works)
        })
        .await;
        match written {
            Ok(Some(true)) => {
                lock(&self.lapsed).remove(&id);
            }
            Ok(Some(false)) => {
                lock(&self.lapsed).insert(id);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%error, "an account's login status could not be written");
            }
        }
    }

    async fn accounts_of(&self, provider: Provider) -> Vec<AccountRecord> {
        let me = self.me;
        match on_store(&self.store, move |store| store.accounts()).await {
            Ok(records) => records.into_iter().filter(live_of(me, provider)).collect(),
            Err(error) => {
                tracing::debug!(%error, ?provider, "the accounts were not read to check their logins");
                Vec::new()
            }
        }
    }

    async fn check_grok(&self) {
        if let Err(error) = self.look_at_grok(None).await {
            tracing::warn!(%error, "the Grok accounts of this machine were not checked");
        }
    }

    async fn look_at_grok(&self, only: Option<&IdentityKey>) -> Result<(), SessionError> {
        let (me, only) = (self.me, only.cloned());
        Ok(
            on_store(&self.store, move |store| -> Result<(), StoreError> {
                let live = store
                    .accounts()?
                    .into_iter()
                    .filter(live_of(me, Provider::Grok))
                    .filter(|record| only.as_ref().is_none_or(|only| record.identity == *only));
                let changed: Vec<AccountRecord> = live
                    .filter_map(|record| {
                        let found = grok_auth::sign_in_file(Path::new(&record.directory));
                        let status = grok_auth::after_check(record.status, &found);
                        (status != record.status).then_some(AccountRecord { status, ..record })
                    })
                    .collect();
                for record in changed {
                    store.write_own_factory(me, FactoryBody::Account(record))?;
                }
                Ok(())
            })
            .await?,
        )
    }

    async fn default_answer(&self, answer: Answer) {
        let (me, dir, at_default) = (self.me, self.default_dir.clone(), self.at_default());
        let written = on_store(&self.store, move |store| -> Result<(), StoreError> {
            let removed = removed_claude(&store.settings()?);
            let (defaults, others): (Vec<AccountRecord>, Vec<AccountRecord>) = store
                .accounts()?
                .into_iter()
                .filter(live_here(me))
                .partition(|record| at_default(record));
            let signed_out = |store: &mut Store, defaults: Vec<AccountRecord>| {
                for record in defaults {
                    if let Some(status) = status_after(&record, &answer) {
                        store.write_own_factory(
                            me,
                            FactoryBody::Account(AccountRecord { status, ..record }),
                        )?;
                    }
                }
                Ok::<(), StoreError>(())
            };
            let (Ok(Ok(sign_in)), Some(dir)) = (&answer, dir) else {
                return signed_out(store, defaults);
            };
            if defaults
                .iter()
                .any(|record| record.identity == sign_in.identity)
                || removed.contains(&sign_in.identity)
                || others
                    .iter()
                    .any(|record| record.identity == sign_in.identity)
            {
                return signed_out(store, defaults);
            }
            let mut defaults = defaults.into_iter();
            let record = match defaults.next() {
                Some(kept) => AccountRecord {
                    identity: sign_in.identity.clone(),
                    email: sign_in.email.clone(),
                    plan: sign_in.plan.clone(),
                    status: AccountStatus::Ready,
                    at_limit: None,
                    ..kept
                },
                None => AccountRecord {
                    kind: foundry_proto::factory::AccountKind::Subscription,
                    id: AccountId::random(),
                    owner: me,
                    provider: Provider::Claude,
                    identity: sign_in.identity.clone(),
                    email: sign_in.email.clone(),
                    plan: sign_in.plan.clone(),
                    directory: dir.display().to_string(),
                    default_login: true,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed: false,
                },
            };
            store.write_own_factory(me, FactoryBody::Account(record))?;
            signed_out(store, defaults.collect())
        })
        .await;
        if let Err(error) = written {
            tracing::warn!(%error, "the default login's account could not be written");
        }
    }

    async fn turn_ended(
        &self,
        provider: Provider,
        on: SessionAccount,
        end: TurnEnd,
        by: AtLimit,
    ) -> Result<(), StoreError> {
        let me = self.me;
        on_store(&self.store, move |store| {
            let owed: Vec<AccountRecord> = store
                .accounts()?
                .into_iter()
                .filter(startable(me, provider))
                .filter_map(|record| after_turn(&record, &on, end, &by))
                .collect();
            for record in owed {
                store.write_own_factory(me, FactoryBody::Account(record))?;
            }
            Ok(())
        })
        .await
    }

    async fn removals(&self) {
        let me = self.me;
        let marked = on_store(&self.store, move |store| -> Result<_, StoreError> {
            let settings = store.settings()?;
            let accounts = store.accounts()?;
            let owed: Vec<AccountRecord> = PROVIDERS
                .into_iter()
                .flat_map(|provider| {
                    let removed = removed_of(&settings, provider);
                    accounts
                        .iter()
                        .filter(|record| kept_of(me, provider)(record))
                        .filter(|record| removed.contains(&record.identity))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .collect();
            let mut live: BTreeSet<AccountId> = accounts
                .iter()
                .filter(|record| live_any(me)(record))
                .map(|record| record.id)
                .collect();
            for record in owed {
                live.remove(&record.id);
                let record = AccountRecord {
                    removed: true,
                    ..record
                };
                store.write_own_factory(me, FactoryBody::Account(record))?;
            }
            Ok(live)
        })
        .await;
        match marked {
            Ok(live) => lock(&self.lapsed).retain(|id| live.contains(id)),
            Err(error) => {
                tracing::warn!(%error, "the removed accounts could not be marked; trying again at the next change");
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    pub account: SessionAccount,
    pub config_dir: Option<PathBuf>,
}

async fn directory_there(dir: &Path) -> Result<bool, SessionError> {
    match tokio::fs::metadata(dir).await {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(SessionError::Io {
            what: format!("{}: read the account's sign-in directory", dir.display()),
            source,
        }),
    }
}

#[derive(Default)]
struct LastAnswer {
    began: u64,
    out: Option<LoggedOut>,
    unnamed: Option<bool>,
    checked: bool,
}

#[derive(Clone, Copy)]
enum Through {
    OwnLogin,
    Gateway,
}

pub struct Login {
    claude: Vec<String>,
    codex: OnceLock<Vec<String>>,
    agy: OnceLock<Vec<String>>,
    install: Option<String>,
    secrets: OnceLock<Arc<dyn Secrets>>,
    every: Duration,
    began: AtomicU64,
    last: Mutex<LastAnswer>,
    held: OnceLock<Held>,
    keys: OnceLock<Arc<Keys>>,
}

impl Login {
    pub fn new(claude: Vec<String>, gateway_url: Option<String>) -> Self {
        Self {
            claude,
            codex: OnceLock::new(),
            agy: OnceLock::new(),
            install: crate::gateway::gateway_url(gateway_url),
            secrets: OnceLock::new(),
            every: LOGIN_EVERY,
            began: AtomicU64::new(0),
            last: Mutex::default(),
            held: OnceLock::new(),
            keys: OnceLock::new(),
        }
    }

    pub fn set_keys(&self, keys: Arc<Keys>) {
        let _ = self.keys.set(keys);
    }

    pub fn set_secrets(&self, secrets: Arc<dyn Secrets>) {
        let _ = self.secrets.set(secrets);
    }

    pub fn set_agy(&self, agy: Vec<String>) {
        let _ = self.agy.set(agy);
    }

    #[cfg(test)]
    pub(crate) fn agy(&self) -> Option<&[String]> {
        self.agy.get().map(Vec::as_slice)
    }

    pub fn set_codex(&self, codex: Vec<String>) {
        let _ = self.codex.set(codex);
    }

    #[cfg(test)]
    pub(crate) fn codex(&self) -> Option<&[String]> {
        self.codex.get().map(Vec::as_slice)
    }

    async fn check_codex(&self, held: &Held, record: &AccountRecord) -> Answer {
        let codex = self.codex.get().map(Vec::as_slice).unwrap_or_default();
        let login = codex_auth::signed_in(codex, Path::new(&record.directory)).await;
        let answer = labelled_answer(&record.identity, login);
        held.settle(record.id, answer.clone()).await;
        answer
    }

    async fn goes_through(&self) -> Option<Through> {
        if self.install.is_some() {
            return Some(Through::Gateway);
        }
        let Some(secrets) = self.secrets.get().cloned() else {
            return Some(Through::OwnLogin);
        };
        tokio::task::spawn_blocking(
            move || match crate::gateway::url_now(None, Some(&*secrets)) {
                Ok(None) => Some(Through::OwnLogin),
                Ok(Some(_)) => Some(Through::Gateway),
                Err(_) => secrets.last_gateway_url().map(|_| Through::Gateway),
            },
        )
        .await
        .unwrap_or_default()
    }

    pub fn hold(&self, me: MachineId, store: Arc<Mutex<Store>>, default_dir: Option<PathBuf>) {
        let _ = self.held.set(Held {
            me,
            store,
            default_dir,
            lapsed: Mutex::default(),
        });
    }

    pub(super) async fn config_dirs(&self) -> Result<Vec<PathBuf>, SessionError> {
        let Some(held) = self.held.get() else {
            return Ok(Vec::new());
        };
        let (records, _) = held.read().await?;
        Ok(records
            .into_iter()
            .filter(kept_of(held.me, Provider::Claude))
            .map(|record| PathBuf::from(record.directory))
            .chain(held.default_dir.clone())
            .collect())
    }

    pub(crate) fn default_dir(&self) -> Option<PathBuf> {
        self.held.get().and_then(|held| held.default_dir.clone())
    }

    pub(crate) fn starts_without_default(
        &self,
        records: &[AccountRecord],
        settings: &SharedSettings,
        me: MachineId,
        out: LoggedOut,
    ) -> bool {
        let held = self.held.get();
        chosen(records, settings, me, Provider::Claude, None).is_some_and(|record| {
            let lapsed = held.is_some_and(|held| lock(&held.lapsed).contains(&record.id));
            !self.is_default(record)
                && !lapsed
                && matches!(record.status, AccountStatus::Ready | AccountStatus::AtLimit)
                && (out == LoggedOut::NotLoggedIn || !last_resort(record, settings))
        })
    }

    pub(crate) fn has_only_default(
        &self,
        records: &[AccountRecord],
        settings: &SharedSettings,
        me: MachineId,
    ) -> bool {
        let claude = Provider::Claude;
        !records
            .iter()
            .filter(|record| startable(me, claude)(record))
            .any(|record| match barred(settings, claude, &record.identity) {
                Some(Refusal::Removed) => false,
                Some(_) => true,
                None => !self.is_default(record),
            })
    }

    fn is_default(&self, record: &AccountRecord) -> bool {
        self.held
            .get()
            .map_or(record.default_login, |held| held.at_default()(record))
    }

    pub fn logged_out(&self) -> Option<LoggedOut> {
        lock(&self.last).out
    }

    pub(crate) fn check_pending(&self) -> bool {
        !lock(&self.last).checked
    }

    pub(crate) fn signed_in_unnamed(&self) -> Option<bool> {
        lock(&self.last).unnamed
    }

    async fn ask(&self) -> Answer {
        let began = self.began.fetch_add(1, Ordering::SeqCst) + 1;
        let answer = logged_in(&self.claude, None).await;
        let mut last = lock(&self.last);
        if began > last.began {
            *last = LastAnswer {
                began,
                out: answer.as_ref().err().copied(),
                unnamed: match &answer {
                    Ok(sign_in) => Some(sign_in.is_err()),
                    Err(LoggedOut::NotLoggedIn) => Some(false),
                    Err(LoggedOut::Unchecked) => last.unnamed,
                },
                checked: true,
            };
        }
        answer
    }

    pub async fn check(&self) -> Result<(), SessionError> {
        self.ask()
            .await
            .map(|_| ())
            .map_err(|out| SessionError::Refused(out.said().to_owned()))
    }

    pub async fn choose(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<Option<Bound>, SessionError> {
        let Some(held) = self.held.get() else {
            return self.check().await.map(|()| None);
        };
        let me = held.me;
        let (records, settings) = held.read().await?;
        let mut candidate = chosen(&records, &settings, me, Provider::Claude, pick).cloned();
        let mut no_identity = false;
        if pick.is_none()
            && candidate
                .as_ref()
                .is_none_or(|record| last_resort(record, &settings))
        {
            let answer = self.ask().await;
            no_identity = matches!(answer, Ok(Err(_)));
            let signed_out = matches!(answer, Err(LoggedOut::NotLoggedIn));
            let login = match &answer {
                Ok(Ok(sign_in)) => Some(sign_in.identity.clone()),
                _ => None,
            };
            held.default_answer(answer).await;
            let (records, settings) = held.read().await?;
            let no_login = signed_out
                || login.is_some_and(|login| barred(&settings, Provider::Claude, &login).is_some());
            candidate = chosen(&records, &settings, me, Provider::Claude, None)
                .filter(|record| no_login || !last_resort(record, &settings))
                .cloned();
        }
        let machine = machine_name(&settings, me);
        let Some(candidate) = candidate else {
            if no_identity {
                return Ok(None);
            }
            return Err(Refusal::NoAccount(Provider::Claude).refused("", &machine));
        };
        let refused = |refusal: Refusal| refusal.refused(&candidate.email, &machine);
        let at_default = held.at_default()(&candidate);
        let bound = Bound {
            config_dir: (!at_default).then(|| PathBuf::from(&candidate.directory)),
            account: SessionAccount {
                identity: candidate.identity.clone(),
                directory: candidate.directory.clone(),
                past_gateway: false,
            },
        };
        if !candidate.kind.is_subscription() {
            judged(&candidate, try_again).map_err(refused)?;
            return Ok(Some(bound));
        }
        let answer = if at_default {
            self.ask().await
        } else {
            logged_in(&self.claude, Some(Path::new(&candidate.directory))).await
        };
        let seen = seen(&answer, &candidate.identity, Refusal::SignedOut);
        if at_default {
            held.default_answer(answer).await;
        } else {
            held.settle(candidate.id, answer).await;
        }
        seen.map_err(refused)?;
        held.still_chosen(&candidate, try_again)
            .await?
            .map_err(refused)?;
        Ok(Some(bound))
    }

    pub(super) async fn choose_codex(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<codex::Account, SessionError> {
        let none = Refusal::NoAccount(Provider::Codex);
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let candidate = chosen(&records, &settings, held.me, Provider::Codex, pick)
            .ok_or_else(|| none.refused("", &machine))?;
        let refused = |refusal: Refusal| refusal.refused(&candidate.email, &machine);
        if candidate.kind.is_subscription() {
            let answer = self.check_codex(held, candidate).await;
            seen(&answer, &candidate.identity, Refusal::SignedOut).map_err(refused)?;
            held.still_chosen(candidate, try_again)
                .await?
                .map_err(refused)?;
        } else {
            judged(candidate, try_again).map_err(refused)?;
        }
        let account = SessionAccount {
            identity: candidate.identity.clone(),
            directory: candidate.directory.clone(),
            past_gateway: false,
        };
        self.with_codex_key(account).await
    }

    pub(super) async fn choose_codex_for_factory_work(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<codex::Account, SessionError> {
        let none = Refusal::NoFactoryKey;
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let candidate = factory_account(&records, &settings, held.me, Provider::Codex, pick)
            .ok_or_else(|| none.refused("", &machine))?;
        judged(candidate, try_again)
            .map_err(|refusal| refusal.refused(&candidate.email, &machine))?;
        self.with_codex_key(SessionAccount {
            identity: candidate.identity.clone(),
            directory: candidate.directory.clone(),
            past_gateway: false,
        })
        .await
    }

    pub async fn resume(&self, account: &SessionAccount) -> Result<Option<PathBuf>, SessionError> {
        let Some(held) = self.held.get() else {
            return self.check().await.map(|()| None);
        };
        self.resume_on(held, Provider::Claude, account).await
    }

    pub(super) async fn resume_codex(
        &self,
        account: &SessionAccount,
    ) -> Result<codex::Account, SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        self.resume_on(held, Provider::Codex, account).await?;
        self.with_codex_key(account.clone()).await
    }

    pub(super) async fn choose_grok(
        &self,
        pick: Option<&IdentityKey>,
        try_again: bool,
    ) -> Result<SessionAccount, SessionError> {
        let none = Refusal::NoAccount(Provider::Grok);
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        if let Some(pick) = pick {
            held.look_at_grok(Some(pick)).await?;
        }
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let candidate = pick
            .and_then(|pick| chosen(&records, &settings, held.me, Provider::Grok, Some(pick)))
            .ok_or_else(|| none.refused("", &machine))?;
        grok_judged(candidate, try_again)
            .map_err(|refusal| refusal.refused(&candidate.email, &machine))?;
        Ok(SessionAccount {
            identity: candidate.identity.clone(),
            directory: candidate.directory.clone(),
            past_gateway: false,
        })
    }

    pub(super) async fn choose_grok_for_a_seat(
        &self,
        pick: Option<&IdentityKey>,
    ) -> Result<SessionAccount, SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::NoAccount(Provider::Grok).refused("", "this machine"));
        };
        held.look_at_grok(pick).await?;
        let (records, settings) = held.read().await?;
        let account =
            grok_seat_account(&records, &settings, held.me, pick).map_err(|(refusal, email)| {
                refusal.refused(&email, &machine_name(&settings, held.me))
            })?;
        Ok(SessionAccount {
            identity: account.identity.clone(),
            directory: account.directory.clone(),
            past_gateway: false,
        })
    }

    pub(super) async fn choose_antigravity(
        &self,
        pick: &IdentityKey,
    ) -> Result<SessionAccount, SessionError> {
        let none = Refusal::NoAccount(Provider::Antigravity);
        let Some(held) = self.held.get() else {
            return Err(none.refused("", "this machine"));
        };
        let signed_in = self.look_at_antigravity(held, pick).await;
        let (records, settings) = held.read().await?;
        let machine = machine_name(&settings, held.me);
        let on = Some(pick);
        let record = chosen(&records, &settings, held.me, Provider::Antigravity, on)
            .ok_or_else(|| none.refused("", &machine))?;
        if signed_in == Some(false) || record.status == AccountStatus::SignedOut {
            return Err(Refusal::NamedSignedOut.refused(&record.email, &machine));
        }
        Ok(SessionAccount {
            identity: record.identity.clone(),
            directory: record.directory.clone(),
            past_gateway: false,
        })
    }

    pub(super) async fn resume_antigravity(
        &self,
        account: &SessionAccount,
    ) -> Result<(), SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        let signed_in = self.look_at_antigravity(held, &account.identity).await;
        Self::resumable_on(held, Provider::Antigravity, account, signed_in).await
    }

    async fn look_at_antigravity(&self, held: &Held, only: &IdentityKey) -> Option<bool> {
        let agy = self.agy.get()?;
        let accounts = held.accounts_of(Provider::Antigravity).await;
        let record = accounts.iter().find(|record| record.identity == *only)?;
        check_antigravity(held, agy, record).await
    }

    pub(super) async fn resume_grok(&self, account: &SessionAccount) -> Result<(), SessionError> {
        let Some(held) = self.held.get() else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        held.look_at_grok(Some(&account.identity)).await?;
        Self::resumable_on(held, Provider::Grok, account, None).await
    }

    async fn resumable_on(
        held: &Held,
        provider: Provider,
        account: &SessionAccount,
        signed_in: Option<bool>,
    ) -> Result<(), SessionError> {
        let (records, settings) = held.read().await?;
        let on_record = records.iter().find(|record| {
            record.owner == held.me
                && record.provider == provider
                && record.identity == account.identity
                && record.directory == account.directory
        });
        let refusal = barred(&settings, provider, &account.identity).or_else(|| {
            match on_record.filter(|record| startable(held.me, provider)(record)) {
                None => Some(Refusal::Removed),
                Some(record)
                    if signed_in == Some(false) || record.status == AccountStatus::SignedOut =>
                {
                    Some(Refusal::NamedSignedOut)
                }
                Some(_) => None,
            }
        });
        let Some(refusal) = refusal else {
            return Ok(());
        };
        let email = on_record.map_or(account.identity.email(), |record| record.email.as_str());
        Err(refusal.refused(email, &machine_name(&settings, held.me)))
    }

    async fn resume_on(
        &self,
        held: &Held,
        provider: Provider,
        account: &SessionAccount,
    ) -> Result<Option<PathBuf>, SessionError> {
        let me = held.me;
        let (records, settings) = held.read().await?;
        let there = records
            .iter()
            .filter(|record| startable(me, provider)(record))
            .find(|record| record.directory == account.directory);
        let email = there
            .filter(|record| record.identity == account.identity)
            .map_or(account.identity.email(), |record| record.email.as_str());
        let refused = |refusal: Refusal| refusal.refused(email, &machine_name(&settings, me));
        if let Some(refusal) = barred(&settings, provider, &account.identity) {
            return Err(refused(refusal));
        }
        let dir = PathBuf::from(&account.directory);
        let at_default = provider == Provider::Claude && held.is_default_dir()(&account.directory);
        if !at_default && !directory_there(&dir).await? {
            return Err(refused(Refusal::Gone));
        }
        if !at_default && there.is_none() {
            return Err(refused(Refusal::Removed));
        }
        if let Some(record) = there.filter(|record| !record.kind.is_subscription()) {
            return if record.identity == account.identity {
                Ok((!at_default).then_some(dir))
            } else {
                Err(refused(Refusal::Changed))
            };
        }
        if let Some(record) = there.filter(|_| provider == Provider::Codex) {
            let answer = self.check_codex(held, record).await;
            seen(&answer, &account.identity, Refusal::Changed).map_err(refused)?;
            return Ok(Some(dir));
        }
        let answer = if at_default {
            self.ask().await
        } else {
            logged_in(&self.claude, Some(&dir)).await
        };
        let seen = seen(&answer, &account.identity, Refusal::Changed);
        let there = there.map(|record| record.id);
        if at_default {
            held.default_answer(answer).await;
        } else if let Some(id) = there {
            held.settle(id, answer).await;
        }
        seen.map_err(|refusal| match refusal {
            Refusal::SignedOut if at_default => Refusal::DefaultSignedOut,
            Refusal::Changed if at_default => Refusal::DefaultChanged,
            other => other,
        })
        .map_err(refused)?;
        Ok((!at_default).then_some(dir))
    }

    pub(super) async fn key_of(
        &self,
        account: &SessionAccount,
    ) -> Result<Option<String>, SessionError> {
        let stored = self.stored_key(Provider::Claude, account).await?;
        Ok(stored.map(|(_, key)| key))
    }

    async fn with_codex_key(
        &self,
        account: SessionAccount,
    ) -> Result<codex::Account, SessionError> {
        let key = match self.stored_key(Provider::Codex, &account).await? {
            None => None,
            Some((record, value)) => {
                let base_url = match record.kind {
                    AccountKind::Endpoint => {
                        Some(self.stored(&account, Some(&record), url_name).await?)
                    }
                    _ => None,
                };
                Some(codex::Key { value, base_url })
            }
        };
        Ok(codex::Account { account, key })
    }

    async fn stored_key(
        &self,
        provider: Provider,
        account: &SessionAccount,
    ) -> Result<Option<(AccountRecord, String)>, SessionError> {
        if !account.identity.is_key() {
            return Ok(None);
        }
        let record = match self.held.get() {
            Some(held) => {
                let (records, _) = held.read().await?;
                records
                    .into_iter()
                    .filter(kept_of(held.me, provider))
                    .find(|record| record.identity == account.identity)
            }
            None => None,
        };
        let value = self.stored(account, record.as_ref(), key_name).await?;
        Ok(record.map(|record| (record, value)))
    }

    async fn stored(
        &self,
        account: &SessionAccount,
        record: Option<&AccountRecord>,
        name: fn(AccountId) -> String,
    ) -> Result<String, SessionError> {
        let (Some(held), Some(secrets)) = (self.held.get(), self.secrets.get()) else {
            return Err(Refusal::Removed.refused(account.identity.email(), "this machine"));
        };
        let stored = match record {
            Some(record) => {
                let (secrets, name) = (secrets.clone(), name(record.id));
                super::blocking(move || secrets.get(&name))
                    .await?
                    .map_err(|error| {
                        SessionError::Refused(format!(
                            "the account's key could not be read: {error}"
                        ))
                    })?
            }
            None => None,
        };
        if let Some(stored) = stored {
            return Ok(stored);
        }
        let label = record.map_or(account.identity.email(), |record| record.email.as_str());
        let (_, settings) = held.read().await?;
        Err(Refusal::Removed.refused(label, &machine_name(&settings, held.me)))
    }

    pub(crate) async fn round(&self) {
        match self.goes_through().await {
            Some(Through::OwnLogin) => {
                let answer = self.ask().await;
                if let Some(held) = self.held.get() {
                    held.default_answer(answer).await;
                }
            }
            Some(Through::Gateway) => {
                let mut last = lock(&self.last);
                last.out = None;
                last.unnamed = Some(false);
                last.checked = true;
            }
            None => {
                let mut last = lock(&self.last);
                last.out = None;
                last.checked = false;
            }
        }
        let Some(held) = self.held.get() else {
            return;
        };
        for (id, dir) in held.directories().await {
            let answer = logged_in(&self.claude, Some(&dir)).await;
            held.settle(id, answer).await;
        }
        if self.codex.get().is_some() {
            for record in held.accounts_of(Provider::Codex).await {
                let _ = self.check_codex(held, &record).await;
            }
        }
        if let Some(agy) = self.agy.get() {
            for record in held.accounts_of(Provider::Antigravity).await {
                check_antigravity(held, agy, &record).await;
            }
        }
        held.check_grok().await;
    }

    pub(crate) async fn turn_ended(
        &self,
        provider: Provider,
        on: &SessionAccount,
        end: TurnEnd,
        by: &AtLimit,
    ) -> Result<(), SessionError> {
        let Some(held) = self.held.get() else {
            return Ok(());
        };
        Ok(held
            .turn_ended(provider, on.clone(), end, by.clone())
            .await?)
    }

    pub(crate) async fn removals(&self) {
        let Some(held) = self.held.get() else {
            return;
        };
        match self.keys.get() {
            Some(keys) => keys.clone().after(held.removals()).await,
            None => held.removals().await,
        }
    }

    pub async fn run(self: Arc<Self>) {
        if self.install.is_some() && self.held.get().is_none() {
            return std::future::pending().await;
        }
        let mut changes = self.held.get().map(|held| lock(&held.store).changes());
        self.removals().await;
        let mut every = tokio::time::interval(self.every);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let changed = async {
                match changes.as_mut() {
                    Some(changes) => changes.changed().await.is_ok(),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                _ = every.tick() => self.round().await,
                open = changed => {
                    if open {
                        self.removals().await;
                    } else {
                        changes = None;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "account_choice/tests/claude_logged_out.rs"]
mod claude_logged_out;

#[cfg(test)]
#[path = "account_choice/tests/account_checks.rs"]
mod account_checks;

#[cfg(test)]
#[path = "account_choice/tests/account_at_start.rs"]
mod account_at_start;

#[cfg(test)]
#[path = "account_choice/tests/grok_accounts.rs"]
mod grok_accounts;

#[cfg(test)]
#[path = "account_choice/tests/antigravity_accounts.rs"]
mod antigravity_accounts;

#[cfg(test)]
#[path = "account_choice/tests/refused_turns.rs"]
mod refused_turns;

#[cfg(test)]
#[path = "account_choice/tests/after_a_turn.rs"]
mod after_a_turn;

#[cfg(test)]
mod antigravity {
    use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus, AtLimit, IdentityKey};
    use foundry_proto::ids::{AccountId, MachineId, SessionId};
    use foundry_proto::record::SessionAccount;

    use super::*;

    fn record(provider: Provider, kind: AccountKind) -> AccountRecord {
        AccountRecord {
            kind,
            id: AccountId::random(),
            owner: MachineId::random(),
            provider,
            identity: IdentityKey::new("acme", "dev@acme.dev"),
            email: "dev@acme.dev".into(),
            plan: Default::default(),
            directory: "/accounts/dev".into(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }
    }

    #[test]
    fn a_turn_is_judged_by_claudes_rules_for_claude_alone() {
        const CLAUDE: Provider = Provider::Claude;
        const CODEX: Provider = Provider::Codex;
        const IT: Provider = Provider::Antigravity;
        const PLAN: AccountKind = AccountKind::Subscription;
        const KEY: AccountKind = AccountKind::ApiKey;
        const LIMIT: Option<AccountStatus> = Some(AccountStatus::AtLimit);
        const FAILED: Option<AccountStatus> = Some(AccountStatus::Failed);
        for (provider, kind, limited, refused) in [
            (CLAUDE, PLAN, LIMIT, None),
            (CLAUDE, KEY, LIMIT, FAILED),
            (CODEX, PLAN, None, FAILED),
            (CODEX, KEY, None, FAILED),
            (IT, PLAN, None, FAILED),
        ] {
            let record = record(provider, kind);
            let on = SessionAccount {
                identity: record.identity.clone(),
                directory: record.directory.clone(),
                past_gateway: false,
            };
            let by = AtLimit {
                session: SessionId::random(),
                name: "fix-login".into(),
            };
            for (end, status) in [
                (TurnEnd::RateLimited, limited),
                (TurnEnd::Refused, refused),
                (TurnEnd::Completed, None),
            ] {
                assert_eq!(
                    after_turn(&record, &on, end, &by).map(|after| after.status),
                    status,
                    "{provider:?} {kind:?} {end:?}"
                );
            }
        }
    }
}
