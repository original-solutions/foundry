use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{
    AccountKind, AgentModel, FactorySettings, Follows, HostKind, HostOptions, HostSettings,
    IdentityKey, PoolMode, ProjectDefaults, ProjectFactory, ProjectHost, ProjectQueue, Provider,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::messages::{
    AGENT_PROVIDERS_SINCE, ALLOWED_MACHINES_SINCE, AWAY_SINCE, BUILDER_SINCE,
    CODEX_BUILDS_OPEN_SINCE, CODEX_SEATS_OPEN_SINCE, COUNCIL_GATE_SINCE, COUNCIL_LIST_SINCE,
    COUNCIL_MEMBERS_SINCE, DIRECTOR_RESPONSES_SINCE, DIRECTOR_SETTINGS_SINCE,
    GROK_SEATS_OPEN_SINCE, LESSONS_SINCE, MERGE_QUEUE_SINCE, MULTI_PROVIDER_SEATS_SINCE,
    OVERFLOW_SINCE, POOL_SINCE, PROJECT_DEFAULTS_SINCE, PROJECT_LOGIN_SINCE, PROJECT_MODEL_SINCE,
    QUEUE_RECORD_SINCE, RELAY_TURNS_SINCE, REVIEW_PERSONAS_SINCE, SCHEDULE_CHANGES_SINCE,
    SCHEDULE_EFFORT_SINCE, TRACKERS_SINCE,
};
use foundry_proto::settings::{
    CODEX_KEYS, CouncilGate, CouncilLens, CouncilSeat, CouncilSettings, Edit, KeptFactory,
    LESSON_MAX_BYTES, LESSONS_PER_SKILL, LensSeat, Lesson, Project, ProviderAccounts, Schedule,
    SettingKey, SharedSettings, StampKey, learning_text, skill_name_ok,
};
use foundry_proto::tracker::{TrackerConnection, TrackerFault};
use foundry_proto::units::EpochMs;

use crate::factory::config::DirectorRefusal;
use crate::factory::ledger::events::names::FINISHED;
use crate::factory::queue::entry;
use crate::factory::vims::rules::{self, Refusal, VimsAsk, field};
use crate::factory::{UnmetToBeOn, github_repo};
use crate::review_personas;
use crate::secrets::same_logins;
use crate::store::{Store, StoreError};

use super::merge::{defaults_of, follows_next, still_followed, take_builder};
use super::{Facts, Verdict, fold, holding, known, passed_on_refusal};

const BUILDER_NAME_REFUSED: &str = "names a build workflow the skills hub cannot hold: a skill's \
    name is lowercase letters, digits and dashes, starts with a letter or digit, and has at most \
    64 characters";

pub(super) fn breaks(
    store: &Store,
    held: &SharedSettings,
    edit: &Edit,
    facts: &Facts,
) -> Result<Verdict, StoreError> {
    let kept = match facts.sender_speaks {
        Some(speaks) => {
            let mut kept = edit.clone();
            keep_schedule_effort(&mut kept, speaks);
            Some(kept)
        }
        None => None,
    };
    let edit = kept.as_ref().unwrap_or(edit);
    if let Edit::SetProjectHost { project, host } = edit {
        return project_host(store, held, *project, host, facts);
    }
    if let Some(verdict) = schedule_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Some(verdict) = skill_verdict(held, edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = lesson_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Some(verdict) = learning_verdict(held, edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = review_gate_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Edit::SetCouncil { settings, .. } = edit
        && settings
            .seats()
            .iter()
            .any(|entry| entry.lens == CouncilLens::Unknown)
    {
        return Ok(Verdict::Breaks(Refusal::of(
            "names a lens this build does not know",
            Some("council"),
        )));
    }
    if let Edit::SetCouncil { settings, .. } = edit
        && seats_an_unheld_lens(settings)
    {
        return Ok(Verdict::Breaks(Refusal::of(
            "has a seat on a lens the council does not hold",
            Some("council"),
        )));
    }
    if let Edit::SetCouncil { settings, .. } = edit
        && let Some((provider, needs)) = adds_seat_agent(held, settings)
        && let Some(why) = behind(
            Runs::Agent(provider),
            held,
            facts.me,
            &facts.protocols,
            needs,
        )
    {
        return Ok(Verdict::Breaks(Refusal::in_full(why)));
    }
    if let Some(needs) = adding_codex_needs(held, edit)
        && let Some(why) = codex_behind(held, facts.me, &facts.protocols, needs)
    {
        return Ok(Verdict::Breaks(Refusal::in_full(why)));
    }
    if let Some(runs) = turns_on(held, edit)
        && let Some(why) = behind(runs, held, facts.me, &facts.protocols, COUNCIL_GATE_SINCE)
    {
        return Ok(Verdict::Breaks(Refusal::in_full(why)));
    }
    if let Edit::SetCouncil { settings, .. } = edit
        && !settings.one_per_lens()
        && let Some(why) = behind(
            Runs::SeatList,
            held,
            facts.me,
            &facts.protocols,
            COUNCIL_LIST_SINCE,
        )
    {
        return Ok(Verdict::Breaks(Refusal::in_full(why)));
    }
    if let Some(runs) = adds_council_extra(held, edit)
        && let Some(why) = behind(
            runs,
            held,
            facts.me,
            &facts.protocols,
            COUNCIL_MEMBERS_SINCE,
        )
    {
        return Ok(Verdict::Breaks(Refusal::in_full(why)));
    }
    if let Some(verdict) = account_verdict(held, edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = director_verdict(held, edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = pause_verdict(held, edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = dismissed_verdict(edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = relay_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Some(verdict) = merge_queue_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Some(verdict) = builder_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Some(verdict) = tracker_verdict(held, edit) {
        return Ok(verdict);
    }
    if let Some(verdict) = responses_verdict(held, edit, facts) {
        return Ok(verdict);
    }
    if let Some(refusal) = listing_refusal(store, held, edit)? {
        return Ok(Verdict::Breaks(refusal));
    }
    if let Some(refusal) = defaults_refusal(store, held, edit)? {
        return Ok(Verdict::Breaks(refusal));
    }
    Ok(match host_refusal(store, held, edit)? {
        Some(refusal) => Verdict::Breaks(refusal),
        None => Verdict::Holds(edit.clone()),
    })
}

fn seats_an_unheld_lens(settings: &CouncilSettings) -> bool {
    settings.seats().iter().any(|entry| match entry.lens {
        CouncilLens::Added(id) => !settings.lenses.iter().any(|lens| lens.id == id),
        _ => false,
    })
}

fn adds_council_extra(held: &SharedSettings, edit: &Edit) -> Option<Runs> {
    let Edit::SetCouncil { settings, .. } = edit else {
        return None;
    };
    let held = &held.council;
    let members = !settings.members.is_empty() && settings.members != held.members;
    let lenses = !settings.lenses.is_empty() && settings.lenses != held.lenses;
    (members || lenses).then_some(Runs::Members)
}

fn turns_on(held: &SharedSettings, edit: &Edit) -> Option<Runs> {
    match edit {
        Edit::SetCouncil { settings, .. } => council_turns_on(&held.council, settings),
        Edit::SetProjectFactory {
            project, factory, ..
        } => {
            let gate = factory.council_gate.filter(|gate| !gate.is_off())?;
            (Some(gate) != held_gate(held, project)).then_some(Runs::ProjectGate)
        }
        _ => None,
    }
}

fn council_turns_on(held: &CouncilSettings, settings: &CouncilSettings) -> Option<Runs> {
    let added_lens = |seat: &LensSeat| matches!(seat.lens, CouncilLens::Added(_));
    let on_added = settings
        .seats()
        .iter()
        .filter(|seat| added_lens(seat))
        .any(|seat| !held.seats().iter().any(|held| held.lens == seat.lens));
    if !added(held, settings, |seat| seat.account.as_ref()).is_empty() {
        Some(Runs::SeatAccount)
    } else if adds_member_account(held, settings) {
        Some(Runs::MemberAccount)
    } else if on_added {
        Some(Runs::AddedLens)
    } else {
        let gated = !settings.gate.is_off() && settings.gate != held.gate;
        gated.then_some(Runs::Gate)
    }
}

fn adds_member_account(held: &CouncilSettings, settings: &CouncilSettings) -> bool {
    let mut kept: Vec<_> = held
        .members
        .iter()
        .filter_map(|m| m.account.as_ref())
        .collect();
    settings
        .members
        .iter()
        .filter_map(|member| member.account.as_ref())
        .any(|asked| match kept.iter().position(|held| *held == asked) {
            Some(at) => {
                kept.remove(at);
                false
            }
            None => true,
        })
}

fn holds_what_a_gate_runs(held: &SharedSettings) -> bool {
    council_turns_on(&CouncilSettings::default(), &held.council).is_some()
        || held
            .project_factory
            .values()
            .any(|factory| factory.council_gate.is_some_and(|gate| !gate.is_off()))
}

fn pause_verdict(held: &SharedSettings, edit: &Edit) -> Option<Verdict> {
    let Edit::SetPaused {
        machine,
        paused: true,
    } = edit
    else {
        return None;
    };
    if held.machine(*machine).is_some() {
        return None;
    }
    Some(Verdict::Breaks(Refusal::of(
        "holds no machine with that id to pause",
        Some("machine"),
    )))
}

pub(super) const DISMISSED_CARD_MAX: usize = 512;

fn dismissed_verdict(edit: &Edit) -> Option<Verdict> {
    let Edit::SetDismissed { card, .. } = edit else {
        return None;
    };
    let named = card.split_once(':').is_some_and(|(kind, about)| {
        !kind.is_empty()
            && kind.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            && !about.is_empty()
    });
    if named && card.len() <= DISMISSED_CARD_MAX && !card.chars().any(char::is_control) {
        return None;
    }
    Some(Verdict::Breaks(Refusal::of(
        format!(
            "takes no card by that key: a key is a kind, a colon and what the card is about, at \
             most {DISMISSED_CARD_MAX} bytes"
        ),
        Some("card"),
    )))
}

fn relay_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let Edit::SetHost {
        settings: HostSettings::Vims(new),
    } = edit
    else {
        return None;
    };
    if !new.relay || rules::relay(held) {
        return None;
    }
    let (machine, speaks) = held.behind(facts.me, &facts.protocols, RELAY_TURNS_SINCE)?;
    let why = match speaks {
        Some(speaks) => format!(
            "cannot turn relay on while machine {machine} speaks protocol {speaks}, below \
             {RELAY_TURNS_SINCE}"
        ),
        None => {
            format!("cannot turn relay on while the protocol of machine {machine} is not known")
        }
    };
    Some(Verdict::Breaks(Refusal::of(why, Some(field::RELAY))))
}

fn merge_queue_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let Edit::SetProjectFactory {
        project,
        factory,
        fields,
        ..
    } = edit
    else {
        return None;
    };
    let stored = held.project_factory.get(project).cloned();
    let stored = stored.unwrap_or_default();
    let mode = stored.queue_with(factory, fields).merge_queue;
    if mode.is_off() || mode == stored.merge_queue {
        return None;
    }
    let behind = held.names_behind(facts.me, &facts.protocols, MERGE_QUEUE_SINCE);
    let why = entry::waits_for(&behind)?;
    Some(Verdict::Breaks(Refusal::of(why, Some(field::MERGE_QUEUE))))
}

fn builder_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let Edit::SetProjectFactory {
        project, factory, ..
    } = edit
    else {
        return None;
    };
    let stored = held.project_factory.get(project);
    if factory.builder.is_empty() || stored.is_some_and(|held| held.builder == factory.builder) {
        return None;
    }
    let why = match skill_name_ok(&factory.builder) {
        true => {
            let behind = held.names_behind(facts.me, &facts.protocols, BUILDER_SINCE);
            entry::waits_for(&behind)?
        }
        false => BUILDER_NAME_REFUSED.to_owned(),
    };
    Some(Verdict::Breaks(Refusal::of(why, Some(field::BUILDER))))
}

fn tracker_verdict(held: &SharedSettings, edit: &Edit) -> Option<Verdict> {
    let Edit::SetProjectFactory {
        project,
        factory,
        fields,
        ..
    } = edit
    else {
        return None;
    };
    let stored = held.project_factory.get(project).cloned();
    let stored = stored.unwrap_or_default().tracker;
    let next = next_tracker(held, project, factory, fields);
    if next == stored {
        return None;
    }
    let why = tracker_fault(&next?)?;
    Some(Verdict::Breaks(Refusal::of(why, Some(field::TRACKER))))
}

fn responses_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let Edit::SetProjectFactory {
        project,
        factory,
        fields,
        ..
    } = edit
    else {
        return None;
    };
    let stored = held.project_factory.get(project).cloned();
    let stored = stored.unwrap_or_default();
    if !stored.sets_response(stored.responses_with(factory, fields)) {
        return None;
    }
    let behind = held.names_behind(facts.me, &facts.protocols, DIRECTOR_RESPONSES_SINCE);
    let named = held.project(*project);
    let named = named.map_or_else(|| project.to_string(), |known| known.name.clone());
    let why = responses_wait(&behind, &named)?;
    let refusal = Refusal::of(why, Some(field::DIRECTOR_RESPONSES));
    Some(Verdict::Breaks(refusal))
}

pub(crate) fn responses_wait(behind: &[String], project: &str) -> Option<String> {
    let waits = entry::waits_for(behind)?;
    let waits = waits.trim_end_matches('.');
    Some(format!(
        "{waits} before {project} can have its own Director responses."
    ))
}

fn next_tracker(
    held: &SharedSettings,
    project: &ProjectId,
    factory: &ProjectFactory,
    fields: &[String],
) -> Option<TrackerConnection> {
    let stored = held.project_factory.get(project).cloned();
    stored.unwrap_or_default().tracker_with(factory, fields)
}

fn tickets_for_another(
    stored: Option<&TrackerConnection>,
    sent: &ProjectFactory,
    fields: &[String],
) -> bool {
    let named = |name: &str| fields.iter().any(|field| field == name);
    let sent = sent.tracker.as_ref().map(|sent| sent.id);
    named(ProjectFactory::TRACKER_TICKETS)
        && !named(ProjectFactory::TRACKER)
        && sent.is_some()
        && sent != stored.map(|stored| stored.id)
}

fn tracker_fault(tracker: &TrackerConnection) -> Option<&'static str> {
    if !is_tracker_address(&tracker.address) {
        return Some(
            "takes no tracker at that address: an address is an https URL with no user name, \
             password, query or fragment",
        );
    }
    Some(match tracker.fault()? {
        TrackerFault::Scope => "takes no tracker whose scope has no id",
        TrackerFault::Prefix => {
            "takes no tracker with that key prefix: a key prefix is a capital letter and then up \
             to 9 capital letters and digits"
        }
        TrackerFault::Person => "takes no tracker whose connected person has no id",
        TrackerFault::People => "takes no tracker when one of the chosen people has no id",
        TrackerFault::Tickets => {
            "does not know that choice of whose tickets the project takes: update this machine"
        }
    })
}

fn is_tracker_address(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

fn listing_refusal(
    store: &Store,
    held: &SharedSettings,
    edit: &Edit,
) -> Result<Option<Refusal>, StoreError> {
    let Edit::SetMachine { machine, protocol } = edit else {
        return Ok(None);
    };
    if held.machine(machine.id).is_some() || held.is_removed(machine.id) {
        return Ok(None);
    }
    if let Some(why) = relay_refusal(store, held, &machine.name, *protocol)? {
        return Ok(Some(Refusal::of(why, None)));
    }
    Ok(codex_listing_refusal(store, held, &machine.name, *protocol)?.map(Refusal::in_full))
}

pub(super) fn codex_listing_refusal(
    store: &Store,
    held: &SharedSettings,
    name: &str,
    protocol: Option<u16>,
) -> Result<Option<String>, StoreError> {
    let builds = held_builds_codex(held).is_some();
    let agent = seat_agents(&held.council).map(opened_since).max();
    let seat = has_codex_seat(&held.council);
    let list = !held.council.one_per_lens();
    let gate = holds_what_a_gate_runs(held);
    let extra = gate || held.council.has_extras();
    let responses = held
        .project_factory
        .iter()
        .any(|(id, factory)| held.project(*id).is_some() && !factory.director_responses.is_empty());
    let needs = [
        gate.then_some(COUNCIL_GATE_SINCE),
        responses.then_some(DIRECTOR_RESPONSES_SINCE),
        extra.then_some(COUNCIL_MEMBERS_SINCE),
        list.then_some(COUNCIL_LIST_SINCE),
        agent,
        builds.then_some(CODEX_BUILDS_OPEN_SINCE),
        seat.then_some(CODEX_SEATS_OPEN_SINCE),
    ]
    .into_iter()
    .flatten()
    .fold(AGENT_PROVIDERS_SINCE, u16::max);
    if protocol.is_some_and(|speaks| speaks >= needs)
        || !(responses
            || extra
            || list
            || agent.is_some()
            || builds
            || seat
            || holds_codex(store, held)?)
    {
        return Ok(None);
    }
    Ok(Some(format!(
        "{name} runs an older Foundry. Update it, then add it again."
    )))
}

fn holds_codex(store: &Store, held: &SharedSettings) -> Result<bool, StoreError> {
    let in_settings = held.accounts.providers.iter().any(|(provider, accounts)| {
        accounts
            .order
            .iter()
            .chain(&accounts.disabled)
            .chain(&accounts.removed)
            .any(|identity| is_codex(*provider, identity))
    });
    Ok(in_settings
        || store.accounts()?.iter().any(|account| {
            !account.removed && matches!(account.kind, AccountKind::ApiKey | AccountKind::Endpoint)
        }))
}

fn is_codex(provider: Provider, identity: &IdentityKey) -> bool {
    match provider {
        Provider::Codex => true,
        Provider::Claude => identity.is_key(),
        Provider::Antigravity | Provider::Grok | Provider::Unknown => false,
    }
}

fn held_builds_codex(held: &SharedSettings) -> Option<&AgentModel> {
    held.factory.as_ref()?.codex.as_ref()
}

fn sets_builds_codex(held: &SharedSettings, factory: &FactorySettings) -> bool {
    factory.codex.is_some() && factory.codex.as_ref() != held_builds_codex(held)
}

fn has_codex_seat(council: &CouncilSettings) -> bool {
    council
        .seats()
        .iter()
        .any(|entry| entry.seat.codex.is_some())
}

fn added<'a, T: PartialEq>(
    held: &CouncilSettings,
    council: &'a CouncilSettings,
    runs: fn(&CouncilSeat) -> Option<&T>,
) -> Vec<&'a T> {
    let mut kept: Vec<(CouncilLens, &T)> = held
        .seats()
        .iter()
        .filter_map(|entry| Some((entry.lens, runs(&entry.seat)?)))
        .collect();
    council
        .seats()
        .iter()
        .filter_map(|entry| {
            let asked = (entry.lens, runs(&entry.seat)?);
            match kept.iter().position(|held| *held == asked) {
                Some(at) => {
                    kept.remove(at);
                    None
                }
                None => Some(asked.1),
            }
        })
        .collect()
}

fn sets_codex_seat(held: &SharedSettings, council: &CouncilSettings) -> bool {
    !added(&held.council, council, |seat| seat.codex.as_ref()).is_empty()
}

fn seat_agents(council: &CouncilSettings) -> impl Iterator<Item = Provider> {
    council
        .seats()
        .iter()
        .filter_map(|entry| entry.seat.agent.as_ref())
        .map(|agent| agent.provider)
}

fn opened_since(provider: Provider) -> u16 {
    match provider {
        Provider::Grok => GROK_SEATS_OPEN_SINCE,
        Provider::Claude | Provider::Codex | Provider::Antigravity | Provider::Unknown => {
            MULTI_PROVIDER_SEATS_SINCE
        }
    }
}

fn adds_seat_agent(held: &SharedSettings, council: &CouncilSettings) -> Option<(Provider, u16)> {
    added(&held.council, council, |seat| seat.agent.as_ref())
        .into_iter()
        .map(|agent| (agent.provider, opened_since(agent.provider)))
        .min_by_key(|(_, needs)| Reverse(*needs))
}

fn adding_codex_needs(held: &SharedSettings, edit: &Edit) -> Option<u16> {
    match edit {
        Edit::SetCouncil { settings, .. } => {
            sets_codex_seat(held, settings).then_some(CODEX_SEATS_OPEN_SINCE)
        }
        Edit::SetFactory { settings } => {
            sets_builds_codex(held, settings).then_some(CODEX_BUILDS_OPEN_SINCE)
        }
        _ => adds_codex(held, edit).then_some(AGENT_PROVIDERS_SINCE),
    }
}

fn passing_codex_needs(held: &SharedSettings, edit: &Edit) -> Option<u16> {
    adding_codex_needs(held, edit).or_else(|| {
        let carries = match edit {
            Edit::SetCouncil { settings, .. } => has_codex_seat(settings),
            Edit::SetFactory { settings } => settings.codex.is_some(),
            _ => CODEX_KEYS.contains(edit.key().setting()),
        };
        carries.then_some(AGENT_PROVIDERS_SINCE)
    })
}

fn passing_list(edit: &Edit) -> bool {
    matches!(edit, Edit::SetCouncil { settings, .. } if !settings.one_per_lens())
}

fn passing_agent(held: &SharedSettings, edit: &Edit) -> Option<(Provider, u16)> {
    match edit {
        Edit::SetCouncil { settings, .. } => adds_seat_agent(held, settings).or_else(|| {
            let kept = seat_agents(settings).next()?;
            Some((kept, MULTI_PROVIDER_SEATS_SINCE))
        }),
        _ => None,
    }
}

fn adds_codex(held: &SharedSettings, edit: &Edit) -> bool {
    let takes_out = |provider: &Provider,
                     set: fn(&ProviderAccounts) -> &BTreeSet<IdentityKey>,
                     kept: &BTreeSet<IdentityKey>| {
        held.accounts
            .providers
            .get(provider)
            .is_some_and(|accounts| {
                set(accounts)
                    .difference(kept)
                    .any(|identity| is_codex(*provider, identity))
            })
    };
    match edit {
        Edit::AppendAccount { provider, .. } | Edit::SetAccountOrder { provider, .. } => {
            *provider == Provider::Codex
        }
        Edit::DisableAccount {
            provider,
            identity,
            disabled: false,
        }
        | Edit::RemoveAccount {
            provider,
            identity,
            removed: false,
            ..
        } => is_codex(*provider, identity),
        Edit::SetDisabledAccounts { provider, disabled } => {
            takes_out(provider, |accounts| &accounts.disabled, disabled)
        }
        Edit::SetRemovedAccounts { provider, removed } => {
            takes_out(provider, |accounts| &accounts.removed, removed)
        }
        _ => false,
    }
}

pub(crate) fn codex_behind(
    held: &SharedSettings,
    me: MachineId,
    protocols: &BTreeMap<MachineId, u16>,
    needs: u16,
) -> Option<String> {
    behind(Runs::Agent(Provider::Codex), held, me, protocols, needs)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Runs {
    Agent(Provider),
    SeatList,
    Members,
    SeatAccount,
    MemberAccount,
    AddedLens,
    Gate,
    ProjectGate,
    Personas,
}

impl Runs {
    fn name(self) -> &'static str {
        match self {
            Self::Agent(provider) => agent_name(provider),
            Self::SeatList => "a council that is not one seat per lens",
            Self::Members => "a council with members or added lenses",
            Self::SeatAccount => "a council with an account on a seat",
            Self::MemberAccount => "a council with an account on a member",
            Self::AddedLens => "a council with a seat on an added lens",
            Self::Gate => "the council's review gate",
            Self::ProjectGate => "a project's review gate",
            Self::Personas => "the review personas you chose",
        }
    }
}

fn behind(
    runs: Runs,
    held: &SharedSettings,
    me: MachineId,
    protocols: &BTreeMap<MachineId, u16>,
    needs: u16,
) -> Option<String> {
    let (machine, speaks) = held.behind(me, protocols, needs)?;
    let name = held.machine_name(machine);
    Some(match speaks {
        Some(_) => cannot_run(runs, &name),
        None => format!(
            "Foundry cannot tell yet whether {name} can run {}. Bring it online, or remove it \
             from the fleet, then try again.",
            runs.name()
        ),
    })
}

fn review_gate_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let Edit::SetReviewGate { change, .. } = edit else {
        return None;
    };
    let why = behind(
        Runs::Personas,
        held,
        facts.me,
        &facts.protocols,
        REVIEW_PERSONAS_SINCE,
    )
    .or_else(|| {
        review_personas::refused(&held.review_gate, change).map(|refused| refused.why.to_owned())
    })?;
    Some(Verdict::Breaks(Refusal::in_full(why)))
}

fn cannot_run(runs: Runs, name: &str) -> String {
    format!(
        "{name} runs an older Foundry, which cannot run {}. Update it, or remove it from the \
         fleet, then try again.",
        runs.name()
    )
}

pub(crate) fn agent_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude",
        Provider::Codex => "Codex",
        Provider::Antigravity => "Antigravity",
        Provider::Grok => "Grok",
        Provider::Unknown => "this agent",
    }
}

pub(super) fn relay_refusal(
    store: &Store,
    held: &SharedSettings,
    name: &str,
    protocol: Option<u16>,
) -> Result<Option<String>, StoreError> {
    if protocol.is_some_and(|speaks| speaks >= RELAY_TURNS_SINCE) || !relay_floor(store, held)? {
        return Ok(None);
    }
    Ok(Some(below_relay_floor(name, protocol)))
}

fn below_relay_floor(name: &str, protocol: Option<u16>) -> String {
    let speaks = protocol.map_or_else(|| "no protocol".to_owned(), |p| format!("protocol {p}"));
    format!(
        "{name:?} speaks {speaks}, below {RELAY_TURNS_SINCE}, so it is not listed while \
         host:vims.relay is on or a relay run has not ended; update it to this build, then run \
         the command again"
    )
}

fn relay_floor(store: &Store, held: &SharedSettings) -> Result<bool, StoreError> {
    if rules::relay(held) {
        return Ok(true);
    }
    for project in &held.projects {
        let Some(repo) = github_repo(&project.repo) else {
            continue;
        };
        for run in store.runs_of(&repo)? {
            if store.run_has_event(&run, FINISHED)? {
                continue;
            }
            if !crate::factory::runs::turn_mode(&store.run_events(&run)?).is_headless() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(super) fn turns_relay_on(edit: &Edit) -> bool {
    matches!(
        edit,
        Edit::SetHost {
            settings: HostSettings::Vims(vims)
        } if vims.relay
    )
}

pub(super) fn held_back_for_relay(edit: &Edit, speaks: u16) -> bool {
    turns_relay_on(edit) && speaks >= edit.key().setting().since()
}

pub(super) fn held_director<'a>(held: &'a SharedSettings, project: &ProjectId) -> &'a str {
    held.project_factory
        .get(project)
        .map_or("", |factory| factory.director.as_str())
}

pub(super) fn held_machines<'a>(
    held: &'a SharedSettings,
    project: &ProjectId,
) -> Option<&'a BTreeSet<MachineId>> {
    held.project_factory
        .get(project)
        .and_then(ProjectFactory::allowed_machines)
}

pub(super) fn held_model<'a>(held: &'a SharedSettings, project: &ProjectId) -> (&'a str, &'a str) {
    held.project_factory
        .get(project)
        .map_or(("", ""), |factory| {
            (factory.model.as_str(), factory.effort.as_str())
        })
}

pub(super) fn held_pool(held: &SharedSettings) -> PoolMode {
    held.factory
        .as_ref()
        .map_or(PoolMode::Ignore, |factory| factory.pool)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HeldCodex<'a> {
    pub settings: &'a SharedSettings,
    list: bool,
    agent: Option<(Provider, u16)>,
    codex: Option<u16>,
}

impl<'a> HeldCodex<'a> {
    fn of(settings: &'a SharedSettings, edit: &Edit) -> Option<Self> {
        let list = passing_list(edit);
        let agent = passing_agent(settings, edit);
        let codex = passing_codex_needs(settings, edit);
        (list || agent.is_some() || codex.is_some()).then_some(Self {
            settings,
            list,
            agent,
            codex,
        })
    }

    fn lacking(self, speaks: u16) -> Option<Runs> {
        if self.list && speaks < COUNCIL_LIST_SINCE {
            return Some(Runs::SeatList);
        }
        let codex = self.codex.map(|needs| (Provider::Codex, needs));
        [self.agent, codex]
            .into_iter()
            .flatten()
            .find(|(_, needs)| speaks < *needs)
            .map(|(provider, _)| Runs::Agent(provider))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Held<'a> {
    pub pool: PoolMode,
    pub director: &'a str,
    pub machines: Option<&'a BTreeSet<MachineId>>,
    pub model: (&'a str, &'a str),
    pub project: Option<&'a ProjectFactory>,
    pub defaults: Option<&'a ProjectDefaults>,
    pub queue: Option<ProjectQueue>,
    pub schedule_effort: Option<&'a str>,
    pub codex: Option<HeldCodex<'a>>,
    pub council: Option<&'a CouncilSettings>,
    pub project_login: Option<&'a str>,
}

impl<'a> Held<'a> {
    pub(super) fn of(settings: &'a SharedSettings, edit: &Edit) -> Self {
        let director = match edit {
            Edit::SetProjectFactory { project, .. } => held_director(settings, project),
            _ => "",
        };
        let machines = match edit {
            Edit::SetProjectFactory { project, .. } => held_machines(settings, project),
            _ => None,
        };
        let model = match edit {
            Edit::SetProjectFactory { project, .. } => held_model(settings, project),
            _ => ("", ""),
        };
        let project = match edit {
            Edit::SetProjectFactory { project, .. } => settings.project_factory.get(project),
            _ => None,
        };
        let queue = project.map(ProjectFactory::queue);
        let schedule_effort = match edit {
            Edit::ChangeSchedule { id, .. } => settings
                .schedules
                .get(id)
                .and_then(|schedule| schedule.effort.as_deref()),
            _ => None,
        };
        Self {
            pool: held_pool(settings),
            director,
            machines,
            model,
            project,
            defaults: defaults_of(settings),
            queue,
            schedule_effort,
            codex: HeldCodex::of(settings, edit),
            council: Some(&settings.council),
            project_login: held_project_login(settings, edit),
        }
    }
}

fn held_project_login<'a>(settings: &'a SharedSettings, edit: &Edit) -> Option<&'a str> {
    let Edit::SetProject { project } = edit else {
        return None;
    };
    settings
        .project(project.id)
        .filter(|held| held.repo == project.repo)
        .and_then(|held| held.login.as_deref())
}

pub(super) fn changes_project_login(edit: &Edit, held: Held) -> bool {
    matches!(edit, Edit::SetProject { project }
        if project.login.is_some() && project.login.as_deref() != held.project_login)
}

pub(super) fn held_back_for_project_login(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_project_login(edit, held) && speaks < PROJECT_LOGIN_SINCE
}

pub(super) fn held_back_for_codex(speaks: u16, held: Held) -> bool {
    held.codex
        .is_some_and(|codex| codex.lacking(speaks).is_some())
}

#[cfg(test)]
impl From<PoolMode> for Held<'_> {
    fn from(pool: PoolMode) -> Self {
        Self {
            pool,
            ..Self::default()
        }
    }
}

pub(super) fn changes_pool(edit: &Edit, held: Held) -> bool {
    matches!(edit, Edit::SetFactory { settings } if settings.pool != held.pool)
}

pub(super) fn held_back_for_pool(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_pool(edit, held) && speaks >= edit.key().setting().since()
}

pub(super) fn changes_director(edit: &Edit, held: Held) -> bool {
    matches!(edit, Edit::SetProjectFactory { factory, .. } if factory.director != held.director)
}

pub(super) fn held_back_for_director(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_director(edit, held)
        && speaks < DIRECTOR_SETTINGS_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_machines(edit: &Edit, held: Held) -> bool {
    let Edit::SetProjectFactory { factory, .. } = edit else {
        return false;
    };
    factory.allowed_machines() != held.machines
}

pub(super) fn held_back_for_machines(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_machines(edit, held)
        && speaks < ALLOWED_MACHINES_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_model(edit: &Edit, held: Held) -> bool {
    matches!(
        edit,
        Edit::SetProjectFactory { factory, .. }
            if (factory.model.as_str(), factory.effort.as_str()) != held.model
    )
}

pub(super) fn held_back_for_model(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_model(edit, held)
        && speaks < PROJECT_MODEL_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_builder(edit: &Edit, held: Held) -> bool {
    let Edit::SetProjectFactory { factory, .. } = edit else {
        return false;
    };
    let stored = held.project.cloned().unwrap_or_default();
    let switch = |factory: &ProjectFactory| (factory.on, factory.follows.on);
    factory.builder != stored.builder
        || (!stored.builder.is_empty() && switch(factory) != switch(&stored))
}

pub(super) fn held_back_for_builder(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_builder(edit, held) && speaks < BUILDER_SINCE && speaks >= edit.key().setting().since()
}

pub(super) fn changes_council_extras(edit: &Edit, held: Held) -> bool {
    let (Edit::SetCouncil { settings, keeps }, Some(held)) = (edit, held.council) else {
        return false;
    };
    (!keeps.members && settings.members != held.members)
        || (!keeps.lenses && settings.lenses != held.lenses)
        || (!keeps.gate && settings.gate != held.gate)
        || (!keeps.seats && changes_seat_accounts(settings, held))
}

fn changes_seat_accounts(settings: &CouncilSettings, held: &CouncilSettings) -> bool {
    let mut passed = settings.clone().without_accounts();
    passed.keep_accounts(held);
    passed.seats() != settings.seats()
}

pub(super) fn changes_project_gate(edit: &Edit, held: Held) -> bool {
    matches!(
        edit,
        Edit::SetProjectFactory { factory, .. }
            if factory.council_gate != held.project.and_then(|held| held.council_gate)
    )
}

pub(super) fn turns_the_council_on(edit: &Edit, held: Held) -> bool {
    match edit {
        Edit::SetCouncil { settings, keeps } => held.council.is_some_and(|held| {
            let mut asked = settings.clone();
            keeps.fill(&mut asked, held);
            council_turns_on(held, &asked).is_some()
        }),
        Edit::SetProjectFactory { factory, .. } => {
            changes_project_gate(edit, held)
                && factory.council_gate.is_some_and(|gate| !gate.is_off())
        }
        _ => false,
    }
}

pub(super) fn held_back_for_council_gate(edit: &Edit, speaks: u16, held: Held) -> bool {
    turns_the_council_on(edit, held)
        && speaks < COUNCIL_GATE_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn held_back_for_council_members(edit: &Edit, speaks: u16, held: Held) -> bool {
    (changes_council_extras(edit, held) || changes_project_gate(edit, held))
        && speaks < COUNCIL_MEMBERS_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_defaults(edit: &Edit, held: Held) -> bool {
    match edit {
        Edit::SetFactory { settings } => {
            settings.project_defaults.is_some()
                && settings.project_defaults.as_ref() != held.defaults
        }
        Edit::SetProjectFactory { factory, .. } => {
            let stored = held.project.cloned().unwrap_or_default();
            let follows = stored.follows;
            factory.follows != follows
                || (follows.login && !same_logins(&factory.logins, &stored.logins))
                || (follows.on && factory.enabled() != stored.enabled())
                || (follows.priority && factory.priority != stored.priority)
        }
        _ => false,
    }
}

pub(super) fn held_back_for_defaults(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_defaults(edit, held)
        && speaks < PROJECT_DEFAULTS_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_merge_queue(edit: &Edit, held: Held) -> bool {
    let Edit::SetProjectFactory {
        factory, fields, ..
    } = edit
    else {
        return false;
    };
    let queue = held.queue.unwrap_or_default();
    ProjectFactory::default()
        .with_queue(queue)
        .queue_with(factory, fields)
        != queue
}

pub(super) fn held_back_for_merge_queue(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_merge_queue(edit, held)
        && speaks < QUEUE_RECORD_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_tracker(edit: &Edit, held: Held) -> bool {
    let Edit::SetProjectFactory {
        factory, fields, ..
    } = edit
    else {
        return false;
    };
    let stored = held.project.cloned().unwrap_or_default();
    stored.tracker_with(factory, fields) != stored.tracker
        || tickets_for_another(stored.tracker.as_ref(), factory, fields)
}

pub(super) fn held_back_for_tracker(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_tracker(edit, held) && speaks < TRACKERS_SINCE && speaks >= edit.key().setting().since()
}

pub(super) fn changes_responses(edit: &Edit, held: Held) -> bool {
    let Edit::SetProjectFactory {
        factory, fields, ..
    } = edit
    else {
        return false;
    };
    let stored = held.project.cloned().unwrap_or_default();
    stored.responses_with(factory, fields) != stored.director_responses
}

pub(super) fn held_back_for_responses(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_responses(edit, held)
        && speaks < DIRECTOR_RESPONSES_SINCE
        && speaks >= edit.key().setting().since()
}

pub(super) fn changes_schedule(edit: &Edit) -> bool {
    matches!(edit, Edit::ChangeSchedule { .. })
}

pub(super) fn held_back_for_schedule_change(edit: &Edit, speaks: u16) -> bool {
    changes_schedule(edit) && speaks < SCHEDULE_CHANGES_SINCE
}

pub(super) fn changes_schedule_effort(edit: &Edit, held: Held) -> bool {
    match edit {
        Edit::CreateSchedule { schedule } => schedule.effort.is_some(),
        Edit::ChangeSchedule {
            effort: Some(asked),
            ..
        } => Some(asked.as_str()).filter(|asked| !asked.is_empty()) != held.schedule_effort,
        _ => false,
    }
}

pub(super) fn held_back_for_schedule_effort(edit: &Edit, speaks: u16, held: Held) -> bool {
    changes_schedule_effort(edit, held) && speaks < SCHEDULE_EFFORT_SINCE
}

pub(super) fn changes_schedule_limit(edit: &Edit) -> bool {
    match edit {
        Edit::CreateSchedule { schedule } => {
            schedule.limit_minutes.is_some() || schedule.on_limit.is_some()
        }
        Edit::ChangeSchedule {
            limit_minutes,
            on_limit,
            ..
        } => limit_minutes.is_some() || on_limit.is_some(),
        _ => false,
    }
}

pub(super) fn held_back_for_schedule_limit(edit: &Edit, speaks: u16) -> bool {
    changes_schedule_limit(edit) && speaks < AWAY_SINCE
}

pub(super) fn keep_schedule_effort(edit: &mut Edit, speaks: u16) {
    if speaks >= SCHEDULE_EFFORT_SINCE {
        return;
    }
    if let Edit::ChangeSchedule { effort, .. } = edit {
        *effort = None;
    }
}

pub(super) fn keep_defaults(held: &SharedSettings, edit: &mut Edit) {
    if let Edit::SetFactory { settings } = edit
        && settings.project_defaults.is_none()
    {
        settings.project_defaults = defaults_of(held).cloned();
    }
}

pub(super) fn keep_unnamed(
    held: &SharedSettings,
    edit: &mut Edit,
    speaks: Option<u16>,
) -> Result<(), Refusal> {
    if let Edit::SetCouncil { settings, keeps } = edit {
        if speaks.is_some_and(|speaks| speaks < COUNCIL_MEMBERS_SINCE) {
            (keeps.members, keeps.lenses, keeps.gate) = (true, true, true);
            settings.keep_accounts(&held.council);
        }
        keeps.fill(settings, &held.council);
        return Ok(());
    }
    if let Edit::SetReviewGate { change, settings } = edit {
        *settings = review_personas::folded(&held.review_gate, change);
        return Ok(());
    }
    let held_login = held_project_login(held, edit).map(str::to_owned);
    if let Edit::SetProject { project } = edit {
        project.login = project.login.take().or(held_login);
        return Ok(());
    }
    let Edit::SetProjectFactory {
        project,
        factory,
        keeps,
        fields,
    } = edit
    else {
        return Ok(());
    };
    if let Some(speaks) = speaks {
        keeps.machines |= speaks < ALLOWED_MACHINES_SINCE;
        keeps.director |= speaks < DIRECTOR_SETTINGS_SINCE;
        keeps.model |= speaks < PROJECT_MODEL_SINCE;
        keeps.effort |= speaks < PROJECT_MODEL_SINCE;
        keeps.council_gate |= speaks < COUNCIL_MEMBERS_SINCE && held_gate(held, project).is_some();
        if speaks < PROJECT_DEFAULTS_SINCE {
            keeps.follows = Follows::ALL;
        }
        if speaks < BUILDER_SINCE {
            keeps.builder = true;
            if let Some(stored) = held.project_factory.get(project) {
                take_builder(factory, stored);
            }
        }
        if speaks < TRACKERS_SINCE {
            fields.retain(|name| {
                name != ProjectFactory::TRACKER && name != ProjectFactory::TRACKER_TICKETS
            });
        }
        if speaks < DIRECTOR_RESPONSES_SINCE {
            fields.retain(|name| !ProjectFactory::RESPONSES.contains(&name.as_str()));
        }
    }
    let sent = factory.clone();
    let stored = held.project_factory.get(project);
    let stored = stored.and_then(|stored| stored.tracker.as_ref());
    if tickets_for_another(stored, &sent, fields) {
        return Err(Refusal::of(
            "takes no change of whose tickets it takes for a tracker it is not connected to: \
             its tracker connection changed, load it again",
            Some(field::TRACKER),
        ));
    }
    fill_unnamed(held, project, factory, keeps);
    factory.tracker = next_tracker(held, project, &sent, fields);
    let stored = held.project_factory.get(project).cloned();
    factory.director_responses = stored.unwrap_or_default().responses_with(&sent, fields);
    if let Some(why) = taken_default_refusal(held, project, &sent, factory) {
        return Err(why);
    }
    if !keeps.director && !keeps.logins && !takes_default_login(&sent, factory) {
        return Ok(());
    }
    match new_login_is_director(held, project, factory) {
        Some(login) => Err(kept_clash(login, keeps, speaks)),
        None => Ok(()),
    }
}

fn held_gate(held: &SharedSettings, project: &ProjectId) -> Option<CouncilGate> {
    held.project_factory.get(project)?.council_gate
}

pub(crate) fn fill_unnamed(
    held: &SharedSettings,
    project: &ProjectId,
    factory: &mut ProjectFactory,
    keeps: &KeptFactory,
) {
    if keeps.machines {
        factory.machines = held_machines(held, project).cloned().unwrap_or_default();
    }
    if keeps.priority {
        factory.priority = held.priority_of(*project);
    }
    let (model, effort) = held_model(held, project);
    if keeps.model {
        model.clone_into(&mut factory.model);
    }
    if keeps.effort {
        effort.clone_into(&mut factory.effort);
    }
    if keeps.builder {
        let stored = held.project_factory.get(project);
        factory.builder = stored.map_or_else(String::new, |stored| stored.builder.clone());
    }
    if keeps.council_gate {
        factory.council_gate = held_gate(held, project);
    }
    if keeps.director {
        factory.director = held_director(held, project).to_owned();
    }
    if keeps.logins {
        let named = factory.logins.first();
        let held_logins = held.project_factory.get(project).map(|held| &held.logins);
        let starts_the_same = |logins: &&Vec<String>| {
            logins
                .first()
                .zip(named)
                .is_some_and(|(held, named)| held.eq_ignore_ascii_case(named))
        };
        match held_logins.filter(starts_the_same) {
            Some(logins) => factory.logins = logins.clone(),
            None => factory.logins.truncate(1),
        }
    }
    if keeps.follows.any() {
        let stored = held.project_factory.get(project).cloned();
        let kept = still_followed(&stored.unwrap_or_default(), factory);
        let follows = &mut factory.follows;
        for (flag, kept, unnamed) in [
            (&mut follows.login, kept.login, keeps.follows.login),
            (&mut follows.on, kept.on, keeps.follows.on),
            (&mut follows.priority, kept.priority, keeps.follows.priority),
        ] {
            if unnamed {
                *flag = kept;
            }
        }
    }
    if let Some(defaults) = defaults_of(held) {
        *factory = factory.clone().followed(defaults);
    }
}

pub(super) const PROJECT_DEFAULTS: &str = "project_defaults";

pub(super) fn unseeded_refusal(
    held: &SharedSettings,
    edit: &Edit,
    offline: &[MachineId],
) -> Option<Refusal> {
    let Edit::SetFactory { settings } = edit else {
        return None;
    };
    if settings.project_defaults.is_none() || defaults_of(held).is_some() {
        return None;
    }
    let names: Vec<String> = offline.iter().map(|id| held.machine_name(*id)).collect();
    let why = if held.projects.is_empty() {
        "they are not set yet, and it sets them once there is a project".to_owned()
    } else if names.is_empty() {
        "they are not set yet, and it sets them itself within about a minute".to_owned()
    } else {
        format!(
            "they are not set yet, and may already be set on {}, which it cannot \
             reach now",
            names.join(", ")
        )
    };
    Some(Refusal::of(
        format!("keeps the project defaults as they are: {why}"),
        Some(PROJECT_DEFAULTS),
    ))
}

fn defaults_refusal(
    store: &Store,
    held: &SharedSettings,
    edit: &Edit,
) -> Result<Option<Refusal>, StoreError> {
    let Edit::SetFactory { settings } = edit else {
        return Ok(None);
    };
    let Some(defaults) = settings.project_defaults.as_ref() else {
        return Ok(None);
    };
    let was = defaults_of(held);
    if was == Some(defaults) {
        return Ok(None);
    }
    for project in &held.projects {
        let stored = held
            .project_factory
            .get(&project.id)
            .cloned()
            .unwrap_or_default();
        let following = ProjectFactory {
            follows: follows_next(was, defaults, &stored),
            ..stored.clone()
        };
        let followed = following.clone().followed(defaults);
        if followed == following {
            continue;
        }
        let missing = UnmetToBeOn::to_be_on(&project.repo, &followed.logins, stored.on);
        let why = if followed.on && missing.repo {
            Some(
                "would have its factory turned on, and its repo is not an HTTPS GitHub URL"
                    .to_owned(),
            )
        } else if followed.on && missing.login {
            Some("would have its factory on with no login".to_owned())
        } else if !followed.director.is_empty()
            && crate::secrets::lists_login(&followed.logins, &followed.director)
        {
            Some(format!(
                "would have its Director login {} as a factory login",
                followed.director
            ))
        } else {
            factory_refusal(store, held, project.id, &followed)?.map(|refusal| refusal.why)
        };
        if let Some(why) = why {
            return Ok(Some(Refusal::of(
                format!(
                    "keeps the project defaults as they are: {:?} follows them and {why}",
                    project.name
                ),
                Some(PROJECT_DEFAULTS),
            )));
        }
    }
    Ok(None)
}

fn takes_default_login(sent: &ProjectFactory, factory: &ProjectFactory) -> bool {
    factory.follows.login && !same_logins(&sent.logins, &factory.logins)
}

fn taken_default_refusal(
    held: &SharedSettings,
    project: &ProjectId,
    sent: &ProjectFactory,
    factory: &ProjectFactory,
) -> Option<Refusal> {
    if !factory.on {
        return None;
    }
    let was_on = held.project_factory.get(project).is_some_and(|was| was.on);
    let repo = &held.project(*project)?.repo;
    let missing = UnmetToBeOn::to_be_on(repo, &factory.logins, was_on);
    if missing.login && takes_default_login(sent, factory) {
        return Some(Refusal::of(
            "the edit was not made: the project follows the default login, which is blank, and \
             its factory cannot be on with no login"
                .to_owned(),
            Some(field::LOGINS),
        ));
    }
    (factory.follows.on && !sent.on && missing.repo).then(|| {
        Refusal::of(
            "the edit was not made: the project follows the default that turns its factory on, \
             and its repo is not an HTTPS GitHub URL"
                .to_owned(),
            Some(field::ON),
        )
    })
}

fn new_login_is_director<'a>(
    held: &SharedSettings,
    project: &ProjectId,
    factory: &'a ProjectFactory,
) -> Option<&'a str> {
    let is_director = |login: &&String| login.eq_ignore_ascii_case(&factory.director);
    let login = factory.logins.iter().find(is_director)?;
    let clash_held = held.project_factory.get(project).is_some_and(|held| {
        is_director(&&held.director) && held.logins.iter().any(|login| is_director(&login))
    });
    (!clash_held).then_some(login)
}

fn kept_clash(login: &str, keeps: &KeptFactory, speaks: Option<u16>) -> Refusal {
    let kept = match speaks.filter(|speaks| *speaks < DIRECTOR_SETTINGS_SINCE) {
        Some(speaks) => format!(
            "the project's Director login, as the machine that sent the edit speaks protocol \
             {speaks} and a Director login needs protocol {DIRECTOR_SETTINGS_SINCE}"
        ),
        None if keeps.director => "the project's Director login".to_owned(),
        None if keeps.logins => "the project's factory logins".to_owned(),
        None => "the default login the project follows".to_owned(),
    };
    let refusal = DirectorRefusal::FactoryLogin(login.to_owned());
    Refusal::of(
        format!("keeps {kept}, so the edit was not made: {refusal}"),
        Some(field::DIRECTOR),
    )
}

pub(super) fn passed_on_refusal_of(
    edit: &Edit,
    acting: MachineId,
    speaks: u16,
    held: Held,
) -> String {
    let setting = edit.key();
    if let Some(codex) = held.codex
        && let Some(runs) = codex.lacking(speaks)
    {
        return cannot_run(runs, &codex.settings.machine_name(acting));
    }
    if held_back_for_pool(edit, speaks, held) {
        return format!(
            "cannot pass the pool setting on to {acting}, the acting coordinator, which speaks \
             protocol {speaks}: the pool setting needs protocol {POOL_SINCE}"
        );
    }
    if speaks < DIRECTOR_SETTINGS_SINCE && held_back_for_director(edit, speaks, held) {
        return format!(
            "cannot pass a project's Director login on to {acting}, the acting coordinator, \
             which speaks protocol {speaks}: the Director login needs protocol {DIRECTOR_SETTINGS_SINCE}"
        );
    }
    if held_back_for_machines(edit, speaks, held) {
        return format!(
            "cannot pass a project's allowed machines on to {acting}, the acting coordinator, \
             which speaks protocol {speaks}: the allowed machines need protocol \
             {ALLOWED_MACHINES_SINCE}"
        );
    }
    if held_back_for_model(edit, speaks, held) {
        return format!(
            "cannot pass a project's model and effort on to {acting}, the acting coordinator, \
             which speaks protocol {speaks}: a project's model and effort need protocol \
             {PROJECT_MODEL_SINCE}"
        );
    }
    if held_back_for_builder(edit, speaks, held) {
        return format!(
            "cannot pass a project's build workflow on to {acting}, the acting coordinator, \
             which speaks protocol {speaks}: a project's build workflow needs protocol \
             {BUILDER_SINCE}"
        );
    }
    if held_back_for_council_gate(edit, speaks, held) {
        return match edit {
            Edit::SetProjectFactory { .. } => format!(
                "cannot pass a project's review gate on to {acting}, the acting coordinator, \
                 which speaks protocol {speaks}: a project's review gate needs protocol \
                 {COUNCIL_GATE_SINCE}"
            ),
            _ => format!(
                "cannot pass the council's gate, a seat on an added lens or an account on to \
                 {acting}, the acting coordinator, which speaks protocol {speaks}: they need \
                 protocol {COUNCIL_GATE_SINCE}"
            ),
        };
    }
    if held_back_for_council_members(edit, speaks, held) {
        return match edit {
            Edit::SetProjectFactory { .. } => format!(
                "cannot pass a project's review gate on to {acting}, the acting coordinator, \
                 which speaks protocol {speaks}: a project's review gate needs protocol \
                 {COUNCIL_MEMBERS_SINCE}"
            ),
            _ => format!(
                "cannot pass the council's members, added lenses and gate on to {acting}, the \
                 acting coordinator, which speaks protocol {speaks}: they need protocol \
                 {COUNCIL_MEMBERS_SINCE}"
            ),
        };
    }
    if held_back_for_defaults(edit, speaks, held) {
        return format!(
            "cannot pass the project defaults on to {acting}, the acting coordinator, which \
             speaks protocol {speaks}: the project defaults need protocol \
             {PROJECT_DEFAULTS_SINCE}"
        );
    }
    if held_back_for_merge_queue(edit, speaks, held) {
        return format!(
            "cannot pass a project's merge queue settings on to {acting}, the acting coordinator, \
             which speaks protocol {speaks}: the merge queue settings need protocol \
             {QUEUE_RECORD_SINCE}"
        );
    }
    if held_back_for_tracker(edit, speaks, held) {
        return format!(
            "cannot pass a project's tracker on to {acting}, the acting coordinator, which speaks \
             protocol {speaks}: a project's tracker needs protocol {TRACKERS_SINCE}"
        );
    }
    if held_back_for_responses(edit, speaks, held) {
        return format!(
            "cannot pass a project's Director responses on to {acting}, the acting coordinator, \
             which speaks protocol {speaks}: a project's Director responses need protocol \
             {DIRECTOR_RESPONSES_SINCE}"
        );
    }
    if held_back_for_schedule_change(edit, speaks) {
        return format!(
            "cannot pass a schedule change on to {acting}, the acting coordinator, which speaks \
             protocol {speaks}: a schedule change needs protocol {SCHEDULE_CHANGES_SINCE}"
        );
    }
    if held_back_for_schedule_effort(edit, speaks, held) {
        return format!(
            "cannot pass a schedule's effort on to {acting}, the acting coordinator, which speaks \
             protocol {speaks}: a schedule's effort needs protocol {SCHEDULE_EFFORT_SINCE}"
        );
    }
    if held_back_for_schedule_limit(edit, speaks) {
        return format!(
            "cannot pass a schedule's time limit on to {acting}, the acting coordinator, which \
             speaks protocol {speaks}: a schedule's time limit needs protocol {AWAY_SINCE}"
        );
    }
    if held_back_for_project_login(edit, speaks, held) {
        return format!(
            "cannot pass a project's GitHub login on to {acting}, the acting coordinator, which \
             speaks protocol {speaks}: a project's GitHub login needs protocol \
             {PROJECT_LOGIN_SINCE}"
        );
    }
    if held_back_for_relay(edit, speaks) {
        return format!(
            "cannot pass relay on to {acting}, the acting coordinator, which speaks protocol \
             {speaks}: relay needs protocol {RELAY_TURNS_SINCE}"
        );
    }
    passed_on_refusal(setting.setting(), acting, speaks)
}

fn schedule_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let breaks = |why: &str| Some(Verdict::Breaks(Refusal::of(why, None)));
    let holds = |schedule: Schedule| Some(Verdict::Holds(Edit::CreateSchedule { schedule }));
    let limit_breaks = |minutes: Option<u32>| {
        minutes.is_some_and(|minutes| !Schedule::LIMIT_MINUTES.contains(&minutes))
    };
    match edit {
        Edit::CreateSchedule { schedule } => {
            if held.project(schedule.project).is_none() {
                return breaks("cannot create a schedule for a project this copy does not hold");
            }
            if held.schedules.contains_key(&schedule.id)
                || held
                    .stamps
                    .contains_key(&StampKey::Setting(SettingKey::Schedule(schedule.id)))
            {
                return breaks("holds a schedule with that id, or held one that was removed");
            }
            let name = fold(&schedule.name);
            if held
                .schedules
                .values()
                .any(|other| other.project == schedule.project && fold(&other.name) == name)
            {
                return breaks("holds another schedule of that project with that name");
            }
            if limit_breaks(schedule.limit_minutes) {
                return breaks(Schedule::LIMIT_OUT_OF_RANGE);
            }
            holds(Schedule {
                armed: EpochMs(facts.now),
                fired: None,
                paused: false,
                ..schedule.clone()
            })
        }
        Edit::PauseSchedule { id, paused } => {
            let Some(held) = held.schedules.get(id) else {
                return breaks("holds no schedule with that id");
            };
            let armed = if held.paused && !paused {
                EpochMs(facts.now)
            } else {
                held.armed
            };
            holds(Schedule {
                paused: *paused,
                armed,
                ..held.clone()
            })
        }
        Edit::ScheduleFired { id, slot } => {
            let Some(schedule) = held.schedules.get(id) else {
                return breaks("holds no schedule with that id");
            };
            if schedule.paused {
                return breaks("holds that schedule paused");
            }
            if held.project(schedule.project).is_none() {
                return breaks("holds no project for that schedule");
            }
            if schedule.fired.is_some_and(|fired| fired >= *slot) {
                return breaks("holds that slot, or a later one, as fired");
            }
            if *slot <= schedule.armed {
                return breaks("that slot is not after the schedule was armed");
            }
            holds(Schedule {
                fired: Some(*slot),
                ..schedule.clone()
            })
        }
        Edit::RemoveSchedule { id } => Some(if held.schedules.contains_key(id) {
            Verdict::Holds(edit.clone())
        } else {
            Verdict::Breaks(Refusal::of("holds no schedule with that id", None))
        }),
        Edit::ChangeSchedule {
            id,
            model,
            prompt,
            when,
            effort,
            limit_minutes,
            on_limit,
        } => {
            let Some(held) = held.schedules.get(id) else {
                return breaks("holds no schedule with that id");
            };
            if limit_breaks(*limit_minutes) {
                return breaks(Schedule::LIMIT_OUT_OF_RANGE);
            }
            let armed = if *when == held.when {
                held.armed
            } else {
                EpochMs(facts.now)
            };
            holds(Schedule {
                model: model.clone(),
                prompt: prompt.clone(),
                when: *when,
                armed,
                effort: match effort.as_deref() {
                    None => held.effort.clone(),
                    Some("") => None,
                    Some(asked) => Some(asked.to_owned()),
                },
                limit_minutes: limit_minutes.or(held.limit_minutes),
                on_limit: on_limit.or(held.on_limit),
                ..held.clone()
            })
        }
        _ => None,
    }
}

fn skill_verdict(held: &SharedSettings, edit: &Edit) -> Option<Verdict> {
    let breaks = |why: &str| Some(Verdict::Breaks(Refusal::of(why, None)));
    match edit {
        Edit::PutSkill { .. } => breaks("skills come from each machine's hub"),
        Edit::RemoveSkill { id } => {
            if held.skills.contains_key(id) {
                Some(Verdict::Holds(edit.clone()))
            } else {
                breaks("holds no skill with that id")
            }
        }
        _ => None,
    }
}

fn director_verdict(held: &SharedSettings, edit: &Edit) -> Option<Verdict> {
    let Edit::SetDirector { settings, fields } = edit else {
        return None;
    };
    (!fields.is_empty()).then(|| {
        Verdict::Holds(Edit::SetDirector {
            settings: settings.onto(&held.director, fields),
            fields: Vec::new(),
        })
    })
}

pub(crate) const ANTIGRAVITY_HAS_NO_ACCOUNTS: &str =
    "Antigravity uses the Google account signed in on each machine.";

pub(crate) const ANTIGRAVITY_ACCOUNT_IS_ONE_MACHINES: &str =
    "An added Antigravity account belongs to one machine.";

pub(crate) const GROK_ACCOUNT_IS_ONE_MACHINES: &str = "A Grok account belongs to one machine.";

fn account_verdict(held: &SharedSettings, edit: &Edit) -> Option<Verdict> {
    if !edit.key().setting().is_account() {
        return None;
    }
    let breaks = |why: &str| Some(Verdict::Breaks(Refusal::of(why, Some("account"))));
    let provider = match edit {
        Edit::SetAccountOrder { provider, .. }
        | Edit::AppendAccount { provider, .. }
        | Edit::SetDisabledAccounts { provider, .. }
        | Edit::DisableAccount { provider, .. }
        | Edit::SetRemovedAccounts { provider, .. }
        | Edit::RemoveAccount { provider, .. } => *provider,
        Edit::SetAccountDefaults { defaults } => {
            defaults.known_provider().unwrap_or(Provider::Unknown)
        }
        _ => return None,
    };
    if provider == Provider::Antigravity {
        let why = match edit {
            Edit::SetAccountOrder { .. }
            | Edit::AppendAccount { .. }
            | Edit::SetDisabledAccounts { .. }
            | Edit::DisableAccount { .. } => ANTIGRAVITY_ACCOUNT_IS_ONE_MACHINES,
            _ => ANTIGRAVITY_HAS_NO_ACCOUNTS,
        };
        return Some(Verdict::Breaks(Refusal::in_full(why)));
    }
    if provider == Provider::Grok {
        return Some(Verdict::Breaks(Refusal::in_full(
            GROK_ACCOUNT_IS_ONE_MACHINES,
        )));
    }
    if provider == Provider::Unknown {
        return breaks("names a provider this build does not know");
    }
    let accounts = held.accounts.providers.get(&provider);
    let changed = |held: Option<&BTreeSet<IdentityKey>>, identity: &IdentityKey, on: bool| {
        let mut set = held.cloned().unwrap_or_default();
        if on {
            set.insert(identity.clone());
        } else {
            set.remove(identity);
        }
        set
    };
    match edit {
        Edit::SetAccountOrder { order, .. } => {
            let distinct: BTreeSet<&IdentityKey> = order.iter().collect();
            if distinct.len() != order.len() {
                return breaks("the order lists an account more than once");
            }
            Some(Verdict::Holds(edit.clone()))
        }
        Edit::AppendAccount { identity, .. } => {
            let mut order = accounts.map(|held| held.order.clone()).unwrap_or_default();
            if !order.contains(identity) {
                order.push(identity.clone());
            }
            Some(Verdict::Holds(Edit::SetAccountOrder { provider, order }))
        }
        Edit::DisableAccount {
            identity, disabled, ..
        } => Some(Verdict::Holds(Edit::SetDisabledAccounts {
            provider,
            disabled: changed(accounts.map(|held| &held.disabled), identity, *disabled),
        })),
        Edit::RemoveAccount {
            identity,
            removed,
            re_add,
            ..
        } => {
            let held_removed = accounts.map(|held| &held.removed);
            let re_added_since = *removed
                && re_add.is_some()
                && accounts
                    .and_then(|held| held.returned.get(identity))
                    .is_some_and(|returned| {
                        returned.re_add != *re_add && known(held, provider, returned)
                    });
            if re_added_since {
                return Some(Verdict::Holds(Edit::SetRemovedAccounts {
                    provider,
                    removed: held_removed.cloned().unwrap_or_default(),
                }));
            }
            let in_removed = held_removed.is_some_and(|set| set.contains(identity));
            let removed_after = changed(held_removed, identity, *removed);
            let held_disabled = accounts.map(|held| &held.disabled);
            let disabled = (held_disabled.is_some_and(|set| set.contains(identity))
                && (*removed || in_removed))
                .then(|| changed(held_disabled, identity, false));
            let returned = (!*removed).then(|| (identity.clone(), *re_add));
            if disabled.is_none() && returned.is_none() {
                return Some(Verdict::Holds(Edit::SetRemovedAccounts {
                    provider,
                    removed: removed_after,
                }));
            }
            Some(Verdict::Removes {
                provider,
                removed: removed_after,
                disabled,
                returned,
            })
        }
        Edit::SetAccountDefaults { defaults } => {
            if defaults.model.trim().is_empty() || defaults.effort.trim().is_empty() {
                return breaks("the defaults name no model or no effort");
            }
            Some(Verdict::Holds(edit.clone()))
        }
        _ => Some(Verdict::Holds(edit.clone())),
    }
}

pub(super) const LESSON_ROLLOUT: &str = "cannot add a lesson while";

fn lesson_verdict(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Option<Verdict> {
    let breaks = |why: &str| Some(Verdict::Breaks(Refusal::of(why, Some("lesson"))));
    match edit {
        Edit::AddLesson { lesson } => {
            if held.lessons.contains_key(&lesson.id)
                || held
                    .stamps
                    .contains_key(&StampKey::Setting(SettingKey::Lesson(lesson.id)))
            {
                return breaks("holds a lesson with that id, or held one that was removed");
            }
            if !skill_name_ok(&lesson.skill) {
                return breaks(
                    "the skill name is not 1 to 64 lowercase letters, digits and hyphens",
                );
            }
            let text = lesson.text.trim();
            if text.is_empty() || text.len() > LESSON_MAX_BYTES {
                return breaks(&format!("the lesson is not 1 to {LESSON_MAX_BYTES} bytes"));
            }
            let held_for_skill = held
                .lessons
                .values()
                .filter(|other| other.skill == lesson.skill)
                .count();
            if held_for_skill >= LESSONS_PER_SKILL {
                return breaks(&format!(
                    "the skill already holds {LESSONS_PER_SKILL} lessons"
                ));
            }
            if let Some((machine, speaks)) = held.behind(facts.me, &facts.protocols, LESSONS_SINCE)
            {
                return breaks(&match speaks {
                    Some(speaks) => format!(
                        "{LESSON_ROLLOUT} machine {machine} speaks protocol {speaks}, below \
                         {LESSONS_SINCE}"
                    ),
                    None => {
                        format!("{LESSON_ROLLOUT} the protocol of machine {machine} is not known")
                    }
                });
            }
            Some(Verdict::Holds(Edit::AddLesson {
                lesson: Lesson {
                    text: text.to_owned(),
                    exported: false,
                    ..lesson.clone()
                },
            }))
        }
        Edit::ExportLesson { .. } => Some(Verdict::Breaks(Refusal::of(
            "lessons are written by the machine with the lessons switch on",
            Some("lesson"),
        ))),
        Edit::RemoveLesson { id } => Some(if held.lessons.contains_key(id) {
            Verdict::Holds(edit.clone())
        } else {
            Verdict::Breaks(Refusal::of("holds no lesson with that id", Some("lesson")))
        }),
        _ => None,
    }
}

fn learning_verdict(held: &SharedSettings, edit: &Edit) -> Option<Verdict> {
    let (project, number, text) = match edit {
        Edit::AddLearning { project, text } => (project, None, Some(text)),
        Edit::SetLearning {
            project,
            number,
            text,
        } => (project, Some(*number), Some(text)),
        Edit::RemoveLearning { project, number } => (project, Some(*number), None),
        _ => return None,
    };
    let breaks =
        |why: &str, field: &'static str| Some(Verdict::Breaks(Refusal::of(why, Some(field))));
    let has_learnings = held
        .learnings
        .get(project)
        .is_some_and(|learnings| !learnings.is_empty());
    if held.project(*project).is_none() && (text.is_some() || !has_learnings) {
        return breaks(
            "holds no project with that id to add a learning to",
            "project",
        );
    }
    if let Some(number) = number
        && !held
            .learnings
            .get(project)
            .is_some_and(|learnings| learnings.contains_key(&number))
    {
        return breaks("holds no learning with that number", "number");
    }
    let Some(text) = text else {
        return Some(Verdict::Holds(edit.clone()));
    };
    let text = match learning_text(text) {
        Ok(text) => text,
        Err(rule) => return breaks(rule, "text"),
    };
    let number = match number {
        Some(number) => number,
        None => next_learning(held, *project),
    };
    Some(Verdict::Holds(Edit::SetLearning {
        project: *project,
        number,
        text: text.to_owned(),
    }))
}

fn next_learning(held: &SharedSettings, project: ProjectId) -> u64 {
    let stamped = held.stamps.keys().filter_map(|key| match key {
        StampKey::Setting(SettingKey::Learning(of, n)) if *of == project => Some(*n),
        _ => None,
    });
    let kept = held
        .learnings
        .get(&project)
        .into_iter()
        .flat_map(|learnings| learnings.keys().copied());
    stamped
        .chain(kept)
        .max()
        .map_or(1, |top| top.saturating_add(1))
}

fn host_refusal(
    store: &Store,
    held: &SharedSettings,
    edit: &Edit,
) -> Result<Option<Refusal>, StoreError> {
    if let Edit::SetProjectFactory {
        project, factory, ..
    } = edit
    {
        return factory_refusal(store, held, *project, factory);
    }
    let why = match edit {
        Edit::SetProject { project } if project_removed(held, project.id) => {
            Some("holds that project removed".to_owned())
        }
        Edit::SetProject { project } if held.project(project.id).is_none() => held
            .project_named(&project.name)
            .map(|_| "holds another project with that name".to_owned()),
        Edit::SetProject { project } if renamed_onto_another(held, project) => {
            Some("holds another project with that name".to_owned())
        }
        Edit::SetProject { project } => {
            let prev = held.project(project.id);
            match prev.filter(|prev| repo_key(&prev.repo) != repo_key(&project.repo)) {
                Some(_) => keeps_repo(store, held, project.id)?,
                None => None,
            }
        }
        Edit::RemoveProject { id } => {
            if !holding(store, *id)?.is_empty() {
                Some("holds a live workspace made from that project".to_owned())
            } else if let Some(host) = held.project_host.get(id).filter(|host| host.on) {
                Some(format!(
                    "cannot remove a project while its {} switch is on",
                    host.kind()
                ))
            } else if left_on_host(store, held, *id)? {
                Some(still_to_remove(
                    "remove a project",
                    held.project_host.get(id),
                ))
            } else if project_host_run_not_ended(store, held, *id)? {
                Some(format!(
                    "cannot remove a project while it has a {} run that has not ended",
                    HostKind::Vims
                ))
            } else {
                None
            }
        }
        Edit::SetMachine { machine, .. } if held.is_removed(machine.id) => {
            Some("holds that machine removed from the machine list".to_owned())
        }
        _ => None,
    };
    Ok(why.map(|why| Refusal::of(why, None)))
}

fn renamed_onto_another(held: &SharedSettings, project: &Project) -> bool {
    let renamed = held
        .project(project.id)
        .is_some_and(|p| p.name.trim().to_lowercase() != project.name.trim().to_lowercase());
    renamed && held.project_named(&project.name).is_some()
}

fn project_removed(held: &SharedSettings, id: ProjectId) -> bool {
    held.stamps
        .contains_key(&StampKey::Setting(SettingKey::Project(id)))
        && held.project(id).is_none()
}

fn factory_refusal(
    store: &Store,
    held: &SharedSettings,
    project: ProjectId,
    factory: &ProjectFactory,
) -> Result<Option<Refusal>, StoreError> {
    let stored = held.project_factory.get(&project);
    let host = held.project_host.get(&project);
    let host_on = host.is_some_and(|host| host.on);
    if host_on && factory.on {
        let same = stored.is_some_and(|stored| {
            stored.on
                && stored.logins.len() == factory.logins.len()
                && stored
                    .logins
                    .iter()
                    .zip(&factory.logins)
                    .all(|(a, b)| a.trim().eq_ignore_ascii_case(b.trim()))
        });
        if !same && !rules::vims_login_alone(&factory.logins, held) {
            return Ok(Some(Refusal::of(
                rules::LOGINS_CHANGED,
                Some(field::LOGINS),
            )));
        }
    }
    if stored.is_some_and(|stored| stored.on) && !factory.on && !host_on {
        if project_host_run_not_ended(store, held, project)? {
            return Ok(Some(Refusal::of(
                format!(
                    "cannot turn the factory off while the project has a {} run that has not ended",
                    HostKind::Vims
                ),
                Some(field::ON),
            )));
        }
        if left_on_host(store, held, project)? {
            return Ok(Some(Refusal::of(
                still_to_remove("turn the factory off", host),
                Some(field::ON),
            )));
        }
    }
    Ok(None)
}

fn project_host_run_not_ended(
    store: &Store,
    held: &SharedSettings,
    project: ProjectId,
) -> Result<bool, StoreError> {
    let repo = held.project(project).and_then(|p| github_repo(&p.repo));
    match repo {
        Some(repo) => host_run_not_ended(store, &repo, HostKind::Vims),
        None => Ok(false),
    }
}

fn still_to_remove(action: &str, host: Option<&ProjectHost>) -> String {
    let from = host.map_or_else(|| "its host".to_owned(), |host| host.kind().to_string());
    format!("cannot {action} while a workspace of the project is still to be removed from {from}")
}

fn repo_key(url: &str) -> String {
    github_repo(url).map_or_else(
        || url.trim().to_ascii_lowercase(),
        |repo| repo.to_ascii_lowercase(),
    )
}

fn keeps_repo(
    store: &Store,
    held: &SharedSettings,
    project: ProjectId,
) -> Result<Option<String>, StoreError> {
    let host = held.project_host.get(&project);
    if let Some(host) = host.filter(|host| host.on) {
        return Ok(Some(format!(
            "cannot change a project's repo while its {} switch is on",
            host.kind()
        )));
    }
    Ok(left_on_host(store, held, project)?
        .then(|| still_to_remove("change a project's repo", host)))
}

fn run_not_ended(store: &Store, url: &str) -> Result<bool, StoreError> {
    let Some(repo) = github_repo(url) else {
        return Ok(false);
    };
    for run in store.runs_of(&repo)? {
        if !store.run_has_event(&run, FINISHED)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn host_run_not_ended(store: &Store, repo: &str, kind: HostKind) -> Result<bool, StoreError> {
    let hosts = crate::factory::pass::run_hosts(store, repo)?;
    if hosts.values().any(|host| *host == Some(kind)) {
        return Ok(true);
    }
    let records = store.host_runs(repo)?;
    Ok(hosts.keys().any(|run| {
        records
            .iter()
            .any(|record| &record.run == run && record.body.kind() == kind)
    }))
}

fn left_on_host(
    store: &Store,
    held: &SharedSettings,
    project: ProjectId,
) -> Result<bool, StoreError> {
    let repo = held.project(project).and_then(|p| github_repo(&p.repo));
    if let Some(repo) = repo {
        let held_one = store
            .host_runs(&repo)?
            .iter()
            .any(|host| !host.vims().workspaces.is_empty());
        if held_one {
            return Ok(true);
        }
    }
    let statuses = store.statuses(project)?;
    let newest = statuses
        .iter()
        .filter(|(_, status)| status.holds)
        .map(|(_, status)| status.generation)
        .max();
    Ok(newest.is_some_and(|newest| {
        statuses.iter().any(|(_, status)| {
            status.holds && status.generation == newest && !status.to_remove.is_empty()
        })
    }))
}

fn project_host(
    store: &Store,
    held: &SharedSettings,
    project: ProjectId,
    new: &ProjectHost,
    facts: &Facts,
) -> Result<Verdict, StoreError> {
    let breaks =
        |why: String, field: Option<&'static str>| Ok(Verdict::Breaks(Refusal::of(why, field)));
    let kind = new.kind();
    let Some(entry) = held.project(project) else {
        return breaks("holds no project for that host setting".to_owned(), None);
    };
    let HostOptions::Vims(options) = &new.options;
    let Some(repo) = github_repo(&entry.repo) else {
        return breaks(rules::NOT_ON_GITHUB.to_owned(), None);
    };
    let prev = held.project_host.get(&project);
    let was_on = prev.is_some_and(|prev| prev.on);
    let turning_on = new.on && !was_on;
    let fleet_login = rules::fleet_login(held).trim().to_owned();
    let written = if turning_on {
        fleet_login.clone()
    } else {
        prev.map(|prev| prev.login.clone()).unwrap_or_default()
    };
    let given = new.login.trim();
    let stored = prev.map_or("", |prev| prev.login.trim());
    let echoes = turning_on && !stored.is_empty() && given.eq_ignore_ascii_case(stored);
    if !given.is_empty() && !given.eq_ignore_ascii_case(&written) && !echoes {
        return breaks(rules::LOGIN_EDITED.to_owned(), Some(field::LOGIN));
    }
    if new.on && options.template().is_none() {
        return breaks(
            format!("cannot have {kind} on with a blank template"),
            Some(field::TEMPLATE),
        );
    }
    let factory_on = held.project_factory.get(&project).is_some_and(|f| f.on);
    let templates_differ = prev.is_some_and(|prev| {
        let HostOptions::Vims(before) = &prev.options;
        options.template() != before.template() || options.gate_template() != before.gate_template()
    });
    let changed = new.on && was_on && templates_differ;
    if let Some(prev) = prev.filter(|prev| prev.on)
        && !new.on
        && !factory_on
    {
        if run_not_ended(store, &entry.repo)? {
            return breaks(
                format!(
                    "cannot turn {kind} off or change its templates while the project has a run \
                     that has not ended"
                ),
                Some(field::ON),
            );
        }
        if left_on_host(store, held, project)? {
            return breaks(
                still_to_remove(
                    &format!("turn {kind} off or change its templates"),
                    Some(prev),
                ),
                Some(field::ON),
            );
        }
    }
    if let Some(prev) = prev.filter(|_| templates_differ) {
        let HostOptions::Vims(before) = &prev.options;
        let changes = if options.gate_template() != before.gate_template() {
            field::GATE_TEMPLATE
        } else {
            field::TEMPLATE
        };
        if host_run_not_ended(store, &repo, kind)? {
            return breaks(
                format!(
                    "cannot change {kind}'s templates while the project has a {kind} run that \
                     has not ended"
                ),
                Some(changes),
            );
        }
        if left_on_host(store, held, project)? {
            return breaks(
                still_to_remove("change its templates", Some(prev)),
                Some(changes),
            );
        }
    }
    let mut number = new.clone();
    number.login = written.clone();
    if !turning_on && !changed {
        return Ok(Verdict::Holds(Edit::SetProjectHost {
            project,
            host: number,
        }));
    }
    let dashed = |name: Option<&str>| name.is_some_and(|name| name.starts_with('-'));
    if dashed(options.template()) || dashed(options.gate_template()) {
        return breaks(
            rules::template_dash(rules::lead(turning_on)),
            Some(rules::dashed_field(options.gate_template())),
        );
    }
    if turning_on {
        if fleet_login.is_empty() {
            return breaks(rules::NO_FLEET_LOGIN.to_owned(), Some(field::LOGIN));
        }
        let logins = held
            .project_factory
            .get(&project)
            .map_or(&[][..], |factory| factory.logins.as_slice());
        if !rules::vims_login_alone(logins, held) {
            return breaks(rules::LOGINS_NOT_ALONE.to_owned(), Some(field::ON));
        }
        if let Some((machine, speaks)) = held.behind(facts.me, &facts.protocols, OVERFLOW_SINCE) {
            return breaks(rules::overflow_behind(machine, speaks), Some(field::ON));
        }
        let holds_token = store
            .held(facts.me)?
            .is_some_and(|held| crate::secrets::lists_login(&held.logins, &fleet_login));
        if !holds_token {
            return breaks(rules::NO_TOKEN.to_owned(), Some(field::LOGIN));
        }
    }
    let ask = VimsAsk {
        repo,
        login: turning_on.then_some(written),
        template: options.template().unwrap_or_default().to_owned(),
        gate_template: options.gate_template().map(str::to_owned),
    };
    Ok(match &facts.vims {
        Some((asked, answer)) if *asked == ask => match answer {
            Ok(()) => Verdict::Holds(Edit::SetProjectHost {
                project,
                host: number,
            }),
            Err(refusal) => Verdict::Breaks(refusal.clone()),
        },
        _ => Verdict::Ask(ask),
    })
}

pub(super) fn template_of(
    settings: &SharedSettings,
    repo: &str,
    role: foundry_proto::factory::WorkspaceRole,
) -> Option<String> {
    let project = settings.projects.iter().find(|p| {
        crate::factory::github_repo(&p.repo).is_some_and(|named| named.eq_ignore_ascii_case(repo))
            || p.repo.eq_ignore_ascii_case(repo)
    })?;
    let ProjectHost {
        options: HostOptions::Vims(options),
        ..
    } = settings.project_host.get(&project.id)?;
    let gate = matches!(role, foundry_proto::factory::WorkspaceRole::Gate(_));
    let name = if gate {
        options.gate_template().or(options.template())
    } else {
        options.template()
    };
    name.map(str::to_owned)
}
