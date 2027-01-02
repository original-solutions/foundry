use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{SessionId, WorkspaceId};
use foundry_proto::record::{ReviewChecked, ReviewPersona};
use futures::future::BoxFuture;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::finding::{Severity, State};
use super::super::material::Material;
use super::super::quote::Texts;
use super::super::run::{CHECKER, Found, Opening, Review, ReviewHost, Reviewed, Times};
use super::{earlier, site};
use crate::lock::lock;
use crate::review_prompts::{Persona, Prompts};
use crate::seats::{FailedTurn, Look, Refused, SeatHost, Unsent};
use crate::sessions::message::Message;

const MINUTE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
enum Turn {
    Says(Duration, String),
    Fails(Duration),
    Dies(Duration),
    Hangs,
    Typed(Duration, Duration, String),
}

#[derive(Clone, Debug)]
enum What {
    Says(String),
    Fails,
    Dies,
}

#[derive(Clone, Debug)]
struct Ran {
    begins: Instant,
    ends: Option<Instant>,
    what: What,
}

struct Seat {
    mark: String,
    turns: Vec<Ran>,
    script: Vec<Turn>,
}

impl Seat {
    fn message(&mut self) {
        let now = Instant::now();
        if self.script.is_empty() {
            self.turns.push(Ran {
                begins: now,
                ends: None,
                what: What::Dies,
            });
            return;
        }
        let (ends, what) = match self.script.remove(0) {
            Turn::Says(takes, text) => (Some(now + takes), What::Says(text)),
            Turn::Fails(takes) => (Some(now + takes), What::Fails),
            Turn::Dies(takes) => (Some(now + takes), What::Dies),
            Turn::Hangs => (None, What::Dies),
            Turn::Typed(..) => unreachable!("typed turns are taken at the start"),
        };
        self.turns.push(Ran {
            begins: now,
            ends,
            what,
        });
    }

    fn dead(&self) -> bool {
        self.turns.iter().any(|ran| {
            matches!(ran.what, What::Dies) && ran.ends.is_some_and(|ends| ends <= Instant::now())
        })
    }

    fn idle(&self) -> bool {
        let now = Instant::now();
        !self
            .turns
            .iter()
            .any(|ran| ran.begins <= now && ran.ends.is_none_or(|ends| now < ends))
    }

    fn look(&self, turn: u64) -> Result<Look, FailedTurn> {
        let now = Instant::now();
        let mut turns: Vec<&Ran> = self.turns.iter().filter(|ran| ran.begins <= now).collect();
        turns.sort_by_key(|ran| ran.begins);
        let ran = usize::try_from(turn - 1).ok().and_then(|at| turns.get(at));
        match ran {
            Some(ran) if ran.ends.is_some_and(|ends| ends <= now) => match &ran.what {
                What::Says(text) => Ok(Look::Ended(text.replace("MARK", &self.mark))),
                What::Fails => Err(FailedTurn("API Error: 529 overloaded".to_owned())),
                What::Dies => Ok(Look::Gone),
            },
            _ if self.dead() => Ok(Look::Gone),
            _ => Ok(Look::Running),
        }
    }
}

#[derive(Default)]
struct World {
    scripts: Mutex<HashMap<String, Vec<Vec<Turn>>>>,
    refused: Mutex<HashMap<String, usize>>,
    seats: Mutex<HashMap<SessionId, Seat>>,
    started: Mutex<Vec<(String, SessionId, Instant, Message)>>,
    sent: Mutex<Vec<(SessionId, Instant, Message)>>,
    ended: Mutex<Vec<(SessionId, Instant)>>,
    texts: AtomicUsize,
    panels: Mutex<Vec<Vec<ReviewPersona>>>,
    found: Mutex<Vec<(SessionId, Instant, Found)>>,
}

#[derive(Clone, Default)]
struct Fake(Arc<World>);

impl Fake {
    fn with(self, who: &str, turns: Vec<Turn>) -> Fake {
        lock(&self.0.scripts)
            .entry(who.to_owned())
            .or_default()
            .push(turns);
        self
    }

    fn refusing(self, who: &str, times: usize) -> Fake {
        lock(&self.0.refused).insert(who.to_owned(), times);
        self
    }

    fn started(&self) -> Vec<String> {
        lock(&self.0.started)
            .iter()
            .map(|one| one.0.clone())
            .collect()
    }

    fn body(&self, at: usize) -> String {
        lock(&self.0.started)[at].3.body.clone().expect("a body")
    }

    fn sent(&self) -> Vec<String> {
        lock(&self.0.sent)
            .iter()
            .map(|one| one.2.line.clone())
            .collect()
    }

    fn all_ended(&self) -> bool {
        let ended = lock(&self.0.ended);
        lock(&self.0.started).iter().all(|one| {
            ended
                .iter()
                .filter(|(session, _)| *session == one.1)
                .count()
                == 1
        })
    }
}

impl SeatHost for Fake {
    type Start = Opening;

    fn start_seat(
        &self,
        _: WorkspaceId,
        opening: Opening,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>> {
        let world = self.0.clone();
        let who = opening.name;
        lock(&world.panels).push(opening.panel);
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Some(left) = lock(&world.refused).get_mut(&who)
                && *left > 0
            {
                *left -= 1;
                return Err(Refused::Other("no terminal".to_owned()));
            }
            let all = {
                let mut scripts = lock(&world.scripts);
                let scripts = scripts
                    .get_mut(&who)
                    .unwrap_or_else(|| panic!("no script for {who}"));
                assert!(!scripts.is_empty(), "{who} was started once too often");
                scripts.remove(0)
            };
            let body = first.body.clone().expect("a body");
            let mark = body.rsplit_once("</answer-").expect("the form").1;
            let mark = mark.split_once('>').expect("a whole tag").0.to_owned();
            let now = Instant::now();
            let mut seat = Seat {
                mark,
                turns: Vec::new(),
                script: Vec::new(),
            };
            for turn in all {
                match turn {
                    Turn::Typed(after, takes, text) => seat.turns.push(Ran {
                        begins: now + after,
                        ends: Some(now + after + takes),
                        what: What::Says(text),
                    }),
                    other => seat.script.push(other),
                }
            }
            seat.message();
            let session = SessionId::random();
            lock(&world.seats).insert(session, seat);
            lock(&world.started).push((who, session, now, first));
            Ok(session)
        })
    }

    fn end_seat(&self, session: SessionId) -> BoxFuture<'static, ()> {
        let world = self.0.clone();
        Box::pin(async move {
            lock(&world.ended).push((session, Instant::now()));
        })
    }
}

impl ReviewHost for Fake {
    fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Result<Look, FailedTurn>> {
        let looked = lock(&self.0.seats)[&session].look(turn);
        Box::pin(async move { looked })
    }

    fn send(&self, session: SessionId, message: Message) -> BoxFuture<'static, Result<(), Unsent>> {
        let mut seats = lock(&self.0.seats);
        let seat = seats.get_mut(&session).expect("a seat");
        let sent = if seat.dead() {
            Err(Unsent::Gone)
        } else if !seat.idle() {
            Err(Unsent::Busy)
        } else {
            lock(&self.0.sent).push((session, Instant::now(), message));
            seat.message();
            Ok(())
        };
        Box::pin(async move { sent })
    }

    fn idle(&self, session: SessionId) -> BoxFuture<'static, bool> {
        let idle = lock(&self.0.seats)[&session].idle();
        Box::pin(async move { idle })
    }

    fn found(&self, session: SessionId, found: Found) -> BoxFuture<'static, ()> {
        lock(&self.0.found).push((session, Instant::now(), found));
        Box::pin(async {})
    }
}

fn persona(name: &str) -> Persona {
    Persona {
        id: name.to_lowercase(),
        name: name.to_owned(),
        prompt: format!("Look as {name} does."),
        on: true,
    }
}

fn answer(body: &Value) -> String {
    format!("<answer-MARK>\n{body}\n</answer-MARK>")
}

fn raised(title: &str, severity: &str) -> Value {
    json!({"title": title, "scenario": format!("how {title} happens"), "severity": severity,
           "fix": "f", "sites": ["src/a.rs:3"], "evidence": "", "ruled_out": ""})
}

fn finds(title: &str) -> String {
    answer(&json!({"findings": [raised(title, "action")]}))
}

fn nothing() -> String {
    answer(&json!({"findings": []}))
}

fn says(text: String) -> Turn {
    Turn::Says(MINUTE, text)
}

fn keeps(from: &[&str], severity: &str) -> String {
    let mut keep = raised("joined", severity);
    keep["from"] = json!(from);
    answer(&json!({"keep": [keep], "drop": [], "open": []}))
}

struct Did {
    host: Fake,
    read: Result<Reviewed, String>,
    took: Duration,
}

async fn review_of(
    host: Fake,
    names: &[&str],
    material: Material,
    stopped: Arc<AtomicBool>,
) -> Did {
    let prompts = Prompts::built_in();
    let world = host.0.clone();
    let began = Instant::now();
    let read = Review {
        workspace: WorkspaceId::random(),
        material,
        personas: names.iter().map(|name| persona(name)).collect(),
        prompts,
        times: Times::default(),
    }
    .run(
        host.clone(),
        |_| async move {
            world.texts.fetch_add(1, Ordering::SeqCst);
            Ok(Texts::default())
        },
        &stopped,
    )
    .await;
    Did {
        host,
        read,
        took: began.elapsed(),
    }
}

async fn review(host: Fake, names: &[&str]) -> Did {
    review_of(host, names, Material::default(), Arc::default()).await
}

fn titles(reviewed: &Reviewed) -> Vec<&str> {
    reviewed
        .open
        .iter()
        .map(|one| one.finding.title.as_str())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn every_persona_starts_before_any_ends_and_a_joined_finding_has_every_name() {
    let host = Fake::default()
        .with("Ann", vec![says(finds("one"))])
        .with("Ben", vec![says(finds("two"))])
        .with("Cat", vec![says(nothing())])
        .with(CHECKER, vec![says(keeps(&["n1", "n2"], "blocker"))]);
    let did = review(host, &["Ann", "Ben", "Cat"]).await;
    let read = did.read.expect("a whole review");

    assert_eq!(did.host.started()[3], CHECKER);
    let started = lock(&did.host.0.started);
    let first_end = lock(&did.host.0.ended)
        .iter()
        .map(|one| one.1)
        .min()
        .unwrap();
    assert!(
        started[..3]
            .iter()
            .all(|one| one.2 == started[0].2 && one.2 < first_end)
    );
    drop(started);
    assert!(did.host.all_ended());

    assert_eq!(titles(&read), ["joined"]);
    assert_eq!(read.open[0].id, "f1");
    assert_eq!(read.open[0].finding.personas, ["Ann", "Ben"]);
    assert_eq!(read.score, 2);
    assert!(read.checked);
    let by: Vec<(&str, Vec<&str>)> = read
        .personas
        .iter()
        .map(|one| {
            (
                one.name.as_str(),
                one.findings.iter().map(|f| f.id.as_str()).collect(),
            )
        })
        .collect();
    assert_eq!(
        by,
        [("Ann", vec!["n1"]), ("Ben", vec!["n2"]), ("Cat", vec![])]
    );
    assert_eq!(read.did.len(), 2);
}

#[tokio::test(start_paused = true)]
async fn the_checker_does_not_run_when_there_is_nothing_to_check() {
    let host = Fake::default().with("Ann", vec![says(nothing())]);
    let did = review(host, &["Ann"]).await;
    let read = did.read.expect("a whole review");
    assert_eq!(did.host.started(), ["Ann"]);
    assert!(!read.checked);
    assert_eq!(read.score, 5);
}

#[tokio::test(start_paused = true)]
async fn the_checker_runs_for_an_open_finding_of_an_earlier_round() {
    let host = Fake::default().with("Ann", vec![says(nothing())]).with(
        CHECKER,
        vec![says(answer(&json!({"keep": [], "drop": [],
            "open": [{"id": "f1", "status": "open", "why": "it is still there"}]})))],
    );
    let material = Material {
        earlier: vec![earlier(
            "f1",
            State::Open,
            Severity::Action,
            &["src/a.rs:1"],
        )],
        ..Material::default()
    };
    let did = review_of(host, &["Ann"], material, Arc::default()).await;
    let read = did.read.expect("a whole review");
    assert_eq!(read.open[0].id, "f1");
    assert_eq!(read.open[0].finding.sites, [site("src/a.rs:1")]);
    assert_eq!(read.score, 4);
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_answer_is_asked_for_once_more_in_the_same_session() {
    let host = Fake::default().with(
        "Ann",
        vec![says("I saw nothing".to_owned()), says(nothing())],
    );
    let did = review(host, &["Ann"]).await;
    assert!(did.read.is_ok());
    assert_eq!(did.host.started(), ["Ann"]);
    let sent = did.host.sent();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].contains("<answer-") && !sent[0].contains('\n'),
        "{}",
        sent[0]
    );
    assert!(sent[0].len() <= crate::sessions::message::LINE_LIMIT);
}

#[tokio::test(start_paused = true)]
async fn a_second_failure_ends_the_review_incomplete_and_names_who_and_why() {
    let bad = || says("I saw nothing".to_owned());
    let host = Fake::default()
        .with("Ann", vec![says(nothing())])
        .with("Ben", vec![bad(), bad()]);
    let did = review(host, &["Ann", "Ben"]).await;
    let why = did.read.expect_err("incomplete");
    assert!(why.starts_with("Ben: ") && why.contains("answer"), "{why}");
    assert!(did.host.all_ended());
    assert_eq!(did.host.started(), ["Ann", "Ben"]);
}

#[tokio::test(start_paused = true)]
async fn a_session_that_ends_or_runs_past_its_time_is_started_once_more_with_the_same_task() {
    for (first, at_least) in [(Turn::Dies(MINUTE), MINUTE), (Turn::Hangs, 12 * MINUTE)] {
        let host = Fake::default()
            .with("Ann", vec![first])
            .with("Ann", vec![says(nothing())]);
        let did = review(host, &["Ann"]).await;
        assert!(did.read.is_ok());
        assert_eq!(did.host.started(), ["Ann", "Ann"]);
        assert_eq!(did.host.body(0), did.host.body(1));
        assert!(
            did.took >= at_least && did.took < at_least + 3 * MINUTE,
            "{:?}",
            did.took
        );
        assert!(did.host.all_ended());
    }
}

#[tokio::test(start_paused = true)]
async fn any_two_failures_are_the_end_whatever_they_are() {
    for (host, says) in [
        (
            Fake::default()
                .with("Ann", vec![Turn::Dies(MINUTE)])
                .with("Ann", vec![Turn::Dies(MINUTE)]),
            "ended",
        ),
        (
            Fake::default()
                .with("Ann", vec![Turn::Hangs])
                .with("Ann", vec![Turn::Hangs]),
            "12 minutes",
        ),
        (
            Fake::default()
                .with("Ann", vec![Turn::Dies(MINUTE)])
                .with("Ann", vec![says("no".to_owned()), says(nothing())]),
            "answer",
        ),
        (
            Fake::default().with("Ann", vec![Turn::Fails(MINUTE), Turn::Fails(MINUTE)]),
            "529",
        ),
        (Fake::default().refusing("Ann", 2), "no terminal"),
    ] {
        let did = review(host, &["Ann"]).await;
        let why = did.read.expect_err("incomplete");
        assert!(why.starts_with("Ann: ") && why.contains(says), "{why}");
        assert!(did.took <= 26 * MINUTE);
        assert!(did.host.all_ended());
    }
}

#[tokio::test(start_paused = true)]
async fn a_turn_an_api_error_cut_off_is_asked_again_after_a_pause() {
    let host = Fake::default().with("Ann", vec![Turn::Fails(MINUTE), says(nothing())]);
    let did = review(host, &["Ann"]).await;
    assert!(did.read.is_ok());
    assert_eq!(did.host.sent().len(), 1);
    assert!(
        did.took >= 2 * MINUTE + Duration::from_secs(30),
        "{:?}",
        did.took
    );
}

#[tokio::test(start_paused = true)]
async fn a_persona_that_could_not_start_is_started_once_more() {
    let host = Fake::default()
        .refusing("Ann", 1)
        .with("Ann", vec![says(nothing())]);
    assert!(review(host, &["Ann"]).await.read.is_ok());
}

#[tokio::test(start_paused = true)]
async fn the_checker_is_retried_as_a_persona_is_and_held_to_its_rules() {
    let host = Fake::default().with("Ann", vec![says(finds("one"))]).with(
        CHECKER,
        vec![
            says(answer(&json!({"keep": [], "drop": [], "open": []}))),
            says(keeps(&["n1"], "action")),
        ],
    );
    let did = review(host, &["Ann"]).await;
    assert_eq!(did.read.expect("a whole review").score, 4);
    assert!(did.host.sent()[0].contains("n1"));

    let host = Fake::default()
        .with("Ann", vec![says(finds("one"))])
        .with(CHECKER, vec![Turn::Hangs])
        .with(CHECKER, vec![Turn::Hangs]);
    let did = review(host, &["Ann"]).await;
    let why = did.read.expect_err("incomplete");
    assert!(
        why.starts_with(CHECKER) && why.contains("8 minutes"),
        "{why}"
    );
    assert_eq!(did.host.0.texts.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn the_answer_a_session_ends_with_counts_when_a_person_typed_to_it() {
    let host = Fake::default()
        .with(
            "Ann",
            vec![
                says(finds("one")),
                Turn::Typed(MINUTE + Duration::from_secs(1), MINUTE, nothing()),
            ],
        )
        .with("Ben", vec![Turn::Says(5 * MINUTE, nothing())]);
    let did = review(host, &["Ann", "Ben"]).await;
    let read = did.read.expect("a whole review");
    assert!(read.personas[0].findings.is_empty());
    assert_eq!(did.host.started(), ["Ann", "Ben"]);
}

#[tokio::test(start_paused = true)]
async fn a_chat_that_gives_no_answer_keeps_the_one_it_had() {
    let chat = Turn::Typed(
        MINUTE + Duration::from_secs(1),
        30 * MINUTE,
        "sure".to_owned(),
    );
    let host = Fake::default()
        .with("Ann", vec![says(finds("one")), chat])
        .with("Ben", vec![Turn::Says(3 * MINUTE, nothing())])
        .with(CHECKER, vec![says(keeps(&["n1"], "action"))]);
    let did = review(host, &["Ann", "Ben"]).await;
    let read = did.read.expect("a whole review");
    assert_eq!(read.personas[0].findings.len(), 1);
    assert!(did.host.sent().is_empty());
    assert!(did.took <= 15 * MINUTE, "{:?}", did.took);
}

#[tokio::test(start_paused = true)]
async fn the_checkers_last_answer_counts_when_a_person_typed_to_it() {
    let host = Fake::default().with("Ann", vec![says(finds("one"))]).with(
        CHECKER,
        vec![
            says(keeps(&["n1"], "action")),
            Turn::Typed(MINUTE / 2, MINUTE, keeps(&["n1"], "blocker")),
        ],
    );
    let did = review(host, &["Ann"]).await;
    let read = did.read.expect("a whole review");
    assert_eq!(read.open[0].finding.severity, Severity::Blocker);
    assert_eq!(did.host.started(), ["Ann", CHECKER]);
    assert!(did.host.sent().is_empty());
    assert!(did.host.all_ended());
}

#[tokio::test(start_paused = true)]
async fn a_person_typing_gives_a_session_no_more_time() {
    let chat = || vec![Turn::Hangs, Turn::Typed(MINUTE, 60 * MINUTE, finds("late"))];
    let host = Fake::default().with("Ann", chat()).with("Ann", chat());
    let did = review(host, &["Ann"]).await;
    let why = did.read.expect_err("incomplete");
    assert!(why.contains("12 minutes"), "{why}");
    assert!(did.took <= 25 * MINUTE, "{:?}", did.took);
    assert!(did.host.all_ended());
}

#[tokio::test(start_paused = true)]
async fn a_stopped_review_ends_its_sessions_and_says_so() {
    let host = Fake::default().with("Ann", vec![Turn::Hangs]);
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    tokio::spawn(async move {
        tokio::time::sleep(MINUTE).await;
        stop.store(true, Ordering::SeqCst);
    });
    let did = review_of(host, &["Ann"], Material::default(), stopped).await;
    assert!(did.read.expect_err("stopped").contains("stopped"));
    assert!(did.took < 2 * MINUTE);
    assert!(did.host.all_ended());
}

#[tokio::test(start_paused = true)]
async fn no_secret_reaches_the_result_or_the_reason() {
    let secret = format!("fsk_{}", "a1B2".repeat(11));
    let host = Fake::default()
        .with("Ann", vec![says(finds(&secret))])
        .with(CHECKER, vec![says(keeps(&["n1"], "action"))]);
    let read = review(host, &["Ann"]).await.read.expect("a whole review");
    let text = serde_json::to_string(&read).unwrap();
    assert!(!text.contains(&secret), "{text}");

    let bad = || says(answer(&json!({"findings": [raised("t", &secret)]})));
    let host = Fake::default().with("Ann", vec![bad(), bad()]);
    let did = review(host, &["Ann"]).await;
    assert!(!did.read.expect_err("incomplete").contains(&secret));
    assert!(!did.host.sent()[0].contains(&secret));
}

mod whole {
    use super::super::super::material::Words;
    use super::super::super::patch::Heads;
    use super::super::super::run::{Asked, review};
    use super::super::patch::Repo;
    use super::*;

    const TEXT: &str = "Sort the bins by weight.\n\nNothing can go wrong here.";
    const ISSUE: &str = "The bins come out unsorted.";
    const COMMENT: &str = "An empty bin may be left out.";
    const OURS: &str = "## Persona: Ours\n\n**Is a bin lost?**\n";

    fn lines(changed: &[u32]) -> String {
        (1..=40)
            .map(|line| {
                let word = if changed.contains(&line) {
                    "changed"
                } else {
                    "line"
                };
                format!("{word} {line}\n")
            })
            .collect()
    }

    fn at_once(text: String) -> Turn {
        Turn::Says(Duration::ZERO, text)
    }

    fn only_on(ids: &[&str]) -> Prompts {
        let mut prompts = Prompts::built_in();
        for persona in &mut prompts.personas {
            persona.on = ids.contains(&persona.id.as_str());
        }
        prompts
    }

    fn body_of(host: &Fake, who: &str) -> String {
        let at = host.started().iter().position(|one| one == who);
        host.body(at.unwrap_or_else(|| panic!("{who} never started")))
    }

    fn part<'a>(body: &'a str, name: &str) -> &'a str {
        let from = body.split_once(&format!("\n<{name}-"));
        let (_, rest) = from.unwrap_or_else(|| panic!("no {name}: {body}"));
        let end = rest.find(&format!("</{name}-")).expect("a closing tag");
        &rest[..end]
    }

    struct Pull {
        repo: Repo,
        base: String,
        since: String,
        head: String,
    }

    fn pull() -> Pull {
        let repo = Repo::new();
        let base = repo.commit(&[(".review.md", OURS)]);
        repo.branch("work");
        let theirs = "## Persona: Theirs\n\n**Is all well?**\n";
        let since = repo.commit(&[("a.txt", &lines(&[5])), (".review.md", theirs)]);
        let head = repo.commit(&[("a.txt", &lines(&[5, 30]))]);
        Pull {
            repo,
            base,
            since,
            head,
        }
    }

    async fn reviewed(pull: &Pull, host: Fake, prompts: Prompts) -> Result<Reviewed, String> {
        reviewed_after(pull, host, prompts, None).await
    }

    async fn reviewed_after(
        pull: &Pull,
        host: Fake,
        prompts: Prompts,
        last_ran: Option<String>,
    ) -> Result<Reviewed, String> {
        let settled = |id: &str, at: &str| earlier(id, State::Settled, Severity::Action, &[at]);
        let asked = Asked {
            workspace: WorkspaceId::random(),
            checkout: pull.repo.dir.path(),
            copies: pull.repo.copies.path(),
            heads: Heads {
                base: &pull.base,
                head: &pull.head,
                since: Some(&pull.since),
            },
            words: Words {
                pull_request: TEXT.to_owned(),
                issue: ISSUE.to_owned(),
                comments: vec![COMMENT.to_owned()],
            },
            earlier: vec![settled("f1", "a.txt:12"), settled("f2", "a.txt:30")],
            prompts,
            last_ran,
            times: Times {
                persona: MINUTE,
                checker: MINUTE,
                look_every: Duration::from_millis(10),
                pause: Duration::from_millis(10),
            },
        };
        review(host, asked, &Arc::default()).await
    }

    #[tokio::test]
    async fn a_review_hands_each_seat_its_part_of_the_repository_and_the_words() {
        let two = json!({"findings": [raised("one", "action"), raised("two", "action")]});
        let drops = json!({
            "keep": [],
            "drop": [
                {"id": "n1", "why": "asked for", "quote": COMMENT, "at": "issue"},
                {"id": "n2", "why": "it says so", "quote": "Nothing can go wrong here.",
                 "at": "issue"},
            ],
            "open": [],
        });
        let host = Fake::default()
            .with("Security", vec![at_once(answer(&two))])
            .with("Blind reader", vec![at_once(nothing())])
            .with("Ours", vec![at_once(nothing())])
            .with(CHECKER, vec![at_once(answer(&drops))]);
        let pull = pull();
        let prompts = only_on(&["security", "blind-reader"]);
        let read = reviewed(&pull, host.clone(), prompts)
            .await
            .expect("a whole review");

        let mut started = host.started();
        started.sort();
        assert_eq!(started, ["Blind reader", "Ours", "Security", CHECKER]);

        let security = body_of(&host, "Security");
        assert!(part(&security, "pull-request").contains(TEXT));
        assert!(part(&security, "issue").contains(ISSUE));
        assert!(part(&security, "issue-comment").contains(COMMENT));
        assert!(part(&security, "review-md").contains("Is a bin lost?"));
        let whole = part(&security, "patch");
        assert!(whole.contains("+changed 5") && whole.contains("+changed 30"));
        let new = part(&security, "new");
        assert!(new.contains("+changed 30") && !new.contains("+changed 5"));
        assert!(part(&security, "settled-findings").contains("a.txt:12"));
        let again = part(&security, "settled-on-changed-lines");
        assert!(again.contains("a.txt:30") && !again.contains("a.txt:12"));

        let blind = body_of(&host, "Blind reader");
        assert!(part(&blind, "patch").contains("+changed 30"));
        for hidden in [TEXT, ISSUE, COMMENT, "<review-md-", "a.txt:12", "a.txt:30"] {
            assert!(!blind.contains(hidden), "{hidden}");
        }

        assert_eq!(titles(&read), ["two"]);
        assert_eq!(read.score, 4);
        assert!(host.all_ended());

        let ids: Vec<&str> = read.earlier.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(ids, ["f1", "f2"]);
        assert!(read.earlier[0].settled());
        assert!(!read.earlier[1].settled());
        assert_eq!(read.earlier[1].changed, [super::site("a.txt:30")]);
    }

    async fn after(pull: &Pull, prompts: Prompts, last_ran: Option<String>) -> (Reviewed, String) {
        let host = Fake::default()
            .with("Security", vec![at_once(nothing())])
            .with("Blind reader", vec![at_once(nothing())])
            .with("Ours", vec![at_once(nothing())]);
        let read = reviewed_after(pull, host.clone(), prompts, last_ran)
            .await
            .expect("a whole review");
        (read, body_of(&host, "Security"))
    }

    #[tokio::test]
    async fn only_a_review_that_ran_as_the_last_one_did_shows_what_is_new() {
        let pull = pull();
        let both = || only_on(&["security", "blind-reader"]);
        let (first, _) = after(&pull, both(), None).await;
        assert!(!first.ran.is_empty());

        let (again, same) = after(&pull, both(), Some(first.ran.clone())).await;
        assert!(part(&same, "new").contains("+changed 30"));
        assert_eq!(again.ran, first.ran);
        assert_eq!(again.whole, None);

        let fewer = only_on(&["security"]);
        let mut persona = both();
        let security = persona.personas.iter_mut().find(|one| one.id == "security");
        security.unwrap().prompt.push_str(" Be quick.");
        let mut shared = both();
        shared.shared.push_str(" Be quick.");
        let mut checker = both();
        checker.checker.push_str(" Be quick.");
        let last = || Some(first.ran.clone());
        for (prompts, last_ran) in [
            (fewer, last()),
            (persona, last()),
            (shared, last()),
            (checker, last()),
            (both(), Some(String::new())),
        ] {
            let (read, body) = after(&pull, prompts, last_ran).await;
            assert!(!body.contains("\n<new-"), "{body}");
            assert!(part(&body, "no-new-part").contains("personas"));
            let whole = part(&body, "patch");
            assert!(whole.contains("+changed 5") && whole.contains("+changed 30"));
            assert!(part(&body, "settled-on-changed-lines").contains("a.txt:30"));
            assert!(read.whole.is_some());
        }
    }

    #[tokio::test]
    async fn a_review_goes_on_from_an_earlier_finding_with_no_site() {
        let host = Fake::default().with("Ours", vec![at_once(nothing())]).with(
            CHECKER,
            vec![at_once(answer(
                &json!({"keep": [], "drop": [], "open": [{"id": "f1", "status": "open"}]}),
            ))],
        );
        let pull = pull();
        let asked = Asked {
            workspace: WorkspaceId::random(),
            checkout: pull.repo.dir.path(),
            copies: pull.repo.copies.path(),
            heads: Heads {
                base: &pull.base,
                head: &pull.head,
                since: Some(&pull.since),
            },
            words: Words::default(),
            earlier: vec![earlier("f1", State::Open, Severity::Action, &[])],
            prompts: only_on(&[]),
            last_ran: None,
            times: Times::default(),
        };

        let read = review(host, asked, &Arc::default())
            .await
            .expect("a whole review");

        assert_eq!(read.open[0].id, "f1");
        assert!(read.open[0].finding.sites.is_empty());
    }

    #[tokio::test]
    async fn a_review_whose_rules_ask_for_no_answer_starts_no_seat() {
        let host = Fake::default();
        let mut prompts = only_on(&["security"]);
        prompts.shared = "Be kind.".to_owned();
        let why = reviewed(&pull(), host.clone(), prompts)
            .await
            .expect_err("no form of an answer");
        assert!(why.contains("the shared rules no longer ask"), "{why}");
        assert!(host.started().is_empty());
    }

    #[tokio::test]
    async fn an_earlier_finding_given_twice_starts_no_seat() {
        let host = Fake::default();
        let pull = pull();
        let twice = || earlier("f1", State::Open, Severity::Action, &["a.txt:12"]);
        let asked = Asked {
            workspace: WorkspaceId::random(),
            checkout: pull.repo.dir.path(),
            copies: pull.repo.copies.path(),
            heads: Heads {
                base: &pull.base,
                head: &pull.head,
                since: None,
            },
            words: Words::default(),
            earlier: vec![twice(), twice()],
            prompts: only_on(&["security"]),
            last_ran: None,
            times: Times::default(),
        };
        review(host.clone(), asked, &Arc::default())
            .await
            .expect_err("one id for two findings");
        assert!(host.started().is_empty());
    }
}

mod what_the_sessions_are_told {
    use super::*;

    fn told(host: &Fake) -> Vec<(String, Found)> {
        let started = lock(&host.0.started);
        lock(&host.0.found)
            .iter()
            .map(|(session, _, found)| {
                let who = started.iter().find(|one| one.1 == *session).unwrap();
                (who.0.clone(), *found)
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn every_session_starts_with_the_personas_that_run() {
        let host = Fake::default()
            .with("Ann", vec![says(finds("one"))])
            .with("Ben", vec![says(nothing())])
            .with(CHECKER, vec![says(keeps(&["n1"], "action"))]);
        let did = review(host, &["Ann", "Ben"]).await;
        did.read.expect("a whole review");
        let panels = lock(&did.host.0.panels).clone();
        assert_eq!(panels.len(), 3);
        for panel in panels {
            let names: Vec<_> = panel
                .iter()
                .map(|one| (one.id.as_str(), one.name.as_str()))
                .collect();
            assert_eq!(names, [("ann", "Ann"), ("ben", "Ben")]);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_personas_count_is_told_as_soon_as_it_answers_and_the_checkers_once_it_is_read() {
        let host = Fake::default()
            .with("Ann", vec![says(finds("one"))])
            .with("Ben", vec![Turn::Says(5 * MINUTE, finds("two"))])
            .with("Cat", vec![says(nothing())])
            .with(CHECKER, vec![says(keeps(&["n1", "n2"], "blocker"))]);
        let did = review(host, &["Ann", "Ben", "Cat"]).await;
        did.read.expect("a whole review");
        let mut told = told(&did.host);
        assert_eq!(
            told.pop().unwrap(),
            (
                CHECKER.to_owned(),
                Found::Checked(ReviewChecked {
                    kept: 1,
                    joined: 1,
                    dropped: 0
                })
            )
        );
        assert_eq!(told.pop().unwrap(), ("Ben".to_owned(), Found::Findings(1)));
        told.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            told,
            [
                ("Ann".to_owned(), Found::Findings(1)),
                ("Cat".to_owned(), Found::Findings(0))
            ]
        );
        let found = lock(&did.host.0.found);
        assert!(found[2].1 - found[1].1 >= 3 * MINUTE);
        let ended = lock(&did.host.0.ended);
        assert!(found.iter().all(|one| one.1 <= ended[0].1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_dropped_finding_is_not_counted_as_kept() {
        let drop = answer(&json!({"keep": [], "open": [],
            "drop": [{"id": "n1", "settled": "f1"}]}));
        let material = Material {
            earlier: vec![earlier(
                "f1",
                State::Settled,
                Severity::Action,
                &["src/a.rs:3"],
            )],
            ..Material::default()
        };
        let host = Fake::default()
            .with("Ann", vec![says(finds("one"))])
            .with(CHECKER, vec![says(drop)]);
        let did = review_of(host, &["Ann"], material, Arc::default()).await;
        assert!(did.read.expect("a whole review").open.is_empty());
        assert_eq!(
            told(&did.host).pop().unwrap().1,
            Found::Checked(ReviewChecked {
                kept: 0,
                joined: 0,
                dropped: 1
            })
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_replaced_the_first_is_counted() {
        let host = Fake::default()
            .with(
                "Ann",
                vec![
                    says(nothing()),
                    Turn::Typed(MINUTE + Duration::from_secs(1), MINUTE, finds("one")),
                ],
            )
            .with("Ben", vec![Turn::Says(5 * MINUTE, nothing())])
            .with(CHECKER, vec![says(keeps(&["n1"], "action"))]);
        let did = review(host, &["Ann", "Ben"]).await;
        let read = did.read.expect("a whole review");
        assert_eq!(read.personas[0].findings.len(), 1);
        let ann: Vec<_> = told(&did.host)
            .into_iter()
            .filter(|one| one.0 == "Ann")
            .map(|one| one.1)
            .collect();
        assert_eq!(ann, [Found::Findings(0), Found::Findings(1)]);
    }
}
