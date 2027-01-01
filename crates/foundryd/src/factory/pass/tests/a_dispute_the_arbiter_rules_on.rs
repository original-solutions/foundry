use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::gate;
use crate::factory::github::Poster;

const COMMENT: &str = "https://github.com/rawphp/softfac/pull/12#issuecomment-77";
pub(super) const ARB: &str = "softfac-arbiter";
const STOP: &str = "F1 is wrong: the test already covers it.\n\nFACTORY-STOP: stuck";
const FINDING: &str = "F1 | blocker | src/a.rs:1 | it breaks | fix: mend it";

fn arbiter_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa01))
}

fn write(rig: &Rig, run: &RunId, event: Event) {
    rig.ledger
        .write(run, &event, &Cause::new(CauseStep::Start, "test"))
        .unwrap();
}

fn show(rig: &mut Rig, run: &RunId, arbiter: bool) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    let mut view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1))
        .held(
            builder_machine(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                review: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
        .speaks(builder_machine(), foundry_proto::messages::SANDBOX_SINCE)
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .session(session_record(builder_machine(), session, workspace, SessionState::Idle).at(3))
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 2,
            prompts: 2,
            question: false,
        });
    if arbiter {
        view = view.workspace(workspace_record(
            builder_machine(),
            arbiter_workspace(),
            &gate::arbiter_name(run, 1),
        ));
    }
    rig.view = view.build();
}

pub(super) fn disputing(rig: &mut Rig) -> RunId {
    rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n  arbiter: true\n");
    rig.project_settings(|p| p.director = ARB.into());
    rig.shared.director.disputed_finding = foundry_proto::settings::DisputedFindingMode::Rule;
    rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
        .with_arbiter_poster(Arc::new(|| {
            Ok(Poster {
                login: ARB.into(),
                token: "ghs_arbiter0123456789abcdefghij".into(),
            })
        }));
    let run = building_with_report(rig);
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    write(
        rig,
        &run,
        Event::PrOpened {
            pr: 12,
            url: format!("https://github.com/{REPO}/pull/12"),
        },
    );
    let machine = builder_machine();
    let gate_ws = WorkspaceId(uuid::Uuid::from_u128(0x6a7));
    for text in [
        "turn-read 1".to_owned(),
        format!("gate-session-requested 1 1 {SHA} main {machine} [\"It works.\"]"),
        format!("gate-created 1 {gate_ws}"),
        "gate-session-started 1 00000000-0000-0000-0000-0000000006e1".to_owned(),
        "gate-receipt-passed 1".to_owned(),
        format!("gate-passed {SHA} 16"),
        "gate-archived 1".to_owned(),
        format!("review-session-requested 1 2 {SHA} {machine} {gate_ws}"),
        "review-session-started 2".to_owned(),
    ] {
        write(rig, &run, Event::StepChanged { step: text });
    }
    write(
        rig,
        &run,
        Event::GateCleanupFailed {
            dir: gate::review_name(&run, 2),
            error: format!(
                "commit: {SHA}\nexit: 10\nfinding: {FINDING}\nlast: review-gate: open round 1 score 3/5 head {SHA} open 1/0 comment {COMMENT}\n"
            ),
        },
    );
    for text in [
        "gate-ended 2 10".to_owned(),
        "gate-archived 2".to_owned(),
        format!("review-saved 2 open 1 3 {SHA} 1 0 0 {COMMENT} F1"),
        "gate-failing 1 review".to_owned(),
        "gate-sending 1 1".to_owned(),
        "send-intent gate-failure 1 1 50".to_owned(),
        "send-typed gate-failure 1 1".to_owned(),
    ] {
        write(rig, &run, Event::StepChanged { step: text });
    }
    write(
        rig,
        &run,
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    );
    show(rig, &run, false);
    for _ in 0..6 {
        rig.worker.inner.on_turn(Ok(TurnText {
            message: STOP.into(),
            question: None,
            api_error: None,
        }));
    }
    run
}

pub(super) fn arbiter_starts(rig: &Rig) -> usize {
    rig.worker
        .inner
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::StartArbiter { .. }))
        .count()
}

fn gates_held(book: &Book) -> Option<u32> {
    book.lock().held.get(&project_id()).map(|held| held.gates)
}

#[test]
fn a_ruling_for_a_project_with_its_own_effort_starts_at_it() {
    let mut rig = Rig::new();
    disputing(&mut rig);
    rig.fleet_settings(|fleet| fleet.effort = "high".into());
    rig.project_settings(|project| project.effort = "low".into());
    let report = rig.pass();
    let starts = rig.worker.inner.arbiter_starts();
    let efforts: Vec<&str> = starts.iter().map(|start| start.effort.as_str()).collect();
    assert_eq!(efforts, ["low"], "{report:?}");
}

#[test]
fn a_pass_on_a_disputed_stop_starts_the_arbiter_and_holds_one_gate_slot() {
    let mut rig = Rig::new();
    let run = disputing(&mut rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
    assert_eq!(gates_held(&rig.book), Some(1), "{report:?}");
    let live = rig
        .status()
        .runs
        .into_iter()
        .find(|live| live.run == run)
        .expect("the run is live");
    assert!(live.holds_gate, "{live:?}");
}

#[test]
fn a_ruling_in_flight_keeps_its_gate_slot_on_the_next_pass_and_once_seeded() {
    let mut rig = Rig::new();
    let run = disputing(&mut rig);
    rig.pass();
    show(&mut rig, &run, true);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(arbiter_starts(&rig), 1, "{report:?}");
    assert_eq!(gates_held(&rig.book), Some(1), "{report:?}");
    let book = Book::default();
    seed(&book, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
    assert_eq!(gates_held(&book), Some(1));
}

#[test]
fn a_stop_by_hand_while_the_arbiter_rules_ends_the_arbiter_session() {
    let mut rig = Rig::new();
    let run = disputing(&mut rig);
    rig.pass();
    assert_eq!(arbiter_starts(&rig), 1);
    write(
        &rig,
        &run,
        Event::StopRequested {
            by: "operator".into(),
        },
    );
    show(&mut rig, &run, true);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        rig.worker.inner.calls().contains(&Call::EndSessions {
            workspace: arbiter_workspace()
        }),
        "{report:?}"
    );
}

mod a_projects_own_responses {
    use super::*;
    use crate::factory::worker::RulingStop;
    use foundry_proto::settings::{DirectorResponses, DisputedFindingMode};

    fn opposed(rig: &mut Rig, mine: DisputedFindingMode, theirs: DisputedFindingMode) {
        let word = |mode| DirectorResponses {
            disputed_finding: Some(mode),
            ..Default::default()
        };
        rig.project_settings(|project| project.director_responses = word(mine));
        rig.shared
            .project_factory
            .entry(other_project())
            .or_default()
            .director_responses = word(theirs);
    }

    fn ends_the_ruling(rig: &Rig) -> bool {
        rig.worker.inner.calls().contains(&Call::StopArbiter {
            workspace: arbiter_workspace(),
        })
    }

    #[test]
    fn two_projects_under_one_default_each_ask_a_ruling_by_their_own_word() {
        use DisputedFindingMode::{Off, Rule};
        for fleet in [Rule, Off] {
            for (mine, theirs, asked) in [(Rule, Off, 1), (Off, Rule, 0)] {
                let mut rig = Rig::new();
                disputing(&mut rig);
                rig.shared.director.disputed_finding = fleet;
                opposed(&mut rig, mine, theirs);

                let report = rig.pass();

                assert_eq!(report.failed, None, "{report:?}");
                assert_eq!(arbiter_starts(&rig), asked, "{fleet:?} {mine:?}");
            }
        }
    }

    #[test]
    fn a_running_ruling_ends_when_its_own_project_turns_it_off_and_not_when_another_does() {
        use DisputedFindingMode::{Off, Rule};
        for (mine, theirs, ended) in [(Off, Rule, true), (Rule, Off, false)] {
            let mut rig = Rig::new();
            let run = disputing(&mut rig);
            rig.pass();
            assert_eq!(arbiter_starts(&rig), 1);
            opposed(&mut rig, mine, theirs);
            show(&mut rig, &run, true);
            rig.worker.inner.on_stop_arbiter(Ok(RulingStop::BeforePost));

            let report = rig.pass();

            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(ends_the_ruling(&rig), ended, "{mine:?}");
            assert_eq!(
                rig.hub.labels(5) == ["factory:stuck"],
                ended,
                "{mine:?}: {:?}",
                rig.hub.labels(5)
            );
        }
    }

    #[test]
    fn a_project_s_own_rule_asks_nothing_while_the_director_is_off() {
        let mut rig = Rig::new();
        disputing(&mut rig);
        rig.shared.director.disputed_finding = DisputedFindingMode::Off;
        opposed(
            &mut rig,
            DisputedFindingMode::Rule,
            DisputedFindingMode::Off,
        );
        rig.shared.director.paused = true;

        let report = rig.pass();

        assert_eq!(report.failed, None, "{report:?}");
        assert_eq!(arbiter_starts(&rig), 0);
    }

    #[test]
    fn a_running_ruling_of_a_project_s_own_rule_ends_when_the_director_is_turned_off() {
        let mut rig = Rig::new();
        let run = disputing(&mut rig);
        rig.shared.director.disputed_finding = DisputedFindingMode::Off;
        opposed(
            &mut rig,
            DisputedFindingMode::Rule,
            DisputedFindingMode::Off,
        );
        rig.pass();
        assert_eq!(arbiter_starts(&rig), 1);
        rig.shared.director.paused = true;
        show(&mut rig, &run, true);

        let report = rig.pass();

        assert_eq!(report.failed, None, "{report:?}");
        assert!(ends_the_ruling(&rig), "{report:?}");
    }
}
