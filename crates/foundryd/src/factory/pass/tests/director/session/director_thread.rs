use super::*;
use foundry_proto::director_thread::{DirectorEventKind, DirectorWork};

const TRANSCRIPT: &str = "/home/f/.claude/projects/p/7b1c.jsonl";

fn answered(transcript: Option<&str>) -> DirectorResult {
    DirectorResult::Answer {
        text: "Use the shared login.".into(),
        citations: vec![Cited::Issue],
        learnings: Vec::new(),
        transcript: transcript.map(str::to_owned),
    }
}

fn drafted(rig: &mut Rig, result: DirectorResult) -> RunId {
    let run = started(rig);
    assert!(thread_events(rig).is_empty());
    show(rig, &run, None);
    script(rig, done(result));
    directed(rig, DIRECTOR);
    run
}

#[test]
fn a_sessions_draft_writes_one_event_with_its_text_and_its_work() {
    let mut rig = Rig::new();
    let run = drafted(&mut rig, answered(Some(TRANSCRIPT)));
    directed(&mut rig, DIRECTOR);

    let events = thread_events(&rig);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].event, DirectorEventKind::DraftMade);
    assert_eq!(events[0].text, "Use the shared login.");
    assert_eq!(events[0].project, Some(project_id()));
    assert_eq!(
        (events[0].issue, events[0].run.clone()),
        (Some(5.into()), Some(run))
    );
    assert_eq!(
        events[0].work,
        Some(DirectorWork {
            machine: builder_machine(),
            transcript: TRANSCRIPT.into(),
            turn: None,
        })
    );
}

#[test]
fn a_draft_whose_result_names_no_transcript_writes_its_event_with_no_work() {
    let mut rig = Rig::new();
    drafted(&mut rig, answered(None));

    let events = thread_events(&rig);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].event, DirectorEventKind::DraftMade);
    assert_eq!(events[0].work, None);
}

#[test]
fn a_draft_whose_event_was_not_stored_is_not_stored_and_a_later_pass_writes_both() {
    let mut rig = Rig::new();
    let run = started(&mut rig);
    show(&mut rig, &run, None);
    script(&rig, done(answered(Some(TRANSCRIPT))));
    rig.store
        .lock()
        .unwrap()
        .fail(crate::store::Op::ThreadEntry, 1);
    directed(&mut rig, DIRECTOR);
    assert!(thread_events(&rig).is_empty());
    assert_ne!(record(&rig, &run).unwrap().state, DirectorState::Drafted);

    script(&rig, done(answered(Some(TRANSCRIPT))));
    directed(&mut rig, DIRECTOR);
    directed(&mut rig, DIRECTOR);
    assert_eq!(record(&rig, &run).unwrap().state, DirectorState::Drafted);
    let events = thread_events(&rig);
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0].event, DirectorEventKind::DraftMade);
    assert!(events[0].work.is_some());
}

#[test]
fn a_session_that_hands_the_stop_to_a_person_writes_no_event() {
    let mut rig = Rig::new();
    drafted(
        &mut rig,
        DirectorResult::Person {
            reason: "Needs a product decision.".into(),
        },
    );
    assert!(thread_events(&rig).is_empty());
}
