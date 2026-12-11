#[cfg(test)]
mod tests {
    use foundry_proto::factory::{RunActivity, RunEvent, RunId};

    use super::{activity_now, activity_of};
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::Step;

    const SESSION: &str = "5b0f8a52-7c4e-4a8e-9d55-0b5e8f1f6a10";
    const HEAD: &str = "cb6b77800000000000000000000000000000000a";

    fn of(text: &str) -> Option<RunActivity> {
        activity_of(&Step::parse(text))
    }

    fn event(ms: u64, name: &str, data: serde_json::Value) -> RunEvent {
        RunEvent {
            run: RunId::new("o/foundry", 7, 1).unwrap(),
            generation: 1,
            ts: String::new(),
            ms,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn step(ms: u64, text: &str) -> RunEvent {
        let (name, data) = Event::StepChanged { step: text.into() }.parts();
        event(ms, name, data)
    }

    #[test]
    fn each_row_of_the_table_maps_its_steps() {
        let rows = [
            (
                "approved 2026-12-11T18:00:00Z",
                Some(RunActivity::SettingUp),
            ),
            ("launch-sending", Some(RunActivity::SettingUp)),
            (
                "launch-sending resumed-from fac/7-1",
                Some(RunActivity::SettingUp),
            ),
            ("feedback-sending 2", Some(RunActivity::SettingUp)),
            ("resume-requested 1", Some(RunActivity::SettingUp)),
            (
                &format!("send-typed {SESSION}"),
                Some(RunActivity::Building),
            ),
            ("turn-mode relay", Some(RunActivity::Building)),
            (
                &format!("resume-turn-answered {SESSION} 3"),
                Some(RunActivity::Building),
            ),
            (
                &format!("gate-requested 1 1 {HEAD} main fleet"),
                Some(RunActivity::GateRunning),
            ),
            ("gate-waiting 2", Some(RunActivity::GateSlot)),
            (
                &format!("gate-session-started 1 {SESSION}"),
                Some(RunActivity::GateSession),
            ),
            ("gate-receipt-passed 1", Some(RunActivity::Checks)),
            (
                &format!("ci-waiting 1 {HEAD} 6 3827778 main"),
                Some(RunActivity::Checks),
            ),
            ("checks-waiting 6 3827778", Some(RunActivity::Checks)),
            ("review-waiting 1", Some(RunActivity::Reviewing)),
            ("gate-receipt-failed 1", Some(RunActivity::SendingBack)),
            ("gate-sending 1 2", Some(RunActivity::SendingBack)),
            (
                &format!("gate-passed {HEAD} 1"),
                Some(RunActivity::Finishing),
            ),
            ("gate-archive-failed 1", Some(RunActivity::Finishing)),
            ("build-archiving", Some(RunActivity::Finishing)),
            ("build-session-ended", Some(RunActivity::Finishing)),
            ("feedback-read 6 3827778", None),
            ("stuck-stop gate", None),
            ("claim-repaired released", None),
            ("a-step-a-later-build-writes 1", None),
        ];
        for (text, activity) in rows {
            assert_eq!(
                of(text),
                activity,
                "{text} parsed as {:?}",
                Step::parse(text)
            );
        }
    }

    #[test]
    fn a_run_with_no_step_has_no_activity() {
        let events = [event(10, "claimed", serde_json::json!({}))];
        assert_eq!(activity_now(&events), (None, None));
        assert_eq!(activity_now(&[]), (None, None));
    }

    #[test]
    fn the_activity_starts_at_the_oldest_step_of_the_newest_unbroken_trail() {
        let events = [
            step(10, "gate-receipt-passed 1"),
            step(20, &format!("gate-session-started 1 {SESSION}")),
            step(30, &format!("ci-waiting 1 {HEAD} 6 3827778 main")),
            event(35, "pr_opened", serde_json::json!({})),
            step(40, "checks-waiting 6 3827778"),
        ];
        assert_eq!(activity_now(&events), (Some(RunActivity::Checks), Some(30)));
    }

    #[test]
    fn a_newest_step_with_no_activity_hides_an_older_one() {
        let events = [
            step(10, &format!("gate-passed {HEAD} 1")),
            step(20, "feedback-read 6 3827778"),
        ];
        assert_eq!(activity_now(&events), (None, None));
    }
}
