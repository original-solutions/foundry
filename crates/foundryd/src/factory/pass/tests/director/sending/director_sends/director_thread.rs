use super::*;
use foundry_proto::director_thread::DirectorEventKind;

#[test]
fn a_retry_sent_with_no_person_writes_its_draft_then_one_sent_event() {
    let mut rig = Rig::new();
    let sends = sends(&mut rig);

    directed(&mut rig, DIRECTOR);
    directed(&mut rig, DIRECTOR);

    assert_eq!(
        record(&rig, &sends.run).unwrap().decision,
        Some(DirectorDecision::Director)
    );
    let events = thread_events(&rig);
    assert_eq!(
        events
            .iter()
            .map(|event| (event.event.clone(), event.text.as_str(), event.work.clone()))
            .collect::<Vec<_>>(),
        [
            (DirectorEventKind::DraftMade, SERVER_FAILED, None),
            (DirectorEventKind::DraftSent, SERVER_FAILED, None),
        ]
    );
    assert!(events[0].place < events[1].place);
}
