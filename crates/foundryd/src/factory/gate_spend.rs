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
    HeadKeptMoving,
}

impl Stuck {
    pub fn reason(self) -> &'static str {
        match self {
            Stuck::ReviewRoundsSpent => "review-rounds-spent",
            Stuck::ReviewNoProgress => "review-no-progress",
            Stuck::GateNoChange => "gate-no-change",
            Stuck::GateRetriesUsedUp => "gate-retries-used-up",
            Stuck::HeadKeptMoving => "head-kept-moving",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Open {
    pub blockers: u64,
    pub actions: u64,
}

impl Open {
    pub fn improves_on(self, last: Open) -> bool {
        self.blockers < last.blockers
            || (self.blockers == last.blockers && self.actions < last.actions)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum During {
    ReceiptTurnAfterChecks,
    LocalReceiptTurn,
    ReviewRound,
    LocalSetup,
    AfterReviewPosted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failed {
    Receipt,
    Suite,
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    SuiteRed,
    ReceiptFailed,
    ReviewOpen(Open),
    Pushed,
    MovedWhileChecksPending,
    HeadMoved(During),
    SetupFailedOnMovedCommit,
    CheckAfterReceiptFailed,
    DoneAgain(Failed),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spend {
    pub counter: Option<Counter>,
    pub stuck: Option<Stuck>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    pub gate_retries: u64,
    pub review_rounds: u64,
    pub last_review: Option<Open>,
}

impl Tally {
    pub fn spend(&mut self, event: Event, limits: &Limits) -> Spend {
        match event {
            Event::SuiteRed => {
                self.gate_retries += 1;
                Spend {
                    counter: Some(Counter::GateRetries),
                    stuck: (self.gate_retries > limits.gate_retries)
                        .then_some(Stuck::GateRetriesUsedUp),
                }
            }
            Event::HeadMoved(_) => {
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
                let stuck = if self.review_rounds >= limits.review_rounds {
                    Some(Stuck::ReviewRoundsSpent)
                } else if self.last_review.is_some_and(|last| !open.improves_on(last)) {
                    Some(Stuck::ReviewNoProgress)
                } else {
                    None
                };
                self.last_review = Some(open);
                Spend {
                    counter: Some(Counter::ReviewRounds),
                    stuck,
                }
            }
            Event::DoneAgain(_) => Spend {
                counter: None,
                stuck: Some(Stuck::GateNoChange),
            },
            Event::Pushed
            | Event::MovedWhileChecksPending
            | Event::SetupFailedOnMovedCommit
            | Event::CheckAfterReceiptFailed => Spend {
                counter: None,
                stuck: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            minutes: 90,
            gate_retries: 2,
            checks_minutes: 60,
            interruption_resumes: 3,
            review_rounds: 5,
        }
    }

    fn open(blockers: u64, actions: u64) -> Open {
        Open { blockers, actions }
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

    #[test]
    fn reasons_are_the_stuck_codes() {
        assert_eq!(Stuck::ReviewRoundsSpent.reason(), "review-rounds-spent");
        assert_eq!(Stuck::ReviewNoProgress.reason(), "review-no-progress");
        assert_eq!(Stuck::GateNoChange.reason(), "gate-no-change");
        assert_eq!(Stuck::GateRetriesUsedUp.reason(), "gate-retries-used-up");
        assert_eq!(Stuck::HeadKeptMoving.reason(), "head-kept-moving");
    }

    #[test]
    fn suite_red_spends_one_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(t.spend(Event::SuiteRed, &limits()), gate(None));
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
            t.spend(Event::ReviewOpen(open(1, 2)), &limits()),
            review(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (0, 1));
        assert_eq!(t.last_review, Some(open(1, 2)));
    }

    #[test]
    fn the_builders_new_commit_spends_nothing() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        let before = t;
        assert_eq!(t.spend(Event::Pushed, &limits()), nothing());
        assert_eq!(t, before);
    }

    #[test]
    fn the_new_commits_red_suite_spends_one_gate_retry() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        t.spend(Event::Pushed, &limits());
        assert_eq!(t.spend(Event::SuiteRed, &limits()), gate(None));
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
    fn head_moved_during_receipt_turn_after_checks_spends_a_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::HeadMoved(During::ReceiptTurnAfterChecks), &limits()),
            gate(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn head_moved_during_a_local_receipt_turn_spends_a_gate_retry() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::HeadMoved(During::LocalReceiptTurn), &limits()),
            gate(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn head_moved_during_review_round_spends_a_gate_retry_and_no_review_round() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::HeadMoved(During::ReviewRound), &limits()),
            gate(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn head_moved_during_local_setup_spends_a_gate_retry_and_no_review_round() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::HeadMoved(During::LocalSetup), &limits()),
            gate(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn head_moved_after_review_posted_spends_a_gate_retry_and_no_review_round() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::HeadMoved(During::AfterReviewPosted), &limits()),
            gate(None)
        );
        assert_eq!((t.gate_retries, t.review_rounds), (1, 0));
    }

    #[test]
    fn a_failing_setup_exit_on_the_moved_commit_spends_nothing_more() {
        let mut t = Tally::default();
        t.spend(Event::HeadMoved(During::LocalSetup), &limits());
        let after_move = t;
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
        let before = t;
        assert_eq!(
            t.spend(Event::CheckAfterReceiptFailed, &limits()),
            nothing()
        );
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
        t.spend(Event::ReviewOpen(open(3, 3)), &limits());
        t.spend(Event::ReceiptFailed, &limits());
        t.spend(Event::ReviewOpen(open(2, 3)), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 3)), &limits()),
            review(Some(Stuck::ReviewRoundsSpent))
        );
    }

    #[test]
    fn the_fifth_open_review_is_rounds_spent_even_when_it_is_no_progress() {
        let mut t = Tally::default();
        for _ in 0..4 {
            t.spend(Event::ReceiptFailed, &limits());
        }
        t.last_review = Some(open(1, 1));
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 1)), &limits()),
            review(Some(Stuck::ReviewRoundsSpent))
        );
    }

    #[test]
    fn the_first_review_is_never_no_progress() {
        let mut t = Tally::default();
        assert_eq!(
            t.spend(Event::ReviewOpen(open(5, 5)), &limits()),
            review(None)
        );
    }

    #[test]
    fn the_same_counts_are_no_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(1, 2)), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 2)), &limits()),
            review(Some(Stuck::ReviewNoProgress))
        );
    }

    #[test]
    fn fewer_blockers_is_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(2, 0)), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 9)), &limits()),
            review(None)
        );
        assert_eq!(t.last_review, Some(open(1, 9)));
    }

    #[test]
    fn the_same_blockers_and_fewer_actions_is_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(1, 3)), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 2)), &limits()),
            review(None)
        );
    }

    #[test]
    fn the_same_blockers_and_more_actions_is_no_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(1, 2)), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 3)), &limits()),
            review(Some(Stuck::ReviewNoProgress))
        );
    }

    #[test]
    fn a_blocker_where_there_was_none_is_no_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(0, 4)), &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 0)), &limits()),
            review(Some(Stuck::ReviewNoProgress))
        );
    }

    #[test]
    fn a_receipt_failure_between_two_equal_reviews_does_not_hide_no_progress() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(1, 1)), &limits());
        t.spend(Event::ReceiptFailed, &limits());
        assert_eq!(t.last_review, Some(open(1, 1)));
        assert_eq!(
            t.spend(Event::ReviewOpen(open(1, 1)), &limits()),
            review(Some(Stuck::ReviewNoProgress))
        );
    }

    #[test]
    fn a_receipt_failure_after_the_first_review_creates_no_comparison() {
        let mut t = Tally::default();
        t.spend(Event::ReviewOpen(open(1, 1)), &limits());
        assert_eq!(t.spend(Event::ReceiptFailed, &limits()), review(None));
        assert_eq!(t.last_review, Some(open(1, 1)));
    }

    #[test]
    fn a_receipt_failure_before_the_first_review_creates_no_comparison() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        assert_eq!(
            t.spend(Event::ReviewOpen(open(9, 9)), &limits()),
            review(None)
        );
    }

    #[test]
    fn done_again_after_a_failed_receipt_is_gate_no_change() {
        let mut t = Tally::default();
        t.spend(Event::ReceiptFailed, &limits());
        let before = t;
        let spend = t.spend(Event::DoneAgain(Failed::Receipt), &limits());
        assert_eq!(
            spend,
            Spend {
                counter: None,
                stuck: Some(Stuck::GateNoChange)
            }
        );
        assert_eq!(t, before);
    }

    #[test]
    fn done_again_after_a_red_suite_is_gate_no_change() {
        let mut t = Tally::default();
        let spend = t.spend(Event::DoneAgain(Failed::Suite), &limits());
        assert_eq!(
            spend,
            Spend {
                counter: None,
                stuck: Some(Stuck::GateNoChange)
            }
        );
        assert_eq!(t, Tally::default());
    }

    #[test]
    fn done_again_after_open_findings_is_gate_no_change() {
        let mut t = Tally::default();
        let spend = t.spend(Event::DoneAgain(Failed::Review), &limits());
        assert_eq!(
            spend,
            Spend {
                counter: None,
                stuck: Some(Stuck::GateNoChange)
            }
        );
        assert_eq!(t, Tally::default());
    }

    #[test]
    fn a_red_suite_exhausting_gate_retries_is_gate_retries_used_up() {
        let mut t = Tally::default();
        assert_eq!(t.spend(Event::SuiteRed, &limits()), gate(None));
        assert_eq!(t.spend(Event::SuiteRed, &limits()), gate(None));
        assert_eq!(
            t.spend(Event::SuiteRed, &limits()),
            gate(Some(Stuck::GateRetriesUsedUp))
        );
    }

    #[test]
    fn a_moved_head_exhausting_gate_retries_is_head_kept_moving() {
        let mut t = Tally::default();
        t.spend(Event::HeadMoved(During::ReviewRound), &limits());
        t.spend(Event::HeadMoved(During::LocalSetup), &limits());
        assert_eq!(
            t.spend(Event::HeadMoved(During::AfterReviewPosted), &limits()),
            gate(Some(Stuck::HeadKeptMoving))
        );
    }

    #[test]
    fn a_red_suite_after_the_review_rounds_are_spent_is_never_review_rounds_spent() {
        let mut t = Tally::default();
        for _ in 0..5 {
            t.spend(Event::ReceiptFailed, &limits());
        }
        assert_eq!(t.spend(Event::SuiteRed, &limits()), gate(None));
        assert_eq!(t.spend(Event::SuiteRed, &limits()), gate(None));
        assert_eq!(
            t.spend(Event::SuiteRed, &limits()),
            gate(Some(Stuck::GateRetriesUsedUp))
        );
    }
}
