use foundry_proto::factory::{Power, SessionTask, TurnMode};
use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;
use serde_json::json;

use super::*;
use crate::clock::FakeClock;
use crate::factory::messages::Message;
use crate::factory::vims::relay::Relay;
use crate::factory::vims::relay::schedule::READ_EVERY;
use crate::factory::vims::relay::scripts::Kind;
use crate::factory::vims::relay::sends::TurnRead;
use crate::sessions::factory::{BODY_PATH, FactoryStart};

const WS: &str = "wsp_1";
const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;

struct Relayed {
    rig: Rig,
    relay: Arc<Relay>,
    clock: Arc<FakeClock>,
}

fn session() -> SessionId {
    session_id(&run(), Role::Build)
}

fn marked(n: u32) -> String {
    json!({"hook_event_name": "UserPromptSubmit", "marker": n}).to_string()
}

fn stopped(message: &str) -> String {
    json!({"hook_event_name": "Stop", "last_assistant_message": message}).to_string()
}

fn start() -> FactoryStart {
    FactoryStart {
        builder: String::new(),
        project: project(),
        login: "tomkaczocha".into(),
        model: "opus".into(),
        effort: "high".into(),
        run: None,
        suite_elsewhere: false,
        provider: foundry_proto::factory::Provider::Claude,
    }
}

fn end_sessions(worker: &VimsWorker<'_>) {
    assert!(
        matches!(
            worker.end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ),
        "a kill is shown before it is done"
    );
    worker.end_sessions(build_id()).unwrap();
}

fn first() -> Message {
    Message::new(
        format!("Build issue 7. Read {BODY_PATH}"),
        "the whole brief".into(),
    )
}

impl Relayed {
    fn new() -> Self {
        Self::on(Rig::new())
    }

    fn on(rig: Rig) -> Self {
        rig.script_build(3);
        rig.worker()
            .create(
                VIMS,
                CreateWorkspace {
                    turn_mode: TurnMode::Relay,
                    ..new_branch("fac/7-1", "main")
                },
            )
            .unwrap();
        for _ in 0..4 {
            rig.worker().advance(build_id()).unwrap();
        }
        rig.fake.workspace(WS);
        let clock = Arc::new(FakeClock::new());
        let relay = Self::relay_for(&rig, &clock);
        Self { rig, relay, clock }
    }

    fn relay_for(rig: &Rig, clock: &Arc<FakeClock>) -> Arc<Relay> {
        let spy = rig.spy.clone();
        Arc::new(Relay::new(
            me(),
            rig.store.clone(),
            rig._dir.path().join("relay"),
            clock.clone(),
            Box::new(move || Some(spy.clone() as Arc<dyn Vims>)),
            None,
            Arc::new(|text: &str| text.to_owned()),
        ))
    }

    fn worker(&self) -> VimsWorker<'_> {
        self.rig.worker().with_relay(self.relay.clone())
    }

    fn worker_at(&self, generation: u64, relay: &Arc<Relay>) -> VimsWorker<'_> {
        VimsWorker::read(
            Some(self.rig.spy.clone()),
            self.rig.state.clone(),
            &self.rig.store,
            Box::leak(Box::new(AlwaysHeld(generation))),
            &self.rig.hub,
            Rig::scope(),
        )
        .unwrap()
        .with_wall(self.rig.wall())
        .with_relay(relay.clone())
    }

    fn tick(&self, relay: &Arc<Relay>, n: usize) {
        for _ in 0..n {
            self.clock.advance(READ_EVERY);
            relay.tick();
        }
    }

    fn ticks(&self, n: usize) {
        self.tick(&self.relay, n);
    }

    fn view(&self, relay: &Arc<Relay>) -> VimsView {
        let runs = self.rig.worker().snapshot().to_vec();
        VimsView::read(
            None,
            &self.rig.state,
            &runs,
            project(),
            me(),
            Duration::ZERO,
        )
        .with_relay(relay, &runs, project(), me())
    }

    fn append(&self, line: &str) {
        self.rig.fake.append(WS, session(), line);
    }

    fn kept(&self) -> crate::factory::vims::fake::KeptSession {
        self.rig
            .fake
            .kept_session(WS, session())
            .unwrap_or_default()
    }

    fn relay_execs(&self, step: &str) -> usize {
        let name = format!("foundry-relay-{step}");
        self.rig
            .calls_of("exec")
            .iter()
            .filter(|call| call.argv().contains(&name))
            .count()
    }

    fn started(&self) -> SessionId {
        let mut session = None;
        for _ in 0..8 {
            if let Ok(id) = self.worker().start_session(build_id(), start(), first()) {
                session = Some(id);
                break;
            }
            self.ticks(1);
        }
        let session = session.expect("the session starts");
        self.ticks(4);
        self.append(START);
        self.ticks(7);
        session
    }
}

#[test]
fn a_relay_run_starts_an_owner_at_the_lease_generation_with_the_factory_kind() {
    let relayed = Relayed::new();
    let id = relayed
        .worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(id, session());
    assert!(relayed.relay.owns(id));
    let plan = relayed
        .relay
        .with(id, |owner, _| owner.plan().clone())
        .unwrap();
    assert_eq!(plan.generation, 3);
    assert_eq!(plan.prompt, None);
    assert_eq!(plan.power, Power::Running);
    assert_eq!(plan.task, SessionTask::Factory { run: run() });
    let launch = plan.launch.expect("a launch");
    assert_eq!(launch.model, "opus");
    assert!(matches!(
        launch.kind,
        Kind::Factory { ref effort, .. } if effort == "high"
    ));
    assert_eq!(relayed.relay_execs("prompt"), 0);
}

#[test]
fn message_one_is_a_send_like_any_other_with_its_marker_and_body() {
    let relayed = Relayed::new();
    relayed.started();
    let kept = relayed.kept();
    assert_eq!(kept.launches, 1);
    assert_eq!(kept.typed.len(), 1, "{kept:?}");
    assert!(kept.typed[0].starts_with("Build issue 7. Read "));
    assert!(kept.typed[0].ends_with("/body-1"), "{kept:?}");
    assert!(!kept.typed[0].contains("[foundry message"), "{kept:?}");
    assert_eq!(
        kept.bodies.get(&1).map(String::as_str),
        Some("the whole brief")
    );
    assert_eq!(
        relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(session())
            .unwrap()
            .unwrap()
            .sent,
        Some(1)
    );
}

#[test]
fn a_start_asked_again_sends_nothing_new() {
    let relayed = Relayed::new();
    let id = relayed.started();
    assert_eq!(
        relayed.worker().start_session(build_id(), start(), first()),
        Ok(id)
    );
    relayed.ticks(3);
    assert_eq!(relayed.kept().typed.len(), 1);
    assert_eq!(relayed.relay_execs("launch"), 1);
}

#[test]
fn a_send_queues_the_next_message_with_its_marker_and_answers_the_count_before() {
    let relayed = Relayed::new();
    let id = relayed.started();
    relayed.append(&marked(1));
    relayed.append(&stopped("one done"));
    relayed.ticks(4);
    let worker = relayed.worker();
    let message = || {
        Message::new(
            "Fix the gate. Read ".to_owned() + BODY_PATH,
            "details".into(),
        )
    };
    let queued = worker.send(id, message(), Some(1));
    assert!(
        matches!(queued, Err(SendRefused::Failed { .. })),
        "{queued:?}"
    );
    relayed.ticks(4);
    assert_eq!(
        worker.send(id, message(), Some(1)),
        Err(SendRefused::CountRose { now: 2 })
    );
    let kept = relayed.kept();
    assert_eq!(kept.typed.len(), 2, "{kept:?}");
    assert!(kept.typed[1].starts_with("Fix the gate. Read "));
    assert!(kept.typed[1].ends_with("/body-2"), "{kept:?}");
    assert!(!kept.typed[1].contains("[foundry message"), "{kept:?}");
    assert_eq!(kept.bodies.get(&2).map(String::as_str), Some("details"));
}

#[test]
fn a_turn_is_the_message_the_owner_stored_and_pending_while_it_runs() {
    let relayed = Relayed::new();
    let id = relayed.started();
    assert!(matches!(
        relayed.worker().turn(id, 1),
        Err(WorkerError::Unreachable(_))
    ));
    relayed.append(&marked(1));
    relayed.append(&stopped("one done"));
    relayed.ticks(2);
    let text = relayed.worker().turn(id, 1).unwrap();
    assert_eq!(text.message, "one done");
}

#[test]
fn a_turn_that_ended_in_an_api_error_reaches_the_pass_with_it() {
    let relayed = Relayed::new();
    let id = relayed.started();
    relayed.append(&marked(1));
    relayed.append(
        &json!({
            "hook_event_name": "StopFailure",
            "last_assistant_message": "API Error: 429",
            "error": "rate_limit",
        })
        .to_string(),
    );
    relayed.ticks(2);
    let text = relayed.worker().turn(id, 1).unwrap();
    assert_eq!(text.message, "API Error: 429");
    assert_eq!(text.api_error.as_deref(), Some("rate_limit"));
}

#[test]
fn a_turn_is_not_written_only_when_the_owner_says_it_never_will_be() {
    let relayed = Relayed::new();
    let id = relayed.started();
    relayed.append(&marked(1));
    relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
    relayed.append(&stopped("a person's turn"));
    relayed.ticks(2);
    assert!(matches!(
        relayed.worker().turn(id, 1),
        Err(WorkerError::NotWritten(_))
    ));
    let read = relayed
        .relay
        .with(id, |owner, ctx| owner.turn(ctx, 1))
        .unwrap();
    assert_eq!(read, TurnRead::Never);
}

#[test]
fn end_sessions_is_the_owners_kill() {
    let relayed = Relayed::new();
    let id = relayed.started();
    assert_eq!(relayed.relay_execs("kill"), 0);
    end_sessions(&relayed.worker());
    relayed.ticks(4);
    assert_eq!(relayed.relay_execs("kill"), 1);
    assert_ne!(
        relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(id)
            .unwrap()
            .unwrap()
            .state,
        SessionState::Working
    );
}

mod view {
    use super::*;

    fn read(relayed: &Relayed) -> VimsView {
        relayed.view(&relayed.relay)
    }

    fn turn_of(view: &VimsView) -> (SessionState, u64, u64, bool) {
        let state = view.session_state(session()).unwrap();
        let turn = view.session_turn(session()).unwrap();
        (state, turn.turn, turn.prompts, turn.question)
    }

    #[test]
    fn a_session_with_no_owner_reads_as_unreachable_so_the_run_is_not_interrupted() {
        let relayed = Relayed::new();
        super::never_recorded::record(&relayed, SessionTask::Factory { run: run() });
        let view = read(&relayed);
        assert_eq!(
            view.session_state(session()),
            Some(SessionState::Unreachable)
        );
        assert_eq!(view.session_turn(session()).unwrap().turn, 0);
    }

    #[test]
    fn the_state_and_the_turn_are_the_records_and_the_stored_messages() {
        let relayed = Relayed::new();
        relayed.started();
        assert_eq!(turn_of(&read(&relayed)), (SessionState::Idle, 0, 1, false));
        relayed.append(&marked(1));
        relayed.ticks(2);
        assert_eq!(
            turn_of(&read(&relayed)),
            (SessionState::Working, 0, 1, false)
        );
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        assert_eq!(turn_of(&read(&relayed)), (SessionState::Idle, 1, 1, false));
    }

    #[test]
    fn the_prompts_are_the_factory_messages_sent_whatever_a_person_types() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        relayed.append(&stopped("a person's turn"));
        relayed.ticks(2);
        let (_, turn, prompts, _) = turn_of(&read(&relayed));
        assert_eq!((turn, prompts), (1, 1));
        let queued = relayed.worker().send(
            id,
            Message::new(format!("Next. Read {BODY_PATH}"), "more".into()),
            Some(prompts),
        );
        assert!(
            matches!(queued, Err(SendRefused::Failed { prompts: Some(count), .. }) if count == prompts),
            "{queued:?}"
        );
    }

    #[test]
    fn a_task_notification_that_quotes_a_marker_opens_and_closes_no_message() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.append(
            &json!({"hook_event_name": "UserPromptSubmit", "marker": 2, "task_notification": true})
                .to_string(),
        );
        relayed.append(&stopped("a background agent's wake"));
        relayed.ticks(2);
        assert_eq!(turn_of(&read(&relayed)).1, 1);
        assert_eq!(
            relayed.worker().turn(session(), 1).unwrap().message,
            "one done"
        );
        assert!(relayed.worker().turn(session(), 2).is_err());
    }

    #[test]
    fn a_stop_with_a_background_shell_at_work_is_the_messages_result() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.append(
            &json!({
                "hook_event_name": "Stop",
                "last_assistant_message": "done, a server runs",
                "background_tasks": [{"id": "b1", "type": "shell", "status": "running"}],
            })
            .to_string(),
        );
        relayed.ticks(2);
        assert_eq!(turn_of(&read(&relayed)), (SessionState::Idle, 1, 1, false));
        assert_eq!(
            relayed.worker().turn(session(), 1).unwrap().message,
            "done, a server runs"
        );
    }

    #[test]
    fn a_stop_with_a_background_agent_at_work_is_no_result_yet() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.append(
            &json!({
                "hook_event_name": "Stop",
                "last_assistant_message": "waiting for my agent",
                "background_tasks": [{"id": "a1", "type": "subagent", "status": "running"}],
            })
            .to_string(),
        );
        relayed.ticks(2);
        assert_eq!(
            turn_of(&read(&relayed)),
            (SessionState::Working, 0, 1, false)
        );
    }

    #[test]
    fn a_session_waiting_for_a_person_is_a_question_only_while_the_factory_has_the_keyboard() {
        use super::super::super::relay::{Reading, reading};
        let record = |state, keyboard| {
            let mut record = foundry_proto::factory::HostSession {
                session: session(),
                generation: 3,
                owner: me(),
                workspace: workspace_id(&run(), Role::Build),
                project: project(),
                task: SessionTask::Factory { run: run() },
                state,
                since: None,
                offset: 0,
                prompts: 1,
                steps: Default::default(),
                sent: Some(1),
                acted: None,
                keyboard,
                open: None,
                power: Power::Running,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: None,
                attempts: Default::default(),
            };
            record.state = state;
            record
        };
        let factory = reading(&record(
            SessionState::WaitingForYou,
            foundry_proto::factory::Keyboard::Factory,
        ));
        assert_eq!(
            factory,
            Reading {
                state: SessionState::WaitingForYou,
                question: true,
                refused: None
            }
        );
        let person = reading(&record(
            SessionState::WaitingForYou,
            foundry_proto::factory::Keyboard::Person,
        ));
        assert_eq!(person.state, SessionState::Working);
        assert!(!person.question);
    }
}

mod reown {
    use super::*;

    fn plan_of(relay: &Relay) -> crate::factory::vims::relay::owner::Plan {
        relay
            .with(session(), |owner, _| owner.plan().clone())
            .unwrap()
    }

    #[test]
    fn a_restart_owns_a_launched_session_again_without_launching_it_twice() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        assert!(!restarted.owns(session()));
        relayed.worker_at(3, &restarted).tidy();
        assert!(restarted.owns(session()));
        let plan = plan_of(&restarted);
        assert_eq!(plan.generation, 3);
        assert_eq!(plan.launch, None);
        assert_eq!(plan.task, SessionTask::Factory { run: run() });
        relayed.tick(&restarted, 4);
        assert_eq!(relayed.relay_execs("launch"), 1);
        assert_eq!(relayed.kept().launches, 1);
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_restarted_owner_gives_the_result_of_a_message_whose_prompt_came_before() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(3, &restarted);
        worker.tidy();
        relayed.append(&stopped("one done"));
        relayed.tick(&restarted, 3);
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert_eq!(relayed.kept().launches, 1);
    }

    #[test]
    fn a_new_holder_owns_the_session_under_its_generation_and_reads_the_stop_it_did_not_see_prompted()
     {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        assert!(second.owns(id));
        let plan = plan_of(&second);
        assert_eq!(plan.generation, 4);
        assert_eq!(plan.launch, None);
        relayed.append(&stopped("one done"));
        relayed.tick(&second, 3);
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert_eq!(relayed.kept().launches, 1);
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_session_never_started_is_left_to_its_start() {
        let relayed = Relayed::new();
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        relayed.worker_at(3, &second).tidy();
        assert!(!second.owns(session()));
    }
}

mod launch_ends {
    use super::*;
    use crate::factory::vims::relay::scripts::{self, Caller, kill_exec};

    fn read(relayed: &Relayed) -> VimsView {
        relayed.view(&relayed.relay)
    }

    #[test]
    fn a_launch_that_fails_makes_the_run_stuck_with_the_output_and_no_resume() {
        let relayed = Relayed::new();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(json!({"id": "op_launch", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        relayed.rig.fake.on(
            "operation logs",
            Reply::ok("no such file: claude\n".to_owned()),
        );
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(10);
        let view = read(&relayed);
        assert_eq!(view.session_state(session()), Some(SessionState::Working));
        assert!(
            view.session_refused(session())
                .is_some_and(|why| why.contains("no such file: claude"))
        );
        assert_eq!(relayed.relay_execs("launch"), 1);
    }

    #[test]
    fn a_gone_tmux_session_reads_as_failed_so_the_run_is_interrupted() {
        let relayed = Relayed::new();
        relayed.started();
        let caller = Caller::new(
            session(),
            scripts::Owner {
                generation: 3,
                machine: me(),
            },
        );
        relayed
            .rig
            .fake
            .exec(WS, &kill_exec(&caller), "test:gone")
            .unwrap();
        relayed.ticks(4);
        let view = read(&relayed);
        assert_eq!(view.session_state(session()), Some(SessionState::Failed));
        assert_eq!(view.session_refused(session()), None);
    }

    fn launch_keys(relayed: &Relayed) -> Vec<String> {
        relayed
            .rig
            .calls_of("exec")
            .iter()
            .filter_map(|call| call.key().map(str::to_owned))
            .filter(|key| key.contains(":launch:"))
            .collect()
    }

    pub fn gone(relayed: &Relayed) {
        let caller = Caller::new(
            session(),
            scripts::Owner {
                generation: 3,
                machine: me(),
            },
        );
        relayed
            .rig
            .fake
            .exec(WS, &kill_exec(&caller), "test:gone")
            .unwrap();
        relayed.ticks(4);
    }

    #[test]
    fn a_gone_tmux_session_is_relaunched_once_under_the_next_launch_key_by_the_runs_next_start() {
        let relayed = Relayed::new();
        relayed.started();
        let sends = relayed.relay_execs("send");
        gone(&relayed);
        assert_eq!(launch_keys(&relayed).len(), 1);
        for _ in 0..3 {
            relayed
                .worker()
                .start_session(build_id(), start(), first())
                .unwrap();
            relayed.ticks(6);
        }
        let keys = launch_keys(&relayed);
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(keys[0].contains(":launch:1:"), "{keys:?}");
        assert!(keys[1].contains(":launch:2:"), "{keys:?}");
        assert_eq!(relayed.relay_execs("send"), sends);
        assert_ne!(
            read(&relayed).session_state(session()),
            Some(SessionState::Failed)
        );
    }

    pub fn launch_argv(relayed: &Relayed, k: u32) -> String {
        relayed
            .rig
            .calls_of("exec")
            .iter()
            .filter(|call| {
                call.key()
                    .is_some_and(|key| key.contains(&format!(":launch:{k}:")))
            })
            .map(|call| call.argv().join(" "))
            .next()
            .unwrap_or_default()
    }

    #[test]
    fn a_relaunched_session_resumes_the_claude_session_the_journal_named() {
        let relayed = Relayed::new();
        relayed.started();
        gone(&relayed);
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(4);
        assert!(!launch_argv(&relayed, 1).contains("--resume"));
        let second = launch_argv(&relayed, 2);
        assert!(second.contains("--resume cc-1"), "{second}");
    }

    #[test]
    fn a_session_relaunched_by_a_newer_owner_resumes_the_claude_session_an_older_one_kept() {
        let relayed = Relayed::new();
        relayed.started();
        gone(&relayed);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.tick(&second, 3);
        worker.start_session(build_id(), start(), first()).unwrap();
        relayed.tick(&second, 4);
        let relaunched = launch_argv(&relayed, 2);
        assert!(relaunched.contains("--resume cc-1"), "{relaunched}");
    }

    #[test]
    fn a_relaunched_session_starts_fresh_when_the_journal_named_no_claude_session() {
        let relayed = Relayed::new();
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(4);
        gone(&relayed);
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(4);
        let second = launch_argv(&relayed, 2);
        assert!(!second.is_empty());
        assert!(!second.contains("--resume"), "{second}");
    }

    #[test]
    fn a_session_whose_brief_was_typed_and_named_no_claude_session_is_not_relaunched_fresh() {
        let relayed = Relayed::new();
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(4);
        relayed.append(r#"{"hook_event_name":"SessionStart"}"#);
        relayed.ticks(4);
        assert_eq!(relayed.kept().typed.len(), 1);
        gone(&relayed);
        relayed.ticks(6);
        let again = relayed.worker().start_session(build_id(), start(), first());
        assert!(matches!(again, Err(WorkerError::Failed(_))), "{again:?}");
        relayed.ticks(6);
        assert_eq!(launch_keys(&relayed).len(), 1);
    }

    #[test]
    fn a_session_that_is_not_gone_is_not_relaunched_by_the_runs_next_start() {
        let relayed = Relayed::new();
        relayed.started();
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(4);
        assert_eq!(launch_keys(&relayed).len(), 1);
    }
}

mod hub_in_launch {
    use super::*;

    const DELIVERED: &str = r#"{"id":"op_skills","status":"succeeded","exitCode":0}"#;
    const FAILED: &str = r#"{"id":"op_skills","status":"succeeded","exitCode":1}"#;
    const OP: &str = r#"{"id":"op_skills","status":"running"}"#;
    const REASON: &str = "the skills hub did not reach the Vims workspace";
    const INSTALL: &str = "; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh";

    fn says_not_reached(why: &str) {
        let why = why.trim_end();
        assert!(why.starts_with(&format!("{REASON}{INSTALL}")), "{why}");
    }

    fn launch_args(relayed: &Relayed) -> Vec<String> {
        relayed
            .rig
            .calls_of("exec")
            .iter()
            .filter(|call| {
                call.argv()
                    .iter()
                    .any(|arg| arg.contains("foundry-relay-launch"))
            })
            .flat_map(|call| call.argv().to_vec())
            .collect()
    }

    fn failing(finished: &str) -> Relayed {
        let relayed = Relayed::on(Rig::unstubbed());
        relayed
            .rig
            .fake
            .when("exec", "foundry:skills", Reply::ok(OP.to_owned()));
        relayed.rig.fake.when(
            "operation show",
            "op_skills",
            Reply::ok(finished.to_owned()),
        );
        relayed
    }

    fn failed_start(relayed: &Relayed, worker: &VimsWorker<'_>) -> String {
        for _ in 0..8 {
            match worker.start_session(build_id(), start(), first()) {
                Err(WorkerError::Failed(why)) => return why,
                Err(_) => relayed.ticks(1),
                Ok(_) => panic!("the session started without the hub"),
            }
        }
        panic!("the start never failed");
    }

    #[test]
    fn the_hub_is_delivered_before_the_launch_and_its_command_adds_the_skills_folder_and_the_prompt()
     {
        let relayed = Relayed::new();
        relayed.started();
        let args = launch_args(&relayed);
        let folder = crate::factory::vims::relay::scripts::session_dir(session());
        let at = args
            .iter()
            .position(|arg| arg == "--add-dir")
            .expect("--add-dir");
        assert_eq!(args[at + 1], format!("{folder}/skills"));
        assert!(!args.iter().any(|arg| arg == "--plugin-dir"), "{args:?}");
        let prompt =
            crate::lessons::lessons_prompt(std::path::Path::new(&format!("{folder}/skills")));
        let at = args
            .iter()
            .position(|arg| arg == "--append-system-prompt")
            .expect("--append-system-prompt");
        assert_eq!(args[at + 1], prompt);
        assert_eq!(relayed.relay_execs("launch"), 1);
    }

    #[test]
    fn a_delivery_that_failed_launches_nothing_and_fails_the_start() {
        let relayed = failing(FAILED);
        let why = failed_start(&relayed, &relayed.worker());
        says_not_reached(&why);
        assert_eq!(relayed.relay_execs("launch"), 0);
        assert!(relayed.rig.entry().attempts.contains_key("skills"));
    }

    mod project_builder {
        use super::*;

        fn built_by(builder: &str) -> FactoryStart {
            FactoryStart {
                builder: builder.into(),
                ..start()
            }
        }

        #[test]
        fn the_launch_checks_for_the_builder_in_a_hub_that_has_no_factory_build() {
            let relayed = Relayed::new();
            let skills = &relayed.rig.skills;
            std::fs::remove_dir_all(skills.join("factory-build")).unwrap();
            write_hub_skill(skills, "acme-build", "---\nname: acme-build\n---\nbody\n");
            let started = (0..8).any(|_| {
                let made =
                    relayed
                        .worker()
                        .start_session(build_id(), built_by("acme-build"), first());
                relayed.ticks(1);
                made.is_ok()
            });
            assert!(started, "the session never started");
            relayed.ticks(4);
            let args = launch_args(&relayed).join(" ");
            assert!(args.contains("skills/acme-build/SKILL.md"), "{args}");
            assert!(!args.contains("skills/factory-build/SKILL.md"), "{args}");
        }

        #[test]
        fn a_hub_without_the_builder_fails_the_start_and_names_it() {
            let relayed = failing(DELIVERED);
            let why = (0..8)
                .find_map(|_| {
                    match relayed.worker().start_session(
                        build_id(),
                        built_by("acme-build"),
                        first(),
                    ) {
                        Err(WorkerError::Failed(why)) => Some(why),
                        Err(_) => {
                            relayed.ticks(1);
                            None
                        }
                        Ok(_) => panic!("the session started without the builder"),
                    }
                })
                .expect("the start fails");
            assert!(why.starts_with(REASON), "{why}");
            assert!(why.contains("acme-build"), "{why}");
            assert!(!why.contains("factory-build"), "{why}");
            assert_eq!(relayed.relay_execs("launch"), 0);
        }
    }

    #[test]
    fn a_worker_with_no_hub_launches_nothing_and_fails_the_start() {
        let relayed = failing(DELIVERED);
        let rig = &relayed.rig;
        let worker = VimsWorker::read(
            Some(rig.spy.clone()),
            rig.state.clone(),
            &rig.store,
            &AlwaysHeld(3),
            &rig.hub,
            Rig::scope(),
        )
        .unwrap()
        .with_wall(rig.wall())
        .with_relay(relayed.relay.clone());
        let why = failed_start(&relayed, &worker);
        says_not_reached(&why);
        assert_eq!(relayed.relay_execs("launch"), 0);
    }

    #[test]
    fn a_relaunch_adds_the_skills_folder_and_the_prompt_and_never_the_plugin() {
        let relayed = Relayed::new();
        relayed.started();
        super::launch_ends::gone(&relayed);
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(4);
        let folder = crate::factory::vims::relay::scripts::session_dir(session());
        let second = super::launch_ends::launch_argv(&relayed, 2);
        assert!(
            second.contains(&format!("--add-dir {folder}/skills")),
            "{second}"
        );
        assert!(second.contains("--append-system-prompt"), "{second}");
        assert!(!second.contains("--plugin-dir"), "{second}");
    }

    #[test]
    fn a_relaunch_whose_redelivery_fails_launches_nothing_and_fails_the_start() {
        let relayed = Relayed::on(Rig::unstubbed());
        relayed
            .rig
            .fake
            .when("exec", "foundry:skills", Reply::ok(OP.to_owned()));
        relayed.rig.fake.when(
            "operation show",
            "op_skills",
            Reply::ok(DELIVERED.to_owned()),
        );
        relayed.started();
        let launches = relayed.relay_execs("launch");
        super::launch_ends::gone(&relayed);
        relayed
            .rig
            .fake
            .when("operation show", "op_skills", Reply::ok(FAILED.to_owned()));
        let why = failed_start(&relayed, &relayed.worker());
        says_not_reached(&why);
        assert_eq!(relayed.relay_execs("launch"), launches);
    }

    #[test]
    fn a_relaunch_the_script_refuses_for_a_hub_that_did_not_arrive_makes_the_run_stuck_with_the_reason()
     {
        let relayed = Relayed::new();
        relayed.started();
        super::launch_ends::gone(&relayed);
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(
                json!({"id": "op_launch2", "status": "succeeded", "exitCode": 1}).to_string(),
            ),
        );
        relayed
            .rig
            .fake
            .on("operation logs", Reply::ok(format!("{REASON}{INSTALL}\n")));
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(10);
        let view = relayed.view(&relayed.relay);
        says_not_reached(
            &view
                .session_refused(session())
                .expect("the session was refused"),
        );
    }

    #[test]
    fn a_hub_that_lost_factory_build_launches_nothing_and_fails_the_start() {
        let relayed = failing(DELIVERED);
        std::fs::remove_dir_all(relayed.rig.skills.join("factory-build")).unwrap();
        let why = failed_start(&relayed, &relayed.worker());
        says_not_reached(&why);
        assert_eq!(relayed.relay_execs("launch"), 0);
    }

    fn mark_launched(relayed: &Relayed) {
        let record = foundry_proto::factory::FactoryRecord {
            owner: me(),
            version: 900,
            body: foundry_proto::factory::FactoryBody::RunEvent(foundry_proto::factory::RunEvent {
                run: run(),
                generation: 3,
                ts: "2026-10-04T10:00:00.000Z".into(),
                ms: 900,
                event: "session_launched".into(),
                data: json!({"thread_id": session().to_string()}),
                cause: None,
            }),
        };
        relayed
            .rig
            .store
            .lock()
            .unwrap()
            .apply_factory(&record, me())
            .unwrap();
    }

    fn skills_execs(relayed: &Relayed) -> usize {
        relayed
            .rig
            .calls_of("exec")
            .iter()
            .filter(|call| call.argv().iter().any(|arg| arg.contains("foundry:skills")))
            .count()
    }

    fn taker<'a>(relayed: &'a Relayed) -> VimsWorker<'a> {
        let rig = &relayed.rig;
        rig.on("templates show", &template());
        VimsWorker::read(
            Some(rig.spy.clone()),
            Arc::default(),
            &rig.store,
            Box::leak(Box::new(AlwaysHeld(3))),
            &rig.hub,
            Rig::scope(),
        )
        .unwrap()
        .with_wall(rig.wall())
        .with_skills(rig.skills.clone())
        .with_relay(relayed.relay.clone())
    }

    fn placed_elsewhere(relayed: &Relayed) -> foundry_proto::ids::MachineId {
        let other = foundry_proto::ids::MachineId::random();
        relayed
            .worker()
            .write(&run(), |v| v.placed_by = Some(other))
            .unwrap();
        other
    }

    #[test]
    fn a_session_of_a_launched_run_that_another_machine_relaunches_is_delivered_from_its_own_hub() {
        let relayed = Relayed::new();
        relayed.started();
        mark_launched(&relayed);
        super::launch_ends::gone(&relayed);
        placed_elsewhere(&relayed);
        let taker = taker(&relayed);
        for _ in 0..2 {
            relayed
                .rig
                .fake
                .when("operation list", ":build:skills:1", Reply::ok("[]"));
        }
        let sent_before = skills_execs(&relayed);
        taker.start_session(build_id(), start(), first()).unwrap();
        relayed.ticks(4);
        assert_eq!(skills_execs(&relayed), sent_before + 1);
        let folder = crate::factory::vims::relay::scripts::session_dir(session());
        let second = super::launch_ends::launch_argv(&relayed, 2);
        assert!(
            second.contains(&format!("--add-dir {folder}/skills")),
            "{second}"
        );
        assert_eq!(relayed.relay_execs("launch"), 2);
    }

    #[test]
    fn a_feedback_session_a_non_placing_machine_starts_after_turn_1_is_delivered_from_its_own_hub()
    {
        let relayed = Relayed::new();
        relayed.started();
        mark_launched(&relayed);
        placed_elsewhere(&relayed);
        relayed
            .worker()
            .write(&run(), |v| {
                let mut entry = v.workspaces[0].clone();
                entry.role = Role::Feedback(1);
                entry.attempts.clear();
                v.workspaces.push(entry);
            })
            .unwrap();
        let feedback = workspace_id(&run(), Role::Feedback(1));
        let taker = taker(&relayed);
        let sent_before = skills_execs(&relayed);
        let started = taker.start_session(feedback, start(), first());
        relayed.ticks(4);
        assert!(started.is_ok(), "{started:?}");
        assert_eq!(skills_execs(&relayed), sent_before + 1);
        assert_eq!(relayed.relay_execs("launch"), 2);
    }

    fn delivered_at(relayed: &Relayed, keys: &[u32]) {
        relayed.rig.fake.when(
            "operation show",
            "op_skills",
            Reply::ok(DELIVERED.to_owned()),
        );
        for key in 1..=3 {
            let listed = if keys.contains(&key) {
                format!("[{DELIVERED}]")
            } else {
                "[]".to_owned()
            };
            relayed.rig.fake.when(
                "operation list",
                &format!(":build:skills:{key}"),
                Reply::ok(listed),
            );
        }
    }

    fn takeover_after_a_finished_delivery(delivered: &[u32]) {
        let relayed = Relayed::new();
        relayed
            .worker()
            .write(&run(), |v| {
                for entry in &mut v.workspaces {
                    entry.attempts.remove("skills");
                }
            })
            .unwrap();
        placed_elsewhere(&relayed);
        delivered_at(&relayed, delivered);
        let taker = taker(&relayed);
        let sent_before = skills_execs(&relayed);
        let mut started = None;
        for _ in 0..4 {
            match taker.start_session(build_id(), start(), first()) {
                Err(WorkerError::Failed(why)) => panic!("the start failed: {why}"),
                Err(_) => relayed.ticks(1),
                Ok(id) => {
                    started = Some(id);
                    break;
                }
            }
        }
        relayed.ticks(4);
        assert!(started.is_some(), "the session started");
        assert_eq!(skills_execs(&relayed), sent_before);
        assert_eq!(relayed.relay_execs("launch"), 1);
        let folder = crate::factory::vims::relay::scripts::session_dir(session());
        let argv = super::launch_ends::launch_argv(&relayed, 1);
        assert!(
            argv.contains(&format!("--add-dir {folder}/skills")),
            "{argv}"
        );
    }

    #[test]
    fn a_relay_takeover_whose_reused_operation_cannot_be_read_is_stuck_once_its_attempts_are_used_up()
     {
        let relayed = Relayed::on(Rig::unstubbed());
        relayed
            .worker()
            .write(&run(), |v| {
                for entry in &mut v.workspaces {
                    entry.attempts.remove("skills");
                }
            })
            .unwrap();
        placed_elsewhere(&relayed);
        for _ in 0..400 {
            relayed
                .rig
                .fake
                .when("operation show", "op_skills", Reply::timeout());
            for key in 1..=3 {
                let listed = if key == 1 {
                    format!("[{DELIVERED}]")
                } else {
                    "[]".to_owned()
                };
                relayed.rig.fake.when(
                    "operation list",
                    &format!(":build:skills:{key}"),
                    Reply::ok(listed),
                );
            }
        }
        let taker = taker(&relayed);
        let sent_before = skills_execs(&relayed);
        let mut said = None;
        for _ in 0..8 {
            match taker.start_session(build_id(), start(), first()) {
                Err(WorkerError::Failed(why)) => {
                    said = Some(why);
                    break;
                }
                _ => relayed.ticks(1),
            }
        }
        let said = said.expect("the start failed");
        assert!(said.contains("its operation could not be read"), "{said}");
        assert!(said.contains("attempts are used up"), "{said}");
        assert_eq!(skills_execs(&relayed), sent_before);
        assert_eq!(relayed.relay_execs("launch"), 0);
    }

    #[test]
    fn a_relay_takeover_whose_lookup_of_another_key_keeps_failing_is_stuck_once_its_attempts_are_used_up()
     {
        let relayed = Relayed::on(Rig::unstubbed());
        relayed
            .worker()
            .write(&run(), |v| {
                for entry in &mut v.workspaces {
                    entry.attempts.remove("skills");
                }
            })
            .unwrap();
        placed_elsewhere(&relayed);
        for _ in 0..400 {
            relayed
                .rig
                .fake
                .when("operation list", ":build:skills:1", Reply::ok("[]"));
            for key in 2..=3 {
                relayed.rig.fake.when(
                    "operation list",
                    &format!(":build:skills:{key}"),
                    Reply::timeout(),
                );
            }
        }
        let taker = taker(&relayed);
        let sent_before = skills_execs(&relayed);
        let mut said = None;
        for _ in 0..8 {
            match taker.start_session(build_id(), start(), first()) {
                Err(WorkerError::Failed(why)) => {
                    said = Some(why);
                    break;
                }
                _ => relayed.ticks(1),
            }
        }
        let said = said.expect("the start failed");
        assert!(said.contains("could not be looked up"), "{said}");
        assert!(said.contains("attempts are used up"), "{said}");
        assert_eq!(skills_execs(&relayed), sent_before);
        assert_eq!(relayed.relay_execs("launch"), 0);
    }

    #[test]
    fn a_relay_takeover_reuses_the_delivery_the_placing_machine_sent() {
        takeover_after_a_finished_delivery(&[1]);
    }

    #[test]
    fn a_relay_takeover_reuses_a_delivery_the_placing_machine_sent_at_its_second_key() {
        takeover_after_a_finished_delivery(&[2]);
    }

    #[test]
    fn a_session_of_a_run_not_yet_launched_that_another_machine_starts_fails_and_sends_nothing() {
        let relayed = Relayed::new();
        let before = relayed.rig.calls_of("exec").len();
        placed_elsewhere(&relayed);
        let taker = taker(&relayed);
        let mut said = None;
        for _ in 0..4 {
            match taker.start_session(build_id(), start(), first()) {
                Err(WorkerError::Failed(why)) => {
                    said = Some(why);
                    break;
                }
                _ => relayed.ticks(1),
            }
        }
        let said = said.expect("the start failed");
        assert!(said.contains("placed by another machine"), "{said}");
        assert_eq!(relayed.rig.calls_of("exec").len(), before);
        assert_eq!(relayed.relay_execs("launch"), 0);
    }
}

mod results_once {
    use super::*;

    fn read(relay: &Arc<Relay>, relayed: &Relayed) -> (SessionState, u64, u64) {
        let view = relayed.view(relay);
        let turn = view.session_turn(session()).unwrap();
        (
            view.session_state(session()).unwrap(),
            turn.turn,
            turn.prompts,
        )
    }

    fn stored(relayed: &Relayed) -> foundry_proto::factory::HostSession {
        relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(session())
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_message_prompted_under_one_generation_and_stopped_under_the_next_is_read_once_by_the_new_holder()
     {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.append(&stopped("one done"));
        relayed.tick(&second, 3);
        assert_eq!(stored(&relayed).generation, 4);
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert_eq!(read(&second, &relayed), (SessionState::Idle, 1, 1));
        let reads = relayed.relay_execs("read");
        relayed.ticks(4);
        assert_eq!(relayed.relay_execs("read"), reads);
        assert_eq!(
            relayed.relay.standing(id),
            Some(crate::factory::vims::relay::owner::Standing::Overtaken)
        );
        relayed.tick(&second, 4);
        assert_eq!(read(&second, &relayed), (SessionState::Idle, 1, 1));
        assert_eq!(stored(&relayed).open.map(|open| open.n), Some(1));
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_result_read_before_a_restart_stays_message_one_after_it_and_is_read_no_more() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let offset = stored(&relayed).offset;
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(3, &restarted);
        worker.tidy();
        relayed.tick(&restarted, 4);
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert_eq!(read(&restarted, &relayed), (SessionState::Idle, 1, 1));
        assert_eq!(stored(&relayed).offset, offset);
        assert!(worker.turn(id, 2).is_err());
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_task_notification_quoting_a_marker_after_a_restart_is_no_factory_turn() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(3, &restarted);
        worker.tidy();
        relayed.append(
            &json!({"hook_event_name": "UserPromptSubmit", "marker": 2, "task_notification": true})
                .to_string(),
        );
        relayed.append(&stopped("a background agent's wake"));
        relayed.tick(&restarted, 4);
        assert_eq!(read(&restarted, &relayed).1, 1);
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert!(worker.turn(id, 2).is_err());
    }

    #[test]
    fn a_persons_prompt_and_its_stop_are_no_factory_turn_whichever_owner_reads_them() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &restarted);
        worker.tidy();
        relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        relayed.append(&stopped("DONE a person's turn"));
        relayed.tick(&restarted, 4);
        let (_, turn, prompts) = read(&restarted, &relayed);
        assert_eq!((turn, prompts), (1, 1));
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert!(worker.turn(id, 2).is_err());
    }

    #[test]
    fn a_stop_with_only_a_background_shell_at_work_is_read_once_by_the_new_holder() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &restarted);
        worker.tidy();
        relayed.append(
            &json!({
                "hook_event_name": "Stop",
                "last_assistant_message": "done, a server runs",
                "background_tasks": [{"id": "b1", "type": "shell", "status": "running"}],
            })
            .to_string(),
        );
        relayed.append(
            &json!({"hook_event_name": "UserPromptSubmit", "task_notification": true}).to_string(),
        );
        relayed.append(&stopped("the shell ended"));
        relayed.tick(&restarted, 6);
        assert_eq!(worker.turn(id, 1).unwrap().message, "done, a server runs");
        assert_eq!(read(&restarted, &relayed).1, 1);
        assert!(worker.turn(id, 2).is_err());
    }
}

mod gate_rest {
    use super::*;
    use crate::factory::vims::fake::real;

    fn idle(relayed: &Relayed) -> SessionId {
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(4);
        relayed.rig.on("pause", "{}");
        id
    }

    fn order(relayed: &Relayed) -> Vec<&'static str> {
        relayed
            .rig
            .fake
            .calls()
            .iter()
            .filter_map(|call| {
                let argv = call.argv();
                if call.command() == "pause" {
                    Some("pause")
                } else if argv.contains(&"foundry-relay-read".to_owned()) {
                    Some("read")
                } else if argv.contains(&"foundry-relay-capture".to_owned()) {
                    Some("capture")
                } else {
                    None
                }
            })
            .collect()
    }

    fn rested(relayed: &Relayed) {
        for _ in 0..12 {
            if relayed.worker().rest(build_id()).is_ok() {
                return;
            }
            relayed.ticks(1);
        }
        panic!("the build was never put at rest");
    }

    fn execs(relayed: &Relayed) -> usize {
        relayed.rig.calls_of("exec").len()
    }

    #[test]
    fn the_pause_waits_for_a_read_of_the_journal_and_a_capture_of_the_pane() {
        let relayed = Relayed::new();
        idle(&relayed);
        let first = relayed.worker().rest(build_id());
        assert!(
            matches!(first, Err(WorkerError::Unreachable(_))),
            "{first:?}"
        );
        assert!(relayed.rig.calls_of("pause").is_empty());
        rested(&relayed);
        let calls = order(&relayed);
        let pause = calls.iter().position(|call| *call == "pause").unwrap();
        let read = calls[..pause].iter().rposition(|call| *call == "read");
        let capture = calls[..pause].iter().rposition(|call| *call == "capture");
        assert!(read.is_some(), "{calls:?}");
        assert!(capture > read, "{calls:?}");
    }

    #[test]
    fn a_build_at_rest_for_its_gate_is_sent_to_read_and_woken_by_nothing() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        rested(&relayed);
        relayed
            .relay
            .with(id, |owner, _| {
                owner.send(2, "[foundry message 2] go on".to_owned(), None)
            })
            .unwrap();
        relayed.rig.on("start", "{}");
        let before = execs(&relayed);
        relayed.ticks(6);
        relayed.worker().tidy();
        relayed.ticks(6);
        relayed.append(&marked(2));
        relayed.append(&stopped("two done"));
        relayed.ticks(6);
        assert_eq!(execs(&relayed), before);
        assert!(relayed.rig.calls_of("start").is_empty());
    }

    #[test]
    fn a_restart_leaves_a_build_at_rest_for_its_gate_alone() {
        let relayed = Relayed::new();
        idle(&relayed);
        rested(&relayed);
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &restarted);
        worker.tidy();
        let before = execs(&relayed);
        relayed.tick(&restarted, 8);
        assert_eq!(execs(&relayed), before);
    }

    #[test]
    fn the_wake_ends_the_rest_and_the_session_is_sent_to_again() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        rested(&relayed);
        relayed
            .relay
            .with(id, |owner, _| {
                owner.send(2, "[foundry message 2] go on".to_owned(), None)
            })
            .unwrap();
        relayed.ticks(4);
        assert_eq!(relayed.relay_execs("send"), 1);
        relayed.rig.on("start", "{}");
        relayed.worker().wake(build_id()).unwrap();
        relayed.ticks(6);
        assert_eq!(relayed.relay_execs("send"), 2);
    }

    #[test]
    fn a_stop_on_a_workspace_that_is_not_running_wakes_nothing() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        relayed.rig.fake.on(
            "list",
            Reply::ok(real::list(&[(WS, "build", "asleep", "idle")])),
        );
        relayed.ticks(4);
        relayed
            .relay
            .with(id, |owner, _| {
                owner.send(2, "[foundry message 2] go on".to_owned(), None)
            })
            .unwrap();
        relayed.rig.on("start", "{}");
        relayed.worker().keep(build_id()).unwrap();
        relayed.ticks(8);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(relayed.relay_execs("send"), 1);
    }
}

mod hold {
    use super::*;
    use foundry_proto::factory::{FactoryBody, FactoryRecord, Keyboard, RunEvent};

    pub fn grip(relayed: &Relayed, keyboard: Keyboard) {
        relayed
            .relay
            .with(session(), |owner, ctx| owner.write_keyboard(ctx, keyboard))
            .unwrap();
    }

    pub fn idle(relayed: &Relayed) -> SessionId {
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(4);
        id
    }

    pub fn keyboard(relayed: &Relayed) -> Keyboard {
        relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(session())
            .unwrap()
            .unwrap()
            .keyboard
    }

    pub fn note(relayed: &Relayed, step: &str) {
        let mut store = relayed.rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version,
            body: FactoryBody::RunEvent(RunEvent {
                run: run(),
                generation: 3,
                ts: "2026-12-07T10:00:00.000Z".into(),
                ms: version,
                event: "step_changed".into(),
                data: json!({ "step": step }),
                cause: None,
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }

    pub fn view(relayed: &Relayed, relay: &Arc<Relay>) -> (SessionState, u64, bool) {
        let view = relayed.view(relay);
        let turn = view.session_turn(session()).unwrap();
        (
            view.session_state(session()).unwrap(),
            turn.turn,
            turn.question,
        )
    }

    fn excused(relayed: &Relayed) -> Vec<(u64, u64)> {
        HostWorker::host_place(&relayed.worker(), &run())
            .map(|place| place.excused)
            .unwrap_or_default()
    }

    fn wall(relayed: &Relayed, ms: u64) {
        relayed.rig.wall.store(ms, Ordering::SeqCst);
    }

    #[test]
    fn a_session_a_person_holds_is_sent_nothing() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        grip(&relayed, Keyboard::Person);
        let sends = relayed.relay_execs("send");
        let refused = relayed.worker().send(
            id,
            Message::new(format!("go on, read {BODY_PATH}"), "details".into()),
            None,
        );
        assert!(matches!(refused, Err(SendRefused::NotIdle)), "{refused:?}");
        relayed
            .relay
            .with(id, |owner, _| {
                owner.send(2, "[foundry message 2] go on".to_owned(), None)
            })
            .unwrap();
        relayed.ticks(6);
        assert_eq!(relayed.relay_execs("send"), sends);
    }

    #[test]
    fn a_persons_stop_is_not_read_as_a_factory_turn() {
        let relayed = Relayed::new();
        idle(&relayed);
        assert_eq!(
            view(&relayed, &relayed.relay),
            (SessionState::Idle, 1, false)
        );
        grip(&relayed, Keyboard::Person);
        relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        relayed.append(&stopped("a person's turn"));
        relayed.ticks(4);
        assert_eq!(
            view(&relayed, &relayed.relay),
            (SessionState::Working, 1, false)
        );
    }

    #[test]
    fn the_pass_is_handed_no_result_while_a_person_holds_the_session() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        assert!(relayed.worker().turn(id, 1).is_ok());
        grip(&relayed, Keyboard::Person);
        assert!(matches!(
            relayed.worker().turn(id, 1),
            Err(WorkerError::Unreachable(_))
        ));
    }

    #[test]
    fn no_gate_is_paused_while_a_person_holds_the_session() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.on("pause", "{}");
        grip(&relayed, Keyboard::Person);
        let execs = relayed.rig.calls_of("exec").len();
        for _ in 0..6 {
            assert!(relayed.worker().rest(build_id()).is_err());
            relayed.ticks(1);
        }
        assert!(relayed.rig.calls_of("pause").is_empty());
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
    }

    #[test]
    fn the_hold_is_an_excused_span_that_ends_when_the_factory_has_the_keyboard_back() {
        let relayed = Relayed::new();
        idle(&relayed);
        wall(&relayed, 100_000);
        grip(&relayed, Keyboard::Person);
        relayed.worker().tidy();
        wall(&relayed, 160_000);
        assert_eq!(excused(&relayed), [(100_000, 160_000)]);
        grip(&relayed, Keyboard::Factory);
        wall(&relayed, 200_000);
        relayed.worker().tidy();
        wall(&relayed, 900_000);
        assert_eq!(excused(&relayed), [(100_000, 200_000)]);
    }

    #[test]
    fn a_hand_back_reminder_whose_send_is_uncertain_closes_the_span_so_the_clock_runs() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        relayed.append(&stopped("a person's turn"));
        relayed.ticks(4);
        wall(&relayed, 100_000);
        grip(&relayed, Keyboard::Person);
        relayed.worker().tidy();
        wall(&relayed, 160_000);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        relayed.worker().tidy();
        wall(&relayed, 400_000);
        assert_eq!(excused(&relayed), [(100_000, 160_000)]);
    }
}

mod hand_back {
    use super::hold::{grip, idle, keyboard, note, view};
    use super::*;
    use foundry_proto::factory::Keyboard;

    fn never(relayed: &Relayed) {
        relayed.started();
        relayed.append(&marked(1));
        relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        relayed.append(&stopped("a person's turn"));
        relayed.ticks(4);
    }

    fn settle(relayed: &Relayed, relay: &Arc<Relay>, worker: &VimsWorker<'_>) {
        for _ in 0..4 {
            worker.tidy();
            relayed.tick(relay, 2);
        }
    }

    fn reminders(relayed: &Relayed) -> usize {
        relayed
            .kept()
            .typed
            .iter()
            .filter(|line| line.contains(crate::factory::messages::RESULT_LINE_REMINDER))
            .count()
    }

    #[test]
    fn a_target_whose_result_was_acted_on_writes_the_factory_keyboard_at_once() {
        let relayed = Relayed::new();
        idle(&relayed);
        note(&relayed, "turn-read 1");
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        let sends = relayed.relay_execs("send");
        settle(&relayed, &relayed.relay, &relayed.worker());
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
        assert_eq!(relayed.relay_execs("send"), sends);
    }

    #[test]
    fn a_target_result_not_acted_on_is_shown_to_the_pass_and_the_keyboard_waits_for_it() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        let sends = relayed.relay_execs("send");
        settle(&relayed, &relayed.relay, &relayed.worker());
        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });
        assert_eq!(
            view(&relayed, &relayed.relay),
            (SessionState::Idle, 1, false)
        );
        assert_eq!(relayed.worker().turn(id, 1).unwrap().message, "one done");
        assert_eq!(relayed.relay_execs("send"), sends);
        note(&relayed, "turn-read 1");
        settle(&relayed, &relayed.relay, &relayed.worker());
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
        assert_eq!(relayed.relay_execs("send"), sends);
    }

    #[test]
    fn nothing_is_done_for_a_hand_back_until_the_session_is_idle() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(4);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        let sends = relayed.relay_execs("send");
        settle(&relayed, &relayed.relay, &relayed.worker());
        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });
        assert_eq!(relayed.relay_execs("send"), sends);
        assert_eq!(
            view(&relayed, &relayed.relay),
            (SessionState::Working, 0, false)
        );
    }

    #[test]
    fn a_target_with_no_result_gets_p2s_reminder_once_and_then_the_factory_keyboard() {
        let relayed = Relayed::new();
        never(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        settle(&relayed, &relayed.relay, &relayed.worker());
        assert_eq!(reminders(&relayed), 1, "{:?}", relayed.kept());
        assert!(
            relayed
                .kept()
                .typed
                .last()
                .unwrap()
                .ends_with(" [foundry message 2]")
        );
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        settle(&relayed, &relayed.relay, &relayed.worker());
        assert_eq!(reminders(&relayed), 1);
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
    }

    #[test]
    fn a_new_holder_runs_the_stored_hand_back_and_the_reminder_is_sent_once() {
        let relayed = Relayed::new();
        never(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        settle(&relayed, &second, &worker);
        assert_eq!(reminders(&relayed), 1, "{:?}", relayed.kept());
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
        let third = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let again = relayed.worker_at(5, &third);
        settle(&relayed, &third, &again);
        assert_eq!(reminders(&relayed), 1);
    }
}

mod hand_back_detach {
    use super::hold::{idle, keyboard, note, view};
    use super::*;
    use foundry_proto::factory::Keyboard;

    fn settle(relayed: &Relayed) {
        let worker = relayed.worker();
        for _ in 0..4 {
            worker.tidy();
            relayed.tick(&relayed.relay, 2);
        }
    }

    fn reminders(relayed: &Relayed) -> usize {
        relayed
            .kept()
            .typed
            .iter()
            .filter(|line| line.contains(crate::factory::messages::RESULT_LINE_REMINDER))
            .count()
    }

    fn handed_back_while_detaching(relayed: &Relayed) {
        relayed.relay.take_over(session()).unwrap();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(json!({"id": "op_detach", "status": "running"}).to_string()),
        );
        relayed.relay.hand_back(session()).unwrap();
    }

    fn detach_exits(relayed: &Relayed, code: i32) {
        relayed.rig.fake.when(
            "operation show",
            "op_detach",
            Reply::ok(
                json!({"id": "op_detach", "status": "succeeded", "exitCode": code}).to_string(),
            ),
        );
    }

    #[test]
    fn a_hand_back_whose_detach_is_running_gets_no_reminder_until_the_detach_exits_zero() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.append(r#"{"hook_event_name":"UserPromptSubmit"}"#);
        relayed.append(&stopped("a person's turn"));
        relayed.ticks(4);
        handed_back_while_detaching(&relayed);
        let sends = relayed.relay_execs("send");

        settle(&relayed);

        assert_eq!(reminders(&relayed), 0, "{:?}", relayed.kept());
        assert_eq!(relayed.relay_execs("send"), sends);
        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });

        detach_exits(&relayed, 0);
        settle(&relayed);

        assert_eq!(reminders(&relayed), 1, "{:?}", relayed.kept());
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
    }

    #[test]
    fn a_hand_back_whose_detach_is_running_shows_no_result_until_the_detach_exits_zero() {
        let relayed = Relayed::new();
        idle(&relayed);
        handed_back_while_detaching(&relayed);

        settle(&relayed);

        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });
        assert_eq!(view(&relayed, &relayed.relay).0, SessionState::Working);

        detach_exits(&relayed, 0);
        settle(&relayed);

        assert_eq!(
            view(&relayed, &relayed.relay),
            (SessionState::Idle, 1, false)
        );
    }

    #[test]
    fn a_hand_back_whose_turn_was_already_read_keeps_handing_back_until_the_detach_exits_zero() {
        let relayed = Relayed::new();
        idle(&relayed);
        note(&relayed, "turn-read 1");
        handed_back_while_detaching(&relayed);

        settle(&relayed);

        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });

        detach_exits(&relayed, 0);
        settle(&relayed);

        assert_eq!(keyboard(&relayed), Keyboard::Factory);
    }

    #[test]
    fn the_pass_is_handed_no_turn_and_sends_nothing_while_the_detach_runs() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        handed_back_while_detaching(&relayed);
        settle(&relayed);
        let worker = relayed.worker();

        assert!(matches!(
            worker.turn(id, 1),
            Err(WorkerError::Unreachable(_))
        ));
        let asked = worker.send(id, crate::factory::messages::reminder(), Some(1));
        assert!(matches!(asked, Err(SendRefused::NotIdle)), "{asked:?}");

        detach_exits(&relayed, 0);
        settle(&relayed);

        assert!(relayed.worker().turn(id, 1).is_ok());
    }
}

mod hand_back_without_a_result_line {
    use super::hold::{grip, idle, keyboard};
    use super::*;
    use foundry_proto::factory::Keyboard;

    #[test]
    fn a_written_result_with_no_result_line_gets_the_passs_one_reminder_and_the_factory_keyboard() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        relayed.worker().tidy();
        relayed.ticks(4);
        let worker = relayed.worker();
        let asked = worker.send(id, crate::factory::messages::reminder(), Some(1));
        assert!(
            matches!(asked, Err(SendRefused::Failed { .. })),
            "{asked:?}"
        );
        relayed.ticks(4);
        worker.tidy();
        relayed.ticks(4);
        let kept = relayed.kept();
        let reminders = kept
            .typed
            .iter()
            .filter(|line| line.contains(crate::factory::messages::RESULT_LINE_REMINDER))
            .count();
        assert_eq!(reminders, 1, "{kept:?}");
        assert!(
            kept.typed.last().unwrap().ends_with(" [foundry message 2]"),
            "{kept:?}"
        );
        assert_eq!(keyboard(&relayed), Keyboard::Factory);
        assert_eq!(
            worker.send(id, crate::factory::messages::reminder(), Some(1)),
            Err(SendRefused::CountRose { now: 2 })
        );
    }

    #[test]
    fn any_other_message_is_still_refused_while_the_keyboard_is_being_handed_back() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        relayed.worker().tidy();
        relayed.ticks(2);
        let other = relayed.worker().send(
            id,
            Message::new(format!("go on, read {BODY_PATH}"), "details".into()),
            Some(1),
        );
        assert!(matches!(other, Err(SendRefused::NotIdle)), "{other:?}");
    }
}

mod durable_sends {
    use super::*;

    fn message() -> Message {
        Message::new(
            "Fix the gate. Read ".to_owned() + BODY_PATH,
            "details".into(),
        )
    }

    fn one_done(relayed: &Relayed) -> SessionId {
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        id
    }

    #[test]
    fn a_send_queued_and_not_typed_is_not_acknowledged() {
        let relayed = Relayed::new();
        let id = one_done(&relayed);
        let worker = relayed.worker();
        let first = worker.send(id, message(), Some(1));
        assert!(
            matches!(first, Err(SendRefused::Failed { .. })),
            "{first:?}"
        );
        let again = worker.send(id, message(), Some(1));
        assert!(
            matches!(again, Err(SendRefused::Failed { .. })),
            "{again:?}"
        );
        relayed.ticks(4);
        assert_eq!(
            worker.send(id, message(), Some(1)),
            Err(SendRefused::CountRose { now: 2 })
        );
        assert_eq!(relayed.kept().typed.len(), 2);
    }

    #[test]
    fn a_send_lost_with_its_owner_before_any_tick_is_typed_once_when_the_pass_asks_again() {
        let relayed = Relayed::new();
        let id = one_done(&relayed);
        let asked = relayed.worker().send(id, message(), Some(1));
        assert!(
            matches!(asked, Err(SendRefused::Failed { .. })),
            "{asked:?}"
        );
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.tick(&second, 3);
        assert_eq!(relayed.kept().typed.len(), 1);
        let again = worker.send(id, message(), Some(1));
        assert!(
            matches!(again, Err(SendRefused::Failed { .. })),
            "{again:?}"
        );
        relayed.tick(&second, 3);
        let kept = relayed.kept();
        assert_eq!(kept.typed.len(), 2, "{kept:?}");
        assert_eq!(relayed.relay_execs("send"), 2);
        assert_eq!(
            worker.send(id, message(), Some(1)),
            Err(SendRefused::CountRose { now: 2 })
        );
        relayed.tick(&second, 3);
        assert_eq!(relayed.kept().typed.len(), 2);
    }

    #[test]
    fn message_one_lost_with_its_owner_after_the_launch_is_typed_once_by_the_passs_resend() {
        let relayed = Relayed::new();
        let id = relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(2);
        assert_eq!(relayed.kept().launches, 1);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.append(START);
        relayed.tick(&second, 3);
        assert!(relayed.kept().typed.is_empty());
        assert_eq!(
            super::hold::view(&relayed, &second),
            (SessionState::Idle, 0, false)
        );
        let resent = worker.send(id, first(), Some(0));
        assert!(
            matches!(resent, Err(SendRefused::Failed { .. })),
            "{resent:?}"
        );
        relayed.tick(&second, 3);
        let kept = relayed.kept();
        assert_eq!(kept.typed.len(), 1, "{kept:?}");
        assert_eq!(
            kept.bodies.get(&1).map(String::as_str),
            Some("the whole brief")
        );
        assert_eq!(
            worker.send(id, first(), Some(0)),
            Err(SendRefused::CountRose { now: 1 })
        );
    }
}

mod rest_asleep {
    use super::hold::idle;
    use super::*;
    use crate::factory::vims::relay::schedule::Gate;

    fn asleep(relayed: &Relayed) {
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
    }

    fn read(relayed: &Relayed) {
        super::hold::note(relayed, "turn-read 1");
    }

    #[test]
    fn a_build_that_falls_asleep_idle_with_its_result_read_is_gated_with_no_pause_sent() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        relayed.rig.on("pause", "{}");
        read(&relayed);
        asleep(&relayed);
        let execs = relayed.rig.calls_of("exec").len();
        let rested = relayed.worker().rest(build_id());
        assert!(rested.is_ok(), "{rested:?}");
        assert!(relayed.rig.calls_of("pause").is_empty());
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        let gate = relayed.relay.with(id, |owner, _| owner.gate()).unwrap();
        assert_ne!(gate, Gate::Building);
        relayed.worker().tidy();
        relayed.rig.on("start", "{}");
        relayed.ticks(6);
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert!(relayed.rig.calls_of("start").is_empty());
    }

    #[test]
    fn a_build_asleep_idle_before_its_result_was_read_is_not_taken_as_at_rest() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        relayed.rig.on("pause", "{}");
        asleep(&relayed);
        let rested = relayed.worker().rest(build_id());
        assert!(
            matches!(rested, Err(WorkerError::Unreachable(_))),
            "{rested:?}"
        );
        assert!(relayed.rig.calls_of("pause").is_empty());
        let gate = relayed.relay.with(id, |owner, _| owner.gate()).unwrap();
        assert_ne!(gate, Gate::Paused);
    }
}

mod markers {
    use super::*;

    fn build_line() -> Message {
        Message::new(
            format!("/factory-build original-solutions/foundry#7 {BODY_PATH}"),
            "the whole brief".into(),
        )
    }

    #[test]
    fn message_one_is_typed_as_the_factory_build_line_naming_its_body_file() {
        let relayed = Relayed::new();
        relayed
            .worker()
            .start_session(build_id(), start(), build_line())
            .unwrap();
        relayed.ticks(4);
        relayed.append(START);
        relayed.ticks(4);
        let kept = relayed.kept();
        let folder = crate::factory::vims::relay::scripts::session_dir(session());
        assert_eq!(
            kept.typed,
            vec![format!(
                "/factory-build original-solutions/foundry#7 {folder}/body-1"
            )]
        );
    }

    #[test]
    fn a_later_send_with_a_body_names_its_body_file_and_carries_no_marker_prefix() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let _ = relayed.worker().send(
            id,
            Message::new(format!("Fix it. Read {BODY_PATH}"), "details".into()),
            Some(1),
        );
        relayed.ticks(2);
        let typed = relayed.kept().typed;
        let folder = crate::factory::vims::relay::scripts::session_dir(session());
        assert_eq!(typed[1], format!("Fix it. Read {folder}/body-2"));
    }

    #[test]
    fn a_line_with_no_body_ends_with_its_marker() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let _ = relayed
            .worker()
            .send(id, crate::factory::messages::reminder(), Some(1));
        relayed.ticks(2);
        let typed = relayed.kept().typed;
        assert_eq!(
            typed[1],
            format!(
                "{} [foundry message 2]",
                crate::factory::messages::RESULT_LINE_REMINDER
            )
        );
    }
}

mod secrets {
    use super::*;

    fn worker_hiding<'a>(
        relayed: &'a Relayed,
        hide: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> VimsWorker<'a> {
        VimsWorker::read(
            Some(relayed.rig.spy.clone()),
            relayed.rig.state.clone(),
            &relayed.rig.store,
            &AlwaysHeld(3),
            &relayed.rig.hub,
            Scope {
                hide: Arc::new(hide),
                ..Rig::scope()
            },
        )
        .unwrap()
        .with_skills(relayed.rig.skills.clone())
        .with_wall(relayed.rig.wall())
        .with_relay(relayed.relay.clone())
    }

    fn unreadable(_: &str) -> String {
        crate::secrets::HIDDEN_UNREADABLE.to_owned()
    }

    fn secret_message() -> Message {
        Message::new(
            format!("Fix the gate. Read {BODY_PATH} hunter2-known"),
            "make failed with hunter2-known".into(),
        )
    }

    fn one_done(relayed: &Relayed) -> SessionId {
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        id
    }

    #[test]
    fn a_first_message_holding_a_secret_the_machine_knows_is_typed_and_written_with_it_hidden() {
        let relayed = Relayed::new();
        relayed
            .worker()
            .start_session(
                build_id(),
                start(),
                Message::new(
                    format!("Build issue 7. Read {BODY_PATH} hunter2-known"),
                    "the brief says hunter2-known".into(),
                ),
            )
            .unwrap();
        relayed.ticks(4);
        relayed.append(START);
        relayed.ticks(4);
        let kept = relayed.kept();
        assert_eq!(kept.typed.len(), 1, "{kept:?}");
        assert!(
            kept.typed[0].starts_with("Build issue 7. Read "),
            "{kept:?}"
        );
        assert!(!kept.typed[0].contains("hunter2-known"), "{kept:?}");
        let body = kept.bodies.get(&1).expect("body 1");
        assert!(body.contains("the brief says"), "{body}");
        assert!(!body.contains("hunter2-known"), "{body}");
    }

    #[test]
    fn a_send_holding_a_secret_the_machine_knows_is_typed_and_written_with_it_hidden() {
        let relayed = Relayed::new();
        let id = one_done(&relayed);
        let queued = relayed.worker().send(id, secret_message(), Some(1));
        assert!(
            matches!(queued, Err(SendRefused::Failed { .. })),
            "{queued:?}"
        );
        relayed.ticks(2);
        let kept = relayed.kept();
        assert_eq!(kept.typed.len(), 2, "{kept:?}");
        assert!(kept.typed[1].starts_with("Fix the gate. Read "), "{kept:?}");
        assert!(!kept.typed[1].contains("hunter2-known"), "{kept:?}");
        let body = kept.bodies.get(&2).expect("body 2");
        assert!(body.contains("make failed with"), "{body}");
        assert!(!body.contains("hunter2-known"), "{body}");
    }

    #[test]
    fn a_turn_is_handed_to_the_run_with_what_the_comment_rule_hides_hidden() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped(
            "pushed with token ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC",
        ));
        relayed.ticks(2);
        let text = relayed.worker().turn(id, 1).unwrap();
        assert!(text.message.contains("pushed with token"), "{text:?}");
        assert!(
            !text
                .message
                .contains("ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC"),
            "{text:?}"
        );
    }

    #[test]
    fn a_session_is_not_started_while_the_secret_store_cannot_be_read() {
        let relayed = Relayed::new();
        let Err(WorkerError::Failed(said)) =
            worker_hiding(&relayed, unreadable).start_session(build_id(), start(), first())
        else {
            panic!("a session whose first message cannot be hidden is not started");
        };
        assert!(said.contains("secret"), "{said}");
        relayed.ticks(4);
        assert!(!relayed.relay.owns(session()));
        assert_eq!(relayed.relay_execs("launch"), 0);
        assert_eq!(relayed.relay_execs("send"), 0);
    }

    #[test]
    fn a_send_is_refused_while_the_secret_store_cannot_be_read_and_nothing_is_typed() {
        let relayed = Relayed::new();
        let id = one_done(&relayed);
        assert_eq!(
            worker_hiding(&relayed, unreadable).send(id, secret_message(), Some(1)),
            Err(SendRefused::SecretsUnreadable)
        );
        relayed.ticks(3);
        assert_eq!(relayed.kept().typed.len(), 1);
        assert_eq!(
            relayed.relay.with(id, |owner, _| owner.send_waiting()),
            Some(false)
        );
    }
}

mod sends_held {
    use super::*;

    fn message(line: &str) -> Message {
        Message::new(format!("{line} Read {BODY_PATH}"), "details".into())
    }

    #[test]
    fn a_send_while_the_last_message_is_still_at_work_is_refused_not_idle_and_queues_nothing() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        assert_eq!(
            relayed.worker().send(id, message("Fix the gate."), Some(1)),
            Err(SendRefused::NotIdle)
        );
        assert_eq!(
            relayed.relay.with(id, |owner, _| owner.send_waiting()),
            Some(false)
        );
        relayed.append(&stopped("one done"));
        relayed.ticks(3);
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_send_before_a_new_owner_has_settled_queues_nothing_and_keeps_the_count() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        let asked = worker.send(id, message("Fix the gate."), Some(1));
        assert!(
            matches!(asked, Err(SendRefused::Failed { prompts: None, .. })),
            "{asked:?}"
        );
        assert_eq!(
            second.with(id, |owner, _| owner.send_waiting()),
            Some(false)
        );
        relayed.tick(&second, 3);
        assert_eq!(second.with(id, |owner, _| owner.sent()), Some(Some(1)));
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_message_whose_send_failed_is_answered_with_why() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-send",
            Reply::ok(json!({"id": "op_send", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        relayed.rig.fake.when(
            "operation logs",
            "op_send",
            Reply::ok("the body file could not be written\n".to_owned()),
        );
        let worker = relayed.worker();
        let queued = worker.send(id, message("Fix the gate."), Some(1));
        assert!(
            matches!(queued, Err(SendRefused::Failed { .. })),
            "{queued:?}"
        );
        relayed.ticks(2);
        match worker.send(id, message("Fix the gate."), Some(1)) {
            Err(SendRefused::Failed {
                reason,
                prompts: Some(1),
            }) => assert!(
                reason.contains("the body file could not be written"),
                "{reason}"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_send_while_this_machines_relay_holds_no_owner_yet_is_a_failure_to_retry() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let asked = relayed
            .worker_at(4, &second)
            .send(id, message("Fix the gate."), Some(1));
        assert!(
            matches!(asked, Err(SendRefused::Failed { prompts: None, .. })),
            "{asked:?}"
        );
    }

    #[test]
    fn a_send_to_a_session_never_started_is_no_such_session() {
        let relayed = Relayed::new();
        assert_eq!(
            relayed
                .worker()
                .send(session(), message("Fix the gate."), Some(0)),
            Err(SendRefused::NoSuchSession)
        );
    }

    #[test]
    fn a_send_after_its_owner_was_overtaken_is_a_failure_to_retry() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-send",
            Reply::ok(json!({"id": "op_send", "status": "succeeded", "exitCode": 3}).to_string()),
        );
        relayed
            .rig
            .fake
            .when("operation logs", "op_send", Reply::ok(""));
        let worker = relayed.worker();
        let queued = worker.send(id, message("Fix the gate."), Some(1));
        assert!(
            matches!(queued, Err(SendRefused::Failed { .. })),
            "{queued:?}"
        );
        relayed.ticks(2);
        assert!(!relayed.relay.owns(id));
        let asked = worker.send(id, message("Fix the gate."), Some(1));
        assert!(
            matches!(asked, Err(SendRefused::Failed { prompts: None, .. })),
            "{asked:?}"
        );
    }

    #[test]
    fn another_message_asked_while_one_is_queued_is_refused_not_idle() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(4);
        let worker = relayed.worker();
        let queued = worker.send(id, message("Fix the gate."), Some(1));
        assert!(
            matches!(queued, Err(SendRefused::Failed { .. })),
            "{queued:?}"
        );
        assert_eq!(
            worker.send(id, message("Answer the review."), Some(1)),
            Err(SendRefused::NotIdle)
        );
        relayed.ticks(4);
        let kept = relayed.kept();
        assert_eq!(kept.typed.len(), 2, "{kept:?}");
        assert!(kept.typed[1].starts_with("Fix the gate."), "{kept:?}");
        assert_eq!(
            worker.send(id, message("Fix the gate."), Some(1)),
            Err(SendRefused::CountRose { now: 2 })
        );
    }
}

mod reowned_unlaunched {
    use super::*;

    #[test]
    fn a_session_reowned_before_its_launch_went_reads_as_gone_and_the_next_start_launches_it() {
        let relayed = Relayed::new();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-launch",
            Reply::refused("forbidden", "the member's limit is reached"),
        );
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(2);
        assert_eq!(relayed.kept().launches, 0);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        assert!(second.owns(session()), "tidy took the session again");
        relayed.tick(&second, 5);
        assert_eq!(second.with(session(), |owner, _| owner.gone()), Some(true));
        worker.start_session(build_id(), start(), first()).unwrap();
        relayed.tick(&second, 12);
        assert_eq!(relayed.kept().launches, 1);
    }
}

mod ending {
    use super::*;

    #[test]
    fn a_session_ended_is_not_started_again_nor_sent_to() {
        let relayed = Relayed::new();
        let id = relayed.started();
        end_sessions(&relayed.worker());
        relayed.ticks(4);
        assert_eq!(relayed.relay_execs("kill"), 1);
        for _ in 0..3 {
            assert!(matches!(
                relayed.worker().start_session(build_id(), start(), first()),
                Err(WorkerError::Failed(_))
            ));
            relayed.ticks(6);
        }
        assert_eq!(relayed.relay_execs("launch"), 1);
        assert_eq!(
            relayed.worker().send(id, first(), Some(1)),
            Err(SendRefused::NoSuchSession)
        );
        relayed.worker().end_sessions(build_id()).unwrap();
        relayed.ticks(4);
        assert_eq!(relayed.relay_execs("kill"), 1);
    }

    #[test]
    fn an_end_asked_before_the_relay_holds_the_session_waits_until_it_does() {
        let relayed = Relayed::new();
        relayed.started();
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        assert!(matches!(
            worker.end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert_eq!(relayed.relay_execs("kill"), 0);
        worker.tidy();
        relayed.tick(&second, 5);
        end_sessions(&worker);
        assert_eq!(relayed.relay_execs("kill"), 1);
    }

    #[test]
    fn an_end_of_a_build_at_rest_whose_relay_restarted_kills_it() {
        let relayed = Relayed::new();
        relayed.started();
        relayed
            .worker()
            .owe(&run(), relayed.rig.entry(), &Step::Pause(1))
            .unwrap();
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.tick(&second, 5);
        assert_eq!(
            second.with(session(), |owner, _| owner.gate()),
            Some(crate::factory::vims::relay::schedule::Gate::Paused)
        );
        assert!(matches!(
            worker.end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        end_sessions(&worker);
        assert_eq!(relayed.relay_execs("kill"), 1);
    }

    #[test]
    fn an_end_whose_owner_was_overtaken_waits_until_a_newer_holder_owns_the_session() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-kill",
            Reply::ok(r#"{"id":"op_kill","status":"succeeded","exitCode":3}"#.to_owned()),
        );
        relayed
            .rig
            .fake
            .when("operation logs", "op_kill", Reply::ok(""));
        assert!(matches!(
            relayed.worker().end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert!(!relayed.relay.owns(id));
        assert!(matches!(
            relayed.worker().end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert!(
            !relayed
                .rig
                .entry()
                .attempts
                .keys()
                .any(|key| key.starts_with("end-turn")),
            "no end is recorded before a kill is done"
        );
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.tick(&second, 5);
        end_sessions(&worker);
        assert_eq!(relayed.relay_execs("kill"), 2);
        assert!(matches!(
            worker.start_session(build_id(), start(), first()),
            Err(WorkerError::Failed(_))
        ));
    }

    fn end_turns(relayed: &Relayed) -> usize {
        relayed
            .rig
            .entry()
            .attempts
            .keys()
            .filter(|key| key.starts_with("end-turn"))
            .count()
    }

    #[test]
    fn a_kill_that_fails_records_no_end_and_the_next_end_kills_under_the_next_attempt() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-kill",
            Reply::ok(r#"{"id":"op_kill","status":"succeeded","exitCode":1}"#.to_owned()),
        );
        relayed.rig.fake.when(
            "operation logs",
            "op_kill",
            Reply::ok("the tmux session could not be killed\n"),
        );
        let Err(WorkerError::Failed(why)) = relayed.worker().end_sessions(build_id()) else {
            panic!("a kill that failed is a failed end");
        };
        assert!(why.contains("could not be killed"), "{why}");
        assert_eq!(end_turns(&relayed), 0);
        end_sessions(&relayed.worker());
        let keys: Vec<String> = relayed
            .rig
            .calls_of("exec")
            .iter()
            .filter_map(|call| call.key().map(str::to_owned))
            .filter(|key| key.contains(":kill:"))
            .collect();
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(keys[0].ends_with(":1"), "{keys:?}");
        assert!(keys[1].ends_with(":2"), "{keys:?}");
        assert_eq!(end_turns(&relayed), 1);
    }

    #[test]
    fn a_kill_whose_answer_is_lost_records_no_end_until_its_operation_is_read() {
        let relayed = Relayed::new();
        relayed.started();
        relayed.rig.fake.lose("foundry-relay-kill");
        assert!(matches!(
            relayed.worker().end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert_eq!(end_turns(&relayed), 0);
        relayed.worker().end_sessions(build_id()).unwrap();
        assert_eq!(relayed.relay_execs("kill"), 1);
        assert_eq!(end_turns(&relayed), 1);
    }

    #[test]
    fn an_end_of_a_session_never_started_ends_nothing() {
        let relayed = Relayed::new();
        relayed.worker().end_sessions(build_id()).unwrap();
        relayed.ticks(2);
        assert_eq!(relayed.relay_execs("kill"), 0);
    }
}

mod hand_back_rest {
    use super::hold::{grip, idle, keyboard};
    use super::*;
    use crate::factory::vims::relay::schedule::Gate;
    use foundry_proto::factory::Keyboard;

    #[test]
    fn a_build_whose_keyboard_is_being_handed_back_is_not_paused_for_its_gate() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.on("pause", "{}");
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        for _ in 0..4 {
            assert!(matches!(
                relayed.worker().rest(build_id()),
                Err(WorkerError::Unreachable(_))
            ));
            relayed.ticks(1);
        }
        assert!(relayed.rig.calls_of("pause").is_empty());
        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });
    }

    #[test]
    fn a_build_at_rest_whose_keyboard_is_being_handed_back_keeps_its_gate_open() {
        let relayed = Relayed::new();
        idle(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        let worker = relayed.worker();
        worker
            .owe(&run(), relayed.rig.entry(), &Step::Pause(1))
            .unwrap();
        worker.tidy();
        relayed.ticks(2);
        assert_eq!(keyboard(&relayed), Keyboard::HandingBack { target: 1 });
        assert_ne!(
            relayed.relay.with(session(), |owner, _| owner.gate()),
            Some(Gate::Paused)
        );
    }
}

mod vims_token {
    use super::*;
    use crate::factory::messages::{self, host_token_sentence, token_sentence};

    fn launch() -> Message {
        messages::launch("acme/widgets", 7.into(), "tomkaczocha", None, BODY_PATH)
    }

    fn says_vims(body: &str) {
        assert!(
            body.contains(&host_token_sentence(HostKind::Vims, "tomkaczocha")),
            "{body}"
        );
        assert!(!body.contains(&token_sentence("tomkaczocha")), "{body}");
    }

    #[test]
    fn the_first_message_says_the_token_is_vimss() {
        let relayed = Relayed::new();
        relayed
            .worker()
            .start_session(build_id(), start(), launch())
            .unwrap();
        relayed.ticks(4);
        relayed.append(START);
        relayed.ticks(4);
        says_vims(relayed.kept().bodies.get(&1).expect("body 1"));
    }

    #[test]
    fn the_first_message_names_the_login_the_worker_acts_as_whatever_the_start_says() {
        let relayed = Relayed::new();
        let start = FactoryStart {
            login: "octo-bot".into(),
            ..start()
        };
        relayed
            .worker()
            .start_session(build_id(), start, launch())
            .unwrap();
        relayed.ticks(4);
        relayed.append(START);
        relayed.ticks(4);
        says_vims(relayed.kept().bodies.get(&1).expect("body 1"));
    }

    #[test]
    fn a_first_message_resent_after_its_owner_was_lost_says_the_token_is_vimss() {
        let relayed = Relayed::new();
        let id = relayed
            .worker()
            .start_session(build_id(), start(), launch())
            .unwrap();
        relayed.ticks(2);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.append(START);
        relayed.tick(&second, 3);
        assert!(relayed.kept().typed.is_empty());
        let resent = worker.send(id, launch(), Some(0));
        assert!(
            matches!(resent, Err(SendRefused::Failed { .. })),
            "{resent:?}"
        );
        relayed.tick(&second, 3);
        let kept = relayed.kept();
        assert_eq!(kept.typed.len(), 1, "{kept:?}");
        says_vims(kept.bodies.get(&1).expect("body 1"));
    }

    #[test]
    fn a_first_message_asked_again_while_queued_is_the_queued_one() {
        let relayed = Relayed::new();
        let id = relayed
            .worker()
            .start_session(build_id(), start(), launch())
            .unwrap();
        let again = relayed.worker().send(id, launch(), Some(0));
        assert!(
            matches!(again, Err(SendRefused::Failed { .. })),
            "{again:?}"
        );
    }
}

mod typed_send_step {
    use super::hold::{grip, idle, keyboard, note};
    use super::*;
    use crate::factory::ledger::steps::send_forms::{ACCEPTED, LENIENT, REJECTED};
    use foundry_proto::factory::Keyboard;

    fn keyboard_after(text: &str) -> Keyboard {
        let relayed = Relayed::new();
        idle(&relayed);
        note(&relayed, text);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        for _ in 0..4 {
            relayed.worker().tidy();
            relayed.tick(&relayed.relay, 2);
        }
        keyboard(&relayed)
    }

    #[test]
    fn an_accepted_turn_read_step_of_the_target_or_later_hands_the_keyboard_to_the_factory() {
        let rows: Vec<&str> = ACCEPTED
            .iter()
            .chain(LENIENT)
            .filter(|(name, _)| *name == "TurnRead")
            .map(|(_, text)| *text)
            .collect();
        assert!(!rows.is_empty());
        for text in rows {
            let n: u64 = text.split_once(' ').unwrap().1.parse().unwrap();
            let expected = if n >= 1 {
                Keyboard::Factory
            } else {
                Keyboard::HandingBack { target: 1 }
            };
            assert_eq!(keyboard_after(text), expected, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_turn_read_step_leaves_the_hand_back_waiting() {
        for (name, text) in REJECTED {
            if *name == "TurnRead" {
                let waiting = Keyboard::HandingBack { target: 1 };
                assert_eq!(keyboard_after(text), waiting, "{text:?}");
            }
        }
    }
}

mod never_recorded {
    use super::*;
    use foundry_proto::factory::{FactoryBody, FactoryRecord, HostSession};

    pub fn record(relayed: &Relayed, task: SessionTask) {
        let mut store = relayed.rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version,
            body: FactoryBody::HostSession(HostSession {
                session: session(),
                generation: 3,
                owner: me(),
                workspace: build_id(),
                project: project(),
                task,
                state: SessionState::Working,
                since: None,
                offset: 0,
                prompts: 0,
                steps: Default::default(),
                sent: None,
                acted: None,
                keyboard: Default::default(),
                open: None,
                power: Power::Running,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: None,
                attempts: Default::default(),
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }

    #[test]
    fn a_session_with_no_owner_and_no_record_is_not_listed() {
        let relayed = Relayed::new();
        let view = relayed.view(&relayed.relay);
        assert_eq!(view.session_of(build_id()), None);
        assert!(view.session_turn(session()).is_none());
        assert_eq!(view.session_state(session()), None);
    }

    #[test]
    fn a_session_with_no_owner_and_a_record_of_another_task_is_not_listed() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Manual);
        let view = relayed.view(&relayed.relay);
        assert_eq!(view.session_of(build_id()), None);
        assert!(view.session_turn(session()).is_none());
    }

    #[test]
    fn a_session_with_no_owner_and_a_record_of_this_run_reads_as_unreachable_at_turn_zero() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        let view = relayed.view(&relayed.relay);
        assert!(view.session_of(build_id()).is_some());
        assert_eq!(
            view.session_state(session()),
            Some(SessionState::Unreachable)
        );
        assert_eq!(view.session_turn(session()).unwrap().turn, 0);
    }

    #[test]
    fn a_session_with_no_owner_whose_record_cannot_be_read_reads_as_unreachable_at_turn_zero() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        let changed = rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "UPDATE factory_records SET record = 'not json' WHERE kind = 'host_session'",
                [],
            )
            .unwrap();
        assert_eq!(changed, 1);
        assert!(
            relayed
                .rig
                .store
                .lock()
                .unwrap()
                .newest_host_session(session())
                .is_err()
        );
        let view = relayed.view(&relayed.relay);
        assert!(view.session_of(build_id()).is_some());
        assert_eq!(
            view.session_state(session()),
            Some(SessionState::Unreachable)
        );
        assert_eq!(view.session_turn(session()).unwrap().turn, 0);
    }

    #[test]
    fn an_owned_session_with_no_record_reads_as_today_while_vims_is_signed_out() {
        let relayed = Relayed::new();
        let signed_in = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let spy = relayed.rig.spy.clone();
        let on = signed_in.clone();
        let relay = Arc::new(Relay::new(
            me(),
            relayed.rig.store.clone(),
            relayed.rig._dir.path().join("relay"),
            relayed.clock.clone(),
            Box::new(move || {
                on.load(std::sync::atomic::Ordering::SeqCst)
                    .then(|| spy.clone() as Arc<dyn Vims>)
            }),
            None,
            Arc::new(|text: &str| text.to_owned()),
        ));
        relayed
            .rig
            .worker()
            .with_relay(relay.clone())
            .start_session(build_id(), start(), first())
            .unwrap();
        signed_in.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(relay.standing(session()).is_some());
        let stored = relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(session())
            .unwrap();
        assert_eq!(stored, None);
        let view = relayed.view(&relay);
        assert_eq!(
            view.session_state(session()),
            Some(SessionState::Unreachable)
        );
        assert_eq!(view.session_turn(session()).unwrap().turn, 0);
    }

    #[test]
    fn a_restarted_relay_lists_a_launched_session_before_it_owns_it_again() {
        let relayed = Relayed::new();
        relayed.started();
        let restarted = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let view = relayed.view(&restarted);
        assert_eq!(
            view.session_state(session()),
            Some(SessionState::Unreachable)
        );
    }
}

mod unowned_rule {
    use super::never_recorded::record;
    use super::*;

    fn change(relayed: &Relayed, change: impl FnOnce(&mut VimsWorkspace)) {
        relayed
            .worker()
            .write_entry(&run(), Role::Build, change)
            .unwrap();
    }

    fn listed(relayed: &Relayed) -> bool {
        relayed
            .view(&relayed.relay)
            .session_of(build_id())
            .is_some()
    }

    fn reowned(relayed: &Relayed) -> bool {
        relayed.worker().tidy();
        relayed.relay.owns(session())
    }

    #[test]
    fn a_session_of_this_run_whose_workspace_has_no_vims_id_is_not_listed_nor_owned() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        change(&relayed, |entry| entry.vims_id = None);
        assert!(!listed(&relayed));
        assert!(!reowned(&relayed));
        assert!(!listed(&relayed));
    }

    #[test]
    fn a_session_of_this_run_whose_turns_are_ending_is_not_listed_as_it_is_not_owned() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        change(&relayed, |entry| {
            entry.attempts.insert(Step::EndTurn(1).to_string(), 1);
        });
        let before = listed(&relayed);
        let owned = reowned(&relayed);
        assert!(!owned);
        assert_eq!(before, owned);
        assert_eq!(listed(&relayed), owned);
    }

    #[test]
    fn a_session_whose_record_cannot_be_read_is_listed_and_owned_once_the_read_succeeds() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        let db = rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db")).unwrap();
        let kept: String = db
            .query_row(
                "SELECT record FROM factory_records WHERE kind = 'host_session'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let set = |text: &str| {
            db.execute(
                "UPDATE factory_records SET record = ?1 WHERE kind = 'host_session'",
                [text],
            )
            .unwrap()
        };
        assert_eq!(set("not json"), 1);
        assert!(listed(&relayed));
        assert_eq!(
            relayed.view(&relayed.relay).session_state(session()),
            Some(SessionState::Unreachable)
        );
        assert!(!reowned(&relayed));
        assert_eq!(set(&kept), 1);
        assert!(reowned(&relayed));
        assert!(listed(&relayed));
    }

    #[test]
    fn an_owned_session_whose_turns_are_ending_keeps_its_gate_through_a_tidy() {
        use crate::factory::vims::relay::schedule::Gate;
        let relayed = Relayed::new();
        relayed.started();
        relayed
            .relay
            .with(session(), |owner, _| owner.set_gate(Gate::Paused));
        change(&relayed, |entry| {
            entry.attempts.insert(Step::EndTurn(1).to_string(), 1);
        });
        relayed.worker().tidy();
        assert_eq!(
            relayed.relay.with(session(), |owner, _| owner.gate()),
            Some(Gate::Paused)
        );
    }

    #[test]
    fn a_session_whose_record_cannot_be_read_and_whose_workspace_has_no_vims_id_is_not_listed() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        change(&relayed, |entry| entry.vims_id = None);
        let db = rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db")).unwrap();
        db.execute(
            "UPDATE factory_records SET record = 'not json' WHERE kind = 'host_session'",
            [],
        )
        .unwrap();
        assert!(!listed(&relayed));
    }
}

mod launched_without_a_record {
    use super::launch_ends::gone;
    use super::never_recorded::record;
    use super::*;
    use crate::store::Store;
    use foundry_proto::factory::{FactoryBody, FactoryRecord, HostSession, RunEvent};
    use foundry_proto::ids::MachineId;

    fn launched_as(relayed: &Relayed, thread: SessionId) {
        let mut store = relayed.rig.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version,
            body: FactoryBody::RunEvent(RunEvent {
                run: run(),
                generation: 3,
                ts: "2026-12-09T10:00:00.000Z".into(),
                ms: version,
                event: "session_launched".into(),
                data: json!({
                    "thread_id": thread.to_string(),
                    "worktree": build_id().to_string(),
                    "branch": "fac/7-1",
                    "model_instance": null,
                    "model": "opus",
                    "model_options": null,
                    "resumed_from": null,
                }),
                cause: None,
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }

    fn launched(relayed: &Relayed) {
        launched_as(relayed, session());
    }

    fn unrecord(relayed: &Relayed) {
        rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "DELETE FROM factory_records WHERE kind = 'host_session'",
                [],
            )
            .unwrap();
        assert_eq!(
            relayed
                .rig
                .store
                .lock()
                .unwrap()
                .newest_host_session(session())
                .unwrap(),
            None
        );
    }

    fn taken_over(relayed: &Relayed) -> Arc<Relay> {
        launched(relayed);
        unrecord(relayed);
        Relayed::relay_for(&relayed.rig, &relayed.clock)
    }

    fn plan_of(relay: &Relay) -> crate::factory::vims::relay::owner::Plan {
        relay
            .with(session(), |owner, _| owner.plan().clone())
            .unwrap()
    }

    fn listed(relayed: &Relayed, relay: &Arc<Relay>) -> bool {
        relayed.view(relay).session_of(build_id()).is_some()
    }

    fn unreadable_ledger(relayed: &Relayed) {
        let db = rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db")).unwrap();
        let changed = db
            .execute(
                "UPDATE factory_records SET record = 'not json session_launched' \
                 WHERE kind = 'run_event' AND record LIKE '%session_launched%'",
                [],
            )
            .unwrap();
        assert_eq!(changed, 1);
        assert!(
            relayed
                .rig
                .store
                .lock()
                .unwrap()
                .run_events(&run())
                .is_err()
        );
    }

    fn asleep(relayed: &Relayed) {
        let mut store = relayed.rig.store.lock().unwrap();
        let kept = store.newest_host_session(session()).unwrap().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let record = FactoryRecord {
            owner: me(),
            version,
            body: FactoryBody::HostSession(HostSession {
                power: Power::Asleep,
                ..kept
            }),
        };
        store.apply_factory(&record, me()).unwrap();
    }

    fn sent(worker: &VimsWorker<'_>) -> Result<(), SendRefused> {
        worker
            .send(
                session(),
                Message::new(format!("Fix the gate. Read {BODY_PATH}"), "details".into()),
                Some(1),
            )
            .map(|_| ())
    }

    #[test]
    fn a_new_holder_takes_over_a_launched_session_whose_record_never_reached_it_without_a_second_launch()
     {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        let second = taken_over(&relayed);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        assert!(second.owns(id));
        let plan = plan_of(&second);
        assert_eq!(plan.generation, 4);
        assert_eq!(plan.launch, None);
        assert_eq!(plan.task, SessionTask::Factory { run: run() });
        assert_eq!(plan.power, Power::Running);
        relayed.append(&stopped("one done"));
        relayed.tick(&second, 3);
        assert_eq!(worker.turn(id, 1).unwrap().message, "one done");
        assert_eq!(relayed.relay_execs("launch"), 1);
        assert_eq!(relayed.kept().launches, 1);
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_launched_session_with_no_record_reads_as_unreachable_at_turn_zero_until_the_relay_owns_it()
    {
        let relayed = Relayed::new();
        relayed.started();
        let second = taken_over(&relayed);
        let view = relayed.view(&second);
        assert!(view.session_of(build_id()).is_some());
        assert_eq!(
            view.session_state(session()),
            Some(SessionState::Unreachable)
        );
        assert_eq!(view.session_turn(session()).unwrap().turn, 0);
        relayed.worker_at(4, &second).tidy();
        relayed.tick(&second, 3);
        let owned = relayed.view(&second).session_state(session());
        assert!(owned.is_some());
        assert_ne!(owned, Some(SessionState::Unreachable));
    }

    #[test]
    fn a_session_with_no_record_and_no_launch_is_not_listed_nor_owned_and_its_start_launches_it() {
        let relayed = Relayed::new();
        assert!(!listed(&relayed, &relayed.relay));
        relayed.worker().tidy();
        assert!(!relayed.relay.owns(session()));
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(3);
        assert_eq!(relayed.kept().launches, 1);
    }

    #[test]
    fn a_launch_of_another_session_does_not_make_this_one_the_runs() {
        let relayed = Relayed::new();
        launched_as(&relayed, session_id(&run(), Role::Feedback(1)));
        assert!(!listed(&relayed, &relayed.relay));
        relayed.worker().tidy();
        assert!(!relayed.relay.owns(session()));
    }

    #[test]
    fn a_launched_session_whose_record_is_of_another_task_is_not_the_runs() {
        let relayed = Relayed::new();
        launched(&relayed);
        record(&relayed, SessionTask::Manual);
        assert!(!listed(&relayed, &relayed.relay));
        relayed.worker().tidy();
        assert!(!relayed.relay.owns(session()));
    }

    #[test]
    fn a_launch_that_never_reached_vims_reads_as_failed_and_the_next_start_relaunches_it() {
        let relayed = Relayed::new();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-launch",
            Reply::refused("forbidden", "the member's limit is reached"),
        );
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(2);
        assert_eq!(relayed.kept().launches, 0);
        let second = taken_over(&relayed);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        assert!(second.owns(session()));
        relayed.tick(&second, 5);
        assert_eq!(
            relayed.view(&second).session_state(session()),
            Some(SessionState::Failed)
        );
        worker.start_session(build_id(), start(), first()).unwrap();
        relayed.tick(&second, 12);
        assert_eq!(relayed.kept().launches, 1);
    }

    #[test]
    fn a_gone_tmux_session_taken_over_with_no_record_reads_as_failed() {
        let relayed = Relayed::new();
        relayed.started();
        gone(&relayed);
        let second = taken_over(&relayed);
        relayed.worker_at(4, &second).tidy();
        relayed.tick(&second, 4);
        assert_eq!(
            relayed.view(&second).session_state(session()),
            Some(SessionState::Failed)
        );
    }

    #[test]
    fn a_send_to_a_launched_session_with_no_record_and_no_owner_is_a_failure_to_retry() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let second = taken_over(&relayed);
        let asked = relayed.worker_at(4, &second).send(
            id,
            Message::new(format!("Fix the gate. Read {BODY_PATH}"), "details".into()),
            Some(1),
        );
        assert!(
            matches!(asked, Err(SendRefused::Failed { prompts: None, .. })),
            "{asked:?}"
        );
    }

    #[test]
    fn an_end_of_a_launched_session_with_no_record_and_no_owner_waits_until_it_is_owned() {
        let relayed = Relayed::new();
        relayed.started();
        let second = taken_over(&relayed);
        let worker = relayed.worker_at(4, &second);
        assert!(matches!(
            worker.end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert_eq!(relayed.relay_execs("kill"), 0);
        worker.tidy();
        relayed.tick(&second, 5);
        end_sessions(&worker);
        assert_eq!(relayed.relay_execs("kill"), 1);
    }

    #[test]
    fn a_launched_session_with_no_record_whose_workspace_has_no_vims_id_is_not_retried() {
        let relayed = Relayed::new();
        let id = relayed.started();
        let second = taken_over(&relayed);
        let worker = relayed.worker_at(4, &second);
        worker
            .write_entry(&run(), Role::Build, |entry| entry.vims_id = None)
            .unwrap();
        let asked = worker.send(
            id,
            Message::new(format!("Fix the gate. Read {BODY_PATH}"), "details".into()),
            Some(1),
        );
        assert!(
            matches!(asked, Err(SendRefused::NoSuchSession)),
            "{asked:?}"
        );
        worker.end_sessions(build_id()).unwrap();
        worker.tidy();
        assert!(!second.owns(session()));
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    #[test]
    fn a_launched_session_whose_ledger_cannot_be_read_is_listed_and_owned_once_the_read_succeeds() {
        let relayed = Relayed::new();
        launched(&relayed);
        let db = rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db")).unwrap();
        let which = "kind = 'run_event' AND record LIKE '%session_launched%'";
        let kept: String = db
            .query_row(
                &format!("SELECT record FROM factory_records WHERE {which}"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let set = |text: &str| {
            db.execute(
                &format!("UPDATE factory_records SET record = ?1 WHERE {which}"),
                [text],
            )
            .unwrap()
        };
        assert_eq!(set("not json session_launched"), 1);
        assert!(
            relayed
                .rig
                .store
                .lock()
                .unwrap()
                .run_events(&run())
                .is_err()
        );
        assert!(listed(&relayed, &relayed.relay));
        assert_eq!(
            relayed.view(&relayed.relay).session_state(session()),
            Some(SessionState::Unreachable)
        );
        relayed.worker().tidy();
        assert!(!relayed.relay.owns(session()));
        assert_eq!(set(&kept), 1);
        relayed.worker().tidy();
        assert!(relayed.relay.owns(session()));
    }

    #[test]
    fn a_send_to_a_launched_session_whose_ledger_cannot_be_read_is_a_failure_to_retry() {
        let relayed = Relayed::new();
        relayed.started();
        let second = taken_over(&relayed);
        unreadable_ledger(&relayed);
        let asked = sent(&relayed.worker_at(4, &second));
        assert!(
            matches!(asked, Err(SendRefused::Failed { prompts: None, .. })),
            "{asked:?}"
        );
    }

    #[test]
    fn an_end_of_a_launched_session_whose_ledger_cannot_be_read_waits_and_kills_nothing() {
        let relayed = Relayed::new();
        relayed.started();
        let second = taken_over(&relayed);
        unreadable_ledger(&relayed);
        assert!(matches!(
            relayed.worker_at(4, &second).end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    #[test]
    fn a_launched_session_recorded_for_another_task_is_still_retried_by_a_send_and_an_end() {
        let relayed = Relayed::new();
        launched(&relayed);
        record(&relayed, SessionTask::Manual);
        let asked = sent(&relayed.worker());
        assert!(
            matches!(asked, Err(SendRefused::Failed { prompts: None, .. })),
            "{asked:?}"
        );
        assert!(matches!(
            relayed.worker().end_sessions(build_id()),
            Err(WorkerError::Unreachable(_))
        ));
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    fn another_builds_row(relayed: &Relayed) {
        let db = rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db")).unwrap();
        let owner = MachineId::random();
        db.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             VALUES ('run_event', ?1, ?2, 1, ?3)",
            rusqlite::params![
                format!("{}/{owner}/1", run()),
                owner.to_string(),
                r#"{"kind":"run_event","later":true}"#
            ],
        )
        .unwrap();
        assert!(
            relayed
                .rig
                .store
                .lock()
                .unwrap()
                .run_events(&run())
                .is_err()
        );
    }

    #[test]
    fn a_session_never_launched_is_not_the_runs_though_another_build_wrote_a_row_of_the_run() {
        let relayed = Relayed::new();
        launched_as(&relayed, session_id(&run(), Role::Feedback(1)));
        another_builds_row(&relayed);
        assert!(!listed(&relayed, &relayed.relay));
        let worker = relayed.worker();
        worker.tidy();
        assert!(!relayed.relay.owns(session()));
        assert!(
            matches!(sent(&worker), Err(SendRefused::NoSuchSession)),
            "{:?}",
            sent(&worker)
        );
        worker.end_sessions(build_id()).unwrap();
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    #[test]
    fn a_launched_session_is_still_the_runs_though_another_build_wrote_a_row_of_the_run() {
        let relayed = Relayed::new();
        relayed.started();
        let second = taken_over(&relayed);
        another_builds_row(&relayed);
        assert!(listed(&relayed, &second));
        relayed.worker_at(4, &second).tidy();
        assert!(second.owns(session()));
    }

    #[test]
    fn whether_a_session_with_no_record_is_the_runs_is_read_with_no_run_event_row_handed_back() {
        let relayed = Relayed::new();
        relayed.started();
        for turn in 1..=20 {
            relayed.append(&marked(turn));
        }
        relayed.ticks(2);
        let second = taken_over(&relayed);
        let worker = relayed.worker_at(4, &second);
        let read = Store::run_rows_read();
        assert!(listed(&relayed, &second));
        let _ = sent(&worker);
        let _ = worker.end_sessions(build_id());
        worker.tidy();
        assert!(second.owns(session()));
        assert_eq!(Store::run_rows_read(), read);
    }

    #[test]
    fn a_launched_session_whose_workspace_fell_asleep_is_taken_over_with_no_second_launch() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let second = taken_over(&relayed);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        assert!(second.owns(id));
        relayed.tick(&second, 8);
        assert_eq!(
            second.with(id, |owner, _| owner.power()).unwrap(),
            Power::Asleep
        );
        assert_ne!(
            relayed.view(&second).session_state(session()),
            Some(SessionState::Failed)
        );
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(relayed.relay_execs("launch"), 1);
        assert_eq!(relayed.kept().launches, 1);
        assert_eq!(relayed.kept().typed.len(), 1);
    }

    #[test]
    fn a_record_of_the_run_is_owned_with_the_power_it_records() {
        let relayed = Relayed::new();
        record(&relayed, SessionTask::Factory { run: run() });
        asleep(&relayed);
        relayed.worker().tidy();
        assert!(relayed.relay.owns(session()));
        assert_eq!(plan_of(&relayed.relay).power, Power::Asleep);
    }
}

mod a_session_ended_without_a_result {
    use foundry_proto::factory::{HostKind, RunEvent};

    use super::hold::idle;
    use super::*;
    use crate::clock::Clock;
    use crate::factory::github::FakeIssue;
    use crate::factory::github::fake::Op;
    use crate::factory::ledger::events::{CauseStep, Event};
    use crate::factory::ledger::list::holds_slot;
    use crate::factory::lifecycle::State;
    use crate::factory::messages::{
        CANNOT_CONFIRM, CANNOT_VERIFY_DURING_BUILD, CHANGED_DURING_BUILD,
    };
    use crate::factory::runs::resume::{self, ResumeStep};
    use crate::factory::runs::stop::{ASSIGNEE_CHANGED, LABEL_REMOVED};
    use crate::factory::runs::testing::{
        LABELED_AT, LOGIN, Rig as RunRig, approval_history, snapshot_holding,
    };
    use crate::factory::runs::{
        Calls, RunContext, RunError, Stop, StuckCode, go_stuck, progress_from, recorded_code,
        retryable,
    };
    use crate::factory::worker::HostedView;

    const REPO: &str = "acme/widgets";
    const ISSUE: u64 = 7;
    const BRANCH: &str = "fac/7-1";
    const REASON: &str = "the session on Vims ended without a result";

    #[derive(Clone, Copy)]
    enum VimsIs {
        Answering,
        Away,
    }

    impl VimsIs {
        fn reply(self) -> Reply {
            match self {
                Self::Answering => Reply::ok(tom()),
                Self::Away => Reply::timeout(),
            }
        }
    }

    struct Run {
        relayed: Relayed,
        rig: RunRig,
    }

    impl Run {
        fn building(relayed: Relayed) -> Self {
            Self::building_with(relayed, Some(LABELED_AT))
        }

        fn building_with(relayed: Relayed, approved_at: Option<&str>) -> Self {
            let mut rig = RunRig::on_fake();
            rig.fake.add_repo(REPO, "main");
            rig.fake.put_issue(
                REPO,
                ISSUE,
                FakeIssue {
                    title: "Make it faster".into(),
                    body: "Do the thing.".into(),
                    author: Some("tom".into()),
                    labels: vec!["factory:ready".into()],
                    history: approval_history(LABELED_AT, "tom", &[]),
                    ..FakeIssue::default()
                },
            );
            rig.project.repo = REPO.into();
            rig.project.id = project();
            let run = run();
            if let Some(at) = approved_at {
                rig.step(&run, &format!("approved {at}"));
            }
            rig.write(
                &run,
                Event::Claimed {
                    machine: me().to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.moved(&run, State::Ready, State::Triage);
            rig.step(&run, "launch-model opus");
            rig.step(&run, &format!("workspace-requested {BRANCH}"));
            rig.step(&run, &format!("workspace-created {}", build_id()));
            rig.step(&run, "approval-rechecked");
            rig.write(
                &run,
                Event::SessionLaunched {
                    thread_id: session().to_string(),
                    worktree: Some(build_id().to_string()),
                    branch: Some(BRANCH.into()),
                    model_instance: None,
                    model: Some("opus".into()),
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: Some("Make it faster".into()),
                },
            );
            rig.moved(&run, State::Triage, State::Building);
            rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
            rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
            Self { relayed, rig }
        }

        fn events(&self) -> Vec<RunEvent> {
            self.rig.events(&run())
        }

        fn text_is_changed_by_a_stranger(&self) {
            self.rig.fake.set_history(
                REPO,
                ISSUE,
                approval_history(LABELED_AT, "tom", &[("2026-10-04T12:00:00Z", "mallory")]),
            );
        }

        fn label_is_removed_and_the_snapshot_trails_it(&mut self) {
            let mut trailing = snapshot_holding(&["factory:building"], &[LOGIN], LABELED_AT);
            Arc::get_mut(&mut trailing).unwrap().issues[0].number = ISSUE.into();
            self.rig.snapshot = Some(trailing);
            self.rig.fake.set_labels(REPO, ISSUE, &[]);
        }

        fn interrupted(&self) -> bool {
            self.rig
                .names(&run())
                .iter()
                .any(|name| name == "session_interrupted")
        }

        fn view(&self, relay: &Arc<Relay>, vims: VimsIs) -> VimsView {
            self.relayed.rig.fake.on("github", vims.reply());
            let runs = self.relayed.rig.worker().snapshot().to_vec();
            VimsView::read(
                Some(self.relayed.rig.spy.as_ref()),
                &self.relayed.rig.state,
                &runs,
                project(),
                me(),
                self.rig.clock.now(),
            )
            .with_relay(relay, &runs, project(), me())
        }

        fn with_ctx<T>(
            &self,
            relay: &Arc<Relay>,
            vims: VimsIs,
            act: impl FnOnce(&RunContext<'_>) -> T,
        ) -> T {
            let view = self.view(relay, vims);
            let view = HostedView {
                fleet: &self.rig.view,
                host: Some((HostKind::Vims, &view)),
            };
            let worker = self.relayed.worker_at(9, relay);
            let ctx = self.rig.ctx();
            act(&RunContext {
                calls: Calls::new(ctx.calls.tracker().unwrap(), &worker, ctx.calls.guard()),
                view: &view,
                ..ctx
            })
        }

        fn pass(&self, relay: &Arc<Relay>, vims: VimsIs) -> ResumeStep {
            self.with_ctx(relay, vims, |ctx| resume::advance(ctx, &run()).unwrap())
        }

        fn stuck_stop_is_cut_short(&self, relay: &Arc<Relay>) {
            self.is_cut_short(relay, StuckCode::TimeLimit, "the build ran out of time");
        }

        fn is_cut_short(&self, relay: &Arc<Relay>, code: StuckCode, reason: &str) {
            self.with_ctx(relay, VimsIs::Answering, |ctx| {
                let seen = ctx.seen(&run()).unwrap();
                let mut at = progress_from(&run(), CauseStep::Advance, &seen, State::Building);
                let cut = go_stuck(
                    ctx,
                    ISSUE.into(),
                    &mut at,
                    code,
                    Stop::new(reason),
                    Some(&|| Err(RunError::Invalid("the daemon stopped here".into()))),
                );
                assert!(cut.is_err(), "{cut:?}");
                assert!(ctx.seen(&run()).unwrap().stuck_stop.is_none());
            });
            assert!(self.holds_slot());
        }

        fn passes_for(&self, relay: &Arc<Relay>, vims: VimsIs, seconds: u64) {
            for _ in 0..=(seconds / 20) {
                self.pass(relay, vims);
                self.rig.clock.advance(Duration::from_secs(20));
            }
        }

        fn goes_stuck_with_its_workspace_kept(&self, relay: &Arc<Relay>) {
            self.goes_stuck_saying(relay, REASON);
        }

        fn keeps_the_cause(&self, code: &StuckCode, reason: &str, can_retry: bool) {
            let relay = self.is_cut_short_and_restarted(code, reason);
            self.goes_stuck_for(&relay, code, reason, can_retry);
        }

        fn keeps_the_cause_after_a_failed(
            &self,
            read: Op,
            code: &StuckCode,
            reason: &str,
            can_retry: bool,
        ) {
            let relay = self.is_cut_short_and_restarted(code, reason);
            let before = self.events();
            self.rig.fake.fail(read, 1);
            self.with_ctx(&relay, VimsIs::Answering, |ctx| {
                let error = resume::advance(ctx, &run()).unwrap_err();
                assert!(matches!(error, RunError::Tracker(_)), "{error}");
                assert!(ctx.seen(&run()).unwrap().stuck_stop.is_none());
            });
            assert_eq!(self.events(), before);
            self.goes_stuck_for(&relay, code, reason, can_retry);
        }

        fn is_cut_short_and_restarted(&self, code: &StuckCode, reason: &str) -> Arc<Relay> {
            self.is_cut_short(&self.relayed.relay, code.clone(), reason);
            stopped_with_its_turn_ended(&self.relayed);
            restarted(&self.relayed, 4)
        }

        fn goes_stuck_for(
            &self,
            relay: &Arc<Relay>,
            code: &StuckCode,
            reason: &str,
            can_retry: bool,
        ) {
            self.goes_stuck_saying(relay, reason);
            let seen = self.rig.ctx().seen(&run()).unwrap();
            assert_eq!(recorded_code(&seen).as_ref(), Some(code));
            assert_eq!(retryable(&seen), can_retry);
            let comments = self.rig.fake.comments(REPO, ISSUE);
            assert!(
                !comments.iter().any(|comment| comment.contains(REASON)),
                "{comments:?}"
            );
        }

        fn goes_stuck_saying(&self, relay: &Arc<Relay>, reason: &str) {
            assert!(self.holds_slot());
            self.passes_for(relay, VimsIs::Answering, 60);
            assert!(!self.interrupted(), "{:?}", self.rig.names(&run()));
            assert!(attempted(&self.relayed, "stop"));
            assert!(!attempted(&self.relayed, "remove"));
            let comments = self.rig.fake.comments(REPO, ISSUE);
            assert!(
                comments.iter().any(|comment| comment.contains(reason)),
                "{comments:?}"
            );
            assert_eq!(
                self.rig.fake.labels(REPO, ISSUE),
                vec!["factory:stuck".to_owned()]
            );
            assert!(!self.holds_slot());
        }

        fn is_left_alone(&self, relay: &Arc<Relay>, vims: VimsIs, seconds: u64) {
            let before = self.events();
            self.passes_for(relay, vims, seconds);
            assert_eq!(self.events(), before);
        }

        fn is_not_ended_and_left_alone(&self, relay: &Arc<Relay>) {
            let view = self.view(relay, VimsIs::Answering);
            assert!(!view.session_ended(session()));
            self.is_left_alone(relay, VimsIs::Answering, 1200);
        }

        fn holds_slot(&self) -> bool {
            self.rig
                .ctx()
                .ledger
                .runs(REPO)
                .unwrap()
                .iter()
                .any(|info| info.id == run() && holds_slot(info))
        }
    }

    fn restarted(relayed: &Relayed, generation: u64) -> Arc<Relay> {
        let relay = Relayed::relay_for(&relayed.rig, &relayed.clock);
        relayed.worker_at(generation, &relay).tidy();
        relay
    }

    fn slept(relayed: &Relayed) {
        idle(relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
    }

    fn ended(relayed: &Relayed) {
        slept(relayed);
        relayed.worker().end_sessions(build_id()).unwrap();
    }

    fn attempted(relayed: &Relayed, step: &str) -> bool {
        relayed.rig.entry().attempts.contains_key(step)
    }

    fn stopped_with_its_turn_ended(relayed: &Relayed) {
        assert!(attempted(relayed, "end-turn:1"));
        assert!(attempted(relayed, "stop"));
    }

    fn refused_once(relayed: &Relayed) -> Arc<Relay> {
        slept(relayed);
        let relay = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &relay);
        worker.tidy();
        match worker.end_sessions(build_id()) {
            Err(WorkerError::Unreachable(why)) => {
                assert_eq!(why, "the session's owner is not ready to end it");
            }
            other => panic!("{other:?}"),
        }
        assert!(!attempted(relayed, "end-turn:1"));
        relay
    }

    #[test]
    fn goes_stuck_after_a_restart_when_its_workspace_is_stopped() {
        let relayed = Relayed::new();
        ended(&relayed);
        relayed.worker().keep(build_id()).unwrap();
        stopped_with_its_turn_ended(&relayed);
        let run = Run::building(relayed);
        run.goes_stuck_with_its_workspace_kept(&restarted(&run.relayed, 4));
    }

    #[test]
    fn goes_stuck_with_no_restart_when_its_workspace_is_stopped() {
        let relayed = Relayed::new();
        ended(&relayed);
        relayed.worker().keep(build_id()).unwrap();
        let run = Run::building(relayed);
        run.goes_stuck_with_its_workspace_kept(&run.relayed.relay);
    }

    #[test]
    fn goes_stuck_after_a_restart_that_came_before_its_workspace_was_stopped() {
        let relayed = Relayed::new();
        ended(&relayed);
        assert!(!attempted(&relayed, "stop"));
        let run = Run::building(relayed);
        run.goes_stuck_with_its_workspace_kept(&restarted(&run.relayed, 4));
    }

    #[test]
    fn goes_stuck_when_only_its_stop_was_recorded_and_has_nothing_left_to_end() {
        let relayed = Relayed::new();
        slept(&relayed);
        relayed.worker().keep(build_id()).unwrap();
        assert!(!attempted(&relayed, "end-turn:1"));
        let run = Run::building(relayed);
        let relay = restarted(&run.relayed, 4);
        run.goes_stuck_with_its_workspace_kept(&relay);
        let ended = run.relayed.worker_at(4, &relay).end_sessions(build_id());
        assert!(ended.is_ok(), "{ended:?}");
    }

    #[test]
    fn goes_stuck_when_its_end_was_first_refused_and_the_restart_came_after() {
        let relayed = Relayed::new();
        let relay = refused_once(&relayed);
        relayed.tick(&relay, 1);
        let worker = relayed.worker_at(4, &relay);
        worker.end_sessions(build_id()).unwrap();
        worker.keep(build_id()).unwrap();
        stopped_with_its_turn_ended(&relayed);
        let run = Run::building(relayed);
        run.goes_stuck_with_its_workspace_kept(&restarted(&run.relayed, 5));
    }

    #[test]
    fn is_shown_again_after_a_restart_when_its_end_was_only_refused() {
        let relayed = Relayed::new();
        refused_once(&relayed);
        let relay = restarted(&relayed, 5);
        relayed.tick(&relay, 4);
        assert!(relayed.view(&relay).session_state(session()).is_some());
        relayed
            .worker_at(5, &relay)
            .end_sessions(build_id())
            .unwrap();
        assert!(attempted(&relayed, "end-turn:1"));
    }

    #[test]
    fn is_not_shown_as_ended_while_its_owner_still_shows_a_state() {
        let relayed = Relayed::new();
        ended(&relayed);
        let run = Run::building(relayed);
        let view = run.view(&run.relayed.relay, VimsIs::Answering);
        assert!(view.session_state(session()).is_some());
        assert!(!view.session_ended(session()));
        let view = run.view(&restarted(&run.relayed, 4), VimsIs::Answering);
        assert_eq!(view.session_state(session()), None);
        assert!(view.session_ended(session()));
    }

    #[test]
    fn goes_stuck_when_a_stuck_stop_was_cut_short_before_its_decision() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.stuck_stop_is_cut_short(&run.relayed.relay);
        stopped_with_its_turn_ended(&run.relayed);
        run.goes_stuck_with_its_workspace_kept(&restarted(&run.relayed, 4));
    }

    #[test]
    fn says_the_text_changed_when_that_stop_was_cut_short() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.text_is_changed_by_a_stranger();
        run.keeps_the_cause(
            &StuckCode::TextChangedDuringBuild,
            CHANGED_DURING_BUILD,
            false,
        );
    }

    #[test]
    fn says_the_label_was_removed_when_that_stop_was_cut_short() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.rig.fake.set_labels(REPO, ISSUE, &[]);
        run.keeps_the_cause(&StuckCode::LabelRemoved, LABEL_REMOVED, true);
    }

    #[test]
    fn says_someone_else_was_assigned_when_that_stop_was_cut_short() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.rig.fake.set_assignees(REPO, ISSUE, &["mallory"]);
        run.keeps_the_cause(&StuckCode::AssigneeChanged, ASSIGNEE_CHANGED, true);
    }

    #[test]
    fn reads_the_issue_live_and_not_from_a_snapshot_that_trails_it() {
        let relayed = Relayed::new();
        slept(&relayed);
        let mut run = Run::building(relayed);
        run.label_is_removed_and_the_snapshot_trails_it();
        run.keeps_the_cause(&StuckCode::LabelRemoved, LABEL_REMOVED, true);
    }

    #[test]
    fn says_the_text_changed_when_the_label_was_removed_too() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.text_is_changed_by_a_stranger();
        run.rig.fake.set_labels(REPO, ISSUE, &[]);
        run.keeps_the_cause(
            &StuckCode::TextChangedDuringBuild,
            CHANGED_DURING_BUILD,
            false,
        );
    }

    #[test]
    fn says_the_edits_cannot_be_verified_when_that_stop_was_cut_short() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        let mut history = approval_history(LABELED_AT, "tom", &[]);
        history.timeline_items.total_count = 2;
        run.rig.fake.set_history(REPO, ISSUE, history);
        run.keeps_the_cause(
            &StuckCode::EditsUnverifiable,
            CANNOT_VERIFY_DURING_BUILD,
            false,
        );
    }

    #[test]
    fn says_the_approval_cannot_be_confirmed_when_none_was_recorded() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building_with(relayed, None);
        run.keeps_the_cause(&StuckCode::ApprovalUnconfirmed, CANNOT_CONFIRM, false);
    }

    #[test]
    fn is_tried_again_when_the_text_check_fails_as_its_cause_is_read() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.text_is_changed_by_a_stranger();
        run.keeps_the_cause_after_a_failed(
            Op::TextCheck,
            &StuckCode::TextChangedDuringBuild,
            CHANGED_DURING_BUILD,
            false,
        );
    }

    #[test]
    fn is_tried_again_when_the_live_issue_read_fails_as_its_cause_is_read() {
        let relayed = Relayed::new();
        slept(&relayed);
        let mut run = Run::building(relayed);
        run.label_is_removed_and_the_snapshot_trails_it();
        run.keeps_the_cause_after_a_failed(
            Op::Issue,
            &StuckCode::LabelRemoved,
            LABEL_REMOVED,
            true,
        );
    }

    #[test]
    fn goes_stuck_when_its_turn_was_never_captured() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(4);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let read = relayed.relay.with(id, |owner, ctx| owner.turn(ctx, 1));
        assert!(
            read.is_some() && !matches!(read, Some(TurnRead::Written { .. })),
            "{read:?}"
        );
        let run = Run::building(relayed);
        run.stuck_stop_is_cut_short(&run.relayed.relay);
        stopped_with_its_turn_ended(&run.relayed);
        run.goes_stuck_with_its_workspace_kept(&restarted(&run.relayed, 4));
    }

    #[test]
    fn goes_stuck_and_reports_no_pull_request_when_its_captured_result_was_never_read() {
        let relayed = Relayed::new();
        let id = relayed.started();
        relayed.append(&marked(1));
        relayed.append(&stopped(
            "FACTORY-DONE: https://github.com/acme/widgets/pull/9",
        ));
        relayed.ticks(4);
        let read = relayed.relay.with(id, |owner, ctx| owner.turn(ctx, 1));
        assert!(matches!(read, Some(TurnRead::Written { .. })), "{read:?}");
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let run = Run::building(relayed);
        run.stuck_stop_is_cut_short(&run.relayed.relay);
        run.goes_stuck_with_its_workspace_kept(&restarted(&run.relayed, 4));
        assert!(
            !run.rig
                .names(&super::run())
                .iter()
                .any(|name| name == "pr_opened")
        );
    }

    #[test]
    fn asleep_between_turns_is_left_alone_before_and_after_a_restart() {
        let relayed = Relayed::new();
        slept(&relayed);
        let run = Run::building(relayed);
        run.is_not_ended_and_left_alone(&run.relayed.relay);
        let relay = restarted(&run.relayed, 4);
        run.is_not_ended_and_left_alone(&relay);
        run.relayed.tick(&relay, 4);
        run.is_not_ended_and_left_alone(&relay);
    }

    #[test]
    fn at_rest_with_its_pause_recorded_is_left_alone_before_and_after_a_restart() {
        let relayed = Relayed::new();
        idle(&relayed);
        for _ in 0..12 {
            if relayed.worker().rest(build_id()).is_ok() {
                break;
            }
            relayed.ticks(1);
        }
        let attempts = relayed.rig.entry().attempts;
        assert!(
            attempts.keys().any(|step| step.starts_with("pause:")),
            "{attempts:?}"
        );
        let run = Run::building(relayed);
        run.is_not_ended_and_left_alone(&run.relayed.relay);
        run.is_not_ended_and_left_alone(&restarted(&run.relayed, 4));
    }

    #[test]
    fn a_vims_that_does_not_answer_is_not_an_ended_session() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.when("show", WS, Reply::timeout());
        relayed.ticks(4);
        let run = Run::building(relayed);
        run.is_left_alone(&run.relayed.relay, VimsIs::Away, 600);
        run.is_left_alone(&restarted(&run.relayed, 4), VimsIs::Away, 600);
    }

    #[test]
    fn a_stop_vims_has_not_answered_is_waited_for_and_then_goes_stuck() {
        let relayed = Relayed::new();
        ended(&relayed);
        relayed.worker().keep(build_id()).unwrap();
        let run = Run::building(relayed);
        let relay = restarted(&run.relayed, 4);
        run.is_left_alone(&relay, VimsIs::Away, 600);
        run.goes_stuck_with_its_workspace_kept(&relay);
    }
}

mod end_not_running {
    use super::hold::idle;
    use super::*;

    fn rested(relayed: &Relayed) {
        for _ in 0..12 {
            if relayed.worker().rest(build_id()).is_ok() {
                return;
            }
            relayed.ticks(1);
        }
        panic!("the build was never put at rest");
    }

    fn end_turns(relayed: &Relayed) -> Vec<(String, u32)> {
        relayed
            .rig
            .entry()
            .attempts
            .into_iter()
            .filter(|(key, _)| key.starts_with("end-turn"))
            .collect()
    }

    fn shown(relayed: &Relayed, status: &str) {
        relayed.rig.fake.when(
            "show",
            WS,
            Reply::ok(format!(r#"{{"id":"{WS}","status":"{status}"}}"#)),
        );
    }

    fn ended_at_once_and_woken_by_nothing(relayed: &Relayed) {
        let calls = relayed.rig.fake.calls().len();
        let execs = relayed.rig.calls_of("exec").len();
        let ended = relayed.worker().end_sessions(build_id());
        assert!(ended.is_ok(), "{ended:?}");
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert_eq!(relayed.relay_execs("kill"), 0);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(end_turns(relayed), vec![("end-turn:1".to_owned(), 1)]);
        let after = relayed.rig.fake.calls().len();
        relayed.worker().end_sessions(build_id()).unwrap();
        assert_eq!(relayed.rig.fake.calls().len(), after);
        assert!(after > calls, "the workspace is read before it is ended");
        relayed.worker().tidy();
        relayed.ticks(8);
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    #[test]
    fn a_build_at_rest_for_its_gate_is_ended_at_once_with_no_kill_and_nothing_woken() {
        let relayed = Relayed::new();
        idle(&relayed);
        rested(&relayed);
        ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn a_build_asleep_is_ended_at_once_with_no_kill_and_nothing_woken() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn a_build_vims_no_longer_has_is_ended_at_once_with_no_kill_and_nothing_woken() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed
            .rig
            .fake
            .when("show", WS, Reply::refused("NOT_FOUND", "no such workspace"));
        ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn a_build_asleep_with_a_send_queued_is_not_woken_for_it_once_ended() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        relayed.rig.fake.on(
            "list",
            Reply::ok(real::list(&[(WS, "build", "asleep", "idle")])),
        );
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        relayed
            .relay
            .with(id, |owner, _| {
                owner.send(2, "[foundry message 2] go on".to_owned(), None)
            })
            .unwrap();
        relayed.rig.on("start", "{}");
        relayed.worker().end_sessions(build_id()).unwrap();
        relayed.worker().tidy();
        relayed.ticks(8);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(relayed.relay_execs("send"), 1);
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    #[test]
    fn a_build_vims_shows_stopped_is_ended_at_once_with_no_kill_and_nothing_woken() {
        let relayed = Relayed::new();
        idle(&relayed);
        shown(&relayed, "stopped");
        ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn a_build_vims_shows_starting_is_ended_at_once_with_no_kill_and_nothing_woken() {
        let relayed = Relayed::new();
        idle(&relayed);
        shown(&relayed, "starting");
        ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn an_end_whose_owner_was_overtaken_records_no_end_though_the_build_is_not_running() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        relayed.worker_at(4, &second).tidy();
        relayed.tick(&second, 3);
        relayed.ticks(4);
        assert_eq!(
            relayed.relay.standing(id),
            Some(crate::factory::vims::relay::owner::Standing::Overtaken)
        );
        shown(&relayed, "stopped");
        let ended = relayed.worker().end_sessions(build_id());
        assert!(
            matches!(ended, Err(WorkerError::Unreachable(_))),
            "{ended:?}"
        );
        assert!(end_turns(&relayed).is_empty());
        assert_eq!(relayed.relay_execs("kill"), 0);
    }

    #[test]
    fn an_end_whose_owner_is_still_fencing_kills_nothing_and_records_no_end() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(json!({"id": "op_fence", "status": "running"}).to_string()),
        );
        relayed.tick(&second, 1);
        assert_eq!(
            second.standing(id),
            Some(crate::factory::vims::relay::owner::Standing::Settling)
        );
        relayed.rig.fake.when(
            "operation show",
            "op_fence",
            Reply::ok(json!({"id": "op_fence", "status": "succeeded", "exitCode": 0}).to_string()),
        );
        relayed
            .rig
            .fake
            .when("operation logs", "op_fence", Reply::ok(""));
        shown(&relayed, "stopped");
        let ended = worker.end_sessions(build_id());
        let Err(WorkerError::Unreachable(why)) = ended else {
            panic!("an end whose owner is still fencing waits: {ended:?}");
        };
        assert!(why.contains("not ready to end it"), "{why}");
        assert_eq!(relayed.relay_execs("kill"), 0);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert!(end_turns(&relayed).is_empty());
    }

    #[test]
    fn a_build_whose_show_vims_refuses_for_another_reason_is_unreachable_with_it_and_nothing_sent()
    {
        let relayed = Relayed::new();
        idle(&relayed);
        let execs = relayed.rig.calls_of("exec").len();
        relayed.rig.fake.when(
            "show",
            WS,
            Reply::refused("PERMISSION_DENIED", "this token may not read it"),
        );
        let Err(WorkerError::Unreachable(why)) = relayed.worker().end_sessions(build_id()) else {
            panic!("a show Vims refuses leaves the end unreachable");
        };
        assert!(why.contains("this token may not read it"), "{why}");
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert!(end_turns(&relayed).is_empty());
    }

    #[test]
    fn a_build_whose_show_cannot_be_read_is_unreachable_with_the_reason_and_nothing_sent() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let execs = relayed.rig.calls_of("exec").len();
        relayed.rig.fake.when("show", WS, Reply::timeout());
        let Err(WorkerError::Unreachable(why)) = relayed.worker().end_sessions(build_id()) else {
            panic!("a show that cannot be read leaves the end unreachable");
        };
        assert!(why.contains("Vims gave no answer"), "{why}");
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert!(end_turns(&relayed).is_empty());
    }

    fn adopted(relayed: &Relayed) -> (Arc<Relay>, VimsWorker<'_>) {
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.tick(&second, 1);
        assert_eq!(
            second.standing(session()),
            Some(crate::factory::vims::relay::owner::Standing::Settling),
            "the adopted owner has not fenced"
        );
        (second, worker)
    }

    fn adopted_ended_at_once_and_woken_by_nothing(relayed: &Relayed) {
        let fences = relayed.relay_execs("fence");
        let (second, worker) = adopted(relayed);
        assert_eq!(relayed.relay_execs("fence"), fences);
        let calls = relayed.rig.fake.calls().len();
        let execs = relayed.rig.calls_of("exec").len();
        let ended = worker.end_sessions(build_id());
        assert!(ended.is_ok(), "{ended:?}");
        assert_eq!(relayed.relay_execs("fence"), fences);
        assert_eq!(relayed.relay_execs("kill"), 0);
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(end_turns(relayed), vec![("end-turn:1".to_owned(), 1)]);
        assert!(
            relayed.rig.fake.calls().len() > calls,
            "the workspace is read before it is ended"
        );
        let after = relayed.rig.fake.calls().len();
        worker.end_sessions(build_id()).unwrap();
        assert_eq!(relayed.rig.fake.calls().len(), after);
        relayed.tick(&second, 8);
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert_eq!(relayed.relay_execs("fence"), fences);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert_eq!(end_turns(relayed), vec![("end-turn:1".to_owned(), 1)]);
    }

    #[test]
    fn an_adopted_owner_of_a_build_asleep_ends_it_at_once_with_no_fence_and_nothing_woken() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        adopted_ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn an_adopted_owner_of_a_build_at_rest_for_its_gate_ends_it_at_once_with_no_fence_and_nothing_woken()
     {
        let relayed = Relayed::new();
        idle(&relayed);
        rested(&relayed);
        adopted_ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn an_adopted_owner_of_a_build_vims_shows_stopped_ends_it_at_once_with_no_fence_and_nothing_woken()
     {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        shown(&relayed, "stopped");
        relayed.ticks(4);
        adopted_ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn an_adopted_owner_not_yet_settled_records_no_end_and_sends_nothing() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        let execs = relayed.rig.calls_of("exec").len();
        let Err(WorkerError::Unreachable(why)) = worker.end_sessions(build_id()) else {
            panic!("an owner that has not read its records waits");
        };
        assert!(why.contains("not ready to end it"), "{why}");
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert!(relayed.rig.calls_of("start").is_empty());
        assert!(end_turns(&relayed).is_empty());
    }

    fn refused_with_nothing_recorded(relayed: &Relayed, worker: &VimsWorker<'_>) {
        let execs = relayed.rig.calls_of("exec").len();
        let ended = worker.end_sessions(build_id());
        let Err(WorkerError::Unreachable(_)) = ended else {
            panic!("an owner this machine may not hold the session for waits: {ended:?}");
        };
        assert!(end_turns(relayed).is_empty());
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert_eq!(relayed.relay_execs("kill"), 0);
        assert!(relayed.rig.calls_of("start").is_empty());
    }

    fn fence_exits_not_owner(relayed: &Relayed) {
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-fence",
            Reply::ok(r#"{"id":"op_fence","status":"succeeded","exitCode":3}"#.to_owned()),
        );
        relayed
            .rig
            .fake
            .when("operation logs", "op_fence", Reply::ok(""));
    }

    fn held_by_peer(relayed: &Relayed, generation: u64) {
        peer_record(relayed, generation, 1, None);
    }

    fn peer_record(relayed: &Relayed, generation: u64, version: u64, failure: Option<&str>) {
        use foundry_proto::factory::{FactoryBody, FactoryRecord};
        let mut store = relayed.rig.store.lock().unwrap();
        let mut held = store.newest_host_session(session()).unwrap().unwrap();
        held.generation = generation;
        held.owner = peer();
        held.failure = failure.map(str::to_owned);
        let record = FactoryRecord {
            owner: peer(),
            version,
            body: FactoryBody::HostSession(held),
        };
        store.apply_factory(&record, peer()).unwrap();
        let newest = store.newest_host_session(session()).unwrap().unwrap();
        assert_eq!((newest.generation, newest.owner), (generation, peer()));
    }

    #[test]
    fn an_adopted_owner_outranked_by_another_machine_records_no_end_and_sends_nothing() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        held_by_peer(&relayed, 4);
        let (_second, worker) = adopted(&relayed);
        refused_with_nothing_recorded(&relayed, &worker);
    }

    #[test]
    fn an_adopted_owner_whose_peer_at_its_generation_failed_ends_the_build_at_once() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        peer_record(&relayed, 4, 1, Some("the peer's fence broke"));
        adopted_ended_at_once_and_woken_by_nothing(&relayed);
    }

    #[test]
    fn an_adopted_owner_outranked_at_its_tick_records_no_end_once_that_peer_s_record_fails() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        held_by_peer(&relayed, 4);
        let (_second, worker) = adopted(&relayed);
        peer_record(&relayed, 4, 2, Some("the peer's fence broke"));
        refused_with_nothing_recorded(&relayed, &worker);
    }

    #[test]
    fn an_adopted_owner_whose_generation_another_machine_took_since_its_tick_records_no_end() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let (_second, worker) = adopted(&relayed);
        held_by_peer(&relayed, 4);
        refused_with_nothing_recorded(&relayed, &worker);
    }

    #[test]
    fn an_adopted_owner_a_newer_generation_took_over_since_its_tick_records_no_end() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let (_second, worker) = adopted(&relayed);
        held_by_peer(&relayed, 5);
        refused_with_nothing_recorded(&relayed, &worker);
    }

    fn fence_failed_before_adoption(relayed: &Relayed, unread: usize) {
        use crate::factory::vims::relay::keys::{self, SessionStep};
        let fence = SessionStep::Fence {
            generation: 4,
            machine: me(),
        };
        relayed.rig.fake.when(
            "operation list",
            &keys::session_key(session(), &fence, 1),
            Reply::ok(json!([{"id": "op_lost", "status": "succeeded", "exitCode": 1}]).to_string()),
        );
        for _ in 0..unread {
            relayed.rig.fake.when(
                "operation logs",
                "op_lost",
                Reply::refused("not_found", "the operation has expired"),
            );
        }
        relayed.rig.fake.when(
            "operation logs",
            "op_lost",
            Reply::ok("fence broke\n".to_owned()),
        );
    }

    #[test]
    fn an_adopted_owner_whose_fence_failed_ends_a_stopped_build_at_once_only_once_its_failure_is_recorded()
     {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        fence_failed_before_adoption(&relayed, 2);
        let fences = relayed.relay_execs("fence");
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.tick(&second, 1);
        assert_eq!(
            second.standing(session()),
            Some(crate::factory::vims::relay::owner::Standing::Settling)
        );
        shown(&relayed, "stopped");
        refused_with_nothing_recorded(&relayed, &worker);
        relayed.tick(&second, 4);
        let recorded = relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(session())
            .unwrap()
            .unwrap();
        assert_eq!((recorded.generation, recorded.owner), (4, me()));
        assert!(
            recorded
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("fence broke")),
            "{recorded:?}"
        );
        let execs = relayed.rig.calls_of("exec").len();
        let ended = worker.end_sessions(build_id());
        assert!(ended.is_ok(), "{ended:?}");
        assert_eq!(end_turns(&relayed), vec![("end-turn:1".to_owned(), 1)]);
        assert_eq!(relayed.rig.calls_of("exec").len(), execs);
        assert_eq!(relayed.relay_execs("fence"), fences);
        assert_eq!(relayed.relay_execs("kill"), 0);
        assert!(relayed.rig.calls_of("start").is_empty());
    }

    fn newest_failure(relayed: &Relayed) -> Option<String> {
        relayed
            .rig
            .store
            .lock()
            .unwrap()
            .newest_host_session(session())
            .unwrap()
            .unwrap()
            .failure
    }

    #[test]
    fn an_adopted_owner_whose_fence_failure_could_not_be_stored_records_no_end_until_it_is() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        fence_failed_before_adoption(&relayed, 0);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        relayed.rig.store.lock().unwrap().refuse_writes(true);
        relayed.tick(&second, 1);
        relayed.rig.store.lock().unwrap().refuse_writes(false);
        assert_eq!(newest_failure(&relayed), None);
        shown(&relayed, "stopped");
        refused_with_nothing_recorded(&relayed, &worker);
        relayed.tick(&second, 1);
        assert!(
            newest_failure(&relayed).is_some_and(|failure| failure.contains("fence broke")),
            "the failure is stored on the next tick"
        );
        let ended = worker.end_sessions(build_id());
        assert!(ended.is_ok(), "{ended:?}");
        assert_eq!(end_turns(&relayed), vec![("end-turn:1".to_owned(), 1)]);
        assert_eq!(relayed.relay_execs("kill"), 0);
        assert!(relayed.rig.calls_of("start").is_empty());
    }

    #[test]
    fn an_adopted_owner_that_cannot_read_the_session_s_records_records_no_end() {
        let relayed = Relayed::new();
        idle(&relayed);
        relayed.rig.fake.sleep(WS);
        relayed.ticks(4);
        let (_second, worker) = adopted(&relayed);
        rusqlite::Connection::open(relayed.rig._dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('host_session', ?1, ?2, 1, '{not json')",
                rusqlite::params![format!("{}/4/{}", session(), peer()), peer().to_string()],
            )
            .unwrap();
        assert!(
            relayed
                .rig
                .store
                .lock()
                .unwrap()
                .newest_host_session(session())
                .is_err()
        );
        refused_with_nothing_recorded(&relayed, &worker);
    }

    #[test]
    fn an_adopted_owner_whose_fence_found_another_owner_records_no_end_once_the_build_stops() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        let worker = relayed.worker_at(4, &second);
        worker.tidy();
        fence_exits_not_owner(&relayed);
        relayed.tick(&second, 3);
        assert_eq!(
            second.standing(id),
            Some(crate::factory::vims::relay::owner::Standing::Elsewhere)
        );
        relayed.rig.fake.sleep(WS);
        shown(&relayed, "stopped");
        refused_with_nothing_recorded(&relayed, &worker);
    }

    #[test]
    fn an_owner_adopted_after_its_fence_found_another_owner_records_no_end_and_sends_nothing() {
        let relayed = Relayed::new();
        let id = idle(&relayed);
        let second = Relayed::relay_for(&relayed.rig, &relayed.clock);
        relayed.worker_at(4, &second).tidy();
        fence_exits_not_owner(&relayed);
        relayed.tick(&second, 3);
        assert_eq!(
            second.standing(id),
            Some(crate::factory::vims::relay::owner::Standing::Elsewhere)
        );
        relayed.rig.fake.sleep(WS);
        let fences = relayed.relay_execs("fence");
        let (_third, worker) = adopted(&relayed);
        assert_eq!(relayed.relay_execs("fence"), fences);
        refused_with_nothing_recorded(&relayed, &worker);
    }
}

mod a_working_session_whose_owner_did_not_hear_it {
    use super::*;

    fn online(relayed: &Relayed) -> VimsView {
        relayed.rig.fake.on("github", Reply::ok(tom()));
        let runs = relayed.rig.worker().snapshot().to_vec();
        VimsView::read(
            Some(relayed.rig.spy.as_ref()),
            &relayed.rig.state,
            &runs,
            project(),
            me(),
            Duration::ZERO,
        )
        .with_relay(&relayed.relay, &runs, project(), me())
    }

    fn is_unread(view: &VimsView) -> bool {
        assert_eq!(view.session_state(session()), Some(SessionState::Working));
        HostSource::session_unread(view, session())
    }

    fn working() -> Relayed {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        relayed
    }

    #[test]
    fn is_read_while_its_owner_hears_it() {
        assert!(!is_unread(&online(&working())));
    }

    #[test]
    fn is_unread_while_vims_does_not_answer() {
        let relayed = working();
        assert!(is_unread(&relayed.view(&relayed.relay)));
    }

    #[test]
    fn is_unread_after_a_read_that_failed_until_one_is_heard() {
        let relayed = working();
        relayed
            .rig
            .fake
            .when("exec", "foundry-relay-read", Reply::timeout());
        relayed.ticks(1);
        assert!(is_unread(&online(&relayed)));
        relayed.ticks(2);
        assert!(!is_unread(&online(&relayed)));
    }

    #[test]
    fn is_unread_when_its_workspace_sleeps() {
        let relayed = working();
        relayed
            .relay
            .with(session(), |owner, ctx| owner.set_power(Power::Asleep, ctx))
            .unwrap();
        assert!(is_unread(&online(&relayed)));
    }

    #[test]
    fn is_unread_once_its_workspace_wakes_until_the_read_it_owes_is_heard() {
        let relayed = working();
        let power = |power| {
            relayed
                .relay
                .with(session(), |owner, ctx| owner.set_power(power, ctx))
                .unwrap();
        };
        power(Power::Asleep);
        relayed.ticks(1);
        power(Power::Running);
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-read",
            Reply::ok(json!({"id": "op_read", "status": "running"}).to_string()),
        );
        relayed.rig.fake.on("operation show", Reply::timeout());
        relayed.ticks(1);
        assert!(is_unread(&online(&relayed)));
        relayed.ticks(3);
        assert!(!is_unread(&online(&relayed)));
    }

    #[test]
    fn is_unread_when_its_launch_was_refused() {
        let relayed = Relayed::new();
        relayed.rig.fake.when(
            "exec",
            "foundry-relay-launch",
            Reply::ok(json!({"id": "op_launch", "status": "succeeded", "exitCode": 1}).to_string()),
        );
        relayed.rig.fake.on(
            "operation logs",
            Reply::ok("no such file: claude\n".to_owned()),
        );
        relayed
            .worker()
            .start_session(build_id(), start(), first())
            .unwrap();
        relayed.ticks(10);
        let view = online(&relayed);
        assert!(view.session_refused(session()).is_some());
        assert!(is_unread(&view));
    }

    #[test]
    fn is_not_one_that_finished_its_turn() {
        let relayed = working();
        relayed.append(&stopped("one done"));
        relayed.ticks(2);
        let view = online(&relayed);
        assert_eq!(view.session_state(session()), Some(SessionState::Idle));
        assert!(!HostSource::session_unread(&view, session()));
    }
}

mod a_relayed_session_s_quiet_time {
    use foundry_proto::factory::Keyboard;

    use super::hold::{grip, idle};
    use super::*;
    use crate::factory::vims::relay::schedule::UNREADABLE_AFTER;
    use crate::sessions::STUCK_AFTER;

    fn recorded(relayed: &Relayed) -> (SessionState, Option<u64>) {
        relayed
            .relay
            .with(session(), |owner, _| {
                let record = owner.record().unwrap();
                (record.state, record.since)
            })
            .unwrap()
    }

    fn shown(relayed: &Relayed) -> (Option<SessionState>, Option<u64>) {
        let view = relayed.view(&relayed.relay);
        let since = HostSource::session_since(&view, session());
        let workspace = view.session_turn(session()).unwrap().workspace;
        let record = HostSource::session_of(&view, workspace).unwrap();
        assert_eq!(record.body.since, since);
        (view.session_state(session()), since)
    }

    #[test]
    fn is_its_owner_s_since_the_turn_ended() {
        let relayed = Relayed::new();
        idle(&relayed);
        let (state, since) = recorded(&relayed);
        assert_eq!(state, SessionState::Idle);
        assert!(since.is_some());
        assert_eq!(shown(&relayed), (Some(SessionState::Idle), since));
    }

    fn working() -> Relayed {
        let relayed = Relayed::new();
        relayed.started();
        relayed.append(&marked(1));
        relayed.ticks(2);
        assert_eq!(recorded(&relayed).0, SessionState::Working);
        relayed
    }

    fn ticks_in(time: Duration) -> usize {
        (time.as_secs() / READ_EVERY.as_secs()) as usize
    }

    fn stuck_unread() -> Relayed {
        let relayed = working();
        let ticks = ticks_in(UNREADABLE_AFTER) + 5;
        for _ in 0..ticks {
            relayed
                .rig
                .fake
                .when("exec", "foundry-relay-read", Reply::timeout());
        }
        relayed.ticks(ticks);
        let (state, since) = recorded(&relayed);
        assert_eq!(state, SessionState::Stuck);
        assert!(since.is_some());
        relayed
    }

    #[test]
    fn is_its_owner_s_while_it_waits() {
        let relayed = Relayed::new();
        idle(&relayed);
        let (_, since) = recorded(&relayed);
        assert!(since.is_some());
        relayed
            .relay
            .with(session(), |owner, _| {
                owner.set_state(SessionState::WaitingForYou)
            })
            .unwrap();
        assert_eq!(shown(&relayed), (Some(SessionState::WaitingForYou), since));
    }

    #[test]
    fn is_its_owner_s_once_it_is_stuck_for_saying_nothing() {
        let relayed = working();
        relayed.ticks(ticks_in(STUCK_AFTER) + 5);
        let (state, since) = recorded(&relayed);
        assert_eq!(state, SessionState::Stuck);
        assert!(since.is_some());
        assert_eq!(shown(&relayed), (Some(SessionState::Stuck), since));
    }

    #[test]
    fn is_not_known_once_it_is_stuck_for_being_unreadable() {
        let relayed = stuck_unread();
        assert_eq!(shown(&relayed), (Some(SessionState::Stuck), None));
    }

    #[test]
    fn is_still_not_known_when_a_session_stuck_for_being_unreadable_is_read_again() {
        let relayed = stuck_unread();
        relayed
            .relay
            .with(session(), |owner, ctx| {
                owner.set_power(Power::Asleep, ctx);
            })
            .unwrap();
        relayed.ticks(1);
        relayed
            .relay
            .with(session(), |owner, ctx| {
                owner.set_power(Power::Running, ctx);
            })
            .unwrap();
        relayed.ticks(10);
        assert!(
            relayed
                .relay
                .with(session(), |owner, _| owner.heard())
                .unwrap()
        );
        assert_eq!(recorded(&relayed).0, SessionState::Stuck);
        assert_eq!(shown(&relayed), (Some(SessionState::Stuck), None));
    }

    #[test]
    fn is_not_known_while_it_is_shown_in_another_state_than_its_owner_s() {
        let relayed = Relayed::new();
        idle(&relayed);
        grip(&relayed, Keyboard::Person);
        assert!(recorded(&relayed).1.is_some());
        assert_eq!(shown(&relayed), (Some(SessionState::Working), None));
    }

    #[test]
    fn is_its_owner_s_once_a_handed_back_keyboard_has_its_turn_written() {
        let relayed = Relayed::new();
        idle(&relayed);
        grip(&relayed, Keyboard::HandingBack { target: 1 });
        let (_, since) = recorded(&relayed);
        assert!(since.is_some());
        assert_eq!(shown(&relayed), (Some(SessionState::Idle), since));
    }
}
