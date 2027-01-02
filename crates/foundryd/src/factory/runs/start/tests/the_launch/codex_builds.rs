use super::*;
use crate::factory::runs::building::waits_for_a_machine;
use crate::factory::runs::recorded_decision;
use crate::factory::runs::stuck::StuckCode;
use foundry_proto::factory::{AccountStatus, AgentCan, AgentModel, ClaudeCode, Provider};
use foundry_proto::settings::SharedSettings;

fn able() -> AgentCan {
    AgentCan {
        can: true,
        why: None,
        account_only: false,
    }
}

fn shared(rig: &Rig) -> SharedSettings {
    let mut shared = SharedSettings {
        machines: vec![named_machine(rig.machine, "mac")],
        ..SharedSettings::default()
    };
    first_codex_key(&mut shared);
    shared
}

fn on_pass(rig: &Rig, run: &RunId) -> StartStep {
    crate::factory::runs::start::advance(&rig.ctx(), run, &shared(rig)).unwrap()
}

fn machine_takes_codex(rig: &mut Rig, build: AgentCan) {
    rig.view = StoreView::builder()
        .online(rig.machine)
        .sample(sample(rig.machine, 0))
        .held(rig.machine, holds_codex(build))
        .account(codex_key(rig.machine, AccountStatus::Ready))
        .build();
}

fn claimed_on_codex() -> (Rig, RunId) {
    let (mut rig, run) = claimed_rig();
    rig.settings.fleet.codex = Some(codex_choice());
    machine_takes_codex(&mut rig, able());
    (rig, run)
}

fn launch_steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.steps(run)
        .into_iter()
        .filter(|step| step.starts_with("launch-"))
        .collect()
}

fn started_with(rig: &Rig) -> (String, String) {
    match start_sessions(rig).as_slice() {
        [Call::StartSession { model, effort, .. }] => (model.clone(), effort.clone()),
        other => panic!("{other:?}"),
    }
}

fn on_its_own_choice() -> (String, String) {
    ("gpt-5.5-codex".into(), "medium".into())
}

#[test]
fn a_new_build_is_started_on_codex_with_the_model_and_effort_settings_name() {
    let (mut rig, run) = claimed_on_codex();
    let claude = rig.settings.fleet.model.clone();
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert_eq!(
        launch_steps(&rig, &run)[..2],
        [format!("launch-model {claude}"), ON_CODEX.to_owned()]
    );
    show_workspace(&mut rig);
    assert_eq!(
        on_pass(&rig, &run),
        StartStep::Started { session: session() }
    );
    assert_eq!(started_with(&rig), on_its_own_choice());
    assert_eq!(rig.worker.started_providers(), [Provider::Codex]);
    let launched = rig
        .events(&run)
        .into_iter()
        .find(|event| event.event == "session_launched")
        .unwrap();
    assert_eq!(launched.data["model"], "gpt-5.5-codex");
    let effort = &launched.data["model_options"][0];
    assert_eq!(
        (&effort["id"], &effort["value"]),
        (&"effort".into(), &"medium".into())
    );
}

#[test]
fn a_build_the_fleet_already_shows_is_started_on_codex_in_the_pass_that_decides_it() {
    let (mut rig, run) = claimed_on_codex();
    rig.view = StoreView::builder()
        .online(rig.machine)
        .sample(sample(rig.machine, 0))
        .held(rig.machine, holds_codex(able()))
        .account(codex_key(rig.machine, AccountStatus::Ready))
        .workspace(
            workspace_record(rig.machine, ws_id(), "fac/8-1")
                .with(|w| w.setup = Some(setup_terminal())),
        )
        .terminal(terminal_record(rig.machine, TerminalState::Exited, Some(0)))
        .build();
    assert_eq!(
        on_pass(&rig, &run),
        StartStep::Started { session: session() }
    );
    assert!(creates(&rig).is_empty());
    assert!(rig.steps(&run).contains(&ON_CODEX.to_owned()));
    assert_eq!(started_with(&rig), on_its_own_choice());
    assert_eq!(rig.worker.started_providers(), [Provider::Codex]);
}

#[test]
fn a_build_decided_on_codex_starts_on_its_own_choice_when_settings_change() {
    for now in [
        None,
        Some(AgentModel {
            model: "gpt-6".into(),
            effort: "low".into(),
        }),
    ] {
        let (mut rig, run) = claimed_on_codex();
        assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
        rig.settings.fleet.codex = now;
        show_workspace(&mut rig);
        assert!(matches!(on_pass(&rig, &run), StartStep::Started { .. }));
        assert_eq!(started_with(&rig), on_its_own_choice());
        assert_eq!(rig.worker.started_providers(), [Provider::Codex]);
    }
}

#[test]
fn a_build_decided_on_claude_stays_there_when_settings_turn_to_codex() {
    let (mut rig, run) = workspace_shown();
    let claude = (
        rig.settings.fleet.model.clone(),
        rig.settings.fleet.effort.clone(),
    );
    rig.settings.fleet.codex = Some(codex_choice());
    assert!(matches!(on_pass(&rig, &run), StartStep::Started { .. }));
    assert_eq!(started_with(&rig), claude);
    assert_eq!(rig.worker.started_providers(), [Provider::Claude]);
    assert!(!rig.steps(&run).contains(&ON_CODEX.to_owned()));
}

#[test]
fn a_claimed_machine_that_cannot_take_codex_holds_the_run_before_any_launch_step() {
    let (mut rig, run) = claimed_on_codex();
    machine_takes_codex(&mut rig, AgentCan::default());
    assert_eq!(
        on_pass(&rig, &run),
        StartStep::NeedsMachine {
            reason: "mac: mac has not reported that it can run a Codex build.".into()
        }
    );
    assert_eq!(launch_steps(&rig, &run), Vec::<String>::new());
    assert!(creates(&rig).is_empty());
    assert!(waits_for_a_machine(&rig.ledger.read(&run).unwrap()));

    machine_takes_codex(&mut rig, able());
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert_eq!(launch_steps(&rig, &run)[1], ON_CODEX);
}

#[test]
fn a_claimed_machine_whose_key_is_not_ready_holds_the_run_with_that_reason() {
    let (mut rig, run) = claimed_on_codex();
    rig.view = StoreView::builder()
        .online(rig.machine)
        .sample(sample(rig.machine, 0))
        .held(rig.machine, holds_codex(able()))
        .account(codex_key(rig.machine, AccountStatus::Failed))
        .build();
    assert_eq!(
        on_pass(&rig, &run),
        StartStep::NeedsMachine {
            reason: "mac: main is Failed".into()
        }
    );
    assert!(creates(&rig).is_empty());
}

mod a_chatgpt_plan_pays {
    use super::*;
    use foundry_proto::factory::{AccountKind, AccountRecord};

    fn on_a_plan(status: AccountStatus) -> (Rig, RunId) {
        let (mut rig, run) = claimed_on_codex();
        rig.view = StoreView::builder()
            .online(rig.machine)
            .sample(sample(rig.machine, 0))
            .held(rig.machine, holds_codex(able()))
            .account(AccountRecord {
                kind: AccountKind::Subscription,
                ..codex_key(rig.machine, status)
            })
            .build();
        (rig, run)
    }

    #[test]
    fn a_claim_starts_on_a_ready_plan() {
        let (mut rig, run) = on_a_plan(AccountStatus::Ready);
        rig.worker.on_create(Ok(ws_id()));
        assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
        show_workspace(&mut rig);
        assert!(matches!(on_pass(&rig, &run), StartStep::Started { .. }));
        assert_eq!(rig.worker.started_providers(), [Provider::Codex]);
    }

    #[test]
    fn a_claim_waits_on_a_failed_plan_and_names_it() {
        let (rig, run) = on_a_plan(AccountStatus::Failed);
        assert_eq!(
            on_pass(&rig, &run),
            StartStep::NeedsMachine {
                reason: "mac: main is Failed".into()
            }
        );
        assert!(creates(&rig).is_empty());
    }
}

#[test]
fn a_launch_decided_again_on_claude_reads_as_claude() {
    let (rig, run) = claimed_on_codex();
    rig.step(&run, "launch-model opus");
    rig.step(&run, ON_CODEX);
    let agent = |rig: &Rig| agent_of(&rig.ctx().seen(&run).unwrap());
    assert_eq!(agent(&rig), Provider::Codex);
    rig.step(&run, "launch-model opus");
    assert_eq!(agent(&rig), Provider::Claude);
}

#[test]
fn a_refused_codex_start_ends_the_run_with_the_workers_sentence_and_no_second_start() {
    let refusal = "No Codex account is on mac.";
    let mut rig = Rig::new();
    rig.worker.on_create(Ok(ws_id()));
    rig.worker
        .on_start_session(Err(WorkerError::Failed(refusal.into())));
    rig.worker.on_start_session(Ok(session()));
    let run = claim_run(&rig);
    rig.settings.fleet.codex = Some(codex_choice());
    machine_takes_codex(&mut rig, able());
    on_pass(&rig, &run);
    show_workspace(&mut rig);
    assert!(matches!(on_pass(&rig, &run), StartStep::Stuck { .. }));
    on_pass(&rig, &run);
    assert_eq!(start_sessions(&rig).len(), 1);
    assert_eq!(rig.worker.started_providers(), [Provider::Codex]);
    let stuck = rig
        .events(&run)
        .into_iter()
        .find(|event| event.event == "stuck")
        .unwrap();
    assert_eq!(stuck.data["reason"], refusal);
    let decision = recorded_decision(&run, &rig.ctx().seen(&run).unwrap())
        .unwrap()
        .expect("a stuck-stop decision");
    assert_eq!(decision.code, StuckCode::LaunchFailed);
    assert!(!stuck_comment(&rig).contains(refusal));
}

#[test]
fn the_next_build_after_codex_is_cleared_starts_on_the_claude_model_stored_beside_it() {
    let (mut rig, run) = claimed_on_codex();
    rig.settings.fleet.model = "sonnet".into();
    rig.settings.fleet.effort = "low".into();
    rig.settings.fleet.codex = None;
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert!(!rig.steps(&run).contains(&ON_CODEX.to_owned()));
    show_workspace(&mut rig);
    assert!(matches!(on_pass(&rig, &run), StartStep::Started { .. }));
    assert_eq!(started_with(&rig), ("sonnet".into(), "low".into()));
    assert_eq!(rig.worker.started_providers(), [Provider::Claude]);
}

fn machine_with_claude_code(rig: &mut Rig, version: Option<&str>) {
    let held = foundry_proto::factory::MachineHeld {
        claude: Some(ClaudeCode {
            version: version.map(str::to_owned),
        }),
        ..holds_codex(able())
    };
    rig.view = StoreView::builder()
        .online(rig.machine)
        .sample(sample(rig.machine, 0))
        .held(rig.machine, held)
        .account(codex_key(rig.machine, AccountStatus::Ready))
        .build();
}

#[test]
fn a_claim_made_for_codex_waits_when_settings_turn_to_claude_its_machine_cannot_run() {
    let (mut rig, run) = claimed_on_codex();
    rig.settings.fleet.codex = None;
    for (version, says) in [
        (None, "mac: Claude Code version unknown"),
        (Some("1.0.0"), "mac: Claude Code 1.0.0 is older than "),
    ] {
        machine_with_claude_code(&mut rig, version);
        let StartStep::NeedsMachine { reason } = on_pass(&rig, &run) else {
            panic!("{version:?} is not held");
        };
        assert!(reason.starts_with(says), "{reason}");
        assert_eq!(launch_steps(&rig, &run), Vec::<String>::new());
        assert!(creates(&rig).is_empty());
    }
    machine_with_claude_code(&mut rig, Some("99.0.0"));
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert!(!rig.steps(&run).contains(&ON_CODEX.to_owned()));
}

#[test]
fn a_codex_run_starts_where_claude_code_is_too_old() {
    let (mut rig, run) = claimed_on_codex();
    machine_with_claude_code(&mut rig, Some("1.0.0"));
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert_eq!(launch_steps(&rig, &run)[1], ON_CODEX);
}

#[test]
fn a_build_decided_on_claude_waits_for_a_machine_whose_claude_code_it_can_run() {
    let (mut rig, run) = claimed_on_codex();
    rig.settings.fleet.codex = None;
    rig.step(&run, "launch-model opus");
    rig.step(&run, "workspace-requested fac/8-1");
    rig.settings.fleet.codex = Some(codex_choice());
    machine_with_claude_code(&mut rig, None);
    assert_eq!(
        on_pass(&rig, &run),
        StartStep::NeedsMachine {
            reason: "mac: Claude Code version unknown".into()
        }
    );
    assert!(creates(&rig).is_empty());
}

#[test]
fn a_build_whose_workspace_is_made_is_not_held_for_its_agent_again() {
    let (mut rig, run) = claimed_on_codex();
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    machine_takes_codex(&mut rig, AgentCan::default());
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert!(!waits_for_a_machine(&rig.ledger.read(&run).unwrap()));
}

#[test]
fn a_vims_run_starts_on_the_fleets_model_and_effort_while_builds_are_on_codex() {
    let host = Target::Host(foundry_proto::factory::HostKind::Vims);
    let mut rig = Rig::new();
    rig.settings.fleet.codex = Some(codex_choice());
    rig.worker.takes_hosts().on_create(Ok(ws_id()));
    rig.worker.on_start_session(Ok(session()));
    let run = match claim(&rig.ctx(), ISSUE, host).unwrap() {
        ClaimOutcome::Claimed { run } => run,
        other => panic!("{other:?}"),
    };
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert!(!rig.steps(&run).contains(&ON_CODEX.to_owned()));
    show_workspace(&mut rig);
    assert!(matches!(on_pass(&rig, &run), StartStep::Started { .. }));
    let fleets = (
        rig.settings.fleet.model.clone(),
        rig.settings.fleet.effort.clone(),
    );
    assert_eq!(started_with(&rig), fleets);
    assert_eq!(rig.worker.started_providers(), [Provider::Claude]);
}

#[test]
fn a_codex_build_waits_when_its_claimed_machine_no_longer_lists_its_skill() {
    use foundry_proto::factory::HubSkill;
    use foundry_proto::messages::BUILDER_SINCE;

    let (mut rig, run) = claimed_on_codex();
    rig.step(&run, "builder acme-build");
    let hub = |rig: &mut Rig, skill: &str| {
        let mut held = holds_codex(able());
        held.hub = Some(vec![HubSkill {
            name: skill.into(),
            description: String::new(),
            alias: None,
        }]);
        rig.view = StoreView::builder()
            .online(rig.machine)
            .speaks(rig.machine, BUILDER_SINCE)
            .sample(sample(rig.machine, 0))
            .held(rig.machine, held)
            .account(codex_key(rig.machine, AccountStatus::Ready))
            .build();
    };
    hub(&mut rig, "factory-build");
    assert_eq!(
        on_pass(&rig, &run),
        StartStep::NeedsMachine {
            reason: "mac: no acme-build skill".into()
        }
    );
    assert!(creates(&rig).is_empty());
    hub(&mut rig, "acme-build");
    assert_eq!(on_pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    assert_eq!(launch_steps(&rig, &run)[1], ON_CODEX);
}
