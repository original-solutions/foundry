use super::*;
use foundry_proto::settings::{DirectorResponses, ProjectNeedsInfo};

fn opposed(rig: &mut Rig, mine: DirectorResponses, theirs: DirectorResponses) {
    rig.project_settings(|project| project.director_responses = mine);
    rig.shared
        .project_factory
        .entry(other_project())
        .or_default()
        .director_responses = theirs;
}

fn needs_info(word: ProjectNeedsInfo) -> DirectorResponses {
    DirectorResponses {
        needs_info: Some(word),
        ..Default::default()
    }
}

fn stuck_retry(word: StuckRetryMode) -> DirectorResponses {
    DirectorResponses {
        stuck_retry: Some(word),
        ..Default::default()
    }
}

#[test]
fn two_projects_under_one_default_each_draft_by_their_own_word() {
    use ProjectNeedsInfo::{Draft, Off};
    for fleet in [NeedsInfoMode::Draft, NeedsInfoMode::Off] {
        for (mine, theirs, drafts) in [(Draft, Off, 1), (Off, Draft, 0)] {
            let mut rig = Rig::new();
            drafting(&mut rig);
            rig.shared.director.needs_info = fleet;
            opposed(&mut rig, needs_info(mine), needs_info(theirs));
            rig.hub.issue(5, &["factory:needs-info"]);
            let run = stopped(&rig, 5, 1, Stop::default());

            let report = directed(&mut rig, DIRECTOR);

            assert_eq!(report.failed, None, "{report:?}");
            assert_eq!(
                record(&rig, &run).is_some(),
                drafts == 1,
                "{fleet:?} {mine:?}"
            );
            assert_eq!(
                rig.worker.director_sent.lock().unwrap().len(),
                drafts,
                "{fleet:?} {mine:?}"
            );
        }
    }
}

#[test]
fn two_projects_under_one_default_each_send_a_retry_by_their_own_word() {
    use StuckRetryMode::{Off, Send};
    for fleet in [Send, Off] {
        for (mine, theirs) in [(Send, Off), (Off, Send)] {
            let mut rig = Rig::new();
            let sent = sends(&mut rig);
            rig.shared.director.stuck_retry = fleet;
            opposed(&mut rig, stuck_retry(mine), stuck_retry(theirs));

            directed(&mut rig, DIRECTOR);

            if mine == Send {
                assert_eq!(sent.hand.posts(), 1, "{fleet:?}");
                assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
            } else {
                assert_eq!(record(&rig, &sent.run), None, "{fleet:?}");
                nothing_sent(&rig, &sent);
            }
        }
    }
}

#[test]
fn a_project_turned_off_does_not_send_a_retry_it_held() {
    let mut rig = Rig::new();
    let held = held_on_checks(&mut rig);
    opposed(
        &mut rig,
        stuck_retry(StuckRetryMode::Off),
        stuck_retry(StuckRetryMode::Send),
    );

    directed(&mut rig, DIRECTOR);

    nothing_sent(&rig, &held);
}

#[test]
fn a_project_s_own_send_waits_while_the_director_is_off_and_counts_again_once_it_is_on() {
    let mut rig = Rig::new();
    let sent = sends(&mut rig);
    rig.shared.director.stuck_retry = StuckRetryMode::Off;
    let own = stuck_retry(StuckRetryMode::Send);
    opposed(&mut rig, own, stuck_retry(StuckRetryMode::Off));
    rig.shared.director.paused = true;

    directed(&mut rig, DIRECTOR);

    nothing_sent(&rig, &sent);
    assert_eq!(
        rig.shared.project_factory[&project_id()].director_responses,
        own
    );

    rig.shared.director.paused = false;
    rig.clock.advance(SNAPSHOT_EVERY);
    directed(&mut rig, DIRECTOR);

    assert_eq!(sent.hand.posts(), 1);
    assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);
}
