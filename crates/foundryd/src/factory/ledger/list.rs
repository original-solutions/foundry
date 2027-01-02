//! Listing the runs in the ledger.
//!
//! The runner's `src/ledger/listRuns.ts`, and `nextAttempt` of its `runId.ts`, over the
//! store. A run is listed once it has an event. The runner lists runs oldest first by the
//! wall-clock time of each run's first line; nothing here orders by wall-clock time, so runs
//! are listed by run id: the repo, then the issue and the attempt as numbers. A run whose
//! events the store holds but this build cannot read is still listed, flagged `unreadable`,
//! after the others, unless it has a `finished` event.
//!
//! The runner's progress read (`runner/progress.ts`, `Seen`) is not ported yet; the few facts
//! of it a listing needs are read here, by the runner's rules.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use foundry_proto::factory::{IssueKey, RunEvent, RunId};

use super::Ledger;
use super::events::{Event, PrEnd, names};
use super::read::events;
use super::steps::{Reported, Step};
use crate::factory::lifecycle::State;
use crate::lock::lock;
use crate::store::{Store, StoreError};

impl Ledger {
    /// [`runs`] of the ledger's store.
    pub fn runs(&self, repo: &str) -> Result<Vec<RunInfo>, StoreError> {
        let key = repo.to_ascii_lowercase();
        let revision = self.lock().revision()?;
        {
            let cache = lock(&self.cache);
            if let Some(hit) = cache.at(revision).and_then(|c| c.runs.get(&key)) {
                return Ok(hit.clone());
            }
        }
        let listed = runs_with_events(&self.store, repo)?;
        if !listed.has_unreadable && self.lock().revision()? == revision {
            let mut cache = lock(&self.cache);
            let cache = cache.at_mut(revision);
            cache.runs.insert(key, listed.runs.clone());
            cache.events.extend(listed.events);
        }
        Ok(listed.runs)
    }

    /// [`issue_runs`] of the ledger's store.
    pub fn issue_runs(&self, repo: &str, issue: IssueKey) -> Result<Vec<RunInfo>, StoreError> {
        issue_runs(&self.store, repo, issue)
    }

    /// [`next_attempt`] of the ledger's store.
    pub fn next_attempt(&self, repo: &str, issue: IssueKey) -> Result<u32, StoreError> {
        next_attempt(&self.lock(), repo, issue)
    }

    /// [`summaries`] of the ledger's store.
    pub fn summaries(&self, repo: &str) -> Result<Vec<RunSummary>, StoreError> {
        summaries(&self.store, repo)
    }

    /// [`run_summaries`] of the ledger's store.
    pub fn run_summaries(&self, ids: &BTreeSet<RunId>) -> Vec<RunSummary> {
        run_summaries(&self.store, ids)
    }
}

/// The longest reason a summary carries, in characters.
pub const REASON_MAX_CHARS: usize = 300;

/// One unfinished run as the pass sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunInfo {
    pub id: RunId,
    /// The `to` of the last `state_changed`; `None` before any, or for a state this build does
    /// not know.
    pub state: Option<State>,
    /// The run's events could not be read, so the rest is not known.
    pub unreadable: bool,
    /// The run records what approved it or the session it launched. A run with neither can
    /// never launch one.
    pub confirmed: bool,
    /// A session may be running for it: the run records a launched session, or a launch that
    /// was sent.
    pub session: bool,
    /// The session's work is done and waits for the gate: its pull request is reported, and any
    /// forward since was refused at every try, or had a `turn-read` recorded right after it.
    pub pr_reported: bool,
    /// The base branch the run's newest launch that names one recorded.
    pub base: Option<String>,
}

/// Whether a run holds one of the machine's run slots: it is confirmed, not finished and not
/// waiting on a pull request (`pr-open`, or reported and waiting for the gate). A run whose
/// events cannot be read counts. Finished runs are not listed.
pub fn holds_slot(run: &RunInfo) -> bool {
    run.unreadable || (run.confirmed && run.state != Some(State::PrOpen) && !run.pr_reported)
}

/// What a listing reads of a run's events, by the runner's progress rules.
#[derive(Default)]
struct Facts {
    state: Option<State>,
    approved: bool,
    thread: bool,
    launch_sent: bool,
    reported: Reported,
    base: Option<String>,
    finished: bool,
}

impl Facts {
    fn of(events: &[RunEvent]) -> Self {
        let mut facts = Facts::default();
        for event in events {
            let decoded = || Event::from_parts(&event.event, &event.data);
            match event.event.as_str() {
                names::STEP_CHANGED => {
                    let Some(Event::StepChanged { step }) = decoded() else {
                        continue;
                    };
                    let step = Step::parse(&step);
                    facts.reported.step(&step);
                    match step {
                        Step::Approved { .. } => facts.approved = true,
                        Step::LaunchSending | Step::LaunchSendingResumed { .. } => {
                            facts.launch_sent = true;
                        }
                        _ => {}
                    }
                }
                names::STATE_CHANGED => {
                    let to = match decoded() {
                        Some(Event::StateChanged { to, .. }) => Some(to),
                        _ => None,
                    };
                    facts.state = to;
                    if to == Some(State::Building) {
                        facts.reported.cleared();
                    }
                }
                names::SESSION_LAUNCHED => {
                    facts.reported.launched();
                    if let Some(Event::SessionLaunched { base, .. }) = decoded() {
                        facts.thread = true;
                        if let Some(base) = base {
                            facts.base = Some(base);
                        }
                    }
                }
                names::PR_OPENED => {
                    if let Some(Event::PrOpened { .. }) = decoded() {
                        facts.reported.opened(event.ms);
                    }
                }
                names::GATE_SENT_BACK => facts.reported.cleared(),
                names::FINISHED => facts.finished = true,
                _ => {}
            }
        }
        facts
    }

    fn info(self, id: RunId) -> RunInfo {
        RunInfo {
            id,
            state: self.state,
            unreadable: false,
            confirmed: self.approved || self.thread,
            session: self.thread || self.launch_sent,
            pr_reported: self.reported.ms().is_some(),
            base: self.base,
        }
    }
}

/// A run whose events could not be read.
fn unreadable(id: RunId) -> RunInfo {
    RunInfo {
        id,
        state: None,
        unreadable: true,
        confirmed: false,
        session: false,
        pr_reported: false,
        base: None,
    }
}

/// The unfinished runs among `ids`, unreadable ones last. `read` gives each run's events, or
/// `None` for a finished run, whose events are then never read, as the runner reads only a
/// finished file's tail.
fn unfinished(
    ids: Vec<RunId>,
    read: impl Fn(&RunId) -> Result<Option<Vec<RunEvent>>, StoreError>,
) -> ListedRuns {
    let (mut readable, mut rest, mut events) = (Vec::new(), Vec::new(), Vec::new());
    for id in ids {
        match read(&id) {
            Ok(None) => {}
            Ok(Some(read)) => {
                readable.push(Facts::of(&read).info(id.clone()));
                events.push((id, read));
            }
            Err(error) => {
                tracing::warn!(run = %id, %error, "a run whose events cannot be read is listed as unreadable");
                rest.push(unreadable(id));
            }
        }
    }
    let has_unreadable = !rest.is_empty();
    readable.extend(rest);
    ListedRuns {
        runs: readable,
        events,
        has_unreadable,
    }
}

/// Every run of `repo` (`owner/name`, in any case) that is not finished, in run id order, with
/// any whose events cannot be read last.
///
/// The store's lock is shared by the whole daemon and a repo's history only grows, so a listing
/// takes it for one read at a time: the run ids, then each run's events. Each run's events are
/// read whole under one lock; a run that gains an event or first appears after its read is
/// seen as it is by the next listing. The same holds for [`issue_runs`] and [`summaries`].
///
/// Finished runs are left out by one query read with the run ids, and each other run is asked
/// again under its own lock, so a finished run's events are never read. A run whose rows
/// cannot be read, for the question or for its events, is listed as unreadable on its own.
pub fn runs(store: &Mutex<Store>, repo: &str) -> Result<Vec<RunInfo>, StoreError> {
    Ok(runs_with_events(store, repo)?.runs)
}

struct ListedRuns {
    runs: Vec<RunInfo>,
    events: Vec<(RunId, Vec<RunEvent>)>,
    has_unreadable: bool,
}

fn runs_with_events(store: &Mutex<Store>, repo: &str) -> Result<ListedRuns, StoreError> {
    let pending = {
        let st = lock(store);
        not_finished(&st, st.runs_of(repo)?, repo)?
    };
    Ok(unfinished(pending, |id| unless_finished(&lock(store), id)))
}

pub fn unfinished_events(
    store: &Mutex<Store>,
    repo: &str,
) -> Result<Vec<(RunId, Vec<RunEvent>)>, StoreError> {
    Ok(runs_with_events(store, repo)?.events)
}

pub fn standing_events(
    store: &Mutex<Store>,
    repo: &str,
) -> Result<Vec<(RunId, Vec<RunEvent>)>, StoreError> {
    let (ids, finished) = {
        let st = lock(store);
        (
            st.runs_of(repo)?,
            st.first_event_text(repo, names::FINISHED, "pr_end")?,
        )
    };
    let mut latest: BTreeMap<IssueKey, u32> = BTreeMap::new();
    for id in &ids {
        let held = latest.entry(id.issue()).or_default();
        *held = (*held).max(id.attempt());
    }
    let mut standing = Vec::new();
    for id in ids {
        if let Some(pr_end) = finished.get(&id)
            && (pr_end.is_some() || latest.get(&id.issue()) != Some(&id.attempt()))
        {
            continue;
        }
        let held = events(&lock(store), &id)?;
        if !held.iter().any(ended_its_pull_request) {
            standing.push((id, held));
        }
    }
    Ok(standing)
}

fn ended_its_pull_request(event: &RunEvent) -> bool {
    event.event == names::FINISHED && !event.data["pr_end"].is_null()
}

fn not_finished(store: &Store, ids: Vec<RunId>, repo: &str) -> Result<Vec<RunId>, StoreError> {
    let finished = store.runs_with_event(repo, names::FINISHED)?;
    Ok(ids
        .into_iter()
        .filter(|id| !finished.contains(id))
        .collect())
}

/// The events of `run`, or `None` when it has a `finished` event, read under one lock.
fn unless_finished(store: &Store, run: &RunId) -> Result<Option<Vec<RunEvent>>, StoreError> {
    if store.run_has_event(run, names::FINISHED)? {
        return Ok(None);
    }
    events(store, run).map(Some)
}

/// The unfinished runs of `issue` in `repo`, as [`runs`] lists them. Only that issue's runs
/// are read.
pub fn issue_runs(
    store: &Mutex<Store>,
    repo: &str,
    issue: IssueKey,
) -> Result<Vec<RunInfo>, StoreError> {
    let pending = lock(store).runs_of_issue(repo, issue)?;
    Ok(unfinished(pending, |id| unless_finished(&lock(store), id)).runs)
}

/// The attempt number for a new run of `issue` in `repo`: one past the highest attempt the
/// ledger holds, never above the largest, or 1 when there is none.
pub fn next_attempt(store: &Store, repo: &str, issue: IssueKey) -> Result<u32, StoreError> {
    let highest = store
        .runs_of_issue(repo, issue)?
        .into_iter()
        .map(|id| id.attempt())
        .max();
    Ok(highest.map_or(1, |attempt| attempt.saturating_add(1)))
}

/// A run in one row, as the runner's `runs list` shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSummary {
    pub id: RunId,
    /// The first event's `ts`.
    pub started_ts: Option<String>,
    /// The name of the last event.
    pub last_event: Option<String>,
    /// The issue title the run's first `session_launched` recorded: `None` when that event has
    /// none, or before the run launched.
    pub title: Option<String>,
    /// Why the run waits for a person: the `reason` of the newest `stuck` while its last state
    /// is `stuck`, the `questions` of the newest `questions_posted` while it is `needs-info`.
    /// Cut to [`REASON_MAX_CHARS`] characters.
    pub reason: Option<String>,
    /// The `to` of the last `state_changed`, when this build knows it.
    pub state: Option<State>,
    /// The `step` of the last `step_changed`; `None` before any and for a finished run.
    pub step: Option<String>,
    /// The `finished` event's pull request URL, else the last `pr_opened` URL.
    pub pr_url: Option<String>,
    /// How the run's pull request ended, from the `finished` event.
    pub pr_end: Option<PrEnd>,
    pub finished: bool,
    /// The `finished` event's `total_ms`.
    pub total_ms: Option<u64>,
    pub build_ms: Option<u64>,
    pub ready_ms: Option<u64>,
    /// The run's events could not be read; every other field is empty.
    pub unreadable: bool,
}

impl RunSummary {
    fn unreadable(id: RunId) -> Self {
        Self {
            id,
            started_ts: None,
            last_event: None,
            title: None,
            reason: None,
            state: None,
            step: None,
            pr_url: None,
            pr_end: None,
            finished: false,
            total_ms: None,
            build_ms: None,
            ready_ms: None,
            unreadable: true,
        }
    }

    fn of(id: RunId, events: &[RunEvent]) -> Self {
        let facts = Facts::of(events);
        let decode = |event: &RunEvent| Event::from_parts(&event.event, &event.data);
        let last = |name: &str| {
            events
                .iter()
                .rev()
                .find(|event| event.event == name)
                .and_then(decode)
        };
        let (pr_url, pr_end, total_ms) = match last(names::FINISHED) {
            Some(Event::Finished {
                pr_url,
                pr_end,
                total_ms,
                ..
            }) => (pr_url, pr_end, Some(total_ms)),
            _ => (None, None, None),
        };
        let reason = whole_reason_of(facts.state, events).map(|reason| cap_reason(&reason));
        let last_pr = || {
            events
                .iter()
                .rev()
                .filter(|event| event.event == names::PR_OPENED)
                .find_map(|event| match decode(event) {
                    Some(Event::PrOpened { url, .. }) => Some(url),
                    _ => None,
                })
        };
        let claimed = events
            .iter()
            .find(|event| event.event == names::CLAIMED)
            .map(|event| event.ms);
        let since_claim = |name: &str, reached: &dyn Fn(&Event) -> bool| {
            let at = events
                .iter()
                .filter(|event| event.event == name)
                .find(|event| decode(event).is_some_and(|decoded| reached(&decoded)))?;
            at.ms.checked_sub(claimed?)
        };
        let step = match (facts.finished, last(names::STEP_CHANGED)) {
            (false, Some(Event::StepChanged { step })) => Some(step),
            _ => None,
        };
        Self {
            started_ts: events.first().map(|event| event.ts.clone()),
            last_event: events.last().map(|event| event.event.clone()),
            title: events
                .iter()
                .find(|event| event.event == names::SESSION_LAUNCHED)
                .and_then(decode)
                .and_then(|launched| match launched {
                    Event::SessionLaunched { title, .. } => title,
                    _ => None,
                }),
            reason,
            state: facts.state,
            step,
            pr_url: pr_url.or_else(last_pr),
            pr_end,
            finished: facts.finished,
            total_ms,
            build_ms: since_claim(names::PR_OPENED, &|event| {
                matches!(event, Event::PrOpened { .. })
            }),
            ready_ms: since_claim(names::STATE_CHANGED, &|event| {
                matches!(
                    event,
                    Event::StateChanged {
                        to: State::PrOpen,
                        ..
                    }
                )
            }),
            unreadable: false,
            id,
        }
    }
}

pub(crate) fn whole_reason(events: &[RunEvent]) -> Option<String> {
    whole_reason_of(Facts::of(events).state, events)
}

fn whole_reason_of(state: Option<State>, events: &[RunEvent]) -> Option<String> {
    let last = |name: &str| {
        events
            .iter()
            .rev()
            .find(|event| event.event == name)
            .and_then(|event| Event::from_parts(&event.event, &event.data))
    };
    match state? {
        State::Stuck => match last(names::STUCK)? {
            Event::Stuck { reason, .. } => Some(reason),
            _ => None,
        },
        State::NeedsInfo => match last(names::QUESTIONS_POSTED)? {
            Event::QuestionsPosted { questions } => Some(questions),
            _ => None,
        },
        _ => None,
    }
}

/// `reason` cut to [`REASON_MAX_CHARS`] characters, ending in an ellipsis when cut.
pub(crate) fn cap_reason(reason: &str) -> String {
    if reason.chars().count() <= REASON_MAX_CHARS {
        return reason.to_owned();
    }
    let mut capped: String = reason.chars().take(REASON_MAX_CHARS - 1).collect();
    capped.push('\u{2026}');
    capped
}

/// One summary per run of `repo` (`owner/name`, in any case), finished runs included, in run
/// id order with any whose events cannot be read last.
pub fn summaries(store: &Mutex<Store>, repo: &str) -> Result<Vec<RunSummary>, StoreError> {
    let ids = lock(store).runs_of(repo)?;
    Ok(summaries_of(ids, |id| events(&lock(store), id)))
}

/// One summary per run among `ids`, as [`summaries`] gives them: in run id order, with any whose
/// events cannot be read last. Only those runs' events are read, each under one lock.
pub fn run_summaries(store: &Mutex<Store>, ids: &BTreeSet<RunId>) -> Vec<RunSummary> {
    summaries_of(ids.iter().cloned().collect(), |id| events(&lock(store), id))
}

/// One summary per run among `ids`, each run's events got from `read`, unreadable ones last.
fn summaries_of(
    ids: Vec<RunId>,
    read: impl Fn(&RunId) -> Result<Vec<RunEvent>, StoreError>,
) -> Vec<RunSummary> {
    let (mut readable, mut rest) = (Vec::new(), Vec::new());
    for id in ids {
        match read(&id) {
            Ok(events) => readable.push(RunSummary::of(id, &events)),
            Err(error) => {
                tracing::warn!(run = %id, %error, "a run whose events cannot be read is listed as unreadable");
                rest.push(RunSummary::unreadable(id));
            }
        }
    }
    readable.extend(rest);
    readable
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{PrEnd, RunId};
    use foundry_proto::ids::MachineId;
    use serde_json::json;

    use super::*;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Event, Outcome};
    use crate::factory::ledger::testing::*;
    use crate::factory::lifecycle::State;
    use crate::store::Store;

    fn rid(issue: u64, repo: &str, attempt: u32) -> RunId {
        RunId::new(repo, issue, attempt).unwrap()
    }

    fn softfac(issue: u64) -> RunId {
        rid(issue, "rawphp/softfac", 1)
    }

    fn claimed() -> Event {
        Event::Claimed {
            machine: "m".into(),
            github_user: "u".into(),
        }
    }

    fn moved(from: State, to: State) -> Event {
        Event::StateChanged { from, to }
    }

    fn launched(title: Option<&str>, base: Option<&str>) -> Event {
        Event::SessionLaunched {
            thread_id: "t-1".into(),
            worktree: Some("/wt".into()),
            branch: Some("b".into()),
            model_instance: Some("m".into()),
            model: Some("x".into()),
            model_options: None,
            resumed_from: None,
            base: base.map(str::to_owned),
            title: title.map(str::to_owned),
        }
    }

    fn asked(questions: &str) -> Event {
        Event::QuestionsPosted {
            questions: questions.into(),
        }
    }

    /// A machine's ledger over `store` whose clock starts at `start` and ticks a second a read.
    fn at(store: &Arc<Mutex<Store>>, start: u64) -> Ledger {
        ledger(store, MachineId::random(), 1, ticking(start, 1000))
    }

    /// A run started at `start_ms` whose last state is `to`, finished when `finish`.
    fn run_at(
        store: &Arc<Mutex<Store>>,
        id: &RunId,
        start_ms: u64,
        to: Option<State>,
        finish: bool,
        approved: bool,
    ) -> Ledger {
        let ledger = at(store, start_ms);
        if approved {
            ledger
                .write(id, &step("approved 2026-10-04T10:00:00Z"), &test_cause())
                .unwrap();
        }
        ledger.write(id, &claimed(), &test_cause()).unwrap();
        if let Some(to) = to {
            ledger
                .write(id, &moved(State::Ready, to), &test_cause())
                .unwrap();
        }
        if finish {
            ledger
                .finish(id, Outcome::Stuck, None, None, &test_cause(), None)
                .unwrap();
        }
        ledger
    }

    /// A run event row of `id` by `owner` that holds `record` as it is.
    fn raw_run(dir: &Path, id: &RunId, owner: MachineId, record: &str) {
        let conn = rusqlite::Connection::open(dir.join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES ('run_event', ?1, ?2, 1, ?3)",
            rusqlite::params![format!("{id}/{owner}/1"), owner.to_string(), record],
        )
        .unwrap();
    }

    /// A run event row this build cannot read, as a newer build may leave one.
    fn unreadable_run(dir: &Path, id: &RunId) {
        raw_run(
            dir,
            id,
            MachineId::random(),
            r#"{"kind":"run_event","later":true}"#,
        );
    }

    /// A run event row of `id` by `owner` whose record is not JSON at all.
    fn damaged_run(dir: &Path, id: &RunId, owner: MachineId) {
        raw_run(dir, id, owner, "not json");
    }

    fn standing_ids(store: &Mutex<Store>) -> Vec<RunId> {
        let standing = standing_events(store, "rawphp/softfac").unwrap();
        standing.into_iter().map(|(id, _)| id).collect()
    }

    fn ended(store: &Arc<Mutex<Store>>, id: &RunId, pr_end: Option<PrEnd>) {
        let finished = Event::Finished {
            outcome: Outcome::Stuck,
            total_ms: 1,
            gate_attempts: 1,
            review_cycles: None,
            pr_url: None,
            pr_end,
        };
        at(store, T0).write(id, &finished, &test_cause()).unwrap();
    }

    #[test]
    fn a_stopped_run_stands_until_a_later_attempt_or_its_pull_requests_end() {
        let (_dir, store) = open_store();
        let second = rid(1, "rawphp/softfac", 2);
        for id in [&softfac(1), &second, &softfac(2), &softfac(3), &softfac(4)] {
            run_at(&store, id, T0, Some(State::Building), false, true);
        }
        ended(&store, &softfac(1), None);
        ended(&store, &softfac(2), None);
        ended(&store, &softfac(3), Some(PrEnd::Merged));
        let mut standing = standing_ids(&store);
        standing.sort_by_key(|id| (id.issue(), id.attempt()));
        assert_eq!(standing, [second, softfac(2), softfac(4)]);
    }

    #[test]
    fn a_run_whose_pull_request_ended_is_left_out_without_reading_its_events() {
        let (dir, store) = open_store();
        for id in [&softfac(1), &softfac(2)] {
            run_at(&store, id, T0, Some(State::Building), false, true);
        }
        ended(&store, &softfac(1), Some(PrEnd::Merged));
        unreadable_run(dir.path(), &softfac(1));
        assert_eq!(standing_ids(&store), [softfac(2)]);
    }

    #[test]
    fn a_run_that_cannot_be_read_fails_the_whole_read_of_the_standing_runs() {
        let (dir, store) = open_store();
        run_at(&store, &softfac(1), T0, Some(State::Building), false, true);
        unreadable_run(dir.path(), &softfac(2));
        assert!(standing_events(&store, "rawphp/softfac").is_err());
    }

    fn info(id: RunId, state: Option<State>, confirmed: bool) -> RunInfo {
        RunInfo {
            id,
            state,
            unreadable: false,
            confirmed,
            session: false,
            pr_reported: false,
            base: None,
        }
    }

    fn listed(store: &Arc<Mutex<Store>>, repo: &str) -> Vec<RunInfo> {
        runs(store, repo).unwrap()
    }

    fn summaries_of(store: &Arc<Mutex<Store>>, repo: &str) -> Vec<RunSummary> {
        summaries(store, repo).unwrap()
    }

    // The runner's `listRuns.test.ts`: `listUnfinishedRuns` is `runs`. The cases about the
    // runs directory and reading a file from its ends are the store's now.

    #[test]
    fn an_empty_data_dir_has_no_runs() {
        let (_dir, store) = open_store();
        assert_eq!(listed(&store, "rawphp/softfac"), []);
    }

    #[test]
    fn lists_the_unfinished_runs_in_run_id_order_with_their_state_and_without_the_finished_ones() {
        // The runner's "oldest first", by each run's first wall-clock time. Nothing here orders
        // records by wall-clock time: runs are listed in run id order, the issue and attempt as
        // numbers, so issue 1, started last, is listed first.
        let (_dir, store) = open_store();
        run_at(
            &store,
            &softfac(3),
            T0 + 20_000,
            Some(State::Building),
            false,
            true,
        );
        run_at(
            &store,
            &softfac(1),
            T0 + 90_000,
            Some(State::Triage),
            false,
            true,
        );
        run_at(
            &store,
            &softfac(2),
            T0 + 10_000,
            Some(State::PrOpen),
            true,
            true,
        );
        run_at(&store, &softfac(4), T0 + 30_000, None, false, true);
        assert_eq!(
            listed(&store, "rawphp/softfac"),
            [
                info(softfac(1), Some(State::Triage), true),
                info(softfac(3), Some(State::Building), true),
                info(softfac(4), None, true),
            ]
        );
    }

    #[test]
    fn a_run_that_ended_in_needs_info_is_not_listed() {
        let (_dir, store) = open_store();
        run_at(&store, &softfac(5), T0, Some(State::NeedsInfo), true, true);
        assert_eq!(listed(&store, "rawphp/softfac"), []);
    }

    #[test]
    fn the_ledgers_listings_lock_the_store_for_each_run_not_for_the_whole_listing() {
        // The store's lock is shared by the whole daemon, and a repo's history only grows, so
        // a listing takes the lock for one read at a time. The warning for an unreadable run
        // is logged between two reads, so the lock must be free when it is.
        let (dir, store) = open_store();
        let ledger = run_at(&store, &softfac(1), T0, Some(State::Building), false, true);
        unreadable_run(dir.path(), &softfac(2));
        run_at(&store, &softfac(3), T0, Some(State::Building), false, true);
        let (warned, locked) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let probe = {
            let (store, warned, locked) = (store.clone(), warned.clone(), locked.clone());
            move || {
                warned.fetch_add(1, Ordering::SeqCst);
                if store.try_lock().is_err() {
                    locked.fetch_add(1, Ordering::SeqCst);
                }
                std::io::sink()
            }
        };
        let _capture = tracing::subscriber::set_default(
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::WARN)
                .with_writer(probe)
                .finish(),
        );
        assert_eq!(ledger.runs("rawphp/softfac").unwrap().len(), 3);
        assert_eq!(
            ledger.issue_runs("rawphp/softfac", 2.into()).unwrap().len(),
            1
        );
        assert_eq!(ledger.summaries("rawphp/softfac").unwrap().len(), 3);
        // The functions over the store itself list the same way.
        assert_eq!(runs(&store, "rawphp/softfac").unwrap().len(), 3);
        assert_eq!(
            issue_runs(&store, "rawphp/softfac", 2.into())
                .unwrap()
                .len(),
            1
        );
        assert_eq!(summaries(&store, "rawphp/softfac").unwrap().len(), 3);
        assert_eq!(warned.load(Ordering::SeqCst), 6);
        assert_eq!(locked.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_run_whose_file_cannot_be_read_is_still_listed_flagged_unreadable_after_the_others() {
        let (dir, store) = open_store();
        run_at(
            &store,
            &softfac(7),
            T0 + 5_000,
            Some(State::Building),
            false,
            true,
        );
        unreadable_run(dir.path(), &softfac(6));
        assert_eq!(
            listed(&store, "rawphp/softfac"),
            [
                info(softfac(7), Some(State::Building), true),
                RunInfo {
                    unreadable: true,
                    ..info(softfac(6), None, false)
                },
            ]
        );
    }

    #[test]
    fn a_run_with_an_unknown_last_state_is_listed_with_no_state() {
        let (_dir, store) = open_store();
        put(
            &store,
            MachineId::random(),
            1,
            &softfac(9),
            1,
            T0,
            "state_changed",
            json!({"from": "ready", "to": "later"}),
            None,
        );
        assert_eq!(
            listed(&store, "rawphp/softfac"),
            [info(softfac(9), None, false)]
        );
    }

    #[test]
    fn a_run_with_no_approval_and_no_session_is_listed_as_not_confirmed() {
        let (_dir, store) = open_store();
        run_at(&store, &softfac(8), T0, Some(State::Triage), false, false);
        assert_eq!(
            listed(&store, "rawphp/softfac"),
            [info(softfac(8), Some(State::Triage), false)]
        );
    }

    #[test]
    fn with_one_issue_named_lists_only_that_issues_runs_whatever_the_repos_case() {
        let (dir, store) = open_store();
        run_at(&store, &softfac(1), T0, Some(State::Triage), false, true);
        run_at(
            &store,
            &rid(1, "rawphp/softfac", 2),
            T0 + 1_000,
            Some(State::Building),
            false,
            true,
        );
        run_at(
            &store,
            &softfac(2),
            T0 + 2_000,
            Some(State::Triage),
            false,
            true,
        );
        run_at(
            &store,
            &rid(1, "rawphp/other", 1),
            T0 + 3_000,
            Some(State::Triage),
            false,
            true,
        );
        // A run of another issue that cannot be read is not read, so it is not listed.
        unreadable_run(dir.path(), &softfac(3));
        // A run of this issue that cannot be read is listed last, so it still holds its slot.
        unreadable_run(dir.path(), &rid(1, "rawphp/softfac", 3));
        assert_eq!(
            issue_runs(&store, "RawPhp/Softfac", 1.into()).unwrap(),
            [
                info(softfac(1), Some(State::Triage), true),
                info(rid(1, "rawphp/softfac", 2), Some(State::Building), true),
                RunInfo {
                    unreadable: true,
                    ..info(rid(1, "rawphp/softfac", 3), None, false)
                },
            ]
        );
    }

    #[test]
    fn the_runs_of_another_repo_are_not_listed_and_the_repo_is_matched_in_any_case() {
        let (_dir, store) = open_store();
        run_at(&store, &softfac(1), T0, Some(State::Triage), false, true);
        run_at(
            &store,
            &rid(1, "rawphp/softfac__x", 1),
            T0,
            Some(State::Triage),
            false,
            true,
        );
        assert_eq!(
            listed(&store, "RawPHP/SoftFac"),
            [info(softfac(1), Some(State::Triage), true)]
        );
        assert_eq!(listed(&store, "not a repo"), []);
    }

    #[test]
    fn is_set_by_a_launched_session_or_a_launch_that_was_sent_and_not_by_the_claim_alone() {
        let (_dir, store) = open_store();
        run_at(&store, &softfac(1), T0, Some(State::Triage), false, true);
        run_at(
            &store,
            &softfac(2),
            T0 + 10_000,
            Some(State::Triage),
            false,
            true,
        );
        run_at(
            &store,
            &softfac(3),
            T0 + 20_000,
            Some(State::Triage),
            false,
            true,
        );
        run_at(
            &store,
            &softfac(4),
            T0 + 20_000,
            Some(State::Triage),
            false,
            false,
        );
        let later = at(&store, T0 + 30_000);
        later
            .write(&softfac(2), &step("launch-sending"), &test_cause())
            .unwrap();
        later
            .write(&softfac(3), &launched(None, None), &test_cause())
            .unwrap();
        later
            .write(
                &softfac(4),
                &step("launch-sending resumed-from fac/4-1"),
                &test_cause(),
            )
            .unwrap();
        let sessions: Vec<(u64, bool, bool)> = listed(&store, "rawphp/softfac")
            .into_iter()
            .map(|run| (run.id.issue().number(), run.session, run.confirmed))
            .collect();
        // A launched session confirms a run that recorded no approval; a launch sent does not.
        assert_eq!(
            sessions,
            [
                (1, false, true),
                (2, true, true),
                (3, true, true),
                (4, true, false)
            ]
        );
    }

    #[test]
    fn a_run_is_listed_with_the_base_its_newest_launch_recorded() {
        let (_dir, store) = open_store();
        let ledger = run_at(&store, &softfac(1), T0, Some(State::Building), false, false);
        ledger
            .write(&softfac(1), &launched(None, Some("release")), &test_cause())
            .unwrap();
        ledger
            .write(&softfac(1), &launched(None, None), &test_cause())
            .unwrap();
        assert_eq!(
            listed(&store, "rawphp/softfac"),
            [RunInfo {
                session: true,
                base: Some("release".into()),
                ..info(softfac(1), Some(State::Building), true)
            }]
        );
    }

    #[test]
    fn is_listed_from_pr_opened_until_the_run_is_building_again() {
        let (_dir, store) = open_store();
        let opened = run_at(&store, &softfac(1), T0, Some(State::Building), false, true);
        opened
            .write(
                &softfac(1),
                &Event::PrOpened {
                    pr: 12,
                    url: "https://x/pull/12".into(),
                },
                &test_cause(),
            )
            .unwrap();
        let reported = |store: &Arc<Mutex<Store>>| -> Vec<bool> {
            listed(store, "rawphp/softfac")
                .into_iter()
                .map(|run| run.pr_reported)
                .collect()
        };
        assert_eq!(reported(&store), [true]);
        opened
            .write(
                &softfac(1),
                &moved(State::Building, State::PrOpen),
                &test_cause(),
            )
            .unwrap();
        opened
            .write(
                &softfac(1),
                &moved(State::PrOpen, State::Building),
                &test_cause(),
            )
            .unwrap();
        assert_eq!(reported(&store), [false]);
        // A gate that sends the run back puts its session to work again.
        opened
            .write(
                &softfac(1),
                &Event::PrOpened {
                    pr: 12,
                    url: "https://x/pull/12".into(),
                },
                &test_cause(),
            )
            .unwrap();
        assert_eq!(reported(&store), [true]);
        opened
            .write(
                &softfac(1),
                &Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 2,
                },
                &test_cause(),
            )
            .unwrap();
        assert_eq!(reported(&store), [false]);
    }

    mod a_comment_sent_over_a_reported_pull_request {
        use super::*;

        #[test]
        fn is_a_report_taken_back_until_every_try_of_the_send_is_refused() {
            let (_dir, store) = open_store();
            let ledger = run_at(&store, &softfac(1), T0, Some(State::Building), false, false);
            let write = |event: Event| {
                ledger.write(&softfac(1), &event, &test_cause()).unwrap();
                listed(&store, "rawphp/softfac")[0].pr_reported
            };
            let opened = || Event::PrOpened {
                pr: 12,
                url: "https://x/pull/12".into(),
            };
            assert!(write(opened()));
            assert!(!write(step("send-intent forward-comment 101 1")));
            assert!(write(step("send-refused forward-comment 101")));
            assert!(!write(step("send-intent forward-comment 101 1")));
            assert!(!write(step("send-typed forward-comment 101")));
            assert!(write(opened()));
        }

        #[test]
        fn is_a_report_given_back_when_every_try_at_the_latest_prompt_count_is_refused() {
            let (_dir, store) = open_store();
            let ledger = run_at(&store, &softfac(1), T0, Some(State::Building), false, false);
            let write = |event: Event| {
                ledger.write(&softfac(1), &event, &test_cause()).unwrap();
                listed(&store, "rawphp/softfac")[0].pr_reported
            };
            assert!(write(Event::PrOpened {
                pr: 12,
                url: "https://x/pull/12".into(),
            }));
            assert!(!write(step("send-intent forward-comment 101 1")));
            assert!(!write(step("send-intent forward-comment 101 2")));
            assert!(write(step("send-refused forward-comment 101")));
        }

        #[test]
        fn is_a_report_a_refusal_after_a_new_session_does_not_give_back() {
            let (_dir, store) = open_store();
            let ledger = run_at(&store, &softfac(1), T0, Some(State::Building), false, false);
            let write = |event: Event| {
                ledger.write(&softfac(1), &event, &test_cause()).unwrap();
                listed(&store, "rawphp/softfac")[0].pr_reported
            };
            assert!(write(Event::PrOpened {
                pr: 12,
                url: "https://x/pull/12".into(),
            }));
            assert!(!write(step("send-intent forward-comment 101 1")));
            assert!(!write(launched(None, None)));
            assert!(!write(step("send-refused forward-comment 101")));
        }
    }

    #[test]
    fn every_confirmed_unfinished_run_holds_a_slot_but_one_waiting_in_pr_open() {
        assert!(holds_slot(&info(softfac(1), Some(State::Building), true)));
        assert!(holds_slot(&info(softfac(1), Some(State::Triage), true)));
        assert!(holds_slot(&info(softfac(1), None, true)));
        assert!(!holds_slot(&info(softfac(1), Some(State::PrOpen), true)));
    }

    #[test]
    fn a_run_that_is_not_confirmed_holds_no_slot_it_never_launches_a_session() {
        assert!(!holds_slot(&info(softfac(1), Some(State::Triage), false)));
        assert!(!holds_slot(&info(softfac(1), None, false)));
    }

    #[test]
    fn a_building_run_whose_session_reported_its_pull_request_holds_no_slot_it_waits_for_the_gate()
    {
        assert!(!holds_slot(&RunInfo {
            pr_reported: true,
            ..info(softfac(1), Some(State::Building), true)
        }));
    }

    #[test]
    fn a_run_whose_file_cannot_be_read_holds_a_slot() {
        assert!(holds_slot(&RunInfo {
            unreadable: true,
            ..info(softfac(1), None, false)
        }));
        assert!(holds_slot(&RunInfo {
            unreadable: true,
            ..info(softfac(1), Some(State::PrOpen), false)
        }));
    }

    // `listRuns`: one summary per run, finished runs included.

    fn summary(id: RunId) -> RunSummary {
        RunSummary {
            id,
            started_ts: None,
            last_event: None,
            title: None,
            reason: None,
            state: None,
            step: None,
            pr_url: None,
            pr_end: None,
            finished: false,
            total_ms: None,
            build_ms: None,
            ready_ms: None,
            unreadable: false,
        }
    }

    #[test]
    fn an_empty_ledger_lists_no_runs() {
        let (_dir, store) = open_store();
        assert_eq!(summaries_of(&store, "rawphp/softfac"), []);
    }

    #[test]
    fn lists_one_summary_per_run_in_run_id_order_finished_runs_included() {
        // The runner's "oldest first"; here in run id order, so issue 8, started an hour after
        // issue 12, is listed first.
        let (_dir, store) = open_store();
        run_at(&store, &softfac(12), T0 + 60_000, None, false, true);
        run_at(&store, &softfac(8), T0 + 3_600_000, None, true, true);
        assert_eq!(
            summaries_of(&store, "rawphp/softfac"),
            [
                RunSummary {
                    started_ts: Some("2026-10-04T11:13:16.123Z".into()),
                    last_event: Some("finished".into()),
                    finished: true,
                    total_ms: Some(2000),
                    ..summary(softfac(8))
                },
                RunSummary {
                    started_ts: Some("2026-10-04T10:14:16.123Z".into()),
                    last_event: Some("claimed".into()),
                    step: Some("approved 2026-10-04T10:00:00Z".into()),
                    ..summary(softfac(12))
                },
            ]
        );
    }

    #[test]
    fn reads_the_state_from_the_last_state_change() {
        let (_dir, store) = open_store();
        let ledger = at(&store, T0);
        ledger
            .write(
                &softfac(8),
                &moved(State::Triage, State::Building),
                &test_cause(),
            )
            .unwrap();
        ledger
            .write(
                &softfac(8),
                &moved(State::Building, State::PrOpen),
                &test_cause(),
            )
            .unwrap();
        let read: Vec<(Option<State>, Option<String>)> = summaries_of(&store, "rawphp/softfac")
            .into_iter()
            .map(|run| (run.state, run.last_event))
            .collect();
        assert_eq!(read, [(Some(State::PrOpen), Some("state_changed".into()))]);
    }

    #[test]
    fn reads_the_step_from_the_last_step_changed_of_a_run_read_whole_null_before_any() {
        let (_dir, store) = open_store();
        let ledger = at(&store, T0);
        ledger
            .write(&softfac(8), &claimed(), &test_cause())
            .unwrap();
        assert_eq!(summaries_of(&store, "rawphp/softfac")[0].step, None);
        ledger
            .write(&softfac(8), &step("launch-sending"), &test_cause())
            .unwrap();
        ledger
            .write(&softfac(8), &step("gate-passed"), &test_cause())
            .unwrap();
        ledger
            .write(&softfac(8), &claimed(), &test_cause())
            .unwrap();
        assert_eq!(
            summaries_of(&store, "rawphp/softfac")[0].step.as_deref(),
            Some("gate-passed")
        );
    }

    #[test]
    fn a_finished_run_has_no_step_read_whole_or_from_the_ends_of_its_file() {
        let (_dir, store) = open_store();
        let ledger = at(&store, T0);
        ledger
            .write(&softfac(8), &step("gate-passed"), &test_cause())
            .unwrap();
        ledger
            .finish(&softfac(8), Outcome::Stuck, None, None, &test_cause(), None)
            .unwrap();
        let read = &summaries_of(&store, "rawphp/softfac")[0];
        assert!(read.finished);
        assert_eq!(read.step, None);
    }

    #[test]
    fn reads_the_pull_request_url_from_the_last_pr_opened_and_from_the_finished_line_over_it() {
        let (_dir, store) = open_store();
        let ledger = at(&store, T0);
        for pr in [1, 2] {
            ledger
                .write(
                    &softfac(8),
                    &Event::PrOpened {
                        pr,
                        url: format!("https://example.test/pull/{pr}"),
                    },
                    &test_cause(),
                )
                .unwrap();
        }
        assert_eq!(
            summaries_of(&store, "rawphp/softfac")[0].pr_url.as_deref(),
            Some("https://example.test/pull/2")
        );
        ledger
            .finish(
                &softfac(8),
                Outcome::PrOpen,
                None,
                Some("https://example.test/pull/3"),
                &test_cause(),
                Some(PrEnd::Merged),
            )
            .unwrap();
        assert_eq!(
            summaries_of(&store, "rawphp/softfac")[0].pr_url.as_deref(),
            Some("https://example.test/pull/3")
        );
    }

    #[test]
    fn a_pr_open_run_reads_finished_once_its_pull_request_ended_and_how_it_ended() {
        let (_dir, store) = open_store();
        let ledger = at(&store, T0);
        ledger
            .write(
                &softfac(8),
                &moved(State::Building, State::PrOpen),
                &test_cause(),
            )
            .unwrap();
        assert!(!summaries_of(&store, "rawphp/softfac")[0].finished);
        ledger
            .finish(
                &softfac(8),
                Outcome::PrOpen,
                None,
                Some("https://github.com/rawphp/softfac/pull/12"),
                &test_cause(),
                Some(PrEnd::Closed),
            )
            .unwrap();
        let read = &summaries_of(&store, "rawphp/softfac")[0];
        assert_eq!(read.state, Some(State::PrOpen));
        assert!(read.finished);
        assert_eq!(
            read.pr_url.as_deref(),
            Some("https://github.com/rawphp/softfac/pull/12")
        );
        assert_eq!(read.pr_end, Some(PrEnd::Closed));
    }

    #[test]
    fn an_unreadable_run_file_is_listed_with_no_record_and_the_others_still_are() {
        let (dir, store) = open_store();
        run_at(&store, &softfac(8), T0, Some(State::Building), false, true);
        unreadable_run(dir.path(), &softfac(2));
        let read = summaries_of(&store, "rawphp/softfac");
        let flags: Vec<(u64, bool)> = read
            .iter()
            .map(|run| (run.id.issue().number(), run.unreadable))
            .collect();
        assert_eq!(flags, [(8, false), (2, true)]);
        assert_eq!(
            read[1],
            RunSummary {
                unreadable: true,
                ..summary(softfac(2))
            }
        );
    }

    #[test]
    fn a_summary_of_chosen_runs_reads_the_events_of_those_runs_only() {
        let (_dir, store) = open_store();
        run_at(&store, &softfac(1), T0, Some(State::Building), false, true);
        let ledger = run_at(&store, &softfac(2), T0, Some(State::Stuck), true, true);
        run_at(&store, &softfac(3), T0, Some(State::Building), false, true);
        let whole = summaries_of(&store, "rawphp/softfac");
        let its_events = store.lock().unwrap().run_events(&softfac(2)).unwrap().len();
        let read = Store::run_rows_read;

        let before = read();
        let chosen = ledger.run_summaries(&BTreeSet::from([softfac(2)]));
        // The chosen run's events, and no run id or event of the other two.
        assert_eq!(read() - before, its_events);
        let same = whole.into_iter().find(|run| run.id == softfac(2)).unwrap();
        assert_eq!(chosen, [same]);
    }

    #[test]
    fn an_unreadable_run_among_the_chosen_ones_comes_back_last_marked_unreadable() {
        let (dir, store) = open_store();
        let ledger = run_at(&store, &softfac(7), T0, Some(State::Building), false, true);
        unreadable_run(dir.path(), &softfac(6));
        run_at(&store, &softfac(8), T0, Some(State::Building), false, true);
        run_at(&store, &softfac(9), T0, Some(State::Building), false, true);
        let whole = summaries_of(&store, "rawphp/softfac");
        let of = |issue| whole.iter().find(|run| run.id == softfac(issue)).cloned();
        let (seven, eight) = (of(7).unwrap(), of(8).unwrap());
        assert_eq!(
            ledger.run_summaries(&BTreeSet::from([softfac(8), softfac(7), softfac(6)])),
            [
                seven,
                eight,
                RunSummary {
                    unreadable: true,
                    ..summary(softfac(6))
                },
            ]
        );
    }

    #[test]
    fn orders_runs_with_the_same_start_by_repo_then_issue_and_attempt_as_numbers() {
        let (_dir, store) = open_store();
        for id in [
            rid(10, "rawphp/softfac", 1),
            rid(9, "rawphp/softfac", 2),
            rid(9, "rawphp/softfac", 10),
            rid(9, "rawphp/softfac", 1),
        ] {
            run_at(&store, &id, T0, None, false, true);
        }
        let order: Vec<(u64, u32)> = summaries_of(&store, "rawphp/softfac")
            .into_iter()
            .map(|run| (run.id.issue().number(), run.id.attempt()))
            .collect();
        assert_eq!(order, [(9, 1), (9, 2), (9, 10), (10, 1)]);
    }

    /// A finished run of `id` with `events` after the claim.
    fn finished_run(store: &Arc<Mutex<Store>>, id: &RunId, events: &[Event], outcome: Outcome) {
        let ledger = at(store, T0 + id.issue().number() * 60_000);
        ledger.write(id, &claimed(), &test_cause()).unwrap();
        for event in events {
            ledger.write(id, event, &test_cause()).unwrap();
        }
        ledger
            .finish(id, outcome, None, None, &test_cause(), None)
            .unwrap();
    }

    fn title_and_reason(store: &Arc<Mutex<Store>>) -> Vec<(u64, Option<String>, Option<String>)> {
        summaries_of(store, "rawphp/softfac")
            .into_iter()
            .map(|run| (run.id.issue().number(), run.title, run.reason))
            .collect()
    }

    #[test]
    fn reads_the_title_of_the_first_launch_and_the_reason_the_last_state_asks_for_as_the_whole_read_does()
     {
        let (_dir, store) = open_store();
        // The first titled launch wins; the stuck line before the state change gives the reason.
        finished_run(
            &store,
            &softfac(1),
            &[
                launched(Some("Old title"), None),
                launched(Some("New title"), None),
                stuck("older"),
                stuck("gate failed"),
                moved(State::Building, State::Stuck),
            ],
            Outcome::Stuck,
        );
        // Needs info: the newest questions, whichever side of the state change they sit on.
        finished_run(
            &store,
            &softfac(2),
            &[
                asked("first?"),
                moved(State::Triage, State::NeedsInfo),
                asked("which db?"),
            ],
            Outcome::NeedsInfo,
        );
        // The first launch has no title, so the run has none, whatever a later launch carries.
        finished_run(
            &store,
            &softfac(3),
            &[
                launched(None, None),
                launched(Some("Later title"), None),
                moved(State::Ready, State::Building),
            ],
            Outcome::PrOpen,
        );
        // No title anywhere: none. A stuck line that the run has since left says nothing.
        finished_run(
            &store,
            &softfac(4),
            &[
                launched(None, None),
                stuck("old"),
                moved(State::Stuck, State::Building),
            ],
            Outcome::PrOpen,
        );
        // Stuck with no stuck line: no reason.
        finished_run(
            &store,
            &softfac(5),
            &[moved(State::Building, State::Stuck)],
            Outcome::Stuck,
        );
        assert_eq!(
            title_and_reason(&store),
            [
                (1, Some("Old title".into()), Some("gate failed".into())),
                (2, None, Some("which db?".into())),
                (3, None, None),
                (4, None, None),
                (5, None, None),
            ]
        );
    }

    #[test]
    fn reads_the_title_and_reason_of_a_run_that_is_not_finished() {
        let (_dir, store) = open_store();
        let ledger = at(&store, T0);
        ledger
            .write(&softfac(1), &claimed(), &test_cause())
            .unwrap();
        ledger
            .write(
                &softfac(1),
                &launched(Some("Open run"), None),
                &test_cause(),
            )
            .unwrap();
        ledger
            .write(&softfac(1), &stuck("gate failed"), &test_cause())
            .unwrap();
        ledger
            .write(
                &softfac(1),
                &moved(State::Building, State::Stuck),
                &test_cause(),
            )
            .unwrap();
        assert_eq!(
            title_and_reason(&store),
            [(1, Some("Open run".into()), Some("gate failed".into()))]
        );
    }

    #[test]
    fn caps_a_long_reason_at_300_characters_on_a_character_boundary_in_both_reads() {
        let (_dir, store) = open_store();
        let long = "\u{1F600}".repeat(400);
        finished_run(
            &store,
            &softfac(1),
            &[stuck(&long), moved(State::Building, State::Stuck)],
            Outcome::Stuck,
        );
        finished_run(
            &store,
            &softfac(2),
            &[asked("short?"), moved(State::Triage, State::NeedsInfo)],
            Outcome::NeedsInfo,
        );
        let ledger = at(&store, T0);
        ledger
            .write(&softfac(3), &claimed(), &test_cause())
            .unwrap();
        ledger
            .write(&softfac(3), &stuck(&long), &test_cause())
            .unwrap();
        ledger
            .write(
                &softfac(3),
                &moved(State::Building, State::Stuck),
                &test_cause(),
            )
            .unwrap();
        let reasons: Vec<String> = summaries_of(&store, "rawphp/softfac")
            .into_iter()
            .map(|run| run.reason.unwrap_or_default())
            .collect();
        let capped = format!("{}\u{2026}", "\u{1F600}".repeat(299));
        for reason in [&reasons[0], &reasons[2]] {
            assert_eq!(reason.chars().count(), REASON_MAX_CHARS);
            assert_eq!(*reason, capped);
        }
        assert_eq!(reasons[1], "short?");
    }

    #[test]
    fn a_long_reason_is_whole_where_the_board_s_copy_is_cut() {
        let (_dir, store) = open_store();
        let long = "a reason in full. ".repeat(60);
        let held = [
            (softfac(1), stuck(&long), State::Stuck, Outcome::Stuck),
            (
                softfac(2),
                asked(&long),
                State::NeedsInfo,
                Outcome::NeedsInfo,
            ),
        ];
        for (run, event, state, outcome) in held {
            finished_run(
                &store,
                &run,
                &[event, moved(State::Building, state)],
                outcome,
            );
            let events = crate::factory::ledger::read::events(&lock(&store), &run).unwrap();
            assert_eq!(whole_reason(&events), Some(long.clone()), "{run}");
        }
        for run in summaries_of(&store, "rawphp/softfac") {
            assert_eq!(run.reason, Some(cap_reason(&long)));
        }
        assert_eq!(whole_reason(&[]), None);
    }

    #[test]
    fn leaves_a_reason_of_exactly_300_characters_whole_and_cuts_one_of_301_to_299_and_an_ellipsis()
    {
        let (_dir, store) = open_store();
        let exact = "\u{1F600}".repeat(300);
        finished_run(
            &store,
            &softfac(1),
            &[stuck(&exact), moved(State::Building, State::Stuck)],
            Outcome::Stuck,
        );
        finished_run(
            &store,
            &softfac(2),
            &[
                stuck(&format!("{exact}\u{1F600}")),
                moved(State::Building, State::Stuck),
            ],
            Outcome::Stuck,
        );
        let reasons: Vec<Option<String>> = summaries_of(&store, "rawphp/softfac")
            .into_iter()
            .map(|run| run.reason)
            .collect();
        assert_eq!(
            reasons,
            [
                Some(exact),
                Some(format!("{}\u{2026}", "\u{1F600}".repeat(299)))
            ]
        );
    }

    mod factory_build_install {
        use super::*;

        #[test]
        fn a_vims_stuck_reason_with_a_long_detail_keeps_the_whole_install_command_in_its_summary() {
            let (_dir, store) = open_store();
            let reason = crate::skills::deliver::hub_not_reached_because(
                "",
                &format!("the settings could not be read: {}", "x".repeat(400)),
            );
            finished_run(
                &store,
                &softfac(1),
                &[stuck(&reason), moved(State::Building, State::Stuck)],
                Outcome::Stuck,
            );
            let summary = summaries_of(&store, "rawphp/softfac")
                .into_iter()
                .next()
                .and_then(|run| run.reason)
                .expect("a stuck reason");
            assert!(
                summary.starts_with(&format!(
                    "the skills hub did not reach the Vims workspace; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: {}",
                    crate::skills::hub::FACTORY_BUILD_INSTALL
                )),
                "{summary}"
            );
        }
    }

    // The runner's `runId.test.ts`: the run id itself is `foundry_proto::factory::RunId`, whose
    // tests are its own. The next attempt is read from the store.

    #[test]
    fn next_attempt_is_one_when_there_are_no_runs() {
        let (_dir, store) = open_store();
        assert_eq!(
            next_attempt(&store.lock().unwrap(), "rawphp/softfac", 8.into()).unwrap(),
            1
        );
    }

    #[test]
    fn next_attempt_is_one_past_the_highest_for_that_repo_and_issue() {
        let (_dir, store) = open_store();
        for id in [
            rid(8, "rawphp/softfac", 1),
            rid(8, "rawphp/softfac", 2),
            rid(8, "rawphp/softfac", 4),
            rid(9, "rawphp/softfac", 7),
            rid(8, "rawphp/my_app", 3),
            rid(8, "rawphp/my__app", 6),
            rid(8, "rawphp/other", 9),
            rid(8, "someone/softfac", 9),
        ] {
            run_at(&store, &id, T0, None, false, true);
        }
        let store = store.lock().unwrap();
        assert_eq!(next_attempt(&store, "rawphp/softfac", 8.into()).unwrap(), 5);
        assert_eq!(next_attempt(&store, "rawphp/softfac", 9.into()).unwrap(), 8);
        assert_eq!(
            next_attempt(&store, "rawphp/softfac", 10.into()).unwrap(),
            1
        );
        assert_eq!(next_attempt(&store, "rawphp/other", 8.into()).unwrap(), 10);
        assert_eq!(next_attempt(&store, "rawphp/my_app", 8.into()).unwrap(), 4);
        assert_eq!(next_attempt(&store, "Rawphp/My__App", 8.into()).unwrap(), 7);
        assert_eq!(next_attempt(&store, "RAWPHP/SoftFac", 8.into()).unwrap(), 5);
        assert_eq!(next_attempt(&store, "../x", 8.into()).unwrap(), 1);
    }

    #[test]
    fn next_attempt_matches_a_linear_identifier_in_any_case_and_never_passes_the_largest_attempt() {
        // Foundry's issues are GitHub numbers, so no Linear identifier can be written: the repo
        // is what is matched in any case. At the largest attempt the answer stays there, as the
        // runner's `Math.min(highest + 1, U32_MAX)` has it.
        let (_dir, store) = open_store();
        run_at(
            &store,
            &rid(8, "rawphp/softfac", u32::MAX),
            T0,
            None,
            false,
            true,
        );
        assert_eq!(
            next_attempt(&store.lock().unwrap(), "RawPHP/SoftFac", 8.into()).unwrap(),
            u32::MAX
        );
    }

    #[test]
    fn a_listing_reads_the_events_of_the_unfinished_runs_only() {
        let (_dir, store) = open_store();
        let other = MachineId::random();
        for version in 1..1000 {
            put(
                &store,
                other,
                version,
                &softfac(1),
                1,
                T0,
                "step_changed",
                json!({"step": "red"}),
                None,
            );
        }
        put(
            &store,
            other,
            1000,
            &softfac(1),
            1,
            T0,
            "finished",
            json!({"outcome": "stuck"}),
            None,
        );
        // Three events: approved, claimed and the move to building.
        run_at(&store, &softfac(2), T0, Some(State::Building), false, true);
        let read = Store::run_rows_read;

        let before = read();
        assert_eq!(
            listed(&store, "rawphp/softfac"),
            [info(softfac(2), Some(State::Building), true)]
        );
        // The two runs' ids, then the unfinished run's three events.
        assert_eq!(read() - before, 2 + 3);

        let before = read();
        assert_eq!(
            issue_runs(&store, "rawphp/softfac", 1.into()).unwrap(),
            Vec::<RunInfo>::new()
        );
        assert_eq!(read() - before, 1);
    }

    #[test]
    fn a_row_that_is_not_json_makes_only_its_own_run_unreadable() {
        let (dir, store) = open_store();
        run_at(&store, &softfac(7), T0, Some(State::Building), false, true);
        damaged_run(dir.path(), &softfac(6), MachineId::random());
        // A repo whose runs' keys lie in the same range is not read at all.
        damaged_run(
            dir.path(),
            &rid(5, "rawphp/softfac__x", 1),
            MachineId::random(),
        );
        let expected = [
            info(softfac(7), Some(State::Building), true),
            RunInfo {
                unreadable: true,
                ..info(softfac(6), None, false)
            },
        ];
        assert_eq!(listed(&store, "rawphp/softfac"), expected);
        assert_eq!(
            issue_runs(&store, "rawphp/softfac", 6.into()).unwrap(),
            [expected[1].clone()]
        );
    }

    #[test]
    fn a_finished_run_holding_a_row_this_build_cannot_read_is_not_listed() {
        let (dir, store) = open_store();
        run_at(&store, &softfac(4), T0, Some(State::Building), true, true);
        unreadable_run(dir.path(), &softfac(4));
        assert_eq!(listed(&store, "rawphp/softfac"), []);
        assert_eq!(issue_runs(&store, "rawphp/softfac", 4.into()).unwrap(), []);
    }

    #[test]
    fn a_finished_run_holding_a_row_that_is_not_json_is_not_listed_whatever_its_key_order() {
        let (dir, store) = open_store();
        let (low, high) = (
            MachineId(uuid::Uuid::from_u128(1)),
            MachineId(uuid::Uuid::from_u128(u128::MAX)),
        );
        for (issue, damaged, writer) in [(4, low, high), (5, high, low)] {
            damaged_run(dir.path(), &softfac(issue), damaged);
            put(
                &store,
                writer,
                issue,
                &softfac(issue),
                1,
                T0,
                "finished",
                json!({"outcome": "stuck"}),
                None,
            );
        }
        assert_eq!(listed(&store, "rawphp/softfac"), []);
    }

    mod typed_launch_step {
        use foundry_proto::factory::RunEvent;
        use serde_json::json;

        use super::super::Facts;
        use super::softfac;
        use crate::factory::ledger::events::names;
        use crate::factory::ledger::steps::launch_forms::{ACCEPTED, LENIENT, REJECTED};

        fn facts_of(text: &str) -> (bool, bool) {
            let event = RunEvent {
                run: softfac(8),
                generation: 1,
                ts: String::new(),
                ms: 0,
                event: names::STEP_CHANGED.into(),
                data: json!({ "step": text }),
                cause: None,
            };
            let facts = Facts::of(&[event]);
            (facts.approved, facts.launch_sent)
        }

        #[test]
        fn an_accepted_approved_step_approves_and_an_accepted_launch_sending_step_sends() {
            for (name, text) in ACCEPTED.iter().chain(LENIENT) {
                let expected = (
                    *name == "Approved",
                    matches!(*name, "LaunchSending" | "LaunchSendingResumed"),
                );
                assert_eq!(facts_of(text), expected, "{text:?}");
            }
        }

        #[test]
        fn a_rejected_step_neither_approves_nor_sends() {
            assert!(!REJECTED.is_empty());
            for (_, text) in REJECTED {
                assert_eq!(facts_of(text), (false, false), "{text:?}");
            }
        }
    }

    mod typed_state {
        use foundry_proto::factory::RunEvent;
        use serde_json::json;

        use super::super::Facts;
        use super::softfac;
        use crate::factory::ledger::events::names;
        use crate::factory::lifecycle::State;

        fn moved(from: &str, to: &str) -> RunEvent {
            RunEvent {
                run: softfac(8),
                generation: 1,
                ts: String::new(),
                ms: 0,
                event: names::STATE_CHANGED.into(),
                data: json!({ "from": from, "to": to }),
                cause: None,
            }
        }

        #[test]
        fn a_state_line_whose_from_this_build_does_not_know_leaves_the_state_unknown() {
            let opened = moved("building", "pr-open");
            assert_eq!(
                Facts::of(std::slice::from_ref(&opened)).state,
                Some(State::PrOpen)
            );
            let facts = Facts::of(&[opened, moved("drafting", "pr-open")]);
            assert_eq!(facts.state, None);
        }
    }

    mod one_issue {
        use std::sync::{Arc, Mutex};

        use super::super::{issue_runs, next_attempt};
        use super::{T0, info, open_store, rid, run_at};
        use crate::factory::ledger::read::issue_events;
        use crate::factory::lifecycle::State;
        use crate::store::Store;

        const REPO: &str = "rawphp/softfac";
        const EVENTS_OF_A_RUN: usize = 3;

        fn two_attempts_among_fifty_other_issues() -> (tempfile::TempDir, Arc<Mutex<Store>>) {
            let (dir, store) = open_store();
            let others = (100..150).map(|issue| rid(issue, REPO, 1));
            for id in [rid(8, REPO, 1), rid(8, REPO, 2)].into_iter().chain(others) {
                run_at(&store, &id, T0, Some(State::Building), false, true);
            }
            (dir, store)
        }

        fn rows_read<T>(read: impl FnOnce() -> T) -> (T, usize) {
            let before = Store::run_rows_read();
            let answer = read();
            (answer, Store::run_rows_read() - before)
        }

        #[test]
        fn next_attempt_reads_only_the_runs_of_the_issue() {
            let (_dir, store) = two_attempts_among_fifty_other_issues();
            let store = store.lock().unwrap();
            let (attempt, rows) = rows_read(|| next_attempt(&store, REPO, 8.into()).unwrap());
            assert_eq!((attempt, rows), (3, 2));
        }

        #[test]
        fn issue_events_reads_only_the_runs_of_the_issue() {
            let (_dir, store) = two_attempts_among_fifty_other_issues();
            let store = store.lock().unwrap();
            let (events, rows) = rows_read(|| issue_events(&store, REPO, 8.into()).unwrap());
            let runs: Vec<_> = events.into_iter().map(|event| event.run).collect();
            let [first, second] =
                [1, 2].map(|attempt| vec![rid(8, REPO, attempt); EVENTS_OF_A_RUN]);
            assert_eq!(runs, [first, second].concat());
            assert_eq!(rows, 2 + 2 * EVENTS_OF_A_RUN);
        }

        #[test]
        fn issue_runs_reads_only_the_runs_of_the_issue() {
            let (_dir, store) = two_attempts_among_fifty_other_issues();
            let (runs, rows) = rows_read(|| issue_runs(&store, REPO, 8.into()).unwrap());
            let expected = [1, 2].map(|n| info(rid(8, REPO, n), Some(State::Building), true));
            assert_eq!(runs, expected);
            assert_eq!(rows, 2 + 2 * EVENTS_OF_A_RUN);
        }
    }
}
