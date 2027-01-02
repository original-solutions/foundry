use std::collections::BTreeMap;

use foundry_proto::director_thread::{
    DirectorAct, DirectorAction, DirectorActionState, DirectorIssue,
};
use foundry_proto::factory::RunId;

use crate::factory::arbiter::{Finding, REASON_LIMIT, Ruling, Verdict};
use crate::factory::decision;
use crate::factory::director_thread::asking::{SPLIT, TO_A_PERSON};
use crate::factory::director_thread::{EventActs, body};
use crate::factory::text::{reason_line, short_sha, unverified_block};

pub const STANDS: &str = "The finding stands";
pub const WRONG: &str = "The finding is wrong";
pub const WAITS: &str = "the council is voting on a disputed finding";
const FINDING_LIMIT: usize = 2_000;
const LINE_LIMIT: usize = 200;

pub struct Disputed<'a> {
    pub run: &'a RunId,
    pub repo: &'a str,
    pub url: &'a str,
    pub head: &'a str,
    pub said: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Council {
    NotAsked,
    Waits,
    Ended(Vec<Answer>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub id: String,
    pub decided: Option<Ruling>,
    pub said: String,
}

fn unsure(rulings: &[Ruling]) -> impl Iterator<Item = &Ruling> {
    rulings
        .iter()
        .filter(|ruling| ruling.verdict == Verdict::Unsure)
}

fn opening(id: &str) -> String {
    format!("A review's finding {} is disputed.", line(id))
}

fn line(text: &str) -> String {
    reason_line(text, LINE_LIMIT)
}

fn question(about: &Disputed<'_>, finding: &Finding, objection: &str) -> String {
    let what: String = [finding.title.trim(), finding.fix.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
        .chars()
        .take(FINDING_LIMIT)
        .collect();
    let objection = if objection.trim().is_empty() {
        "The build session gave no reason.".to_owned()
    } else {
        format!(
            "Why the build session says the finding is wrong:\n\n{}",
            unverified_block(objection)
        )
    };
    format!(
        "{} The review of {} at commit {} found it, and the build session of run {} says it is \
         wrong. Does the finding stand?\n\nThe finding, {} at {}:\n\n{}\n\n{objection}",
        opening(&finding.id),
        about.url,
        short_sha(about.head),
        about.run,
        line(&finding.severity),
        line(&finding.site),
        unverified_block(&what),
    )
}

pub fn acts(about: &Disputed<'_>, rulings: &[Ruling], findings: &[String]) -> Vec<DirectorAct> {
    let findings: BTreeMap<String, Finding> = findings
        .iter()
        .filter_map(|line| Finding::parse(line))
        .map(|finding| (finding.id.clone(), finding))
        .collect();
    let ids: Vec<&str> = rulings.iter().map(|ruling| ruling.id.as_str()).collect();
    let asked: Option<Vec<DirectorAct>> = unsure(rulings)
        .map(|ruling| {
            let finding = findings.get(&ruling.id)?;
            let objection = decision::objection(about.said, &ruling.id, &ids);
            Some(DirectorAct::Council {
                question: question(about, finding, &objection),
                choices: vec![STANDS.to_owned(), WRONG.to_owned()],
                leaning: 0,
                why: ruling.reason.clone(),
                issues: vec![DirectorIssue {
                    repo: about.repo.to_owned(),
                    issue: about.run.issue(),
                }],
                runs: vec![about.run.clone()],
                commit: Some(about.head.to_owned()),
            })
        })
        .collect();
    asked.unwrap_or_default()
}

fn asks_about(act: &DirectorAct, head: &str, id: &str) -> bool {
    matches!(act, DirectorAct::Council { question, commit: Some(commit), .. }
        if commit == head && question.starts_with(&opening(id)))
}

pub fn read(
    event: Option<&EventActs>,
    head: &str,
    rulings: &[Ruling],
    gave_up: Option<&str>,
) -> Council {
    let Some(event) = event else {
        return Council::NotAsked;
    };
    let open: Vec<&Ruling> = unsure(rulings).collect();
    let ours = event.acts.len() == open.len()
        && open
            .iter()
            .zip(&event.acts)
            .all(|(ruling, (act, _))| asks_about(act, head, &ruling.id));
    if open.is_empty() || !ours {
        return Council::NotAsked;
    }
    let waits = event
        .acts
        .iter()
        .any(|(_, held)| held.as_ref().is_none_or(|held| !held.state.ended()));
    if waits && gave_up.is_none() {
        return Council::Waits;
    }
    Council::Ended(
        open.into_iter()
            .zip(&event.acts)
            .map(|(ruling, (act, held))| answer(ruling, act, held.as_ref(), gave_up))
            .collect(),
    )
}

fn answer(
    ruling: &Ruling,
    act: &DirectorAct,
    held: Option<&DirectorAction>,
    gave_up: Option<&str>,
) -> Answer {
    let asked = held.and_then(|held| held.council.as_ref());
    let votes = body::council_said(act, asked);
    let chosen = held
        .filter(|held| held.state == DirectorActionState::Done)
        .and(asked)
        .and_then(|asked| match asked.decided? {
            1 => Some(Verdict::Stands),
            2 => Some(Verdict::Wrong),
            _ => None,
        });
    let decided = chosen.zip(asked).map(|(verdict, asked)| {
        let share = REASON_LIMIT / asked.votes.len().max(1);
        let reasons: Vec<String> = asked
            .votes
            .iter()
            .map(|vote| reason_line(&format!("{}: {}", vote.model, vote.why), share))
            .collect();
        Ruling {
            id: ruling.id.clone(),
            verdict,
            reason: reason_line(
                &format!("The council decided this. {}", reasons.join(" ")),
                REASON_LIMIT,
            ),
        }
    });
    let ended = match held.map(|held| &held.state) {
        Some(DirectorActionState::Refused { reason } | DirectorActionState::Unknown { reason }) => {
            reason.as_str()
        }
        Some(DirectorActionState::Done) if decided.is_some() => "",
        Some(DirectorActionState::Done) => SPLIT,
        _ => gave_up.unwrap_or(TO_A_PERSON),
    };
    Answer {
        id: ruling.id.clone(),
        decided,
        said: [ended, votes.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

pub fn decided_note(ids: &[String]) -> String {
    format!(
        "The council decided {}. An instructor's comment changes it.",
        ids.iter().map(|id| line(id)).collect::<Vec<_>>().join(", ")
    )
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;
    use crate::factory::runs::testing::run_id;

    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

    fn asked(findings: &[&str]) -> Vec<DirectorAct> {
        let run = run_id(7);
        let about = Disputed {
            run: &run,
            repo: "o/r",
            url: "https://github.com/o/r/pull/12",
            head: HEAD,
            said: "F1 is wrong: covered.\nF2 is wrong: the doc says so.",
        };
        let rulings = ["F1", "F2"].map(|id| Ruling {
            id: id.into(),
            verdict: Verdict::Unsure,
            reason: "unclear".into(),
        });
        let findings: Vec<String> = findings.iter().map(|line| (*line).to_owned()).collect();
        acts(&about, &rulings, &findings)
    }

    fn event(acts: Vec<DirectorAct>) -> EventActs {
        EventActs {
            acts: acts.into_iter().map(|act| (act, None)).collect(),
        }
    }

    fn rulings(ids: &[&str]) -> Vec<Ruling> {
        ids.iter()
            .map(|id| Ruling {
                id: (*id).into(),
                verdict: Verdict::Unsure,
                reason: "unclear".into(),
            })
            .collect()
    }

    const F1: &str = "F1 | high | src/a.rs:3 | No test | Add one";
    const F2: &str = "F2 | low | docs/b.md:9 | Stale line | Fix it";

    #[test]
    fn each_question_holds_its_own_finding_and_objection() {
        let asked = asked(&[F1, F2]);
        assert_eq!(asked.len(), 2);
        let [
            DirectorAct::Council { question: one, .. },
            DirectorAct::Council { question: two, .. },
        ] = asked.as_slice()
        else {
            panic!("{asked:?}");
        };
        for held in [
            "finding F1 ",
            "high at src/a.rs:3",
            "No test",
            "Add one",
            "covered.",
        ] {
            assert!(one.contains(held), "{held} in {one}");
        }
        assert!(!one.contains("the doc says so"), "{one}");
        assert!(!one.contains("unclear"), "{one}");
        assert!(two.contains("the doc says so"), "{two}");
        assert!(!two.contains("covered."), "{two}");
    }

    #[test]
    fn a_finding_whose_line_is_not_kept_asks_nothing() {
        assert!(asked(&[F1]).is_empty());
    }

    #[test]
    fn a_question_of_another_commit_or_another_finding_is_not_this_rulings() {
        let event = event(asked(&[F1, F2]));
        let both = rulings(&["F1", "F2"]);
        assert_eq!(read(Some(&event), HEAD, &both, None), Council::Waits);
        for (head, ids) in [
            (
                "fedcba9876543210fedcba9876543210fedcba98",
                ["F1", "F2"].as_slice(),
            ),
            (HEAD, &["F2", "F1"]),
            (HEAD, &["F1"]),
            (HEAD, &["F1", "F3"]),
        ] {
            assert_eq!(
                read(Some(&event), head, &rulings(ids), None),
                Council::NotAsked,
                "{head} {ids:?}"
            );
        }
        assert_eq!(read(None, HEAD, &both, None), Council::NotAsked);
    }

    #[test]
    fn a_wait_that_is_given_up_ends_with_its_reason() {
        let event = event(asked(&[F1, F2]));
        let Council::Ended(answers) = read(
            Some(&event),
            HEAD,
            &rulings(&["F1", "F2"]),
            Some("It was turned off."),
        ) else {
            panic!("the wait did not end");
        };
        assert_eq!(answers.len(), 2);
        for answer in answers {
            assert_eq!(answer.decided, None);
            assert!(
                answer.said.starts_with("It was turned off."),
                "{}",
                answer.said
            );
        }
    }

    #[test]
    fn a_choice_on_a_question_that_did_not_end_well_is_no_ruling() {
        let act = asked(&[F1, F2]).remove(0);
        let held = |state| DirectorAction {
            message: foundry_proto::director_thread::DirectorMessageId(uuid::Uuid::nil()),
            reply: foundry_proto::settings::Stamp {
                seq: 1,
                by: foundry_proto::ids::MachineId(uuid::Uuid::nil()),
            },
            index: 0,
            at: "2026-10-04T10:30:00Z".into(),
            act: act.clone(),
            before: None,
            releases: Vec::new(),
            result: None,
            council: Some(foundry_proto::director_thread::CouncilAsked {
                decided: Some(2),
                ..Default::default()
            }),
            state,
        };
        let decided = |state| {
            let event = EventActs {
                acts: vec![(act.clone(), Some(held(state)))],
            };
            let Council::Ended(mut answers) = read(Some(&event), HEAD, &rulings(&["F1"]), None)
            else {
                panic!("the question did not end");
            };
            answers.remove(0).decided.map(|ruling| ruling.verdict)
        };
        assert_eq!(decided(DirectorActionState::Done), Some(Verdict::Wrong));
        for reason in ["It was turned off.", "The run moved on."] {
            let reason = reason.to_owned();
            assert_eq!(
                decided(DirectorActionState::Refused {
                    reason: reason.clone()
                }),
                None
            );
            assert_eq!(decided(DirectorActionState::Unknown { reason }), None);
        }
    }
}
