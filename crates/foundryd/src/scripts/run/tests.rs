use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::time::Instant;

use nix::sys::signal::kill;
use nix::unistd::Pid;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::clock::{FakeClock, SystemClock};
use crate::public_event::CONTRACT;
use crate::scripts::input::{Input, Press, PressedRun, Settings};
use crate::scripts::manifest;
use crate::scripts::manifest::tests::example;

struct Rig {
    dir: TempDir,
    manifest: Value,
    secrets: Vec<(String, String)>,
    stop: AtomicBool,
}

impl Rig {
    fn new(code: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["script", "temp", "home"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        fs::write(dir.path().join("script/main.py"), code).unwrap();
        let mut manifest = example();
        manifest["run"] = json!(["python3", "main.py"]);
        Self {
            dir,
            manifest,
            secrets: Vec::new(),
            stop: AtomicBool::new(false),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn machine(&self) -> Machine {
        Machine {
            path: std::env::var_os("PATH"),
            home: Some(self.path("home").into()),
            lang: Some("C.UTF-8".into()),
            temp: self.path("temp"),
        }
    }

    fn run_on(&self, clock: &dyn Clock) -> Ran {
        let manifest = manifest::parse(self.manifest.to_string().as_bytes()).unwrap();
        run(&Start {
            folder: &self.dir.path().join("script"),
            manifest: &manifest,
            input: &pressed().bytes(),
            secrets: &self.secrets,
            machine: &self.machine(),
            clock,
            stop: &self.stop,
        })
    }

    fn run(&self) -> Ran {
        self.run_on(&SystemClock)
    }

    fn temp_is_empty(&self) -> bool {
        fs::read_dir(self.path("temp")).unwrap().next().is_none()
    }
}

fn pressed() -> Input {
    Input::Press {
        contract: CONTRACT,
        action: Press {
            id: "rebuild".into(),
            press: "press-1".into(),
        },
        run: PressedRun {
            id: "run-1".into(),
            project: "shop".into(),
            repo: "you/shop".into(),
            issue: "ISS-123".into(),
            pull_request: None,
            head: None,
            link: "https://foundry.example/runs/run-1".into(),
        },
        settings: Settings::from([("days".to_owned(), json!(7))]),
    }
}

fn failure(code: &str) -> Failure {
    let rig = Rig::new(code);
    let failure = rig.run().answer.unwrap_err();
    assert!(rig.temp_is_empty());
    failure
}

fn pid_in(file: &Path) -> i32 {
    let begun = Instant::now();
    while begun.elapsed() < Duration::from_secs(20) {
        if let Some(pid) = fs::read_to_string(file)
            .ok()
            .and_then(|text| text.strip_suffix('\n')?.parse().ok())
        {
            return pid;
        }
        thread::sleep(POLL);
    }
    panic!("no pid in {}", file.display());
}

fn is_alive(pid: i32) -> bool {
    kill(Pid::from_raw(pid), None).is_ok()
}

fn goes_away(pid: i32) -> bool {
    let begun = Instant::now();
    while is_alive(pid) && begun.elapsed() < Duration::from_secs(5) {
        thread::sleep(POLL);
    }
    !is_alive(pid)
}

const CHILD: &str = "
import subprocess, sys, os, time
child = subprocess.Popen(['sleep', '61.2846'])
with open('child', 'w') as out:
    out.write(f'{child.pid}\\n')
";

#[test]
fn a_script_gets_its_input_in_its_own_folder_with_its_arguments() {
    let mut rig = Rig::new(
        "import json, os, sys\n\
         print(json.dumps([sys.argv[1:], os.getcwd(), sys.stdin.read()]), file=sys.stderr)\n",
    );
    rig.manifest["run"] = json!(["python3", "main.py", "$HOME; echo", "two words"]);
    let ran = rig.run();
    assert_eq!(ran.answer, Ok(Answer::default()));
    let (args, folder, input): (Vec<String>, PathBuf, String) =
        serde_json::from_str(&ran.log).unwrap();
    assert_eq!(args, ["$HOME; echo", "two words"]);
    assert_eq!(folder, rig.path("script"));
    assert_eq!(
        serde_json::from_str::<Value>(&input).unwrap(),
        serde_json::to_value(pressed()).unwrap()
    );
}

#[test]
fn a_command_with_a_slash_is_the_file_in_the_scripts_folder() {
    let mut rig = Rig::new("#!/usr/bin/env python3\nprint('{\"message\":\"mine\"}')\n");
    let main = rig.path("script/main.py");
    fs::set_permissions(&main, fs::Permissions::from_mode(0o755)).unwrap();
    rig.manifest["run"] = json!(["./main.py"]);
    assert_eq!(rig.run().answer.unwrap().message.as_deref(), Some("mine"));
}

#[test]
fn a_script_sees_only_its_own_environment_and_its_temporary_folder_goes() {
    let mut rig = Rig::new(
        "import json, os, stat, sys\n\
         folder = os.environ['TMPDIR']\n\
         mode = stat.S_IMODE(os.stat(folder).st_mode)\n\
         os.makedirs(folder + '/kept/closed')\n\
         os.chmod(folder + '/kept/closed', 0)\n\
         print(json.dumps([dict(os.environ), mode]), file=sys.stderr)\n",
    );
    rig.secrets = vec![
        ("PREVIEW_KEY".into(), "".into()),
        ("HOME".into(), "/not-home".into()),
    ];
    let (mut env, mode): (BTreeMap<String, String>, u32) =
        serde_json::from_str(&rig.run().log).unwrap();
    env.remove("__CF_USER_TEXT_ENCODING");
    let temp = PathBuf::from(env.remove("TMPDIR").unwrap());
    assert_eq!((temp.parent(), mode), (Some(&*rig.path("temp")), 0o700));
    assert!(rig.temp_is_empty());
    let expected = [
        ("HOME", rig.path("home").to_str().unwrap().to_owned()),
        ("LANG", "C.UTF-8".to_owned()),
        ("PATH", std::env::var("PATH").unwrap()),
        ("PREVIEW_KEY", String::new()),
    ]
    .map(|(name, value)| (name.to_owned(), value));
    assert_eq!(env, BTreeMap::from(expected));
}

#[test]
fn a_whole_answer_is_read_from_what_a_script_printed() {
    let ran = Rig::new(
        "import sys\n\
         print('building', file=sys.stderr)\n\
         print('{\"badge\":null,\"facts\":[],\"message\":\"Built\"}')\n",
    )
    .run();
    assert_eq!(
        ran.answer,
        Ok(Answer {
            badge: Some(None),
            facts: Some(Vec::new()),
            message: Some("Built".into()),
        })
    );
    assert_eq!(ran.log, "building\n");
}

#[test]
fn another_exit_is_a_failure_whatever_was_printed() {
    let other = failure("print('{}', flush=True)\nraise SystemExit(3)\n");
    assert_eq!(other, Failure::Exited(Some(3)));
    assert_eq!(other.to_string(), "it exited with 3");
    let signalled = failure("import os\nos.kill(os.getpid(), 9)\n");
    assert_eq!(signalled, Failure::Exited(None));
    assert_eq!(signalled.to_string(), "a signal ended it");
}

#[test]
fn output_of_64_kib_is_read_and_a_byte_more_is_a_failure() {
    let printed = |bytes: usize| {
        format!(
            "import sys\nsys.stdout.write('{{}}' + ' ' * {})\n",
            bytes - 2
        )
    };
    let rig = Rig::new(&printed(64 * 1024));
    assert_eq!(rig.run().answer, Ok(Answer::default()));
    let over = failure(&printed(64 * 1024 + 1));
    assert_eq!(over, Failure::TooLong);
    assert_eq!(over.to_string(), "its output was over 64 KiB");
}

#[test]
fn a_script_that_never_stops_printing_is_stopped_at_the_limit() {
    let begun = Instant::now();
    assert_eq!(
        failure("while True:\n    print('x' * 100)\n"),
        Failure::TooLong
    );
    assert!(begun.elapsed() < Duration::from_secs(30));
}

#[test]
fn output_that_does_not_parse_and_an_answer_past_a_limit_are_failures() {
    let words = failure("print('ready')\n");
    assert_eq!(words, Failure::NotAnObject);
    assert_eq!(words.to_string(), "its output is not one JSON object");
    let long = failure("print('{\"message\":\"' + 'x' * 201 + '\"}')\n");
    assert_eq!(
        long,
        Failure::Broken(vec![
            "message: must be text of at most 200 characters".into()
        ])
    );
    assert_eq!(long.to_string(), "its answer breaks a rule");
}

#[test]
fn a_command_that_is_not_there_could_not_be_started_and_its_log_says_why() {
    let mut rig = Rig::new("");
    rig.manifest["run"] = json!(["no-such-command-2846"]);
    let ran = rig.run();
    let failure = ran.answer.unwrap_err();
    assert_eq!(failure, Failure::NotStarted);
    assert_eq!(failure.to_string(), "it could not be started");
    assert!(ran.log.contains("No such file"), "{}", ran.log);
    assert!(rig.temp_is_empty());
}

#[test]
fn no_answer_within_its_minutes_is_a_failure_and_its_whole_group_goes() {
    let mut rig = Rig::new(&format!(
        "{CHILD}print('{{}}', flush=True)\ntime.sleep(61)\n"
    ));
    rig.manifest["minutes"] = json!(2);
    let clock = FakeClock::new();
    let child = rig.path("script/child");
    let ran = thread::scope(|scope| {
        let running = scope.spawn(|| rig.run_on(&clock));
        let pid = pid_in(&child);
        clock.advance(Duration::from_secs(2 * 60) - Duration::from_millis(1));
        thread::sleep(Duration::from_millis(300));
        assert!(!running.is_finished());
        assert!(is_alive(pid));
        clock.advance(Duration::from_millis(1));
        running.join().unwrap()
    });
    let failure = ran.answer.unwrap_err();
    assert_eq!(failure, Failure::NoAnswer(2));
    assert_eq!(failure.to_string(), "no answer in 2 minutes");
    assert_eq!(Failure::NoAnswer(1).to_string(), "no answer in 1 minute");
    assert!(goes_away(pid_in(&child)));
    assert!(rig.temp_is_empty());
}

#[test]
fn a_child_a_script_left_behind_is_gone_however_the_script_ended() {
    for (end, answered) in [
        ("sys.exit(1)", false),
        ("print('ready')", false),
        ("print('x' * 70000)", false),
        ("print('{\"message\":\"' + 'x' * 201 + '\"}')", false),
        ("print('{}')", true),
    ] {
        let rig = Rig::new(&format!("{CHILD}{end}\n"));
        let begun = Instant::now();
        let ran = rig.run();
        assert_eq!(ran.answer.is_ok(), answered, "{end}: {ran:?}");
        assert!(goes_away(pid_in(&rig.path("script/child"))), "{end}");
        assert!(begun.elapsed() < Duration::from_secs(30), "{end}");
        assert!(rig.temp_is_empty());
    }
}

#[test]
fn a_child_that_left_the_group_does_not_hold_the_answer_up() {
    let rig = Rig::new(&format!(
        "{}print('{{\"message\":\"done\"}}')\n",
        CHILD.replace("'61.2846']", "'61.2847'], start_new_session=True")
    ));
    let begun = Instant::now();
    let ran = rig.run();
    let pid = pid_in(&rig.path("script/child"));
    let was_alive = is_alive(pid);
    let _ = kill(Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
    assert_eq!(ran.answer.unwrap().message.as_deref(), Some("done"));
    assert!(was_alive);
    assert!(begun.elapsed() < Duration::from_secs(30));
}

#[test]
fn a_script_told_to_stop_is_stopped_with_its_group() {
    let rig = Rig::new(&format!("{CHILD}time.sleep(61)\n"));
    let child = rig.path("script/child");
    let ran = thread::scope(|scope| {
        let running = scope.spawn(|| rig.run());
        pid_in(&child);
        rig.stop.store(true, Ordering::Relaxed);
        running.join().unwrap()
    });
    let failure = ran.answer.unwrap_err();
    assert_eq!(failure, Failure::Stopped);
    assert_eq!(failure.to_string(), "it was stopped");
    assert!(goes_away(pid_in(&child)));
    assert!(rig.temp_is_empty());
}

#[test]
fn the_values_of_its_secrets_are_hidden_in_its_log_and_its_answer() {
    let secret = "unique-run-secret-mark";
    let mut rig = Rig::new(
        "import json, os, sys\n\
         key = os.environ['PREVIEW_KEY']\n\
         print('key is ' + key, file=sys.stderr)\n\
         print(json.dumps({'message': 'used ' + key}))\n",
    );
    rig.secrets = vec![("PREVIEW_KEY".into(), secret.into())];
    let ran = rig.run();
    assert!(
        ran.log.starts_with("key is ") && !ran.log.contains(secret),
        "{}",
        ran.log
    );
    let message = ran.answer.unwrap().message.unwrap();
    assert!(
        message.starts_with("used ") && !message.contains(secret),
        "{message}"
    );
}

#[test]
fn a_log_is_its_last_64_kib() {
    let ran = Rig::new(
        "import sys\n\
         sys.stderr.write('first' + 'x' * 200000 + 'é' * 10 + 'last')\n",
    )
    .run();
    assert_eq!(ran.log.len(), 64 * 1024);
    assert!(
        ran.log.ends_with("xéééééééééélast"),
        "{}",
        &ran.log[ran.log.len() - 40..]
    );
}

#[test]
fn a_log_that_is_cut_shows_no_part_of_a_secret() {
    let secret = "0123456789".repeat(6);
    let hider = Hider::from_values(std::slice::from_ref(&secret));
    for shift in 0..secret.len() {
        let mut log = Heard::default();
        log.last(secret.repeat(LOG_HEARD / secret.len() + 2).as_bytes());
        log.last(&b"."[..].repeat(shift));
        let shown = hidden_log(&log.bytes, log.cut, &hider, std::slice::from_ref(&secret));
        assert!(
            log.cut && !shown.contains(|c: char| c.is_ascii_digit()),
            "{shift}"
        );
    }
}
