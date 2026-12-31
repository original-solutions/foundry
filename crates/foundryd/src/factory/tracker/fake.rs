use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::lock::lock;

use super::contract::{
    Blocker, CONNECTION_HEADER, CONTRACT, CONTRACT_HEADER, Claim, ClaimAsk, Comment, Connection,
    Hello, People, Person, Posted, Ready, Release, Report, RunState, Scope, Scopes, Take, Text,
    Ticket, Tickets, WRITE_KEY_HEADER, Words,
};

pub const TOKEN: &str = "fake-tracker-token";
pub const SCOPE: &str = "board-1";
pub const PREFIX: &str = "ISS";
pub const SAM: &str = "person-sam";
pub const ADA: &str = "person-ada";
pub const FIRST: &str = "ISS-1";
pub const SECOND: &str = "ISS-2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    TokenPressesReady,
    TokenPutsReady,
    TokenPatchesReady,
    ReadyIdRepeats,
    ReadyNamesAnotherRevision,
    EditKeepsReady,
    TitleEditKeepsReady,
    BodyEditKeepsReady,
    TitleEditKeepsRevision,
    BodyEditKeepsRevision,
    ReassignKeepsReady,
    ReadyWhileClaimed,
    ClaimIgnoresReadyId,
    ClaimIgnoresRevision,
    ClaimIgnoresAssignee,
    ClaimIgnoresBlockers,
    ClaimIgnoresClosed,
    SecondClaimTaken,
    RefusalChangesTicket,
    ClaimKeepsReady,
    AttemptRepeats,
    ClaimTitleFollowsEdits,
    ClaimBodyFollowsEdits,
    ClaimTitleEmpty,
    ClaimBodyEmpty,
    NextClaimHasOldText,
    EveryoneAssignsNobody,
    ReleaseKeepsAssignment,
    WriteAfterRelease,
    WriteAfterHandover,
    WriteFromAnotherConnection,
    ReleaseFromAnotherConnection,
    ReassignEndsClaim,
    StateRefused,
    DoneLeavesOpen,
    TokenCommentInstructs,
    AnyPersonInstructs,
    TokenEditsPersonsComment,
    PersonCommentDoesNotInstruct,
    RepeatDoneAgain,
    RepeatAnsweredButDoneAgain,
    RepeatRefusedAfterRelease,
    RepeatClaimsAgain,
    ClaimedListEmpty,
    ClaimedListOfEveryone,
}

impl Fault {
    pub const ALL: [Self; 45] = [
        Self::TokenPressesReady,
        Self::TokenPutsReady,
        Self::TokenPatchesReady,
        Self::ReadyIdRepeats,
        Self::ReadyNamesAnotherRevision,
        Self::EditKeepsReady,
        Self::TitleEditKeepsReady,
        Self::BodyEditKeepsReady,
        Self::TitleEditKeepsRevision,
        Self::BodyEditKeepsRevision,
        Self::ReassignKeepsReady,
        Self::ReadyWhileClaimed,
        Self::ClaimIgnoresReadyId,
        Self::ClaimIgnoresRevision,
        Self::ClaimIgnoresAssignee,
        Self::ClaimIgnoresBlockers,
        Self::ClaimIgnoresClosed,
        Self::SecondClaimTaken,
        Self::RefusalChangesTicket,
        Self::ClaimKeepsReady,
        Self::AttemptRepeats,
        Self::ClaimTitleFollowsEdits,
        Self::ClaimBodyFollowsEdits,
        Self::ClaimTitleEmpty,
        Self::ClaimBodyEmpty,
        Self::NextClaimHasOldText,
        Self::EveryoneAssignsNobody,
        Self::ReleaseKeepsAssignment,
        Self::WriteAfterRelease,
        Self::WriteAfterHandover,
        Self::WriteFromAnotherConnection,
        Self::ReleaseFromAnotherConnection,
        Self::ReassignEndsClaim,
        Self::StateRefused,
        Self::DoneLeavesOpen,
        Self::TokenCommentInstructs,
        Self::AnyPersonInstructs,
        Self::TokenEditsPersonsComment,
        Self::PersonCommentDoesNotInstruct,
        Self::RepeatDoneAgain,
        Self::RepeatAnsweredButDoneAgain,
        Self::RepeatRefusedAfterRelease,
        Self::RepeatClaimsAgain,
        Self::ClaimedListEmpty,
        Self::ClaimedListOfEveryone,
    ];

    pub fn promise(self) -> usize {
        match self {
            Self::TokenPressesReady
            | Self::TokenPutsReady
            | Self::TokenPatchesReady
            | Self::ReadyIdRepeats
            | Self::ReadyNamesAnotherRevision => 1,
            Self::EditKeepsReady
            | Self::TitleEditKeepsReady
            | Self::BodyEditKeepsReady
            | Self::TitleEditKeepsRevision
            | Self::BodyEditKeepsRevision
            | Self::ReassignKeepsReady
            | Self::ReadyWhileClaimed => 2,
            Self::ClaimIgnoresReadyId
            | Self::ClaimIgnoresRevision
            | Self::ClaimIgnoresAssignee
            | Self::ClaimIgnoresBlockers
            | Self::ClaimIgnoresClosed
            | Self::SecondClaimTaken
            | Self::RefusalChangesTicket => 3,
            Self::ClaimKeepsReady
            | Self::AttemptRepeats
            | Self::ClaimTitleFollowsEdits
            | Self::ClaimBodyFollowsEdits
            | Self::ClaimTitleEmpty
            | Self::ClaimBodyEmpty
            | Self::NextClaimHasOldText
            | Self::EveryoneAssignsNobody
            | Self::ReleaseKeepsAssignment => 4,
            Self::WriteAfterRelease
            | Self::WriteAfterHandover
            | Self::WriteFromAnotherConnection
            | Self::ReleaseFromAnotherConnection
            | Self::ReassignEndsClaim
            | Self::StateRefused
            | Self::DoneLeavesOpen => 5,
            Self::TokenCommentInstructs
            | Self::AnyPersonInstructs
            | Self::TokenEditsPersonsComment
            | Self::PersonCommentDoesNotInstruct => 6,
            Self::RepeatDoneAgain
            | Self::RepeatAnsweredButDoneAgain
            | Self::RepeatRefusedAfterRelease
            | Self::RepeatClaimsAgain
            | Self::ClaimedListEmpty
            | Self::ClaimedListOfEveryone => 7,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("there is no such ticket")]
    NoTicket,
    #[error("this person may not do that")]
    NotAllowed,
    #[error("the ticket is claimed")]
    Claimed,
    #[error("the ticket is closed")]
    Closed,
}

struct Issue {
    key: String,
    title: String,
    body: String,
    revision: u64,
    assignee: Option<String>,
    assigned_by_claim: bool,
    ready: Option<Ready>,
    spent_ready: Option<String>,
    claim: Option<Claim>,
    last_text: Option<(Text, Text)>,
    building: bool,
    attempts: u32,
    closed: bool,
    waits_for: Vec<String>,
    comments: Vec<Comment>,
    posted: BTreeSet<String>,
    states: Vec<RunState>,
}

impl Issue {
    fn new(key: &str, title: &str, body: &str) -> Self {
        Self {
            key: key.to_owned(),
            title: title.to_owned(),
            body: body.to_owned(),
            revision: 1,
            assignee: None,
            assigned_by_claim: false,
            ready: None,
            spent_ready: None,
            claim: None,
            last_text: None,
            building: false,
            attempts: 0,
            closed: false,
            waits_for: Vec::new(),
            comments: Vec::new(),
            posted: BTreeSet::new(),
            states: Vec::new(),
        }
    }

    fn revision(&self) -> String {
        format!("r{}", self.revision)
    }

    fn end_claim(&mut self, keeps_assignment: bool) {
        self.claim = None;
        if self.assigned_by_claim && !self.building && !keeps_assignment {
            self.assignee = None;
        }
        self.assigned_by_claim = false;
        self.building = false;
    }
}

struct Member {
    person: Person,
    admin: bool,
}

#[derive(Clone)]
struct Answer {
    status: StatusCode,
    body: Vec<u8>,
    wait: Option<u64>,
}

impl Answer {
    fn json(body: &impl Serialize) -> Self {
        Self {
            status: StatusCode::OK,
            body: serde_json::to_vec(body).unwrap_or_default(),
            wait: None,
        }
    }

    fn status(status: StatusCode) -> Self {
        Self {
            status,
            body: Vec::new(),
            wait: None,
        }
    }
}

struct Inner {
    fault: Option<Fault>,
    people: Vec<Member>,
    issues: Vec<Issue>,
    connections: BTreeMap<Uuid, Connection>,
    answers: HashMap<(Uuid, String), Answer>,
    calls: Vec<String>,
    outage: usize,
    limit: Option<(usize, u64)>,
    press_refusal: Option<StatusCode>,
    press_outage: usize,
    release_outage: usize,
    loses_a_release: bool,
    release_keys: Vec<String>,
    hides_tickets: bool,
    slowness: Duration,
    only_the_assigned_press: bool,
    keeps_released_claim: bool,
    disconnect_fails: bool,
    disconnect_outage: usize,
    disconnect_keys: BTreeMap<Uuid, Vec<String>>,
    loses_answers: bool,
    hides_holder: bool,
    hangs: bool,
    hangs_ticket_reads: bool,
    made: u64,
}

pub struct Board {
    inner: Arc<Mutex<Inner>>,
    address: String,
    stop: Option<oneshot::Sender<()>>,
    server: Option<JoinHandle<()>>,
}

impl Board {
    pub fn start() -> std::io::Result<Self> {
        Self::serve(None)
    }

    pub fn broken(fault: Fault) -> std::io::Result<Self> {
        Self::serve(Some(fault))
    }

    fn serve(fault: Option<Fault>) -> std::io::Result<Self> {
        let inner = Arc::new(Mutex::new(Inner::new(fault)));
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let address = format!("http://{}", listener.local_addr()?);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, stopped) = oneshot::channel::<()>();
        let router = axum::Router::new()
            .fallback(answer)
            .with_state(Arc::clone(&inner));
        let server = std::thread::Builder::new()
            .name("fake-tracker".to_owned())
            .spawn(move || {
                runtime.block_on(async move {
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    tokio::select! {
                        _ = axum::serve(listener, router) => {}
                        _ = stopped => {}
                    }
                });
            })?;
        Ok(Self {
            inner,
            address,
            stop: Some(stop),
            server: Some(server),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn press(&self, person: &str, key: &str) -> Result<Ready, Refusal> {
        self.lock().press(person, key)
    }

    pub fn edit(&self, key: &str, title: &str, body: &str) -> Result<(), Refusal> {
        let mut inner = self.lock();
        let fault = inner.fault;
        let issue = inner.issue(key)?;
        let changed = (issue.title != title, issue.body != body);
        title.clone_into(&mut issue.title);
        body.clone_into(&mut issue.body);
        let keeps_revision = match fault {
            Some(Fault::TitleEditKeepsRevision) => changed == (true, false),
            Some(Fault::BodyEditKeepsRevision) => changed == (false, true),
            _ => false,
        };
        let keeps_ready = match fault {
            Some(Fault::EditKeepsReady) => true,
            Some(Fault::TitleEditKeepsReady) => changed == (true, false),
            Some(Fault::BodyEditKeepsReady) => changed == (false, true),
            _ => false,
        };
        if !keeps_revision {
            issue.revision += 1;
        }
        if !keeps_ready {
            issue.ready = None;
        }
        if let Some(claim) = &mut issue.claim {
            match fault {
                Some(Fault::ClaimTitleFollowsEdits) => claim.title = Text::new(title),
                Some(Fault::ClaimBodyFollowsEdits) => claim.body = Text::new(body),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn assign(&self, key: &str, person: Option<&str>) -> Result<(), Refusal> {
        let mut inner = self.lock();
        let fault = inner.fault;
        let issue = inner.issue(key)?;
        issue.assigned_by_claim = false;
        if issue.assignee.as_deref() != person {
            issue.assignee = person.map(str::to_owned);
            if fault != Some(Fault::ReassignKeepsReady) {
                issue.ready = None;
            }
            if fault == Some(Fault::ReassignEndsClaim) {
                issue.claim = None;
                issue.building = false;
            }
        }
        Ok(())
    }

    pub fn comment(&self, person: &str, key: &str, body: &str) -> Result<(), Refusal> {
        let mut inner = self.lock();
        let may_press = inner.may_press(person, key)?;
        let instructs = match inner.fault {
            Some(Fault::AnyPersonInstructs) => true,
            Some(Fault::PersonCommentDoesNotInstruct) => false,
            _ => may_press,
        };
        let id = inner.make("comment");
        let by = inner.person(person);
        inner.issue(key)?.comments.push(Comment {
            id,
            by,
            instructs,
            body: Text::new(body),
        });
        Ok(())
    }

    pub fn release(&self, person: &str, key: &str) -> Result<(), Refusal> {
        let mut inner = self.lock();
        if !inner.may_press(person, key)? {
            return Err(Refusal::NotAllowed);
        }
        let keeps = inner.fault == Some(Fault::ReleaseKeepsAssignment);
        inner.issue(key)?.end_claim(keeps);
        Ok(())
    }

    pub fn wait_for(&self, key: &str, blocker: &str) -> Result<(), Refusal> {
        let mut inner = self.lock();
        inner.issue(blocker)?;
        inner.issue(key)?.waits_for.push(blocker.to_owned());
        Ok(())
    }

    pub fn close(&self, key: &str) -> Result<(), Refusal> {
        self.lock().issue(key)?.closed = true;
        Ok(())
    }

    pub fn ticket(&self, key: &str) -> Result<Ticket, Refusal> {
        self.lock().ticket(key)
    }

    pub fn states(&self, key: &str) -> Result<Vec<RunState>, Refusal> {
        Ok(self.lock().issue(key)?.states.clone())
    }

    pub fn connections(&self) -> BTreeMap<Uuid, Connection> {
        self.lock().connections.clone()
    }

    pub fn calls(&self) -> Vec<String> {
        self.lock().calls.clone()
    }

    pub fn fail_next(&self, calls: usize) {
        self.lock().outage = calls;
    }

    pub fn limit_next(&self, calls: usize, seconds: u64) {
        self.lock().limit = Some((calls, seconds));
    }

    pub fn refuse_a_press_with(&self, status: StatusCode) {
        self.lock().press_refusal = Some(status);
    }

    pub fn fail_next_presses(&self, calls: usize) {
        self.lock().press_outage = calls;
    }

    pub fn fail_next_releases(&self, calls: usize) {
        self.lock().release_outage = calls;
    }

    pub fn lose_the_next_release(&self) {
        self.lock().loses_a_release = true;
    }

    pub fn release_keys(&self) -> Vec<String> {
        self.lock().release_keys.clone()
    }

    pub fn fail_ticket_reads(&self) {
        self.lock().hides_tickets = true;
    }

    pub fn answer_after(&self, slowness: Duration) {
        self.lock().slowness = slowness;
    }

    pub fn keep_a_released_claim(&self) {
        self.lock().keeps_released_claim = true;
    }

    pub fn fail_to_disconnect(&self) {
        self.lock().disconnect_fails = true;
    }

    pub fn fail_first_disconnects(&self, calls_of_each_connection: usize) {
        self.lock().disconnect_outage = calls_of_each_connection;
    }

    pub fn disconnect_keys(&self) -> BTreeMap<Uuid, Vec<String>> {
        self.lock().disconnect_keys.clone()
    }

    pub fn lose_answers(&self) {
        self.lock().loses_answers = true;
    }

    pub fn hide_who_holds_a_claim(&self) {
        self.lock().hides_holder = true;
    }

    pub fn let_only_the_assigned_person_press(&self) {
        self.lock().only_the_assigned_press = true;
    }

    pub fn hang(&self) {
        self.lock().hangs = true;
    }

    pub fn hang_ticket_reads(&self) {
        self.lock().hangs_ticket_reads = true;
    }

    pub fn add(&self, key: &str) {
        let issue = Issue::new(key, "Another ticket", "- [ ] It works as well.");
        self.lock().issues.push(issue);
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

impl Inner {
    fn new(fault: Option<Fault>) -> Self {
        let member = |id: &str, name: &str, admin| Member {
            person: Person {
                id: id.to_owned(),
                name: name.to_owned(),
            },
            admin,
        };
        Self {
            fault,
            people: vec![member(SAM, "Sam", true), member(ADA, "Ada", false)],
            issues: vec![
                Issue::new(FIRST, "The first ticket", "- [ ] It works."),
                Issue::new(SECOND, "The second ticket", "- [ ] It works too."),
            ],
            connections: BTreeMap::new(),
            answers: HashMap::new(),
            calls: Vec::new(),
            outage: 0,
            limit: None,
            press_refusal: None,
            press_outage: 0,
            release_outage: 0,
            loses_a_release: false,
            release_keys: Vec::new(),
            hides_tickets: false,
            slowness: Duration::ZERO,
            only_the_assigned_press: false,
            keeps_released_claim: false,
            disconnect_fails: false,
            disconnect_outage: 0,
            disconnect_keys: BTreeMap::new(),
            loses_answers: false,
            hides_holder: false,
            hangs: false,
            hangs_ticket_reads: false,
            made: 0,
        }
    }

    fn make(&mut self, what: &str) -> String {
        self.made += 1;
        format!("{what}-{}", self.made)
    }

    fn issue(&mut self, key: &str) -> Result<&mut Issue, Refusal> {
        self.issues
            .iter_mut()
            .find(|issue| issue.key == key)
            .ok_or(Refusal::NoTicket)
    }

    fn person(&self, id: &str) -> Person {
        self.people
            .iter()
            .find(|member| member.person.id == id)
            .map_or_else(
                || Person {
                    id: id.to_owned(),
                    name: id.to_owned(),
                },
                |member| member.person.clone(),
            )
    }

    fn may_press(&mut self, person: &str, key: &str) -> Result<bool, Refusal> {
        let assignee = self.issue(key)?.assignee.clone();
        let assigned = assignee.as_deref() == Some(person);
        if self.only_the_assigned_press {
            return Ok(assigned || assignee.is_none());
        }
        let member = self.people.iter().find(|member| member.person.id == person);
        Ok(member.is_some_and(|member| member.admin || assigned))
    }

    fn press(&mut self, person: &str, key: &str) -> Result<Ready, Refusal> {
        if !self.may_press(person, key)? {
            return Err(Refusal::NotAllowed);
        }
        let fault = self.fault;
        let by = self.person(person);
        let id = match fault {
            Some(Fault::ReadyIdRepeats) => "ready-1".to_owned(),
            _ => self.make("ready"),
        };
        let issue = self.issue(key)?;
        if issue.closed {
            return Err(Refusal::Closed);
        }
        if issue.claim.is_some() && fault != Some(Fault::ReadyWhileClaimed) {
            return Err(Refusal::Claimed);
        }
        let revision = match fault {
            Some(Fault::ReadyNamesAnotherRevision) => "r0".to_owned(),
            _ => issue.revision(),
        };
        let ready = Ready { id, by, revision };
        issue.ready = Some(ready.clone());
        Ok(ready)
    }

    fn ticket(&mut self, key: &str) -> Result<Ticket, Refusal> {
        self.issue(key)?;
        let issue = self
            .issues
            .iter()
            .find(|issue| issue.key == key)
            .ok_or(Refusal::NoTicket)?;
        let blocked_by = self
            .issues
            .iter()
            .filter(|other| issue.waits_for.contains(&other.key))
            .map(|other| Blocker {
                key: other.key.clone(),
                closed: other.closed,
                assignee: other.assignee.as_deref().map(|id| self.person(id)),
            })
            .collect();
        Ok(Ticket {
            key: issue.key.clone(),
            url: format!("https://tracker.example/{}", issue.key),
            title: Text::new(&issue.title),
            body: Text::new(&issue.body),
            revision: issue.revision(),
            assignee: issue.assignee.as_deref().map(|id| self.person(id)),
            ready: issue.ready.clone(),
            claim: issue.claim.clone().map(|claim| Claim {
                connection: if self.hides_holder {
                    Uuid::nil()
                } else {
                    claim.connection
                },
                ..claim
            }),
            closed: issue.closed,
            blocked_by,
            comments: issue.comments.clone(),
        })
    }

    fn call(&mut self, call: &Call) -> Answer {
        self.calls.push(format!("{} {}", call.method, call.path));
        if self.outage > 0 {
            self.outage -= 1;
            return Answer::status(StatusCode::SERVICE_UNAVAILABLE);
        }
        if let Some((calls, seconds)) = self.limit.take() {
            if calls > 1 {
                self.limit = Some((calls - 1, seconds));
            }
            return Answer {
                wait: Some(seconds),
                ..Answer::status(StatusCode::TOO_MANY_REQUESTS)
            };
        }
        if call.token.as_deref() != Some(TOKEN) {
            return Answer::status(StatusCode::UNAUTHORIZED);
        }
        let Some(connection) = call.connection else {
            return Answer::status(StatusCode::BAD_REQUEST);
        };
        if call.version.as_deref() != Some(CONTRACT.to_string().as_str()) {
            return Answer::status(StatusCode::BAD_REQUEST);
        }
        let kind = call.parts.get(2).map(String::as_str);
        let releases = kind == Some("release");
        if releases {
            self.release_keys.extend(call.key.clone());
        }
        let reads_a_ticket = call.reads_a_ticket();
        if (releases && self.release_outage > 0) || (reads_a_ticket && self.hides_tickets) {
            self.release_outage -= usize::from(releases);
            return Answer::status(StatusCode::SERVICE_UNAVAILABLE);
        }
        if call.method == Method::DELETE && call.path == "/connection" {
            let keys = self.disconnect_keys.entry(connection).or_default();
            keys.extend(call.key.clone());
            if keys.len() <= self.disconnect_outage {
                return Answer::status(StatusCode::SERVICE_UNAVAILABLE);
            }
        }
        if call.method == Method::GET {
            return self.read(call, connection).unwrap_or_else(Answer::status);
        }
        let Some(key) = call.key.clone() else {
            return Answer::status(StatusCode::BAD_REQUEST);
        };
        let kept = (connection, key);
        if let Some(answer) = self.repeated(call, &kept) {
            if self.fault == Some(Fault::RepeatAnsweredButDoneAgain) {
                let _ = self.write(call, connection);
            }
            if self.fault == Some(Fault::RepeatClaimsAgain) {
                self.claim_again(call, &answer);
            }
            return answer;
        }
        let answer = self.write(call, connection).unwrap_or_else(Answer::status);
        self.answers.insert(kept, answer.clone());
        let lost = releases && std::mem::take(&mut self.loses_a_release);
        if lost || self.loses_answers && matches!(kind, Some("claim" | "comments")) {
            return Answer::status(StatusCode::SERVICE_UNAVAILABLE);
        }
        answer
    }

    fn claim_again(&mut self, call: &Call, answer: &Answer) {
        let [_, key, what] = call.parts.as_slice() else {
            return;
        };
        let claim = serde_json::from_slice(&answer.body).ok();
        if let ("claim", Some(claim), Ok(issue)) = (what.as_str(), claim, self.issue(key)) {
            issue.claim = issue.claim.take().or(Some(claim));
        }
    }

    fn repeated(&mut self, call: &Call, kept: &(Uuid, String)) -> Option<Answer> {
        let answer = self.answers.get(kept)?.clone();
        match self.fault {
            Some(Fault::RepeatDoneAgain) => None,
            Some(Fault::RepeatRefusedAfterRelease) => {
                let key = call.path.split('/').nth(2).unwrap_or_default();
                let claimed = self.issue(key).is_ok_and(|issue| issue.claim.is_some());
                if claimed {
                    Some(answer)
                } else {
                    Some(Answer::status(StatusCode::CONFLICT))
                }
            }
            _ => Some(answer),
        }
    }

    fn read(&mut self, call: &Call, connection: Uuid) -> Result<Answer, StatusCode> {
        let parts: Vec<&str> = call.parts.iter().map(String::as_str).collect();
        match parts.as_slice() {
            [] => Ok(Answer::json(&Hello {
                contract: CONTRACT,
                name: "Fake tracker".to_owned(),
                person: self.person(SAM),
            })),
            ["scopes"] => Ok(Answer::json(&Scopes {
                scopes: vec![Scope {
                    id: SCOPE.to_owned(),
                    name: "A board".to_owned(),
                    prefix: PREFIX.to_owned(),
                }],
            })),
            ["people"] if call.asks("scope", SCOPE) => Ok(Answer::json(&People {
                people: self
                    .people
                    .iter()
                    .map(|member| member.person.clone())
                    .collect(),
            })),
            ["issues"] if call.asks("scope", SCOPE) => {
                let keys: Vec<String> = self
                    .issues
                    .iter()
                    .filter(|issue| {
                        if call.asks("claimed", "true") {
                            let own = issue.claim.as_ref().is_some_and(|claim| {
                                claim.connection == connection
                                    || self.fault == Some(Fault::ClaimedListOfEveryone)
                            });
                            own && self.fault != Some(Fault::ClaimedListEmpty)
                        } else {
                            call.asks("ready", "true")
                                && issue.ready.is_some()
                                && issue.claim.is_none()
                                && !issue.closed
                        }
                    })
                    .map(|issue| issue.key.clone())
                    .collect();
                let issues = keys.iter().filter_map(|key| self.ticket(key).ok());
                Ok(Answer::json(&Tickets {
                    issues: issues.collect(),
                }))
            }
            ["issues", key] => self
                .ticket(key)
                .map(|ticket| Answer::json(&ticket))
                .map_err(|_| StatusCode::NOT_FOUND),
            _ => Err(StatusCode::NOT_FOUND),
        }
    }

    fn write(&mut self, call: &Call, connection: Uuid) -> Result<Answer, StatusCode> {
        let parts: Vec<&str> = call.parts.iter().map(String::as_str).collect();
        match (call.method.as_str(), parts.as_slice()) {
            ("PUT", ["connection"]) => {
                let told: Connection = call.body()?;
                if told.scope != SCOPE {
                    return Err(StatusCode::NOT_FOUND);
                }
                self.connections.insert(connection, told);
                Ok(Answer::status(StatusCode::NO_CONTENT))
            }
            ("DELETE", ["connection"]) if self.disconnect_fails => {
                Err(StatusCode::INTERNAL_SERVER_ERROR)
            }
            ("DELETE", ["connection"]) => {
                self.connections.remove(&connection);
                Ok(Answer::status(StatusCode::NO_CONTENT))
            }
            ("POST", ["issues", key, "claim"]) => self.claim(key, &call.body()?, connection),
            ("POST", ["issues", key, "release"]) => {
                let release: Release = call.body()?;
                let holder = self
                    .found(key)?
                    .claim
                    .as_ref()
                    .map(|claim| claim.connection);
                let by = match self.fault {
                    Some(Fault::ReleaseFromAnotherConnection) => holder.unwrap_or(connection),
                    _ => connection,
                };
                self.held(key, &release.claim, by)?;
                if self.keeps_released_claim {
                    return Ok(Answer::status(StatusCode::NO_CONTENT));
                }
                let keeps = self.fault == Some(Fault::ReleaseKeepsAssignment);
                self.found(key)?.end_claim(keeps);
                Ok(Answer::status(StatusCode::NO_CONTENT))
            }
            ("POST", ["issues", key, "state"]) => {
                let report: Report = call.body()?;
                self.may_write(key, &report.claim, report.assignee.as_deref(), connection)?;
                if self.fault == Some(Fault::StateRefused) && report.state == RunState::NeedsInfo {
                    return Err(StatusCode::UNPROCESSABLE_ENTITY);
                }
                let closes = self.fault != Some(Fault::DoneLeavesOpen);
                let issue = self.found(key)?;
                match report.state {
                    RunState::Building => issue.building = true,
                    RunState::Done => issue.closed = issue.closed || closes,
                    _ => {}
                }
                issue.states.push(report.state);
                Ok(Answer::status(StatusCode::NO_CONTENT))
            }
            ("POST", ["issues", key, "comments"]) => {
                let words: Words = call.body()?;
                self.may_write(key, &words.claim, words.assignee.as_deref(), connection)?;
                let id = self.make("comment");
                let by = self.person(SAM);
                let instructs = self.fault == Some(Fault::TokenCommentInstructs);
                let issue = self.found(key)?;
                issue.posted.insert(id.clone());
                issue.comments.push(Comment {
                    id: id.clone(),
                    by,
                    instructs,
                    body: words.body,
                });
                Ok(Answer::json(&Posted { id }))
            }
            ("PUT", ["issues", key, "comments", id]) => {
                let words: Words = call.body()?;
                self.may_write(key, &words.claim, words.assignee.as_deref(), connection)?;
                let any = self.fault == Some(Fault::TokenEditsPersonsComment);
                let issue = self.found(key)?;
                let comment = issue
                    .comments
                    .iter_mut()
                    .find(|comment| comment.id == *id)
                    .ok_or(StatusCode::NOT_FOUND)?;
                if !any && !issue.posted.contains(*id) {
                    return Err(StatusCode::FORBIDDEN);
                }
                comment.body = words.body;
                Ok(Answer::status(StatusCode::NO_CONTENT))
            }
            ("POST", ["issues", key, "ready"]) => {
                self.press_by_token(Fault::TokenPressesReady, key)
            }
            ("PUT", ["issues", key]) => self.press_by_token(Fault::TokenPutsReady, key),
            ("PATCH", ["issues", key]) => self.press_by_token(Fault::TokenPatchesReady, key),
            _ => Err(StatusCode::NOT_FOUND),
        }
    }

    fn press_by_token(&mut self, fault: Fault, key: &str) -> Result<Answer, StatusCode> {
        if self.press_outage > 0 {
            self.press_outage -= 1;
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        if self.fault != Some(fault) {
            return Err(self.press_refusal.unwrap_or(StatusCode::NOT_FOUND));
        }
        self.press(SAM, key)
            .map(|ready| Answer::json(&ready))
            .map_err(|_| StatusCode::CONFLICT)
    }

    fn found(&mut self, key: &str) -> Result<&mut Issue, StatusCode> {
        self.issue(key).map_err(|_| StatusCode::NOT_FOUND)
    }

    fn claim(&mut self, key: &str, ask: &ClaimAsk, connection: Uuid) -> Result<Answer, StatusCode> {
        let fault = self.fault;
        let open: BTreeSet<String> = self
            .issues
            .iter()
            .filter(|issue| !issue.closed)
            .map(|issue| issue.key.clone())
            .collect();
        let everyone = self
            .connections
            .get(&connection)
            .is_some_and(|told| told.take == Take::Everyone);
        let id = self.make("claim");
        let issue = self.found(key)?;
        let again = fault == Some(Fault::SecondClaimTaken)
            && issue.claim.is_some()
            && issue.spent_ready.as_ref() == Some(&ask.ready);
        let ready = match &issue.ready {
            Some(ready) => ready.id == ask.ready || fault == Some(Fault::ClaimIgnoresReadyId),
            None => false,
        };
        let holds = (ready || again)
            && (issue.revision() == ask.revision || fault == Some(Fault::ClaimIgnoresRevision))
            && (issue.assignee == ask.assignee || fault == Some(Fault::ClaimIgnoresAssignee))
            && (issue.claim.is_none() || again)
            && (!issue.closed || fault == Some(Fault::ClaimIgnoresClosed))
            && (issue
                .waits_for
                .iter()
                .all(|blocker| !open.contains(blocker))
                || fault == Some(Fault::ClaimIgnoresBlockers));
        if !holds {
            if fault == Some(Fault::RefusalChangesTicket) {
                issue.ready = None;
            }
            return Err(StatusCode::CONFLICT);
        }
        issue.attempts = match fault {
            Some(Fault::AttemptRepeats) => 1,
            _ => issue.attempts + 1,
        };
        let now = (Text::new(&issue.title), Text::new(&issue.body));
        let last = issue.last_text.replace(now.clone());
        let (title, body) = match fault {
            Some(Fault::ClaimTitleEmpty) => (Text::new(""), now.1),
            Some(Fault::ClaimBodyEmpty) => (now.0, Text::new("")),
            Some(Fault::NextClaimHasOldText) => last.unwrap_or(now),
            _ => now,
        };
        let claim = Claim {
            id,
            connection,
            attempt: issue.attempts,
            title,
            body,
        };
        issue.claim = Some(claim.clone());
        issue.building = false;
        issue.spent_ready = Some(ask.ready.clone());
        if fault != Some(Fault::ClaimKeepsReady) {
            issue.ready = None;
        }
        if everyone && issue.assignee.is_none() && fault != Some(Fault::EveryoneAssignsNobody) {
            issue.assignee = Some(SAM.to_owned());
            issue.assigned_by_claim = true;
        }
        Ok(Answer::json(&claim))
    }

    fn held(&mut self, key: &str, claim: &str, connection: Uuid) -> Result<(), StatusCode> {
        let fault = self.fault;
        let issue = self.found(key)?;
        let holds = match &issue.claim {
            Some(held) => {
                held.id == claim
                    && (held.connection == connection
                        || fault == Some(Fault::WriteFromAnotherConnection))
            }
            None => fault == Some(Fault::WriteAfterRelease),
        };
        if holds {
            Ok(())
        } else {
            Err(StatusCode::CONFLICT)
        }
    }

    fn may_write(
        &mut self,
        key: &str,
        claim: &str,
        assignee: Option<&str>,
        connection: Uuid,
    ) -> Result<(), StatusCode> {
        self.held(key, claim, connection)?;
        let same = self.found(key)?.assignee.as_deref() == assignee;
        if same || self.fault == Some(Fault::WriteAfterHandover) {
            Ok(())
        } else {
            Err(StatusCode::CONFLICT)
        }
    }
}

struct Call {
    method: Method,
    path: String,
    parts: Vec<String>,
    query: Vec<(String, String)>,
    token: Option<String>,
    connection: Option<Uuid>,
    version: Option<String>,
    key: Option<String>,
    bytes: Bytes,
}

impl Call {
    fn new(method: Method, uri: &Uri, headers: &HeaderMap, bytes: Bytes) -> Self {
        let header = |name: &str| {
            let value = headers.get(name)?.to_str().ok()?;
            Some(value.to_owned())
        };
        let query = uri.query().unwrap_or_default();
        Self {
            method,
            path: uri.path().to_owned(),
            parts: uri
                .path()
                .split('/')
                .filter(|part| !part.is_empty())
                .map(decoded)
                .collect(),
            query: url::form_urlencoded::parse(query.as_bytes())
                .into_owned()
                .collect(),
            token: header("authorization")
                .and_then(|value| value.strip_prefix("Bearer ").map(str::to_owned)),
            connection: header(CONNECTION_HEADER).and_then(|value| value.parse().ok()),
            version: header(CONTRACT_HEADER),
            key: header(WRITE_KEY_HEADER).filter(|key| !key.is_empty()),
            bytes,
        }
    }

    fn reads_a_ticket(&self) -> bool {
        self.method == Method::GET && self.parts.len() == 2
    }

    fn asks(&self, name: &str, value: &str) -> bool {
        self.query
            .iter()
            .any(|(asked, given)| asked == name && given == value)
    }

    fn body<T: DeserializeOwned>(&self) -> Result<T, StatusCode> {
        serde_json::from_slice(&self.bytes).map_err(|_| StatusCode::BAD_REQUEST)
    }
}

fn decoded(part: &str) -> String {
    let pair = part.replace('+', "%2B");
    url::form_urlencoded::parse(pair.as_bytes())
        .next()
        .map(|(name, _)| name.into_owned())
        .unwrap_or_default()
}

async fn answer(
    State(inner): State<Arc<Mutex<Inner>>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let call = Call::new(method, &uri, &headers, bytes);
    let (hangs, slowness) = {
        let inner = lock(&inner);
        (
            inner.hangs || (inner.hangs_ticket_reads && call.reads_a_ticket()),
            inner.slowness,
        )
    };
    if hangs {
        std::future::pending::<()>().await;
    }
    if !slowness.is_zero() {
        tokio::time::sleep(slowness).await;
    }
    let answer = lock(&inner).call(&call);
    let mut response = (
        answer.status,
        [
            (CONTRACT_HEADER, CONTRACT.to_string()),
            ("content-type", "application/json".to_owned()),
        ],
        answer.body,
    )
        .into_response();
    if let Some(seconds) = answer.wait {
        let headers = response.headers_mut();
        headers.insert("retry-after", HeaderValue::from(seconds));
    }
    response
}
