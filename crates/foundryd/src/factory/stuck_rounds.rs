use foundry_proto::factory::{RunId, RunOutcome};

const MS_PER_HOUR: u64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ending {
    pub run: RunId,
    pub outcome: RunOutcome,
    pub ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    pub run: RunId,
    pub ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Eligible {
    At(String),
    Never,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub counted: Vec<Counted>,
    pub eligible: Eligible,
}

impl Hold {
    pub fn newest(&self) -> Option<u32> {
        self.counted.iter().map(|c| c.run.attempt()).max()
    }
}

pub fn hold(
    endings: &[Option<Ending>],
    stuck_rounds: u64,
    window_hours: u64,
    now_ms: u64,
) -> Option<Hold> {
    if stuck_rounds == 0 {
        return None;
    }
    let window_ms = window_hours.saturating_mul(MS_PER_HOUR);
    let counted: Vec<Counted> = endings
        .iter()
        .flatten()
        .filter(|e| e.outcome == RunOutcome::Stuck)
        .filter(|e| inside(e.ms, now_ms, window_ms))
        .map(|e| Counted {
            run: e.run.clone(),
            ms: e.ms,
            reason: e.reason.clone(),
        })
        .collect();
    if u64::try_from(counted.len()).is_ok_and(|n| n < stuck_rounds) {
        return None;
    }
    let eligible = eligible(&counted, stuck_rounds, window_ms);
    Some(Hold { counted, eligible })
}

fn inside(ms: Option<u64>, now_ms: u64, window_ms: u64) -> bool {
    match ms {
        None => true,
        Some(ms) => ms > now_ms || now_ms.saturating_sub(ms) < window_ms,
    }
}

fn eligible(counted: &[Counted], stuck_rounds: u64, window_ms: u64) -> Eligible {
    let mut times: Vec<u64> = counted.iter().filter_map(|c| c.ms).collect();
    times.sort_unstable();
    let excess = counted.len() as u64 - stuck_rounds.min(counted.len() as u64);
    let nth = usize::try_from(excess).unwrap_or(usize::MAX);
    match times.get(nth) {
        Some(ms) => render(ms.saturating_add(window_ms)),
        None => Eligible::Never,
    }
}

fn render(exit_ms: u64) -> Eligible {
    let seconds = exit_ms.div_ceil(1000);
    let Ok(seconds) = i64::try_from(seconds) else {
        return Eligible::Never;
    };
    match jiff::Timestamp::from_second(seconds) {
        Ok(at) => Eligible::At(at.strftime(UTC).to_string()),
        Err(_) => Eligible::Never,
    }
}

pub fn reason(hold: &Hold, stuck_rounds: u64, window_hours: u64) -> String {
    let when = match &hold.eligible {
        Eligible::At(at) => format!("eligible from {at}"),
        Eligible::Never => "does not age out under the present settings".to_string(),
    };
    format!(
        "held: {} stuck endings in the last {window_hours} hours (cap {stuck_rounds}); {when}",
        hold.counted.len()
    )
}

const UTC: &str = "%Y-%m-%dT%H:%M:%SZ";

const MARKER: &str = "foundry:held";
const OPENING: &str = "The factory is holding this issue:";

pub fn comment(hold: &Hold, stuck_rounds: u64, window_hours: u64) -> String {
    let n = hold.counted.len();
    let (when, fix) = match &hold.eligible {
        Eligible::At(t) => (
            format!("that happens at {t} (UTC)"),
            format!(" If you fix the cause, it can be claimed again from {t}."),
        ),
        Eligible::Never => ("it does not age out".to_string(), String::new()),
    };
    let mut text = format!(
        "{OPENING} its runs have ended stuck {n} times in the last \
         {window_hours} hours, and this project's `stuck_rounds` is {stuck_rounds}. It will not be \
         claimed until fewer than {stuck_rounds} of those endings are inside the window; under the \
         present settings {when}. Setting `factory:ready` does not release it.{fix} To act sooner, \
         close the issue, take the work over by hand, set `stuck_rounds` to 0, raise it past the \
         count, or shorten `stuck_window_hours`.\n\n"
    );
    let mut counted: Vec<&Counted> = hold.counted.iter().collect();
    counted.sort_by_key(|c| c.run.attempt());
    for c in counted {
        let at = c.ms.and_then(wedge_time);
        let reason = c
            .reason
            .as_deref()
            .and_then(|r| r.lines().next())
            .map(str::trim)
            .filter(|r| !r.is_empty());
        text.push_str(&format!(
            "- attempt {}, {}: {}\n",
            c.run.attempt(),
            at.as_deref().unwrap_or("time unknown"),
            reason.unwrap_or("no reason recorded"),
        ));
    }
    text.push_str(&format!(
        "\n<!-- {MARKER} {} -->",
        hold.newest().unwrap_or_default()
    ));
    text
}

fn wedge_time(ms: u64) -> Option<String> {
    let ms = i64::try_from(ms).ok()?;
    let at = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(at.strftime(UTC).to_string())
}

pub fn marked(body: &str, attempt: u32) -> bool {
    let line = format!("<!-- {MARKER} {attempt} -->");
    body.trim_start().starts_with(OPENING) && body.lines().any(|l| l.trim() == line)
}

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
            reason: Some("the gate failed".into()),
        })
    }

    fn because(attempt: u32, age_ms: u64, reason: Option<&str>) -> Option<Ending> {
        let mut ending = stuck(attempt, age_ms);
        if let Some(e) = ending.as_mut() {
            e.reason = reason.map(str::to_owned);
        }
        ending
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
        assert_eq!(h.counted.len(), 3);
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
        assert_eq!(hold(&endings, 3, 24, NOW).unwrap().counted.len(), 3);
    }

    #[test]
    fn a_wedge_stamped_in_the_future_counts() {
        let endings = [stuck_at(1, NOW + 40 * HOUR), stuck(2, HOUR)];
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(h.counted.len(), 2);
    }

    #[test]
    fn an_unreadable_memo_entry_does_not_count() {
        let endings = [None, stuck(2, HOUR), None];
        assert!(hold(&endings, 2, 24, NOW).is_none());
        assert_eq!(hold(&endings, 1, 24, NOW).unwrap().counted.len(), 1);
    }

    #[test]
    fn a_wedge_with_no_readable_time_counts_and_never_ages_out() {
        let endings = [ending(1, RunOutcome::Stuck, None), stuck(2, HOUR)];
        let far = NOW + 1_000_000 * HOUR;
        let h = hold(&endings, 1, 24, far).unwrap();
        assert_eq!(attempts(&h), [1]);
        assert_eq!(h.counted.len(), 1);
    }

    #[test]
    fn t_is_the_fallback_when_it_depends_on_a_wedge_with_no_time() {
        let endings = [ending(1, RunOutcome::Stuck, None), stuck(2, HOUR)];
        let h = hold(&endings, 1, 24, NOW).unwrap();
        assert_eq!(h.counted.len(), 2);
        assert_eq!(h.eligible, Eligible::Never);
    }

    #[test]
    fn a_backlog_over_the_cap_reads_its_count_and_exits_with_the_third_oldest() {
        let endings: Vec<_> = (1..=5)
            .map(|a| stuck(a, (6 - u64::from(a)) * HOUR))
            .collect();
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(h.counted.len(), 5);
        assert_eq!(h.eligible, Eligible::At(render(NOW - 3 * HOUR + 24 * HOUR)));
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
        assert_eq!(h.counted.len(), 5);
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
        assert_eq!(
            h.eligible,
            Eligible::At(render(NOW - HOUR + 24 * HOUR + 1000))
        );
    }

    #[test]
    fn a_huge_window_saturates_without_panic_and_gives_the_fallback() {
        let endings = [stuck(1, HOUR), stuck(2, 2 * HOUR)];
        let h = hold(&endings, 2, u64::MAX, NOW).unwrap();
        assert_eq!(h.counted.len(), 2);
        assert_eq!(h.eligible, Eligible::Never);
    }

    #[test]
    fn a_time_near_the_top_of_the_range_does_not_panic() {
        let endings = [stuck_at(1, u64::MAX), stuck_at(2, u64::MAX - 1)];
        let h = hold(&endings, 2, 24, NOW).unwrap();
        assert_eq!(h.counted.len(), 2);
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
        let endings = [stuck_at(1, NOW - 24 * HOUR + 1)];
        let h = hold(&endings, 1, 24, NOW).unwrap();
        assert_eq!(h.eligible, Eligible::At("2027-01-15T08:00:01Z".to_string()));
    }

    #[test]
    fn the_hold_comment_explains_the_hold_lists_each_wedge_and_ends_with_its_marker() {
        let endings = [stuck(1, 5 * HOUR), stuck(2, 3 * HOUR), stuck(3, HOUR)];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        let t = render(NOW - 5 * HOUR + 24 * HOUR);
        assert_eq!(
            comment(&h, 3, 24),
            format!(
                "The factory is holding this issue: its runs have ended stuck 3 times in the last 24 hours, \
                 and this project's `stuck_rounds` is 3. It will not be claimed until fewer than 3 of those \
                 endings are inside the window; under the present settings that happens at {t} (UTC). \
                 Setting `factory:ready` does not release it. If you fix the cause, it can be claimed again \
                 from {t}. To act sooner, close the issue, take the work over by hand, set `stuck_rounds` \
                 to 0, raise it past the count, or shorten `stuck_window_hours`.\n\
                 \n\
                 - attempt 1, {}: the gate failed\n\
                 - attempt 2, {}: the gate failed\n\
                 - attempt 3, {}: the gate failed\n\
                 \n\
                 <!-- foundry:held 3 -->",
                render(NOW - 5 * HOUR),
                render(NOW - 3 * HOUR),
                render(NOW - HOUR),
            )
        );
    }

    #[test]
    fn with_no_t_the_comment_does_not_age_out_and_drops_the_fix_sentence() {
        let endings = [ending(1, RunOutcome::Stuck, None), stuck(2, HOUR)];
        let h = hold(&endings, 1, 24, NOW).unwrap();
        let text = comment(&h, 1, 24);
        assert!(
            text.starts_with(
                "The factory is holding this issue: its runs have ended stuck 2 times in the last 24 hours, \
                 and this project's `stuck_rounds` is 1. It will not be claimed until fewer than 1 of those \
                 endings are inside the window; under the present settings it does not age out. \
                 Setting `factory:ready` does not release it. To act sooner, close the issue, take the work \
                 over by hand, set `stuck_rounds` to 0, raise it past the count, or shorten \
                 `stuck_window_hours`.\n\n"
            ),
            "{text}"
        );
        assert!(!text.contains("If you fix the cause"), "{text}");
        assert!(!text.contains("happens at"), "{text}");
    }

    #[test]
    fn the_comment_lists_wedges_in_attempt_order_with_unread_times_and_missing_reasons() {
        let endings = [
            because(4, 3 * HOUR, Some("the push failed\nsecond line")),
            because(2, HOUR, None),
            ending(1, RunOutcome::Stuck, None),
            because(3, 2 * HOUR, Some("  \n  ")),
        ];
        let h = hold(&endings, 4, 24, NOW).unwrap();
        let text = comment(&h, 4, 24);
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(
            lines,
            [
                "- attempt 1, time unknown: the gate failed".to_string(),
                format!("- attempt 2, {}: no reason recorded", render(NOW - HOUR)),
                format!(
                    "- attempt 3, {}: no reason recorded",
                    render(NOW - 2 * HOUR)
                ),
                format!("- attempt 4, {}: the push failed", render(NOW - 3 * HOUR)),
            ]
        );
        assert!(text.ends_with("\n\n<!-- foundry:held 4 -->"), "{text}");
    }

    #[test]
    fn a_wedge_time_out_of_the_formatters_range_reads_time_unknown() {
        let endings = [stuck_at(1, u64::MAX)];
        let h = hold(&endings, 1, 24, NOW).unwrap();
        assert!(
            comment(&h, 1, 24).contains("- attempt 1, time unknown: the gate failed"),
            "{}",
            comment(&h, 1, 24)
        );
    }

    #[test]
    fn the_newest_counted_attempt_is_the_highest_not_the_latest_in_time() {
        let endings = [stuck(1, HOUR), stuck(7, 5 * HOUR), stuck(3, 3 * HOUR)];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        assert_eq!(h.newest(), Some(7));
        assert!(comment(&h, 3, 24).ends_with("<!-- foundry:held 7 -->"));
    }

    fn holding(rest: &str) -> String {
        format!("The factory is holding this issue: text.\n\n{rest}")
    }

    #[test]
    fn the_marker_matches_its_attempt_as_a_whole_token() {
        assert!(marked(&holding("<!-- foundry:held 3 -->"), 3));
        assert!(marked(
            &holding("<!-- foundry:held 3 -->\n\n<!-- foundry -->"),
            3
        ));
        assert!(!marked(&holding("<!-- foundry:held 30 -->"), 3));
        assert!(!marked(&holding("<!-- foundry:held 3 -->"), 30));
        assert!(!marked(&holding("<!-- foundry:held 13 -->"), 3));
        assert!(!marked(&holding("<!-- foundry:held3 -->"), 3));
        assert!(!marked(&holding("held 3"), 3));
        assert!(!marked("", 3));
        assert!(marked(
            &holding("<!-- foundry:held 30 -->\n<!-- foundry:held 3 -->"),
            3
        ));
    }

    #[test]
    fn the_marker_counts_only_as_a_line_of_its_own() {
        assert!(marked(
            "The factory is holding this issue: text.\r\n\r\n<!-- foundry:held 3 -->\r\n",
            3
        ));
        assert!(marked(&holding("  <!-- foundry:held 3 -->  \n"), 3));
        assert!(!marked(
            &holding("- attempt 2, time unknown: expected foundry:held 3 in the body"),
            3
        ));
        assert!(!marked(
            &holding("- attempt 2, time unknown: saw <!-- foundry:held 3 --> in a reply"),
            3
        ));
        assert!(!marked(&holding("foundry:held 3"), 3));
        assert!(!marked(&holding("<!-- foundry:held 3 --> and more"), 3));
    }

    #[test]
    fn the_marker_counts_only_in_a_comment_that_opens_as_the_hold_comment() {
        assert!(!marked("text\n\n<!-- foundry:held 3 -->", 3));
        assert!(!marked(
            "The factory stopped this run: stuck.\n\n```text\n<!-- foundry:held 3 -->\n```",
            3
        ));
        assert!(!marked(
            "The run ended stuck.\n\nThe factory is holding this issue: text.\n\n<!-- foundry:held 3 -->",
            3
        ));
    }

    #[test]
    fn the_comment_survives_the_hiding_a_posted_comment_goes_through() {
        let endings = [
            stuck(1, 5 * HOUR),
            because(2, 3 * HOUR, None),
            stuck(3, HOUR),
        ];
        let h = hold(&endings, 3, 24, NOW).unwrap();
        let text = comment(&h, 3, 24);
        let posted = crate::factory::text::for_comment(&text);
        assert_eq!(posted, text);
        assert!(marked(&posted, 3));
    }
}
