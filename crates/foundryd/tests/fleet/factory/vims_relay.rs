use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use foundry_proto::factory::{HostKind, HostSettings, Power, RunId, SessionTask, VimsSettings};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundryd::clock::FakeClock;
use foundryd::factory::vims::fake::{KeptSession, real};
use foundryd::factory::vims::ids::session_id;
use foundryd::factory::vims::relay::Relay;
use foundryd::factory::vims::relay::keys::{SessionStep, session_key};
use foundryd::factory::vims::relay::owner::{Plan, Standing};
use foundryd::factory::vims::relay::schedule::READ_EVERY;
use foundryd::factory::vims::relay::scripts::{
    Caller, EXIT_NOT_OWNER, Kind, Launch, Owner, fence_exec,
};
use foundryd::factory::vims::{FakeVims, Reply, Role, Vims};
use serde_json::json;
use tokio::task::JoinHandle;

use super::build::{profile, template};
use super::{Harness, LOGIN, Options, REPO, WAIT, config, git, isolated};
use crate::{Fleet, lock, until};

const WS: &str = "wsp_1";
const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;
const WORD: &str = "ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC";
const DONE: &str =
    "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/101";

fn marked(n: u32) -> String {
    json!({"hook_event_name": "UserPromptSubmit", "marker": n}).to_string()
}

fn stopped(message: &str) -> String {
    json!({"hook_event_name": "Stop", "last_assistant_message": message}).to_string()
}

fn run_12() -> RunId {
    RunId::new(REPO, 12, 1).unwrap()
}

fn build_session() -> SessionId {
    session_id(&run_12(), Role::Build)
}

fn kept(fake: &FakeVims, session: SessionId) -> KeptSession {
    fake.kept_session(WS, session).unwrap_or_default()
}

fn relay_vims(gate_one_fails: bool, log: &str) -> Arc<FakeVims> {
    let running = |id: &str| Reply::ok(format!(r#"{{"id":"{id}","status":"running"}}"#));
    let ended = |id: &str, code: i32| {
        Reply::ok(format!(
            r#"{{"id":"{id}","status":"succeeded","exitCode":{code}}}"#
        ))
    };
    let fake = Arc::new(FakeVims::new());
    fake.workspace(WS);
    let often = |command: &str, needle: &str, reply: Reply| {
        for _ in 0..60 {
            fake.when(command, needle, reply.clone());
        }
    };
    let (github, template, profile) = (real::github(&[("acme", LOGIN)]), template(), profile());
    for _ in 0..5000 {
        fake.on("github", Reply::ok(github.clone()));
        fake.on("templates show", Reply::ok(template.clone()));
        fake.on("profile show", Reply::ok(profile.clone()));
    }
    for _ in 0..10 {
        fake.on(
            "connection list",
            Reply::ok(r#"[{"id":"conn_gh","provider":"github"}]"#),
        );
        fake.on("pause", Reply::ok("{}"));
        fake.on("start", Reply::ok("{}"));
        fake.on("remove", Reply::ok("{}"));
    }
    for _ in 0..600 {
        fake.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
    }
    let made = |workspace: &str, id: &str, done: bool| {
        Reply::ok(format!(
            r#"{{"id":"{id}","status":"{}","workspaceId":"{workspace}"}}"#,
            if done { "succeeded" } else { "running" }
        ))
    };
    fake.when("new", ":build:create:", made(WS, "op_bnew", false));
    often("operation show", "op_bnew", made(WS, "op_bnew", true));
    for step in ["fetch", "checkout", "skills"] {
        let op = format!("op_b_{step}");
        fake.when("exec", &format!(":build:{step}:"), running(&op));
        often("operation show", &op, ended(&op, 0));
    }
    for k in 1..=2 {
        let (workspace, new) = (format!("wsp_g{k}"), format!("op_g{k}new"));
        fake.when(
            "new",
            &format!(":g{k}:create:"),
            made(&workspace, &new, false),
        );
        often("operation show", &new, made(&workspace, &new, true));
        for (command, step) in [
            ("workspace turn-grant put", "grant"),
            ("workspace turn-grant rm", "ungrant"),
        ] {
            fake.when(command, &format!(":g{k}:{step}:"), Reply::ok("{}"));
        }
        for step in ["fetch", "checkout", "gate:1"] {
            let op = format!("op_g{k}_{}", step.replace(':', ""));
            let code = i32::from(gate_one_fails && k == 1 && step == "gate:1");
            fake.when("exec", &format!(":g{k}:{step}:"), running(&op));
            often("operation show", &op, ended(&op, code));
        }
    }
    often("operation logs", "op_g1_gate1", Reply::ok(log));
    fake
}

async fn relay_on(h: &Harness) {
    h.edit_settings(|settings| {
        settings.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                relay: true,
                login: LOGIN.into(),
                ..VimsSettings::default()
            }),
        );
    })
    .await;
}

fn push_branch(h: &Harness, pr: u64) {
    git(&h.work, &["checkout", "-q", "-b", "fac/12-1"]);
    std::fs::write(h.work.join("feature.txt"), "the feature\n").unwrap();
    git(&h.work, &["add", "feature.txt"]);
    git(&h.work, &["commit", "-q", "-m", "add the feature"]);
    git(&h.work, &["push", "-q", "origin", "fac/12-1"]);
    h.github.pull(pr, "fac/12-1", 12);
}

fn claude_code(fake: Arc<FakeVims>, session: SessionId, said: Vec<String>) -> JoinHandle<()> {
    tokio::spawn(async move {
        until(WAIT, "the relay launches Claude Code", || {
            kept(&fake, session).launches == 1
        })
        .await;
        fake.append(WS, session, START);
        for (index, text) in said.iter().enumerate() {
            let n = index as u32 + 1;
            until(WAIT, &format!("message {n} is sent"), || {
                kept(&fake, session).bodies.contains_key(&n)
            })
            .await;
            fake.append(WS, session, &marked(n));
            fake.append(WS, session, &stopped(text));
        }
    })
}

fn execs_named(fake: &FakeVims, step: &str) -> Vec<foundryd::factory::vims::Call> {
    let name = format!("foundry-relay-{step}");
    fake.calls()
        .into_iter()
        .filter(|call| call.command() == "exec" && call.argv().contains(&name))
        .collect()
}

#[test]
fn an_issue_on_a_relay_session_reaches_pr_open_launched_once_with_its_text_hidden() {
    isolated(
        module_path!(),
        "an_issue_on_a_relay_session_reaches_pr_open_launched_once_with_its_text_hidden",
        || async {
            let fake = relay_vims(false, "");
            let h = Harness::start(Options {
                vims: Some(fake.clone()),
                config: config(&[], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            relay_on(&h).await;
            push_branch(&h, 101);
            let said = format!(
                "I could not push with {WORD}; see https://github.com/acme/widgets/pull/9 for more.\n{DONE}"
            );
            let driver = claude_code(fake.clone(), build_session(), vec![said]);
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            driver.await.unwrap();
            let held = kept(&fake, build_session());
            assert_eq!(held.launches, 1, "one launch");
            assert_eq!(execs_named(&fake, "launch").len(), 1);
            assert!(
                held.bodies.get(&1).is_some_and(
                    |body| body.contains("The GitHub token in this workspace is Vims's, for")
                ),
                "{:?}",
                held.bodies
            );
            assert!(!h.github.is_draft(101), "the pull request is marked ready");
            let comments = h.github.comments_on(12).join("\n");
            assert!(comments.contains("vims relay -->"), "{comments}");
            assert!(!comments.contains(WORD), "{comments}");
            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(!events.contains(WORD), "{events}");
            let calls = fake.calls();
            assert!(
                calls.iter().all(|c| {
                    !c.argv()
                        .iter()
                        .any(|a| a.contains("foundry:body") || a.contains("foundry:turn"))
                }),
                "no turn is launched as a body and a turn: {calls:#?}"
            );
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_failed_gate_is_sent_back_as_a_relay_message_and_passes_on_the_retry() {
    isolated(
        module_path!(),
        "a_failed_gate_is_sent_back_as_a_relay_message_and_passes_on_the_retry",
        || async {
            let log = format!(
                "fixed.txt is missing; token {WORD} was read; see https://github.com/acme/widgets/pull/9 for more\n"
            );
            let fake = relay_vims(true, &log);
            let h = Harness::start(Options {
                vims: Some(fake.clone()),
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            relay_on(&h).await;
            push_branch(&h, 101);
            let driver = claude_code(
                fake.clone(),
                build_session(),
                vec![DONE.to_owned(), DONE.replace("Opened", "Fixed")],
            );
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            driver.await.unwrap();
            let events = h.events(12, 1);
            let count = |name: &str| events.iter().filter(|e| e.event == name).count();
            assert_eq!(count("gate_sent_back"), 1, "one failure sent back");
            let gates: Vec<u64> = events
                .iter()
                .filter(|e| e.event == "gate_checkout")
                .map(|e| e.data["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(gates, vec![1, 2], "the first gate and one retry");
            assert_eq!(count("session_interrupted"), 0);
            let held = kept(&fake, build_session());
            assert_eq!(held.launches, 1, "one launch");
            assert_eq!(execs_named(&fake, "send").len(), 2, "the brief and the fix");
            let body = held.bodies.get(&2).expect("the failure is message 2");
            assert!(body.contains("test -f fixed.txt"), "{body}");
            assert!(!body.contains(WORD), "{body}");
            assert!(
                body.contains("https://github.com/acme/widgets/pull/9"),
                "{body}"
            );
            let text = serde_json::to_string(&events).unwrap();
            assert!(!text.contains(WORD), "{text}");
            assert!(!h.github.comments_on(12).join("\n").contains(WORD));
            assert!(!h.github.is_draft(101));
            h.no_unknown_calls();
        },
    );
}

fn unlinked(fleet: &Fleet, machine: MachineId) -> bool {
    fleet.daemons.iter().all(|daemon| {
        let linked = daemon.peers.linked();
        if daemon.id == machine {
            linked.is_empty()
        } else {
            !linked.contains(&machine)
        }
    })
}

fn lease(h: &Harness) -> Option<(String, u64)> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%B", "refs/factory/lease"])
        .env("GIT_DIR", &h.origin)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name))
            .map(|v| v.trim().to_owned())
    };
    Some((field("holder:")?, field("generation:")?.parse().ok()?))
}

#[test]
fn the_coordinator_killed_mid_build_on_a_relay_session_is_carried_on_by_the_next_holder_without_a_second_launch()
 {
    isolated(
        module_path!(),
        "the_coordinator_killed_mid_build_on_a_relay_session_is_carried_on_by_the_next_holder_without_a_second_launch",
        || async {
            let fake = relay_vims(false, "");
            let h = Harness::start(Options {
                vims: Some(fake.clone()),
                config: config(&[], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            relay_on(&h).await;
            push_branch(&h, 101);
            let session = build_session();
            let first = h.fleet.daemons[0].id;
            h.ready(12, "Make the widgets faster");
            until(WAIT, "the relay launches Claude Code", || {
                kept(&fake, session).launches == 1
            })
            .await;
            fake.append(WS, session, START);
            until(WAIT, "message 1 is sent", || {
                kept(&fake, session).bodies.contains_key(&1)
            })
            .await;
            let old = lease(&h).expect("a lease is held").1;
            let owner = kept(&fake, session).owner.expect("the build is fenced");
            assert_eq!(
                (owner.generation, owner.machine),
                (old, first),
                "the coordinator's relay owns the session"
            );

            eprintln!("fleet: killing machine 0");
            h.fleet.cut(0);
            for server in &h.machines[0].servers {
                server.abort();
            }
            until(WAIT, "machine 0's servers end and its links close", || {
                h.machines[0].servers.iter().all(JoinHandle::is_finished)
                    && unlinked(&h.fleet, first)
            })
            .await;
            fake.append(WS, session, &marked(1));
            fake.append(WS, session, &stopped(DONE));
            until(
                WAIT,
                "another machine holds the lease at the next generation",
                || {
                    lease(&h).is_some_and(|(holder, generation)| {
                        holder != first.to_string() && generation == old + 1
                    })
                },
            )
            .await;
            let (holder, next) = lease(&h).unwrap();
            let heir = h
                .fleet
                .daemons
                .iter()
                .position(|d| d.id.to_string() == holder)
                .unwrap();
            until(WAIT, "the next holder's relay owns the session", || {
                kept(&fake, session).owner
                    == Some(Owner {
                        generation: next,
                        machine: h.fleet.daemons[heir].id,
                    })
            })
            .await;

            h.reaches(12, "factory:pr-open").await;

            let held = kept(&fake, session);
            assert_eq!(held.launches, 1, "the next holder does not launch again");
            assert_eq!(execs_named(&fake, "launch").len(), 1);
            assert_eq!(
                execs_named(&fake, "send").len(),
                1,
                "the brief is sent once across the takeover"
            );
            assert_eq!(
                held.sent,
                [1].into(),
                "the next holder sends no second brief"
            );
            assert_eq!(held.bodies.keys().copied().collect::<Vec<_>>(), [1]);
            let fences = execs_named(&fake, "fence");
            let keys: std::collections::BTreeSet<_> =
                fences.iter().map(|c| c.key().map(str::to_owned)).collect();
            assert_eq!(keys.len(), fences.len(), "each fence has its own key");
            assert!(fences.len() >= 2, "{fences:?}");
            let run = run_12();
            let events = lock(&h.fleet.daemons[heir].store).run_events(&run).unwrap();
            let generations: Vec<u64> = events.iter().map(|e| e.generation).collect();
            assert!(generations.is_sorted(), "{generations:?}");
            assert!(generations.contains(&old) && generations.contains(&next));
            let count = |name: &str| events.iter().filter(|e| e.event == name).count();
            assert_eq!(count("session_launched"), 1);
            assert_eq!(count("claimed"), 1);
            assert!(
                events
                    .iter()
                    .filter(|e| e.generation == next)
                    .any(|e| e.event == "gate_checkout"),
                "the next holder gated the run"
            );
            h.no_unknown_calls();
        },
    );
}

fn plan(session: SessionId, generation: u64) -> Plan {
    Plan {
        session,
        workspace: WorkspaceId(uuid::Uuid::from_u128(77)),
        vims: WS.into(),
        project: ProjectId(uuid::Uuid::from_u128(5)),
        task: SessionTask::Factory { run: run_12() },
        generation,
        vcpu: 4,
        power: Power::Running,
        launch: Some(Launch {
            checkout: "/workspace/widgets".into(),
            model: "claude-opus-5-5".into(),
            resume: None,
            kind: Kind::Factory {
                effort: "high".into(),
                extra: Vec::new(),
            },
            hooks: "{}".into(),
        }),
        prompt: None,
    }
}

fn relay_of(
    fleet: &Fleet,
    i: usize,
    fake: &Arc<FakeVims>,
    clock: &Arc<FakeClock>,
    dir: &Path,
) -> Arc<Relay> {
    let daemon = &fleet.daemons[i];
    let client: Arc<dyn Vims> = fake.clone();
    Arc::new(Relay::new(
        daemon.id,
        daemon.store.clone(),
        dir.join(daemon.id.to_string()),
        clock.clone(),
        Box::new(move || Some(client.clone())),
        None,
        Arc::new(|text: &str| text.to_owned()),
    ))
}

fn ticks(relay: &Arc<Relay>, clock: &FakeClock, n: usize) {
    for _ in 0..n {
        clock.advance(READ_EVERY);
        relay.tick();
    }
}

fn fence_key(session: SessionId, owner: Owner) -> String {
    let step = SessionStep::Fence {
        generation: owner.generation,
        machine: owner.machine,
    };
    session_key(session, &step, 1)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_lease_holders_on_one_generation_in_a_split_fleet_leave_one_owner_and_one_launch() {
    let fleet = Fleet::start_coordinated(2);
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(FakeVims::new());
    fake.workspace(WS);
    let clock = Arc::new(FakeClock::new());
    let (first, second) = (
        relay_of(&fleet, 0, &fake, &clock, dir.path()),
        relay_of(&fleet, 1, &fake, &clock, dir.path()),
    );
    let session = build_session();
    let [a, b] = [0, 1].map(|i| Owner {
        generation: 7,
        machine: fleet.daemons[i].id,
    });
    until(WAIT, "the two machines link", || {
        fleet.daemons[0].peers.linked().contains(&b.machine)
            && fleet.daemons[1].peers.linked().contains(&a.machine)
    })
    .await;
    fleet.cut(0);
    until(WAIT, "the fleet is split", || unlinked(&fleet, a.machine)).await;

    first.own(plan(session, 7));
    ticks(&first, &clock, 2);
    assert_eq!(first.standing(session), Some(Standing::Owned));
    second.own(plan(session, 7));
    ticks(&second, &clock, 2);

    assert_eq!(second.standing(session), Some(Standing::Elsewhere));
    assert!(!second.owns(session), "the second shows it owned elsewhere");
    assert_eq!(
        second.record_of(session).unwrap(),
        None,
        "the second writes no record, and the first's cannot reach it"
    );
    let record = first
        .record_of(session)
        .unwrap()
        .expect("the first's record");
    assert_eq!((record.generation, record.owner), (7, a.machine));
    let keys: Vec<_> = execs_named(&fake, "fence")
        .iter()
        .map(|call| call.key().map(str::to_owned))
        .collect();
    assert_eq!(
        keys,
        [a, b].map(|owner| Some(fence_key(session, owner))),
        "each fences once, under its own key"
    );

    for (owner, code) in [(a, 0), (b, EXIT_NOT_OWNER)] {
        let again = fake
            .exec(
                WS,
                &fence_exec(&Caller::new(session, owner)),
                &fence_key(session, owner),
            )
            .unwrap();
        let shown = fake.operation(&again.id).unwrap();
        assert_eq!(shown.exit_code, Some(code), "{owner:?} keeps its outcome");
    }

    ticks(&first, &clock, 2);
    ticks(&second, &clock, 2);
    assert_eq!(first.standing(session), Some(Standing::Owned));
    assert_eq!(second.standing(session), Some(Standing::Elsewhere));
    assert_eq!(second.record_of(session).unwrap(), None);
    let held = kept(&fake, session);
    assert_eq!(held.owner, Some(a));
    assert_eq!(held.launches, 1, "one launch");
}
