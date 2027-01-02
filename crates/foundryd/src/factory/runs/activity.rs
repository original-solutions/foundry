use std::collections::BTreeSet;

use foundry_proto::factory::{
    RunActivity, RunAnswer, RunChoice, RunDecision, RunEvent, RunQuestion, RunRuling,
    RunRulingFinding,
};

use super::progress::{read_progress, step_text};
use super::{question, ruling};
use crate::factory::council;
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::{MergeHeld, Ruled, Step};
use crate::factory::lifecycle::State;

pub(super) struct MachineWaits {
    pub(super) ended: Vec<(u64, u64)>,
    pub(super) open: Option<u64>,
}

pub(super) fn read_machine_waits(events: &[RunEvent]) -> MachineWaits {
    let mut waits = MachineWaits {
        ended: Vec::new(),
        open: None,
    };
    for event in events {
        let step = step_text(event).map(|text| Step::parse(&text));
        if step == Some(Step::MachineWaiting) {
            waits.open.get_or_insert(event.ms);
            continue;
        }
        if step != Some(Step::MachineWaitOver) && step.as_ref().is_some_and(aside) {
            continue;
        }
        if let Some(from) = waits.open.take() {
            waits.ended.push((from, event.ms));
        }
    }
    waits
}

pub fn live_activity(events: &[RunEvent]) -> (Option<RunActivity>, Option<u64>) {
    let said = activity_now(events);
    match read_machine_waits(events).open {
        Some(since) if said.0 != Some(RunActivity::GateSlot) => {
            (Some(RunActivity::WaitingOnMachine), Some(since))
        }
        _ => said,
    }
}

pub fn activity_now(events: &[RunEvent]) -> (Option<RunActivity>, Option<u64>) {
    let mut ci_pending = false;
    let mut live_reviews: BTreeSet<u32> = BTreeSet::new();
    let mut resolved: Vec<(Option<RunActivity>, u64)> = Vec::new();
    let mut session_started = false;
    let mut building = false;
    for event in events {
        match event.event.as_str() {
            names::SESSION_LAUNCHED => {
                session_started = true;
                continue;
            }
            names::SESSION_INTERRUPTED => {
                session_started = false;
                if std::mem::take(&mut building) {
                    resolved.push((Some(RunActivity::SettingUp), event.ms));
                }
                continue;
            }
            names::STATE_CHANGED => {
                building = false;
                let started = std::mem::take(&mut session_started);
                if let Some(Event::StateChanged {
                    to: State::Building,
                    ..
                }) = Event::from_parts(&event.event, &event.data)
                {
                    ci_pending = false;
                    live_reviews.clear();
                    if started {
                        building = true;
                        resolved.push((Some(RunActivity::Building), event.ms));
                    }
                }
                continue;
            }
            _ => {}
        }
        let Some(text) = step_text(event) else {
            continue;
        };
        let step = Step::parse(&text);
        if aside(&step) {
            continue;
        }
        building = false;
        let activity = match &step {
            Step::CiWaiting { .. } => {
                ci_pending = true;
                live_reviews.clear();
                activity_of(&step)
            }
            Step::GateRequested { .. }
            | Step::GateHeadMoved { .. }
            | Step::GateMovedWhilePending { .. }
            | Step::GateFailing { .. }
            | Step::RulingGateRequested { .. } => {
                ci_pending = false;
                live_reviews.clear();
                activity_of(&step)
            }
            Step::ReviewRequested { k, .. }
            | Step::ReviewSessionRequested { k, .. }
            | Step::CouncilRequested { k, .. } => {
                live_reviews.insert(*k);
                activity_of(&step)
            }
            Step::GateEnded { k, .. }
            | Step::GateArchived { k }
            | Step::GateLeft { k, .. }
            | Step::ReviewDropped { k }
            | Step::ReviewCouldNotRun { k, .. } => {
                live_reviews.remove(k);
                activity_of(&step)
            }
            Step::CouncilPosted { k, .. } => {
                live_reviews.remove(k);
                if ci_pending {
                    Some(RunActivity::Checks)
                } else {
                    activity_of(&step)
                }
            }
            Step::ReviewPassed { k } => {
                live_reviews.remove(k);
                if ci_pending {
                    Some(RunActivity::Checks)
                } else {
                    Some(RunActivity::Finishing)
                }
            }
            Step::ChecksSpent { .. } | Step::ChecksWaiting { .. } if !live_reviews.is_empty() => {
                Some(RunActivity::Reviewing)
            }
            Step::RulingSaved { .. } if ruling::waits_on_the_council(events) => {
                Some(RunActivity::CouncilVoting)
            }
            Step::GatePassed { .. } => {
                ci_pending = false;
                if !live_reviews.is_empty() {
                    Some(RunActivity::Reviewing)
                } else {
                    Some(RunActivity::Finishing)
                }
            }
            _ => activity_of(&step),
        };
        resolved.push((activity, event.ms));
    }
    let mut steps = resolved.into_iter().rev();
    let Some((Some(activity), mut since)) = steps.next() else {
        return (None, None);
    };
    for (older, ms) in steps {
        if older != Some(activity) {
            break;
        }
        since = ms;
    }
    (Some(activity), Some(since))
}

pub fn merge_note(events: &[RunEvent]) -> Option<String> {
    let seen = read_progress(events);
    let pass = seen
        .pass
        .filter(|_| seen.state == Some(State::PrOpen) && !seen.finished)?;
    let same = |head: &str| head.eq_ignore_ascii_case(&pass.sha);
    events
        .iter()
        .rev()
        .filter_map(step_text)
        .find_map(|text| match Step::parse(&text) {
            Step::MergeWaiting { head, wait } if same(&head) => {
                Some(Some(council::will_merge_once(&wait)))
            }
            Step::MergeHeld { head, held } if same(&head) => Some(Some(match held {
                MergeHeld::Condition { words, .. } => words,
                MergeHeld::Refused { message } => council::merge_refused(&message),
                MergeHeld::Lost => council::MERGE_LOST.to_owned(),
            })),
            Step::MergeSent { head }
            | Step::MergeRecorded { head, .. }
            | Step::MergeCommented { head }
                if same(&head) =>
            {
                Some(None)
            }
            _ => None,
        })
        .flatten()
}

pub fn ruling_now(events: &[RunEvent]) -> Option<RunRuling> {
    let card = ruling::card(events)?;
    let (at, event) = events.iter().enumerate().rev().find(|(_, event)| {
        step_text(event)
            .is_some_and(|text| matches!(Step::parse(&text), Step::RulingRequested { .. }))
    })?;
    let findings: Vec<RunRulingFinding> = card
        .rulings
        .unwrap_or_default()
        .into_iter()
        .map(|ruling| RunRulingFinding {
            id: ruling.id,
            ruling: ruled_text(ruling.ruling).to_owned(),
            reason: ruling.reason,
        })
        .collect();
    let could_not_rule = findings.is_empty()
        && events[at..].iter().filter_map(step_text).any(|text| {
            matches!(
                Step::parse(&text),
                Step::StuckCommenting { .. } | Step::StuckStop { .. } | Step::StuckDetail { .. }
            )
        });
    let (machine, workspace) = match card.machine {
        Some(machine) => (
            machine,
            crate::factory::gate::arbiter_name(&event.run, card.k),
        ),
        None => (String::new(), String::new()),
    };
    Some(RunRuling {
        k: card.k,
        ids: card.ids,
        machine,
        workspace,
        login: card.login,
        findings,
        comment: card.comment.filter(|url| crate::git_auth::github_page(url)),
        could_not_rule,
    })
}

pub fn decision_now(events: &[RunEvent]) -> Option<RunDecision> {
    let last = question::last(events)?;
    if matches!(last, question::Told::Asked(_)) && ruling::waits_on_the_council(events) {
        return None;
    }
    let (asked, answers) = match last {
        question::Told::Asked(asked) => (asked, Vec::new()),
        question::Told::Answered(answered) => (answered.asked, answered.answers),
    };
    Some(RunDecision {
        pr_url: asked.url,
        questions: asked
            .questions
            .into_iter()
            .map(|question| RunQuestion {
                answer: answers
                    .iter()
                    .find(|answer| answer.id == question.id)
                    .map(|answer| RunAnswer {
                        kind: answer.kind.word().into(),
                        text: answer.text.clone(),
                        by: answer.by.clone(),
                    }),
                id: question.id,
                question: question.text,
                choices: question
                    .choices
                    .into_iter()
                    .map(|choice| RunChoice {
                        kind: choice.kind.word().into(),
                        text: choice.text,
                    })
                    .collect(),
            })
            .collect(),
        decided: asked
            .decided
            .into_iter()
            .map(|ruling| RunRulingFinding {
                id: ruling.id,
                ruling: ruled_text(if ruling.stands {
                    Ruled::Stands
                } else {
                    Ruled::Wrong
                })
                .to_owned(),
                reason: ruling.reason,
            })
            .collect(),
    })
}

fn ruled_text(ruled: Ruled) -> &'static str {
    match ruled {
        Ruled::Stands => "stands",
        Ruled::Wrong => "wrong",
        Ruled::Unsure => "unsure",
    }
}

pub(super) fn aside(step: &Step) -> bool {
    matches!(
        step,
        Step::MachineWaiting
            | Step::MachineWaitOver
            | Step::ForwardWait { .. }
            | Step::ForwardWaitCancelled { .. }
            | Step::CommentsUnreadFrom { .. }
            | Step::CommentRefused { .. }
            | Step::CommentDropped { .. }
            | Step::BodyEditRefused { .. }
            | Step::BodyEditDropped { .. }
            | Step::BodyEditForwarded { .. }
    )
}

pub fn activity_of(step: &Step) -> Option<RunActivity> {
    match step {
        Step::Approved { .. }
        | Step::ApprovalRechecked
        | Step::DirectorAccepted { .. }
        | Step::Builder { .. }
        | Step::DirectorAsked { .. }
        | Step::DirectorAnswered { .. }
        | Step::WorkspaceRequested { .. }
        | Step::WorkspaceCreated { .. }
        | Step::LaunchBase { .. }
        | Step::LaunchModel { .. }
        | Step::LaunchProvider { .. }
        | Step::LaunchSending
        | Step::LaunchSendingResumed { .. }
        | Step::LaunchResuming { .. }
        | Step::LaunchResending { .. }
        | Step::LaunchResent { .. }
        | Step::LaunchTaken { .. }
        | Step::LaunchEndingSessions
        | Step::SandboxWaiting
        | Step::ClaimAssigning
        | Step::ClaimMoved { .. }
        | Step::RoundArchiving { .. }
        | Step::RoundArchiveAsked { .. }
        | Step::RoundMachine { .. }
        | Step::RoundMachineGivenUp { .. }
        | Step::RoundRequested { .. }
        | Step::RoundWorkspace { .. }
        | Step::RoundEndingSessions { .. }
        | Step::RoundSending { .. }
        | Step::RoundResending { .. } => Some(RunActivity::SettingUp),
        Step::LaunchPullRequest { .. }
        | Step::TurnRead { .. }
        | Step::TurnModeRelay
        | Step::SendIntent { .. }
        | Step::SendTyped { .. }
        | Step::SendRefused { .. }
        | Step::ResultLineReminding { .. }
        | Step::ResultLineReminded
        | Step::InterruptionSent { .. }
        | Step::RateLimitedSent { .. }
        | Step::ServerErrorRetry { .. }
        | Step::AgentDiedResumed { .. }
        | Step::ResumeTurnAnswered { .. }
        | Step::ResumeTurnShown { .. } => Some(RunActivity::Building),
        Step::ResumeTurnWaiting { .. } | Step::ResumeTurnFailing { .. } => {
            Some(RunActivity::WaitingForTurn)
        }
        Step::GateRequested { .. }
        | Step::GateCreated { .. }
        | Step::GateHeadMoved { .. }
        | Step::GateMovedWhilePending { .. } => Some(RunActivity::GateRunning),
        Step::GateQueued { .. } => Some(RunActivity::GateSlot),
        Step::GateCouldNotRun { .. }
        | Step::GateWaiting { .. }
        | Step::ReviewCouldNotRun { .. }
        | Step::ReviewWaiting { .. } => Some(RunActivity::BackingOff),
        Step::GateUnseen { .. } | Step::BuildSessionWaiting { .. } => {
            Some(RunActivity::WaitingOnMachine)
        }
        Step::GateSessionRequested { .. }
        | Step::GateSessionStarted { .. }
        | Step::GateSessionRetried { .. } => Some(RunActivity::GateSession),
        Step::CiWaiting { .. }
        | Step::ReviewCarried { .. }
        | Step::ChecksWaiting { .. }
        | Step::ChecksRereading { .. }
        | Step::ChecksSpent { .. }
        | Step::GateReceiptNeedsPerson { .. }
        | Step::GateReceiptPassed { .. } => Some(RunActivity::Checks),
        Step::ReviewRequested { .. }
        | Step::ReviewSaved { .. }
        | Step::ReviewSessionRequested { .. }
        | Step::ReviewSessionStarted { .. }
        | Step::ReviewSettlesSent { .. }
        | Step::ReviewPrompts { .. }
        | Step::CouncilRequested { .. }
        | Step::CouncilBase { .. }
        | Step::CouncilStarted { .. }
        | Step::CouncilEnded { .. }
        | Step::CouncilPosted { .. } => Some(RunActivity::Reviewing),
        Step::RulingRequested { .. }
        | Step::RulingLogin { .. }
        | Step::RulingBase { .. }
        | Step::RulingStarted { .. }
        | Step::RulingRefused { .. }
        | Step::RulingEnded { .. }
        | Step::RulingUnseen { .. }
        | Step::RulingSecretHeld { .. } => Some(RunActivity::Ruling),
        Step::RulingSecretWaiting { .. }
        | Step::RulingSecretCommenting { .. }
        | Step::RulingSecretPosted { .. } => Some(RunActivity::WaitingForDirectorToken),
        Step::GateReceiptFailed { .. } | Step::GateFailing { .. } | Step::GateSending { .. } => {
            Some(RunActivity::SendingBack)
        }
        Step::GateSessionStuck { .. } => Some(RunActivity::Unknown),
        Step::GatePassed { .. }
        | Step::ReviewPassed { .. }
        | Step::GateReadyMarked { .. }
        | Step::GateResultsCommenting { .. }
        | Step::GateResultsPosted
        | Step::GateEnded { .. }
        | Step::GateArchived { .. }
        | Step::GateLeft { .. }
        | Step::BuildSessionEnded
        | Step::BuildSessionLeft { .. }
        | Step::BuildArchived
        | Step::BuildLeft { .. } => Some(RunActivity::Finishing),
        Step::GateArchiving { .. }
        | Step::BuildArchiving
        | Step::GateArchiveWaiting { .. }
        | Step::GateArchiveFailed { .. }
        | Step::GateEndRefused { .. }
        | Step::ReviewDropped { .. }
        | Step::BuildArchiveWaiting { .. }
        | Step::BuildArchiveFailed => Some(RunActivity::Archiving),
        Step::ReconcileSessionEnded
        | Step::ReconcileEndRefused { .. }
        | Step::ReconcileArchiving { .. }
        | Step::ReconcileArchived { .. }
        | Step::ReconcileLeft { .. }
        | Step::FeedbackRead { .. }
        | Step::ConflictsAsked
        | Step::ConflictsRound { .. }
        | Step::ClaimMovedGivenUp { .. }
        | Step::ApprovalWithdrawn
        | Step::ResumeByComment
        | Step::StuckCommenting { .. }
        | Step::StuckStop { .. }
        | Step::StuckDetail { .. }
        | Step::QuestionsCommenting { .. }
        | Step::MachineWaiting
        | Step::MachineWaitOver
        | Step::ForwardWait { .. }
        | Step::ForwardWaitCancelled { .. }
        | Step::CommentsUnreadFrom { .. }
        | Step::CommentRefused { .. }
        | Step::CommentDropped { .. }
        | Step::BodyEditRefused { .. }
        | Step::BodyEditDropped { .. }
        | Step::BodyEditForwarded { .. }
        | Step::ClaimRepairedFinished
        | Step::ClaimRepairedReleased
        | Step::RulingSaved { .. }
        | Step::RulingGateRequested { .. }
        | Step::CouncilFinding { .. }
        | Step::MergeWaiting { .. }
        | Step::MergeUnknown { .. }
        | Step::MergeHeld { .. }
        | Step::MergeSent { .. }
        | Step::MergeRecorded { .. }
        | Step::MergeCommented { .. }
        | Step::QueueJoined { .. }
        | Step::QueueBuilding { .. }
        | Step::QueueBuilt { .. }
        | Step::QueueResult { .. }
        | Step::QueueLeft { .. }
        | Step::QueueSentBack { .. }
        | Step::QueueOrdered { .. }
        | Step::QueueWindow { .. }
        | Step::QueueUnbuilt { .. }
        | Step::QueueSteppedOut { .. }
        | Step::QueueRefused { .. }
        | Step::QueueHeld { .. }
        | Step::QueueCleared { .. }
        | Step::CouncilSaved { .. }
        | Step::CouncilSeats { .. }
        | Step::CouncilShadowAsked { .. }
        | Step::CouncilShadowChosen { .. }
        | Step::CouncilShadowStarted { .. }
        | Step::CouncilShadowWhy { .. }
        | Step::GateSessionReviewer { .. }
        | Step::GateSessionBuiltIn { .. }
        | Step::CouncilShadow { .. }
        | Step::Unknown(_) => None,
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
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
            ("sandbox-waiting", Some(RunActivity::SettingUp)),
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
            ("gate-waiting 2", Some(RunActivity::BackingOff)),
            (
                "gate-queued 1 gate 1700000000000",
                Some(RunActivity::GateSlot),
            ),
            ("gate-queued 2 review 0", Some(RunActivity::GateSlot)),
            ("gate-queued 2 council 5", Some(RunActivity::GateSlot)),
            (
                &format!("gate-session-started 1 {SESSION}"),
                Some(RunActivity::GateSession),
            ),
            (
                r#"gate-receipt-needs-person 1 [{"criterion":"a","what":"b"}]"#,
                Some(RunActivity::Checks),
            ),
            ("gate-receipt-passed 1", Some(RunActivity::Checks)),
            (
                &format!("ci-waiting 1 {HEAD} 6 3827778 main"),
                Some(RunActivity::Checks),
            ),
            ("checks-waiting 6 3827778", Some(RunActivity::Checks)),
            ("checks-rereading 1 6 3827778", Some(RunActivity::Checks)),
            ("checks-spent 600000", Some(RunActivity::Checks)),
            ("review-waiting 1", Some(RunActivity::BackingOff)),
            (
                "review-session-requested 1 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 00000000-0000-0000-0000-000000000002 00000000-0000-0000-0000-000000000b02",
                Some(RunActivity::Reviewing),
            ),
            ("review-session-started 4", Some(RunActivity::Reviewing)),
            ("review-settles-sent 4 F1", Some(RunActivity::Reviewing)),
            (
                "review-prompts 4 shared\nRead.",
                Some(RunActivity::Reviewing),
            ),
            (
                "council-requested 1 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 00000000-0000-0000-0000-000000000002 00000000-0000-0000-0000-000000000b02 1",
                Some(RunActivity::Reviewing),
            ),
            (
                "council-base 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
                Some(RunActivity::Reviewing),
            ),
            ("council-started 4", Some(RunActivity::Reviewing)),
            ("gate-receipt-failed 1", Some(RunActivity::SendingBack)),
            ("gate-sending 1 2", Some(RunActivity::SendingBack)),
            (
                &format!("gate-passed {HEAD} 1"),
                Some(RunActivity::Finishing),
            ),
            ("gate-archive-failed 1", Some(RunActivity::Archiving)),
            ("build-archiving", Some(RunActivity::Archiving)),
            ("build-session-ended", Some(RunActivity::Finishing)),
            ("feedback-read 6 3827778", None),
            (
                "council-shadow-asked 4 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb c1",
                None,
            ),
            ("council-shadow-chosen 4", None),
            ("council-shadow-started 4", None),
            ("council-shadow-why 4 \"it is full\"", None),
            ("gate-session-reviewer 4 council", None),
            ("gate-session-built-in 4", None),
            (
                "council-shadow 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 complete 99",
                None,
            ),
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

#[cfg(test)]
#[cfg(not(macos_check))]
mod truthful_activities {
    use foundry_proto::factory::{RunActivity, RunEvent, RunId};
    use foundry_proto::ids::SessionId;

    use super::{activity_now, activity_of, live_activity};
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::{QueuedKind, SessionStuck, Step};

    const HEAD: &str = "cb6b77800000000000000000000000000000000a";

    fn session() -> SessionId {
        SessionId(uuid::Uuid::parse_str("5b0f8a52-7c4e-4a8e-9d55-0b5e8f1f6a10").unwrap())
    }

    fn step(ms: u64, step: &Step) -> RunEvent {
        let (name, data) = Event::StepChanged {
            step: step.to_string(),
        }
        .parts();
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

    fn assert_maps(rows: Vec<(Step, Option<RunActivity>)>) {
        for (step, activity) in rows {
            assert_eq!(activity_of(&step), activity, "{step:?}");
            assert_eq!(
                activity_of(&Step::parse(&step.to_string())),
                activity,
                "{step} parsed as {:?}",
                Step::parse(&step.to_string())
            );
        }
    }

    fn could_not_run(review: bool) -> Step {
        let (attempt, k, failures, wait, reason) =
            (1, 2, 1, "3".to_owned(), "its machine is gone".to_owned());
        if review {
            Step::ReviewCouldNotRun {
                attempt,
                k,
                failures,
                wait,
                reason,
            }
        } else {
            Step::GateCouldNotRun {
                attempt,
                k,
                failures,
                wait,
                reason,
            }
        }
    }

    fn checks() -> Step {
        Step::ChecksWaiting {
            generation: 6,
            ms: 3827778,
        }
    }

    fn side_effects() -> Vec<Step> {
        let at = "2026-12-02T09:10:00Z".to_owned();
        vec![
            Step::MachineWaiting,
            Step::MachineWaitOver,
            Step::ForwardWait { k: 2 },
            Step::ForwardWaitCancelled { k: 2 },
            Step::CommentsUnreadFrom { ms: 3_827_778 },
            Step::CommentRefused {
                id: "7340045757".into(),
            },
            Step::CommentDropped {
                id: "7340045757".into(),
            },
            Step::BodyEditRefused {
                edited_at: at.clone(),
            },
            Step::BodyEditDropped {
                edited_at: at.clone(),
            },
            Step::BodyEditForwarded { edited_at: at },
        ]
    }

    #[test]
    fn a_gate_or_review_that_could_not_run_is_backing_off() {
        assert_maps(vec![
            (could_not_run(false), Some(RunActivity::BackingOff)),
            (could_not_run(true), Some(RunActivity::BackingOff)),
            (
                Step::GateWaiting {
                    failures: "2".into(),
                },
                Some(RunActivity::BackingOff),
            ),
            (
                Step::ReviewWaiting {
                    failures: "1".into(),
                },
                Some(RunActivity::BackingOff),
            ),
        ]);
    }

    fn gate_queued(ms: u64) -> RunEvent {
        step(
            ms,
            &Step::GateQueued {
                attempt: 1,
                kind: QueuedKind::Gate,
                ms,
            },
        )
    }

    #[test]
    fn a_run_with_an_open_machine_wait_waits_for_a_machine_from_when_it_began() {
        let checks = Step::CiWaiting {
            attempt: 1,
            head: "a".repeat(40),
            base: "main".into(),
            generation: 1,
            ms: 10,
        };
        let mut events = vec![step(10, &checks), step(40, &Step::MachineWaiting)];
        assert_eq!(
            live_activity(&events),
            (Some(RunActivity::WaitingOnMachine), Some(40))
        );
        events.push(step(60, &Step::MachineWaitOver));
        assert_eq!(
            live_activity(&events),
            (Some(RunActivity::Checks), Some(10))
        );
    }

    #[test]
    fn a_gate_in_the_queue_keeps_its_place_while_it_waits_for_a_machine() {
        let events = vec![gate_queued(20), step(40, &Step::MachineWaiting)];
        assert_eq!(
            live_activity(&events),
            (Some(RunActivity::GateSlot), Some(20))
        );
    }

    #[test]
    fn only_a_queued_gate_waits_for_a_gate_machine() {
        assert_maps(vec![
            (
                Step::GateQueued {
                    attempt: 1,
                    kind: QueuedKind::Gate,
                    ms: 1_700_000_000_000,
                },
                Some(RunActivity::GateSlot),
            ),
            (
                Step::GateQueued {
                    attempt: 2,
                    kind: QueuedKind::Council,
                    ms: 0,
                },
                Some(RunActivity::GateSlot),
            ),
        ]);
    }

    #[test]
    fn archiving_a_gate_or_build_workspace_is_archiving() {
        assert_maps(vec![
            (Step::GateArchiving { k: 1 }, Some(RunActivity::Archiving)),
            (Step::BuildArchiving, Some(RunActivity::Archiving)),
            (
                Step::GateArchiveWaiting {
                    k: 1,
                    generation: 2,
                    ms: 5_000,
                },
                Some(RunActivity::Archiving),
            ),
            (
                Step::GateArchiveFailed { k: 1 },
                Some(RunActivity::Archiving),
            ),
            (Step::GateEndRefused { k: 1 }, Some(RunActivity::Archiving)),
            (Step::ReviewDropped { k: 2 }, Some(RunActivity::Archiving)),
            (
                Step::BuildArchiveWaiting {
                    generation: 2,
                    ms: 5_000,
                },
                Some(RunActivity::Archiving),
            ),
            (Step::BuildArchiveFailed, Some(RunActivity::Archiving)),
        ]);
    }

    #[test]
    fn an_unseen_gate_or_a_waiting_build_session_is_waiting_on_its_machine() {
        assert_maps(vec![
            (
                Step::GateUnseen { k: 1 },
                Some(RunActivity::WaitingOnMachine),
            ),
            (
                Step::BuildSessionWaiting {
                    generation: 2,
                    ms: 5_000,
                },
                Some(RunActivity::WaitingOnMachine),
            ),
        ]);
    }

    #[test]
    fn a_resume_turn_waiting_or_failing_is_waiting_for_its_turn() {
        assert_maps(vec![
            (
                Step::ResumeTurnWaiting {
                    session: session(),
                    turn: 3,
                    generation: 2,
                    ms: 5_000,
                },
                Some(RunActivity::WaitingForTurn),
            ),
            (
                Step::ResumeTurnFailing {
                    session: session(),
                    turn: 3,
                    generation: 2,
                    ms: 5_000,
                },
                Some(RunActivity::WaitingForTurn),
            ),
        ]);
    }

    #[test]
    fn a_gate_session_gone_stuck_is_not_sending_findings_back() {
        assert_maps(vec![
            (
                Step::GateSessionStuck {
                    attempt: 1,
                    k: 2,
                    verdict: SessionStuck::Wrote,
                },
                Some(RunActivity::Unknown),
            ),
            (
                Step::GateSessionStuck {
                    attempt: 1,
                    k: 2,
                    verdict: SessionStuck::Waited,
                },
                Some(RunActivity::Unknown),
            ),
        ]);
    }

    #[test]
    fn a_forwarded_comment_keeps_the_active_phase_and_its_start() {
        for aside in side_effects() {
            let events = [step(10, &checks()), step(20, &checks()), step(30, &aside)];
            assert_eq!(
                activity_now(&events),
                (Some(RunActivity::Checks), Some(10)),
                "{aside}"
            );
        }
    }

    #[test]
    fn a_trail_runs_on_across_side_effect_steps() {
        let mut events = vec![step(10, &checks())];
        for (n, aside) in side_effects().iter().enumerate() {
            events.push(step(20 + n as u64, aside));
        }
        events.push(step(100, &checks()));
        assert_eq!(activity_now(&events), (Some(RunActivity::Checks), Some(10)));
    }

    #[test]
    fn a_side_effect_step_does_not_join_two_different_phases() {
        let events = [
            step(10, &checks()),
            step(
                15,
                &Step::GatePassed {
                    sha: HEAD.into(),
                    n: 1,
                },
            ),
            step(20, &Step::ForwardWait { k: 1 }),
            step(30, &checks()),
        ];
        assert_eq!(activity_now(&events), (Some(RunActivity::Checks), Some(30)));
    }

    #[test]
    fn a_run_whose_only_steps_are_side_effects_has_no_activity() {
        let events: Vec<RunEvent> = side_effects()
            .iter()
            .enumerate()
            .map(|(n, aside)| step(n as u64, aside))
            .collect();
        assert_eq!(activity_now(&events), (None, None));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod arbiter_ruling {
    use foundry_proto::factory::{RunActivity, RunEvent, RunId, RunRuling, RunRulingFinding};

    use super::{activity_of, ruling_now};
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::{Ruled, Ruling, Step};

    const HEAD: &str = "cb6b77800000000000000000000000000000000a";

    fn step(ms: u64, step: &Step) -> RunEvent {
        let (name, data) = Event::StepChanged {
            step: step.to_string(),
        }
        .parts();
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

    fn requested(k: u32, ids: &[&str]) -> Step {
        Step::RulingRequested {
            k,
            head: HEAD.into(),
            machine: "forge".into(),
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    fn saved(k: u32, comment: Option<&str>) -> Step {
        Step::RulingSaved {
            k,
            comment: comment.map(str::to_owned),
            rulings: vec![
                Ruling {
                    id: "f1".into(),
                    ruling: Ruled::Wrong,
                    reason: "the code does it".into(),
                },
                Ruling {
                    id: "f2".into(),
                    ruling: Ruled::Stands,
                    reason: "no test".into(),
                },
            ],
        }
    }

    fn base(k: u32, ids: &[&str]) -> RunRuling {
        RunRuling {
            k,
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            machine: "forge".into(),
            workspace: format!("fac/7-1-a{k}"),
            login: None,
            findings: Vec::new(),
            comment: None,
            could_not_rule: false,
        }
    }

    mod an_unsure_question {
        use foundry_proto::factory::{RunAnswer, RunChoice, RunDecision, RunQuestion};

        use super::super::decision_now;
        use super::*;

        const ASKED: &str = r#"{"k":1,"head":"cb6b77800000000000000000000000000000000a","pr":12,"url":"https://github.com/o/foundry/pull/12","questions":[{"id":"f2","text":"Keep it?","choices":[{"kind":"settle","text":"Keep it."},{"kind":"fix","text":"Drop it."}]}],"decided":[{"id":"f1","stands":true,"reason":"no test"},{"id":"f3","stands":false,"reason":"the code does it"}]}"#;

        fn decision(answer: Option<RunAnswer>) -> RunDecision {
            let choice = |kind: &str, text: &str| RunChoice {
                kind: kind.into(),
                text: text.into(),
            };
            let finding = |id: &str, ruling: &str, reason: &str| RunRulingFinding {
                id: id.into(),
                ruling: ruling.into(),
                reason: reason.into(),
            };
            RunDecision {
                pr_url: "https://github.com/o/foundry/pull/12".into(),
                questions: vec![RunQuestion {
                    id: "f2".into(),
                    question: "Keep it?".into(),
                    choices: vec![choice("settle", "Keep it."), choice("fix", "Drop it.")],
                    answer,
                }],
                decided: vec![
                    finding("f1", "stands", "no test"),
                    finding("f3", "wrong", "the code does it"),
                ],
            }
        }

        #[test]
        fn is_shown_on_the_run_that_stopped_with_its_choices_and_the_rulings_already_decided() {
            let events = [
                step(10, &requested(1, &["f1", "f2", "f3"])),
                step(20, &saved(1, None)),
                step(
                    30,
                    &Step::DirectorAsked {
                        asked: ASKED.into(),
                    },
                ),
            ];
            assert_eq!(decision_now(&events), Some(decision(None)));
        }

        #[test]
        fn is_shown_with_its_answer_on_the_run_the_answer_started() {
            let answered = format!(
                r#"{{"run":"o__foundry__7__1","asked":{ASKED},"answers":[{{"id":"f2","kind":"fix","text":"Drop it all.","by":"tom"}}]}}"#
            );
            assert_eq!(
                decision_now(&[step(10, &Step::DirectorAnswered { answered })]),
                Some(decision(Some(RunAnswer {
                    kind: "fix".into(),
                    text: "Drop it all.".into(),
                    by: "tom".into(),
                })))
            );
        }

        #[test]
        fn is_absent_from_a_run_that_was_never_asked_one_and_from_one_it_cannot_read() {
            assert_eq!(decision_now(&[step(10, &saved(1, None))]), None);
            let torn = Step::DirectorAsked { asked: "{".into() };
            assert_eq!(decision_now(&[step(10, &torn)]), None);
        }
    }

    fn findings() -> Vec<RunRulingFinding> {
        vec![
            RunRulingFinding {
                id: "f1".into(),
                ruling: "wrong".into(),
                reason: "the code does it".into(),
            },
            RunRulingFinding {
                id: "f2".into(),
                ruling: "stands".into(),
                reason: "no test".into(),
            },
        ]
    }

    #[test]
    fn each_ruling_step_that_shows_gives_ruling_and_the_two_that_do_not_give_none() {
        for step in [
            requested(1, &["f1"]),
            Step::RulingLogin {
                k: 1,
                login: "arb".into(),
            },
            Step::RulingBase {
                k: 1,
                base: "a".repeat(40),
            },
            Step::RulingStarted { k: 1 },
            Step::RulingRefused { k: 1 },
            Step::RulingEnded { k: 1 },
            Step::RulingUnseen { k: 1 },
        ] {
            assert_eq!(activity_of(&step), Some(RunActivity::Ruling), "{step:?}");
        }
        assert_eq!(activity_of(&saved(1, None)), None);
        assert_eq!(
            activity_of(&Step::RulingGateRequested {
                attempt: 1,
                k: 1,
                head: HEAD.into(),
                target: "fleet".into(),
                from: 1,
            }),
            None
        );
    }

    mod secret_wait {
        use super::*;
        use crate::factory::runs::activity::activity_now;

        #[test]
        fn a_ruling_waiting_for_the_directors_secret_gives_its_own_activity() {
            assert_eq!(
                activity_of(&Step::RulingSecretWaiting { k: 1 }),
                Some(RunActivity::WaitingForDirectorToken)
            );
        }

        #[test]
        fn a_token_found_after_a_wait_reads_as_ruling_not_as_the_wait() {
            assert_eq!(
                activity_of(&Step::RulingSecretHeld { k: 1 }),
                Some(RunActivity::Ruling)
            );
            let events = [
                step(10, &Step::RulingSecretWaiting { k: 1 }),
                step(20, &Step::RulingSecretHeld { k: 1 }),
            ];
            assert_eq!(activity_now(&events), (Some(RunActivity::Ruling), Some(20)));
        }
    }

    mod the_council_votes {
        use super::*;
        use crate::factory::runs::activity::activity_now;

        fn ruled(ruling: Ruled) -> [RunEvent; 2] {
            [
                step(
                    10,
                    &Step::RulingRequested {
                        k: 1,
                        head: HEAD.into(),
                        machine: uuid::Uuid::from_u128(1).to_string(),
                        ids: vec!["F1".into()],
                    },
                ),
                step(
                    20,
                    &Step::RulingSaved {
                        k: 1,
                        comment: None,
                        rulings: vec![Ruling {
                            id: "F1".into(),
                            ruling,
                            reason: "the spec says nothing".into(),
                        }],
                    },
                ),
            ]
        }

        #[test]
        fn an_unsure_ruling_reads_as_the_council_voting_from_when_it_was_saved() {
            assert_eq!(
                activity_now(&ruled(Ruled::Unsure)),
                (Some(RunActivity::CouncilVoting), Some(20))
            );
        }

        #[test]
        fn a_sure_ruling_does_not() {
            assert_eq!(activity_now(&ruled(Ruled::Stands)), (None, None));
        }
    }

    mod director_token_missing {
        use super::*;
        use crate::factory::runs::activity::activity_now;

        #[test]
        fn the_comment_on_a_long_wait_keeps_the_wait_and_its_start() {
            let events = [
                step(10, &Step::RulingSecretWaiting { k: 1 }),
                step(1_800_010, &Step::RulingSecretCommenting { above: 4012 }),
                step(1_800_020, &Step::RulingSecretPosted { k: 1 }),
            ];
            assert_eq!(
                activity_now(&events),
                (Some(RunActivity::WaitingForDirectorToken), Some(10))
            );
        }
    }

    mod a_found_ruling {
        use super::*;

        fn found(k: u32, ids: &[&str]) -> Step {
            Step::RulingRequested {
                k,
                head: HEAD.into(),
                machine: crate::factory::runs::ruling::FOUND.into(),
                ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            }
        }

        fn saved_one(k: u32, id: &str, ruling: Ruled, comment: Option<&str>) -> Step {
            Step::RulingSaved {
                k,
                comment: comment.map(str::to_owned),
                rulings: vec![Ruling {
                    id: id.into(),
                    ruling,
                    reason: format!("{id} reason"),
                }],
            }
        }

        fn finding(id: &str, ruling: &str) -> RunRulingFinding {
            RunRulingFinding {
                id: id.into(),
                ruling: ruling.into(),
                reason: format!("{id} reason"),
            }
        }

        const EARLIER: &str = "https://github.com/o/foundry/pull/9#issuecomment-1";
        const FRESH: &str = "https://github.com/o/foundry/pull/9#issuecomment-2";

        #[test]
        fn a_ruling_found_whole_names_no_session_or_machine() {
            let events = [
                step(10, &found(1, &["f1"])),
                step(20, &saved_one(1, "f1", Ruled::Wrong, Some(EARLIER))),
            ];
            let want = RunRuling {
                machine: String::new(),
                workspace: String::new(),
                findings: vec![finding("f1", "wrong")],
                comment: Some(EARLIER.into()),
                ..base(1, &["f1"])
            };
            assert_eq!(ruling_now(&events), Some(want));
        }

        #[test]
        fn a_fresh_half_in_progress_names_the_found_ids_with_its_own() {
            let events = [
                step(10, &found(1, &["f1"])),
                step(20, &saved_one(1, "f1", Ruled::Stands, Some(EARLIER))),
                step(30, &requested(2, &["f2"])),
            ];
            assert_eq!(ruling_now(&events), Some(base(2, &["f1", "f2"])));
        }

        #[test]
        fn a_saved_fresh_half_gives_the_found_findings_before_its_own_and_its_comment() {
            let events = [
                step(10, &found(1, &["f1"])),
                step(20, &saved_one(1, "f1", Ruled::Stands, Some(EARLIER))),
                step(30, &requested(2, &["f2"])),
                step(40, &saved_one(2, "f2", Ruled::Wrong, Some(FRESH))),
            ];
            let want = RunRuling {
                findings: vec![finding("f1", "stands"), finding("f2", "wrong")],
                comment: Some(FRESH.into()),
                ..base(2, &["f1", "f2"])
            };
            assert_eq!(ruling_now(&events), Some(want));
        }

        #[test]
        fn a_found_ruling_on_another_head_is_not_joined() {
            let events = [
                step(
                    10,
                    &Step::RulingRequested {
                        k: 1,
                        head: "0".repeat(40),
                        machine: crate::factory::runs::ruling::FOUND.into(),
                        ids: vec!["f1".into()],
                    },
                ),
                step(20, &saved_one(1, "f1", Ruled::Stands, None)),
                step(30, &requested(2, &["f2"])),
            ];
            assert_eq!(ruling_now(&events), Some(base(2, &["f2"])));
        }
    }

    #[test]
    fn a_requested_ruling_gives_its_number_ids_machine_and_workspace() {
        let events = [step(10, &requested(1, &["f1", "f2"]))];
        assert_eq!(ruling_now(&events), Some(base(1, &["f1", "f2"])));
    }

    #[test]
    fn a_ruling_with_its_login_gives_the_login() {
        let events = [
            step(10, &requested(1, &["f1"])),
            step(
                20,
                &Step::RulingLogin {
                    k: 1,
                    login: "arb".into(),
                },
            ),
        ];
        let want = RunRuling {
            login: Some("arb".into()),
            ..base(1, &["f1"])
        };
        assert_eq!(ruling_now(&events), Some(want));
    }

    #[test]
    fn a_saved_ruling_with_a_comment_gives_its_findings_and_comment() {
        let url = "https://github.com/o/foundry/pull/9#issuecomment-1";
        let events = [
            step(10, &requested(1, &["f1", "f2"])),
            step(20, &saved(1, Some(url))),
        ];
        let want = RunRuling {
            findings: findings(),
            comment: Some(url.into()),
            ..base(1, &["f1", "f2"])
        };
        assert_eq!(ruling_now(&events), Some(want));
    }

    #[test]
    fn a_saved_ruling_with_no_comment_gives_findings_and_no_comment() {
        let events = [
            step(10, &requested(1, &["f1", "f2"])),
            step(20, &saved(1, None)),
        ];
        let want = RunRuling {
            findings: findings(),
            ..base(1, &["f1", "f2"])
        };
        assert_eq!(ruling_now(&events), Some(want));
    }

    #[test]
    fn the_newer_of_two_rulings_wins_by_order_not_by_time() {
        let events = [
            step(90, &requested(1, &["f1", "f2"])),
            step(95, &saved(1, Some("https://example.test/c"))),
            step(
                5,
                &Step::RulingLogin {
                    k: 1,
                    login: "old".into(),
                },
            ),
            step(6, &requested(2, &["f3"])),
        ];
        assert_eq!(ruling_now(&events), Some(base(2, &["f3"])));
    }

    #[test]
    fn a_run_with_no_ruling_requested_has_none() {
        let events = [
            step(10, &Step::RulingStarted { k: 1 }),
            step(20, &saved(1, None)),
        ];
        assert_eq!(ruling_now(&events), None);
        assert_eq!(ruling_now(&[]), None);
    }

    fn stuck() -> Step {
        Step::StuckStop {
            decision: "{}".into(),
        }
    }

    #[test]
    fn a_saved_comment_that_is_not_a_github_page_is_dropped() {
        let events = [
            step(10, &requested(1, &["f1", "f2"])),
            step(20, &saved(1, Some("https://evil.example/login"))),
        ];
        let want = RunRuling {
            findings: findings(),
            ..base(1, &["f1", "f2"])
        };
        assert_eq!(ruling_now(&events), Some(want));
    }

    #[test]
    fn a_ruling_a_stuck_step_follows_with_nothing_saved_could_not_rule() {
        let events = [
            step(10, &requested(1, &["f1"])),
            step(20, &Step::RulingStarted { k: 1 }),
            step(30, &stuck()),
        ];
        let want = RunRuling {
            could_not_rule: true,
            ..base(1, &["f1"])
        };
        assert_eq!(ruling_now(&events), Some(want));
    }

    #[test]
    fn a_stuck_step_before_a_newer_request_leaves_that_ruling_in_progress() {
        let events = [
            step(10, &requested(1, &["f1"])),
            step(20, &stuck()),
            step(30, &requested(2, &["f1"])),
        ];
        assert_eq!(ruling_now(&events), Some(base(2, &["f1"])));
    }

    #[test]
    fn a_saved_ruling_a_stuck_step_follows_keeps_its_findings_and_could_rule() {
        let events = [
            step(10, &requested(1, &["f1", "f2"])),
            step(20, &saved(1, None)),
            step(30, &stuck()),
        ];
        let want = RunRuling {
            findings: findings(),
            ..base(1, &["f1", "f2"])
        };
        assert_eq!(ruling_now(&events), Some(want));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod parallel_review_activity {
    use foundry_proto::factory::{RunActivity, RunEvent, RunId};

    use super::activity_now;
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::Step;

    const HEAD: &str = "cb6b77800000000000000000000000000000000a";
    const MACHINE: &str = "00000000-0000-0000-0000-000000000002";
    const WORKSPACE: &str = "00000000-0000-0000-0000-000000000b02";

    fn step(ms: u64, step: &Step) -> RunEvent {
        let (name, data) = Event::StepChanged {
            step: step.to_string(),
        }
        .parts();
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

    fn ci_wait(ms: u64) -> RunEvent {
        step(
            ms,
            &Step::CiWaiting {
                attempt: 1,
                head: HEAD.into(),
                generation: 1,
                ms,
                base: "main".into(),
            },
        )
    }

    fn review_req(ms: u64, k: u32) -> RunEvent {
        step(
            ms,
            &Step::ReviewSessionRequested {
                attempt: 1,
                k,
                head: HEAD.into(),
                target: MACHINE.into(),
                workspace: WORKSPACE.into(),
            },
        )
    }

    #[test]
    fn review_passed_with_ci_pending_reports_checks_until_gate_passed() {
        let mut events = vec![
            ci_wait(10),
            review_req(20, 2),
            step(30, &Step::ReviewSessionStarted { k: 2 }),
            step(40, &Step::GateEnded { k: 2, code: 0 }),
            step(50, &Step::GateArchived { k: 2 }),
            step(60, &Step::ReviewPassed { k: 2 }),
        ];
        assert_eq!(activity_now(&events), (Some(RunActivity::Checks), Some(60)));
        events.push(step(70, &Step::ChecksSpent { ms: 60 }));
        events.push(step(
            80,
            &Step::GatePassed {
                sha: HEAD.into(),
                n: 2,
            },
        ));
        assert_eq!(
            activity_now(&events),
            (Some(RunActivity::Finishing), Some(80))
        );
    }

    #[test]
    fn gate_passed_with_live_review_reports_reviewing_until_review_finishes() {
        let mut events = vec![
            ci_wait(10),
            review_req(20, 2),
            step(30, &Step::ReviewSessionStarted { k: 2 }),
            step(
                35,
                &Step::ChecksWaiting {
                    generation: 2,
                    ms: 35,
                },
            ),
            step(40, &Step::ChecksSpent { ms: 30 }),
            step(
                50,
                &Step::GatePassed {
                    sha: HEAD.into(),
                    n: 2,
                },
            ),
        ];
        assert_eq!(
            activity_now(&events),
            (Some(RunActivity::Reviewing), Some(20))
        );
        assert_eq!(
            activity_now(&events[..4]),
            (Some(RunActivity::Reviewing), Some(20))
        );
        events.push(step(60, &Step::GateEnded { k: 2, code: 0 }));
        events.push(step(70, &Step::ReviewPassed { k: 2 }));
        assert_eq!(
            activity_now(&events),
            (Some(RunActivity::Finishing), Some(60))
        );
    }

    fn council_req(ms: u64, k: u32) -> RunEvent {
        step(
            ms,
            &Step::CouncilRequested {
                attempt: 2,
                k,
                head: HEAD.into(),
                target: "machine".into(),
                workspace: "workspace".into(),
                review: 1,
            },
        )
    }

    fn gate_passed(ms: u64) -> RunEvent {
        step(
            ms,
            &Step::GatePassed {
                sha: HEAD.into(),
                n: 2,
            },
        )
    }

    #[test]
    fn gate_passed_with_a_live_council_reports_reviewing_until_it_is_posted() {
        let mut events = vec![
            ci_wait(10),
            council_req(20, 2),
            step(30, &Step::CouncilStarted { k: 2 }),
            gate_passed(40),
        ];
        assert_eq!(
            activity_now(&events),
            (Some(RunActivity::Reviewing), Some(20))
        );
        events.push(step(50, &Step::CouncilPosted { k: 2, comment: 9 }));
        assert_eq!(
            activity_now(&events),
            (Some(RunActivity::Reviewing), Some(20))
        );
        events.push(gate_passed(60));
        assert_eq!(
            activity_now(&events),
            (Some(RunActivity::Finishing), Some(60))
        );
    }

    #[test]
    fn a_council_posted_while_the_checks_run_reports_checks() {
        let events = [
            ci_wait(10),
            council_req(20, 2),
            step(30, &Step::CouncilStarted { k: 2 }),
            step(40, &Step::CouncilPosted { k: 2, comment: 9 }),
        ];
        assert_eq!(activity_now(&events), (Some(RunActivity::Checks), Some(40)));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod first_build_activity {
    use foundry_proto::factory::{RunActivity, RunEvent, RunId};

    use super::activity_now;
    use crate::factory::ledger::events::{Event, names};
    use crate::factory::lifecycle::State;

    const SESSION: &str = "5b0f8a52-7c4e-4a8e-9d55-0b5e8f1f6a10";
    const HEAD: &str = "cb6b77800000000000000000000000000000000a";
    const MACHINE: &str = "00000000-0000-0000-0000-000000000002";

    #[derive(Default)]
    struct Ledger(Vec<RunEvent>);

    impl Ledger {
        fn event(mut self, ms: u64, name: &str, data: serde_json::Value) -> Self {
            self.0.push(RunEvent {
                run: RunId::new("o/foundry", 7, 1).unwrap(),
                generation: 1,
                ts: String::new(),
                ms,
                event: name.into(),
                data,
                cause: None,
            });
            self
        }

        fn step(self, ms: u64, text: &str) -> Self {
            let (name, data) = Event::StepChanged { step: text.into() }.parts();
            self.event(ms, name, data)
        }

        fn launched(self, ms: u64) -> Self {
            self.event(
                ms,
                names::SESSION_LAUNCHED,
                serde_json::json!({ "thread_id": SESSION }),
            )
        }

        fn interrupted(self, ms: u64) -> Self {
            self.event(
                ms,
                names::SESSION_INTERRUPTED,
                serde_json::json!({ "resumes": 1, "relaunch": false, "branch": null }),
            )
        }

        fn moved(self, ms: u64, from: State, to: State) -> Self {
            let (name, data) = Event::StateChanged { from, to }.parts();
            self.event(ms, name, data)
        }

        fn now(&self) -> (Option<RunActivity>, Option<u64>) {
            activity_now(&self.0)
        }

        fn at(&self, ms: u64) -> (Option<RunActivity>, Option<u64>) {
            let upto: Vec<RunEvent> = self.0.iter().filter(|e| e.ms <= ms).cloned().collect();
            activity_now(&upto)
        }
    }

    fn sent() -> Ledger {
        Ledger::default()
            .step(1, "approved 2026-12-11T18:00:00Z")
            .step(2, "workspace-requested fac/7-1")
            .step(3, "launch-sending")
            .launched(4)
    }

    fn first_build() -> Ledger {
        sent().moved(5, State::Triage, State::Building)
    }

    fn in_pr_open() -> Ledger {
        first_build()
            .step(6, "turn-read 1")
            .step(7, &format!("gate-passed {HEAD} 1"))
            .moved(8, State::Building, State::PrOpen)
    }

    const SETTING_UP: (Option<RunActivity>, Option<u64>) = (Some(RunActivity::SettingUp), Some(1));

    #[test]
    fn a_first_build_is_building_since_its_state_moved() {
        assert_eq!(
            Ledger::default()
                .step(1, "launch-sending")
                .launched(2)
                .moved(3, State::Triage, State::Building)
                .now(),
            (Some(RunActivity::Building), Some(3))
        );
        assert_eq!(
            first_build().now(),
            (Some(RunActivity::Building), Some(5)),
            "not since the claim"
        );
    }

    #[test]
    fn a_first_build_is_set_up_since_its_first_step_until_its_state_moves() {
        for ms in 1..=4 {
            assert_eq!(first_build().at(ms), SETTING_UP, "at {ms}");
        }
    }

    #[test]
    fn a_first_build_whose_turn_is_read_is_still_building_since_its_state_moved() {
        assert_eq!(
            first_build().step(6, "turn-read 1").now(),
            (Some(RunActivity::Building), Some(5))
        );
    }

    #[test]
    fn a_step_after_the_state_moved_says_what_it_always_said() {
        let rows = [
            (
                format!("gate-requested 1 1 {HEAD} {HEAD} {MACHINE}"),
                RunActivity::GateRunning,
            ),
            (
                format!("ci-waiting 1 {HEAD} 6 3827778 main"),
                RunActivity::Checks,
            ),
            ("resume-requested 1".to_owned(), RunActivity::SettingUp),
        ];
        for (text, activity) in rows {
            assert_eq!(
                first_build().step(6, &text).now(),
                (Some(activity), Some(6)),
                "{text}"
            );
        }
    }

    #[test]
    fn a_step_that_says_nothing_after_the_state_moved_still_says_nothing() {
        assert_eq!(
            first_build().step(6, "feedback-read 6 3827778").now(),
            (None, None)
        );
    }

    #[test]
    fn a_state_that_moves_with_no_session_started_is_not_building() {
        assert_eq!(
            Ledger::default()
                .step(1, "launch-sending")
                .moved(2, State::Triage, State::Building)
                .now(),
            SETTING_UP
        );
    }

    #[test]
    fn a_feedback_round_is_not_building_before_its_session_is_sent() {
        let ledger = in_pr_open()
            .moved(9, State::PrOpen, State::Building)
            .step(10, "feedback-archiving 1 none")
            .step(11, "feedback-archive-asked 1")
            .step(12, "feedback-requested 1")
            .step(13, &format!("feedback-workspace 1 {MACHINE}"))
            .step(14, "feedback-sending 1")
            .launched(15);
        for ms in 9..=14 {
            assert_ne!(ledger.at(ms).0, Some(RunActivity::Building), "at {ms}");
        }
        assert_eq!(ledger.at(14).0, Some(RunActivity::SettingUp));
    }

    #[test]
    fn a_feedback_round_is_set_up_after_its_session_starts_until_its_next_step() {
        let ledger = in_pr_open()
            .moved(9, State::PrOpen, State::Building)
            .step(10, "feedback-requested 1")
            .step(11, "feedback-sending 1")
            .launched(12)
            .step(13, "turn-read 1");
        assert_eq!(ledger.at(12), (Some(RunActivity::SettingUp), Some(10)));
        assert_eq!(ledger.now(), (Some(RunActivity::Building), Some(13)));
    }

    #[test]
    fn a_resume_is_set_up_after_its_session_starts_until_its_next_step() {
        let ledger = first_build()
            .interrupted(6)
            .step(7, "resume-requested 1")
            .step(8, "resume-sending 1")
            .launched(9)
            .step(10, "turn-read 1");
        assert_eq!(ledger.at(9), (Some(RunActivity::SettingUp), Some(6)));
        assert_eq!(ledger.now(), (Some(RunActivity::Building), Some(10)));
    }

    #[test]
    fn a_launch_message_sent_again_after_the_move_is_set_up_again() {
        assert_eq!(
            first_build().step(6, "launch-resent 1").now(),
            (Some(RunActivity::SettingUp), Some(6))
        );
    }

    #[test]
    fn a_feedback_round_that_chose_its_machine_first_is_set_up_as_its_state_moves() {
        let ledger = in_pr_open()
            .step(9, &format!("feedback-machine 1 {MACHINE}"))
            .moved(10, State::PrOpen, State::Building);
        assert_eq!(ledger.now(), (Some(RunActivity::SettingUp), Some(9)));
    }

    #[test]
    fn a_second_feedback_round_is_not_building_on_the_launch_of_the_first() {
        let ledger = in_pr_open()
            .moved(9, State::PrOpen, State::Building)
            .step(10, "feedback-sending 1")
            .launched(11)
            .moved(12, State::Building, State::PrOpen)
            .moved(13, State::PrOpen, State::Building);
        assert_ne!(ledger.now().0, Some(RunActivity::Building));
    }

    #[test]
    fn a_resume_whose_decision_moved_the_state_is_not_building_before_its_session_is_sent() {
        let ledger = first_build()
            .interrupted(6)
            .step(7, "resume-archiving 1 none")
            .step(8, "resume-archive-asked 1")
            .step(9, "resume-requested 1")
            .step(10, &format!("resume-workspace 1 {MACHINE}"))
            .step(11, "resume-sending 1")
            .launched(12);
        for ms in 6..=11 {
            assert_eq!(
                ledger.at(ms),
                (Some(RunActivity::SettingUp), Some(6)),
                "at {ms}"
            );
        }
    }

    #[test]
    fn an_owed_resume_that_moves_the_state_itself_is_not_building() {
        let ledger = sent()
            .interrupted(5)
            .moved(6, State::Triage, State::Building)
            .step(7, "resume-archiving 1 none")
            .step(8, "resume-sending 1");
        for ms in 5..=8 {
            assert_eq!(ledger.at(ms), SETTING_UP, "at {ms}");
        }
    }

    #[test]
    fn an_interruption_after_a_later_step_changes_nothing() {
        assert_eq!(
            first_build().step(6, "turn-read 1").interrupted(7).now(),
            (Some(RunActivity::Building), Some(5))
        );
    }

    #[test]
    fn a_stuck_run_a_person_resumed_is_building_once_its_session_is_back() {
        let ledger = Ledger::default()
            .step(1, "approved 2026-12-11T18:00:00Z")
            .launched(2)
            .event(3, names::COMMENT_FLOOR, serde_json::json!({ "id": 9 }))
            .moved(4, State::Stuck, State::Building);
        assert_eq!(ledger.at(3), SETTING_UP);
        assert_eq!(ledger.now(), (Some(RunActivity::Building), Some(4)));
    }

    #[test]
    fn an_interruption_after_the_run_left_building_does_not_set_it_up() {
        let ledger = first_build()
            .moved(6, State::Building, State::Stuck)
            .interrupted(7);
        assert_eq!(ledger.now(), (Some(RunActivity::Building), Some(5)));
    }

    #[test]
    fn a_step_between_the_launch_and_the_move_does_not_hide_the_build() {
        let ledger = sent()
            .step(5, "launch-resent 1")
            .moved(6, State::Triage, State::Building);
        assert_eq!(ledger.at(5), SETTING_UP);
        assert_eq!(ledger.now(), (Some(RunActivity::Building), Some(6)));
    }
}
