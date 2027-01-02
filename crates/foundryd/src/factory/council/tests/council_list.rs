use std::path::Path;

use foundry_proto::ids::LensId;
use foundry_proto::settings::AddedLens;
use foundry_proto::settings::CouncilLens::{self, Correctness, Intent, ShippingRisk};

use super::*;
use foundry_proto::factory::Provider;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn started(lenses: &[CouncilLens]) -> Vec<CouncilSeatStart> {
    lenses
        .iter()
        .map(|lens| CouncilSeatStart {
            lens: *lens,
            provider: Provider::Claude,
            model: "opus".to_owned(),
            effort: "high".to_owned(),
            account: None,
            added: None,
        })
        .collect()
}

fn answered(lenses: &[CouncilLens]) -> Vec<CouncilSeatEnd> {
    lenses
        .iter()
        .map(|lens| CouncilSeatEnd {
            lens: *lens,
            model: "opus".to_owned(),
            effort: "high".to_owned(),
            ready: false,
            win: Some(Win::High),
            risk: Some(Risk::Low),
        })
        .collect()
}

fn held(n: usize, text: &str) -> Held {
    Held {
        id: format!("c{n}"),
        text: text.to_owned(),
        site: Site::At {
            path: "crates/foundryd/src/factory/council.rs".to_owned(),
            line: 1200,
        },
        state: State::Open,
        head: HEAD.to_owned(),
        raised_ms: 0,
    }
}

fn record(seats: &[CouncilSeatEnd], open: &[Held]) -> String {
    record_of(&[], seats, open)
}

fn record_of(started: &[CouncilSeatStart], seats: &[CouncilSeatEnd], open: &[Held]) -> String {
    record_text(
        &Posted {
            repo: "acme/widgets",
            review: 1,
            head: HEAD,
            base: HEAD,
            seats,
            started,
            missing: &[],
            open: &open.iter().collect::<Vec<_>>(),
            passed: false,
        },
        &str::to_owned,
    )
}

#[test]
fn a_review_is_answered_only_by_every_seat_it_started_with() {
    let five = [Correctness, Correctness, Correctness, ShippingRisk, Intent];
    let kept = started(&five);

    assert!(all_answered(Some(&kept), &answered(&five)));
    assert!(!all_answered(Some(&kept), &answered(&five[1..])));
    assert!(!all_answered(Some(&kept), &answered(&five[..4])));
    assert!(!all_answered(Some(&kept), &answered(&CouncilLens::ALL)));
    assert!(!all_answered(
        Some(&started(&CouncilLens::ALL)),
        &answered(&five)
    ));
}

#[test]
fn a_review_with_no_seats_on_record_needs_the_three_it_had() {
    assert!(all_answered(None, &answered(&CouncilLens::ALL)));
    assert!(all_answered(
        None,
        &answered(&[Intent, Correctness, ShippingRisk])
    ));
    for lenses in [
        vec![],
        vec![Correctness, ShippingRisk],
        vec![Correctness, Correctness, Intent],
        vec![Correctness, ShippingRisk, Intent, Intent],
    ] {
        assert!(!all_answered(None, &answered(&lenses)), "{lenses:?}");
    }
}

#[test]
fn a_first_turn_is_clean_only_when_every_started_seat_is_ready() {
    let ready = || {
        Ok(Verdict {
            ready: true,
            win: Win::High,
            risk: Risk::Low,
            findings: Vec::new(),
            still_open: Some(Vec::new()),
        })
    };
    let no = || {
        Ok(Verdict {
            ready: false,
            win: Win::High,
            risk: Risk::Low,
            findings: Vec::new(),
            still_open: Some(vec!["c1".to_owned()]),
        })
    };

    for count in [1, 2, 5, 12] {
        let all: Vec<_> = (0..count).map(|_| ready()).collect();
        assert_eq!(turn_two(&all, count), Next::CleanPass, "{count}");
        assert_eq!(turn_two(&all, count + 1), Next::TurnTwo, "{count}");
    }
    assert_eq!(
        turn_two(&[ready(), ready(), ready(), ready(), no()], 5),
        Next::TurnTwo
    );
    assert_eq!(
        turn_two(
            &[ready(), ready(), ready(), ready(), Err(NoVerdict::Missing)],
            5
        ),
        Next::CouldNotRun(NoVerdict::Missing)
    );
    assert_eq!(turn_two(&[], 0), Next::TurnTwo);
}

#[test]
fn every_brief_and_the_follow_up_line_say_how_many_seats_there_are() {
    let at = Path::new("/data/worktrees/two");
    for lens in CouncilLens::ALL {
        for brief in [
            brief(lens, 5),
            codex_brief(lens, 5, at),
            antigravity_brief(lens, 5, at),
            grok_brief(lens, 5, at),
        ] {
            assert!(
                brief.contains("You are one of 5 seats that review a pull request."),
                "{brief}"
            );
            assert!(!brief.contains("three seats"), "{brief}");
        }
    }
    assert!(brief(Intent, 1).contains("You are the only seat that reviews a pull request."));
    assert_eq!(
        follow_up_line(5),
        "The verdicts of all 5 seats are in {body}. Read them, and end your answer with your final verdict block."
    );
    assert_eq!(
        follow_up_line(1),
        "Your verdict is in {body}. Read it, and end your answer with your final verdict block."
    );
}

#[test]
fn a_seat_on_its_own_is_not_told_of_other_seats() {
    let alone = follow_up(&["COUNCIL-READY: yes".to_owned()]);
    let pair = follow_up(&[
        "COUNCIL-READY: yes".to_owned(),
        "COUNCIL-READY: yes".to_owned(),
    ]);

    assert!(!alone.contains("other seats"), "{alone}");
    assert!(alone.contains("There is no third turn."), "{alone}");
    assert!(pair.contains("Weigh the other seats' findings"), "{pair}");
}

#[test]
fn seats_that_share_a_lens_are_numbered_in_both_comments() {
    let seats = answered(&[Correctness, Correctness, ShippingRisk, Intent]);
    let mut shadow = String::new();
    seat_lines(&mut shadow, &seats, &[], &str::to_owned);

    for text in [record(&seats, &[]), shadow] {
        for line in [
            "- correctness 1 (model opus)",
            "- correctness 2 (model opus)",
            "- shipping_risk (model opus)",
            "- intent (model opus)",
        ] {
            assert_eq!(text.matches(line).count(), 1, "{line}: {text}");
        }
    }
}

#[test]
fn a_seat_on_an_added_lens_is_named_by_its_lens_in_both_comments() {
    let lenses: Vec<CouncilLens> = (0..3)
        .map(|_| CouncilLens::Added(LensId::random()))
        .collect();
    let mut kept = started(&[lenses[0], lenses[1], lenses[2], Correctness]);
    for (seat, name) in kept.iter_mut().zip(["Schema", "Speed", "a|b\n@all"]) {
        let CouncilLens::Added(id) = seat.lens else {
            unreachable!()
        };
        seat.added = Some(AddedLens {
            id,
            name: name.to_owned(),
            question: "Is it safe?".to_owned(),
        });
    }
    let seats = answered(&[lenses[0], lenses[1], lenses[2], Correctness]);
    let mut shadow = String::new();
    seat_lines(&mut shadow, &seats, &kept, &str::to_owned);

    for text in [record_of(&kept, &seats, &[]), shadow] {
        for line in [
            "- Schema 1 (model opus)",
            "- Speed 2 (model opus)",
            "- correctness (model opus)",
        ] {
            assert_eq!(text.matches(line).count(), 1, "{line}: {text}");
        }
        assert!(!text.contains("added"), "{text}");
        assert!(!text.contains("@all"), "{text}");
    }
}

#[test]
fn a_record_of_twelve_seats_at_the_limit_fits_and_keeps_every_seat_and_id() {
    const GITHUB: usize = 65_536;
    let lenses: Vec<CouncilLens> = CouncilLens::ALL.into_iter().cycle().take(12).collect();
    let seats = answered(&lenses);
    let count = 12 * FINDING_LIMIT * 2;
    for words in ["y", "é", "@"] {
        let open: Vec<Held> = (1..=count)
            .map(|n| held(n, &words.repeat(TEXT_LIMIT)))
            .collect();
        let text = record(&seats, &open);

        assert!(text.chars().count() < GITHUB, "{}", text.len());
        assert!(text.contains(TEXT_IS_CUT), "{words}");
        for label in CouncilLens::labels(&lenses) {
            assert!(text.contains(&format!("\n- {label} (model")), "{label}");
        }
        for n in 1..=count {
            assert!(text.contains(&format!("\n- c{n} | ")), "{words} c{n}");
        }
    }
}

#[test]
fn a_record_whose_places_do_not_fit_lists_the_ids_alone() {
    let mut open: Vec<Held> = (1..=600).map(|n| held(n, "lost")).collect();
    for held in &mut open {
        held.site = Site::At {
            path: "a/".repeat(100),
            line: 1,
        };
    }
    let text = record(&answered(&CouncilLens::ALL), &open);

    assert!(text.len() < RECORD_LIMIT + 200, "{}", text.len());
    assert!(text.contains(ONLY_IDS), "{text}");
    for n in 1..=600 {
        assert!(text.contains(&format!("\n- c{n}\n")), "c{n}");
    }
}

#[test]
fn a_record_that_fits_is_not_cut() {
    let text = record(&answered(&CouncilLens::ALL), &[held(1, "it loses the row")]);

    assert!(text.contains(" | it loses the row"), "{text}");
    assert!(!text.contains(TEXT_IS_CUT), "{text}");
}
