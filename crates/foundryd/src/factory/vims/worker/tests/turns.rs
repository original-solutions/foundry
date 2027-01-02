//! A Vims run's turns: the launch, what a pass reads of them, and their end (P2c, "How a run
//! maps" → Turns and Session state, "When things go wrong", and its "Testing" bullets that name
//! a turn, a supervisor, a denied permission or a sleeping workspace). Every reply is scripted
//! on the fake by the marker of the script it answers, so no test depends on the order of the
//! calls.

use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;
use serde_json::json;

use super::*;
use crate::factory::messages::{self, Message};
use crate::factory::vims::turns;
use crate::factory::worker::HostSource;
use crate::lock::lock;
use crate::sessions::claude::FACTORY_AUTOCOMPACT;
use crate::sessions::factory::{BODY_PATH, FactoryStart, SendRefused};

const OP_BODY1: &str = r#"{"id":"op_body1","status":"running"}"#;
const BODY1_DONE: &str = r#"{"id":"op_body1","status":"succeeded","exitCode":0}"#;
const OP_TURN1: &str = r#"{"id":"op_turn1","status":"running"}"#;
const TURN1_DONE: &str = r#"{"id":"op_turn1","status":"succeeded","exitCode":0}"#;
const OP_BODY2: &str = r#"{"id":"op_body2","status":"running"}"#;
const BODY2_DONE: &str = r#"{"id":"op_body2","status":"succeeded","exitCode":0}"#;
const OP_TURN2: &str = r#"{"id":"op_turn2","status":"running"}"#;
const RUNNING: &str = r#"{"id":"wsp_1","status":"running"}"#;
const ASLEEP: &str = r#"{"id":"wsp_1","status":"asleep"}"#;
const PAUSED: &str = r#"{"id":"wsp_1","status":"paused"}"#;
const STOPPED: &str = r#"{"id":"wsp_1","status":"stopped"}"#;

fn session() -> SessionId {
    session_id(&run(), Role::Build)
}

fn dir() -> String {
    turns::session_dir(session())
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

fn first() -> Message {
    messages::launch("acme/widgets", 7.into(), "tomkaczocha", None, BODY_PATH)
}

fn gate_failed() -> Message {
    Message::new(
        format!("The factory gate failed. Read {BODY_PATH}"),
        "make failed".into(),
    )
}

fn say(rig: &Rig, command: &str, needle: &str, reply: &str) {
    rig.fake.when(command, needle, Reply::ok(reply));
}

/// The exec calls that carry the script `marker`.
fn execs(rig: &Rig, marker: &str) -> Vec<Call> {
    rig.calls_of("exec")
        .into_iter()
        .filter(|call| call.argv().iter().any(|arg| arg.contains(marker)))
        .collect()
}

/// What follows the script's name in an exec's argv: the arguments the script is run with.
fn script_args(call: &Call) -> Vec<String> {
    let argv = call.argv();
    let at = argv
        .iter()
        .rposition(|arg| arg.starts_with("foundry-"))
        .expect("a script's name");
    argv[at + 1..].to_vec()
}

fn result_json(text: &str) -> String {
    json!({"type":"result","subtype":"success","is_error":false,"result":text,"session_id":"claude-sess-1"})
        .to_string()
}

fn published(result: &str) -> String {
    format!("gone published\n{result}\n")
}

/// Scripts the probe of one pass: its operation, which finishes at once, and what it printed.
fn probe(rig: &Rig, id: &str, logs: &str) {
    say(
        rig,
        "exec",
        "foundry:probe",
        &format!(r#"{{"id":"{id}","status":"running"}}"#),
    );
    say(
        rig,
        "operation show",
        id,
        &format!(r#"{{"id":"{id}","status":"succeeded","exitCode":0}}"#),
    );
    rig.fake.when("operation logs", id, Reply::ok(logs));
}

/// A build workspace set up, its first message sent: the body written and turn 1 launched.
fn launched(rig: &Rig) -> SessionId {
    set_up(rig);
    say(rig, "exec", "foundry:body", OP_BODY1);
    say(rig, "operation show", "op_body1", BODY1_DONE);
    say(rig, "exec", "foundry:turn", OP_TURN1);
    rig.on("show", RUNNING);
    rig.worker()
        .start_session(build_id(), start(), first())
        .expect("the session starts")
}

#[test]
fn a_headless_start_names_the_login_the_worker_acts_as_whatever_the_start_says() {
    let rig = Rig::new();
    set_up(&rig);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.on("show", RUNNING);
    let start = FactoryStart {
        login: "octo-bot".into(),
        ..start()
    };
    rig.worker()
        .start_session(build_id(), start, first())
        .expect("the session starts");
    let body = &execs(&rig, "foundry:body")[0];
    let text = String::from_utf8(body.stdin().to_vec()).unwrap();
    assert!(
        text.contains("The GitHub token in this workspace is Vims's, for tomkaczocha"),
        "{text}"
    );
}

fn view_with(rig: &Rig, state: &VimsState) -> VimsView {
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    VimsView::read(
        Some(&*rig.spy as &dyn Vims),
        state,
        &runs,
        project(),
        me(),
        Duration::ZERO,
    )
}

/// One pass's read of a turn that is launched: the turn's operation, the workspace, and the
/// probe (an id and what it prints) when the pass gets as far as asking.
fn read(
    rig: &Rig,
    state: &VimsState,
    turn_op: &str,
    workspace: &str,
    probed: Option<(&str, &str)>,
) -> VimsView {
    rig.fake.on("github", Reply::ok(tom()));
    let id: serde_json::Value = serde_json::from_str(turn_op).unwrap();
    say(rig, "operation show", id["id"].as_str().unwrap(), turn_op);
    rig.fake.on("show", Reply::ok(workspace));
    if let Some((id, logs)) = probed {
        probe(rig, id, logs);
    }
    view_with(rig, state)
}

fn seen(view: &VimsView) -> (Option<SessionState>, Option<(u64, u64, bool)>) {
    (
        HostSource::session_state(view, session()),
        HostSource::session_turn(view, session()).map(|t| (t.turn, t.prompts, t.question)),
    )
}

/// Turn 1 launched and ended well with `result`, as one holder's passes read it.
fn ended_with(rig: &Rig, result: &str) {
    launched(rig);
    let view = read(
        rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", &published(result))),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Idle), "{:?}", seen(&view));
}

// Starting a session and sending to it.

#[test]
fn start_session_writes_the_body_by_stdin_then_launches_turn_1_with_the_model_effort_and_line_on_stdin()
 {
    let rig = Rig::new();
    let id = launched(&rig);
    assert_eq!(id, session());
    let body = &execs(&rig, "foundry:body")[0];
    assert_eq!(body.key(), Some(&format!("{KEY}:body:1:1")[..]));
    assert_eq!(
        script_args(body),
        [dir(), "1".to_owned(), body.stdin().len().to_string()]
    );
    let text = String::from_utf8(body.stdin().to_vec()).unwrap();
    // The body keeps the sentence that skips the skill's account step, and says whose token it is.
    assert!(
        text.contains("Before anything else run gh api user --jq .login"),
        "{text}"
    );
    assert!(
        text.contains("The GitHub token in this workspace is Vims's, for tomkaczocha"),
        "{text}"
    );
    assert!(!text.contains("Foundry set GH_TOKEN"), "{text}");
    // Never an argument, and outside the checkout.
    assert!(
        body.argv()
            .iter()
            .all(|arg| !arg.contains("The factory daemon"))
    );
    assert!(dir().starts_with("/workspace/.foundry/"));
    assert!(!dir().starts_with("/workspace/widgets"));
    let turn = &execs(&rig, "foundry:turn")[0];
    assert_eq!(turn.key(), Some(&format!("{KEY}:turn:1:1")[..]));
    assert_eq!(
        script_args(turn),
        [
            dir(),
            "1".into(),
            turn.stdin().len().to_string(),
            "--model".into(),
            "opus".into(),
            "--effort".into(),
            "high".into(),
            "--strict-mcp-config".into(),
            "--autocompact".into(),
            FACTORY_AUTOCOMPACT.into()
        ]
    );
    let line = format!("/factory-build acme/widgets#7 {}/body-1.md\n", dir());
    assert_eq!(turn.stdin(), line.as_bytes());
    assert!(
        script_args(turn)
            .iter()
            .all(|arg| !arg.contains("factory-build"))
    );
    assert!(
        turn.argv()
            .windows(2)
            .any(|w| w == ["--cwd", "workspace/widgets"])
    );
    // The body went first, and the record held both steps before either was sent.
    let keys = rig.exec_keys();
    let body_at = keys.iter().position(|k| k.ends_with("body:1:1")).unwrap();
    let turn_at = keys.iter().position(|k| k.ends_with("turn:1:1")).unwrap();
    assert!(body_at < turn_at);
    let entry = rig.entry();
    assert_eq!(entry.attempts.get("body:1"), Some(&1));
    assert_eq!(entry.attempts.get("turn:1"), Some(&1));
    assert_eq!(entry.model.as_deref(), Some("opus"));
    assert_eq!(entry.effort.as_deref(), Some("high"));
    let launch = entry.launch.expect("the launch as asked");
    assert_eq!((launch.turn, launch.body), (1, None));
    assert!(launch.line.contains("body-1.md"));
    let held = rig.spy.seen.lock().unwrap();
    let (_, before) = held
        .iter()
        .find(|(call, _)| call.key().is_some_and(|k| k.ends_with("turn:1:1")))
        .unwrap();
    assert_eq!(before.as_ref().unwrap().attempts.get("turn:1"), Some(&1));
}

#[test]
fn a_session_is_not_started_without_a_token_a_path_for_its_body_or_a_workspace_to_start_it_in() {
    let rig = Rig::new();
    set_up(&rig);
    let calls = rig.fake.calls().len();
    // No token: the run waits, and nothing is recorded.
    assert!(matches!(
        rig.worker_without_vims()
            .start_session(build_id(), start(), first()),
        Err(WorkerError::Unreachable(_))
    ));
    assert!(rig.entry().launch.is_none());
    // A body whose line names no file.
    let nameless = Message::new("hello".into(), "body".into());
    assert!(matches!(
        rig.worker().start_session(build_id(), start(), nameless),
        Err(WorkerError::Failed(_))
    ));
    // A workspace the records do not hold.
    let other = workspace_id(&run(), Role::Resume(4));
    assert!(matches!(
        rig.worker().start_session(other, start(), first()),
        Err(WorkerError::Failed(_))
    ));
    assert_eq!(rig.fake.calls().len(), calls);
    assert!(rig.entry().launch.is_none());
}

#[test]
fn a_turn_2_after_a_failed_gate_carries_the_model_effort_and_resume_with_turn_1_s_session_id() {
    let rig = Rig::new();
    ended_with(
        &rig,
        &result_json("done\nFACTORY-DONE: https://github.com/acme/widgets/pull/9"),
    );
    // The holder writes Claude Code's session id into the record once turn 1 has reported it.
    rig.worker().tidy();
    assert_eq!(rig.entry().session.as_deref(), Some("claude-sess-1"));
    say(&rig, "exec", "foundry:body", OP_BODY2);
    say(&rig, "operation show", "op_body2", BODY2_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN2);
    rig.on("show", RUNNING);
    let count = rig
        .worker()
        .send(session(), gate_failed(), Some(1))
        .unwrap();
    assert_eq!(count, 1);
    let turn = &execs(&rig, "foundry:turn")[1];
    assert_eq!(turn.key(), Some(&format!("{KEY}:turn:2:1")[..]));
    assert_eq!(
        script_args(turn),
        [
            dir(),
            "2".into(),
            turn.stdin().len().to_string(),
            "--model".into(),
            "opus".into(),
            "--effort".into(),
            "high".into(),
            "--strict-mcp-config".into(),
            "--autocompact".into(),
            FACTORY_AUTOCOMPACT.into(),
            "--resume".into(),
            "claude-sess-1".into()
        ]
    );
    assert_eq!(
        turn.stdin(),
        format!("The factory gate failed. Read {}/body-2.md\n", dir()).as_bytes()
    );
    assert!(turn.argv().iter().all(|arg| !arg.contains("gate failed")));
    let body = &execs(&rig, "foundry:body")[1];
    assert_eq!(body.stdin(), b"make failed");
    assert_eq!(body.key(), Some(&format!("{KEY}:body:2:1")[..]));
    // Turn 1's launch has no resume.
    assert!(!script_args(&execs(&rig, "foundry:turn")[0]).contains(&"--resume".to_owned()));
}

#[test]
fn a_send_is_refused_unless_the_turn_before_ended_and_is_made_once_for_a_ledger_message() {
    let rig = Rig::new();
    launched(&rig);
    let before = rig.fake.calls().len();
    // Turn 1 has not ended.
    assert_eq!(
        rig.worker().send(session(), gate_failed(), Some(1)),
        Err(SendRefused::NotIdle)
    );
    // A session the worker does not know.
    assert_eq!(
        rig.worker().send(SessionId::random(), gate_failed(), None),
        Err(SendRefused::NoSuchSession)
    );
    assert_eq!(rig.fake.calls().len(), before);
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", &published(&result_json("ok")))),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Idle));
    // The count has risen past what the caller saw.
    assert_eq!(
        rig.worker().send(session(), gate_failed(), Some(0)),
        Err(SendRefused::CountRose { now: 1 })
    );
    // A body with a line that names no file.
    let nameless = Message::new("look".into(), "body".into());
    assert_eq!(
        rig.worker().send(session(), nameless, Some(1)),
        Err(SendRefused::BodyWithoutPath)
    );
    say(&rig, "exec", "foundry:body", OP_BODY2);
    say(&rig, "operation show", "op_body2", BODY2_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN2);
    rig.on("show", RUNNING);
    assert_eq!(rig.worker().send(session(), gate_failed(), Some(1)), Ok(1));
    // The same ledger message again, with the count it was sent with: the count rose.
    assert_eq!(
        rig.worker().send(session(), gate_failed(), Some(1)),
        Err(SendRefused::CountRose { now: 2 })
    );
    assert_eq!(execs(&rig, "foundry:turn").len(), 2);
    // Turn 2 has not ended, so a send with no count is not idle either.
    assert_eq!(
        rig.worker().send(session(), gate_failed(), None),
        Err(SendRefused::NotIdle)
    );
}

#[test]
fn a_send_with_no_body_writes_none_and_a_reminder_is_a_turn() {
    let rig = Rig::new();
    ended_with(&rig, &result_json("ok"));
    rig.worker().tidy();
    say(&rig, "exec", "foundry:turn", OP_TURN2);
    rig.on("show", RUNNING);
    let reminder = Message {
        line: "Please end with FACTORY-DONE <url>".into(),
        body: None,
    };
    assert_eq!(rig.worker().send(session(), reminder, Some(1)), Ok(1));
    assert_eq!(execs(&rig, "foundry:body").len(), 1, "only turn 1's body");
    assert!(!rig.entry().attempts.contains_key("body:2"));
    assert_eq!(
        execs(&rig, "foundry:turn")[1].stdin(),
        b"Please end with FACTORY-DONE <url>\n"
    );
}

mod skills {
    use super::*;
    use crate::factory::vims::worker::turns::TurnSeen;

    const MARKER: &str = "foundry:skills";
    const OP_SKILLS: &str = r#"{"id":"op_skills","status":"running"}"#;
    const SKILLS_DONE: &str = r#"{"id":"op_skills","status":"succeeded","exitCode":0}"#;
    const SKILLS_FAILED: &str = r#"{"id":"op_skills","status":"succeeded","exitCode":1}"#;
    const REASON: &str = "the skills hub did not reach the Vims workspace";
    const INSTALL: &str = "; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh";

    fn says_not_reached(said: &str) {
        assert!(said.starts_with(&format!("{REASON}{INSTALL}")), "{said}");
    }

    fn key(attempt: u32) -> String {
        format!("{KEY}:skills:{attempt}")
    }

    fn entries(tar: &[u8]) -> Vec<String> {
        tar::Archive::new(tar)
            .entries()
            .unwrap()
            .map(|entry| String::from_utf8(entry.unwrap().path_bytes().into_owned()).unwrap())
            .collect()
    }

    fn turn_1(rig: &Rig) {
        say(rig, "exec", "foundry:turn", OP_TURN1);
    }

    fn hubbed() -> Rig {
        let rig = Rig::unstubbed();
        set_up(&rig);
        say(&rig, "exec", "foundry:body", OP_BODY1);
        say(&rig, "operation show", "op_body1", BODY1_DONE);
        for _ in 0..12 {
            rig.on("show", RUNNING);
        }
        rig
    }

    fn start_with(worker: &VimsWorker<'_>) {
        let id = worker
            .start_session(build_id(), start(), first())
            .expect("the session starts");
        assert_eq!(id, session());
    }

    fn begin(rig: &Rig) {
        start_with(&rig.worker());
    }

    fn without_hub(rig: &Rig) -> VimsWorker<'_> {
        VimsWorker::read(
            Some(rig.spy.clone()),
            rig.state.clone(),
            &rig.store,
            &AlwaysHeld(3),
            &rig.hub,
            Rig::scope(),
        )
        .unwrap()
        .with_wall(rig.wall())
    }

    fn sent(rig: &Rig) -> Vec<String> {
        execs(rig, MARKER)
            .iter()
            .map(|call| call.key().unwrap().to_owned())
            .collect()
    }

    fn turns(rig: &Rig) -> usize {
        execs(rig, "foundry:turn").len()
    }

    fn has_step(rig: &Rig) -> bool {
        rig.entry().attempts.contains_key("skills")
    }

    fn refusal(rig: &Rig) -> Option<String> {
        match rig.state.turn_seen(workspace_id(&run(), Role::Build), 1) {
            Some(TurnSeen::Refused(why)) => Some(why),
            _ => None,
        }
    }

    fn tar_text(tar: &[u8], path: &str) -> Option<String> {
        use std::io::Read as _;
        for entry in tar::Archive::new(tar).entries().unwrap() {
            let mut entry = entry.unwrap();
            if entry.path_bytes().as_ref() == path.as_bytes() {
                let mut text = String::new();
                entry.read_to_string(&mut text).unwrap();
                return Some(text);
            }
        }
        None
    }

    mod project_builder {
        use super::*;

        fn begin_with(rig: &Rig, builder: &str) {
            let first = Message::new(
                format!("/{builder} acme/widgets#7 {BODY_PATH}"),
                "the brief".into(),
            );
            rig.worker()
                .start_session(build_id(), start(), first)
                .expect("the session starts");
        }

        #[test]
        fn a_hub_with_the_builder_and_no_factory_build_is_sent_and_turn_1_checks_for_the_builder() {
            let rig = hubbed();
            std::fs::remove_dir_all(rig.skills.join("factory-build")).unwrap();
            write_hub_skill(
                &rig.skills,
                "acme-build",
                "---\nname: acme-build\n---\nbody\n",
            );
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            begin_with(&rig, "acme-build");
            for _ in 0..4 {
                rig.worker().tidy();
            }
            assert_eq!(refusal(&rig), None);
            let packed = entries(execs(&rig, MARKER)[0].stdin());
            assert!(
                packed
                    .iter()
                    .any(|path| path == ".claude/skills/acme-build/SKILL.md"),
                "{packed:?}"
            );
            let launched = execs(&rig, "foundry:turn")[0].argv().join(" ");
            assert!(
                launched.contains("skills/acme-build/SKILL.md"),
                "{launched}"
            );
            assert!(!launched.contains("factory-build"), "{launched}");
        }

        #[test]
        fn a_hub_without_the_builder_launches_nothing_and_the_refusal_names_it() {
            let rig = hubbed();
            begin_with(&rig, "acme-build");
            for _ in 0..4 {
                rig.worker().tidy();
            }
            assert_eq!(turns(&rig), 0);
            let said = refusal(&rig).expect("the run is stuck");
            assert!(said.starts_with(REASON), "{said}");
            assert!(said.contains("acme-build"), "{said}");
            assert!(!said.contains("factory-build"), "{said}");
        }
    }

    mod hub_delivery {
        use super::*;

        fn not_launched(rig: &Rig, why: &str) {
            assert_eq!(turns(rig), 0, "turn 1 was launched");
            assert!(has_step(rig), "the skills step was dropped");
            let said = refusal(rig).expect("the run is stuck");
            assert!(said.contains(why), "{said}");
        }

        fn not_reached(rig: &Rig) {
            not_launched(rig, REASON);
            says_not_reached(&refusal(rig).expect("the run is stuck"));
        }

        #[test]
        fn the_hub_is_sent_after_the_body_and_before_turn_1_whatever_the_settings_hold() {
            use foundry_proto::ids::SkillId;
            use foundry_proto::settings::Skill;
            let rig = hubbed();
            {
                let mut store = crate::lock::lock(&rig.store);
                let mut next = store.settings().unwrap();
                next.seq += 1;
                let held = Skill {
                    id: SkillId::random(),
                    name: "review".into(),
                    description: "Checks the review chores.".into(),
                    digest: "a".repeat(64),
                    size: 1,
                    files: 1,
                };
                next.skills.insert(held.id, held);
                assert!(store.apply_settings(next).unwrap());
            }
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            begin(&rig);
            assert_eq!(sent(&rig), [key(1)]);
            let call = &execs(&rig, MARKER)[0];
            assert_eq!(
                script_args(call),
                [
                    format!("{}/skills", dir()),
                    key(1),
                    call.stdin().len().to_string()
                ]
            );
            let paths = entries(call.stdin());
            assert!(
                paths
                    .iter()
                    .any(|path| path == ".claude/skills/factory-build/SKILL.md"),
                "{paths:?}"
            );
            assert!(paths.iter().any(|path| path == "lessons-prompt.md"));
            assert!(
                paths.iter().all(|path| !path.starts_with("foundry")),
                "{paths:?}"
            );
            let prompt = tar_text(call.stdin(), "lessons-prompt.md").unwrap();
            assert!(prompt.contains(&format!("{}/skills", dir())), "{prompt}");
            let local = rig.skills.to_string_lossy().into_owned();
            assert!(!prompt.contains(&local), "{prompt}");
            let keys = rig.exec_keys();
            let at = |end: &str| keys.iter().position(|k| k.ends_with(end)).unwrap();
            assert!(at("body:1:1") < at("skills:1"));
            assert!(at("skills:1") < at("turn:1:1"));
            assert!(!has_step(&rig));
            assert_eq!(turns(&rig), 1);
            assert_eq!(refusal(&rig), None);
        }

        #[test]
        fn every_session_carries_the_step_and_waits_for_a_delivery_still_running() {
            let rig = hubbed();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", OP_SKILLS);
            begin(&rig);
            assert!(has_step(&rig));
            assert_eq!(turns(&rig), 0);
            assert_eq!(refusal(&rig), None);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            rig.worker().tidy();
            assert!(!has_step(&rig));
            assert_eq!(turns(&rig), 1);
            assert_eq!(sent(&rig), [key(1)]);
        }

        #[test]
        fn a_delivery_that_failed_leaves_turn_1_unlaunched_and_the_run_stuck() {
            let rig = hubbed();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_FAILED);
            turn_1(&rig);
            begin(&rig);
            rig.worker().tidy();
            not_reached(&rig);
        }

        #[test]
        fn a_delivery_vims_refuses_leaves_turn_1_unlaunched_and_the_run_stuck() {
            let rig = hubbed();
            rig.fake
                .when("exec", MARKER, Reply::refused("INVALID_ARGUMENT", "no"));
            turn_1(&rig);
            begin(&rig);
            rig.worker().tidy();
            not_reached(&rig);
        }

        #[test]
        fn a_worker_with_no_hub_leaves_turn_1_unlaunched_and_sends_nothing() {
            let rig = hubbed();
            turn_1(&rig);
            start_with(&without_hub(&rig));
            not_reached(&rig);
            assert!(sent(&rig).is_empty());
        }

        #[test]
        fn a_hub_that_lost_factory_build_since_the_placement_sends_nothing() {
            let rig = hubbed();
            turn_1(&rig);
            std::fs::remove_dir_all(rig.skills.join("factory-build")).unwrap();
            begin(&rig);
            not_reached(&rig);
            assert!(sent(&rig).is_empty());
        }

        #[test]
        fn a_factory_build_over_the_vims_limit_sends_nothing_and_says_how_big_it_is() {
            let rig = hubbed();
            turn_1(&rig);
            let big = rig.skills.join("factory-build").join("big.bin");
            std::fs::write(&big, vec![b'a'; 11 * 1024 * 1024]).unwrap();
            begin(&rig);
            not_launched(&rig, "over the Vims limit");
            let said = refusal(&rig).expect("the run is stuck");
            assert!(!said.contains(INSTALL), "{said}");
            assert!(sent(&rig).is_empty());
        }

        #[test]
        fn a_second_skill_over_the_per_skill_cap_is_left_out_and_warned_about_by_name() {
            let logged = crate::test_log::Logged::everywhere();
            let rig = hubbed();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            let heavy = rig.skills.join("heavyweight-skill-1909");
            std::fs::create_dir_all(&heavy).unwrap();
            std::fs::write(
                heavy.join("SKILL.md"),
                "---\nname: heavyweight-skill-1909\ndescription: d\n---\n",
            )
            .unwrap();
            std::fs::write(heavy.join("big.bin"), vec![b'a'; 11 * 1024 * 1024]).unwrap();
            begin(&rig);
            assert_eq!(sent(&rig), [key(1)]);
            let paths = entries(execs(&rig, MARKER)[0].stdin());
            assert!(
                paths
                    .iter()
                    .all(|path| !path.contains("heavyweight-skill-1909")),
                "{paths:?}"
            );
            let warnings = logged.warnings();
            assert!(
                warnings.iter().any(|line| {
                    line.contains("heavyweight-skill-1909") && line.contains("over the Vims limit")
                }),
                "{warnings:?}"
            );
        }

        #[test]
        fn the_lines_gathered_before_a_refusal_reach_the_log() {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let logged = crate::test_log::Logged::everywhere();
            let rig = hubbed();
            turn_1(&rig);
            let helper = rig.skills.join("factory-build").join("helper-1909.txt");
            std::fs::write(&helper, "h").unwrap();
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read(&helper).is_ok() {
                return;
            }
            let alpha = rig.skills.join("alpha-skill-1909");
            std::fs::create_dir_all(&alpha).unwrap();
            std::fs::write(
                alpha.join("SKILL.md"),
                "---\nname: alpha-skill-1909\ndescription: d\n---\n",
            )
            .unwrap();
            symlink(rig.skills.join("nothing-1909"), alpha.join("dangling")).unwrap();
            begin(&rig);
            not_launched(&rig, "factory-build/helper-1909.txt could not be read");
            says_not_reached(&refusal(&rig).expect("the run is stuck"));
            assert!(sent(&rig).is_empty());
            let warnings = logged.warnings();
            assert!(
                warnings.iter().any(|line| {
                    line.contains("factory-build/helper-1909.txt") && line.contains("left out")
                }),
                "{warnings:?}"
            );
            assert!(
                warnings
                    .iter()
                    .any(|line| line.contains("alpha-skill-1909/dangling")),
                "{warnings:?}"
            );
        }

        #[test]
        fn a_restart_after_a_failed_delivery_still_launches_nothing() {
            let rig = hubbed();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_FAILED);
            turn_1(&rig);
            begin(&rig);
            rig.worker().tidy();
            not_reached(&rig);
            let fresh = rig.worker_with(Arc::default());
            fresh.tidy();
            fresh.tidy();
            assert_eq!(turns(&rig), 0);
            assert!(has_step(&rig));
        }

        fn other_machine(rig: &Rig, state: Arc<VimsState>) -> VimsWorker<'_> {
            let mut scope = Rig::scope();
            scope.me = MachineId::random();
            VimsWorker::read(
                Some(rig.spy.clone()),
                state,
                &rig.store,
                &AlwaysHeld(3),
                &rig.hub,
                scope,
            )
            .unwrap()
            .with_wall(rig.wall())
            .with_skills(rig.skills.clone())
        }

        fn placed_by(rig: &Rig) -> Option<MachineId> {
            let held = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
            held.into_iter().find_map(|h| {
                let HostRunBody::Vims(v) = h.body;
                v.placed_by
            })
        }

        #[test]
        fn the_machine_that_creates_a_run_is_recorded_as_its_placer() {
            let rig = hubbed();
            assert_eq!(placed_by(&rig), Some(me()));
        }

        #[test]
        fn a_finished_delivery_is_reused_and_the_placer_is_kept() {
            let rig = hubbed();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", OP_SKILLS);
            begin(&rig);
            assert_eq!(sent(&rig), [key(1)]);
            assert_eq!(turns(&rig), 0);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            for _ in 0..3 {
                rig.worker().tidy();
            }
            assert_eq!(sent(&rig), [key(1)], "no second delivery");
            assert_eq!(turns(&rig), 1);
            assert!(!has_step(&rig));
            assert_eq!(placed_by(&rig), Some(me()));
        }

        #[test]
        fn a_takeover_with_no_delivery_from_the_placing_machine_makes_the_run_stuck() {
            let rig = hubbed();
            start_with(&without_hub(&rig));
            let state: Arc<VimsState> = Arc::default();
            let taker = other_machine(&rig, state.clone());
            for _ in 0..3 {
                let _ = taker.start_session(build_id(), start(), first());
            }
            assert!(sent(&rig).is_empty());
            assert_eq!(turns(&rig), 0);
            assert!(has_step(&rig));
            let said = match state.turn_seen(workspace_id(&run(), Role::Build), 1) {
                Some(TurnSeen::Refused(why)) => why,
                other => panic!("the run is stuck: {other:?}"),
            };
            assert!(said.contains("placed by another machine"), "{said}");
            assert_eq!(placed_by(&rig), Some(me()));
        }

        fn running_body() -> Rig {
            let rig = Rig::unstubbed();
            set_up(&rig);
            rig.on("show", RUNNING);
            say(&rig, "exec", "foundry:body", OP_BODY1);
            say(&rig, "operation show", "op_body1", OP_BODY1);
            rig
        }

        fn lookups(rig: &Rig) -> usize {
            rig.calls_of("operation list")
                .iter()
                .filter(|call| call.argv().iter().any(|arg| arg.contains(":skills:")))
                .count()
        }

        fn taken_by_the_placer(rig: &Rig) {
            for _ in 0..3 {
                rig.on("templates show", &template());
            }
            rig.fake.when("operation list", ":turn:", Reply::ok("[]"));
            rig.fake.when(
                "operation list",
                &key(1),
                Reply::ok(format!("[{OP_SKILLS}]")),
            );
        }

        fn placed_elsewhere(rig: &Rig) -> MachineId {
            let other = MachineId::random();
            rig.worker()
                .write(&run(), |v| v.placed_by = Some(other))
                .unwrap();
            other
        }

        fn taker_runs(rig: &Rig, state: &Arc<VimsState>) {
            for _ in 0..3 {
                rig.on("templates show", &template());
            }
            let taker = rig.worker_with(state.clone());
            let _ = taker.start_session(build_id(), start(), first());
            for _ in 0..3 {
                taker.tidy();
            }
        }

        fn launched_for(rig: &Rig, state: &Arc<VimsState>) {
            assert_eq!(turns(rig), 1);
            assert!(!has_step(rig));
            assert!(!matches!(
                state.turn_seen(workspace_id(&run(), Role::Build), 1),
                Some(TurnSeen::Refused(_))
            ));
        }

        #[test]
        fn an_unreadable_lookup_counts_as_an_attempt_and_the_run_is_stuck_once_they_are_used_up() {
            let rig = hubbed();
            for _ in 0..6 {
                rig.fake
                    .when("operation list", ":skills:", Reply::timeout());
            }
            turn_1(&rig);
            begin(&rig);
            assert_eq!(rig.entry().attempts.get("skills"), Some(&2));
            assert_eq!(refusal(&rig), None);
            rig.worker().tidy();
            assert_eq!(rig.entry().attempts.get("skills"), Some(&3));
            assert_eq!(refusal(&rig), None);
            rig.worker().tidy();
            assert_eq!(turns(&rig), 0);
            assert!(sent(&rig).is_empty());
            assert!(execs(&rig, MARKER).is_empty());
            let said = refusal(&rig).expect("the run is stuck");
            says_not_reached(&said);
            assert!(said.contains("could not be looked up"), "{said}");
            assert!(said.contains("attempts are used up"), "{said}");
        }

        #[test]
        fn an_operation_that_cannot_be_read_counts_as_an_attempt_and_the_run_is_stuck_once_they_are_used_up()
         {
            let rig = hubbed();
            for _ in 0..3 {
                say(&rig, "exec", MARKER, OP_SKILLS);
            }
            for _ in 0..6 {
                rig.fake
                    .when("operation show", "op_skills", Reply::timeout());
            }
            turn_1(&rig);
            begin(&rig);
            assert_eq!(rig.entry().attempts.get("skills"), Some(&2));
            assert_eq!(refusal(&rig), None);
            rig.worker().tidy();
            assert_eq!(rig.entry().attempts.get("skills"), Some(&3));
            assert_eq!(refusal(&rig), None);
            rig.worker().tidy();
            assert_eq!(turns(&rig), 0);
            let said = refusal(&rig).expect("the run is stuck");
            says_not_reached(&said);
            assert!(said.contains("could not be read"), "{said}");
            assert!(said.contains("attempts are used up"), "{said}");
        }

        #[test]
        fn a_takeover_whose_lookup_fails_once_moves_on_and_still_reuses_the_placers_delivery() {
            let rig = hubbed();
            start_with(&without_hub(&rig));
            rig.fake.when("operation list", &key(1), Reply::timeout());
            taken_by_the_placer(&rig);
            rig.fake.when("operation list", &key(2), Reply::ok("[]"));
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            let state: Arc<VimsState> = Arc::default();
            let placer = placed_elsewhere(&rig);
            let taker = rig.worker_with(state.clone());
            let _ = taker.start_session(build_id(), start(), first());
            assert_eq!(rig.entry().attempts.get("skills"), Some(&2));
            assert_eq!(refusal_in(&state), None);
            for _ in 0..4 {
                taker.tidy();
            }
            assert!(sent(&rig).is_empty());
            assert!(execs(&rig, MARKER).is_empty());
            assert_eq!(refusal_in(&state), None);
            assert_eq!(placed_by(&rig), Some(placer));
            launched_for(&rig, &state);
        }

        #[test]
        fn a_takeover_whose_reused_operation_cannot_be_read_is_stuck_once_its_attempts_are_used_up()
        {
            let rig = hubbed();
            start_with(&without_hub(&rig));
            for _ in 0..3 {
                rig.on("templates show", &template());
            }
            rig.fake.when("operation list", ":turn:", Reply::ok("[]"));
            for _ in 0..40 {
                rig.fake.when(
                    "operation list",
                    &key(1),
                    Reply::ok(format!("[{OP_SKILLS}]")),
                );
                rig.fake.when("operation list", &key(2), Reply::ok("[]"));
                rig.fake.when("operation list", &key(3), Reply::ok("[]"));
                rig.fake
                    .when("operation show", "op_skills", Reply::timeout());
            }
            turn_1(&rig);
            let state: Arc<VimsState> = Arc::default();
            placed_elsewhere(&rig);
            let taker = rig.worker_with(state.clone());
            let _ = taker.start_session(build_id(), start(), first());
            for _ in 0..8 {
                taker.tidy();
            }
            assert!(sent(&rig).is_empty());
            assert_eq!(turns(&rig), 0);
            let said = refusal_in(&state).expect("the run is stuck");
            assert!(said.contains("its operation could not be read"), "{said}");
            assert!(said.contains("attempts are used up"), "{said}");
        }

        #[test]
        fn a_takeover_whose_lookup_of_another_key_keeps_failing_is_stuck_once_its_attempts_are_used_up()
         {
            let rig = hubbed();
            start_with(&without_hub(&rig));
            for _ in 0..3 {
                rig.on("templates show", &template());
            }
            rig.fake.when("operation list", ":turn:", Reply::ok("[]"));
            for _ in 0..40 {
                rig.fake.when("operation list", &key(1), Reply::ok("[]"));
                rig.fake.when("operation list", &key(2), Reply::timeout());
                rig.fake.when("operation list", &key(3), Reply::timeout());
            }
            turn_1(&rig);
            let state: Arc<VimsState> = Arc::default();
            placed_elsewhere(&rig);
            let taker = rig.worker_with(state.clone());
            let _ = taker.start_session(build_id(), start(), first());
            for _ in 0..8 {
                taker.tidy();
            }
            assert!(sent(&rig).is_empty());
            assert_eq!(turns(&rig), 0);
            let said = refusal_in(&state).expect("the run is stuck");
            assert!(said.contains("could not be looked up"), "{said}");
            assert!(said.contains("attempts are used up"), "{said}");
        }

        fn refusal_in(state: &Arc<VimsState>) -> Option<String> {
            match state.turn_seen(workspace_id(&run(), Role::Build), 1) {
                Some(TurnSeen::Refused(why)) => Some(why),
                _ => None,
            }
        }

        #[test]
        fn a_takeover_reuses_the_delivery_the_placing_machine_sent_under_the_runs_key() {
            let rig = hubbed();
            start_with(&without_hub(&rig));
            taken_by_the_placer(&rig);
            say(&rig, "operation show", "op_skills", OP_SKILLS);
            let state: Arc<VimsState> = Arc::default();
            let placer = placed_elsewhere(&rig);
            let taker = rig.worker_with(state.clone());
            let _ = taker.start_session(build_id(), start(), first());
            assert_eq!(turns(&rig), 0);
            assert_eq!(refusal_in(&state), None);
            assert!(has_step(&rig));
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            for _ in 0..3 {
                taker.tidy();
            }
            assert!(sent(&rig).is_empty(), "the taker sent a delivery");
            assert_eq!(placed_by(&rig), Some(placer));
            launched_for(&rig, &state);
            let turn = &execs(&rig, "foundry:turn")[0];
            assert!(turn.argv().iter().any(|arg| arg.contains("skills")));
        }

        #[test]
        fn a_run_with_no_recorded_placer_delivers_from_the_hub_of_the_machine_that_starts_it() {
            let rig = hubbed();
            rig.worker().write(&run(), |v| v.placed_by = None).unwrap();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            let state: Arc<VimsState> = Arc::default();
            taker_runs(&rig, &state);
            assert_eq!(sent(&rig), [key(1)]);
            launched_for(&rig, &state);
        }

        #[test]
        fn a_feedback_session_a_non_placing_machine_starts_after_turn_1_is_delivered_from_its_own_hub()
         {
            let rig = hubbed();
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            begin(&rig);
            rig.worker().tidy();
            assert_eq!(turns(&rig), 1);
            assert!(!has_step(&rig));
            let placer = placed_elsewhere(&rig);
            let feedback = workspace_id(&run(), Role::Feedback(1));
            rig.worker()
                .write(&run(), |v| {
                    let mut entry = v.workspaces[0].clone();
                    entry.role = Role::Feedback(1);
                    entry.attempts.clear();
                    entry.session = None;
                    entry.launch = None;
                    v.workspaces.push(entry);
                })
                .unwrap();
            let state: Arc<VimsState> = Arc::default();
            for _ in 0..3 {
                rig.on("templates show", &template());
                say(&rig, "exec", "foundry:body", OP_BODY1);
                say(&rig, "operation show", "op_body1", BODY1_DONE);
                say(&rig, "exec", MARKER, OP_SKILLS);
                say(&rig, "operation show", "op_skills", SKILLS_DONE);
                turn_1(&rig);
                rig.on("show", RUNNING);
            }
            let taker = rig.worker_with(state.clone());
            let _ = taker.start_session(feedback, start(), first());
            for _ in 0..4 {
                taker.tidy();
            }
            let delivered = execs(&rig, MARKER);
            assert_eq!(delivered.len(), 2, "the feedback session was delivered");
            assert!(delivered[1].key().unwrap().contains(":f1:skills:"));
            assert_eq!(turns(&rig), 2, "the feedback turn 1 launched");
            assert!(!matches!(
                state.turn_seen(feedback, 1),
                Some(TurnSeen::Refused(_))
            ));
            assert_eq!(placed_by(&rig), Some(placer));
        }

        #[test]
        fn a_workspace_that_does_not_run_is_sent_nothing_and_the_step_waits() {
            let rig = running_body();
            begin(&rig);
            say(&rig, "operation show", "op_body1", BODY1_DONE);
            rig.on("show", STOPPED);
            rig.worker().tidy();
            assert!(sent(&rig).is_empty());
            assert!(has_step(&rig));
            assert_eq!(rig.entry().attempts.get("skills"), Some(&1));
            assert_eq!(turns(&rig), 0);
            assert_eq!(refusal(&rig), None);
            rig.on("show", RUNNING);
            say(&rig, "exec", MARKER, OP_SKILLS);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1)]);
            assert!(!has_step(&rig));
            assert_eq!(turns(&rig), 1);
        }

        #[test]
        fn a_workspace_vims_put_to_sleep_is_started_and_nothing_is_built_or_sent() {
            let rig = running_body();
            begin(&rig);
            say(&rig, "operation show", "op_body1", BODY1_DONE);
            rig.on("show", ASLEEP);
            rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
            rig.worker().tidy();
            assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
            assert!(sent(&rig).is_empty());
            assert!(has_step(&rig));
            assert_eq!(rig.entry().attempts.get("skills"), Some(&1));
            assert_eq!(turns(&rig), 0);
        }

        #[test]
        fn a_sleeping_workspace_is_not_started_for_a_hub_that_lost_factory_build() {
            let rig = running_body();
            begin(&rig);
            say(&rig, "operation show", "op_body1", BODY1_DONE);
            rig.on("show", ASLEEP);
            rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
            std::fs::remove_dir_all(rig.skills.join("factory-build")).unwrap();
            rig.worker().tidy();
            assert!(keys_of(&rig, "start").is_empty());
            assert!(sent(&rig).is_empty());
            let said = refusal(&rig).expect("the run is stuck");
            says_not_reached(&said);
        }

        #[test]
        fn an_unanswered_exec_counts_as_an_attempt_once_its_key_is_found_never_taken() {
            let rig = hubbed();
            for _ in 0..3 {
                rig.fake.when("exec", MARKER, Reply::timeout());
            }
            turn_1(&rig);
            begin(&rig);
            assert_eq!(sent(&rig), [key(1)]);
            let before = lookups(&rig);
            rig.worker().tidy();
            assert_eq!(lookups(&rig), before + 1, "the key just sent is looked up");
            assert_eq!(rig.entry().attempts.get("skills"), Some(&2));
            assert_eq!(sent(&rig), [key(1)]);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1), key(2)]);
            rig.worker().tidy();
            assert_eq!(rig.entry().attempts.get("skills"), Some(&3));
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1), key(2), key(3)]);
            assert_eq!(turns(&rig), 0);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1), key(2), key(3)]);
            assert_eq!(turns(&rig), 0);
            let said = refusal(&rig).expect("the run is stuck");
            says_not_reached(&said);
            assert!(said.contains("attempts are used up"), "{said}");
        }

        #[test]
        fn a_precondition_refusal_is_sent_again_at_most_the_attempts_then_the_run_is_stuck() {
            let rig = hubbed();
            for _ in 0..3 {
                rig.fake.when(
                    "exec",
                    MARKER,
                    Reply::refused("PRECONDITION_FAILED", "not running"),
                );
            }
            turn_1(&rig);
            begin(&rig);
            assert_eq!(sent(&rig), [key(1)]);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1), key(2)]);
            assert_eq!(turns(&rig), 0);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1), key(2), key(3)]);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1), key(2), key(3)]);
            assert_eq!(turns(&rig), 0);
            let said = refusal(&rig).expect("the run is stuck");
            says_not_reached(&said);
        }

        #[test]
        fn a_key_just_sent_whose_answer_was_lost_is_found_and_polled_and_never_sent_again() {
            let rig = hubbed();
            rig.fake
                .when("exec", MARKER, Reply::ok(OP_SKILLS).dropped());
            say(&rig, "operation show", "op_skills", OP_SKILLS);
            begin(&rig);
            rig.worker().tidy();
            assert!(has_step(&rig));
            assert_eq!(rig.entry().attempts.get("skills"), Some(&1));
            assert_eq!(turns(&rig), 0);
            say(&rig, "operation show", "op_skills", SKILLS_DONE);
            turn_1(&rig);
            rig.worker().tidy();
            assert_eq!(sent(&rig), [key(1)]);
            assert!(!has_step(&rig));
            assert_eq!(turns(&rig), 1);
        }
    }
}

// A turn launched once.

#[test]
fn a_turn_whose_start_is_sent_twice_or_whose_answer_is_lost_is_started_once() {
    // Sent twice.
    let rig = Rig::new();
    launched(&rig);
    let again = rig
        .worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(again, session());
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    assert_eq!(execs(&rig, "foundry:body").len(), 1);

    // Its answer lost: Vims took the call, and the key finds its operation.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake
        .when("exec", "foundry:turn", Reply::ok(OP_TURN1).dropped());
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.worker().tidy();
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);

    // Vims never took it: sent again under the same key, and only once.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when("exec", "foundry:turn", Reply::timeout());
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    rig.on("show", RUNNING);
    rig.worker().tidy();
    rig.worker().tidy();
    let sent = execs(&rig, "foundry:turn");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].key(), sent[1].key());
}

#[test]
fn a_body_still_being_written_holds_back_the_turn_and_one_that_failed_launches_nothing() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", OP_BODY1);
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert!(execs(&rig, "foundry:turn").is_empty());
    assert!(rig.entry().launch.unwrap().body.is_some());
    // The body is written, and the next pass launches the turn.
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.on("show", RUNNING);
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    assert_eq!(rig.entry().launch.unwrap().body, None);

    // A body that could not be written is a launch that cannot happen: refused with the output.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(
        &rig,
        "operation show",
        "op_body1",
        r#"{"id":"op_body1","status":"succeeded","exitCode":5}"#,
    );
    rig.fake.when(
        "operation logs",
        "op_body1",
        Reply::ok("mkdir: cannot create directory"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.worker().tidy();
    assert!(execs(&rig, "foundry:turn").is_empty());
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("cannot create directory"), "{reason}");
}

#[test]
fn a_turn_launch_whose_stream_ends_in_a_failure_before_its_folder_is_refused_with_its_output() {
    let rig = Rig::new();
    set_up(&rig);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when(
        "exec",
        "foundry:turn",
        Reply::exit(
            3,
            crate::factory::vims::fake::real::exec_streamed("op_turn1", "wsp_1", "", 3),
            "",
        ),
    );
    rig.on("show", RUNNING);
    rig.worker()
        .start_session(build_id(), start(), first())
        .expect("the session starts");
    rig.fake.when(
        "operation logs",
        "op_turn1",
        Reply::ok("turn 0 has no published result"),
    );
    let view = read(
        &rig,
        &rig.state,
        r#"{"id":"op_turn1","status":"succeeded","exitCode":3}"#,
        RUNNING,
        Some(("op_probe1", "nofolder\n")),
    );
    let reason = HostSource::session_refused(&view, session()).expect("the run is stuck with it");
    assert!(reason.contains("has no published result"), "{reason}");
}

#[test]
fn a_turn_script_that_failed_before_its_folder_is_refused_with_its_output_and_sent_no_second_time()
{
    let rig = Rig::new();
    launched(&rig);
    let failed = r#"{"id":"op_turn1","status":"succeeded","exitCode":3}"#;
    rig.fake.when(
        "operation logs",
        "op_turn1",
        Reply::ok("turn 0 has no published result; token ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC"),
    );
    let view = read(
        &rig,
        &rig.state,
        failed,
        RUNNING,
        Some(("op_probe1", "nofolder\n")),
    );
    let reason = HostSource::session_refused(&view, session()).expect("the run is stuck with it");
    assert!(reason.contains("has no published result"), "{reason}");
    assert!(
        !reason.contains("ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC"),
        "{reason}"
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    // The next passes say the same and read nothing more of the turn, and tidy sends no
    // second `turn:1`.
    let calls = rig.fake.calls().len();
    rig.fake.on("github", Reply::ok(tom()));
    let again = view_with(&rig, &rig.state);
    assert_eq!(HostSource::session_refused(&again, session()), Some(reason));
    assert_eq!(rig.fake.calls().len(), calls + 1, "only the github read");
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    // A resume is spent on nothing: the turn reads as working, never as lost.
    assert!(matches!(
        rig.worker().turn(session(), 1),
        Err(WorkerError::Failed(_))
    ));
}

#[test]
fn a_turn_with_no_supervisor_id_and_one_whose_launch_cannot_be_told_are_waited_on() {
    // The operation finished and the folder holds no process id.
    let rig = Rig::new();
    launched(&rig);
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "nopid\n")),
    );
    assert_eq!(
        seen(&view),
        (Some(SessionState::Working), Some((0, 1, false)))
    );
    assert_eq!(HostSource::session_refused(&view, session()), None);
    assert!(matches!(
        rig.worker().turn(session(), 1),
        Err(WorkerError::Unreachable(_))
    ));
    assert_eq!(
        rig.worker().send(session(), gate_failed(), Some(1)),
        Err(SendRefused::NotIdle)
    );
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);

    // An operation that ended with no exit code, and no folder: whether it ran cannot be told.
    let rig = Rig::new();
    launched(&rig);
    let lost = r#"{"id":"op_turn1","status":"failed","error":{"code":"HOST_COMMAND_TIMEOUT"}}"#;
    let view = read(
        &rig,
        &rig.state,
        lost,
        RUNNING,
        Some(("op_probe1", "nofolder\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    assert_eq!(HostSource::session_refused(&view, session()), None);
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);

    // A lookup of the launch that cannot be read, by a holder that never saw it.
    let rig = Rig::new();
    launched(&rig);
    rig.fake.on("github", Reply::ok(tom()));
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    let view = view_with(&rig, &VimsState::default());
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    assert_eq!(HostSource::session_refused(&view, session()), None);
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.worker_with(Arc::default()).tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
}

// What a pass reads of a turn.

#[test]
fn a_supervisor_gone_with_no_result_or_a_result_that_says_error_is_an_interruption_and_a_denial_is_stuck()
 {
    // Killed: no result.
    let rig = Rig::new();
    launched(&rig);
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "gone none\n")),
    );
    assert_eq!(
        seen(&view),
        (Some(SessionState::Failed), Some((0, 1, false)))
    );
    assert!(matches!(
        rig.worker().turn(session(), 1),
        Err(WorkerError::NotWritten(_))
    ));
    // Not read again: the turn is known lost.
    let calls = rig.fake.calls().len();
    rig.fake.on("github", Reply::ok(tom()));
    let again = view_with(&rig, &rig.state);
    assert_eq!(seen(&again).0, Some(SessionState::Failed));
    assert_eq!(rig.fake.calls().len(), calls + 1);

    // A published result whose bytes cannot be read is read again on the next passes; the
    // third such read is a turn lost.
    let rig = Rig::new();
    launched(&rig);
    for pass in 1..=3 {
        let id = format!("op_probe{pass}");
        let view = read(
            &rig,
            &rig.state,
            TURN1_DONE,
            RUNNING,
            Some((&id, "gone published\nnot json\n")),
        );
        let shown = if pass < 3 {
            SessionState::Working
        } else {
            SessionState::Failed
        };
        assert_eq!(seen(&view).0, Some(shown), "pass {pass}");
    }
    assert_eq!(execs(&rig, "foundry:probe").len(), 3);
    // One read that fails, then one that reads: the turn ended as it said.
    let rig = Rig::new();
    launched(&rig);
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "gone published\nnot json\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe2", &published(&result_json("ok")))),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Idle));

    // An error result.
    let rig = Rig::new();
    launched(&rig);
    let error = json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"","session_id":"claude-sess-1"}).to_string();
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", &published(&error))),
    );
    assert_eq!(
        seen(&view),
        (Some(SessionState::Failed), Some((0, 1, false)))
    );
    assert!(matches!(
        rig.worker().turn(session(), 1),
        Err(WorkerError::NotWritten(_))
    ));

    // A denied permission is a question nobody can answer: stuck, whatever else it says.
    let rig = Rig::new();
    launched(&rig);
    let denied = json!({"type":"result","is_error":false,"result":"I could not.","session_id":"c1",
        "permission_denials":[{"tool_name":"Bash","tool_input":{"command":"gh pr create"}}]})
    .to_string();
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", &published(&denied))),
    );
    assert_eq!(
        seen(&view),
        (Some(SessionState::WaitingForYou), Some((1, 1, true)))
    );
    let said = rig.worker().turn(session(), 1).unwrap();
    assert!(
        said.question.as_deref().unwrap().contains("Bash"),
        "{said:?}"
    );
    assert!(said.question.unwrap().contains("gh pr create"));
    assert_eq!(said.message, "I could not.");
}

#[test]
fn a_denied_permission_wins_over_the_error_flag_and_over_a_result_line() {
    for (error, text) in [
        (true, "I could not."),
        (
            false,
            "all done\nFACTORY-DONE: https://github.com/acme/widgets/pull/9",
        ),
    ] {
        let rig = Rig::new();
        launched(&rig);
        let denied = json!({"type":"result","is_error":error,"result":text,"session_id":"c1",
            "permission_denials":[{"tool_name":"Edit","tool_input":{"file_path":"/etc/passwd"}}]})
        .to_string();
        let view = read(
            &rig,
            &rig.state,
            TURN1_DONE,
            RUNNING,
            Some(("op_probe1", &published(&denied))),
        );
        assert_eq!(
            seen(&view),
            (Some(SessionState::WaitingForYou), Some((1, 1, true))),
            "error {error}"
        );
        let said = rig.worker().turn(session(), 1).unwrap();
        assert!(said.question.unwrap().contains("/etc/passwd"));
        assert_eq!(said.message, text);
    }
}

#[test]
fn a_turn_that_ended_well_is_idle_and_its_text_is_read_by_the_run() {
    let rig = Rig::new();
    ended_with(
        &rig,
        &result_json("built it\nFACTORY-DONE: https://github.com/acme/widgets/pull/9"),
    );
    let view = view_with(&rig, &rig.state);
    assert_eq!(seen(&view), (Some(SessionState::Idle), Some((1, 1, false))));
    let said = rig.worker().turn(session(), 1).unwrap();
    assert_eq!(
        said.message,
        "built it\nFACTORY-DONE: https://github.com/acme/widgets/pull/9"
    );
    assert_eq!(said.question, None);
    // A turn that was never launched is no turn.
    assert!(matches!(
        rig.worker().turn(session(), 2),
        Err(WorkerError::Failed(_))
    ));
    assert!(matches!(
        rig.worker().turn(session(), 0),
        Err(WorkerError::Failed(_))
    ));
}

#[test]
fn a_read_while_the_supervisor_lives_spends_no_interruption_and_the_hold_is_renewed_each_pass() {
    let rig = Rig::new();
    launched(&rig);
    for pass in 1..=2 {
        let id = format!("op_probe{pass}");
        let view = read(
            &rig,
            &rig.state,
            TURN1_DONE,
            RUNNING,
            Some((&id, "alive\n")),
        );
        assert_eq!(
            seen(&view),
            (Some(SessionState::Working), Some((0, 1, false))),
            "pass {pass}"
        );
        rig.fake.on("hold", Reply::ok(""));
        rig.worker().tidy();
        assert_eq!(rig.calls_of("hold").len(), pass);
    }
    assert_eq!(
        rig.calls_of("hold")[0].argv(),
        ["hold", "wsp_1", "foundry", "--json"]
    );
    // Claude Code has exited and the supervisor has not yet moved the result: still working.
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe3", "alive\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    // The supervisor goes, with the result moved into place: read as it ended.
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe4", &published(&result_json("ok")))),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Idle));
    // Nothing runs now, so no hold.
    rig.worker().tidy();
    assert_eq!(rig.calls_of("hold").len(), 2);
}

#[test]
fn a_launch_operation_that_has_finished_is_read_from_vims_once_and_not_every_pass() {
    let rig = Rig::new();
    launched(&rig);
    let reads = || {
        rig.calls_of("operation show")
            .iter()
            .filter(|call| call.argv().iter().any(|arg| arg == "op_turn1"))
            .count()
    };
    for pass in 1..=3 {
        let id = format!("op_probe{pass}");
        let view = read(
            &rig,
            &rig.state,
            TURN1_DONE,
            RUNNING,
            Some((&id, "alive\n")),
        );
        assert_eq!(seen(&view).0, Some(SessionState::Working), "pass {pass}");
    }
    assert_eq!(reads(), 1);
}

/// The pass reads the view, then tidies: what a read found of a turn is acted on by one tidy,
/// and a tidy with no read since renews no hold and starts nothing.
#[test]
fn what_one_read_found_is_acted_on_by_one_tidy_and_never_again_without_a_fresh_read() {
    let rig = Rig::new();
    launched(&rig);
    read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    rig.fake.on("hold", Reply::ok("")).on("hold", Reply::ok(""));
    rig.worker().tidy();
    rig.worker().tidy();
    assert_eq!(rig.calls_of("hold").len(), 1);

    // A workspace read asleep once is started once, not again after its start has finished.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#)
        .on("start", r#"{"id":"op_s2","status":"running"}"#);
    rig.worker().tidy();
    show_op(&rig, "op_s1", r#"{"id":"op_s1","status":"succeeded"}"#, 2);
    rig.worker().tidy();
    rig.worker().tidy();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    assert_eq!(rig.entry().sleep_starts, [1].into());
}

#[test]
fn a_probe_still_running_is_read_again_next_pass_and_not_sent_twice() {
    let rig = Rig::new();
    launched(&rig);
    rig.fake.on("github", Reply::ok(tom()));
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.fake.on("show", Reply::ok(RUNNING));
    say(
        &rig,
        "exec",
        "foundry:probe",
        r#"{"id":"op_probe1","status":"running"}"#,
    );
    say(
        &rig,
        "operation show",
        "op_probe1",
        r#"{"id":"op_probe1","status":"running"}"#,
    );
    let view = view_with(&rig, &rig.state);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    // Next pass: the same probe is read, and it has finished.
    rig.fake.on("github", Reply::ok(tom()));
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.fake.on("show", Reply::ok(RUNNING));
    say(
        &rig,
        "operation show",
        "op_probe1",
        r#"{"id":"op_probe1","status":"succeeded","exitCode":0}"#,
    );
    rig.fake.when(
        "operation logs",
        "op_probe1",
        Reply::ok(published(&result_json("ok"))),
    );
    let view = view_with(&rig, &rig.state);
    assert_eq!(seen(&view).0, Some(SessionState::Idle));
    assert_eq!(execs(&rig, "foundry:probe").len(), 1);
}

// A workspace Vims put to sleep.

#[test]
fn a_workspace_vims_put_to_sleep_with_a_turn_unfinished_is_started_by_the_next_holder_with_no_interruption()
 {
    let rig = Rig::new();
    launched(&rig);
    // The next holder: the same records, a state of its own.
    let fresh: Arc<VimsState> = Arc::default();
    let view = read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    assert_eq!(
        seen(&view),
        (Some(SessionState::Working), Some((0, 1, false)))
    );
    rig.fake
        .on("start", Reply::ok(r#"{"id":"op_s1","status":"running"}"#));
    rig.worker_with(fresh.clone()).tidy();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    let entry = rig.entry();
    assert_eq!(entry.sleep_starts, [1].into());
    assert_eq!(entry.attempts.get("start:1"), Some(&1));
    // The same turn is carried on: nothing is launched again, and nothing is paused.
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    assert!(rig.calls_of("pause").is_empty());
    // The start is not sent again while Vims is starting it.
    rig.fake.on("github", Reply::ok(tom()));
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.fake.on("show", Reply::ok(ASLEEP));
    say(
        &rig,
        "operation show",
        "op_s1",
        r#"{"id":"op_s1","status":"running"}"#,
    );
    let view = view_with(&rig, &fresh);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.worker_with(fresh.clone()).tidy();
    assert_eq!(rig.calls_of("start").len(), 1);
    // It runs again, and the turn is read on a later pass.
    let view = read(
        &rig,
        &fresh,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    let view = read(
        &rig,
        &fresh,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe2", &published(&result_json("ok")))),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Idle));
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
}

#[test]
fn a_workspace_we_put_at_rest_is_not_started_for_its_turn_and_one_that_is_stopped_is_not_either() {
    for (state, rest) in [(PAUSED, true), (STOPPED, false)] {
        let rig = Rig::new();
        launched(&rig);
        if rest {
            rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
            // The rest waits until the pause has finished (#364).
            assert!(rig.worker().rest(build_id()).is_err());
        }
        let view = read(&rig, &rig.state, TURN1_DONE, state, None);
        assert_eq!(seen(&view).0, Some(SessionState::Working));
        rig.worker().tidy();
        assert!(rig.calls_of("start").is_empty(), "{state}");
        // Nothing runs in it that the run did not pause, so it is not held awake.
        assert!(rig.calls_of("hold").is_empty(), "{state}");
    }
}

#[test]
fn stop_and_a_stuck_run_while_the_workspace_sleeps_with_a_turn_unfinished_stop_it_with_no_vims_start()
 {
    // Stop: the sessions end, then the workspace is kept.
    let rig = Rig::new();
    launched(&rig);
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.on("show", ASLEEP);
    rig.worker().end_sessions(build_id()).unwrap();
    rig.on("stop", r#"{"id":"wsp_1","status":"stopped"}"#);
    rig.worker().keep(build_id()).unwrap();
    rig.worker().tidy();
    assert!(rig.calls_of("start").is_empty());
    assert_eq!(rig.calls_of("stop").len(), 1);
    // Nothing runs in a workspace that sleeps, so no exec was sent to end a turn.
    assert!(execs(&rig, "foundry:end-turn").is_empty());

    // A run that went stuck: kept, with no end of the sessions before it.
    let rig = Rig::new();
    launched(&rig);
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.on("stop", r#"{"id":"wsp_1","status":"stopped"}"#);
    rig.on("show", ASLEEP);
    rig.worker().keep(build_id()).unwrap();
    rig.worker().tidy();
    rig.worker().tidy();
    assert!(rig.calls_of("start").is_empty());
}

// A takeover.

#[test]
fn a_takeover_reads_the_same_turns_and_a_record_without_claude_s_session_id_takes_it_from_turn_1() {
    let rig = Rig::new();
    let result = result_json("first\nFACTORY-STOP: stuck");
    ended_with(&rig, &result);
    let first_said = rig.worker().turn(session(), 1).unwrap();
    // The record never got Claude Code's session id; a new holder reads it from turn 1's result.
    assert_eq!(rig.entry().session, None);
    let fresh: Arc<VimsState> = Arc::default();
    let view = read(
        &rig,
        &fresh,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe9", &published(&result))),
    );
    assert_eq!(seen(&view), (Some(SessionState::Idle), Some((1, 1, false))));
    let worker = rig.worker_with(fresh.clone());
    assert_eq!(worker.turn(session(), 1).unwrap(), first_said);
    // The new holder reads the template for the checkout's path before it launches.
    rig.on("templates show", &template());
    say(&rig, "exec", "foundry:body", OP_BODY2);
    say(&rig, "operation show", "op_body2", BODY2_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN2);
    rig.on("show", RUNNING);
    assert_eq!(worker.send(session(), gate_failed(), Some(1)), Ok(1));
    let turn = &execs(&rig, "foundry:turn")[1];
    assert_eq!(
        script_args(turn)[10..],
        ["--resume".to_owned(), "claude-sess-1".to_owned()]
    );
    assert_eq!(rig.entry().session.as_deref(), Some("claude-sess-1"));
}

/// A holder with no checkout path in memory reads it from the template. When Vims answers that
/// it cannot give one (the template refused, or no longer has a source for the repo), the turn
/// is a refused launch with those words, not a wait until the time limit.
#[test]
fn a_turn_whose_checkout_path_vims_will_not_give_is_a_refused_launch_with_the_reason() {
    for (template, said) in [
        (
            Reply::refused("NOT_FOUND", "no such template"),
            "could not be read",
        ),
        (
            Reply::ok(real::template(
                "tpl",
                None,
                &[("acme/other", "/workspace/other")],
                None,
            )),
            "no longer has a source",
        ),
        (
            Reply::ok(real::template_sources(
                "tpl",
                None,
                serde_json::json!([{"path": "/workspace/w"}]),
                None,
            )),
            "no longer has a source",
        ),
    ] {
        let rig = Rig::new();
        ended_with(&rig, &result_json("first\nFACTORY-STOP: stuck"));
        rig.worker().tidy();
        let fresh: Arc<VimsState> = Arc::default();
        let view = read(
            &rig,
            &fresh,
            TURN1_DONE,
            RUNNING,
            Some(("op_probe9", &published(&result_json("first")))),
        );
        assert_eq!(seen(&view).0, Some(SessionState::Idle));
        rig.fake.on("templates show", template);
        say(&rig, "exec", "foundry:body", OP_BODY2);
        say(&rig, "operation show", "op_body2", BODY2_DONE);
        rig.on("show", RUNNING);
        let worker = rig.worker_with(fresh.clone());
        assert_eq!(worker.send(session(), gate_failed(), Some(1)), Ok(1));
        assert!(
            execs(&rig, "foundry:turn").len() == 1,
            "no turn 2 is launched"
        );
        let view = read(&rig, &fresh, TURN1_DONE, RUNNING, None);
        let reason = HostSource::session_refused(&view, session()).expect("refused");
        assert!(reason.contains(said), "{reason}");
    }
}

/// Turn 1 ended, and turn 2 sent, so turn 1 is an earlier turn.
fn two_turns(rig: &Rig) {
    ended_with(rig, &result_json("said it"));
    rig.worker().tidy();
    rig.on("show", RUNNING);
    say(rig, "exec", "foundry:body", OP_BODY2);
    say(rig, "operation show", "op_body2", BODY2_DONE);
    say(rig, "exec", "foundry:turn", OP_TURN2);
    assert_eq!(rig.worker().send(session(), gate_failed(), Some(1)), Ok(1));
}

#[test]
fn an_earlier_turn_this_holder_has_not_read_is_read_from_its_result_file() {
    let rig = Rig::new();
    two_turns(&rig);
    let fresh: Arc<VimsState> = Arc::default();
    let worker = rig.worker_with(fresh);
    say(
        &rig,
        "exec",
        "foundry:read",
        r#"{"id":"op_read1","status":"running"}"#,
    );
    say(
        &rig,
        "operation show",
        "op_read1",
        r#"{"id":"op_read1","status":"succeeded","exitCode":0}"#,
    );
    rig.fake.when(
        "operation logs",
        "op_read1",
        Reply::ok(result_json("said it")),
    );
    let said = worker.turn(session(), 1).unwrap();
    assert_eq!(said.message, "said it");
    assert_eq!(
        script_args(&execs(&rig, "foundry:read")[0]),
        [dir(), "1".to_owned()]
    );
    assert_eq!(execs(&rig, "foundry:read")[0].key(), None);
    // Kept: the same turn is not read twice.
    assert_eq!(worker.turn(session(), 1).unwrap(), said);
    assert_eq!(execs(&rig, "foundry:read").len(), 1);

    // A result that is not there (the read exits 1) decides nothing.
    let rig = Rig::new();
    two_turns(&rig);
    say(
        &rig,
        "exec",
        "foundry:read",
        r#"{"id":"op_read1","status":"running"}"#,
    );
    say(
        &rig,
        "operation show",
        "op_read1",
        r#"{"id":"op_read1","status":"succeeded","exitCode":1}"#,
    );
    assert!(matches!(
        rig.worker_with(Arc::default()).turn(session(), 1),
        Err(WorkerError::Unreachable(_))
    ));
}

#[test]
fn the_newest_turn_is_settled_by_the_view_and_the_worker_reads_no_file_for_it() {
    let rig = Rig::new();
    launched(&rig);
    assert!(matches!(
        rig.worker().turn(session(), 1),
        Err(WorkerError::Unreachable(_))
    ));
    assert!(execs(&rig, "foundry:read").is_empty());
}

#[test]
fn a_turn_s_text_hides_a_long_mixed_word_and_keeps_a_pull_request_link_whole_after_the_result_line_is_read()
 {
    let rig = Rig::new();
    let text = "pushed with token ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC to https://github.com/acme/widgets/pull/9\nFACTORY-DONE: https://github.com/acme/widgets/pull/9";
    ended_with(&rig, &result_json(text));
    let said = rig.worker().turn(session(), 1).unwrap();
    assert!(
        !said
            .message
            .contains("ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC"),
        "{said:?}"
    );
    assert!(said.message.contains("pull/9\nFACTORY-DONE"), "{said:?}");
    assert!(said.message.starts_with("pushed with token "), "{said:?}");
    // The result line is the text's last line, as it came.
    assert_eq!(
        said.message.lines().last(),
        Some("FACTORY-DONE: https://github.com/acme/widgets/pull/9")
    );
    // A message with no result line is hidden whole.
    let rig = Rig::new();
    ended_with(
        &rig,
        &result_json("token ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC"),
    );
    let said = rig.worker().turn(session(), 1).unwrap();
    assert!(
        !said
            .message
            .contains("ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC"),
        "{said:?}"
    );
}

// The end of a turn.

/// `times` replies of `operation show` for the operation `id`, each `reply`.
fn show_op(rig: &Rig, id: &str, reply: &str, times: usize) {
    for _ in 0..times {
        say(rig, "operation show", id, reply);
    }
}

#[test]
fn ending_the_sessions_lists_the_supervisor_s_descendants_before_the_workspace_is_removed() {
    let rig = Rig::new();
    launched(&rig);
    // The supervisor died while Claude Code ran on.
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "gone none\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Failed));
    // The run ends the sessions: the workspace runs, so what runs in it is ended.
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.on("show", RUNNING);
    probe(&rig, "op_probe2", "gone none\n");
    say(
        &rig,
        "exec",
        "foundry:end-turn",
        r#"{"id":"op_end1","status":"running"}"#,
    );
    rig.worker().end_sessions(build_id()).unwrap();
    let end = execs(&rig, "foundry:end-turn");
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].key(), Some(&format!("{KEY}:end-turn:1:1")[..]));
    assert_eq!(script_args(&end[0]), [dir(), "1".to_owned()]);
    assert_eq!(rig.entry().attempts.get("end-turn:1"), Some(&1));
    // No more turns once the end is asked.
    assert_eq!(
        rig.worker().send(session(), gate_failed(), Some(1)),
        Err(SendRefused::NoSuchSession)
    );
    // The removal waits while the end runs.
    show_op(&rig, "op_end1", r#"{"id":"op_end1","status":"running"}"#, 2);
    rig.worker().archive(build_id()).unwrap();
    rig.worker().tidy();
    assert!(rig.calls_of("remove").is_empty());
    assert!(
        to_remove(&rig)[0]
            .waits_on
            .as_deref()
            .unwrap()
            .contains("turn 1")
    );
    // It ends well: the removal goes, after the end and no sooner.
    show_op(
        &rig,
        "op_end1",
        r#"{"id":"op_end1","status":"succeeded","exitCode":0}"#,
        1,
    );
    rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    // A replacement is held back until the earlier workspace is removed.
    rig.hub.tip("fac/7-1", BRANCH);
    let Err(WorkerError::Unreachable(said)) = rig
        .worker()
        .create(VIMS, existing(&resume_name(&run(), 1), "fac/7-1"))
    else {
        panic!("no replacement before the earlier workspace is removed");
    };
    assert!(said.contains("removed"), "{said}");
}

#[test]
fn a_probe_reads_only_what_it_printed_on_stdout() {
    let rig = Rig::new();
    launched(&rig);
    let logs = real::streamed("alive\n", "gone none\n", 0);
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", &logs)),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Failed));
}

/// P2c, "Keys": a call is tried again under the next attempt only where the spec says so, and
/// it names no retry for a turn's end. An end that ran and failed, or that Vims refused, is not
/// sent again: the workspace's one stop is owed at once, which ends what the end could not.
#[test]
fn an_end_that_exits_with_a_failure_owes_the_stop_at_once_and_the_removal_goes_once_stopped() {
    let rig = Rig::new();
    launched(&rig);
    // The run is archived while a process of turn 1 outlives the `KILL` the end sends.
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.on("show", RUNNING);
    probe(&rig, "op_probe1", "alive\n");
    say(
        &rig,
        "exec",
        "foundry:end-turn",
        r#"{"id":"op_end1","status":"running"}"#,
    );
    rig.worker().archive(build_id()).unwrap();
    assert!(rig.calls_of("remove").is_empty());
    show_op(
        &rig,
        "op_end1",
        r#"{"id":"op_end1","status":"succeeded","exitCode":1}"#,
        1,
    );
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("end-turn:1"), Some(&1));
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert!(rig.calls_of("remove").is_empty());
    let waits = to_remove(&rig)[0].waits_on.clone().expect("pending");
    assert!(waits.contains("failed"), "{waits}");
    assert!(waits.contains("stopped"), "{waits}");
    // No second end is sent, and the removal goes once Vims shows the workspace stopped.
    show_op(
        &rig,
        "op_stop",
        r#"{"id":"op_stop","status":"succeeded"}"#,
        1,
    );
    rig.on("show", STOPPED).on("show", STOPPED);
    rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:end-turn").len(), 1);
    assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
}

#[test]
fn an_end_vims_refuses_owes_the_stop_at_once_and_is_not_sent_again() {
    let rig = Rig::new();
    launched(&rig);
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.on("show", RUNNING);
    probe(&rig, "op_probe1", "alive\n");
    rig.fake.when(
        "exec",
        "foundry:end-turn",
        Reply::refused("INVALID_ARGUMENT", "the command was not accepted"),
    );
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    let waits = to_remove(&rig)[0].waits_on.clone().expect("pending");
    assert!(waits.contains("INVALID_ARGUMENT"), "{waits}");
    assert!(waits.contains("stopped"), "{waits}");
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("end-turn:1"), Some(&1));
    assert_eq!(execs(&rig, "foundry:end-turn").len(), 1);
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
}

#[test]
fn a_turn_whose_launch_vims_no_longer_knows_is_ended_by_the_workspace_s_stop() {
    let rig = Rig::new();
    launched(&rig);
    rig.fake.when(
        "operation show",
        "op_turn1",
        Reply::refused("NOT_FOUND", "no such operation"),
    );
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    // Whether anything of the turn runs cannot be read, so the workspace is stopped.
    assert!(execs(&rig, "foundry:end-turn").is_empty());
    assert_eq!(rig.entry().attempts.get("stop"), Some(&1));
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    let waits = to_remove(&rig)[0].waits_on.clone().expect("pending");
    assert!(waits.contains("no longer knows"), "{waits}");
}

#[test]
fn stop_with_no_supervisor_id_written_ends_in_vims_stop_and_stays_pending_until_compute_has_stopped()
 {
    let rig = Rig::new();
    launched(&rig);
    rig.on("show", RUNNING);
    probe(&rig, "op_probe1", "nopid\n");
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    // The turn cannot be found, so the workspace is stopped, and it is the workspace's one stop.
    assert!(execs(&rig, "foundry:end-turn").is_empty());
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert!(to_remove(&rig)[0].waits_on.is_some());
    // A stuck run's `keep` sends no second stop.
    rig.worker().keep(build_id()).unwrap();
    assert_eq!(rig.calls_of("stop").len(), 1);
    // Pending until the compute has stopped.
    show_op(&rig, "op_stop", r#"{"id":"op_stop","status":"running"}"#, 1);
    rig.worker().tidy();
    assert!(to_remove(&rig)[0].waits_on.is_some());
    show_op(
        &rig,
        "op_stop",
        r#"{"id":"op_stop","status":"succeeded"}"#,
        1,
    );
    rig.worker().tidy();
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    assert_eq!(rig.calls_of("stop").len(), 1);
}

#[test]
fn stop_asked_while_a_turn_runs_and_a_message_waits_sends_no_next_turn_and_is_pending_until_settled()
 {
    let rig = Rig::new();
    launched(&rig);
    // The launch's operation is still running when Stop is asked.
    show_op(&rig, "op_turn1", OP_TURN1, 3);
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    rig.worker().keep(build_id()).unwrap();
    // A message for turn 2 waits and is never launched.
    assert_eq!(
        rig.worker().send(session(), gate_failed(), Some(1)),
        Err(SendRefused::NoSuchSession)
    );
    show_op(&rig, "op_stop", r#"{"id":"op_stop","status":"running"}"#, 1);
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    assert!(!rig.entry().attempts.contains_key("turn:2"));
    let waits = to_remove(&rig)[0].waits_on.clone().expect("pending");
    assert!(waits.contains("settled"), "{waits}");
    // The launch settles; its supervisor is still there and is ended.
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.on("show", RUNNING);
    probe(&rig, "op_probe1", "alive\n");
    say(
        &rig,
        "exec",
        "foundry:end-turn",
        r#"{"id":"op_end1","status":"running"}"#,
    );
    show_op(&rig, "op_stop", r#"{"id":"op_stop","status":"running"}"#, 1);
    rig.worker().tidy();
    assert!(
        to_remove(&rig)[0].waits_on.is_some(),
        "the end and the stop are not done"
    );
    show_op(
        &rig,
        "op_end1",
        r#"{"id":"op_end1","status":"succeeded","exitCode":0}"#,
        1,
    );
    show_op(
        &rig,
        "op_stop",
        r#"{"id":"op_stop","status":"succeeded"}"#,
        1,
    );
    rig.worker().tidy();
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    assert_eq!(rig.calls_of("stop").len(), 1);
}

#[test]
fn a_launch_whose_outcome_cannot_be_told_is_ended_by_vims_stop_and_one_never_taken_has_nothing_to_end()
 {
    // The launch ended with no exit code: whether it ran cannot be told.
    let rig = Rig::new();
    launched(&rig);
    say(
        &rig,
        "operation show",
        "op_turn1",
        r#"{"id":"op_turn1","status":"failed","error":{"code":"HOST_COMMAND_TIMEOUT"}}"#,
    );
    rig.worker().end_sessions(build_id()).unwrap();
    assert_eq!(rig.entry().attempts.get("stop"), Some(&1));
    assert!(execs(&rig, "foundry:end-turn").is_empty());

    // A launch Vims never took: nothing ran, and nothing is stopped for it.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when("exec", "foundry:turn", Reply::timeout());
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.worker().end_sessions(build_id()).unwrap();
    rig.worker().tidy();
    assert!(!rig.entry().attempts.contains_key("stop"));
    assert!(execs(&rig, "foundry:end-turn").is_empty());
    assert_eq!(
        execs(&rig, "foundry:turn").len(),
        1,
        "never sent after the end was asked"
    );
}

// A turn's text as it reaches an event or a comment.

const TOKEN: &str = "ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC";
const LONG_REPO: &str = "acme/WidgetsAbCdEfGhIjKlMnOpQ0123456789";

#[test]
fn a_last_line_that_is_not_a_well_formed_result_line_is_hidden_with_the_rest_of_the_text() {
    for last in [
        format!("FACTORY-DONE: not a url {TOKEN}"),
        format!("FACTORY-STOP: stuck {TOKEN}"),
        format!("FACTORY-DONE: https://github.com/other/repo/pull/9 {TOKEN}"),
        format!("FACTORY-DONE https://github.com/acme/widgets/pull/9 {TOKEN}"),
    ] {
        let rig = Rig::new();
        ended_with(&rig, &result_json(&format!("it went\n{last}")));
        let said = rig.worker().turn(session(), 1).unwrap();
        assert!(!said.message.contains(TOKEN), "{last}: {said:?}");
    }
    // The exact result lines are read as they came.
    for last in [
        "FACTORY-STOP: stuck",
        "FACTORY-STOP: needs-info",
        "FACTORY-DONE: https://github.com/acme/widgets/pull/9",
    ] {
        let rig = Rig::new();
        ended_with(&rig, &result_json(&format!("it went\n{last}")));
        let said = rig.worker().turn(session(), 1).unwrap();
        assert_eq!(said.message.lines().last(), Some(last), "{said:?}");
    }
}

#[test]
fn a_pull_request_line_on_the_projects_repo_is_kept_byte_for_byte_whatever_its_name_holds() {
    let rig = Rig::new();
    let text = format!("built\nFACTORY-DONE: https://github.com/{LONG_REPO}/pull/9");
    ended_with(&rig, &result_json(&text));
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    let scope = Scope {
        repo: LONG_REPO.into(),
        ..Rig::scope()
    };
    let worker = VimsWorker::new(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        scope,
        runs,
    );
    let said = worker.turn(session(), 1).unwrap();
    assert_eq!(said.message, text);
    assert!(matches!(
        crate::sessions::result_line::read(Some(&said.message), LONG_REPO),
        crate::sessions::result_line::SessionResult::Done { pr: 9, .. }
    ));
    // On another project's repo the same line is not a result line, and its word is hidden.
    let other = rig.worker().turn(session(), 1).unwrap();
    assert!(
        !other.message.contains("AbCdEfGhIjKlMnOpQ0123456789"),
        "{other:?}"
    );
}

// What a pass reads of a launch under way, and a launch Vims refuses.

#[test]
fn the_workspace_is_held_awake_while_a_probe_is_still_running_and_while_the_launch_is() {
    // A probe that has not finished when it is first looked at.
    let rig = Rig::new();
    launched(&rig);
    rig.fake.on("github", Reply::ok(tom()));
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.fake.on("show", Reply::ok(RUNNING));
    say(
        &rig,
        "exec",
        "foundry:probe",
        r#"{"id":"op_probe1","status":"running"}"#,
    );
    say(
        &rig,
        "operation show",
        "op_probe1",
        r#"{"id":"op_probe1","status":"running"}"#,
    );
    let view = view_with(&rig, &rig.state);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.fake.on("hold", Reply::ok(""));
    rig.worker().tidy();
    assert_eq!(rig.calls_of("hold").len(), 1);

    // A launch whose operation still runs: nothing is probed, the turn works, and it is held.
    let rig = Rig::new();
    launched(&rig);
    let view = read(&rig, &rig.state, OP_TURN1, RUNNING, None);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    assert!(execs(&rig, "foundry:probe").is_empty());
    rig.fake.on("hold", Reply::ok(""));
    rig.worker().tidy();
    assert_eq!(rig.calls_of("hold").len(), 1);

    // A reservation with no process id is held too, and a settled turn is not.
    let rig = Rig::new();
    launched(&rig);
    read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "nopid\n")),
    );
    rig.fake.on("hold", Reply::ok(""));
    rig.worker().tidy();
    assert_eq!(rig.calls_of("hold").len(), 1);
}

/// P2's start ends a workspace's sessions and starts again only when the view shows no session
/// for a launch that may have gone out (`runs/start.rs`, "adopted, never started twice"). A
/// Vims workspace whose record holds `turn:1` always shows its session and turn, to a new
/// holder too and whether or not Vims answers, so a takeover between the launch and P2's record
/// of the session adopts the turn and never ends it.
#[test]
fn a_takeover_before_the_session_was_recorded_sees_the_session_and_its_turn_and_ends_nothing() {
    let rig = Rig::new();
    launched(&rig);
    let fresh: Arc<VimsState> = Arc::default();
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    let silent = VimsView::read(None, &fresh, &runs, project(), me(), Duration::ZERO);
    let running = read(&rig, &fresh, OP_TURN1, RUNNING, None);
    for view in [&silent, &running] {
        let shown = HostSource::session_of(view, build_id()).expect("the session is shown");
        assert_eq!(shown.body.id, session());
        assert_eq!(
            seen(view),
            (Some(SessionState::Working), Some((0, 1, false)))
        );
    }
    // A start asked again answers the same session and launches nothing new.
    assert_eq!(
        rig.worker_with(fresh)
            .start_session(build_id(), start(), first()),
        Ok(session())
    );
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
    assert!(!rig.entry().attempts.contains_key("end-turn:1"));
}

#[test]
fn a_session_started_again_after_its_turns_ended_is_a_failure_and_launches_nothing() {
    let rig = Rig::new();
    launched(&rig);
    say(&rig, "operation show", "op_turn1", OP_TURN1);
    rig.worker().end_sessions(build_id()).unwrap();
    assert!(rig.entry().attempts.contains_key("end-turn:1"));
    let Err(WorkerError::Failed(said)) = rig.worker().start_session(build_id(), start(), first())
    else {
        panic!("a session that will not run is no session");
    };
    assert!(said.contains("ended"), "{said}");
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
}

#[test]
fn a_workspace_that_sleeps_is_started_and_not_sent_a_launch() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", ASLEEP);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert!(execs(&rig, "foundry:body").is_empty());
    assert!(execs(&rig, "foundry:turn").is_empty());
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    assert_eq!(rig.entry().sleep_starts, [1].into());
    // Once it runs the launch goes on.
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    say(
        &rig,
        "operation show",
        "op_s1",
        r#"{"id":"op_s1","status":"succeeded"}"#,
    );
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:body").len(), 1);
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);
}

#[test]
fn a_launch_vims_refuses_for_a_precondition_is_sent_again_under_the_next_attempt_not_stuck() {
    // The body.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING).on("show", ASLEEP);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.fake.when(
        "exec",
        "foundry:body",
        Reply::refused("PRECONDITION_FAILED", "the workspace is not running"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(rig.entry().attempts.get("body:1"), Some(&2));
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    assert_eq!(HostSource::session_refused(&view, session()), None);
    // It runs again: the body goes under its next attempt, then the turn.
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    say(
        &rig,
        "operation show",
        "op_s1",
        r#"{"id":"op_s1","status":"succeeded"}"#,
    );
    rig.worker().tidy();
    let bodies: Vec<_> = execs(&rig, "foundry:body")
        .iter()
        .map(|call| call.key().unwrap().to_owned())
        .collect();
    assert_eq!(
        bodies,
        [format!("{KEY}:body:1:1"), format!("{KEY}:body:1:2")]
    );
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);

    // The turn, refused for a precondition too.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING).on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when(
        "exec",
        "foundry:turn",
        Reply::refused("PRECONDITION_FAILED", "the workspace is not running"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(rig.entry().attempts.get("turn:1"), Some(&2));
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    assert_eq!(HostSource::session_refused(&view, session()), None);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.on("show", RUNNING);
    rig.worker().tidy();
    let turns: Vec<_> = execs(&rig, "foundry:turn")
        .iter()
        .map(|call| call.key().unwrap().to_owned())
        .collect();
    assert_eq!(
        turns,
        [format!("{KEY}:turn:1:1"), format!("{KEY}:turn:1:2")]
    );
}

#[test]
fn any_other_refusal_of_a_launch_is_a_refused_launch_and_so_is_a_body_whose_outcome_cannot_be_told()
{
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING).on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when(
        "exec",
        "foundry:turn",
        Reply::refused("INVALID_ARGUMENT", "no such flag"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("INVALID_ARGUMENT"), "{reason}");
    rig.worker().tidy();
    assert_eq!(execs(&rig, "foundry:turn").len(), 1);

    // A body whose operation ended with no exit code is an outcome that cannot be told: the
    // launch is refused with that said, and not repeated.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(
        &rig,
        "operation show",
        "op_body1",
        r#"{"id":"op_body1","status":"failed","error":{"code":"HOST_COMMAND_TIMEOUT"}}"#,
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(rig.entry().attempts.get("body:1"), Some(&1));
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("could not be told"), "{reason}");
}

#[test]
fn a_launch_refused_for_a_limit_is_a_refused_launch_and_the_one_rule_of_retry_is_stated_by_step() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when(
        "exec",
        "foundry:turn",
        Reply::refused("QUOTA_EXCEEDED", "no room"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    assert_eq!(rig.entry().attempts.get("turn:1"), Some(&1));
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("QUOTA_EXCEEDED"), "{reason}");

    // The rule, by step: where P2c allows a retry, and nowhere else.
    let again =
        |step: Step, code: &str| matches!(retry(&step, 1, &Refusal::new(code, "no")), Retry::Again);
    assert!(again(Step::Create, "QUOTA_EXCEEDED"));
    assert!(again(Step::Start(2), "QUOTA_EXCEEDED"));
    assert!(again(Step::Body(1), "PRECONDITION_FAILED"));
    assert!(again(Step::Turn(1), "PRECONDITION_FAILED"));
    assert!(!again(Step::Body(1), "QUOTA_EXCEEDED"));
    assert!(!again(Step::Turn(1), "QUOTA_EXCEEDED"));
    assert!(!again(Step::Turn(1), "INVALID_ARGUMENT"));
    assert!(!again(Step::Create, "INVALID_ARGUMENT"));
    assert!(!again(Step::Fetch, "QUOTA_EXCEEDED"));
    assert!(!again(Step::Create, "PRECONDITION_FAILED"));
    // The retry of a launch refused because the workspace does not run is bounded: the third
    // refused attempt is a refused launch.
    let at = |step: Step, attempt: u32| {
        matches!(
            retry(&step, attempt, &Refusal::new("PRECONDITION_FAILED", "no")),
            Retry::Again
        )
    };
    assert!(at(Step::Body(1), 2) && at(Step::Turn(1), 2));
    assert!(!at(Step::Body(1), 3) && !at(Step::Turn(1), 3));
}

#[test]
fn a_launch_refused_three_times_for_a_precondition_is_a_refused_launch_with_no_fourth_send() {
    let rig = Rig::new();
    set_up(&rig);
    for _ in 0..8 {
        rig.on("show", RUNNING);
    }
    for _ in 0..4 {
        rig.fake.when(
            "exec",
            "foundry:body",
            Reply::refused("PRECONDITION_FAILED", "the workspace is not running"),
        );
    }
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.worker().tidy();
    rig.worker().tidy();
    rig.worker().tidy();
    rig.worker().tidy();
    let keys: Vec<_> = execs(&rig, "foundry:body")
        .iter()
        .map(|call| call.key().unwrap().to_owned())
        .collect();
    assert_eq!(
        keys,
        [
            format!("{KEY}:body:1:1"),
            format!("{KEY}:body:1:2"),
            format!("{KEY}:body:1:3")
        ]
    );
    rig.fake.on("github", Reply::ok(tom()));
    let view = view_with(&rig, &rig.state);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("PRECONDITION_FAILED"), "{reason}");
}

#[test]
fn a_body_holding_a_secret_the_machine_knows_is_stored_and_sent_with_it_hidden() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    // The body is still being written, so the record still holds it.
    say(&rig, "operation show", "op_body1", OP_BODY1);
    let message = Message::new(
        format!("/factory-build acme/widgets#7 {BODY_PATH} hunter2-known"),
        "the issue says hunter2-known and more".into(),
    );
    rig.worker()
        .start_session(build_id(), start(), message)
        .unwrap();
    let launch = rig.entry().launch.unwrap();
    assert!(!launch.line.contains("hunter2-known"), "{launch:?}");
    let body = launch.body.expect("the body is still owed");
    assert!(!body.contains("hunter2-known"), "{body}");
    assert!(body.contains("the issue says"));
    let sent = String::from_utf8(execs(&rig, "foundry:body")[0].stdin().to_vec()).unwrap();
    assert!(!sent.contains("hunter2-known"), "{sent}");
    let record = serde_json::to_string(&rig.record()).unwrap();
    assert!(!record.contains("hunter2-known"), "{record}");
}

#[test]
fn a_probe_whose_operation_vims_no_longer_knows_is_sent_again_next_pass() {
    let rig = Rig::new();
    launched(&rig);
    rig.fake.on("github", Reply::ok(tom()));
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.fake.on("show", Reply::ok(RUNNING));
    say(
        &rig,
        "exec",
        "foundry:probe",
        r#"{"id":"op_probe1","status":"running"}"#,
    );
    rig.fake.when(
        "operation show",
        "op_probe1",
        Reply::refused("NOT_FOUND", "no such operation"),
    );
    view_with(&rig, &rig.state);
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe2", &published(&result_json("ok")))),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Idle));
    assert_eq!(execs(&rig, "foundry:probe").len(), 2);
}

// The secret store.

/// A worker whose secret store says `hide`.
fn worker_hiding<'a>(
    rig: &'a Rig,
    hide: impl Fn(&str) -> String + Send + Sync + 'static,
) -> VimsWorker<'a> {
    VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        Scope {
            hide: Arc::new(hide),
            ..Rig::scope()
        },
    )
    .unwrap()
}

fn unreadable(_: &str) -> String {
    crate::secrets::HIDDEN_UNREADABLE.to_owned()
}

#[test]
fn a_session_is_not_started_while_the_secret_store_cannot_be_read_and_is_once_it_can() {
    let rig = Rig::new();
    set_up(&rig);
    let calls = rig.fake.calls().len();
    let Err(WorkerError::Failed(said)) =
        worker_hiding(&rig, unreadable).start_session(build_id(), start(), first())
    else {
        panic!("a session that cannot be written fails, as the fleet's does");
    };
    assert!(said.contains("secret"), "{said}");
    assert!(rig.entry().launch.is_none());
    assert!(!rig.entry().attempts.contains_key("turn:1"));
    assert_eq!(rig.fake.calls().len(), calls, "nothing was sent");
    // A later pass with the store readable launches the real line.
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    let line = String::from_utf8(execs(&rig, "foundry:turn")[0].stdin().to_vec()).unwrap();
    assert!(line.starts_with("/factory-build acme/widgets#7 "), "{line}");
    assert!(!line.contains("hidden"), "{line}");
}

#[test]
fn a_send_is_refused_while_the_secret_store_cannot_be_read_and_hides_what_it_knows_once_it_can() {
    let rig = Rig::new();
    ended_with(&rig, &result_json("ok"));
    rig.worker().tidy();
    let message = || {
        Message::new(
            format!("The factory gate failed. Read {BODY_PATH} hunter2-known"),
            "make failed with hunter2-known".into(),
        )
    };
    let calls = rig.fake.calls().len();
    assert_eq!(
        worker_hiding(&rig, unreadable).send(session(), message(), Some(1)),
        Err(SendRefused::SecretsUnreadable)
    );
    assert_eq!(rig.fake.calls().len(), calls);
    assert_eq!(rig.entry().launch.unwrap().turn, 1);
    // Readable: the record, the body and the line hold none of what the machine knows.
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY2);
    say(&rig, "operation show", "op_body2", OP_BODY2);
    assert_eq!(rig.worker().send(session(), message(), Some(1)), Ok(1));
    let launch = rig.entry().launch.unwrap();
    assert_eq!(launch.turn, 2);
    assert!(!launch.line.contains("hunter2-known"), "{launch:?}");
    assert!(!launch.body.as_deref().unwrap().contains("hunter2-known"));
    let body = String::from_utf8(execs(&rig, "foundry:body")[1].stdin().to_vec()).unwrap();
    assert!(
        !body.contains("hunter2-known") && body.contains("make failed with"),
        "{body}"
    );
    // The body is still being written, so no turn is sent yet; once it is, its line is hidden too.
    say(&rig, "operation show", "op_body2", BODY2_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN2);
    rig.on("show", RUNNING);
    rig.worker().tidy();
    let line = String::from_utf8(execs(&rig, "foundry:turn")[1].stdin().to_vec()).unwrap();
    assert!(!line.contains("hunter2-known"), "{line}");
    assert!(line.contains("body-2.md"), "{line}");
}

#[test]
fn a_reminder_with_no_body_is_sent_while_the_secret_store_cannot_be_read() {
    let rig = Rig::new();
    ended_with(&rig, &result_json("ok"));
    rig.worker().tidy();
    rig.on("show", RUNNING);
    say(&rig, "exec", "foundry:turn", OP_TURN2);
    let reminder = Message {
        line: "Please end with FACTORY-DONE: <url>".into(),
        body: None,
    };
    assert_eq!(
        worker_hiding(&rig, unreadable).send(session(), reminder, Some(1)),
        Ok(1)
    );
    assert_eq!(
        execs(&rig, "foundry:turn")[1].stdin(),
        b"Please end with FACTORY-DONE: <url>\n"
    );
}

// A start of a workspace Vims put to sleep.

/// A launched turn whose workspace Vims put to sleep, as the view reads it.
fn asleep_with_a_turn(rig: &Rig) {
    launched(rig);
    let view = read(rig, &rig.state, TURN1_DONE, ASLEEP, None);
    assert_eq!(seen(&view).0, Some(SessionState::Working));
}

/// A sleep start belongs to the sleep it was sent for: once a read sees the workspace running,
/// it is settled, and a later sleep is sent a start of its own.
#[test]
fn a_workspace_that_woke_and_sleeps_again_is_sent_a_new_start_not_the_old_one_again() {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    // It runs again, and the turn carries on.
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.fake.on("hold", Reply::ok(""));
    rig.worker().tidy();
    // Hours later Vims puts it to sleep again: a new start is sent for this sleep.
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.on("start", r#"{"id":"op_s2","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:2:1")]
    );
    assert_eq!(rig.entry().sleep_starts, [1, 2].into());
}

#[test]
fn a_takeover_whose_old_sleep_start_vims_no_longer_knows_sends_a_new_start_and_is_not_stuck() {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    // A new holder, with the workspace asleep again, and Vims no longer knows start:1's operation.
    let fresh: Arc<VimsState> = Arc::default();
    rig.fake.when(
        "operation show",
        "op_s1",
        Reply::refused("NOT_FOUND", "no such operation"),
    );
    read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    rig.on("start", r#"{"id":"op_s2","status":"running"}"#);
    rig.on("show", ASLEEP);
    rig.worker_with(fresh.clone()).tidy();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:2:1")]
    );
    let view = read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    assert_eq!(HostSource::session_refused(&view, session()), None);

    // The same with start:1's operation shown failed while the workspace came up anyway: the
    // new holder did not send it, so it is an earlier sleep's, and a new start is sent.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    let fresh: Arc<VimsState> = Arc::default();
    show_op(
        &rig,
        "op_s1",
        r#"{"id":"op_s1","status":"failed","error":"NODE_FAULT"}"#,
        2,
    );
    read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    rig.on("start", r#"{"id":"op_s2","status":"running"}"#);
    rig.on("show", ASLEEP);
    rig.worker_with(fresh.clone()).tidy();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:2:1")]
    );
    let view = read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    assert_eq!(HostSource::session_refused(&view, session()), None);

    // The same with start:1's operation shown finished: it was an earlier sleep's.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    let fresh: Arc<VimsState> = Arc::default();
    say(
        &rig,
        "operation show",
        "op_s1",
        r#"{"id":"op_s1","status":"succeeded"}"#,
    );
    read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    rig.on("start", r#"{"id":"op_s2","status":"running"}"#);
    rig.worker_with(fresh.clone()).tidy();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:2:1")]
    );
}

/// Whether a failed sleep start stands turns on whether the workspace runs: a `vims show` that
/// gives no answer, or a state on the way to another, decides nothing, and the start is looked
/// at again next pass (P2c V11: a run waits while Vims cannot be reached).
#[test]
fn a_failed_sleep_start_whose_workspace_gives_no_settled_answer_waits_and_does_not_stand() {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    show_op(
        &rig,
        "op_s1",
        r#"{"id":"op_s1","status":"failed","error":"NODE_FAULT"}"#,
        4,
    );
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.fake.on("show", Reply::timeout());
    rig.worker().tidy();
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    assert_eq!(HostSource::session_refused(&view, session()), None);
    // A state on the way, which Vims is still bringing the workspace up through, is no answer
    // either.
    rig.on("show", r#"{"id":"wsp_1","status":"starting"}"#);
    rig.worker().tidy();
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    assert_eq!(HostSource::session_refused(&view, session()), None);
    // Vims answers that the workspace runs after all: the start is done, nothing is refused.
    rig.on("show", RUNNING);
    rig.worker().tidy();
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(HostSource::session_refused(&view, session()), None);
    assert_eq!(rig.calls_of("start").len(), 1);

    // A workspace Vims shows stopped, or no longer has, is an answer: the start stands.
    for shown in [
        Reply::ok(STOPPED),
        Reply::refused("NOT_FOUND", "no such workspace"),
    ] {
        let rig = Rig::new();
        asleep_with_a_turn(&rig);
        rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
        rig.worker().tidy();
        show_op(
            &rig,
            "op_s1",
            r#"{"id":"op_s1","status":"failed","error":"NODE_FAULT"}"#,
            2,
        );
        read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
        rig.fake.on("show", shown);
        rig.worker().tidy();
        let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
        let reason = HostSource::session_refused(&view, session()).expect("refused");
        assert!(reason.contains("NODE_FAULT"), "{reason}");
    }
}

/// A start of a workspace Vims put to sleep that ran and failed is a result, as the wake's is
/// (P2c, "Keys", names no retry for it): it is not sent again, and the run is stuck with Vims's
/// words unless the workspace runs after all.
#[test]
fn a_start_of_a_sleeping_workspace_that_ran_and_failed_is_a_refused_turn_with_vims_s_words() {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    // Vims took the start, and its operation failed with no limit to wait on.
    // Read once to see whether it settled, and once as the start is carried on.
    show_op(
        &rig,
        "op_s1",
        r#"{"id":"op_s1","status":"failed","error":"NODE_FAULT"}"#,
        2,
    );
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.on("show", ASLEEP);
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("start:1"), Some(&1));
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("start failed"), "{reason}");
    assert!(reason.contains("NODE_FAULT"), "{reason}");
    rig.worker().tidy();
    assert_eq!(rig.calls_of("start").len(), 1);

    // A holder wrote start:1 and died before Vims took it: the next holder sends it, so it is
    // this holder's, and when it fails it stands.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.worker().tidy();
    assert_eq!(rig.entry().sleep_starts, [1].into());
    let fresh: Arc<VimsState> = Arc::default();
    rig.fake
        .when("operation list", "start:1:1", Reply::ok("[]"));
    read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker_with(fresh.clone()).tidy();
    show_op(
        &rig,
        "op_s1",
        r#"{"id":"op_s1","status":"failed","error":"NODE_FAULT"}"#,
        2,
    );
    read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    rig.on("show", ASLEEP);
    rig.worker_with(fresh.clone()).tidy();
    let view = read(&rig, &fresh, TURN1_DONE, ASLEEP, None);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("NODE_FAULT"), "{reason}");
    assert!(
        keys_of(&rig, "start")
            .iter()
            .all(|key| key.ends_with("start:1:1"))
    );

    // It failed, and the workspace runs after all: the start is done and nothing more is sent.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    // Read once to see whether it settled, and once as the start is carried on.
    show_op(
        &rig,
        "op_s1",
        r#"{"id":"op_s1","status":"failed","error":"NODE_FAULT"}"#,
        2,
    );
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.on("show", RUNNING);
    rig.worker().tidy();
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(HostSource::session_refused(&view, session()), None);
    rig.worker().tidy();
    assert_eq!(rig.calls_of("start").len(), 1);
}

#[test]
fn a_start_refused_for_a_limit_goes_under_the_next_attempt_and_one_refused_otherwise_is_a_refused_turn()
 {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.fake
        .on("start", Reply::refused("QUOTA_EXCEEDED", "no room"));
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("start:1"), Some(&2));
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    assert_eq!(HostSource::session_refused(&view, session()), None);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:1:2")]
    );

    // Refused for good: the workspace is not running, so the turn is a refused launch, and the
    // run is stuck with Vims's words.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.fake.on(
        "start",
        Reply::refused("UNAUTHORIZED", "the token is not valid"),
    );
    rig.on("show", ASLEEP);
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("start:1"), Some(&1));
    let view = read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    let reason = HostSource::session_refused(&view, session()).expect("refused");
    assert!(reason.contains("UNAUTHORIZED"), "{reason}");
    rig.worker().tidy();
    assert_eq!(rig.calls_of("start").len(), 1, "no second start");

    // Refused, and the workspace runs after all: the start is done and nothing more is sent.
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.fake
        .on("start", Reply::refused("UNAUTHORIZED", "already running"));
    rig.on("show", RUNNING);
    rig.worker().tidy();
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(HostSource::session_refused(&view, session()), None);
    rig.worker().tidy();
    assert_eq!(rig.calls_of("start").len(), 1);
}

/// A start of a workspace Vims put to sleep is a start as a wake is (#364): Vims's refusal for
/// credit is a wait with its reason, left out of `limits.minutes`, sent again only after
/// `feedback_seconds`; and the start waits while Foundry's own count leaves no room.
#[test]
fn a_sleep_start_vims_refuses_for_credit_waits_with_its_reason_and_is_sent_again_after_feedback_seconds()
 {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.fake
        .on("start", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
    rig.paced(100, 100).tidy();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    let place = rig.place(&rig.paced(100, 130));
    assert!(
        place
            .waits_on
            .is_some_and(|why| why.contains("CREDIT_EXHAUSTED")),
        "the wait says Vims's reason"
    );
    assert_eq!(place.excused, [(100_000, 130_000)]);
    assert!(
        HostWorker::host_state(&rig.paced(100, 130))
            .unwrap()
            .waits
            .is_some_and(|why| why.contains("CREDIT_EXHAUSTED")),
        "no new claim starts while it waits"
    );
    // Before feedback_seconds nothing is sent; after them the next attempt is.
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.paced(100, 130).tidy();
    assert_eq!(rig.calls_of("start").len(), 1);
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    rig.paced(100, 160).tidy();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:1:2")]
    );
    assert_eq!(rig.place(&rig.paced(100, 200)).waits_on, None);
}

#[test]
fn a_sleep_start_waits_while_foundry_s_own_count_leaves_no_room() {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.running(8);
    rig.running(9);
    rig.paced(8, 100).tidy();
    assert!(rig.calls_of("start").is_empty());
    assert!(
        rig.place(&rig.paced(8, 100))
            .waits_on
            .is_some_and(|why| why.contains("vcpu_limit"))
    );
}

/// A sleep start leaves its own workspace out of the vCPU count: Vims put it to sleep, so it
/// does not hold the room its start needs (#364).
#[test]
fn a_sleep_start_leaves_its_own_workspace_out_of_the_room_it_counts() {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.running(8);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    // 4 in use by run 8 under 8: the start's 4 fits once its own workspace is left out.
    rig.paced(8, 100).tidy();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    assert_eq!(rig.place(&rig.paced(8, 100)).waits_on, None);
}

#[test]
fn a_sleep_start_held_for_room_stops_excusing_on_the_pass_that_finds_room_though_vims_gives_no_answer()
 {
    let rig = Rig::new();
    asleep_with_a_turn(&rig);
    rig.running(8);
    rig.running(9);
    rig.paced(8, 100).tidy();
    assert!(rig.calls_of("start").is_empty());
    rig.fake.on(
        "start",
        Reply::ok(r#"{"id":"op_s1","status":"running"}"#).dropped(),
    );
    read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
    rig.paced(100, 200).tidy();
    assert_eq!(rig.calls_of("start").len(), 1);
    let ended = rig.place(&rig.paced(100, 200)).excused;
    assert_eq!(ended, [(100_000, 200_000)]);
    for k in 1..=6 {
        let later = rig.paced(100, 200 + k * 600);
        read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
        later.tidy();
        assert_eq!(rig.place(&later).excused, ended);
    }
    assert_eq!(rig.recorded().1, ended);
}

/// A sleep start's refusal wait ends when its retry settles some other way: refused for no
/// limit, or failed (#364).
#[test]
fn a_sleep_start_s_refusal_wait_ends_when_its_retry_settles_another_way() {
    for retry in [
        Reply::refused("PRECONDITION_FAILED", "busy"),
        Reply::ok(r#"{"id":"op_s1","status":"failed"}"#),
    ] {
        let rig = Rig::new();
        asleep_with_a_turn(&rig);
        rig.fake
            .on("start", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
        rig.paced(100, 100).tidy();
        read(&rig, &rig.state, TURN1_DONE, ASLEEP, None);
        rig.fake.on("start", retry);
        rig.on("show", RUNNING);
        rig.paced(100, 200).tidy();
        assert_eq!(rig.calls_of("start").len(), 2);
        let after = rig.paced(100, 400);
        assert_eq!(HostWorker::host_state(&after).unwrap().waits, None);
        let place = rig.place(&after);
        assert_eq!(place.waits_on, None);
        assert_eq!(place.excused, [(100_000, 200_000)]);
    }
}

#[test]
fn a_turn_refused_for_a_precondition_that_an_earlier_holder_got_taken_under_the_next_attempt_is_not_launched_twice()
 {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING).on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when(
        "exec",
        "foundry:turn",
        Reply::refused("PRECONDITION_FAILED", "the workspace is not running"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("turn:1".into(), 1);
        })
        .unwrap();
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    let old = Exec {
        cwd: None,
        timeout_seconds: None,
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "# foundry:turn".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_1", &old, &format!("{KEY}:turn:1:2"))
        .unwrap();
    let launches = execs(&rig, "foundry:turn").len();
    rig.on("show", RUNNING).on("show", RUNNING);
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    for _ in 0..3 {
        rig.worker_with(state.clone()).tidy();
    }
    assert_eq!(execs(&rig, "foundry:turn").len(), launches);
    assert_eq!(rig.entry().attempts["turn:1"], 2);
}

#[test]
fn a_turn_an_earlier_holder_launched_at_a_later_attempt_than_the_record_holds_is_ended() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", RUNNING).on("show", RUNNING);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    rig.fake.when(
        "exec",
        "foundry:turn",
        Reply::refused("PRECONDITION_FAILED", "the workspace is not running"),
    );
    rig.worker()
        .start_session(build_id(), start(), first())
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("turn:1".into(), 1);
        })
        .unwrap();
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    let old = Exec {
        cwd: None,
        timeout_seconds: None,
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "# foundry:turn".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_1", &old, &format!("{KEY}:turn:1:2"))
        .unwrap();
    say(&rig, "operation show", "op_turn1", TURN1_DONE);
    rig.on("show", RUNNING);
    probe(&rig, "op_probe1", "alive\n");
    say(
        &rig,
        "exec",
        "foundry:end-turn",
        r#"{"id":"op_end1","status":"running"}"#,
    );
    rig.worker_with(Arc::default())
        .end_sessions(build_id())
        .unwrap();
    let end = execs(&rig, "foundry:end-turn");
    assert_eq!(end.len(), 1);
    assert_eq!(script_args(&end[0]), [dir(), "1".to_owned()]);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Seen {
    Check(String),
    Changing(String, String),
    Read,
}

pub(super) struct Watching {
    pub log: Arc<Mutex<Vec<Seen>>>,
    pub store: Arc<Mutex<Store>>,
}

pub(super) fn record_of(store: &Mutex<Store>) -> String {
    let held = lock(store).host_runs("acme/widgets").unwrap();
    format!("{held:?}")
}

impl crate::factory::worker::Guard for Watching {
    fn check(&self) -> Result<u64, crate::factory::worker::LeaseLost> {
        let record = record_of(&self.store);
        self.log.lock().unwrap().push(Seen::Check(record));
        Ok(3)
    }
}

pub(super) struct Tapped {
    pub inner: Arc<FakeVims>,
    pub log: Arc<Mutex<Vec<Seen>>>,
    pub store: Arc<Mutex<Store>>,
}

impl Vims for Tapped {
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        let seen = if call.key().is_some() || call.command() == "hold" {
            Seen::Changing(call.command().to_owned(), record_of(&self.store))
        } else {
            Seen::Read
        };
        self.log.lock().unwrap().push(seen);
        self.inner.call(call)
    }
}

pub(super) fn assert_checked_before_changes(log: &[Seen], wanted: &[&str]) {
    for command in wanted {
        assert!(
            log.iter()
                .any(|seen| matches!(seen, Seen::Changing(named, _) if named == command)),
            "no {command} was sent"
        );
    }
    for (at, seen) in log.iter().enumerate() {
        let Seen::Changing(command, record) = seen else {
            continue;
        };
        assert!(
            matches!(at.checked_sub(1).map(|before| &log[before]), Some(Seen::Check(checked)) if checked == record),
            "{command} was sent with no check after the last record write: {:?}",
            &log[at.saturating_sub(3)..=at]
        );
    }
}

fn worker_watching<'a>(
    rig: &'a Rig,
    guard: &'a Watching,
    log: &Arc<Mutex<Vec<Seen>>>,
) -> VimsWorker<'a> {
    let vims = Arc::new(Tapped {
        inner: rig.fake.clone(),
        log: log.clone(),
        store: rig.store.clone(),
    });
    VimsWorker::read(
        Some(vims),
        rig.state.clone(),
        &rig.store,
        guard,
        &rig.hub,
        Rig::scope(),
    )
    .unwrap()
    .with_skills(rig.skills.clone())
}

#[test]
fn the_lease_guard_is_checked_after_the_last_record_write_and_right_before_every_vims_call_that_changes_anything()
 {
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let rig = Rig::new();
    let guard = Watching {
        log: log.clone(),
        store: rig.store.clone(),
    };
    let w = || worker_watching(&rig, &guard, &log);
    rig.fake.on("exec", Reply::not_run("killed"));
    rig.script_build(3);
    w().create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    for _ in 0..5 {
        w().advance(build_id()).unwrap();
    }
    assert_eq!(rig.state.setup(build_id()), SetupState::Done);
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.on("show", RUNNING);
    w().start_session(build_id(), start(), first())
        .expect("the session starts");
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.fake.on("hold", Reply::ok(""));
    w().tidy();
    assert_checked_before_changes(&log.lock().unwrap(), &["new", "exec", "hold"]);
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let rig = Rig::new();
    let guard = Watching {
        log: log.clone(),
        store: rig.store.clone(),
    };
    let w = || worker_watching(&rig, &guard, &log);
    set_up(&rig);
    rig.on("pause", "{}");
    w().rest(build_id()).unwrap();
    rig.on("stop", "{}");
    rig.on("show", STOPPED);
    w().keep(build_id()).unwrap();
    assert_checked_before_changes(&log.lock().unwrap(), &["pause", "stop"]);
}

#[test]
fn a_holder_that_lost_its_lease_renews_no_hold_on_a_running_turn() {
    let rig = Rig::new();
    rig.fake.on("exec", Reply::not_run("killed"));
    rig.script_build(3);
    rig.create_build().unwrap();
    for _ in 0..5 {
        rig.worker().advance(build_id()).unwrap();
    }
    say(&rig, "exec", "foundry:body", OP_BODY1);
    say(&rig, "operation show", "op_body1", BODY1_DONE);
    say(&rig, "exec", "foundry:turn", OP_TURN1);
    rig.on("show", RUNNING);
    rig.worker()
        .start_session(build_id(), start(), first())
        .expect("the session starts");
    let view = read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    assert_eq!(seen(&view).0, Some(SessionState::Working));
    rig.fake.on("hold", Reply::ok(""));
    let guard = HeldFor::new(1).at(3);
    lapsing(&rig, rig.state.clone(), &guard).tidy();
    assert!(rig.calls_of("hold").is_empty());
    read(
        &rig,
        &rig.state,
        TURN1_DONE,
        RUNNING,
        Some(("op_probe1", "alive\n")),
    );
    rig.worker().tidy();
    assert_eq!(rig.calls_of("hold").len(), 1);
}

#[test]
fn a_found_build_whose_setup_settled_before_a_restart_starts_no_session_in_it() {
    for (case, show, template) in [
        (
            "gone",
            Reply::refused("NOT_FOUND", "no such workspace"),
            Reply::ok(template()),
        ),
        (
            "failed",
            Reply::ok(OLD_SHOWN),
            Reply::refused("NOT_FOUND", "no such template"),
        ),
    ] {
        let rig = Rig::new();
        old_new(&rig, 1, Reply::ok(NEW_OP));
        rig.fake.on("show", show);
        rig.fake.on("templates show", template);
        let before: Arc<VimsState> = Arc::default();
        rig.worker_with(before.clone())
            .create(VIMS, new_branch("fac/7-1", "main"))
            .expect("the create is answered, so the run records it");
        assert_ne!(before.setup(build_id()), SetupState::Running, "{case}");
        assert!(rig.entry().commit.is_empty(), "{case}");
        let after: Arc<VimsState> = Arc::default();
        let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
        let view = VimsView::read(None, &after, &runs, project(), me(), Duration::ZERO);
        let named = workspace_name(&run(), Role::Build);
        assert_eq!(view.workspaces_named(project(), &named)[0].body.setup, None);
        let calls = rig.fake.calls().len();
        let Err(WorkerError::Failed(why)) =
            rig.worker_with(after)
                .start_session(build_id(), start(), first())
        else {
            panic!("{case}: no session is started in a workspace that was never set up");
        };
        assert!(why.contains("never set up"), "{case}: {why}");
        assert_eq!(rig.fake.calls().len(), calls, "{case}: nothing is sent");
        let entry = rig.entry();
        assert!(entry.launch.is_none(), "{case}");
        assert!(!entry.attempts.contains_key("turn:1"), "{case}");
    }
}

mod lessons {
    use std::sync::atomic::Ordering;

    use foundry_proto::settings::Lesson;

    use super::*;
    use crate::lessons::{Queue, fixture};
    use crate::secrets::HIDDEN_UNREADABLE;

    const H1_FAILED: &str = r#"{"id":"op_h1","status":"succeeded","exitCode":1}"#;
    const AT: u64 = 7_000;
    const WAIT_MS: u64 = 60_000;

    fn output(lessons: &[(&str, &str)], delivered: &[(&str, &str)]) -> String {
        format!(
            "Last login: noise\n{}",
            fixture::harvest_output(lessons, delivered)
        )
    }

    fn changed() -> String {
        output(
            &[("review", "# review\n- hunter2-known leaked\n- fine\n")],
            &[("review", "# review\n")],
        )
    }

    fn nothing_changed() -> String {
        output(&[], &[])
    }

    fn harvests(rig: &Rig) -> Vec<Call> {
        execs(rig, "foundry:harvest")
    }

    fn send(rig: &Rig, id: &str) {
        rig.on("show", RUNNING);
        say(
            rig,
            "exec",
            "foundry:harvest",
            &format!(r#"{{"id":"{id}","status":"running"}}"#),
        );
    }

    fn running(rig: &Rig, id: &str) {
        say(
            rig,
            "operation show",
            id,
            &format!(r#"{{"id":"{id}","status":"running"}}"#),
        );
    }

    fn done(rig: &Rig, id: &str, logs: &str) {
        say(
            rig,
            "operation show",
            id,
            &format!(r#"{{"id":"{id}","status":"succeeded","exitCode":0}}"#),
        );
        rig.fake.when("operation logs", id, Reply::ok(logs));
    }

    fn pass(rig: &Rig, queue: &Queue) {
        rig.worker().with_lessons(queue.sender()).tidy();
    }

    fn texts(lessons: &[Lesson]) -> Vec<&str> {
        lessons.iter().map(|lesson| lesson.text.as_str()).collect()
    }

    fn ended(rig: &Rig) {
        ended_with(rig, &result_json("all done"));
        rig.wall.store(AT, Ordering::SeqCst);
    }

    #[test]
    fn a_turn_that_ended_is_harvested_by_one_keyless_exec_of_the_session_dir() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");

        pass(&rig, &queue);

        let sent = harvests(&rig);
        assert_eq!(sent.len(), 1);
        assert_eq!(script_args(&sent[0]), [dir()]);
        assert_eq!(sent[0].key(), None);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn a_pending_harvest_is_polled_next_pass_not_sent_twice_and_the_turn_is_marked_only_on_done() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        pass(&rig, &queue);
        running(&rig, "op_h1");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);
        assert!(queue.drain().is_empty());

        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);
        let added = queue.drain();

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(
            texts(&added),
            ["- \u{2022}\u{2022}\u{2022} leaked", "- fine"]
        );
        for lesson in &added {
            assert_eq!(lesson.skill, "review");
            assert_eq!(lesson.project, Some(project()));
            assert_eq!(lesson.session, session());
            assert_eq!(lesson.at, AT);
            assert!(!lesson.exported);
        }
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn a_harvest_that_changed_nothing_marks_the_turn_and_adds_nothing() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &nothing_changed());

        pass(&rig, &queue);
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn unparseable_output_leaves_the_turn_to_be_harvested_again() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", "FOUNDRY-LESSONS-BEGIN\nreview 900\nshort");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);
        assert!(queue.drain().is_empty());

        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 2);
    }

    #[test]
    fn a_harvest_that_failed_is_sent_again_next_pass() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        say(&rig, "operation show", "op_h1", H1_FAILED);
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);

        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
    }

    #[test]
    fn a_hide_that_gives_the_placeholder_adds_nothing_and_the_turn_is_harvested_again() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());
        let mut worker = rig.worker().with_lessons(queue.sender());
        worker.scope.hide = Arc::new(|text: &str| {
            if text.contains("hunter2-known") {
                HIDDEN_UNREADABLE.to_owned()
            } else {
                text.to_owned()
            }
        });
        worker.tidy();
        assert!(queue.drain().is_empty());

        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
    }

    #[test]
    fn a_takeover_harvests_from_the_copies_the_workspace_printed_with_no_skills_folder_here() {
        let rig = Rig::new();
        launched(&rig);
        rig.wall.store(AT, Ordering::SeqCst);
        let taken: Arc<VimsState> = Arc::default();
        let view = read(
            &rig,
            &taken,
            TURN1_DONE,
            RUNNING,
            Some(("op_probe1", &published(&result_json("all done")))),
        );
        assert_eq!(seen(&view).0, Some(SessionState::Idle));
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());

        rig.worker_with(taken).with_lessons(queue.sender()).tidy();

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(
            texts(&queue.drain()),
            ["- \u{2022}\u{2022}\u{2022} leaked", "- fine"]
        );
    }

    #[test]
    fn a_worker_with_no_sender_never_harvests() {
        let rig = Rig::new();
        ended(&rig);

        rig.worker().tidy();
        rig.worker().tidy();

        assert!(harvests(&rig).is_empty());
    }

    fn ending(rig: &Rig) {
        launched(rig);
        rig.wall.store(AT, Ordering::SeqCst);
        say(rig, "operation show", "op_turn1", TURN1_DONE);
        for _ in 0..12 {
            rig.on("show", RUNNING);
        }
        probe(rig, "op_probe2", "nofolder\n");
        rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
    }

    fn position(rig: &Rig, command: &str, needle: &str) -> usize {
        rig.fake
            .calls()
            .iter()
            .position(|call| {
                call.command() == command && call.argv().iter().any(|arg| arg.contains(needle))
            })
            .unwrap_or_else(|| panic!("no {command} call with {needle}"))
    }

    #[test]
    fn archive_harvests_after_the_turn_is_ended_and_before_the_workspace_is_removed() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(script_args(&harvests(&rig)[0]), [dir()]);
        assert!(
            position(&rig, "exec", "foundry:probe") < position(&rig, "exec", "foundry:harvest")
        );
        assert!(position(&rig, "exec", "foundry:harvest") < position(&rig, "remove", ""));
        let added = queue.drain();
        assert_eq!(
            texts(&added),
            ["- \u{2022}\u{2022}\u{2022} leaked", "- fine"]
        );
        assert_eq!(added[0].at, AT);
        assert_eq!(added[0].project, Some(project()));
    }

    #[test]
    fn keep_harvests_before_the_stop() {
        let rig = Rig::new();
        ending(&rig);
        rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());

        rig.worker()
            .with_lessons(queue.sender())
            .keep(build_id())
            .unwrap();

        assert!(position(&rig, "exec", "foundry:harvest") < position(&rig, "stop", ""));
        assert_eq!(queue.drain().len(), 2);
    }

    #[test]
    fn a_session_ended_through_end_sessions_is_harvested_once() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());

        rig.worker()
            .with_lessons(queue.sender())
            .end_sessions(build_id())
            .unwrap();
        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(queue.drain().len(), 2);
        assert!(rig.calls_of("remove").is_empty());
        assert!(rig.calls_of("stop").is_empty());

        rig.worker()
            .with_lessons(queue.sender())
            .end_sessions(build_id())
            .unwrap();
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn a_pending_end_harvest_holds_the_removal_back_for_at_most_sixty_seconds() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert_eq!(harvests(&rig).len(), 1);
        assert!(rig.calls_of("remove").is_empty());
        let waits = to_remove(&rig)[0].waits_on.clone().expect("owed");
        assert!(waits.contains("lessons"), "{waits}");

        rig.wall.store(AT + WAIT_MS - 1, Ordering::SeqCst);
        running(&rig, "op_h1");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        running(&rig, "op_h1");
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn a_pending_end_harvest_that_finishes_in_time_adds_its_lessons_and_lets_the_removal_go() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + 5_000, Ordering::SeqCst);
        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn a_workspace_that_is_asleep_is_not_harvested_and_the_removal_goes() {
        for state in [ASLEEP, PAUSED, STOPPED] {
            let rig = Rig::new();
            launched(&rig);
            say(&rig, "operation show", "op_turn1", TURN1_DONE);
            for _ in 0..12 {
                rig.on("show", state);
            }
            rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
            let mut queue = Queue::new();

            rig.worker()
                .with_lessons(queue.sender())
                .archive(build_id())
                .unwrap();

            assert!(harvests(&rig).is_empty(), "{state}");
            assert_eq!(
                keys_of(&rig, "remove"),
                [format!("{KEY}:remove:1")],
                "{state}"
            );
            assert!(queue.drain().is_empty());
        }
    }

    #[test]
    fn a_workspace_vims_cannot_show_is_not_waited_on() {
        let rig = Rig::new();
        launched(&rig);
        say(&rig, "operation show", "op_turn1", TURN1_DONE);
        rig.fake
            .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
        rig.fake
            .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
        rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
        let queue = Queue::new();

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        assert!(harvests(&rig).is_empty());
    }

    #[test]
    fn an_end_harvest_that_fails_does_not_hold_the_removal_back() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        say(&rig, "operation show", "op_h1", H1_FAILED);

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn an_end_harvest_that_does_not_read_is_sent_again_until_sixty_seconds_then_the_removal_goes() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", "login noise only");

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(rig.calls_of("remove").is_empty());
        let waits = to_remove(&rig)[0].waits_on.clone().expect("owed");
        assert!(waits.contains("lessons"), "{waits}");

        rig.wall.store(AT + WAIT_MS - 1, Ordering::SeqCst);
        send(&rig, "op_h2");
        done(&rig, "op_h2", "login noise only");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 2);
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        send(&rig, "op_h3");
        done(&rig, "op_h3", "login noise only");
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn an_end_harvest_whose_hide_cannot_read_the_store_is_sent_again_and_its_lessons_are_added() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());
        let mut worker = rig.worker().with_lessons(queue.sender());
        worker.scope.hide = Arc::new(|_: &str| HIDDEN_UNREADABLE.to_owned());

        worker.archive(build_id()).unwrap();
        assert!(queue.drain().is_empty());
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + 5_000, Ordering::SeqCst);
        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn a_worker_with_no_sender_sends_no_harvest_at_the_end() {
        let rig = Rig::new();
        ending(&rig);

        rig.worker().archive(build_id()).unwrap();

        assert!(harvests(&rig).is_empty());
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn a_workspace_that_never_had_a_turn_is_not_harvested_at_the_end() {
        let rig = Rig::new();
        set_up(&rig);
        rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
        rig.on("show", RUNNING);
        let queue = Queue::new();

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        assert!(harvests(&rig).is_empty());
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        let waits = to_remove(&rig)[0].waits_on.clone().unwrap_or_default();
        assert!(!waits.contains("lessons"), "{waits}");
    }

    fn end_turn_running(rig: &Rig, polls: usize) {
        launched(rig);
        rig.wall.store(AT, Ordering::SeqCst);
        say(rig, "operation show", "op_turn1", TURN1_DONE);
        for _ in 0..12 {
            rig.on("show", RUNNING);
        }
        probe(rig, "op_probe2", "alive\n");
        say(
            rig,
            "exec",
            "foundry:end-turn",
            r#"{"id":"op_end1","status":"running"}"#,
        );
        show_op(
            rig,
            "op_end1",
            r#"{"id":"op_end1","status":"running"}"#,
            polls,
        );
    }

    #[test]
    fn the_end_harvest_waits_for_the_turn_to_be_ended_then_goes_before_the_removal() {
        let rig = Rig::new();
        end_turn_running(&rig, 1);
        show_op(
            &rig,
            "op_end1",
            r#"{"id":"op_end1","status":"succeeded","exitCode":0}"#,
            1,
        );
        rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
        for _ in 0..12 {
            rig.on("show", RUNNING);
        }
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(harvests(&rig).is_empty());
        assert!(rig.calls_of("remove").is_empty());
        let waits = to_remove(&rig)[0].waits_on.clone().expect("owed");
        assert!(waits.contains("lessons"), "{waits}");

        pass(&rig, &queue);
        assert!(harvests(&rig).is_empty());
        assert!(rig.calls_of("remove").is_empty());

        for _ in 0..6 {
            rig.on("show", RUNNING);
        }
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(queue.drain().len(), 2);
        assert!(position(&rig, "exec", "foundry:harvest") < position(&rig, "remove", ""));
    }

    #[test]
    fn a_pending_end_harvest_whose_poll_errors_once_is_polled_again_before_the_removal() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        rig.fake.when("operation show", "op_h1", Reply::timeout());
        pass(&rig, &queue);
        assert!(rig.calls_of("remove").is_empty());

        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn a_workspace_asleep_or_at_rest_is_sent_no_turn_harvest() {
        let rig = Rig::new();
        ended(&rig);
        let queue = Queue::new();
        rig.on("show", ASLEEP);
        pass(&rig, &queue);
        assert!(harvests(&rig).is_empty());

        let rig = Rig::new();
        ended(&rig);
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let _ = rig.worker().rest(build_id());
        rig.on("show", RUNNING);
        pass(&rig, &queue);
        assert!(harvests(&rig).is_empty());
    }

    #[test]
    fn a_harvest_that_fails_is_sent_again_while_the_workspace_runs_and_not_while_it_is_asleep() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        for n in 1..=4 {
            send(&rig, &format!("op_h{n}"));
            say(
                &rig,
                "operation show",
                &format!("op_h{n}"),
                &format!(r#"{{"id":"op_h{n}","status":"succeeded","exitCode":1}}"#),
            );
            pass(&rig, &queue);
        }
        assert_eq!(harvests(&rig).len(), 4);

        rig.on("show", ASLEEP);
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 4);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn a_rest_waits_on_a_pending_turn_harvest_then_pauses_once_its_lessons_are_taken() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);

        let waiting = rig.worker().with_lessons(queue.sender()).rest(build_id());
        let Err(WorkerError::Unreachable(why)) = waiting else {
            panic!("the rest waits: {waiting:?}");
        };
        assert!(why.contains("lessons"), "{why}");
        assert!(rig.calls_of("pause").is_empty());
        assert_eq!(harvests(&rig).len(), 1);

        done(&rig, "op_h1", &changed());
        let _ = rig.worker().with_lessons(queue.sender()).rest(build_id());

        assert_eq!(queue.drain().len(), 2);
        assert_eq!(rig.calls_of("pause").len(), 1);
    }

    #[test]
    fn a_rest_waits_on_a_harvest_that_stays_pending_for_at_most_sixty_seconds() {
        let rig = Rig::new();
        ended(&rig);
        let queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let rest = |rig: &Rig| rig.worker().with_lessons(queue.sender()).rest(build_id());

        assert!(rest(&rig).is_err());
        rig.wall.store(AT + WAIT_MS - 1, Ordering::SeqCst);
        running(&rig, "op_h1");
        rig.on("show", RUNNING);
        assert!(rest(&rig).is_err());
        assert!(rig.calls_of("pause").is_empty());

        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        running(&rig, "op_h1");
        rig.on("show", RUNNING);
        let _ = rest(&rig);

        assert_eq!(rig.calls_of("pause").len(), 1);
    }

    #[test]
    fn a_second_turn_that_ends_is_harvested_by_a_second_exec_and_no_third() {
        use crate::factory::vims::turns::TurnResult;
        use crate::factory::vims::worker::turns::TurnSeen;

        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);
        assert_eq!(queue.drain().len(), 2);

        rig.state.see_turn(
            build_id(),
            2,
            TurnSeen::Ended(TurnResult {
                result: "again".into(),
                session: None,
                error: false,
                denied: Vec::new(),
            }),
        );
        send(&rig, "op_h2");
        done(
            &rig,
            "op_h2",
            &output(
                &[("review", "# review\n- a third one\n")],
                &[("review", "# review\n")],
            ),
        );
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(texts(&queue.drain()), ["- a third one"]);

        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 2);
    }

    fn wake(rig: &Rig, n: u32) {
        rig.on(
            "start",
            &format!(r#"{{"id":"op_s{n}","status":"running"}}"#),
        );
        let _ = rig.worker().wake(build_id());
        say(
            rig,
            "operation show",
            &format!("op_s{n}"),
            &format!(r#"{{"id":"op_s{n}","status":"succeeded"}}"#),
        );
        rig.worker().wake(build_id()).unwrap();
    }

    fn ended_turn(rig: &Rig, n: u32) {
        use crate::factory::vims::turns::TurnResult;
        use crate::factory::vims::worker::turns::TurnSeen;
        rig.state.see_turn(
            build_id(),
            n,
            TurnSeen::Ended(TurnResult {
                result: "again".into(),
                session: None,
                error: false,
                denied: Vec::new(),
            }),
        );
    }

    #[test]
    fn a_second_rest_after_a_wake_waits_on_the_second_turn_s_harvest_too() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let rest = |rig: &Rig| rig.worker().with_lessons(queue.sender()).rest(build_id());
        assert!(rest(&rig).is_err());
        assert!(rig.calls_of("pause").is_empty());

        done(&rig, "op_h1", &nothing_changed());
        rig.on("show", RUNNING);
        pass(&rig, &queue);
        assert!(rest(&rig).is_err());
        assert_eq!(rig.calls_of("pause").len(), 1);
        say(
            &rig,
            "operation show",
            "op_p1",
            r#"{"id":"op_p1","status":"succeeded"}"#,
        );
        rest(&rig).unwrap();
        wake(&rig, 1);

        rig.wall.store(AT + 10 * WAIT_MS, Ordering::SeqCst);
        ended_turn(&rig, 2);
        send(&rig, "op_h2");
        running(&rig, "op_h2");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 2);
        rig.on("pause", r#"{"id":"op_p2","status":"running"}"#);
        rig.on("show", RUNNING);
        running(&rig, "op_h2");
        let waiting = rest(&rig);

        let Err(WorkerError::Unreachable(why)) = waiting else {
            panic!("the rest waits: {waiting:?}");
        };
        assert!(why.contains("lessons"), "{why}");
        assert_eq!(rig.calls_of("pause").len(), 1);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn a_rest_of_a_workspace_that_shows_asleep_or_cannot_be_shown_sends_no_harvest_and_pauses() {
        for refused in [false, true] {
            let rig = Rig::new();
            ended(&rig);
            let queue = Queue::new();
            if refused {
                rig.fake.on("show", Reply::timeout());
            } else {
                rig.on("show", ASLEEP);
            }
            rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);

            let _ = rig.worker().with_lessons(queue.sender()).rest(build_id());

            assert!(harvests(&rig).is_empty(), "{refused}");
            assert_eq!(rig.calls_of("pause").len(), 1, "{refused}");
        }
    }

    #[test]
    fn a_rest_whose_harvest_did_not_parse_holds_the_pause_and_sends_it_again_next_call() {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        rig.on("show", RUNNING);
        send(&rig, "op_h1");
        done(&rig, "op_h1", "garbage");
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let rest = |rig: &Rig| rig.worker().with_lessons(queue.sender()).rest(build_id());

        let held = rest(&rig);
        let Err(WorkerError::Unreachable(why)) = held else {
            panic!("the rest waits: {held:?}");
        };
        assert!(why.contains("lessons"), "{why}");
        assert!(rig.calls_of("pause").is_empty());
        assert_eq!(harvests(&rig).len(), 1);

        rig.on("show", RUNNING);
        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        let _ = rest(&rig);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
        assert_eq!(rig.calls_of("pause").len(), 1);
    }

    #[test]
    fn a_rest_whose_harvest_failed_lets_the_pause_go_once_the_lease_is_lost() {
        let rig = Rig::new();
        ended(&rig);
        let queue = Queue::new();
        rig.on("show", RUNNING);
        send(&rig, "op_h1");
        done(&rig, "op_h1", "garbage");
        let held = rig.worker().with_lessons(queue.sender()).rest(build_id());
        let Err(WorkerError::Unreachable(why)) = held else {
            panic!("the rest waits: {held:?}");
        };
        assert!(why.contains("lessons"), "{why}");
        assert_eq!(harvests(&rig).len(), 1);

        rig.on("show", RUNNING);
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let guard = HeldFor::new(0).at(3);
        let lapsed = lapsing(&rig, rig.state.clone(), &guard)
            .with_wall(rig.wall())
            .with_lessons(queue.sender())
            .rest(build_id());

        assert!(
            matches!(&lapsed, Err(WorkerError::Failed(why)) if why.contains("lease is lost")),
            "{lapsed:?}"
        );
        assert!(rig.calls_of("pause").is_empty());
        assert_eq!(harvests(&rig).len(), 1);
    }

    #[test]
    fn a_rest_whose_harvest_keeps_failing_lets_the_pause_go_after_sixty_seconds() {
        let rig = Rig::new();
        ended(&rig);
        let queue = Queue::new();
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let rest = |rig: &Rig| rig.worker().with_lessons(queue.sender()).rest(build_id());

        rig.on("show", RUNNING);
        send(&rig, "op_h1");
        say(&rig, "operation show", "op_h1", H1_FAILED);
        assert!(rest(&rig).is_err());
        assert!(rig.calls_of("pause").is_empty());

        rig.wall.store(AT + WAIT_MS - 1, Ordering::SeqCst);
        rig.on("show", RUNNING);
        send(&rig, "op_h2");
        say(
            &rig,
            "operation show",
            "op_h2",
            &H1_FAILED.replace("op_h1", "op_h2"),
        );
        assert!(rest(&rig).is_err());
        assert!(rig.calls_of("pause").is_empty());

        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        rig.on("show", RUNNING);
        send(&rig, "op_h3");
        say(
            &rig,
            "operation show",
            "op_h3",
            &H1_FAILED.replace("op_h1", "op_h3"),
        );
        let _ = rest(&rig);

        assert_eq!(rig.calls_of("pause").len(), 1);
    }

    #[test]
    fn a_second_rest_of_a_workspace_already_at_rest_does_not_wait_on_lessons() {
        let rig = Rig::new();
        ended(&rig);
        let queue = Queue::new();
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let _ = rig.worker().rest(build_id());
        assert_eq!(rig.calls_of("pause").len(), 1);

        rig.on("show", RUNNING);
        let again = rig.worker().with_lessons(queue.sender()).rest(build_id());

        if let Err(WorkerError::Unreachable(why)) = again {
            assert!(!why.contains("lessons"), "{why}");
        }
        assert!(harvests(&rig).is_empty());
        assert_eq!(rig.calls_of("pause").len(), 1);
    }

    #[test]
    fn a_harvest_that_stays_pending_lets_the_pause_go_after_sixty_seconds_and_leaves_the_turn_to_harvest()
     {
        let rig = Rig::new();
        ended(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let rest = |rig: &Rig| rig.worker().with_lessons(queue.sender()).rest(build_id());
        assert!(rest(&rig).is_err());
        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        running(&rig, "op_h1");
        rig.on("show", RUNNING);
        let _ = rest(&rig);
        assert_eq!(rig.calls_of("pause").len(), 1);
        say(
            &rig,
            "operation show",
            "op_p1",
            r#"{"id":"op_p1","status":"succeeded"}"#,
        );
        rest(&rig).unwrap();
        wake(&rig, 1);

        say(
            &rig,
            "operation show",
            "op_h1",
            r#"{"id":"op_h1","status":"succeeded","exitCode":1}"#,
        );
        pass(&rig, &queue);
        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
    }

    #[test]
    fn a_live_turn_s_end_and_harvest_each_take_their_own_passes_and_the_removal_follows_the_lessons()
     {
        let rig = Rig::new();
        launched(&rig);
        rig.wall.store(AT, Ordering::SeqCst);
        say(&rig, "operation show", "op_turn1", TURN1_DONE);
        for _ in 0..20 {
            rig.on("show", RUNNING);
        }
        say(
            &rig,
            "exec",
            "foundry:probe",
            r#"{"id":"op_probe2","status":"running"}"#,
        );
        running(&rig, "op_probe2");
        say(
            &rig,
            "exec",
            "foundry:end-turn",
            r#"{"id":"op_end1","status":"running"}"#,
        );
        rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
        let mut queue = Queue::new();

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + 30_000, Ordering::SeqCst);
        say(&rig, "operation show", "op_turn1", TURN1_DONE);
        done(&rig, "op_probe2", "alive\n");
        pass(&rig, &queue);
        assert_eq!(execs(&rig, "foundry:end-turn").len(), 1);
        assert!(harvests(&rig).is_empty());

        rig.wall.store(AT + 60_000, Ordering::SeqCst);
        say(
            &rig,
            "operation show",
            "op_end1",
            r#"{"id":"op_end1","status":"succeeded","exitCode":0}"#,
        );
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + 90_000, Ordering::SeqCst);
        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);

        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn a_harvest_that_finishes_on_the_pass_past_its_deadline_is_still_read() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);

        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn a_rest_waits_on_a_turn_whose_harvest_is_in_flight_with_a_timer_of_that_turn_alone() {
        let rig = Rig::new();
        ended(&rig);
        let queue = Queue::new();
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
        let rest = |rig: &Rig| rig.worker().with_lessons(queue.sender()).rest(build_id());
        assert!(rest(&rig).is_err());

        rig.wall.store(AT + 2 * WAIT_MS, Ordering::SeqCst);
        ended_turn(&rig, 2);
        send(&rig, "op_h2");
        running(&rig, "op_h2");
        let waiting = rest(&rig);

        let Err(WorkerError::Unreachable(why)) = waiting else {
            panic!("the rest waits: {waiting:?}");
        };
        assert!(why.contains("lessons"), "{why}");
        assert!(rig.calls_of("pause").is_empty());
    }

    fn end_turn_never_settles(rig: &Rig) {
        end_turn_running(rig, 12);
        for _ in 0..12 {
            rig.on("show", RUNNING);
        }
        rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    }

    #[test]
    fn a_turn_end_that_never_settles_delays_the_harvest_by_five_of_its_own_passes_and_does_not_drop_it()
     {
        let rig = Rig::new();
        end_turn_never_settles(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        done(&rig, "op_h1", &changed());

        rig.worker()
            .with_lessons(queue.sender())
            .keep(build_id())
            .unwrap();
        for _ in 0..3 {
            for _ in 0..4 {
                let _ = rig.worker();
            }
            rig.wall.fetch_add(WAIT_MS, Ordering::SeqCst);
            pass(&rig, &queue);
            assert!(harvests(&rig).is_empty());
            assert!(rig.calls_of("stop").is_empty());
        }

        for _ in 0..4 {
            let _ = rig.worker();
        }
        rig.wall.fetch_add(WAIT_MS, Ordering::SeqCst);
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    }

    fn unsettled_end_turn(rig: &Rig) {
        launched(rig);
        rig.wall.store(AT, Ordering::SeqCst);
        say(rig, "operation show", "op_turn1", TURN1_DONE);
        for _ in 0..2 {
            rig.on("show", RUNNING);
        }
        probe(rig, "op_probe2", "alive\n");
        say(
            rig,
            "exec",
            "foundry:end-turn",
            r#"{"id":"op_end1","status":"running"}"#,
        );
        show_op(rig, "op_end1", r#"{"id":"op_end1","status":"running"}"#, 12);
        rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    }

    #[test]
    fn a_stop_is_driven_at_once_when_the_workspace_cannot_be_read_or_is_not_running() {
        for last in [None, Some(PAUSED), Some(STOPPED)] {
            let rig = Rig::new();
            unsettled_end_turn(&rig);
            let queue = Queue::new();
            rig.worker()
                .with_lessons(queue.sender())
                .keep(build_id())
                .unwrap();
            assert!(rig.calls_of("stop").is_empty(), "{last:?}");
            match last {
                Some(reply) => {
                    rig.on("show", reply);
                }
                None => {
                    rig.fake.on("show", Reply::timeout());
                }
            }

            pass(&rig, &queue);

            assert!(harvests(&rig).is_empty(), "{last:?}");
            assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")], "{last:?}");
        }
    }

    #[test]
    fn calls_to_end_in_one_pass_count_as_one_pass_of_the_turn_end_wait() {
        let rig = Rig::new();
        end_turn_never_settles(&rig);
        let queue = Queue::new();
        let worker = rig.worker().with_lessons(queue.sender());
        worker.keep(build_id()).unwrap();
        for _ in 0..8 {
            worker.tidy();
        }

        assert!(harvests(&rig).is_empty());
        assert!(rig.calls_of("stop").is_empty());
    }

    #[test]
    fn a_live_turn_that_takes_passes_a_minute_apart_is_still_harvested_before_the_removal() {
        let rig = Rig::new();
        launched(&rig);
        rig.wall.store(AT, Ordering::SeqCst);
        say(&rig, "operation show", "op_turn1", TURN1_DONE);
        say(&rig, "operation show", "op_turn1", TURN1_DONE);
        for _ in 0..20 {
            rig.on("show", RUNNING);
        }
        say(
            &rig,
            "exec",
            "foundry:probe",
            r#"{"id":"op_probe2","status":"running"}"#,
        );
        running(&rig, "op_probe2");
        say(
            &rig,
            "exec",
            "foundry:end-turn",
            r#"{"id":"op_end1","status":"running"}"#,
        );
        rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
        let mut queue = Queue::new();

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        rig.wall.fetch_add(WAIT_MS, Ordering::SeqCst);
        done(&rig, "op_probe2", "alive\n");
        pass(&rig, &queue);
        assert_eq!(execs(&rig, "foundry:end-turn").len(), 1);

        rig.wall.fetch_add(WAIT_MS, Ordering::SeqCst);
        running(&rig, "op_end1");
        pass(&rig, &queue);
        assert!(harvests(&rig).is_empty());

        rig.wall.fetch_add(WAIT_MS, Ordering::SeqCst);
        say(
            &rig,
            "operation show",
            "op_end1",
            r#"{"id":"op_end1","status":"succeeded","exitCode":0}"#,
        );
        send(&rig, "op_h1");
        running(&rig, "op_h1");
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 1);
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.fetch_add(WAIT_MS / 2, Ordering::SeqCst);
        done(&rig, "op_h1", &changed());
        pass(&rig, &queue);

        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn an_end_harvest_whose_exec_is_refused_does_not_hold_the_removal() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        rig.fake.when(
            "exec",
            "foundry:harvest",
            Reply::refused("PRECONDITION_FAILED", "not running"),
        );

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn an_end_harvest_whose_operation_is_not_found_does_not_hold_the_removal() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        rig.fake.when(
            "operation show",
            "op_h1",
            Reply::refused("NOT_FOUND", "gone"),
        );

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();

        assert_eq!(harvests(&rig).len(), 1);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        assert!(queue.drain().is_empty());
    }

    #[test]
    fn an_end_harvest_whose_exec_has_no_answer_is_sent_again_and_its_lessons_are_added() {
        for no_answer in [Reply::timeout(), Reply::not_run("gone")] {
            let rig = Rig::new();
            ending(&rig);
            let mut queue = Queue::new();
            rig.fake.when("exec", "foundry:harvest", no_answer);

            rig.worker()
                .with_lessons(queue.sender())
                .archive(build_id())
                .unwrap();
            assert_eq!(harvests(&rig).len(), 1);
            assert!(rig.calls_of("remove").is_empty());
            let waits = to_remove(&rig)[0].waits_on.clone().expect("owed");
            assert!(waits.contains("lessons"), "{waits}");

            rig.wall.store(AT + 5_000, Ordering::SeqCst);
            send(&rig, "op_h1");
            done(&rig, "op_h1", &changed());
            pass(&rig, &queue);

            assert_eq!(harvests(&rig).len(), 2);
            assert_eq!(queue.drain().len(), 2);
            assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        }
    }

    #[test]
    fn an_end_harvest_whose_logs_have_no_answer_is_sent_again_and_its_lessons_are_added() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        send(&rig, "op_h1");
        say(
            &rig,
            "operation show",
            "op_h1",
            r#"{"id":"op_h1","status":"succeeded","exitCode":0}"#,
        );
        rig.fake.when("operation logs", "op_h1", Reply::timeout());

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + 5_000, Ordering::SeqCst);
        send(&rig, "op_h2");
        done(&rig, "op_h2", &changed());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(queue.drain().len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    }

    #[test]
    fn an_end_harvest_with_no_answer_for_sixty_seconds_lets_the_removal_go() {
        let rig = Rig::new();
        ending(&rig);
        let mut queue = Queue::new();
        rig.fake.when("exec", "foundry:harvest", Reply::timeout());

        rig.worker()
            .with_lessons(queue.sender())
            .archive(build_id())
            .unwrap();
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + WAIT_MS - 1, Ordering::SeqCst);
        rig.on("show", RUNNING);
        rig.fake.when("exec", "foundry:harvest", Reply::timeout());
        pass(&rig, &queue);
        assert_eq!(harvests(&rig).len(), 2);
        assert!(rig.calls_of("remove").is_empty());

        rig.wall.store(AT + WAIT_MS, Ordering::SeqCst);
        rig.on("show", RUNNING);
        rig.fake.when("exec", "foundry:harvest", Reply::timeout());
        pass(&rig, &queue);

        assert_eq!(harvests(&rig).len(), 2);
        assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
        assert!(queue.drain().is_empty());
    }

    mod end_harvest_window {
        use super::*;

        #[test]
        fn an_end_harvest_that_did_not_read_sends_no_new_exec_once_sixty_seconds_have_passed() {
            let rig = Rig::new();
            ending(&rig);
            let mut queue = Queue::new();
            send(&rig, "op_h1");
            done(&rig, "op_h1", "login noise only");
            rig.worker()
                .with_lessons(queue.sender())
                .archive(build_id())
                .unwrap();
            assert!(rig.calls_of("remove").is_empty());

            rig.wall.store(AT + 50_000, Ordering::SeqCst);
            send(&rig, "op_h2");
            done(&rig, "op_h2", "login noise only");
            pass(&rig, &queue);
            assert_eq!(harvests(&rig).len(), 2);
            assert!(rig.calls_of("remove").is_empty());

            rig.wall.store(AT + WAIT_MS + 1, Ordering::SeqCst);
            send(&rig, "op_h3");
            done(&rig, "op_h3", &changed());
            pass(&rig, &queue);

            assert_eq!(harvests(&rig).len(), 2);
            assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
            assert!(queue.drain().is_empty());
        }
    }
}

mod a_session_shown_as_ended {
    use super::*;

    fn is_shown_ended_only_while_vims_answers(rig: &Rig) {
        rig.fake.on("github", Reply::ok(tom()));
        let view = view_with(rig, &rig.state);
        assert_eq!(seen(&view), (None, None));
        assert!(view.session_ended(session()));
        rig.fake.on("github", Reply::timeout());
        assert!(!view_with(rig, &rig.state).session_ended(session()));
    }

    #[test]
    fn is_a_headless_one_whose_workspace_was_kept() {
        let rig = Rig::new();
        ended_with(&rig, &result_json("one done"));
        rig.on("stop", r#"{"id":"wsp_1","status":"stopped"}"#);
        rig.worker().keep(build_id()).unwrap();
        is_shown_ended_only_while_vims_answers(&rig);
    }

    #[test]
    fn is_a_headless_one_whose_only_ending_step_is_its_removal() {
        let rig = Rig::new();
        ended_with(&rig, &result_json("one done"));
        rig.worker()
            .write_entry(&run(), Role::Build, |entry| {
                entry.attempts.insert(Step::Remove.to_string(), 1);
            })
            .unwrap();
        is_shown_ended_only_while_vims_answers(&rig);
    }

    #[test]
    fn is_not_a_headless_one_whose_turn_ended_and_whose_end_nobody_asked_for() {
        let rig = Rig::new();
        ended_with(&rig, &result_json("one done"));
        let view = view_with(&rig, &rig.state);
        assert_eq!(seen(&view).0, Some(SessionState::Idle));
        assert!(!view.session_ended(session()));
    }
}

mod a_working_session_that_could_not_be_read {
    use super::*;

    const PROBING: &str = r#"{"id":"op_probe1","status":"running"}"#;

    fn is_unread(view: &VimsView) -> bool {
        assert_eq!(seen(view).0, Some(SessionState::Working));
        HostSource::session_unread(view, session())
    }

    fn silent(rig: &Rig) -> VimsView {
        rig.fake.on("github", Reply::timeout());
        view_with(rig, &rig.state)
    }

    fn running() -> Rig {
        let rig = Rig::new();
        launched(&rig);
        rig
    }

    fn alive(rig: &Rig, probe: &str) {
        let view = read(
            rig,
            &rig.state,
            TURN1_DONE,
            RUNNING,
            Some((probe, "alive\n")),
        );
        assert!(!is_unread(&view));
    }

    fn still_probing(rig: &Rig) -> VimsView {
        say(rig, "operation show", "op_probe1", PROBING);
        read(rig, &rig.state, TURN1_DONE, RUNNING, None)
    }

    #[test]
    fn is_not_one_whose_turn_was_probed_alive() {
        alive(&running(), "op_probe1");
    }

    #[test]
    fn is_one_while_vims_does_not_answer_even_when_it_was_alive_a_pass_ago() {
        let rig = running();
        alive(&rig, "op_probe0");
        assert!(is_unread(&silent(&rig)));
    }

    #[test]
    fn is_one_whose_workspace_sleeps_or_has_stopped() {
        for workspace in [ASLEEP, PAUSED, STOPPED] {
            let rig = running();
            alive(&rig, "op_probe0");
            let view = read(&rig, &rig.state, TURN1_DONE, workspace, None);
            assert!(is_unread(&view), "{workspace}");
        }
    }

    #[test]
    fn is_one_whose_launch_is_not_finished_or_has_no_process() {
        let rig = running();
        assert!(is_unread(&read(&rig, &rig.state, OP_TURN1, RUNNING, None)));
        let rig = running();
        let no_process = Some(("op_probe1", "nopid\n"));
        let view = read(&rig, &rig.state, TURN1_DONE, RUNNING, no_process);
        assert!(is_unread(&view));
    }

    #[test]
    fn is_one_whose_launch_was_refused() {
        let rig = running();
        let failed = r#"{"id":"op_turn1","status":"succeeded","exitCode":3}"#;
        rig.fake
            .when("operation logs", "op_turn1", Reply::ok("no folder"));
        let no_folder = Some(("op_probe1", "nofolder\n"));
        let view = read(&rig, &rig.state, failed, RUNNING, no_folder);
        assert!(HostSource::session_refused(&view, session()).is_some());
        assert!(is_unread(&view));
    }

    #[test]
    fn is_not_one_alive_a_pass_ago_whose_next_probe_was_just_sent() {
        let rig = running();
        alive(&rig, "op_probe0");
        say(&rig, "exec", "foundry:probe", PROBING);
        assert!(!is_unread(&still_probing(&rig)));
        assert!(
            is_unread(&still_probing(&rig)),
            "a probe unanswered for a second pass is no sign of work"
        );
    }

    #[test]
    fn is_one_never_probed_alive_whose_first_probe_was_just_sent() {
        let rig = running();
        say(&rig, "exec", "foundry:probe", PROBING);
        assert!(is_unread(&still_probing(&rig)));
    }

    #[test]
    fn is_not_one_whose_turn_ended() {
        let rig = Rig::new();
        ended_with(&rig, &result_json("one done"));
        let view = view_with(&rig, &rig.state);
        assert!(!HostSource::session_unread(&view, session()));
    }
}
