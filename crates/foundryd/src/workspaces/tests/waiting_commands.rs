use super::*;

const SHELLS: [&str; 2] = ["/bin/sh", "bash"];

const SAYS: &str = r#"says() {
  n=0
  while [ "$n" -lt "$3" ]; do
    printf %s "$2" > "$FOUNDRY_HOLD_DIR/.$1.new"
    mv "$FOUNDRY_HOLD_DIR/.$1.new" "$FOUNDRY_HOLD_DIR/$1"
    sleep 0.5
    n=$((n + 1))
  done
}
"#;

struct Ended {
    shell: &'static str,
    tail: String,
    code: i32,
    took: Duration,
}

fn run(stub: &str, limit: u64, command: &str) -> Vec<Ended> {
    std::thread::scope(|scope| {
        let started: Vec<_> = SHELLS
            .iter()
            .map(|shell| scope.spawn(move || run_in(shell, stub, limit, command)))
            .collect();
        started
            .into_iter()
            .map(|ended| ended.join().unwrap())
            .collect()
    })
}

fn run_in(shell: &'static str, stub: &str, limit: u64, command: &str) -> Ended {
    let started = Instant::now();
    let ran = std::process::Command::new(shell)
        .args([
            "-c",
            &format!("exec 2>&1\n{stub}\n{SETUP_LIMITED}"),
            "setup",
        ])
        .arg(limit.to_string())
        .arg(format!("{SAYS}{command}"))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    Ended {
        shell,
        tail: String::from_utf8(ran.stdout).unwrap(),
        code: ran.status.code().unwrap(),
        took: started.elapsed(),
    }
}

impl Ended {
    fn took_between(&self, least: f64, most: f64) {
        let took = self.took.as_secs_f64();
        assert!(
            (least..most).contains(&took),
            "{}: {took} s: {:?}",
            self.shell,
            self.tail
        );
    }

    fn was_stopped(&self, limit: u64) {
        assert_eq!(self.code, 124, "{}: {:?}", self.shell, self.tail);
        assert!(
            self.tail
                .ends_with(&format!(" ran past {limit} s and was stopped\n")),
            "{}: {:?}",
            self.shell,
            self.tail
        );
    }

    fn blames_the_kernel(&self) -> bool {
        assert_eq!(self.code, 3, "{}: {:?}", self.shell, self.tail);
        self.tail
            .contains("setup: the machine killed a process for lack of memory while ")
    }
}

#[test]
fn a_command_that_waits_longer_than_its_limit_and_then_compiles_passes() {
    for ended in run("", 4, "says 1 waiting 11; says 1 running 2") {
        assert_eq!(ended.code, 0, "{}: {:?}", ended.shell, ended.tail);
        assert!(ended.tail.ends_with("setup passed\n"), "{:?}", ended.tail);
        ended.took_between(6.0, 12.0);
    }
}

#[test]
fn a_command_that_never_gets_memory_is_stopped_at_twice_its_limit() {
    for ended in run("", 4, "says 1 waiting 120") {
        ended.was_stopped(4);
        ended.took_between(7.9, 11.0);
    }
}

#[test]
fn a_waiting_compile_beside_a_running_one_spares_no_time() {
    for ended in run("", 4, "says 1 running 120 & says 2 waiting 120") {
        ended.was_stopped(4);
        ended.took_between(4.0, 6.5);
    }
}

#[test]
fn the_time_after_the_wait_still_counts_to_the_limit() {
    for ended in run(
        "",
        5,
        "says 1 waiting 5; rm \"$FOUNDRY_HOLD_DIR/1\"; sleep 60",
    ) {
        ended.was_stopped(5);
        ended.took_between(6.0, 9.5);
    }
}

#[test]
fn a_command_whose_waiting_compile_was_killed_is_stopped_as_if_it_no_longer_waits() {
    for ended in run("", 10, "(says 1 waiting 4); sleep 60") {
        ended.was_stopped(10);
        ended.took_between(12.0, 18.5);
    }
}

#[test]
fn a_kill_while_the_command_only_waited_is_not_the_commands() {
    let counted = tempfile::tempdir().unwrap();
    let count = counted.path().join("vmstat");
    let stub = format!(
        "awk() {{ case \"$*\" in *' /proc/vmstat') command awk \"$1\" '{0}'.$$;; *) command awk \"$@\";; esac; }}\n\
         printf 'oom_kill 7\\n' > '{0}'.$$\nexport COUNT='{0}'.$$",
        count.display()
    );
    let kills = |count: u32| format!("printf 'oom_kill {count}\\n' > \"$COUNT\"");
    let waited = format!("says 1 waiting 5; {}; says 1 waiting 5; exit 3", kills(9));
    for ended in run(&stub, 30, &waited) {
        assert!(
            !ended.blames_the_kernel(),
            "{}: {:?}",
            ended.shell,
            ended.tail
        );
    }
    let ran = format!("says 1 running 5; {}; says 1 running 5; exit 3", kills(9));
    for ended in run(&stub, 30, &ran) {
        assert!(
            ended.blames_the_kernel(),
            "{}: {:?}",
            ended.shell,
            ended.tail
        );
    }
    let both = format!(
        "says 1 waiting 5; {}; says 1 waiting 5; says 1 running 3; {}; exit 3",
        kills(9),
        kills(10)
    );
    for ended in run(&stub, 30, &both) {
        assert!(
            ended.blames_the_kernel(),
            "{}: {:?}",
            ended.shell,
            ended.tail
        );
    }
}

#[test]
fn nothing_the_watcher_started_outlives_the_command() {
    let marker = tempfile::tempdir().unwrap();
    let named = marker.path().display().to_string();
    for command in ["says 1 waiting 4", "sleep 60"] {
        for ended in run("", 2, &format!("{command}; : {named}")) {
            let out = Command::new("ps")
                .args(["-A", "-o", "args="])
                .output()
                .unwrap();
            let all = String::from_utf8_lossy(&out.stdout).into_owned();
            let left: Vec<&str> = all.lines().filter(|args| args.contains(&named)).collect();
            assert!(left.is_empty(), "{}: {left:?}", ended.shell);
        }
    }
}
