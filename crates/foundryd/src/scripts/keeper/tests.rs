use std::os::unix::fs::PermissionsExt as _;
use std::time::Instant;

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::scripts::manifest;
use crate::scripts::manifest::tests::example;

const LIMIT: Duration = Duration::from_secs(20);

const HANGS_WITH_A_CHILD: &str = "
import subprocess, os, time
child = subprocess.Popen(['sleep', '62.2847'])
with open(os.environ['HOME'] + '/pids.new', 'w') as out:
    out.write(f'{os.getppid()} {os.getpid()} {child.pid}')
os.rename(os.environ['HOME'] + '/pids.new', os.environ['HOME'] + '/pids')
time.sleep(62.2847)
";

pub(crate) fn foundryd() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("foundryd");
    assert!(path.exists(), "{} is not built", path.display());
    path
}

struct Rig {
    dir: TempDir,
}

impl Rig {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["temp", "home"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        Self { dir }
    }

    fn ask(&self, name: &str, code: &str) -> Ask {
        let folder = self.dir.path().join(name);
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("main.py"), code).unwrap();
        let mut manifest = example();
        manifest["run"] = json!(["python3", "main.py"]);
        Ask {
            folder,
            manifest: manifest::parse(manifest.to_string().as_bytes()).unwrap(),
            input: b"{\"contract\":1}".to_vec(),
            secrets: vec![("PREVIEW_KEY".into(), "very-secret-value".into())],
            machine: Machine {
                path: std::env::var_os("PATH"),
                home: Some(self.dir.path().join("home").into()),
                lang: None,
                temp: self.dir.path().join("temp"),
            },
            lock: lock_of(
                self.dir.path(),
                "previews",
                &RunId::new("you/shop", 7, 1).unwrap(),
            ),
        }
    }

    fn pids(&self) -> [i32; 3] {
        let file = self.dir.path().join("home/pids");
        let begun = Instant::now();
        while !file.exists() {
            assert!(begun.elapsed() < LIMIT, "the script did not start");
            thread::sleep(POLL);
        }
        let text = fs::read_to_string(file).unwrap();
        let pids: Vec<i32> = text.split(' ').map(|pid| pid.parse().unwrap()).collect();
        pids.try_into().unwrap()
    }
}

fn keeper() -> Keeper {
    Keeper {
        program: foundryd(),
    }
}

fn alive(pid: i32) -> bool {
    kill(Pid::from_raw(pid), None).is_ok()
}

fn goes_away(pid: i32) -> bool {
    let begun = Instant::now();
    while alive(pid) && begun.elapsed() < LIMIT {
        thread::sleep(POLL);
    }
    !alive(pid)
}

#[test]
fn a_kept_script_answers_as_one_run_directly_does_and_its_lock_goes() {
    let rig = Rig::new();
    let ask = rig.ask(
        "script",
        "import os, sys\n\
         print(sys.stdin.read(), os.environ['PREVIEW_KEY'], file=sys.stderr)\n\
         print('{\"badge\":{\"text\":\"Built\",\"tone\":\"good\"}}')\n",
    );
    let ran = keeper().start(&ask, &AtomicBool::new(false));
    assert_eq!(ran.answer.unwrap().badge.unwrap().unwrap().text, "Built");
    assert!(ran.log.contains("{\"contract\":1}"), "{}", ran.log);
    assert!(!ran.log.contains("very-secret-value"), "{}", ran.log);
    assert!(!ask.lock.exists());
    let locks = fs::metadata(ask.lock.parent().unwrap()).unwrap();
    assert_eq!(locks.permissions().mode() & 0o777, 0o700);
}

#[test]
fn a_keeper_that_is_told_to_stop_ends_the_script_and_its_child() {
    let rig = Rig::new();
    let ask = rig.ask("script", HANGS_WITH_A_CHILD);
    let stop = AtomicBool::new(false);
    let ran = thread::scope(|scope| {
        let started = scope.spawn(|| keeper().start(&ask, &stop));
        rig.pids();
        stop.store(true, Ordering::SeqCst);
        started.join().unwrap()
    });
    assert_eq!(ran.answer, Err(Failure::Stopped));
    assert!(rig.pids().into_iter().all(goes_away));
}

#[test]
fn a_keeper_that_is_killed_alone_ends_the_script_too() {
    let rig = Rig::new();
    let ask = rig.ask("script", HANGS_WITH_A_CHILD);
    let stop = AtomicBool::new(false);
    let ran = thread::scope(|scope| {
        let started = scope.spawn(|| keeper().start(&ask, &stop));
        let [kept_by, ..] = rig.pids();
        kill(Pid::from_raw(kept_by), Signal::SIGKILL).unwrap();
        started.join().unwrap()
    });
    assert_eq!(ran.answer, Err(Failure::KeeperEnded));
    assert!(rig.pids().into_iter().all(goes_away));
}

#[test]
fn the_next_start_waits_until_the_script_of_a_lost_daemon_is_gone() {
    let rig = Rig::new();
    let lost = rig.ask("lost", HANGS_WITH_A_CHILD);
    let (mut first, _said) = keeper().spawned(&lost).unwrap();
    let old = rig.pids();
    let next = rig.ask(
        "next",
        &format!(
            "import os, json\n\
             left = []\n\
             for pid in {:?}:\n\
             \x20   try:\n\
             \x20       os.kill(pid, 0)\n\
             \x20       left.append(pid)\n\
             \x20   except OSError:\n\
             \x20       pass\n\
             print(json.dumps({{'message': f'left {{left}}'}}))\n",
            &old[1..]
        ),
    );
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let started = scope.spawn(|| keeper().start(&next, &stop));
        thread::sleep(Duration::from_millis(500));
        assert!(!started.is_finished(), "two starts of one run at once");
        drop(first.stdin.take());
        let ran = started.join().unwrap();
        assert_eq!(ran.answer.unwrap().message.as_deref(), Some("left []"));
    });
    first.wait().unwrap();
}

#[test]
fn a_start_that_waits_for_its_turn_can_be_stopped() {
    let rig = Rig::new();
    let ask = rig.ask("script", "print('{}')");
    private_folder::make(ask.lock.parent().unwrap()).unwrap();
    let stop = AtomicBool::new(false);
    let held = locked(&ask.lock, &stop).unwrap().unwrap();
    thread::scope(|scope| {
        let started = scope.spawn(|| keeper().start(&ask, &stop));
        thread::sleep(Duration::from_millis(200));
        stop.store(true, Ordering::SeqCst);
        assert_eq!(started.join().unwrap().answer, Err(Failure::Stopped));
    });
    drop(held);
}

#[test]
fn a_child_a_script_left_running_when_it_answered_is_gone_before_the_start_ends() {
    let rig = Rig::new();
    let ask = rig.ask(
        "script",
        "import subprocess, os\n\
         quiet = subprocess.DEVNULL\n\
         child = subprocess.Popen(['sleep', '61.2847'], stdin=quiet, stdout=quiet, stderr=quiet)\n\
         with open(os.environ['HOME'] + '/pids', 'w') as out:\n\
         \x20   out.write(f'{os.getppid()} {os.getpid()} {child.pid}')\n\
         print('{\"badge\":{\"text\":\"Built\",\"tone\":\"good\"}}')\n",
    );
    let ran = keeper().start(&ask, &AtomicBool::new(false));
    let [_, _, child] = rig.pids();
    let left = alive(child);
    if left {
        kill(Pid::from_raw(child), Signal::SIGKILL).unwrap();
    }
    assert!(!left, "the child outlived the start");
    assert_eq!(ran.answer.unwrap().badge.unwrap().unwrap().text, "Built");
}
