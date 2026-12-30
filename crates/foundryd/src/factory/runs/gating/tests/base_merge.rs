use super::recovery::a_failure_owed_to_a_session_that_has_ended::{
    firsts, placed, resume_workspace, resumed_session, says_once_what_to_do_about_a_closed_folder,
    show_resumed,
};
use super::*;
use crate::factory::runs::resume::{self, ResumeStep};
use crate::factory::worker::WorkerError;
use crate::workspaces::BaseMerge;

const CLOSED: &str = ".agents/skills/release/SKILL.md";

fn closed() -> BaseMerge {
    BaseMerge::Closed {
        paths: vec![CLOSED.into()],
    }
}

fn half_merged() -> BaseMerge {
    BaseMerge::HalfMerged {
        worktree: "/srv/worktrees/seven".into(),
        reason: "MERGE_MODE is a directory".into(),
    }
}

fn merged() -> BaseMerge {
    BaseMerge::Merged {
        commit: "c".repeat(40),
    }
}

fn in_progress(paths: &[&str]) -> BaseMerge {
    BaseMerge::InProgress {
        paths: paths.iter().map(|path| (*path).to_owned()).collect(),
    }
}

fn conflicting(answer: Result<BaseMerge, WorkerError>) -> (Rig, RunId, GateStep) {
    let (rig, run, hub) = built();
    hub.set_mergeable("CONFLICTING");
    rig.worker.on_merge_base(answer);
    let step = go(&rig, &run);
    (rig, run, step)
}

fn check_failed(answer: Result<BaseMerge, WorkerError>) -> (Rig, RunId, GateStep) {
    let (mut rig, run, hub) = built();
    rig.config.required_checks = vec!["ci".into()];
    hub.set_checks(HEAD, &[("ci", "completed", Some("failure"))]);
    rig.worker.on_merge_base(answer);
    let step = gated(&mut rig, &run, 0, PASS_TAIL);
    (rig, run, step)
}

fn told(rig: &Rig) -> String {
    let sent = sends(rig);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let Call::Send { message, .. } = &sent[0] else {
        unreachable!()
    };
    message.body.clone().unwrap()
}

fn merged_before_the_send(rig: &Rig) {
    let merges = rig.worker.base_merges();
    assert_eq!(merges.len(), 1, "{merges:?}");
    let (before, workspace_asked, base) = &merges[0];
    assert_eq!((*workspace_asked, base.as_str()), (workspace(), "main"));
    let sent = rig
        .worker
        .calls()
        .iter()
        .position(|call| matches!(call, Call::Send { .. }))
        .expect("a message was sent");
    assert!(
        *before <= sent,
        "merged after {before} calls, sent at {sent}"
    );
}

#[test]
fn a_conflict_has_its_base_merged_in_the_builds_worktree_before_the_session_is_told() {
    let (rig, _run, step) = conflicting(Ok(merged()));
    assert_eq!(step, GateStep::SentBack { attempt: 1 });
    merged_before_the_send(&rig);
    let told = told(&rig);
    assert!(
        told.contains("conflicts with the base branch main"),
        "{told}"
    );
    assert!(
        told.contains("The factory has already merged origin/main into this branch"),
        "{told}"
    );
    says_once_what_to_do_about_a_closed_folder(&told);
}

#[test]
fn a_failed_check_has_its_base_merged_in_the_builds_worktree_before_the_session_is_told() {
    let (rig, _run, step) = check_failed(Ok(merged()));
    assert_eq!(step, GateStep::SentBack { attempt: 1 });
    merged_before_the_send(&rig);
    let told = told(&rig);
    assert!(
        told.contains("The factory has already merged origin/main into this branch"),
        "{told}"
    );
}

#[test]
fn a_merge_left_in_progress_is_told_with_the_files_left_to_resolve() {
    for (rig, _run, step) in [
        conflicting(Ok(in_progress(&["src/lib.rs", "src/main.rs"]))),
        check_failed(Ok(in_progress(&["src/lib.rs", "src/main.rs"]))),
    ] {
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        let told = told(&rig);
        assert!(
            told.contains("The factory has already started merging origin/main"),
            "{told}"
        );
        assert!(told.ends_with("\n  src/lib.rs\n  src/main.rs"), "{told}");
    }
}

#[test]
fn a_conflict_in_a_closed_folder_ends_the_run_stuck_naming_the_file_and_sends_nothing() {
    let (rig, run, step) = conflicting(Ok(closed()));
    let GateStep::Stuck { reason } = step else {
        panic!("{step:?}")
    };
    assert!(reason.contains(CLOSED), "{reason}");
    assert!(reason.contains("main"), "{reason}");
    assert_eq!(sends(&rig), vec![]);
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.finished(&run));
    let last = rig.events(&run).pop().unwrap();
    assert_eq!(last.cause.as_ref().unwrap()["reason"], "session-stuck");
}

#[test]
fn a_failed_check_whose_base_changed_a_closed_file_that_cannot_be_merged_ends_the_run_stuck() {
    let (rig, run, step) = check_failed(Ok(closed()));
    let GateStep::Stuck { reason } = step else {
        panic!("{step:?}")
    };
    assert!(reason.contains(CLOSED), "{reason}");
    assert!(reason.contains("main"), "{reason}");
    assert_eq!(sends(&rig), vec![]);
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.finished(&run));
}

fn says_where_only_on_the_machine(rig: &Rig, run: &RunId) {
    let recorded = serde_json::to_string(&rig.events(run)).unwrap();
    let public = rig.sim.comments().join("\n");
    assert!(public.contains("was left half done"), "{public}");
    for said in ["/srv/worktrees/seven", "MERGE_MODE is a directory"] {
        assert!(recorded.contains(said), "{recorded}");
        assert!(!public.contains(said), "{public}");
    }
}

#[test]
fn a_merge_the_owner_cannot_take_back_ends_the_run_stuck_and_sends_nothing() {
    for (rig, run, step) in [
        conflicting(Ok(half_merged())),
        check_failed(Ok(half_merged())),
    ] {
        let GateStep::Stuck { reason } = step else {
            panic!("{step:?}")
        };
        assert!(reason.contains("main"), "{reason}");
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        assert!(rig.finished(&run));
        says_where_only_on_the_machine(&rig, &run);
    }
}

#[test]
fn a_run_goes_on_as_before_when_nothing_was_merged() {
    let answers: [fn() -> Result<BaseMerge, WorkerError>; 4] = [
        || Ok(BaseMerge::NotNeeded),
        || Ok(BaseMerge::LeftAlone),
        || Ok(BaseMerge::Unknown),
        || Err(WorkerError::Failed("no such call".into())),
    ];
    for answer in answers {
        let (rig, _run, step) = conflicting(answer());
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert_eq!(rig.worker.base_merges().len(), 1);
        let expected = messages::gate_failed(
            &messages::GateFailure::Conflict {
                base: "main".into(),
                paths: vec![],
            },
            BODY_PATH,
        );
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }
}

fn lost_links() -> [WorkerError; 2] {
    [
        WorkerError::Unreachable("the link was lost".into()),
        WorkerError::NotRouted("the link was lost".into()),
    ]
}

#[test]
fn a_merge_whose_answer_was_lost_is_asked_for_again_before_the_session_is_told() {
    for lost in lost_links() {
        let (rig, run, hub) = built();
        hub.set_mergeable("CONFLICTING");
        rig.worker.on_merge_base(Err(lost.clone()));
        let error = try_go(&rig, &run).unwrap_err();
        assert!(
            matches!(&error, RunError::Worker(error) if *error == lost),
            "{error:?}"
        );
        assert_eq!(sends(&rig), vec![]);
        assert!(!rig.finished(&run));

        rig.worker.on_merge_base(Ok(merged()));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(rig.worker.base_merges().len(), 2);
        let told = told(&rig);
        assert!(
            told.contains("The factory has already merged origin/main into this branch"),
            "{told}"
        );
    }
}

#[test]
fn a_failed_gate_command_merges_nothing() {
    let (mut rig, run, _hub) = built();
    assert_eq!(
        gated(&mut rig, &run, 101, FAIL_TAIL),
        GateStep::SentBack { attempt: 1 }
    );
    assert_eq!(rig.worker.base_merges(), vec![]);
}

fn owed_a_conflict(answer: BaseMerge) -> (Rig, RunId, ResumeStep) {
    let (rig, run, _hub) = placed_owing_a_conflict();
    rig.worker.on_merge_base(Ok(answer));
    let step = resume::advance(&rig.ctx(), &run).unwrap();
    (rig, run, step)
}

fn placed_owing_a_conflict() -> (Rig, RunId, Arc<Hub>) {
    let (mut rig, run, hub) = built();
    hub.set_mergeable("CONFLICTING");
    show(&mut rig, &run, SessionState::Finished, 1, &[]);
    assert_eq!(go(&rig, &run), GateStep::Resuming { attempt: 1 });
    assert_eq!(rig.worker.base_merges(), vec![]);
    placed(&mut rig, &run);
    assert_eq!(rig.worker.base_merges(), vec![]);
    (rig, run, hub)
}

#[test]
fn a_resumed_session_is_not_started_until_the_merge_it_owes_is_answered() {
    for lost in lost_links() {
        let (rig, run, _hub) = placed_owing_a_conflict();
        rig.worker.on_merge_base(Err(lost.clone()));
        let error = resume::advance(&rig.ctx(), &run).unwrap_err();
        assert!(
            matches!(&error, RunError::Worker(error) if *error == lost),
            "{error:?}"
        );
        assert_eq!(firsts(&rig), []);
        assert!(!rig.finished(&run));

        rig.worker.on_merge_base(Ok(merged()));
        let step = resume::advance(&rig.ctx(), &run).unwrap();
        assert!(matches!(step, ResumeStep::Started { .. }), "{step:?}");
        let first = firsts(&rig).remove(0).1.body.unwrap();
        assert!(
            first.contains("The factory has already merged origin/main into this branch"),
            "{first}"
        );
    }
}

#[test]
fn a_resumed_session_owed_a_failure_reads_its_pull_request_once() {
    let (rig, run, hub) = placed_owing_a_conflict();
    let before = hub.reads().len();
    let step = resume::advance(&rig.ctx(), &run).unwrap();
    assert!(matches!(step, ResumeStep::Started { .. }), "{step:?}");
    let reads = hub.reads()[before..].to_vec();
    assert_eq!(
        reads.iter().filter(|read| read.contains("pr view")).count(),
        1,
        "{reads:#?}"
    );
}

#[test]
fn a_resumed_session_owed_a_conflict_starts_after_the_merge_in_its_own_worktree() {
    let (rig, _run, step) = owed_a_conflict(in_progress(&["src/lib.rs"]));
    assert_eq!(
        step,
        ResumeStep::Started {
            resumes: 1,
            session: resumed_session()
        }
    );
    let merges = rig.worker.base_merges();
    assert_eq!(merges.len(), 1, "{merges:?}");
    assert_eq!(
        (merges[0].1, merges[0].2.as_str()),
        (resume_workspace(), "main")
    );
    let started = rig
        .worker
        .calls()
        .iter()
        .rposition(|call| matches!(call, Call::StartSession { .. }))
        .unwrap();
    assert!(merges[0].0 <= started, "{merges:?} {started}");
    let first = firsts(&rig).remove(0).1.body.unwrap();
    assert!(
        first.contains("The factory has already started merging origin/main"),
        "{first}"
    );
    assert!(first.ends_with("\n  src/lib.rs"), "{first}");
    says_once_what_to_do_about_a_closed_folder(&first);
}

#[test]
fn a_resumed_session_owed_a_conflict_in_a_closed_folder_is_not_started() {
    let (rig, run, step) = owed_a_conflict(closed());
    let ResumeStep::Stuck { reason } = step else {
        panic!("{step:?}")
    };
    assert!(reason.contains(CLOSED), "{reason}");
    assert_eq!(firsts(&rig), []);
    assert!(rig.finished(&run));
}

#[test]
fn a_resumed_session_owed_a_merge_the_owner_cannot_take_back_is_not_started() {
    let (rig, run, step) = owed_a_conflict(half_merged());
    let ResumeStep::Stuck { reason } = step else {
        panic!("{step:?}")
    };
    assert!(reason.contains("was left half done"), "{reason}");
    assert_eq!(firsts(&rig), []);
    assert!(rig.finished(&run));
    says_where_only_on_the_machine(&rig, &run);
}

#[test]
fn a_resumed_session_asked_again_after_a_closed_file_stopped_the_merge_ends_stuck() {
    let (mut rig, run, step) = owed_a_conflict(BaseMerge::NotNeeded);
    assert!(matches!(step, ResumeStep::Started { .. }), "{step:?}");
    show_resumed(&mut rig, &run, Some(SessionState::Idle));
    rig.worker.on_merge_base(Ok(closed()));
    let step = resume::advance(&rig.ctx(), &run).unwrap();
    let ResumeStep::Stuck { reason } = step else {
        panic!("{step:?}")
    };
    assert!(reason.contains(CLOSED), "{reason}");
    assert_eq!(sends(&rig), vec![]);
    assert!(rig.finished(&run));
}
