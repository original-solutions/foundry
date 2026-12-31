use super::*;
use crate::factory::director_records::Move;
use foundry_proto::director_thread::{DirectorEvent, DirectorEventKind};

const EDITED: &str = "Use the staging bucket.";

fn edit(rig: &Rig, run: &RunId) -> Result<(), String> {
    at_desk(rig, |desk, events| {
        said(
            desk.send_edited(run, events, me(), "studio", EDITED)
                .expect("the lease is held"),
        )
    })
}

fn only(rig: &Rig, run: &RunId, kind: &DirectorEventKind, text: &str) -> DirectorEvent {
    let events = thread_events(rig);
    assert_eq!(events.len(), 1, "{events:?}");
    let event = events[0].clone();
    assert_eq!((&event.event, event.text.as_str()), (kind, text));
    assert_eq!(event.project, Some(project_id()));
    assert_eq!(
        (event.issue, event.run.as_ref()),
        (Some(5.into()), Some(run))
    );
    assert_eq!(event.work, None);
    event
}

#[test]
fn a_persons_send_writes_one_sent_event_with_the_drafts_text() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);

    assert_eq!(send(&rig, &run), Ok(()));
    send(&rig, &run).unwrap_err();
    directed(&mut rig, DIRECTOR);

    only(&rig, &run, &DirectorEventKind::DraftSent, ANSWER);
}

#[test]
fn a_persons_edit_writes_one_edited_event_with_the_persons_text() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);

    assert_eq!(edit(&rig, &run), Ok(()));
    directed(&mut rig, DIRECTOR);

    only(&rig, &run, &DirectorEventKind::DraftEdited, EDITED);
}

#[test]
fn a_left_draft_writes_one_left_event_with_the_drafts_text() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);

    assert_eq!(leave(&rig, &run), Ok(()));
    let _ = leave(&rig, &run);
    send(&rig, &run).unwrap_err();

    only(&rig, &run, &DirectorEventKind::DraftLeft, ANSWER);
}

#[test]
fn a_leave_that_was_not_stored_writes_no_event() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);
    rig.store
        .lock()
        .unwrap()
        .fail(crate::store::Op::ApplyFactory, 1);

    leave(&rig, &run).unwrap_err();
    assert!(thread_events(&rig).is_empty());

    assert_eq!(leave(&rig, &run), Ok(()));
    only(&rig, &run, &DirectorEventKind::DraftLeft, ANSWER);
}

fn untold(rig: &Rig) {
    rig.store
        .lock()
        .unwrap()
        .fail(crate::store::Op::ThreadEntry, 1);
}

#[test]
fn a_leave_whose_event_was_not_stored_is_not_stored_and_the_next_writes_both() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);
    untold(&rig);

    leave(&rig, &run).unwrap_err();
    assert!(thread_events(&rig).is_empty());
    assert_eq!(record(&rig, &run).unwrap().state, DirectorState::Drafted);

    assert_eq!(leave(&rig, &run), Ok(()));
    only(&rig, &run, &DirectorEventKind::DraftLeft, ANSWER);
}

#[test]
fn a_send_whose_event_was_not_stored_is_told_by_a_later_pass_and_posts_once() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);
    untold(&rig);

    let _ = send(&rig, &run);
    assert!(thread_events(&rig).is_empty());
    assert_eq!(record(&rig, &run).unwrap().state, DirectorState::Sending);

    directed(&mut rig, DIRECTOR);
    directed(&mut rig, DIRECTOR);
    assert_eq!(record(&rig, &run).unwrap().state, readied());
    only(&rig, &run, &DirectorEventKind::DraftSent, ANSWER);
    assert_eq!(director_comments(&rig).len(), 1);
}

#[test]
fn a_posted_draft_whose_label_waits_writes_no_second_sent_event() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);
    let records = rig.ledger.director_records();
    let from = record(&rig, &run).unwrap().state.named();
    let sending = Move {
        decision: Some(DirectorDecision::Director),
        ..Move::to(DirectorState::Sending)
    };
    let sending = records.move_to(&run, from, sending).unwrap();
    let posted = Move {
        comment: Some(sent_url()),
        ..Move::to(DirectorState::Posted)
    };
    records
        .move_to(&run, sending.state.named(), posted)
        .unwrap();

    for refusal in ["no login", "no access"] {
        rig.tracker = Hiding::new(rig.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_director_poster(DirectorPosting::never(refusal.into()));
        at_desk(&rig, |desk, events| {
            desk.carry_on(&run, events).expect("the lease is held")
        });
        let waiting = record(&rig, &run).unwrap();
        assert_eq!(waiting.state, DirectorState::Posted);
        assert_eq!(waiting.reason.as_deref(), Some(refusal));
    }

    assert!(thread_events(&rig).is_empty());
}

#[test]
fn a_post_that_failed_writes_no_event_until_one_lands() {
    let mut rig = Rig::new();
    let (run, hand) = sendable(&mut rig);
    hand.faults().posts.push_back(Fault::Fail);

    send(&rig, &run).unwrap_err();
    assert!(thread_events(&rig).is_empty());

    assert_eq!(send(&rig, &run), Ok(()));
    only(&rig, &run, &DirectorEventKind::DraftSent, ANSWER);
}

#[test]
fn a_post_a_later_pass_finds_writes_its_event_once() {
    let mut rig = Rig::new();
    let (run, hand) = sendable(&mut rig);
    hand.faults().posts.push_back(Fault::Lose);
    hand.faults().reads = 1;
    send(&rig, &run).unwrap_err();
    assert!(thread_events(&rig).is_empty());

    directed(&mut rig, DIRECTOR);
    directed(&mut rig, DIRECTOR);

    assert_eq!(record(&rig, &run).unwrap().state, readied());
    only(&rig, &run, &DirectorEventKind::DraftSent, ANSWER);
}

#[test]
fn an_events_text_outlives_the_record_it_was_copied_from() {
    let mut rig = Rig::new();
    let (run, _hand) = sendable(&mut rig);
    assert_eq!(send(&rig, &run), Ok(()));
    let before = only(&rig, &run, &DirectorEventKind::DraftSent, ANSWER);

    rig.store
        .lock()
        .unwrap()
        .apply_factory(
            &FactoryRecord {
                owner: me(),
                version: 1_000_000,
                body: FactoryBody::Director(held(&run, 2, DirectorState::Waiting)),
            },
            me(),
        )
        .unwrap();

    assert_eq!(record(&rig, &run).unwrap().draft, None);
    assert_eq!(thread_events(&rig), vec![before]);
}
