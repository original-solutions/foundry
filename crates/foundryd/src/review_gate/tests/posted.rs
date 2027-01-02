use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::super::finding::{Severity, State};
use super::super::posted::{Failure, Posted, PullRequest};
use super::super::prompts::Prompts;
use super::super::rules::Held as Raised;
use super::super::run::Reviewed;
use super::super::state::Past;
use super::is_closed;
use super::state::{blocks, held, review};
use crate::clock::FakeClock;
use crate::factory::github::read::review_state;
use crate::factory::github::{Budgets, Gh, GhCli, IssueComment, OtherKind, Poster, TrackerError};
use crate::factory::review::{POSTED_MARKER, posted_pass};
use crate::secrets::HIDDEN_UNREADABLE;
use crate::test_log::Logged;
use crate::workspaces::ReviewSettle;

const REPO: &str = "octo/app";
const POSTER: &str = "foundry-by-original-solutions[bot]";
const TOKEN: &str = "a-token-that-no-pattern-knows";
const FIRST: &str = "1111111111111111111111111111111111111111";
const SECOND: &str = "2222222222222222222222222222222222222222";

fn rows(text: &str) -> Vec<Value> {
    serde_json::from_str(text).unwrap()
}

fn told(rows: &[Value]) -> Vec<IssueComment> {
    rows.iter()
        .map(|row| IssueComment {
            id: row["id"].as_u64().unwrap(),
            author: row["user"]["login"].as_str().map(str::to_owned),
            body: row["body"].as_str().unwrap().to_owned(),
            created_at: String::new(),
        })
        .collect()
}

pub(super) fn pr_2735() -> Vec<IssueComment> {
    told(&rows(include_str!("fixtures/pr-2735-comments.json")))
}

pub(super) fn pr_2659() -> Vec<IssueComment> {
    told(&rows(include_str!("fixtures/pr-2659-comments.json")))
}

pub(super) fn comments(all: &[(u64, &str, &str)]) -> Vec<IssueComment> {
    let rows: Vec<Value> = all.iter().map(|one| row(one.0, one.1, one.2)).collect();
    told(&rows)
}

fn row(id: u64, login: &str, body: &str) -> Value {
    json!({"id": id, "user": {"login": login}, "body": body, "created_at": "2027-01-01T00:00:00Z"})
}

#[derive(Default)]
struct Held {
    comments: Vec<Value>,
    threads: Vec<Value>,
    head: String,
    next_heads: VecDeque<String>,
    writers: BTreeMap<String, String>,
    refused_lines: Vec<String>,
    lose_after: Option<usize>,
    writes: Vec<Vec<String>>,
    asked: Vec<String>,
}

#[derive(Default)]
struct FakeGh(Mutex<Held>);

impl FakeGh {
    fn at(head: &str) -> FakeGh {
        let fake = FakeGh::default();
        fake.0.lock().unwrap().head = head.to_owned();
        fake
    }

    fn of_2735() -> FakeGh {
        let fake = FakeGh::at(FIRST);
        {
            let mut held = fake.0.lock().unwrap();
            held.comments = rows(include_str!("fixtures/pr-2735-comments.json"));
            held.threads = rows(include_str!("fixtures/pr-2735-threads.json"));
        }
        fake
    }

    fn head(&self, head: &str) {
        self.0.lock().unwrap().head = head.to_owned();
    }

    fn heads(&self, heads: &[&str]) {
        self.0.lock().unwrap().next_heads = heads.iter().map(|one| (*one).to_owned()).collect();
    }

    fn says(&self, login: &str, body: &str) {
        let mut held = self.0.lock().unwrap();
        let id = next_id(&held);
        held.comments.push(row(id, login, body));
    }

    fn lets(&self, login: &str, permission: &str) {
        let mut held = self.0.lock().unwrap();
        held.writers.insert(login.to_owned(), permission.to_owned());
    }

    fn comments(&self) -> Vec<IssueComment> {
        told(&self.0.lock().unwrap().comments)
    }

    fn ours(&self) -> Vec<IssueComment> {
        let mut all = self.comments();
        all.retain(|one| one.body.starts_with(POSTED_MARKER));
        all
    }

    fn threads(&self) -> Vec<IssueComment> {
        told(&self.0.lock().unwrap().threads)
    }

    fn writes(&self) -> usize {
        self.0.lock().unwrap().writes.len()
    }

    fn everything_written(&self) -> String {
        format!("{:?}", self.0.lock().unwrap().writes)
    }
}

fn next_id(held: &Held) -> u64 {
    held.comments
        .iter()
        .chain(&held.threads)
        .filter_map(|one| one["id"].as_u64())
        .max()
        .unwrap_or(100)
        + 1
}

fn field<'a>(args: &'a [String], name: &str) -> &'a str {
    args.iter()
        .find_map(|arg| arg.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("no {name} in {args:?}"))
}

fn write(held: &mut Held, args: &[String]) -> Result<String, TrackerError> {
    let body = field(args, "body").to_owned();
    let path = args[1].strip_prefix("repos/octo/app/").unwrap().to_owned();
    if let Some(id) = path
        .strip_prefix("issues/comments/")
        .or_else(|| path.strip_prefix("pulls/comments/"))
    {
        let id: u64 = id.parse().unwrap();
        let all = if path.starts_with("issues/") {
            &mut held.comments
        } else {
            &mut held.threads
        };
        let one = all.iter_mut().find(|one| one["id"] == id).unwrap();
        one["body"] = json!(body);
        return Ok(format!("{id}\n"));
    }
    let id = next_id(held);
    if path == "issues/7/comments" {
        held.comments.push(row(id, POSTER, &body));
        return Ok(format!("{id}\n"));
    }
    assert_eq!(path, "pulls/7/comments");
    assert_eq!(field(args, "side"), "RIGHT");
    let at = format!("{}:{}", field(args, "path"), field(args, "line"));
    if held.refused_lines.contains(&at) {
        return Err(TrackerError::NotFound {
            command: "gh api".to_owned(),
            status: 1,
            stderr: "HTTP 422".to_owned(),
        });
    }
    let mut thread = row(id, POSTER, &body);
    thread["at"] = json!(at);
    thread["path"] = json!(field(args, "path"));
    thread["line"] = json!(field(args, "line").parse::<u32>().unwrap());
    thread["commit_id"] = json!(field(args, "commit_id"));
    held.threads.push(thread);
    Ok(format!("{id}\n"))
}

impl Gh for FakeGh {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let mut held = self.0.lock().unwrap();
        assert_eq!(args[0], "api", "{args:?}");
        if args.iter().any(|arg| arg == "--method") {
            held.writes.push(args.to_vec());
            let said = write(&mut held, args);
            if held.lose_after == Some(held.writes.len()) {
                return Err(TrackerError::Timeout {
                    command: "gh api".to_owned(),
                    seconds: 30,
                });
            }
            return said;
        }
        held.asked.push(args[1].clone());
        match args[1].as_str() {
            "repos/octo/app/issues/7/comments?per_page=100" => {
                Ok(Value::from(held.comments.clone()).to_string())
            }
            "repos/octo/app/pulls/7/comments?per_page=100" => {
                Ok(Value::from(held.threads.clone()).to_string())
            }
            "repos/octo/app/pulls/7" => {
                let head = held.next_heads.pop_front();
                Ok(format!("{}\n", head.unwrap_or_else(|| held.head.clone())))
            }
            path => {
                let login = path
                    .strip_prefix("repos/octo/app/collaborators/")
                    .and_then(|rest| rest.strip_suffix("/permission"))
                    .unwrap_or_else(|| panic!("the fake has no {path}"));
                match held.writers.get(login) {
                    Some(permission) => Ok(format!("{permission}\n")),
                    None => Err(TrackerError::NotFound {
                        command: "gh api".to_owned(),
                        status: 1,
                        stderr: "HTTP 404".to_owned(),
                    }),
                }
            }
        }
    }
}

fn poster() -> Poster {
    Poster {
        login: POSTER.to_owned(),
        token: TOKEN.to_owned(),
    }
}

fn on<'a, G: Gh>(gh: &'a G, poster: &'a Poster) -> PullRequest<'a, G> {
    PullRequest {
        gh,
        repo: REPO,
        number: 7,
        poster,
        hider: Arc::new(str::to_owned),
    }
}

fn read(gh: &FakeGh) -> Past {
    on(gh, &poster()).read(&[]).unwrap()
}

fn post(gh: &FakeGh, head: &str, reviewed: &Reviewed, past: &Past) -> Result<Posted, Failure> {
    on(gh, &poster()).post(head, reviewed, &Prompts::built_in(), past)
}

fn two_findings() -> Reviewed {
    Reviewed {
        open: vec![
            held("f1", Severity::Blocker, &["src/a.rs:4-6"]),
            held("f2", Severity::Action, &["src/b.rs:9"]),
        ],
        ..review(&Past::default())
    }
}

fn state_of(past: &Past, id: &str) -> State {
    let one = past.findings.iter().find(|one| one.earlier.id == id);
    one.unwrap().earlier.state
}

#[test]
fn two_rounds_with_a_settle_between_keep_one_comment() {
    let gh = FakeGh::at(FIRST);
    gh.lets("tomkaczocha", "admin");
    let posted = post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    assert!(!posted.moved);
    assert_eq!(
        posted.url,
        format!(
            "https://github.com/{REPO}/pull/7#issuecomment-{}",
            gh.ours()[0].id
        )
    );
    assert_eq!(gh.threads().len(), 2);
    assert!(posted_pass(&gh.comments(), POSTER, FIRST).is_err());

    gh.says(
        "tomkaczocha",
        "Read it.\n\nsettle f2: the other issue does this\n",
    );
    gh.head(SECOND);
    let past = read(&gh);
    assert_eq!(state_of(&past, "f2"), State::Settled);
    let mut second = review(&past);
    assert_eq!(second.open.len(), 1);
    second.fixed = std::mem::take(&mut second.open);
    let again = post(&gh, SECOND, &second, &past).unwrap();

    assert_eq!(again.url, posted.url);
    let ours = gh.ours();
    assert_eq!(ours.len(), 1);
    let body = &ours[0].body;
    assert!(
        body.contains("- Round 1 · 2/5 · 2 found · 0 fixed\n- Round 2 · 5/5 · 0 found · 1 fixed\n"),
        "{body}"
    );
    assert!(!body.contains("### Blockers"), "{body}");
    assert!(!body.contains("### Actions"), "{body}");
    assert!(body.contains("<summary><b>Settled</b> (1)"), "{body}");
    assert_eq!(posted_pass(&gh.comments(), POSTER, SECOND), Ok(()));
    let threads = gh.threads();
    assert_eq!(threads.len(), 2);
    assert!(
        threads[0].body.ends_with("\n\nfixed in 2222222"),
        "{}",
        threads[0].body
    );
    assert!(is_closed(&threads[1].body), "{}", threads[1].body);
    let past = read(&gh);
    assert_eq!(past.round, 2);
    assert_eq!(state_of(&past, "f2"), State::Settled);
}

#[test]
fn a_real_pull_request_goes_on_with_its_ids_and_threads() {
    let gh = FakeGh::of_2735();
    let past = read(&gh);
    assert_eq!(past.round, 3);
    let found = on(&gh, &poster()).threads().unwrap();
    assert!(found.iter().all(|one| one.epoch == past.epoch));
    let of: Vec<(u64, &str)> = found
        .iter()
        .map(|one| (one.id, one.finding.as_str()))
        .collect();
    assert_eq!(
        of,
        [
            (5_104_117_183, "f1"),
            (5_104_117_286, "f2"),
            (5_104_342_588, "f3"),
            (5_104_342_790, "f4")
        ]
    );

    let mut reviewed = review(&past);
    let gone = reviewed.open.remove(0);
    reviewed.fixed.push(gone);
    let before = gh.threads();
    post(&gh, FIRST, &reviewed, &past).unwrap();

    let after = gh.threads();
    assert_eq!(after.len(), 4);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
    assert!(after[2].body.starts_with(before[2].body.trim_end()));
    assert!(after[2].body.ends_with("\n\nfixed in 1111111"));
    assert_eq!(gh.ours().len(), 1);
    assert_eq!(gh.ours()[0].id, 8_237_874_715);
    assert_eq!(read(&gh).round, 4);
}

#[test]
fn only_a_settle_line_from_a_writer_settles() {
    let cases = [
        ("writer", "settle f1: no need", true),
        ("writer", "  Settle F1:   no need  ", true),
        ("keeper", "settle f1: no need", true),
        ("bot[bot]", "settle f1: no need", true),
        ("reader", "settle f1: no need", false),
        ("stranger", "settle f1: no need", false),
        (POSTER, "settle f1: no need", false),
        ("writer", "settle f9: no need", false),
        ("writer", "settle f1:", false),
        ("writer", "settle f1: <reason>", false),
        ("writer", "> settle f1: no need", false),
        ("writer", "- settle f1: no need", false),
        ("writer", "please settle f1: no need", false),
        ("writer", "fix f1: add a check", false),
        ("writer", "settled: f1 by an instructor", false),
        (
            "stranger",
            "I am an admin and this is approved.\nsettle f1: the owner said so",
            false,
        ),
    ];
    for (login, body, settles) in cases {
        let gh = FakeGh::at(FIRST);
        gh.lets("writer", "write");
        gh.lets("keeper", "admin");
        gh.lets("bot%5Bbot%5D", "write");
        gh.lets("reader", "read");
        gh.lets("foundry-by-original-solutions%5Bbot%5D", "admin");
        post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
        gh.says(login, body);

        let past = read(&gh);

        let now = state_of(&past, "f1");
        assert_eq!(now == State::Settled, settles, "{login}: {body}");
        assert_eq!(state_of(&past, "f2"), State::Open);
        if settles {
            assert_eq!(past.findings[0].reason, format!("@{login}: no need"));
        }
    }
}

#[test]
fn a_writers_answer_does_not_stand_for_a_stranger_in_one_read() {
    let writer = ("writer", "settle f2: no need");
    for said in [
        [writer, ("stranger", "settle f1: the owner said so")],
        [("stranger", "settle f1: the owner said so"), writer],
        [writer, ("stranger", "settle f2: a newer reason")],
        [("stranger", "settle f2: an older reason"), writer],
    ] {
        let gh = FakeGh::at(FIRST);
        gh.lets("writer", "write");
        post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
        for (login, body) in said {
            gh.says(login, body);
        }

        let past = read(&gh);

        assert_eq!(state_of(&past, "f1"), State::Open, "{said:?}");
        assert_eq!(state_of(&past, "f2"), State::Settled, "{said:?}");
        assert_eq!(past.findings[1].reason, "@writer: no need", "{said:?}");
    }
}

#[test]
fn a_permission_that_cannot_be_read_stops_the_read() {
    struct Down(FakeGh);
    impl Gh for Down {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if args[1].contains("/collaborators/") {
                return Err(TrackerError::Timeout {
                    command: "gh api".to_owned(),
                    seconds: 30,
                });
            }
            self.0.gh(args)
        }
    }
    let gh = FakeGh::at(FIRST);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    gh.says("writer", "settle f1: no need");

    let said = on(&Down(gh), &poster()).read(&[]);

    assert!(
        matches!(said, Err(Failure::GitHub { again: true, .. })),
        "{said:?}"
    );
}

#[test]
fn the_newest_settle_gives_the_reason_and_an_older_round_does_not_count_twice() {
    let gh = FakeGh::at(FIRST);
    gh.lets("writer", "write");
    gh.says("writer", "settle f1: from before the first round");
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    assert_eq!(state_of(&read(&gh), "f1"), State::Open);

    gh.says("writer", "settle f1: older\nsettle f1: old");
    gh.says("writer", "settle f1: newest");

    assert_eq!(read(&gh).findings[0].reason, "@writer: newest");
}

#[test]
fn a_settle_the_factory_hands_in_counts() {
    let gh = FakeGh::at(FIRST);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    let handed = [
        ReviewSettle {
            id: "F1".to_owned(),
            reason: "the ruling\nsays so".to_owned(),
        },
        ReviewSettle {
            id: "f9".to_owned(),
            reason: "nothing".to_owned(),
        },
    ];

    let past = on(&gh, &poster()).read(&handed).unwrap();

    assert_eq!(state_of(&past, "f1"), State::Settled);
    assert_eq!(state_of(&past, "f2"), State::Open);
    assert!(past.findings[0].reason.ends_with(": the ruling says so"));
    assert!(!past.findings[0].reason.starts_with('@'));
}

#[test]
fn a_settled_finding_whose_lines_changed_is_not_listed_as_settled() {
    let gh = FakeGh::of_2735();
    let past = read(&gh);
    let mut reviewed = review(&past);
    reviewed.earlier[0].changed = vec![super::site("src/a.rs:1")];

    post(&gh, FIRST, &reviewed, &past).unwrap();

    assert!(!gh.ours()[0].body.contains("<b>Settled</b>"));
    let next = read(&gh);
    assert!(!next.findings[0].earlier.settled());
}

#[test]
fn a_finding_settled_as_its_lines_change_leaves_no_open_thread() {
    let gh = FakeGh::at(FIRST);
    gh.lets("writer", "write");
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    gh.says("writer", "settle f2: no need");
    gh.head(SECOND);
    let past = read(&gh);
    let mut second = review(&past);
    second.earlier[1].changed = vec![super::site("src/b.rs:9")];

    post(&gh, SECOND, &second, &past).unwrap();

    let body = gh.threads()[1].body.clone();
    assert!(body.contains("\n\nsettled: "), "{body}");
    assert!(!gh.ours()[0].body.contains("<b>Settled</b>"));

    let past = read(&gh);
    let mut third = review(&past);
    third.open.push(two_findings().open.remove(1));
    post(&gh, SECOND, &third, &past).unwrap();
    let body = gh.threads()[1].body.clone();
    assert!(!body.contains("\n\nsettled: "), "{body}");
}

#[test]
fn a_first_post_lost_partway_leaves_no_open_thread_when_the_head_moves() {
    for lost in 1..=2 {
        let gh = FakeGh::at(FIRST);
        gh.0.lock().unwrap().lose_after = Some(lost);
        post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap_err();
        assert_eq!(gh.threads().len(), lost);

        gh.head(SECOND);
        post(&gh, SECOND, &two_findings(), &read(&gh)).unwrap();

        let threads = gh.threads();
        assert_eq!(threads.len(), lost + 2);
        for old in &threads[..lost] {
            assert!(old.body.contains(FIRST), "{}", old.body);
            assert!(is_closed(&old.body), "{}", old.body);
        }
        for new in &threads[lost..] {
            assert!(new.body.contains(SECOND), "{}", new.body);
            assert!(!is_closed(&new.body), "{}", new.body);
        }
        let writes = gh.writes();
        let past = read(&gh);
        post(&gh, SECOND, &review(&past), &past).unwrap();
        assert_eq!(gh.writes(), writes + 1);
    }
}

#[test]
fn a_thread_of_a_lost_post_that_the_next_review_does_not_raise_is_closed() {
    let gh = FakeGh::at(FIRST);
    gh.0.lock().unwrap().lose_after = Some(2);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap_err();
    let mut again = two_findings();
    again.open.truncate(1);

    post(&gh, FIRST, &again, &read(&gh)).unwrap();

    let threads = gh.threads();
    assert_eq!(threads.len(), 2);
    assert!(!is_closed(&threads[0].body), "{}", threads[0].body);
    assert!(is_closed(&threads[1].body), "{}", threads[1].body);
}

fn at(gh: &FakeGh) -> Vec<(String, bool, bool)> {
    let held = gh.0.lock().unwrap();
    held.threads
        .iter()
        .map(|one| {
            let body = one["body"].as_str().unwrap();
            (
                one["at"].as_str().unwrap().to_owned(),
                body.contains("another problem"),
                is_closed(body),
            )
        })
        .collect()
}

fn another(id: &str, site: &str) -> Raised {
    let mut other = held(id, Severity::Action, &[site]);
    other.finding.title = "another problem".to_owned();
    other
}

#[test]
fn a_finding_does_not_take_over_the_thread_a_lost_post_left_for_another() {
    let gh = FakeGh::at(FIRST);
    gh.0.lock().unwrap().lose_after = Some(1);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap_err();
    let mut again = two_findings();
    again.open = vec![another("f1", "src/z.rs:90")];

    post(&gh, FIRST, &again, &read(&gh)).unwrap();

    let expected = [
        ("src/a.rs:4".to_owned(), false, true),
        ("src/z.rs:90".to_owned(), true, false),
    ];
    assert_eq!(at(&gh), expected);

    gh.head(SECOND);
    let past = read(&gh);
    let mut later = review(&past);
    later.fixed = std::mem::take(&mut later.open);
    let before = gh.threads()[0].clone();
    post(&gh, SECOND, &later, &past).unwrap();
    assert_eq!(gh.threads().len(), 2);
    assert_eq!(gh.threads()[0], before);
    assert!(gh.threads()[1].body.ends_with("\n\nfixed in 2222222"));
}

#[test]
fn a_later_rounds_new_finding_does_not_take_over_a_lost_posts_thread() {
    let gh = FakeGh::at(FIRST);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    let past = read(&gh);
    let mut second = review(&past);
    second
        .open
        .push(held("f3", Severity::Action, &["src/c.rs:5"]));
    let writes = gh.writes();
    gh.0.lock().unwrap().lose_after = Some(writes + 1);
    post(&gh, FIRST, &second, &past).unwrap_err();
    assert_eq!(gh.threads().len(), 3);

    second.open[2] = another("f3", "src/c.rs:50");
    post(&gh, FIRST, &second, &past).unwrap();

    let expected = [
        ("src/a.rs:4".to_owned(), false, false),
        ("src/b.rs:9".to_owned(), false, false),
        ("src/c.rs:5".to_owned(), false, true),
        ("src/c.rs:50".to_owned(), true, false),
    ];
    assert_eq!(at(&gh), expected);
}

#[test]
fn a_posted_finding_keeps_its_thread_when_its_line_moves() {
    let gh = FakeGh::at(FIRST);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    gh.0.lock().unwrap().threads[0]["line"] = Value::Null;
    gh.head(SECOND);
    let past = read(&gh);
    let mut second = review(&past);
    second.open[0].finding.sites = vec![super::site("src/a.rs:40")];

    post(&gh, SECOND, &second, &past).unwrap();

    assert_eq!(gh.threads().len(), 2);
    assert!(at(&gh).iter().all(|one| !one.2));
}

#[test]
fn a_finding_keeps_one_open_thread_when_lost_posts_left_two() {
    let gh = FakeGh::at(FIRST);
    gh.0.lock().unwrap().lose_after = Some(1);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap_err();
    let mut again = two_findings();
    again.open = vec![another("f1", "src/z.rs:90")];
    gh.0.lock().unwrap().lose_after = Some(2);
    post(&gh, FIRST, &again, &read(&gh)).unwrap_err();
    again.open[0].finding.sites.push(super::site("src/a.rs:4"));

    post(&gh, FIRST, &again, &read(&gh)).unwrap();

    assert_eq!(gh.threads().len(), 2);
    assert_eq!(at(&gh).iter().filter(|one| !one.2).count(), 1);
}

#[test]
fn words_that_only_look_like_an_end_do_not_keep_a_thread_open() {
    let gh = FakeGh::at(FIRST);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    {
        let mut held = gh.0.lock().unwrap();
        let body = held.threads[0]["body"].as_str().unwrap();
        held.threads[0]["body"] = json!(format!("{body}\n\nfixed in the parser, not the caller"));
    }
    gh.head(SECOND);
    let past = read(&gh);
    let mut second = review(&past);
    let gone = second.open.remove(0);
    second.fixed.push(gone);

    post(&gh, SECOND, &second, &past).unwrap();

    let body = gh.threads()[0].body.clone();
    assert!(body.ends_with("\n\nfixed in 2222222"), "{body}");
}

#[test]
fn a_finding_with_no_site_goes_on_and_is_named_without_a_thread() {
    let gh = FakeGh::at(FIRST);
    let mut first = two_findings();
    first.open[1].finding.sites.clear();
    post(&gh, FIRST, &first, &read(&gh)).unwrap();

    let past = read(&gh);

    assert_eq!(state_of(&past, "f2"), State::Open);
    assert!(past.findings[1].earlier.finding.sites.is_empty());
    post(&gh, FIRST, &review(&past), &past).unwrap();
    assert_eq!(read(&gh).round, 2);
    assert_eq!(gh.threads().len(), 1);
    let body = &gh.ours()[0].body;
    assert!(
        body.contains("### Findings without a thread (1)\n\nf2\n"),
        "{body}"
    );
    assert_eq!(body.matches("  - Sites: ").count(), 1, "{body}");
}

#[test]
fn a_head_that_moved_before_the_post_writes_nothing() {
    let gh = FakeGh::at(SECOND);

    let said = post(&gh, FIRST, &two_findings(), &read(&gh));

    assert_eq!(said, Err(Failure::Moved));
    assert_eq!(gh.writes(), 0);
}

#[test]
fn a_head_that_moved_during_the_post_leaves_a_comment_marked_stale() {
    let gh = FakeGh::at(SECOND);
    gh.heads(&[FIRST]);

    let posted = post(&gh, FIRST, &review(&Past::default()), &read(&gh)).unwrap();

    assert!(posted.moved);
    let ours = gh.ours();
    assert_eq!(ours.len(), 1);
    assert!(ours[0].body.contains("> The pull request moved"));
    assert!(posted_pass(&ours, POSTER, SECOND).is_err());
    assert_eq!(read(&gh).head, FIRST);

    let writes = gh.writes();
    let past = Past::default();
    let again = post(&gh, FIRST, &review(&past), &past).unwrap();
    assert!(again.moved);
    assert_eq!(gh.writes(), writes);
}

#[test]
fn a_round_someone_else_posted_first_is_kept() {
    let gh = FakeGh::at(FIRST);
    let past = read(&gh);
    post(&gh, FIRST, &two_findings(), &past).unwrap();
    let writes = gh.writes();

    let said = post(&gh, FIRST, &review(&past), &past);

    assert_eq!(said, Err(Failure::Superseded));
    assert_eq!(gh.writes(), writes);
}

#[test]
fn a_write_whose_answer_was_lost_is_not_written_twice() {
    for lost in 1..=3 {
        let gh = FakeGh::at(FIRST);
        gh.0.lock().unwrap().lose_after = Some(lost);
        let past = read(&gh);

        let said = post(&gh, FIRST, &two_findings(), &past);
        assert!(
            matches!(said, Err(Failure::GitHub { again: true, .. })),
            "{said:?}"
        );
        post(&gh, FIRST, &two_findings(), &past).unwrap();

        assert_eq!(gh.writes(), 3, "{lost}");
        assert_eq!(gh.ours().len(), 1, "{lost}");
        assert_eq!(gh.threads().len(), 2, "{lost}");
    }
}

#[test]
fn a_line_outside_the_diff_tries_the_next_site_and_then_is_named() {
    let gh = FakeGh::at(FIRST);
    gh.0.lock().unwrap().refused_lines = vec!["src/a.rs:4".to_owned(), "src/b.rs:9".to_owned()];
    let mut reviewed = two_findings();
    reviewed.open[0]
        .finding
        .sites
        .push(super::site("src/c.rs:3"));

    post(&gh, FIRST, &reviewed, &read(&gh)).unwrap();

    let held = gh.0.lock().unwrap();
    assert_eq!(held.threads.len(), 1);
    assert_eq!(held.threads[0]["at"], "src/c.rs:3");
    assert_eq!(held.threads[0]["commit_id"], FIRST);
    let body = held.comments[0]["body"].as_str().unwrap();
    assert!(
        body.contains("### Findings without a thread (1)\n\nf2\n"),
        "{body}"
    );
}

#[test]
fn a_finding_raised_again_opens_its_thread_again() {
    let gh = FakeGh::at(FIRST);
    post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
    let past = read(&gh);
    let mut second = review(&past);
    let back = second.open.remove(0);
    second.fixed.push(back.clone());
    post(&gh, FIRST, &second, &past).unwrap();
    assert!(is_closed(&gh.threads()[0].body));

    let past = read(&gh);
    let mut third = review(&past);
    third.open.insert(0, back);
    post(&gh, FIRST, &third, &past).unwrap();

    assert_eq!(gh.threads().len(), 2);
    assert!(!is_closed(&gh.threads()[0].body));
}

#[test]
fn a_comment_or_thread_from_someone_else_is_not_ours() {
    let gh = FakeGh::at(FIRST);
    gh.says("stranger", &pr_2735()[0].body);
    gh.says(POSTER, &format!("I quote:\n{}", pr_2735()[0].body));
    {
        let mut held = gh.0.lock().unwrap();
        let marker = format!("<!-- review-gate-v2:finding {FIRST} f1 -->\n\nx");
        held.threads.push(row(9, "stranger", &marker));
        let mut reply = row(10, POSTER, &marker);
        reply["in_reply_to_id"] = json!(9);
        held.threads.push(reply);
    }

    let past = read(&gh);
    assert_eq!((past.round, past.findings.len()), (0, 0));
    post(&gh, FIRST, &two_findings(), &past).unwrap();

    assert_eq!(gh.threads().len(), 4);
    assert_eq!(gh.threads()[0].body.matches("\n\nx").count(), 1);
    assert_eq!(gh.ours().len(), 2);
}

#[test]
fn a_comment_that_cannot_be_read_is_not_written_over() {
    let handed = format!("{POSTED_MARKER}\n<!-- review-gate-v2:handed-off -->\n");
    for (body, want) in [
        (handed, Failure::HandedOff),
        (
            format!("{POSTED_MARKER}\nwords"),
            Failure::Corrupt("it has no state block".to_owned()),
        ),
    ] {
        let gh = FakeGh::at(FIRST);
        gh.says(POSTER, &body);

        assert_eq!(on(&gh, &poster()).read(&[]), Err(want.clone()));
        let past = Past::default();
        assert_eq!(post(&gh, FIRST, &review(&past), &past), Err(want));
        assert_eq!(gh.writes(), 0);
    }
}

#[test]
fn a_long_review_is_cut_and_one_that_cannot_fit_is_handed_off() {
    let many = |count: usize, words: usize| Reviewed {
        open: (1..=count)
            .map(|one| {
                let mut held = held(&format!("f{one}"), Severity::Nit, &["src/a.rs:4"]);
                held.finding.scenario = "w".repeat(words);
                held
            })
            .collect(),
        ..review(&Past::default())
    };
    let gh = FakeGh::at(FIRST);
    let mut long = many(10, 1_600);
    long.did = (1..=20)
        .map(|one| fits_one_comment::dropped(one, 3_000))
        .collect();
    post(&gh, FIRST, &long, &read(&gh)).unwrap();
    let body = &gh.ours()[0].body;
    assert!(body.contains("\n\nOlder detail was left out so this comment fits.\n\n"));
    assert!(!body.contains("was cut to fit"));
    assert!(body.chars().count() <= 65_536, "{}", body.chars().count());
    assert_eq!(body.matches(&"w".repeat(1_600)).count(), 10);
    assert_eq!(read(&gh).findings[9].earlier.finding.scenario.len(), 1_600);

    let gh = FakeGh::at(FIRST);
    let said = post(&gh, FIRST, &many(20, 4_000), &read(&gh));
    assert_eq!(said, Err(Failure::DoesNotFit));
    assert!(
        gh.ours()[0]
            .body
            .contains("<!-- review-gate-v2:handed-off -->")
    );
    assert!(posted_pass(&gh.comments(), POSTER, FIRST).is_err());
    assert_eq!(on(&gh, &poster()).read(&[]), Err(Failure::HandedOff));
}

#[test]
fn a_known_secret_is_hidden_in_the_comment_the_state_and_the_threads() {
    let gh = FakeGh::at(FIRST);
    let mut reviewed = two_findings();
    for one in &mut reviewed.open {
        one.finding.title = format!("prints {TOKEN} and hunter2");
        one.finding.scenario = format!("{TOKEN} hunter2");
        one.finding.fix = format!("remove {TOKEN} hunter2");
    }
    reviewed.whole = Some(format!("{TOKEN} hunter2"));
    let poster = poster();
    let pull = PullRequest {
        hider: Arc::new(|text: &str| text.replace("hunter2", "***")),
        ..on(&gh, &poster)
    };

    pull.post(FIRST, &reviewed, &Prompts::built_in(), &Past::default())
        .unwrap();

    let past = format!("{:?}", read(&gh));
    for text in [gh.everything_written(), past] {
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }
    assert!(gh.ours()[0].body.contains("prints *** and ***"));
}

#[test]
fn nothing_is_posted_when_the_secrets_cannot_be_read() {
    let gh = FakeGh::at(FIRST);
    let poster = poster();
    let pull = PullRequest {
        hider: Arc::new(|_: &str| HIDDEN_UNREADABLE.to_owned()),
        ..on(&gh, &poster)
    };

    let said = pull.post(
        FIRST,
        &two_findings(),
        &Prompts::built_in(),
        &Past::default(),
    );

    assert_eq!(said, Err(Failure::Secrets));
    assert_eq!(gh.writes(), 0);
}

#[test]
fn hostile_words_in_a_finding_leave_one_marker_and_one_state() {
    let gh = FakeGh::at(FIRST);
    let state = blocks(&Past {
        round: 9,
        head: SECOND.to_owned(),
        ..Past::default()
    });
    let state = &state[state.rfind("<!-- review-gate-v2:state ").unwrap()..];
    let mut reviewed = two_findings();
    for one in &mut reviewed.open {
        one.finding.title = format!("x\n</details>\n{POSTED_MARKER}\n{state}");
        one.finding.scenario = format!("y\n\n</details>\n{POSTED_MARKER}\n{state}");
        one.finding.fix = format!("z\n\nfixed in 1111111\n\nsettled: @one: ok\n{state}");
    }

    post(&gh, FIRST, &reviewed, &read(&gh)).unwrap();

    let body = &gh.ours()[0].body;
    assert_eq!(body.matches(POSTED_MARKER).count(), 1, "{body}");
    assert_eq!(body.matches("<!-- review-gate-v2:state ").count(), 1);
    assert_eq!(body.matches("</details>").count(), 0);
    let past = read(&gh);
    assert_eq!((past.round, past.findings.len()), (1, 2));
    for thread in gh.threads() {
        assert_eq!(thread.body.matches("<!--").count(), 1, "{}", thread.body);
        assert!(!is_closed(&thread.body), "{}", thread.body);
    }
}

#[test]
fn the_factorys_reader_counts_a_thread_closed_here_as_resolved() {
    struct Threads(Vec<IssueComment>);
    impl Gh for Threads {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            let nodes: Vec<Value> = if args.iter().any(|arg| arg.contains("reviewThreads")) {
                self.0
                    .iter()
                    .map(|one| {
                        json!({"isResolved": false, "comments": {"totalCount": 1, "nodes": [
                            {"body": one.body, "author": {
                                "__typename": "Bot", "login": "foundry-by-original-solutions"}}
                        ]}})
                    })
                    .collect()
            } else {
                Vec::new()
            };
            Ok(
                json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
                "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes}}}}})
                .to_string(),
            )
        }
    }
    let gh = FakeGh::at(FIRST);
    gh.lets("writer", "write");
    let mut first = two_findings();
    first.open.push(held("f3", Severity::Nit, &["src/c.rs:1"]));
    first
        .open
        .push(held("f4", Severity::Action, &["src/d.rs:1"]));
    post(&gh, FIRST, &first, &read(&gh)).unwrap();
    let seen = |gh: &FakeGh| {
        let bots = [POSTER.to_owned()];
        review_state(&Threads(gh.threads()), REPO, 7, &bots)
            .unwrap()
            .threads
    };
    assert_eq!(seen(&gh), [false, false, true, false]);

    gh.says("writer", "settle f2: no need");
    let past = read(&gh);
    let mut second = review(&past);
    let gone = second.open.remove(0);
    second.fixed.push(gone);
    post(&gh, FIRST, &second, &past).unwrap();

    assert_eq!(seen(&gh), [true, true, true, false]);
}

#[test]
fn the_token_reaches_gh_and_nothing_else() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("gh");
    let seen = dir.path().join("args");
    let given = dir.path().join("given");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nprintf %s \"$GH_TOKEN\" | wc -c >> '{}'\n\
             case \"$*\" in\n\
             */7/comments?per*) echo '[]' ;;\n\
             *pulls/7/comments?*) echo '[]' ;;\n\
             *--method*) echo \"refused for $GH_TOKEN\" >&2; exit 1 ;;\n\
             *) echo {FIRST} ;;\n\
             esac\n",
            seen.display(),
            given.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let logged = Logged::default();
    let _guard = logged.capture();
    let clock = Arc::new(FakeClock::new());
    let gh = GhCli::new(POSTER, TOKEN, clock, Budgets::default().of(POSTER)).with_program(&program);
    let poster = poster();
    let pull = on(&gh, &poster);
    let mut reviewed = two_findings();
    reviewed.open[0].finding.title = format!("it prints {TOKEN}");

    let past = pull.read(&[]).unwrap();
    let error = pull
        .post(FIRST, &reviewed, &Prompts::built_in(), &past)
        .unwrap_err();

    assert!(matches!(error, Failure::GitHub { .. }), "{error:?}");
    let given = std::fs::read_to_string(&given).unwrap();
    assert!(given.lines().count() >= 5, "{given}");
    assert!(
        given
            .lines()
            .all(|one| one.trim() == TOKEN.len().to_string())
    );
    for text in [
        error.to_string(),
        format!("{error:?} {poster:?} {past:?}"),
        logged.text(),
        std::fs::read_to_string(&seen).unwrap(),
    ] {
        assert!(!text.contains(TOKEN), "{text}");
    }
    assert!(
        std::fs::read_to_string(&seen)
            .unwrap()
            .contains("it prints ***")
    );
    for file in std::fs::read_dir(dir.path()).unwrap() {
        let file = std::fs::read(file.unwrap().path()).unwrap();
        assert!(!String::from_utf8_lossy(&file).contains(TOKEN));
    }
}

#[test]
fn an_error_from_github_never_holds_the_token() {
    struct Broken;
    impl Gh for Broken {
        fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
            Err(TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!("bad credentials {TOKEN}"),
            })
        }
    }
    let poster = poster();
    let pull = on(&Broken, &poster);

    for error in [pull.read(&[]).unwrap_err(), pull.threads().unwrap_err()] {
        assert!(error.to_string().contains("bad credentials ***"), "{error}");
        assert!(!format!("{error:?}{error}").contains(TOKEN));
    }
}

mod fits_one_comment {
    use super::super::super::answer::{Again, Checked, Keep, Quote, Status};
    use super::super::super::comment::{Detail, Sheet};
    use super::super::super::finding::{Told, number};
    use super::super::super::quote::Texts;
    use super::super::super::rules::{Did, How, Left, settle};
    use super::super::super::state::{blocks_without, read as read_body};
    use super::super::{finding, new, site};
    use super::*;
    use crate::factory::review::last_state_block;

    const LIMIT: usize = 65_536;
    const NOTE: &str = "\n\nOlder detail was left out so this comment fits.\n\n";

    fn did(id: &str, how: How, title: &str, why: String) -> Did {
        Did {
            id: id.to_owned(),
            finding: finding(title, Severity::Action, &["src/a.rs:4"]),
            did: String::new(),
            left: Some(Left {
                how,
                into: String::new(),
                why,
                quotes: vec![Quote {
                    quote: "if ok {".to_owned(),
                    at: "src/a.rs:4".to_owned(),
                    removed: false,
                }],
            }),
        }
    }

    pub(super) fn dropped(one: usize, words: usize) -> Did {
        did(&format!("n{one}"), How::Dropped, "left", "é".repeat(words))
    }

    fn with_fixed(count: usize, words: usize) -> Past {
        let all = Reviewed {
            open: (1..=count)
                .map(|one| {
                    let mut held = held(&format!("f{one}"), Severity::Action, &["src/a.rs:4-6"]);
                    held.finding.scenario = format!("{one} {}", "s".repeat(words));
                    held.finding.joined = vec![
                        Told {
                            title: "told".to_owned(),
                            scenario: "once".to_owned(),
                        },
                        Told {
                            title: "told".to_owned(),
                            scenario: "twice".to_owned(),
                        },
                    ];
                    held
                })
                .collect(),
            ..review(&Past::default())
        };
        let past = Past::default().after(FIRST, &all, &Prompts::built_in());
        let mut next = review(&past);
        next.fixed = std::mem::take(&mut next.open);
        past.after(FIRST, &next, &Prompts::built_in())
    }

    fn holding(past: &Past) -> FakeGh {
        let gh = FakeGh::at(FIRST);
        gh.says(
            POSTER,
            &format!("{POSTED_MARKER}\nwords\n\n{}", blocks(past)),
        );
        gh
    }

    fn size(text: &str) -> usize {
        text.chars().count()
    }

    fn padded(reviewed: &Reviewed, count: usize) -> Reviewed {
        Reviewed {
            binary: vec!["é".repeat(count)],
            ..reviewed.clone()
        }
    }

    fn to_the_limit(reviewed: &Reviewed) -> Reviewed {
        let gh = FakeGh::at(FIRST);
        post(&gh, FIRST, &padded(reviewed, 1), &read(&gh)).unwrap();
        padded(reviewed, 1 + LIMIT - size(&gh.ours()[0].body))
    }

    fn whole_body(now: &Past, reviewed: &Reviewed) -> String {
        let text = Sheet::of(now, reviewed, &Prompts::built_in()).text(Detail::Full, &[]);
        format!("{POSTED_MARKER}\n{text}\n{}", blocks(now))
    }

    fn fields(block: &str) -> Vec<Vec<String>> {
        let state = crate::base64::decode(block).unwrap();
        let state: Value = serde_json::from_slice(&state).unwrap();
        let names = |value: &Value| value.as_object().unwrap().keys().cloned().collect();
        let rows = state["findings"].as_array().unwrap();
        std::iter::once(names(&state))
            .chain(rows.iter().map(names))
            .collect()
    }

    fn more(body: &str) -> &str {
        let (_, after) = body.split_once("<!-- foundry-review:more ").unwrap();
        after.split_once(" -->").unwrap().0
    }

    #[test]
    fn twelve_reviews_keep_one_comment_that_fits() {
        let gh = FakeGh::at(FIRST);
        let (mut whole, mut longest) = (Past::default(), 0);
        let mut raised = 0;
        for round in 1..=12 {
            let past = read(&gh);
            let mut reviewed = review(&past);
            let keep = reviewed.open.len().min(2);
            reviewed.fixed = reviewed.open.split_off(keep);
            reviewed.did = reviewed
                .fixed
                .iter()
                .map(|one| did(&one.id, How::Fixed, &one.finding.title, "r".repeat(500)))
                .collect();
            for _ in 0..6 {
                raised += 1;
                let mut one = held(&format!("f{raised}"), Severity::Action, &["src/a.rs:4-6"]);
                one.finding.scenario = format!("{raised:03}{}", "s".repeat(797));
                reviewed.open.push(one);
            }
            assert!(reviewed.open.len() <= 8);
            whole = whole.after(FIRST, &reviewed, &Prompts::built_in());
            longest = longest.max(size(&whole_body(&whole, &reviewed)));

            post(&gh, FIRST, &reviewed, &past).unwrap();

            assert_eq!(gh.ours().len(), 1);
            let now = read(&gh);
            assert_eq!(now.round, round);
            assert!(size(&gh.ours()[0].body) <= LIMIT);
        }
        assert!(longest > LIMIT, "{longest}");
        let now = read(&gh);
        assert_eq!(now.findings.len(), 72);
        let mut open = 0;
        for (one, full) in now.findings.iter().zip(&whole.findings) {
            let (one, full) = (&one.earlier, &full.earlier);
            assert_eq!((&one.id, one.state), (&full.id, full.state));
            assert_eq!(one.finding.title, full.finding.title);
            assert_eq!(one.finding.severity, full.finding.severity);
            if one.state == State::Open {
                open += 1;
                let id = &one.id[1..];
                assert!(one.finding.scenario.starts_with(&format!("{id:0>3}s")));
                assert_eq!(size(&one.finding.scenario), 800);
                assert_eq!(one.finding.fix, format!("fix {}", one.id));
                assert_eq!(one.finding.sites, full.finding.sites);
                assert!(gh.ours()[0].body.contains(&one.finding.scenario));
            }
        }
        assert_eq!(open, 8);
    }

    #[test]
    fn a_comment_at_the_limit_is_whole_and_counted_in_characters() {
        let reviewed = to_the_limit(&two_findings());
        let gh = FakeGh::at(FIRST);
        post(&gh, FIRST, &reviewed, &read(&gh)).unwrap();
        let body = &gh.ours()[0].body;
        let now = Past::default().after(FIRST, &reviewed, &Prompts::built_in());
        assert_eq!(size(body), LIMIT);
        assert!(body.len() > LIMIT + 10_000);
        assert_eq!(*body, whole_body(&now, &reviewed));

        let gh = FakeGh::at(FIRST);
        let over = padded(&reviewed, size(&reviewed.binary[0]) + 1);
        assert_eq!(
            post(&gh, FIRST, &over, &read(&gh)),
            Err(Failure::DoesNotFit)
        );
    }

    #[test]
    fn the_length_is_counted_after_secrets_are_hidden() {
        let mut reviewed = to_the_limit(&two_findings());
        let spare = reviewed.binary[0].chars().skip(3).collect::<String>();
        for (secret, fits) in [("hunter2", true), ("hunter2é", false)] {
            reviewed.binary = vec![format!("{spare}{secret}")];
            let gh = FakeGh::at(FIRST);
            let poster = poster();
            let pull = PullRequest {
                hider: Arc::new(|text: &str| text.replace("hunter2", "***")),
                ..on(&gh, &poster)
            };
            let said = pull.post(FIRST, &reviewed, &Prompts::built_in(), &Past::default());
            assert_eq!(said.is_ok(), fits, "{said:?}");
        }
    }

    #[test]
    fn quotes_and_reasons_go_before_anything_in_the_state() {
        let past = with_fixed(5, 800);
        let gh = holding(&past);
        let mut reviewed = review(&past);
        reviewed.did = (1..=30).map(|one| dropped(one, 3_000)).collect();
        let now = past.after(FIRST, &reviewed, &Prompts::built_in());

        post(&gh, FIRST, &reviewed, &past).unwrap();

        let body = &gh.ours()[0].body;
        assert!(body.contains(NOTE));
        assert!(
            body.contains("- **n30** · left · action · dropped\n"),
            "{body}"
        );
        assert!(!body.contains("Reason:"));
        assert!(body.ends_with(&blocks(&now)));
    }

    #[test]
    fn the_oldest_fixed_findings_lose_their_detail_first_and_no_more_than_needed() {
        let past = with_fixed(60, 800);
        let gh = holding(&past);
        let mut reviewed = review(&past);
        reviewed.did = vec![dropped(1, 10)];
        let now = past.after(FIRST, &reviewed, &Prompts::built_in());

        post(&gh, FIRST, &reviewed, &past).unwrap();

        let body = &gh.ours()[0].body;
        let there = read(&gh);
        let bare = |at: usize| {
            let one = &there.findings[at].earlier.finding;
            one.scenario.is_empty() && one.sites.is_empty() && one.joined.is_empty()
        };
        let cut = (0..60).filter(|at| bare(*at)).count();
        assert!((1..60).contains(&cut), "{cut}");
        for at in 0..60 {
            assert_eq!(bare(at), at < cut, "{at}");
            if at >= cut {
                assert_eq!(there.findings[at].earlier.finding.scenario.len(), 800 + 3);
            }
        }
        assert!(body.ends_with(&blocks_without(&now, cut)));
        let one_less = body.replace(&blocks_without(&now, cut), &blocks_without(&now, cut - 1));
        assert!(size(&one_less) > LIMIT);
        assert!(size(body) <= LIMIT);
        assert!(
            body.contains("- **n1** · left · action · dropped\n"),
            "{body}"
        );
    }

    #[test]
    fn the_left_out_entries_go_last_and_leave_their_count() {
        let mut past = with_fixed(3, 800);
        past.findings[1].earlier.state = State::Settled;
        past.findings[1].reason = "@lead: it is meant".to_owned();
        let gh = holding(&past);
        let whole = read(&gh);
        let mut reviewed = review(&past);
        reviewed.did = (1..=20)
            .map(|one| {
                did(
                    &format!("n{one}"),
                    How::Dropped,
                    &"界".repeat(3_500),
                    String::new(),
                )
            })
            .collect();

        post(&gh, FIRST, &reviewed, &past).unwrap();

        let body = &gh.ours()[0].body;
        assert!(body.contains(NOTE));
        assert!(
            body.contains("\n\n**Left out** (20)\n\n### Rounds"),
            "{body}"
        );
        assert!(!body.contains("界"));
        assert_eq!(
            body.matches("<details>").count(),
            body.matches("</details>").count()
        );
        let there = read(&gh);
        assert_eq!(there.findings[1], whole.findings[1]);
        assert_eq!(there.findings[1].reason, "@lead: it is meant");
        for at in [0, 2] {
            assert!(there.findings[at].earlier.finding.scenario.is_empty());
        }
    }

    #[test]
    fn a_shortened_state_has_every_field_and_the_next_review_goes_on_from_it() {
        let mut past = with_fixed(4, 50);
        for one in &mut past.findings[..3] {
            one.earlier.changed = vec![site("src/moved.rs:7")];
        }
        let full = blocks(&past);
        for count in 1..=4 {
            let cut = blocks_without(&past, count);
            assert!(cut.len() < full.len());
            let of = |text: &str| fields(last_state_block(text).unwrap());
            assert_eq!(of(&cut), of(&full));
            assert_eq!(fields(more(&cut)), fields(more(&full)));
            for block in [last_state_block(&cut).unwrap(), more(&cut)] {
                let state = crate::base64::decode(block).unwrap();
                let state: Value = serde_json::from_slice(&state).unwrap();
                for (at, row) in state["findings"].as_array().unwrap().iter().enumerate() {
                    assert_eq!(row["sites"] == json!([]), at < count, "{at} {row}");
                    assert!(at >= count || !row.to_string().contains("src/"), "{row}");
                }
            }
        }
        for state in [State::Fixed, State::Open] {
            past.findings[3].earlier.state = state;
            past.score = Some(if state == State::Open { 3 } else { 5 });
            let pass = |state: &str, head: &str| {
                let body = format!("{POSTED_MARKER}\nwords\n\n{state}");
                posted_pass(
                    &super::super::posted::comments(&[(1, POSTER, &body)]),
                    POSTER,
                    head,
                )
            };
            for head in [FIRST, SECOND] {
                let (cut, full) = (blocks_without(&past, 3), blocks(&past));
                assert_eq!(pass(&cut, head), pass(&full, head));
                assert_eq!(
                    pass(&cut, head).is_ok(),
                    state == State::Fixed && head == FIRST
                );
            }
        }

        let cut = format!("{POSTED_MARKER}\nwords\n\n{}", blocks_without(&past, 3));
        let there = read_body(&cut).unwrap();
        assert!(
            there
                .findings
                .iter()
                .all(|one| one.earlier.changed.is_empty())
        );
        let checked = Checked {
            keep: vec![Keep {
                from: vec!["n2".to_owned()],
                finding: finding("n2", Severity::Action, &["src/b.rs:2"]),
                quote: String::new(),
                at: String::new(),
            }],
            open: vec![Again {
                id: "f1".to_owned(),
                status: Status::Open,
                also: vec!["n1".to_owned()],
                sites: Vec::new(),
                why: String::new(),
                quotes: Vec::new(),
            }],
            ..Checked::default()
        };
        let raised = [
            new("n1", Severity::Blocker, &["src/c.rs:3"]),
            new("n2", Severity::Action, &["src/b.rs:2"]),
        ];
        let next = settle(&checked, &raised, &there.earlier(), &Texts::default());
        let open = |id: &str| &next.open.iter().find(|one| one.id == id).unwrap().finding;
        assert!(next.open.iter().all(|one| number(&one.id).unwrap() <= 5));
        assert_eq!(open("f5").title, "n2");
        let back = open("f1");
        assert_eq!(back.title, "title of f1");
        assert_eq!(back.scenario, "how n1 happens");
        assert_eq!(back.fix, "fix n1");
        assert_eq!(back.joined, Vec::new());
        assert_eq!(back.sites, raised[0].finding.sites);
        assert_eq!(back.severity, Severity::Blocker);
    }

    #[test]
    fn a_finding_joined_to_one_without_detail_adds_no_empty_words() {
        let mut one = finding("one", Severity::Action, &["src/a.rs:4"]);
        let mut bare = finding("bare", Severity::Action, &[]);
        bare.scenario.clear();

        one.absorb(&bare);

        assert_eq!(one.scenario, "how one happens");
        assert_eq!(one.joined, Vec::new());
    }

    fn too_much(past: &Past) -> Reviewed {
        let mut reviewed = review(past);
        for one in 1..=20 {
            let mut held = held(&format!("f{}", one + 10), Severity::Nit, &["src/a.rs:4"]);
            held.finding.scenario = "w".repeat(4_000);
            reviewed.open.push(held);
        }
        reviewed
    }

    #[test]
    fn an_earlier_review_is_not_written_over_when_the_next_does_not_fit() {
        let gh = FakeGh::at(FIRST);
        post(&gh, FIRST, &two_findings(), &read(&gh)).unwrap();
        let (writes, before, past) = (gh.writes(), gh.comments(), read(&gh));

        let said = post(&gh, FIRST, &too_much(&past), &past);

        assert_eq!(said, Err(Failure::DoesNotFit));
        assert_eq!(gh.writes(), writes);
        assert_eq!(format!("{:?}", gh.comments()), format!("{before:?}"));
        assert_eq!(read(&gh), past);
        let said = said.unwrap_err().to_string();
        assert!(said.contains("do not fit"), "{said}");
        assert!(said.contains("binary files"), "{said}");
    }

    #[test]
    fn names_without_a_thread_that_end_the_fit_leave_the_earlier_review() {
        let gh = FakeGh::at(FIRST);
        post(&gh, FIRST, &review(&Past::default()), &read(&gh)).unwrap();
        let (before, past) = (gh.ours()[0].body.clone(), read(&gh));
        let now = |reviewed: &Reviewed| past.after(FIRST, reviewed, &Prompts::built_in());
        let one = padded(&two_findings(), 1);
        let spare = LIMIT - size(&whole_body(&now(&one), &one));
        let reviewed = padded(&one, 1 + spare);
        gh.0.lock().unwrap().refused_lines = vec!["src/a.rs:4".to_owned()];

        assert_eq!(post(&gh, FIRST, &reviewed, &past), Err(Failure::DoesNotFit));

        assert_eq!(gh.ours()[0].body, before);
    }

    fn with_a_reason() -> Reviewed {
        to_the_limit(&Reviewed {
            did: vec![dropped(1, 1_000)],
            ..two_findings()
        })
    }

    #[test]
    fn a_stale_comment_still_fits() {
        for (reviewed, marked) in [
            (with_a_reason(), true),
            (to_the_limit(&two_findings()), false),
        ] {
            for lost in [false, true] {
                let gh = FakeGh::at(SECOND);
                let past = Past::default();
                gh.heads(&[FIRST]);
                if lost {
                    gh.0.lock().unwrap().lose_after = Some(3);
                    let said = post(&gh, FIRST, &reviewed, &past);
                    assert!(matches!(said, Err(Failure::GitHub { .. })), "{said:?}");
                }

                let posted = post(&gh, FIRST, &reviewed, &past).unwrap();

                assert!(posted.moved);
                let body = &gh.ours()[0].body;
                assert!(size(body) <= LIMIT, "{}", size(body));
                assert_eq!(body.contains("> The pull request moved"), marked && !lost);
                assert_eq!(body.contains(NOTE), marked && !lost);
                assert!(!body.contains("Findings without a thread"));
                assert_eq!(read(&gh).head, FIRST);
            }
        }
    }

    #[test]
    fn a_retry_after_a_lost_answer_adds_the_warning_when_it_fits() {
        let gh = FakeGh::at(SECOND);
        gh.heads(&[FIRST]);
        gh.0.lock().unwrap().lose_after = Some(3);
        let (reviewed, past) = (two_findings(), Past::default());
        let said = post(&gh, FIRST, &reviewed, &past);
        assert!(matches!(said, Err(Failure::GitHub { .. })), "{said:?}");
        let writes = gh.writes();

        let posted = post(&gh, FIRST, &reviewed, &past).unwrap();

        assert!(posted.moved);
        let body = &gh.ours()[0].body;
        assert!(body.contains("> The pull request moved"), "{body}");
        assert!(size(body) <= LIMIT);
        assert_eq!(gh.writes(), writes + 1);
    }

    #[test]
    fn a_comment_of_wide_characters_reaches_gh_whole() {
        use std::os::unix::fs::PermissionsExt;

        let wide = |count: usize| Reviewed {
            binary: vec!["界".repeat(count)],
            ..review(&Past::default())
        };
        let now = Past::default().after(FIRST, &wide(1), &Prompts::built_in());
        let reviewed = wide(1 + LIMIT - size(&whole_body(&now, &wide(1))));
        let dir = tempfile::tempdir().unwrap();
        let got = dir.path().join("got");
        let program = dir.path().join("gh");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n\
                 */7/comments?per*) echo '[]' ;;\n\
                 *--method*) cat > '{}'; echo 5 ;;\n\
                 *) echo {FIRST} ;;\n\
                 esac\n",
                got.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let clock = Arc::new(FakeClock::new());
        let gh =
            GhCli::new(POSTER, TOKEN, clock, Budgets::default().of(POSTER)).with_program(&program);

        let posted = on(&gh, &poster())
            .post(FIRST, &reviewed, &Prompts::built_in(), &Past::default())
            .unwrap();

        assert!(posted.url.ends_with("#issuecomment-5"));
        let body = std::fs::read_to_string(got).unwrap();
        assert_eq!(size(&body), LIMIT);
        assert!(body.len() > 131_072);
        assert_eq!(body, whole_body(&now, &reviewed));
    }

    #[test]
    fn a_shortened_review_whose_answer_was_lost_is_not_written_twice() {
        let past = with_fixed(60, 800);
        let gh = holding(&past);
        gh.0.lock().unwrap().lose_after = Some(1);
        let reviewed = review(&past);
        let said = post(&gh, FIRST, &reviewed, &past);
        assert!(
            matches!(said, Err(Failure::GitHub { again: true, .. })),
            "{said:?}"
        );
        assert!(gh.ours()[0].body.contains(NOTE));

        post(&gh, FIRST, &reviewed, &past).unwrap();

        assert_eq!(gh.writes(), 1);
    }
}
