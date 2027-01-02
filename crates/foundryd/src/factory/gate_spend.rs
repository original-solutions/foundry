use std::collections::BTreeSet;

use crate::factory::config::Limits;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counter {
    GateRetries,
    ReviewRounds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stuck {
    ReviewRoundsSpent,
    ReviewNoProgress,
    GateNoChange,
    GateRetriesUsedUp,
    ChecksRetriesUsedUp,
    HeadKeptMoving,
}

impl Stuck {
    pub fn reason(self) -> &'static str {
        match self {
            Stuck::ReviewRoundsSpent => "review-rounds-spent",
            Stuck::ReviewNoProgress => "review-no-progress",
            Stuck::GateNoChange => "gate-no-change",
            Stuck::GateRetriesUsedUp => "gate-retries-used-up",
            Stuck::ChecksRetriesUsedUp => "checks-retries-used-up",
            Stuck::HeadKeptMoving => "head-kept-moving",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Open {
    pub blockers: u64,
    pub actions: u64,
    pub ids: Vec<String>,
}

impl Open {
    pub fn same_findings_as(&self, last: &Open) -> bool {
        !self.ids.is_empty()
            && !last.ids.is_empty()
            && self.ids.iter().collect::<BTreeSet<_>>() == last.ids.iter().collect::<BTreeSet<_>>()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suite {
    Ci,
    Setup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    SuiteRed(Suite),
    ReceiptFailed,
    ReviewOpen(Open),
    Pushed,
    MovedWhileChecksPending,
    HeadMoved,
    SetupFailedOnMovedCommit,
    CheckAfterReceiptFailed,
    LoneConflict,
    DoneAgain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spend {
    pub counter: Option<Counter>,
    pub stuck: Option<Stuck>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    pub gate_retries: u64,
    pub review_rounds: u64,
    pub last_review: Option<Open>,
    pub repeated: bool,
}

impl Tally {
    pub fn repeats(&self, open: &Open) -> bool {
        self.last_review
            .as_ref()
            .is_some_and(|last| open.same_findings_as(last))
    }

    pub fn spend(&mut self, event: Event, limits: &Limits) -> Spend {
        match event {
            Event::SuiteRed(suite) => {
                self.gate_retries += 1;
                let used_up = match suite {
                    Suite::Ci => Stuck::ChecksRetriesUsedUp,
                    Suite::Setup => Stuck::GateRetriesUsedUp,
                };
                Spend {
                    counter: Some(Counter::GateRetries),
                    stuck: (self.gate_retries > limits.gate_retries).then_some(used_up),
                }
            }
            Event::HeadMoved => {
                self.gate_retries += 1;
                Spend {
                    counter: Some(Counter::GateRetries),
                    stuck: (self.gate_retries > limits.gate_retries)
                        .then_some(Stuck::HeadKeptMoving),
                }
            }
            Event::ReceiptFailed => {
                self.review_rounds += 1;
                Spend {
                    counter: Some(Counter::ReviewRounds),
                    stuck: (self.review_rounds >= limits.review_rounds)
                        .then_some(Stuck::ReviewRoundsSpent),
                }
            }
            Event::ReviewOpen(open) => {
                self.review_rounds += 1;
                let repeats = self.repeats(&open);
                let stuck = if self.review_rounds >= limits.review_rounds {
                    Some(Stuck::ReviewRoundsSpent)
                } else if repeats && self.repeated {
                    Some(Stuck::ReviewNoProgress)
                } else {
                    None
                };
                self.last_review = Some(open);
                self.repeated = repeats;
                Spend {
                    counter: Some(Counter::ReviewRounds),
                    stuck,
                }
            }
            Event::DoneAgain => Spend {
                counter: None,
                stuck: Some(Stuck::GateNoChange),
            },
            Event::Pushed
            | Event::MovedWhileChecksPending
            | Event::SetupFailedOnMovedCommit
            | Event::CheckAfterReceiptFailed
            | Event::LoneConflict => Spend {
                counter: None,
                stuck: None,
            },
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    fn limits_with(gate_retries: u64, review_rounds: u64) -> Limits {
        Limits {
            minutes: 90,
            gate_retries,
            checks_minutes: 60,
            interruption_resumes: 3,
            review_rounds,
            stuck_rounds: 0,
            stuck_window_hours: 24,
        }
    }

    fn limits() -> Limits {
        limits_with(2, 5)
    }

    fn open(ids: &[&str]) -> Open {
        Open {
            blockers: 0,
            actions: u64::try_from(ids.len()).unwrap(),
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    fn gate(stuck: Option<Stuck>) -> Spend {
        Spend {
            counter: Some(Counter::GateRetries),
            stuck,
        }
    }

    fn review(stuck: Option<Stuck>) -> Spend {
        Spend {
            counter: Some(Counter::ReviewRounds),
            stuck,
        }
    }

    fn nothing() -> Spend {
        Spend {
            counter: None,
            stuck: None,
        }
    }

    fn no_change() -> Spend {
        Spend {
            counter: None,
            stuck: Some(Stuck::GateNoChange),
        }
    }

    #[test]
    fn reasons_are_the_stuck_codes() {
        assert_eq!(Stuck::ReviewRoundsSpent.reason(), "review-rounds-spent");
        assert_eq!(Stuck::ReviewNoProgress.reason(), "review-no-progress");
        assert_eq!(Stuck::GateNoChange.reason(), "gate-no-change");
        assert_eq!(Stuck::GateRetriesUsedUp.reason(), "gate-retries-used-up");
        assert_eq!(
            Stuck::ChecksRetriesUsedUp.reason(),
            "checks-retries-used-up"
        );
        assert_eq!(Stuck::HeadKeptMoving.reason(), "head-kept-moving");
    }

    #[test]
    fn a_red_ci_suite_spends_one_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(t.spend(Event::SuiteRed(Suite::Ci), &limits()), gate(None));
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn a_non_zero_setup_exit_spends_one_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Setup), &limits()),
            gate(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn receipt_failed_spends_one_review_round_and_no_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(t.spend(Event::ReceiptFailed, &limits()), review(None));
        assert_eq!((t.gate_retries, t.review_rounds), (0, 1));
        assert_eq!(t.last_review, None);
    }

    #[test]
    fn review_open_spends_one_review_round_and_no_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1", "f2"])), &limits()),
            review(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (0, 1));
        assert_eq!(t.last_review, Some(open(&["f1", "f2"])));
    }

    #[test]
    fn the_builders_new_commit_spends_nothing() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        let before = t.clone();
        assert_eq!(t.spend(Event::Pushed, &limits()), nothing());
        assert_eq!(t, before);
    }

    #[test]
    fn the_new_commits_red_suite_spends_one_gate_retry() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        t.spend(Event::Pushed, &limits());
        assert_eq!(t.spend(Event::SuiteRed(Suite::Ci), &limits()), gate(None));
        assert_eq!((t.gate_retries, t.review_rounds), (1, 1));
    }

    #[test]
    fn a_move_while_checks_are_pending_spends_nothing() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::MovedWhileChecksPending, &limits()),
            nothing()
        );
        assert_eq!(t, Tally::default());
    }

    #[test]
    fn head_moves_during_the_receipt_turn_once_checks_are_no_longer_pending_or_during_the_receipt_turn_of_a_local_attempt_spends_one_gate_retry()
     {
        let mut t = Tally::default();
        assert_eq!(t.spend(Event::HeadMoved, &limits()), gate(None));
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn head_moves_during_review_round_during_the_local_setup_or_after_review_gate_has_posted_spends_one_gate_retry_and_no_review_rounds()
     {
        let mut t = Tally {
            review_rounds: 4,
            ..Tally::default()
        };
        assert_eq!(t.spend(Event::HeadMoved, &limits()), gate(None));
        assert_eq!((t.gate_retries, t.review_rounds), (1, 4));
    }

    #[test]
    fn a_failing_setup_exit_on_the_moved_commit_spends_nothing_more() {
        let mut t = Tally::default();
        t.spend(Event::HeadMoved, &limits());
        let after_move = t.clone();
        assert_eq!(
            t.spend(Event::SetupFailedOnMovedCommit, &limits()),
            nothing()
        );
        assert_eq!(t, after_move);
        assert_eq!(t.gate_retries, 1);
    }

    #[test]
    fn a_check_after_a_recorded_receipt_failure_spends_nothing() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        let before = t.clone();
        assert_eq!(
            t.spend(Event::CheckAfterReceiptFailed, &limits()),
            nothing()
        );
        assert_eq!(t, before);
    }

    #[test]
    fn a_lone_conflict_spends_nothing_and_ends_nothing_with_every_gate_retry_spent() {
        let mut t = Tally::default();
        for _ in 0..2 {
            t.spend(Event::SuiteRed(Suite::Setup), &limits());
        }
        let before = t.clone();
        assert_eq!(t.spend(Event::LoneConflict, &limits()), nothing());
        assert_eq!(t, before);
    }

    #[test]
    fn the_fifth_receipt_failure_is_review_rounds_spent() {
        let mut t = Tally::default();
        for _ in 0..4 {
            assert_eq!(t.spend(Event::ReceiptFailed, &limits()), review(None));
        }
        assert_eq!(
            t.spend(Event::ReceiptFailed, &limits()),
            review(Some(Stuck::ReviewRoundsSpent))
        );
        assert_eq!(t.review_rounds, 5);
    }

    #[test]
    fn receipt_failures_and_open_reviews_share_the_five_rounds() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        t.spend(Event::ReviewOpen(open(&["f1", "f2"])), &limits());
        t.spend(Event::ReceiptFailed, &limits());
        t.spend(Event::ReviewOpen(open(&["f3"])), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f4"])), &limits()),
            review(Some(Stuck::ReviewRoundsSpent))
        );
    }

    #[test]
    fn the_fifth_open_review_is_rounds_spent_even_when_it_is_no_progress() {
        let mut t = Tally::default();
        for _ in 0..4 {
            t.spend(Event::ReceiptFailed, &limits());
        }
        t.last_review = Some(open(&["f1"]));
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1"])), &limits()),
            review(Some(Stuck::ReviewRoundsSpent))
        );
    }

    fn stops(reviews: &[&[&str]]) -> Vec<Option<Stuck>> {
        let mut t = Tally::default();
        reviews
            .iter()
            .map(|ids| t.spend(Event::ReviewOpen(open(ids)), &limits()).stuck)
            .collect()
    }

    #[test]
    fn the_first_review_is_never_no_progress() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1", "f2"])), &limits()),
            review(None)
        );
    }

    #[test]
    fn the_same_open_ids_are_no_progress_at_the_third_review() {
        assert_eq!(
            stops(&[&["f1"], &["f1"], &["f1"]]),
            [None, None, Some(Stuck::ReviewNoProgress)]
        );
    }

    #[test]
    fn each_new_set_of_open_ids_gets_its_own_second_try() {
        assert_eq!(
            stops(&[&["f1"], &["f1"], &["f2"], &["f2"]]),
            [None, None, None, None]
        );
    }

    #[test]
    fn the_same_open_ids_in_another_order_are_no_progress_at_the_third_review() {
        assert_eq!(
            stops(&[&["f1", "f2"], &["f2", "f1"], &["f1", "f2"]]),
            [None, None, Some(Stuck::ReviewNoProgress)]
        );
    }

    #[test]
    fn different_open_ids_are_sent_back() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&["f1", "f2"])), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f5", "f6"])), &limits()),
            review(None)
        );
        assert_eq!(t.last_review, Some(open(&["f5", "f6"])));
    }

    #[test]
    fn fewer_open_ids_are_sent_back() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&["f1", "f2"])), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f2"])), &limits()),
            review(None)
        );
    }

    #[test]
    fn open_ids_added_to_the_earlier_set_are_sent_back() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&["f1"])), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1", "f3"])), &limits()),
            review(None)
        );
    }

    #[test]
    fn a_blocker_where_there_was_none_is_sent_back_when_its_id_is_new() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&["f1"])), &limits());
        let blocker = Open {
            blockers: 1,
            actions: 0,
            ids: vec!["f4".to_owned()],
        };
        assert_eq!(t.spend(Event::ReviewOpen(blocker), &limits()), review(None));
    }

    #[test]
    fn a_round_with_no_ids_recorded_is_never_no_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&[])), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1"])), &limits()),
            review(None)
        );
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&[])), &limits()),
            review(None)
        );
        let mut t = Tally {
            last_review: Some(Open {
                blockers: 1,
                actions: 2,
                ids: Vec::new(),
            }),
            ..Tally::default()
        };
        assert_eq!(
            t.spend(
                Event::ReviewOpen(Open {
                    blockers: 1,
                    actions: 2,
                    ids: Vec::new(),
                }),
                &limits()
            ),
            review(None)
        );
    }

    #[test]
    fn a_receipt_failure_between_equal_reviews_does_not_hide_no_progress() {
        for failed_after in [1, 2] {
            let mut t = Tally::default();
            for sent in 1..=2 {
                assert_eq!(
                    t.spend(Event::ReviewOpen(open(&["f1"])), &limits()),
                    review(None)
                );
                if sent == failed_after {
                    t.spend(Event::ReceiptFailed, &limits());
                }
                assert_eq!(t.last_review, Some(open(&["f1"])));
            }
            assert_eq!(
                t.spend(Event::ReviewOpen(open(&["f1"])), &limits()),
                review(Some(Stuck::ReviewNoProgress))
            );
        }
    }

    #[test]
    fn a_repeat_with_one_round_left_is_rounds_spent() {
        let limits = Limits {
            review_rounds: 3,
            ..limits()
        };
        let mut t = Tally::default();
        for stuck in [None, None, Some(Stuck::ReviewRoundsSpent)] {
            assert_eq!(
                t.spend(Event::ReviewOpen(open(&["f1"])), &limits),
                review(stuck)
            );
        }
    }

    #[test]
    fn three_rounds_with_no_ids_recorded_are_never_no_progress() {
        assert_eq!(stops(&[&[], &[], &[]]), [None, None, None]);
        assert_eq!(stops(&[&["f1"], &["f1"], &[]]), [None, None, None]);
    }

    #[test]
    fn a_receipt_failure_after_the_first_review_creates_no_comparison() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&["f1"])), &limits());
        assert_eq!(t.spend(Event::ReceiptFailed, &limits()), review(None));
        assert_eq!(t.last_review, Some(open(&["f1"])));
    }

    #[test]
    fn a_receipt_failure_before_the_first_review_creates_no_comparison() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1"])), &limits()),
            review(None)
        );
    }

    #[test]
    fn done_again_after_a_failed_receipt_is_gate_no_change() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        let before = t.clone();
        assert_eq!(t.spend(Event::DoneAgain, &limits()), no_change());
        assert_eq!(t, before);
    }

    #[test]
    fn done_again_after_a_red_suite_is_gate_no_change() {
        let mut t = Tally::default();
        t.spend(Event::SuiteRed(Suite::Ci), &limits());
        let before = t.clone();
        assert_eq!(t.spend(Event::DoneAgain, &limits()), no_change());
        assert_eq!(t, before);
    }

    #[test]
    fn done_again_after_open_findings_is_gate_no_change() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(&["f1"])), &limits());
        let before = t.clone();
        assert_eq!(t.spend(Event::DoneAgain, &limits()), no_change());
        assert_eq!(t, before);
    }

    #[test]
    fn a_red_ci_suite_exhausting_gate_retries_is_checks_retries_used_up() {
        let mut t = Tally::default();
        assert_eq!(t.spend(Event::SuiteRed(Suite::Ci), &limits()), gate(None));
        assert_eq!(t.spend(Event::SuiteRed(Suite::Ci), &limits()), gate(None));
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Ci), &limits()),
            gate(Some(Stuck::ChecksRetriesUsedUp))
        );
    }

    #[test]
    fn a_failing_setup_exit_exhausting_gate_retries_is_gate_retries_used_up() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Setup), &limits()),
            gate(None)
        );
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Setup), &limits()),
            gate(None)
        );
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Setup), &limits()),
            gate(Some(Stuck::GateRetriesUsedUp))
        );
    }

    #[test]
    fn a_moved_head_exhausting_gate_retries_is_head_kept_moving() {
        let mut t = Tally::default();
        t.spend(Event::HeadMoved, &limits());
        t.spend(Event::HeadMoved, &limits());
        assert_eq!(
            t.spend(Event::HeadMoved, &limits()),
            gate(Some(Stuck::HeadKeptMoving))
        );
    }

    #[test]
    fn head_moves_and_red_suites_share_one_gate_retries_budget() {
        let mut t = Tally::default();
        t.spend(Event::HeadMoved, &limits());
        t.spend(Event::SuiteRed(Suite::Ci), &limits());
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Ci), &limits()),
            gate(Some(Stuck::ChecksRetriesUsedUp))
        );

        let mut t = Tally::default();
        t.spend(Event::SuiteRed(Suite::Ci), &limits());
        t.spend(Event::HeadMoved, &limits());
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Setup), &limits()),
            gate(Some(Stuck::GateRetriesUsedUp))
        );

        let mut t = Tally::default();
        t.spend(Event::SuiteRed(Suite::Setup), &limits());
        t.spend(Event::SuiteRed(Suite::Ci), &limits());
        assert_eq!(
            t.spend(Event::HeadMoved, &limits()),
            gate(Some(Stuck::HeadKeptMoving))
        );
    }

    #[test]
    fn a_red_suite_after_the_review_rounds_are_spent_is_never_review_rounds_spent() {
        for (suite, used_up) in [
            (Suite::Ci, Stuck::ChecksRetriesUsedUp),
            (Suite::Setup, Stuck::GateRetriesUsedUp),
        ] {
            let mut t = Tally::default();
            for _ in 0..5 {
                t.spend(Event::ReceiptFailed, &limits());
            }
            assert_eq!(t.spend(Event::SuiteRed(suite), &limits()), gate(None));
            assert_eq!(t.spend(Event::SuiteRed(suite), &limits()), gate(None));
            assert_eq!(
                t.spend(Event::SuiteRed(suite), &limits()),
                gate(Some(used_up))
            );
        }
    }

    #[test]
    fn one_review_round_makes_the_first_receipt_failure_review_rounds_spent() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::ReceiptFailed, &limits_with(2, 1)),
            review(Some(Stuck::ReviewRoundsSpent))
        );
    }

    #[test]
    fn one_review_round_makes_the_first_open_review_review_rounds_spent() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::ReviewOpen(open(&["f1"])), &limits_with(2, 1)),
            review(Some(Stuck::ReviewRoundsSpent))
        );
    }

    #[test]
    fn no_gate_retries_makes_the_first_setup_exit_gate_retries_used_up() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Setup), &limits_with(0, 5)),
            gate(Some(Stuck::GateRetriesUsedUp))
        );
    }

    #[test]
    fn no_gate_retries_makes_the_first_red_ci_suite_checks_retries_used_up() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::SuiteRed(Suite::Ci), &limits_with(0, 5)),
            gate(Some(Stuck::ChecksRetriesUsedUp))
        );
    }

    #[test]
    fn no_gate_retries_makes_the_first_head_move_head_kept_moving() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::HeadMoved, &limits_with(0, 5)),
            gate(Some(Stuck::HeadKeptMoving))
        );
    }
}
