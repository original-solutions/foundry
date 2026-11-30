#[cfg(test)]
mod tests {
    use foundry_proto::ids::{ProjectId, ScheduleId};
    use foundry_proto::settings::{Day, Schedule, When};

    use super::*;

    /// Milliseconds since the epoch of an RFC 3339 instant.
    fn ms(text: &str) -> u64 {
        text.parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
            .try_into()
            .unwrap()
    }

    fn schedule(when: When, zone: &str, armed: u64, fired: Option<u64>) -> Schedule {
        Schedule {
            id: ScheduleId::random(),
            project: ProjectId::random(),
            base: String::new(),
            name: "nightly-deps".into(),
            model: "sonnet".into(),
            prompt: "update the dependencies".into(),
            when,
            zone: zone.into(),
            paused: false,
            armed,
            fired,
        }
    }

    const NINE: When = When::Day { hour: 9, minute: 0 };
    const BRISBANE: &str = "Australia/Brisbane";
    const NEW_YORK: &str = "America/New_York";

    #[test]
    fn a_slot_inside_the_window_is_due_once_armed_before_it() {
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T08:00:00+10:00"), None);
        assert_eq!(
            latest_due(&s, ms("2026-12-01T09:00:30+10:00")),
            Some(ms("2026-12-01T09:00:00+10:00"))
        );
    }

    #[test]
    fn three_missed_mornings_give_one_catch_up_run() {
        let slot = ms("2026-12-01T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T08:00:00+10:00"), Some(slot));
        assert_eq!(
            latest_due(&s, ms("2026-12-04T10:00:00+10:00")),
            Some(ms("2026-12-04T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_schedule_armed_after_todays_slot_is_not_due() {
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T10:00:00+10:00"), None);
        assert_eq!(latest_due(&s, ms("2026-12-01T10:01:00+10:00")), None);
        assert_eq!(
            next(&s, ms("2026-12-01T10:01:00+10:00")),
            Some(ms("2026-12-02T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_slot_at_or_before_fired_is_not_due_again() {
        let slot = ms("2026-12-01T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, 0, Some(slot));
        assert_eq!(latest_due(&s, slot), None);
        assert_eq!(latest_due(&s, slot + 60_000), None);
    }

    #[test]
    fn weekdays_skip_the_weekend_and_next_is_monday() {
        let friday = ms("2026-12-04T09:00:00+10:00");
        let s = schedule(
            When::Weekday { hour: 9, minute: 0 },
            BRISBANE,
            ms("2026-12-01T08:00:00+10:00"),
            Some(friday),
        );
        let saturday = ms("2026-12-05T12:00:00+10:00");
        assert_eq!(latest_due(&s, saturday), None);
        assert_eq!(next(&s, saturday), Some(ms("2026-12-07T09:00:00+10:00")));
    }

    #[test]
    fn a_weekly_schedule_runs_on_its_day_only() {
        let s = schedule(
            When::Week {
                day: Day::Wed,
                hour: 9,
                minute: 30,
            },
            BRISBANE,
            ms("2026-12-01T08:00:00+10:00"),
            None,
        );
        assert_eq!(
            next(&s, ms("2026-12-01T12:00:00+10:00")),
            Some(ms("2026-12-02T09:30:00+10:00"))
        );
        assert_eq!(
            latest_due(&s, ms("2026-12-08T12:00:00+10:00")),
            Some(ms("2026-12-02T09:30:00+10:00"))
        );
        assert_eq!(
            next(&s, ms("2026-12-02T09:30:00+10:00")),
            Some(ms("2026-12-09T09:30:00+10:00"))
        );
    }

    #[test]
    fn next_is_strictly_after_now() {
        let s = schedule(NINE, BRISBANE, 0, None);
        let slot = ms("2026-12-01T09:00:00+10:00");
        assert_eq!(next(&s, slot - 1), Some(slot));
        assert_eq!(next(&s, slot), Some(ms("2026-12-02T09:00:00+10:00")));
    }

    #[test]
    fn a_clock_stepped_back_never_shows_a_spent_slot() {
        let fired = ms("2026-12-04T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, ms("2026-12-01T08:00:00+10:00"), Some(fired));
        // The clock now reads two days before the slot that was fired.
        assert_eq!(
            next(&s, ms("2026-12-02T12:00:00+10:00")),
            Some(ms("2026-12-05T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_clock_stepped_back_before_armed_shows_the_slot_after_armed() {
        let s = schedule(NINE, BRISBANE, ms("2026-12-10T10:00:00+10:00"), None);
        assert_eq!(
            next(&s, ms("2026-12-01T12:00:00+10:00")),
            Some(ms("2026-12-11T09:00:00+10:00"))
        );
    }

    #[test]
    fn a_paused_schedule_has_no_next() {
        let mut s = schedule(NINE, BRISBANE, 0, None);
        s.paused = true;
        assert_eq!(next(&s, ms("2026-12-01T12:00:00+10:00")), None);
    }

    #[test]
    fn an_unknown_zone_is_never_due() {
        let s = schedule(NINE, "Mars/Olympus_Mons", 0, None);
        let now = ms("2026-12-01T12:00:00+10:00");
        assert_eq!(latest_due(&s, now), None);
        assert_eq!(next(&s, now), None);
        assert_eq!(workspace_name(&s, now), None);
        assert!(zone("Mars/Olympus_Mons").is_none());
        assert!(zone(BRISBANE).is_some());
    }

    #[test]
    fn a_time_in_the_spring_forward_gap_runs_at_the_shifted_time() {
        let s = schedule(
            When::Day { hour: 2, minute: 30 },
            NEW_YORK,
            ms("2027-03-13T00:00:00-05:00"),
            None,
        );
        let slot = ms("2027-03-14T03:30:00-04:00");
        assert_eq!(next(&s, ms("2027-03-13T12:00:00-05:00")), Some(slot));
        assert_eq!(latest_due(&s, ms("2027-03-14T12:00:00-04:00")), Some(slot));
        // The day before has its ordinary 02:30, and the day after is ordinary again.
        assert_eq!(next(&s, ms("2027-03-12T12:00:00-05:00")), Some(ms("2027-03-13T02:30:00-05:00")));
        assert_eq!(next(&s, slot), Some(ms("2027-03-15T02:30:00-04:00")));
    }

    #[test]
    fn a_time_that_happens_twice_runs_once_at_the_first() {
        let s = schedule(
            When::Day { hour: 1, minute: 30 },
            NEW_YORK,
            ms("2027-11-06T12:00:00-04:00"),
            None,
        );
        let first = ms("2027-11-07T01:30:00-04:00");
        assert_eq!(next(&s, ms("2027-11-06T12:00:00-04:00")), Some(first));
        // After the first, the repeat 01:30 EST is not a slot: the next one is the next day.
        assert_eq!(next(&s, first), Some(ms("2027-11-08T01:30:00-05:00")));
        assert_eq!(latest_due(&s, ms("2027-11-07T01:45:00-05:00")), Some(first));
    }

    #[test]
    fn the_workspace_name_is_the_stem_and_the_slot_in_the_zone() {
        let s = schedule(NINE, BRISBANE, 0, None);
        assert_eq!(
            workspace_name(&s, ms("2026-12-01T09:00:00+10:00")).as_deref(),
            Some("nightly-deps-261201-0900")
        );
        // 23:05 UTC is already tomorrow morning in Brisbane.
        assert_eq!(
            workspace_name(&s, ms("2026-12-01T23:05:00Z")).as_deref(),
            Some("nightly-deps-261202-0905")
        );
    }
}
