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
printf '%s\n' "${LC_ALL-unset}" >> "$state/locales"
umask >> "$state/umasks"
for fd in 8 9; do
  if [ -e "/proc/$$/fd/$fd" ]; then echo "fake tmux: fd $fd is open" >&2; exit 99; fi
done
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
    if [ -e "$state/hold-new" ]; then
      echo held >> "$state/new-held"
      while [ ! -e "$state/release-new" ]; do sleep 0.05; done
    fi
    printf '%s\n' "${words[@]}" > "$sessions/$session"
    ;;
  kill-session) running "$target"; rm "$sessions/$target" ;;
  detach-client) echo "$session" >> "$state/detached"; running "$session" ;;
  load-buffer)
    if [ -e "$state/fail-load" ]; then echo "fake tmux: no server" >&2; exit 1; fi
    cat > "$state/buffer-$buffer"
    ;;
  paste-buffer)
    running "$target"
    if [ -e "$state/fail-paste" ]; then echo "fake tmux: server busy" >&2; exit 1; fi
    cat "$state/buffer-$buffer" >> "$state/typed"
    rm -f "$state/buffer-$buffer"
    ;;
  delete-buffer) rm "$state/buffer-$buffer" ;;
  send-keys)
    running "$target"
    if [ -n "$literal" ]; then
      if [ -e "$state/fail-type" ]; then echo "fake tmux: no server" >&2; exit 1; fi
      if [ -e "$state/hold-send" ]; then
        echo held > "$state/send-held"
        while [ ! -e "$state/release-send" ]; do sleep 0.05; done
      fi
      printf '%s' "${words[*]}" >> "$state/typed"
    else
      if [ -e "$state/fail-enter" ]; then echo "fake tmux: server busy" >&2; exit 1; fi
      for word in "${words[@]}"; do printf '<%s>' "$word" >> "$state/typed"; done
    fi
    ;;
  capture-pane)
    running "$target"
    if [ -e "$state/screen" ]; then cat "$state/screen"; fi
    ;;
  display-message)
    running "$target"
    if [ -e "$state/fail-display" ]; then echo "fake tmux: server busy" >&2; exit 1; fi
    printf '%s\n' "${FAKE_TMUX_ACTIVITY:-1764590400}"
    ;;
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

const PROFILE: &str = r#"export PATH="$RIG_PATH"
if [ -f "$HOME/banner" ]; then cat "$HOME/banner"; fi
"#;

const FAKE_FLOCK: &str = "#!/bin/bash\nexit 0\n";

const BROKEN_PIPE_TAIL: &str = r#"#!/usr/bin/env python3
import signal
import sys

signal.signal(signal.SIGPIPE, signal.SIG_DFL)
if len(sys.argv) != 4 or sys.argv[1] != "-c" or not sys.argv[2].startswith("+"):
    sys.exit("this tail takes only -c +<n> <file>")
with open(sys.argv[3], "rb") as journal:
    journal.seek(int(sys.argv[2][1:]) - 1)
    while True:
        chunk = journal.read(4096)
        if not chunk:
            break
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
"#;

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
        for dir in ["bin", "tmux", "home"] {
            fs::create_dir(root.path().join(dir)).unwrap();
        }
        let mut fakes = vec![("bin/tmux", FAKE_TMUX), ("bin/tail", BROKEN_PIPE_TAIL)];
        if !on_path("flock") {
            fakes.push(("bin/flock", FAKE_FLOCK));
        }
        for (file, text) in fakes {
            let file = root.path().join(file);
            fs::write(&file, text).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(root.path().join("home").join(".bash_profile"), PROFILE).unwrap();
        Self { root }
    }

    fn banner(&self, text: &str) {
        fs::write(self.root.path().join("home").join("banner"), text).unwrap();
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
        let path = std::env::join_paths(path).unwrap();
        let mut command = Command::new("bash");
        command
            .args(&exec.argv[1..])
            .env("HOME", self.root.path().join("home"))
            .env("RIG_PATH", &path)
            .env("PATH", &path)
            .env("FAKE_TMUX_STATE", self.root.path().join("tmux"))
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, exec: &Exec) -> Output {
        self.start(exec).wait_with_output().unwrap()
    }

    fn start(&self, exec: &Exec) -> Child {
        let mut child = self.command(exec).spawn().unwrap();
        if let Err(error) = child.stdin.take().unwrap().write_all(&exec.stdin) {
            assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
        }
        child
    }

    fn still_running(&self, child: &mut Child, what: &str) {
        std::thread::sleep(Duration::from_millis(500));
        assert!(child.try_wait().unwrap().is_none(), "{what} did not wait");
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

fn real_flock() -> bool {
    let found = on_path("flock");
    assert!(
        found || std::env::var_os("CI").is_none() || !cfg!(target_os = "linux"),
        "Linux CI must have flock, or the session's lock goes untested"
    );
    if !found {
        eprintln!("skipped: this machine has no flock, so the lock cannot be tested");
    }
    found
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
        builder: String::new(),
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
        seed_exec(&caller),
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
    refused(&rig.fence(owner(4, 1)), EXIT_NOT_OWNER);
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
    if !real_flock() {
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
            "claude --settings {} --model opus --dangerously-skip-permissions --effort high --strict-mcp-config --autocompact 150000 --plugin-dir /root/.foundry/skills",
            rig.dir().join(HOOKS).display()
        )),
        "{call}"
    );
}

mod hub_trust {
    use super::*;

    fn claude_json(rig: &Rig) -> PathBuf {
        rig.root.path().join("home").join(".claude.json")
    }

    fn fenced(rig: &Rig) -> Owner {
        let me = owner(6, 1);
        passed(&rig.fence(me));
        me
    }

    #[test]
    fn a_launch_with_a_skills_hub_marks_the_skills_folder_trusted_before_tmux_starts() {
        let rig = Rig::new();
        let me = fenced(&rig);
        fs::create_dir_all(rig.dir().join("skills/.claude/skills/factory-build")).unwrap();
        fs::write(
            rig.dir()
                .join("skills/.claude/skills/factory-build/SKILL.md"),
            "---\nname: factory-build\n---\n",
        )
        .unwrap();
        fs::write(
            claude_json(&rig),
            r#"{"theme":"dark","projects":{"/other":{"x":1}}}"#,
        )
        .unwrap();
        let add = format!("{}/skills", rig.dir().display());
        passed(&rig.launch(me, factory(&["--add-dir", &add])));
        let state: serde_json::Value = serde_json::from_str(&read(&claude_json(&rig))).unwrap();
        let folder = fs::canonicalize(rig.dir().join("skills")).unwrap();
        assert_eq!(
            state["projects"][folder.to_str().unwrap()]["hasTrustDialogAccepted"],
            true
        );
        assert_eq!(state["theme"], "dark");
        assert_eq!(state["projects"]["/other"]["x"], 1);
        let call = &rig.calls_of("new-session")[0];
        assert!(call.contains(&format!("--add-dir {add}")), "{call}");
    }

    #[test]
    fn a_launch_with_no_skills_hub_writes_no_claude_json() {
        let rig = Rig::new();
        let me = fenced(&rig);
        fs::create_dir_all(rig.dir().join("skills")).unwrap();
        passed(&rig.launch(me, factory(&[])));
        assert!(!claude_json(&rig).exists());
        assert_eq!(rig.calls_of("new-session").len(), 1);
    }

    mod project_builder {
        use super::*;

        fn launched_with(held: &str) -> (Rig, Output) {
            let rig = Rig::new();
            let me = fenced(&rig);
            let folder = rig.dir().join("skills/.claude/skills").join(held);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("SKILL.md"), "---\n---\n").unwrap();
            let kind = Kind::Factory {
                effort: "high".into(),
                extra: vec![
                    "--add-dir".into(),
                    format!("{}/skills", rig.dir().display()),
                ],
                builder: "acme-build".into(),
            };
            let out = rig.launch(me, kind);
            (rig, out)
        }

        #[test]
        fn a_launch_passes_on_a_hub_that_holds_the_builder_alone() {
            let (rig, out) = launched_with("acme-build");
            passed(&out);
            assert_eq!(rig.calls_of("new-session").len(), 1);
        }

        #[test]
        fn a_launch_is_refused_by_the_builders_name_on_a_hub_that_lacks_it() {
            let (rig, out) = launched_with("factory-build");
            refused(&out, 1);
            assert!(
                text(&out).contains("the skill acme-build"),
                "{}",
                text(&out)
            );
            assert!(!text(&out).contains("factory-build"), "{}", text(&out));
            assert!(rig.calls_of("new-session").is_empty());
        }
    }

    #[test]
    fn a_launch_that_adds_the_skills_folder_when_the_hub_has_no_factory_build_is_refused_before_tmux_starts()
     {
        let rig = Rig::new();
        let me = fenced(&rig);
        fs::create_dir_all(rig.dir().join("skills/foundry")).unwrap();
        let add = format!("{}/skills", rig.dir().display());
        let out = rig.launch(me, factory(&["--add-dir", &add]));
        refused(&out, 1);
        assert!(
            text(&out).contains(
                "the skills hub did not reach the Vims workspace; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
            ),
            "{}",
            text(&out)
        );
        assert!(rig.calls_of("new-session").is_empty());
        assert!(!rig.dir().join(HOOKS).exists());
    }

    #[test]
    fn a_launch_that_adds_the_skills_folder_when_the_hub_has_its_factory_build_is_launched() {
        let rig = Rig::new();
        let me = fenced(&rig);
        fs::create_dir_all(rig.dir().join("skills/.claude/skills/factory-build")).unwrap();
        fs::write(
            rig.dir()
                .join("skills/.claude/skills/factory-build/SKILL.md"),
            "---\nname: factory-build\n---\n",
        )
        .unwrap();
        let add = format!("{}/skills", rig.dir().display());
        passed(&rig.launch(me, factory(&["--add-dir", &add])));
        assert_eq!(rig.calls_of("new-session").len(), 1);
    }

    #[test]
    fn a_claude_json_that_cannot_be_read_refuses_the_launch_before_tmux_starts() {
        let rig = Rig::new();
        let me = fenced(&rig);
        fs::create_dir_all(rig.dir().join("skills/.claude/skills/factory-build")).unwrap();
        fs::write(
            rig.dir()
                .join("skills/.claude/skills/factory-build/SKILL.md"),
            "---\nname: factory-build\n---\n",
        )
        .unwrap();
        fs::write(claude_json(&rig), "[1]").unwrap();
        let out = rig.launch(me, factory(&[]));
        refused(&out, 1);
        assert!(
            text(&out).contains("the skills folder could not be marked trusted"),
            "{}",
            text(&out)
        );
        assert!(rig.calls_of("new-session").is_empty());
        assert_eq!(read(&claude_json(&rig)), "[1]");
    }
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
    rig.journal(&[hook("SessionStart")]);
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

fn p1_says_idle(lines: &[serde_json::Value]) -> bool {
    use crate::sessions::state::{Event, Hook, next_state};
    use foundry_proto::state::SessionState;
    let mut state = SessionState::Starting;
    for line in lines {
        if let Some(hook) = Hook::from_payload(line) {
            state = next_state(state, Event::Hook(hook));
        }
    }
    state == SessionState::Idle
}

#[test]
fn the_send_guard_reads_a_session_as_idle_exactly_when_p1_s_state_rules_do() {
    let stop = |tasks: serde_json::Value, last: &str| {
        serde_json::json!({
            "hook_event_name": "Stop",
            "background_tasks": tasks,
            "last_assistant_message": last
        })
    };
    let agent = serde_json::json!([{"type": "subagent", "status": "running"}]);
    let workflow = serde_json::json!([{"type": "workflow", "status": "pending"}]);
    let finished_agent = serde_json::json!([{"type": "subagent", "status": "completed"}]);
    let shell = serde_json::json!([{"type": "shell", "status": "running"}]);
    let notice = |kind: &str, message: &str| {
        serde_json::json!({
            "hook_event_name": "Notification",
            "notification_type": kind,
            "message": message
        })
    };
    let end =
        |reason: &str| serde_json::json!({ "hook_event_name": "SessionEnd", "reason": reason });
    let start = hook("SessionStart");
    let prompt = hook("UserPromptSubmit");
    let cases: Vec<Vec<serde_json::Value>> = vec![
        vec![],
        vec![start.clone()],
        vec![start.clone(), prompt.clone()],
        vec![start.clone(), prompt.clone(), hook("PreToolUse")],
        vec![start.clone(), prompt.clone(), hook("Stop")],
        vec![
            start.clone(),
            prompt.clone(),
            stop(agent.clone(), "Waiting."),
        ],
        vec![start.clone(), prompt.clone(), stop(workflow, "Waiting.")],
        vec![start.clone(), prompt.clone(), stop(finished_agent, "Done.")],
        vec![start.clone(), prompt.clone(), stop(shell, "Serving.")],
        vec![
            start.clone(),
            prompt.clone(),
            stop(agent.clone(), "Done.\nFACTORY-STOP: stuck\n"),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            stop(
                agent.clone(),
                "FACTORY-DONE: https://github.com/acme/widgets/pull/9",
            ),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            notice("permission_prompt", "Claude needs your permission"),
        ],
        vec![start.clone(), notice("permission_prompt", "Allow?")],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            notice("idle_prompt", "x"),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            notice("other", "Claude is waiting for your input"),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            notice("permission_prompt", "Allow?"),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            hook("PermissionRequest"),
        ],
        vec![start.clone(), prompt.clone(), hook("Stop"), end("other")],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            end("clear"),
            start.clone(),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            end("resume"),
            start.clone(),
        ],
        vec![start.clone(), end("logout"), start.clone()],
        vec![start.clone(), prompt.clone(), start.clone()],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            hook("PostToolUse"),
        ],
        vec![
            start.clone(),
            prompt.clone(),
            hook("Stop"),
            serde_json::json!({ "note": "no hook" }),
            hook("PreCompact"),
        ],
    ];
    let mut verdicts = std::collections::BTreeSet::new();
    for lines in cases {
        let idle = p1_says_idle(&lines);
        verdicts.insert(idle);
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&lines);
        let count = lines
            .iter()
            .filter(|line| line["hook_event_name"] == "UserPromptSubmit")
            .count() as u64;
        let out = send(&rig, me, count);
        if idle {
            assert!(out.status.success(), "{lines:?}: {}", text(&out));
        } else {
            assert_eq!(code(&out), EXIT_NOT_READY, "{lines:?}: {}", text(&out));
            assert!(rig.calls_of("send-keys").is_empty(), "{lines:?}");
        }
    }
    assert_eq!(verdicts.len(), 2);
}

#[test]
fn the_send_guard_reads_a_failed_tool_as_one_that_ran_unless_the_turn_ended() {
    let start = || hook("SessionStart");
    let prompt = || hook("UserPromptSubmit");
    let failed = || hook("PostToolUseFailure");
    let sent = |lines: &[serde_json::Value]| {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(lines);
        send(&rig, me, 1)
    };
    passed(&sent(&[start(), prompt(), hook("Stop"), failed()]));
    refused(&sent(&[start(), prompt(), failed()]), EXIT_NOT_READY);
    refused(
        &sent(&[start(), prompt(), hook("Notification"), failed()]),
        EXIT_NOT_READY,
    );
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
        assert_eq!(exec.no_wait, exec.stdin.is_empty(), "{:?}", exec.argv);
        assert!(exec.timeout_seconds.is_some(), "{:?}", exec.argv);
        assert_eq!(exec.cwd, None);
        assert_eq!(&exec.argv[..2], ["bash", "-lc"]);
    }
}

#[test]
fn the_capture_prints_the_visible_pane_with_tmux_s_wraps_joined() {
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
        [format!("capture-pane -p -J -t {}", tmux_name(session()))]
    );
}

#[test]
fn a_seed_with_no_tmux_session_says_the_session_is_not_running_and_captures_nothing() {
    let rig = Rig::new();
    let me = owner(1, 1);
    passed(&rig.fence(me));
    refused(&rig.run(&seed_exec(&rig.caller(me))), EXIT_NOT_RUNNING);
    assert!(rig.calls_of("capture-pane").is_empty());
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
fn a_read_whose_pane_cannot_be_asked_fails_and_never_says_the_pane_is_gone() {
    let rig = Rig::new();
    let me = launched(&rig);
    fs::write(rig.state("fail-display"), "").unwrap();
    let out = rig.run(&read_exec(&rig.caller(me), 0));
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(!text(&out).contains("nopane"), "{}", text(&out));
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
    assert_eq!(
        Reading::read("Welcome to the workspace\npane 5\n{}\n"),
        Some(Reading {
            pane: Some(5),
            journal: "{}\n"
        })
    );
    for logs in ["", "pane\n", "pane x\n", "hello\n", "{\"pane\": 1}\n"] {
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
fn the_check_finds_a_commit_on_a_detached_head() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    git(&work, &["checkout", "-q", "--detach"]);
    fs::write(work.join("d.txt"), "d\n").unwrap();
    git(&work, &["add", "d.txt"]);
    git(&work, &["commit", "-q", "-m", "off the branch"]);
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("unpushed "), "{said}");
    assert!(said.contains(" off the branch\n"), "{said}");
}

#[test]
fn the_check_finds_a_commit_on_another_local_branch() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    git(&work, &["checkout", "-q", "-b", "wip"]);
    fs::write(work.join("w.txt"), "w\n").unwrap();
    git(&work, &["add", "w.txt"]);
    git(&work, &["commit", "-q", "-m", "on wip"]);
    git(&work, &["checkout", "-q", "feature"]);
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("unpushed "), "{said}");
    assert!(said.contains(" on wip\n"), "{said}");
}

#[test]
fn the_check_finds_each_stash() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    for text in ["one\n", "two\n"] {
        fs::write(work.join("a.txt"), text).unwrap();
        git(&work, &["stash", "-q"]);
    }
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("stash 0\n"), "{said}");
    assert!(said.contains("stash 1\n"), "{said}");
    assert!(!said.contains("uncommitted"), "{said}");
}

#[test]
fn the_check_finds_uncommitted_files_in_another_worktree_of_the_checkout() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    let spike = rig.root.path().join("spike");
    git(
        &work,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "spike",
            &spike.to_string_lossy(),
        ],
    );
    fs::write(spike.join("s.txt"), "s\n").unwrap();
    fs::write(work.join("a.txt"), "changed\n").unwrap();
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("uncommitted a.txt\n"), "{said}");
    assert_eq!(said.matches("a.txt").count(), 1, "{said}");
    assert!(said.contains("/spike/s.txt\n"), "{said}");
}

#[test]
fn the_check_finds_a_commit_on_another_worktree_s_detached_head() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    let spike = rig.root.path().join("spike");
    git(
        &work,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &spike.to_string_lossy(),
        ],
    );
    fs::write(spike.join("s.txt"), "s\n").unwrap();
    git(&spike, &["add", "s.txt"]);
    git(&spike, &["commit", "-q", "-m", "in the spike"]);
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("unpushed "), "{said}");
    assert!(said.contains(" in the spike\n"), "{said}");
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
        (fence_exec(&caller), FENCE_SCRIPT, "foundry-relay-fence"),
        (
            launch_exec(&caller, &launch(Kind::Manual)),
            LAUNCH_SCRIPT,
            "foundry-relay-launch",
        ),
        (
            prompt_exec(&caller, "p"),
            PROMPT_SCRIPT,
            "foundry-relay-prompt",
        ),
        (
            send_exec(&caller, 1, 0, "l", None),
            SEND_SCRIPT,
            "foundry-relay-send",
        ),
        (
            attach_exec(&caller, Access::ReadOnly),
            ATTACH_SCRIPT,
            "foundry-relay-attach",
        ),
        (
            capture_exec(&caller),
            CAPTURE_SCRIPT,
            "foundry-relay-capture",
        ),
        (seed_exec(&caller), SEED_SCRIPT, "foundry-relay-seed"),
        (kill_exec(&caller), KILL_SCRIPT, "foundry-relay-kill"),
        (read_exec(&caller, 0), READ_SCRIPT, "foundry-relay-read"),
        (
            check_exec(&caller, "/w", "b"),
            CHECK_SCRIPT,
            "foundry-relay-check",
        ),
    ] {
        assert_eq!(exec.argv[2], script);
        assert_eq!(exec.argv[3], name);
        assert_eq!(exec.argv[4..8], head, "{name}");
        let step = name.strip_prefix("foundry-relay-").unwrap();
        let marker = format!("# foundry:relay-{step}");
        assert_eq!(script.lines().next(), Some(marker.as_str()));
        assert!(
            !crate::factory::vims::turns::READ_SCRIPT.contains(&marker),
            "{marker}"
        );
    }
}

#[test]
fn an_older_generation_is_refused_once_its_own_machine_fenced_a_newer_one() {
    let rig = Rig::new();
    let old = owner(1, 1);
    let new = owner(2, 1);
    passed(&rig.fence(old));
    passed(&rig.launch(old, Kind::Manual));
    rig.journal(&idle_after(1));
    passed(&rig.fence(new));
    let before = rig.calls().len();
    let caller = rig.caller(old);
    for exec in [
        send_exec(&caller, 3, 1, "line [foundry message 3]", Some("body")),
        prompt_exec(&caller, "a prompt"),
        attach_exec(&caller, Access::ReadWrite),
        capture_exec(&caller),
        seed_exec(&caller),
        kill_exec(&caller),
        read_exec(&caller, 0),
        check_exec(&caller, "/workspace/widgets", "main"),
        launch_exec(&caller, &launch(Kind::Manual)),
    ] {
        refused(&rig.run(&exec), EXIT_NOT_OWNER);
    }
    assert_eq!(rig.calls().len(), before, "{:?}", rig.calls());
    assert!(!rig.dir().join("body-3").exists());
    assert_eq!(rig.running(), [tmux_name(session())]);
}

#[test]
fn the_same_owner_s_fence_passes_again_and_detaches_again() {
    let rig = Rig::new();
    let me = owner(5, 1);
    passed(&rig.fence(me));
    passed(&rig.launch(me, Kind::Manual));
    let detaches = rig.calls_of("detach-client").len();
    passed(&rig.fence(me));
    assert!(rig.calls_of("detach-client").len() > detaches);
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("5 {}\n", machine(1))
    );
    refused(&rig.fence(owner(5, 2)), EXIT_NOT_OWNER);
}

#[test]
fn a_fence_waits_for_an_older_owner_s_send_to_finish_before_it_takes_the_session() {
    if !real_flock() {
        return;
    }
    let rig = Rig::new();
    let old = owner(1, 1);
    passed(&rig.fence(old));
    passed(&rig.launch(old, Kind::Manual));
    rig.journal(&idle_after(1));
    fs::write(rig.state("hold-send"), "").unwrap();
    let sending = rig.start(&send_exec(
        &rig.caller(old),
        3,
        1,
        "line [foundry message 3]",
        None,
    ));
    rig.wait("the send to type", || rig.state("send-held").exists());
    let mut fence = rig.start(&fence_exec(&rig.caller(owner(2, 2))));
    rig.still_running(&mut fence, "the fence");
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("1 {}\n", machine(1))
    );
    fs::write(rig.state("release-send"), "").unwrap();
    passed(&sending.wait_with_output().unwrap());
    passed(&fence.wait_with_output().unwrap());
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("2 {}\n", machine(2))
    );
    assert_eq!(read(&rig.state("typed")), "line [foundry message 3]<Enter>");
}

#[test]
fn a_lower_fence_leaves_the_owner_s_open_terminal_alone() {
    if !real_flock() {
        return;
    }
    let rig = Rig::new();
    let me = owner(5, 1);
    passed(&rig.fence(me));
    passed(&rig.launch(me, Kind::Manual));
    fs::write(rig.state("hold-attach"), "").unwrap();
    let mut attach = rig.start(&attach_exec(&rig.caller(me), Access::ReadWrite));
    rig.wait("the attach", || rig.state("attached").exists());
    let detaches = rig.calls_of("detach-client").len();
    refused(&rig.fence(owner(4, 2)), EXIT_NOT_OWNER);
    refused(&rig.fence(owner(5, 2)), EXIT_NOT_OWNER);
    assert_eq!(rig.calls_of("detach-client").len(), detaches);
    assert!(attach.try_wait().unwrap().is_none());
    let mut detached = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(rig.state("detached"))
        .unwrap();
    writeln!(detached, "by the test").unwrap();
    passed(&attach.wait_with_output().unwrap());
}

#[test]
fn two_launches_at_once_start_one_tmux_session() {
    if !real_flock() {
        return;
    }
    let rig = Rig::new();
    let me = owner(MANUAL, 1);
    passed(&rig.fence(me));
    fs::write(rig.state("hold-new"), "").unwrap();
    let exec = launch_exec(&rig.caller(me), &launch(Kind::Manual));
    let first = rig.start(&exec);
    rig.wait("the first launch", || rig.state("new-held").exists());
    let mut second = rig.start(&exec);
    rig.still_running(&mut second, "the second launch");
    fs::write(rig.state("release-new"), "").unwrap();
    passed(&first.wait_with_output().unwrap());
    refused(&second.wait_with_output().unwrap(), EXIT_SESSION_EXISTS);
    assert_eq!(rig.calls_of("new-session").len(), 1);
    assert_eq!(rig.running(), [tmux_name(session())]);
}

#[test]
fn tmux_runs_with_the_workspace_s_own_locale_and_without_the_session_s_lock() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    passed(&rig.run(&prompt_exec(&rig.caller(me), "hello")));
    passed(&rig.run(&attach_exec(&rig.caller(me), Access::ReadOnly)));
    passed(&rig.run(&capture_exec(&rig.caller(me))));
    let locales = read(&rig.state("locales"));
    assert!(!locales.is_empty());
    assert!(
        locales.lines().all(|locale| locale == "C.UTF-8"),
        "{locales}"
    );
}

#[test]
fn tmux_runs_with_the_caller_s_umask_and_not_the_scripts_own() {
    let own = Command::new("bash").args(["-c", "umask"]).output().unwrap();
    let own = String::from_utf8(own.stdout).unwrap();
    assert_ne!(own.trim(), "0077");
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    passed(&rig.run(&prompt_exec(&rig.caller(me), "hello")));
    let umasks = read(&rig.state("umasks"));
    assert!(rig.calls_of("new-session").len() == 1);
    assert!(!umasks.is_empty());
    assert!(umasks.lines().all(|umask| umask == own.trim()), "{umasks}");
    assert_eq!(
        fs::metadata(rig.dir()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn the_first_prompt_waits_for_the_session_to_start_and_is_typed_once() {
    let rig = Rig::new();
    let me = launched(&rig);
    let prompt = prompt_exec(&rig.caller(me), "build the thing");
    refused(&rig.run(&prompt), EXIT_NOT_READY);
    assert!(rig.calls_of("paste-buffer").is_empty());
    rig.journal(&[hook("SessionStart")]);
    passed(&rig.run(&prompt));
    refused(&rig.run(&prompt), EXIT_SENT_ALREADY);
    assert_eq!(rig.calls_of("paste-buffer").len(), 1);
    assert_eq!(read(&rig.state("typed")), "build the thing<Enter>");
}

#[test]
fn a_first_prompt_is_typed_once_a_prompt_of_tom_s_own_has_ended() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart"), hook("UserPromptSubmit"), hook("Stop")]);
    passed(&rig.run(&prompt_exec(&rig.caller(me), "build the thing")));
    assert_eq!(read(&rig.state("typed")), "build the thing<Enter>");
}

#[test]
fn a_first_prompt_is_not_typed_into_a_session_at_work_waiting_on_a_question_or_ended() {
    let question = serde_json::json!({
        "hook_event_name": "Notification",
        "notification_type": "permission_prompt"
    });
    let end = serde_json::json!({ "hook_event_name": "SessionEnd", "reason": "other" });
    for lines in [
        vec![hook("SessionStart"), hook("UserPromptSubmit")],
        vec![hook("SessionStart"), hook("UserPromptSubmit"), question],
        vec![hook("SessionStart"), end],
    ] {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&lines);
        refused(
            &rig.run(&prompt_exec(&rig.caller(me), "build the thing")),
            EXIT_NOT_READY,
        );
        assert!(rig.calls_of("load-buffer").is_empty(), "{lines:?}");
        assert!(!rig.dir().join("prompted").exists(), "{lines:?}");
    }
}

#[test]
fn a_journal_the_guard_cannot_read_types_and_claims_nothing() {
    let rig = Rig::new();
    let me = launched(&rig);
    fs::create_dir(rig.dir().join(JOURNAL)).unwrap();
    let out = rig.run(&prompt_exec(&rig.caller(me), "build the thing"));
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(
        text(&out).contains("the journal could not be read"),
        "{}",
        text(&out)
    );
    assert!(!rig.dir().join("prompted").exists());
    let out = send(&rig, me, 0);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(!rig.dir().join("sent-3").exists());
    assert!(rig.calls_of("load-buffer").is_empty());
    assert!(rig.calls_of("send-keys").is_empty());
}

#[test]
fn a_first_prompt_refused_as_typed_already_loads_nothing() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    let prompt = prompt_exec(&rig.caller(me), "build the thing");
    passed(&rig.run(&prompt));
    refused(&rig.run(&prompt), EXIT_SENT_ALREADY);
    assert_eq!(rig.calls_of("load-buffer").len(), 1);
}

#[test]
fn a_reservation_that_cannot_be_made_is_a_failure_and_not_a_message_typed_already() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    fs::write(rig.dir().join("sent-3"), "").unwrap();
    let out = send(&rig, me, 1);
    assert!(!out.status.success());
    assert_ne!(code(&out), EXIT_SENT_ALREADY, "{}", text(&out));
    fs::write(rig.dir().join("prompted"), "").unwrap();
    let out = rig.run(&prompt_exec(&rig.caller(me), "build the thing"));
    assert!(!out.status.success());
    assert_ne!(code(&out), EXIT_SENT_ALREADY, "{}", text(&out));
    assert!(rig.calls_of("send-keys").is_empty());
}

#[test]
fn a_first_prompt_that_could_not_be_loaded_is_not_claimed_and_a_retry_types_it() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    let prompt = prompt_exec(&rig.caller(me), "build the thing");
    fs::write(rig.state("fail-load"), "").unwrap();
    let out = rig.run(&prompt);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(!rig.dir().join("prompted").exists());
    fs::remove_file(rig.state("fail-load")).unwrap();
    passed(&rig.run(&prompt));
    assert_eq!(read(&rig.state("typed")), "build the thing<Enter>");
}

#[test]
fn a_first_prompt_that_could_not_be_pasted_is_not_claimed_leaves_no_buffer_and_a_retry_types_it() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    let prompt = prompt_exec(&rig.caller(me), "build the thing");
    fs::write(rig.state("fail-paste"), "").unwrap();
    let out = rig.run(&prompt);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(!rig.dir().join("prompted").exists());
    assert!(
        !rig.state(&format!("buffer-{}", tmux_name(session())))
            .exists()
    );
    assert_eq!(read(&rig.state("typed")), "");
    fs::remove_file(rig.state("fail-paste")).unwrap();
    passed(&rig.run(&prompt));
    assert_eq!(read(&rig.state("typed")), "build the thing<Enter>");
}

#[test]
fn a_first_prompt_pasted_whose_enter_failed_stays_claimed_and_is_never_pasted_again() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    let prompt = prompt_exec(&rig.caller(me), "build the thing");
    fs::write(rig.state("fail-enter"), "").unwrap();
    let out = rig.run(&prompt);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(rig.dir().join("prompted").exists());
    assert_eq!(read(&rig.state("typed")), "build the thing");
    fs::remove_file(rig.state("fail-enter")).unwrap();
    refused(&rig.run(&prompt), EXIT_SENT_ALREADY);
    assert_eq!(read(&rig.state("typed")), "build the thing");
    assert_eq!(rig.calls_of("paste-buffer").len(), 1);
}

#[test]
fn a_message_typed_whose_enter_failed_stays_claimed_and_is_never_typed_again() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    fs::write(rig.state("fail-enter"), "").unwrap();
    let out = send(&rig, me, 1);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(rig.dir().join("sent-3").exists());
    let typed = "/factory-build acme/widgets#7 body-3 [foundry message 3]";
    assert_eq!(read(&rig.state("typed")), typed);
    fs::remove_file(rig.state("fail-enter")).unwrap();
    refused(&send(&rig, me, 1), EXIT_SENT_ALREADY);
    assert_eq!(read(&rig.state("typed")), typed);
}

#[test]
fn a_send_refused_as_sent_already_leaves_that_message_s_body_alone() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    passed(&send(&rig, me, 1));
    let again = rig.run(&send_exec(
        &rig.caller(me),
        3,
        1,
        "/factory-build acme/widgets#7 body-3 [foundry message 3]",
        Some("another body"),
    ));
    refused(&again, EXIT_SENT_ALREADY);
    assert_eq!(read(&rig.dir().join("body-3")), "the body of message 3");
}

#[test]
fn a_message_whose_body_could_not_be_written_is_not_claimed_and_types_nothing() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    fs::create_dir(rig.dir().join("body-3")).unwrap();
    fs::write(rig.dir().join("body-3").join("in-the-way"), "").unwrap();
    let out = send(&rig, me, 1);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(text(&out).contains("body"), "{}", text(&out));
    assert!(!rig.dir().join("sent-3").exists());
    assert!(rig.calls_of("send-keys").is_empty());
}

#[test]
fn a_message_retried_after_it_landed_is_refused_as_sent_already() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    passed(&send(&rig, me, 1));
    rig.journal(&[hook("UserPromptSubmit")]);
    refused(&send(&rig, me, 1), EXIT_SENT_ALREADY);
    rig.journal(&[hook("Stop")]);
    refused(&send(&rig, me, 1), EXIT_SENT_ALREADY);
    assert_eq!(rig.calls_of("send-keys").len(), 2);
}

#[test]
fn a_first_prompt_retried_after_it_landed_is_refused_as_sent_already() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    let prompt = prompt_exec(&rig.caller(me), "build the thing");
    passed(&rig.run(&prompt));
    rig.journal(&[hook("UserPromptSubmit")]);
    refused(&rig.run(&prompt), EXIT_SENT_ALREADY);
    assert_eq!(rig.calls_of("paste-buffer").len(), 1);
}

#[test]
fn a_line_holding_a_newline_or_another_control_character_is_refused_and_claims_nothing() {
    for line in [
        "Carry on.\nmore [foundry message 3]",
        "Carry on.\r[foundry message 3]",
    ] {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(1));
        let out = rig.run(&send_exec(&rig.caller(me), 3, 1, line, Some("the body")));
        refused(&out, 2);
        assert!(!rig.dir().join("sent-3").exists(), "{line:?}");
        assert!(!rig.dir().join("body-3").exists(), "{line:?}");
        assert!(rig.calls_of("send-keys").is_empty(), "{line:?}");
    }
}

#[test]
fn a_body_keeps_its_own_lines() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    passed(&rig.run(&send_exec(
        &rig.caller(me),
        3,
        1,
        "line [foundry message 3]",
        Some("first\nsecond\n"),
    )));
    assert_eq!(read(&rig.dir().join("body-3")), "first\nsecond\n");
    assert_eq!(read(&rig.state("typed")), "line [foundry message 3]<Enter>");
}

#[test]
fn an_owner_file_that_cannot_be_read_refuses_every_script_and_a_fence_takes_it() {
    let rig = Rig::new();
    let me = owner(1, 1);
    passed(&rig.fence(me));
    fs::write(rig.dir().join("owner"), "x abc\n").unwrap();
    refused(&rig.launch(me, Kind::Manual), EXIT_NOT_OWNER);
    refused(&rig.run(&kill_exec(&rig.caller(me))), EXIT_NOT_OWNER);
    passed(&rig.fence(owner(1, 2)));
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("1 {}\n", machine(2))
    );
    refused(&rig.launch(me, Kind::Manual), EXIT_NOT_OWNER);
}

#[test]
fn the_scripts_run_as_a_login_shell_whose_profile_prints_a_banner() {
    let rig = Rig::new();
    rig.banner("Welcome to the workspace\n");
    let me = launched(&rig);
    assert_eq!(read(&rig.dir().join(HOOKS)), r#"{"hooks":{"Stop":[]}}"#);
    rig.journal(&idle_after(1));
    passed(&send(&rig, me, 1));
    assert_eq!(read(&rig.dir().join("body-3")), "the body of message 3");
    assert_eq!(
        read(&rig.state("typed")),
        "/factory-build acme/widgets#7 body-3 [foundry message 3]<Enter>"
    );
    let out = rig.run(&read_exec(&rig.caller(me), 0));
    passed(&out);
    let logs = String::from_utf8(out.stdout).unwrap();
    assert!(logs.starts_with("Welcome to the workspace\n"), "{logs}");
    let reading = Reading::read(&logs).unwrap();
    assert_eq!(reading.pane, Some(1_764_590_400));
    assert_eq!(reading.journal, read(&rig.dir().join(JOURNAL)));
    let work = checkout(&rig);
    let out = check(&rig, me, &work);
    passed(&out);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Welcome to the workspace\nclean\n"
    );
}

#[test]
fn a_message_whose_line_could_not_be_typed_is_not_claimed_and_a_retry_types_it() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    fs::write(rig.state("fail-type"), "").unwrap();
    let out = send(&rig, me, 1);
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(!rig.dir().join("sent-3").exists());
    assert_eq!(read(&rig.state("typed")), "");
    fs::remove_file(rig.state("fail-type")).unwrap();
    passed(&send(&rig, me, 1));
    assert_eq!(
        read(&rig.state("typed")),
        "/factory-build acme/widgets#7 body-3 [foundry message 3]<Enter>"
    );
}

#[test]
fn a_message_is_typed_at_most_once_even_before_its_prompt_is_in_the_journal() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&idle_after(1));
    passed(&send(&rig, me, 1));
    refused(&send(&rig, me, 1), EXIT_SENT_ALREADY);
    assert_eq!(rig.calls_of("send-keys").len(), 2);
    assert_eq!(
        read(&rig.state("typed")),
        "/factory-build acme/widgets#7 body-3 [foundry message 3]<Enter>"
    );
}

fn reading(rig: &Rig, me: Owner, offset: u64) -> String {
    let out = rig.run(&read_exec(&rig.caller(me), offset));
    passed(&out);
    let logs = String::from_utf8(out.stdout).unwrap();
    let reading = Reading::read(&logs).unwrap();
    assert_eq!(reading.pane, Some(1_764_590_400));
    reading.journal.to_owned()
}

#[test]
fn a_read_stops_at_the_end_of_the_line_its_limit_falls_in_and_the_next_read_gives_the_rest() {
    let rig = Rig::new();
    let me = launched(&rig);
    let lines: Vec<serde_json::Value> = (0..1000)
        .map(|n| serde_json::json!({ "hook_event_name": "PreToolUse", "n": n, "pad": "x".repeat(80) }))
        .collect();
    rig.journal(&lines);
    let all = read(&rig.dir().join(JOURNAL));
    let limit = READ_LIMIT as usize;
    assert!(all.len() > limit && all.len() < 2 * limit);
    assert_ne!(all.as_bytes()[limit - 1], b'\n');
    let cut = limit + all[limit..].find('\n').unwrap() + 1;
    let first = reading(&rig, me, 0);
    assert_eq!(first, &all[..cut]);
    let second = reading(&rig, me, cut as u64);
    assert_eq!(second, &all[cut..]);
}

#[test]
fn a_line_longer_than_the_read_limit_is_read_whole_and_the_next_read_goes_past_it() {
    let rig = Rig::new();
    let me = launched(&rig);
    let long = serde_json::json!({
        "hook_event_name": "Stop",
        "last_assistant_message": "y".repeat(READ_LIMIT as usize + 5000)
    });
    rig.journal(&[hook("SessionStart"), long.clone(), hook("SessionEnd")]);
    let start = format!("{}\n", hook("SessionStart")).len();
    let first = reading(&rig, me, start as u64);
    assert_eq!(first, format!("{long}\n"));
    let second = reading(&rig, me, (start + first.len()) as u64);
    assert_eq!(second, format!("{}\n", hook("SessionEnd")));
}

#[test]
fn a_read_of_a_journal_many_times_its_limit_gives_its_first_lines_and_passes() {
    let rig = Rig::new();
    let me = launched(&rig);
    let lines: Vec<serde_json::Value> = (0..4000)
        .map(|n| serde_json::json!({ "hook_event_name": "PostToolUse", "n": n, "pad": "q".repeat(80) }))
        .collect();
    rig.journal(&lines);
    let all = read(&rig.dir().join(JOURNAL));
    let limit = READ_LIMIT as usize;
    assert!(all.len() > 4 * limit);
    let cut = limit + all[limit..].find('\n').unwrap() + 1;
    assert_eq!(reading(&rig, me, 0), &all[..cut]);
}

#[test]
fn a_read_of_a_last_line_still_being_written_gives_what_is_there() {
    let rig = Rig::new();
    let me = launched(&rig);
    rig.journal(&[hook("SessionStart")]);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(rig.dir().join(JOURNAL))
        .unwrap();
    write!(file, "{}", "z".repeat(READ_LIMIT as usize + 10)).unwrap();
    let all = read(&rig.dir().join(JOURNAL));
    assert_eq!(reading(&rig, me, 0), all);
}

#[test]
fn the_check_finds_a_checked_out_submodule() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    let lib = rig.root.path().join("lib");
    git(rig.root.path(), &["init", "-q", "-b", "main", "lib"]);
    fs::write(lib.join("l.txt"), "l\n").unwrap();
    git(&lib, &["add", "l.txt"]);
    git(&lib, &["commit", "-q", "-m", "lib"]);
    git(
        &work,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &lib.to_string_lossy(),
            "vendor/lib",
        ],
    );
    git(&work, &["commit", "-q", "-m", "add the lib"]);
    git(&work, &["push", "-q", "origin", "feature"]);
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("submodule vendor/lib\n"), "{said}");
    assert!(!said.contains("unpushed"), "{said}");
    assert!(!said.contains("uncommitted"), "{said}");
}

#[test]
fn the_check_finds_a_submodule_checked_out_in_another_worktree() {
    let rig = Rig::new();
    let me = launched(&rig);
    let work = checkout(&rig);
    let lib = rig.root.path().join("lib");
    git(rig.root.path(), &["init", "-q", "-b", "main", "lib"]);
    fs::write(lib.join("l.txt"), "l\n").unwrap();
    git(&lib, &["add", "l.txt"]);
    git(&lib, &["commit", "-q", "-m", "lib"]);
    git(
        &work,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &lib.to_string_lossy(),
            "vendor/lib",
        ],
    );
    git(&work, &["commit", "-q", "-m", "add the lib"]);
    git(&work, &["push", "-q", "origin", "feature"]);
    git(&work, &["submodule", "deinit", "-q", "--all"]);
    let spike = rig.root.path().join("spike");
    git(
        &work,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            &spike.to_string_lossy(),
        ],
    );
    git(
        &spike,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "-q",
            "--init",
        ],
    );
    let out = check(&rig, me, &work);
    refused(&out, EXIT_WORK_FOUND);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("/spike/vendor/lib\n"), "{said}");
    assert!(!said.contains("submodule vendor/lib\n"), "{said}");
    assert!(!said.contains("uncommitted"), "{said}");
}

#[test]
fn a_fence_that_waited_for_the_lock_is_refused_when_a_higher_one_won_it_first() {
    if !real_flock() {
        return;
    }
    let rig = Rig::new();
    let old = owner(1, 1);
    passed(&rig.fence(old));
    passed(&rig.launch(old, Kind::Manual));
    rig.journal(&idle_after(1));
    fs::write(rig.state("hold-send"), "").unwrap();
    let sending = rig.start(&send_exec(
        &rig.caller(old),
        3,
        1,
        "line [foundry message 3]",
        None,
    ));
    rig.wait("the send to type", || rig.state("send-held").exists());
    let detaches = rig.calls_of("detach-client").len();
    let mut fence = rig.start(&fence_exec(&rig.caller(owner(2, 2))));
    rig.wait(
        "the fence to pass its first check and wait for the lock",
        || rig.calls_of("detach-client").len() > detaches,
    );
    rig.still_running(&mut fence, "the fence");
    let winner = format!("3 {}\n", machine(3));
    fs::write(rig.dir().join("owner"), &winner).unwrap();
    fs::write(rig.state("release-send"), "").unwrap();
    passed(&sending.wait_with_output().unwrap());
    refused(&fence.wait_with_output().unwrap(), EXIT_NOT_OWNER);
    assert_eq!(read(&rig.dir().join("owner")), winner);
}

#[test]
fn a_fence_gives_up_and_writes_nothing_while_the_session_s_lock_stays_held() {
    if !real_flock() {
        return;
    }
    let rig = Rig::new();
    let old = owner(1, 1);
    passed(&rig.fence(old));
    passed(&rig.launch(old, Kind::Manual));
    let held = rig.root.path().join("held");
    let mut holder = Command::new("bash")
        .arg("-c")
        .arg(r#"exec 9>> "$1" && flock -s 9 && : > "$2" && exec sleep 120"#)
        .arg("holder")
        .arg(rig.dir().join("lock"))
        .arg(&held)
        .spawn()
        .unwrap();
    rig.wait("the holder to take the lock", || held.exists());
    let out = rig.fence(owner(2, 2));
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(code(&out), 1, "{}", text(&out));
    assert!(
        text(&out).contains("the session's lock stayed held"),
        "{}",
        text(&out)
    );
    assert_eq!(
        read(&rig.dir().join("owner")),
        format!("1 {}\n", machine(1))
    );
}

mod stdin_length {
    use super::*;

    const LENGTH_AT: usize = 8;

    fn length(exec: &Exec) -> &str {
        &exec.argv[LENGTH_AT]
    }

    fn run_open(rig: &Rig, exec: &Exec) -> Output {
        let mut child = rig.command(exec).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&exec.stdin).unwrap();
        stdin.flush().unwrap();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                child.kill().unwrap();
                child.wait().unwrap();
                drop(stdin);
                panic!("the script did not finish while its standard input stayed open");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let output = child.wait_with_output().unwrap();
        drop(stdin);
        output
    }

    fn short(mut exec: Exec) -> Exec {
        exec.stdin.pop();
        exec
    }

    fn killed_while_reading(rig: &Rig, exec: &Exec) {
        let mut child = rig.command(exec).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&exec.stdin).unwrap();
        stdin.flush().unwrap();
        rig.still_running(&mut child, "a read that falls short");
        child.kill().unwrap();
        child.wait().unwrap();
        drop(stdin);
    }

    fn parts(rig: &Rig) -> Vec<String> {
        fs::read_dir(rig.dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".part"))
            .collect()
    }

    fn caller() -> Caller {
        Caller::new(session(), owner(MANUAL, 1))
    }

    #[test]
    fn a_launch_passes_the_length_of_its_hooks() {
        let mut resumed = launch(factory(&["--plugin-dir", "/root/.foundry/skills"]));
        resumed.resume = Some("claude-session-1".into());
        for launched in [launch(Kind::Manual), resumed] {
            let exec = launch_exec(&caller(), &launched);
            assert_eq!(exec.stdin, launched.hooks.as_bytes());
            assert_eq!(length(&exec), exec.stdin.len().to_string());
            assert_eq!(exec.argv[LENGTH_AT + 1], launched.checkout);
        }
    }

    #[test]
    fn a_prompt_passes_the_length_of_the_prompt() {
        let exec = prompt_exec(&caller(), "Fix the login page, café");
        assert_eq!(exec.stdin, "Fix the login page, café".as_bytes());
        assert_eq!(length(&exec), exec.stdin.len().to_string());
        assert_eq!(exec.argv.len(), LENGTH_AT + 1);
    }

    #[test]
    fn a_send_passes_the_length_of_its_line_and_its_body() {
        for body in [Some("the body, naïve\n"), Some(""), None] {
            let exec = send_exec(&caller(), 3, 2, "the line ✓", body);
            assert_eq!(length(&exec), exec.stdin.len().to_string());
            assert_eq!(&exec.argv[LENGTH_AT + 1..LENGTH_AT + 3], ["3", "2"]);
        }
    }

    #[test]
    fn a_launch_finishes_and_writes_its_hooks_while_standard_input_stays_open() {
        let rig = Rig::new();
        let me = owner(MANUAL, 1);
        passed(&rig.fence(me));
        passed(&run_open(
            &rig,
            &launch_exec(&rig.caller(me), &launch(Kind::Manual)),
        ));
        assert_eq!(read(&rig.dir().join(HOOKS)), r#"{"hooks":{"Stop":[]}}"#);
        assert!(!rig.dir().join(".hooks.part").exists());
        assert_eq!(
            rig.calls_of("new-session"),
            [format!(
                "new-session -d -s {} -x 200 -y 50 -c /workspace/widgets claude --settings {} --model opus",
                tmux_name(session()),
                rig.dir().join(HOOKS).display()
            )]
        );
    }

    #[test]
    fn the_first_prompt_finishes_and_is_typed_while_standard_input_stays_open() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&[hook("SessionStart")]);
        let prompt = "Fix the login page\nand then café";
        passed(&run_open(&rig, &prompt_exec(&rig.caller(me), prompt)));
        assert_eq!(read(&rig.state("typed")), format!("{prompt}<Enter>"));
        assert!(rig.dir().join("prompted").is_dir());
    }

    #[test]
    fn a_send_finishes_and_writes_its_body_while_standard_input_stays_open() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(2));
        let line = "/factory-build acme/widgets#7 body-3 [foundry message 3] ✓";
        let exec = send_exec(
            &rig.caller(me),
            3,
            2,
            line,
            Some("the body\nof message 3, naïve"),
        );
        passed(&run_open(&rig, &exec));
        assert_eq!(
            read(&rig.dir().join("body-3")),
            "the body\nof message 3, naïve"
        );
        assert_eq!(read(&rig.state("typed")), format!("{line}<Enter>"));
    }

    #[test]
    fn a_send_with_no_body_finishes_while_standard_input_stays_open() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(1));
        let exec = send_exec(&rig.caller(me), 2, 1, "Carry on.", None);
        passed(&run_open(&rig, &exec));
        assert!(!rig.dir().join("body-2").exists());
        assert_eq!(read(&rig.state("typed")), "Carry on.<Enter>");
    }

    #[test]
    fn a_launch_whose_hooks_fall_short_is_refused_and_starts_nothing() {
        let rig = Rig::new();
        let me = owner(MANUAL, 1);
        passed(&rig.fence(me));
        let out = rig.run(&short(launch_exec(&rig.caller(me), &launch(Kind::Manual))));
        assert_eq!(code(&out), 1, "{}", text(&out));
        assert!(text(&out).contains("hooks"), "{}", text(&out));
        assert!(!rig.dir().join(HOOKS).exists());
        assert!(!rig.dir().join(".hooks.part").exists());
        assert!(rig.running().is_empty());
        passed(&rig.launch(me, Kind::Manual));
    }

    #[test]
    fn a_prompt_that_falls_short_is_refused_types_nothing_and_may_be_tried_again() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&[hook("SessionStart")]);
        let out = rig.run(&short(prompt_exec(&rig.caller(me), "the prompt")));
        assert_eq!(code(&out), 1, "{}", text(&out));
        assert!(rig.calls_of("paste-buffer").is_empty());
        assert!(!rig.dir().join("prompted").exists());
        assert!(parts(&rig).is_empty(), "{:?}", parts(&rig));
        passed(&rig.run(&prompt_exec(&rig.caller(me), "the prompt")));
        assert_eq!(read(&rig.state("typed")), "the prompt<Enter>");
    }

    #[test]
    fn a_prompt_killed_while_its_open_input_falls_short_claims_nothing_and_may_be_tried_again() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&[hook("SessionStart")]);
        killed_while_reading(&rig, &short(prompt_exec(&rig.caller(me), "the prompt")));
        assert!(rig.calls_of("paste-buffer").is_empty());
        assert!(!rig.dir().join("prompted").exists());
        passed(&run_open(&rig, &prompt_exec(&rig.caller(me), "the prompt")));
        assert_eq!(read(&rig.state("typed")), "the prompt<Enter>");
        assert!(parts(&rig).is_empty(), "{:?}", parts(&rig));
    }

    #[test]
    fn a_send_killed_while_its_open_body_falls_short_claims_nothing_and_may_be_tried_again() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(2));
        let exec = send_exec(&rig.caller(me), 3, 2, "the line", Some("the body"));
        killed_while_reading(&rig, &short(exec.clone()));
        assert!(rig.calls_of("send-keys").is_empty());
        assert!(!rig.dir().join("sent-3").exists());
        assert!(!rig.dir().join("body-3").exists());
        passed(&run_open(&rig, &exec));
        assert_eq!(read(&rig.dir().join("body-3")), "the body");
        assert_eq!(read(&rig.state("typed")), "the line<Enter>");
        assert!(parts(&rig).is_empty(), "{:?}", parts(&rig));
    }

    #[test]
    fn a_send_with_an_empty_body_finishes_and_writes_it_while_standard_input_stays_open() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(2));
        let exec = send_exec(&rig.caller(me), 3, 2, "the line", Some(""));
        passed(&run_open(&rig, &exec));
        assert_eq!(read(&rig.dir().join("body-3")), "");
        assert_eq!(read(&rig.state("typed")), "the line<Enter>");
        assert!(parts(&rig).is_empty(), "{:?}", parts(&rig));
    }

    #[test]
    fn a_send_whose_body_falls_short_is_refused_types_nothing_and_may_be_tried_again() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(2));
        let exec = send_exec(&rig.caller(me), 3, 2, "the line", Some("the body"));
        let out = rig.run(&short(exec.clone()));
        assert_eq!(code(&out), 1, "{}", text(&out));
        assert!(rig.calls_of("send-keys").is_empty());
        assert!(!rig.dir().join("body-3").exists());
        assert!(!rig.dir().join("sent-3").exists());
        assert!(parts(&rig).is_empty(), "{:?}", parts(&rig));
        passed(&rig.run(&exec));
        assert_eq!(read(&rig.dir().join("body-3")), "the body");
    }

    #[test]
    fn a_send_with_no_body_whose_line_falls_short_is_refused_types_nothing_and_may_be_tried_again()
    {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(1));
        let exec = send_exec(&rig.caller(me), 2, 1, "Carry on.", None);
        for cut in [1, 3] {
            let mut cut_short = exec.clone();
            cut_short.stdin.truncate(exec.stdin.len() - cut);
            let out = rig.run(&cut_short);
            assert_eq!(code(&out), 1, "{}", text(&out));
            assert!(rig.calls_of("send-keys").is_empty());
            assert!(!rig.dir().join("sent-2").exists());
        }
        passed(&rig.run(&exec));
        assert_eq!(read(&rig.state("typed")), "Carry on.<Enter>");
    }

    #[test]
    fn a_send_with_no_body_and_bytes_after_its_line_is_refused() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(1));
        let mut exec = send_exec(&rig.caller(me), 2, 1, "Carry on.", None);
        exec.stdin.extend(b"more");
        exec.argv[LENGTH_AT] = exec.stdin.len().to_string();
        refused(&rig.run(&exec), 2);
        assert!(rig.calls_of("send-keys").is_empty());
        assert!(!rig.dir().join("sent-2").exists());
    }

    #[test]
    fn a_send_whose_length_ends_inside_its_line_is_refused() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&idle_after(2));
        let mut exec = send_exec(&rig.caller(me), 3, 2, "the line", Some("the body"));
        exec.argv[LENGTH_AT] = "4".into();
        refused(&rig.run(&exec), 2);
        assert!(rig.calls_of("send-keys").is_empty());
        assert!(!rig.dir().join("sent-3").exists());
        assert!(!rig.dir().join("body-3").exists());
    }

    #[test]
    fn a_prompt_or_a_send_whose_length_is_not_a_number_is_refused() {
        let rig = Rig::new();
        let me = launched(&rig);
        rig.journal(&[hook("SessionStart")]);
        let mut prompt = prompt_exec(&rig.caller(me), "the prompt");
        prompt.argv[LENGTH_AT] = "12x".into();
        refused(&rig.run(&prompt), 2);
        assert!(!rig.dir().join("prompted").exists());
        let mut send = send_exec(&rig.caller(me), 3, 2, "the line", Some("the body"));
        send.argv[LENGTH_AT] = "12x".into();
        refused(&rig.run(&send), 2);
        assert!(rig.calls_of("send-keys").is_empty());
    }

    #[test]
    fn a_length_that_is_not_a_number_is_refused() {
        let rig = Rig::new();
        let me = owner(MANUAL, 1);
        passed(&rig.fence(me));
        let mut exec = launch_exec(&rig.caller(me), &launch(Kind::Manual));
        exec.argv[LENGTH_AT] = "12x".into();
        refused(&rig.run(&exec), 2);
        assert!(rig.running().is_empty());
    }
}
