use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use foundry_proto::factory::{
    HostKind, HostOptions, HostSettings, ManualWorkspace, ProjectHost, VimsOptions, VimsSettings,
};
use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::messages::HOST_SESSIONS_SINCE;
use foundry_proto::settings::{Machine, Project, SharedSettings};
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::clock::{Clock, FakeClock};
use crate::factory::vims::admission::{Asker, Carry, RoomAsk};
use crate::factory::vims::fake::real;
use crate::factory::vims::relay::keys::{self, WorkspaceStep};
use crate::factory::vims::relay::schedule::READ_EVERY;
use crate::factory::vims::relay::{Client, Relay};
use crate::factory::vims::{Call, FakeVims, Reply, Vims};
use crate::placement::Queue;
use crate::store::Store;
use crate::sync::call::{Answer, CallError};

const MADE: &str = "wsp_made";
const REPO: &str = "https://github.com/original-solutions/foundry";
const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;
const FULL: &str = "Vims is full: 8 of 8 vCPU in use";
const PROMPT: &str = "fix the flaky test";

fn hide() -> crate::factory::ledger::Hide {
    Arc::new(|text: &str| text.replace("gw-key-old-0123", "***"))
}

fn me() -> MachineId {
    MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0001))
}

fn peer() -> MachineId {
    MachineId(Uuid::from_u128(0x3ac0_0000_0000_4000_8000_0000_0000_0002))
}

fn project() -> ProjectId {
    ProjectId(Uuid::from_u128(5))
}

fn machine(id: MachineId, name: &str) -> Machine {
    Machine {
        id,
        name: name.into(),
        address: "a".into(),
        key: Hex::default(),
    }
}

fn settings(owners: &[&str], template: &str) -> SharedSettings {
    let mut settings = SharedSettings {
        seq: 1,
        machines: vec![machine(me(), "here")],
        projects: vec![Project {
            id: project(),
            name: "foundry".into(),
            repo: REPO.into(),
        }],
        ..SharedSettings::default()
    };
    settings.host.insert(
        HostKind::Vims,
        HostSettings::Vims(VimsSettings {
            owners: owners.iter().map(|owner| (*owner).to_owned()).collect(),
            ..VimsSettings::default()
        }),
    );
    settings.project_host.insert(
        project(),
        ProjectHost {
            on: false,
            paused: false,
            login: String::new(),
            options: HostOptions::Vims(VimsOptions {
                template: template.into(),
                gate_template: String::new(),
            }),
        },
    );
    settings
}

fn ready() -> SharedSettings {
    settings(&["original-solutions"], "portal")
}

fn typed(name: &str, base: &str) -> Start {
    Start {
        project: project(),
        base: base.into(),
        name: name.into(),
        model: "claude-opus-5-5".into(),
        prompt: Some(PROMPT.into()),
    }
}

fn start() -> Start {
    typed("fix the flaky test", "")
}

fn op(id: &str, code: i32) -> String {
    json!({"id": id, "status": "succeeded", "exitCode": code}).to_string()
}

struct Room {
    granted: Mutex<bool>,
    asked: Mutex<Vec<RoomAsk>>,
}

impl Carry for Room {
    fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
        self.asked
            .lock()
            .unwrap()
            .push(serde_json::from_slice(body).unwrap());
        let reply = if *self.granted.lock().unwrap() {
            json!({"granted": true})
        } else {
            json!({"granted": false, "reason": FULL})
        };
        Ok(Answer {
            status: 200,
            body: Bytes::from(reply.to_string()),
        })
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    vims: Arc<FakeVims>,
    store: Arc<Mutex<Store>>,
    clock: Arc<FakeClock>,
    room: Arc<Room>,
    relay: Arc<Relay>,
    queue: Arc<Queue>,
}

impl Rig {
    fn new() -> Self {
        let vims = Arc::new(FakeVims::new());
        let client: Arc<dyn Vims> = vims.clone();
        Self::with(vims, Box::new(move || Some(client.clone())), ready())
    }

    fn with(vims: Arc<FakeVims>, client: Client, held: SharedSettings) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(Store::open(dir.path().join("a.db")).unwrap()));
        assert!(store.lock().unwrap().apply_settings(held).unwrap());
        let clock = Arc::new(FakeClock::new());
        let room = Arc::new(Room {
            granted: Mutex::new(true),
            asked: Mutex::default(),
        });
        let relay = Arc::new(Relay::new(
            me(),
            store.clone(),
            dir.path().join("relay"),
            clock.clone(),
            client,
            Some(Asker::new(room.clone())),
            hide(),
        ));
        Self {
            _dir: dir,
            vims,
            store,
            clock,
            room,
            relay,
            queue: Arc::new(Queue::new(me())),
        }
    }

    fn script(&self, config: &str, provision: i32) {
        self.vims.on(
            "templates show",
            Reply::ok(real::template(
                "portal",
                Some("golden:abc"),
                &[("original-solutions/foundry", "/workspace/foundry")],
                Some(4),
            )),
        );
        self.vims.workspace(MADE);
        self.vims.on(
            "new",
            Reply::ok(
                json!({"id": "op_new", "status": "succeeded", "workspaceId": MADE}).to_string(),
            ),
        );
        for (step, id, code, logs) in [
            ("fetch", "op_fetch", 0, "fetched"),
            ("branch", "op_branch", 0, "switched"),
            ("config", "op_config", 0, config),
            ("provision", "op_provision", provision, "setup output"),
        ] {
            self.vims.when(
                "exec",
                &format!("foundry-manual-{step}"),
                Reply::ok(op(id, code)),
            );
            self.vims.when("operation logs", id, Reply::ok(logs));
        }
    }

    fn grant(&self, granted: bool) {
        *self.room.granted.lock().unwrap() = granted;
    }

    fn begin(&self, start: Start) -> Result<(Begun, Manual), Refused> {
        self.relay.start_manual(&self.queue, start)
    }

    fn finish(&self, manual: &mut Manual) {
        for _ in 0..80 {
            if manual.step() {
                return;
            }
            self.clock.advance(READ_EVERY);
        }
        panic!("the start never ended: {:?}", self.vims.calls());
    }

    fn records(&self) -> Vec<ManualWorkspace> {
        self.store.lock().unwrap().manual_workspaces().unwrap()
    }

    fn calls(&self, command: &str) -> Vec<Call> {
        self.vims
            .calls()
            .into_iter()
            .filter(|call| call.command() == command)
            .collect()
    }

    fn execs(&self, step: &str) -> Vec<Call> {
        let name = format!("foundry-{step}");
        self.calls("exec")
            .into_iter()
            .filter(|call| call.argv().contains(&name))
            .collect()
    }

    fn ready_and_started(&self) -> (WorkspaceId, Manual) {
        self.script("", 0);
        let (begun, manual) = self.begin(start()).unwrap();
        let Begun::Going { workspace } = begun else {
            panic!("{begun:?}");
        };
        (workspace, manual)
    }
}

mod refusals {
    use super::*;

    fn protocols(pairs: &[(MachineId, u16)]) -> BTreeMap<MachineId, u16> {
        pairs.iter().copied().collect()
    }

    fn check(held: &SharedSettings, holds: bool, start: &Start) -> Result<(), Refused> {
        refused(held, me(), &protocols(&[]), holds, start).map(|_| ())
    }

    #[test]
    fn an_unknown_project_is_refused() {
        let other = Start {
            project: ProjectId(Uuid::from_u128(99)),
            ..start()
        };
        let why = check(&ready(), true, &other).unwrap_err();
        assert!(why.why.contains("project"), "{why:?}");
        assert_eq!(why.field, Some("project"));
    }

    #[test]
    fn a_machine_below_the_floor_or_with_no_known_protocol_refuses_the_whole_fleet() {
        let mut held = ready();
        held.machines.push(machine(peer(), "old-mini"));
        let none = refused(&held, me(), &protocols(&[]), true, &start()).unwrap_err();
        assert!(none.why.contains("old-mini"), "{none:?}");
        assert!(none.why.contains("HOST_SESSIONS_SINCE"), "{none:?}");

        let below = protocols(&[(peer(), HOST_SESSIONS_SINCE - 1)]);
        let old = refused(&held, me(), &below, true, &start()).unwrap_err();
        assert!(old.why.contains("old-mini"), "{old:?}");
        assert!(
            old.why.contains(&(HOST_SESSIONS_SINCE - 1).to_string()),
            "{old:?}"
        );
        assert!(old.why.contains("HOST_SESSIONS_SINCE"), "{old:?}");

        let level = protocols(&[(peer(), HOST_SESSIONS_SINCE)]);
        assert!(refused(&held, me(), &level, true, &start()).is_ok());
    }

    #[test]
    fn an_owner_outside_host_vims_owners_is_refused() {
        let held = settings(&["someone-else"], "portal");
        let why = check(&held, true, &start()).unwrap_err();
        assert!(why.why.contains("host:vims.owners"), "{why:?}");
        assert_eq!(why.field, Some("project"));
        assert!(check(&settings(&["Original-Solutions"], "portal"), true, &start()).is_ok());
    }

    #[test]
    fn a_project_with_no_template_is_refused() {
        let held = settings(&["original-solutions"], "  ");
        let why = check(&held, true, &start()).unwrap_err();
        assert!(why.why.contains("template"), "{why:?}");
        assert_eq!(why.field, Some("project"));
        let mut bare = ready();
        bare.project_host.clear();
        assert!(check(&bare, true, &start()).is_err());
    }

    #[test]
    fn a_machine_with_no_vims_token_is_refused() {
        let why = check(&ready(), false, &start()).unwrap_err();
        assert!(why.why.contains("Vims token"), "{why:?}");
    }

    #[test]
    fn a_name_or_a_base_git_would_read_as_a_flag_is_refused() {
        assert!(
            check(&ready(), true, &typed("fix", "-x"))
                .unwrap_err()
                .field
                == Some("base")
        );
        assert!(check(&ready(), true, &typed("fix", "a..b")).is_err());
        assert!(check(&ready(), true, &typed("fix", "release/1.2")).is_ok());
        assert!(check(&ready(), true, &typed("fix it", "main")).is_ok());
    }

    #[test]
    fn start_reads_the_protocols_the_links_noted_and_the_token_of_the_relay() {
        let mut held = ready();
        held.machines.push(machine(peer(), "old-mini"));
        let vims = Arc::new(FakeVims::new());
        let client: Arc<dyn Vims> = vims.clone();
        let rig = Rig::with(vims, Box::new(move || Some(client.clone())), held.clone());
        let why = rig.begin(start()).err().unwrap();
        assert!(why.why.contains("old-mini"), "{why:?}");
        assert!(rig.records().is_empty());
        assert!(rig.vims.calls().is_empty());

        let vims = Arc::new(FakeVims::new());
        let rig = Rig::with(vims, Box::new(|| None), ready());
        let why = rig.begin(start()).err().unwrap();
        assert!(why.why.contains("Vims token"), "{why:?}");
        assert!(rig.records().is_empty());
    }

    #[test]
    fn a_retired_template_or_one_without_a_source_is_refused_before_anything_is_written() {
        for (answer, word) in [
            (
                real::retired(&real::template(
                    "portal",
                    Some("golden:abc"),
                    &[("original-solutions/foundry", "/w")],
                    Some(4),
                )),
                "retired",
            ),
            (
                real::template(
                    "portal",
                    None,
                    &[("original-solutions/foundry", "/w")],
                    Some(4),
                ),
                "source key",
            ),
            (
                real::template(
                    "portal",
                    Some("golden:abc"),
                    &[("other/repo", "/w")],
                    Some(4),
                ),
                "no source for",
            ),
        ] {
            let rig = Rig::new();
            rig.vims.on("templates show", Reply::ok(answer));
            let why = rig.begin(start()).err().unwrap();
            assert!(why.why.contains(word), "{why:?}");
            assert!(rig.records().is_empty());
            assert!(rig.calls("new").is_empty());
        }
    }
}

mod starts {
    use super::*;

    #[test]
    fn a_create_that_waits_for_room_is_recorded_first_and_starts_when_room_comes() {
        let rig = Rig::new();
        rig.script("factory:\n  provision:\n    - make setup\n", 0);
        rig.grant(false);

        let (begun, mut manual) = rig.begin(start()).unwrap();
        let Begun::Waiting { request, reasons } = begun else {
            panic!("{begun:?}");
        };
        assert_eq!(reasons, [format!("Vims: {FULL}")]);
        let records = rig.records();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.owner, me());
        assert_eq!(record.vims_id, None);
        assert_eq!(record.name, "fix the flaky test");
        assert_eq!(record.branch, "fix-the-flaky-test");
        assert_eq!(record.project, project());
        assert_eq!(record.source, "golden:abc");
        assert_eq!(record.vcpu, Some(4));
        assert!(!record.setup_failed && !record.removed);
        assert!(rig.calls("new").is_empty());
        assert!(rig.calls("exec").is_empty());
        let listed = rig.queue.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, request);
        assert_eq!(listed[0].reasons, [format!("Vims: {FULL}")]);

        assert!(!manual.step());
        assert!(rig.calls("new").is_empty());
        assert!(rig.room.asked.lock().unwrap().len() >= 2);

        rig.grant(true);
        rig.finish(&mut manual);

        let workspace = record.workspace;
        let key = |step: WorkspaceStep| keys::workspace_key(workspace, &step, 1);
        assert_eq!(
            rig.calls("new")[0].key(),
            Some(key(WorkspaceStep::Create).as_str())
        );
        for (step, name) in [
            (WorkspaceStep::Fetch, "fetch"),
            (WorkspaceStep::Branch, "branch"),
            (WorkspaceStep::Provision, "provision"),
        ] {
            let sent = rig.execs(&format!("manual-{name}"));
            assert_eq!(sent.len(), 1, "{name}");
            assert_eq!(sent[0].key(), Some(key(step).as_str()));
        }
        let calls = rig.vims.calls();
        let at = |needle: &str| {
            calls
                .iter()
                .position(|call| call.argv().iter().any(|arg| arg.contains(needle)))
                .unwrap()
        };
        assert!(at("golden:abc") < at("foundry-manual-fetch"));
        assert!(at("foundry-manual-fetch") < at("foundry-manual-branch"));
        assert!(at("foundry-manual-branch") < at("foundry-manual-config"));
        assert!(at("foundry-manual-config") < at("foundry-manual-provision"));
        let record = rig.records().remove(0);
        assert_eq!(record.vims_id.as_deref(), Some(MADE));
        assert!(!record.setup_failed);
        assert!(rig.queue.list().is_empty());
        assert!(rig.relay.owns(keys::session_of(workspace)));
    }

    #[test]
    fn a_request_cancelled_while_it_waits_marks_the_record_removed_and_makes_nothing() {
        let rig = Rig::new();
        rig.script("", 0);
        rig.grant(false);
        let (begun, mut manual) = rig.begin(start()).unwrap();
        let Begun::Waiting { request, .. } = begun else {
            panic!("{begun:?}");
        };
        rig.queue.cancel(request).unwrap();
        rig.grant(true);
        rig.finish(&mut manual);
        assert!(rig.records()[0].removed);
        assert!(rig.calls("new").is_empty());
        assert!(!rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
    }

    #[test]
    fn a_create_vims_refuses_waits_thirty_seconds_and_asks_again_with_vimss_reason() {
        let rig = Rig::new();
        rig.vims.on(
            "new",
            Reply::refused("CREDIT_EXHAUSTED", "out of credit gw-key-old-0123"),
        );
        rig.script("", 0);
        let (begun, mut manual) = rig.begin(start()).unwrap();
        assert!(matches!(begun, Begun::Going { .. }));
        assert!(!manual.step());
        assert_eq!(rig.calls("new").len(), 1);
        let listed = rig.queue.list();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].reasons[0].starts_with("Vims: "), "{listed:?}");
        assert!(listed[0].reasons[0].contains("out of credit"), "{listed:?}");
        assert!(
            !listed[0].reasons[0].contains("gw-key-old-0123"),
            "{listed:?}"
        );
        assert_eq!(listed[0].error, None);

        assert!(!manual.step());
        assert_eq!(rig.calls("new").len(), 1, "nothing is sent inside the wait");
        rig.clock.advance(std::time::Duration::from_secs(30));
        rig.finish(&mut manual);
        let new = rig.calls("new");
        assert_eq!(new.len(), 2);
        let workspace = rig.records()[0].workspace;
        assert_eq!(
            new[1].key(),
            Some(keys::workspace_key(workspace, &WorkspaceStep::Create, 2).as_str())
        );
        assert!(rig.queue.list().is_empty());
        assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
    }

    #[test]
    fn a_failed_provision_marks_the_record_and_the_workspace_is_still_launched() {
        let rig = Rig::new();
        rig.script(
            "factory:\n  provision:\n    - make setup\n    - make more\n",
            1,
        );
        let (_, mut manual) = rig.begin(start()).unwrap();
        rig.finish(&mut manual);

        let record = rig.records().remove(0);
        assert!(record.setup_failed, "{record:?}");
        assert_eq!(record.vims_id.as_deref(), Some(MADE));
        assert!(!record.removed);
        assert!(rig.relay.owns(keys::session_of(record.workspace)));
        let provision = rig.execs("manual-provision");
        assert_eq!(provision.len(), 1);
        let argv = provision[0].argv();
        assert!(argv.contains(&"make setup".to_owned()), "{argv:?}");
        assert!(argv.contains(&"make more".to_owned()), "{argv:?}");
    }

    #[test]
    fn a_workspace_with_no_provision_commands_runs_none() {
        let rig = Rig::new();
        rig.script("factory:\n  gate: []\n", 0);
        let (_, mut manual) = rig.begin(start()).unwrap();
        rig.finish(&mut manual);
        assert!(rig.execs("manual-provision").is_empty());
        assert!(!rig.records()[0].setup_failed);
    }

    #[test]
    fn a_config_that_does_not_parse_marks_the_record_and_the_workspace_is_launched() {
        let rig = Rig::new();
        rig.script("factory: [unclosed", 0);
        let (_, mut manual) = rig.begin(start()).unwrap();
        rig.finish(&mut manual);
        assert!(rig.records()[0].setup_failed);
        assert!(rig.execs("manual-provision").is_empty());
        assert!(rig.relay.owns(keys::session_of(rig.records()[0].workspace)));
    }

    #[test]
    fn the_first_prompt_reaches_the_workspace_on_standard_input_and_in_no_argument() {
        let rig = Rig::new();
        let (workspace, mut manual) = rig.ready_and_started();
        rig.finish(&mut manual);
        let session = keys::session_of(workspace);

        for _ in 0..4 {
            rig.clock.advance(READ_EVERY);
            rig.relay.tick();
        }
        assert!(
            rig.execs("relay-prompt").is_empty(),
            "not before SessionStart"
        );
        rig.vims.append(MADE, session, START);
        for _ in 0..4 {
            rig.clock.advance(READ_EVERY);
            rig.relay.tick();
        }

        let prompts = rig.execs("relay-prompt");
        assert_eq!(prompts.len(), 1, "{:?}", rig.vims.calls());
        assert_eq!(prompts[0].stdin(), PROMPT.as_bytes());
        for call in rig.vims.calls() {
            assert!(
                !call.argv().iter().any(|arg| arg.contains(PROMPT)),
                "{call:?}"
            );
        }
        let launches = rig.execs("relay-launch");
        assert_eq!(launches.len(), 1);
        assert!(
            launches[0]
                .argv()
                .contains(&"/workspace/foundry".to_owned())
        );
        assert!(launches[0].argv().contains(&"claude-opus-5-5".to_owned()));
    }

    #[test]
    fn a_lost_answer_to_the_create_is_looked_up_by_its_key_and_makes_one_workspace() {
        let rig = Rig::new();
        rig.script("", 0);
        rig.vims.lose("golden:abc");
        let (_, mut manual) = rig.begin(start()).unwrap();
        rig.finish(&mut manual);
        assert_eq!(rig.calls("new").len(), 1);
        assert_eq!(rig.records()[0].vims_id.as_deref(), Some(MADE));
    }
}
