use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::ids::ProjectId;
use foundry_proto::settings::SharedSettings;
use serde::{Deserialize, Serialize};

use super::{ApiError, answered, not_carried, on_store, parse_id, unprocessable};
use crate::attention::{Acting, acting_for};
use crate::clock::Clock;
use crate::coordinator::Coordinator;
use crate::factory::github::{Gh, TrackerError};
use crate::factory::github_repo;
use crate::secrets::redact;
use crate::store::Store;
use crate::sync::Peers;
use crate::sync::call::CARRIED;

const PATH: &str = "/api/issues/search";
const Q_AT_MOST: usize = 200;
const PER_PAGE: u32 = 30;
const SEARCHES_PER_WINDOW: usize = 20;
const WINDOW: Duration = Duration::from_secs(60);
const HOLD: Duration = Duration::from_secs(60);

pub trait Searcher: Send + Sync {
    fn gh(&self, repo: &str, logins: &[String]) -> Option<(String, Arc<dyn Gh>)>;

    fn hide(&self, text: &str) -> String;
}

#[derive(Default)]
struct Limit {
    sent: VecDeque<Duration>,
    held_until: Option<Duration>,
}

#[derive(Clone)]
struct Search {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    searcher: Arc<dyn Searcher>,
    clock: Arc<dyn Clock>,
    limits: Arc<Mutex<HashMap<String, Limit>>>,
}

pub fn router(
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    searcher: Arc<dyn Searcher>,
    clock: Arc<dyn Clock>,
) -> Router {
    Router::new().route(PATH, post(search)).with_state(Search {
        coordinator,
        store,
        peers,
        searcher,
        clock,
        limits: Arc::new(Mutex::new(HashMap::new())),
    })
}

#[derive(Deserialize)]
struct Query {
    q: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    state: Option<Wanted>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Wanted {
    Open,
    Closed,
    Merged,
}

impl Wanted {
    fn qualifier(self) -> &'static str {
        match self {
            Wanted::Open => "is:open",
            Wanted::Closed => "is:closed",
            Wanted::Merged => "is:merged",
        }
    }

    fn keeps(self, state: FoundState) -> bool {
        matches!(
            (self, state),
            (Wanted::Open, FoundState::Open)
                | (Wanted::Closed, FoundState::Closed)
                | (Wanted::Merged, FoundState::Merged)
        )
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct IssueSearch {
    items: Vec<FoundIssue>,
    skipped: Vec<SkippedProject>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FoundIssue {
    project: String,
    number: u64,
    title: String,
    url: String,
    kind: FoundKind,
    state: FoundState,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    draft: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct SkippedProject {
    project: String,
    reason: String,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub(crate) enum FoundKind {
    Issue,
    PullRequest,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub(crate) enum FoundState {
    Open,
    Closed,
    Merged,
}

struct Searched {
    order: usize,
    id: ProjectId,
    name: String,
    repo: String,
}

struct Group {
    label: String,
    gh: Arc<dyn Gh>,
    projects: Vec<Searched>,
}

enum Asked {
    Number(Option<u64>),
    Text(String),
}

#[derive(Deserialize)]
struct Item {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    repository_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    pull_request: Option<PullPart>,
}

#[derive(Deserialize)]
struct PullPart {
    #[serde(default)]
    merged_at: Option<String>,
}

#[derive(Deserialize)]
struct Found {
    items: Vec<Item>,
}

async fn search(
    State(search): State<Search>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let Json(query) = Json::<Query>::from_bytes(&body)?;
    let text = query.q.trim().to_owned();
    if text.is_empty() {
        return Err(unprocessable("say what to search for".to_owned()));
    }
    let length = text.chars().count();
    if length > Q_AT_MOST {
        return Err(unprocessable(format!(
            "a search is at most {Q_AT_MOST} characters, and this one is {length}"
        )));
    }
    let only = query
        .project
        .as_deref()
        .map(|text| parse_id(text, "project", ProjectId))
        .transpose()?;
    let settings = on_store(&search.store, |store| store.settings()).await?;
    if let Some(id) = only
        && !settings.projects.iter().any(|p| p.id == id)
    {
        return Err(ApiError::NotFound(format!("no project {id} here")));
    }
    match acting_for(
        search.coordinator.acting().await?,
        search.peers.me(),
        headers.contains_key(CARRIED),
    ) {
        Acting::Here => {}
        Acting::NoLonger => {
            return Err(ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "this machine no longer acts as coordinator, so nothing was searched; send it \
                 again"
                    .to_owned(),
            ));
        }
        Acting::Carry(acting) => {
            let carried = search
                .peers
                .call(acting, PATH, Some("application/json"), &body)
                .await;
            return Ok(match carried {
                Ok(answer) => answered(answer),
                Err(refused) => not_carried(&refused),
            });
        }
    }
    let asked = if is_number(&text) {
        Asked::Number(text.trim_start_matches('#').parse().ok())
    } else {
        Asked::Text(text)
    };
    let searcher = search.searcher.clone();
    let (groups, mut skipped) =
        blocking(move || groups(&settings, only, searcher.as_ref())).await?;
    let mut items = Vec::new();
    for group in groups {
        match &asked {
            Asked::Number(None) => {}
            Asked::Number(Some(number)) => {
                let (found, refused) = read_number(&search, group, *number, query.state).await?;
                items.extend(found);
                skipped.extend(refused);
            }
            Asked::Text(text) => match search_text(&search, &group, text, query.state).await? {
                Ok(found) => items.extend(found),
                Err(reason) => skipped.extend(group.projects.iter().map(|p| skip(p, &reason))),
            },
        }
    }
    skipped.sort_by_key(|(order, _)| *order);
    Ok(Json(IssueSearch {
        items,
        skipped: skipped.into_iter().map(|(_, skip)| skip).collect(),
    })
    .into_response())
}

impl Search {
    fn admit(&self, label: &str) -> Result<(), String> {
        let now = self.clock.now();
        let mut limits = self.limits.lock().unwrap_or_else(PoisonError::into_inner);
        let limit = limits.entry(label.to_owned()).or_default();
        while limit
            .sent
            .front()
            .is_some_and(|sent| now.saturating_sub(*sent) >= WINDOW)
        {
            limit.sent.pop_front();
        }
        let held = limit.held_until.is_some_and(|until| now < until);
        if held || limit.sent.len() >= SEARCHES_PER_WINDOW {
            return Err(format!(
                "GitHub's search limit is spent for {label}; try again in a minute"
            ));
        }
        limit.sent.push_back(now);
        Ok(())
    }

    fn hold(&self, label: &str) {
        let until = self.clock.now() + HOLD;
        self.limits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(label.to_owned())
            .or_default()
            .held_until = Some(until);
    }
}

fn is_number(text: &str) -> bool {
    let digits = text.strip_prefix('#').unwrap_or(text);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

fn skip(project: &Searched, reason: &str) -> (usize, SkippedProject) {
    (
        project.order,
        SkippedProject {
            project: project.id.to_string(),
            reason: reason.to_owned(),
        },
    )
}

fn logins_of(settings: &SharedSettings, id: ProjectId) -> Vec<String> {
    let mut logins: Vec<String> = settings
        .project_factory
        .get(&id)
        .map(|factory| factory.logins.clone())
        .unwrap_or_default();
    if let Some(host) = settings.project_host.get(&id)
        && !host.login.is_empty()
        && !logins.contains(&host.login)
    {
        logins.push(host.login.clone());
    }
    logins
}

fn groups(
    settings: &SharedSettings,
    only: Option<ProjectId>,
    searcher: &dyn Searcher,
) -> (Vec<Group>, Vec<(usize, SkippedProject)>) {
    let mut groups: Vec<Group> = Vec::new();
    let mut skipped = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for (order, project) in settings.projects.iter().enumerate() {
        if only.is_some_and(|id| id != project.id) {
            continue;
        }
        let Some(repo) = github_repo(&project.repo) else {
            skipped.push((
                order,
                SkippedProject {
                    project: project.id.to_string(),
                    reason: format!("{} is not a GitHub repo", project.name),
                },
            ));
            continue;
        };
        let key = repo.to_ascii_lowercase();
        if seen.contains(&key) {
            continue;
        }
        let searched = Searched {
            order,
            id: project.id,
            name: project.name.clone(),
            repo,
        };
        let Some((label, gh)) = searcher.gh(&searched.repo, &logins_of(settings, project.id))
        else {
            let reason = format!(
                "{} has no GitHub login this machine holds a token for",
                searched.name
            );
            skipped.push(skip(&searched, &reason));
            continue;
        };
        seen.push(key);
        match groups.iter_mut().find(|group| group.label == label) {
            Some(group) => group.projects.push(searched),
            None => groups.push(Group {
                label,
                gh,
                projects: vec![searched],
            }),
        }
    }
    (groups, skipped)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

async fn read_number(
    search: &Search,
    group: Group,
    number: u64,
    wanted: Option<Wanted>,
) -> Result<(Vec<FoundIssue>, Vec<(usize, SkippedProject)>), ApiError> {
    let gh = group.gh.clone();
    let searcher = search.searcher.clone();
    let paths: Vec<String> = group
        .projects
        .iter()
        .map(|project| format!("repos/{}/issues/{number}", project.repo))
        .collect();
    let answers = blocking(move || {
        paths
            .iter()
            .map(|path| match gh.gh(&args(&["api", path])) {
                Ok(text) => Ok(Some(text)),
                Err(TrackerError::NotFound { .. }) => Ok(None),
                Err(e) => Err(searcher.hide(&e.to_string())),
            })
            .collect::<Vec<_>>()
    })
    .await?;
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for (project, answer) in group.projects.iter().zip(answers) {
        match answer {
            Ok(Some(text)) => match serde_json::from_str::<Item>(&text) {
                Ok(item) => items.extend(found_in(item, project, wanted)),
                Err(e) => skipped.push(skip(project, &unreadable(&e))),
            },
            Ok(None) => {}
            Err(hidden) => skipped.push(skip(project, &hidden)),
        }
    }
    Ok((items, skipped))
}

async fn search_text(
    search: &Search,
    group: &Group,
    text: &str,
    wanted: Option<Wanted>,
) -> Result<Result<Vec<FoundIssue>, String>, ApiError> {
    if let Err(held) = search.admit(&group.label) {
        return Ok(Err(held));
    }
    let mut q = text.to_owned();
    for project in &group.projects {
        q.push_str(" repo:");
        q.push_str(&project.repo);
    }
    if let Some(wanted) = wanted {
        q.push(' ');
        q.push_str(wanted.qualifier());
    }
    let per_page = format!("per_page={PER_PAGE}");
    let q = format!("q={q}");
    let call = args(&[
        "api",
        "-X",
        "GET",
        "search/issues",
        "-f",
        &per_page,
        "-f",
        &q,
    ]);
    let gh = group.gh.clone();
    let searcher = search.searcher.clone();
    let answer = blocking(move || {
        gh.gh(&call).map_err(|e| {
            (
                matches!(e, TrackerError::RateLimited { .. }),
                searcher.hide(&e.to_string()),
            )
        })
    })
    .await?;
    let text = match answer {
        Ok(text) => text,
        Err((rate_limited, hidden)) => {
            if rate_limited {
                search.hold(&group.label);
            }
            return Ok(Err(hidden));
        }
    };
    let answer: Found = match serde_json::from_str(&text) {
        Ok(answer) => answer,
        Err(e) => return Ok(Err(unreadable(&e))),
    };
    let projects: Vec<&Searched> = group.projects.iter().collect();
    Ok(Ok(answer
        .items
        .into_iter()
        .filter_map(|item| found(item, &projects, wanted))
        .collect()))
}

fn unreadable(e: &serde_json::Error) -> String {
    format!("GitHub's answer could not be read: {e}")
}

fn found(item: Item, projects: &[&Searched], wanted: Option<Wanted>) -> Option<FoundIssue> {
    let repo = item
        .repository_url
        .strip_prefix("https://api.github.com/repos/")?;
    let project = projects
        .iter()
        .find(|project| project.repo.eq_ignore_ascii_case(repo))?;
    found_in(item, project, wanted)
}

fn found_in(item: Item, project: &Searched, wanted: Option<Wanted>) -> Option<FoundIssue> {
    let kind = match item.pull_request {
        Some(_) => FoundKind::PullRequest,
        None => FoundKind::Issue,
    };
    let merged = item
        .pull_request
        .as_ref()
        .is_some_and(|pull| pull.merged_at.is_some());
    let state = match (merged, item.state.as_str()) {
        (true, _) => FoundState::Merged,
        (false, "open") => FoundState::Open,
        (false, _) => FoundState::Closed,
    };
    if wanted.is_some_and(|wanted| !wanted.keeps(state)) {
        return None;
    }
    Some(FoundIssue {
        project: project.id.to_string(),
        number: item.number,
        title: redact(&item.title),
        url: redact(&item.html_url),
        kind,
        state,
        draft: kind == FoundKind::PullRequest && state == FoundState::Open && item.draft,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::factory::{HostOptions, ProjectFactory, ProjectHost, VimsOptions};
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{MachineId, ProjectId};
    use foundry_proto::messages::{ISSUE_SEARCH_SINCE, PROTOCOL, PeerMessage};
    use foundry_proto::settings::{Machine, Project, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::clock::FakeClock;
    use crate::coordinator::Coordinator;
    use crate::factory::github::{Budget, Gh, OtherKind, TrackerError, budget_of};
    use crate::store::Store;
    use crate::sync::call::CARRIED;
    use crate::sync::{Conn, Dialer, Peers};

    const TOKEN: &str = "ghp_searchMadeUpToken1234567890abcdefAB";
    const HELD: &str = "GitHub's search limit is spent for alice; try again in a minute";

    type Respond = Box<dyn Fn(&[String]) -> Result<String, TrackerError> + Send + Sync>;

    struct FakeGh {
        calls: Mutex<Vec<Vec<String>>>,
        respond: Respond,
    }

    impl FakeGh {
        fn new(
            respond: impl Fn(&[String]) -> Result<String, TrackerError> + Send + Sync + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                respond: Box::new(respond),
            })
        }

        fn calls(&self) -> Vec<Vec<String>> {
            self.calls.lock().unwrap().clone()
        }

        fn searches(&self) -> Vec<String> {
            self.calls()
                .iter()
                .filter(|args| args.iter().any(|a| a == "search/issues"))
                .map(|args| q_of(args))
                .collect()
        }
    }

    impl Gh for FakeGh {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            self.calls.lock().unwrap().push(args.to_vec());
            (self.respond)(args)
        }
    }

    #[derive(Default)]
    struct Keys {
        logins: BTreeMap<String, Arc<FakeGh>>,
        apps: BTreeMap<String, Arc<FakeGh>>,
        asked: Mutex<Vec<(String, Vec<String>)>>,
        threads: Mutex<Vec<std::thread::ThreadId>>,
        hidden_on: Mutex<Vec<std::thread::ThreadId>>,
    }

    impl Keys {
        fn login(mut self, login: &str, gh: &Arc<FakeGh>) -> Self {
            self.logins.insert(login.to_owned(), gh.clone());
            self
        }

        fn app(mut self, owner: &str, gh: &Arc<FakeGh>) -> Self {
            self.apps.insert(owner.to_owned(), gh.clone());
            self
        }

        fn asked(&self) -> Vec<(String, Vec<String>)> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Searcher for Keys {
        fn gh(&self, repo: &str, logins: &[String]) -> Option<(String, Arc<dyn Gh>)> {
            self.threads
                .lock()
                .unwrap()
                .push(std::thread::current().id());
            self.asked
                .lock()
                .unwrap()
                .push((repo.to_owned(), logins.to_vec()));
            let owner = repo.split('/').next()?;
            if let Some(gh) = self.apps.get(owner) {
                return Some((format!("app:{owner}"), gh.clone() as Arc<dyn Gh>));
            }
            logins.iter().find_map(|login| {
                self.logins
                    .get(login)
                    .map(|gh| (login.clone(), gh.clone() as Arc<dyn Gh>))
            })
        }

        fn hide(&self, text: &str) -> String {
            self.hidden_on
                .lock()
                .unwrap()
                .push(std::thread::current().id());
            text.replace(TOKEN, "[hidden]")
        }
    }

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    struct Answers {
        body: &'static str,
        paths: Arc<Mutex<Vec<String>>>,
        sent: Arc<Mutex<Vec<Vec<u8>>>>,
        typed: Arc<Mutex<Vec<Option<String>>>>,
    }

    impl Dialer for Answers {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            let (near, far) = Conn::pair();
            let (body, paths, sent, typed) = (
                self.body,
                self.paths.clone(),
                self.sent.clone(),
                self.typed.clone(),
            );
            tokio::spawn(async move {
                let Conn { send, mut recv } = far;
                let Some(text) = recv.recv().await else {
                    return;
                };
                if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                    sent.lock().unwrap().push(call.body.bytes());
                    typed.lock().unwrap().push(call.content_type);
                    paths.lock().unwrap().push(call.path);
                }
                let hex: String = body.bytes().map(|b| format!("{b:02x}")).collect();
                let answer = json!({ "type": "answer", "status": 200, "body": hex, "version": 0 });
                let _ = send.send(answer.to_string()).await;
            });
            Box::pin(async { Ok(near) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        peers: Peers,
        addr: std::net::SocketAddr,
        clock: Arc<FakeClock>,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new(keys: &Arc<Keys>, settings: impl FnOnce(&mut SharedSettings)) -> Self {
            Self::with(keys, None, Arc::new(NoDial), settings).await
        }

        async fn with(
            keys: &Arc<Keys>,
            acting_peer: Option<MachineId>,
            dialer: Arc<dyn Dialer>,
            settings: impl FnOnce(&mut SharedSettings),
        ) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            settings(&mut held);
            if let Some(peer) = acting_peer {
                held.machines = vec![Machine {
                    id: peer,
                    name: "trilogy-mac".into(),
                    address: "100.64.0.2".into(),
                    key: Hex::default(),
                }];
                held.priority = vec![peer, me];
            }
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), dialer);
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let clock = Arc::new(FakeClock::new());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = router(
                coordinator,
                store,
                peers.clone(),
                keys.clone() as Arc<dyn Searcher>,
                clock.clone(),
            );
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                peers,
                addr,
                clock,
                _server: server,
            }
        }

        async fn call(&self, body: &str, carried: bool) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let marked = if carried {
                format!("{CARRIED}: 1\r\n")
            } else {
                String::new()
            };
            let request = format!(
                "POST /api/issues/search HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{marked}\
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
            let body = if head
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked")
            {
                unchunked(body)
            } else {
                body.to_owned()
            };
            (head.split(' ').nth(1).unwrap().parse().unwrap(), body)
        }

        async fn search(&self, body: Value) -> Value {
            let (status, text) = self.call(&body.to_string(), false).await;
            assert_eq!(status, 200, "{text}");
            serde_json::from_str(&text).unwrap()
        }

        async fn link(&self, peer: MachineId) {
            self.link_at(peer, PROTOCOL).await;
        }

        async fn link_at(&self, peer: MachineId, protocol: u16) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let hello = PeerMessage::Hello {
                protocol,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
            };
            let nothing = PeerMessage::Records {
                protocol,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            tokio::spawn(async move {
                let _send = send;
                while recv.recv().await.is_some() {}
            });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    fn unchunked(body: &str) -> String {
        let mut out = String::new();
        let mut rest = body;
        while let Some((size, after)) = rest.split_once("\r\n") {
            let size = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
            if size == 0 {
                break;
            }
            out.push_str(&after[..size]);
            rest = after[size..].trim_start_matches("\r\n");
        }
        out
    }

    fn error_of(body: &str) -> String {
        let json: Value = serde_json::from_str(body).unwrap();
        json["error"].as_str().unwrap().to_owned()
    }

    fn project(held: &mut SharedSettings, id: ProjectId, name: &str, repo: &str) {
        held.projects.push(Project {
            id,
            name: name.into(),
            repo: repo.into(),
        });
    }

    fn factory(held: &mut SharedSettings, id: ProjectId, logins: &[&str], on: bool) {
        held.project_factory.insert(
            id,
            ProjectFactory {
                on,
                logins: logins.iter().map(|l| l.to_string()).collect(),
                ..Default::default()
            },
        );
    }

    fn host(held: &mut SharedSettings, id: ProjectId, login: &str) {
        held.project_host.insert(
            id,
            ProjectHost {
                on: true,
                paused: false,
                login: login.into(),
                options: HostOptions::Vims(VimsOptions::default()),
            },
        );
    }

    fn github(repo: &str) -> String {
        format!("https://github.com/{repo}")
    }

    fn q_of(args: &[String]) -> String {
        args.iter()
            .find_map(|a| a.strip_prefix("q="))
            .unwrap_or_else(|| panic!("no q in {args:?}"))
            .to_owned()
    }

    fn not_found(args: &[String]) -> TrackerError {
        TrackerError::NotFound {
            command: format!("gh {}", args.join(" ")),
            status: 1,
            stderr: "gh: Not Found (HTTP 404)".into(),
        }
    }

    fn rate_limited() -> TrackerError {
        TrackerError::RateLimited {
            command: "gh api -X GET search/issues".into(),
            stderr: "gh: API rate limit exceeded (HTTP 403)".into(),
        }
    }

    fn issue(repo: &str, number: u64, title: &str, state: &str) -> Value {
        json!({
            "number": number,
            "title": title,
            "html_url": format!("https://github.com/{repo}/issues/{number}"),
            "state": state,
            "repository_url": format!("https://api.github.com/repos/{repo}"),
        })
    }

    fn pull(repo: &str, number: u64, title: &str, state: &str, merged: bool, draft: bool) -> Value {
        json!({
            "number": number,
            "title": title,
            "html_url": format!("https://github.com/{repo}/pull/{number}"),
            "state": state,
            "draft": draft,
            "repository_url": format!("https://api.github.com/repos/{repo}"),
            "pull_request": {
                "url": format!("https://api.github.com/repos/{repo}/pulls/{number}"),
                "merged_at": if merged { json!("2026-12-13T10:00:00Z") } else { Value::Null },
            },
        })
    }

    fn found(items: Vec<Value>) -> String {
        json!({ "total_count": items.len(), "incomplete_results": false, "items": items })
            .to_string()
    }

    fn searching(items: Vec<Value>) -> Arc<FakeGh> {
        let answer = found(items);
        FakeGh::new(move |args| {
            if args.iter().any(|a| a == "search/issues") {
                Ok(answer.clone())
            } else {
                Err(not_found(args))
            }
        })
    }

    fn reading(answers: Vec<(&str, Value)>) -> Arc<FakeGh> {
        let answers: BTreeMap<String, String> = answers
            .into_iter()
            .map(|(path, answer)| (path.to_owned(), answer.to_string()))
            .collect();
        FakeGh::new(move |args| match args {
            [api, path] if api == "api" => {
                answers.get(path).cloned().ok_or_else(|| not_found(args))
            }
            _ => panic!("not a read of one item: {args:?}"),
        })
    }

    fn items_of(answer: &Value) -> Vec<(String, u64)> {
        answer["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["project"].as_str().unwrap().to_owned(),
                    item["number"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn skipped_of(answer: &Value) -> Vec<(String, String)> {
        answer["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skip| {
                (
                    skip["project"].as_str().unwrap().to_owned(),
                    skip["reason"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    fn one_project(held: &mut SharedSettings, id: ProjectId) {
        project(held, id, "softfac", &github("rawphp/softfac"));
        factory(held, id, &["alice"], true);
    }

    mod runtime {
        use super::*;

        #[tokio::test]
        async fn choosing_a_credential_runs_off_the_async_runtime() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            served.search(json!({"q": "palette"})).await;
            let threads = keys.threads.lock().unwrap().clone();
            assert!(!threads.is_empty());
            assert!(
                threads.iter().all(|t| *t != std::thread::current().id()),
                "a credential was chosen on the runtime's thread"
            );
        }

        #[tokio::test]
        async fn a_failure_is_hidden_off_the_async_runtime() {
            let gh = FakeGh::new(|_| {
                Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: format!("HTTP 500 with {TOKEN} in it"),
                })
            });
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            for q in ["#7", "palette"] {
                let answer = served.search(json!({ "q": q })).await;
                assert!(!answer.to_string().contains(TOKEN), "{answer}");
            }
            let hidden_on = keys.hidden_on.lock().unwrap().clone();
            assert_eq!(hidden_on.len(), 2);
            assert!(
                hidden_on.iter().all(|t| *t != std::thread::current().id()),
                "a failure was hidden on the runtime's thread"
            );
        }
    }

    mod body {
        use super::*;

        #[tokio::test]
        async fn an_empty_or_blank_q_is_422_and_calls_nothing() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            for body in [json!({ "q": "" }), json!({ "q": "  \n\t " })] {
                let (status, text) = served.call(&body.to_string(), false).await;
                assert_eq!(status, 422, "{text}");
            }
            assert!(gh.calls().is_empty());
            assert!(keys.asked().is_empty());
        }

        #[tokio::test]
        async fn a_q_over_200_characters_after_trimming_is_422_and_one_of_200_is_searched() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let long = "é".repeat(201);
            let (status, text) = served.call(&json!({ "q": long }).to_string(), false).await;
            assert_eq!(status, 422, "{text}");
            assert!(gh.calls().is_empty());
            let most = format!("  {}  ", "é".repeat(200));
            served.search(json!({ "q": most })).await;
            assert_eq!(
                gh.searches(),
                [format!("{} repo:rawphp/softfac", "é".repeat(200))]
            );
        }

        #[tokio::test]
        async fn a_state_outside_the_three_or_a_missing_q_is_422() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            for body in [
                json!({ "q": "palette", "state": "draft" }),
                json!({ "q": "palette", "state": "Open" }),
                json!({ "state": "open" }),
            ] {
                let (status, text) = served.call(&body.to_string(), false).await;
                assert_eq!(status, 422, "{body} {text}");
            }
            assert!(gh.calls().is_empty());
        }

        #[tokio::test]
        async fn a_project_that_is_not_a_project_id_in_the_settings_is_404() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            for project in [ProjectId::random().to_string(), "softfac".to_owned()] {
                let body = json!({ "q": "palette", "project": project });
                let (status, text) = served.call(&body.to_string(), false).await;
                assert_eq!(status, 404, "{text}");
            }
            assert!(gh.calls().is_empty());
        }
    }

    mod projects {
        use super::*;

        #[tokio::test]
        async fn a_project_whose_repo_is_not_on_github_is_skipped_saying_so() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (lab, id) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |held| {
                project(held, lab, "lab", "https://gitlab.com/rawphp/lab");
                factory(held, lab, &["alice"], true);
                one_project(held, id);
            })
            .await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(
                skipped_of(&answer),
                [(lab.to_string(), "lab is not a GitHub repo".to_owned())]
            );
            assert_eq!(gh.searches(), ["palette repo:rawphp/softfac"]);
        }

        #[tokio::test]
        async fn a_project_with_the_factory_off_still_searches_with_its_stored_logins() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| {
                project(held, id, "softfac", &github("rawphp/softfac"));
                factory(held, id, &["alice"], false);
            })
            .await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert!(skipped_of(&answer).is_empty(), "{answer}");
            assert_eq!(
                keys.asked(),
                [("rawphp/softfac".to_owned(), vec!["alice".to_owned()])]
            );
            assert_eq!(gh.searches(), ["palette repo:rawphp/softfac"]);
        }

        #[tokio::test]
        async fn a_project_with_only_a_host_login_searches_with_it() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("bob", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| {
                project(held, id, "softfac", &github("rawphp/softfac"));
                host(held, id, "bob");
            })
            .await;
            served.search(json!({ "q": "palette" })).await;
            assert_eq!(
                keys.asked(),
                [("rawphp/softfac".to_owned(), vec!["bob".to_owned()])]
            );
            assert_eq!(gh.searches(), ["palette repo:rawphp/softfac"]);
        }

        #[tokio::test]
        async fn the_host_login_follows_the_factory_logins_and_is_never_listed_twice() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (one, two) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |held| {
                project(held, one, "one", &github("rawphp/one"));
                factory(held, one, &["alice", "bob"], true);
                host(held, one, "bob");
                project(held, two, "two", &github("rawphp/two"));
                factory(held, two, &["alice"], true);
                host(held, two, "carol");
            })
            .await;
            served.search(json!({ "q": "palette" })).await;
            assert_eq!(
                keys.asked(),
                [
                    (
                        "rawphp/one".to_owned(),
                        vec!["alice".to_owned(), "bob".to_owned()]
                    ),
                    (
                        "rawphp/two".to_owned(),
                        vec!["alice".to_owned(), "carol".to_owned()]
                    ),
                ]
            );
        }

        #[tokio::test]
        async fn a_project_with_no_login_or_no_token_is_skipped_and_no_default_login_is_tried() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (bare, tokenless, id) = (
                ProjectId::random(),
                ProjectId::random(),
                ProjectId::random(),
            );
            let served = Served::new(&keys, |held| {
                project(held, bare, "bare", &github("rawphp/bare"));
                project(held, tokenless, "tokenless", &github("rawphp/tokenless"));
                factory(held, tokenless, &["dave"], true);
                one_project(held, id);
            })
            .await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(
                skipped_of(&answer),
                [
                    (
                        bare.to_string(),
                        "bare has no GitHub login this machine holds a token for".to_owned()
                    ),
                    (
                        tokenless.to_string(),
                        "tokenless has no GitHub login this machine holds a token for".to_owned()
                    ),
                ]
            );
            assert_eq!(
                keys.asked(),
                [
                    ("rawphp/bare".to_owned(), Vec::new()),
                    ("rawphp/tokenless".to_owned(), vec!["dave".to_owned()]),
                    ("rawphp/softfac".to_owned(), vec!["alice".to_owned()]),
                ]
            );
            assert_eq!(gh.searches(), ["palette repo:rawphp/softfac"]);
        }

        #[tokio::test]
        async fn a_repo_whose_first_project_has_no_token_is_searched_for_the_next_one_that_has() {
            let gh = searching(vec![issue("rawphp/softfac", 4, "palette", "open")]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (tokenless, held) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |settings| {
                project(settings, tokenless, "tokenless", &github("rawphp/softfac"));
                factory(settings, tokenless, &["dave"], true);
                project(settings, held, "held", &github("rawphp/SoftFac"));
                factory(settings, held, &["alice"], true);
            })
            .await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(gh.searches(), ["palette repo:rawphp/SoftFac"]);
            assert_eq!(items_of(&answer), [(held.to_string(), 4)]);
            assert_eq!(
                skipped_of(&answer),
                [(
                    tokenless.to_string(),
                    "tokenless has no GitHub login this machine holds a token for".to_owned()
                )]
            );
        }

        #[tokio::test]
        async fn the_repo_owners_app_is_used_when_it_reaches_the_repo() {
            let app = searching(vec![]);
            let login = searching(vec![]);
            let keys = Arc::new(Keys::default().app("rawphp", &app).login("alice", &login));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            served.search(json!({ "q": "palette" })).await;
            assert_eq!(app.searches(), ["palette repo:rawphp/softfac"]);
            assert!(login.calls().is_empty());
        }

        #[tokio::test]
        async fn only_the_project_asked_for_is_searched() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (one, two) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |held| {
                project(held, one, "one", &github("rawphp/one"));
                factory(held, one, &["alice"], true);
                project(held, two, "two", &github("rawphp/two"));
                factory(held, two, &["alice"], true);
            })
            .await;
            served
                .search(json!({ "q": "palette", "project": two.to_string() }))
                .await;
            assert_eq!(gh.searches(), ["palette repo:rawphp/two"]);
        }

        #[tokio::test]
        async fn two_projects_with_one_repo_are_searched_once_and_report_the_first() {
            let gh = searching(vec![issue("rawphp/softfac", 4, "palette", "open")]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (first, second) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |held| {
                project(held, first, "softfac", &github("rawphp/softfac"));
                factory(held, first, &["alice"], true);
                project(
                    held,
                    second,
                    "softfac too",
                    "git@github.com:RawPHP/SoftFac.git",
                );
                factory(held, second, &["alice"], true);
            })
            .await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(gh.searches(), ["palette repo:rawphp/softfac"]);
            assert_eq!(items_of(&answer), [(first.to_string(), 4)]);
            assert!(skipped_of(&answer).is_empty(), "{answer}");
        }
    }

    mod number {
        use super::*;

        struct Four {
            served: Served,
            ids: [ProjectId; 4],
            ghs: [Arc<FakeGh>; 4],
        }

        async fn four() -> Four {
            let ghs = [
                reading(vec![(
                    "repos/rawphp/a/issues/12",
                    issue("rawphp/a", 12, "an issue", "open"),
                )]),
                reading(vec![(
                    "repos/rawphp/b/issues/12",
                    pull("rawphp/b", 12, "an open pull", "open", false, true),
                )]),
                reading(vec![(
                    "repos/rawphp/c/issues/12",
                    pull("rawphp/c", 12, "a merged pull", "closed", true, false),
                )]),
                reading(vec![]),
            ];
            let keys = Arc::new(
                Keys::default()
                    .login("a", &ghs[0])
                    .login("b", &ghs[1])
                    .login("c", &ghs[2])
                    .login("d", &ghs[3]),
            );
            let ids = [(); 4].map(|_| ProjectId::random());
            let served = Served::new(&keys, |held| {
                for (id, name) in ids.iter().zip(["a", "b", "c", "d"]) {
                    project(held, *id, name, &github(&format!("rawphp/{name}")));
                    factory(held, *id, &[name], true);
                }
            })
            .await;
            Four { served, ids, ghs }
        }

        #[tokio::test]
        async fn a_number_reads_each_projects_item_and_searches_nothing() {
            let four = four().await;
            let answer = four.served.search(json!({ "q": " #12 " })).await;
            for (gh, name) in four.ghs.iter().zip(["a", "b", "c", "d"]) {
                assert_eq!(
                    gh.calls(),
                    [vec![
                        "api".to_owned(),
                        format!("repos/rawphp/{name}/issues/12")
                    ]]
                );
            }
            assert!(skipped_of(&answer).is_empty(), "{answer}");
            assert_eq!(
                answer["items"],
                json!([
                    {
                        "project": four.ids[0].to_string(),
                        "number": 12,
                        "title": "an issue",
                        "url": "https://github.com/rawphp/a/issues/12",
                        "kind": "issue",
                        "state": "open",
                    },
                    {
                        "project": four.ids[1].to_string(),
                        "number": 12,
                        "title": "an open pull",
                        "url": "https://github.com/rawphp/b/pull/12",
                        "kind": "pull_request",
                        "state": "open",
                        "draft": true,
                    },
                    {
                        "project": four.ids[2].to_string(),
                        "number": 12,
                        "title": "a merged pull",
                        "url": "https://github.com/rawphp/c/pull/12",
                        "kind": "pull_request",
                        "state": "merged",
                    },
                ])
            );
        }

        #[tokio::test]
        async fn a_number_keeps_only_the_items_in_the_state_asked_for() {
            let four = four().await;
            let [a, b, c, _] = four.ids.map(|id| id.to_string());
            let cases = [
                (json!("open"), vec![(a.clone(), 12), (b.clone(), 12)]),
                (json!("merged"), vec![(c.clone(), 12)]),
                (json!("closed"), vec![]),
            ];
            for (state, kept) in cases {
                let answer = four
                    .served
                    .search(json!({ "q": "12", "state": state }))
                    .await;
                assert_eq!(items_of(&answer), kept, "{state}");
            }
        }

        #[tokio::test]
        async fn a_closed_issue_is_kept_under_closed() {
            let gh = reading(vec![(
                "repos/rawphp/softfac/issues/3",
                issue("rawphp/softfac", 3, "done", "closed"),
            )]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served.search(json!({ "q": "3", "state": "closed" })).await;
            assert_eq!(items_of(&answer), [(id.to_string(), 3)]);
            assert_eq!(answer["items"][0]["state"], "closed");
            let answer = served.search(json!({ "q": "3", "state": "open" })).await;
            assert!(items_of(&answer).is_empty());
        }

        #[tokio::test]
        async fn a_number_too_big_for_github_finds_nothing_and_calls_nothing() {
            let gh = reading(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served
                .search(json!({ "q": "99999999999999999999999" }))
                .await;
            assert!(items_of(&answer).is_empty());
            assert!(gh.calls().is_empty());
        }

        #[tokio::test]
        async fn a_read_answered_from_a_renamed_repo_is_kept_for_the_project_read() {
            let gh = reading(vec![(
                "repos/rawphp/softfac/issues/7",
                issue("rawphp/newname", 7, "palette", "open"),
            )]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served.search(json!({ "q": "7" })).await;
            assert_eq!(items_of(&answer), [(id.to_string(), 7)]);
            assert!(skipped_of(&answer).is_empty(), "{answer}");
        }

        #[tokio::test]
        async fn a_read_that_fails_other_than_404_skips_that_project_with_the_failure_hidden() {
            let gh = FakeGh::new(|_| {
                Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: format!("HTTP 500 with {TOKEN} in it"),
                })
            });
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served.search(json!({ "q": "#7" })).await;
            let skipped = skipped_of(&answer);
            assert_eq!(skipped.len(), 1, "{answer}");
            assert_eq!(skipped[0].0, id.to_string());
            assert!(skipped[0].1.contains("[hidden]"), "{answer}");
            assert!(!answer.to_string().contains(TOKEN), "{answer}");
        }
    }

    mod text {
        use super::*;

        #[tokio::test]
        async fn the_q_sent_names_the_text_each_repo_of_the_group_and_the_state() {
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let (one, two) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |held| {
                project(held, one, "one", &github("rawphp/one"));
                factory(held, one, &["alice"], true);
                project(held, two, "two", &github("rawphp/two"));
                factory(held, two, &["alice"], true);
            })
            .await;
            for state in [None, Some("open"), Some("merged"), Some("closed")] {
                let body = match state {
                    Some(state) => json!({ "q": "  fix palette ", "state": state }),
                    None => json!({ "q": "  fix palette " }),
                };
                served.search(body).await;
            }
            let wanted = |q: &str| -> Vec<String> {
                [
                    "api",
                    "-X",
                    "GET",
                    "search/issues",
                    "-f",
                    "per_page=30",
                    "-f",
                    &format!("q={q}"),
                ]
                .map(str::to_owned)
                .to_vec()
            };
            assert_eq!(
                gh.calls(),
                [
                    wanted("fix palette repo:rawphp/one repo:rawphp/two"),
                    wanted("fix palette repo:rawphp/one repo:rawphp/two is:open"),
                    wanted("fix palette repo:rawphp/one repo:rawphp/two is:merged"),
                    wanted("fix palette repo:rawphp/one repo:rawphp/two is:closed"),
                ]
            );
            assert!(gh.calls().iter().flatten().all(|a| !a.contains("sort")));
        }

        #[tokio::test]
        async fn each_label_makes_one_call_for_its_repos() {
            let alice = searching(vec![]);
            let bob = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &alice).login("bob", &bob));
            let ids = [(); 3].map(|_| ProjectId::random());
            let served = Served::new(&keys, |held| {
                for (id, (name, login)) in
                    ids.iter()
                        .zip([("a", "alice"), ("b", "bob"), ("c", "alice")])
                {
                    project(held, *id, name, &github(&format!("rawphp/{name}")));
                    factory(held, *id, &[login], true);
                }
            })
            .await;
            served.search(json!({ "q": "palette" })).await;
            assert_eq!(alice.searches(), ["palette repo:rawphp/a repo:rawphp/c"]);
            assert_eq!(bob.searches(), ["palette repo:rawphp/b"]);
        }

        #[tokio::test]
        async fn an_item_from_a_repo_outside_the_group_is_dropped() {
            let gh = searching(vec![
                issue("someone/else", 1, "palette", "open"),
                issue("RawPHP/SoftFac", 2, "palette", "open"),
            ]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served
                .search(json!({ "q": "palette repo:someone/else" }))
                .await;
            assert_eq!(items_of(&answer), [(id.to_string(), 2)]);
        }

        #[tokio::test]
        async fn a_merged_pull_request_is_dropped_under_closed() {
            let gh = searching(vec![
                pull("rawphp/softfac", 1, "merged", "closed", true, false),
                pull(
                    "rawphp/softfac",
                    2,
                    "closed unmerged",
                    "closed",
                    false,
                    false,
                ),
                issue("rawphp/softfac", 3, "closed issue", "closed"),
            ]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served
                .search(json!({ "q": "palette", "state": "closed" }))
                .await;
            assert_eq!(
                items_of(&answer),
                [(id.to_string(), 2), (id.to_string(), 3)]
            );
            assert_eq!(answer["items"][0]["state"], "closed");
            assert_eq!(answer["items"][0]["kind"], "pull_request");
        }

        #[tokio::test]
        async fn items_come_by_group_in_settings_order_then_in_githubs_order() {
            let bob = searching(vec![
                issue("rawphp/c", 5, "five", "open"),
                pull("rawphp/a", 9, "nine", "open", false, true),
                pull("rawphp/c", 1, "one", "closed", false, true),
            ]);
            let alice = searching(vec![pull("rawphp/b", 7, "seven", "closed", true, false)]);
            let keys = Arc::new(Keys::default().login("alice", &alice).login("bob", &bob));
            let ids = [(); 3].map(|_| ProjectId::random());
            let served = Served::new(&keys, |held| {
                for (id, (name, login)) in
                    ids.iter().zip([("a", "bob"), ("b", "alice"), ("c", "bob")])
                {
                    project(held, *id, name, &github(&format!("rawphp/{name}")));
                    factory(held, *id, &[login], true);
                }
            })
            .await;
            let answer = served.search(json!({ "q": "palette" })).await;
            let [a, b, c] = ids.map(|id| id.to_string());
            assert_eq!(items_of(&answer), [(c.clone(), 5), (a, 9), (c, 1), (b, 7)]);
            let items = answer["items"].as_array().unwrap();
            assert_eq!(items[0]["kind"], "issue");
            assert!(items[0].get("draft").is_none(), "{answer}");
            assert_eq!(items[1]["draft"], true);
            assert_eq!(items[2]["state"], "closed");
            assert!(items[2].get("draft").is_none(), "{answer}");
            assert_eq!(items[3]["state"], "merged");
            assert_eq!(items[3]["kind"], "pull_request");
        }

        #[tokio::test]
        async fn a_title_and_url_are_redacted() {
            let mut item = issue(
                "rawphp/softfac",
                8,
                "see https://bob:pw@example.com/x",
                "open",
            );
            item["html_url"] = json!("https://user:pw@github.com/rawphp/softfac/issues/8");
            let gh = searching(vec![item]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served.search(json!({ "q": "see" })).await;
            assert_eq!(answer["items"][0]["title"], "see https://***@example.com/x");
            assert_eq!(
                answer["items"][0]["url"],
                "https://***@github.com/rawphp/softfac/issues/8"
            );
        }
    }

    mod failure {
        use super::*;

        #[tokio::test]
        async fn a_failed_group_is_skipped_with_its_error_hidden_while_another_answers() {
            let alice = FakeGh::new(|_| {
                Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: format!("`gh api` exited with status 1: bad credentials {TOKEN}"),
                })
            });
            let bob = searching(vec![issue("rawphp/b", 2, "palette", "open")]);
            let keys = Arc::new(Keys::default().login("alice", &alice).login("bob", &bob));
            let ids = [(); 3].map(|_| ProjectId::random());
            let served = Served::new(&keys, |held| {
                for (id, (name, login)) in
                    ids.iter()
                        .zip([("a", "alice"), ("b", "bob"), ("c", "alice")])
                {
                    project(held, *id, name, &github(&format!("rawphp/{name}")));
                    factory(held, *id, &[login], true);
                }
            })
            .await;
            let (status, text) = served
                .call(&json!({ "q": "palette" }).to_string(), false)
                .await;
            assert_eq!(status, 200, "{text}");
            assert!(!text.contains(TOKEN), "{text}");
            let answer: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(items_of(&answer), [(ids[1].to_string(), 2)]);
            let skipped = skipped_of(&answer);
            assert_eq!(
                skipped.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(),
                [ids[0].to_string(), ids[2].to_string()]
            );
            for (_, reason) in &skipped {
                assert!(reason.contains("bad credentials [hidden]"), "{reason}");
            }
        }

        #[tokio::test]
        async fn every_group_failing_still_answers_200() {
            let gh = FakeGh::new(|_| {
                Err(TrackerError::Timeout {
                    command: "gh api -X GET search/issues".into(),
                    seconds: 30,
                })
            });
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert!(items_of(&answer).is_empty());
            assert_eq!(skipped_of(&answer).len(), 1);
            assert!(skipped_of(&answer)[0].1.contains("timed out"), "{answer}");
        }

        #[tokio::test]
        async fn a_label_whose_budget_is_paused_skips_its_projects_with_the_pause() {
            let gh = FakeGh::new(|_| {
                Err(TrackerError::Paused {
                    login: "alice".into(),
                    budget: Budget::Rest,
                    until: "2026-12-14T12:00:00.000Z".into(),
                })
            });
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(
                skipped_of(&answer),
                [(
                    id.to_string(),
                    "GitHub's REST limit for alice is spent until 2026-12-14T12:00:00.000Z"
                        .to_owned()
                )]
            );
        }
    }

    mod limits {
        use super::*;

        async fn two_labels(
            alice: &Arc<FakeGh>,
            bob: &Arc<FakeGh>,
        ) -> (Served, ProjectId, ProjectId) {
            let keys = Arc::new(Keys::default().login("alice", alice).login("bob", bob));
            let (a, b) = (ProjectId::random(), ProjectId::random());
            let served = Served::new(&keys, |held| {
                project(held, a, "a", &github("rawphp/a"));
                factory(held, a, &["alice"], true);
                project(held, b, "b", &github("rawphp/b"));
                factory(held, b, &["bob"], true);
            })
            .await;
            (served, a, b)
        }

        #[tokio::test]
        async fn no_call_the_route_makes_spends_graphql() {
            let gh = FakeGh::new(|args| {
                if args.iter().any(|a| a == "search/issues") {
                    Ok(found(vec![]))
                } else {
                    Err(not_found(args))
                }
            });
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| one_project(held, id)).await;
            for body in [
                json!({ "q": "palette" }),
                json!({ "q": "#3", "state": "merged" }),
                json!({ "q": "palette", "state": "closed" }),
            ] {
                served.search(body).await;
            }
            assert_eq!(gh.calls().len(), 3);
            for args in gh.calls() {
                assert_eq!(budget_of(&args), Budget::Rest, "{args:?}");
            }
        }

        #[tokio::test]
        async fn a_rate_limited_search_holds_that_labels_searches_back_for_a_minute() {
            let alice = FakeGh::new(|args| {
                if args.iter().any(|a| a == "search/issues") {
                    Err(rate_limited())
                } else {
                    Err(not_found(args))
                }
            });
            let bob = searching(vec![]);
            let (served, a, _) = two_labels(&alice, &bob).await;
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(skipped_of(&answer).len(), 1);
            assert!(skipped_of(&answer)[0].1.contains("rate limit"), "{answer}");
            served.clock.advance(Duration::from_secs(59));
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(skipped_of(&answer), [(a.to_string(), HELD.to_owned())]);
            assert_eq!(alice.searches().len(), 1);
            assert_eq!(bob.searches().len(), 2);
            served.clock.advance(Duration::from_secs(1));
            served.search(json!({ "q": "palette" })).await;
            assert_eq!(alice.searches().len(), 2);
        }

        #[tokio::test]
        async fn at_most_twenty_searches_go_for_one_label_in_any_sixty_seconds() {
            let alice = searching(vec![]);
            let bob = searching(vec![]);
            let (served, a, _) = two_labels(&alice, &bob).await;
            let only_alice = json!({ "q": "palette", "project": a.to_string() });
            for _ in 0..10 {
                served.search(only_alice.clone()).await;
            }
            served.clock.advance(Duration::from_secs(30));
            for _ in 0..10 {
                served.search(only_alice.clone()).await;
            }
            assert_eq!(alice.searches().len(), 20);
            assert!(bob.searches().is_empty());
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(skipped_of(&answer), [(a.to_string(), HELD.to_owned())]);
            assert_eq!(alice.searches().len(), 20);
            assert_eq!(bob.searches().len(), 1);
            served.clock.advance(Duration::from_secs(29));
            let answer = served.search(json!({ "q": "palette" })).await;
            assert_eq!(skipped_of(&answer), [(a.to_string(), HELD.to_owned())]);
            served.clock.advance(Duration::from_secs(1));
            let answer = served.search(json!({ "q": "palette" })).await;
            assert!(skipped_of(&answer).is_empty(), "{answer}");
            assert_eq!(alice.searches().len(), 21);
        }

        #[tokio::test]
        async fn a_number_is_not_held_back_by_the_search_limit() {
            let alice = FakeGh::new(|args| {
                if args.iter().any(|a| a == "search/issues") {
                    Err(rate_limited())
                } else {
                    Err(not_found(args))
                }
            });
            let bob = searching(vec![]);
            let (served, _, _) = two_labels(&alice, &bob).await;
            served.search(json!({ "q": "palette" })).await;
            let answer = served.search(json!({ "q": "#4" })).await;
            assert!(skipped_of(&answer).is_empty(), "{answer}");
            assert_eq!(alice.calls().len(), 2);
        }
    }

    mod carry {
        use super::*;

        #[tokio::test]
        async fn a_machine_that_does_not_act_carries_the_search_to_the_one_that_does() {
            let peer = MachineId::random();
            let paths = Arc::new(Mutex::new(Vec::new()));
            let sent = Arc::new(Mutex::new(Vec::new()));
            let typed = Arc::new(Mutex::new(Vec::new()));
            let answered = r#"{"items":[],"skipped":[]}"#;
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::with(
                &keys,
                Some(peer),
                Arc::new(Answers {
                    body: answered,
                    paths: paths.clone(),
                    sent: sent.clone(),
                    typed: typed.clone(),
                }),
                |held| one_project(held, id),
            )
            .await;
            served.link(peer).await;
            let (status, text) = served.call(&json!({ "q": "" }).to_string(), false).await;
            assert_eq!(status, 422, "{text}");
            let body = json!({ "q": " palette ", "project": id.to_string(), "state": "merged" });
            let (status, text) = served.call(&body.to_string(), false).await;
            assert_eq!(status, 200, "{text}");
            assert_eq!(text, answered);
            assert_eq!(*paths.lock().unwrap(), ["/api/issues/search"]);
            let carried: Value = serde_json::from_slice(&sent.lock().unwrap()[0]).unwrap();
            assert_eq!(carried, body);
            assert_eq!(
                *typed.lock().unwrap(),
                [Some("application/json".to_owned())]
            );
            assert!(gh.calls().is_empty());
            assert!(keys.asked().is_empty());
        }

        #[tokio::test]
        async fn a_carried_search_on_a_machine_that_no_longer_acts_is_503_and_not_carried_on() {
            let peer = MachineId::random();
            let paths = Arc::new(Mutex::new(Vec::new()));
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::with(
                &keys,
                Some(peer),
                Arc::new(Answers {
                    body: "{}",
                    paths: paths.clone(),
                    sent: Arc::new(Mutex::new(Vec::new())),
                    typed: Arc::new(Mutex::new(Vec::new())),
                }),
                |held| one_project(held, id),
            )
            .await;
            served.link(peer).await;
            let (status, text) = served
                .call(&json!({ "q": "palette" }).to_string(), true)
                .await;
            assert_eq!(status, 503, "{text}");
            let said = error_of(&text);
            assert!(said.contains("no longer acts"), "{said}");
            assert!(said.contains("nothing was searched"), "{said}");
            assert!(said.contains("send it again"), "{said}");
            assert!(paths.lock().unwrap().is_empty());
            assert!(gh.calls().is_empty());
        }

        #[tokio::test]
        async fn a_search_for_a_coordinator_older_than_issue_search_since_is_503_and_not_sent() {
            let peer = MachineId::random();
            let paths = Arc::new(Mutex::new(Vec::new()));
            let gh = searching(vec![]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::with(
                &keys,
                Some(peer),
                Arc::new(Answers {
                    body: "{}",
                    paths: paths.clone(),
                    sent: Arc::new(Mutex::new(Vec::new())),
                    typed: Arc::new(Mutex::new(Vec::new())),
                }),
                |held| one_project(held, id),
            )
            .await;
            served.link_at(peer, ISSUE_SEARCH_SINCE - 1).await;
            let (status, text) = served
                .call(&json!({ "q": "palette" }).to_string(), false)
                .await;
            assert_eq!(status, 503, "{text}");
            assert!(paths.lock().unwrap().is_empty());
            assert!(gh.calls().is_empty());
        }
    }

    mod carried_from_a_peer {
        use super::*;

        #[tokio::test]
        async fn a_search_a_peer_carries_here_passes_the_carry_check_and_gets_the_handlers_answer()
        {
            let caller = MachineId::random();
            let gh = searching(vec![issue("rawphp/softfac", 1759, "Palette", "open")]);
            let keys = Arc::new(Keys::default().login("alice", &gh));
            let id = ProjectId::random();
            let served = Served::new(&keys, |held| {
                one_project(held, id);
                held.machines.push(Machine {
                    id: caller,
                    name: "laptop".into(),
                    address: "100.64.0.3".into(),
                    key: Hex::default(),
                });
            })
            .await;
            served.peers.serve_calls(served.addr, crate::api::carries);
            let (near, far) = Conn::pair();
            tokio::spawn({
                let peers = served.peers.clone();
                async move { peers.accept(far).await }
            });
            let Conn { send, mut recv } = near;
            let open = PeerMessage::Call {
                protocol: PROTOCOL,
                machine: caller,
                call: foundry_proto::messages::Call {
                    path: "/api/issues/search".to_owned(),
                    content_type: Some("application/json".to_owned()),
                    body: Hex::of(json!({ "q": "palette" }).to_string().as_bytes()),
                },
            };
            send.send(serde_json::to_string(&open).unwrap())
                .await
                .unwrap();
            let answer = loop {
                let text = tokio::time::timeout(Duration::from_secs(20), recv.recv())
                    .await
                    .expect("the call is answered in time")
                    .expect("an answer");
                let frame: Value = serde_json::from_str(&text).unwrap();
                if frame["type"] == "answer" {
                    break frame;
                }
            };
            let hex = answer["body"].as_str().unwrap();
            let body: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
                .collect();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(answer["status"], 200, "{body}");
            assert_eq!(items_of(&body), [(id.to_string(), 1759)]);
            assert_eq!(gh.searches(), ["palette repo:rawphp/softfac"]);
        }
    }
}
