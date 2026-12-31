use super::*;
use crate::factory::github::Answer;
use crate::factory::github::gh::finish;

fn gh_failed(command: &str, answer: Answer) -> TrackerError {
    let args: Vec<String> = command.split(' ').map(str::to_string).collect();
    finish(&args, answer).unwrap_err()
}

#[test]
fn with_an_open_draft_pull_request_on_the_sessions_branch_is_ready_for_the_gate() {
    let (mut rig, run) = built();
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert_eq!(
        pass(&rig, &run),
        BuildStep::ReadyForGate {
            pr: 12,
            url: URL12.into()
        }
    );
    no_writes(&rig);
    assert_eq!(
        names_after(&rig, &run, before),
        ["pr_opened", "step_changed"]
    );
    assert_eq!(steps_after(&rig, &run, before), ["turn-read 1"]);
    let opened = &rig.events(&run)[before];
    assert_eq!(opened.data["pr"], 12);
    assert_eq!(opened.data["url"], URL12);
    assert_eq!(opened.cause.as_ref().unwrap()["reason"], "pr-opened");
    assert_eq!(rig.sim.labels(), ["factory:building"]);
}

#[test]
fn again_does_not_record_the_pull_request_twice() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    pass(&rig, &run);
    let after_first = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::ReadyForGate {
            pr: 12,
            url: URL12.into()
        }
    );
    assert_eq!(rig.events(&run).len(), after_first);
    assert_eq!(rig.ctx().seen(&run).unwrap().opened, [12]);
}

#[test]
fn counts_with_a_failed_status_when_the_pull_request_is_open() {
    for state in [SessionState::Failed, SessionState::Finished] {
        let (mut rig, run) = built();
        show(&mut rig, state, 1, 1);
        say(&rig, DONE_MESSAGE);
        assert!(
            matches!(pass(&rig, &run), BuildStep::ReadyForGate { pr: 12, .. }),
            "{state:?}"
        );
    }
}

#[test]
fn with_a_pull_request_that_is_not_a_draft_puts_it_back_to_draft_and_goes_on() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    let writes = rig.sim.writes();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert!(writes[0].starts_with("pr ready 12") && writes[0].ends_with("--undo"));
    assert_eq!(
        names_after(&rig, &run, before),
        ["pr_set_draft", "pr_opened", "step_changed"]
    );
    let reasons: Vec<String> = rig
        .events(&run)
        .iter()
        .skip(before)
        .map(|e| {
            e.cause.as_ref().unwrap()["reason"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(reasons, ["pr-set-draft", "pr-opened", "turn-read"]);
}

#[test]
fn with_a_pull_request_that_is_not_a_draft_and_cannot_be_drafted_is_stuck() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    let sim = rig.sim.clone();
    rig.tracker = Hiding::new(
        Arc::new(Failing(sim, || {
            gh_failed("pr ready 12 --undo", Answer::fail(1, "boom"))
        })),
        Arc::new(|t: &str| t.into()),
    );
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #12 but it is not a draft",
        None,
        Some(DONE_MESSAGE),
    );
}

#[test]
fn with_a_not_found_on_putting_it_back_to_draft_and_the_pull_request_still_not_a_draft_is_stuck() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    let sim = rig.sim.clone();
    rig.tracker = Hiding::new(
        Arc::new(Failing(sim, || TrackerError::NotFound {
            command: "gh pr ready".into(),
            status: 1,
            stderr: "HTTP 404: Not Found".into(),
        })),
        Arc::new(|t: &str| t.into()),
    );
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #12 but it is not a draft",
        None,
        Some(DONE_MESSAGE),
    );
}

struct AfterFailure {
    sim: Arc<Sim>,
    failed: std::sync::atomic::AtomicBool,
    refused: bool,
    gone: bool,
}

impl crate::factory::github::Gh for AfterFailure {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        use std::sync::atomic::Ordering;
        if args.iter().any(|arg| arg == "--undo") {
            self.failed.store(true, Ordering::SeqCst);
            let stderr = if self.refused {
                "boom"
            } else {
                "HTTP 502: Bad Gateway"
            };
            return Err(gh_failed("pr ready 12 --undo", Answer::fail(1, stderr)));
        }
        if self.failed.load(Ordering::SeqCst)
            && args.first().map(String::as_str) == Some("pr")
            && args.iter().any(|arg| arg == "view")
        {
            return Err(if self.gone {
                TrackerError::Other {
                    kind: crate::factory::github::OtherKind::Failed,
                    message: "`gh pr view` failed: Could not resolve to a PullRequest".into(),
                }
            } else {
                gh_failed("pr view 12", Answer::fail(1, "HTTP 502: Bad Gateway"))
            });
        }
        self.sim.gh(args)
    }
}

fn after_failure(rig: &mut Rig, refused: bool, gone: bool) {
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    rig.tracker = Hiding::new(
        Arc::new(AfterFailure {
            sim: rig.sim.clone(),
            failed: std::sync::atomic::AtomicBool::new(false),
            refused,
            gone,
        }),
        Arc::new(|t: &str| t.into()),
    );
}

#[test]
fn with_a_failure_on_putting_it_back_to_draft_whose_second_look_fails_is_an_error_not_stuck() {
    let (mut rig, run) = built();
    after_failure(&mut rig, false, false);
    let sim = rig.sim.clone();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let before = rig.events(&run).len();
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(matches!(error, RunError::Tracker(_)), "{error}");
    assert!(error.to_string().contains("gh pr ready"), "{error}");
    assert_eq!(rig.events(&run).len(), before);
    assert_eq!(rig.sim.labels(), ["factory:building"]);
    rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
    say(&rig, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn with_a_502_on_putting_it_back_to_draft_and_the_pull_request_gone_is_an_error_not_stuck() {
    let (mut rig, run) = built();
    after_failure(&mut rig, false, true);
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let before = rig.events(&run).len();
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(error.to_string().contains("gh pr ready"), "{error}");
    assert_eq!(rig.events(&run).len(), before);
    assert_eq!(rig.sim.labels(), ["factory:building"]);
}

#[test]
fn with_a_failure_on_putting_it_back_to_draft_and_the_pull_request_gone_is_stuck() {
    let (mut rig, run) = built();
    after_failure(&mut rig, true, true);
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #12 but it does not exist",
        None,
        Some(DONE_MESSAGE),
    );
}

#[test]
fn with_gh_getting_no_answer_on_putting_it_back_to_draft_is_an_error_not_stuck() {
    let shapes: [fn() -> TrackerError; 4] = [
        || {
            gh_failed(
                "pr ready 12 --undo",
                Answer::fail(1, "HTTP 502: Bad Gateway"),
            )
        },
        || {
            gh_failed(
                "pr ready 12 --undo",
                Answer::fail(
                    1,
                    "API call failed: non-200 OK status code: 502 Bad Gateway body: \"\"",
                ),
            )
        },
        || gh_failed("pr ready 12 --undo", Answer::signal_killed()),
        || gh_failed("pr ready 12 --undo", Answer::TooLarge),
    ];
    for make in shapes {
        let (mut rig, run) = built();
        rig.sim
            .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
        let sim = rig.sim.clone();
        rig.tracker = Hiding::new(
            Arc::new(Failing(sim.clone(), make)),
            Arc::new(|t: &str| t.into()),
        );
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let before = rig.events(&run).len();
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(error.to_string().contains("gh pr ready"), "{error}");
        assert_eq!(rig.events(&run).len(), before, "{error}");
        rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
        say(&rig, DONE_MESSAGE);
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
    }
}

struct Failing(Arc<Sim>, fn() -> TrackerError);

impl crate::factory::github::Gh for Failing {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if args.iter().any(|arg| arg == "--undo") {
            return Err((self.1)());
        }
        self.0.gh(args)
    }
}

struct EndedFirst {
    sim: Arc<Sim>,
    state: &'static str,
    draft: bool,
    stderr: &'static str,
    read_fails: bool,
    failed: std::sync::atomic::AtomicBool,
    read_failed: std::sync::atomic::AtomicBool,
}

impl crate::factory::github::Gh for EndedFirst {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        use std::sync::atomic::Ordering;
        if args.iter().any(|arg| arg == "--undo") {
            self.sim
                .set_pull(12, pull(self.state, self.draft, BRANCH, "main", false));
            self.failed.store(true, Ordering::SeqCst);
            return Err(gh_failed(
                "pr ready 12 --undo",
                Answer::fail(1, self.stderr),
            ));
        }
        if self.failed.load(Ordering::SeqCst)
            && args.first().map(String::as_str) == Some("pr")
            && args.iter().any(|arg| arg == "view")
            && self.read_fails
            && !self.read_failed.swap(true, Ordering::SeqCst)
        {
            return Err(gh_failed(
                "pr view 12",
                Answer::fail(1, "HTTP 502: Bad Gateway"),
            ));
        }
        self.sim.gh(args)
    }
}

#[test]
fn a_pull_request_ended_before_the_draft_call_ends_the_run() {
    let cases = [
        (
            "MERGED",
            false,
            "API call failed: GraphQL: Pull request is already merged",
            "merged",
        ),
        ("CLOSED", false, "boom", "closed"),
        ("CLOSED", true, "HTTP 502: Bad Gateway", "closed"),
    ];
    for ((state, draft, stderr, end), read_fails) in cases
        .into_iter()
        .flat_map(|case| [(case, false), (case, true)])
    {
        let (mut rig, run) = built();
        rig.sim
            .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
        let before = rig.events(&run).len();
        rig.tracker = Hiding::new(
            Arc::new(EndedFirst {
                sim: rig.sim.clone(),
                state,
                draft,
                stderr,
                read_fails,
                failed: std::sync::atomic::AtomicBool::new(false),
                read_failed: std::sync::atomic::AtomicBool::new(false),
            }),
            Arc::new(|t: &str| t.into()),
        );
        end_turn(&mut rig, 1, DONE_MESSAGE);
        assert_eq!(
            pass(&rig, &run),
            BuildStep::Ended,
            "{state} {draft} {read_fails}"
        );
        assert_eq!(
            names_after(&rig, &run, before),
            ["pr_opened", "finished"],
            "{state} {draft} {read_fails}"
        );
        let finished = last_event(&rig, &run);
        assert_eq!(finished.data["outcome"], "pr-open");
        assert_eq!(finished.data["pr_end"], end);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(
            !rig.sim
                .comments()
                .iter()
                .any(|comment| comment.contains("could not finish")),
            "{state} {draft} {read_fails}"
        );
    }
}

struct OkThen {
    sim: Arc<Sim>,
    drafts: bool,
    read_fails: bool,
    called: std::sync::atomic::AtomicBool,
    read_failed: std::sync::atomic::AtomicBool,
}

impl crate::factory::github::Gh for OkThen {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        use std::sync::atomic::Ordering;
        if args.iter().any(|arg| arg == "--undo") {
            if self.drafts {
                self.sim.set_pull(12, draft_on(BRANCH));
            }
            self.called.store(true, Ordering::SeqCst);
            return Ok(String::new());
        }
        if self.read_fails
            && self.called.load(Ordering::SeqCst)
            && args.first().map(String::as_str) == Some("pr")
            && args.iter().any(|arg| arg == "view")
            && !self.read_failed.swap(true, Ordering::SeqCst)
        {
            return Err(gh_failed(
                "pr view 12",
                Answer::fail(1, "HTTP 502: Bad Gateway"),
            ));
        }
        self.sim.gh(args)
    }
}

fn ok_then(rig: &mut Rig, drafts: bool, read_fails: bool) {
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    rig.tracker = Hiding::new(
        Arc::new(OkThen {
            sim: rig.sim.clone(),
            drafts,
            read_fails,
            called: std::sync::atomic::AtomicBool::new(false),
            read_failed: std::sync::atomic::AtomicBool::new(false),
        }),
        Arc::new(|t: &str| t.into()),
    );
}

#[test]
fn an_ok_draft_call_whose_read_lags_goes_on_as_drafted() {
    let (mut rig, run) = built();
    ok_then(&mut rig, false, false);
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(
        names_after(&rig, &run, before),
        ["pr_set_draft", "pr_opened", "step_changed"]
    );
}

#[test]
fn an_ok_draft_call_whose_read_fails_is_an_error_not_stuck() {
    let (mut rig, run) = built();
    ok_then(&mut rig, true, true);
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let before = rig.events(&run).len();
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(error.to_string().contains("gh pr view"), "{error}");
    assert_eq!(rig.events(&run).len(), before);
    assert_eq!(rig.sim.labels(), ["factory:building"]);
    say(&rig, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn with_a_transient_failure_on_putting_it_back_to_draft_is_an_error_not_stuck() {
    let transient: [fn() -> TrackerError; 5] = [
        || TrackerError::RateLimited {
            command: "gh pr ready".into(),
            stderr: "slow down".into(),
        },
        || TrackerError::Timeout {
            command: "gh pr ready".into(),
            seconds: 30,
        },
        || TrackerError::Auth {
            command: "gh pr ready".into(),
            stderr: "bad credentials".into(),
        },
        || TrackerError::Other {
            kind: crate::factory::github::OtherKind::NotStarted,
            message: "gh could not be started".into(),
        },
        || TrackerError::Other {
            kind: crate::factory::github::OtherKind::Parse,
            message: "gh answered with nonsense".into(),
        },
    ];
    for make in transient {
        let (mut rig, run) = built();
        rig.sim
            .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
        let sim = rig.sim.clone();
        rig.tracker = Hiding::new(
            Arc::new(Failing(sim.clone(), make)),
            Arc::new(|t: &str| t.into()),
        );
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let before = rig.events(&run).len();
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Tracker(_)), "{error}");
        assert_eq!(rig.events(&run).len(), before, "{error}");
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
        say(&rig, DONE_MESSAGE);
        assert!(matches!(
            pass(&rig, &run),
            BuildStep::ReadyForGate { pr: 12, .. }
        ));
        assert_eq!(names_after(&rig, &run, before)[0], "pr_set_draft");
    }
}

#[test]
fn with_a_rate_limit_on_putting_it_back_to_draft_is_an_error_not_stuck() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    let sim = rig.sim.clone();
    rig.tracker = Hiding::new(
        Arc::new(Failing(sim.clone(), || TrackerError::RateLimited {
            command: "gh pr ready".into(),
            stderr: "slow down".into(),
        })),
        Arc::new(|t: &str| t.into()),
    );
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let before = rig.events(&run).len();
    assert!(matches!(
        advance(&rig.ctx(), &run).unwrap_err(),
        RunError::Tracker(TrackerError::RateLimited { .. })
    ));
    assert_eq!(rig.events(&run).len(), before);
    rig.tracker = Hiding::new(sim, Arc::new(|t: &str| t.into()));
    say(&rig, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

struct Lands(Arc<Sim>);

impl crate::factory::github::Gh for Lands {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if args.iter().any(|arg| arg == "--undo") {
            self.0.set_pull(12, draft_on(BRANCH));
            return Err(gh_failed(
                "pr ready 12 --undo",
                Answer::fail(1, "HTTP 502: Bad Gateway"),
            ));
        }
        self.0.gh(args)
    }
}

#[test]
fn a_failed_put_back_to_draft_after_which_the_pull_request_reads_as_a_draft_goes_on() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", false, BRANCH, "main", false));
    let sim = rig.sim.clone();
    rig.tracker = Hiding::new(Arc::new(Lands(sim)), Arc::new(|t: &str| t.into()));
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(
        names_after(&rig, &run, before),
        ["pr_set_draft", "pr_opened", "step_changed"]
    );
}

#[test]
fn with_someone_elses_pull_request_that_is_not_a_draft_does_not_draft_it() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", false, "someone/else", "main", false));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let BuildStep::Stuck { reason } = pass(&rig, &run) else {
        panic!("expected a stuck run");
    };
    assert!(
        reason.starts_with(
            "the session reported PR #12 but its branch someone/else is not this session's branch"
        ),
        "{reason}"
    );
    assert!(
        !rig.sim
            .writes()
            .iter()
            .any(|write| write.contains("--undo"))
    );
}

#[test]
fn with_a_merged_pull_request_on_someone_elses_branch_is_still_stuck() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("MERGED", false, "someone/else", "main", false));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Stuck {
            reason: joined(
                "the session reported PR #12 but its branch someone/else is not this session's branch",
                DONE_MESSAGE
            )
        }
    );
    assert_eq!(last_event(&rig, &run).event, "finished");
    assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
}

#[test]
fn with_a_pull_request_that_does_not_exist_is_stuck() {
    let (mut rig, run) = built();
    let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
    end_turn(&mut rig, 1, message);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #13 but it does not exist",
        None,
        Some(message),
    );
}

#[test]
fn with_someone_elses_pull_request_is_stuck_and_the_branch_stays_out_of_the_comment() {
    for head in ["someone/else", "main", "T3CODE/ABC", "t3code/abc2", ""] {
        let (mut rig, run) = built();
        rig.sim
            .set_pull(12, pull("OPEN", true, head, "main", false));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let step = pass(&rig, &run);
        let detail = format!(
            "the session reported PR #12 but its branch {head} is not this session's branch"
        );
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its branch is not this session's branch",
            Some(&detail),
            Some(DONE_MESSAGE),
        );
        assert!(!rig.names(&run).contains(&"pr_opened".to_owned()), "{head}");
    }
}

#[test]
fn with_a_pull_request_from_a_fork_is_stuck() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", true, BRANCH, "main", true));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #12 but it comes from a fork",
        None,
        Some(DONE_MESSAGE),
    );
}

#[test]
fn with_a_pull_request_into_another_base_is_stuck_and_the_base_stays_out_of_the_comment() {
    for base in [
        "release/1.0",
        "develop",
        "MAIN",
        "main2",
        "release/main",
        "@octocat",
    ] {
        let (mut rig, run) = built();
        rig.sim
            .set_pull(12, pull("OPEN", true, BRANCH, base, false));
        end_turn(&mut rig, 1, DONE_MESSAGE);
        let step = pass(&rig, &run);
        let shown = base.replace('@', "@\u{200b}");
        let detail =
            format!("the session reported PR #12 but its base {shown} is not the base branch main");
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its base is not the base branch main",
            Some(&detail),
            Some(DONE_MESSAGE),
        );
    }
}

#[test]
fn compares_the_base_with_the_configured_base_not_with_main() {
    let rig = Rig::new();
    let run = run_id(1);
    building_with(&rig, &run, launch(Some(BRANCH), None, None));
    let mut rig = rig;
    rig.config.base = "develop".into();
    rig.sim
        .set_pull(12, pull("OPEN", true, BRANCH, "develop", false));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn binds_to_the_base_the_runs_launch_recorded_not_the_projects() {
    let rig = Rig::new();
    let run = run_id(1);
    building_with(&rig, &run, launch(Some(BRANCH), None, Some("feature/x")));
    let mut rig = rig;
    rig.sim
        .set_pull(12, pull("OPEN", true, BRANCH, "feature/x", false));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));

    let other = Rig::new();
    let run = run_id(1);
    building_with(&other, &run, launch(Some(BRANCH), None, Some("feature/x")));
    let mut other = other;
    other
        .sim
        .set_pull(12, pull("OPEN", true, BRANCH, "main", false));
    end_turn(&mut other, 1, DONE_MESSAGE);
    assert_eq!(
        pass(&other, &run),
        BuildStep::Stuck {
            reason: joined(
                "the session reported PR #12 but its base main is not the base branch feature/x",
                DONE_MESSAGE
            )
        }
    );
    let comment = other
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .unwrap();
    assert!(comment.contains(
        "Reason: the session reported PR #12 but its base is not the base branch feature/x\n"
    ));
}

#[test]
fn reports_a_fork_before_a_wrong_base_or_branch() {
    let (mut rig, run) = built();
    rig.sim
        .set_pull(12, pull("OPEN", true, "other", "release", true));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #12 but it comes from a fork",
        None,
        Some(DONE_MESSAGE),
    );
}

#[test]
fn when_the_session_has_no_branch_fails_closed() {
    let rig = Rig::new();
    let run = run_id(1);
    building_with(&rig, &run, launch(None, None, Some("main")));
    let mut rig = rig;
    rig.sim.set_pull(12, draft_on(BRANCH));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "pr-not-bound",
        "the session reported PR #12 but the session has no branch",
        None,
        Some(DONE_MESSAGE),
    );
}

#[test]
fn is_accepted_when_open_a_draft_and_on_the_sessions_branch() {
    let rig = Rig::new();
    let run = run_id(1);
    building_with(&rig, &run, launch(Some("fac/xyz"), None, Some("main")));
    let mut rig = rig;
    rig.sim.set_pull(12, draft_on("fac/xyz"));
    end_turn(&mut rig, 1, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}

#[test]
fn with_an_unusable_pull_request_url_is_stuck_without_asking_github() {
    let cases = [
        ("https://github.com/rawphp/other/pull/12", NOT_ON_REPO),
        (
            "https://github.com/rawphp/softfac/pull/12?x=1",
            MALFORMED_URL,
        ),
        (
            "https://github.com/rawphp/softfac/pull/12 and more",
            MALFORMED_URL,
        ),
        ("https://gitlab.com/rawphp/softfac/pull/12", MALFORMED_URL),
        ("https://github.com/rawphp/softfac/pull/0", MALFORMED_URL),
        (
            "https://github.com/rawphp/softfac/pull/twelve",
            MALFORMED_URL,
        ),
    ];
    for (url, reason) in cases {
        let (mut rig, run) = built();
        let message = format!("Done.\nFACTORY-DONE: {url}");
        end_turn(&mut rig, 1, &message);
        let step = pass(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-stuck",
            reason,
            None,
            Some(&message),
        );
        assert!(
            !rig.sim
                .calls()
                .iter()
                .any(|call| call.first().map(String::as_str) == Some("pr")),
            "{url}"
        );
    }
}

#[test]
fn is_a_runner_error_that_writes_nothing_when_the_pull_request_cannot_be_read() {
    let (mut rig, run) = built();
    rig.sim.fail("pr view", 1);
    end_turn(&mut rig, 1, DONE_MESSAGE);
    let before = rig.events(&run).len();
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(matches!(error, RunError::Tracker(_)), "{error}");
    assert_eq!(rig.events(&run).len(), before);
    say(&rig, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
}
