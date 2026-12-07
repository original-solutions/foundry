use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::ids::{MachineId, WorkspaceId};
use serde_json::Value;

use super::progress::{Seen, UNREACHABLE_FOR, step_text};
use super::{RunContext, RunError, StuckEnd};
use crate::factory::ledger::events::Cause;
use crate::factory::ledger::steps::{RoundKind, STUCK_DETAIL, STUCK_STOP, Step};
use crate::factory::worker::{Target, WorkerError};

pub(super) fn unreachable_long(ctx: &RunContext<'_>, machine: MachineId) -> bool {
    ctx.view.unreachable_for(Target::Machine(machine)) >= UNREACHABLE_FOR
}

pub(super) fn decision_detail(events: &[RunEvent], code: &str) -> Option<String> {
    let stop = events
        .iter()
        .rposition(|event| step_text(event).is_some_and(|step| step.starts_with(STUCK_STOP)))?;
    let before = events.get(stop.checked_sub(1)?)?;
    let same_cause = before
        .cause
        .as_ref()
        .and_then(|cause| cause.get("reason"))
        .and_then(Value::as_str)
        == Some(code);
    if !same_cause {
        return None;
    }
    step_text(before)?
        .strip_prefix(STUCK_DETAIL)
        .map(str::to_owned)
}

pub(super) fn run_base(ctx: &RunContext<'_>, seen: &Seen) -> String {
    seen.base
        .clone()
        .or_else(|| seen.launch_base.clone())
        .unwrap_or_else(|| ctx.config.base.clone())
}

pub(super) fn model_of(ctx: &RunContext<'_>, seen: &Seen) -> String {
    seen.launch_model
        .clone()
        .unwrap_or_else(|| ctx.settings.fleet.model.clone())
}

pub(super) fn note(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    step: &str,
    reason: &str,
) -> Result<(), RunError> {
    ctx.held()?;
    ctx.record_step(run, step, &Cause::new(kind.cause_step(), reason))
}

pub(super) fn note_step(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    step: &Step,
    reason: &str,
) -> Result<(), RunError> {
    ctx.held()?;
    ctx.write_step(run, step, &Cause::new(kind.cause_step(), reason))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Records {
    Both,
    Asked,
    Nothing,
}

pub(super) fn archive_old(
    ctx: &RunContext<'_>,
    run: &RunId,
    kind: RoundKind,
    old: Option<WorkspaceId>,
    k: u32,
    records: Records,
) -> Result<(), RunError> {
    if records == Records::Both {
        let named = old.map_or_else(|| "none".to_owned(), |id| id.to_string());
        note_step(
            ctx,
            run,
            kind,
            &Step::RoundArchiving {
                kind,
                k,
                workspace: Some(named),
            },
            kind.archiving().trim_end(),
        )?;
    }
    if let Some(old) = old {
        match ctx.archive(old) {
            Ok(()) | Err(RunError::Worker(WorkerError::Unreachable(_))) => {}
            Err(error) => return Err(error),
        }
    }
    if records != Records::Nothing {
        note_step(
            ctx,
            run,
            kind,
            &Step::RoundArchiveAsked { kind, k },
            kind.archive_asked().trim_end(),
        )?;
    }
    Ok(())
}

pub(super) fn stuck_step<S>(end: StuckEnd, stuck: S, abandoned: S, ended: S) -> S {
    match end {
        StuckEnd::Stuck => stuck,
        StuckEnd::Abandoned => abandoned,
        StuckEnd::Ended => ended,
    }
}

#[cfg(test)]
mod tests {
    use foundry_proto::factory::{RunEvent, RunId};
    use serde_json::json;

    use super::decision_detail;
    use crate::factory::ledger::events::names;
    use crate::factory::ledger::steps::{STUCK_DETAIL, STUCK_STOP};

    const DECISION: &str = r#"{"code":"session-stuck","stop":{"reason":"said so"}}"#;

    fn step(text: &str, code: &str) -> RunEvent {
        RunEvent {
            run: RunId::new("rawphp/softfac", 10, 1).unwrap(),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: names::STEP_CHANGED.into(),
            data: json!({ "step": text }),
            cause: Some(json!({ "step": "advance", "reason": code })),
        }
    }

    #[test]
    fn a_decision_detail_is_the_detail_step_right_before_the_newest_decision_under_its_code() {
        let events = [
            step(&format!("{STUCK_DETAIL}the old words"), "session-stuck"),
            step(&format!("{STUCK_STOP}{DECISION}"), "session-stuck"),
            step("workspace-created abc", "session-started"),
            step(&format!("{STUCK_DETAIL}the new words"), "session-stuck"),
            step(&format!("{STUCK_STOP}{DECISION}"), "session-stuck"),
        ];
        assert_eq!(
            decision_detail(&events, "session-stuck").as_deref(),
            Some("the new words")
        );
    }

    #[test]
    fn a_decision_detail_under_another_code_is_none() {
        let events = [
            step(&format!("{STUCK_DETAIL}the words"), "setup-failed"),
            step(&format!("{STUCK_STOP}{DECISION}"), "setup-failed"),
        ];
        assert_eq!(decision_detail(&events, "session-stuck"), None);
    }

    #[test]
    fn a_decision_with_no_detail_step_right_before_it_has_none() {
        let events = [
            step(&format!("{STUCK_DETAIL}the old words"), "session-stuck"),
            step(&format!("{STUCK_STOP}{DECISION}"), "session-stuck"),
            step("workspace-created abc", "session-stuck"),
            step(&format!("{STUCK_STOP}{DECISION}"), "session-stuck"),
        ];
        assert_eq!(decision_detail(&events, "session-stuck"), None);
        assert_eq!(
            decision_detail(
                &[step(&format!("{STUCK_STOP}{DECISION}"), "session-stuck")],
                "session-stuck"
            ),
            None
        );
        assert_eq!(decision_detail(&[], "session-stuck"), None);
    }

    mod archiving_the_old_workspace {
        use foundry_proto::factory::RunId;
        use foundry_proto::ids::WorkspaceId;
        use serde_json::{Value, json};

        use super::super::{Records, archive_old};
        use crate::factory::ledger::steps::RoundKind;
        use crate::factory::runs::RunError;
        use crate::factory::runs::testing::{Rig, run_id};
        use crate::factory::worker::{Call, WorkerError};

        const KINDS: [(RoundKind, &str, &str); 2] = [
            (RoundKind::Resume, "resume", "advance"),
            (RoundKind::Feedback, "feedback", "forward"),
        ];

        fn old() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0xa11))
        }

        fn written(rig: &Rig, run: &RunId) -> Vec<(String, Value)> {
            rig.events(run)
                .into_iter()
                .filter(|event| event.event == "step_changed")
                .map(|event| {
                    let step = event.data["step"].as_str().unwrap_or_default().to_owned();
                    (step, event.cause.unwrap_or(Value::Null))
                })
                .collect()
        }

        fn archives(rig: &Rig) -> Vec<WorkspaceId> {
            rig.worker
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Archive { workspace } => Some(workspace),
                    _ => None,
                })
                .collect()
        }

        fn both(name: &str, cause: &str, k: u32, named: &str) -> Vec<(String, Value)> {
            vec![
                (
                    format!("{name}-archiving {k} {named}"),
                    json!({ "step": cause, "reason": format!("{name}-archiving") }),
                ),
                (
                    format!("{name}-archive-asked {k}"),
                    json!({ "step": cause, "reason": format!("{name}-archive-asked") }),
                ),
            ]
        }

        #[test]
        fn both_records_name_the_workspace_then_the_ask_under_the_rounds_cause() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, Some(old()), 2, Records::Both).unwrap();
                assert_eq!(
                    written(&rig, &run),
                    both(name, cause, 2, &old().to_string())
                );
                assert_eq!(archives(&rig), vec![old()]);
            }
        }

        #[test]
        fn both_records_with_no_old_workspace_name_none_and_ask_nothing() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, None, 2, Records::Both).unwrap();
                assert_eq!(written(&rig, &run), both(name, cause, 2, "none"));
                assert_eq!(archives(&rig), Vec::new());
            }
        }

        #[test]
        fn asked_records_only_the_ask() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, Some(old()), 1, Records::Asked).unwrap();
                let mut expected = both(name, cause, 1, &old().to_string());
                expected.remove(0);
                assert_eq!(written(&rig, &run), expected);
                assert_eq!(archives(&rig), vec![old()]);
            }
        }

        #[test]
        fn nothing_records_nothing_and_asks_again() {
            for (kind, _, _) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                archive_old(&rig.ctx(), &run, kind, Some(old()), 1, Records::Nothing).unwrap();
                assert_eq!(written(&rig, &run), Vec::new());
                assert_eq!(archives(&rig), vec![old()]);
            }
        }

        #[test]
        fn an_unreachable_machine_is_no_error() {
            for records in [Records::Both, Records::Asked, Records::Nothing] {
                for (kind, name, cause) in KINDS {
                    let rig = Rig::new();
                    let run = run_id(1);
                    rig.worker
                        .on_archive(Err(WorkerError::Unreachable("gone".into())));
                    archive_old(&rig.ctx(), &run, kind, Some(old()), 1, records).unwrap();
                    let mut expected = both(name, cause, 1, &old().to_string());
                    match records {
                        Records::Both => {}
                        Records::Asked => {
                            expected.remove(0);
                        }
                        Records::Nothing => expected.clear(),
                    }
                    assert_eq!(written(&rig, &run), expected);
                    assert_eq!(archives(&rig), vec![old()]);
                }
            }
        }

        #[test]
        fn any_other_failure_is_an_error_after_the_named_step_and_before_the_ask() {
            for (kind, name, cause) in KINDS {
                let rig = Rig::new();
                let run = run_id(1);
                rig.worker
                    .on_archive(Err(WorkerError::Failed("disk full".into())));
                let answer = archive_old(&rig.ctx(), &run, kind, Some(old()), 1, Records::Both);
                assert!(
                    matches!(answer, Err(RunError::Worker(WorkerError::Failed(_)))),
                    "{answer:?}"
                );
                let mut expected = both(name, cause, 1, &old().to_string());
                expected.truncate(1);
                assert_eq!(written(&rig, &run), expected);
            }
        }
    }
}

#[cfg(test)]
mod owner {
    use std::fs;
    use std::path::PathBuf;

    fn source(name: &str) -> String {
        let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        path.push("src/factory/runs");
        path.push(name);
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path:?}: {error}"))
    }

    fn defines(file: &str, name: &str) -> bool {
        source(file).lines().any(|line| {
            let line = line.trim_start();
            let rest = line
                .trim_start_matches("pub(super) ")
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ");
            rest.starts_with(&format!("fn {name}(")) || rest.starts_with(&format!("fn {name}<"))
        })
    }

    #[test]
    fn the_round_note_and_archive_are_defined_once() {
        for name in ["note", "archive_old"] {
            assert!(defines("round.rs", name), "{name} is not in round.rs");
            for old in ["resume.rs", "feedback.rs"] {
                assert!(!defines(old, name), "{old} still defines {name}");
            }
        }
        let declares_records = |file: &str| {
            source(file).lines().any(|line| {
                let line = line.trim_start();
                line.trim_start_matches("pub(super) ")
                    .trim_start_matches("pub(crate) ")
                    .trim_start_matches("pub ")
                    .starts_with("enum Records ")
            })
        };
        assert!(declares_records("round.rs"), "Records is not in round.rs");
        for old in ["resume.rs", "feedback.rs"] {
            assert!(!declares_records(old), "{old} still declares Records");
        }
    }

    #[test]
    fn shared_round_helpers_are_defined_once() {
        for name in ["unreachable_long", "decision_detail", "model_of"] {
            assert!(defines("round.rs", name), "{name} is not in round.rs");
            for old in ["resume.rs", "feedback.rs", "start.rs", "building.rs"] {
                assert!(!defines(old, name), "{old} still defines {name}");
            }
        }
        assert!(
            defines("round.rs", "run_base"),
            "run_base is not in round.rs"
        );
        assert!(
            !defines("resume.rs", "run_base"),
            "resume.rs still defines run_base"
        );
        assert!(
            !defines("feedback.rs", "run_base"),
            "feedback.rs still defines run_base"
        );
        assert!(
            defines("start.rs", "run_base"),
            "start.rs lost its own run_base"
        );
        assert!(
            defines("round.rs", "stuck_step"),
            "stuck_step is not in round.rs"
        );
        for old in ["resume.rs", "feedback.rs", "start.rs", "building.rs"] {
            assert!(
                !defines(old, "stuck_step"),
                "{old} still defines stuck_step"
            );
        }
    }
}
