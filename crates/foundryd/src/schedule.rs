//! When a schedule runs: three pure functions over a [`Schedule`] and a time. A slot is an
//! instant, in milliseconds since the epoch, that a schedule's [`When`] gives on one civil date
//! of its own zone.
//!
//! - [`latest_due`] gives the latest slot at or before `now` that is later than both `armed` and
//!   `fired`, or `None`. Several missed slots give one run: only the latest is returned, and
//!   recording it moves `fired` past the rest.
//! - [`next`] gives the first slot strictly after `now`, `armed` and `fired`, or `None` when the
//!   schedule is paused. A wall clock stepped back never shows a spent slot.
//! - [`workspace_name`] gives `<name>-<YYMMDD>-<HHMM>`, the slot's date and time in the zone.
//!
//! A civil date gives at most one slot. A time that does not exist that day, in the
//! spring-forward gap, resolves with [`Disambiguation::Compatible`]: 02:30 becomes 03:30. A time
//! that happens twice resolves to its first instant.
//!
//! Every zone lookup goes through [`jiff::tz::TimeZoneDatabase::bundled`], never jiff's global
//! database, which prefers the system's zoneinfo, so every machine agrees on each slot. [`zone`]
//! is the one lookup, and the schedule routes validate a zone with it. A zone that does not load
//! makes a schedule never due. Nothing here reads the clock or does I/O.
//!
//! [`Disambiguation::Compatible`]: jiff::tz::Disambiguation::Compatible

use std::sync::LazyLock;

use foundry_proto::settings::{Day, Schedule, When};
use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::{TimeZone, TimeZoneDatabase};

/// The bundled zone database, built once.
static ZONES: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

/// How many civil dates back [`latest_due`] looks: a weekly slot is at most seven dates old, and
/// the rest is slack for a zone that skips or repeats a date.
const LOOK_BACK: usize = 10;

/// How many civil dates ahead [`next`] looks, from the date before its floor.
const LOOK_AHEAD: usize = 16;

/// The zone `name` in the bundled database, `None` when it has no such zone.
pub fn zone(name: &str) -> Option<TimeZone> {
    ZONES.get(name).ok()
}

/// The latest slot of `s` at or before `now` that is later than both `s.armed` and `s.fired`,
/// or `None`. A paused schedule is not looked at here: the caller skips it.
pub fn latest_due(s: &Schedule, now: u64) -> Option<u64> {
    let tz = zone(&s.zone)?;
    let now_ts = timestamp(now)?;
    let mut date = tz.to_datetime(now_ts).date();
    for _ in 0..LOOK_BACK {
        if let Some(slot) = slot_on(&tz, s.when, date).filter(|slot| *slot <= now_ts) {
            // Older dates give slots no later than this one, so none of them can be due.
            let slot = millis(slot)?;
            let spent = slot <= s.armed || s.fired.is_some_and(|fired| slot <= fired);
            return (!spent).then_some(slot);
        }
        date = date.yesterday().ok()?;
    }
    None
}

/// The first slot of `s` strictly after `now`, `s.armed` and `s.fired`, or `None` when `s` is
/// paused. A clock stepped back to before `fired` still gives the slot after `fired`.
pub fn next(s: &Schedule, now: u64) -> Option<u64> {
    if s.paused {
        return None;
    }
    let tz = zone(&s.zone)?;
    let floor = now.max(s.armed).max(s.fired.unwrap_or(0));
    let floor_ts = timestamp(floor)?;
    // A day early, so a slot an offset away from the floor's date is not missed.
    let mut date = tz.to_datetime(floor_ts).date().yesterday().ok()?;
    for _ in 0..LOOK_AHEAD {
        if let Some(slot) = slot_on(&tz, s.when, date).filter(|slot| *slot > floor_ts) {
            return millis(slot);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

/// `<name>-<YYMMDD>-<HHMM>`: `s`'s name and `slot` as a date and time in `s`'s zone. `None` when
/// the zone does not load.
pub fn workspace_name(s: &Schedule, slot: u64) -> Option<String> {
    let tz = zone(&s.zone)?;
    let at = tz.to_datetime(timestamp(slot)?);
    Some(format!(
        "{}-{:02}{:02}{:02}-{:02}{:02}",
        s.name,
        at.year().rem_euclid(100),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    ))
}

fn timestamp(ms: u64) -> Option<Timestamp> {
    Timestamp::from_millisecond(i64::try_from(ms).ok()?).ok()
}

fn millis(ts: Timestamp) -> Option<u64> {
    u64::try_from(ts.as_millisecond()).ok()
}

/// Whether `when` has a slot on `date`, and the clock time of it.
fn clock(when: When, date: Date) -> Option<(u8, u8)> {
    let weekday = date.weekday();
    match when {
        When::Day { hour, minute } => Some((hour, minute)),
        When::Weekday { hour, minute } => {
            (!matches!(weekday, Weekday::Saturday | Weekday::Sunday)).then_some((hour, minute))
        }
        When::Week { day, hour, minute } => (weekday == weekday_of(day)).then_some((hour, minute)),
    }
}

fn weekday_of(day: Day) -> Weekday {
    match day {
        Day::Mon => Weekday::Monday,
        Day::Tue => Weekday::Tuesday,
        Day::Wed => Weekday::Wednesday,
        Day::Thu => Weekday::Thursday,
        Day::Fri => Weekday::Friday,
        Day::Sat => Weekday::Saturday,
        Day::Sun => Weekday::Sunday,
    }
}

/// The slot `when` gives on `date` in `tz`: the gap's shifted time, or a repeated time's first
/// instant. `None` when `when` skips the date or its time is out of range.
fn slot_on(tz: &TimeZone, when: When, date: Date) -> Option<Timestamp> {
    let (hour, minute) = clock(when, date)?;
    let time = Time::new(i8::try_from(hour).ok()?, i8::try_from(minute).ok()?, 0, 0).ok()?;
    let at: DateTime = date.to_datetime(time);
    tz.to_ambiguous_timestamp(at).compatible().ok()
}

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
    fn a_weekly_slot_seven_dates_back_is_still_due() {
        let wednesday = When::Week {
            day: Day::Wed,
            hour: 9,
            minute: 30,
        };
        // Down from before Wednesday's slot until the next Wednesday, before that day's slot.
        let s = schedule(wednesday, BRISBANE, ms("2026-12-01T08:00:00+10:00"), None);
        assert_eq!(
            latest_due(&s, ms("2026-12-09T08:00:00+10:00")),
            Some(ms("2026-12-02T09:30:00+10:00"))
        );
        // The same seven dates back across New York's spring-forward change on 2027-03-14.
        let s = schedule(wednesday, NEW_YORK, ms("2027-03-09T08:00:00-05:00"), None);
        assert_eq!(
            latest_due(&s, ms("2027-03-17T08:00:00-04:00")),
            Some(ms("2027-03-10T09:30:00-05:00"))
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
            When::Day {
                hour: 2,
                minute: 30,
            },
            NEW_YORK,
            ms("2027-03-13T00:00:00-05:00"),
            None,
        );
        let slot = ms("2027-03-14T03:30:00-04:00");
        assert_eq!(next(&s, ms("2027-03-13T12:00:00-05:00")), Some(slot));
        assert_eq!(latest_due(&s, ms("2027-03-14T12:00:00-04:00")), Some(slot));
        // The day before has its ordinary 02:30, and the day after is ordinary again.
        assert_eq!(
            next(&s, ms("2027-03-12T12:00:00-05:00")),
            Some(ms("2027-03-13T02:30:00-05:00"))
        );
        assert_eq!(next(&s, slot), Some(ms("2027-03-15T02:30:00-04:00")));
    }

    #[test]
    fn a_time_that_happens_twice_runs_once_at_the_first() {
        let s = schedule(
            When::Day {
                hour: 1,
                minute: 30,
            },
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

    #[test]
    fn a_stored_time_out_of_range_is_never_due_and_never_panics() {
        let now = ms("2026-12-01T12:00:00+10:00");
        for when in [
            When::Day {
                hour: 24,
                minute: 0,
            },
            When::Day {
                hour: 9,
                minute: 60,
            },
            When::Weekday {
                hour: 200,
                minute: 0,
            },
            When::Week {
                day: Day::Mon,
                hour: 9,
                minute: 255,
            },
        ] {
            let s = schedule(when, BRISBANE, 0, None);
            assert_eq!(latest_due(&s, now), None, "{when:?}");
            assert_eq!(next(&s, now), None, "{when:?}");
        }
    }

    #[test]
    fn a_slot_is_due_at_its_instant_unless_armed_at_it() {
        let slot = ms("2026-12-01T09:00:00+10:00");
        let s = schedule(NINE, BRISBANE, slot - 1, None);
        assert_eq!(latest_due(&s, slot), Some(slot));
        let s = schedule(NINE, BRISBANE, slot, None);
        assert_eq!(latest_due(&s, slot), None);
    }

    #[test]
    fn each_weekday_lands_on_its_own_date() {
        // Monday 2026-11-30 at noon.
        let monday = ms("2026-11-30T12:00:00+10:00");
        let days = [
            Day::Mon,
            Day::Tue,
            Day::Wed,
            Day::Thu,
            Day::Fri,
            Day::Sat,
            Day::Sun,
        ];
        for (offset, day) in days.into_iter().enumerate() {
            let when = When::Week {
                day,
                hour: 9,
                minute: 0,
            };
            let s = schedule(when, BRISBANE, 0, None);
            // Monday 09:00 is already past at noon, so Monday's next is a week on.
            let date = if offset == 0 { 7 } else { offset };
            let expected = ms("2026-11-30T09:00:00+10:00") + date as u64 * 86_400_000;
            assert_eq!(next(&s, monday), Some(expected), "{day:?}");
        }
    }
}
