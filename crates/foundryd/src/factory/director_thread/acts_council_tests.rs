use foundry_proto::director_thread::{CouncilAsked, CouncilVote};
use foundry_proto::factory::Provider;

use super::*;
use crate::factory::director_thread::body::numbered;

const QUESTION: &str = "Retry it or close it?";

fn council(question: &str) -> Value {
    json!({
        "do": "council",
        "question": question,
        "choices": ["Retry the run", "Close the issue"],
        "leaning": 1,
        "why": "It nearly passed.",
        "issues": [{ "repo": REPO, "issue": 7 }],
        "runs": [run(7)],
    })
}

fn without(change: impl FnOnce(&mut Value)) -> DirectorAct {
    let mut asked = council(QUESTION);
    change(&mut asked);
    listed(&list(&json!([asked]))).actions.remove(0)
}

fn reason(act: &DirectorAct) -> &str {
    match act {
        DirectorAct::NotTaken { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

fn vote(model: &str, choice: Option<u32>) -> CouncilVote {
    CouncilVote {
        member: "5".into(),
        provider: Provider::Claude,
        model: model.into(),
        choice,
        why: format!("{model} says so."),
    }
}

impl Machine {
    fn held(&self) -> (Vec<FactoryBody>, Results) {
        let held = self.store.lock().unwrap().director_thread().unwrap();
        let results = Results::of(self.records()).among(&held);
        (held, results)
    }

    fn council_ends(&self, state: DirectorActionState, decided: Option<u32>) -> CouncilPlace {
        self.nth_council_ends(0, state, decided)
    }

    fn nth_council_ends(
        &self,
        nth: usize,
        state: DirectorActionState,
        decided: Option<u32>,
    ) -> CouncilPlace {
        let (thread, _) = self.held();
        let (reply, index) = thread
            .iter()
            .filter_map(|body| match body {
                FactoryBody::DirectorReply(reply) => Some(reply),
                _ => None,
            })
            .flat_map(|reply| (0..reply.actions.len()).map(|index| (reply.clone(), index)))
            .filter(|(reply, index)| matches!(reply.actions[*index], DirectorAct::Council { .. }))
            .nth(nth)
            .unwrap();
        write(
            &self.store,
            self.id,
            DirectorAction {
                message: reply.message,
                reply: reply.place,
                at: "now".into(),
                index: u32::try_from(index).unwrap(),
                act: reply.actions[index].clone(),
                before: None,
                releases: Vec::new(),
                result: None,
                state,
                council: Some(CouncilAsked {
                    votes: vec![vote("fable", Some(1)), vote("gpt", decided.or(Some(2)))],
                    decided,
                    ..CouncilAsked::default()
                }),
            },
        )
        .unwrap();
        CouncilPlace {
            reply: reply.place,
            index: u32::try_from(index).unwrap(),
        }
    }

    fn carries_out(&self, items: &Value, decision: CouncilPlace) {
        let listed = listed(&list(items));
        self.thread()
            .reply_with(
                DirectorMessageId(Uuid::from_u128(1)),
                DirectorAnswer::Answered { text: listed.text },
                None::<DirectorWork>,
                Acted {
                    actions: listed.actions,
                    left: listed.left,
                    follow_up: false,
                    decision: Some(decision),
                },
            )
            .unwrap();
    }
}

fn due(follow_up: bool, decision: Option<CouncilPlace>) -> Due {
    Due {
        message: DirectorMessageId(Uuid::from_u128(1)),
        follow_up,
        decision,
    }
}

#[test]
fn a_question_is_read_with_its_choices_leaning_and_what_it_is_about() {
    let act = without(|asked| {
        asked["question"] = json!("  Retry it or close it?\n");
        asked["issues"][0]["repo"] = json!("https://github.com/acme/app");
    });
    let DirectorAct::Council {
        question,
        choices,
        leaning,
        why,
        issues,
        runs,
    } = act
    else {
        panic!("{act:?}");
    };
    assert_eq!(question, QUESTION);
    assert_eq!(choices, ["Retry the run", "Close the issue"]);
    assert_eq!((leaning, why.as_str()), (1, "It nearly passed."));
    assert_eq!(issues[0].repo, REPO);
    assert_eq!(issues[0].issue, 7);
    assert_eq!(runs, [run(7)]);
}

#[test]
fn a_question_that_is_not_whole_is_not_asked_and_says_what_it_lacks() {
    let cases: [(&str, Value, &str); 8] = [
        ("question", json!(" "), "Give the question."),
        ("choices", json!(["One"]), "Give two to four choices."),
        ("choices", json!(["One", " "]), "Give two to four choices."),
        (
            "choices",
            json!(["1", "2", "3", "4", "5"]),
            "Give two to four choices.",
        ),
        (
            "leaning",
            json!(0),
            "Give your leaning as the number of one of the choices.",
        ),
        (
            "leaning",
            json!(3),
            "Give your leaning as the number of one of the choices.",
        ),
        ("why", json!(""), "Say why you lean that way."),
        (
            "issues",
            json!([]),
            "Name the issues or runs the question is about.",
        ),
    ];
    for (field, value, says) in cases {
        let act = without(|asked| {
            asked[field] = value.clone();
            asked["runs"] = json!([]);
        });
        assert_eq!(reason(&act), says, "{field}: {value}");
    }
}

#[test]
fn four_choices_are_read() {
    let act = without(|asked| asked["choices"] = json!(["1", "2", "3", "4"]));
    assert!(matches!(act, DirectorAct::Council { .. }), "{act:?}");
}

#[test]
fn a_fourth_question_of_one_message_is_not_asked() {
    let asked: Vec<_> = ["a?", "b?", "c?", "d?"].into_iter().map(council).collect();
    let read = listed(&list(&json!(asked))).actions;
    assert!(
        read[..3]
            .iter()
            .all(|act| matches!(act, DirectorAct::Council { .. }))
    );
    assert_eq!(
        reason(&read[3]),
        "One message can ask the council at most three questions."
    );
}

#[test]
fn a_question_the_council_is_still_on_is_not_tried_as_an_action_and_holds_nothing_up() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION), { "do": "retry", "run": run(1) }]));
    me.settle();
    let (held, results) = me.held();
    assert!(!working(&held, &results));
    assert_eq!(next_turn(&held, &results), None);
    assert_eq!(me.records().len(), 1);
    assert_eq!(me.presses().len(), 1);
}

#[test]
fn a_decision_gives_one_turn_that_acts_on_what_the_question_named() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION)]));
    let place = me.council_ends(DirectorActionState::Done, Some(1));
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), Some(due(false, Some(place))));

    me.carries_out(&json!([{ "do": "retry", "run": run(7) }]), place);
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), None);
    me.settle();
    assert!(me.presses()[0].0.ends_with("/retry"));
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), None);
}

#[test]
fn two_decisions_of_one_reply_are_each_acted_on_in_their_order() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION), council("And the other?")]));
    let first = me.nth_council_ends(0, DirectorActionState::Done, Some(1));
    let second = me.nth_council_ends(1, DirectorActionState::Done, Some(2));
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), Some(due(false, Some(first))));

    me.carries_out(&json!([{ "do": "retry", "run": run(7) }]), first);
    me.settle();
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), Some(due(false, Some(second))));

    me.carries_out(
        &json!([{ "do": "label", "repo": REPO, "issue": 7, "label": "factory:ready" }]),
        second,
    );
    me.settle();
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), None);
    let pressed: Vec<_> = me.presses().into_iter().map(|(path, _)| path).collect();
    assert!(
        pressed.iter().any(|path| path.ends_with("/retry"))
            && pressed.iter().any(|path| path.ends_with("/state-label")),
        "{pressed:?}"
    );
}

#[test]
fn a_question_that_split_beside_a_decided_one_still_asks_the_person() {
    let me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION), council("And the other?")]));
    let place = me.nth_council_ends(0, DirectorActionState::Done, Some(1));
    me.nth_council_ends(1, refusal("The council did not agree."), None);
    let mut turns = Vec::new();
    for _ in 0..2 {
        let (held, results) = me.held();
        let next = next_turn(&held, &results).unwrap();
        me.thread()
            .reply_with(
                next.message,
                DirectorAnswer::Answered {
                    text: "Noted.".into(),
                },
                None::<DirectorWork>,
                Acted {
                    actions: Vec::new(),
                    left: 0,
                    follow_up: next.follow_up,
                    decision: next.decision,
                },
            )
            .unwrap();
        turns.push(next);
    }
    assert_eq!(turns, [due(false, Some(place)), due(true, None)]);
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), None);
}

#[test]
fn a_question_names_at_most_ten_issues_and_runs_together() {
    let named = |issues: u64, runs: u64| {
        without(|asked| {
            asked["issues"] = (1..=issues)
                .map(|issue| json!({ "repo": REPO, "issue": issue }))
                .collect();
            asked["runs"] = (1..=runs).map(|issue| json!(run(issue))).collect();
        })
    };
    assert!(matches!(named(6, 4), DirectorAct::Council { .. }));
    for (issues, runs) in [(6, 5), (11, 0), (0, 11)] {
        assert_eq!(
            reason(&named(issues, runs)),
            "Name at most ten issues and runs."
        );
    }
}

#[test]
fn a_decision_s_reply_that_lost_to_another_machines_does_nothing_twice() {
    let labels = github(&["factory:stuck"]);
    let mut me = Machine::new(ME, &labels);
    me.asked_to(&json!([council(QUESTION)]));
    let place = me.council_ends(DirectorActionState::Done, Some(1));
    let mut other = Machine::new(OTHER, &labels);
    me.hand_over(&other);
    let retry = json!([{ "do": "retry", "run": run(7) }]);
    other.carries_out(&retry, place);
    me.carries_out(&retry, place);
    other.settle();
    assert!(other.presses()[0].0.ends_with("/retry"));
    other.hand_over(&me);
    me.settle();
    assert_eq!(me.presses(), []);
    let results = Results::of(me.records());
    assert!(
        results
            .records()
            .filter(|held| matches!(held.act, DirectorAct::Retry { .. }))
            .all(|held| held.state == DirectorActionState::Done
                || held.state == refusal(OTHER_REPLY)),
        "{:?}",
        me.states()
    );
}

fn told(me: &Machine) -> Vec<(String, Value)> {
    me.presses()
        .into_iter()
        .filter(|(path, _)| path.ends_with("/issues/7/director-comment"))
        .map(|(path, body)| (path, body.unwrap()))
        .collect()
}

#[test]
fn what_the_council_decided_is_said_on_the_issue_the_action_changes() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION)]));
    let place = me.council_ends(DirectorActionState::Done, Some(1));
    me.carries_out(
        &json!([{ "do": "retry", "run": run(7) }, { "do": "label", "repo": REPO, "issue": 7, "label": "factory:ready" }]),
        place,
    );
    me.settle();
    let told = told(&me);
    assert_eq!(told.len(), 2);
    assert_eq!(told[0], told[1]);
    assert_eq!(
        told[0].1["key"],
        json!(format!(
            "{}-{}-{}-council",
            place.reply.seq, place.reply.by, place.index
        ))
    );
    assert_eq!(
        told[0].1["text"],
        json!(
            "The council decided this. It was asked: Retry it or close it?\n\nEvery member chose 1: Retry the run\n\nAn instructor's comment on this issue changes it."
        )
    );
    assert_eq!(me.records()[1].result, None);
}

#[test]
fn a_decision_some_members_missed_gives_their_count_and_no_account_or_machine_on_github() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION)]));
    let place = me.council_ends(DirectorActionState::Done, Some(1));
    let mut record = me.records()[0].clone();
    let asked = record.council.as_mut().unwrap();
    asked.members = ["fable", "opus"]
        .map(|model| foundry_proto::director_thread::CouncilMember {
            name: model.into(),
            provider: Provider::Claude,
            model: model.into(),
            effort: String::new(),
            account: None,
        })
        .to_vec();
    asked.missing = vec![foundry_proto::director_thread::CouncilAbsent {
        provider: Provider::Grok,
        reason: "ann@example.com is not signed in on studio-mac".into(),
    }];
    write(&me.store, me.id, record).unwrap();
    me.carries_out(&json!([{ "do": "retry", "run": run(7) }]), place);
    me.settle();
    let said = told(&me)[0].1["text"].as_str().unwrap().to_owned();
    assert!(
        said.contains("Every member that ran chose 1: Retry the run\n\n2 of 3 members ran. Grok: not available.\n\n"),
        "{said}"
    );
    assert!(!said.contains("ann@example.com"), "{said}");
    assert!(!said.contains("studio-mac"), "{said}");
}

#[test]
fn an_action_no_council_decided_says_nothing_of_one_on_the_issue() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([{ "do": "retry", "run": run(7) }]));
    me.settle();
    assert_eq!(me.presses().len(), 1);
}

#[test]
fn a_decision_github_does_not_take_is_named_beside_the_action_it_gave() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION)]));
    let place = me.council_ends(DirectorActionState::Done, Some(1));
    me.carries_out(&json!([{ "do": "retry", "run": run(7) }]), place);
    *me.cards.says_of_comments.lock().unwrap() = Some(Pressed::Answered {
        status: 200,
        body: json!({ "cannot_post": "GitHub is down." }),
    });
    me.settle();
    let held = me
        .records()
        .into_iter()
        .find(|held| matches!(held.act, DirectorAct::Retry { .. }))
        .unwrap();
    assert_eq!(told(&me).len(), 1);
    assert_eq!(held.state, DirectorActionState::Done);
    assert_eq!(
        held.result.as_deref(),
        Some("The council's decision was not posted on #7: GitHub is down.")
    );
}

#[test]
fn a_decision_s_turn_acts_on_nothing_the_question_did_not_name() {
    let outside = [
        json!({ "do": "retry", "run": run(8) }),
        json!({ "do": "stop", "run": run(8) }),
        json!({ "do": "close", "repo": REPO, "issue": 8, "reason": "not_needed", "why": "No." }),
        json!({ "do": "close", "repo": "acme/other", "issue": 7, "reason": "not_needed", "why": "No." }),
        json!({ "do": "comment", "repo": REPO, "issue": 8, "text": "Do it." }),
        json!({ "do": "label", "repo": REPO, "issue": 8, "label": "factory:ready" }),
        json!({ "do": "queue_note", "repo": REPO, "note": "#7 first" }),
        council("And now?"),
    ];
    for act in outside {
        let mut me = Machine::new(ME, &github(&["factory:stuck"]));
        me.asked_to(&json!([council(QUESTION)]));
        let place = me.council_ends(DirectorActionState::Done, Some(1));
        me.carries_out(&json!([act]), place);
        me.settle();
        let (held, results) = me.held();
        let reply = held
            .iter()
            .find_map(|body| match body {
                FactoryBody::DirectorReply(reply) if reply.decision.is_some() => Some(reply),
                _ => None,
            })
            .unwrap();
        let settings = me.store.lock().unwrap().settings().unwrap();
        assert_eq!(
            super::super::refusal(&settings, reply, &reply.actions[0], &results),
            Some(OUTSIDE),
            "{act}"
        );
        assert!(me.presses().is_empty(), "{act}");
    }
}

#[test]
fn a_refused_question_gives_the_turn_that_asks_the_person() {
    let me = Machine::new(ME, &github(&[]));
    me.asked_to(&json!([council(QUESTION)]));
    me.council_ends(refusal("The council split."), None);
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), Some(due(true, None)));
}

#[test]
fn a_decision_whose_action_was_refused_gives_a_turn_that_cannot_act() {
    let mut me = Machine::new(ME, &github(&["factory:stuck"]));
    me.asked_to(&json!([council(QUESTION)]));
    let place = me.council_ends(DirectorActionState::Done, Some(1));
    me.carries_out(&json!([{ "do": "retry", "run": run(8) }]), place);
    me.settle();
    let (held, results) = me.held();
    assert_eq!(next_turn(&held, &results), Some(due(true, Some(place))));
}

#[test]
fn no_question_is_asked_while_the_director_is_paused() {
    let me = Machine::new(ME, &github(&[]));
    me.asked_to(&json!([council(QUESTION)]));
    me.pause(true);
    let (held, results) = me.held();
    let Some(FactoryBody::DirectorReply(reply)) = held.last() else {
        panic!("{held:?}");
    };
    let settings = me.store.lock().unwrap().settings().unwrap();
    assert_eq!(
        super::super::refusal(&settings, reply, &reply.actions[0], &results),
        Some(PAUSED)
    );
}

#[test]
fn a_question_s_later_word_stands_over_the_one_that_says_it_waits() {
    let me = Machine::new(ME, &github(&[]));
    me.asked_to(&json!([council(QUESTION)]));
    me.council_ends(DirectorActionState::Asked, None);
    let waits = me.records().remove(0);
    me.council_ends(DirectorActionState::Done, Some(1));
    let ended = me.records().remove(0);
    for order in [
        vec![waits.clone(), ended.clone()],
        vec![ended.clone(), waits],
    ] {
        let results = Results::of(order);
        assert_eq!(results.records().next(), Some(&ended));
    }
}

#[test]
fn the_choices_are_numbered_from_one() {
    assert_eq!(numbered(&["A".into(), "B".into()]), "1. A\n2. B");
}
