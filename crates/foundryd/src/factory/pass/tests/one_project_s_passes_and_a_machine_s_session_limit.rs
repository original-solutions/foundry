use super::*;

const READY: [u64; 6] = [11, 12, 13, 14, 15, 16];

fn one_project() -> Rig {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 20);
    rig.shared.limits.insert(builder_machine(), limits(4));
    rig
}

fn placed_on_the_builder(rig: &Rig, issues: &[u64]) -> Vec<u64> {
    issues
        .iter()
        .copied()
        .filter(|issue| {
            rig.ledger
                .read(&RunId::new(REPO, *issue, 1).unwrap())
                .is_ok_and(|events| {
                    events.iter().any(|e| {
                        e.event == "claimed"
                            && e.data["machine"].as_str() == Some(&builder_machine().to_string())
                    })
                })
        })
        .collect()
}

fn waiting_for_a_machine(report: &PassReport, issues: &[u64]) -> Vec<u64> {
    issues
        .iter()
        .copied()
        .filter(|issue| {
            waiting_reason(report, *issue)
                .is_some_and(|reason| reason.starts_with("no machine can take it now"))
        })
        .collect()
}

#[test]
fn several_passes_before_the_next_sample_place_four_runs_on_a_machine_of_four() {
    let mut rig = one_project();
    let mut last = None;
    for pass in 0..5 {
        for issue in READY.chunks(2).nth(pass).unwrap_or_default() {
            rig.hub.ready(*issue);
        }
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        last = Some(report);
    }
    let last = last.unwrap();
    let placed = placed_on_the_builder(&rig, &READY);
    assert_eq!(placed.len(), 4, "{placed:?}: {last:?}");
    assert_eq!(rig.claimed_issues().len(), 4, "{last:?}");
    let left: Vec<u64> = READY.into_iter().filter(|i| !placed.contains(i)).collect();
    assert_eq!(waiting_for_a_machine(&last, &left), left, "{last:?}");
}

fn placed_as_on_the_day(rig: &Rig, issue: u64) {
    let run = RunId::new(REPO, issue, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let step = |step: String| Event::StepChanged { step };
    let workspace = uuid::Uuid::from_u128(0x5030_0000 + u128::from(issue));
    for event in [
        step(format!("approved {LABELED_AT}")),
        Event::Claimed {
            machine: builder_machine().to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        step(format!("workspace-requested fac/{issue}-1")),
        step(format!("workspace-created {workspace}")),
    ] {
        rig.ledger.write(&run, &event, &cause).unwrap();
    }
    rig.hub.issue(issue, &["factory:triage"]);
    rig.hub
        .edit(issue, |issue| issue.assignees = vec![LOGIN.into()]);
}

fn placed_runs_as_on_the_day_and_several_passes(restarted: bool) {
    let mut rig = one_project();
    let (earlier, ready) = READY.split_at(2);
    for issue in earlier {
        placed_as_on_the_day(&rig, *issue);
    }
    for issue in ready {
        rig.hub.ready(*issue);
    }
    if restarted {
        seed(&rig.book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
        assert_eq!(
            rig.book.lock().counted(&rig.view).get(&builder_machine()),
            Some(&2),
            "the seeded book holds the two runs on the builder"
        );
    }
    let mut last = None;
    for _ in 0..5 {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
        last = Some(report);
    }
    let last = last.unwrap();
    for issue in earlier {
        let events = rig
            .ledger
            .read(&RunId::new(REPO, *issue, 1).unwrap())
            .unwrap();
        assert!(
            events.iter().all(|e| e.event != "session_launched"),
            "no session of {issue} launched: {events:?}"
        );
    }
    let placed = placed_on_the_builder(&rig, &READY);
    assert_eq!(placed.len(), 4, "{placed:?}: {last:?}");
    assert_eq!(rig.claimed_issues().len(), 2, "{last:?}");
    let left: Vec<u64> = READY.into_iter().filter(|i| !placed.contains(i)).collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert_eq!(waiting_for_a_machine(&last, &left), left, "{last:?}");
}

#[test]
fn runs_placed_as_on_the_day_count_toward_the_limit_in_a_book_that_never_held_them() {
    placed_runs_as_on_the_day_and_several_passes(false);
}

#[test]
fn runs_placed_as_on_the_day_count_toward_the_limit_after_a_restart() {
    placed_runs_as_on_the_day_and_several_passes(true);
}

#[test]
fn a_placed_run_whose_session_the_samples_show_is_not_counted_twice() {
    use super::one_machine_s_session_limit_across_projects::{
        builder_at, builder_showing, session_5,
    };
    let mut rig = one_project();
    rig.shared.limits.insert(builder_machine(), limits(2));
    rig.worker.inner.on_start_session(Ok(session_5()));
    rig.view = builder_at(3, 0, true);
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
        "{report:?}"
    );
    rig.view = builder_showing(5, 1, 4);
    rig.hub.ready(7);
    rig.hub.ready(9);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), vec![5, 7], "{report:?}");
    assert_eq!(waiting_for_a_machine(&report, &[9]), vec![9], "{report:?}");
}
