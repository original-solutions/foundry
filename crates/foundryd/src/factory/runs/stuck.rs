use std::fmt;

use crate::factory::ledger::steps::{RoundKind, SessionStuck};
use crate::factory::{arbiter, gate_spend, review};

macro_rules! stuck_codes {
    ($($variant:ident => $text:literal,)+) => {
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum StuckCode {
            $($variant,)+
            Other(String),
        }

        impl StuckCode {
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $text,)+
                    Self::Other(code) => code,
                }
            }
        }

        impl From<&str> for StuckCode {
            fn from(code: &str) -> Self {
                match code {
                    $($text => Self::$variant,)+
                    other => Self::Other(other.to_owned()),
                }
            }
        }
    };
}

stuck_codes! {
    ReviewRoundsSpent => "review-rounds-spent",
    ReviewNoProgress => "review-no-progress",
    GateNoChange => "gate-no-change",
    GateRetriesUsedUp => "gate-retries-used-up",
    ChecksRetriesUsedUp => "checks-retries-used-up",
    HeadKeptMoving => "head-kept-moving",
    ReviewNoChange => "review-no-change",
    ReviewFileChanged => "review-file-changed",
    ReviewStateChanged => "review-state-changed",
    ReviewHandedOff => "review-handed-off",
    ReviewCouldNotRun => "review-could-not-run",
    ArbiterRuledAgain => "arbiter-ruled-again",
    ArbiterCouldNotRule => "arbiter-could-not-rule",
    ArbiterUnsure => "arbiter-unsure",
    GateSessionWrote => "gate-session-wrote",
    GateSessionWaited => "gate-session-waited",
    ThreadGone => "thread-gone",
    SessionEndedBadly => "session-ended-badly",
    MachineUnreachable => "machine-unreachable",
    ResumeApprovalUnconfirmed => "resume-approval-unconfirmed",
    TurnUnreadable => "turn-unreadable",
    SessionFailedAtLaunch => "session-failed-at-launch",
    GateFailureUnsent => "gate-failure-unsent",
    ResumeSetupFailed => "resume-setup-failed",
    ResumeLaunchFailed => "resume-launch-failed",
    FeedbackSetupFailed => "feedback-setup-failed",
    FeedbackLaunchFailed => "feedback-launch-failed",
    LaunchFailed => "launch-failed",
    SetupFailed => "setup-failed",
    SessionWaiting => "session-waiting",
    TurnRefused => "turn-refused",
    SessionStuck => "session-stuck",
    SessionWrongAccount => "session-wrong-account",
    SessionGone => "session-gone",
    SessionEnded => "session-ended",
    SessionApiError => "session-api-error",
    TimeLimit => "time-limit",
    StopRequested => "stop-requested",
    LabelRemoved => "label-removed",
    AssigneeChanged => "assignee-changed",
    StuckResumed => "stuck-resumed",
    TextChangedBeforeStart => "text-changed-before-start",
    TextChangedDuringBuild => "text-changed-during-build",
    EditsUnverifiable => "edits-unverifiable",
    ApprovalUnconfirmed => "approval-unconfirmed",
    PrNotBound => "pr-not-bound",
    GateCouldNotRun => "gate-could-not-run",
    ChecksTimedOut => "checks-timed-out",
    BuildArchiveFailed => "build-archive-failed",
    GateArchiveFailed => "gate-archive-failed",
    GateEndRefused => "gate-end-refused",
}

impl StuckCode {
    pub const fn setup_failed(kind: RoundKind) -> Self {
        match kind {
            RoundKind::Resume => Self::ResumeSetupFailed,
            RoundKind::Feedback => Self::FeedbackSetupFailed,
        }
    }

    pub const fn launch_failed(kind: RoundKind) -> Self {
        match kind {
            RoundKind::Resume => Self::ResumeLaunchFailed,
            RoundKind::Feedback => Self::FeedbackLaunchFailed,
        }
    }
}

impl fmt::Display for StuckCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<String> for StuckCode {
    fn from(code: String) -> Self {
        match Self::from(code.as_str()) {
            Self::Other(_) => Self::Other(code),
            known => known,
        }
    }
}

impl serde::Serialize for StuckCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for StuckCode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

impl From<gate_spend::Stuck> for StuckCode {
    fn from(stuck: gate_spend::Stuck) -> Self {
        match stuck {
            gate_spend::Stuck::ReviewRoundsSpent => Self::ReviewRoundsSpent,
            gate_spend::Stuck::ReviewNoProgress => Self::ReviewNoProgress,
            gate_spend::Stuck::GateNoChange => Self::GateNoChange,
            gate_spend::Stuck::GateRetriesUsedUp => Self::GateRetriesUsedUp,
            gate_spend::Stuck::ChecksRetriesUsedUp => Self::ChecksRetriesUsedUp,
            gate_spend::Stuck::HeadKeptMoving => Self::HeadKeptMoving,
        }
    }
}

impl From<review::Stuck> for StuckCode {
    fn from(stuck: review::Stuck) -> Self {
        match stuck {
            review::Stuck::RoundsSpent => Self::ReviewRoundsSpent,
            review::Stuck::NoProgress => Self::ReviewNoProgress,
            review::Stuck::NoChange => Self::ReviewNoChange,
            review::Stuck::FileChanged => Self::ReviewFileChanged,
            review::Stuck::StateChanged => Self::ReviewStateChanged,
            review::Stuck::HandedOff => Self::ReviewHandedOff,
            review::Stuck::CouldNotRun => Self::ReviewCouldNotRun,
        }
    }
}

impl From<arbiter::Stuck> for StuckCode {
    fn from(stuck: arbiter::Stuck) -> Self {
        match stuck {
            arbiter::Stuck::RuledAgain => Self::ArbiterRuledAgain,
            arbiter::Stuck::CouldNotRule => Self::ArbiterCouldNotRule,
            arbiter::Stuck::Unsure => Self::ArbiterUnsure,
        }
    }
}

impl From<SessionStuck> for StuckCode {
    fn from(stuck: SessionStuck) -> Self {
        match stuck {
            SessionStuck::Wrote => Self::GateSessionWrote,
            SessionStuck::Waited => Self::GateSessionWaited,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StuckCode;
    use crate::factory::ledger::steps::{RoundKind, SessionStuck};
    use crate::factory::runs::{Stop, StuckStop};
    use crate::factory::{arbiter, gate_spend, review};

    fn table() -> Vec<(StuckCode, &'static str)> {
        vec![
            (StuckCode::ReviewRoundsSpent, "review-rounds-spent"),
            (StuckCode::ReviewNoProgress, "review-no-progress"),
            (StuckCode::GateNoChange, "gate-no-change"),
            (StuckCode::GateRetriesUsedUp, "gate-retries-used-up"),
            (StuckCode::ChecksRetriesUsedUp, "checks-retries-used-up"),
            (StuckCode::HeadKeptMoving, "head-kept-moving"),
            (StuckCode::ReviewNoChange, "review-no-change"),
            (StuckCode::ReviewFileChanged, "review-file-changed"),
            (StuckCode::ReviewStateChanged, "review-state-changed"),
            (StuckCode::ReviewHandedOff, "review-handed-off"),
            (StuckCode::ReviewCouldNotRun, "review-could-not-run"),
            (StuckCode::ArbiterRuledAgain, "arbiter-ruled-again"),
            (StuckCode::ArbiterCouldNotRule, "arbiter-could-not-rule"),
            (StuckCode::ArbiterUnsure, "arbiter-unsure"),
            (StuckCode::GateSessionWrote, "gate-session-wrote"),
            (StuckCode::GateSessionWaited, "gate-session-waited"),
            (StuckCode::ThreadGone, "thread-gone"),
            (StuckCode::SessionEndedBadly, "session-ended-badly"),
            (StuckCode::MachineUnreachable, "machine-unreachable"),
            (
                StuckCode::ResumeApprovalUnconfirmed,
                "resume-approval-unconfirmed",
            ),
            (StuckCode::TurnUnreadable, "turn-unreadable"),
            (StuckCode::SessionFailedAtLaunch, "session-failed-at-launch"),
            (StuckCode::GateFailureUnsent, "gate-failure-unsent"),
            (StuckCode::ResumeSetupFailed, "resume-setup-failed"),
            (StuckCode::ResumeLaunchFailed, "resume-launch-failed"),
            (StuckCode::FeedbackSetupFailed, "feedback-setup-failed"),
            (StuckCode::FeedbackLaunchFailed, "feedback-launch-failed"),
            (StuckCode::LaunchFailed, "launch-failed"),
            (StuckCode::SetupFailed, "setup-failed"),
            (StuckCode::SessionWaiting, "session-waiting"),
            (StuckCode::TurnRefused, "turn-refused"),
            (StuckCode::SessionStuck, "session-stuck"),
            (StuckCode::SessionWrongAccount, "session-wrong-account"),
            (StuckCode::SessionGone, "session-gone"),
            (StuckCode::SessionEnded, "session-ended"),
            (StuckCode::SessionApiError, "session-api-error"),
            (StuckCode::TimeLimit, "time-limit"),
            (StuckCode::StopRequested, "stop-requested"),
            (StuckCode::LabelRemoved, "label-removed"),
            (StuckCode::AssigneeChanged, "assignee-changed"),
            (StuckCode::StuckResumed, "stuck-resumed"),
            (
                StuckCode::TextChangedBeforeStart,
                "text-changed-before-start",
            ),
            (
                StuckCode::TextChangedDuringBuild,
                "text-changed-during-build",
            ),
            (StuckCode::EditsUnverifiable, "edits-unverifiable"),
            (StuckCode::ApprovalUnconfirmed, "approval-unconfirmed"),
            (StuckCode::PrNotBound, "pr-not-bound"),
            (StuckCode::GateCouldNotRun, "gate-could-not-run"),
            (StuckCode::ChecksTimedOut, "checks-timed-out"),
            (StuckCode::BuildArchiveFailed, "build-archive-failed"),
            (StuckCode::GateArchiveFailed, "gate-archive-failed"),
            (StuckCode::GateEndRefused, "gate-end-refused"),
        ]
    }

    #[test]
    fn every_code_has_its_exact_text_and_reads_back_from_it() {
        for (code, text) in table() {
            assert_eq!(code.as_str(), text);
            assert_eq!(code.to_string(), text);
            assert_eq!(StuckCode::from(code.as_str()), code, "{text}");
        }
    }

    #[test]
    fn a_const_still_read_as_a_ledger_reason_is_its_code_text() {
        assert_eq!(
            crate::factory::runs::progress::CHECKS_TIMED_OUT,
            StuckCode::ChecksTimedOut.as_str()
        );
    }

    #[test]
    fn no_two_codes_share_a_text() {
        let rows = table();
        let mut texts: Vec<&str> = rows.iter().map(|(_, text)| *text).collect();
        texts.sort_unstable();
        texts.dedup();
        assert_eq!(texts.len(), rows.len());
    }

    #[test]
    fn a_code_this_build_does_not_know_reads_back_as_other_with_its_text() {
        let code = StuckCode::from("no-such-code");
        assert_eq!(code, StuckCode::Other("no-such-code".into()));
        assert_eq!(code.as_str(), "no-such-code");
        assert_eq!(code.to_string(), "no-such-code");
    }

    #[test]
    fn the_typed_stuck_ends_are_the_codes_of_the_same_text() {
        for stuck in [
            gate_spend::Stuck::ReviewRoundsSpent,
            gate_spend::Stuck::ReviewNoProgress,
            gate_spend::Stuck::GateNoChange,
            gate_spend::Stuck::GateRetriesUsedUp,
            gate_spend::Stuck::ChecksRetriesUsedUp,
            gate_spend::Stuck::HeadKeptMoving,
        ] {
            let code = StuckCode::from(stuck);
            assert_eq!(code.as_str(), stuck.reason());
            assert!(!matches!(code, StuckCode::Other(_)), "{code}");
        }
        for stuck in [
            review::Stuck::RoundsSpent,
            review::Stuck::NoProgress,
            review::Stuck::NoChange,
            review::Stuck::FileChanged,
            review::Stuck::StateChanged,
            review::Stuck::HandedOff,
            review::Stuck::CouldNotRun,
        ] {
            let code = StuckCode::from(stuck);
            assert_eq!(code.as_str(), stuck.reason());
            assert!(!matches!(code, StuckCode::Other(_)), "{code}");
        }
        for stuck in [
            arbiter::Stuck::RuledAgain,
            arbiter::Stuck::CouldNotRule,
            arbiter::Stuck::Unsure,
        ] {
            let code = StuckCode::from(stuck);
            assert_eq!(code.as_str(), stuck.reason());
            assert!(!matches!(code, StuckCode::Other(_)), "{code}");
        }
        for stuck in [SessionStuck::Wrote, SessionStuck::Waited] {
            let code = StuckCode::from(stuck);
            assert_eq!(code.as_str(), stuck.reason());
            assert!(!matches!(code, StuckCode::Other(_)), "{code}");
        }
    }

    #[test]
    fn a_round_that_fails_names_its_kind() {
        assert_eq!(
            StuckCode::setup_failed(RoundKind::Resume),
            StuckCode::ResumeSetupFailed
        );
        assert_eq!(
            StuckCode::setup_failed(RoundKind::Feedback),
            StuckCode::FeedbackSetupFailed
        );
        assert_eq!(
            StuckCode::launch_failed(RoundKind::Resume),
            StuckCode::ResumeLaunchFailed
        );
        assert_eq!(
            StuckCode::launch_failed(RoundKind::Feedback),
            StuckCode::FeedbackLaunchFailed
        );
    }

    #[derive(serde::Serialize)]
    struct Before {
        code: String,
        stop: Stop,
    }

    fn stop() -> Stop {
        Stop {
            branch: Some("fac/1-1".into()),
            commits_ahead: Some(2),
            ..Stop::new("the session is gone")
        }
    }

    #[test]
    fn a_decision_is_written_as_the_string_form_it_had() {
        for (code, text) in table() {
            let now = serde_json::to_string(&StuckStop { code, stop: stop() }).unwrap();
            let before = serde_json::to_string(&Before {
                code: text.into(),
                stop: stop(),
            })
            .unwrap();
            assert_eq!(now, before);
        }
        let other = StuckStop {
            code: StuckCode::Other("no-such-code".into()),
            stop: stop(),
        };
        assert!(
            serde_json::to_string(&other)
                .unwrap()
                .starts_with(r#"{"code":"no-such-code","#)
        );
    }

    #[test]
    fn a_decision_written_before_reads_back_to_its_code() {
        let raw = r#"{"code":"session-gone","stop":{"reason":"the session is gone","detail":null,"session_text":null,"recorded_text":null,"branch":null,"commits_ahead":null}}"#;
        let decision = serde_json::from_str::<StuckStop>(raw).unwrap();
        assert_eq!(decision.code, StuckCode::SessionGone);
        assert_eq!(decision.stop, Stop::new("the session is gone"));
        let unknown = r#"{"code":"no-such-code","stop":{"reason":"r"}}"#;
        let decision = serde_json::from_str::<StuckStop>(unknown).unwrap();
        assert_eq!(decision.code, StuckCode::Other("no-such-code".into()));
    }
}
