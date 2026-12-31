use super::super::super::retry::stuck_on_a_server_error_after;
use super::*;
use crate::factory::github::fake::{FakeGitHub, FakeIssue, FakePull, Op, approval_history};
use crate::factory::github::{Actor, STATUS_MARKER, claim_comment};
use crate::factory::messages;
use crate::factory::runs::directing::{COMMENTED, NO_STOP_COMMENT};

const MERGED: &str = "A pull request of one of the issue's runs has merged.";
const NEWER_RUN: &str = "A newer run of the issue has started.";
const STOP_APP_UNKNOWN: &str = "A GitHub App posted the stop comment, and this machine could not read whether it is the project's own App.";
const APP: &str = "softfac[bot]";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Stuck,
    Questions,
}

const KINDS: [Kind; 2] = [Kind::Stuck, Kind::Questions];

impl Kind {
    fn state(self) -> State {
        match self {
            Self::Stuck => State::Stuck,
            Self::Questions => State::NeedsInfo,
        }
    }

    fn text(self) -> String {
        match self {
            Self::Stuck => stuck_text(),
            Self::Questions => {
                format!("{}\n\n<!-- softfac -->", messages::questions("1. Which?"))
            }
        }
    }

    fn commenting(self, above: u64) -> Event {
        let step = match self {
            Self::Stuck => "stuck-commenting",
            Self::Questions => "questions-commenting",
        };
        Event::StepChanged {
            step: format!("{step} {above}"),
        }
    }
}

fn github(rig: &mut Rig, state: State) -> Arc<FakeGitHub> {
    rig.shared.director.stuck_retry = StuckRetryMode::Send;
    rig.shared.director.needs_info = NeedsInfoMode::Draft;
    rig.fleet_settings(|f| f.max_gates = 0);
    let gh = Arc::new(FakeGitHub::new(
        LOGIN,
        Arc::new(|text: &str| text.to_string()),
    ));
    gh.add_repo(REPO, "main");
    gh.set_tip(REPO, "main", SHA);
    gh.put_file(REPO, ".dw/config.yml", SHA, CONFIG);
    gh.set_director(Some(DIRECTOR));
    gh.put_issue(
        REPO,
        5,
        FakeIssue {
            title: "Build it".into(),
            body: "Build it.".into(),
            author: Some("tom".into()),
            labels: vec![state.label().into()],
            history: approval_history(LABELED_AT, "tom", &[]),
            ..FakeIssue::default()
        },
    );
    let poster = gh.clone();
    rig.tracker = Hiding::new(gh.clone(), Arc::new(|text: &str| text.to_string()))
        .with_director_poster(DirectorPosting::new(
            || Ok(()),
            move || crate::factory::github::Commenting::director_poster(poster.as_ref()),
        ));
    gh
}

fn claim_text(attempt: u32) -> String {
    claim_comment(
        &RunId::new(REPO, 5, attempt).unwrap(),
        &Target::Machine(builder_machine()),
    )
}

fn status_text() -> String {
    format!("**Factory status:** building\n\n{STATUS_MARKER}")
}

fn stuck_text() -> String {
    format!(
        "{}\n\n<!-- softfac -->",
        messages::stuck("The model's server failed.", None, None, Some("builder"))
    )
}

fn sent_back_by_a_review() -> Vec<Event> {
    vec![
        Event::StepChanged {
            step: "gate-failing 1 review".into(),
        },
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    ]
}

fn say(gh: &FakeGitHub, author: &str, body: &str) -> u64 {
    gh.add_comment(REPO, 5, Some(author), body);
    gh.comments_on(REPO, 5).last().unwrap().id
}

fn drafted(rig: &Rig, kind: Kind, attempt: u32, before: Vec<Event>) -> RunId {
    drafted_naming(rig, kind, attempt, before, &[])
}

fn drafted_naming(rig: &Rig, kind: Kind, attempt: u32, before: Vec<Event>, apps: &[&str]) -> RunId {
    let run = match kind {
        Kind::Stuck => stuck_on_a_server_error_after(rig, 5, attempt, before),
        Kind::Questions => stopped(
            rig,
            5,
            attempt,
            Stop {
                before,
                ..Stop::default()
            },
        ),
    };
    in_state_naming(rig, kind, &run, DirectorState::Drafted, apps);
    run
}

fn in_state(rig: &Rig, kind: Kind, run: &RunId, state: DirectorState) {
    in_state_naming(rig, kind, run, state, &[]);
}

fn in_state_naming(rig: &Rig, kind: Kind, run: &RunId, state: DirectorState, apps: &[&str]) {
    let (stop, draft) = match kind {
        Kind::Stuck => (
            DirectorStop::StuckRetry {
                mode: StuckRetryMode::Send,
            },
            retry(),
        ),
        Kind::Questions => (
            DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            },
            answer(),
        ),
    };
    let comment = matches!(state, DirectorState::Posted | DirectorState::Readied { .. })
        .then(|| "https://github.com/acme/app/issues/5#issuecomment-900".to_string());
    put(
        rig,
        me(),
        DirectorRecord {
            stop,
            draft: Some(draft),
            title_digest: crate::factory::text::sha256("Build it"),
            body_digest: crate::factory::text::sha256("Build it."),
            comment,
            apps: apps.iter().map(|app| (*app).to_string()).collect(),
            ..held(run, 1, state)
        },
    );
}

fn sent(rig: &Rig, run: &RunId) -> Option<(&'static str, Option<String>)> {
    let events = rig.ledger.read(run).unwrap();
    at_desk(rig, |desk, _| {
        let _ = desk
            .send(run, &events, me(), "studio")
            .expect("the lease is held");
    });
    state_of(rig, run)
}

fn carried_on(rig: &Rig, run: &RunId) -> Option<(&'static str, Option<String>)> {
    let events = rig.ledger.read(run).unwrap();
    at_desk(rig, |desk, _| {
        desk.carry_on(run, &events).expect("the lease is held");
    });
    state_of(rig, run)
}

fn is_sent(gh: &FakeGitHub, rig: &Rig, run: &RunId, case: &str) {
    assert_eq!(sent(rig, run), Some(("readied", None)), "{case}");
    assert_eq!(gh.labels(REPO, 5), ["factory:ready"], "{case}");
}

fn is_dead(gh: &FakeGitHub, rig: &Rig, run: &RunId, kind: Kind, reason: &str, case: &str) {
    let before = gh.comments(REPO, 5);
    assert_eq!(
        sent(rig, run),
        Some(("dead", Some(reason.into()))),
        "{case}"
    );
    assert_eq!(gh.comments(REPO, 5), before, "{case}");
    assert_eq!(gh.labels(REPO, 5), [kind.state().label()], "{case}");
}

fn a_person() -> Actor {
    Actor {
        typename: Some("User".into()),
        login: "tom".into(),
    }
}

fn opened(pr: u64) -> Event {
    Event::PrOpened {
        pr,
        url: format!("https://github.com/{REPO}/pull/{pr}"),
    }
}

#[test]
fn a_claim_and_a_status_comment_around_the_stop_comment_do_not_change_the_answer() {
    for kind in KINDS {
        for around in [
            [claim_text(1), status_text()],
            [status_text(), claim_text(1)],
        ] {
            for recorded in [None, Some(0)] {
                let mut rig = Rig::new();
                let gh = github(&mut rig, kind.state());
                around.iter().for_each(|text| {
                    say(&gh, LOGIN, text);
                });
                say(&gh, LOGIN, &kind.text());
                around.iter().for_each(|text| {
                    say(&gh, LOGIN, text);
                });
                let before = recorded.map(|above| kind.commenting(above));
                let run = drafted(&rig, kind, 1, before.into_iter().collect());

                is_sent(&gh, &rig, &run, &format!("{kind:?} {recorded:?}"));
            }
        }
    }
}

#[test]
fn a_record_that_holds_id_0_is_read_against_its_one_stop_comment() {
    for kind in KINDS {
        for later in [None, Some("Please wait.")] {
            let mut rig = Rig::new();
            let gh = github(&mut rig, kind.state());
            say(&gh, "tom", "Before the stop.");
            say(&gh, LOGIN, &claim_text(1));
            say(&gh, LOGIN, &status_text());
            say(&gh, "tom", "While it builds.");
            say(&gh, LOGIN, &kind.text());
            let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);
            let case = format!("{kind:?} {later:?}");
            match later {
                None => is_sent(&gh, &rig, &run, &case),
                Some(text) => {
                    say(&gh, "tom", text);
                    is_dead(&gh, &rig, &run, kind, COMMENTED, &case);
                }
            }
        }
    }
}

#[test]
fn an_issue_without_its_kind_of_stop_comment_has_none() {
    for (kind, other) in [
        (Kind::Stuck, Kind::Questions),
        (Kind::Questions, Kind::Stuck),
    ] {
        let mut rig = Rig::new();
        let gh = github(&mut rig, kind.state());
        say(&gh, LOGIN, &claim_text(1));
        say(&gh, LOGIN, &status_text());
        say(&gh, LOGIN, &other.text());
        say(&gh, "mallory", &kind.text());
        let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);
        is_dead(&gh, &rig, &run, kind, NO_STOP_COMMENT, &format!("{kind:?}"));

        let mut rig = Rig::new();
        let gh = github(&mut rig, kind.state());
        let old = say(&gh, LOGIN, &kind.text());
        say(&gh, LOGIN, &claim_text(1));
        let run = drafted(&rig, kind, 1, vec![kind.commenting(old)]);
        is_dead(&gh, &rig, &run, kind, NO_STOP_COMMENT, &format!("{kind:?}"));
    }
}

#[test]
fn a_comment_the_factory_did_not_write_after_the_stop_ends_the_draft() {
    for kind in KINDS {
        for (author, text) in [
            ("tom", "Please wait.".to_string()),
            ("mallory", "<!-- softfac -->".to_string()),
            ("mallory", claim_text(1)),
            ("mallory", kind.text()),
            (LOGIN, "A person who shares the fleet's login.".to_string()),
            (
                DIRECTOR,
                "A person who shares the Director's login.".to_string(),
            ),
            ("dependabot[bot]", "Bumped.".to_string()),
        ] {
            let mut rig = Rig::new();
            let gh = github(&mut rig, kind.state());
            say(&gh, LOGIN, &claim_text(1));
            say(&gh, LOGIN, &kind.text());
            say(&gh, author, &text);
            say(&gh, LOGIN, &status_text());
            let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);
            is_dead(
                &gh,
                &rig,
                &run,
                kind,
                COMMENTED,
                &format!("{kind:?} {text}"),
            );
        }
    }
}

#[test]
fn each_kind_of_comment_the_factory_writes_after_the_stop_leaves_the_draft_alone() {
    let noted = format!(
        "{}\n\n<!-- softfac -->",
        messages::dropped_comment(
            REPO,
            5.into(),
            "9",
            messages::CommentDropReason::Unverifiable
        )
    );
    for kind in KINDS {
        for (author, text) in [
            (LOGIN, claim_text(1)),
            (LOGIN, claim_text(2)),
            (LOGIN, status_text()),
            (LOGIN, noted.clone()),
            (LOGIN, kind.text()),
            (LOGIN, "Held.\n\n<!-- foundry:held 5 -->".to_string()),
            (LOGIN, format!("<!-- foundry-council 5-1 r1 {SHA} -->")),
            (LOGIN, format!("<!-- foundry-merged 5-1 {SHA} -->")),
            (
                DIRECTOR,
                format!("Go on.\n\n{}", director::marker(5.into(), 7)),
            ),
        ] {
            let mut rig = Rig::new();
            let gh = github(&mut rig, kind.state());
            say(&gh, LOGIN, &claim_text(1));
            say(&gh, LOGIN, &kind.text());
            say(&gh, author, &text);
            let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);
            is_sent(&gh, &rig, &run, &format!("{kind:?} {text}"));
        }
    }
}

#[test]
fn a_directors_comment_for_the_same_run_still_ends_its_draft() {
    for kind in KINDS {
        let mut rig = Rig::new();
        let gh = github(&mut rig, kind.state());
        say(&gh, LOGIN, &kind.text());
        say(
            &gh,
            DIRECTOR,
            &format!("Go on.\n\n{}", director::marker(5.into(), 1)),
        );
        let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);
        is_dead(&gh, &rig, &run, kind, COMMENTED, &format!("{kind:?}"));
    }
}

#[test]
fn a_second_stop_is_judged_against_the_second_stop_comment() {
    for kind in KINDS {
        for recorded in [true, false] {
            for later in [None, Some("Please wait.")] {
                let mut rig = Rig::new();
                let gh = github(&mut rig, kind.state());
                say(&gh, LOGIN, &claim_text(1));
                let first = say(&gh, LOGIN, &kind.text());
                stuck_on_a_server_error_after(&rig, 5, 1, vec![Kind::Stuck.commenting(0)]);
                say(&gh, "tom", "Try again.");
                say(&gh, LOGIN, &claim_text(2));
                say(&gh, LOGIN, &status_text());
                say(&gh, LOGIN, &kind.text());
                let above = if recorded { first } else { 0 };
                let second = drafted(&rig, kind, 2, vec![kind.commenting(above)]);
                let case = format!("{kind:?} {recorded} {later:?}");
                match later {
                    None => is_sent(&gh, &rig, &second, &case),
                    Some(text) => {
                        say(&gh, "tom", text);
                        is_dead(&gh, &rig, &second, kind, COMMENTED, &case);
                    }
                }
            }
        }
    }
}

#[test]
fn under_send_a_run_stuck_twice_is_retried_twice_when_two_answers_are_allowed() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::Stuck);
    rig.shared.director.answers_per_issue =
        foundry_proto::settings::AnswersPerIssue::new(2).unwrap();
    say(&gh, LOGIN, &claim_text(1));
    say(&gh, LOGIN, &stuck_text());
    let first = stuck_on_a_server_error_at(&rig, 5, 1);
    directed(&mut rig, DIRECTOR);
    assert_eq!(state_of(&rig, &first), Some(("readied", None)));

    say(&gh, LOGIN, &claim_text(2));
    say(&gh, LOGIN, &stuck_text());
    gh.set_labels(REPO, 5, &["factory:stuck"]);
    let second = stuck_on_a_server_error_at(&rig, 5, 2);
    rig.clock.advance(SNAPSHOT_EVERY);
    directed(&mut rig, DIRECTOR);

    assert_eq!(state_of(&rig, &second), Some(("readied", None)));
    assert_eq!(gh.labels(REPO, 5), ["factory:ready"]);
}

#[test]
fn a_record_of_an_older_run_never_moves_the_label_of_a_newer_runs_stop() {
    for kind in KINDS {
        for (state, after) in [
            (
                DirectorState::Drafted,
                ("dead", Some(NEWER_RUN.to_string())),
            ),
            (DirectorState::Posted, ("dead", Some(NEWER_RUN.to_string()))),
            (DirectorState::Readied { attempt: 2 }, ("readied", None)),
        ] {
            let mut rig = Rig::new();
            let gh = github(&mut rig, kind.state());
            say(&gh, LOGIN, &kind.text());
            let run = RunId::new(REPO, 5, 1).unwrap();
            stuck_on_a_server_error_at(&rig, 5, 1);
            in_state(&rig, kind, &run, state.clone());
            say(&gh, LOGIN, &claim_text(2));
            say(&gh, LOGIN, &kind.text());
            stuck_on_a_server_error_at(&rig, 5, 2);

            let ended = match state {
                DirectorState::Drafted => sent(&rig, &run),
                _ => carried_on(&rig, &run),
            };

            assert_eq!(ended, Some(after), "{kind:?} {state:?}");
            assert_eq!(gh.labels(REPO, 5), [kind.state().label()], "{state:?}");
            assert_eq!(gh.director_calls(), [], "{state:?}");
        }
    }
}

#[test]
fn a_retry_dies_when_a_pull_request_of_one_of_the_issues_runs_has_merged() {
    let bound = Event::BranchBound {
        pr: 7,
        branch: "fac/5-1".into(),
    };
    let adopted = Event::PrAdopted {
        pr: 7,
        branch: "fac/5-1".into(),
        run: "acme/app#5/1".into(),
    };
    let left = Event::PrLeft {
        pr: 7,
        url: format!("https://github.com/{REPO}/pull/7"),
    };
    for (earlier, own) in [
        (vec![], vec![opened(7)]),
        (vec![opened(7)], vec![]),
        (vec![opened(7)], vec![opened(8)]),
        (vec![], vec![bound]),
        (vec![], vec![adopted]),
        (vec![left], vec![]),
    ] {
        for merged in [true, false] {
            let mut rig = Rig::new();
            let gh = github(&mut rig, State::Stuck);
            gh.put_pull(REPO, FakePull::new(7, "fac/5-1", SHA));
            gh.put_pull(REPO, FakePull::new(8, "fac/5-2", SHA));
            if merged {
                gh.merged_by(REPO, 7, a_person(), SHA);
            }
            stuck_on_a_server_error_after(&rig, 5, 1, earlier.clone());
            say(&gh, LOGIN, &stuck_text());
            let run = drafted(&rig, Kind::Stuck, 2, own.clone());
            let case = format!("{earlier:?} {own:?} {merged}");
            if merged {
                is_dead(&gh, &rig, &run, Kind::Stuck, MERGED, &case);
                assert_eq!(gh.director_calls(), [], "{case}");
            } else {
                is_sent(&gh, &rig, &run, &case);
            }
        }
    }
}

#[test]
fn a_pull_request_that_merges_after_the_retry_was_posted_leaves_the_label_alone() {
    for state in [DirectorState::Posted, DirectorState::Readied { attempt: 2 }] {
        let mut rig = Rig::new();
        let gh = github(&mut rig, State::Stuck);
        gh.put_pull(REPO, FakePull::new(7, "fac/5-1", SHA));
        gh.merged_by(REPO, 7, a_person(), SHA);
        say(&gh, LOGIN, &stuck_text());
        let run = stuck_on_a_server_error_after(&rig, 5, 1, vec![opened(7)]);
        in_state(&rig, Kind::Stuck, &run, state);

        assert_eq!(
            carried_on(&rig, &run),
            Some(("dead", Some(MERGED.to_string())))
        );
        assert_eq!(gh.labels(REPO, 5), ["factory:stuck"]);
    }
}

#[test]
fn a_pull_request_that_cannot_be_read_keeps_the_retry_a_draft() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::Stuck);
    gh.put_pull(REPO, FakePull::new(7, "fac/5-1", SHA));
    say(&gh, LOGIN, &stuck_text());
    let run = drafted(&rig, Kind::Stuck, 1, vec![opened(7)]);
    gh.fail(Op::PullRequest, 1);

    let (state, reason) = sent(&rig, &run).unwrap();

    assert_eq!(state, "drafted");
    assert!(reason.is_some());
    assert_eq!(gh.labels(REPO, 5), ["factory:stuck"]);
    is_sent(&gh, &rig, &run, "read again");
}

#[test]
fn under_send_the_card_shows_why_a_retry_of_a_merged_run_was_not_sent() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::Stuck);
    gh.put_pull(REPO, FakePull::new(7, "fac/5-1", SHA));
    gh.merged_by(REPO, 7, a_person(), SHA);
    say(&gh, LOGIN, &stuck_text());
    let run = stuck_on_a_server_error_after(&rig, 5, 1, vec![opened(7)]);

    directed(&mut rig, DIRECTOR);

    assert_eq!(state_of(&rig, &run), Some(("dead", Some(MERGED.into()))));
    let shown = shown_draft(&rig, &run).unwrap();
    assert_eq!(shown.reason.as_deref(), Some(MERGED));
    assert_eq!(gh.director_calls(), []);
    assert_eq!(gh.labels(REPO, 5), ["factory:stuck"]);
}

#[test]
fn a_stop_comment_by_an_app_no_one_could_name_is_looked_at_again() {
    for kind in KINDS {
        let mut rig = Rig::new();
        let gh = github(&mut rig, kind.state());
        say(&gh, APP, &claim_text(1));
        say(&gh, APP, &kind.text());
        let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);

        assert_eq!(
            sent(&rig, &run),
            Some(("drafted", Some(STOP_APP_UNKNOWN.to_string()))),
            "{kind:?}"
        );
        assert_eq!(gh.labels(REPO, 5), [kind.state().label()], "{kind:?}");
    }
}

#[test]
fn a_run_stopped_by_a_server_error_after_a_review_is_retried_and_the_next_pass_claims_it() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::Stuck);
    for text in [claim_text(1), status_text(), stuck_text()] {
        gh.add_comment(REPO, 5, Some(LOGIN), &text);
    }
    let run = stuck_on_a_server_error_after(&rig, 5, 1, sent_back_by_a_review());

    let report = directed(&mut rig, DIRECTOR);

    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(state_of(&rig, &run), Some(("readied", None)));
    assert_eq!(gh.labels(REPO, 5), ["factory:ready"]);
    let posted = gh.comments_on(REPO, 5).pop().unwrap();
    assert_eq!(posted.author.as_deref(), Some(DIRECTOR));
    assert!(posted.body.contains(SERVER_FAILED), "{}", posted.body);

    rig.clock.advance(SNAPSHOT_EVERY);
    let report = directed(&mut rig, DIRECTOR);

    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.creates().len(), 1, "{:?}", rig.worker.inner.calls());
    assert!(
        gh.comments(REPO, 5)
            .iter()
            .any(|body| body.contains(&claim_text(2))),
        "{:?}",
        gh.comments(REPO, 5)
    );
}

#[test]
fn a_stop_comment_by_another_app_is_no_stop_when_the_projects_own_app_is_known() {
    for kind in KINDS {
        let mut rig = Rig::new();
        rig.project.bot = Some(APP.into());
        let gh = github(&mut rig, kind.state());
        say(&gh, "another[bot]", &kind.text());
        let run = drafted(&rig, kind, 1, vec![kind.commenting(0)]);

        is_dead(&gh, &rig, &run, kind, NO_STOP_COMMENT, &format!("{kind:?}"));
    }
}

fn around_the_stop_by_the_app(gh: &FakeGitHub, kind: Kind) -> u64 {
    let claim = say(gh, APP, &claim_text(1));
    say(gh, APP, &kind.text());
    say(gh, APP, &status_text());
    claim
}

#[test]
fn a_draft_is_sent_when_the_projects_own_app_posted_the_stop_comment() {
    for kind in KINDS {
        let mut rig = Rig::new();
        rig.project.bot = Some(APP.into());
        let gh = github(&mut rig, kind.state());
        let claim = around_the_stop_by_the_app(&gh, kind);
        let run = drafted(&rig, kind, 1, vec![kind.commenting(claim)]);

        is_sent(&gh, &rig, &run, &format!("{kind:?}"));
    }
}

#[test]
fn a_draft_is_sent_when_only_its_record_names_the_app_that_posted_the_stop_comment() {
    for kind in KINDS {
        let mut rig = Rig::new();
        assert_eq!(rig.project.bot, None);
        let gh = github(&mut rig, kind.state());
        let claim = around_the_stop_by_the_app(&gh, kind);
        let run = drafted_naming(&rig, kind, 1, vec![kind.commenting(claim)], &[APP]);

        is_sent(&gh, &rig, &run, &format!("{kind:?}"));
    }
}

#[test]
fn an_answer_is_sent_though_a_pull_request_of_the_issues_run_has_merged() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::NeedsInfo);
    gh.put_pull(REPO, FakePull::new(7, "fac/5-1", SHA));
    gh.merged_by(REPO, 7, a_person(), SHA);
    say(&gh, LOGIN, &Kind::Questions.text());
    let run = drafted(&rig, Kind::Questions, 1, vec![opened(7)]);

    is_sent(&gh, &rig, &run, "a questions stop");
}

fn launched(branch: &str) -> Event {
    Event::SessionLaunched {
        thread_id: "s1".into(),
        worktree: None,
        branch: Some(branch.into()),
        model_instance: None,
        model: None,
        model_options: None,
        resumed_from: None,
        base: None,
        title: None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ended {
    Merged,
    Closed,
    MergedFromAFork,
}

fn unrecorded(gh: &FakeGitHub, ended: Ended) {
    let mut pull = FakePull::new(7, "fac/5-1", SHA);
    pull.pull.cross_repository = ended == Ended::MergedFromAFork;
    pull.pull.open = ended != Ended::Closed;
    gh.put_pull(REPO, pull);
    if ended != Ended::Closed {
        gh.merged_by(REPO, 7, a_person(), SHA);
    }
}

#[test]
fn a_retry_dies_when_a_pull_request_no_run_recorded_has_merged_from_a_runs_branch() {
    let gone = Event::SessionInterrupted {
        resumes: 1,
        relaunch: false,
        run_ordinal: Some(1),
        branch: Some("fac/5-1".into()),
        t3_error: None,
        ended_in_pass: 1,
    };
    for (earlier, own) in [
        (vec![], vec![launched("fac/5-1")]),
        (vec![launched("fac/5-1")], vec![launched("fac/5-2")]),
        (vec![launched("fac/5-1")], vec![opened(8)]),
        (vec![gone], vec![]),
    ] {
        for ended in [Ended::Merged, Ended::Closed, Ended::MergedFromAFork] {
            let mut rig = Rig::new();
            let gh = github(&mut rig, State::Stuck);
            unrecorded(&gh, ended);
            gh.put_pull(REPO, FakePull::new(8, "fac/5-2", SHA));
            stuck_on_a_server_error_after(&rig, 5, 1, earlier.clone());
            say(&gh, LOGIN, &stuck_text());
            let run = drafted(&rig, Kind::Stuck, 2, own.clone());
            let case = format!("{earlier:?} {own:?} {ended:?}");
            if ended == Ended::Merged {
                is_dead(&gh, &rig, &run, Kind::Stuck, MERGED, &case);
                assert_eq!(gh.director_calls(), [], "{case}");
            } else {
                is_sent(&gh, &rig, &run, &case);
            }
        }
    }
}

#[test]
fn an_unrecorded_pull_request_that_merges_after_the_retry_was_posted_leaves_the_label_alone() {
    for state in [DirectorState::Posted, DirectorState::Readied { attempt: 2 }] {
        let mut rig = Rig::new();
        let gh = github(&mut rig, State::Stuck);
        unrecorded(&gh, Ended::Merged);
        say(&gh, LOGIN, &stuck_text());
        let run = stuck_on_a_server_error_after(&rig, 5, 1, vec![launched("fac/5-1")]);
        in_state(&rig, Kind::Stuck, &run, state);

        assert_eq!(
            carried_on(&rig, &run),
            Some(("dead", Some(MERGED.to_string())))
        );
        assert_eq!(gh.labels(REPO, 5), ["factory:stuck"]);
    }
}

#[test]
fn an_answer_is_sent_though_an_unrecorded_pull_request_of_the_run_has_merged() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::NeedsInfo);
    unrecorded(&gh, Ended::Merged);
    say(&gh, LOGIN, &Kind::Questions.text());
    let run = drafted(&rig, Kind::Questions, 1, vec![launched("fac/5-1")]);

    is_sent(&gh, &rig, &run, "a questions stop");
}

#[test]
fn a_branch_that_cannot_be_looked_up_keeps_the_retry_a_draft() {
    let mut rig = Rig::new();
    let gh = github(&mut rig, State::Stuck);
    unrecorded(&gh, Ended::Closed);
    say(&gh, LOGIN, &stuck_text());
    let run = drafted(&rig, Kind::Stuck, 1, vec![launched("fac/5-1")]);
    gh.fail(Op::BranchMerged, 1);

    let (state, reason) = sent(&rig, &run).unwrap();

    assert_eq!(state, "drafted");
    assert!(reason.is_some());
    assert_eq!(gh.labels(REPO, 5), ["factory:stuck"]);
    is_sent(&gh, &rig, &run, "looked up again");
}
