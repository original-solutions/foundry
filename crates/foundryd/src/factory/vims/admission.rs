use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{HostRun, HostRunBody, Power, RunId};
use serde::{Deserialize, Serialize};

use super::ids::workspace_id;
use super::keys::{ROOT, SEPARATOR};
use super::room::room_left;
use super::{Listed, OpState, Role, Step, Vims, VimsError, WorkspaceState, key};
use crate::secrets::redact;
use crate::sync::call::{Answer, CallError};

pub const GRANT_LAPSE: Duration = Duration::from_secs(60);

pub const ASK_KEPT: Duration = Duration::from_secs(120);

pub const ROOM_PATH: &str = "/api/factory/room";

pub const NO_ROUTE: &str = "the acting coordinator runs a Foundry with no room route, so it grants \
                            no room on Vims; the step waits until it runs this build or a later one";

const FIRST_PASS: &str =
    "asked the acting coordinator for room on Vims, which it grants on its next pass";

pub(crate) const UNSIZED_VCPU: u32 = 4;

const HELD: &str = "an earlier step waits for room on Vims, which goes to it first: wakes, then \
                    gates, resumes and feedback rounds, terminal opens, manual creates, then claims";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskKind {
    Wake,
    Gate,
    Resume,
    Feedback,
    TerminalOpen,
    ManualCreate,
    Claim,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomAsk {
    pub key: String,
    pub kind: AskKind,
    pub vcpu: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub key: String,
    pub vcpu: u32,
    pub given: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub key: String,
    pub workspace: String,
    pub vcpu: u32,
    pub settled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub workspace: String,
    pub vcpu: u32,
    pub power: Power,
    pub last: Power,
}

impl Grant {
    pub fn lapsed(&self, now: Duration) -> bool {
        now.saturating_sub(self.given) >= GRANT_LAPSE
    }
}

impl Placed {
    fn runs(&self) -> bool {
        match self.power {
            Power::Running => true,
            Power::Paused | Power::Asleep | Power::Stopped => false,
            Power::Unknown => match self.last {
                Power::Running | Power::Unknown => true,
                Power::Paused | Power::Asleep | Power::Stopped => false,
            },
        }
    }
}

struct Counted<'a> {
    calls: HashSet<&'a str>,
    standing: HashMap<&'a str, u32>,
    used: u64,
}

fn counted<'a>(
    grants: &'a [Grant],
    sent: &'a [Sent],
    workspaces: &'a [Placed],
    now: Duration,
) -> Counted<'a> {
    let calls: HashSet<&str> = sent.iter().map(|call| call.key.as_str()).collect();
    let mut standing: HashMap<&str, u32> = HashMap::new();
    for grant in grants {
        if !grant.lapsed(now) && !calls.contains(grant.key.as_str()) {
            standing.entry(grant.key.as_str()).or_insert(grant.vcpu);
        }
    }
    let mut starting: HashMap<&str, u32> = HashMap::new();
    for call in sent.iter().filter(|call| !call.settled) {
        let vcpu = starting.entry(call.workspace.as_str()).or_default();
        *vcpu = (*vcpu).max(call.vcpu);
    }
    let mut running: HashMap<&str, u32> = HashMap::new();
    for workspace in workspaces {
        if workspace.runs() && !starting.contains_key(workspace.workspace.as_str()) {
            running
                .entry(workspace.workspace.as_str())
                .or_insert(workspace.vcpu);
        }
    }
    let used: u64 = [&standing, &starting, &running]
        .into_iter()
        .flat_map(HashMap::values)
        .map(|vcpu| u64::from(*vcpu))
        .sum();
    Counted {
        calls,
        standing,
        used,
    }
}

pub fn admit(
    asks: &[RoomAsk],
    grants: &[Grant],
    sent: &[Sent],
    workspaces: &[Placed],
    vcpu_limit: u32,
    now: Duration,
) -> Vec<Grant> {
    let Counted {
        calls,
        standing,
        mut used,
    } = counted(grants, sent, workspaces, now);
    let mut ordered: Vec<&RoomAsk> = asks.iter().collect();
    ordered.sort_by_key(|ask| ask.kind);
    let mut given: Vec<Grant> = Vec::new();
    for ask in ordered {
        let key = ask.key.as_str();
        if ask.vcpu > vcpu_limit
            || calls.contains(key)
            || standing.contains_key(key)
            || given.iter().any(|g| g.key == key)
        {
            continue;
        }
        if used + u64::from(ask.vcpu) > u64::from(vcpu_limit) {
            break;
        }
        used += u64::from(ask.vcpu);
        given.push(Grant {
            key: ask.key.clone(),
            vcpu: ask.vcpu,
            given: now,
        });
    }
    given
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Admitted {
    Granted,
    Waiting(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub granted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub trait Carry: Send + Sync {
    fn carry(&self, body: &[u8]) -> Result<Answer, CallError>;
}

#[derive(Clone)]
pub struct Asker {
    carry: Arc<dyn Carry>,
}

impl fmt::Debug for Asker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Asker")
    }
}

impl Asker {
    pub fn new(carry: Arc<dyn Carry>) -> Self {
        Self { carry }
    }

    pub fn ask(&self, ask: RoomAsk) -> Admitted {
        let body = match serde_json::to_vec(&ask) {
            Ok(body) => body,
            Err(error) => {
                return Admitted::Waiting(format!(
                    "the ask for room could not be written: {error}"
                ));
            }
        };
        match self.carry.carry(&body) {
            Err(error) => Admitted::Waiting(format!(
                "the acting coordinator could not be asked for room on Vims: {}",
                redact(&error.to_string())
            )),
            Ok(answer) if answer.status == 200 => {
                match serde_json::from_slice::<Reply>(&answer.body) {
                    Ok(Reply { granted: true, .. }) => Admitted::Granted,
                    Ok(Reply { reason, .. }) => {
                        Admitted::Waiting(reason.unwrap_or_else(|| FIRST_PASS.to_owned()))
                    }
                    Err(_) => Admitted::Waiting(
                        "the acting coordinator's answer to the ask for room on Vims could not be \
                         read"
                            .to_owned(),
                    ),
                }
            }
            Ok(answer) if matches!(answer.status, 400 | 404) => {
                Admitted::Waiting(NO_ROUTE.to_owned())
            }
            Ok(answer) => Admitted::Waiting(format!(
                "the acting coordinator gave no room on Vims: it answered {}",
                answer.status
            )),
        }
    }
}

pub fn claim_key(repo: &str, n: usize) -> String {
    format!("foundry/{repo}/claim:{n}")
}

pub fn gate_claim_key(repo: &str, n: usize) -> String {
    format!("foundry/{repo}/gate-claim:{n}")
}

fn claim_repo(key: &str) -> Option<&str> {
    let (repo, n) = key.strip_prefix("foundry/")?.rsplit_once("/claim:")?;
    n.parse::<usize>().ok().map(|_| repo)
}

fn attempt_of(key: &str) -> Option<(&str, u32)> {
    key.strip_prefix(ROOT)?.strip_prefix(SEPARATOR)?;
    let (step, attempt) = key.rsplit_once(SEPARATOR)?;
    attempt.parse().ok().map(|attempt| (step, attempt))
}

fn build_create_repo(key: &str) -> Option<String> {
    let (run, rest) = key
        .strip_prefix(ROOT)?
        .strip_prefix(SEPARATOR)?
        .split_once(SEPARATOR)?;
    let build_create = format!("{}{SEPARATOR}{}{SEPARATOR}", Role::Build, Step::Create);
    rest.strip_prefix(&build_create)?.parse::<u32>().ok()?;
    run.parse::<RunId>().ok().map(|run| run.repo().to_owned())
}

#[derive(Clone, Debug, Default)]
pub struct Count {
    pub calls: HashMap<String, (String, u32)>,
    pub workspaces: Vec<Placed>,
    pub unlisted: Option<String>,
    pub done: HashSet<String>,
    pub unmade: HashSet<String>,
    pub unsure: HashSet<String>,
    pub ended_since_listing: HashSet<String>,
    attempts: HashMap<String, u32>,
    ending: Vec<(usize, String)>,
    unknown_size: Vec<(String, RunId, Role)>,
}

impl Count {
    pub fn read(records: &[HostRun], listing: Option<&[Listed]>) -> Self {
        let mut count = Count::default();
        for host in records {
            let HostRunBody::Vims(vims) = &host.body;
            for entry in &vims.workspaces {
                let workspace = workspace_id(&host.run, entry.role).to_string();
                let vcpu = entry.vcpu.unwrap_or(UNSIZED_VCPU);
                if entry.vcpu.is_none() {
                    count
                        .unknown_size
                        .push((workspace.clone(), host.run.clone(), entry.role));
                }
                let stopping = [Step::Stop, Step::Remove]
                    .iter()
                    .any(|step| entry.attempts.contains_key(&step.to_string()));
                let pauses: Vec<u32> = entry
                    .attempts
                    .keys()
                    .filter_map(|name| match Step::parse(name) {
                        Some(Step::Pause(k)) => Some(k),
                        _ => None,
                    })
                    .collect();
                for (name, attempt) in &entry.attempts {
                    let call = match Step::parse(name) {
                        Some(step @ (Step::Create | Step::Start(_))) => step,
                        _ => continue,
                    };
                    let key = key(&host.run, entry.role, &call, *attempt);
                    if let Some((step, _)) = attempt_of(&key) {
                        count.attempts.insert(step.to_owned(), *attempt);
                    }
                    let done = stopping
                        || match call {
                            Step::Start(k) => pauses.iter().any(|pause| *pause > k),
                            _ => entry.vims_id.is_some(),
                        };
                    if done {
                        count.done.insert(key.clone());
                    } else if call == Step::Create {
                        count.unmade.insert(key.clone());
                    }
                    count.calls.insert(key, (workspace.clone(), vcpu));
                }
                let Some(id) = &entry.vims_id else {
                    continue;
                };
                let power = listing.map_or(Power::Unknown, |listing| {
                    listing
                        .iter()
                        .find(|listed| listed.vims_id == *id)
                        .map_or(Power::Stopped, |listed| listed.power)
                });
                if stopping && power == Power::Unknown {
                    count.ending.push((count.workspaces.len(), id.clone()));
                }
                count.workspaces.push(Placed {
                    workspace,
                    vcpu,
                    power,
                    last: power,
                });
            }
        }
        count
    }

    pub fn show_ending(&mut self, vims: &dyn Vims) {
        for (at, id) in std::mem::take(&mut self.ending) {
            let power = match vims.show(&id) {
                Ok(shown) => match shown.state {
                    WorkspaceState::Running => Power::Running,
                    WorkspaceState::Paused => Power::Paused,
                    WorkspaceState::Asleep => Power::Asleep,
                    WorkspaceState::Stopped => Power::Stopped,
                    WorkspaceState::Other(_) => Power::Unknown,
                },
                Err(VimsError::Refused { refusal, .. }) if refusal.is_not_found() => Power::Stopped,
                Err(_) => Power::Unknown,
            };
            if let Some(placed) = self.workspaces.get_mut(at) {
                placed.power = power;
                placed.last = power;
            }
        }
    }

    pub fn size_unsized(
        &mut self,
        mut size: impl FnMut(&RunId, Role) -> Option<u32>,
        fallback: u32,
    ) {
        for (workspace, run, role) in std::mem::take(&mut self.unknown_size) {
            let vcpu = size(&run, role).unwrap_or(fallback);
            for (on, sized) in self.calls.values_mut() {
                if *on == workspace {
                    *sized = vcpu;
                }
            }
            for placed in &mut self.workspaces {
                if placed.workspace == workspace {
                    placed.vcpu = vcpu;
                }
            }
        }
    }

    pub fn settle(
        &mut self,
        vims: Option<&dyn Vims>,
        known: &HashSet<String>,
        in_flight: &HashSet<String>,
    ) -> HashSet<String> {
        let mut evident: HashSet<String> = self.done.clone();
        let mut open: HashSet<String> = HashSet::new();
        for key in self.calls.keys().filter(|key| !known.contains(*key)) {
            if self.done.contains(key) {
                continue;
            }
            if self.runs(key) {
                evident.insert(key.clone());
                continue;
            }
            if in_flight.contains(key) {
                open.insert(key.clone());
                continue;
            }
            let Some(vims) = vims else {
                open.insert(key.clone());
                self.unsure.insert(key.clone());
                continue;
            };
            let unmade = self.unmade.contains(key);
            let Ok(operations) = vims.operations_by_key(key) else {
                open.insert(key.clone());
                self.unsure.insert(key.clone());
                continue;
            };
            let ended = |state: &OpState| {
                matches!(
                    state,
                    OpState::Finished | OpState::Failed | OpState::Cancelled
                )
            };
            let made = operations
                .iter()
                .any(|operation| operation.state == OpState::Finished);
            if unmade && made {
                open.insert(key.clone());
            } else if operations.iter().any(|operation| ended(&operation.state)) {
                if self.power_of(key).is_some() {
                    self.ended_since_listing.insert(key.clone());
                }
                evident.insert(key.clone());
            } else if !operations.is_empty() {
                open.insert(key.clone());
            }
        }
        self.calls
            .retain(|key, _| known.contains(key) || evident.contains(key) || open.contains(key));
        evident
    }

    pub fn moved_past(&self, key: &str) -> bool {
        attempt_of(key).is_some_and(|(step, attempt)| {
            self.attempts
                .get(step)
                .is_some_and(|newest| *newest > attempt)
        })
    }

    pub fn runs(&self, key: &str) -> bool {
        self.power_of(key) == Some(Power::Running)
    }

    pub fn power_of(&self, key: &str) -> Option<Power> {
        let (workspace, _) = self.calls.get(key)?;
        self.workspaces
            .iter()
            .find(|w| w.workspace == *workspace)
            .map(|w| w.power)
    }
}

#[derive(Debug)]
struct Held {
    ask: RoomAsk,
    seen: Option<Duration>,
}

#[derive(Debug, Default)]
pub struct Book {
    asks: Vec<Held>,
    grants: Vec<Grant>,
    read: HashSet<String>,
    settled: HashSet<String>,
    last: HashMap<String, Power>,
    unsure: HashSet<String>,
    now: Option<Duration>,
    used: Option<(u64, u32)>,
    unlisted: Option<String>,
    seen: (Vec<Sent>, Vec<Placed>),
    drops: u64,
}

impl Book {
    pub fn ask(&mut self, ask: RoomAsk) -> Reply {
        let granted = Reply {
            granted: true,
            reason: None,
        };
        let now = self.now.unwrap_or_default();
        let fits = self
            .used
            .is_some_and(|(used, limit)| used <= u64::from(limit));
        if self
            .seen
            .0
            .iter()
            .any(|call| call.key == ask.key && !call.settled)
            && (fits || !self.unsure.contains(&ask.key))
        {
            return granted;
        }
        if let Some(grant) = self.grants.iter_mut().find(|grant| grant.key == ask.key) {
            if self.read.insert(grant.key.clone()) {
                grant.given = grant.given.max(now);
            }
            return granted;
        }
        if ask.kind == AskKind::Claim
            && let Some(repo) = build_create_repo(&ask.key)
            && let Some(grant) = self.grants.iter_mut().find(|grant| {
                claim_repo(&grant.key).is_some_and(|claim| claim.eq_ignore_ascii_case(&repo))
            })
        {
            self.read.remove(&grant.key);
            grant.key.clone_from(&ask.key);
            grant.given = grant.given.max(now);
            self.read.insert(ask.key);
            return granted;
        }
        if let Some((step, attempt)) = attempt_of(&ask.key)
            && let Some(grant) = self.grants.iter_mut().find(|grant| {
                grant.vcpu >= ask.vcpu
                    && attempt_of(&grant.key)
                        .is_some_and(|(earlier, n)| earlier == step && n < attempt)
            })
        {
            self.read.remove(&grant.key);
            grant.key.clone_from(&ask.key);
            grant.given = grant.given.max(now);
            self.read.insert(ask.key);
            return granted;
        }
        if let Some(grant) = self.at_once(&ask) {
            self.read.insert(grant.key.clone());
            self.grants.push(grant);
            return granted;
        }
        let reason = self.reason(&ask);
        match self.asks.iter_mut().find(|held| held.ask.key == ask.key) {
            Some(held) => {
                held.ask = ask;
                held.seen = self.now;
            }
            None => self.asks.push(Held {
                ask,
                seen: self.now,
            }),
        }
        Reply {
            granted: false,
            reason: Some(reason),
        }
    }

    fn at_once(&self, ask: &RoomAsk) -> Option<Grant> {
        let (now, (_, limit)) = (self.now?, self.used?);
        let (sent, workspaces) = &self.seen;
        let mut asks: Vec<RoomAsk> = self
            .asks
            .iter()
            .filter(|held| held.ask.key != ask.key)
            .map(|held| held.ask.clone())
            .collect();
        asks.push(ask.clone());
        let standing = self.standing(now);
        admit(&asks, &standing, sent, workspaces, limit, now)
            .into_iter()
            .find(|grant| grant.key == ask.key)
    }

    fn standing(&self, now: Duration) -> Vec<Grant> {
        self.grants
            .iter()
            .map(|grant| Grant {
                given: if self.read.contains(&grant.key) {
                    grant.given
                } else {
                    now
                },
                ..grant.clone()
            })
            .collect()
    }

    fn reason(&self, ask: &RoomAsk) -> String {
        match self.used {
            None => FIRST_PASS.to_owned(),
            Some((_, limit)) if ask.vcpu > limit => format!(
                "it needs {} vCPU, more than host:vims.vcpu_limit of {limit}",
                ask.vcpu
            ),
            Some((used, limit)) => {
                let used = u32::try_from(used).unwrap_or(u32::MAX);
                match (room_left(limit, used, ask.vcpu), &self.unlisted) {
                    (Ok(()), _) => HELD.to_owned(),
                    (Err(full), None) => full,
                    (Err(full), Some(unlisted)) => format!("{full}; {unlisted}"),
                }
            }
        }
    }

    pub fn idle(&self) -> bool {
        self.asks.is_empty() && self.grants.is_empty()
    }

    pub fn in_flight(&self, now: Duration) -> HashSet<String> {
        self.grants
            .iter()
            .filter(|grant| !self.read.contains(&grant.key) || !grant.lapsed(now))
            .map(|grant| grant.key.clone())
            .collect()
    }

    pub fn known_settled(&self) -> HashSet<String> {
        self.settled.clone()
    }

    pub fn remember_settled(&mut self, keys: impl IntoIterator<Item = String>) {
        self.settled.extend(keys);
    }

    pub fn keep_settled(&mut self, held: impl Fn(&str) -> bool) {
        self.settled.retain(|key| held(key));
    }

    pub fn forget_count(&mut self) {
        self.now = None;
        self.used = None;
        self.seen = (Vec::new(), Vec::new());
    }

    pub fn drop_all(&mut self) {
        *self = Book {
            drops: self.drops + 1,
            ..Book::default()
        };
    }

    pub fn limit_to(&mut self, limit: u32) {
        if let Some((_, held)) = &mut self.used {
            *held = limit;
        }
    }

    pub fn drops(&self) -> u64 {
        self.drops
    }

    pub fn pass(
        &mut self,
        count: &Count,
        settled: &HashSet<String>,
        vcpu_limit: u32,
        now: Duration,
    ) -> Vec<Grant> {
        self.now = Some(now);
        self.unlisted.clone_from(&count.unlisted);
        self.unsure.clone_from(&count.unsure);
        for held in &mut self.asks {
            held.seen.get_or_insert(now);
        }
        self.asks.retain(|held| {
            held.seen
                .is_some_and(|seen| now.saturating_sub(seen) < ASK_KEPT)
        });
        let sent: Vec<Sent> = count
            .calls
            .iter()
            .map(|(key, (workspace, vcpu))| Sent {
                key: key.clone(),
                workspace: workspace.clone(),
                vcpu: *vcpu,
                settled: settled.contains(key),
            })
            .collect();
        let read = &self.read;
        self.grants.retain(|grant| {
            if count.moved_past(&grant.key) {
                return false;
            }
            let live = if read.contains(&grant.key) {
                !grant.lapsed(now)
            } else {
                now.saturating_sub(grant.given) < ASK_KEPT
            };
            match count.calls.get(&grant.key) {
                None => live,
                Some(_) => live || !settled.contains(&grant.key),
            }
        });
        let grants = &self.grants;
        self.read
            .retain(|key| grants.iter().any(|grant| grant.key == *key));
        let standing = self.standing(now);
        let workspaces: Vec<Placed> = count
            .workspaces
            .iter()
            .map(|w| {
                let last = if w.power == Power::Unknown {
                    self.last
                        .get(&w.workspace)
                        .copied()
                        .unwrap_or(Power::Unknown)
                } else {
                    self.last.insert(w.workspace.clone(), w.power);
                    w.power
                };
                Placed { last, ..w.clone() }
            })
            .collect();
        for key in &count.ended_since_listing {
            if let Some((workspace, _)) = count.calls.get(key) {
                self.last.insert(workspace.clone(), Power::Running);
            }
        }
        self.last
            .retain(|workspace, _| workspaces.iter().any(|w| w.workspace == *workspace));
        let asks: Vec<RoomAsk> = self.asks.iter().map(|held| held.ask.clone()).collect();
        let given = admit(&asks, &standing, &sent, &workspaces, vcpu_limit, now);
        self.asks
            .retain(|held| !given.iter().any(|grant| grant.key == held.ask.key));
        self.grants.extend(given.iter().cloned());
        let all: Vec<Grant> = standing.into_iter().chain(given.iter().cloned()).collect();
        let used = counted(&all, &sent, &workspaces, now).used;
        self.used = Some((used, vcpu_limit));
        self.seen = (sent, workspaces);
        given
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    #[test]
    fn the_keys_read_here_are_the_ones_keys_rs_and_the_claim_builders_write() {
        let run: RunId = "acme__widgets__12__1".parse().unwrap();
        let create = |attempt| key(&run, Role::Build, &Step::Create, attempt);
        assert_eq!(
            build_create_repo(&create(1)).as_deref(),
            Some("acme/widgets")
        );
        assert_eq!(
            build_create_repo(&key(&run, Role::Gate(1), &Step::Create, 1)),
            None
        );
        assert_eq!(
            build_create_repo(&key(&run, Role::Build, &Step::Start(1), 1)),
            None
        );
        for tail in ["x", "", "1:2"] {
            let key = format!("foundry:{run}:build:create:{tail}");
            assert_eq!(build_create_repo(&key), None, "{key}");
        }
        for step in [Step::Create, Step::Start(1), Step::Gate(2)] {
            let (first, second) = (
                key(&run, Role::Build, &step, 1),
                key(&run, Role::Build, &step, 2),
            );
            let (step_of_first, one) = attempt_of(&first).unwrap();
            let (step_of_second, two) = attempt_of(&second).unwrap();
            assert_eq!((one, two), (1, 2), "{step}");
            assert_eq!(step_of_first, step_of_second, "{step}");
            assert_ne!(
                attempt_of(&key(&run, Role::Gate(1), &step, 1)).unwrap().0,
                step_of_first,
                "{step}"
            );
        }
        assert_eq!(
            claim_repo(&claim_key("acme/widgets", 3)),
            Some("acme/widgets")
        );
        assert_eq!(claim_repo(&gate_claim_key("acme/widgets", 3)), None);
        assert_eq!(attempt_of(&claim_key("acme/widgets", 3)), None);
        assert_eq!(attempt_of(&gate_claim_key("acme/widgets", 3)), None);
    }

    const NOW: Duration = Duration::from_secs(1_000);

    fn ask(key: &str, kind: AskKind, vcpu: u32) -> RoomAsk {
        RoomAsk {
            key: key.into(),
            kind,
            vcpu,
        }
    }

    fn placed(workspace: &str, vcpu: u32, power: Power) -> Placed {
        Placed {
            workspace: workspace.into(),
            vcpu,
            power,
            last: power,
        }
    }

    fn sent(key: &str, workspace: &str, vcpu: u32) -> Sent {
        Sent {
            key: key.into(),
            workspace: workspace.into(),
            vcpu,
            settled: false,
        }
    }

    fn settled(key: &str, workspace: &str, vcpu: u32) -> Sent {
        Sent {
            settled: true,
            ..sent(key, workspace, vcpu)
        }
    }

    fn grant(key: &str, vcpu: u32, given: Duration) -> Grant {
        Grant {
            key: key.into(),
            vcpu,
            given,
        }
    }

    fn keys(grants: &[Grant]) -> Vec<&str> {
        grants.iter().map(|g| g.key.as_str()).collect()
    }

    fn room_for_four(workspaces: &[Placed], sent: &[Sent], grants: &[Grant]) -> bool {
        let given = admit(
            &[ask("k/next", AskKind::Claim, 4)],
            grants,
            sent,
            workspaces,
            8,
            NOW,
        );
        !given.is_empty()
    }

    #[test]
    fn a_grant_carries_the_ask_s_key_its_vcpu_and_the_time_it_was_given() {
        let given = admit(&[ask("k/a", AskKind::Wake, 4)], &[], &[], &[], 8, NOW);
        assert_eq!(given, [grant("k/a", 4, NOW)]);
    }

    #[test]
    fn each_row_of_the_admission_table() {
        assert!(
            !room_for_four(&[], &[sent("k/c", "w1", 8)], &[]),
            "a create sent and not settled counts"
        );
        assert!(
            !room_for_four(&[placed("w1", 6, Power::Running)], &[], &[]),
            "running counts"
        );
        assert!(
            room_for_four(&[placed("w1", 8, Power::Paused)], &[], &[]),
            "paused, once the pause is done, does not count"
        );
        assert!(
            room_for_four(&[placed("w1", 8, Power::Asleep)], &[], &[]),
            "asleep does not count"
        );
        assert!(
            room_for_four(&[placed("w1", 8, Power::Stopped)], &[], &[]),
            "stopped, once the stop is done, does not count"
        );
        let unknown = |last| Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Unknown,
            last,
        };
        assert!(
            !room_for_four(&[unknown(Power::Running)], &[], &[]),
            "unknown counts as it last counted: running"
        );
        assert!(
            room_for_four(&[unknown(Power::Asleep)], &[], &[]),
            "unknown counts as it last counted: asleep"
        );
    }

    #[test]
    fn a_pause_not_yet_done_counts_as_the_workspace_last_counted() {
        let pausing = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Unknown,
            last: Power::Running,
        };
        assert!(!room_for_four(&[pausing], &[], &[]));
    }

    #[test]
    fn a_workspace_whose_power_was_never_read_counts() {
        let never = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Unknown,
            last: Power::Unknown,
        };
        assert!(!room_for_four(&[never], &[], &[]));
    }

    #[test]
    fn room_goes_to_wakes_gates_resumes_feedback_terminals_manual_creates_then_claims() {
        let asks = [
            ask("k/claim", AskKind::Claim, 1),
            ask("k/manual", AskKind::ManualCreate, 1),
            ask("k/terminal", AskKind::TerminalOpen, 1),
            ask("k/feedback", AskKind::Feedback, 1),
            ask("k/resume", AskKind::Resume, 1),
            ask("k/gate", AskKind::Gate, 1),
            ask("k/wake", AskKind::Wake, 1),
        ];
        for room in 0..=7 {
            let given = admit(&asks, &[], &[], &[], room, NOW);
            let order = [
                "k/wake",
                "k/gate",
                "k/resume",
                "k/feedback",
                "k/terminal",
                "k/manual",
                "k/claim",
            ];
            assert_eq!(keys(&given), order[..room as usize], "room for {room}");
        }
    }

    #[test]
    fn asks_of_one_kind_are_given_room_in_the_order_they_came() {
        let asks = [
            ask("k/first", AskKind::Gate, 4),
            ask("k/second", AskKind::Gate, 4),
        ];
        let given = admit(&asks, &[], &[], &[], 4, NOW);
        assert_eq!(keys(&given), ["k/first"]);
    }

    #[test]
    fn an_ask_that_does_not_fit_holds_back_every_ask_after_it() {
        let asks = [
            ask("k/wake", AskKind::Wake, 8),
            ask("k/claim", AskKind::Claim, 2),
        ];
        let given = admit(&asks, &[], &[], &[placed("w1", 4, Power::Running)], 8, NOW);
        assert!(given.is_empty(), "{given:?}");
    }

    #[test]
    fn an_ask_larger_than_the_limit_holds_back_no_ask_after_it() {
        let asks = [
            ask("k/huge", AskKind::Wake, 8),
            ask("k/claim", AskKind::Claim, 2),
        ];
        let given = admit(&asks, &[], &[], &[], 4, NOW);
        assert_eq!(keys(&given), ["k/claim"]);
    }

    #[test]
    fn a_manual_create_and_a_claim_with_room_for_one_where_the_claim_waits() {
        let asks = [
            ask("k/claim", AskKind::Claim, 4),
            ask("k/manual", AskKind::ManualCreate, 4),
        ];
        let given = admit(&asks, &[], &[], &[placed("w1", 4, Power::Running)], 8, NOW);
        assert_eq!(keys(&given), ["k/manual"]);
    }

    #[test]
    fn two_projects_whose_templates_differ_in_size_are_counted_by_each_workspace_s_own_vcpu() {
        let workspaces = [
            placed("acme-widgets-build", 2, Power::Running),
            placed("acme-gadgets-build", 4, Power::Running),
        ];
        let asks = [ask("k/two", AskKind::Claim, 2)];
        assert_eq!(
            keys(&admit(&asks, &[], &[], &workspaces, 8, NOW)),
            ["k/two"]
        );
        let asks = [ask("k/three", AskKind::Claim, 3)];
        assert!(admit(&asks, &[], &[], &workspaces, 8, NOW).is_empty());
    }

    #[test]
    fn a_workspace_counts_once_by_its_grant_then_its_sent_call_then_its_power() {
        let asleep = [placed("w1", 4, Power::Asleep)];
        let woken = [placed("w1", 4, Power::Running)];
        let granted = [grant("k/wake", 4, NOW)];
        let start = [sent("k/wake", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 4)];

        let by_grant = admit(&asks, &granted, &[], &asleep, 8, NOW);
        assert_eq!(keys(&by_grant), ["k/next"], "the grant counts 4 of 8");
        let full = [ask("k/next", AskKind::Claim, 5)];
        assert!(admit(&full, &granted, &[], &asleep, 8, NOW).is_empty());

        let by_call = admit(&asks, &granted, &start, &woken, 8, NOW);
        assert_eq!(
            keys(&by_call),
            ["k/next"],
            "the grant, the sent call and the running workspace count once"
        );
        assert!(admit(&full, &granted, &start, &woken, 8, NOW).is_empty());

        let done = [settled("k/wake", "w1", 4)];
        let later = NOW + Duration::from_secs(10);
        let by_power = admit(&asks, &granted, &done, &woken, 8, later);
        assert_eq!(
            keys(&by_power),
            ["k/next"],
            "a grant whose call settled inside its 60 seconds does not count beside the power"
        );
        assert!(admit(&full, &granted, &done, &woken, 8, later).is_empty());
    }

    #[test]
    fn a_settled_call_counts_by_the_workspace_s_power_not_by_itself() {
        let done = [settled("k/wake", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 8)];
        let asleep = [placed("w1", 4, Power::Asleep)];
        assert_eq!(keys(&admit(&asks, &[], &done, &asleep, 8, NOW)), ["k/next"]);
        let running = [placed("w1", 4, Power::Running)];
        assert!(admit(&asks, &[], &done, &running, 8, NOW).is_empty());
    }

    #[test]
    fn a_settled_call_does_not_hide_another_unsettled_call_for_its_workspace() {
        let asks = [ask("k/next", AskKind::Claim, 5)];
        let asleep = [placed("w1", 4, Power::Asleep)];
        let calls = [
            settled("foundry:acme__widgets__7__1:build:create:1", "w1", 4),
            sent("foundry:acme__widgets__7__1:build:create:2", "w1", 4),
        ];
        assert!(admit(&asks, &[], &calls, &asleep, 8, NOW).is_empty());
        let calls = [
            sent("foundry:acme__widgets__7__1:build:create:2", "w1", 4),
            settled("foundry:acme__widgets__7__1:build:create:1", "w1", 4),
        ];
        assert!(admit(&asks, &[], &calls, &asleep, 8, NOW).is_empty());
    }

    #[test]
    fn a_grant_whose_call_is_never_sent_lapses_after_sixty_seconds() {
        let granted = [grant(
            "k/old",
            8,
            NOW - GRANT_LAPSE + Duration::from_secs(1),
        )];
        let asks = [ask("k/next", AskKind::Claim, 4)];
        assert!(admit(&asks, &granted, &[], &[], 8, NOW).is_empty());
        let lapsed = [grant("k/old", 8, NOW - GRANT_LAPSE)];
        assert_eq!(keys(&admit(&asks, &lapsed, &[], &[], 8, NOW)), ["k/next"]);
    }

    #[test]
    fn a_call_sent_and_unsettled_counts_however_old_its_grant() {
        let granted = [grant("k/old", 8, NOW - GRANT_LAPSE * 10)];
        let create = [sent("k/old", "w1", 8)];
        let asks = [ask("k/next", AskKind::Claim, 4)];
        assert!(admit(&asks, &granted, &create, &[], 8, NOW).is_empty());
    }

    #[test]
    fn two_unsettled_calls_for_one_workspace_count_it_once() {
        let calls = [
            sent("foundry:acme__widgets__7__1:build:create:1", "w1", 4),
            sent("foundry:acme__widgets__7__1:build:create:2", "w1", 4),
        ];
        let asks = [ask("k/next", AskKind::Claim, 4)];
        assert_eq!(keys(&admit(&asks, &[], &calls, &[], 8, NOW)), ["k/next"]);
    }

    #[test]
    fn a_start_accepted_and_not_settled_counts_while_the_listing_still_shows_the_workspace_asleep()
    {
        let asleep = [placed("w1", 4, Power::Asleep)];
        let start = [sent("k/wake", "w1", 4)];
        let asks = [ask("k/next", AskKind::Claim, 5)];
        assert!(admit(&asks, &[], &start, &asleep, 8, NOW).is_empty());
    }

    #[test]
    fn power_unknown_is_counted_as_it_last_counted() {
        let was_running = Placed {
            workspace: "w1".into(),
            vcpu: 4,
            power: Power::Unknown,
            last: Power::Running,
        };
        let was_asleep = Placed {
            last: Power::Asleep,
            ..was_running.clone()
        };
        let asks = [ask("k/next", AskKind::Claim, 5)];
        assert!(admit(&asks, &[], &[], &[was_running], 8, NOW).is_empty());
        assert_eq!(
            keys(&admit(&asks, &[], &[], &[was_asleep], 8, NOW)),
            ["k/next"]
        );
    }

    #[test]
    fn a_known_power_counts_by_itself_whatever_the_power_last_known() {
        let now_asleep = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Asleep,
            last: Power::Running,
        };
        assert!(room_for_four(&[now_asleep], &[], &[]));
        let now_running = Placed {
            workspace: "w1".into(),
            vcpu: 8,
            power: Power::Running,
            last: Power::Asleep,
        };
        assert!(!room_for_four(&[now_running], &[], &[]));
    }

    #[test]
    fn an_ask_already_granted_or_sent_is_not_granted_again_and_takes_no_more_room() {
        let granted = [grant("k/a", 4, NOW)];
        let asks = [ask("k/a", AskKind::Wake, 4), ask("k/b", AskKind::Claim, 4)];
        assert_eq!(keys(&admit(&asks, &granted, &[], &[], 8, NOW)), ["k/b"]);
        let start = [sent("k/a", "w1", 4)];
        assert_eq!(keys(&admit(&asks, &[], &start, &[], 8, NOW)), ["k/b"]);
        let done = [settled("k/a", "w1", 4)];
        let woken = [placed("w1", 4, Power::Running)];
        assert_eq!(keys(&admit(&asks, &[], &done, &woken, 8, NOW)), ["k/b"]);
    }

    #[test]
    fn an_ask_whose_grant_lapsed_is_granted_again() {
        let lapsed = [grant("k/a", 4, NOW - GRANT_LAPSE)];
        let asks = [ask("k/a", AskKind::Wake, 4)];
        assert_eq!(
            admit(&asks, &lapsed, &[], &[], 8, NOW),
            [grant("k/a", 4, NOW)]
        );
    }

    #[test]
    fn one_ask_sent_twice_in_a_pass_is_granted_once() {
        let asks = [ask("k/a", AskKind::Wake, 4), ask("k/a", AskKind::Wake, 4)];
        assert_eq!(keys(&admit(&asks, &[], &[], &[], 8, NOW)), ["k/a"]);
    }

    #[test]
    fn nothing_is_granted_while_the_count_is_over_the_limit() {
        let workspaces = [
            placed("w1", 8, Power::Running),
            placed("w2", 4, Power::Running),
        ];
        let asks = [ask("k/next", AskKind::Wake, 0)];
        assert!(admit(&asks, &[], &[], &workspaces, 8, NOW).is_empty());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod granted {
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use axum::body::Bytes;
    use foundry_proto::factory::{HostRun, Power};
    use serde_json::json;

    use super::*;
    use crate::factory::vims::Listed;
    use crate::sync::call::{Answer, CallError};

    const AT: Duration = Duration::from_secs(1_000);
    const RUN: &str = "rawphp__softfac__8__1";
    const OTHER: &str = "rawphp__softfac__9__1";
    const OTHER_REPO_RUN: &str = "acme__widgets__12__1";

    fn ask(key: &str, kind: AskKind, vcpu: u32) -> RoomAsk {
        RoomAsk {
            key: key.into(),
            kind,
            vcpu,
        }
    }

    fn host_run(run: &str, vims_id: Option<&str>, attempts: serde_json::Value) -> HostRun {
        let mut workspace = json!({
            "role": "build",
            "source": "s",
            "commit": "c",
            "attempts": attempts,
            "vcpu": 4,
        });
        if let Some(id) = vims_id {
            workspace["vims_id"] = json!(id);
        }
        serde_json::from_value(json!({
            "run": run,
            "generation": 1,
            "kind": "vims",
            "workspaces": [workspace],
        }))
        .unwrap()
    }

    fn listed(id: &str, power: Power) -> Listed {
        Listed {
            vims_id: id.into(),
            name: None,
            power,
            created: None,
        }
    }

    fn keys(grants: &[Grant]) -> Vec<&str> {
        grants.iter().map(|g| g.key.as_str()).collect()
    }

    fn granted(reply: &Reply) -> bool {
        reply.granted
    }

    struct Carried {
        answer: Result<Answer, String>,
        sent: Mutex<Vec<serde_json::Value>>,
    }

    impl Carried {
        fn answering(status: u16, body: serde_json::Value) -> Arc<Self> {
            Arc::new(Self {
                answer: Ok(Answer {
                    status,
                    body: Bytes::from(body.to_string()),
                }),
                sent: Mutex::default(),
            })
        }

        fn unreachable() -> Arc<Self> {
            Arc::new(Self {
                answer: Err("coordinator".into()),
                sent: Mutex::default(),
            })
        }
    }

    impl Carry for Carried {
        fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
            self.sent
                .lock()
                .unwrap()
                .push(serde_json::from_slice(body).unwrap());
            match &self.answer {
                Ok(answer) => Ok(Answer {
                    status: answer.status,
                    body: answer.body.clone(),
                }),
                Err(machine) => Err(CallError::Down(machine.clone())),
            }
        }
    }

    #[test]
    fn the_asker_sends_the_steps_ask_keyed_by_its_key_and_reads_a_grant() {
        let carried = Carried::answering(200, json!({ "granted": true }));
        let asker = Asker::new(carried.clone());
        let answer = asker.ask(ask("foundry:r:build:start:2:1", AskKind::Wake, 4));
        assert_eq!(answer, Admitted::Granted);
        assert_eq!(
            *carried.sent.lock().unwrap(),
            [json!({ "key": "foundry:r:build:start:2:1", "kind": "wake", "vcpu": 4 })]
        );
    }

    #[test]
    fn the_asker_reads_no_grant_as_a_wait_with_the_coordinators_reason() {
        let carried = Carried::answering(200, json!({ "granted": false, "reason": "Vims full" }));
        let answer = Asker::new(carried).ask(ask("k", AskKind::Claim, 4));
        assert_eq!(answer, Admitted::Waiting("Vims full".into()));
    }

    #[test]
    fn a_coordinator_whose_build_has_no_room_route_leaves_the_step_waiting_with_its_reason() {
        for status in [400, 404] {
            let carried = Carried::answering(status, json!({ "error": "not carried" }));
            let answer = Asker::new(carried).ask(ask("k", AskKind::Gate, 4));
            assert_eq!(answer, Admitted::Waiting(NO_ROUTE.into()), "{status}");
        }
    }

    #[test]
    fn a_coordinator_that_cannot_be_reached_or_refuses_leaves_the_step_waiting_never_failing() {
        let Admitted::Waiting(why) =
            Asker::new(Carried::unreachable()).ask(ask("k", AskKind::Wake, 4))
        else {
            panic!("an unreachable coordinator grants nothing");
        };
        assert!(why.contains("could not be asked"), "{why}");
        assert!(why.contains("coordinator"), "{why}");
        let Admitted::Waiting(why) = Asker::new(Carried::answering(
            503,
            json!({ "error": "no longer acts" }),
        ))
        .ask(ask("k", AskKind::Wake, 4)) else {
            panic!("a 503 grants nothing");
        };
        assert!(why.contains("503"), "{why}");
        let Admitted::Waiting(_) =
            Asker::new(Carried::answering(200, json!("garbage"))).ask(ask("k", AskKind::Wake, 4))
        else {
            panic!("an answer that does not read grants nothing");
        };
    }

    #[test]
    fn a_first_ask_waits_and_a_later_ask_sees_the_grant_of_the_pass_between() {
        let mut book = Book::default();
        let first = book.ask(ask("k/wake", AskKind::Wake, 4));
        assert!(!granted(&first));
        assert!(first.reason.is_some());
        let given = book.pass(&Count::default(), &HashSet::new(), 8, AT);
        assert_eq!(keys(&given), ["k/wake"]);
        assert!(granted(&book.ask(ask("k/wake", AskKind::Wake, 4))));
    }

    #[test]
    fn the_pass_grants_in_the_specs_order_and_names_what_waits() {
        let mut book = Book::default();
        for (key, kind) in [
            ("claim", AskKind::Claim),
            ("manual", AskKind::ManualCreate),
            ("wake", AskKind::Wake),
        ] {
            book.ask(ask(key, kind, 4));
        }
        let given = book.pass(&Count::default(), &HashSet::new(), 8, AT);
        assert_eq!(keys(&given), ["wake", "manual"]);
        let waits = book.ask(ask("claim", AskKind::Claim, 4));
        assert!(!granted(&waits));
        assert_eq!(
            waits.reason.unwrap(),
            "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4"
        );
    }

    #[test]
    fn an_ask_with_room_held_back_by_an_earlier_one_says_room_goes_to_it_first() {
        let mut book = Book::default();
        book.ask(ask("wake", AskKind::Wake, 8));
        book.ask(ask("claim", AskKind::Claim, 4));
        let full = Count::read(
            &[host_run(RUN, Some("wsp_1"), json!({ "create": 1 }))],
            Some(&[listed("wsp_1", Power::Running)]),
        );
        assert!(book.pass(&full, &HashSet::new(), 8, AT).is_empty());
        let why = book.ask(ask("claim", AskKind::Claim, 4)).reason.unwrap();
        assert!(why.contains("goes to it first"), "{why}");
    }

    #[test]
    fn an_ask_larger_than_the_limit_says_so() {
        let mut book = Book::default();
        book.ask(ask("big", AskKind::Wake, 16));
        book.pass(&Count::default(), &HashSet::new(), 8, AT);
        let why = book.ask(ask("big", AskKind::Wake, 16)).reason.unwrap();
        assert!(why.contains("16 vCPU"), "{why}");
        assert!(why.contains("vcpu_limit of 8"), "{why}");
    }

    #[test]
    fn an_ask_not_made_again_is_let_go() {
        let mut book = Book::default();
        book.ask(ask("gone", AskKind::Claim, 4));
        let full = Count::read(
            &[host_run(RUN, Some("wsp_1"), json!({ "create": 1 }))],
            Some(&[listed("wsp_1", Power::Running)]),
        );
        assert!(book.pass(&full, &HashSet::new(), 4, AT).is_empty());
        let later = AT + ASK_KEPT;
        assert!(
            book.pass(&Count::default(), &HashSet::new(), 4, later)
                .is_empty(),
            "a step that stopped asking holds no room"
        );
    }

    #[test]
    fn a_coordinator_change_drops_the_asks_and_the_steps_asking_again_are_granted_once() {
        let mut old = Book::default();
        old.ask(ask("wake", AskKind::Wake, 4));
        old.ask(ask("claim", AskKind::Claim, 4));
        old.drop_all();
        assert!(
            old.pass(&Count::default(), &HashSet::new(), 8, AT)
                .is_empty(),
            "the asks went with the role"
        );
        let mut new = Book::default();
        for _ in 0..2 {
            assert!(!granted(&new.ask(ask("wake", AskKind::Wake, 4))));
            assert!(!granted(&new.ask(ask("claim", AskKind::Claim, 4))));
        }
        let given = new.pass(&Count::default(), &HashSet::new(), 8, AT);
        assert_eq!(keys(&given), ["wake", "claim"]);
        for _ in 0..2 {
            assert!(granted(&new.ask(ask("wake", AskKind::Wake, 4))));
            assert!(granted(&new.ask(ask("claim", AskKind::Claim, 4))));
        }
        let again = new.pass(
            &Count::default(),
            &HashSet::new(),
            8,
            AT + Duration::from_secs(10),
        );
        assert!(again.is_empty(), "each step is granted once: {again:?}");
    }

    #[test]
    fn a_split_fleet_whose_sides_each_grant_grants_nothing_more_until_the_count_is_under_the_limit()
    {
        let mut left = Book::default();
        let mut right = Book::default();
        left.ask(ask(
            &format!("foundry:{RUN}:build:create:1"),
            AskKind::Claim,
            4,
        ));
        right.ask(ask(
            &format!("foundry:{OTHER}:build:create:1"),
            AskKind::Claim,
            4,
        ));
        assert_eq!(
            left.pass(&Count::default(), &HashSet::new(), 4, AT).len(),
            1
        );
        assert_eq!(
            right.pass(&Count::default(), &HashSet::new(), 4, AT).len(),
            1
        );
        let records = [
            host_run(RUN, Some("wsp_1"), json!({ "create": 1 })),
            host_run(OTHER, Some("wsp_2"), json!({ "create": 1 })),
        ];
        let both = Count::read(
            &records,
            Some(&[
                listed("wsp_1", Power::Running),
                listed("wsp_2", Power::Running),
            ]),
        );
        let settled: HashSet<String> = [
            format!("foundry:{RUN}:build:create:1"),
            format!("foundry:{OTHER}:build:create:1"),
        ]
        .into();
        for book in [&mut left, &mut right] {
            book.ask(ask("wake", AskKind::Wake, 4));
        }
        for n in 1..=3 {
            let now = AT + GRANT_LAPSE * n;
            for book in [&mut left, &mut right] {
                assert!(
                    book.pass(&both, &settled, 4, now).is_empty(),
                    "over the limit after the sides met"
                );
                book.ask(ask("wake", AskKind::Wake, 4));
            }
        }
        let one_asleep = Count::read(
            &records,
            Some(&[
                listed("wsp_1", Power::Asleep),
                listed("wsp_2", Power::Running),
            ]),
        );
        let now = AT + GRANT_LAPSE * 4;
        assert!(
            left.pass(&one_asleep, &settled, 4, now).is_empty(),
            "at the limit, not under it"
        );
        left.ask(ask("wake", AskKind::Wake, 4));
        let both_asleep = Count::read(
            &records,
            Some(&[
                listed("wsp_1", Power::Asleep),
                listed("wsp_2", Power::Asleep),
            ]),
        );
        let now = AT + GRANT_LAPSE * 5;
        assert_eq!(keys(&left.pass(&both_asleep, &settled, 4, now)), ["wake"]);
    }

    #[test]
    fn a_granted_call_once_sent_counts_by_its_call_until_settled_then_by_power() {
        let mut book = Book::default();
        let key = format!("foundry:{RUN}:build:start:1:1");
        book.ask(ask(&key, AskKind::Wake, 4));
        assert_eq!(
            book.pass(&Count::default(), &HashSet::new(), 4, AT).len(),
            1
        );
        let records = [host_run(
            RUN,
            Some("wsp_1"),
            json!({ "create": 1, "start:1": 1 }),
        )];
        let asleep = Count::read(&records, Some(&[listed("wsp_1", Power::Asleep)]));
        assert!(asleep.calls.contains_key(&key));
        let later = AT + GRANT_LAPSE + Duration::from_secs(1);
        book.ask(ask("claim", AskKind::Claim, 4));
        let created: HashSet<String> = [format!("foundry:{RUN}:build:create:1")].into();
        assert!(
            book.pass(&asleep, &created, 4, later).is_empty(),
            "an unsettled start counts whatever the listing says"
        );
        book.ask(ask("claim", AskKind::Claim, 4));
        let created = format!("foundry:{RUN}:build:create:1");
        assert!(
            book.pass(&asleep, &[key.clone(), created].into(), 4, later)
                .iter()
                .any(|g| g.key == "claim"),
            "a settled start of a workspace asleep counts nothing"
        );
    }

    #[test]
    fn the_count_reads_only_foundrys_workspaces_and_a_record_gone_from_the_listing_as_stopped() {
        let records = [
            host_run(RUN, Some("wsp_1"), json!({ "create": 1, "start:2": 3 })),
            host_run(OTHER, None, json!({ "create": 2 })),
        ];
        let count = Count::read(
            &records,
            Some(&[
                listed("wsp_1", Power::Running),
                listed("wsp_outside", Power::Running),
            ]),
        );
        let placed: Vec<(&str, Power)> = count
            .workspaces
            .iter()
            .map(|w| (w.workspace.as_str(), w.power))
            .collect();
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(placed[0].1, Power::Running);
        let sent: HashSet<String> = count.calls.keys().cloned().collect();
        for key in [
            format!("foundry:{RUN}:build:create:1"),
            format!("foundry:{RUN}:build:start:2:3"),
            format!("foundry:{OTHER}:build:create:2"),
        ] {
            assert!(sent.contains(&key), "{key} in {sent:?}");
        }
        let gone = Count::read(&records[..1], Some(&[]));
        assert_eq!(gone.workspaces[0].power, Power::Stopped);
        let unread = Count::read(&records[..1], None);
        assert_eq!(unread.workspaces[0].power, Power::Unknown);
    }

    #[test]
    fn with_no_listing_a_workspace_whose_stop_is_asked_counts_by_what_vims_shows() {
        use crate::factory::vims::{FakeVims, Reply};
        let records = [
            host_run(RUN, Some("wsp_1"), json!({ "create": 1, "stop": 1 })),
            host_run(OTHER, Some("wsp_2"), json!({ "create": 1 })),
        ];
        let fake = FakeVims::new();
        fake.when(
            "show",
            "wsp_1",
            Reply::ok(r#"{"workspace":{"id":"wsp_1","status":"Stopped"}}"#),
        );
        let mut count = Count::read(&records, None);
        count.show_ending(&fake);
        let powers: Vec<Power> = count.workspaces.iter().map(|w| w.power).collect();
        assert_eq!(powers, [Power::Stopped, Power::Unknown]);
        assert_eq!(
            fake.calls().len(),
            1,
            "only the stopping workspace is shown"
        );
        let fake = FakeVims::new();
        fake.on("show", Reply::refused("NOT_FOUND", "gone"));
        let mut count = Count::read(&records[..1], None);
        count.show_ending(&fake);
        assert_eq!(count.workspaces[0].power, Power::Stopped);
        let fake = FakeVims::new();
        fake.on("show", Reply::exit(1, "", "boom"));
        let mut count = Count::read(&records[..1], None);
        count.show_ending(&fake);
        assert_eq!(count.workspaces[0].power, Power::Unknown);
        let fake = FakeVims::new();
        let mut listed = Count::read(&records[..1], Some(&[listed("wsp_1", Power::Running)]));
        listed.show_ending(&fake);
        assert!(fake.calls().is_empty(), "a listed power needs no show");
    }

    #[test]
    fn a_workspace_whose_power_is_unknown_this_pass_counts_as_it_last_counted() {
        let records = [host_run(RUN, Some("wsp_1"), json!({ "create": 1 }))];
        let mut book = Book::default();
        book.pass(
            &Count::read(&records, Some(&[listed("wsp_1", Power::Asleep)])),
            &HashSet::new(),
            4,
            AT,
        );
        book.ask(ask("wake", AskKind::Wake, 4));
        let unread = Count::read(&records, None);
        let settled: HashSet<String> = [format!("foundry:{RUN}:build:create:1")].into();
        assert_eq!(
            keys(&book.pass(&unread, &settled, 4, AT + Duration::from_secs(10))),
            ["wake"]
        );
    }

    #[test]
    fn a_new_book_counts_a_start_in_the_records_that_has_not_settled_whatever_granted_it() {
        let records = [host_run(
            RUN,
            Some("wsp_1"),
            json!({ "create": 1, "start:1": 1 }),
        )];
        let asleep = Count::read(&records, Some(&[listed("wsp_1", Power::Asleep)]));
        let created: HashSet<String> = [format!("foundry:{RUN}:build:create:1")].into();
        let mut book = Book::default();
        book.ask(ask("claim", AskKind::Claim, 4));
        assert!(
            book.pass(&asleep, &created, 4, AT).is_empty(),
            "the start under way counts though the listing shows the workspace asleep"
        );
        let both: HashSet<String> = [
            format!("foundry:{RUN}:build:create:1"),
            format!("foundry:{RUN}:build:start:1:1"),
        ]
        .into();
        book.ask(ask("claim", AskKind::Claim, 4));
        assert_eq!(
            keys(&book.pass(&asleep, &both, 4, AT + Duration::from_secs(10))),
            ["claim"]
        );
    }

    #[test]
    fn a_claims_grant_passes_to_the_create_of_its_projects_build_and_counts_once() {
        let claim = claim_key("acme/widgets", 1);
        let create = format!("foundry:{OTHER_REPO_RUN}:build:create:1");
        let mut book = Book::default();
        book.ask(ask(&claim, AskKind::Claim, 4));
        assert_eq!(
            keys(&book.pass(&Count::default(), &HashSet::new(), 4, AT)),
            [claim.as_str()]
        );
        assert!(granted(&book.ask(ask(&claim, AskKind::Claim, 4))));
        let elsewhere = format!("foundry:{RUN}:build:create:1");
        assert!(
            !granted(&book.ask(ask(&elsewhere, AskKind::Claim, 4))),
            "another project's create takes no claim of this one"
        );
        assert!(granted(&book.ask(ask(&create, AskKind::Claim, 4))));
        assert!(
            !granted(&book.ask(ask(&claim, AskKind::Claim, 4))),
            "the claim's grant went to the create"
        );
        let records = [host_run(
            OTHER_REPO_RUN,
            Some("wsp_9"),
            json!({ "create": 1 }),
        )];
        let running = Count::read(&records, Some(&[listed("wsp_9", Power::Running)]));
        book.ask(ask("wake", AskKind::Wake, 4));
        let given = book.pass(&running, &HashSet::new(), 8, AT + Duration::from_secs(10));
        assert_eq!(
            keys(&given),
            ["wake"],
            "the build counts once, by its create"
        );
    }

    #[test]
    fn a_claims_grant_passes_to_its_create_whatever_the_case_of_the_repo() {
        let claim = claim_key("Acme/Widgets", 1);
        let mut book = Book::default();
        book.ask(ask(&claim, AskKind::Claim, 4));
        book.pass(&Count::default(), &HashSet::new(), 4, AT);
        let create = format!("foundry:{OTHER_REPO_RUN}:build:create:1");
        assert!(granted(&book.ask(ask(&create, AskKind::Claim, 4))));
    }

    #[test]
    fn a_grant_whose_call_is_the_records_own_attempt_is_kept() {
        let key = format!("foundry:{RUN}:build:start:1:1");
        let mut book = Book::default();
        book.ask(ask(&key, AskKind::Wake, 4));
        book.pass(&Count::default(), &HashSet::new(), 4, AT);
        let records = [host_run(
            RUN,
            Some("wsp_1"),
            json!({ "create": 1, "start:1": 1 }),
        )];
        let count = Count::read(&records, Some(&[listed("wsp_1", Power::Asleep)]));
        assert!(!count.moved_past(&key));
        book.pass(&count, &HashSet::new(), 4, AT + Duration::from_secs(10));
        assert!(book.in_flight(AT + Duration::from_secs(10)).contains(&key));
    }

    #[test]
    fn a_grant_not_yet_read_by_its_step_does_not_lapse_until_its_ask_would() {
        let mut book = Book::default();
        book.ask(ask("wake", AskKind::Wake, 4));
        book.pass(&Count::default(), &HashSet::new(), 4, AT);
        let late = AT + GRANT_LAPSE + Duration::from_secs(5);
        book.ask(ask("claim", AskKind::Claim, 4));
        assert!(
            book.pass(&Count::default(), &HashSet::new(), 4, late)
                .is_empty(),
            "the unread grant still holds its room"
        );
        assert!(
            granted(&book.ask(ask("wake", AskKind::Wake, 4))),
            "a step asking again after the lapse still finds its grant"
        );
        let after = late + GRANT_LAPSE;
        book.ask(ask("claim", AskKind::Claim, 4));
        assert_eq!(
            keys(&book.pass(&Count::default(), &HashSet::new(), 4, after)),
            ["claim"],
            "read and never sent, it lapses 60 s after its step read it"
        );
        assert!(!granted(&book.ask(ask("wake", AskKind::Wake, 4))));
    }

    #[test]
    fn a_read_grant_no_record_holds_lapses_and_a_later_ask_waits_again() {
        let mut book = Book::default();
        book.ask(ask("gone", AskKind::Gate, 4));
        book.pass(&Count::default(), &HashSet::new(), 4, AT);
        assert!(granted(&book.ask(ask("gone", AskKind::Gate, 4))));
        let full = Count::read(
            &[host_run(RUN, Some("wsp_1"), json!({ "create": 1 }))],
            Some(&[listed("wsp_1", Power::Running)]),
        );
        let settled: HashSet<String> = [format!("foundry:{RUN}:build:create:1")].into();
        book.pass(&full, &settled, 4, AT + GRANT_LAPSE);
        assert!(!granted(&book.ask(ask("gone", AskKind::Gate, 4))));
    }

    #[test]
    fn an_ask_that_fits_with_nothing_ahead_of_it_is_granted_at_once_after_a_pass() {
        let mut book = Book::default();
        book.pass(&Count::default(), &HashSet::new(), 8, AT);
        assert!(granted(&book.ask(ask("wake", AskKind::Wake, 4))));
        book.ask(ask("big", AskKind::Wake, 8));
        assert!(
            !granted(&book.ask(ask("claim", AskKind::Claim, 4))),
            "a claim waits behind a wake that does not fit"
        );
        assert!(
            book.pass(
                &Count::default(),
                &HashSet::new(),
                8,
                AT + Duration::from_secs(10)
            )
            .is_empty(),
            "the wake granted at once is counted, so the big one still does not fit"
        );
    }

    #[test]
    fn a_retry_under_its_next_attempt_takes_its_steps_grant_before_the_next_pass() {
        let create = |attempt: u32| format!("foundry:{RUN}:build:create:{attempt}");
        let mut book = Book::default();
        book.ask(ask(&create(1), AskKind::Resume, 4));
        book.ask(ask("claim", AskKind::Claim, 4));
        assert_eq!(
            keys(&book.pass(&Count::default(), &HashSet::new(), 8, AT)),
            [create(1).as_str(), "claim"]
        );
        assert!(granted(&book.ask(ask(&create(1), AskKind::Resume, 4))));
        assert!(
            granted(&book.ask(ask(&create(2), AskKind::Resume, 4))),
            "Vims refused create/1, so its grant passes to create/2"
        );
        assert!(
            !granted(&book.ask(ask(&create(1), AskKind::Resume, 4))),
            "the grant moved on with the retry"
        );
        assert!(
            book.pass(
                &Count::default(),
                &HashSet::new(),
                8,
                AT + Duration::from_secs(10)
            )
            .is_empty(),
            "create/2's grant and the claim's still hold all 8"
        );
        assert!(
            !granted(&book.ask(ask(&create(3), AskKind::Resume, 8))),
            "a retry that needs more than the grant holds is counted afresh"
        );
    }

    #[test]
    fn the_power_last_known_is_kept_only_for_the_workspaces_still_counted() {
        let records = [host_run(RUN, Some("wsp_1"), json!({ "create": 1 }))];
        let settled: HashSet<String> = [format!("foundry:{RUN}:build:create:1")].into();
        let mut book = Book::default();
        book.ask(ask("wake", AskKind::Wake, 4));
        let listed_running = [listed("wsp_1", Power::Running)];
        book.pass(
            &Count::read(&records, Some(&listed_running)),
            &settled,
            8,
            AT,
        );
        assert_eq!(book.last.len(), 1);
        book.ask(ask("wake", AskKind::Wake, 4));
        book.pass(
            &Count::read(&[], Some(&[])),
            &HashSet::new(),
            8,
            AT + Duration::from_secs(10),
        );
        assert!(book.last.is_empty(), "{:?}", book.last);
    }

    #[test]
    fn a_start_is_settled_by_a_later_pause_or_a_stop_or_removal_asked() {
        let start = format!("foundry:{RUN}:build:start:1:1");
        let create = format!("foundry:{RUN}:build:create:1");
        let read = |attempts| Count::read(&[host_run(RUN, Some("wsp_1"), attempts)], None);
        let waking = read(json!({ "create": 1, "pause:1": 1, "start:1": 1 }));
        assert!(!waking.done.contains(&start), "{:?}", waking.done);
        let paused_since = read(json!({ "create": 1, "start:1": 1, "pause:2": 1 }));
        assert!(
            paused_since.done.contains(&start),
            "{:?}",
            paused_since.done
        );
        for ending in ["stop", "remove"] {
            let mut attempts = json!({ "create": 1, "start:1": 1 });
            attempts[ending] = json!(1);
            let ended = read(attempts);
            assert!(ended.done.contains(&start), "{ending}: {:?}", ended.done);
            assert!(ended.done.contains(&create), "{ending}: {:?}", ended.done);
        }
        let asleep = [listed("wsp_1", Power::Asleep)];
        let records = [host_run(
            RUN,
            Some("wsp_1"),
            json!({ "create": 1, "pause:1": 1, "start:1": 1 }),
        )];
        let mut book = Book::default();
        book.ask(ask("claim", AskKind::Claim, 4));
        assert!(
            book.pass(
                &Count::read(&records, Some(&asleep)),
                &[create].into(),
                4,
                AT
            )
            .is_empty(),
            "the start after pause:1 is under way though the listing shows it asleep"
        );
    }

    #[test]
    fn a_count_with_no_listing_names_why_when_room_is_short() {
        let records = [host_run(RUN, Some("wsp_1"), json!({ "create": 1 }))];
        let mut unread = Count::read(&records, None);
        unread.unlisted = Some("the acting coordinator holds no Vims token".into());
        let settled: HashSet<String> = [format!("foundry:{RUN}:build:create:1")].into();
        let mut book = Book::default();
        book.ask(ask("wake", AskKind::Wake, 4));
        book.pass(&unread, &settled, 4, AT);
        let why = book.ask(ask("wake", AskKind::Wake, 4)).reason.unwrap();
        assert!(why.contains("4 of 4 vCPU"), "{why}");
        assert!(why.contains("holds no Vims token"), "{why}");
    }

    #[test]
    fn an_unsized_workspace_is_sized_by_what_its_template_gives_else_at_the_limit() {
        let mut record = host_run(RUN, Some("wsp_1"), json!({ "create": 1 }));
        let HostRunBody::Vims(vims) = &mut record.body;
        vims.workspaces[0].vcpu = None;
        let mut count = Count::read(std::slice::from_ref(&record), None);
        count.size_unsized(|_, _| Some(8), 16);
        assert_eq!(count.workspaces[0].vcpu, 8);
        assert_eq!(count.calls[&format!("foundry:{RUN}:build:create:1")].1, 8);
        let mut count = Count::read(&[record], None);
        count.size_unsized(|_, _| None, 16);
        assert_eq!(
            count.workspaces[0].vcpu, 16,
            "an unknown size never under-counts"
        );
    }

    #[test]
    fn with_no_vims_token_settle_keeps_an_unmade_create_open_and_unsure() {
        let create = format!("foundry:{RUN}:build:create:1");
        let mut count = Count::read(&[host_run(RUN, None, json!({ "create": 1 }))], None);
        assert!(count.unmade.contains(&create));
        let evident = count.settle(None, &HashSet::new(), &HashSet::new());
        assert!(evident.is_empty(), "{evident:?}");
        assert!(count.calls.contains_key(&create), "{:?}", count.calls);
        assert!(count.unsure.contains(&create), "{:?}", count.unsure);
    }

    mod vims_key_rule {
        use super::*;

        #[test]
        fn a_build_whose_key_names_its_run_by_hash_reads_no_repo_and_still_counts_from_its_record()
        {
            let long = format!("acme__{}__7__1", "w".repeat(100));
            let run: RunId = long.parse().unwrap();
            let create = key(&run, Role::Build, &Step::Create, 1);
            assert_eq!(
                create,
                "foundry:hff9e0319fa4e054d15bfefb32298c1d6:build:create:1"
            );
            assert_eq!(build_create_repo(&create), None);
            let records = [host_run(&long, Some("wsp_9"), json!({ "create": 1 }))];
            let count = Count::read(&records, Some(&[listed("wsp_9", Power::Running)]));
            assert!(count.calls.contains_key(&create), "{:?}", count.calls);
            assert_eq!(count.workspaces.len(), 1);
            let mut book = Book::default();
            book.ask(ask("wake", AskKind::Wake, 4));
            assert!(
                book.pass(&count, &HashSet::new(), 4, AT).is_empty(),
                "the build named by hash holds its room"
            );
            assert_eq!(
                keys(&book.pass(&count, &HashSet::new(), 8, AT + Duration::from_secs(10))),
                ["wake"]
            );
        }
    }

    mod vims_key_rule_per_step {
        use super::*;

        #[test]
        fn a_retry_whose_attempt_gains_a_digit_is_the_same_step_and_takes_its_grant() {
            let run = RunId::new(&format!("o/{}", "r".repeat(96)), 7, 1).unwrap();
            let create = |attempt| key(&run, Role::Build, &Step::Create, attempt);
            assert_eq!(
                attempt_of(&create(9)).map(|(step, _)| step),
                attempt_of(&create(10)).map(|(step, _)| step)
            );
            let mut book = Book::default();
            book.ask(ask(&create(9), AskKind::Resume, 4));
            book.ask(ask("claim", AskKind::Claim, 4));
            assert_eq!(
                keys(&book.pass(&Count::default(), &HashSet::new(), 8, AT)),
                [create(9).as_str(), "claim"]
            );
            assert!(granted(&book.ask(ask(&create(10), AskKind::Resume, 4))));
            assert!(
                !granted(&book.ask(ask(&create(9), AskKind::Resume, 4))),
                "the grant moved on to attempt 10"
            );
        }
    }

    mod idle_book {
        use super::*;

        #[test]
        fn an_ask_after_the_count_is_forgotten_waits_for_the_first_pass_and_is_kept_by_it() {
            let mut book = Book::default();
            book.pass(&Count::default(), &HashSet::new(), 8, AT);
            book.forget_count();
            let reply = book.ask(ask("wake", AskKind::Wake, 4));
            assert!(!granted(&reply), "no grant at once: {reply:?}");
            assert_eq!(reply.reason.as_deref(), Some(FIRST_PASS));
            let later = AT + ASK_KEPT + Duration::from_secs(80);
            assert_eq!(
                keys(&book.pass(&Count::default(), &HashSet::new(), 8, later)),
                ["wake"]
            );
        }
    }
}
