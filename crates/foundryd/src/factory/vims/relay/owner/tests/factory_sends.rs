use super::*;
use crate::factory::vims::relay::sends::TurnRead;

fn idle(rig: &Rig, session: SessionId) -> Owner {
    let mut owner = Owner::new(factory_plan(session, 1));
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, START);
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(
        rig.record(session).unwrap().state,
        SessionState::Idle,
        "{:?}",
        rig.record(session)
    );
    owner
}

fn sends(rig: &Rig) -> usize {
    rig.execs("send").len()
}

fn reads(rig: &Rig) -> usize {
    rig.execs("read").len()
}

#[test]
fn a_queued_send_goes_out_as_send_one_once_the_session_is_idle() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);

    owner.send(1, "[foundry message 1] go".into(), Some("BODY".into()));
    rig.tick(&mut owner, a());

    let kept = rig.kept(session);
    assert_eq!(kept.typed, vec!["[foundry message 1] go".to_owned()]);
    assert_eq!(kept.bodies.get(&1).map(String::as_str), Some("BODY"));
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
    rig.ticks(&mut owner, a(), 3);
    assert_eq!(sends(&rig), 1, "a sent message is not sent again");
}

#[test]
fn a_queued_send_waits_while_the_session_works() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.send(1, "[foundry message 1] go".into(), None);
    rig.tick(&mut owner, a());
    rig.append(session, &marked(1));
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(rig.record(session).unwrap().state, SessionState::Working);

    owner.send(2, "[foundry message 2] more".into(), None);
    rig.ticks(&mut owner, a(), 3);

    assert_eq!(sends(&rig), 1);
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
}

#[test]
fn a_send_whose_answer_was_lost_settles_by_its_key_and_is_recorded_once() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    rig.vims.lose("foundry-relay-send");

    owner.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut owner, a(), 3);

    assert_eq!(rig.kept(session).typed.len(), 1);
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
    assert_eq!(sends(&rig), 1);
}

#[test]
fn a_send_the_script_refuses_makes_the_owner_read_the_journal_exactly_once() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    rig.append(session, PROMPT);
    rig.append(session, &stopped("a person's turn"));

    owner.send(1, "[foundry message 1] go".into(), None);
    let before = reads(&rig);
    rig.tick(&mut owner, a());
    assert_eq!(sends(&rig), 1);
    assert_eq!(rig.kept(session).typed.len(), 0, "the count was stale");
    assert_eq!(reads(&rig) - before, 1, "exactly one read after a refusal");
    rig.tick(&mut owner, a());
    assert_eq!(sends(&rig), 2, "the send repeats once the read is in");
    assert_eq!(rig.kept(session).typed.len(), 1);
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
}

#[test]
fn a_turn_is_written_pending_or_never_by_what_the_owner_stored() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.send(1, "[foundry message 1] go".into(), None);
    rig.tick(&mut owner, a());
    rig.append(session, &marked(1));
    rig.append(session, &stopped("the answer"));
    rig.ticks(&mut owner, a(), 2);
    let ctx = rig.ctx(a());

    assert_eq!(
        owner.turn(&ctx, 1),
        TurnRead::Written {
            message: "the answer".into(),
            error: None
        }
    );
    assert_eq!(owner.turn(&ctx, 2), TurnRead::Pending);

    owner.send(2, "[foundry message 2] next".into(), None);
    rig.tick(&mut owner, a());
    rig.append(session, &marked(2));
    rig.append(session, PROMPT);
    rig.append(session, &stopped("a person's answer"));
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(owner.turn(&rig.ctx(a()), 2), TurnRead::Never);
}

mod settled_by_exit_code {
    use super::*;

    #[test]
    fn a_send_whose_only_attempt_exited_not_ready_is_not_counted_sent_by_a_new_owner() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        rig.append(session, PROMPT);
        rig.append(session, &stopped("a person's turn"));
        owner.send(1, "[foundry message 1] go".into(), None);
        rig.tick(&mut owner, a());
        assert_eq!(sends(&rig), 1);
        assert_eq!(rig.kept(session).typed.len(), 0);
        assert_eq!(rig.record(session).unwrap().sent, None);

        let mut restarted = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut restarted, a(), 3);
        assert_eq!(restarted.sent(), None);
        assert_eq!(rig.record(session).unwrap().sent, None);
        assert_eq!(rig.kept(session).typed.len(), 0);
    }
}
