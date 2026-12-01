use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use foundry_proto::ids::{MachineId, SessionId};
use uuid::Uuid;

use super::*;
use crate::factory::vims::Exec;

const FAKE_TMUX: &str = r#"#!/bin/bash
state=$FAKE_TMUX_STATE
printf '%s\n' "$*" >> "$state/calls"
command=$1
shift
target=
session=
buffer=
literal=
words=()
while [ $# -gt 0 ]; do
  case "$1" in
    -t) target=$2; shift 2 ;;
    -s) session=$2; shift 2 ;;
    -b) buffer=$2; shift 2 ;;
    -c | -x | -y | -S | -f) shift 2 ;;
    -l) literal=1; shift ;;
    -d | -p | -e | -r) shift ;;
    --) shift; words+=("$@"); break ;;
    *) words+=("$@"); break ;;
  esac
done
sessions=$state/sessions
mkdir -p "$sessions"
running() {
  [ -e "$sessions/$1" ] || { echo "can't find session: $1" >&2; exit 1; }
}
case "$command" in
  has-session) [ -e "$sessions/$target" ] ;;
  new-session)
    if [ -e "$sessions/$session" ]; then echo "duplicate session: $session" >&2; exit 1; fi
    if [ -e "$state/fail-new" ]; then echo "fake tmux: no server" >&2; exit 1; fi
    printf '%s\n' "${words[@]}" > "$sessions/$session"
    ;;
  kill-session) running "$target"; rm "$sessions/$target" ;;
  detach-client) echo "$session" >> "$state/detached"; running "$session" ;;
  load-buffer) cat > "$state/buffer-$buffer" ;;
  paste-buffer)
    running "$target"
    cat "$state/buffer-$buffer" >> "$state/typed"
    rm -f "$state/buffer-$buffer"
    ;;
  send-keys)
    running "$target"
    if [ -n "$literal" ]; then
      printf '%s' "${words[*]}" >> "$state/typed"
    else
      for word in "${words[@]}"; do printf '<%s>' "$word" >> "$state/typed"; done
    fi
    ;;
  capture-pane) running "$target"; cat "$state/screen" 2> /dev/null ;;
  display-message) running "$target"; printf '%s\n' "${FAKE_TMUX_ACTIVITY:-1764590400}" ;;
  attach-session)
    running "$target"
    if [ -e "$state/hold-attach" ]; then
      seen=$(wc -l < "$state/detached" 2> /dev/null || echo 0)
      echo attached > "$state/attached"
      while [ "$(wc -l < "$state/detached" 2> /dev/null || echo 0)" -le "$seen" ]; do sleep 0.05; done
    fi
    ;;
  *) echo "fake tmux: $command is not faked" >&2; exit 1 ;;
esac
"#;

const FAKE_FLOCK: &str = "#!/bin/bash\nexit 0\n";

const MANUAL: u64 = 1;

fn session() -> SessionId {
    SessionId(Uuid::from_u128(0x5e55))
}

fn machine(n: u128) -> MachineId {
    MachineId(Uuid::from_u128(0xa000 + n))
}

fn owner(generation: u64, n: u128) -> Owner {
    Owner {
        generation,
        machine: machine(n),
    }
}

struct Rig {
    root: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        for dir in ["bin", "tmux"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        let mut fakes = vec![("bin/tmux", FAKE_TMUX)];
        if !on_path("flock") {
            fakes.push(("bin/flock", FAKE_FLOCK));
        }
        for (file, text) in fakes {
            let file = root.path().join(file);
            fs::write(&file, text).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { root }
    }

    fn dir(&self) -> PathBuf {
        self.root.path().join(session().to_string())
    }

    fn state(&self, name: &str) -> PathBuf {
        self.root.path().join("tmux").join(name)
    }

    fn caller(&self, owner: Owner) -> Caller {
        Caller {
            dir: self.dir().to_string_lossy().into_owned(),
            session: session(),
            owner,
        }
    }

    fn command(&self, exec: &Exec) -> Command {
        assert_eq!(exec.argv[0], "bash");
        assert_eq!(exec.argv[1], "-lc");
        let mut path = vec![self.root.path().join("bin")];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        let mut command = Command::new("bash");
        command
            .arg("-c")
            .args(&exec.argv[2..])
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("FAKE_TMUX_STATE", self.root.path().join("tmux"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, exec: &Exec) -> Output {
        let mut child = self.command(exec).spawn().unwrap();
        child.stdin.take().unwrap().write_all(&exec.stdin).unwrap();
        child.wait_with_output().unwrap()
    }

    fn start(&self, exec: &Exec) -> Child {
        let mut child = self.command(exec).spawn().unwrap();
        drop(child.stdin.take());
        child
    }

    fn fence(&self, owner: Owner) -> Output {
        self.run(&fence_exec(&self.caller(owner)))
    }

    fn launch(&self, owner: Owner, kind: Kind) -> Output {
        self.run(&launch_exec(&self.caller(owner), &launch(kind)))
    }

    fn running(&self) -> Vec<String> {
        match fs::read_dir(self.state("sessions")) {
            Ok(entries) => entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn calls(&self) -> Vec<String> {
        read(&self.state("calls"))
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn calls_of(&self, command: &str) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| call.split(' ').next() == Some(command))
            .collect()
    }

    fn journal(&self, lines: &[serde_json::Value]) {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir().join(JOURNAL))
            .unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    fn wait(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "waited for {what}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn on_path(tool: &str) -> bool {
    std::env::split_paths(&std::env::var_os("PATH").unwrap()).any(|dir| dir.join(tool).is_file())
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

fn passed(output: &Output) {
    assert!(output.status.success(), "{}", text(output));
}

fn refused(output: &Output, exit: i32) {
    assert_eq!(code(output), exit, "{}", text(output));
}

fn launch(kind: Kind) -> Launch {
    Launch {
        checkout: "/workspace/widgets".into(),
        model: "opus".into(),
        resume: None,
        kind,
        hooks: r#"{"hooks":{"Stop":[]}}"#.into(),
    }
}

fn factory(extra: &[&str]) -> Kind {
    Kind::Factory {
        effort: "high".into(),
        extra: extra.iter().map(|arg| (*arg).to_owned()).collect(),
    }
}

fn hook(name: &str) -> serde_json::Value {
    serde_json::json!({ "hook_event_name": name })
}

fn idle_after(prompts: usize) -> Vec<serde_json::Value> {
    let mut lines = vec![hook("SessionStart")];
    for _ in 0..prompts {
        lines.push(hook("UserPromptSubmit"));
        lines.push(hook("Stop"));
    }
    lines
}

fn send(rig: &Rig, owner: Owner, count: u64) -> Output {
    rig.run(&send_exec(
        &rig.caller(owner),
        3,
        count,
        "/factory-build acme/widgets#7 body-3 [foundry message 3]",
        Some("the body of message 3"),
    ))
}

fn launched(rig: &Rig) -> Owner {
    let me = owner(MANUAL, 1);
    passed(&rig.fence(me));
    passed(&rig.launch(me, Kind::Manual));
    me
}

#[test]
fn the_first_fence_with_no_folder_passes_and_makes_a_folder_only_its_user_can_read() {
    let rig = Rig::new();
    assert!(!rig.dir().exists());
    passed(&rig.fence(owner(4, 1)));
    let mode = fs::metadata(rig.dir()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("4 {}\n", machine(1))
    );
}

#[test]
fn a_launch_before_any_fence_is_refused_and_makes_nothing() {
    let rig = Rig::new();
    refused(&rig.launch(owner(1, 1), Kind::Manual), EXIT_NOT_OWNER);
    assert!(!rig.dir().exists());
    assert!(rig.running().is_empty());
    assert!(rig.calls_of("new-session").is_empty());
}

#[test]
fn every_script_but_the_fence_is_refused_before_any_fence() {
    let rig = Rig::new();
    let caller = rig.caller(owner(1, 1));
    for exec in [
        prompt_exec(&caller, "hello"),
        send_exec(&caller, 1, 0, "line", None),
        attach_exec(&caller, Access::ReadWrite),
        capture_exec(&caller),
        kill_exec(&caller),
        read_exec(&caller, 0),
        check_exec(&caller, "/workspace/widgets", "main"),
    ] {
        refused(&rig.run(&exec), EXIT_NOT_OWNER);
    }
    assert!(!rig.dir().exists());
    assert!(rig.calls().is_empty(), "{:?}", rig.calls());
}

#[test]
fn two_fences_on_one_generation_from_two_machines_pass_the_first_and_fail_the_second() {
    let rig = Rig::new();
    passed(&rig.fence(owner(3, 1)));
    refused(&rig.fence(owner(3, 2)), EXIT_NOT_OWNER);
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("3 {}\n", machine(1))
    );
    passed(&rig.launch(owner(3, 1), Kind::Manual));
    refused(&rig.launch(owner(3, 2), Kind::Manual), EXIT_NOT_OWNER);
}

#[test]
fn a_fence_of_a_lower_generation_fails_and_detaches_no_one() {
    let rig = Rig::new();
    passed(&rig.fence(owner(5, 1)));
    passed(&rig.launch(owner(5, 1), Kind::Manual));
    let detaches = rig.calls_of("detach-client").len();
    refused(&rig.fence(owner(4, 2)), EXIT_NOT_OWNER);
    refused(&rig.fence(owner(5, 1)), EXIT_NOT_OWNER);
    assert_eq!(rig.calls_of("detach-client").len(), detaches);
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("5 {}\n", machine(1))
    );
}

#[test]
fn a_fence_of_a_higher_generation_takes_the_session_and_detaches_every_client() {
    let rig = Rig::new();
    passed(&rig.fence(owner(9, 1)));
    passed(&rig.launch(owner(9, 1), Kind::Manual));
    passed(&rig.fence(owner(10, 2)));
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("10 {}\n", machine(2))
    );
    assert!(
        rig.calls_of("detach-client")
            .contains(&format!("detach-client -s {}", tmux_name(session()))),
        "{:?}",
        rig.calls()
    );
}

#[test]
fn a_generation_is_compared_as_a_number() {
    let rig = Rig::new();
    passed(&rig.fence(owner(9, 1)));
    passed(&rig.fence(owner(10, 1)));
    refused(&rig.fence(owner(9, 2)), EXIT_NOT_OWNER);
    passed(&rig.fence(owner(u64::MAX, 2)));
    refused(&rig.fence(owner(u64::MAX - 1, 1)), EXIT_NOT_OWNER);
}

#[test]
fn an_older_owner_s_send_attach_and_kill_are_refused_after_a_newer_generation_wrote_owner() {
    let rig = Rig::new();
    let old = owner(1, 1);
    let new = owner(2, 2);
    passed(&rig.fence(old));
    passed(&rig.launch(old, factory(&[])));
    rig.journal(&idle_after(1));
    passed(&rig.fence(new));
    let before = rig.calls().len();
    refused(&send(&rig, old, 1), EXIT_NOT_OWNER);
    let caller = rig.caller(old);
    refused(
        &rig.run(&attach_exec(&caller, Access::ReadOnly)),
        EXIT_NOT_OWNER,
    );
    refused(&rig.run(&kill_exec(&caller)), EXIT_NOT_OWNER);
    assert_eq!(rig.calls().len(), before, "{:?}", rig.calls());
    assert!(!rig.dir().join("body-3").exists());
    assert_eq!(rig.running(), [tmux_name(session())]);
    passed(&send(&rig, new, 1));
}

#[test]
fn a_newer_fence_ends_an_older_owner_s_attach_that_holds_the_session_s_lock() {
    if !on_path("flock") {
        return;
    }
    let rig = Rig::new();
    let old = owner(1, 1);
    passed(&rig.fence(old));
    passed(&rig.launch(old, Kind::Manual));
    fs::write(rig.state("hold-attach"), "").unwrap();
    let mut attach = rig.start(&attach_exec(&rig.caller(old), Access::ReadWrite));
    rig.wait("the attach", || rig.state("attached").exists());
    passed(&rig.fence(owner(2, 2)));
    let start = Instant::now();
    while attach.try_wait().unwrap().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the attach ran on"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("2 {}\n", machine(2))
    );
}

#[test]
fn a_launch_writes_the_hooks_file_from_standard_input_and_starts_claude_in_tmux() {
    let rig = Rig::new();
    let me = owner(MANUAL, 1);
    passed(&rig.fence(me));
    let mut manual = launch(Kind::Manual);
    manual.resume = Some("claude-session-1".into());
    let exec = launch_exec(&rig.caller(me), &manual);
    passed(&rig.run(&exec));
    let hooks = rig.dir().join(HOOKS);
    assert_eq!(read(&hooks), r#"{"hooks":{"Stop":[]}}"#);
    assert_eq!(
        fs::metadata(&hooks).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        rig.calls_of("new-session"),
        [format!(
            "new-session -d -s {} -x 200 -y 50 -c /workspace/widgets claude --settings {} --model opus --resume claude-session-1",
            tmux_name(session()),
            hooks.display()
        )]
    );
    assert!(exec.argv.iter().all(|arg| !arg.contains("\"hooks\"")));
}

#[test]
fn a_manual_launch_has_no_permission_flag_and_no_further_arguments() {
    let rig = Rig::new();
    launched(&rig);
    let call = &rig.calls_of("new-session")[0];
    assert!(call.ends_with(" --model opus"), "{call}");
    assert!(!call.contains("--dangerously-skip-permissions"), "{call}");
    assert!(!call.contains("--effort"), "{call}");
}

#[test]
fn a_factory_launch_skips_permissions_with_its_effort_and_then_its_further_arguments() {
    let rig = Rig::new();
    let me = owner(6, 1);
    passed(&rig.fence(me));
    passed(&rig.launch(me, factory(&["--plugin-dir", "/root/.foundry/skills"])));
    let call = &rig.calls_of("new-session")[0];
    assert!(
        call.ends_with(&format!(
            "claude --settings {} --model opus --dangerously-skip-permissions --effort high --plugin-dir /root/.foundry/skills",
            rig.dir().join(HOOKS).display()
        )),
        "{call}"
    );
}

#[test]
fn a_launch_run_twice_starts_one_tmux_session() {
    let rig = Rig::new();
    let me = launched(&rig);
    refused(&rig.launch(me, Kind::Manual), EXIT_SESSION_EXISTS);
    assert_eq!(rig.calls_of("new-session").len(), 1);
    assert_eq!(rig.running(), [tmux_name(session())]);
}

#[test]
fn a_launch_that_cannot_write_its_hooks_file_fails_and_leaves_no_session() {
    let rig = Rig::new();
    let me = owner(MANUAL, 1);
    passed(&rig.fence(me));
    fs::create_dir(rig.dir().join(HOOKS)).unwrap();
    fs::write(rig.dir().join(HOOKS).join("in-the-way"), "").unwrap();
    let out = rig.launch(me, Kind::Manual);
    assert!(!out.status.success());
    assert_ne!(code(&out), EXIT_SESSION_EXISTS);
    assert!(text(&out).contains("hooks"), "{}", text(&out));
    assert!(rig.running().is_empty());
    assert!(rig.calls_of("new-session").is_empty());
}

#[test]
fn a_launch_whose_tmux_fails_fails_with_tmux_s_words_and_leaves_no_session() {
    let rig = Rig::new();
    let me = owner(MANUAL, 1);
    passed(&rig.fence(me));
    fs::write(rig.state("fail-new"), "").unwrap();
    let out = rig.launch(me, Kind::Manual);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("fake tmux: no server"),
        "{}",
        text(&out)
    );
    assert!(rig.running().is_empty());
    fs::remove_file(rig.state("fail-new")).unwrap();
    passed(&rig.launch(me, Kind::Manual));
    assert_eq!(rig.running(), [tmux_name(session())]);
}

#[test]
fn the_prompt_never_appears_in_the_script_s_arguments() {
    let rig = Rig::new();
    let me = launched(&rig);
    let prompt = "Fix the login page, token ghp_notarealtoken123";
    let exec = prompt_exec(&rig.caller(me), prompt);
    assert!(exec.argv.iter().all(|arg| !arg.contains("login page")));
    assert_eq!(exec.stdin, prompt.as_bytes());
    passed(&rig.run(&exec));
    assert!(
        rig.calls().iter().all(|call| !call.contains("login page")),
        "{:?}",
        rig.calls()
    );
    assert_eq!(read(&rig.state("typed")), format!("{prompt}<Enter>"));
    let name = tmux_name(session());
    assert_eq!(
        rig.calls_of("paste-buffer"),
        [format!("paste-buffer -p -d -b {name} -t {name}")]
    );
    assert_eq!(
        rig.calls_of("load-buffer"),
        [format!("load-buffer -b {name} -")]
    );
}

#[test]
fn a_send_writes_the_body_then_types_the_line_and_enter() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(2));
    let exec = send_exec(
        &rig.caller(me),
        3,
        2,
        "/factory-build acme/widgets#7 body-3 [foundry message 3]",
        Some("the body of message 3"),
    );
    assert!(
        exec.argv
            .iter()
            .all(|arg| !arg.contains("the body of message 3"))
    );
    assert!(
        exec.argv
            .iter()
            .all(|arg| !arg.contains("[foundry message 3]"))
    );
    passed(&rig.run(&exec));
    let body = rig.dir().join("body-3");
    assert_eq!(read(&body), "the body of message 3");
    assert_eq!(
        fs::metadata(&body).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(body_path(&rig.caller(me).dir, 3), body.to_string_lossy());
    assert_eq!(
        read(&rig.state("typed")),
        "/factory-build acme/widgets#7 body-3 [foundry message 3]<Enter>"
    );
}

#[test]
fn a_send_with_no_body_types_only_its_line() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    passed(&rig.run(&send_exec(
        &rig.caller(me),
        2,
        1,
        "Carry on. [foundry message 2]",
        None,
    )));
    assert!(!rig.dir().join("body-2").exists());
    assert_eq!(
        read(&rig.state("typed")),
        "Carry on. [foundry message 2]<Enter>"
    );
}

#[test]
fn a_send_is_refused_while_the_count_has_risen() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(2));
    let out = send(&rig, me, 1);
    refused(&out, EXIT_NOT_READY);
    assert!(!rig.dir().join("body-3").exists());
    assert!(rig.calls_of("send-keys").is_empty());
    passed(&send(&rig, me, 2));
}

#[test]
fn a_send_is_refused_unless_the_newest_state_is_idle() {
    let at_work = serde_json::json!({
        "hook_event_name": "Stop",
        "background_tasks": [{"type": "subagent", "status": "running"}]
    });
    let shell_only = serde_json::json!({
        "hook_event_name": "Stop",
        "background_tasks": [{"type": "shell", "status": "running"}]
    });
    let last_word = serde_json::json!({
        "hook_event_name": "Stop",
        "background_tasks": [{"type": "subagent", "status": "running"}],
        "last_assistant_message": "Done.\nFACTORY-STOP: stuck\n"
    });
    let idle_notice = serde_json::json!({
        "hook_event_name": "Notification",
        "notification_type": "idle_prompt"
    });
    let question = serde_json::json!({
        "hook_event_name": "Notification",
        "notification_type": "permission_prompt"
    });
    let end = serde_json::json!({ "hook_event_name": "SessionEnd", "reason": "other" });
    let clear = serde_json::json!({ "hook_event_name": "SessionEnd", "reason": "clear" });
    let prompt = hook("UserPromptSubmit");
    let start = hook("SessionStart");
    for (lines, count, idle) in [
        (vec![], 0, false),
        (vec![start.clone()], 0, true),
        (vec![start.clone(), prompt.clone()], 1, false),
        (
            vec![start.clone(), prompt.clone(), hook("PreToolUse")],
            1,
            false,
        ),
        (vec![start.clone(), prompt.clone(), at_work], 1, false),
        (vec![start.clone(), prompt.clone(), shell_only], 1, true),
        (vec![start.clone(), prompt.clone(), last_word], 1, true),
        (vec![start.clone(), prompt.clone(), question], 1, false),
        (
            vec![start.clone(), prompt.clone(), hook("Stop"), idle_notice],
            1,
            true,
        ),
        (
            vec![start.clone(), prompt.clone(), hook("Stop"), end],
            1,
            false,
        ),
        (
            vec![start.clone(), prompt.clone(), hook("Stop"), clear, start],
            1,
            true,
        ),
    ] {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&lines);
        let out = send(&rig, me, count);
        if idle {
            passed(&out);
        } else {
            refused(&out, EXIT_NOT_READY);
            assert!(rig.calls_of("send-keys").is_empty(), "{lines:?}");
        }
    }
}

#[test]
fn a_send_reads_only_whole_lines() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(rig.dir().join(JOURNAL))
        .unwrap();
    write!(file, r#"{{"hook_event_name":"UserPromptSubmit""#).unwrap();
    passed(&send(&rig, me, 1));
}

#[test]
fn a_send_reads_the_state_from_the_newest_launch_and_the_count_from_the_whole_journal() {
    let rig = Rig::new();
    let me = owner(2, 1);
    passed(&rig.fence(me));
    rig.journal(&[
        hook("SessionStart"),
        hook("UserPromptSubmit"),
        hook("PreToolUse"),
    ]);
    passed(&rig.launch(me, factory(&[])));
    refused(&send(&rig, me, 1), EXIT_NOT_READY);
    rig.journal(&[hook("SessionStart")]);
    passed(&send(&rig, me, 1));
}

#[test]
fn a_send_on_a_session_that_is_not_running_types_nothing() {
    let rig = Rig::new();
    let me = owner(2, 1);
    passed(&rig.fence(me));
    rig.journal(&idle_after(1));
    let out = send(&rig, me, 1);
    assert!(!out.status.success());
    assert!(rig.calls_of("send-keys").is_empty());
}

#[test]
fn an_attach_is_read_only_without_resizing_or_read_write() {
    let rig = Rig::new();
    let me = launched(&rig);
    let name = tmux_name(session());
    passed(&rig.run(&attach_exec(&rig.caller(me), Access::ReadOnly)));
    passed(&rig.run(&attach_exec(&rig.caller(me), Access::ReadWrite)));
    assert_eq!(
        rig.calls_of("attach-session"),
        [
            format!("attach-session -r -f ignore-size -t {name}"),
            format!("attach-session -t {name}"),
        ]
    );
}

#[test]
fn an_attach_waits_on_its_terminal_and_the_others_answer_at_once() {
    let caller = Rig::new().caller(owner(1, 1));
    let attach = attach_exec(&caller, Access::ReadWrite);
    assert!(!attach.no_wait);
    assert_eq!(attach.timeout_seconds, None);
    for exec in [
        fence_exec(&caller),
        launch_exec(&caller, &launch(Kind::Manual)),
        prompt_exec(&caller, "p"),
        send_exec(&caller, 1, 0, "l", None),
        capture_exec(&caller),
        kill_exec(&caller),
        read_exec(&caller, 0),
        check_exec(&caller, "/w", "b"),
    ] {
        assert!(exec.no_wait, "{:?}", exec.argv);
        assert!(exec.timeout_seconds.is_some(), "{:?}", exec.argv);
        assert_eq!(exec.cwd, None);
        assert_eq!(&exec.argv[..2], ["bash", "-lc"]);
    }
}

#[test]
fn the_capture_prints_the_pane_with_its_colours_and_ten_thousand_lines() {
    let rig = Rig::new();
    let me = launched(&rig);
    fs::write(rig.state("screen"), "\u{1b}[1mclaude\u{1b}[0m> \n").unwrap();
    let out = rig.run(&capture_exec(&rig.caller(me)));
    passed(&out);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "\u{1b}[1mclaude\u{1b}[0m> \n"
    );
    assert_eq!(
        rig.calls_of("capture-pane"),
        [format!(
            "capture-pane -p -e -S -10000 -t {}",
            tmux_name(session())
        )]
    );
}

#[test]
fn the_kill_ends_the_session_and_leaves_the_folder() {
    let rig = Rig::new();
    let me = launched(&rig);
    passed(&rig.run(&kill_exec(&rig.caller(me))));
    assert!(rig.running().is_empty());
    assert!(rig.dir().join("owner").exists());
    passed(&rig.run(&kill_exec(&rig.caller(me))));
}

#[test]
fn the_read_gives_the_pane_s_last_output_and_the_journal_from_the_offset() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart"), hook("UserPromptSubmit")]);
    let first = format!("{}\n", hook("SessionStart"));
    let out = rig.run(&read_exec(&rig.caller(me), first.len() as u64));
    passed(&out);
    let logs = String::from_utf8(out.stdout).unwrap();
    let reading = Reading::read(&logs).unwrap();
    assert_eq!(reading.pane, Some(1_764_590_400));
    assert_eq!(reading.journal, format!("{}\n", hook("UserPromptSubmit")));
    let all = rig.run(&read_exec(&rig.caller(me), 0));
    let all = String::from_utf8(all.stdout).unwrap();
    assert_eq!(
        Reading::read(&all).unwrap().journal,
        read(&rig.dir().join(JOURNAL))
    );
}

#[test]
fn the_read_says_when_the_pane_is_gone_and_when_there_is_no_journal_yet() {
    let rig = Rig::new();
    let me = owner(1, 1);
    passed(&rig.fence(me));
    let out = rig.run(&read_exec(&rig.caller(me), 0));
    passed(&out);
    let logs = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        Reading::read(&logs),
        Some(Reading {
            pane: None,
            journal: ""
        })
    );
}

#[test]
fn a_reading_is_read_from_its_first_line() {
    assert_eq!(
        Reading::read("pane 17\n{\"a\":1}\n{\"b\""),
        Some(Reading {
            pane: Some(17),
            journal: "{\"a\":1}\n{\"b\""
        })
    );
    assert_eq!(
        Reading::read("nopane\n"),
        Some(Reading {
            pane: None,
            journal: ""
        })
    );
    for logs in ["", "pane\n", "pane x\n", "hello\n"] {
        assert_eq!(Reading::read(logs), None, "{logs:?}");
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out));
}

fn checkout(rig: &Rig) -> PathBuf {
    let remote = rig.root.path().join("remote.git");
    let work = rig.root.path().join("checkout");
    git(
        rig.root.path(),
        &["init", "-q", "--bare", "-b", "main", "remote.git"],
    );
    git(rig.root.path(), &["init", "-q", "-b", "main", "checkout"]);
    fs::write(work.join("a.txt"), "a\n").unwrap();
    git(&work, &["add", "a.txt"]);
    git(&work, &["commit", "-q", "-m", "first"]);
    git(
        &work,
        &["remote", "add", "origin", &remote.to_string_lossy()],
    );
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["checkout", "-q", "-b", "feature"]);
    work
}

fn check(rig: &Rig, me: Owner, work: &Path) -> Output {
    rig.run(&check_exec(
        &rig.caller(me),
        &work.to_string_lossy(),
        "feature",
    ))
}

#[test]
fn the_check_passes_a_checkout_with_nothing_uncommitted_or_unpushed() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    passed(&check(&rig, me, &work));
}

#[test]
fn the_check_finds_uncommitted_files_new_ones_included() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    fs::write(work.join("a.txt"), "changed\n").unwrap();
    fs::create_dir(work.join("new")).unwrap();
    fs::write(work.join("new").join("b.txt"), "b\n").unwrap();
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("uncommitted a.txt\n"), "{said}");
    assert!(said.contains("uncommitted new/b.txt\n"), "{said}");
}

#[test]
fn the_check_finds_a_commit_no_remote_branch_has() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    fs::write(work.join("c.txt"), "c\n").unwrap();
    git(&work, &["add", "c.txt"]);
    git(&work, &["commit", "-q", "-m", "second"]);
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("unpushed "), "{said}");
    assert!(said.contains(" second\n"), "{said}");
    assert!(!said.contains("first"), "{said}");
}

#[test]
fn the_check_finds_the_branch_s_commits_when_another_is_checked_out() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    fs::write(work.join("c.txt"), "c\n").unwrap();
    git(&work, &["add", "c.txt"]);
    git(&work, &["commit", "-q", "-m", "on the branch"]);
    git(&work, &["checkout", "-q", "main"]);
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(" on the branch\n"),
        "{}",
        text(&out)
    );
}

#[test]
fn the_check_fails_when_the_checkout_is_not_a_repo() {
    let rig = Rig::new();
    let me = launched(&rig);
    let out = check(&rig, me, rig.root.path());
    assert!(!out.status.success());
    assert_ne!(code(&out), EXIT_WORK_FOUND);
}

#[test]
fn the_folder_the_tmux_session_and_the_files_are_named_by_the_session() {
    let id = session();
    assert_eq!(session_dir(id), format!("/root/.foundry/{id}"));
    assert_eq!(tmux_name(id), format!("foundry-{id}"));
    let caller = Caller::new(id, owner(1, 1));
    assert_eq!(caller.dir, session_dir(id));
    assert_eq!(body_path(&caller.dir, 4), format!("{}/body-4", caller.dir));
}

#[test]
fn each_script_takes_its_folder_its_tmux_session_and_its_caller_first() {
    let me = owner(12, 1);
    let caller = Caller::new(session(), me);
    let head = [
        caller.dir.clone(),
        tmux_name(session()),
        "12".to_owned(),
        machine(1).to_string(),
    ];
    for (exec, script, name) in [
        (fence_exec(&caller), FENCE_SCRIPT, "foundry-fence"),
        (
            launch_exec(&caller, &launch(Kind::Manual)),
            LAUNCH_SCRIPT,
            "foundry-launch",
        ),
        (prompt_exec(&caller, "p"), PROMPT_SCRIPT, "foundry-prompt"),
        (
            send_exec(&caller, 1, 0, "l", None),
            SEND_SCRIPT,
            "foundry-send",
        ),
        (
            attach_exec(&caller, Access::ReadOnly),
            ATTACH_SCRIPT,
            "foundry-attach",
        ),
        (capture_exec(&caller), CAPTURE_SCRIPT, "foundry-capture"),
        (kill_exec(&caller), KILL_SCRIPT, "foundry-kill"),
        (read_exec(&caller, 0), READ_SCRIPT, "foundry-read"),
        (
            check_exec(&caller, "/w", "b"),
            CHECK_SCRIPT,
            "foundry-check",
        ),
    ] {
        assert_eq!(exec.argv[2], script);
        assert_eq!(exec.argv[3], name);
        assert_eq!(exec.argv[4..8], head, "{name}");
        let marker = format!("# {name}");
        assert_eq!(script.lines().next(), Some(marker.as_str()));
    }
}
