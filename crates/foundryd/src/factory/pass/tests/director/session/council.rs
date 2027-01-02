use super::*;
use crate::factory::worker::DirectorCouncil;
use foundry_proto::factory::DirectorQuestion;
use foundry_proto::messages::COUNCIL_FIRST_SINCE;
use foundry_proto::settings::CouncilSeat;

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

fn seen(rig: &mut Rig, speaks: u16, run: &RunId) {
    let workspaces = match record(rig, run).map(|record| record.state) {
        Some(DirectorState::Drafting { machine, workspace }) => {
            let mut there = workspace_record(machine, workspace, &gate::director_name(run));
            there.body.branch = String::new();
            there.body.base = SHA.into();
            vec![there]
        }
        _ => vec![],
    };
    rig.view = fleet_for(Some(speaks), workspaces, None);
}

fn stop(rig: &mut Rig, first: bool) -> RunId {
    let run = ready(rig);
    members(rig, &["fable", "opus"]);
    council_first(rig, first);
    seen(rig, COUNCIL_FIRST_SINCE, &run);
    run
}

fn pass(rig: &mut Rig, run: &RunId) {
    seen(rig, COUNCIL_FIRST_SINCE, run);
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

#[test]
fn a_machine_below_the_councils_protocol_is_never_told_of_one() {
    let mut rig = Rig::new();
    let run = stop(&mut rig, false);
    seen(&mut rig, COUNCIL_FIRST_SINCE - 1, &run);
    directed(&mut rig, DIRECTOR);
    assert_eq!(told(&rig), [None]);

    let mut rig = Rig::new();
    let run = stop(&mut rig, true);
    seen(&mut rig, COUNCIL_FIRST_SINCE - 1, &run);
    directed(&mut rig, DIRECTOR);
    assert!(sends(&rig).is_empty());
    no_answer_went_out(&rig, &run);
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
