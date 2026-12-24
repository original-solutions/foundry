use super::*;

fn opened(pr: u64) -> Vec<Event> {
    vec![Event::PrOpened {
        pr,
        url: format!("https://github.com/{REPO}/pull/{pr}"),
    }]
}

#[test]
fn that_merges_after_the_directors_retry_is_held_at_the_claim() {
    let mut rig = Rig::new();
    sends_after(&mut rig, opened(12));
    directed(&mut rig, DIRECTOR);
    rig.hub.merge_at(12, "fac/5-1", "2031-05-06T08:00:00Z");
    assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);

    rig.fleet_settings(|factory| factory.max_gates = 1);
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = directed(&mut rig, DIRECTOR);
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.hub.labels(5), vec!["factory:proposed".to_string()]);
    assert_eq!(rig.ledger.next_attempt(REPO, 5).unwrap(), 2);
    let state = rig.hub.lock();
    let said: Vec<_> = state
        .comments
        .iter()
        .filter(|(_, issue, _, body)| *issue == 5 && body.contains("what is still owed"))
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
}

#[test]
fn starts_after_an_edit_by_an_instructor_whose_login_the_factory_also_uses() {
    let mut rig = Rig::new();
    rig.project.logins.push("tom".into());
    let sends = sends_after(&mut rig, opened(12));
    directed(&mut rig, DIRECTOR);
    rig.hub.merge_at(12, "fac/5-1", "2031-05-06T08:00:00Z");
    rig.fleet_settings(|factory| factory.max_gates = 1);
    rig.clock.advance(SNAPSHOT_EVERY);
    directed(&mut rig, DIRECTOR);
    assert_eq!(rig.hub.labels(5), vec!["factory:proposed".to_string()]);
    let held = record(&rig, &sends.run).unwrap();
    assert_eq!(held.state, DirectorState::Refused, "{held:?}");
    assert!(
        held.reason
            .as_deref()
            .is_some_and(|why| why.contains("#12")),
        "{held:?}"
    );

    rig.hub.edit(5, |issue| {
        issue.body = "Only the docs are still owed".into();
        issue.labels = vec!["factory:ready".into()];
    });
    rig.hub.edit_body(5, "tom", "2031-05-06T08:05:00Z");
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = directed(&mut rig, DIRECTOR);
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        rig.ledger.next_attempt(REPO, 5).unwrap(),
        3,
        "{:?} {report:?}",
        rig.hub.labels(5)
    );
}

#[test]
fn before_the_directors_answer_is_sent_is_held_at_the_claim() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);
    let cause = Cause::new(CauseStep::Start, "test");
    rig.ledger.write(&run, &opened(12)[0], &cause).unwrap();
    rig.hub.merge_at(12, "fac/5-1", "2031-05-06T08:00:00Z");
    assert_eq!(send(&rig, &run), Ok(()));
    assert_eq!(record(&rig, &run).unwrap().state, readied());
    assert_eq!(rig.hub.labels(5), vec!["factory:ready".to_string()]);

    rig.fleet_settings(|factory| factory.max_gates = 1);
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = directed(&mut rig, DIRECTOR);
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.hub.labels(5), vec!["factory:proposed".to_string()]);
    assert_eq!(rig.ledger.next_attempt(REPO, 5).unwrap(), 2);
    let held = record(&rig, &run).unwrap();
    assert_eq!(held.state, DirectorState::Refused, "{held:?}");
    let state = rig.hub.lock();
    let said: Vec<_> = state
        .comments
        .iter()
        .filter(|(_, issue, _, body)| *issue == 5 && body.contains("what is still owed"))
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
}
