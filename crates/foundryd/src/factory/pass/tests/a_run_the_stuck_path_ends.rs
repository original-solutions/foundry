use super::*;
use crate::factory::runs::testing::issue_views;

fn stop_asked_for(rig: &Rig) -> RunId {
    rig.hub.issue(5, &["factory:building"]);
    rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
    let run = rig.run_in(5, 1, State::Building);
    rig.ledger
        .write(
            &run,
            &Event::StopRequested {
                by: "operator".into(),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    run
}

fn said_once(report: &PassReport, run: &RunId) -> String {
    let said: Vec<&String> = report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, said)| said)
        .collect();
    assert_eq!(said.len(), 1, "{report:?}");
    said[0].clone()
}

fn outcome_of(rig: &Rig, run: &RunId) -> serde_json::Value {
    let finished = rig.ledger.read(run).unwrap().pop().unwrap();
    assert_eq!(finished.event, "finished");
    finished.data
}

#[test]
fn a_run_that_goes_stuck_is_said_to_be_stuck() {
    let mut rig = Rig::new();
    let run = stop_asked_for(&rig);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_once(&report, &run), "stuck: stopped by hand");
    assert_eq!(outcome_of(&rig, &run)["outcome"], "stuck");
    assert_eq!(rig.hub.labels(5), ["factory:stuck"]);
}

#[test]
fn a_run_whose_issue_a_person_closed_during_the_pass_is_said_to_be_abandoned() {
    let mut rig = Rig::new();
    let run = stop_asked_for(&rig);
    rig.hub.close_after("issue view 5", 1, 5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_once(&report, &run), "stop: Abandoned");
    assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
    let finished = outcome_of(&rig, &run);
    assert_eq!(finished["outcome"], "stuck");
    assert!(rig.hub.labels(5).iter().all(|l| l != "factory:stuck"));
}

#[test]
fn a_run_whose_own_merge_closed_the_issue_during_the_pass_is_said_to_be_ended() {
    let mut rig = Rig::new();
    let run = stop_asked_for(&rig);
    rig.ledger
        .write(
            &run,
            &Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    {
        let mut hub = rig.hub.lock();
        hub.pulls.insert(12, "fac/5-1".into());
        hub.merged.insert(12);
    }
    rig.hub.close_after("issue view 5", 1, 5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_once(&report, &run), "stop: Ended");
    assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
    assert_eq!(outcome_of(&rig, &run)["pr_end"], "merged");
}

fn past_its_time_limit(rig: &mut Rig) -> RunId {
    use crate::wall::system_ms;
    const TWO_HOURS_MS: u64 = 2 * 60 * 60 * 1000;
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(|| system_ms() - TWO_HOURS_MS));
    let run = super::following_a_building_run::building_with_report(rig);
    rig.ledger = rig.ledger.at(1).with_wall(Arc::new(system_ms));
    rig.ledger
        .write(
            &run,
            &Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    rig.hub.lock().pulls.insert(12, "fac/5-1".into());
    run
}

#[test]
fn a_run_past_its_time_limit_whose_issue_a_person_closed_during_the_pass_is_said_to_be_abandoned() {
    let mut rig = Rig::new();
    let run = past_its_time_limit(&mut rig);
    rig.hub.close_after("issue view 5", 1, 5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_once(&report, &run), "limit: Abandoned");
    assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
    let finished = rig.ledger.read(&run).unwrap().pop().unwrap();
    assert_eq!(finished.event, "finished");
    assert_eq!(finished.data["outcome"], "stuck");
    assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
}

#[test]
fn a_run_past_its_time_limit_whose_own_merge_closed_the_issue_during_the_pass_is_said_to_be_ended()
{
    let mut rig = Rig::new();
    let run = past_its_time_limit(&mut rig);
    rig.hub.lock().merged.insert(12);
    rig.hub.close_after("issue view 5", 1, 5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(said_once(&report, &run), "limit: Ended");
    assert_eq!(issue_views(&rig.hub.calls(), 5), 2, "{:?}", rig.hub.calls());
    assert_eq!(outcome_of(&rig, &run)["pr_end"], "merged");
}
