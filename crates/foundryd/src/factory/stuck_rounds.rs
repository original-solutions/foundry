#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;
    const NOW: u64 = 1_800_000_000_000;

    fn run(attempt: u32) -> RunId {
        RunId::new("o/r", 1, attempt).unwrap()
    }

    fn ending(attempt: u32, outcome: RunOutcome, ms: Option<u64>) -> Option<Ending> {
        Some(Ending {
            run: run(attempt),
            outcome,
            ms,
        })
    }

    fn stuck(attempt: u32, age_ms: u64) -> Option<Ending> {
        ending(attempt, RunOutcome::Stuck, Some(NOW - age_ms))
    }

    fn stuck_at(attempt: u32, ms: u64) -> Option<Ending> {
        ending(attempt, RunOutcome::Stuck, Some(ms))
    }

    fn render(ms: u64) -> String {
        jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap())
            .unwrap()
            .strftime("%Y-%m-%dT%H:%M:%SZ")
            .to_string()
    }

    fn attempts(hold: &Hold) -> Vec<u32> {
        hold.counted.iter().map(|c| c.run.attempt()).collect()
    }

    #[test]
    fn a_cap_of_zero_never_holds_however_many_wedges_there_are() {
        let endings: Vec<_> = (1..=9).map(|a| stuck(a, HOUR)).collect();
        assert!(hold(&endings, 0, 24, NOW).is_none());
    }

    #[test]
    fn a_count_below_the_cap_does_not_hold() {
        let endings = [stuck(1, HOUR), stuck(2, 2 * HOUR)];
        assert!(hold(&endings, 3, 24, NOW).is_none());
    }

    #[test]
    fn a_count_at_the_cap_holds_with_the_exit_of_the_oldest() {
        let endings = [stuck(1, 5 * HOUR), stuck(2, 3 * HOUR), stuck(3, HOUR)];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(h.count, 3);
        assert_eq!(attempts(&h), [1, 2, 3]);
        assert_eq!(h.eligible, Eligible::At(render(NOW - 5 * HOUR + 24 * HOUR)));
    }

    #[test]
    fn a_wedge_whose_age_reaches_the_window_drops_out_and_one_a_millisecond_younger_stays() {
        let window = 24 * HOUR;
        let endings = [stuck(1, window), stuck(2, window - 1), stuck(3, HOUR)];
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(attempts(&h), [2, 3]);
        assert!(hold(&endings, 3, 24, NOW).is_none());
    }

    #[test]
    fn needs_info_and_pr_open_endings_never_count() {
        let endings = [
            stuck(1, 4 * HOUR),
            ending(2, RunOutcome::NeedsInfo, Some(NOW - 3 * HOUR)),
            ending(3, RunOutcome::PrOpen, Some(NOW - 2 * HOUR)),
            stuck(4, HOUR),
        ];
        assert!(hold(&endings, 3, 24, NOW).is_none());
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(attempts(&h), [1, 4]);
    }

    #[test]
    fn a_pr_open_between_two_wedges_does_not_reset_the_count() {
        let endings = [
            stuck(1, 4 * HOUR),
            stuck(2, 3 * HOUR),
            ending(3, RunOutcome::PrOpen, Some(NOW - 2 * HOUR)),
            stuck(4, HOUR),
        ];
        assert_eq!(hold(&endings, 3, 24, NOW).unwrap().count, 3);
    }

    #[test]
    fn a_wedge_stamped_in_the_future_counts() {
        let endings = [stuck_at(1, NOW + 40 * HOUR), stuck(2, HOUR)];
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(h.count, 2);
    }

    #[test]
    fn an_unreadable_memo_entry_does_not_count() {
        let endings = [None, stuck(2, HOUR), None];
        assert!(hold(&endings, 2, 24, NOW).is_none());
        assert_eq!(hold(&endings, 1, 24, NOW).unwrap().count, 1);
    }

    #[test]
    fn a_wedge_with_no_readable_time_counts_and_never_ages_out() {
        let endings = [ending(1, RunOutcome::Stuck, None), stuck(2, HOUR)];
        let far = NOW + 1_000_000 * HOUR;
        let h = hold(&endings, 1, 24, far).unwrap();
        assert_eq!(attempts(&h), [1]);
        assert_eq!(h.count, 1);
    }

    #[test]
    fn t_is_the_fallback_when_it_depends_on_a_wedge_with_no_time() {
        let endings = [ending(1, RunOutcome::Stuck, None), stuck(2, HOUR)];
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(h.count, 2);
        assert_eq!(h.eligible, Eligible::Never);
    }

    #[test]
    fn a_backlog_over_the_cap_reads_its_count_and_exits_with_the_third_oldest() {
        let endings: Vec<_> = (1..=5).map(|a| stuck(a, (6 - u64::from(a)) * HOUR)).collect();
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(h.count, 5);
        assert_eq!(
            h.eligible,
            Eligible::At(render(NOW - 3 * HOUR + 24 * HOUR))
        );
    }

    #[test]
    fn an_unread_time_among_the_wedges_leaves_the_exit_of_the_fourth_of_five() {
        let endings = [
            stuck(1, 9 * HOUR),
            stuck(2, 8 * HOUR),
            ending(3, RunOutcome::Stuck, None),
            stuck(4, 6 * HOUR),
            stuck(5, 5 * HOUR),
        ];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(h.count, 5);
        assert_eq!(h.eligible, Eligible::At(render(NOW - 6 * HOUR + 24 * HOUR)));
    }

    #[test]
    fn the_exit_is_taken_over_the_wedges_by_time_not_by_attempt() {
        let endings = [stuck(1, HOUR), stuck(2, 5 * HOUR), stuck(3, 3 * HOUR)];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(h.eligible, Eligible::At(render(NOW - 5 * HOUR + 24 * HOUR)));
    }

    #[test]
    fn the_exit_is_rounded_up_to_the_whole_second() {
        let endings = [stuck_at(1, NOW - HOUR + 1)];
        let h = hold(&endings, 1, 24, NOW).unwrap();
        assert_eq!(h.eligible, Eligible::At(render(NOW - HOUR + 24 * HOUR + 999)));
    }

    #[test]
    fn a_huge_window_saturates_without_panic_and_gives_the_fallback() {
        let endings = [stuck(1, HOUR), stuck(2, 2 * HOUR)];
        let h = hold(&endings, 2, u64::MAX, NOW).unwrap();
        assert_eq!(h.count, 2);
        assert_eq!(h.eligible, Eligible::Never);
    }

    #[test]
    fn a_time_near_the_top_of_the_range_does_not_panic() {
        let endings = [stuck_at(1, u64::MAX), stuck_at(2, u64::MAX - 1)];
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(h.count, 2);
        assert_eq!(h.eligible, Eligible::Never);
        let h = hold(&endings, 2, u64::MAX, u64::MAX).unwrap();
        assert_eq!(h.eligible, Eligible::Never);
    }

    #[test]
    fn the_reason_names_the_count_the_window_the_cap_and_the_time() {
        let endings = [stuck(1, 5 * HOUR), stuck(2, 3 * HOUR), stuck(3, HOUR)];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(
            reason(&h, 3, 24),
            format!(
                "held: 3 stuck endings in the last 24 hours (cap 3); eligible from {}",
                render(NOW - 5 * HOUR + 24 * HOUR)
            )
        );
    }

    #[test]
    fn the_reason_falls_back_when_the_wedges_do_not_age_out() {
        let endings = [ending(1, RunOutcome::Stuck, None)];
        let h = hold(&endings, 1, 24, NOW).unwrap();
        assert_eq!(
            reason(&h, 1, 24),
            "held: 1 stuck endings in the last 24 hours (cap 1); does not age out under the present settings"
        );
    }

    #[test]
    fn the_time_is_rendered_in_utc_to_the_second() {
        let endings = [stuck_at(1, 1_800_000_000_000 - 24 * HOUR)];
        let h = hold(&endings, 1, 24, NOW).unwrap_or_else(|| {
            hold(&[stuck_at(1, NOW - 24 * HOUR + 1)], 1, 24, NOW).unwrap()
        });
        assert_eq!(h.eligible, Eligible::At("2027-01-15T08:00:00Z".to_string()));
    }
}
