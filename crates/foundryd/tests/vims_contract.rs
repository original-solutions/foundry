use std::ffi::OsString;
use std::io::{self, Read as _};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use foundry_holder::pty::Pty;
use foundry_proto::factory::RunId;
use foundry_proto::ids::MachineId;
use foundryd::clock::SystemClock;
use foundryd::factory::github_repo;
use foundryd::factory::vims::relay::hook::{JournalLine, settings};
use foundryd::factory::vims::relay::keys::{
    SessionStep, WorkspaceStep, new_workspace, session_key, session_of, workspace_key,
};
use foundryd::factory::vims::relay::scripts::{
    Access, Caller, Kind, Launch, Owner, Reading, attach_exec, capture_exec, fence_exec,
    launch_exec, prompt_exec, read_exec,
};
use foundryd::factory::vims::{
    Egress, Exec, LIMIT, OpState, Operation, Role, Step, TOKEN_REF, TOKEN_VAR, Template, Vims,
    VimsCli, VimsError, key,
};

/// How long a create or a command may take to finish.
const WAIT: Duration = Duration::from_secs(600);
/// How often an operation is read while it runs.
const POLL: Duration = Duration::from_secs(3);
const TRANSPORT_FAILED: &str = "TRANSPORT_FAILED";
const ASKS: usize = 5;

const REPO: &str = "original-solutions/foundry";
const MODEL: &str = "haiku";
const PROMPT: &str = "Answer with the one word ready, and use no tools.";
const DETACHED: Duration = Duration::from_secs(60);
const STDIN_BYTES: usize = 25_000_000;
const PROBE: &str = r#"cd "$1" || exit 1
here=$(pwd -P) || exit 1
top=$(git rev-parse --show-toplevel) || exit 1
version=$(claude --version) || exit 1
printf 'probe-here %s\nprobe-top %s\nprobe-claude %s\n' "$here" "$top" "$version"
"#;

/// Removes the workspace a create made when the test ends, however it ends: the one it names
/// when it is known, else the one the create's operation names by then.
struct Removal<'a> {
    vims: &'a VimsCli,
    /// The create's operation and key.
    create: String,
    create_key: String,
    workspace: Option<String>,
    key: String,
}

impl Drop for Removal<'_> {
    fn drop(&mut self) {
        let workspace = self.workspace.clone().or_else(|| {
            self.vims
                .operation(&self.create)
                .ok()
                .and_then(|operation| operation.workspace)
        });
        let Some(workspace) = workspace else {
            eprintln!(
                "vims_contract: no workspace found for the create {} (key {}); look for it with \
                 `vims ls` and remove it by hand",
                self.create, self.create_key
            );
            return;
        };
        match self.vims.remove(&workspace, &self.key) {
            Ok(change) => eprintln!("vims_contract: removed {workspace}: {change:?}"),
            Err(error) => {
                eprintln!("vims_contract: could not remove {workspace}; remove it by hand: {error}")
            }
        }
    }
}

#[test]
fn a_read_the_control_plane_dropped_is_asked_again_and_any_other_failure_is_not() {
    let dropped = || VimsError::Unknown {
        command: "vims operation show op_1 --json".into(),
        reason: "UND_ERR_CONNECT_TIMEOUT".into(),
        code: Some(TRANSPORT_FAILED.into()),
        status: Some(7),
    };
    let mut asked = 0;
    let read = again(Duration::ZERO, || {
        asked += 1;
        if asked < 3 { Err(dropped()) } else { Ok(asked) }
    });
    assert_eq!(read.unwrap(), 3);

    let mut asked = 0;
    let read = again(Duration::ZERO, || {
        asked += 1;
        if asked < 2 {
            Err(VimsError::Timeout {
                command: "vims operation show op_1 --json".into(),
                seconds: 30,
            })
        } else {
            Ok(asked)
        }
    });
    assert_eq!(
        read.unwrap(),
        2,
        "a read with no answer in time is asked again"
    );

    let mut asked = 0;
    let read: Result<(), _> = again(Duration::ZERO, || {
        asked += 1;
        Err(VimsError::NotRun {
            command: "vims".into(),
            reason: "not found".into(),
        })
    });
    assert!(read.is_err());
    assert_eq!(
        asked, 1,
        "a failure that is not a dropped call is not asked again"
    );

    let mut asked = 0;
    let read: Result<(), _> = again(Duration::ZERO, || {
        asked += 1;
        Err(dropped())
    });
    assert!(read.is_err());
    assert_eq!(
        asked, ASKS,
        "a control plane that stays away fails the read"
    );
}

fn again<T>(
    pause: Duration,
    mut read: impl FnMut() -> Result<T, VimsError>,
) -> Result<T, VimsError> {
    let mut asked = 1;
    loop {
        match read() {
            Err(error) if unanswered(&error) && asked < ASKS => {
                eprintln!("vims_contract: asking again: {error}");
                asked += 1;
                thread::sleep(pause);
            }
            answer => return answer,
        }
    }
}

fn unanswered(error: &VimsError) -> bool {
    matches!(error, VimsError::Timeout { .. }) || error.code() == Some(TRANSPORT_FAILED)
}

/// The operation `id` once it has ended.
fn ended(vims: &VimsCli, id: &str) -> Operation {
    let begun = Instant::now();
    loop {
        let operation = again(POLL, || vims.operation(id)).expect("operation show");
        if operation.state != OpState::Running {
            return operation;
        }
        assert!(begun.elapsed() < WAIT, "{id} still running after {WAIT:?}");
        thread::sleep(POLL);
    }
}

fn signed_in() -> Option<(VimsCli, String, String)> {
    if std::env::var("FOUNDRY_VIMS_CONTRACT").as_deref() != Ok("1") {
        eprintln!("vims_contract: skipped, FOUNDRY_VIMS_CONTRACT is not 1");
        return None;
    }
    let template = std::env::var("FOUNDRY_VIMS_TEMPLATE").expect("FOUNDRY_VIMS_TEMPLATE");
    let token = std::env::var("FOUNDRY_VIMS_TOKEN").expect("FOUNDRY_VIMS_TOKEN");
    let vims = VimsCli::new(token.clone(), Arc::new(SystemClock));
    Some((vims, template, token))
}

fn made<'a>(
    vims: &'a VimsCli,
    template: &Template,
    create: &str,
    remove: &str,
) -> (Removal<'a>, String) {
    let source_key = template
        .source_key
        .clone()
        .expect("the template's source key");
    eprintln!("vims_contract: making a workspace from {source_key}");

    let made = vims
        .new_workspace(&source_key, Egress::Open, create)
        .expect("new");
    eprintln!(
        "vims_contract: create {} (key {create}) for {:?}",
        made.id, made.workspace
    );
    let mut removal = Removal {
        vims,
        create: made.id.clone(),
        create_key: create.to_owned(),
        workspace: made.workspace.clone(),
        key: remove.to_owned(),
    };

    let made = ended(vims, &made.id);
    if removal.workspace.is_none() {
        removal.workspace = made.workspace.clone();
    }
    assert_eq!(made.state, OpState::Finished, "{made:?}");
    let workspace = removal
        .workspace
        .clone()
        .unwrap_or_else(|| panic!("the create names no workspace: {made:?}"));
    let shown = again(POLL, || vims.show(&workspace)).expect("show");
    eprintln!("vims_contract: {workspace} is {:?}", shown.state);
    (removal, workspace)
}

#[test]
#[ignore = "spends Vims credit: run with FOUNDRY_VIMS_CONTRACT=1, FOUNDRY_VIMS_TEMPLATE, FOUNDRY_VIMS_TOKEN, vims on PATH and --ignored a_workspace_runs"]
fn a_workspace_runs_a_command_read_by_operation_and_is_removed() {
    let Some((vims, template, _)) = signed_in() else {
        return;
    };

    // A run of its own each time, so no key is one an earlier run of this test sent.
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let run = RunId::new(
        REPO,
        356,
        u32::try_from(now.as_secs() % u64::from(u32::MAX)).unwrap(),
    )
    .unwrap();
    let key_of = |step: Step| key(&run, Role::Build, &step, 1);

    let template = again(POLL, || vims.template(&template)).expect("templates show");
    let (_removal, workspace) = made(
        &vims,
        &template,
        &key_of(Step::Create),
        &key_of(Step::Remove),
    );

    let exec = Exec {
        cwd: None,
        timeout_seconds: Some(60),
        no_wait: true,
        argv: vec!["true".into()],
        stdin: Vec::new(),
    };
    let ran = vims
        .exec(&workspace, &exec, &key_of(Step::Provision(1)))
        .expect("exec");
    let ran = ended(&vims, &ran.id);
    assert_eq!(ran.state, OpState::Finished, "{ran:?}");
    assert_eq!(ran.exit_code, Some(0), "{ran:?}");
}

#[test]
#[ignore = "spends Vims credit: run with FOUNDRY_VIMS_CONTRACT=1, FOUNDRY_VIMS_TEMPLATE, FOUNDRY_VIMS_TOKEN, vims on PATH and --ignored twenty_five_megabytes"]
fn twenty_five_megabytes_on_exec_stdin_arrive_whole_within_the_cli_limit() {
    let Some((vims, template, _)) = signed_in() else {
        return;
    };

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let run = RunId::new(
        REPO,
        764,
        u32::try_from(now.as_secs() % u64::from(u32::MAX)).unwrap(),
    )
    .unwrap();
    let key_of = |step: Step| key(&run, Role::Build, &step, 1);

    let template = again(POLL, || vims.template(&template)).expect("templates show");
    let (_removal, workspace) = made(
        &vims,
        &template,
        &key_of(Step::Create),
        &key_of(Step::Remove),
    );

    let mut stdin = Vec::with_capacity(STDIN_BYTES);
    std::fs::File::open("/dev/urandom")
        .expect("/dev/urandom")
        .take(STDIN_BYTES as u64)
        .read_to_end(&mut stdin)
        .expect("random bytes");
    assert_eq!(stdin.len(), STDIN_BYTES);
    let exec = Exec {
        cwd: None,
        timeout_seconds: Some(LIMIT.as_secs()),
        no_wait: true,
        argv: vec![
            "bash".into(),
            "-c".into(),
            r#"head -c "$1" | wc -c"#.into(),
            "foundry-stdin".into(),
            STDIN_BYTES.to_string(),
        ],
        stdin,
    };
    let began = Instant::now();
    let sent = vims
        .exec(&workspace, &exec, &key_of(Step::Skills))
        .expect("an exec with 25 MB on stdin is answered within the limit");
    let took = began.elapsed();
    eprintln!("vims_contract: 25 MB on exec stdin took {took:?} against {LIMIT:?}");
    assert!(took < LIMIT, "{took:?}");
    let logs = script_ran(&vims, sent, "head -c 25 MB | wc -c");
    assert!(
        logs.lines()
            .any(|line| line.trim() == STDIN_BYTES.to_string()),
        "{logs}"
    );
}

fn names_repo(source: &str) -> bool {
    let named = github_repo(source).or_else(|| {
        let plain = source.trim().strip_suffix(".git").unwrap_or(source.trim());
        let (owner, name) = plain.split_once('/')?;
        (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
            .then(|| format!("{owner}/{name}"))
    });
    named.is_some_and(|named| named.eq_ignore_ascii_case(REPO))
}

fn checkout(template: &Template) -> String {
    template
        .sources
        .iter()
        .find(|source| source.repo.as_deref().is_some_and(names_repo))
        .map(|source| source.path.clone())
        .unwrap_or_else(|| {
            panic!(
                "no source of {} names {REPO}: {:?}",
                template.name, template.sources
            )
        })
}

fn script_ran(vims: &VimsCli, operation: Operation, what: &str) -> String {
    let operation = ended(vims, &operation.id);
    let logs = again(POLL, || vims.operation_logs(&operation.id)).expect("operation logs");
    assert_eq!(
        operation.state,
        OpState::Finished,
        "{what}: {operation:?}\n{logs}"
    );
    assert_eq!(
        operation.exit_code,
        Some(0),
        "{what}: {operation:?}\n{logs}"
    );
    logs
}

struct Journal {
    offset: u64,
    lines: Vec<JournalLine>,
    text: String,
    pane: Option<u64>,
}

impl Journal {
    fn read(&mut self, vims: &VimsCli, workspace: &str, caller: &Caller) {
        let read = again(POLL, || {
            vims.run(workspace, &read_exec(caller, self.offset))
        })
        .expect("read");
        let logs = script_ran(vims, read, "read");
        let reading = Reading::read(&logs).unwrap_or_else(|| panic!("no pane line in {logs:?}"));
        self.pane = reading.pane;
        let whole = reading.journal.rfind('\n').map_or(0, |end| end + 1);
        let chunk = &reading.journal[..whole];
        for line in chunk.lines().filter(|line| !line.trim().is_empty()) {
            let parsed: JournalLine = serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("journal line {line:?}: {error}"));
            eprintln!("vims_contract: hook line {line}");
            self.lines.push(parsed);
        }
        self.text.push_str(chunk);
        self.offset += u64::try_from(whole).unwrap();
    }

    fn until(
        &mut self,
        vims: &VimsCli,
        workspace: &str,
        caller: &Caller,
        hook: &str,
    ) -> JournalLine {
        let begun = Instant::now();
        loop {
            self.read(vims, workspace, caller);
            if let Some(line) = self.lines.iter().find(|line| line.hook_event_name == hook) {
                return line.clone();
            }
            if begun.elapsed() >= WAIT {
                panic!(
                    "no {hook} line after {WAIT:?}: {:?}\nthe screen:\n{}",
                    self.lines,
                    screen(vims, workspace, caller)
                );
            }
            thread::sleep(POLL);
        }
    }
}

fn screen(vims: &VimsCli, workspace: &str, caller: &Caller) -> String {
    let captured = match vims.run(workspace, &capture_exec(caller)) {
        Ok(captured) => ended(vims, &captured.id),
        Err(error) => return format!("the capture could not start: {error}"),
    };
    let logs = vims
        .operation_logs(&captured.id)
        .unwrap_or_else(|error| format!("its logs could not be read: {error}"));
    format!("{:?} {:?}\n{logs}", captured.state, captured.exit_code)
}

struct Attached {
    child: Child,
    output: Arc<Mutex<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    _slave: OwnedFd,
}

impl Attached {
    fn open(token: &str, workspace: &str, attach: &Exec) -> Self {
        let pty = Pty::open(200, 50).expect("a pty");
        let mut argv: Vec<OsString> = vec![
            "vims".into(),
            "--token-ref".into(),
            TOKEN_REF.into(),
            "exec".into(),
            workspace.into(),
            "--tty".into(),
            "--".into(),
        ];
        argv.extend(attach.argv.iter().map(OsString::from));
        let env = [
            (TOKEN_VAR.to_owned(), token.to_owned()),
            ("TERM".to_owned(), "xterm-256color".to_owned()),
        ];
        let child = pty
            .spawn(&argv, Path::new(env!("CARGO_MANIFEST_DIR")), &env)
            .expect("vims exec --tty");
        let (mut master, slave) = pty.into_master().expect("the pty's master");
        let output = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, stopped) = (Arc::clone(&output), Arc::clone(&stop));
        thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            while !stopped.load(Ordering::Relaxed) {
                match master.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => seen.lock().unwrap().extend_from_slice(&buffer[..n]),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            child,
            output,
            stop,
            _slave: slave,
        }
    }

    fn shown(&self) -> usize {
        self.output.lock().unwrap().len()
    }

    fn exited(&mut self, within: Duration) -> Option<ExitStatus> {
        let begun = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("the attach's status") {
                return Some(status);
            }
            if begun.elapsed() >= within {
                return None;
            }
            thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
#[ignore = "spends Vims credit and one model call: run with FOUNDRY_VIMS_CONTRACT=1, FOUNDRY_VIMS_TEMPLATE (whose Claude Code is signed in and trusts the checkout), FOUNDRY_VIMS_TOKEN, vims on PATH and --ignored claude_code_launched"]
fn claude_code_launched_in_tmux_is_attached_and_its_hook_line_read() {
    let Some((vims, template, token)) = signed_in() else {
        return;
    };

    let workspace_id = new_workspace();
    let session = session_of(workspace_id);
    let owner = Owner {
        generation: 1,
        machine: MachineId::random(),
    };
    let caller = Caller::new(session, owner);
    let session_step = |step: SessionStep, attempt: u32| session_key(session, &step, attempt);
    let fence = SessionStep::Fence {
        generation: owner.generation,
        machine: owner.machine,
    };

    let template = again(POLL, || vims.template(&template)).expect("templates show");
    let checkout = checkout(&template);
    let (_removal, workspace) = made(
        &vims,
        &template,
        &workspace_key(workspace_id, &WorkspaceStep::Create, 1),
        &workspace_key(workspace_id, &WorkspaceStep::Remove, 1),
    );

    let probe = Exec {
        cwd: None,
        timeout_seconds: Some(60),
        no_wait: true,
        argv: vec![
            "bash".into(),
            "-lc".into(),
            PROBE.into(),
            "foundry-probe".into(),
            checkout.clone(),
        ],
        stdin: Vec::new(),
    };
    let probed = script_ran(&vims, vims.run(&workspace, &probe).expect("probe"), "probe");
    let tagged = |tag: &str| {
        probed
            .lines()
            .find_map(|line| line.strip_prefix(tag))
            .unwrap_or_else(|| panic!("the probe printed no {tag:?}: {probed:?}"))
            .trim()
    };
    assert_eq!(tagged("probe-top "), tagged("probe-here "), "{probed:?}");
    let version = tagged("probe-claude ");
    eprintln!("vims_contract: Claude Code {version}, checkout {checkout}");

    let fenced = vims
        .exec(
            &workspace,
            &fence_exec(&caller),
            &session_step(fence.clone(), 1),
        )
        .expect("fence");
    script_ran(&vims, fenced, "fence");

    let kind = Kind::Manual;
    let launch = Launch {
        checkout,
        model: MODEL.to_owned(),
        resume: None,
        hooks: settings(&kind, &caller.dir, REPO).to_string(),
        kind,
    };
    let launched = vims
        .exec(
            &workspace,
            &launch_exec(&caller, &launch),
            &session_step(SessionStep::Launch(1), 1),
        )
        .expect("launch");
    let said = script_ran(&vims, launched, "launch");
    assert!(said.contains("launched"), "{said:?}");

    let mut attached = Attached::open(&token, &workspace, &attach_exec(&caller, Access::ReadWrite));

    let mut journal = Journal {
        offset: 0,
        lines: Vec::new(),
        text: String::new(),
        pane: None,
    };
    let started = journal.until(&vims, &workspace, &caller, "SessionStart");
    assert!(started.session_id.is_some(), "{started:?}");
    assert!(journal.pane.is_some(), "no pane while Claude Code runs");

    let prompted = vims
        .exec(
            &workspace,
            &prompt_exec(&caller, PROMPT),
            &session_step(SessionStep::Prompt, 1),
        )
        .expect("prompt");
    script_ran(&vims, prompted, "prompt");

    let submitted = journal.until(&vims, &workspace, &caller, "UserPromptSubmit");
    assert_eq!(submitted.marker, None, "{submitted:?}");
    assert!(!submitted.task_notification, "{submitted:?}");
    let stopped = journal.until(&vims, &workspace, &caller, "Stop");
    let said = stopped.last_assistant_message.unwrap_or_default();
    eprintln!("vims_contract: Stop said {said:?}");
    assert!(said.to_ascii_lowercase().contains("ready"), "{said:?}");
    assert!(!journal.text.contains(PROMPT), "{}", journal.text);

    assert!(
        attached.exited(Duration::ZERO).is_none(),
        "the attach ended before its detach"
    );
    let shown = attached.shown();
    assert!(shown > 0, "the attach showed nothing");
    eprintln!("vims_contract: the attach showed {shown} bytes");

    let detached = vims
        .exec(&workspace, &fence_exec(&caller), &session_step(fence, 2))
        .expect("fence again");
    script_ran(&vims, detached, "fence again");
    let status = attached
        .exited(DETACHED)
        .unwrap_or_else(|| panic!("the attach still ran {DETACHED:?} after the detach"));
    eprintln!("vims_contract: the attach ended with {status:?}");

    journal.read(&vims, &workspace, &caller);
    assert!(
        journal.pane.is_some(),
        "the tmux session ended with the detach"
    );
}
