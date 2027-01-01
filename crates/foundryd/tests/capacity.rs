#[path = "../src/test_env.rs"]
mod test_env;

use std::fs::{self, File};
use std::io::Read as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use foundryd::capacity;
use nix::libc;
use nix::pty::openpty;
use nix::sys::signal::{Signal, kill};
use nix::unistd::{Pid, setsid};
use tempfile::TempDir;

const GB: u64 = 1 << 30;
const LONG: Duration = Duration::from_secs(60);
const SILENT: Duration = Duration::from_secs(5);

const COMPILER: &str = r#"#!/bin/bash
echo "starts $WHO" >> "$BENCH/log"
echo "${FOUNDRY_HOLD_SCORE:-0}" > "$BENCH/$WHO.score"
echo "$USES" > "$FOUNDRY_HOLD_MACHINE/used.$$"
echo $$ > "$BENCH/$WHO.new" && mv "$BENCH/$WHO.new" "$BENCH/$WHO.pid"
trap 'echo "told $WHO" >> "$BENCH/log"; trap - TERM; kill -TERM $$' TERM
while [ -d "$BENCH" ] && [ ! -e "$BENCH/$WHO.go" ]; do sleep 0.02; done
echo "ends $WHO" >> "$BENCH/log"
echo "out $*"
echo "err $WHO" >&2
exit "${CODE:-0}"
"#;

struct Bench {
    root: TempDir,
}

struct Compile {
    who: String,
    wrapper: Child,
}

impl Drop for Compile {
    fn drop(&mut self) {
        let _ = self.wrapper.kill();
        let _ = self.wrapper.wait();
    }
}

impl Compile {
    fn signal(&self, signal: Signal) {
        send(self.wrapper.id(), signal);
    }

    fn output(mut self) -> Output {
        let (mut out, mut err) = (self.wrapper.stdout.take(), self.wrapper.stderr.take());
        let status = self.wrapper.wait().unwrap();
        let read = |from: &mut dyn std::io::Read| {
            let mut bytes = Vec::new();
            from.read_to_end(&mut bytes).unwrap();
            bytes
        };
        Output {
            status,
            stdout: read(out.as_mut().unwrap()),
            stderr: read(err.as_mut().unwrap()),
        }
    }
}

fn send(process: u32, signal: Signal) {
    kill(Pid::from_raw(i32::try_from(process).unwrap()), signal).unwrap();
}

fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let started = Instant::now();
    while !is_so() {
        assert!(started.elapsed() < LONG, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn program(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn through(script: &str, command: &Command) -> Command {
    let mut shell = Command::new("bash");
    shell
        .args(["-c", script])
        .arg(command.get_program())
        .args(command.get_args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => shell.env(name, value),
            None => shell.env_remove(name),
        };
    }
    if let Some(folder) = command.get_current_dir() {
        shell.current_dir(folder);
    }
    shell
}

fn without_a_terminal(command: &mut Command) -> &mut Command {
    // SAFETY: between fork and exec the closure makes one system call, which is safe there.
    unsafe {
        command.pre_exec(|| {
            setsid()?;
            Ok(())
        })
    }
}

fn on_the_terminal_of_its_input(command: &mut Command) -> &mut Command {
    let command = without_a_terminal(command);
    // SAFETY: between fork and exec the closure makes one system call, which takes a number and
    // touches no memory of ours.
    unsafe {
        command.pre_exec(|| {
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

impl Bench {
    fn new() -> Self {
        let bench = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for folder in ["home", "machine", "bench", "notes", "crate"] {
            fs::create_dir(bench.path(folder)).unwrap();
        }
        symlink(env!("CARGO_BIN_EXE_foundryd"), bench.path("foundry-hold")).unwrap();
        program(&bench.path("rustc"), COMPILER);
        fs::write(bench.path("crate/lib.rs"), "").unwrap();
        bench.machine("total", 32 * GB);
        bench.machine("available", 32 * GB);
        bench
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn queue(&self) -> PathBuf {
        self.path("home/cache/capacity/v1")
    }

    fn machine(&self, name: &str, bytes: u64) {
        let beside = self.path("machine/new");
        fs::write(&beside, bytes.to_string()).unwrap();
        fs::rename(beside, self.path("machine").join(name)).unwrap();
    }

    fn environment<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        for name in [
            "FOUNDRY_PLACE",
            "FOUNDRY_PLACE_SINCE",
            "FOUNDRY_PROJECT",
            "FOUNDRY_HOLD_DIR",
            "FOUNDRY_HOLD_SCORE",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
        ] {
            command.env_remove(name);
        }
        command
            .env("FOUNDRY_HOME", self.path("home"))
            .env("FOUNDRY_HOLD_MACHINE", self.path("machine"))
    }

    fn wrapper(&self, who: &str, arguments: &[&str]) -> Command {
        let mut command = Command::new(self.path("foundry-hold"));
        self.environment(&mut command)
            .args(arguments)
            .current_dir(self.path("crate"))
            .env("CARGO_MANIFEST_DIR", self.path("crate"))
            .env("BENCH", self.path("bench"))
            .env("WHO", who)
            .env("USES", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn compiler(&self) -> String {
        self.path("rustc").to_str().unwrap().to_owned()
    }

    fn compile(&self, who: &str) -> Command {
        self.wrapper(who, &[&self.compiler(), "--crate-name", who, "lib.rs"])
    }

    fn start(&self, command: &mut Command) -> Compile {
        let who = command
            .get_envs()
            .find(|(name, _)| *name == "WHO")
            .and_then(|(_, value)| value?.to_str())
            .unwrap()
            .to_owned();
        let _ = fs::remove_file(self.path("bench").join(format!("{who}.pid")));
        let _ = fs::remove_file(self.path("bench").join(format!("{who}.go")));
        let wrapper = command.spawn().unwrap();
        Compile { who, wrapper }
    }

    fn running(&self, command: &mut Command) -> Compile {
        let compile = self.start(command);
        self.until_runs(&compile);
        compile
    }

    fn waiting(&self, command: &mut Command) -> Compile {
        let compile = self.start(command);
        until("a compile waits", || {
            self.shows(|line| line.starts_with("waits") && line.contains(&compile.who))
        });
        compile
    }

    fn runs(&self, compile: &Compile) -> bool {
        self.pid_file(compile).exists()
    }

    fn pid_file(&self, compile: &Compile) -> PathBuf {
        self.path("bench").join(format!("{}.pid", compile.who))
    }

    fn until_runs(&self, compile: &Compile) {
        until("a compile runs", || self.runs(compile));
    }

    fn compiler_of(&self, compile: &Compile) -> u32 {
        fs::read_to_string(self.pid_file(compile))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    fn uses(&self, compile: &Compile, bytes: u64) {
        self.machine(&format!("used.{}", self.compiler_of(compile)), bytes);
    }

    fn let_end(&self, who: &str) {
        fs::write(self.path("bench").join(format!("{who}.go")), "").unwrap();
    }

    fn end(&self, compile: Compile) -> Output {
        self.let_end(&compile.who);
        compile.output()
    }

    fn teach(&self, who: &str, gigabytes: u64) {
        let bytes = gigabytes * GB;
        let compile = self.running(self.compile(who).env("USES", bytes.to_string()));
        self.until_it_shows(who, &format!("uses {gigabytes}.0 GB"));
        assert!(self.end(compile).status.success());
    }

    fn until_it_shows(&self, who: &str, what: &str) {
        until(what, || {
            self.shows(|line| line.contains(who) && line.contains(what))
        });
    }

    fn shows(&self, is_it: impl Fn(&str) -> bool) -> bool {
        self.report().lines().any(is_it)
    }

    fn report(&self) -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_foundryd"));
        let output = self
            .environment(&mut command)
            .arg("capacity")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        text(&output.stdout)
    }

    fn log(&self) -> Vec<String> {
        fs::read_to_string(self.path("bench/log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn stays_waiting(&self, compile: &Compile, time: Duration) {
        let started = Instant::now();
        while started.elapsed() < time {
            assert!(
                !self.runs(compile),
                "{} ran: {}",
                compile.who,
                self.report()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

mod passes_on {
    use super::*;

    #[test]
    fn output_arguments_and_exit_code_come_through() {
        let bench = Bench::new();
        let mut command = bench.compile("acme");
        command.args(["-C", "a b", ""]).env("CODE", "37");
        let output = bench.end(bench.running(&mut command));
        assert_eq!(output.status.code(), Some(37));
        assert_eq!(
            text(&output.stdout),
            "out --crate-name acme lib.rs -C a b \n"
        );
        assert_eq!(text(&output.stderr), "err acme\n");
        assert_eq!(bench.log(), ["starts acme", "ends acme"]);
    }

    #[test]
    fn a_signal_reaches_the_compiler_and_ends_the_wrapper_the_same_way() {
        let bench = Bench::new();
        let told = bench.running(&mut bench.compile("told"));
        std::thread::sleep(Duration::from_millis(500));
        told.signal(Signal::SIGTERM);
        let status = told.output().status;
        assert_eq!(status.signal(), Some(Signal::SIGTERM as i32));
        assert_eq!(bench.log(), ["starts told", "told told"]);

        let killed = bench.running(&mut bench.compile("killed"));
        send(bench.compiler_of(&killed), Signal::SIGKILL);
        let status = killed.output().status;
        assert_eq!(status.signal(), Some(Signal::SIGKILL as i32));
    }

    #[test]
    fn a_signal_the_wrapper_was_started_ignoring_ends_neither() {
        let bench = Bench::new();
        let compile = bench.running(&mut through(
            "trap '' HUP INT QUIT; exec \"$0\" \"$@\"",
            &bench.compile("acme"),
        ));
        std::thread::sleep(Duration::from_millis(500));
        for signal in [Signal::SIGHUP, Signal::SIGINT, Signal::SIGQUIT] {
            compile.signal(signal);
            send(bench.compiler_of(&compile), signal);
        }
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(bench.end(compile).status.code(), Some(0));
        assert_eq!(bench.log(), ["starts acme", "ends acme"]);
    }

    #[test]
    fn a_compiler_that_cannot_be_started_is_said_once_with_the_shells_code() {
        let bench = Bench::new();
        fs::write(bench.path("plain"), "").unwrap();
        for (name, code) in [("missing", 127), ("plain", 126)] {
            let compiler = bench.path(name).to_str().unwrap().to_owned();
            for arguments in [&[&*compiler, "lib.rs"][..], &[&*compiler, "-vV"][..]] {
                let output = bench.wrapper("acme", arguments).output().unwrap();
                assert_eq!(output.status.code(), Some(code), "{arguments:?}");
                assert_eq!(text(&output.stderr).lines().count(), 1, "{arguments:?}");
            }
        }
        assert_eq!(bench.report(), "No compile runs or waits\n");
    }

    #[test]
    fn a_compile_runs_as_itself_when_no_process_can_be_started_for_it() {
        let bench = Bench::new();
        let wrapper = bench.wrapper("acme", &["/bin/echo", "lib.rs"]);
        let mut limited = through("ulimit -u 1 && exec \"$0\" \"$@\"", &wrapper);
        let output = limited.output().unwrap();
        assert_eq!(text(&output.stderr), "");
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(text(&output.stdout), "lib.rs\n");
        assert_eq!(bench.report(), "No compile runs or waits\n");
    }

    #[test]
    fn no_command_is_a_usage_error_and_the_binarys_own_name_changes_nothing() {
        let bench = Bench::new();
        let output = bench.wrapper("acme", &[]).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(text(&output.stderr).starts_with("foundry-hold: "));

        let output = Command::new(env!("CARGO_BIN_EXE_foundryd"))
            .arg("--version")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(text(&output.stdout).starts_with("foundryd "));
        let output = Command::new(env!("CARGO_BIN_EXE_foundryd"))
            .args([&bench.compiler(), "lib.rs"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(bench.log().is_empty());
    }
}

mod what_waits {
    use super::*;

    #[test]
    fn only_a_local_crate_that_is_no_build_script_waits() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let compiler = bench.compiler();
        let at_once: [&[&str]; 4] = [
            &[&compiler, "-vV"],
            &[&compiler, "-", "--crate-name", "___", "--print=cfg"],
            &[
                &compiler,
                "--crate-name",
                "build_script_build",
                "--crate-type",
                "bin",
                "lib.rs",
            ],
            &[&compiler, "--crate-name", "serde", "lib.rs"],
        ];
        for (number, arguments) in at_once.into_iter().enumerate() {
            let who = format!("once{number}");
            let mut command = bench.wrapper(&who, arguments);
            if arguments.contains(&"serde") {
                let home = bench.path("cargo");
                let manifest = home.join("registry/src/index/serde-1.0.0");
                fs::create_dir_all(&manifest).unwrap();
                command
                    .env("CARGO_HOME", &home)
                    .env("CARGO_MANIFEST_DIR", manifest);
            }
            let compile = bench.running(&mut command);
            assert!(bench.end(compile).status.success());
        }

        let driver = bench.path("clippy-driver");
        fs::copy(bench.path("rustc"), &driver).unwrap();
        let clippy = bench.waiting(&mut bench.wrapper(
            "clippy",
            &[
                driver.to_str().unwrap(),
                "rustc",
                "--crate-name",
                "clippy",
                "lib.rs",
            ],
        ));
        assert!(!bench.runs(&clippy));
        bench.end(first);
        bench.until_runs(&clippy);
        assert!(text(&bench.end(clippy).stdout).starts_with("out rustc --crate-name clippy"));
    }
}

mod turns {
    use super::*;

    #[test]
    fn two_that_start_at_the_same_moment_and_do_not_fit_run_in_turn() {
        let bench = Bench::new();
        let both = [
            bench.start(&mut bench.compile("one")),
            bench.start(&mut bench.compile("two")),
        ];
        until("one of them runs", || {
            both.iter().any(|compile| bench.runs(compile))
        });
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(bench.log().len(), 1, "{:?}", bench.log());
        for who in ["one", "two"] {
            bench.let_end(who);
        }
        for compile in both {
            assert!(compile.output().status.success());
        }
        let log = bench.log();
        let order = |first: &str, second: &str| {
            [
                format!("starts {first}"),
                format!("ends {first}"),
                format!("starts {second}"),
                format!("ends {second}"),
            ]
        };
        assert!(
            log == order("one", "two") || log == order("two", "one"),
            "{log:?}"
        );
    }

    #[test]
    fn two_that_fit_run_together() {
        let bench = Bench::new();
        bench.teach("one", 10);
        bench.teach("two", 10);
        let one = bench.running(&mut bench.compile("one"));
        let two = bench.running(&mut bench.compile("two"));
        assert!(bench.shows(|line| line.starts_with("runs") && line.contains("one")));
        assert!(bench.end(one).status.success());
        assert!(bench.end(two).status.success());
    }

    #[test]
    fn a_person_goes_before_a_gate_and_the_oldest_of_a_class_first() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let placed = [
            ("none", None, "1"),
            ("young", Some("other"), "9"),
            ("old", Some("other"), "5"),
            ("gate", Some("gate"), "7"),
            ("person", Some("person"), "8"),
        ];
        let waiting: Vec<Compile> = placed
            .iter()
            .map(|(who, place, since)| {
                let mut command = bench.compile(who);
                if let Some(place) = place {
                    command
                        .env("FOUNDRY_PLACE", place)
                        .env("FOUNDRY_PLACE_SINCE", since);
                }
                bench.let_end(who);
                let compile = bench.waiting(&mut command);
                bench.let_end(who);
                compile
            })
            .collect();
        bench.end(first);
        for compile in waiting {
            assert!(compile.output().status.success());
        }
        let started: Vec<String> = bench
            .log()
            .iter()
            .filter_map(|line| line.strip_prefix("starts ").map(str::to_owned))
            .collect();
        assert_eq!(started, ["first", "person", "gate", "old", "young", "none"]);
    }

    #[test]
    fn only_a_compile_no_person_started_has_its_score_raised() {
        let bench = Bench::new();
        for (who, place, score) in [
            ("person", Some("person"), "0"),
            ("gate", Some("gate"), "1000"),
            ("other", Some("other"), "1000"),
            ("none", None, "1000"),
        ] {
            let mut command = bench.compile(who);
            if let Some(place) = place {
                command.env("FOUNDRY_PLACE", place);
            }
            let compile = bench.running(&mut command);
            bench.end(compile);
            let found = fs::read_to_string(bench.path(&format!("bench/{who}.score"))).unwrap();
            assert_eq!(found.trim(), score, "{who}");
        }
    }
}

mod ends {
    use super::*;

    #[test]
    fn a_wrapper_killed_alone_keeps_its_compiler_counted() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        first.signal(Signal::SIGKILL);
        let second = bench.waiting(&mut bench.compile("second"));
        bench.stays_waiting(&second, SILENT + Duration::from_secs(2));
        assert!(bench.shows(|line| line.contains("first") && line.contains("suspended")));
        bench.let_end("first");
        bench.until_runs(&second);
        assert!(bench.end(second).status.success());
    }

    #[test]
    fn a_killed_waiter_holds_nobody_up() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let killed = bench.waiting(&mut bench.compile("killed"));
        let third = bench.waiting(&mut bench.compile("third"));
        killed.signal(Signal::SIGKILL);
        bench.end(first);
        bench.until_runs(&third);
        assert!(bench.end(third).status.success());
        assert!(!bench.runs(&killed));
    }

    #[test]
    fn a_suspended_waiter_holds_nobody_up_and_takes_its_turn_when_it_wakes() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let asleep = bench.waiting(&mut bench.compile("asleep"));
        let third = bench.waiting(&mut bench.compile("third"));
        asleep.signal(Signal::SIGSTOP);
        bench.end(first);
        bench.until_runs(&third);
        assert!(bench.shows(|line| line.contains("asleep") && line.contains("suspended")));
        asleep.signal(Signal::SIGCONT);
        assert!(bench.end(third).status.success());
        bench.until_runs(&asleep);
        assert!(bench.end(asleep).status.success());
    }

    #[test]
    fn a_waiter_whose_cargo_has_gone_leaves_without_compiling() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let mut command = through("\"$0\" \"$@\" & wait", &bench.compile("orphan"));
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let orphan = bench.waiting(&mut command);
        orphan.signal(Signal::SIGKILL);
        until("the orphan leaves", || {
            !bench.shows(|line| line.contains("orphan"))
        });
        bench.end(first);
        assert_eq!(bench.log(), ["starts first", "ends first"]);
    }

    #[test]
    fn the_lock_lasts_through_a_real_linker() {
        let bench = Bench::new();
        let linker = bench.path("linker");
        program(
            &linker,
            "#!/bin/bash\necho $$ > \"$BENCH/$WHO.pid\"\n\
             while [ -d \"$BENCH\" ] && [ ! -e \"$BENCH/$WHO.go\" ]; do sleep 0.02; done\n\
             exec cc \"$@\"\n",
        );
        fs::write(bench.path("crate/main.rs"), "fn main() {}\n").unwrap();
        let compiler = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
        let linked = bench.path("bench/linked");
        let linker = format!("linker={}", linker.display());
        let arguments = [
            &*compiler,
            "--crate-name",
            "linked",
            "main.rs",
            "-C",
            &linker,
            "-o",
            linked.to_str().unwrap(),
        ];
        let first = bench.running(&mut bench.wrapper("linked", &arguments));
        first.signal(Signal::SIGKILL);
        let second = bench.waiting(&mut bench.compile("second"));
        bench.stays_waiting(&second, SILENT + Duration::from_secs(2));
        bench.let_end("linked");
        bench.until_runs(&second);
        assert!(bench.end(second).status.success());
        until("the program is linked", || linked.exists());
    }
}

mod memory {
    use super::*;

    #[test]
    fn a_compiler_killed_as_it_grows_leaves_its_peak() {
        let bench = Bench::new();
        let compile = bench.running(&mut bench.compile("grows"));
        bench.uses(&compile, 11 * GB);
        bench.until_it_shows("grows", "uses 11.0 GB");
        send(bench.compiler_of(&compile), Signal::SIGKILL);
        assert_eq!(compile.output().status.signal(), Some(9));
        let again = bench.running(&mut bench.compile("grows"));
        assert!(bench.shows(|line| line.contains("asked for 11.0 GB")));
        bench.end(again);
    }

    #[test]
    fn five_small_builds_after_a_large_one_do_not_lower_what_it_asks_for() {
        let bench = Bench::new();
        bench.teach("acme", 12);
        for _ in 0..5 {
            bench.teach("acme", 1);
        }
        let again = bench.running(&mut bench.compile("acme"));
        assert!(bench.shows(|line| line.contains("asked for 12.0 GB")));
        bench.end(again);
    }

    #[test]
    fn a_suspended_runner_that_asked_for_little_lets_one_that_fits_go() {
        let bench = Bench::new();
        bench.teach("little", 2);
        let little = bench.running(&mut bench.compile("little"));
        little.signal(Signal::SIGSTOP);
        let large = bench.running(&mut bench.compile("large"));
        assert!(bench.end(large).status.success());
        little.signal(Signal::SIGCONT);
        assert!(bench.end(little).status.success());
    }

    #[test]
    fn memory_taken_again_within_five_seconds_is_not_counted_as_free() {
        let bench = Bench::new();
        bench.teach("dips", 12);
        bench.teach("second", 12);
        bench.machine("available", 20 * GB);
        let dips = bench.running(bench.compile("dips").env("USES", (2 * GB).to_string()));
        bench.until_it_shows("dips", "uses 2.0 GB");
        let second = bench.waiting(&mut bench.compile("second"));
        bench.uses(&dips, 12 * GB);
        bench.until_it_shows("dips", "uses 12.0 GB");
        bench.stays_waiting(&second, Duration::from_secs(2));
        bench.until_runs(&second);
        bench.end(second);
        bench.end(dips);
    }

    #[test]
    fn a_record_from_before_memory_was_let_go_is_not_believed() {
        let bench = Bench::new();
        bench.teach("dips", 12);
        bench.teach("second", 12);
        bench.machine("available", 16 * GB);
        let dips = bench.running(bench.compile("dips").env("USES", (12 * GB).to_string()));
        bench.machine("available", 10 * GB);
        bench.until_it_shows("dips", "uses 12.0 GB");
        std::thread::sleep(SILENT + Duration::from_secs(1));
        let second = bench.waiting(&mut bench.compile("second"));
        bench.uses(&dips, 0);
        bench.machine("available", 22 * GB);
        bench.stays_waiting(&second, Duration::from_secs(4));
        bench.end(dips);
        bench.until_runs(&second);
        bench.end(second);
    }
}

mod unread_memory {
    use super::*;

    #[test]
    fn a_compile_that_comes_or_waits_runs_once() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let waits = bench.waiting(bench.compile("waits").env("CODE", "3"));
        fs::remove_file(bench.path("machine/total")).unwrap();
        let comes = bench.running(bench.compile("comes").env("CODE", "4"));
        assert!(!bench.runs(&waits));
        fs::remove_file(bench.path("machine/available")).unwrap();
        bench.until_runs(&waits);
        assert_eq!(bench.end(waits).status.code(), Some(3));
        assert_eq!(bench.end(comes).status.code(), Some(4));
        assert_eq!(bench.end(first).status.code(), Some(0));
        assert_eq!(bench.log().len(), 6, "{:?}", bench.log());
    }
}

mod folder {
    use super::*;

    #[test]
    fn nothing_goes_while_a_live_record_cannot_be_read() {
        let bench = Bench::new();
        bench.teach("acme", 1);
        fs::write(bench.queue().join("900.json"), "{").unwrap();
        let life = File::create(bench.queue().join("900.life")).unwrap();
        life.lock().unwrap();
        let compile = bench.waiting(&mut bench.compile("acme"));
        bench.stays_waiting(&compile, Duration::from_secs(3));
        assert!(bench.shows(|line| line.starts_with("900.json cannot be read")));
        drop(life);
        bench.until_runs(&compile);
        assert!(bench.end(compile).status.success());
        assert_eq!(bench.report(), "No compile runs or waits\n");
    }

    #[test]
    fn a_link_in_the_folder_is_not_followed_and_the_compile_runs_once() {
        for link in ["lock", "v1"] {
            let bench = Bench::new();
            let outside = bench.path("outside");
            fs::create_dir_all(bench.queue()).unwrap();
            for folder in [
                "home/cache",
                "home/cache/capacity",
                "home/cache/capacity/v1",
            ] {
                fs::set_permissions(bench.path(folder), fs::Permissions::from_mode(0o700)).unwrap();
            }
            if link == "lock" {
                fs::write(&outside, "kept").unwrap();
                symlink(&outside, bench.queue().join("lock")).unwrap();
            } else {
                fs::create_dir(&outside).unwrap();
                fs::remove_dir(bench.queue()).unwrap();
                symlink(&outside, bench.queue()).unwrap();
            }
            let compile = bench.running(bench.compile("acme").env("CODE", "3"));
            assert_eq!(bench.end(compile).status.code(), Some(3), "{link}");
            assert_eq!(bench.log(), ["starts acme", "ends acme"], "{link}");
            if link == "lock" {
                assert_eq!(fs::read_to_string(&outside).unwrap(), "kept");
            } else {
                assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
            }
        }
    }

    #[test]
    fn a_folder_that_cannot_be_opened_runs_the_compile_once() {
        let bench = Bench::new();
        fs::write(bench.path("home/cache"), "").unwrap();
        let compile = bench.running(bench.compile("acme").env("CODE", "101"));
        let output = bench.end(compile);
        assert_eq!(output.status.code(), Some(101));
        assert_eq!(text(&output.stderr), "err acme\n");
        assert_eq!(bench.log(), ["starts acme", "ends acme"]);
    }

    #[test]
    fn a_folder_lost_while_the_compiler_runs_does_not_start_it_again() {
        let bench = Bench::new();
        let compile = bench.running(bench.compile("acme").env("CODE", "5"));
        fs::remove_dir_all(bench.path("home/cache")).unwrap();
        fs::write(bench.path("home/cache"), "").unwrap();
        std::thread::sleep(Duration::from_millis(1_500));
        let output = bench.end(compile);
        assert_eq!(output.status.code(), Some(5));
        assert_eq!(text(&output.stderr), "err acme\n");
        assert_eq!(bench.log(), ["starts acme", "ends acme"]);
    }

    #[test]
    fn a_folder_lost_while_a_compile_waits_runs_it_once() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let second = bench.waiting(&mut bench.compile("second"));
        fs::remove_dir_all(bench.path("home/cache")).unwrap();
        bench.until_runs(&second);
        assert!(bench.end(second).status.success());
        assert!(bench.end(first).status.success());
        assert_eq!(bench.log().len(), 4, "{:?}", bench.log());
    }

    #[test]
    fn a_lock_that_never_comes_free_runs_each_compile_once() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let waits = bench.waiting(bench.compile("waits").env("CODE", "3"));
        let lock = File::options()
            .write(true)
            .open(bench.queue().join("lock"))
            .unwrap();
        lock.lock().unwrap();
        let started = Instant::now();
        let comes = bench.start(bench.compile("comes").env("CODE", "4"));
        bench.until_runs(&waits);
        bench.until_runs(&comes);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(20), "{took:?}");
        assert_eq!(bench.end(waits).status.code(), Some(3));
        assert_eq!(bench.end(comes).status.code(), Some(4));
        assert_eq!(bench.end(first).status.code(), Some(0));
        assert_eq!(bench.log().len(), 6, "{:?}", bench.log());
    }
}

mod told {
    use super::*;

    #[test]
    fn the_report_lists_what_runs_and_waits_in_order() {
        let bench = Bench::new();
        assert_eq!(bench.report(), "No compile runs or waits\n");
        assert!(!bench.path("home/cache").exists());
        let first = bench.running(
            bench
                .compile("first")
                .arg("--test")
                .env("USES", (GB * 3 / 2).to_string()),
        );
        bench.until_it_shows("first", "uses 1.5 GB");
        let second = bench.waiting(&mut bench.compile("second"));
        let gate = bench.waiting(bench.compile("gate").env("FOUNDRY_PLACE", "gate"));
        let report = bench.report();
        let lines: Vec<&str> = report.lines().collect();
        assert_eq!(lines.len(), 3, "{report}");
        assert!(lines[0].starts_with("runs "), "{report}");
        assert!(
            lines[0].ends_with("first (test)  asked for 16.0 GB, uses 1.5 GB"),
            "{report}"
        );
        assert!(lines[1].starts_with("waits") && lines[1].contains("gate"));
        assert!(lines[2].starts_with("waits") && lines[2].contains("second"));
        drop((second, gate));
        bench.end(first);
    }

    #[test]
    fn a_sample_counts_only_live_awake_waiters() {
        let bench = Bench::new();
        let home = bench.path("home");
        assert_eq!(capacity::waiting(&home), capacity::Waiting::default());
        let first = bench.running(&mut bench.compile("first"));
        assert_eq!(capacity::waiting(&home).compiles, 0);
        let second = bench.waiting(&mut bench.compile("second"));
        let third = bench.waiting(&mut bench.compile("third"));
        until("both have waited a second", || {
            let waiting = capacity::waiting(&home);
            waiting.compiles == 2 && waiting.longest_secs >= 1
        });
        second.signal(Signal::SIGSTOP);
        third.signal(Signal::SIGKILL);
        until("neither is counted", || {
            capacity::waiting(&home) == capacity::Waiting::default()
        });
        second.signal(Signal::SIGCONT);
        drop(second);
        bench.end(first);
    }

    #[test]
    fn the_folder_it_is_given_says_what_each_compile_does() {
        let bench = Bench::new();
        let notes = bench.path("notes");
        let first = bench.running(bench.compile("first").env("FOUNDRY_HOLD_DIR", &notes));
        let second = bench.waiting(bench.compile("second").env("FOUNDRY_HOLD_DIR", &notes));
        let said = || {
            let mut said: Vec<(String, String)> = fs::read_dir(&notes)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| !path.file_name().unwrap().to_str().unwrap().starts_with('.'))
                .map(|path| {
                    (
                        path.file_name().unwrap().to_str().unwrap().to_owned(),
                        fs::read_to_string(&path).unwrap_or_default(),
                    )
                })
                .collect();
            said.sort();
            said
        };
        let pair = |ticket: &str, what: &str| (ticket.to_owned(), what.to_owned());
        until("both are told", || {
            said() == [pair("1", "running"), pair("2", "waiting")]
        });
        let written = || {
            fs::metadata(notes.join("2"))
                .and_then(|found| found.modified())
                .unwrap()
        };
        let before = written();
        until("it is written again", || written() > before);
        bench.end(first);
        bench.until_runs(&second);
        until("only the second is told", || {
            said() == [pair("2", "running")]
        });
        bench.end(second);
        assert_eq!(said(), []);
        assert_eq!(fs::read_dir(&notes).unwrap().count(), 0);
    }

    #[test]
    fn a_compiler_ended_by_a_signal_leaves_nothing_in_the_folder() {
        let bench = Bench::new();
        let notes = bench.path("notes");
        let compile = bench.running(bench.compile("acme").env("FOUNDRY_HOLD_DIR", &notes));
        until("it is told", || {
            fs::read_to_string(notes.join("1")).is_ok_and(|said| said == "running")
        });
        send(bench.compiler_of(&compile), Signal::SIGKILL);
        let status = compile.output().status;
        assert_eq!(status.signal(), Some(Signal::SIGKILL as i32));
        assert_eq!(fs::read_dir(&notes).unwrap().count(), 0);
    }

    #[test]
    fn with_no_terminal_a_wait_adds_nothing_to_the_compilers_output() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let second = bench.waiting(without_a_terminal(&mut bench.compile("second")));
        bench.stays_waiting(&second, Duration::from_secs(3));
        bench.end(first);
        bench.until_runs(&second);
        let output = bench.end(second);
        assert!(output.status.success());
        assert_eq!(text(&output.stdout), "out --crate-name second lib.rs\n");
        assert_eq!(text(&output.stderr), "err second\n");
    }

    #[test]
    fn a_wait_is_said_once_on_the_terminal_and_not_in_the_compilers_output() {
        let bench = Bench::new();
        let first = bench.running(&mut bench.compile("first"));
        let terminal = openpty(None, None).unwrap();
        let mut command = bench.compile("second");
        command.stdin(terminal.slave);
        let second = bench.waiting(on_the_terminal_of_its_input(&mut command));
        drop(command);
        bench.stays_waiting(&second, Duration::from_secs(4));
        bench.end(first);
        bench.until_runs(&second);
        let output = bench.end(second);
        assert_eq!(text(&output.stdout), "out --crate-name second lib.rs\n");
        assert_eq!(text(&output.stderr), "err second\n");
        let mut shown = Vec::new();
        let _ = File::from(terminal.master).read_to_end(&mut shown);
        let shown = text(&shown);
        assert_eq!(shown.matches("waits for memory").count(), 1, "{shown:?}");
        assert!(
            shown.contains("foundry: second waits for memory: needs 16 GB, "),
            "{shown:?}"
        );
    }
}

mod real_cargo {
    use super::*;

    const FILES: [(&str, &str); 7] = [
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"base\", \"uses\"]\nresolver = \"2\"\n",
        ),
        (
            "base/Cargo.toml",
            "[package]\nname = \"base\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "base/src/lib.rs",
            "fn unused() {}\npub fn two() -> u32 {\n    return 2;\n}\n",
        ),
        (
            "uses/Cargo.toml",
            "[package]\nname = \"uses\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             [dependencies]\nbase = { path = \"../base\" }\n[features]\nbroken = []\n",
        ),
        (
            "uses/build.rs",
            "fn main() {\n    println!(\"cargo:rustc-env=BUILT=yes\");\n}\n",
        ),
        (
            "uses/src/lib.rs",
            "#[cfg(feature = \"broken\")]\ncompile_error!(\"broken on purpose\");\n\
             pub fn four() -> u32 {\n    assert_eq!(env!(\"BUILT\"), \"yes\");\n    base::two() * 2\n}\n",
        ),
        (
            "uses/tests/four.rs",
            "#[test]\nfn four() {\n    assert_eq!(uses::four(), 4);\n}\n\
             #[test]\nfn five() {\n    assert_eq!(uses::four(), 5);\n}\n",
        ),
    ];

    struct Ran {
        code: Option<i32>,
        messages: Vec<String>,
    }

    fn cargo(bench: &Bench, wrapped: bool, arguments: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO"));
        bench
            .environment(&mut command)
            .args(arguments)
            .args(["--offline", "-j1"])
            .current_dir(bench.path("work"))
            .env("CARGO_TARGET_DIR", bench.path("target"))
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("CARGO_BUILD_RUSTFLAGS");
        if wrapped {
            command.env("RUSTC_WRAPPER", bench.path("foundry-hold"));
        }
        command.output().unwrap()
    }

    fn ran(bench: &Bench, wrapped: bool, arguments: &[&str]) -> Ran {
        let output = cargo(bench, wrapped, arguments);
        let mut messages: Vec<String> = text(&output.stderr)
            .lines()
            .chain(text(&output.stdout).lines())
            .filter(|line| {
                let line = line.trim_start();
                !["Finished", "Blocking", "test result:", "thread '"]
                    .iter()
                    .any(|start| line.starts_with(start))
            })
            .map(str::to_owned)
            .collect();
        messages.sort();
        Ran {
            code: output.status.code(),
            messages,
        }
    }

    #[test]
    fn a_workspace_built_tested_and_linted_through_the_wrapper_gives_the_same() {
        let bench = Bench::new();
        for (name, content) in FILES {
            let path = bench.path("work").join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let commands: [(&[&str], i32, &str); 4] = [
            (&["build"], 0, "function `unused` is never used"),
            (&["test"], 101, "test five ... FAILED"),
            (&["clippy"], 0, "unneeded `return` statement"),
            (
                &["build", "--features", "uses/broken"],
                101,
                "error: broken on purpose",
            ),
        ];
        let mut without = Vec::new();
        for (arguments, code, said) in commands {
            let ran = ran(&bench, false, arguments);
            assert_eq!(ran.code, Some(code), "{arguments:?}: {:#?}", ran.messages);
            assert!(
                ran.messages.iter().any(|line| line.contains(said)),
                "{arguments:?}: {:#?}",
                ran.messages
            );
            without.push(ran);
        }
        assert!(!bench.path("home/cache").exists());
        fs::remove_dir_all(bench.path("target")).unwrap();
        for ((arguments, ..), without) in commands.iter().zip(&without) {
            let with = ran(&bench, true, arguments);
            assert_eq!(with.code, without.code, "{arguments:?}");
            assert_eq!(with.messages, without.messages, "{arguments:?}");
        }
        assert!(fs::read_to_string(bench.queue().join("next")).unwrap() != "1");

        let again = cargo(&bench, true, &["build", "-v"]);
        let said = text(&again.stderr);
        assert!(again.status.success(), "{said}");
        assert_eq!(said.matches("Fresh ").count(), 2, "{said}");
        assert!(!said.contains("Running "), "{said}");
    }
}
