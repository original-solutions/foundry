use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv6Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::away::{AwayPost, Posted};
use foundry_proto::factory::{FactoryBody, FactoryStatus};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{AwaySettings, SharedSettings};
use foundry_proto::units::EpochMs;
use jiff::ToSpan;
use jiff::fmt::rfc2822::DateTimeParser;
use tokio::time::Instant;

use super::shape::{Digest, DigestHeld, DigestNeed, DigestRun, DigestSlot, Since, SlotEnd};
use crate::attention::Attention;
use crate::clock::Clock;
use crate::coordinator::Coordinator;
use crate::lock::lock;
use crate::raise::{self, Fleet, Item, Kind, Source};
use crate::schedule::{GAP, HOLD};
use crate::secrets::{NOTIFY_WEBHOOK, Secrets};
use crate::store::{Store, StoreError};
use crate::sync::{Peers, on_store};
use crate::usage;
use crate::wall::WallClock;

const LOOK_EVERY: Duration = Duration::from_secs(30);
const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
const POSTED_FOR: u64 = usage::KEEP.unsigned_abs() * 1_000 - DAY;
const WAITS: [u64; 4] = [MINUTE, 2 * MINUTE, 4 * MINUTE, 8 * MINUTE];
const TRIES: usize = WAITS.len() + 1;
const FAILURES: usize = 3;
const WHAT_BYTES: usize = 4096;

pub type Statuses = fn(
    &Store,
    &SharedSettings,
    &BTreeSet<MachineId>,
) -> Result<BTreeMap<ProjectId, (MachineId, FactoryStatus)>, StoreError>;

pub struct Parts {
    pub me: MachineId,
    pub attention: Arc<Attention>,
    pub store: Arc<Mutex<Store>>,
    pub peers: Peers,
    pub coordinator: Arc<Coordinator>,
    pub secrets: Arc<dyn Secrets>,
    pub wall: Arc<dyn WallClock>,
    pub clock: Arc<dyn Clock>,
    pub port: u16,
    pub within: Duration,
    pub statuses: Statuses,
    pub failing: Arc<Failing>,
}

pub struct Poster {
    parts: Parts,
    since: Option<Since>,
    unrecorded: Mutex<Option<AwayPost>>,
    hold: Mutex<Hold>,
}

#[derive(Default)]
struct Hold {
    since: Option<Instant>,
    last: Option<(Duration, Instant)>,
}

impl Hold {
    fn slept(&self, read: Duration, at: Instant) -> bool {
        self.last
            .is_some_and(|(then, when)| read.saturating_sub(then).saturating_sub(at - when) > GAP)
    }

    fn passed(&mut self, acting: bool, read: Duration, at: Instant) -> bool {
        if !acting || self.slept(read, at) {
            self.since = None;
        }
        self.last = Some((read, at));
        acting && at - *self.since.get_or_insert(at) >= HOLD
    }
}

struct Target {
    settings: Arc<SharedSettings>,
    away: AwaySettings,
    url: String,
    root: String,
}

struct Post {
    kind: String,
    id: String,
    posted: Posted,
    title: &'static str,
    what: String,
    link: String,
    at: EpochMs,
}

enum Answer {
    Delivered,
    Failed {
        words: String,
        retry_after: Option<String>,
    },
}

impl Poster {
    pub fn new(parts: Parts) -> Self {
        Self {
            parts,
            since: None,
            unrecorded: Mutex::default(),
            hold: Mutex::default(),
        }
    }

    pub fn with_digest(mut self, since: Since) -> Self {
        self.since = Some(since);
        self
    }

    pub async fn run(self) {
        let mut looks = tokio::time::interval(LOOK_EVERY);
        looks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            looks.tick().await;
            self.tick().await;
        }
    }

    async fn tick(&self) {
        let acting = self.acting().await;
        let is_acting = matches!(acting, Ok(true));
        let (read, at) = (self.parts.clock.now(), Instant::now());
        let passed = self.hold().passed(is_acting, read, at);
        let target = match acting {
            Ok(true) => self.target().await,
            Ok(false) => Ok(None),
            Err(why) => Err(plain(why)),
        };
        let target = match target {
            Ok(Some(target)) => target,
            Ok(None) => return self.parts.failing.stand(false),
            Err(why) => {
                tracing::warn!("the notify webhook stopped its look: {why}");
                return;
            }
        };
        if passed && let Err(why) = self.look(&target).await {
            tracing::warn!("the notify webhook stopped its look: {why}");
        }
        if let Err(why) = self.judge().await {
            tracing::warn!("the notify webhook's last tries cannot be read: {why}");
        }
    }

    fn hold(&self) -> std::sync::MutexGuard<'_, Hold> {
        lock(&self.hold)
    }

    async fn acting(&self) -> Result<bool, StoreError> {
        Ok(self.parts.coordinator.acting().await? == self.parts.me)
    }

    async fn look(&self, target: &Target) -> Result<(), String> {
        self.record().await?;
        let items = self.parts.attention.items().await.map_err(plain)?;
        let chosen: BTreeSet<String> = target
            .away
            .notify
            .iter()
            .filter_map(|kind| serde_json::to_value(kind).ok()?.as_str().map(str::to_owned))
            .collect();
        for item in &items {
            let kind = item.kind.to_string();
            let (Some(raised_at), Some(sentence)) = (item.raised_at, &item.sentence) else {
                continue;
            };
            let oldest = self.parts.wall.now().saturating_sub(POSTED_FOR);
            if !chosen.contains(&kind) || raised_at.0 < oldest {
                continue;
            }
            let posted = Posted::Item {
                item: item.id.clone(),
                raised_at,
            };
            let Some(made) = self.due(&kind, &item.id, &posted).await? else {
                continue;
            };
            let post = Post {
                kind,
                id: item.id.clone(),
                posted,
                title: raise::title(item.kind),
                what: sentence.clone(),
                link: link(&target.root, item),
                at: raised_at,
            };
            self.post(target, post, made).await?;
        }
        self.digest(target, items).await
    }

    async fn target(&self) -> Result<Option<Target>, String> {
        let settings = on_store(&self.parts.store, |store| store.settings_shared())
            .await
            .map_err(plain)?;
        let me = self.parts.me;
        let (Some(away), Some(machine)) = (settings.away.clone(), settings.machine(me)) else {
            return Ok(None);
        };
        let secrets = self.parts.secrets.clone();
        let held = tokio::task::spawn_blocking(move || secrets.get(NOTIFY_WEBHOOK)).await;
        let Ok(Ok(held)) = held else {
            return Err(format!("this machine's {NOTIFY_WEBHOOK} cannot be read"));
        };
        let url = held.unwrap_or_default().trim().to_owned();
        if url.is_empty() {
            return Ok(None);
        }
        let root = format!("http://{}:{}/", host(&machine.address), self.parts.port);
        Ok(Some(Target {
            settings,
            away,
            url,
            root,
        }))
    }

    async fn due(&self, kind: &str, id: &str, posted: &Posted) -> Result<Option<usize>, String> {
        let acting = self.acting().await.map_err(plain)?;
        let slept = self.hold().slept(self.parts.clock.now(), Instant::now());
        if slept || !acting {
            return Ok(None);
        }
        let named = posted.clone();
        let tries = on_store(&self.parts.store, move |store| store.away_posts_for(&named))
            .await
            .map_err(|why| format!("the tries of {kind} {id} cannot be read: {why}"))?;
        let waits = tries.iter().filter_map(|held| held.body.retry_at).max();
        let spent = tries.len() >= TRIES || tries.iter().any(|held| held.body.delivered);
        let early = waits.is_some_and(|retry_at| retry_at.0 > self.parts.wall.now());
        Ok((!spent && !early).then_some(tries.len()))
    }

    async fn post(&self, target: &Target, post: Post, made: usize) -> Result<(), String> {
        let body = serde_json::json!({
            "fleet": target.settings.machine_name(self.parts.me),
            "kind": post.kind,
            "title": post.title,
            "what": post.what,
            "link": post.link,
            "at": rfc3339(post.at),
        })
        .to_string();
        let (url, within) = (target.url.clone(), self.parts.within);
        let answer = tokio::task::spawn_blocking(move || ask(&url, &body, within))
            .await
            .unwrap_or_else(|_| Answer::unreached());
        let at = self.parts.wall.now();
        let (kind, id) = (&post.kind, &post.id);
        let (delivered, retry_at) = match answer {
            Answer::Delivered => {
                tracing::info!("the notify webhook took {kind} {id}");
                (true, None)
            }
            Answer::Failed { words, retry_after } => {
                tracing::warn!("the notify webhook did not take {kind} {id}: {words}");
                self.parts.failing.failed(words);
                let retry_at = WAITS.get(made).map(|wait| {
                    let asked = retry_after.and_then(|value| asked_until(&value, at));
                    EpochMs(at.saturating_add(*wait).max(asked.unwrap_or(0)))
                });
                (false, retry_at)
            }
        };
        *self.held() = Some(AwayPost {
            at: EpochMs(at),
            post: post.posted,
            delivered,
            retry_at,
        });
        self.record().await
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Option<AwayPost>> {
        lock(&self.unrecorded)
    }

    async fn record(&self) -> Result<(), String> {
        let Some(body) = self.held().clone() else {
            return Ok(());
        };
        let me = self.parts.me;
        on_store(&self.parts.store, move |store| {
            store.write_own_factory(me, FactoryBody::AwayPost(body))
        })
        .await
        .map_err(|why| format!("its last try cannot be recorded, so it posts no more: {why}"))?;
        *self.held() = None;
        Ok(())
    }

    async fn digest(&self, target: &Target, items: Vec<Item>) -> Result<(), String> {
        let Some(since) = self.since else {
            return Ok(());
        };
        let now = self.parts.wall.now();
        let Some(slot) = latest_slot(&target.away, now) else {
            return Ok(());
        };
        let (kind, id) = ("digest", rfc3339(slot));
        let posted = Posted::Digest { slot };
        let Some(made) = self.due(kind, &id, &posted).await? else {
            return Ok(());
        };
        let (settings, online) = (target.settings.clone(), self.parts.peers.online());
        let statuses = self.parts.statuses;
        let digest = on_store(&self.parts.store, move |store| {
            let from = store
                .last_delivered_digest()?
                .unwrap_or(EpochMs(now.saturating_sub(DAY)));
            let statuses = statuses(store, &settings, &online)?;
            since(store, &items, &statuses, from)
        })
        .await
        .map_err(|why| format!("the digest of {id} cannot be built: {why}"))?;
        let post = Post {
            kind: kind.to_owned(),
            id,
            posted,
            title: "Morning digest",
            what: cut(&entries(&digest, &target.settings, &target.root)),
            link: target.root.clone(),
            at: slot,
        };
        self.post(target, post, made).await
    }

    async fn judge(&self) -> Result<(), StoreError> {
        let me = self.parts.me;
        let last = on_store(&self.parts.store, move |store| {
            store.away_posts_by(me, FAILURES)
        })
        .await?;
        let failed = last.iter().all(|held| !held.body.delivered);
        self.parts.failing.stand(failed && last.len() == FAILURES);
        Ok(())
    }
}

fn plain(why: StoreError) -> String {
    why.to_string()
}

impl Answer {
    fn failed(words: impl Into<String>) -> Self {
        Self::Failed {
            words: words.into(),
            retry_after: None,
        }
    }

    fn unreached() -> Self {
        Self::failed("it could not be reached")
    }
}

fn ask(url: &str, body: &str, within: Duration) -> Answer {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(within))
        .http_status_as_error(false)
        .max_redirects(0)
        .build()
        .into();
    let sent = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(body.as_bytes());
    match sent {
        Ok(answer) if answer.status().is_success() => Answer::Delivered,
        Ok(answer) => Answer::Failed {
            words: format!("it answered {}", answer.status().as_u16()),
            retry_after: answer
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        },
        Err(ureq::Error::Timeout(_)) => Answer::failed("it did not answer within 10 seconds"),
        Err(_) => Answer::unreached(),
    }
}

fn asked_until(value: &str, at: u64) -> Option<u64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(at.saturating_add(seconds.saturating_mul(1_000)));
    }
    let date = DateTimeParser::new().parse_timestamp(value).ok()?;
    u64::try_from(date.as_millisecond()).ok()
}

fn latest_slot(away: &AwaySettings, now: u64) -> Option<EpochMs> {
    let tz = crate::schedule::zone(&away.zone)?;
    let time: jiff::civil::Time = away.digest_at.parse().ok()?;
    let now = crate::schedule::timestamp(now)?;
    let today = tz.to_datetime(now).date();
    let slot = (-2..=1)
        .filter_map(|days| today.checked_add(days.days()).ok())
        .filter_map(|date| {
            tz.to_ambiguous_timestamp(date.to_datetime(time))
                .compatible()
                .ok()
        })
        .filter(|slot| *slot <= now)
        .max()?;
    u64::try_from(slot.as_millisecond()).ok().map(EpochMs)
}

fn rfc3339(at: EpochMs) -> String {
    crate::schedule::timestamp(at.0)
        .unwrap_or(jiff::Timestamp::MAX)
        .to_string()
}

fn host(address: &str) -> String {
    if let Some((inside, _)) = address
        .strip_prefix('[')
        .and_then(|rest| rest.split_once(']'))
    {
        return format!("[{inside}]");
    }
    if address.parse::<Ipv6Addr>().is_ok() {
        return format!("[{address}]");
    }
    address.split(':').next().unwrap_or_default().to_owned()
}

fn link(root: &str, item: &Item) -> String {
    item.terminal.map_or_else(
        || root.to_owned(),
        |terminal| format!("{root}terminals/{terminal}"),
    )
}

#[derive(Default)]
struct Told {
    last: Option<String>,
    standing: bool,
}

#[derive(Default)]
pub struct Failing(Mutex<Told>);

impl Failing {
    fn told(&self) -> std::sync::MutexGuard<'_, Told> {
        lock(&self.0)
    }

    pub(crate) fn failed(&self, words: String) {
        self.told().last = Some(words);
    }

    pub(crate) fn stand(&self, standing: bool) {
        self.told().standing = standing;
    }
}

impl Source for Failing {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        let told = self.told();
        if !told.standing {
            return Vec::new();
        }
        let detail = told
            .last
            .clone()
            .unwrap_or_else(|| "its last three tries were not delivered".to_owned());
        let todo = format!(
            "Check the webhook address set on {} in Settings → Machines, and that the receiver \
             is up",
            fleet.name(fleet.me)
        );
        vec![fleet.item_detailed(
            Kind::WebhookFailing,
            fleet.me,
            fleet.me,
            raise::title(Kind::WebhookFailing).to_owned(),
            detail,
            todo,
        )]
    }
}

type Entry = (&'static [&'static str], String);

fn entries(digest: &Digest, settings: &SharedSettings, root: &str) -> Vec<Entry> {
    let runs = |path: &'static [&'static str], word: &'static str, runs: &[DigestRun]| {
        let lines = runs.iter().map(|run| (path, run_line(word, run, root)));
        lines.collect::<Vec<Entry>>()
    };
    let needs = digest.needs_you.iter();
    let wedged = digest.wedged_slots.iter();
    let held = digest.held.iter();
    let scheduled = digest.scheduled.iter();
    [
        needs
            .map(|need| (&["Needs you now"][..], need_line(need, root)))
            .collect(),
        runs(&["Wedged since"], "Wedged", &digest.wedged_runs),
        wedged
            .map(|wedged| (&["Wedged since"][..], slot_line(&wedged.slot)))
            .collect(),
        runs(&["Ready for review"], "Ready", &digest.ready),
        runs(&["Ready for review", "Merged"], "Merged", &digest.merged),
        runs(
            &["Ready for review", "Merged by the factory"],
            "Merged by the factory",
            &digest.merged_by_factory,
        ),
        held.map(|held| {
            (
                &["Ready for review", "Held"][..],
                held_line(held, settings, root),
            )
        })
        .collect(),
        runs(&["Ended without a merge"], "Ended", &digest.ended),
        scheduled
            .map(|slot| (&["Scheduled sessions"][..], slot_line(slot)))
            .collect(),
    ]
    .concat()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn need_line(need: &DigestNeed, root: &str) -> String {
    let item = &need.item;
    let about = item.sentence.as_ref().unwrap_or(&item.machine_name);
    let title = raise::title(item.kind);
    format!("{title}: {} {}", one_line(about), link(root, item))
}

fn run_line(word: &str, run: &DigestRun, root: &str) -> String {
    format!(
        "{word}: {}, {} {}",
        run.issue.in_repo(run.run.repo()),
        one_line(&run.project_name),
        run.pr_url
            .as_deref()
            .or(run.issue_url.as_deref())
            .unwrap_or(root)
    )
}

fn held_line(held: &DigestHeld, settings: &SharedSettings, root: &str) -> String {
    let repo = settings
        .project(held.project)
        .and_then(|project| crate::factory::github_repo(&project.repo));
    let link = repo
        .as_ref()
        .and_then(|repo| crate::factory::issue_url(repo, held.issue))
        .unwrap_or_else(|| root.to_owned());
    format!(
        "Held: {}, {} {link}",
        held.issue.in_repo(&repo.unwrap_or_default()),
        one_line(&held.project_name)
    )
}

fn slot_line(slot: &DigestSlot) -> String {
    let machine = slot.machine_name.as_deref().unwrap_or("no machine");
    let end = match slot.end {
        SlotEnd::NotStarted => "not started",
        SlotEnd::PlaceFailed => "placement failed",
        SlotEnd::Running => "still running",
        SlotEnd::Ended => "ended",
        SlotEnd::Archived => "archived",
    };
    format!("{}, {}, {end}", one_line(&slot.name), one_line(machine))
}

fn cut(entries: &[Entry]) -> String {
    let mut text = String::new();
    let mut fits = String::new();
    let mut under: &[&str] = &[];
    for (kept, (path, line)) in entries.iter().enumerate() {
        let gap = if text.is_empty() { "" } else { "\n" };
        let short = format!("{text}{gap}and {} more in Foundry", entries.len() - kept);
        if short.len() <= WHAT_BYTES {
            fits = short;
        }
        let shared = path.iter().zip(under).take_while(|(a, b)| a == b).count();
        text.push_str(gap);
        if shared == 0 {
            text.push_str(gap);
        }
        for heading in &path[shared..] {
            text.push_str(heading);
            text.push('\n');
        }
        text.push_str(line);
        under = path;
    }
    if text.len() <= WHAT_BYTES { text } else { fits }
}

#[cfg(test)]
#[allow(clippy::module_inception)]
mod webhook {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};

    use axum::Router;
    use axum::extract::Request;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use foundry_proto::away::{AwayPost, Posted};
    use foundry_proto::factory::{FactoryBody, FactoryRecord, RunId};
    use foundry_proto::ids::{ScheduleId, TerminalId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::settings::{AwayKind, AwaySettings, Machine, Project};
    use foundry_proto::units::EpochMs;
    use serde_json::{Value, json};

    use super::super::shape::{
        Digest, DigestHeld, DigestNeed, DigestRun, DigestSlot, DigestWedgedSlot, SlotEnd,
        SlotWedged,
    };
    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::status::{PassResults, build};
    use crate::raise::Kind;
    use crate::secrets::{FileSecrets, MemorySecrets, NOTIFY_WEBHOOK};
    use crate::store::factory::StoredAwayPost;
    use crate::sync::{Conn, Dialer, on_store};
    use crate::test_log::Logged;

    const SECRET: &str = "T0PSECRET-hook-path";
    const PORT: u16 = 7420;
    const SECOND: u64 = 1_000;
    const ANSWERS_WITHIN: Duration = Duration::from_secs(5);
    const NEVER_WITHIN: Duration = Duration::from_millis(30);

    fn ms(text: &str) -> u64 {
        text.parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
            .try_into()
            .unwrap()
    }

    fn noon() -> u64 {
        ms("2026-07-01T12:00:00Z")
    }

    struct FakeWall(AtomicU64);

    impl FakeWall {
        fn at(ms: u64) -> Arc<Self> {
            Arc::new(Self(AtomicU64::new(ms)))
        }

        fn set(&self, ms: u64) {
            self.0.store(ms, Ordering::SeqCst);
        }

        fn pass(&self, ms: u64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl WallClock for FakeWall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct TokioWall {
        base: u64,
        from: tokio::time::Instant,
    }

    impl TokioWall {
        fn from(base: u64) -> Arc<Self> {
            Arc::new(Self {
                base,
                from: tokio::time::Instant::now(),
            })
        }
    }

    impl WallClock for TokioWall {
        fn now(&self) -> u64 {
            self.base + u64::try_from(self.from.elapsed().as_millis()).unwrap()
        }
    }

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(
            &self,
            _machine: &Machine,
        ) -> futures::future::BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no machine is dialled")) })
        }
    }

    #[derive(Default)]
    struct Given(Mutex<Vec<Item>>);

    impl Given {
        fn set(&self, items: Vec<Item>) {
            *self.0.lock().unwrap() = items;
        }
    }

    impl Source for Given {
        fn items(&self, _fleet: &Fleet) -> Vec<Item> {
            self.0.lock().unwrap().clone()
        }
    }

    #[derive(Clone)]
    enum Reply {
        Status(u16),
        Later(u16, String),
        Elsewhere(String),
        Never,
    }

    struct Asked {
        at: tokio::time::Instant,
        method: String,
        path: String,
        content_type: String,
        body: Value,
    }

    struct Stub {
        url: String,
        next: Mutex<VecDeque<Reply>>,
        always: Mutex<Reply>,
        asked: Mutex<Vec<Asked>>,
    }

    impl Stub {
        async fn always(reply: Reply) -> Arc<Self> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stub = Arc::new(Self {
                url: format!("http://{}/{SECRET}", listener.local_addr().unwrap()),
                next: Mutex::default(),
                always: Mutex::new(reply),
                asked: Mutex::default(),
            });
            let served = stub.clone();
            let app = Router::new().fallback(move |request: Request| {
                let served = served.clone();
                async move { served.answer(request).await }
            });
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            stub
        }

        async fn ok() -> Arc<Self> {
            Self::always(Reply::Status(200)).await
        }

        async fn answer(&self, request: Request) -> axum::response::Response {
            let (head, body) = request.into_parts();
            let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
            self.asked.lock().unwrap().push(Asked {
                at: tokio::time::Instant::now(),
                method: head.method.to_string(),
                path: head.uri.to_string(),
                content_type: head.headers["content-type"].to_str().unwrap().to_owned(),
                body: serde_json::from_slice(&body).unwrap(),
            });
            let queued = self.next.lock().unwrap().pop_front();
            let reply = queued.unwrap_or_else(|| self.always.lock().unwrap().clone());
            match reply {
                Reply::Status(status) => StatusCode::from_u16(status).unwrap().into_response(),
                Reply::Later(status, after) => (
                    StatusCode::from_u16(status).unwrap(),
                    [("retry-after", after)],
                )
                    .into_response(),
                Reply::Elsewhere(url) => (StatusCode::FOUND, [("location", url)]).into_response(),
                Reply::Never => std::future::pending().await,
            }
        }

        fn then(&self, replies: impl IntoIterator<Item = Reply>) {
            self.next.lock().unwrap().extend(replies);
        }

        fn now_always(&self, reply: Reply) {
            *self.always.lock().unwrap() = reply;
        }

        fn count(&self) -> usize {
            self.asked.lock().unwrap().len()
        }

        fn bodies(&self) -> Vec<Value> {
            let asked = self.asked.lock().unwrap();
            asked.iter().map(|asked| asked.body.clone()).collect()
        }

        fn minutes(&self, from: tokio::time::Instant) -> Vec<u64> {
            let asked = self.asked.lock().unwrap();
            asked
                .iter()
                .map(|asked| (asked.at.duration_since(from).as_millis() as u64 + 500) / MINUTE)
                .collect()
        }
    }

    fn away(kinds: impl IntoIterator<Item = AwayKind>) -> AwaySettings {
        AwaySettings {
            digest_at: "07:30".to_owned(),
            zone: "Australia/Brisbane".to_owned(),
            notify: kinds.into_iter().collect(),
        }
    }

    fn no_statuses(
        _: &Store,
        _: &SharedSettings,
        _: &BTreeSet<MachineId>,
    ) -> Result<BTreeMap<ProjectId, (MachineId, FactoryStatus)>, StoreError> {
        Ok(BTreeMap::new())
    }

    struct World {
        _data: tempfile::TempDir,
        path: std::path::PathBuf,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        attention: Arc<Attention>,
        given: Arc<Given>,
        secrets: Arc<MemorySecrets>,
        poster: Poster,
    }

    impl World {
        fn new(url: &str, wall: Arc<dyn WallClock>, within: Duration) -> Self {
            Self::of(MachineId::random(), url, wall, within)
        }

        fn of(me: MachineId, url: &str, wall: Arc<dyn WallClock>, within: Duration) -> Self {
            let data = tempfile::tempdir().unwrap();
            let path = data.path().join("foundry.db");
            let store = Arc::new(Mutex::new(Store::open(path.clone()).unwrap()));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let given = Arc::new(Given::default());
            let failing = Arc::new(Failing::default());
            let attention = Arc::new(
                Attention::new(me, store.clone(), peers.clone(), coordinator.clone())
                    .with_source(given.clone())
                    .with_source(failing.clone()),
            );
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(NOTIFY_WEBHOOK, url).unwrap();
            let mut poster = Poster::new(Parts {
                me,
                attention: attention.clone(),
                store: store.clone(),
                peers: peers.clone(),
                coordinator,
                secrets: secrets.clone(),
                wall,
                clock: Arc::new(FakeClock::new()),
                port: PORT,
                within,
                statuses: no_statuses,
                failing,
            });
            poster.hold = Mutex::new(Hold {
                since: Some(Instant::now() - HOLD),
                last: None,
            });
            let world = Self {
                _data: data,
                path,
                me,
                store,
                peers,
                attention,
                given,
                secrets,
                poster,
            };
            world.settings(|held| {
                held.machines.push(Machine {
                    id: me,
                    name: "tower".to_owned(),
                    address: "100.64.0.7".to_owned(),
                    key: Default::default(),
                });
                held.away = Some(away(AwayKind::ALL));
            });
            world
        }

        fn answered(stub: &Stub, wall: Arc<dyn WallClock>) -> Self {
            Self::new(&stub.url, wall, ANSWERS_WITHIN)
        }

        fn just_started(mut self) -> Self {
            self.poster.hold = Mutex::default();
            self
        }

        fn digesting(mut self, since: Since) -> Self {
            self.poster = self.poster.with_digest(since);
            self
        }

        fn settings(&self, change: impl FnOnce(&mut SharedSettings)) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            change(&mut held);
            store.apply_settings(held).unwrap();
        }

        fn tries(&self) -> Vec<StoredAwayPost> {
            let mut tries = self
                .store
                .lock()
                .unwrap()
                .away_posts_by(self.me, 100)
                .unwrap();
            tries.reverse();
            tries
        }

        fn takes(&self, tries: &[StoredAwayPost]) {
            let mut store = self.store.lock().unwrap();
            for held in tries {
                let record = FactoryRecord {
                    owner: held.owner,
                    version: held.version,
                    body: FactoryBody::AwayPost(held.body.clone()),
                };
                store.apply_factory(&record, held.owner).unwrap();
            }
        }

        async fn failing(&self) -> Option<Item> {
            let mut items = self.attention.items().await.unwrap();
            items.retain(|item| item.kind == Kind::WebhookFailing);
            assert!(items.len() <= 1, "{items:?}");
            items.pop()
        }

        async fn yields_to(&self, peer: MachineId) {
            self.settings(|held| held.priority = vec![peer, self.me]);
            let (ours, theirs) = Conn::pair();
            let accepting = tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                let message = serde_json::to_string(&message).unwrap();
                theirs.send.send(message).await.unwrap();
            }
            while !self.peers.online().contains(&peer) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            drop(theirs);
            accepting.await.unwrap();
        }
    }

    fn item(kind: Kind, about: &str) -> Item {
        Item {
            id: format!("{kind}:{about}"),
            kind,
            project: None,
            machine: MachineId::random(),
            machine_name: "builder".to_owned(),
            what: "what the page shows".to_owned(),
            title: None,
            detail: None,
            todo: "what to do".to_owned(),
            terminal: None,
            issue_url: None,
            pr_url: None,
            retryable: false,
            card: None,
            no_account: false,
            approved_at: None,
            raised_at: None,
            sentence: None,
        }
    }

    fn raised(kind: Kind, about: &str, at: u64) -> Item {
        Item {
            raised_at: Some(EpochMs(at)),
            sentence: Some(format!("the fixed sentence of {kind}")),
            ..item(kind, about)
        }
    }

    fn post_of(item: &Item) -> Posted {
        Posted::Item {
            item: item.id.clone(),
            raised_at: item.raised_at.unwrap(),
        }
    }

    mod readers {
        use super::*;

        fn body(at: u64, post: Posted, delivered: bool) -> AwayPost {
            AwayPost {
                at: EpochMs(at),
                post,
                delivered,
                retry_at: None,
            }
        }

        fn slot(at: u64) -> Posted {
            Posted::Digest { slot: EpochMs(at) }
        }

        struct Held {
            data: tempfile::TempDir,
            store: Store,
            low: MachineId,
            high: MachineId,
        }

        impl Held {
            fn new() -> Self {
                let data = tempfile::tempdir().unwrap();
                let store = Store::open(data.path().join("foundry.db")).unwrap();
                let (one, two) = (MachineId::random(), MachineId::random());
                Self {
                    data,
                    store,
                    low: one.min(two),
                    high: one.max(two),
                }
            }

            fn put(&mut self, owner: MachineId, version: u64, body: AwayPost) -> StoredAwayPost {
                let record = FactoryRecord {
                    owner,
                    version,
                    body: FactoryBody::AwayPost(body.clone()),
                };
                self.store.apply_factory(&record, owner).unwrap();
                StoredAwayPost {
                    owner,
                    version,
                    body,
                }
            }

            fn raw(&self, owner: MachineId, version: i64, record: &str) {
                let raw = rusqlite::Connection::open(self.data.path().join("foundry.db")).unwrap();
                raw.execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('away_post', ?1, ?2, ?3, ?4)",
                    rusqlite::params![
                        format!("{owner}/{version}"),
                        owner.to_string(),
                        version,
                        record
                    ],
                )
                .unwrap();
            }
        }

        #[test]
        fn the_tries_of_a_post_come_by_owner_then_version_whatever_their_times() {
            let mut held = Held::new();
            let (low, high) = (held.low, held.high);
            let raise = Posted::Item {
                item: "run_stuck:one".to_owned(),
                raised_at: EpochMs(5),
            };
            let of_high = held.put(high, 1, body(10, raise.clone(), false));
            let ninth = held.put(low, 9, body(900, raise.clone(), false));
            let tenth = held.put(low, 10, body(20, raise.clone(), true));
            held.put(low, 11, body(30, slot(5), true));
            let another_time = Posted::Item {
                item: "run_stuck:one".to_owned(),
                raised_at: EpochMs(6),
            };
            held.put(high, 2, body(40, another_time, true));
            let another_item = Posted::Item {
                item: "run_stuck:two".to_owned(),
                raised_at: EpochMs(5),
            };
            held.put(high, 3, body(40, another_item, true));

            assert_eq!(
                held.store.away_posts_for(&raise).unwrap(),
                [ninth, tenth, of_high]
            );
        }

        #[test]
        fn a_writers_newest_tries_come_highest_version_first_whatever_their_times() {
            let mut held = Held::new();
            let (low, high) = (held.low, held.high);
            held.put(low, 8, body(5_000, slot(1), false));
            let ninth = held.put(low, 9, body(900, slot(1), false));
            let tenth = held.put(low, 10, body(20, slot(2), true));
            held.put(high, 40, body(9_000, slot(3), true));

            assert_eq!(held.store.away_posts_by(low, 2).unwrap(), [tenth, ninth]);
            assert_eq!(held.store.away_posts_by(low, 100).unwrap().len(), 3);
            assert_eq!(
                held.store.away_posts_by(MachineId::random(), 3).unwrap(),
                []
            );
        }

        #[test]
        fn the_last_delivered_digest_is_the_highest_slot_and_ignores_an_undelivered_try() {
            let mut held = Held::new();
            let (low, high) = (held.low, held.high);
            assert_eq!(held.store.last_delivered_digest().unwrap(), None);
            held.put(low, 1, body(1, slot(900), false));
            assert_eq!(held.store.last_delivered_digest().unwrap(), None);
            held.put(high, 1, body(9_000, slot(200), true));
            held.put(low, 2, body(10, slot(300), true));
            held.put(low, 3, body(9_999, slot(100), true));
            let raise = Posted::Item {
                item: "run_stuck:one".to_owned(),
                raised_at: EpochMs(8_000),
            };
            held.put(low, 4, body(1, raise, true));
            assert_eq!(
                held.store.last_delivered_digest().unwrap(),
                Some(EpochMs(300))
            );
        }

        #[test]
        fn a_row_that_names_no_post_this_build_can_read_is_an_error_and_never_skipped() {
            for record in [
                "{\"owner\":1}",
                "not json",
                "{\"body\":{\"post\":{\"slot\":null}}}",
            ] {
                let mut held = Held::new();
                let owner = held.low;
                held.put(owner, 1, body(1, slot(100), true));
                held.raw(owner, 2, record);
                let raise = Posted::Item {
                    item: "run_stuck:one".to_owned(),
                    raised_at: EpochMs(5),
                };
                assert!(held.store.away_posts_for(&slot(100)).is_err(), "{record}");
                assert!(held.store.away_posts_for(&raise).is_err(), "{record}");
                assert!(held.store.last_delivered_digest().is_err(), "{record}");
                assert!(held.store.away_posts_by(owner, 3).is_err(), "{record}");
            }
        }

        #[test]
        fn a_try_of_a_post_that_cannot_be_read_is_an_error_for_that_post() {
            let mut held = Held::new();
            let owner = held.low;
            held.put(owner, 1, body(1, slot(100), true));
            held.raw(
                owner,
                2,
                r#"{"body":{"post":{"kind":"digest","slot":200},"delivered":"yes"}}"#,
            );
            held.raw(
                owner,
                3,
                r#"{"body":{"post":{"kind":"item","item":"run_stuck:one","raised_at":5}}}"#,
            );
            let raise = Posted::Item {
                item: "run_stuck:one".to_owned(),
                raised_at: EpochMs(5),
            };
            assert!(held.store.away_posts_for(&slot(200)).is_err());
            assert!(held.store.last_delivered_digest().is_err());
            assert!(held.store.away_posts_for(&raise).is_err());
            assert_eq!(held.store.away_posts_for(&slot(100)).unwrap().len(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_dismissed_item_is_not_posted_and_a_later_raise_of_it_is() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone());
        let at = |ms: u64| raised(Kind::RunStuck, "acme__site__4__1", ms);
        world.settings(|s| {
            s.dismissed.insert(format!("{}@{}", at(noon()).id, noon()));
        });
        for (raise, posts) in [(noon(), 0), (noon() + SECOND, 1)] {
            world.given.set(vec![at(raise)]);
            for _ in 0..3 {
                world.poster.tick().await;
                wall.pass(30 * SECOND);
            }
            assert_eq!(stub.bodies().len(), posts, "{raise}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_raise_is_posted_once_and_carries_only_the_fixed_sentence() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone());
        let terminal = TerminalId::random();
        let stuck = Item {
            what: "MARKER-REASON the stuck reason".to_owned(),
            detail: Some("MARKER-REASON the stuck reason".to_owned()),
            todo: "MARKER-REASON".to_owned(),
            ..raised(
                Kind::RunStuck,
                "acme__site__4__1",
                ms("2026-07-01T11:59:07Z"),
            )
        };
        let asks = Item {
            what: "MARKER-QUESTION which colour?".to_owned(),
            detail: Some("MARKER-QUESTION which colour?".to_owned()),
            terminal: Some(terminal),
            ..raised(Kind::RunNeedsInfo, "acme__site__5__1", noon())
        };
        world.given.set(vec![stuck, asks]);

        for _ in 0..5 {
            world.poster.tick().await;
            wall.pass(30 * SECOND);
        }

        assert_eq!(
            stub.bodies(),
            [
                json!({
                    "fleet": "tower",
                    "kind": "run_stuck",
                    "title": "Run stuck",
                    "what": "the fixed sentence of run_stuck",
                    "link": "http://100.64.0.7:7420/",
                    "at": "2026-07-01T11:59:07Z",
                }),
                json!({
                    "fleet": "tower",
                    "kind": "run_needs_info",
                    "title": "Run needs info",
                    "what": "the fixed sentence of run_needs_info",
                    "link": format!("http://100.64.0.7:7420/terminals/{terminal}"),
                    "at": "2026-07-01T12:00:00Z",
                }),
            ]
        );
        let asked = stub.asked.lock().unwrap();
        assert_eq!(asked[0].method, "POST");
        assert_eq!(asked[0].path, format!("/{SECRET}"));
        assert_eq!(asked[0].content_type, "application/json");
        for asked in asked.iter() {
            assert!(!asked.body.to_string().contains("MARKER"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_delivered_try_is_recorded_with_no_later_try() {
        let stub = Stub::always(Reply::Status(204)).await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        let stuck = raised(Kind::RunStuck, "one", noon() - 5);
        world.given.set(vec![stuck.clone()]);
        world.poster.tick().await;
        let tries = world.tries();
        assert_eq!(tries.len(), 1);
        assert_eq!(tries[0].owner, world.me);
        assert_eq!(
            tries[0].body,
            AwayPost {
                at: EpochMs(noon()),
                post: post_of(&stuck),
                delivered: true,
                retry_at: None,
            }
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_link_takes_the_host_of_any_address_a_machine_may_have() {
        for (address, link) in [
            ("tower.tail.ts.net", "http://tower.tail.ts.net:7420/"),
            ("tower.tail.ts.net:9000", "http://tower.tail.ts.net:7420/"),
            ("100.64.0.7:9000", "http://100.64.0.7:7420/"),
            ("fd7a::7", "http://[fd7a::7]:7420/"),
            ("[fd7a::7]", "http://[fd7a::7]:7420/"),
            ("[fd7a::7]:9000", "http://[fd7a::7]:7420/"),
        ] {
            let stub = Stub::ok().await;
            let world = World::answered(&stub, FakeWall::at(noon()));
            world.settings(|held| held.machines[0].address = address.to_owned());
            world
                .given
                .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
            world.poster.tick().await;
            assert_eq!(stub.bodies()[0]["link"], link, "{address}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_scheduled_session_is_posted_under_the_default_kinds() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        world
            .given
            .set(vec![raised(Kind::SessionFailed, "one", noon())]);
        world.poster.tick().await;
        assert_eq!(stub.count(), 1);
        assert_eq!(stub.bodies()[0]["kind"], "session_failed");
        assert_eq!(stub.bodies()[0]["title"], "Session failed");
    }

    #[tokio::test(start_paused = true)]
    async fn an_item_no_away_kind_names_or_without_both_fields_is_not_posted() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        world.given.set(vec![
            raised(Kind::GateInfra, "one", noon() - 1),
            raised(Kind::DirectorTokenMissing, "one", noon() - 1),
            raised(Kind::PlacementWaiting, "one", noon() - 1),
            raised(Kind::GatewayUnhealthy, "one", noon() - 1),
            item(Kind::SessionWaiting, "one"),
            item(Kind::SessionStuck, "one"),
            item(Kind::SessionFailed, "one"),
            Item {
                raised_at: None,
                ..raised(Kind::SessionFailed, "two", noon() - 1)
            },
            Item {
                sentence: None,
                ..raised(Kind::SessionFailed, "three", noon() - 1)
            },
        ]);
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        assert_eq!(world.tries(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_kinds_the_fleet_chose_are_posted() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        world.settings(|held| held.away = Some(away([AwayKind::RunNeedsInfo])));
        world.given.set(vec![
            raised(Kind::RunStuck, "one", noon() - 1),
            raised(Kind::RunNeedsInfo, "one", noon() - 1),
            raised(Kind::SessionWaiting, "one", noon() - 1),
        ]);
        world.poster.tick().await;
        assert_eq!(stub.count(), 1);
        assert_eq!(stub.bodies()[0]["kind"], "run_needs_info");
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_that_is_not_acting_posts_and_writes_nothing() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon())).digesting(digest_of_from);
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        world.yields_to(MachineId::random()).await;
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        assert_eq!(world.tries(), []);
    }

    #[tokio::test]
    async fn a_machine_that_stops_acting_between_two_posts_makes_no_second_one() {
        let stub = Stub::always(Reply::Never).await;
        let world = World::new(&stub.url, FakeWall::at(noon()), Duration::from_secs(2));
        world.given.set(vec![
            raised(Kind::RunStuck, "one", noon() - 1),
            raised(Kind::RunStuck, "two", noon()),
        ]);
        let handing_over = async {
            tokio::time::timeout(Duration::from_secs(60), async {
                while stub.count() == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the receiver is asked");
            world.yields_to(MachineId::random()).await;
            world.tries().len()
        };
        let ((), before) = tokio::join!(world.poster.tick(), handing_over);
        assert_eq!(before, 0);
        assert_eq!(stub.count(), 1);
        assert_eq!(world.tries().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_posted_before_away_is_first_saved() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon())).digesting(digest_of_from);
        world.settings(|held| held.away = None);
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        assert_eq!(world.tries(), []);
        world.settings(|held| held.away = Some(away(AwayKind::ALL)));
        world.poster.tick().await;
        assert_eq!(stub.count(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_posted_with_no_secret_or_an_empty_one() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon())).digesting(digest_of_from);
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        for empty in ["", "  \n"] {
            world.secrets.set(NOTIFY_WEBHOOK, empty).unwrap();
            world.poster.tick().await;
        }
        let bare = World {
            secrets: Arc::new(MemorySecrets::default()),
            ..World::answered(&stub, FakeWall::at(noon()))
        };
        let mut poster = bare.poster;
        poster.parts.secrets = bare.secrets.clone();
        bare.given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        poster.tick().await;
        assert_eq!(stub.count(), 0);
        assert_eq!(world.tries(), []);
        world.secrets.set(NOTIFY_WEBHOOK, &stub.url).unwrap();
        world.poster.tick().await;
        assert_eq!(stub.count(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_wait_is_a_new_raise() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(noon());
        let first = World::answered(&stub, wall.clone());
        first
            .given
            .set(vec![raised(Kind::SessionWaiting, "one", noon())]);
        first.poster.tick().await;
        first.given.set(Vec::new());
        wall.pass(MINUTE);
        first.poster.tick().await;
        let again = raised(Kind::SessionWaiting, "one", noon() + 2 * MINUTE);

        let second = World::answered(&stub, wall.clone());
        second.takes(&first.tries());
        second
            .given
            .set(vec![raised(Kind::SessionWaiting, "one", noon())]);
        second.poster.tick().await;
        assert_eq!(stub.count(), 1);
        second.given.set(vec![again.clone()]);
        second.poster.tick().await;
        assert_eq!(stub.count(), 2);
        assert_eq!(stub.bodies()[1]["at"], "2026-07-01T12:02:00Z");

        wall.pass(2 * MINUTE);
        first.given.set(vec![again]);
        first.poster.tick().await;
        first.poster.tick().await;
        assert_eq!(stub.count(), 3);
        assert_eq!(stub.bodies()[2]["at"], "2026-07-01T12:02:00Z");
    }

    mod old_raises {
        use super::*;

        const NINETY_DAYS: u64 = 90 * DAY;

        #[tokio::test(start_paused = true)]
        async fn an_item_that_outlasts_the_record_of_its_delivery_is_not_posted_again() {
            let stub = Stub::ok().await;
            let wall = FakeWall::at(noon());
            let world = World::answered(&stub, wall.clone());
            let waits = raised(Kind::RunStuck, "one", noon());
            world.given.set(vec![waits.clone()]);
            world.poster.tick().await;
            wall.pass(DAY);
            let later = raised(Kind::RunStuck, "two", wall.now());
            world.given.set(vec![waits.clone(), later.clone()]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 2);
            let tries = world.tries();
            assert_eq!(tries.len(), 2);
            assert_eq!(tries[0].body.post, post_of(&waits));
            assert!(tries[0].body.delivered);
            assert_eq!(tries[1].body.post, post_of(&later));
            assert!(tries[0].version < tries[1].version);

            wall.set(noon() + NINETY_DAYS + SECOND);
            let before = EpochMs(wall.now() - NINETY_DAYS);
            let forgotten = world
                .store
                .lock()
                .unwrap()
                .forget_away_records_before(before)
                .unwrap();
            assert_eq!(forgotten, 1);
            assert_eq!(world.tries(), tries[1..]);

            world.given.set(vec![waits]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 2);
            assert_eq!(world.tries(), tries[1..]);
        }

        #[tokio::test(start_paused = true)]
        async fn an_item_raised_89_days_ago_is_posted_and_one_a_millisecond_older_is_not() {
            let stub = Stub::ok().await;
            let world = World::answered(&stub, FakeWall::at(noon()));
            let oldest = raised(Kind::RunStuck, "two", noon() - 89 * DAY);
            world.given.set(vec![
                raised(Kind::RunStuck, "one", noon() - 89 * DAY - 1),
                oldest.clone(),
            ]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);
            let tries = world.tries();
            assert_eq!(tries.len(), 1);
            assert_eq!(tries[0].body.post, post_of(&oldest));
        }

        #[tokio::test(start_paused = true)]
        async fn a_clock_near_zero_still_posts() {
            let stub = Stub::ok().await;
            let world = World::answered(&stub, FakeWall::at(5));
            world.given.set(vec![raised(Kind::RunStuck, "one", 0)]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);
        }

        #[tokio::test(start_paused = true)]
        async fn an_item_too_old_to_post_is_still_listed_in_the_digest() {
            let stub = Stub::ok().await;
            let world = World::answered(&stub, FakeWall::at(noon())).digesting(full_digest);
            let waits = raised(Kind::RunStuck, "one", noon() - NINETY_DAYS);
            world.given.set(vec![waits.clone()]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);
            let what = &digests(&stub)[0].1;
            assert!(what.contains(&waits.sentence.unwrap()), "{what}");
        }
    }

    async fn tried_at(stub: Arc<Stub>, within: Duration) -> (Vec<u64>, World) {
        let from = tokio::time::Instant::now();
        let mut world = World::new(&stub.url, TokioWall::from(noon()), within);
        world.given.set(vec![raised(Kind::RunStuck, "one", noon())]);
        let spare = World::new(&stub.url, TokioWall::from(noon()), within).poster;
        let running = tokio::spawn(std::mem::replace(&mut world.poster, spare).run());
        tokio::time::sleep(Duration::from_secs(45 * 60)).await;
        assert!(!running.is_finished());
        running.abort();
        (stub.minutes(from), world)
    }

    #[tokio::test(start_paused = true)]
    async fn a_receiver_that_always_fails_is_asked_five_times_and_never_again() {
        let stub = Stub::always(Reply::Status(500)).await;
        let (minutes, world) = tried_at(stub, ANSWERS_WITHIN).await;
        assert_eq!(minutes, [0, 1, 3, 7, 15]);
        let tries = world.tries();
        assert!(tries.iter().all(|held| !held.body.delivered));
        let waits: Vec<Option<u64>> = tries
            .iter()
            .map(|held| held.body.retry_at.map(|retry| retry.0 - held.body.at.0))
            .collect();
        assert_eq!(
            waits,
            [
                Some(MINUTE),
                Some(2 * MINUTE),
                Some(4 * MINUTE),
                Some(8 * MINUTE),
                None
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_receiver_that_never_answers_is_asked_five_times_and_never_again() {
        let stub = Stub::always(Reply::Never).await;
        let (minutes, world) = tried_at(stub, NEVER_WITHIN).await;
        assert_eq!(minutes, [0, 1, 3, 7, 15]);
        assert_eq!(world.tries().len(), 5);
        let item = world.failing().await.unwrap();
        assert_eq!(
            item.detail.as_deref(),
            Some("it did not answer within 10 seconds")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_redirect_is_a_failure_and_is_not_followed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let elsewhere = format!("http://{}/", listener.local_addr().unwrap());
        let followed = Arc::new(Mutex::new(0));
        let counted = followed.clone();
        let app = Router::new().fallback(move || {
            *counted.lock().unwrap() += 1;
            std::future::ready(StatusCode::OK)
        });
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let stub = Stub::always(Reply::Elsewhere(elsewhere)).await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        world.poster.tick().await;
        assert_eq!(stub.count(), 1);
        assert_eq!(*followed.lock().unwrap(), 0);
        assert!(!world.tries()[0].body.delivered);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_coordinator_makes_only_the_tries_that_are_left() {
        let stub = Stub::always(Reply::Status(500)).await;
        let wall = FakeWall::at(noon());
        let (one, two) = (MachineId::random(), MachineId::random());
        let of =
            |me| World::of(me, &stub.url, wall.clone(), ANSWERS_WITHIN).digesting(digest_of_from);
        let first = of(one.max(two));
        let stuck = raised(Kind::RunStuck, "one", noon());
        first.given.set(vec![stuck.clone()]);
        for wait in [1, 2] {
            first.poster.tick().await;
            wall.pass(wait * MINUTE);
        }
        first.poster.tick().await;
        assert_eq!(stub.count(), 6);

        let second = of(one.min(two));
        second.takes(&first.tries());
        second.given.set(vec![stuck.clone()]);
        second.poster.tick().await;
        wall.pass(4 * MINUTE - 1);
        second.poster.tick().await;
        assert_eq!(stub.count(), 6);
        wall.pass(1);
        second.poster.tick().await;
        assert_eq!(stub.count(), 8);
        for held in second.tries() {
            assert_eq!(held.body.retry_at, Some(EpochMs(wall.now() + 8 * MINUTE)));
        }
        wall.pass(8 * MINUTE - 1);
        second.poster.tick().await;
        assert_eq!(stub.count(), 8);
        wall.pass(1);
        second.poster.tick().await;
        assert_eq!(stub.count(), 10);

        let third = World::answered(&stub, wall.clone()).digesting(digest_of_from);
        third.takes(&first.tries());
        third.takes(&second.tries());
        third.given.set(vec![stuck]);
        for _ in 0..4 {
            wall.pass(20 * MINUTE);
            second.poster.tick().await;
            third.poster.tick().await;
        }
        assert_eq!(stub.count(), 10);
        assert_eq!(third.tries(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_coordinator_posts_again_neither_the_items_nor_the_digest() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(noon());
        let first = World::answered(&stub, wall.clone()).digesting(digest_of_from);
        let items = vec![
            raised(Kind::RunStuck, "one", noon()),
            raised(Kind::SessionStuck, "two", noon()),
        ];
        first.given.set(items.clone());
        first.poster.tick().await;
        assert_eq!(stub.count(), 3);
        let second = World::answered(&stub, wall.clone()).digesting(digest_of_from);
        second.takes(&first.tries());
        second.given.set(items);
        for _ in 0..3 {
            wall.pass(MINUTE);
            second.poster.tick().await;
        }
        assert_eq!(stub.count(), 3);
        assert_eq!(second.tries(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn a_longer_retry_after_is_honoured_and_a_shorter_one_is_not() {
        let date = "Wed, 01 Jul 2026 12:05:00 GMT";
        for (after, waits) in [
            ("300", 5 * MINUTE),
            (date, 5 * MINUTE),
            ("5", MINUTE),
            ("Wed, 01 Jul 2026 11:00:00 GMT", MINUTE),
            ("soon", MINUTE),
            ("-300", MINUTE),
        ] {
            let stub = Stub::ok().await;
            stub.then([Reply::Later(429, after.to_owned())]);
            let wall = FakeWall::at(noon());
            let first = World::answered(&stub, wall.clone());
            let stuck = raised(Kind::RunStuck, "one", noon());
            first.given.set(vec![stuck.clone()]);
            first.poster.tick().await;
            assert_eq!(
                first.tries()[0].body.retry_at,
                Some(EpochMs(noon() + waits)),
                "{after}"
            );
            let second = World::answered(&stub, wall.clone());
            second.takes(&first.tries());
            second.given.set(vec![stuck]);
            wall.pass(waits - 1);
            first.poster.tick().await;
            second.poster.tick().await;
            assert_eq!(stub.count(), 1, "{after}");
            wall.pass(1);
            second.poster.tick().await;
            assert_eq!(stub.count(), 2, "{after}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_retry_after_on_the_fifth_failure_or_a_delivery_leaves_no_later_try() {
        let stub = Stub::always(Reply::Later(503, "60".to_owned())).await;
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone());
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        for _ in 0..8 {
            world.poster.tick().await;
            wall.pass(10 * MINUTE);
        }
        assert_eq!(stub.count(), 5);
        assert_eq!(world.tries()[4].body.retry_at, None);
        stub.now_always(Reply::Later(200, "3600".to_owned()));
        world
            .given
            .set(vec![raised(Kind::RunStuck, "two", noon() - 1)]);
        world.poster.tick().await;
        let last = world.tries().pop().unwrap().body;
        assert!(last.delivered);
        assert_eq!(last.retry_at, None);
    }

    #[tokio::test(start_paused = true)]
    async fn three_failures_raise_an_item_that_the_next_delivery_clears() {
        let stub = Stub::always(Reply::Status(500)).await;
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone());
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        for _ in 0..2 {
            world.poster.tick().await;
            assert_eq!(world.failing().await, None);
            wall.pass(10 * MINUTE);
        }
        world.poster.tick().await;
        let item = world.failing().await.unwrap();
        assert_eq!(item.id, format!("webhook_failing:{}", world.me));
        assert_eq!(item.machine, world.me);
        assert_eq!(item.title.as_deref(), Some("Webhook not delivering"));
        assert_eq!(item.detail.as_deref(), Some("it answered 500"));
        assert_eq!(
            item.todo,
            "Check the webhook address set on tower in Settings → Machines, and that the \
             receiver is up"
        );
        assert_eq!((item.raised_at, item.sentence), (None, None));

        wall.pass(10 * MINUTE);
        stub.then([Reply::Status(503)]);
        world.poster.tick().await;
        assert_eq!(
            world.failing().await.unwrap().detail.as_deref(),
            Some("it answered 503")
        );
        wall.pass(10 * MINUTE);
        stub.now_always(Reply::Status(200));
        world.poster.tick().await;
        assert_eq!(world.failing().await, None);

        stub.now_always(Reply::Status(500));
        world.given.set(vec![raised(Kind::RunStuck, "two", noon())]);
        for _ in 0..2 {
            world.poster.tick().await;
            assert_eq!(world.failing().await, None);
            wall.pass(10 * MINUTE);
        }
        world.poster.tick().await;
        assert!(world.failing().await.is_some());
    }

    async fn failed_three_times() -> World {
        let stub = Stub::always(Reply::Status(500)).await;
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone());
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        for _ in 0..3 {
            world.poster.tick().await;
            wall.pass(10 * MINUTE);
        }
        assert!(world.failing().await.is_some());
        world
    }

    #[tokio::test(start_paused = true)]
    async fn the_item_clears_when_the_webhook_is_removed() {
        let world = failed_three_times().await;
        world.secrets.set(NOTIFY_WEBHOOK, "").unwrap();
        world.poster.tick().await;
        assert_eq!(world.failing().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_item_clears_when_notifications_are_turned_off() {
        let world = failed_three_times().await;
        world.settings(|held| held.away = None);
        world.poster.tick().await;
        assert_eq!(world.failing().await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_item_stands_while_the_webhook_cannot_be_read() {
        let mut world = failed_three_times().await;
        world.poster.parts.secrets = Arc::new(FileSecrets::new(world.path.parent().unwrap()));
        world.poster.tick().await;
        assert!(world.failing().await.is_some());
    }

    mod hold {
        use super::*;

        struct SleepsAfterItsFirstReading(AtomicU64);

        impl Clock for SleepsAfterItsFirstReading {
            fn now(&self) -> Duration {
                match self.0.fetch_add(1, Ordering::SeqCst) {
                    0 => Duration::ZERO,
                    _ => GAP + Duration::from_millis(1),
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_has_just_started_posts_nothing_until_the_hold_has_passed() {
            let stub = Stub::ok().await;
            let world = World::answered(&stub, FakeWall::at(noon()))
                .digesting(digest_of_from)
                .just_started();
            world.given.set(vec![raised(Kind::RunStuck, "one", noon())]);
            world.poster.tick().await;
            tokio::time::sleep(HOLD - Duration::from_millis(1)).await;
            world.poster.tick().await;
            assert_eq!(stub.count(), 0);
            tokio::time::sleep(Duration::from_millis(1)).await;
            world.poster.tick().await;
            assert_eq!(stub.count(), 2);
        }

        #[tokio::test(start_paused = true)]
        async fn a_peers_delivered_try_that_arrives_in_the_hold_is_not_posted_again() {
            let stub = Stub::ok().await;
            let wall = FakeWall::at(noon());
            let peer = World::answered(&stub, wall.clone());
            let one = raised(Kind::RunStuck, "one", noon());
            peer.given.set(vec![one.clone()]);
            peer.poster.tick().await;
            assert_eq!(stub.count(), 1);

            let world = World::answered(&stub, wall).just_started();
            let two = raised(Kind::RunStuck, "two", noon());
            world.given.set(vec![one, two.clone()]);
            world.poster.tick().await;
            world.takes(&peer.tries());
            tokio::time::sleep(HOLD).await;
            world.poster.tick().await;
            assert_eq!(stub.count(), 2);
            assert_eq!(world.tries()[0].body.post, post_of(&two));
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_slept_starts_its_hold_again() {
            let stub = Stub::ok().await;
            let mut world = World::answered(&stub, FakeWall::at(noon()));
            let clock = Arc::new(FakeClock::new());
            world.poster.parts.clock = clock.clone();
            world.poster.tick().await;
            clock.advance(GAP);
            world
                .given
                .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);

            clock.advance(GAP + Duration::from_millis(1));
            world.given.set(vec![raised(Kind::RunStuck, "two", noon())]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);
            tokio::time::sleep(HOLD).await;
            world.poster.tick().await;
            assert_eq!(stub.count(), 2);
        }

        #[tokio::test(start_paused = true)]
        async fn a_look_that_took_long_is_not_taken_for_sleep() {
            let stub = Stub::ok().await;
            let mut world = World::answered(&stub, FakeWall::at(noon()));
            let clock = Arc::new(FakeClock::new());
            world.poster.parts.clock = clock.clone();
            world.poster.tick().await;
            clock.advance(3 * GAP);
            tokio::time::sleep(3 * GAP).await;
            world
                .given
                .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);
        }

        #[tokio::test(start_paused = true)]
        async fn a_machine_that_slept_during_its_look_posts_nothing_in_it() {
            let stub = Stub::ok().await;
            let mut world = World::answered(&stub, FakeWall::at(noon()));
            world.poster.parts.clock = Arc::new(SleepsAfterItsFirstReading(AtomicU64::new(0)));
            world
                .given
                .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
            world.poster.tick().await;
            assert_eq!(stub.count(), 0);
            world.poster.tick().await;
            assert_eq!(stub.count(), 0);
            tokio::time::sleep(HOLD).await;
            world.poster.tick().await;
            assert_eq!(stub.count(), 1);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_item_stands_after_a_restart_and_clears_when_another_machine_acts() {
        let stub = Stub::always(Reply::Status(500)).await;
        let wall = FakeWall::at(noon());
        let mut world = World::answered(&stub, wall.clone());
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        for _ in 0..3 {
            world.poster.tick().await;
            wall.pass(10 * MINUTE);
        }
        let failing = Arc::new(Failing::default());
        world.attention = Arc::new(
            Attention::new(
                world.me,
                world.store.clone(),
                world.peers.clone(),
                world.poster.parts.coordinator.clone(),
            )
            .with_source(failing.clone()),
        );
        world.poster.parts.attention = world.attention.clone();
        world.poster.parts.failing = failing;
        assert_eq!(world.failing().await, None);
        world.poster.tick().await;
        assert_eq!(
            world.failing().await.unwrap().detail.as_deref(),
            Some("its last three tries were not delivered")
        );
        world.yields_to(MachineId::random()).await;
        world.poster.tick().await;
        assert_eq!(world.failing().await, None);
        assert_eq!(world.tries().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn the_webhook_url_reaches_no_log_line_record_or_item() {
        let logged = Logged::everywhere();
        let refused = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/{SECRET}", listener.local_addr().unwrap())
        };
        let never = Stub::always(Reply::Never).await;
        let wrong = Stub::always(Reply::Status(500)).await;
        let no_host = format!("http://{SECRET}.invalid/{SECRET}");
        for (url, words) in [
            (refused.as_str(), "it could not be reached"),
            (no_host.as_str(), "it could not be reached"),
            (&format!("not a url {SECRET}"), "it could not be reached"),
            (&never.url, "it did not answer within 10 seconds"),
            (&wrong.url, "it answered 500"),
        ] {
            let within = if url == never.url {
                NEVER_WITHIN
            } else {
                ANSWERS_WITHIN
            };
            let wall = FakeWall::at(noon());
            let world = World::new(url, wall.clone(), within);
            world
                .given
                .set(vec![raised(Kind::RunStuck, "logged", noon() - 1)]);
            for _ in 0..3 {
                world.poster.tick().await;
                wall.pass(10 * MINUTE);
            }
            let item = world.failing().await.unwrap();
            assert_eq!(item.detail.as_deref(), Some(words), "{url}");
            assert!(!format!("{item:?}").contains(SECRET));
            assert!(!format!("{:?}", world.tries()).contains(SECRET));
        }
        let ours: Vec<String> = logged
            .warnings()
            .into_iter()
            .filter(|line| line.contains("run_stuck:logged"))
            .collect();
        assert_eq!(ours.len(), 15, "{ours:?}");
        assert!(!logged.text().contains(SECRET), "{}", logged.text());
    }

    #[tokio::test(start_paused = true)]
    async fn a_post_whose_tries_cannot_be_read_is_not_made_and_the_log_says_so() {
        let logged = Logged::default();
        let _capturing = logged.capture();
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        rusqlite::Connection::open(&world.path)
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('away_post', ?1, ?2, 2, '{}')",
                rusqlite::params![format!("{}/2", world.me), world.me.to_string()],
            )
            .unwrap();
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        let warned = logged.warnings();
        assert!(
            warned.iter().any(|line| line.contains("run_stuck:one")),
            "{warned:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_try_that_cannot_be_recorded_is_kept_and_no_other_post_goes_before_it_is() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone());
        let one = raised(Kind::RunStuck, "one", noon() - 1);
        world
            .given
            .set(vec![one.clone(), raised(Kind::RunStuck, "two", noon() - 1)]);
        world.store.lock().unwrap().refuse_writes(true);
        for _ in 0..3 {
            world.poster.tick().await;
            wall.pass(MINUTE);
        }
        assert_eq!(stub.count(), 1);
        world.store.lock().unwrap().refuse_writes(false);
        world.poster.tick().await;
        world.poster.tick().await;
        assert_eq!(stub.count(), 2);
        let tries = world.tries();
        assert_eq!(tries.len(), 2);
        assert_eq!(tries[0].body.post, post_of(&one));
        assert_eq!(tries[0].body.at, EpochMs(noon()));
    }

    fn empty(from: EpochMs) -> Digest {
        Digest {
            from,
            needs_you: Vec::new(),
            wedged_runs: Vec::new(),
            wedged_slots: Vec::new(),
            ready: Vec::new(),
            merged: Vec::new(),
            merged_by_factory: Vec::new(),
            held: Vec::new(),
            ended: Vec::new(),
            scheduled: Vec::new(),
        }
    }

    fn slot_named(name: &str) -> DigestSlot {
        DigestSlot {
            schedule: ScheduleId::random(),
            name: name.to_owned(),
            project: None,
            project_name: None,
            slot: EpochMs(1),
            machine: None,
            machine_name: Some("builder".to_owned()),
            session: None,
            terminal: None,
            end: SlotEnd::Ended,
            last_state: None,
            waiting_for: Some("MARKER question".to_owned()),
            code: None,
            place_failed: Some("MARKER placement".to_owned()),
            limit: None,
            fired_at: None,
            started_at: None,
            ended_at: None,
        }
    }

    fn digest_of_from(
        _: &Store,
        _: &[Item],
        _: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
        from: EpochMs,
    ) -> Result<Digest, StoreError> {
        Ok(Digest {
            scheduled: vec![slot_named(&format!("from {}", from.0))],
            ..empty(from)
        })
    }

    fn digests(stub: &Stub) -> Vec<(String, String)> {
        stub.bodies()
            .iter()
            .filter(|body| body["kind"] == "digest")
            .map(|body| {
                let text = |key: &str| body[key].as_str().unwrap().to_owned();
                (text("at"), text("what"))
            })
            .collect()
    }

    fn since_text(from: &str) -> String {
        format!("Scheduled sessions\nfrom {}, builder, ended", ms(from))
    }

    #[tokio::test(start_paused = true)]
    async fn a_poster_without_the_digest_posts_none_and_records_none() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon()));
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        assert_eq!(world.tries(), []);
    }

    #[tokio::test(start_paused = true)]
    async fn the_latest_slot_is_posted_once_and_a_missed_one_only_when_it_is_the_latest() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(ms("2026-07-01T21:29:59Z"));
        let world = World::answered(&stub, wall.clone()).digesting(digest_of_from);
        world.poster.tick().await;
        assert_eq!(
            digests(&stub),
            [(
                "2026-06-30T21:30:00Z".to_owned(),
                since_text("2026-06-30T21:29:59Z")
            )]
        );
        assert_eq!(
            world.tries()[0].body.post,
            Posted::Digest {
                slot: EpochMs(ms("2026-06-30T21:30:00Z"))
            }
        );
        world.poster.tick().await;
        assert_eq!(stub.count(), 1);
        wall.set(ms("2026-07-05T03:00:00Z"));
        world.poster.tick().await;
        world.poster.tick().await;
        assert_eq!(
            digests(&stub)[1..],
            [(
                "2026-07-04T21:30:00Z".to_owned(),
                since_text("2026-06-30T21:30:00Z")
            )]
        );
        let body = &stub.bodies()[1];
        assert_eq!(body["title"], "Morning digest");
        assert_eq!(body["link"], "http://100.64.0.7:7420/");
        assert_eq!(body["fleet"], "tower");
    }

    #[tokio::test(start_paused = true)]
    async fn a_slot_that_passed_while_no_machine_acted_is_posted_when_one_does() {
        let stub = Stub::ok().await;
        let wall = FakeWall::at(ms("2026-07-01T21:31:00Z"));
        let world = World::answered(&stub, wall.clone()).digesting(digest_of_from);
        world.yields_to(MachineId::random()).await;
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        tokio::time::sleep(crate::sync::OFFLINE_AFTER + Duration::from_secs(1)).await;
        wall.set(ms("2026-07-03T22:00:00Z"));
        world.poster.tick().await;
        assert_eq!(stub.count(), 0);
        tokio::time::sleep(HOLD).await;
        world.poster.tick().await;
        world.poster.tick().await;
        assert_eq!(digests(&stub).len(), 1);
        assert_eq!(digests(&stub)[0].0, "2026-07-03T21:30:00Z");
    }

    fn held_project() -> ProjectId {
        serde_json::from_value(json!(HELD_PROJECT)).unwrap()
    }

    fn status_of_a_fleet_of_two(
        _: &Store,
        settings: &SharedSettings,
        online: &BTreeSet<MachineId>,
    ) -> Result<BTreeMap<ProjectId, (MachineId, FactoryStatus)>, StoreError> {
        let fleet: BTreeSet<MachineId> = settings.priority.iter().copied().collect();
        if fleet.len() != 2 || *online != fleet {
            return Ok(BTreeMap::new());
        }
        let status = build(PassResults {
            generation: 7,
            pass: 41,
            ..PassResults::new(held_project())
        });
        Ok(BTreeMap::from([(
            held_project(),
            (settings.priority[1], status),
        )]))
    }

    fn digest_of_statuses(
        _: &Store,
        _: &[Item],
        statuses: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
        from: EpochMs,
    ) -> Result<Digest, StoreError> {
        let named = |(project, (machine, status)): (&ProjectId, &(MachineId, FactoryStatus))| {
            slot_named(&format!("{project} on {machine} at pass {}", status.pass))
        };
        Ok(Digest {
            scheduled: statuses.iter().map(named).collect(),
            ..empty(from)
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_is_built_from_the_statuses_the_settings_and_the_online_machines_give() {
        let stub = Stub::ok().await;
        let mut world = World::answered(&stub, FakeWall::at(noon())).digesting(digest_of_statuses);
        world.poster.parts.statuses = status_of_a_fleet_of_two;
        let peer = MachineId::random();
        world.yields_to(peer).await;
        world.settings(|held| held.priority = vec![world.me, peer]);
        world.poster.tick().await;
        let sent = digests(&stub);
        assert_eq!(sent.len(), 1);
        let named = format!("{HELD_PROJECT} on {peer} at pass 41");
        assert!(sent[0].1.contains(&named), "{}", sent[0].1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_first_digest_that_is_not_delivered_is_tried_again_from_a_day_before_that_try() {
        let stub = Stub::ok().await;
        stub.then([Reply::Status(500)]);
        let wall = FakeWall::at(noon());
        let world = World::answered(&stub, wall.clone()).digesting(digest_of_from);
        world.poster.tick().await;
        world.poster.tick().await;
        assert_eq!(stub.count(), 1);
        wall.pass(MINUTE);
        world.poster.tick().await;
        world.poster.tick().await;
        assert_eq!(stub.count(), 2);
        assert_eq!(digests(&stub)[1].1, since_text("2026-06-30T12:01:00Z"));
    }

    #[tokio::test(start_paused = true)]
    async fn the_digest_is_posted_once_across_a_clock_change() {
        let cases = [
            (
                "America/New_York",
                "02:30",
                "2026-03-07T07:30:00Z",
                "2026-03-09T12:00:00Z",
                [
                    "2026-03-07T07:30:00Z",
                    "2026-03-08T07:30:00Z",
                    "2026-03-09T06:30:00Z",
                ],
            ),
            (
                "America/New_York",
                "01:30",
                "2026-10-31T05:30:00Z",
                "2026-11-02T12:00:00Z",
                [
                    "2026-10-31T05:30:00Z",
                    "2026-11-01T05:30:00Z",
                    "2026-11-02T06:30:00Z",
                ],
            ),
            (
                "America/Havana",
                "00:30",
                "2025-11-01T04:30:00Z",
                "2025-11-03T12:00:00Z",
                [
                    "2025-11-01T04:30:00Z",
                    "2025-11-02T04:30:00Z",
                    "2025-11-03T05:30:00Z",
                ],
            ),
        ];
        for (zone, digest_at, from, to, expected) in cases {
            let stub = Stub::ok().await;
            let wall = FakeWall::at(ms(from));
            let world = World::answered(&stub, wall.clone()).digesting(digest_of_from);
            world.settings(|held| {
                held.away = Some(AwaySettings {
                    digest_at: digest_at.to_owned(),
                    zone: zone.to_owned(),
                    notify: BTreeSet::new(),
                });
            });
            while wall.now() < ms(to) {
                world.poster.tick().await;
                wall.pass(30 * MINUTE);
            }
            let slots: Vec<String> = digests(&stub).into_iter().map(|(at, _)| at).collect();
            assert_eq!(slots, expected, "{zone} {digest_at}");
        }
    }

    fn run_of(repo: &str, issue: u64, pr: Option<u64>) -> DigestRun {
        DigestRun {
            project: ProjectId::random(),
            project_name: "Site\nwork".to_owned(),
            run: RunId::new(repo, issue, 1).unwrap(),
            issue: issue.into(),
            title: Some("MARKER title".to_owned()),
            issue_url: Some(format!("https://github.com/{repo}/issues/{issue}")),
            pr_url: pr.map(|pr| format!("https://github.com/{repo}/pull/{pr}")),
            code: None,
            reason: Some("MARKER stuck reason".to_owned()),
            squash: None,
        }
    }

    const HELD_PROJECT: &str = "018f2f5e-0000-7000-8000-00000000abcd";

    fn full_digest(
        _: &Store,
        items: &[Item],
        _: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
        from: EpochMs,
    ) -> Result<Digest, StoreError> {
        Ok(Digest {
            needs_you: items
                .iter()
                .map(|item| DigestNeed {
                    item: item.clone(),
                    waiting_for: Some("MARKER tool".to_owned()),
                })
                .collect(),
            wedged_runs: vec![run_of("acme/site", 1, None)],
            wedged_slots: vec![DigestWedgedSlot {
                slot: DigestSlot {
                    end: SlotEnd::Running,
                    ..slot_named("nightly")
                },
                why: SlotWedged::Stuck,
            }],
            ready: vec![run_of("acme/site", 2, Some(20))],
            merged: vec![run_of("acme/site", 3, Some(30))],
            merged_by_factory: vec![run_of("acme/site", 4, Some(40))],
            held: vec![DigestHeld {
                project: serde_json::from_value(json!(HELD_PROJECT)).unwrap(),
                project_name: "Site".to_owned(),
                issue: 5.into(),
                title: "MARKER title".to_owned(),
                reason: "MARKER held reason".to_owned(),
            }],
            ended: vec![run_of("acme/site", 6, Some(60))],
            scheduled: vec![
                DigestSlot {
                    end: SlotEnd::NotStarted,
                    machine_name: None,
                    ..slot_named("weekly")
                },
                DigestSlot {
                    end: SlotEnd::PlaceFailed,
                    ..slot_named("daily")
                },
                DigestSlot {
                    end: SlotEnd::Archived,
                    ..slot_named("hourly")
                },
            ],
            ..empty(from)
        })
    }

    #[tokio::test(start_paused = true)]
    async fn the_digest_reads_as_its_sections_in_order_with_a_line_for_each_entry() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon())).digesting(full_digest);
        world.settings(|held| {
            held.away = Some(away([]));
            held.projects.push(Project {
                id: serde_json::from_value(json!(HELD_PROJECT)).unwrap(),
                name: "Site".to_owned(),
                repo: "https://github.com/acme/site".to_owned(),
                login: None,
            });
        });
        let terminal = TerminalId::random();
        world.given.set(vec![
            item(Kind::DiskLow, "one"),
            Item {
                terminal: Some(terminal),
                ..raised(Kind::SessionWaiting, "one", 1)
            },
        ]);
        world.poster.tick().await;
        let root = "http://100.64.0.7:7420/";
        let github = "https://github.com/acme/site";
        assert_eq!(
            digests(&stub)[0].1,
            [
                "Needs you now".to_owned(),
                format!(
                    "Session waiting for you: the fixed sentence of session_waiting \
                     {root}terminals/{terminal}"
                ),
                format!("Disk low: builder {root}"),
                String::new(),
                "Wedged since".to_owned(),
                format!("Wedged: acme/site#1, Site work {github}/issues/1"),
                "nightly, builder, still running".to_owned(),
                String::new(),
                "Ready for review".to_owned(),
                format!("Ready: acme/site#2, Site work {github}/pull/20"),
                "Merged".to_owned(),
                format!("Merged: acme/site#3, Site work {github}/pull/30"),
                "Merged by the factory".to_owned(),
                format!("Merged by the factory: acme/site#4, Site work {github}/pull/40"),
                "Held".to_owned(),
                format!("Held: acme/site#5, Site {github}/issues/5"),
                String::new(),
                "Ended without a merge".to_owned(),
                format!("Ended: acme/site#6, Site work {github}/pull/60"),
                String::new(),
                "Scheduled sessions".to_owned(),
                "weekly, no machine, not started".to_owned(),
                "daily, builder, placement failed".to_owned(),
                "hourly, builder, archived".to_owned(),
            ]
            .join("\n")
        );
    }

    fn only_a_held_issue(
        _: &Store,
        _: &[Item],
        _: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
        from: EpochMs,
    ) -> Result<Digest, StoreError> {
        Ok(Digest {
            held: vec![DigestHeld {
                project: ProjectId::random(),
                project_name: "Gone".to_owned(),
                issue: 5.into(),
                title: String::new(),
                reason: String::new(),
            }],
            ..empty(from)
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_held_issue_of_a_project_the_settings_lost_still_has_its_line() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon())).digesting(only_a_held_issue);
        world.poster.tick().await;
        assert_eq!(
            digests(&stub)[0].1,
            "Ready for review\nHeld\nHeld: #5, Gone http://100.64.0.7:7420/"
        );
    }

    fn only_issues_without_a_page(
        _: &Store,
        _: &[Item],
        _: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
        from: EpochMs,
    ) -> Result<Digest, StoreError> {
        let issue: foundry_proto::factory::IssueKey = "ISS-7".parse().unwrap();
        Ok(Digest {
            wedged_runs: vec![DigestRun {
                run: RunId::new("acme/site", issue, 1).unwrap(),
                issue,
                issue_url: None,
                ..run_of("acme/site", 7, None)
            }],
            held: vec![DigestHeld {
                project: held_project(),
                project_name: "Site".to_owned(),
                issue,
                title: String::new(),
                reason: String::new(),
            }],
            ..empty(from)
        })
    }

    #[tokio::test(start_paused = true)]
    async fn an_issue_with_no_page_has_the_board_as_its_link() {
        let stub = Stub::ok().await;
        let world =
            World::answered(&stub, FakeWall::at(noon())).digesting(only_issues_without_a_page);
        world.settings(|held| {
            held.projects.push(Project {
                id: held_project(),
                name: "Site".to_owned(),
                repo: "https://github.com/acme/site".to_owned(),
                login: None,
            });
        });
        world.poster.tick().await;
        let text = &digests(&stub)[0].1;
        let lines: Vec<&str> = text.lines().filter(|line| line.contains("ISS-7")).collect();
        assert_eq!(
            lines,
            [
                "Wedged: acme/site ISS-7, Site work http://100.64.0.7:7420/",
                "Held: acme/site ISS-7, Site http://100.64.0.7:7420/",
            ]
        );
    }

    fn long_digest(
        _: &Store,
        _: &[Item],
        _: &BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
        from: EpochMs,
    ) -> Result<Digest, StoreError> {
        Ok(Digest {
            wedged_runs: vec![run_of("acme/site", 1, None)],
            scheduled: (0..400)
                .map(|n| slot_named(&format!("schedule číslo {n}")))
                .collect(),
            ..empty(from)
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_digest_past_4_kb_is_cut_from_its_end_and_counts_what_was_cut() {
        let stub = Stub::ok().await;
        let world = World::answered(&stub, FakeWall::at(noon())).digesting(long_digest);
        world.poster.tick().await;
        let what = digests(&stub)[0].1.clone();
        assert!(what.len() <= 4096, "{}", what.len());
        assert!(what.len() > 4096 - 60, "{}", what.len());
        assert!(what.starts_with("Wedged since\nWedged: acme/site#1"));
        let kept = what.matches("schedule číslo").count();
        let last = what.lines().last().unwrap();
        assert_eq!(last, format!("and {} more in Foundry", 400 - kept));
        assert!(what.contains(&format!(
            "schedule číslo {}, builder, ended\nand ",
            kept - 1
        )));
    }

    #[test]
    fn a_text_of_exactly_4096_bytes_is_whole_and_one_more_byte_cuts_an_entry() {
        let entry = |text: String| (&["Ended without a merge"][..], text);
        let heading = "Ended without a merge\n".len();
        let first = "a".repeat(100);
        let fits = "b".repeat(4096 - heading - 101);
        let whole = cut(&[entry(first.clone()), entry(fits.clone())]);
        assert_eq!(whole.len(), 4096);
        assert!(whole.ends_with('b'));
        assert_eq!(
            cut(&[entry(first.clone()), entry(format!("{fits}b"))]),
            format!("Ended without a merge\n{first}\nand 1 more in Foundry")
        );
        assert_eq!(
            cut(&[entry("c".repeat(5_000)), entry(first)]),
            "and 2 more in Foundry"
        );
        assert_eq!(cut(&[]), "");
    }

    #[tokio::test]
    async fn the_store_answers_while_a_receiver_holds_its_answer() {
        let stub = Stub::always(Reply::Never).await;
        let world = World::new(&stub.url, FakeWall::at(noon()), Duration::from_secs(2));
        world
            .given
            .set(vec![raised(Kind::RunStuck, "one", noon() - 1)]);
        let posting = world.poster.tick();
        let reading = async {
            tokio::time::timeout(Duration::from_secs(60), async {
                while stub.count() == 0 {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the receiver is asked");
            on_store(&world.store, |store| store.settings().unwrap()).await;
            world.tries().len()
        };
        let ((), held) = tokio::join!(posting, reading);
        assert_eq!(held, 0);
        assert_eq!(world.tries().len(), 1);
    }

    mod away {
        use foundry_proto::away::{ScheduleEvent, TrailEvent};
        use foundry_proto::ids::{SessionId, WorkspaceId};
        use foundry_proto::settings::OnLimit;

        use super::*;

        fn write_trail(
            world: &World,
            slot: u64,
            then: impl IntoIterator<Item = (u64, TrailEvent)>,
        ) {
            let schedule = ScheduleId::random();
            let fired = TrailEvent::Fired {
                name: "nightly-deps".to_owned(),
            };
            let placed = TrailEvent::Placed {
                machine: world.me,
                workspace: WorkspaceId::random(),
            };
            let started = TrailEvent::Started {
                session: SessionId::random(),
                limit_minutes: 10,
                on_limit: OnLimit::Stop,
            };
            let start = [(0, fired), (1, placed), (SECOND, started)];
            for (after, event) in start.into_iter().chain(then) {
                let event = ScheduleEvent {
                    schedule,
                    slot: EpochMs(slot),
                    at: EpochMs(slot + after),
                    event,
                };
                let mut store = world.store.lock().unwrap();
                store
                    .write_own_factory(world.me, FactoryBody::ScheduleEvent(event))
                    .unwrap();
            }
        }

        #[tokio::test(start_paused = true)]
        async fn the_digest_itself_is_posted_once_naming_the_schedule_whose_slot_ended() {
            let stub = Stub::ok().await;
            let world =
                World::answered(&stub, FakeWall::at(noon())).digesting(crate::digest::since);
            write_trail(
                &world,
                ms("2026-07-01T09:00:00Z"),
                [(MINUTE, TrailEvent::Ended { code: Some(0) })],
            );

            world.poster.tick().await;
            world.poster.tick().await;

            let posted = digests(&stub);
            assert_eq!(posted.len(), 1, "{posted:?}");
            assert_eq!(
                posted[0].1,
                "Scheduled sessions\nnightly-deps, tower, ended"
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_scheduled_session_stopped_at_its_limit_is_posted_once() {
            let stub = Stub::ok().await;
            let now = crate::wall::system_ms();
            let world = World::answered(&stub, FakeWall::at(now));
            let slot = now - 20 * MINUTE;
            write_trail(
                &world,
                slot,
                [
                    (
                        11 * MINUTE,
                        TrailEvent::OverLimit {
                            action: OnLimit::Stop,
                            limit_minutes: 10,
                        },
                    ),
                    (12 * MINUTE, TrailEvent::Ended { code: Some(0) }),
                ],
            );

            world.poster.tick().await;
            world.poster.tick().await;

            assert_eq!(
                stub.bodies(),
                [json!({
                    "fleet": "tower",
                    "kind": "scheduled_over_limit",
                    "title": "Scheduled session over its limit",
                    "what": "The scheduled session of nightly-deps on tower passed its 10-minute limit",
                    "link": "http://100.64.0.7:7420/",
                    "at": rfc3339(EpochMs(slot + 11 * MINUTE)),
                })]
            );
        }

        #[test]
        fn every_away_kind_names_a_raise_kind() {
            for away in AwayKind::ALL {
                let raised = match away {
                    AwayKind::SessionWaiting => Kind::SessionWaiting,
                    AwayKind::SessionStuck => Kind::SessionStuck,
                    AwayKind::SessionFailed => Kind::SessionFailed,
                    AwayKind::RunStuck => Kind::RunStuck,
                    AwayKind::RunNeedsInfo => Kind::RunNeedsInfo,
                    AwayKind::ScheduledOverLimit => Kind::ScheduledOverLimit,
                };
                assert_eq!(
                    serde_json::to_value(away).unwrap(),
                    serde_json::to_value(raised).unwrap()
                );
            }
        }
    }
}
