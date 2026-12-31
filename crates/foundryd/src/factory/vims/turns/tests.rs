//! The scripts a turn runs through `vims exec`, run for real with `bash` against a folder in a
//! temporary directory and a `claude` that is a script, and the parsers of what they print.

use foundry_proto::ids::SessionId;

use super::*;

#[test]
fn the_launch_script_fixes_the_flags_every_turn_has_and_the_turn_s_own_arrive_as_arguments() {
    assert!(
        LAUNCH_SCRIPT.contains(
            r#"claude -p --output-format json --dangerously-skip-permissions "$@" < "$t/line""#
        ),
        "{LAUNCH_SCRIPT}"
    );
    for script in [
        LAUNCH_SCRIPT,
        BODY_SCRIPT,
        PROBE_SCRIPT,
        READ_SCRIPT,
        END_SCRIPT,
    ] {
        for flag in ["--resume", "--model", "--effort"] {
            assert!(!script.contains(flag), "{flag} is in a script");
        }
    }
    for (script, marker) in [
        (BODY_SCRIPT, "# foundry:body"),
        (LAUNCH_SCRIPT, "# foundry:turn"),
        (PROBE_SCRIPT, "# foundry:probe"),
        (READ_SCRIPT, "# foundry:read"),
        (END_SCRIPT, "# foundry:end-turn"),
    ] {
        assert_eq!(script.lines().next(), Some(marker));
    }
}

// The builders.

fn session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e55))
}

#[test]
fn the_body_and_the_session_folder_are_outside_the_checkout_and_named_by_the_session() {
    let dir = session_dir(session());
    assert_eq!(dir, format!("/workspace/.foundry/{}", session()));
    assert_eq!(body_path(session(), 2), format!("{dir}/body-2.md"));
}

#[test]
fn the_body_goes_on_standard_input_and_in_no_argument() {
    let exec = body_exec("/workspace/.foundry/s", 1, "secret body text");
    assert_eq!(
        exec.argv,
        [
            "bash",
            "-lc",
            BODY_SCRIPT,
            "foundry-body",
            "/workspace/.foundry/s",
            "1",
            "16"
        ]
    );
    assert_eq!(exec.stdin, b"secret body text");
    assert!(!exec.no_wait);
    assert!(exec.argv.iter().all(|arg| !arg.contains("secret body")));
}

#[test]
fn the_launch_carries_the_model_and_effort_and_resume_only_from_turn_2_and_the_line_on_stdin() {
    let one = launch_exec(
        "/workspace/.foundry/s",
        1,
        "/workspace/widgets",
        "opus",
        "high",
        None,
        "/factory-build acme/widgets#7 /workspace/.foundry/s/body-1.md",
    );
    assert_eq!(
        one.argv,
        [
            "bash",
            "-lc",
            LAUNCH_SCRIPT,
            "foundry-turn",
            "/workspace/.foundry/s",
            "1",
            "62",
            "--model",
            "opus",
            "--effort",
            "high",
            "--strict-mcp-config",
            "--autocompact",
            claude::FACTORY_AUTOCOMPACT
        ]
    );
    assert_eq!(one.cwd.as_deref(), Some("/workspace/widgets"));
    assert!(!one.no_wait);
    assert_eq!(
        one.stdin,
        b"/factory-build acme/widgets#7 /workspace/.foundry/s/body-1.md\n"
    );
    let two = launch_exec(
        "/workspace/.foundry/s",
        2,
        "/workspace/widgets",
        "opus",
        "high",
        Some("abc-123"),
        "Read the file",
    );
    assert_eq!(
        &two.argv[4..],
        [
            "/workspace/.foundry/s",
            "2",
            "14",
            "--model",
            "opus",
            "--effort",
            "high",
            "--strict-mcp-config",
            "--autocompact",
            claude::FACTORY_AUTOCOMPACT,
            "--resume",
            "abc-123"
        ]
    );
    // The line is in no argument of either.
    assert!(two.argv.iter().all(|arg| !arg.contains("Read the file")));
    assert!(
        one.argv[3..]
            .iter()
            .all(|arg| !arg.contains("factory-build"))
    );
}

#[test]
fn the_probe_the_read_and_the_end_name_the_folder_and_the_turn() {
    for (exec, script, name) in [
        (probe_exec("/d", 3), PROBE_SCRIPT, "foundry-probe"),
        (read_exec("/d", 3), READ_SCRIPT, "foundry-read"),
        (end_exec("/d", 3), END_SCRIPT, "foundry-end-turn"),
    ] {
        assert_eq!(exec.argv, ["bash", "-lc", script, name, "/d", "3"]);
        assert!(exec.no_wait);
        assert!(exec.stdin.is_empty());
    }
}

// The parsers.

#[test]
fn a_probe_answer_is_read_from_its_first_word() {
    assert_eq!(Probe::read("nofolder\n"), Some(Probe::NoFolder));
    assert_eq!(Probe::read("nopid\n"), Some(Probe::NoPid));
    assert_eq!(Probe::read("alive\n"), Some(Probe::Alive));
    assert_eq!(
        Probe::read("gone none\n"),
        Some(Probe::Gone { result: None })
    );
    assert_eq!(
        Probe::read("gone published\n{\"result\":\"hi\"}\n"),
        Some(Probe::Gone {
            result: Some("{\"result\":\"hi\"}\n".into())
        })
    );
    assert_eq!(Probe::read(""), None);
    assert_eq!(Probe::read("bash: oops\n"), None);
}

#[test]
fn a_result_is_read_from_the_whole_text_or_its_last_line() {
    let whole = r#"{"type":"result","subtype":"success","is_error":false,"result":"done\nFACTORY-DONE","session_id":"abc"}"#;
    let read = TurnResult::read(whole).unwrap();
    assert_eq!(read.result, "done\nFACTORY-DONE");
    assert_eq!(read.session.as_deref(), Some("abc"));
    assert!(!read.error);
    assert!(read.denied.is_empty());
    let noticed = format!("Waiting for your agent profile\n{whole}\n");
    assert_eq!(TurnResult::read(&noticed), Some(read.clone()));
    // A line after it, as a login shell's logout may print, still leaves the result read.
    let trailed = format!("{whole}\nlogout\n\n");
    assert_eq!(TurnResult::read(&trailed), Some(read));
    assert_eq!(TurnResult::read("not json"), None);
    assert_eq!(TurnResult::read(""), None);
    assert_eq!(TurnResult::read("[1,2]"), None);
}

#[test]
fn a_result_says_it_ended_in_an_error_by_its_flag_or_its_subtype() {
    let flagged = TurnResult::read(r#"{"is_error":true,"result":"x"}"#).unwrap();
    assert!(flagged.error);
    let subtype = TurnResult::read(r#"{"subtype":"error_during_execution"}"#).unwrap();
    assert!(subtype.error);
    assert_eq!(subtype.result, "");
    let good = TurnResult::read(r#"{"subtype":"success","is_error":false}"#).unwrap();
    assert!(!good.error);
}

#[test]
fn a_denied_permission_is_one_short_line_naming_the_tool() {
    let text = r#"{"result":"","permission_denials":[{"tool_name":"Bash","tool_use_id":"t1","tool_input":{"command":"rm -rf /\nand more"}},{"tool_name":"Edit","tool_input":{"file_path":"/a/b.rs"}}]}"#;
    let read = TurnResult::read(text).unwrap();
    assert_eq!(read.denied.len(), 2);
    assert!(read.denied[0].starts_with("Bash"), "{:?}", read.denied);
    assert!(read.denied[0].contains("rm -rf /"));
    assert!(!read.denied[0].contains('\n'));
    assert!(read.denied[1].starts_with("Edit"));
    assert!(read.denied[1].contains("/a/b.rs"));
    let none = TurnResult::read(r#"{"permission_denials":[]}"#).unwrap();
    assert!(none.denied.is_empty());
}

#[test]
fn a_result_in_an_array_of_messages_is_the_last_result_message() {
    let text = r#"[{"type":"system"},{"type":"result","result":"fin","session_id":"s9"}]"#;
    let read = TurnResult::read(text).unwrap();
    assert_eq!(read.result, "fin");
    assert_eq!(read.session.as_deref(), Some("s9"));
}

// The scripts, run for real.

#[cfg(target_os = "linux")]
mod scripts {
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::time::{Duration, Instant};

    use super::super::*;

    /// The command line of the `sleep`s the tests start, so only they are ever stopped.
    const SLEEP: &str = "7.123";
    const CHILD_SLEEP: &str = "7.321";
    const HELD_SLEEP: &str = "7.456";
    const STUBBORN_SLEEP: &str = "60.789";

    /// A fake `claude` that records its argv and its standard input, and then does what
    /// `FAKE_MODE` says.
    const FAKE_CLAUDE: &str = r#"#!/bin/bash
out="$FAKE_OUT"
echo $$ > "$out/claude.pid"
printf '%s\n' "$@" > "$out/argv"
cat > "$out/stdin"
echo x >> "$out/runs"
case "$FAKE_MODE" in
  ok)
    printf '{"type":"result","subtype":"success","is_error":false,"result":"said","session_id":"claude-1"}\n'
    ;;
  notice)
    printf 'Waiting for your agent profile\n{"type":"result","result":"said","session_id":"claude-1"}\n'
    ;;
  empty) ;;
  garbage) echo 'this is not json' ;;
  sleep)
    echo started > "$out/started"
    exec sleep 7.123
    ;;
  stubborn)
    setsid bash -c 'trap "" TERM; exec sleep 60.789' &
    echo $! > "$out/stubborn.pid"
    echo started > "$out/started"
    wait
    ;;
  child)
    setsid sleep 7.321 &
    echo $! > "$out/child.pid"
    echo started > "$out/started"
    sleep 7.123 &
    echo $! > "$out/sleep.pid"
    wait
    ;;
esac
"#;

    /// A `sleep` that writes down how long it was asked to wait, then waits that long. The end
    /// runs with it first on its `PATH`, so a test can bound the waits the end asked for, which
    /// no load on the machine changes, while the end keeps every bit of the real time it gives
    /// a process to go.
    const COUNTING_SLEEP: &str = r#"#!/bin/bash
printf '%s\n' "$1" >> "$FAKE_OUT/waited"
exec /bin/sleep "$1"
"#;

    struct Rig {
        root: tempfile::TempDir,
        pids: std::cell::RefCell<Vec<u32>>,
    }

    impl Rig {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            fs::create_dir(root.path().join("bin")).unwrap();
            fs::create_dir(root.path().join("fake")).unwrap();
            fs::create_dir(root.path().join("counted")).unwrap();
            fs::create_dir(root.path().join("home")).unwrap();
            for (file, text) in [
                ("bin/claude", FAKE_CLAUDE),
                ("counted/sleep", COUNTING_SLEEP),
            ] {
                let file = root.path().join(file);
                fs::write(&file, text).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
            }
            Self {
                root,
                pids: Default::default(),
            }
        }

        fn dir(&self) -> PathBuf {
            self.root.path().join("session")
        }

        fn dir_text(&self) -> String {
            self.dir().to_string_lossy().into_owned()
        }

        fn fake(&self, name: &str) -> PathBuf {
            self.root.path().join("fake").join(name)
        }

        fn turn(&self, n: u32) -> PathBuf {
            self.dir().join(format!("turn-{n}"))
        }

        /// Runs `script` as `vims exec` would, with `args` and `stdin`.
        fn run(&self, script: &str, name: &str, args: &[&str], stdin: &[u8], mode: &str) -> Output {
            self.run_from(&["bin"], script, name, args, stdin, mode)
        }

        /// Runs `script` as [`Rig::run`] does, with the rig's folders `first` ahead of the
        /// `PATH`.
        fn run_from(
            &self,
            first: &[&str],
            script: &str,
            name: &str,
            args: &[&str],
            stdin: &[u8],
            mode: &str,
        ) -> Output {
            let mut path: Vec<PathBuf> =
                first.iter().map(|dir| self.root.path().join(dir)).collect();
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let path = std::env::join_paths(path).unwrap();
            let mut child = Command::new("bash")
                .arg("-c")
                .arg(script)
                .arg(name)
                .args(args)
                .env("PATH", path)
                .env("HOME", self.root.path().join("home"))
                .env_remove("CLAUDE_CONFIG_DIR")
                .env("FAKE_OUT", self.root.path().join("fake"))
                .env("FAKE_MODE", mode)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(stdin).unwrap();
            child.wait_with_output().unwrap()
        }

        fn launch(&self, n: u32, extra: &[&str], line: &str, mode: &str) -> Output {
            let dir = self.dir_text();
            let n = n.to_string();
            let stdin = format!("{line}\n");
            let len = stdin.len().to_string();
            let mut args = vec![dir.as_str(), n.as_str(), len.as_str()];
            args.extend_from_slice(extra);
            let out = self.run(LAUNCH_SCRIPT, "foundry-turn", &args, stdin.as_bytes(), mode);
            self.note_pid(&self.turn(n.parse().unwrap()).join("pid"));
            out
        }

        fn note_pid(&self, file: &Path) {
            if let Some(pid) = fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                self.pids.borrow_mut().push(pid);
            }
        }

        fn script(&self, script: &str, name: &str, n: u32) -> Output {
            let dir = self.dir_text();
            self.run(script, name, &[&dir, &n.to_string()], b"", "ok")
        }

        fn probe(&self, n: u32) -> String {
            let out = self.script(PROBE_SCRIPT, "foundry-probe", n);
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        }

        fn end(&self, n: u32) -> Output {
            self.script(END_SCRIPT, "foundry-end-turn", n)
        }

        /// Ends turn `n` with its waits written down ([`COUNTING_SLEEP`]), and says how long
        /// they came to.
        fn end_counting_its_waits(&self, n: u32) -> (Output, Duration) {
            let dir = self.dir_text();
            let out = self.run_from(
                &["counted", "bin"],
                END_SCRIPT,
                "foundry-end-turn",
                &[&dir, &n.to_string()],
                b"",
                "ok",
            );
            let waited = fs::read_to_string(self.fake("waited"))
                .unwrap_or_default()
                .lines()
                .map(|wait| Duration::from_secs_f64(wait.parse().unwrap()))
                .sum();
            (out, waited)
        }

        /// Waits until `done` holds, for a few seconds.
        fn wait(&self, what: &str, done: impl Fn() -> bool) {
            let until = Instant::now() + Duration::from_secs(15);
            while !done() {
                assert!(Instant::now() < until, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn wait_gone(&self, n: u32) {
            self.wait("the supervisor to go", || self.probe(n).starts_with("gone"));
        }
    }

    /// Whether a process other than a zombie has `pid`.
    fn lives(pid: u32) -> bool {
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with('Z')),
            Err(_) => false,
        }
    }

    fn cmdline(pid: u32) -> String {
        fs::read(format!("/proc/{pid}/cmdline"))
            .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
            .unwrap_or_default()
    }

    impl Drop for Rig {
        /// Stops only what the test started: a process whose command line holds one of the
        /// markers this module gives its own `sleep`s and its supervisors.
        fn drop(&mut self) {
            let mut pids = self.pids.borrow().clone();
            for name in [
                "child.pid",
                "sleep.pid",
                "held.pid",
                "stubborn.pid",
                "claude.pid",
            ] {
                if let Some(pid) = fs::read_to_string(self.fake(name))
                    .ok()
                    .and_then(|text| text.trim().parse().ok())
                {
                    pids.push(pid);
                }
            }
            for pid in pids {
                let line = cmdline(pid);
                if [
                    SLEEP,
                    CHILD_SLEEP,
                    HELD_SLEEP,
                    STUBBORN_SLEEP,
                    "supervisor.sh",
                    "bin/claude",
                ]
                .iter()
                .any(|marker| line.contains(marker))
                {
                    let _ = Command::new("kill").arg(pid.to_string()).status();
                }
            }
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    mod plugin_dir {
        use super::*;

        fn publish(rig: &Rig) {
            fs::create_dir_all(rig.dir().join("skills/foundry/.claude-plugin")).unwrap();
        }

        fn argv(rig: &Rig) -> Vec<String> {
            read(&rig.fake("argv")).lines().map(str::to_owned).collect()
        }

        fn flag(rig: &Rig) -> [String; 2] {
            [
                "--plugin-dir".to_owned(),
                format!("{}/skills/foundry", rig.dir_text()),
            ]
        }

        fn has_flag(rig: &Rig) -> bool {
            argv(rig).windows(2).any(|pair| pair == flag(rig))
        }

        fn turn_2(rig: &Rig) {
            let out = rig.launch(2, &["--resume", "claude-1"], "next", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(2);
        }

        #[test]
        fn turn_1_passes_the_flag_and_writes_the_marker_when_the_folder_is_there() {
            let rig = Rig::new();
            publish(&rig);
            let out = rig.launch(1, &["--model", "opus"], "line", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(1);
            let mut wanted: Vec<String> = [
                "-p",
                "--output-format",
                "json",
                "--dangerously-skip-permissions",
                "--model",
                "opus",
            ]
            .map(str::to_owned)
            .to_vec();
            wanted.extend(flag(&rig));
            assert_eq!(argv(&rig), wanted);
            assert_eq!(read(&rig.turn(1).join("plugin")), "");
        }

        #[test]
        fn turn_1_passes_no_flag_and_writes_no_marker_without_the_folder() {
            let rig = Rig::new();
            fs::create_dir_all(rig.dir().join("skills")).unwrap();
            let out = rig.launch(1, &["--model", "opus"], "line", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(1);
            assert!(!argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
            assert!(!rig.turn(1).join("plugin").exists());
        }

        #[test]
        fn a_folder_published_before_turn_1_s_check_gives_every_turn_the_flag() {
            let rig = Rig::new();
            publish(&rig);
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert!(has_flag(&rig));
            turn_2(&rig);
            assert!(has_flag(&rig));
            assert!(!rig.turn(2).join("plugin").exists());
        }

        #[test]
        fn a_folder_published_after_turn_1_s_check_gives_no_turn_the_flag() {
            let rig = Rig::new();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert!(!has_flag(&rig));
            publish(&rig);
            turn_2(&rig);
            assert!(!argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
        }

        fn hub_tar() -> Vec<u8> {
            let mut builder = tar::Builder::new(Vec::new());
            let body = b"---\nname: review\ndescription: Review.\n---\n";
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, ".claude/skills/review/SKILL.md", &body[..])
                .unwrap();
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(
                    &mut header,
                    ".claude/skills/factory-build/SKILL.md",
                    &body[..],
                )
                .unwrap();
            builder.into_inner().unwrap()
        }

        fn delivered(rig: &Rig, key: &str) -> Output {
            let dir = format!("{}/skills", rig.dir_text());
            let tar = hub_tar();
            rig.run(
                crate::factory::vims::skills::SCRIPT,
                "foundry-skills",
                &[&dir, key, &tar.len().to_string()],
                &tar,
                "ok",
            )
        }

        fn has_dir_flag(rig: &Rig) -> bool {
            argv(rig)
                .windows(2)
                .any(|pair| pair == ["--add-dir", &format!("{}/skills", rig.dir_text())])
        }

        const LAST: &str = "foundry:acme__widgets__7__1:build:skills:3";

        #[test]
        fn a_hub_delivered_by_the_last_attempt_before_turn_1_gives_every_turn_the_add_dir_flag() {
            let rig = Rig::new();
            fs::create_dir_all(rig.dir().join("skills.part.stale")).unwrap();
            let out = delivered(&rig, LAST);
            assert!(out.status.success(), "{out:?}");
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert!(has_dir_flag(&rig));
            assert!(!argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
            turn_2(&rig);
            assert!(has_dir_flag(&rig));
            assert!(!argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
        }

        #[test]
        fn a_hub_delivered_after_turn_1_launched_gives_no_turn_the_flag() {
            let rig = Rig::new();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert!(!has_dir_flag(&rig));
            let out = delivered(&rig, LAST);
            assert!(out.status.success(), "{out:?}");
            assert!(
                rig.dir()
                    .join("skills/.claude/skills/review/SKILL.md")
                    .is_file()
            );
            turn_2(&rig);
            assert!(!has_dir_flag(&rig));
            assert!(!argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
        }

        #[test]
        fn a_later_turn_passes_the_flag_by_turn_1_s_marker_alone() {
            let rig = Rig::new();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            fs::write(rig.turn(1).join("plugin"), "").unwrap();
            turn_2(&rig);
            assert!(has_flag(&rig));
        }
    }

    mod hub_dir {
        use super::*;

        fn publish(rig: &Rig, prompt: Option<&str>) {
            fs::create_dir_all(rig.dir().join("skills/.claude/skills/factory-build")).unwrap();
            fs::write(
                rig.dir()
                    .join("skills/.claude/skills/factory-build/SKILL.md"),
                "---\nname: factory-build\n---\n",
            )
            .unwrap();
            if let Some(prompt) = prompt {
                fs::write(rig.dir().join("skills/lessons-prompt.md"), prompt).unwrap();
            }
        }

        fn argv(rig: &Rig) -> Vec<String> {
            read(&rig.fake("argv")).lines().map(str::to_owned).collect()
        }

        fn claude_json(rig: &Rig) -> serde_json::Value {
            serde_json::from_str(&read(&rig.root.path().join("home/.claude.json"))).unwrap()
        }

        fn turn_2(rig: &Rig) {
            let out = rig.launch(2, &["--resume", "claude-1"], "next", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(2);
        }

        fn dir_flag(rig: &Rig) -> [String; 2] {
            ["--add-dir".to_owned(), format!("{}/skills", rig.dir_text())]
        }

        #[test]
        fn turn_1_adds_the_hub_folder_writes_the_hub_marker_and_never_the_plugin_flag() {
            let rig = Rig::new();
            publish(&rig, None);
            let out = rig.launch(1, &["--model", "opus"], "line", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(1);
            let mut wanted: Vec<String> = [
                "-p",
                "--output-format",
                "json",
                "--dangerously-skip-permissions",
                "--model",
                "opus",
            ]
            .map(str::to_owned)
            .to_vec();
            wanted.extend(dir_flag(&rig));
            assert_eq!(argv(&rig), wanted);
            assert_eq!(read(&rig.turn(1).join("hub")), "");
            assert!(!rig.turn(1).join("plugin").exists());
        }

        #[test]
        fn turn_1_marks_the_hub_folder_trusted_and_keeps_what_the_file_held() {
            let rig = Rig::new();
            publish(&rig, None);
            fs::write(
                rig.root.path().join("home/.claude.json"),
                r#"{"theme":"dark","projects":{"/other":{"allowedTools":[]}}}"#,
            )
            .unwrap();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            let folder = fs::canonicalize(rig.dir().join("skills")).unwrap();
            let state = claude_json(&rig);
            assert_eq!(
                state["projects"][folder.to_str().unwrap()]["hasTrustDialogAccepted"],
                true
            );
            assert_eq!(state["theme"], "dark");
            assert_eq!(
                state["projects"]["/other"]["allowedTools"],
                serde_json::json!([])
            );
        }

        #[test]
        fn turn_1_creates_the_claude_json_when_there_is_none() {
            let rig = Rig::new();
            publish(&rig, None);
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            let folder = fs::canonicalize(rig.dir().join("skills")).unwrap();
            assert_eq!(
                claude_json(&rig)["projects"][folder.to_str().unwrap()]["hasTrustDialogAccepted"],
                true
            );
        }

        #[test]
        fn turn_1_without_the_hub_folder_writes_no_claude_json_and_no_marker() {
            let rig = Rig::new();
            fs::create_dir_all(rig.dir().join("skills")).unwrap();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert!(!rig.root.path().join("home/.claude.json").exists());
            assert!(!rig.turn(1).join("hub").exists());
            assert!(!argv(&rig).iter().any(|arg| arg == "--add-dir"));
        }

        #[test]
        fn a_claude_json_that_cannot_be_read_does_not_stop_the_launch() {
            let rig = Rig::new();
            publish(&rig, None);
            fs::write(rig.root.path().join("home/.claude.json"), "[1]").unwrap();
            let out = rig.launch(1, &[], "line", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(1);
            assert_eq!(read(&rig.root.path().join("home/.claude.json")), "[1]");
        }

        #[test]
        fn a_later_turn_follows_turn_1_s_hub_marker_alone_with_the_prompt() {
            let rig = Rig::new();
            publish(&rig, Some("the lessons"));
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            turn_2(&rig);
            let argv = argv(&rig);
            assert!(argv.windows(2).any(|pair| pair == dir_flag(&rig)));
            let at = argv
                .iter()
                .position(|arg| arg == "--append-system-prompt")
                .unwrap();
            assert_eq!(argv[at + 1..].join("\n"), "the lessons");
            assert!(!rig.turn(2).join("hub").exists());
        }

        #[test]
        fn a_hub_folder_that_appears_after_turn_1_gives_no_turn_the_flag() {
            let rig = Rig::new();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            publish(&rig, Some("late"));
            turn_2(&rig);
            let argv = argv(&rig);
            assert!(!argv.iter().any(|arg| arg == "--add-dir"));
            assert!(!argv.iter().any(|arg| arg == "--append-system-prompt"));
        }

        #[test]
        fn turn_1_with_a_hub_folder_that_has_no_factory_build_is_refused_and_makes_no_turn_folder()
        {
            let rig = Rig::new();
            fs::create_dir_all(rig.dir().join("skills/.claude/skills/review")).unwrap();
            fs::create_dir_all(rig.dir().join("skills/foundry")).unwrap();
            let out = rig.launch(1, &[], "line", "ok");
            assert!(!out.status.success(), "{out:?}");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim_end(),
                "the skills hub did not reach the Vims workspace; if the placing machine's hub has no factory-build, run this there as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh",
                "{out:?}"
            );
            assert_ne!(out.status.code(), Some(3));
            assert_ne!(out.status.code(), Some(4));
            assert!(!rig.turn(1).exists());
            assert!(!rig.fake("argv").exists());
        }

        #[test]
        fn a_later_turn_is_not_refused_for_the_hub_turn_1_found() {
            let rig = Rig::new();
            publish(&rig, None);
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            fs::remove_file(
                rig.dir()
                    .join("skills/.claude/skills/factory-build/SKILL.md"),
            )
            .unwrap();
            turn_2(&rig);
            assert!(has_dir_flag_of(&rig));
        }

        fn has_dir_flag_of(rig: &Rig) -> bool {
            argv(rig).windows(2).any(|pair| pair == dir_flag(rig))
        }

        #[test]
        fn a_session_that_began_with_the_plugin_keeps_the_plugin_flag() {
            let rig = Rig::new();
            fs::create_dir_all(rig.dir().join("skills/foundry/.claude-plugin")).unwrap();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert!(rig.turn(1).join("plugin").exists());
            assert!(!rig.turn(1).join("hub").exists());
            fs::create_dir_all(rig.dir().join("skills/.claude")).unwrap();
            turn_2(&rig);
            let argv = argv(&rig);
            assert!(argv.iter().any(|arg| arg == "--plugin-dir"));
            assert!(!argv.iter().any(|arg| arg == "--add-dir"));
        }
    }

    mod lessons_prompt {
        use super::*;

        fn publish(rig: &Rig, prompt: Option<&str>) {
            fs::create_dir_all(rig.dir().join("skills/foundry/.claude-plugin")).unwrap();
            if let Some(prompt) = prompt {
                fs::write(rig.dir().join("skills/lessons-prompt.md"), prompt).unwrap();
            }
        }

        fn argv(rig: &Rig) -> Vec<String> {
            read(&rig.fake("argv")).lines().map(str::to_owned).collect()
        }

        fn prompt_given(rig: &Rig) -> Option<String> {
            let argv = argv(rig);
            let at = argv
                .iter()
                .position(|arg| arg == "--append-system-prompt")?;
            Some(argv[at + 1..].join("\n"))
        }

        fn text(rig: &Rig) -> String {
            crate::lessons::bundle_prompt(&rig.dir().join("skills"))
        }

        fn turn_2(rig: &Rig) {
            let out = rig.launch(2, &["--resume", "claude-1"], "next", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(2);
        }

        #[test]
        fn turn_1_passes_the_prompt_read_from_the_file_beside_the_plugin_flag() {
            let rig = Rig::new();
            publish(&rig, Some(&text(&rig)));

            let out = rig.launch(1, &["--model", "opus"], "line", "ok");
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(1);

            assert_eq!(prompt_given(&rig), Some(text(&rig)));
            let argv = argv(&rig);
            let plugin = argv.iter().position(|arg| arg == "--plugin-dir").unwrap();
            assert_eq!(
                argv[plugin + 1],
                format!("{}/skills/foundry", rig.dir_text())
            );
            assert_eq!(argv[plugin + 2], "--append-system-prompt");
        }

        #[test]
        fn a_later_turn_passes_the_prompt_by_turn_1_s_marker_alone() {
            let rig = Rig::new();
            publish(&rig, Some(&text(&rig)));
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);

            turn_2(&rig);

            assert_eq!(prompt_given(&rig), Some(text(&rig)));
            assert!(!rig.turn(2).join("plugin").exists());
        }

        #[test]
        fn no_turn_passes_the_prompt_when_turn_1_found_no_plugin_even_if_the_file_is_there_later() {
            let rig = Rig::new();
            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);
            assert_eq!(prompt_given(&rig), None);
            publish(&rig, Some(&text(&rig)));

            turn_2(&rig);

            assert_eq!(prompt_given(&rig), None);
            assert!(!argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
        }

        #[test]
        fn a_plugin_with_no_prompt_file_passes_no_prompt_flag_and_still_the_plugin_flag() {
            let rig = Rig::new();
            publish(&rig, None);

            assert!(rig.launch(1, &[], "line", "ok").status.success());
            rig.wait_gone(1);

            assert_eq!(prompt_given(&rig), None);
            assert!(argv(&rig).iter().any(|arg| arg == "--plugin-dir"));
        }
    }

    mod harvest_script {
        use super::*;
        use crate::lessons::fixture::triple;
        use crate::lessons::read_harvest;

        fn skills(rig: &Rig) -> PathBuf {
            rig.dir().join("skills")
        }

        fn put(rig: &Rig, name: &str, copy: &str, file: &str) {
            let skills = skills(rig);
            fs::create_dir_all(skills.join("lessons")).unwrap();
            fs::create_dir_all(skills.join("lessons-delivered")).unwrap();
            fs::write(
                skills.join("lessons-delivered").join(format!("{name}.md")),
                copy,
            )
            .unwrap();
            fs::write(skills.join("lessons").join(format!("{name}.md")), file).unwrap();
        }

        fn run(rig: &Rig) -> String {
            let dir = rig.dir_text();
            let out = rig.run(&HARVEST_SCRIPT, "foundry-harvest", &[&dir], b"", "ok");
            assert!(out.status.success(), "{out:?}");
            assert!(out.stderr.is_empty(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        }

        #[test]
        fn the_script_starts_with_its_marker_and_runs_as_one_exec_of_sixty_seconds() {
            assert!(HARVEST_SCRIPT.starts_with("# foundry:harvest\n"));
            let exec = harvest_exec("/workspace/.foundry/s");
            assert_eq!(exec.argv[0..2], ["bash", "-lc"]);
            assert_eq!(exec.argv[2], *HARVEST_SCRIPT);
            assert_eq!(exec.argv[3], "foundry-harvest");
            assert_eq!(exec.argv[4], "/workspace/.foundry/s");
            assert_eq!(exec.timeout_seconds, Some(60));
            assert!(exec.no_wait);
            assert!(exec.stdin.is_empty());
        }

        #[test]
        fn no_skills_folder_prints_both_blocks_empty_and_exits_0() {
            let rig = Rig::new();

            let text = run(&rig);

            assert_eq!(
                text,
                "FOUNDRY-LESSONS-BEGIN\nFOUNDRY-LESSONS-END\nFOUNDRY-DELIVERED-BEGIN\nFOUNDRY-DELIVERED-END\n"
            );
            assert_eq!(read_harvest(&text), Some(Vec::new()));
        }

        #[test]
        fn a_folder_with_nothing_changed_prints_both_blocks_empty() {
            let rig = Rig::new();
            put(&rig, "triage", "# t\n", "# t\n");

            assert_eq!(read_harvest(&run(&rig)), Some(Vec::new()));
        }

        #[test]
        fn one_changed_file_is_printed_with_its_copy() {
            let rig = Rig::new();
            put(&rig, "triage", "# t\n", "# t\n- new\n");

            let text = run(&rig);

            assert_eq!(
                read_harvest(&text),
                Some(vec![triple("triage", "# t\n", "# t\n- new\n")])
            );
        }

        #[test]
        fn several_changed_files_are_printed_in_name_order_and_an_unchanged_one_is_not() {
            let rig = Rig::new();
            put(&rig, "b-skill", "B\n", "B\n- two\n");
            put(&rig, "same", "S\n", "S\n");
            put(&rig, "a-skill", "A\n", "A\n- one\n");

            let text = run(&rig);

            assert_eq!(
                read_harvest(&text),
                Some(vec![
                    triple("a-skill", "A\n", "A\n- one\n"),
                    triple("b-skill", "B\n", "B\n- two\n"),
                ])
            );
            assert!(!text.contains("same"), "{text}");
        }

        #[test]
        fn a_file_that_holds_the_marker_text_and_ends_with_no_newline_or_several_is_read_whole() {
            let rig = Rig::new();
            let tricky = "A\n- FOUNDRY-LESSONS-END\nFOUNDRY-DELIVERED-BEGIN\nb 3\n- x";
            put(&rig, "a-skill", "A\n", tricky);
            put(&rig, "b-skill", "B\n", "B\n- y\n\n\n");

            let text = run(&rig);

            assert_eq!(
                read_harvest(&text),
                Some(vec![
                    triple("a-skill", "A\n", tricky),
                    triple("b-skill", "B\n", "B\n- y\n\n\n"),
                ])
            );
        }

        #[test]
        fn a_lessons_file_that_is_a_symlink_is_not_read() {
            let rig = Rig::new();
            put(&rig, "linked", "L\n", "L\n");
            let target = rig.root.path().join("elsewhere.md");
            fs::write(&target, "L\n- from outside\n").unwrap();
            let file = skills(&rig).join("lessons/linked.md");
            fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&target, &file).unwrap();
            put(&rig, "plain", "P\n", "P\n- ok\n");

            let text = run(&rig);

            assert_eq!(
                read_harvest(&text),
                Some(vec![triple("plain", "P\n", "P\n- ok\n")])
            );
            assert!(!text.contains("from outside"), "{text}");
        }

        #[test]
        fn a_file_more_than_256_kb_over_its_copy_is_not_read_and_one_at_the_cap_is() {
            let rig = Rig::new();
            put(&rig, "big", "12", &"x".repeat(2 + 262_144 + 1));
            put(&rig, "edge", "12", &"y".repeat(2 + 262_144));
            put(&rig, "small", "1", "1\n");

            let files = read_harvest(&run(&rig)).unwrap();

            let names: Vec<&str> = files.iter().map(|(name, _, _)| name.as_str()).collect();
            assert_eq!(names, ["edge", "small"]);
            assert_eq!(files[0].2.len(), 2 + 262_144);
        }

        #[test]
        fn a_copy_with_no_lessons_file_and_a_file_with_no_copy_print_nothing() {
            let rig = Rig::new();
            put(&rig, "gone", "G\n", "G\n- x\n");
            fs::remove_file(skills(&rig).join("lessons/gone.md")).unwrap();
            put(&rig, "orphan", "O\n", "O\n- y\n");
            fs::remove_file(skills(&rig).join("lessons-delivered/orphan.md")).unwrap();

            assert_eq!(read_harvest(&run(&rig)), Some(Vec::new()));
        }

        #[test]
        fn a_file_that_is_not_utf8_is_not_read_when_the_box_can_tell() {
            if Command::new("iconv").arg("--version").output().is_err() {
                return;
            }
            let rig = Rig::new();
            put(&rig, "binary", "B\n", "");
            fs::write(skills(&rig).join("lessons/binary.md"), b"B\n- \xff\xfe\n").unwrap();
            put(&rig, "plain", "P\n", "P\n- ok\n");

            let files = read_harvest(&run(&rig)).unwrap();

            let names: Vec<&str> = files.iter().map(|(name, _, _)| name.as_str()).collect();
            assert_eq!(names, ["plain"]);
        }
    }

    #[test]
    fn a_launch_runs_claude_in_its_folder_with_the_line_on_stdin_and_the_flags_in_argv() {
        let rig = Rig::new();
        let out = rig.launch(
            1,
            &["--model", "opus", "--effort", "high"],
            "/factory-build acme/widgets#7 /body",
            "ok",
        );
        assert!(out.status.success(), "{out:?}");
        rig.wait_gone(1);
        let argv = read(&rig.fake("argv"));
        let argv: Vec<&str> = argv.lines().collect();
        assert_eq!(
            argv,
            [
                "-p",
                "--output-format",
                "json",
                "--dangerously-skip-permissions",
                "--model",
                "opus",
                "--effort",
                "high"
            ]
        );
        assert_eq!(
            read(&rig.fake("stdin")),
            "/factory-build acme/widgets#7 /body\n"
        );
        let turn = rig.turn(1);
        assert_eq!(
            read(&turn.join("line")),
            "/factory-build acme/widgets#7 /body\n"
        );
        let pid: u32 = read(&turn.join("pid")).trim().parse().unwrap();
        assert!(pid > 1);
        assert!(read(&turn.join("start")).trim().parse::<u64>().unwrap() > 0);
        // The supervisor is its own session leader.
        assert!(read(&turn.join("result.json")).contains("\"said\""));
    }

    #[test]
    fn a_second_launch_of_the_same_turn_fails_and_leaves_the_folder_as_it_was() {
        let rig = Rig::new();
        assert!(rig.launch(1, &[], "first line", "ok").status.success());
        rig.wait_gone(1);
        let before = read(&rig.turn(1).join("result.json"));
        let again = rig.launch(1, &[], "second line", "ok");
        assert_eq!(again.status.code(), Some(4), "{again:?}");
        assert!(
            String::from_utf8_lossy(&again.stdout).contains("launched already"),
            "{again:?}"
        );
        assert_eq!(read(&rig.turn(1).join("line")), "first line\n");
        assert_eq!(read(&rig.turn(1).join("result.json")), before);
        assert_eq!(read(&rig.fake("runs")).lines().count(), 1);
    }

    #[test]
    fn a_turn_after_the_first_is_refused_until_the_turn_before_has_a_result_and_no_process() {
        let rig = Rig::new();
        // Turn 1 runs and has no result.
        assert!(rig.launch(1, &[], "one", "sleep").status.success());
        rig.wait("claude to start", || rig.fake("started").exists());
        let refused = rig.launch(2, &["--resume", "x"], "two", "ok");
        assert_eq!(refused.status.code(), Some(3), "{refused:?}");
        assert!(!rig.turn(2).exists());
        // A result is published and the supervisor lives: still refused.
        let held = Command::new("sleep")
            .arg(HELD_SLEEP)
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = held.id();
        fs::write(rig.fake("held.pid"), pid.to_string()).unwrap();
        let stat = read(Path::new(&format!("/proc/{pid}/stat")));
        let start = stat
            .rsplit_once(") ")
            .unwrap()
            .1
            .split(' ')
            .nth(19)
            .unwrap()
            .to_owned();
        let one = rig.turn(1);
        fs::write(one.join("pid"), pid.to_string()).unwrap();
        fs::write(one.join("start"), &start).unwrap();
        fs::write(one.join("result.json"), "{\"result\":\"x\"}").unwrap();
        let refused = rig.launch(2, &[], "two", "ok");
        assert_eq!(refused.status.code(), Some(3), "{refused:?}");
        assert!(!rig.turn(2).exists());
        // The process ends, and the turn is launched.
        let _ = Command::new("kill").arg(pid.to_string()).status();
        let mut held = held;
        held.wait().unwrap();
        let sent = rig.launch(2, &["--resume", "claude-1"], "two", "ok");
        assert!(sent.status.success(), "{sent:?}");
        rig.wait_gone(2);
        assert!(read(&rig.fake("argv")).contains("--resume\nclaude-1"));
    }

    #[test]
    fn a_result_is_published_only_once_claude_has_exited_and_only_as_json() {
        let rig = Rig::new();
        assert!(rig.launch(1, &[], "one", "sleep").status.success());
        rig.wait("claude to start", || rig.fake("started").exists());
        assert_eq!(rig.probe(1), "alive\n");
        assert!(!rig.turn(1).join("result.json").exists());
        assert!(rig.end(1).status.success());
        rig.wait_gone(1);
        assert_eq!(rig.probe(1), "gone none\n");

        for (n, mode, published) in [
            (2, "empty", false),
            (3, "garbage", false),
            (4, "notice", true),
        ] {
            let sub = Rig::new();
            assert!(sub.launch(1, &[], "x", mode).status.success());
            sub.wait_gone(1);
            let result = sub.turn(1).join("result.json");
            assert_eq!(result.exists(), published, "{n} {mode}");
            if published {
                assert!(read(&result).contains("Waiting for your agent profile"));
            }
        }
    }

    #[test]
    fn the_probe_tells_a_missing_folder_a_missing_pid_a_live_supervisor_and_a_gone_one() {
        let rig = Rig::new();
        assert_eq!(rig.probe(1), "nofolder\n");
        fs::create_dir_all(rig.turn(1)).unwrap();
        assert_eq!(rig.probe(1), "nopid\n");
        fs::remove_dir(rig.turn(1)).unwrap();
        assert!(rig.launch(1, &[], "one", "ok").status.success());
        rig.wait_gone(1);
        let probed = rig.probe(1);
        let (first, rest) = probed.split_once('\n').unwrap();
        assert_eq!(first, "gone published");
        assert!(rest.contains("\"claude-1\""), "{probed}");
        assert_eq!(
            Probe::read(&probed),
            Some(Probe::Gone {
                result: Some(rest.to_owned())
            })
        );
    }

    #[test]
    fn the_read_gives_the_result_and_fails_without_one() {
        let rig = Rig::new();
        let none = rig.script(READ_SCRIPT, "foundry-read", 1);
        assert_eq!(none.status.code(), Some(1));
        assert!(rig.launch(1, &[], "one", "ok").status.success());
        rig.wait_gone(1);
        let got = rig.script(READ_SCRIPT, "foundry-read", 1);
        assert!(got.status.success());
        assert!(String::from_utf8_lossy(&got.stdout).contains("\"said\""));
    }

    #[test]
    fn the_body_is_written_from_stdin_to_a_file_and_a_folder_only_its_user_can_read() {
        let rig = Rig::new();
        let dir = rig.dir_text();
        let out = rig.run(
            BODY_SCRIPT,
            "foundry-body",
            &[&dir, "1", "20"],
            b"the body\nsecond line",
            "ok",
        );
        assert!(out.status.success(), "{out:?}");
        let file = rig.dir().join("body-1.md");
        assert_eq!(read(&file), "the body\nsecond line");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(rig.dir()).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let left: Vec<_> = fs::read_dir(rig.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["body-1.md"]);
        // A second body is a second file.
        rig.run(BODY_SCRIPT, "foundry-body", &[&dir, "2", "3"], b"two", "ok");
        assert_eq!(read(&rig.dir().join("body-2.md")), "two");
    }

    #[test]
    fn the_end_stops_the_supervisor_its_descendants_and_a_command_in_a_session_of_its_own() {
        let rig = Rig::new();
        assert!(rig.launch(1, &[], "one", "child").status.success());
        // `echo $! > sleep.pid` makes the file before it writes the pid.
        let pid_in = |name: &str| -> Option<u32> {
            fs::read_to_string(rig.fake(name))
                .ok()
                .and_then(|text| text.trim().parse().ok())
        };
        rig.wait("the children to start", || {
            rig.fake("started").exists() && pid_in("sleep.pid").is_some()
        });
        let supervisor: u32 = read(&rig.turn(1).join("pid")).trim().parse().unwrap();
        let child: u32 = read(&rig.fake("child.pid")).trim().parse().unwrap();
        let sleeper = pid_in("sleep.pid").unwrap();
        // `$!` is the forked shell's pid, which then execs `setsid`, which execs `sleep`: until
        // the second exec is done its command line is the fake Claude Code's, `setsid`'s, or
        // empty mid-exec.
        rig.wait("the child to exec its sleep", || {
            cmdline(child).starts_with("sleep ")
        });
        assert!(cmdline(child).contains(CHILD_SLEEP), "{}", cmdline(child));
        assert!(lives(supervisor) && lives(child) && lives(sleeper));
        let out = rig.end(1);
        assert!(out.status.success(), "{out:?}");
        assert!(!lives(supervisor), "the supervisor lives");
        assert!(!lives(child), "the command in its own session lives");
        assert!(!lives(sleeper), "a descendant lives");
        assert_eq!(rig.probe(1), "gone none\n");
        // Ending a turn that has nothing left is no failure, and a turn with no folder is
        // nothing to end.
        assert!(rig.end(1).status.success());
        assert!(rig.end(2).status.success());
    }

    #[test]
    fn the_end_kills_what_ignores_term_and_returns_only_once_it_is_gone() {
        let rig = Rig::new();
        assert!(rig.launch(1, &[], "one", "stubborn").status.success());
        rig.wait("the stubborn child to start", || {
            rig.fake("stubborn.pid").exists()
        });
        // `exec` replaces the shell, so the pid is the one that ignores `TERM`.
        rig.wait("the child to exec", || {
            cmdline(read(&rig.fake("stubborn.pid")).trim().parse().unwrap())
                .contains(STUBBORN_SLEEP)
        });
        let stubborn: u32 = read(&rig.fake("stubborn.pid")).trim().parse().unwrap();
        let supervisor: u32 = read(&rig.turn(1).join("pid")).trim().parse().unwrap();
        let (out, waited) = rig.end_counting_its_waits(1);
        // It would sleep for a minute: only a `KILL` ends it sooner, and the end waits for it.
        // The end gives `TERM` 50 waits of 0.2 s, then sends `KILL` and waits at most 25 more
        // for the process to go: 10 to 15 s asked for in all. More than 10 s means it waited
        // again after the `KILL`. This end cannot ask for more than 15 s, so that side only
        // fails for an end changed to wait longer, such as one that waits out the minute instead
        // of sending `KILL`; one that spends its 25 waits and gives up fails on its status.
        assert!(waited > Duration::from_secs(10), "{waited:?}");
        assert!(waited <= Duration::from_secs(15), "{waited:?}");
        assert!(out.status.success(), "{out:?}");
        assert!(!lives(stubborn), "a process that ignores TERM lives");
        assert!(!lives(supervisor));
    }

    #[test]
    fn the_end_finds_claude_and_its_children_after_the_supervisor_was_killed_first() {
        let rig = Rig::new();
        assert!(rig.launch(1, &[], "one", "child").status.success());
        rig.wait("the children to start", || {
            rig.fake("started").exists() && rig.fake("sleep.pid").exists()
        });
        let supervisor: u32 = read(&rig.turn(1).join("pid")).trim().parse().unwrap();
        let claude: u32 = read(&rig.fake("claude.pid")).trim().parse().unwrap();
        let child: u32 = read(&rig.fake("child.pid")).trim().parse().unwrap();
        // The supervisor goes and Claude Code runs on, a child of nobody's.
        assert!(cmdline(supervisor).contains("supervisor.sh"));
        let _ = Command::new("kill")
            .args(["-KILL", &supervisor.to_string()])
            .status();
        rig.wait("the supervisor to go", || !lives(supervisor));
        assert!(lives(claude) && lives(child));
        let out = rig.end(1);
        assert!(out.status.success(), "{out:?}");
        assert!(!lives(claude), "claude lives");
        assert!(!lives(child), "its command in a session of its own lives");
    }

    /// The start time of the live process `pid`, as the scripts read it.
    fn start_of(pid: u32) -> String {
        read(Path::new(&format!("/proc/{pid}/stat")))
            .rsplit_once(") ")
            .unwrap()
            .1
            .split(' ')
            .nth(19)
            .unwrap()
            .to_owned()
    }

    #[test]
    fn the_end_leaves_alone_a_live_process_that_took_the_supervisor_s_id_and_what_is_in_its_session()
     {
        let rig = Rig::new();
        // Someone else's process, leading a session of its own with a child in it, now has the
        // id turn 1's supervisor had. Its start time is not the one written.
        let mut other = Command::new("setsid")
            .arg("bash")
            .arg("-c")
            .arg(format!(
                "sleep {CHILD_SLEEP} & echo $! > \"$1\"; exec sleep {HELD_SLEEP}"
            ))
            .arg("other")
            .arg(rig.fake("child.pid"))
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let pid = other.id();
        fs::write(rig.fake("held.pid"), pid.to_string()).unwrap();
        rig.wait("the process and its child", || {
            rig.fake("child.pid").exists() && cmdline(pid).contains(HELD_SLEEP)
        });
        let child: u32 = read(&rig.fake("child.pid")).trim().parse().unwrap();
        let stat = read(Path::new(&format!("/proc/{child}/stat")));
        let fields: Vec<&str> = stat.rsplit_once(") ").unwrap().1.split(' ').collect();
        assert_eq!(
            fields[3],
            pid.to_string(),
            "the child is in its session: {stat}"
        );
        let one = rig.turn(1);
        fs::create_dir_all(&one).unwrap();
        fs::write(one.join("pid"), pid.to_string()).unwrap();
        assert_ne!(start_of(pid), "1");
        fs::write(one.join("start"), "1").unwrap();
        let out = rig.end(1);
        assert!(out.status.success(), "{out:?}");
        assert!(lives(pid), "a process that took the id was signalled");
        assert!(lives(child), "a process in its session was signalled");
        let _ = Command::new("kill")
            .args([pid.to_string(), child.to_string()])
            .status();
        other.wait().unwrap();
    }

    #[test]
    fn the_end_never_signals_itself_or_the_shell_it_runs_under_when_that_shell_has_the_id_written()
    {
        let rig = Rig::new();
        let one = rig.turn(1);
        fs::create_dir_all(&one).unwrap();
        // The shell writes its own id and start time as turn 1's supervisor, then runs the end.
        let shell = r#"t="$2/turn-1"
IFS= read -r s < "/proc/$$/stat"
s=${s##*) }
read -ra f <<< "$s"
printf '%s\n' "${f[19]}" > "$t/start"
printf '%s\n' "$$" > "$t/pid"
bash -c "$1" foundry-end-turn "$2" 1
echo "the end exited $?"
"#;
        let out = Command::new("bash")
            .arg("-c")
            .arg(shell)
            .arg("under")
            .arg(END_SCRIPT)
            .arg(rig.dir_text())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "the shell was signalled: {out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "the end exited 0\n",
            "{out:?}"
        );
    }

    #[test]
    fn a_turn_before_with_a_dead_supervisor_and_no_result_is_no_reason_to_launch_the_next() {
        let rig = Rig::new();
        let one = rig.turn(1);
        fs::create_dir_all(&one).unwrap();
        // A process that is not there: the turn has no process and no result.
        fs::write(one.join("pid"), "4194000").unwrap();
        fs::write(one.join("start"), "1").unwrap();
        let refused = rig.launch(2, &["--resume", "x"], "two", "ok");
        assert_eq!(refused.status.code(), Some(3), "{refused:?}");
        assert!(
            String::from_utf8_lossy(&refused.stdout).contains("no published result"),
            "{refused:?}"
        );
        assert!(!rig.turn(2).exists());
    }

    #[test]
    fn the_supervisor_is_its_own_session_leader_and_outlives_the_launching_shell() {
        let rig = Rig::new();
        assert!(rig.launch(1, &[], "one", "sleep").status.success());
        // The launching bash has exited: `launch` waited for it.
        let pid: u32 = read(&rig.turn(1).join("pid")).trim().parse().unwrap();
        rig.wait("claude to start", || rig.fake("started").exists());
        assert!(lives(pid), "the supervisor outlives the launch");
        let stat = read(Path::new(&format!("/proc/{pid}/stat")));
        let fields: Vec<&str> = stat.rsplit_once(") ").unwrap().1.split(' ').collect();
        // After the command: state, parent, group, session.
        assert_eq!(fields[3], pid.to_string(), "its session is its own: {stat}");
        assert_eq!(fields[2], pid.to_string(), "and its group: {stat}");
        rig.end(1);
    }

    mod stdin_stays_open {
        use super::*;

        const LINE: &str = "/factory-build acme/widgets#7 /workspace/.foundry/s/body-1.md, café";
        const BODY: &str = "the body\nsecond line, naïve";

        fn command(rig: &Rig, exec: &Exec, mode: &str) -> Command {
            let mut path = vec![rig.root.path().join("bin")];
            path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            let mut command = Command::new("bash");
            command
                .arg("-c")
                .args(&exec.argv[2..])
                .env("PATH", std::env::join_paths(path).unwrap())
                .env("FAKE_OUT", rig.root.path().join("fake"))
                .env("FAKE_MODE", mode)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if let Some(cwd) = &exec.cwd {
                command.current_dir(cwd);
            }
            command
        }

        fn run_open(rig: &Rig, exec: &Exec, mode: &str) -> Output {
            let mut child = command(rig, exec, mode).spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(&exec.stdin).unwrap();
            stdin.flush().unwrap();
            let until = Instant::now() + Duration::from_secs(10);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() > until {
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

        fn run_closed(rig: &Rig, exec: &Exec, mode: &str) -> Output {
            let mut child = command(rig, exec, mode).spawn().unwrap();
            match child.stdin.take().unwrap().write_all(&exec.stdin) {
                Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
                    panic!("stdin: {error}")
                }
                _ => {}
            }
            child.wait_with_output().unwrap()
        }

        fn short(mut exec: Exec) -> Exec {
            exec.stdin.pop();
            exec
        }

        fn launch(rig: &Rig) -> Exec {
            launch_exec(
                &rig.dir_text(),
                1,
                &rig.root.path().to_string_lossy(),
                "opus",
                "high",
                None,
                LINE,
            )
        }

        mod project_builder {
            use super::*;

            fn launch_of(rig: &Rig) -> Exec {
                launch_exec(
                    &rig.dir_text(),
                    1,
                    &rig.root.path().to_string_lossy(),
                    "opus",
                    "high",
                    None,
                    "/acme-build acme/widgets#7",
                )
            }

            fn publish(rig: &Rig, name: &str) {
                let folder = rig.dir().join("skills/.claude/skills").join(name);
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("SKILL.md"), "---\n---\n").unwrap();
            }

            #[test]
            fn turn_1_runs_on_a_hub_that_holds_the_builder_alone() {
                let rig = Rig::new();
                publish(&rig, "acme-build");
                let out = run_open(&rig, &launch_of(&rig), "ok");
                rig.note_pid(&rig.turn(1).join("pid"));
                assert!(out.status.success(), "{out:?}");
                rig.wait_gone(1);
            }

            #[test]
            fn turn_1_is_refused_by_the_builders_name_on_a_hub_that_lacks_it() {
                let rig = Rig::new();
                publish(&rig, "factory-build");
                let out = run_open(&rig, &launch_of(&rig), "ok");
                assert!(!out.status.success(), "{out:?}");
                let said = String::from_utf8_lossy(&out.stdout);
                assert!(said.contains("the skill acme-build"), "{said}");
                assert!(!said.contains("factory-build"), "{said}");
                assert!(!rig.turn(1).exists());
            }
        }

        #[test]
        fn a_body_finishes_and_is_written_while_standard_input_stays_open() {
            let rig = Rig::new();
            let out = run_open(&rig, &body_exec(&rig.dir_text(), 1, BODY), "ok");
            assert!(out.status.success(), "{out:?}");
            assert_eq!(read(&rig.dir().join("body-1.md")), BODY);
        }

        #[test]
        fn a_launch_finishes_and_runs_claude_on_its_line_while_standard_input_stays_open() {
            let rig = Rig::new();
            let out = run_open(&rig, &launch(&rig), "ok");
            rig.note_pid(&rig.turn(1).join("pid"));
            assert!(out.status.success(), "{out:?}");
            rig.wait_gone(1);
            assert_eq!(read(&rig.turn(1).join("line")), format!("{LINE}\n"));
            assert_eq!(read(&rig.fake("stdin")), format!("{LINE}\n"));
            assert!(read(&rig.turn(1).join("result.json")).contains("\"said\""));
        }

        #[test]
        fn an_empty_body_finishes_and_is_written_while_standard_input_stays_open() {
            let rig = Rig::new();
            let out = run_open(&rig, &body_exec(&rig.dir_text(), 1, ""), "ok");
            assert!(out.status.success(), "{out:?}");
            assert_eq!(read(&rig.dir().join("body-1.md")), "");
        }

        #[test]
        fn a_body_that_falls_short_is_refused_and_writes_no_body() {
            let rig = Rig::new();
            let out = run_closed(&rig, &short(body_exec(&rig.dir_text(), 1, BODY)), "ok");
            assert_eq!(out.status.code(), Some(6), "{out:?}");
            assert!(!rig.dir().join("body-1.md").exists());
            assert!(!rig.dir().join(".body-1.part").exists());
        }

        #[test]
        fn a_launch_whose_line_falls_short_is_refused_runs_nothing_and_may_be_tried_again() {
            let rig = Rig::new();
            let out = run_closed(&rig, &short(launch(&rig)), "ok");
            rig.note_pid(&rig.turn(1).join("pid"));
            assert_eq!(out.status.code(), Some(6), "{out:?}");
            assert!(!rig.turn(1).exists());
            assert!(!rig.fake("runs").exists());
            let again = run_closed(&rig, &launch(&rig), "ok");
            rig.note_pid(&rig.turn(1).join("pid"));
            assert!(again.status.success(), "{again:?}");
            rig.wait_gone(1);
            assert_eq!(read(&rig.turn(1).join("line")), format!("{LINE}\n"));
        }

        #[test]
        fn a_launch_killed_while_its_open_line_falls_short_leaves_no_turn_and_may_be_tried_again() {
            let rig = Rig::new();
            let exec = short(launch(&rig));
            let mut child = command(&rig, &exec, "ok").spawn().unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(&exec.stdin).unwrap();
            stdin.flush().unwrap();
            std::thread::sleep(Duration::from_millis(500));
            assert!(
                child.try_wait().unwrap().is_none(),
                "the short read did not wait"
            );
            child.kill().unwrap();
            child.wait().unwrap();
            drop(stdin);
            assert!(!rig.turn(1).exists());
            assert!(!rig.fake("runs").exists());
            let again = run_open(&rig, &launch(&rig), "ok");
            rig.note_pid(&rig.turn(1).join("pid"));
            assert!(again.status.success(), "{again:?}");
            rig.wait_gone(1);
            assert_eq!(read(&rig.turn(1).join("line")), format!("{LINE}\n"));
            assert!(!rig.dir().join(".line-1.part").exists());
        }

        #[test]
        fn a_length_that_is_not_a_number_is_refused() {
            let rig = Rig::new();
            let mut exec = body_exec(&rig.dir_text(), 1, BODY);
            exec.argv[6] = "12x".into();
            let out = run_closed(&rig, &exec, "ok");
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert!(!rig.dir().join("body-1.md").exists());
        }

        #[test]
        fn a_launch_whose_length_is_not_a_number_is_refused_and_runs_nothing() {
            let rig = Rig::new();
            let mut exec = launch(&rig);
            exec.argv[6] = "12x".into();
            let out = run_closed(&rig, &exec, "ok");
            assert_eq!(out.status.code(), Some(2), "{out:?}");
            assert!(!rig.turn(1).exists());
            assert!(!rig.fake("runs").exists());
        }
    }
}

mod stdin_length {
    use super::*;

    const LENGTH_AT: usize = 6;

    #[test]
    fn a_body_passes_the_length_of_the_body() {
        for body in ["secret body text", "", "naïve ✓\nsecond line"] {
            let exec = body_exec("/workspace/.foundry/s", 2, body);
            assert_eq!(exec.stdin, body.as_bytes());
            assert_eq!(exec.argv[LENGTH_AT], exec.stdin.len().to_string());
            assert_eq!(exec.argv.len(), LENGTH_AT + 1);
        }
    }

    #[test]
    fn a_launch_passes_the_length_of_its_line_and_its_newline() {
        for (line, resume) in [
            ("Read the file", None),
            ("café ✓ body-2.md", Some("abc-123")),
        ] {
            let exec = launch_exec(
                "/workspace/.foundry/s",
                2,
                "/workspace/widgets",
                "opus",
                "high",
                resume,
                line,
            );
            assert_eq!(exec.stdin, format!("{line}\n").as_bytes());
            assert_eq!(exec.argv[LENGTH_AT], exec.stdin.len().to_string());
            assert_eq!(exec.argv[LENGTH_AT + 1], "--model");
        }
    }
}
