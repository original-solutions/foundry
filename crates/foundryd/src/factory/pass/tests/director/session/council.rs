use super::*;
use crate::factory::runs::directing::BUSY;
use crate::factory::worker::DirectorCouncil;
use foundry_proto::factory::DirectorQuestion;
use foundry_proto::messages::COUNCIL_FIRST_SINCE;
use foundry_proto::settings::{CouncilSeat, Machine};

const WAITS: &str = "Waits for the council.";
const QUESTION: &str = "Which login should it use?";

fn members(rig: &mut Rig, models: &[&str]) {
    rig.shared.council.members = models
        .iter()
        .map(|model| CouncilSeat {
            model: Some((*model).to_owned()),
            ..CouncilSeat::default()
        })
        .collect();
}

fn council_first(rig: &mut Rig, on: bool) {
    rig.project_settings(|project| project.council_first = on);
}

fn seen(rig: &mut Rig, speaks: Option<u16>, run: &RunId) {
    let workspaces = match record(rig, run).map(|record| record.state) {
        Some(DirectorState::Drafting { machine, workspace }) => {
            let mut there = workspace_record(machine, workspace, &gate::director_name(run));
            there.body.branch = String::new();
            there.body.base = SHA.into();
            vec![there]
        }
        _ => vec![],
    };
    rig.view = fleet_for(speaks, workspaces, None);
}

fn stop(rig: &mut Rig, first: bool) -> RunId {
    let run = ready(rig);
    members(rig, &["fable", "opus"]);
    council_first(rig, first);
    seen(rig, Some(COUNCIL_FIRST_SINCE), &run);
    run
}

fn pass(rig: &mut Rig, run: &RunId) {
    seen(rig, Some(COUNCIL_FIRST_SINCE), run);
    directed(rig, DIRECTOR);
}

fn told(rig: &Rig) -> Vec<Option<DirectorCouncil>> {
    sends(rig)
        .into_iter()
        .map(|sent| sent.request.council)
        .collect()
}

fn asks() -> DirectorResult {
    DirectorResult::Council {
        question: QUESTION.into(),
        choices: vec!["The shared login".into(), "A new login".into()],
        leaning: 2,
        why: "A new one is cleaner.".into(),
    }
}

fn asked(rig: &mut Rig, first: bool) -> RunId {
    let run = stop(rig, first);
    directed(rig, DIRECTOR);
    script(rig, done(asks()));
    pass(rig, &run);
    run
}

fn council_says(rig: &Rig, run: &RunId, change: impl FnOnce(&mut DirectorQuestion)) {
    let mut record = record(rig, run).unwrap();
    change(record.council.as_mut().expect("a question"));
    rig.store
        .lock()
        .unwrap()
        .write_own_factory(me(), FactoryBody::Director(record))
        .unwrap();
}

fn no_answer_went_out(rig: &Rig, run: &RunId) {
    assert_eq!(record(rig, run).unwrap().draft, None);
    assert!(
        rig.hub.writes().iter().all(|w| !w.contains("comment")),
        "{:?}",
        rig.hub.writes()
    );
}

#[test]
fn a_switch_that_is_on_has_the_director_ask_before_it_drafts() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);

    assert_eq!(told(&rig), [Some(DirectorCouncil::First)]);
    assert_eq!(state_of(&rig, &run), Some(("waiting", Some(WAITS.into()))));
    let question = record(&rig, &run).unwrap().council.unwrap();
    assert_eq!(question.question, QUESTION);
    assert_eq!(question.choices, ["The shared login", "A new login"]);
    assert_eq!((question.leaning, question.open()), (2, true));
    no_answer_went_out(&rig, &run);
}

#[test]
fn a_run_starts_no_session_while_its_question_is_open() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    for _ in 0..3 {
        pass(&mut rig, &run);
    }

    assert_eq!(sends(&rig).len(), 1);
    assert_eq!(state_of(&rig, &run), Some(("waiting", Some(WAITS.into()))));
    no_answer_went_out(&rig, &run);
}

#[test]
fn a_council_that_does_not_decide_leaves_the_run_for_the_person_with_no_answer() {
    for first in [true, false] {
        let mut rig = Rig::new();
        let run = asked(&mut rig, first);
        council_says(&rig, &run, |question| {
            question.reason = Some("The council split.".into());
        });
        for _ in 0..3 {
            pass(&mut rig, &run);
        }

        assert_eq!(
            state_of(&rig, &run),
            Some(("left_for_person", Some("The council split.".into())))
        );
        assert_eq!(sends(&rig).len(), 1);
        no_answer_went_out(&rig, &run);
    }
}

#[test]
fn the_choice_the_council_made_becomes_the_draft_a_second_session_writes() {
    for first in [true, false] {
        let mut rig = Rig::new();
        let run = asked(&mut rig, first);
        council_says(&rig, &run, |question| question.asked.decided = Some(1));
        pass(&mut rig, &run);

        let sent = sends(&rig);
        assert_eq!(sent.len(), 2);
        assert_eq!((&*sent[0].run, &*sent[1].run), ("5-1-d1", "5-1-d2"));
        assert_eq!(
            sent[1].request.council,
            Some(DirectorCouncil::Decided {
                question: QUESTION.into(),
                choice: "The shared login".into(),
            })
        );

        script(&rig, done(answer()));
        pass(&mut rig, &run);
        assert_eq!(state_of(&rig, &run), Some(("drafted", None)));
        let draft = record(&rig, &run).unwrap();
        assert!(matches!(draft.draft, Some(DirectorDraft::Answer { .. })));
        assert_eq!(draft.council.unwrap().chosen(), Some("The shared login"));
    }
}

#[test]
fn a_second_question_after_the_council_decided_goes_to_the_person() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    council_says(&rig, &run, |question| question.asked.decided = Some(1));
    pass(&mut rig, &run);
    script(&rig, done(asks()));
    pass(&mut rig, &run);

    assert_eq!(
        state_of(&rig, &run),
        Some((
            "left_for_person",
            Some("The director asked the council again after it decided.".into())
        ))
    );
    no_answer_went_out(&rig, &run);
}

#[test]
fn a_switch_that_is_off_lets_the_director_draft_and_ask_only_when_it_is_unsure() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, false);
    directed(&mut rig, DIRECTOR);
    assert_eq!(told(&rig), [Some(DirectorCouncil::Unranked)]);
    script(&rig, done(answer()));
    pass(&mut rig, &run);

    assert_eq!(state_of(&rig, &run), Some(("drafted", None)));
    assert_eq!(record(&rig, &run).unwrap().council, None);
}

#[test]
fn a_switch_that_is_off_drafts_as_before_when_no_council_can_be_asked() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, false);
    members(&mut rig, &["fable"]);
    directed(&mut rig, DIRECTOR);
    assert_eq!(told(&rig), [None]);
    script(&rig, done(answer()));
    pass(&mut rig, &run);
    assert_eq!(state_of(&rig, &run), Some(("drafted", None)));
}

#[test]
fn a_switch_that_is_on_sends_a_run_no_council_can_answer_to_the_person() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, true);
    members(&mut rig, &["fable"]);
    directed(&mut rig, DIRECTOR);

    assert!(sends(&rig).is_empty());
    assert_eq!(
        state_of(&rig, &run),
        Some((
            "left_for_person",
            Some(
                "The council could not answer: it needs at least two members on different models."
                    .into()
            )
        ))
    );
    no_answer_went_out(&rig, &run);
}

fn listed(rig: &mut Rig) {
    rig.shared.machines = vec![Machine {
        id: builder_machine(),
        name: "builder".into(),
        address: String::new(),
        key: Hex::default(),
    }];
}

fn pass_at(rig: &mut Rig, speaks: Option<u16>, run: &RunId) {
    seen(rig, speaks, run);
    directed(rig, DIRECTOR);
}

const TOO_OLD: &str = "The director session cannot start: builder runs a Foundry too old to ask the council; update it";
const UNHEARD: &str =
    "The director session cannot start: builder has not said which Foundry it runs";

#[test]
fn a_machine_below_the_councils_protocol_is_never_told_of_one() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, false);
    listed(&mut rig);
    pass_at(&mut rig, Some(COUNCIL_FIRST_SINCE - 1), &run);
    assert_eq!(told(&rig), [None]);

    let mut rig = Rig::new();
    let run = stop(&mut rig, true);
    listed(&mut rig);
    pass_at(&mut rig, Some(COUNCIL_FIRST_SINCE - 1), &run);
    assert!(sends(&rig).is_empty());
    assert_eq!(
        state_of(&rig, &run),
        Some((
            "left_for_person",
            Some(
                "The council could not answer: builder runs a Foundry too old to ask the council; update it."
                    .into()
            )
        ))
    );
    no_answer_went_out(&rig, &run);
}

#[test]
fn a_decided_question_waits_with_its_reason_for_a_machine_that_can_be_told_the_choice() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    listed(&mut rig);
    council_says(&rig, &run, |question| question.asked.decided = Some(1));
    let mut versions = BTreeSet::new();
    for _ in 0..3 {
        pass_at(&mut rig, Some(COUNCIL_FIRST_SINCE - 1), &run);
        assert_eq!(
            state_of(&rig, &run),
            Some(("waiting", Some(TOO_OLD.into())))
        );
        let stored = rig.store.lock().unwrap().director_record(&run).unwrap();
        versions.insert(stored.expect("a record").version);
    }
    assert_eq!(versions.len(), 1, "{versions:?}");
    assert_eq!(sends(&rig).len(), 1);
    no_answer_went_out(&rig, &run);

    pass(&mut rig, &run);
    assert_eq!(state_of(&rig, &run), Some(("drafting", None)));
    assert_eq!(sends(&rig).len(), 2);
}

fn lost(rig: &mut Rig, run: &RunId) {
    script(rig, Ok(DirectorRead::from(Seen::Lost)));
    pass(rig, run);
}

#[test]
fn a_lost_first_session_is_started_again_to_ask_the_council() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, true);
    directed(&mut rig, DIRECTOR);
    lost(&mut rig, &run);

    let sent = sends(&rig);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].run, "5-1-d1");
    assert_eq!(sent[1].request.council, Some(DirectorCouncil::First));
    assert_eq!(state_of(&rig, &run), Some(("drafting", None)));
}

#[test]
fn a_lost_second_session_is_started_again_with_the_councils_choice() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    council_says(&rig, &run, |question| question.asked.decided = Some(1));
    pass(&mut rig, &run);
    lost(&mut rig, &run);

    let sent = sends(&rig);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2].run, "5-1-d2");
    assert_eq!(
        sent[2].request.council,
        Some(DirectorCouncil::Decided {
            question: QUESTION.into(),
            choice: "The shared login".into(),
        })
    );
    assert_eq!(state_of(&rig, &run), Some(("drafting", None)));
}

fn lost_after_the_council_decided(speaks: Option<u16>) -> (Rig, RunId) {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    listed(&mut rig);
    council_says(&rig, &run, |question| question.asked.decided = Some(1));
    pass(&mut rig, &run);
    script(&rig, Ok(DirectorRead::from(Seen::Lost)));
    pass_at(&mut rig, speaks, &run);
    (rig, run)
}

#[test]
fn a_lost_second_session_waits_with_its_reason_and_is_started_once_more() {
    let old = Some(COUNCIL_FIRST_SINCE - 1);
    let (mut rig, run) = lost_after_the_council_decided(old);
    for _ in 0..2 {
        assert_eq!(
            state_of(&rig, &run),
            Some(("waiting", Some(TOO_OLD.into())))
        );
        pass_at(&mut rig, old, &run);
    }
    assert_eq!(sends(&rig).len(), 2);

    pass(&mut rig, &run);
    assert_eq!(state_of(&rig, &run), Some(("drafting", None)));
    let sent = sends(&rig);
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[2].request.council,
        Some(DirectorCouncil::Decided {
            question: QUESTION.into(),
            choice: "The shared login".into(),
        })
    );

    lost(&mut rig, &run);
    assert_eq!(
        state_of(&rig, &run),
        Some(("left_for_person", Some(NO_ANSWER.into())))
    );
    assert_eq!(sends(&rig).len(), 3);
}

#[test]
fn a_lost_second_session_on_a_machine_of_unknown_protocol_keeps_no_slot() {
    let (rig, run) = lost_after_the_council_decided(None);
    assert_eq!(
        state_of(&rig, &run),
        Some(("waiting", Some(UNHEARD.into())))
    );
    assert_eq!(sends(&rig).len(), 2);
}

#[test]
fn a_run_that_waits_for_a_capable_machine_leaves_its_slot_to_the_next_run() {
    for lost_first in [false, true] {
        let mut rig = Rig::new();
        let run = asked(&mut rig, true);
        listed(&mut rig);
        council_says(&rig, &run, |question| question.asked.decided = Some(1));
        if lost_first {
            pass(&mut rig, &run);
            script(&rig, Ok(DirectorRead::from(Seen::Lost)));
        }
        council_first(&mut rig, false);
        rig.fleet_settings(|fleet| fleet.max_gates = 1);
        let second = second_stop(&rig);
        rig.memo.snapshot = None;
        for _ in 0..if lost_first { 2 } else { 1 } {
            pass_at(&mut rig, Some(COUNCIL_FIRST_SINCE - 1), &run);
        }

        assert_eq!(
            state_of(&rig, &run),
            Some(("waiting", Some(TOO_OLD.into())))
        );
        assert_eq!(state_of(&rig, &second).map(|s| s.0), Some("drafting"));
    }
}

fn an_old_and_a_capable_machine(capable_load: f64) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(me(), 0).with(|s| s.load_per_core = capable_load))
        .sample(sample(builder_machine(), 0))
        .held(me(), builder_held())
        .held(builder_machine(), builder_held())
        .speaks(me(), COUNCIL_FIRST_SINCE)
        .speaks(builder_machine(), COUNCIL_FIRST_SINCE - 1)
        .build()
}

#[test]
fn a_decided_question_goes_to_the_machine_that_can_be_told_the_choice() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    listed(&mut rig);
    rig.shared.limits.insert(me(), limits(1));
    rig.shared.limits.insert(builder_machine(), limits(8));
    council_says(&rig, &run, |question| question.asked.decided = Some(1));

    rig.view = an_old_and_a_capable_machine(5.0);
    directed(&mut rig, DIRECTOR);
    let (state, reason) = state_of(&rig, &run).expect("a record");
    assert_eq!(state, "waiting");
    let reason = reason.expect("a reason");
    assert!(reason.starts_with(BUSY), "{reason}");
    assert_eq!(sends(&rig).len(), 1);

    rig.view = an_old_and_a_capable_machine(0.0);
    directed(&mut rig, DIRECTOR);
    let state = record(&rig, &run).unwrap().state;
    assert!(
        matches!(state, DirectorState::Drafting { machine, .. } if machine == me()),
        "{state:?}"
    );
    assert_eq!(sends(&rig).len(), 2);
}

#[test]
fn a_question_another_machine_held_is_taken_over_whole_by_the_next_coordinator() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, true);
    let asked = foundry_proto::director_thread::CouncilAsked {
        votes: vec![foundry_proto::director_thread::CouncilVote {
            member: "Member 1".into(),
            provider: foundry_proto::factory::Provider::Claude,
            model: "opus".into(),
            choice: Some(2),
            why: "It is cleaner.".into(),
        }],
        ..Default::default()
    };
    let question = DirectorQuestion {
        question: QUESTION.into(),
        choices: vec!["The shared login".into(), "A new login".into()],
        leaning: 2,
        why: "A new one is cleaner.".into(),
        asked,
        reason: None,
    };
    let mut theirs = held(&run, 0, DirectorState::Waiting);
    theirs.reason = Some(WAITS.into());
    theirs.council = Some(question.clone());
    put(&rig, MachineId::random(), theirs);
    let mine = |rig: &Rig| rig.store.lock().unwrap().director_questions(me()).unwrap();
    assert!(mine(&rig).is_empty());

    pass(&mut rig, &run);

    let stored = rig.store.lock().unwrap().director_record(&run).unwrap();
    let stored = stored.expect("a record");
    assert_eq!(stored.owner, me());
    assert_eq!(stored.record.council.as_ref(), Some(&question));
    assert_eq!(state_of(&rig, &run), Some(("waiting", Some(WAITS.into()))));
    let open = mine(&rig);
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].record.council.as_ref(), Some(&question));
    assert!(sends(&rig).is_empty());
}

#[test]
fn the_runs_card_carries_the_question_while_the_council_answers_it() {
    let mut rig = Rig::new();
    let run = asked(&mut rig, true);
    pass(&mut rig, &run);

    let shown = shown_draft(&rig, &run).expect("a draft on the card");
    assert_eq!(shown.state, "waiting");
    assert_eq!(shown.council.unwrap().question, QUESTION);
}
