#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    macro_rules! table {
        ($($($segment:ident)::+ => $example:literal,)*) => {
            vec![$((
                [$(stringify!($segment)),+].join("::"),
                super::$($segment)::+,
                $example,
            )),*]
        };
    }

    const SHARED: [(&str, &str, &str); 1] = [(
        "LAUNCH_SENDING",
        "LAUNCH_SENDING_RESUMED",
        "launch-sending is only ever read by equality: step == LAUNCH_SENDING in runs/progress.rs and ledger/list.rs",
    )];

    fn table() -> Vec<(String, &'static str, &'static str)> {
        table! {
            LAUNCH_SENDING => "launch-sending",
            LAUNCH_SENDING_RESUMED => "launch-sending resumed-from fac/853-1",
            LAUNCH_PULL_REQUEST => "launch-pull-request fac/853-1 https://github.com/o/r/pull/9",
            LAUNCH_BASE => "launch-base release",
            LAUNCH_MODEL => "launch-model claude-sonnet-5-5",
            WORKSPACE_REQUESTED => "workspace-requested o-r-853-1",
            WORKSPACE_CREATED => "workspace-created 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            LAUNCH_RESUMING => "launch-resuming fac/853-1",
            LAUNCH_RESENDING => "launch-resending 0",
            APPROVED => "approved 2026-12-02T08:52:27Z",
            APPROVAL_WITHDRAWN => "approval-withdrawn",
            STUCK_COMMENTING => "stuck-commenting",
            STUCK_STOP => r#"stuck-stop {"code":"session-stuck","stop":{"reason":"said so"}}"#,
            STUCK_DETAIL => "stuck-detail refused: a b",
            SEND_INTENT => "send-intent forward-comment c1 2",
            SEND_REFUSED => "send-refused forward-comment c1",
            SEND_TYPED => "send-typed forward-comment c1",
            GATE_RESULTS_COMMENTING => "gate-results-commenting",
            QUESTIONS_COMMENTING => "questions-commenting",
            LAUNCH_ENDING_SESSIONS => "launch-ending-sessions",
            APPROVAL_RECHECKED => "approval-rechecked",
            RESULT_LINE_REMINDING => "result-line-reminding 2",
            TURN_READ => "turn-read 3",
            RESULT_LINE_REMINDED => "result-line-reminded",
            INTERRUPTION_SENT => "interruption-sent 1",
            RATE_LIMITED_SENT => "rate-limited-sent 2",
            AGENT_DIED_RESUMED => "agent-died-resumed 2",
            FORWARD_WAIT => "forward-wait 2",
            FORWARD_WAIT_CANCELLED => "forward-wait-cancelled 2",
            COMMENT_REFUSED => "comment-refused 7340045757",
            BODY_EDIT_REFUSED => "body-edit-refused 2026-12-02T09:10:00Z",
            BODY_EDIT_DROPPED => "body-edit-dropped 2026-12-02T09:10:00Z",
            BODY_EDIT_FORWARDED => "body-edit-forwarded 2026-12-02T09:10:00Z",
            COMMENT_DROPPED => "comment-dropped 7340045757",
            GATE_REQUESTED => "gate-requested 1 2 9f2c4e1a7b3d5c6e8f0a1b2c3d4e5f6a7b8c9d0e 0e9d8c7b6a5f4e3d2c1b0a9f8e7d6c5b4a3f2e1d 6321ff09-b303-4af7-8813-1bad1aa02f83",
            GATE_SENDING => "gate-sending 1 2",
            GATE_PASSED => "gate-passed 9f2c4e1a7b3d5c6e8f0a1b2c3d4e5f6a7b8c9d0e 5",
            CI_WAITING => "ci-waiting 1 9f2c4e1a7b3d5c6e8f0a1b2c3d4e5f6a7b8c9d0e 1 0 main",
            GATE_RESULTS_POSTED => "gate-results-posted",
            GATE_CREATED => "gate-created 2 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            GATE_ENDED => "gate-ended 2 0",
            GATE_FAILING => "gate-failing 1 command",
            GATE_ARCHIVE_WAITING => "gate-archive-waiting 2 1 60000",
            GATE_ARCHIVE_FAILED => "gate-archive-failed 2",
            GATE_LEFT => "gate-left 2 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f its machine is gone",
            GATE_UNSEEN => "gate-unseen 2",
            CHECKS_WAITING => "checks-waiting 1 60000",
            GATE_ARCHIVING => "gate-archiving 2",
            GATE_ARCHIVED => "gate-archived 2",
            GATE_COULD_NOT_RUN => "gate-could-not-run 1 2 1 3 the gate workspace's setup failed",
            GATE_WAITING => "gate-waiting 1",
            GATE_HEAD_MOVED => "gate-head-moved 1 9f2c4e1a7b3d5c6e8f0a1b2c3d4e5f6a7b8c9d0e",
            GATE_READY_MARKED => "gate-ready-marked 1",
            BUILD_SESSION_ENDED => "build-session-ended",
            BUILD_SESSION_WAITING => "build-session-waiting 1 60000",
            BUILD_SESSION_LEFT => "build-session-left its machine is gone",
            BUILD_ARCHIVING => "build-archiving",
            BUILD_ARCHIVED => "build-archived",
            BUILD_ARCHIVE_FAILED => "build-archive-failed",
            BUILD_ARCHIVE_WAITING => "build-archive-waiting 1 60000",
            BUILD_LEFT => "build-left its machine is gone",
            LAUNCH_TAKEN => "launch-taken 1",
            LAUNCH_RESENT => "launch-resent 0",
            resume::ARCHIVING => "resume-archiving 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            resume::ARCHIVE_ASKED => "resume-archive-asked 1",
            resume::MACHINE => "resume-machine 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
            resume::REQUESTED => "resume-requested 1 o-r-853-1-resume-1",
            resume::WORKSPACE => "resume-workspace 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            resume::ENDING_SESSIONS => "resume-ending-sessions 1",
            resume::SENDING => "resume-sending 1",
            resume::RESENDING => "resume-resending 1 0",
            resume::MACHINE_GIVEN_UP => "resume-machine-given-up 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
            resume::CLAIM_MOVED => "claim-moved 6321ff09-b303-4af7-8813-1bad1aa02f83",
            resume::CLAIM_GIVEN_UP => "claim-moved-given-up 6321ff09-b303-4af7-8813-1bad1aa02f83",
            resume::TURN_FAILING => "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1 60000",
            resume::TURN_ANSWERED => "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3",
            resume::TURN_WAITING => "resume-turn-waiting 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1 1 60000",
            resume::TURN_SHOWN => "resume-turn-shown 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1",
            feedback::READ => "feedback-read 1 60000 clean",
            feedback::MACHINE => "feedback-machine 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
            feedback::MACHINE_GIVEN_UP => "feedback-machine-given-up 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
            feedback::ARCHIVING => "feedback-archiving 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            feedback::ARCHIVE_ASKED => "feedback-archive-asked 1",
            feedback::REQUESTED => "feedback-requested 1 o-r-853-1-feedback-1",
            feedback::WORKSPACE => "feedback-workspace 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            feedback::ENDING_SESSIONS => "feedback-ending-sessions 1",
            feedback::SENDING => "feedback-sending 1",
            feedback::RESENDING => "feedback-resending 1 0",
            reconcile::SESSION_ENDED => "reconcile-session-ended",
            reconcile::ARCHIVING => "reconcile-archiving 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            reconcile::ARCHIVED => "reconcile-archived 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
            reconcile::LEFT => "reconcile-left 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f its machine is gone",
        }
    }

    fn reads(constant: &str, step: &str) -> bool {
        let name = constant.strip_suffix(' ').unwrap_or(constant);
        step == name
            || step
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with(' '))
    }

    #[test]
    fn each_example_is_read_by_its_own_step_and_by_no_other() {
        let table = table();
        let mut extra = Vec::new();
        for (name, constant, example) in &table {
            assert!(reads(constant, example), "{name} does not read {example:?}");
            assert!(
                !constant.ends_with(' ') || example.len() > constant.len(),
                "{name}'s example {example:?} has no fields"
            );
            for (other, other_constant, _) in &table {
                if other != name && reads(other_constant, example) {
                    extra.push((other.clone(), name.clone()));
                }
            }
        }
        let shared: Vec<(String, String)> = SHARED
            .iter()
            .map(|(reader, of, _)| ((*reader).to_owned(), (*of).to_owned()))
            .collect();
        assert_eq!(extra, shared, "the only reads allowed: {SHARED:?}");
    }

    #[test]
    fn every_step_declared_here_is_in_the_table() {
        let source = include_str!("steps.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or(source);
        let mut module = None;
        let mut declared = BTreeSet::new();
        for line in code.lines() {
            let trimmed = line.trim();
            if let Some(name) = trimmed
                .strip_prefix("pub mod ")
                .and_then(|rest| rest.strip_suffix(" {"))
            {
                module = Some(name);
            } else if line == "}" {
                module = None;
            } else if let Some(rest) = trimmed.strip_prefix("pub const ") {
                let name = rest.split(':').next().unwrap_or(rest);
                declared.insert(match module {
                    Some(module) => format!("{module}::{name}"),
                    None => name.to_owned(),
                });
            }
        }
        let listed: Vec<String> = table().into_iter().map(|(name, _, _)| name).collect();
        let unique: BTreeSet<String> = listed.iter().cloned().collect();
        assert_eq!(unique.len(), listed.len(), "a step is listed twice");
        assert_eq!(declared, unique);
    }
}
