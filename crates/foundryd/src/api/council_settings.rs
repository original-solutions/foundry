use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::director_thread::{
    CouncilAbsent, CouncilVote, DirectorAct, DirectorActionState,
};
use foundry_proto::factory::{ANTIGRAVITY_SEATS_OPEN, AgentModel, IdentityKey, IssueKey, Provider};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::{
    CouncilGate, CouncilLens, CouncilSeat, CouncilSettings, Edit, KeptCouncil, LensSeat, SeatAgent,
    SettingKey, SharedSettings, Stamp, is_effort,
};
use serde::Serialize;
use serde_json::{Map, Value};

use super::director_thread::known;
use super::factory::{
    COPY_WAIT, codex_sent, copy_since, known_efforts, one_word, one_word_rule, settings_after_save,
};
use super::{ApiError, Body, on_store, unprocessable, unprocessable_field};
use crate::coordinator::Coordinator;
use crate::factory::council::ready::{
    can_run_now, cannot_advise, members_lack, seats_lack, wanted,
};
use crate::factory::director_thread::acts::{Results, project_of};
use crate::factory::worker::StoreView;
use crate::store::Store;

mod lenses;

const EXTRAS: [&str; 3] = ["members", "lenses", "gate"];

struct Held {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/council/settings", post(save))
        .route("/api/council/members", get(members))
        .route("/api/council/votes", get(votes))
        .route("/api/council/seats", get(seats))
        .with_state(Arc::new(Held { coordinator, store }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct CouncilSaved {
    settings: CouncilSettings,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct CouncilMembers {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    missing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    notice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    newest: Option<CouncilQuestion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    voted: Option<usize>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct CouncilQuestion {
    question: String,
    choices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    project_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    issue: Option<IssueKey>,
    votes: Vec<CouncilVote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    decided: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    ran: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<CouncilAbsent>>"))]
    missing: Vec<CouncilAbsent>,
    #[serde(flatten)]
    state: DirectorActionState,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct CouncilVotes {
    votes: Vec<PastVote>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct PastVote {
    at: String,
    question: String,
    votes: Vec<PastChoice>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct PastChoice {
    provider: Provider,
    model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    choice: Option<String>,
}

fn past_votes(results: &Results) -> Vec<PastVote> {
    let mut past: Vec<_> = results
        .records()
        .filter_map(|held| {
            let DirectorAct::Council {
                question, choices, ..
            } = &held.act
            else {
                return None;
            };
            let votes = &held.council.as_ref()?.votes;
            (!votes.is_empty()).then(|| PastVote {
                at: held.at.clone(),
                question: question.clone(),
                votes: votes
                    .iter()
                    .map(|vote| past_choice(vote, choices))
                    .collect(),
            })
        })
        .collect();
    past.reverse();
    past
}

fn votes_given(results: &Results) -> Option<usize> {
    let given = past_votes(results)
        .iter()
        .map(|asked| asked.votes.len())
        .sum();
    (given > 0).then_some(given)
}

fn past_choice(vote: &CouncilVote, choices: &[String]) -> PastChoice {
    let text = |choice: u32| {
        (choice as usize)
            .checked_sub(1)
            .and_then(|at| choices.get(at))
            .cloned()
            .unwrap_or_else(|| "a choice that was not offered".to_owned())
    };
    PastChoice {
        provider: vote.provider,
        model: vote.model.clone(),
        choice: vote.choice.map(text),
    }
}

fn newest_question(results: &Results, settings: &SharedSettings) -> Option<CouncilQuestion> {
    let asked = || {
        results
            .records()
            .filter(|held| matches!(held.act, DirectorAct::Council { .. }))
    };
    let newest = asked()
        .filter(|held| held.council.as_ref().is_some_and(|c| c.decided.is_some()))
        .last()
        .or_else(|| asked().last())?;
    let DirectorAct::Council {
        question,
        choices,
        issues,
        runs,
        ..
    } = &newest.act
    else {
        return None;
    };
    let about = match (issues.first(), runs.first()) {
        (Some(named), _) => Some((named.repo.as_str(), named.issue)),
        (None, Some(run)) => Some((run.repo(), run.issue())),
        (None, None) => None,
    };
    let project = about
        .and_then(|(repo, _)| project_of(settings, repo))
        .and_then(|id| settings.project(id));
    let council = newest.council.clone().unwrap_or_default();
    Some(CouncilQuestion {
        question: question.clone(),
        choices: choices.clone(),
        project_name: project.map(|project| project.name.clone()),
        issue: about.map(|(_, issue)| issue),
        votes: council.votes,
        decided: council.decided,
        ran: u32::try_from(council.members.len())
            .ok()
            .filter(|ran| *ran > 0),
        missing: council.missing,
        state: known(&newest.state),
    })
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct CouncilReviewSeats {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    missing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    notice: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) struct SeatsOpen {
    pub(super) antigravity: bool,
}

impl SeatsOpen {
    pub(super) const BUILT: Self = Self {
        antigravity: ANTIGRAVITY_SEATS_OPEN,
    };

    pub(super) fn shut(self, provider: Provider) -> Option<&'static str> {
        match provider {
            Provider::Antigravity if !self.antigravity => {
                Some("This build cannot run Antigravity seats yet.")
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Who {
    Seat,
    Member,
}

impl Who {
    fn noun(self) -> &'static str {
        match self {
            Self::Seat => "seat",
            Self::Member => "member",
        }
    }

    fn keys(self) -> &'static str {
        match self {
            Self::Seat => "model, effort, codex and agent",
            Self::Member => "model, effort, codex, agent and account",
        }
    }

    fn list(self) -> &'static str {
        match self {
            Self::Seat => "seats",
            Self::Member => "members",
        }
    }

    fn needs_both(self, a_model: &str) -> String {
        format!("Choose {a_model} and an effort for this {}.", self.noun())
    }

    fn needs_model(self, provider: Provider, a_model: &str) -> String {
        match (self, provider) {
            (Self::Seat, _) | (Self::Member, Provider::Antigravity) => {
                format!("Choose {a_model} for this {}.", self.noun())
            }
            (Self::Member, _) => self.needs_both(a_model),
        }
    }

    fn needs_effort(self, a_model: &str) -> String {
        match self {
            Self::Seat => "Choose an effort for this seat.".to_owned(),
            Self::Member => self.needs_both(a_model),
        }
    }
}

fn word(seat: &Map<String, Value>, key: &str) -> Result<Option<String>, ()> {
    match seat.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(()),
    }
}

fn read_seat(
    name: &str,
    sent: &Value,
    stored: &CouncilSeat,
    open: SeatsOpen,
) -> Result<CouncilSeat, ApiError> {
    read_entry(Who::Seat, name, sent, stored, open)
}

fn read_entry(
    who: Who,
    name: &str,
    sent: &Value,
    stored: &CouncilSeat,
    open: SeatsOpen,
) -> Result<CouncilSeat, ApiError> {
    let noun = who.noun();
    let Value::Object(seat) = sent else {
        return Err(unprocessable(format!(
            "a council {noun} is an object of model and effort; {name} sends {sent}"
        )));
    };
    if let Some(key) = seat
        .keys()
        .find(|key| !matches!(key.as_str(), "model" | "effort" | "codex" | "agent"))
    {
        return Err(unprocessable(format!(
            "a council {noun} takes {} only; {name} sends \"{key}\"",
            who.keys()
        )));
    }
    let model_field = format!("{name}_model");
    let model_refused = |message: String| unprocessable_field(message, &model_field);
    let model = word(seat, "model").map_err(|()| model_refused(one_word_rule("a model")))?;
    if let Some(model) = &model {
        one_word("a model", model).map_err(|e| match e {
            ApiError::Rejected(_, message) => model_refused(message),
            other => other,
        })?;
    }
    let effort_field = format!("{name}_effort");
    let effort =
        word(seat, "effort").map_err(|()| unprocessable_field(known_efforts(), &effort_field))?;
    if let Some(effort) = &effort
        && !is_effort(effort)
        && stored.effort.as_deref() != Some(effort.as_str())
    {
        return Err(unprocessable_field(known_efforts(), &effort_field));
    }
    let (agent, codex) = on_one_agent(who, name, seat, stored, open)?;
    Ok(CouncilSeat {
        model,
        effort,
        codex,
        agent,
        account: None,
    })
}

fn read_agent(
    who: Who,
    name: &str,
    sent: &Value,
    stored: Option<&SeatAgent>,
    open: SeatsOpen,
) -> Result<SeatAgent, ApiError> {
    let agent_field = format!("{name}_agent");
    let model_field = format!("{name}_agent_model");
    let effort_field = format!("{name}_agent_effort");
    let (provider, a_model) = match sent["provider"].as_str() {
        Some("codex") => (Provider::Codex, "a Codex model"),
        Some("grok") => (Provider::Grok, "a Grok model"),
        Some("antigravity") => (Provider::Antigravity, "an Antigravity model"),
        _ => {
            return Err(unprocessable_field(
                format!(
                    "A {}'s agent is one of codex, grok or antigravity.",
                    who.noun()
                ),
                &agent_field,
            ));
        }
    };
    let shut = || match open.shut(provider) {
        Some(why) => Err(unprocessable_field(why.to_owned(), &agent_field)),
        None => Ok(()),
    };
    if stored.is_none_or(|held| held.provider != provider) {
        shut()?;
    }
    let text = |key: &str| match &sent[key] {
        Value::Null => Ok(None),
        Value::String(text) if text.trim().is_empty() => Ok(None),
        Value::String(text) => Ok(Some(text.clone())),
        _ => Err(()),
    };
    let model_rule = || unprocessable_field(one_word_rule("a model"), &model_field);
    let model = text("model")
        .map_err(|()| model_rule())?
        .ok_or_else(|| unprocessable_field(who.needs_model(provider, a_model), &model_field))?;
    let effort =
        text("effort").map_err(|()| unprocessable_field(known_efforts(), &effort_field))?;
    let agent = SeatAgent {
        provider,
        model,
        effort,
    };
    if stored == Some(&agent) {
        return Ok(agent);
    }
    one_word("a model", &agent.model).map_err(|_| model_rule())?;
    match &agent.effort {
        Some(effort) if !is_effort(effort) => {
            return Err(unprocessable_field(known_efforts(), &effort_field));
        }
        None if provider != Provider::Antigravity => {
            return Err(unprocessable_field(
                who.needs_effort(a_model),
                &effort_field,
            ));
        }
        _ => {}
    }
    shut()?;
    Ok(agent)
}

fn on_one_agent(
    who: Who,
    name: &str,
    seat: &Map<String, Value>,
    stored: &CouncilSeat,
    open: SeatsOpen,
) -> Result<(Option<SeatAgent>, Option<AgentModel>), ApiError> {
    let sent_codex = seat.get("codex");
    let names_codex = sent_codex.is_some_and(|codex| !codex.is_null());
    if let Some(sent) = seat.get("agent").filter(|agent| !agent.is_null()) {
        if names_codex {
            return Err(unprocessable_field(
                format!(
                    "A {} runs on one agent. Send agent or codex, not both.",
                    who.noun()
                ),
                &format!("{name}_agent"),
            ));
        }
        let held = stored.codex.as_ref().map(|codex| SeatAgent {
            provider: Provider::Codex,
            model: codex.model.clone(),
            effort: Some(codex.effort.clone()),
        });
        let agent = read_agent(
            who,
            name,
            sent,
            stored.agent.as_ref().or(held.as_ref()),
            open,
        )?;
        return Ok(match (agent.provider, agent.effort) {
            (Provider::Codex, Some(effort)) => (
                None,
                Some(AgentModel {
                    model: agent.model,
                    effort,
                }),
            ),
            (_, effort) => (Some(SeatAgent { effort, ..agent }), None),
        });
    }
    let codex = codex_sent(
        sent_codex,
        stored.codex.as_ref(),
        &who.needs_both("a Codex model"),
        &format!("{name}_codex"),
    )?;
    let kept = !names_codex && !seat.contains_key("agent");
    Ok((stored.agent.clone().filter(|_| kept), codex))
}

fn take_account(
    name: &str,
    entry: &mut Map<String, Value>,
) -> Result<Option<IdentityKey>, ApiError> {
    match entry.remove("account") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(account)) if account.is_empty() => Ok(None),
        Some(account) => serde_json::from_value(account).map(Some).map_err(|_| {
            unprocessable_field(
                "an account is the text that names it, or blank for none".to_owned(),
                &format!("{name}_account"),
            )
        }),
    }
}

fn agent_of(seat: &CouncilSeat) -> Provider {
    seat.resolved_agent()
        .map_or(Provider::Claude, |(provider, ..)| provider)
}

fn on_account<'a>(
    account: Option<IdentityKey>,
    seat: CouncilSeat,
    stored: impl Iterator<Item = &'a CouncilSeat>,
) -> CouncilSeat {
    let account = account.filter(|account| {
        let mut agents = stored
            .filter(|held| held.account.as_ref() == Some(account))
            .map(agent_of)
            .peekable();
        agents.peek().is_none() || agents.any(|agent| agent == agent_of(&seat))
    });
    CouncilSeat { account, ..seat }
}

fn refuse_an_older_page<'a>(
    who: Who,
    mut stored: impl Iterator<Item = &'a CouncilSeat>,
    mut sent: impl Iterator<Item = &'a Value>,
) -> Result<(), ApiError> {
    let leaves_out = |entry: &Value| {
        entry
            .as_object()
            .is_some_and(|entry| !entry.contains_key("account"))
    };
    if stored.any(|held| held.account.is_some()) && sent.any(leaves_out) {
        let list = who.list();
        return Err(unprocessable_field(
            format!("These {list} changed in a newer version of this page. Reload it."),
            list,
        ));
    }
    Ok(())
}

fn read_listed(
    who: Who,
    name: &str,
    mut entry: Map<String, Value>,
    held: &mut Vec<&CouncilSeat>,
    open: SeatsOpen,
) -> Result<CouncilSeat, ApiError> {
    for whole in ["agent", "codex"] {
        entry.entry(whole).or_insert(Value::Null);
    }
    let entry = Value::Object(entry);
    read_entry(who, name, &entry, &CouncilSeat::default(), open).or_else(|refused| {
        let kept = held.iter().enumerate().find_map(|(at, held)| {
            let seat = read_entry(who, name, &entry, held, open).ok()?;
            Some((at, seat))
        });
        let (at, seat) = kept.ok_or(refused)?;
        held.remove(at);
        Ok(seat)
    })
}

fn read_lens(
    name: &str,
    sent: Option<&Value>,
    stored: &CouncilSettings,
) -> Result<CouncilLens, ApiError> {
    if let Some(added) = sent.and_then(|sent| lenses::held(stored, sent)) {
        return Ok(CouncilLens::Added(added.id));
    }
    CouncilLens::ALL
        .into_iter()
        .find(|lens| sent.and_then(Value::as_str) == Some(lens.as_str()))
        .ok_or_else(|| {
            unprocessable_field(
                "A seat's lens is one of correctness, shipping_risk or intent.".to_owned(),
                &format!("{name}_lens"),
            )
        })
}

fn read_list(
    sent: &Value,
    stored: &CouncilSettings,
    open: SeatsOpen,
) -> Result<CouncilSettings, ApiError> {
    let Value::Array(entries) = sent else {
        return Err(unprocessable_field(
            "seats is a list of council seats".to_owned(),
            "seats",
        ));
    };
    if entries.is_empty() {
        return Err(unprocessable_field(
            "The council needs at least one seat.".to_owned(),
            "seats",
        ));
    }
    let stored_seats = || stored.seats().iter().map(|held| &held.seat);
    refuse_an_older_page(Who::Seat, stored_seats(), entries.iter())?;
    let mut held: Vec<(CouncilLens, Vec<&CouncilSeat>)> = Vec::new();
    for entry in stored.seats() {
        match held.iter_mut().find(|(lens, _)| *lens == entry.lens) {
            Some((_, seats)) => seats.push(&entry.seat),
            None => held.push((entry.lens, vec![&entry.seat])),
        }
    }
    let mut seats = Vec::with_capacity(entries.len());
    for (at, entry) in entries.iter().enumerate() {
        let name = format!("seats_{at}");
        let Value::Object(entry) = entry else {
            return Err(unprocessable(format!(
                "a council seat is an object of lens, model and effort; {name} sends {entry}"
            )));
        };
        let mut entry = entry.clone();
        let lens = read_lens(&name, entry.remove("lens").as_ref(), stored)?;
        let account = take_account(&name, &mut entry)?;
        let mut none = Vec::new();
        let held = held
            .iter_mut()
            .find(|(held, _)| *held == lens)
            .map_or(&mut none, |(_, seats)| seats);
        let seat = read_listed(Who::Seat, &name, entry, held, open)?;
        let seat = on_account(account, seat, stored_seats());
        seats.push(LensSeat { lens, seat });
    }
    Ok(CouncilSettings::of(seats))
}

fn read_members(
    sent: &Value,
    stored: &CouncilSettings,
    open: SeatsOpen,
) -> Result<Vec<CouncilSeat>, ApiError> {
    let entries = match sent {
        Value::Null => return Ok(Vec::new()),
        Value::Array(entries) => entries,
        _ => {
            return Err(unprocessable_field(
                "members is a list of council members".to_owned(),
                "members",
            ));
        }
    };
    refuse_an_older_page(Who::Member, stored.members.iter(), entries.iter())?;
    let mut held: Vec<&CouncilSeat> = stored.members.iter().collect();
    let mut members = Vec::with_capacity(entries.len());
    for (at, entry) in entries.iter().enumerate() {
        let name = format!("members_{at}");
        let Value::Object(entry) = entry else {
            return Err(unprocessable(format!(
                "a council member is an object of model and effort; {name} sends {entry}"
            )));
        };
        let mut entry = entry.clone();
        let account = take_account(&name, &mut entry)?;
        let member = read_listed(Who::Member, &name, entry, &mut held, open)?;
        members.push(on_account(account, member, stored.members.iter()));
    }
    Ok(members)
}

fn read_gate(sent: &Value) -> Result<CouncilGate, ApiError> {
    let refused = match sent {
        Value::Null => return Ok(CouncilGate::Off),
        Value::String(gate) => match gate.as_str() {
            "" | "off" => return Ok(CouncilGate::Off),
            "advises" => return Ok(CouncilGate::Advises),
            "decides" => "The default cannot be Decides. Choose it on a project.",
            _ => "The council's gate is off, advises or decides.",
        },
        _ => "The council's gate is off, advises or decides.",
    };
    Err(unprocessable_field(refused.to_owned(), "gate"))
}

fn read_each_lens(
    sent: &Map<String, Value>,
    stored: &CouncilSettings,
    open: SeatsOpen,
) -> Result<CouncilSettings, ApiError> {
    for lens in CouncilLens::ALL {
        if !sent.contains_key(lens.as_str()) {
            return Err(unprocessable(format!(
                "the council settings are sent whole; this edit leaves out {}",
                lens.as_str()
            )));
        }
    }
    let stored_seats = || stored.seats().iter().map(|held| &held.seat);
    let entries = CouncilLens::ALL.iter().map(|lens| &sent[lens.as_str()]);
    refuse_an_older_page(Who::Seat, stored_seats(), entries)?;
    let none = CouncilSeat::default();
    let mut seats = Vec::new();
    for lens in CouncilLens::ALL {
        let name = lens.as_str();
        let mut entry = sent[name].clone();
        let account = match &mut entry {
            Value::Object(entry) => take_account(name, entry)?,
            _ => None,
        };
        let held = stored
            .seats()
            .iter()
            .find(|held| held.lens == lens)
            .map_or(&none, |held| &held.seat);
        let seat = read_seat(name, &entry, held, open)?;
        let seat = on_account(account, seat, stored_seats());
        seats.push(LensSeat { lens, seat });
    }
    Ok(CouncilSettings::of(seats))
}

fn left_out(sent: &Map<String, Value>) -> KeptCouncil {
    KeptCouncil {
        seats: !sent.is_empty() && sent.keys().all(|key| EXTRAS.contains(&key.as_str())),
        members: !sent.contains_key("members"),
        lenses: !sent.contains_key("lenses"),
        gate: !sent.contains_key("gate"),
    }
}

async fn as_stored(
    store: &Arc<Mutex<Store>>,
    stamp: Stamp,
    keeps: KeptCouncil,
    mut settings: CouncilSettings,
    within: Duration,
) -> CouncilSettings {
    if let Some(held) = copy_since(store, &[SettingKey::Council], stamp, within).await {
        return held.council;
    }
    if let Some(held) = settings_after_save(store).await {
        keeps.fill(&mut settings, &held.council);
    }
    settings
}

pub(super) async fn refuse_until_ready(
    store: &Arc<Mutex<Store>>,
    me: MachineId,
    council: &CouncilSettings,
    settings: &SharedSettings,
    field: &'static str,
) -> Result<(), ApiError> {
    let read = settings.clone();
    let view = on_store(store, move |store| {
        StoreView::read_ready(store, me, &read, BTreeSet::from([me]))
    })
    .await?;
    match cannot_advise(council, settings, &view) {
        Some(missing) => Err(unprocessable_field(missing, field)),
        None => Ok(()),
    }
}

async fn members(State(held): State<Arc<Held>>) -> Result<Json<CouncilMembers>, ApiError> {
    let (me, online) = (held.coordinator.me(), held.coordinator.online());
    let answer = on_store(&held.store, move |store| {
        let settings = store.settings()?;
        let view = StoreView::read_ready(store, me, &settings, online)?;
        let results = Results::of(store.director_actions()?);
        let members = &settings.council.members;
        let missing = members_lack(members, &settings, &view);
        let notice = match missing {
            None => can_run_now(&wanted(members), "members", &settings, &view),
            Some(_) => None,
        };
        Ok(CouncilMembers {
            missing,
            notice,
            newest: newest_question(&results, &settings),
            voted: votes_given(&results),
        })
    })
    .await?;
    Ok(Json(answer))
}

async fn votes(State(held): State<Arc<Held>>) -> Result<Json<CouncilVotes>, ApiError> {
    let votes = on_store(&held.store, |store| {
        Ok(past_votes(&Results::of(store.director_actions()?)))
    })
    .await?;
    Ok(Json(CouncilVotes { votes }))
}

async fn seats(State(held): State<Arc<Held>>) -> Result<Json<CouncilReviewSeats>, ApiError> {
    let (me, online) = (held.coordinator.me(), held.coordinator.online());
    let answer = on_store(&held.store, move |store| {
        let settings = store.settings()?;
        let view = StoreView::read_ready(store, me, &settings, online)?;
        let missing = seats_lack(&settings.council, &settings, &view);
        let notice = match missing {
            None => {
                let seats = settings.council.seats();
                let seats = wanted(seats.iter().map(|held| &held.seat));
                can_run_now(&seats, "seats", &settings, &view)
            }
            Some(_) => None,
        };
        Ok(CouncilReviewSeats { missing, notice })
    })
    .await?;
    Ok(Json(answer))
}

async fn save(
    State(held): State<Arc<Held>>,
    Body(sent): Body<Value>,
) -> Result<Response, ApiError> {
    let Value::Object(sent) = sent else {
        return Err(unprocessable(
            "the council settings are an object of seats".to_owned(),
        ));
    };
    let list = sent.get("seats");
    let is_lens = |key: &str| CouncilLens::ALL.iter().any(|lens| lens.as_str() == key);
    let is_extra = |key: &str| EXTRAS.contains(&key);
    if let Some(key) = sent.keys().find(|key| {
        !is_extra(key)
            && match list {
                Some(_) => *key != "seats",
                None => !is_lens(key),
            }
    }) {
        return Err(unprocessable(format!(
            "the council settings have no seat \"{key}\""
        )));
    }
    let whole = on_store(&held.store, |store| store.settings()).await?;
    let stored = &whole.council;
    let seats = match list {
        Some(list) => Some(read_list(list, stored, SeatsOpen::BUILT)?),
        None if left_out(&sent).seats => None,
        None => Some(read_each_lens(&sent, stored, SeatsOpen::BUILT)?),
    };
    let keeps = left_out(&sent);
    let mut settings = seats.unwrap_or_default();
    if let Some(members) = sent.get("members") {
        settings.members = read_members(members, stored, SeatsOpen::BUILT)?;
    }
    if let Some(sent) = sent.get("lenses") {
        settings.lenses = lenses::read(sent, stored)?;
    }
    if let Some(gate) = sent.get("gate") {
        settings.gate = read_gate(gate)?;
    }
    keeps.fill(&mut settings, stored);
    lenses::refuse_removing_a_used_one(&settings, stored)?;
    if settings.gate == CouncilGate::Advises && stored.gate != CouncilGate::Advises {
        refuse_until_ready(
            &held.store,
            held.coordinator.me(),
            &settings,
            &whole,
            "gate",
        )
        .await?;
    }
    match held
        .coordinator
        .edit(Edit::SetCouncil {
            settings: settings.clone(),
            keeps,
        })
        .await
    {
        Ok(stamp) => {
            let settings = as_stored(&held.store, stamp, keeps, settings, COPY_WAIT).await;
            Ok(Json(CouncilSaved { settings }).into_response())
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{AgentModel, Provider};
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::{
        CouncilSeat, CouncilSettings, Machine, SharedSettings, StampKey,
    };
    use futures::future::BoxFuture;
    use serde_json::Value;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        acting: Arc<Mutex<Store>>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines.push(Machine {
                id: me,
                name: "studio".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            });
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            Self::on(data, me, store.clone(), store).await
        }

        async fn behind_the_acting_copy(newer: CouncilSettings) -> Self {
            let Self {
                _data: data, store, ..
            } = Self::new().await;
            let mut held = store.lock().unwrap().settings().unwrap();
            let me = held.machines[0].id;
            held.seq += 1;
            held.council = newer;
            let stamp = Stamp {
                seq: held.seq,
                by: me,
            };
            let key = StampKey::Setting(SettingKey::Council);
            held.stamps.insert(key, stamp);
            let mut acting = Store::open(data.path().join("acting.db")).unwrap();
            acting.apply_settings(held).unwrap();
            Self::on(data, me, store, Arc::new(Mutex::new(acting))).await
        }

        async fn on(
            data: tempfile::TempDir,
            me: MachineId,
            store: Arc<Mutex<Store>>,
            acting: Arc<Mutex<Store>>,
        ) -> Self {
            let peers = Peers::new(me, acting.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, acting.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let app = router(coordinator, store.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                store,
                acting,
                addr,
                _server: server,
            }
        }

        fn hold(&self, council: CouncilSettings) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.council = council;
            store.apply_settings(held).unwrap();
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        async fn post(&self, body: &Value) -> (u16, Value) {
            self.ask("POST /api/council/settings", body.to_string())
                .await
        }

        async fn ask(&self, call: &str, body: String) -> (u16, Value) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "{call} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                .await
                .expect("the route answers in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
            )
        }

        async fn refused(&self, body: Value) -> (String, Value) {
            let before = self.settings();
            let (status, answer) = self.post(&body).await;
            assert_eq!(status, 422, "{body} answered {answer}");
            let after = self.settings();
            assert_eq!(after.seq, before.seq, "{body} was sent");
            assert_eq!(after.council, before.council, "{body} was saved");
            (
                answer["error"].as_str().unwrap_or_default().to_owned(),
                answer["field"].clone(),
            )
        }
    }

    const SHUT: SeatsOpen = SeatsOpen { antigravity: false };

    mod council_decisions;

    fn whole() -> Value {
        serde_json::json!({
            "correctness": {},
            "shipping_risk": {},
            "intent": {},
        })
    }

    mod council {
        use super::*;

        #[tokio::test]
        async fn a_whole_save_goes_through_the_coordinator_and_answers_the_value_as_saved() {
            let served = Served::new().await;
            let before = served.settings();
            assert!(before.council.is_default());

            let body = serde_json::json!({
                "correctness": { "model": "opus", "effort": "xhigh" },
                "shipping_risk": { "effort": "low" },
                "intent": {},
            });
            let (status, answer) = served.post(&body).await;

            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer,
                serde_json::json!({
                    "settings": {
                        "correctness": { "model": "opus", "effort": "xhigh" },
                        "shipping_risk": { "effort": "low" },
                    }
                })
            );
            let after = served.settings();
            assert_eq!(
                after.council,
                CouncilSettings::default()
                    .with(
                        foundry_proto::settings::CouncilLens::Correctness,
                        CouncilSeat {
                            agent: None,
                            codex: None,
                            model: Some("opus".into()),
                            effort: Some("xhigh".into()),
                            account: None,
                        }
                    )
                    .with(
                        foundry_proto::settings::CouncilLens::ShippingRisk,
                        CouncilSeat {
                            agent: None,
                            codex: None,
                            model: None,
                            effort: Some("low".into()),
                            account: None,
                        }
                    )
                    .with(
                        foundry_proto::settings::CouncilLens::Intent,
                        CouncilSeat::default()
                    )
            );
            assert!(after.seq > before.seq);
            assert!(after.stamps.keys().any(|key| key.setting().is_council()));
        }

        #[tokio::test]
        async fn a_save_of_three_empty_seats_puts_the_council_back_to_the_factory_s_values() {
            let served = Served::new().await;
            served.hold(CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::Intent,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("opus".into()),
                    effort: None,
                    account: None,
                },
            ));
            let (status, answer) = served.post(&whole()).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer, serde_json::json!({ "settings": {} }));
            assert!(served.settings().council.is_default());
        }

        #[tokio::test]
        async fn a_seat_left_out_is_422_and_names_the_lens() {
            let served = Served::new().await;
            for lens in ["correctness", "shipping_risk", "intent"] {
                let mut body = whole();
                body.as_object_mut().unwrap().remove(lens);
                let (error, _) = served.refused(body).await;
                assert_eq!(
                    error,
                    format!("the council settings are sent whole; this edit leaves out {lens}")
                );
            }
            let (error, _) = served.refused(serde_json::json!({})).await;
            assert_eq!(
                error,
                "the council settings are sent whole; this edit leaves out correctness"
            );
        }

        #[tokio::test]
        async fn a_seat_that_is_not_one_of_the_three_is_422_and_names_the_key() {
            let served = Served::new().await;
            let mut body = whole();
            body["fourth"] = serde_json::json!({});
            let (error, _) = served.refused(body).await;
            assert_eq!(error, "the council settings have no seat \"fourth\"");
        }

        fn on_codex() -> CouncilSeat {
            CouncilSeat {
                agent: None,
                codex: Some(AgentModel {
                    model: "gpt-5.5".into(),
                    effort: "high".into(),
                }),
                model: Some("opus".into()),
                effort: None,
                account: None,
            }
        }

        #[tokio::test]
        async fn a_save_with_no_codex_keeps_the_seats_stored_one_and_null_clears_it() {
            let served = Served::new().await;
            served.hold(
                CouncilSettings::default()
                    .with(foundry_proto::settings::CouncilLens::Intent, on_codex()),
            );
            let mut body = whole();
            body["intent"] = serde_json::json!({ "model": "sonnet" });
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                served.settings().council.seats()[2].seat,
                CouncilSeat {
                    model: Some("sonnet".into()),
                    ..on_codex()
                }
            );

            body["intent"] = serde_json::json!({ "model": "sonnet", "codex": null });
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                served.settings().council.seats()[2].seat,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("sonnet".into()),
                    effort: None,
                    account: None,
                }
            );
        }

        #[tokio::test]
        async fn a_save_that_sets_a_seats_codex_is_taken_and_stored() {
            let served = Served::new().await;
            let mut body = whole();
            body["intent"] = serde_json::json!({
                "model": "opus",
                "codex": { "model": "gpt-5.5", "effort": "high" },
            });
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer,
                serde_json::json!({ "settings": { "intent": body["intent"] } })
            );
            assert_eq!(
                served.settings().council,
                CouncilSettings::default().with(CouncilLens::Intent, on_codex())
            );
        }

        #[tokio::test]
        async fn a_save_of_a_seats_codex_with_no_model_or_no_effort_is_refused_and_stores_nothing()
        {
            let served = Served::new().await;
            for codex in [
                serde_json::json!({ "model": "gpt-5.5" }),
                serde_json::json!({ "effort": "high" }),
            ] {
                let mut body = whole();
                body["intent"] = serde_json::json!({ "codex": codex });
                let (error, field) = served.refused(body).await;
                assert_eq!(error, "Choose a Codex model and an effort for this seat.");
                assert_eq!(field, "intent_codex");
            }
        }

        #[test]
        fn a_seats_codex_needs_a_model_and_an_effort() {
            let stored = CouncilSeat::default();
            let read = |codex: Value| {
                let sent = serde_json::json!({ "effort": "low", "codex": codex });
                read_seat("intent", &sent, &stored, SHUT)
            };
            for codex in [
                serde_json::json!({}),
                serde_json::json!({ "model": "gpt-5.5" }),
                serde_json::json!({ "effort": "high" }),
                serde_json::json!({ "model": " ", "effort": "high" }),
                serde_json::json!({ "model": "gpt-5.5", "effort": "" }),
                serde_json::json!("gpt-5.5"),
            ] {
                match read(codex.clone()) {
                    Err(ApiError::Refused { message, field, .. }) => {
                        assert_eq!(message, "Choose a Codex model and an effort for this seat.");
                        assert_eq!(field.as_deref(), Some("intent_codex"));
                    }
                    _ => panic!("{codex} is not refused with its field"),
                }
            }
            let taken = read(serde_json::json!({ "model": "gpt-5.5", "effort": "high" }))
                .ok()
                .unwrap();
            assert_eq!(
                taken,
                CouncilSeat {
                    model: None,
                    effort: Some("low".into()),
                    ..on_codex()
                }
            );
        }

        #[tokio::test]
        async fn a_key_in_a_seat_other_than_model_and_effort_is_422_and_names_the_lens_and_key() {
            let served = Served::new().await;
            let mut body = whole();
            body["shipping_risk"] = serde_json::json!({ "model": "opus", "budget": 3 });
            let (error, _) = served.refused(body).await;
            assert_eq!(
                error,
                "a council seat takes model, effort, codex and agent only; shipping_risk sends \"budget\""
            );
        }

        #[tokio::test]
        async fn a_model_that_is_not_one_word_is_422_and_names_the_seat_s_model_field() {
            let served = Served::new().await;
            for lens in ["correctness", "shipping_risk", "intent"] {
                for bad in [
                    serde_json::json!(""),
                    serde_json::json!("-opus"),
                    serde_json::json!("two words"),
                    serde_json::json!(7),
                ] {
                    let mut body = whole();
                    body[lens] = serde_json::json!({ "model": bad });
                    let (error, field) = served.refused(body).await;
                    assert_eq!(error, "a model is one word that does not start with \"-\"");
                    assert_eq!(field, format!("{lens}_model"));
                }
            }
        }

        #[tokio::test]
        async fn an_effort_outside_the_known_ones_is_422_and_names_the_seat_s_effort_field() {
            let served = Served::new().await;
            for lens in ["correctness", "shipping_risk", "intent"] {
                let mut body = whole();
                body[lens] = serde_json::json!({ "effort": "extreme" });
                let (error, field) = served.refused(body).await;
                assert_eq!(error, "an effort is one of low, medium, high, xhigh or max");
                assert_eq!(field, format!("{lens}_effort"));
            }
        }

        #[tokio::test]
        async fn a_null_model_and_effort_save_as_unset() {
            let served = Served::new().await;
            served.hold(CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::Intent,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("opus".into()),
                    effort: Some("high".into()),
                    account: None,
                },
            ));
            let mut body = whole();
            body["intent"] = serde_json::json!({ "model": null, "effort": null });
            body["correctness"] = serde_json::json!({ "model": "sonnet", "effort": null });
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer,
                serde_json::json!({ "settings": { "correctness": { "model": "sonnet" } } })
            );
            assert_eq!(
                served.settings().council,
                CouncilSettings::default().with(
                    foundry_proto::settings::CouncilLens::Correctness,
                    CouncilSeat {
                        agent: None,
                        codex: None,
                        model: Some("sonnet".into()),
                        effort: None,
                        account: None,
                    }
                )
            );
        }

        #[tokio::test]
        async fn a_body_or_a_seat_that_is_not_an_object_is_422_with_no_field() {
            let served = Served::new().await;
            for body in [
                serde_json::json!([]),
                serde_json::json!("opus"),
                serde_json::json!(null),
            ] {
                let (error, field) = served.refused(body).await;
                assert_eq!(error, "the council settings are an object of seats");
                assert_eq!(field, Value::Null);
            }
            for lens in ["correctness", "shipping_risk", "intent"] {
                let mut body = whole();
                body[lens] = serde_json::json!("opus");
                let (error, field) = served.refused(body).await;
                assert_eq!(
                    error,
                    format!(
                        "a council seat is an object of model and effort; {lens} sends \"opus\""
                    )
                );
                assert_eq!(field, Value::Null);
            }
        }

        #[tokio::test]
        async fn an_effort_that_is_not_a_string_is_422_and_names_the_seat_s_effort_field() {
            let served = Served::new().await;
            for lens in ["correctness", "shipping_risk", "intent"] {
                for bad in [serde_json::json!(3), serde_json::json!(["high"])] {
                    let mut body = whole();
                    body[lens] = serde_json::json!({ "effort": bad });
                    let (error, field) = served.refused(body).await;
                    assert_eq!(error, "an effort is one of low, medium, high, xhigh or max");
                    assert_eq!(field, format!("{lens}_effort"));
                }
            }
        }

        #[tokio::test]
        async fn a_stored_legacy_effort_sent_back_unchanged_saves_and_a_change_to_one_does_not() {
            let served = Served::new().await;
            served.hold(CouncilSettings::default().with(
                foundry_proto::settings::CouncilLens::Intent,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: None,
                    effort: Some("ultra".into()),
                    account: None,
                },
            ));
            let mut body = whole();
            body["intent"] = serde_json::json!({ "effort": "ultra" });
            body["correctness"] = serde_json::json!({ "model": "opus" });
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                served.settings().council.seats()[2].seat.effort.as_deref(),
                Some("ultra")
            );
            assert_eq!(
                served.settings().council.seats()[0].seat.model.as_deref(),
                Some("opus")
            );

            body["intent"] = serde_json::json!({ "effort": "mega" });
            let (_, field) = served.refused(body).await;
            assert_eq!(field, "intent_effort");
        }
    }

    mod council_list {
        use foundry_proto::settings::{CouncilLens, LensSeat};

        use super::*;

        fn seat(lens: CouncilLens, seat: CouncilSeat) -> LensSeat {
            LensSeat { lens, seat }
        }

        fn grok() -> CouncilSeat {
            CouncilSeat {
                agent: Some(SeatAgent {
                    provider: Provider::Grok,
                    model: "grok-4.5".into(),
                    effort: Some("high".into()),
                }),
                ..CouncilSeat::default()
            }
        }

        #[tokio::test]
        async fn a_list_of_any_length_is_saved_whole_and_in_order() {
            let served = Served::new().await;
            let five = serde_json::json!([
                { "lens": "correctness", "model": "opus", "effort": "xhigh" },
                { "lens": "correctness" },
                { "lens": "shipping_risk", "effort": "low" },
                { "lens": "intent" },
                { "lens": "intent", "model": "sonnet" },
            ]);
            let twenty = std::iter::repeat_n(five.as_array().unwrap().clone(), 4)
                .flatten()
                .collect();
            for list in [five, Value::Array(twenty)] {
                let (status, answer) = served.post(&serde_json::json!({ "seats": list })).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["settings"]["seats"], list);
                assert_eq!(
                    serde_json::to_value(served.settings().council).unwrap()["seats"],
                    list
                );
            }
        }

        #[tokio::test]
        async fn an_empty_list_is_refused() {
            let served = Served::new().await;
            let (error, field) = served.refused(serde_json::json!({ "seats": [] })).await;
            assert_eq!(error, "The council needs at least one seat.");
            assert_eq!(field, "seats");
        }

        #[tokio::test]
        async fn a_list_beside_a_seat_per_lens_is_refused() {
            let served = Served::new().await;
            let mut body = whole();
            body["seats"] = serde_json::json!([{ "lens": "intent" }]);
            served.refused(body).await;
        }

        #[tokio::test]
        async fn a_refusal_names_the_entry_and_the_field_not_the_lens() {
            let served = Served::new().await;
            for (entry, field) in [
                (serde_json::json!({ "lens": "speed" }), "seats_1_lens"),
                (serde_json::json!({ "lens": "unknown" }), "seats_1_lens"),
                (serde_json::json!({}), "seats_1_lens"),
                (
                    serde_json::json!({ "lens": "correctness", "model": "two words" }),
                    "seats_1_model",
                ),
                (
                    serde_json::json!({ "lens": "correctness", "effort": "huge" }),
                    "seats_1_effort",
                ),
                (
                    serde_json::json!({ "lens": "correctness", "agent": { "provider": "gpt" } }),
                    "seats_1_agent",
                ),
            ] {
                let body = serde_json::json!({ "seats": [{ "lens": "correctness" }, entry] });
                let (error, named) = served.refused(body.clone()).await;
                assert_eq!(named, field, "{body}: {error}");
            }
        }

        #[tokio::test]
        async fn every_entry_of_a_lens_is_held_to_its_agents_flag() {
            let served = Served::new().await;
            let third_on = |agent: Value| {
                serde_json::json!({ "seats": [
                    { "lens": "intent" },
                    { "lens": "intent" },
                    { "lens": "intent", "agent": agent },
                ]})
            };
            let shut = third_on(
                serde_json::json!({ "provider": "antigravity", "model": "gemini-3.6-flash-high" }),
            );
            let (error, field) = served.refused(shut).await;
            assert_eq!(error, "This build cannot run Antigravity seats yet.");
            assert_eq!(field, "seats_2_agent");

            let open = third_on(
                serde_json::json!({ "provider": "grok", "model": "grok-4.5", "effort": "high" }),
            );
            let (status, answer) = served.post(&open).await;
            assert!(status < 300, "{status}: {answer}");
            assert_eq!(
                served.settings().council,
                CouncilSettings::of(vec![
                    seat(CouncilLens::Intent, CouncilSeat::default()),
                    seat(CouncilLens::Intent, CouncilSeat::default()),
                    seat(CouncilLens::Intent, grok()),
                ])
            );
        }

        #[test]
        fn a_stored_seat_on_a_shut_agent_is_kept_once_and_not_copied_to_a_second() {
            let antigravity = || CouncilSeat {
                agent: Some(SeatAgent {
                    provider: Provider::Antigravity,
                    model: "gemini-3.6-flash-high".into(),
                    effort: None,
                }),
                ..CouncilSeat::default()
            };
            let stored = CouncilSettings::of(vec![
                seat(CouncilLens::Correctness, CouncilSeat::default()),
                seat(CouncilLens::Correctness, antigravity()),
            ]);
            let on_antigravity = serde_json::json!({
                "lens": "correctness",
                "agent": { "provider": "antigravity", "model": "gemini-3.6-flash-high" },
            });
            let plain = serde_json::json!({ "lens": "correctness" });

            let moved = serde_json::json!([on_antigravity, plain]);
            let read = read_list(&moved, &stored, SHUT).ok().unwrap();
            assert_eq!(read.seats()[0].seat, antigravity());
            assert_eq!(read.seats()[1].seat, CouncilSeat::default());

            let copied = serde_json::json!([on_antigravity, on_antigravity]);
            match read_list(&copied, &stored, SHUT) {
                Err(ApiError::Refused { field, .. }) => {
                    assert_eq!(field.as_deref(), Some("seats_1_agent"));
                }
                _ => panic!("a second Antigravity seat was taken"),
            }
        }

        #[tokio::test]
        async fn a_seat_sent_with_no_agent_leaves_the_one_the_lens_held() {
            let served = Served::new().await;
            served.hold(CouncilSettings::default().with(CouncilLens::Intent, grok()));
            let body = serde_json::json!({ "seats": [
                { "lens": "correctness" },
                { "lens": "shipping_risk" },
                { "lens": "intent" },
            ]});
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert!(served.settings().council.is_default());
        }
    }

    mod seat_agent {
        use super::*;

        const OPEN: SeatsOpen = SeatsOpen { antigravity: true };

        fn on(provider: Provider, model: &str, effort: Option<&str>) -> CouncilSeat {
            CouncilSeat {
                agent: Some(SeatAgent {
                    provider,
                    model: model.into(),
                    effort: effort.map(Into::into),
                }),
                ..CouncilSeat::default()
            }
        }

        fn on_grok() -> CouncilSeat {
            on(Provider::Grok, "grok-4.5", Some("high"))
        }

        fn on_antigravity() -> CouncilSeat {
            on(Provider::Antigravity, "gemini-3.6-flash-high", None)
        }

        fn on_codex() -> CouncilSeat {
            CouncilSeat {
                codex: Some(AgentModel {
                    model: "gpt-5.5".into(),
                    effort: "high".into(),
                }),
                ..CouncilSeat::default()
            }
        }

        fn grok() -> Value {
            serde_json::json!({ "provider": "grok", "model": "grok-4.5", "effort": "high" })
        }

        fn antigravity() -> Value {
            serde_json::json!({ "provider": "antigravity", "model": "gemini-3.6-flash-high" })
        }

        fn codex() -> Value {
            serde_json::json!({ "provider": "codex", "model": "gpt-5.5", "effort": "high" })
        }

        fn read(sent: &Value, stored: &CouncilSeat, open: SeatsOpen) -> CouncilSeat {
            match read_seat("intent", sent, stored, open) {
                Ok(seat) => seat,
                Err(ApiError::Refused { message, .. } | ApiError::Rejected(_, message)) => {
                    panic!("{sent} is refused: {message}")
                }
                Err(_) => panic!("{sent} is refused"),
            }
        }

        fn refusal(sent: &Value, stored: &CouncilSeat, open: SeatsOpen) -> (String, String) {
            match read_seat("intent", sent, stored, open) {
                Err(ApiError::Refused { message, field, .. }) => {
                    (message, field.unwrap_or_default())
                }
                Err(_) => panic!("{sent} is refused without its field"),
                Ok(seat) => panic!("{sent} is taken as {seat:?}"),
            }
        }

        #[tokio::test]
        async fn a_save_that_puts_a_seat_on_a_shut_agent_is_refused_and_stores_nothing() {
            let served = Served::new().await;
            let mut body = whole();
            body["shipping_risk"] = serde_json::json!({ "agent": antigravity() });
            let (error, field) = served.refused(body).await;
            assert_eq!(error, "This build cannot run Antigravity seats yet.");
            assert_eq!(field, "shipping_risk_agent");
        }

        #[tokio::test]
        async fn a_save_puts_a_seat_on_grok() {
            let served = Served::new().await;
            let mut body = whole();
            body["shipping_risk"] = serde_json::json!({ "agent": grok() });
            let (status, answer) = served.post(&body).await;
            assert!(status < 300, "{status}: {answer}");
            assert_eq!(
                served.settings().council,
                CouncilSettings::default().with(
                    foundry_proto::settings::CouncilLens::ShippingRisk,
                    on_grok()
                )
            );
        }

        #[tokio::test]
        async fn a_save_that_puts_a_seat_on_codex_as_its_agent_is_taken_and_stored() {
            let served = Served::new().await;
            let mut body = whole();
            body["shipping_risk"] = serde_json::json!({ "agent": codex() });
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                served.settings().council,
                CouncilSettings::default().with(
                    CouncilLens::ShippingRisk,
                    CouncilSeat {
                        codex: Some(AgentModel {
                            model: "gpt-5.5".into(),
                            effort: "high".into(),
                        }),
                        ..CouncilSeat::default()
                    }
                )
            );
        }

        #[test]
        fn only_an_antigravity_seat_is_shut_by_the_flag() {
            let stored = CouncilSeat::default();
            for agent in [grok(), codex()] {
                read(&serde_json::json!({ "agent": agent }), &stored, SHUT);
            }
            let sent = serde_json::json!({ "agent": antigravity() });
            read(&sent, &stored, OPEN);
            let (message, field) = refusal(&sent, &stored, SHUT);
            assert!(
                message.starts_with("This build cannot run "),
                "{sent}: {message}"
            );
            assert_eq!(field, "intent_agent");
        }

        #[test]
        fn a_shut_agent_is_refused_as_shut_before_its_model_or_effort_is_asked_for() {
            let agent = serde_json::json!({ "provider": "antigravity", "model": "two words" });
            assert_eq!(
                refusal(
                    &serde_json::json!({ "agent": agent }),
                    &CouncilSeat::default(),
                    SHUT
                ),
                (
                    "This build cannot run Antigravity seats yet.".to_owned(),
                    "intent_agent".to_owned()
                )
            );
        }

        #[test]
        fn a_seat_already_on_a_shut_agent_keeps_it_unchanged_and_is_refused_any_change_to_it() {
            let (stored, agent) = (on_antigravity(), antigravity());
            assert_eq!(
                read(&serde_json::json!({ "agent": agent }), &stored, SHUT),
                stored
            );
            for (key, value) in [("model", "another-model"), ("effort", "low")] {
                let mut changed = agent.clone();
                changed[key] = value.into();
                assert_eq!(
                    refusal(&serde_json::json!({ "agent": changed }), &stored, SHUT),
                    (
                        "This build cannot run Antigravity seats yet.".to_owned(),
                        "intent_agent".to_owned()
                    ),
                    "{changed}"
                );
            }
        }

        #[test]
        fn a_grok_seat_is_taken_with_its_effort_and_an_antigravity_seat_without_one() {
            let stored = CouncilSeat::default();
            assert_eq!(
                read(&serde_json::json!({ "agent": grok() }), &stored, OPEN),
                on_grok()
            );
            for effort in [None, Some(Value::Null), Some("".into()), Some(" ".into())] {
                let mut agent = antigravity();
                if let Some(effort) = effort {
                    agent["effort"] = effort;
                }
                assert_eq!(
                    read(&serde_json::json!({ "agent": agent }), &stored, OPEN),
                    on_antigravity()
                );
            }
            let mut agent = antigravity();
            agent["effort"] = "low".into();
            assert_eq!(
                read(&serde_json::json!({ "agent": agent }), &stored, OPEN),
                on(Provider::Antigravity, "gemini-3.6-flash-high", Some("low"))
            );
        }

        #[test]
        fn codex_named_as_the_agent_is_held_where_a_codex_seat_is() {
            assert_eq!(
                read(&serde_json::json!({ "agent": codex() }), &on_grok(), OPEN),
                on_codex()
            );
        }

        #[test]
        fn an_agent_needs_a_one_word_model_and_the_refusal_names_the_field() {
            let stored = CouncilSeat::default();
            for (provider, name) in [
                ("codex", "a Codex"),
                ("grok", "a Grok"),
                ("antigravity", "an Antigravity"),
            ] {
                for (model, message) in [
                    (Value::Null, format!("Choose {name} model for this seat.")),
                    ("".into(), format!("Choose {name} model for this seat.")),
                    (" ".into(), format!("Choose {name} model for this seat.")),
                    (3.into(), one_word_rule("a model")),
                    ("two words".into(), one_word_rule("a model")),
                    ("-model".into(), one_word_rule("a model")),
                ] {
                    let sent = serde_json::json!({ "agent": {
                        "provider": provider, "model": model, "effort": "high",
                    } });
                    assert_eq!(
                        refusal(&sent, &stored, OPEN),
                        (message, "intent_agent_model".to_owned()),
                        "{sent}"
                    );
                }
            }
        }

        #[test]
        fn codex_and_grok_need_a_known_effort_and_the_refusal_names_the_field() {
            let stored = CouncilSeat::default();
            for provider in ["codex", "grok"] {
                for (effort, message) in [
                    (Value::Null, "Choose an effort for this seat.".to_owned()),
                    ("".into(), "Choose an effort for this seat.".to_owned()),
                    ("ultra".into(), known_efforts()),
                    (3.into(), known_efforts()),
                ] {
                    let sent = serde_json::json!({ "agent": {
                        "provider": provider, "model": "a-model", "effort": effort,
                    } });
                    assert_eq!(
                        refusal(&sent, &stored, OPEN),
                        (message, "intent_agent_effort".to_owned()),
                        "{sent}"
                    );
                }
            }
            let sent = serde_json::json!({ "agent": {
                "provider": "antigravity", "model": "a-model", "effort": "ultra",
            } });
            assert_eq!(
                refusal(&sent, &stored, OPEN),
                (known_efforts(), "intent_agent_effort".to_owned())
            );
        }

        #[test]
        fn an_agent_that_is_not_codex_grok_or_antigravity_is_refused() {
            let stored = CouncilSeat::default();
            for agent in [
                serde_json::json!({ "provider": "claude", "model": "opus", "effort": "high" }),
                serde_json::json!({ "provider": "unknown", "model": "opus", "effort": "high" }),
                serde_json::json!({ "provider": "later", "model": "opus", "effort": "high" }),
                serde_json::json!({ "provider": 3, "model": "opus", "effort": "high" }),
                serde_json::json!({ "model": "opus", "effort": "high" }),
                serde_json::json!("grok"),
            ] {
                let sent = serde_json::json!({ "agent": agent });
                assert_eq!(
                    refusal(&sent, &stored, OPEN),
                    (
                        "A seat's agent is one of codex, grok or antigravity.".to_owned(),
                        "intent_agent".to_owned()
                    ),
                    "{sent}"
                );
            }
        }

        #[tokio::test]
        async fn a_save_with_no_agent_keeps_the_seats_stored_one_and_null_clears_it() {
            let served = Served::new().await;
            served.hold(
                CouncilSettings::default()
                    .with(foundry_proto::settings::CouncilLens::Intent, on_grok()),
            );
            let mut body = whole();
            for (sent, held) in [
                (serde_json::json!({}), on_grok()),
                (serde_json::json!({ "agent": grok() }), on_grok()),
                (serde_json::json!({ "codex": null }), on_grok()),
                (serde_json::json!({ "agent": null }), CouncilSeat::default()),
            ] {
                body["intent"] = sent;
                let (status, answer) = served.post(&body).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(served.settings().council.seats()[2].seat, held, "{body}");
            }
        }

        #[test]
        fn a_seat_that_changes_agent_lets_the_one_it_held_go() {
            let to_grok = serde_json::json!({ "agent": grok() });
            assert_eq!(read(&to_grok, &on_codex(), OPEN), on_grok());
            let to_codex = serde_json::json!({ "codex": { "model": "gpt-5.5", "effort": "high" } });
            assert_eq!(read(&to_codex, &on_grok(), OPEN), on_codex());
            let null = serde_json::json!({ "agent": null });
            assert_eq!(read(&null, &on_codex(), OPEN), on_codex());
        }

        #[test]
        fn a_seat_sent_two_agents_is_refused() {
            let sent = serde_json::json!({
                "agent": grok(),
                "codex": { "model": "gpt-5.5", "effort": "high" },
            });
            assert_eq!(
                refusal(&sent, &CouncilSeat::default(), OPEN),
                (
                    "A seat runs on one agent. Send agent or codex, not both.".to_owned(),
                    "intent_agent".to_owned()
                )
            );
        }
    }
}
