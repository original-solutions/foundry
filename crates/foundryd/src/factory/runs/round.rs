use foundry_proto::factory::RunEvent;
use foundry_proto::ids::MachineId;
use serde_json::Value;

use super::progress::{Seen, UNREACHABLE_FOR, step_text};
use super::{RunContext, StuckEnd};
use crate::factory::ledger::steps::{STUCK_DETAIL, STUCK_STOP};
use crate::factory::worker::Target;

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

pub(super) fn stuck_step<S>(end: StuckEnd, stuck: S, abandoned: S, ended: S) -> S {
    match end {
        StuckEnd::Stuck => stuck,
        StuckEnd::Abandoned => abandoned,
        StuckEnd::Ended => ended,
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
