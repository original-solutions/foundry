use std::collections::BTreeSet;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::factory::{
    AccountRecord, AccountStatus, AgentCan, AgentHeld, FactorySettings, GatewayUrlSource,
    IdentityKey, KeysMode, MachineHeld, Provider,
};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::{CouncilSeat, CouncilSettings, SharedSettings};

use crate::factory::placing::{
    agent_reason, claude_code_reason, no_factory_account, paused, plan_below, sandbox_reason,
};
use crate::factory::worker::{CouncilSeatStart, FleetView, Target};
use crate::sessions::account_choice;
use crate::sessions::factory::CouncilStart;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub provider: Provider,
    pub account: Option<IdentityKey>,
}

impl From<&CouncilSeat> for Wanted {
    fn from(seat: &CouncilSeat) -> Self {
        Self {
            provider: seat
                .resolved_agent()
                .map_or(Provider::Claude, |(provider, ..)| provider),
            account: seat.account.clone(),
        }
    }
}

impl From<&CouncilSeatStart> for Wanted {
    fn from(seat: &CouncilSeatStart) -> Self {
        Self {
            provider: seat.provider,
            account: seat.account.clone(),
        }
    }
}

impl From<&CouncilStart> for Wanted {
    fn from(seat: &CouncilStart) -> Self {
        Self {
            provider: seat.provider,
            account: seat.account.clone(),
        }
    }
}

pub fn wanted<'a, S: 'a>(seats: impl IntoIterator<Item = &'a S>) -> Vec<Wanted>
where
    Wanted: From<&'a S>,
{
    seats.into_iter().map(Wanted::from).collect()
}

const NOT_REPORTED: &str = "has not reported what it can run";
const NOT_SIGNED_IN: &str = "not signed in";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Split {
    pub ran: Vec<usize>,
    pub absent: Vec<CouncilAbsent>,
    pub waits: bool,
}

impl Split {
    pub fn pick<T: Clone>(&self, list: &[T]) -> Vec<T> {
        self.ran
            .iter()
            .filter_map(|at| list.get(*at).cloned())
            .collect()
    }
}

pub fn told(absent: &CouncilAbsent) -> String {
    format!("{}: {}", agent_name(absent.provider), absent.reason)
}

pub fn agent_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Unknown => "An agent this version does not know",
        known => crate::coordinator::agent_name(known),
    }
}

pub fn ran_line(ran: usize, absent: &[CouncilAbsent], called: &str) -> Option<String> {
    counted(ran, absent, called, told)
}

pub fn ran_line_for_github(ran: usize, absent: &[CouncilAbsent], called: &str) -> Option<String> {
    counted(ran, absent, called, |absent| {
        format!("{}: not available", agent_name(absent.provider))
    })
}

fn counted(
    ran: usize,
    absent: &[CouncilAbsent],
    called: &str,
    said: impl Fn(&CouncilAbsent) -> String,
) -> Option<String> {
    if absent.is_empty() {
        return None;
    }
    let reasons = distinct(absent.iter().map(|absent| format!("{}.", said(absent))));
    Some(format!(
        "{ran} of {} {called} ran. {}",
        ran + absent.len(),
        reasons.join(" ")
    ))
}

pub fn split_on(
    list: &[Wanted],
    settings: &SharedSettings,
    view: &dyn FleetView,
    machine: MachineId,
) -> Split {
    let on = On::of(settings, view, machine);
    let mut split = Split::default();
    for (at, entry) in list.iter().enumerate() {
        let missing = on
            .as_ref()
            .map_or_else(|| Some(NOT_REPORTED.to_owned()), |on| on.lacks(entry));
        let at_limit = match missing {
            None => on.as_ref().and_then(|on| on.at_limit(entry)),
            Some(_) => None,
        };
        split.waits |= at_limit.is_some();
        match missing.or(at_limit) {
            None => split.ran.push(at),
            Some(reason) => split.absent.push(CouncilAbsent {
                provider: entry.provider,
                reason: reason.trim_end_matches('.').to_owned(),
            }),
        }
    }
    split
}

pub fn can_run_now(
    list: &[Wanted],
    called: &str,
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    let paused = paused(settings);
    let splits: Vec<(MachineId, Split)> = settings
        .machines
        .iter()
        .filter(|listed| !paused.contains(&listed.id))
        .filter(|listed| view.online(Target::Machine(listed.id)))
        .map(|listed| (listed.id, split_on(list, settings, view, listed.id)))
        .collect();
    let most = splits.iter().map(|(_, split)| split.ran.len()).max()?;
    let (machine, best) = splits.iter().find(|(_, split)| split.ran.len() == most)?;
    if best.absent.is_empty() {
        return None;
    }
    let signed_in_nowhere = |absent: &CouncilAbsent| {
        let any = Wanted {
            provider: absent.provider,
            account: None,
        };
        splits.iter().all(|(id, _)| {
            On::of(settings, view, *id).is_some_and(|on| {
                on.missing(&any).is_some() && on.usable(absent.provider).next().is_none()
            })
        })
    };
    let reasons = distinct(best.absent.iter().map(|absent| {
        if absent.reason != NOT_SIGNED_IN {
            return format!("{}.", told(absent));
        }
        let agent = agent_name(absent.provider);
        match signed_in_nowhere(absent) {
            true => format!("{agent}: no machine is signed in."),
            false => format!(
                "{agent}: {NOT_SIGNED_IN} on {}.",
                settings.machine_name(*machine)
            ),
        }
    }));
    Some(format!(
        "{most} of {} {called} can run now. {}",
        list.len(),
        reasons.join(" ")
    ))
}

pub fn missing_on(
    list: &[Wanted],
    settings: &SharedSettings,
    view: &dyn FleetView,
    machine: MachineId,
) -> Vec<String> {
    match On::of(settings, view, machine) {
        Some(on) => distinct(list.iter().filter_map(|entry| on.missing(entry))),
        None => vec![NOT_REPORTED.to_owned()],
    }
}

pub fn at_limit_on(
    list: &[Wanted],
    settings: &SharedSettings,
    view: &dyn FleetView,
    machine: MachineId,
) -> Vec<String> {
    On::of(settings, view, machine).map_or_else(Vec::new, |on| {
        distinct(list.iter().filter_map(|entry| on.at_limit(entry)))
    })
}

pub fn not_ready(
    list: &[Wanted],
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    no_machine(list, settings, view, |missing| {
        missing.iter().any(Option::is_none)
    })
}

pub fn not_all_ready(
    list: &[Wanted],
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    no_machine(list, settings, view, |missing| {
        missing.iter().all(Option::is_none)
    })
}

fn no_machine(
    list: &[Wanted],
    settings: &SharedSettings,
    view: &dyn FleetView,
    can_run: impl Fn(&[Option<String>]) -> bool,
) -> Option<String> {
    let missing: Vec<(String, Vec<Option<String>>)> = settings
        .machines
        .iter()
        .map(|listed| {
            let on = On::of(settings, view, listed.id);
            let missing = list
                .iter()
                .map(|entry| match &on {
                    Some(on) => on.missing(entry),
                    None => Some(NOT_REPORTED.to_owned()),
                })
                .collect();
            (settings.machine_name(listed.id), missing)
        })
        .collect();
    if missing.iter().any(|(_, missing)| can_run(missing)) {
        return None;
    }
    let Some((_, first)) = missing.first() else {
        return Some("no machine is listed".to_owned());
    };
    let said = |missing: &[Option<String>]| distinct(missing.iter().flatten().cloned()).join(", ");
    Some(if missing.iter().all(|(_, missing)| missing == first) {
        said(first)
    } else {
        missing
            .iter()
            .map(|(name, missing)| format!("{name}: {}", said(missing)))
            .collect::<Vec<_>>()
            .join("; ")
    })
}

pub(crate) fn distinct(reasons: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut kept = Vec::new();
    for reason in reasons {
        if !kept.contains(&reason) {
            kept.push(reason);
        }
    }
    kept
}

pub fn cannot_answer(
    members: &[CouncilSeat],
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    let factory = settings.factory.clone().unwrap_or_default();
    let models: BTreeSet<_> = members
        .iter()
        .map(|member| asked_model(member, &factory))
        .collect();
    if models.len() < 2 {
        return Some("it needs at least two members on different models".to_owned());
    }
    not_ready(&wanted(members), settings, view)
}

pub fn members_lack(
    members: &[CouncilSeat],
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    cannot_answer(members, settings, view)
        .map(|missing| format!("The council cannot answer questions: {missing}."))
}

pub fn seats_lack(
    council: &CouncilSettings,
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    let seats = wanted(council.seats().iter().map(|held| &held.seat));
    not_ready(&seats, settings, view)
        .map(|missing| format!("No machine can run the council's seats: {missing}."))
}

pub fn cannot_advise(
    council: &CouncilSettings,
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> Option<String> {
    members_lack(&council.members, settings, view).or_else(|| seats_lack(council, settings, view))
}

fn asked_model(member: &CouncilSeat, factory: &FactorySettings) -> (Provider, String) {
    match member.resolved_agent() {
        Some((provider, model, _)) => (provider, model.to_owned()),
        None => (Provider::Claude, member.model_and_effort(factory).0),
    }
}

struct On<'a> {
    id: MachineId,
    held: &'a MachineHeld,
    view: &'a dyn FleetView,
    accounts: &'a [AccountRecord],
    settings: &'a SharedSettings,
}

impl<'a> On<'a> {
    fn of(settings: &'a SharedSettings, view: &'a dyn FleetView, id: MachineId) -> Option<Self> {
        Some(Self {
            id,
            held: view.held(Target::Machine(id))?,
            view,
            accounts: view.accounts(),
            settings,
        })
    }

    fn lacks(&self, entry: &Wanted) -> Option<String> {
        let reason = self.missing(entry)?;
        let asks_for_any = matches!(entry.provider, Provider::Grok | Provider::Codex)
            && entry.account.is_none()
            && self.cannot_run(entry.provider).is_none();
        Some(
            if asks_for_any && self.usable(entry.provider).next().is_none() {
                NOT_SIGNED_IN.to_owned()
            } else {
                reason
            },
        )
    }

    fn missing(&self, entry: &Wanted) -> Option<String> {
        self.cannot_run(entry.provider)
            .or_else(|| match &entry.account {
                Some(identity) => match self.named(entry.provider, identity) {
                    None => Some(format!("{} is not signed in", self.called(identity))),
                    Some(account) if entry.provider == Provider::Codex => {
                        plan_below(self.view, self.id, account)
                    }
                    Some(_) => None,
                },
                None => self.no_account(entry.provider),
            })
    }

    fn cannot_run(&self, provider: Provider) -> Option<String> {
        let called = match provider {
            Provider::Claude => {
                return sandbox_reason(self.held).or_else(|| claude_code_reason(self.held));
            }
            Provider::Codex => ("Codex", "a Codex seat"),
            Provider::Grok => ("Grok", "a Grok seat"),
            Provider::Antigravity => ("Antigravity", "an Antigravity seat"),
            Provider::Unknown => return Some("an agent this version does not know".to_owned()),
        };
        let can = |agent: &AgentHeld| AgentCan {
            can: agent.seat.can || agent.seat.account_only,
            ..agent.seat.clone()
        };
        let agent = (provider, called.0);
        sandbox_reason(self.held)
            .or_else(|| agent_reason(self.settings, self.id, self.held, agent, can, called.1))
    }

    fn no_account(&self, provider: Provider) -> Option<String> {
        let candidate =
            || account_choice::factory_candidate(self.accounts, self.settings, self.id, provider);
        match provider {
            Provider::Antigravity | Provider::Unknown => None,
            Provider::Grok => self
                .usable(provider)
                .next()
                .is_none()
                .then(|| "no Grok account is signed in".to_owned()),
            Provider::Codex => match candidate() {
                Some(account) if signed_in(account) => plan_below(self.view, self.id, account),
                _ => no_factory_account(self.view, self.settings, self.id),
            },
            Provider::Claude => (!self.has_a_gateway()
                && !self.starts_unnamed()
                && !candidate().is_some_and(signed_in))
            .then(|| "no gateway and no Claude account signed in".to_owned()),
        }
    }

    fn at_limit(&self, entry: &Wanted) -> Option<String> {
        let provider = entry.provider;
        let account = match &entry.account {
            Some(identity) => self.named(provider, identity)?,
            None if provider == Provider::Antigravity => return None,
            None if provider == Provider::Claude
                && (self.has_a_gateway() || self.starts_unnamed()) =>
            {
                return None;
            }
            None if provider == Provider::Grok => self
                .usable(provider)
                .find(|record| record.status == AccountStatus::Ready)
                .or_else(|| self.usable(provider).next())?,
            None => {
                account_choice::factory_candidate(self.accounts, self.settings, self.id, provider)?
            }
        };
        (account.status == AccountStatus::AtLimit).then(|| format!("{} is At limit", account.email))
    }

    fn called<'i>(&'i self, identity: &'i IdentityKey) -> &'i str {
        self.accounts
            .iter()
            .find(|record| record.identity == *identity)
            .map_or(identity.email(), |record| &record.email)
    }

    fn named(&self, provider: Provider, identity: &IdentityKey) -> Option<&AccountRecord> {
        self.usable(provider)
            .find(|record| record.identity == *identity)
    }

    fn has_a_gateway(&self) -> bool {
        self.held.gateway.as_ref().is_some_and(|gateway| {
            gateway.url != GatewayUrlSource::None
                && (gateway.key || gateway.management || self.issues_keys())
        })
    }

    fn issues_keys(&self) -> bool {
        self.held
            .session_keys
            .as_ref()
            .is_some_and(|keys| matches!(keys.mode, KeysMode::Issued | KeysMode::IssuedOrStatic))
    }

    fn starts_unnamed(&self) -> bool {
        self.held.claude_unnamed
            && account_choice::factory_candidate(
                self.accounts,
                self.settings,
                self.id,
                Provider::Claude,
            )
            .is_none_or(|record| account_choice::last_resort(record, self.settings))
    }

    fn usable(&self, provider: Provider) -> impl Iterator<Item = &AccountRecord> {
        account_choice::usable(self.accounts, self.settings, self.id, provider)
            .filter(|record| signed_in(record))
    }
}

fn signed_in(record: &AccountRecord) -> bool {
    matches!(record.status, AccountStatus::Ready | AccountStatus::AtLimit)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
