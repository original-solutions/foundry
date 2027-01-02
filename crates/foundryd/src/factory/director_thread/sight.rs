use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use foundry_proto::director_thread::DirectorIssue;
use foundry_proto::factory::{
    FactoryStatus, HeldUp, HeldUpKind, IssueKey, MergeQueue, RunId, Target,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId};
use foundry_proto::record::{AnyRecord, Record, Session};
use foundry_proto::settings::SharedSettings;
use serde_json::{Value, json};

use super::conversation::{
    Issues, LEFT_OUT_NAMES_BYTES, NOTE_BYTES, cut_with_note, json, switched_off,
};
use super::sessions::ThreadSessions;
use crate::clock::Clock;
use crate::factory::github::{Commenting, FactoryIdentity, SnapshotIssue, TrackerError};
use crate::factory::ledger::Hide;
use crate::factory::ledger::list::{cap_reason, whole_reason};
use crate::factory::ledger::read;
use crate::factory::lifecycle::approval::Approval;
use crate::factory::lifecycle::state::State;
use crate::factory::pass::read_blockers;
use crate::factory::{Watched, config, github_repo, status, watched};
use crate::lock::lock;
use crate::store::{Store, StoreError};
use crate::sync::as_seen;

pub(super) const HELD_UP_FILE: &str = "held-up.jsonl";
pub(super) const ISSUES_FILE: &str = "issues.jsonl";
pub(super) const SESSIONS_FILE: &str = "sessions.jsonl";
pub(super) const QUEUES_FILE: &str = "merge-queues.jsonl";

const TEXT_BYTES: usize = 64 * 1024;
const COMMENTS_BYTES: usize = 64 * 1024;
const READERS: usize = 8;
const READ_FOR: Duration = Duration::from_secs(20);
const LOOK_AGAIN: Duration = Duration::from_millis(100);
const NO_TIME: &str = "there was no time to read it for this message; ask again";
const KEEP: Duration = Duration::from_secs(5 * 60);
const KEEP_FAILED: Duration = Duration::from_secs(30);

pub type Account = (Arc<dyn Commenting>, FactoryIdentity);
pub type LookedUp = Result<Option<Account>, String>;
pub type GitHub = Arc<dyn Fn(&Watched, &SharedSettings) -> LookedUp + Send + Sync>;
type Key = (String, IssueKey);
type Reading = (FactoryIdentity, Vec<String>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub held: usize,
    pub issues: usize,
    pub not_approved: usize,
    pub not_read: usize,
    pub sessions: usize,
    pub queues: usize,
}

pub(super) struct Sight {
    pub files: Vec<(&'static str, String)>,
    pub counts: Counts,
    pub held: HashMap<ProjectId, Vec<(RunId, HeldUpKind)>>,
    pub titles: Titles,
}

#[derive(Default)]
pub(super) struct Titles {
    approved: HashMap<Key, String>,
}

pub(super) struct Eyes {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    hide: Hide,
    reader: Arc<Reader>,
}

struct KeptReading {
    settings: Arc<SharedSettings>,
    at: Duration,
    reading: Result<Reading, String>,
}

struct Reader {
    hide: Hide,
    github: GitHub,
    clock: Arc<dyn Clock>,
    issues: Mutex<HashMap<Key, Kept>>,
    readings: Mutex<HashMap<String, KeptReading>>,
    busy: Arc<()>,
}

struct Kept {
    updated_at: String,
    instructors: Vec<String>,
    identity: FactoryIdentity,
    at: Duration,
    seen: Seen,
}

#[derive(Clone)]
enum Seen {
    Approved {
        blockers: Vec<Value>,
        comments: Vec<Value>,
        comments_left_out: usize,
    },
    NotApproved,
    NotRead(String),
}

#[derive(Clone)]
struct Wanted {
    project: String,
    watched: Watched,
    issue: SnapshotIssue,
}

enum Job {
    Reading,
    Issue(Arc<Reading>),
}

enum Found {
    Reading(String, Result<Reading, String>),
    Issue(usize, Seen),
}

struct Believed {
    id: ProjectId,
    name: String,
    mode: MergeQueue,
    factory: Option<FactoryStatus>,
}

struct Lines {
    named: Vec<(String, String)>,
}

impl Titles {
    pub(super) fn of(&self, run: &RunId) -> Option<String> {
        self.approved.get(&key(run.repo(), run.issue())).cloned()
    }
}

impl Lines {
    fn new() -> Self {
        Self { named: Vec::new() }
    }

    fn push(&mut self, name: String, value: &Value) {
        self.named.extend(json(value).map(|line| (name, line)));
    }

    fn text(self) -> String {
        let (names, lines): (Vec<String>, Vec<String>) = self.named.into_iter().unzip();
        cut_with_note(&[lines], NOTE_BYTES + LEFT_OUT_NAMES_BYTES, |left_out| {
            let count = left_out.iter().sum::<usize>();
            let mut room = LEFT_OUT_NAMES_BYTES;
            let named: Vec<&String> = names[..count]
                .iter()
                .take_while(|name| {
                    let size = name.len() + 4;
                    let fits = size <= room;
                    room = room.saturating_sub(size);
                    fits
                })
                .collect();
            json!({
                "left_out": count,
                "why": "these are left out so that this file stays under 256 KB",
                "which": named,
                "and_more": count - named.len(),
            })
        })
    }
}

pub struct GitHubReads {
    pub github: GitHub,
    pub clock: Arc<dyn Clock>,
}

impl Eyes {
    #[cfg(test)]
    pub(super) fn rest(&self) -> bool {
        Arc::strong_count(&self.reader.busy) == 1
    }

    pub(super) fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        hide: Hide,
        GitHubReads { github, clock }: GitHubReads,
    ) -> Self {
        Self {
            me,
            store,
            reader: Arc::new(Reader {
                hide: hide.clone(),
                github,
                clock,
                issues: Mutex::default(),
                readings: Mutex::default(),
                busy: Arc::default(),
            }),
            hide,
        }
    }

    pub(super) fn look(
        &self,
        settings: &SharedSettings,
        snapshots: &Issues,
        online: &BTreeSet<MachineId>,
        sessions: &dyn ThreadSessions,
    ) -> Result<Sight, StoreError> {
        let believed = self.believed(settings, online)?;
        let live = self.live()?;
        let said = self.said(&believed, &live, online, sessions)?;
        let mut counts = Counts::default();
        let held_up = self.held_up(settings, &believed, &said, &mut counts)?;
        let (queues, live_sessions) = (
            self.queues(&believed, &mut counts)?,
            self.sessions(settings, &live, online, &said, &mut counts)?,
        );
        let stuck: HashSet<Key> = believed
            .iter()
            .filter_map(|one| one.factory.as_ref())
            .flat_map(|status| &status.held_up)
            .map(|held| key(held.run.repo(), held.run.issue()))
            .collect();
        let (issues, titles) = self.open_issues(settings, snapshots, &stuck, &mut counts);
        Ok(Sight {
            files: vec![
                (HELD_UP_FILE, held_up),
                (ISSUES_FILE, issues),
                (SESSIONS_FILE, live_sessions),
                (QUEUES_FILE, queues),
            ],
            counts,
            held: believed
                .into_iter()
                .filter_map(|one| {
                    let held = one.factory?.held_up;
                    let runs = held.into_iter().map(|held| (held.run, held.kind));
                    Some((one.id, runs.collect()))
                })
                .collect(),
            titles,
        })
    }

    fn believed(
        &self,
        settings: &SharedSettings,
        online: &BTreeSet<MachineId>,
    ) -> Result<Vec<Believed>, StoreError> {
        let on: HashSet<ProjectId> = status::factory_on(settings).map(|one| one.id).collect();
        let store = lock(&self.store);
        settings
            .projects
            .iter()
            .map(|project| {
                let statuses = store.statuses(project.id)?;
                Ok(Believed {
                    id: project.id,
                    name: project.name.clone(),
                    mode: settings
                        .project_factory
                        .get(&project.id)
                        .map(|factory| factory.merge_queue)
                        .unwrap_or_default(),
                    factory: status::believed(&statuses, online, self.me).map(|(_, status)| {
                        if on.contains(&project.id) {
                            status.clone()
                        } else {
                            switched_off(status)
                        }
                    }),
                })
            })
            .collect()
    }

    fn live(&self) -> Result<Vec<Record<Session>>, StoreError> {
        let store = lock(&self.store);
        let mut live = Vec::new();
        for owner in store.versions()?.into_keys() {
            live.extend(
                store
                    .sessions_of(owner)?
                    .into_iter()
                    .filter(|record| record.is_live()),
            );
        }
        Ok(live)
    }

    fn said(
        &self,
        believed: &[Believed],
        live: &[Record<Session>],
        online: &BTreeSet<MachineId>,
        sessions: &dyn ThreadSessions,
    ) -> Result<HashMap<SessionId, Result<String, String>>, StoreError> {
        let mut asks: BTreeMap<MachineId, BTreeSet<SessionId>> = BTreeMap::new();
        for record in live {
            asks.entry(record.owner).or_default().insert(record.body.id);
        }
        {
            let store = lock(&self.store);
            for held in believed
                .iter()
                .filter_map(|one| one.factory.as_ref())
                .flat_map(|status| &status.held_up)
            {
                let Some(session) = held.session else {
                    continue;
                };
                let owner = match (store.session(session)?, &held.machine) {
                    (Some(record), _) => record.owner,
                    (None, Some(Target::Machine(machine))) => *machine,
                    (None, _) => continue,
                };
                asks.entry(owner).or_default().insert(session);
            }
        }
        Ok(heard(sessions, asks, |machine| {
            machine == self.me || online.contains(&machine)
        }))
    }

    fn last_message(
        &self,
        line: &mut Value,
        said: &HashMap<SessionId, Result<String, String>>,
        session: Option<SessionId>,
    ) {
        match session.and_then(|session| said.get(&session)) {
            Some(Ok(text)) => line["last_message"] = json!(self.shown(text)),
            Some(Err(why)) => line["last_message_not_read"] = json!(self.shown(why)),
            None => line["last_message"] = Value::Null,
        }
    }

    fn shown(&self, text: &str) -> String {
        shown(&self.hide, text)
    }

    fn held_up(
        &self,
        settings: &SharedSettings,
        believed: &[Believed],
        said: &HashMap<SessionId, Result<String, String>>,
        counts: &mut Counts,
    ) -> Result<String, StoreError> {
        let mut lines = Lines::new();
        for one in believed {
            for held in one.factory.iter().flat_map(|status| &status.held_up) {
                counts.held += 1;
                let whole = whole_reason(&read::events(&lock(&self.store), &held.run)?);
                let (reason, now) = reasons(held, whole);
                let mut line = json!({
                    "project": one.name,
                    "run": held.run,
                    "issue": issue_name(held.run.repo(), held.run.issue()),
                    "held_up": held.kind,
                    "code": held.code,
                    "reason": self.shown(&reason),
                    "pull_request": held.pr_url,
                    "machine": held.machine.as_ref().map(|target| target_name(settings, target)),
                    "session": held.session,
                });
                if let Some(now) = now {
                    line["now"] = json!(self.shown(&now));
                }
                self.last_message(&mut line, said, held.session);
                lines.push(run_name(&held.run), &line);
            }
        }
        Ok(lines.text())
    }

    fn sessions(
        &self,
        settings: &SharedSettings,
        live: &[Record<Session>],
        online: &BTreeSet<MachineId>,
        said: &HashMap<SessionId, Result<String, String>>,
        counts: &mut Counts,
    ) -> Result<String, StoreError> {
        let mut lines = Lines::new();
        for record in live {
            counts.sessions += 1;
            let session = &record.body;
            let workspace = lock(&self.store).workspace(session.workspace)?;
            let project = workspace.and_then(|workspace| {
                let id = workspace.body.project;
                settings.project(id)
            });
            let reached = record.owner == self.me || online.contains(&record.owner);
            let state = match as_seen(AnyRecord::Session(record.clone()), online) {
                _ if reached => json!(session.state),
                AnyRecord::Session(seen) => json!(seen.body.state),
                _ => json!("unreachable"),
            };
            let task = match &session.run {
                Some(run) => json!(run_name(run)),
                None => json!(session.name.as_deref().map(|name| self.shown(name))),
            };
            let mut line = json!({
                "session": session.id,
                "project": project.map(|project| &project.name),
                "machine": settings.machine_name(record.owner),
                "task": task,
                "state": state,
            });
            self.last_message(&mut line, said, Some(session.id));
            lines.push(session.id.to_string(), &line);
        }
        Ok(lines.text())
    }

    fn queues(&self, believed: &[Believed], counts: &mut Counts) -> Result<String, StoreError> {
        let mut lines = Lines::new();
        for one in believed.iter().filter(|one| !one.mode.is_off()) {
            counts.queues += 1;
            let record = lock(&self.store)
                .queue_record(one.id)?
                .map(|held| held.record);
            let runs: Vec<Value> = one
                .factory
                .iter()
                .flat_map(|status| &status.runs)
                .filter_map(|run| {
                    let queue = run.queue.as_ref()?;
                    Some(json!({
                        "run": run.run,
                        "pull_request": run.pr_url,
                        "state": queue.state,
                        "place": queue.place,
                        "next": queue.next,
                        "why": queue.why.as_deref().map(|why| self.shown(why)),
                        "held_by": queue
                            .holds
                            .iter()
                            .map(|hold| self.shown(&hold.text))
                            .collect::<Vec<_>>(),
                    }))
                })
                .collect();
            let line = json!({
                "project": one.name,
                "mode": one.mode,
                "queue": one.factory.as_ref().and_then(|status| status.queue.as_ref()),
                "order": record.as_ref().map(|record| &record.order),
                "stops": record.as_ref().map(|record| &record.stops),
                "runs": runs,
            });
            lines.push(one.name.clone(), &line);
        }
        Ok(lines.text())
    }

    fn open_issues(
        &self,
        settings: &SharedSettings,
        snapshots: &Issues,
        stuck: &HashSet<Key>,
        counts: &mut Counts,
    ) -> (String, Titles) {
        let read: HashMap<String, _> = settings
            .projects
            .iter()
            .filter_map(|project| github_repo(&project.repo))
            .map(|repo| (repo.clone(), snapshots(&repo)))
            .collect();
        let mut titles = Titles::default();
        let mut notes = Vec::new();
        let mut wanted = Vec::new();
        let on = watched(settings);
        let off = projects_off(settings, &on);
        let running = on.len();
        for (at, one) in on.into_iter().chain(off).enumerate() {
            let project = settings
                .project(one.project)
                .map_or_else(|| one.repo.clone(), |project| project.name.clone());
            let Some(snapshot) = read.get(&one.repo).and_then(Option::as_ref) else {
                if at >= running {
                    continue;
                }
                notes.push((
                    one.repo.clone(),
                    json!({"project": project, "not_read": "Foundry has not read this project's issues from GitHub"}),
                ));
                continue;
            };
            if snapshot.cut {
                notes.push((
                    one.repo.clone(),
                    json!({"project": project, "left_out": "GitHub has more open issues than Foundry reads, so some are missing here"}),
                ));
            }
            wanted.extend(
                snapshot
                    .issues
                    .iter()
                    .filter(|issue| {
                        issue
                            .labels
                            .iter()
                            .any(|label| label.starts_with(State::PREFIX))
                    })
                    .map(|issue| Wanted {
                        project: project.clone(),
                        watched: one.clone(),
                        issue: issue.clone(),
                    }),
            );
        }
        wanted.sort_by_key(|one| !stuck.contains(&one.key()));
        let wanted: Arc<[Wanted]> = wanted.into();
        self.reader.forget(&wanted);
        let seen = self.reader.seen(settings, &wanted);
        let mut lines = Lines::new();
        for (one, seen) in wanted.iter().zip(&seen).rev() {
            let (repo, issue) = (&one.watched.repo, &one.issue);
            counts.issues += 1;
            match seen {
                Seen::Approved { .. } => {
                    titles.approved.insert(one.key(), self.shown(&issue.title));
                }
                Seen::NotApproved => counts.not_approved += 1,
                Seen::NotRead(_) => counts.not_read += 1,
            }
            lines.push(issue_name(repo, issue.number), &self.issue_line(one, seen));
        }
        for (name, note) in notes {
            lines.push(name, &note);
        }
        (lines.text(), titles)
    }

    fn issue_line(&self, one: &Wanted, seen: &Seen) -> Value {
        let (repo, issue) = (&one.watched.repo, &one.issue);
        let mut line = json!({
            "project": one.project,
            "issue": issue_name(repo, issue.number),
            "author": issue.author,
        });
        match seen {
            Seen::Approved {
                blockers,
                comments,
                comments_left_out,
            } => {
                line["title"] = json!(self.shown(&issue.title));
                line["labels"] = json!(issue.labels);
                line["blocked_by"] = json!(blockers);
                line["body"] = json!(self.shown(&issue.body));
                line["comments"] = json!(comments);
                if *comments_left_out > 0 {
                    line["older_comments_left_out"] = json!(comments_left_out);
                }
            }
            Seen::NotApproved => line["approval"] = json!("not approved"),
            Seen::NotRead(why) => line["not_read"] = json!(self.shown(why)),
        }
        line
    }

    pub(super) fn named_issues(
        &self,
        settings: &SharedSettings,
        snapshots: &Issues,
        named: &[DirectorIssue],
    ) -> Vec<String> {
        let on = watched(settings);
        let off = projects_off(settings, &on);
        let all: Vec<Watched> = on.into_iter().chain(off).collect();
        let mut wanted = Vec::new();
        let places: Vec<Result<usize, String>> = named
            .iter()
            .map(|one| {
                let found = all
                    .iter()
                    .find(|watched| watched.repo.eq_ignore_ascii_case(&one.repo))
                    .and_then(|watched| {
                        let issue = snapshots(&watched.repo)?
                            .issues
                            .iter()
                            .find(|issue| issue.number == one.issue)?
                            .clone();
                        let project = settings
                            .project(watched.project)
                            .map_or_else(|| watched.repo.clone(), |project| project.name.clone());
                        Some(Wanted {
                            project,
                            watched: watched.clone(),
                            issue,
                        })
                    });
                let Some(found) = found else {
                    return Err(json!({
                        "issue": issue_name(&one.repo, one.issue),
                        "not_read": "it is not among the open issues Foundry has read",
                    })
                    .to_string());
                };
                wanted.push(found);
                Ok(wanted.len() - 1)
            })
            .collect();
        let wanted: Arc<[Wanted]> = wanted.into();
        let seen = self.reader.seen(settings, &wanted);
        places
            .into_iter()
            .map(|place| match place {
                Ok(at) => self.issue_line(&wanted[at], &seen[at]).to_string(),
                Err(missing) => missing,
            })
            .collect()
    }

    pub(super) fn last_words(
        &self,
        sessions: &dyn ThreadSessions,
        runs: &[RunId],
    ) -> Result<Vec<String>, StoreError> {
        let found = runs
            .iter()
            .map(|run| self.run_session(run))
            .collect::<Result<Vec<_>, _>>()?;
        let mut asks: BTreeMap<MachineId, BTreeSet<SessionId>> = BTreeMap::new();
        for (machine, session) in found.iter().flatten() {
            asks.entry(*machine).or_default().insert(*session);
        }
        let said = heard(sessions, asks, |_| true);
        Ok(found
            .into_iter()
            .map(|found| match found.map(|(_, session)| said.get(&session)) {
                None => "The run has no session to read.".to_owned(),
                Some(None) => "Its session has written no message.".to_owned(),
                Some(Some(Ok(text))) => self.shown(text),
                Some(Some(Err(why))) => {
                    self.shown(&format!("Its last message was not read: {why}"))
                }
            })
            .collect())
    }

    #[cfg(test)]
    pub(super) fn kept_issues(&self) -> Vec<IssueKey> {
        let mut kept: Vec<_> = lock(&self.reader.issues)
            .keys()
            .map(|(_, issue)| *issue)
            .collect();
        kept.sort_unstable();
        kept
    }

    fn run_session(&self, run: &RunId) -> Result<Option<(MachineId, SessionId)>, StoreError> {
        let store = lock(&self.store);
        for project in &store.settings()?.projects {
            for (_, status) in store.statuses(project.id)? {
                let held = status.held_up.iter().find(|held| &held.run == run);
                let Some(session) = held.and_then(|held| held.session) else {
                    continue;
                };
                if let Some(record) = store.session(session)? {
                    return Ok(Some((record.owner, session)));
                }
                if let Some(Target::Machine(machine)) = held.and_then(|held| held.machine) {
                    return Ok(Some((machine, session)));
                }
            }
        }
        drop(store);
        let newest = self
            .live()?
            .into_iter()
            .filter(|record| record.body.run.as_ref() == Some(run))
            .max_by_key(|record| record.version);
        Ok(newest.map(|record| (record.owner, record.body.id)))
    }
}

fn heard(
    sessions: &dyn ThreadSessions,
    asks: BTreeMap<MachineId, BTreeSet<SessionId>>,
    reached: impl Fn(MachineId) -> bool + Sync,
) -> HashMap<SessionId, Result<String, String>> {
    let reached = &reached;
    let answers = std::thread::scope(|scope| {
        let asked: Vec<_> = asks
            .into_iter()
            .map(|(machine, asked)| {
                let asked: Vec<SessionId> = asked.into_iter().collect();
                scope.spawn(move || {
                    let answer = if reached(machine) {
                        sessions
                            .last_messages(machine, &asked)
                            .map(|answer| answer.messages)
                            .map_err(|error| error.to_string())
                    } else {
                        Err("its machine is offline".to_owned())
                    };
                    (asked, answer)
                })
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|one| one.join().ok())
            .collect::<Vec<_>>()
    });
    let mut said = HashMap::new();
    for (asked, answer) in answers {
        match answer {
            Ok(mut messages) => said.extend(
                asked
                    .into_iter()
                    .filter_map(|session| Some((session, Ok(messages.remove(&session)?)))),
            ),
            Err(why) => {
                said.extend(asked.into_iter().map(|session| (session, Err(why.clone()))));
            }
        }
    }
    said
}

fn projects_off(settings: &SharedSettings, on: &[Watched]) -> Vec<Watched> {
    let mut off = settings.clone();
    off.projects.retain(|project| {
        github_repo(&project.repo).is_some_and(|repo| {
            !on.iter()
                .any(|one| one.project == project.id || one.repo.eq_ignore_ascii_case(&repo))
        })
    });
    for factory in off.project_factory.values_mut() {
        factory.on = !factory.logins.is_empty();
    }
    for host in off.project_host.values_mut() {
        host.on = true;
    }
    watched(&off)
}

impl Wanted {
    fn key(&self) -> Key {
        key(&self.watched.repo, self.issue.number)
    }
}

impl Reader {
    fn forget(&self, wanted: &[Wanted]) {
        let open: HashSet<Key> = wanted.iter().map(Wanted::key).collect();
        lock(&self.issues).retain(|key, _| open.contains(key));
    }

    fn seen(self: &Arc<Self>, settings: &SharedSettings, wanted: &Arc<[Wanted]>) -> Vec<Seen> {
        let until = self.clock.now() + READ_FOR;
        let settings = Arc::new(settings.clone());
        let mut of_repo: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (at, one) in wanted.iter().enumerate() {
            of_repo.entry(&one.watched.repo).or_default().push(at);
        }
        let mut jobs: BTreeMap<usize, Job> = BTreeMap::new();
        let mut heard = Vec::new();
        for (repo, issues) in &of_repo {
            match self.known(&settings, repo) {
                Some(known) => heard.push(Found::Reading((*repo).to_owned(), known)),
                None => {
                    jobs.insert(issues[0], Job::Reading);
                }
            }
        }
        let mut seen: BTreeMap<usize, Seen> = BTreeMap::new();
        let (tells, hears) = mpsc::channel();
        loop {
            for found in heard.drain(..) {
                match found {
                    Found::Issue(at, one) => {
                        seen.insert(at, one);
                    }
                    Found::Reading(repo, reading) => {
                        let reading = reading.map(Arc::new);
                        for at in of_repo.remove(repo.as_str()).unwrap_or_default() {
                            match &reading {
                                Err(why) => {
                                    seen.insert(at, Seen::NotRead(why.clone()));
                                }
                                Ok(reading) => match self.kept(reading, &wanted[at]) {
                                    Some(kept) => {
                                        seen.insert(at, kept);
                                    }
                                    None => {
                                        jobs.insert(at, Job::Issue(reading.clone()));
                                    }
                                },
                            }
                        }
                    }
                }
            }
            if seen.len() == wanted.len() || self.clock.now() >= until {
                break;
            }
            while Arc::strong_count(&self.busy) <= READERS
                && let Some((at, job)) = jobs.pop_first()
            {
                self.start(job, at, &settings, wanted, tells.clone());
            }
            heard.extend(hears.recv_timeout(LOOK_AGAIN));
            heard.extend(hears.try_iter());
        }
        (0..wanted.len())
            .map(|at| {
                seen.remove(&at)
                    .unwrap_or_else(|| Seen::NotRead(NO_TIME.to_owned()))
            })
            .collect()
    }

    fn start(
        self: &Arc<Self>,
        job: Job,
        at: usize,
        settings: &Arc<SharedSettings>,
        wanted: &Arc<[Wanted]>,
        tells: mpsc::Sender<Found>,
    ) {
        let (reader, settings, wanted) = (self.clone(), settings.clone(), wanted.clone());
        let busy = self.busy.clone();
        std::thread::spawn(move || {
            let one = &wanted[at];
            let found = match job {
                Job::Reading => Found::Reading(
                    one.watched.repo.clone(),
                    reader.keep_reading(&settings, &one.watched),
                ),
                Job::Issue(reading) => Found::Issue(at, reader.issue(&settings, &reading, one)),
            };
            drop(busy);
            let _ = tells.send(found);
        });
    }

    fn shown(&self, text: &str) -> String {
        shown(&self.hide, text)
    }

    fn known(&self, settings: &SharedSettings, repo: &str) -> Option<Result<Reading, String>> {
        let now = self.clock.now();
        lock(&self.readings)
            .get(repo)
            .filter(|kept| {
                *kept.settings == *settings
                    && now.saturating_sub(kept.at) < keep_for(kept.reading.is_ok())
            })
            .map(|kept| kept.reading.clone())
    }

    fn keep_reading(
        &self,
        settings: &Arc<SharedSettings>,
        watched: &Watched,
    ) -> Result<Reading, String> {
        let at = self.clock.now();
        let reading = self.reading(settings, watched);
        let mut all = lock(&self.readings);
        if all.get(&watched.repo).is_none_or(|kept| kept.at <= at) {
            all.insert(
                watched.repo.clone(),
                KeptReading {
                    settings: settings.clone(),
                    at,
                    reading: reading.clone(),
                },
            );
        }
        reading
    }

    fn reading(&self, settings: &SharedSettings, watched: &Watched) -> Result<Reading, String> {
        let (tracker, identity) = self.account(settings, watched)?;
        let instructors = config::instructors(&*tracker, &watched.repo)
            .unwrap_or_else(|error| Err(error.to_string()))
            .map_err(|why| format!("the project's instructors were not read: {why}"))?;
        Ok((identity, instructors))
    }

    fn account(&self, settings: &SharedSettings, watched: &Watched) -> Result<Account, String> {
        (self.github)(watched, settings)?
            .ok_or_else(|| "this machine has no GitHub account for the project".to_owned())
    }

    fn kept(&self, (identity, instructors): &Reading, one: &Wanted) -> Option<Seen> {
        let now = self.clock.now();
        lock(&self.issues)
            .get(&one.key())
            .filter(|kept| {
                kept.updated_at == one.issue.updated_at
                    && kept.instructors == *instructors
                    && kept.identity == *identity
                    && now.saturating_sub(kept.at)
                        < keep_for(!matches!(kept.seen, Seen::NotRead(_)))
            })
            .map(|kept| kept.seen.clone())
    }

    fn issue(
        &self,
        settings: &SharedSettings,
        (identity, instructors): &Reading,
        one: &Wanted,
    ) -> Seen {
        let at = self.clock.now();
        let (seen, identity) = match self.account(settings, &one.watched) {
            Ok((tracker, now)) => {
                if now != *identity {
                    self.drop_reading(&one.watched.repo, &now, at);
                }
                let seen = self
                    .read(&*tracker, &now, instructors, one)
                    .unwrap_or_else(|error| Seen::NotRead(error.to_string()));
                (seen, now)
            }
            Err(why) => (Seen::NotRead(why), identity.clone()),
        };
        let mut all = lock(&self.issues);
        all.retain(|_, kept| {
            at.saturating_sub(kept.at) < keep_for(!matches!(kept.seen, Seen::NotRead(_)))
        });
        if all.get(&one.key()).is_none_or(|kept| kept.at <= at) {
            all.insert(
                one.key(),
                Kept {
                    updated_at: one.issue.updated_at.clone(),
                    instructors: instructors.clone(),
                    identity,
                    at,
                    seen: seen.clone(),
                },
            );
        }
        seen
    }

    fn drop_reading(&self, repo: &str, identity: &FactoryIdentity, at: Duration) {
        lock(&self.readings).retain(|kept_repo, kept| {
            let same = matches!(&kept.reading, Ok((known, _)) if known == identity);
            kept_repo != repo || same || kept.at > at
        });
    }

    fn read(
        &self,
        tracker: &dyn Commenting,
        identity: &FactoryIdentity,
        instructors: &[String],
        one: &Wanted,
    ) -> Result<Seen, TrackerError> {
        let (repo, issue) = (one.watched.repo.as_str(), &one.issue);
        match tracker.claimed_approval(repo, issue.number, identity, instructors)? {
            Approval::Approved { labeled_at, .. } if labeled_at <= issue.updated_at => {}
            Approval::Approved { .. } => {
                return Ok(Seen::NotRead(
                    "it was approved after Foundry last read its text; ask again".to_owned(),
                ));
            }
            Approval::Refused(_) => return Ok(Seen::NotApproved),
        }
        let blockers = read_blockers(tracker, repo, issue.number, &issue.body)?
            .blockers
            .iter()
            .map(|blocker| json!(issue_name(&blocker.repo, blocker.number)))
            .collect();
        let trusted = tracker.trusted_comments(repo, issue.number, instructors, identity)?;
        let mut room = COMMENTS_BYTES;
        let mut comments: Vec<Value> = trusted
            .iter()
            .rev()
            .map_while(|comment| {
                let body = self.shown(&comment.body);
                room = room.checked_sub(body.len())?;
                Some(json!({
                    "author": comment.author,
                    "written_at": comment.written_at,
                    "edited_at": comment.edited_at,
                    "body": body,
                }))
            })
            .collect();
        comments.reverse();
        Ok(Seen::Approved {
            blockers,
            comments_left_out: trusted.len() - comments.len(),
            comments,
        })
    }
}

fn keep_for(read: bool) -> Duration {
    if read { KEEP } else { KEEP_FAILED }
}

fn reasons(held: &HeldUp, whole: Option<String>) -> (String, Option<String>) {
    match whole {
        Some(whole) if held.reason == whole || held.reason == cap_reason(&whole) => (whole, None),
        Some(whole) => (whole, Some(held.reason.clone())),
        None => (held.reason.clone(), None),
    }
}

fn shown(hide: &Hide, text: &str) -> String {
    capped(&hide(text), TEXT_BYTES)
}

fn key(repo: &str, number: IssueKey) -> Key {
    (repo.to_ascii_lowercase(), number)
}

pub(super) fn capped(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_owned();
    }
    let kept = &text[..text.floor_char_boundary(most)];
    let left_out = text.len() - kept.len();
    format!("{kept}\n[the last {left_out} bytes are left out]")
}

fn issue_name(repo: &str, issue: IssueKey) -> String {
    issue.in_repo(&repo.to_ascii_lowercase())
}

pub(super) fn run_name(run: &RunId) -> String {
    format!(
        "{}, attempt {}",
        issue_name(run.repo(), run.issue()),
        run.attempt()
    )
}

fn target_name(settings: &SharedSettings, target: &Target) -> String {
    match target {
        Target::Machine(id) => settings.machine_name(*id),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod an_issue_key {
    use foundry_proto::factory::RunId;

    use super::{issue_name, key, run_name};

    #[test]
    fn a_prefixed_key_is_named_as_it_is_written_and_is_no_other_issues() {
        let tracked = "ISS-7".parse().unwrap();
        assert_eq!(issue_name("Acme/App", tracked), "acme/app ISS-7");
        assert_eq!(issue_name("Acme/App", 7.into()), "acme/app#7");
        assert_eq!(
            run_name(&RunId::new("Acme/App", tracked, 2).unwrap()),
            "acme/app ISS-7, attempt 2"
        );
        assert_ne!(key("acme/app", tracked), key("acme/app", 7.into()));
    }
}
