use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use foundryd::checks::answer::Finding;
use foundryd::checks::package::Package;
use foundryd::checks::{
    Check, Earlier, Input, Issue, Outcome, PullRequest, Reason, Runner, Verdict,
};
use foundryd::clock::{self, Clock};
use serde_json::{Value, json};

const HEAD: &str = "3f1c0de";
const SECRET: &str = "s3cret-value-of-the-check";

const FAKE_BWRAP: &str = r#"#!/bin/sh
folder= starter= proxy=
while [ "$1" != "--" ]; do
  if [ "$1" = "--ro-bind" ]; then
    case "$3" in
      /check) folder=$2 ;;
      /run/foundryd) starter=$2 ;;
      /run/proxy) proxy=$2 ;;
    esac
  fi
  shift
done
shift 3
if [ -n "$proxy" ]; then shift 2; set -- --proxy "$proxy" "$@"; fi
cd "$folder" || exit 1
exec "$starter" check-start "$@"
"#;

struct Fixture {
    dir: tempfile::TempDir,
    package: Package,
    secrets: BTreeMap<String, String>,
    bwrap: Option<PathBuf>,
    clock: Arc<dyn Clock>,
}

fn program(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn temp_root() -> PathBuf {
    match std::env::var_os("TMPDIR").map(PathBuf::from) {
        Some(root) if !root.starts_with("/var/folders") => root,
        _ => PathBuf::from("/tmp"),
    }
}

fn check(script: &str) -> Fixture {
    let dir = tempfile::tempdir_in(temp_root()).unwrap();
    for folder in ["package", "checkout", "scratch"] {
        std::fs::create_dir(dir.path().join(folder)).unwrap();
    }
    std::fs::write(dir.path().join("diff"), "").unwrap();
    program(
        &dir.path().join("package/check"),
        &format!("#!/bin/sh\n{script}\n"),
    );
    let bwrap = dir.path().join("bwrap");
    program(&bwrap, FAKE_BWRAP);
    Fixture {
        package: Package {
            name: "semgrep".into(),
            version: "1.4.0".into(),
            contract: 1,
            stage: "review".into(),
            run: vec!["./check".into()],
            minutes: 10,
            network: false,
            secrets: Vec::new(),
        },
        secrets: BTreeMap::new(),
        bwrap: Some(bwrap),
        clock: clock::system(),
        dir,
    }
}

fn says(answer: &Value) -> Fixture {
    check(&format!("cat <<'END'\n{answer}\nEND"))
}

impl Fixture {
    fn runner(&self) -> Runner {
        Runner::new(
            self.bwrap.clone(),
            PathBuf::from(env!("CARGO_BIN_EXE_foundryd")),
            self.dir.path().join("scratch"),
            self.clock.clone(),
        )
    }

    fn run(&self) -> Outcome {
        self.runner().run(&Check {
            package: &self.package,
            folder: &self.dir.path().join("package"),
            checkout: &self.dir.path().join("checkout"),
            diff: &self.dir.path().join("diff"),
            input: &Input {
                repo: "acme/shop".into(),
                issue: Issue {
                    key: "ISS-123".into(),
                    title: "a title".into(),
                    body: "a body".into(),
                },
                pull_request: PullRequest {
                    number: 41,
                    title: "a change".into(),
                    body: "why".into(),
                },
                base: "main".into(),
                head: HEAD.into(),
                earlier: vec![Earlier {
                    from: "semgrep".into(),
                    id: "one".into(),
                    text: "it was".into(),
                }],
            },
            secrets: &self.secrets,
        })
    }

    fn left(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("scratch"))
            .unwrap()
            .count()
    }

    fn seen(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join("package").join(name)).unwrap()
    }
}

fn pass() -> Value {
    json!({"contract": 1, "head": HEAD, "result": "pass"})
}

fn pass_after(script: &str) -> Fixture {
    check(&format!("{script}\ncat <<'END'\n{}\nEND", pass()))
}

#[test]
fn a_check_passes_or_gives_its_findings() {
    let outcome = says(&pass()).run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
    let outcome = says(&json!({"contract": 1, "head": HEAD, "result": "findings",
        "findings": [{"id": "a", "path": "src/db.rs", "line": 4, "title": "t"}]}))
    .run();
    assert_eq!(
        outcome.verdict,
        Verdict::Findings(vec![Finding {
            id: "a".into(),
            path: Some("src/db.rs".into()),
            line: Some(4),
            title: "t".into(),
            fix: None,
        }])
    );
}

#[test]
fn it_starts_in_its_folder_with_its_words_as_they_are_and_the_input_on_stdin() {
    let mut fixture = pass_after("cat > input\nprintf '%s\\n' \"$@\" > words\npwd > where");
    fixture.package.run = ["./check", "a b", "$(id)", "; id", "--"]
        .map(str::to_owned)
        .into();
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
    assert_eq!(fixture.seen("words"), "a b\n$(id)\n; id\n--\n");
    assert!(fixture.seen("where").trim_end().ends_with("/package"));
    assert_eq!(
        serde_json::from_str::<Value>(&fixture.seen("input")).unwrap(),
        json!({
            "contract": 1,
            "stage": "review",
            "repo": "acme/shop",
            "issue": {"key": "ISS-123", "title": "a title", "body": "a body"},
            "pull_request": {"number": 41, "title": "a change", "body": "why"},
            "base": "main",
            "head": HEAD,
            "checkout": "/checkout",
            "diff": "/diff",
            "earlier": [{"from": "semgrep", "id": "one", "text": "it was"}],
        })
    );
}

#[test]
fn its_environment_holds_its_named_secrets_and_the_fixed_names_only() {
    let mut fixture = pass_after("/usr/bin/env > environment");
    fixture.package.secrets = vec!["TOKEN".into(), "HOME".into()];
    fixture.secrets = [
        ("TOKEN", SECRET),
        ("HOME", "/elsewhere"),
        ("OTHER", "not-named"),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into();
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
    let seen = fixture.seen("environment");
    let mut lines: Vec<&str> = seen
        .lines()
        .filter(|line| {
            !["PWD=", "SHLVL=", "_=", "OLDPWD="]
                .iter()
                .any(|shell| line.starts_with(shell))
        })
        .collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "HOME=/home/check",
            "PATH=/usr/local/bin:/usr/bin:/bin",
            "TMPDIR=/tmp",
            &format!("TOKEN={SECRET}"),
        ]
    );
}

#[test]
fn a_name_the_sandbox_adds_to_its_environment_does_not_reach_the_check() {
    let fixture = pass_after("/usr/bin/env > environment");
    program(
        fixture.bwrap.as_ref().unwrap(),
        &FAKE_BWRAP.replacen('\n', "\nexport ADDED=by-the-sandbox\n", 1),
    );
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
    let seen = fixture.seen("environment");
    assert!(seen.contains("HOME=/home/check"), "{seen}");
    assert!(!seen.contains("ADDED"), "{seen}");
}

#[test]
fn a_secret_is_on_no_command_line_and_in_no_environment_of_the_sandbox() {
    let mut fixture = pass_after("true");
    fixture.package.secrets = vec!["TOKEN".into()];
    fixture.secrets = [("TOKEN".to_owned(), SECRET.to_owned())].into();
    let seen = fixture.dir.path().join("seen");
    program(
        fixture.bwrap.as_ref().unwrap(),
        &FAKE_BWRAP.replacen(
            "\n",
            &format!(
                "\n{{ printf '%s\\n' \"$@\"; /usr/bin/env; }} > '{}'\n",
                seen.display()
            ),
            1,
        ),
    );
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
    let seen = std::fs::read_to_string(seen).unwrap();
    assert!(seen.contains("check-start"));
    assert!(!seen.contains(SECRET));
    let names: Vec<&str> = seen
        .lines()
        .skip_while(|line| *line != "./check")
        .skip(1)
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .filter(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name))
        .collect();
    assert_eq!(names, ["PATH"]);
}

#[test]
fn a_run_that_gives_no_answer_says_why_with_its_own_code() {
    let answer = |change: Value| {
        let mut whole = pass();
        for (name, value) in change.as_object().unwrap() {
            whole[name] = value.clone();
        }
        says(&whole)
    };
    let one = json!([{"id": "a", "title": "t"}]);
    let many: Vec<Value> = (0..51)
        .map(|n| json!({"id": n.to_string(), "title": "t"}))
        .collect();
    for (fixture, reason) in [
        (pass_after("exit 3"), Reason::ExitStatus),
        (pass_after("kill -9 $$"), Reason::ExitStatus),
        (
            pass_after("head -c 1048577 /dev/zero"),
            Reason::OutputTooLarge,
        ),
        (
            pass_after("head -c 1100000 /dev/zero >&2"),
            Reason::OutputTooLarge,
        ),
        (check("echo no"), Reason::AnswerInvalid),
        (check("true"), Reason::AnswerInvalid),
        (answer(json!({"head": "other"})), Reason::WrongHead),
        (answer(json!({"contract": 2})), Reason::WrongContract),
        (answer(json!({"findings": one})), Reason::PassWithFindings),
        (answer(json!({"result": "findings"})), Reason::FindingsEmpty),
        (
            answer(json!({"result": "findings", "findings": many})),
            Reason::TooManyFindings,
        ),
    ] {
        let outcome = fixture.run();
        assert_eq!(
            outcome.verdict,
            Verdict::CouldNotRun(reason),
            "{} {}",
            outcome.detail,
            outcome.output
        );
        assert_eq!(fixture.left(), 0);
    }
}

#[test]
fn an_answer_of_exactly_one_mebibyte_is_read() {
    let size = pass().to_string().len();
    let fixture = check(&format!(
        "printf '%s' '{}'\nhead -c {} /dev/zero | tr '\\0' ' '",
        pass(),
        (1 << 20) - size
    ));
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{}", outcome.detail);
}

#[test]
fn a_command_that_does_not_exist_is_a_failed_run_and_not_a_missing_sandbox() {
    let mut fixture = pass_after("true");
    for run in [vec!["./none".to_owned()], Vec::new()] {
        fixture.package.run = run;
        assert_eq!(
            fixture.run().verdict,
            Verdict::CouldNotRun(Reason::ExitStatus)
        );
    }
}

#[test]
fn a_missing_secret_is_named_and_nothing_starts() {
    let mut fixture = pass_after("touch started");
    fixture.package.secrets = vec!["HERE".into(), "TOKEN".into()];
    for held in [&[("HERE", SECRET)][..], &[("HERE", SECRET), ("TOKEN", "")]] {
        fixture.secrets = held
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let outcome = fixture.run();
        assert_eq!(outcome.verdict, Verdict::CouldNotRun(Reason::SecretMissing));
        assert!(outcome.detail.contains("TOKEN"), "{}", outcome.detail);
        assert!(!outcome.detail.contains("HERE"), "{}", outcome.detail);
    }
    assert!(!fixture.dir.path().join("package/started").exists());
}

#[test]
fn a_sandbox_that_cannot_start_runs_no_check() {
    let mut fixture = pass_after("touch started");
    let broken = fixture.dir.path().join("broken");
    program(
        &broken,
        "#!/bin/sh\necho 'bwrap: No permissions to create a new namespace' >&2\nexit 1\n",
    );
    for bwrap in [None, Some(fixture.dir.path().join("none")), Some(broken)] {
        fixture.bwrap = bwrap;
        let outcome = fixture.run();
        assert_eq!(
            outcome.verdict,
            Verdict::CouldNotRun(Reason::SandboxUnavailable)
        );
    }
    assert!(fixture.run().output.contains("new namespace"));
    assert!(!fixture.dir.path().join("package/started").exists());
}

struct Fast {
    step: Duration,
    reads: AtomicU64,
}

impl Clock for Fast {
    fn now(&self) -> Duration {
        let reads = self.reads.fetch_add(1, Ordering::SeqCst);
        self.step * u32::try_from(reads).unwrap()
    }
}

#[test]
fn a_check_that_does_not_end_is_stopped_at_its_minutes_and_thirty_at_most() {
    for (minutes, limit) in [(1, 1), (7, 7), (30, 30), (99, 30), (0, 1)] {
        let mut fixture = check("echo $$ > pid\necho said >&2\nexec sleep 300");
        fixture.package.minutes = minutes;
        fixture.package.network = true;
        let clock = Arc::new(Fast {
            step: Duration::from_millis(600) * limit,
            reads: AtomicU64::new(0),
        });
        fixture.clock = clock.clone();
        let outcome = fixture.run();
        assert_eq!(outcome.verdict, Verdict::CouldNotRun(Reason::TimedOut));
        assert_eq!(outcome.output, "");
        let ran = clock.reads.load(Ordering::SeqCst);
        assert!((100..=102).contains(&ran), "{minutes}: {ran}");
        assert_eq!(fixture.left(), 0);
        let pid: i32 = fixture.seen("pid").trim().parse().unwrap();
        let gone = (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err()
        });
        assert!(gone, "the check still runs");
    }
}

#[test]
fn the_value_of_a_secret_is_hidden_in_findings_and_in_the_output_kept() {
    let odd = "quote\"and\\slash";
    let found = json!({"contract": 1, "head": HEAD, "result": "findings", "findings": [{
        "id": format!("i {SECRET}"), "path": format!("p {SECRET}"),
        "title": format!("t {SECRET}"), "fix": format!("f {odd}")}]});
    let mut fixture = check(&format!(
        "echo \"said $TOKEN\" >&2\ncat <<'END'\n{found}\nEND"
    ));
    fixture.package.secrets = vec!["TOKEN".into(), "ODD".into()];
    fixture.secrets = [("TOKEN", SECRET), ("ODD", odd)]
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .into();
    let outcome = fixture.run();
    let Verdict::Findings(findings) = &outcome.verdict else {
        panic!("no findings");
    };
    assert_eq!(findings.len(), 1);
    assert!(findings[0].title.starts_with("t "));
    assert!(outcome.output.contains("said "));
    let whole = format!("{outcome:?}");
    assert!(!whole.contains(SECRET), "{whole}");
    assert!(!findings[0].fix.as_ref().unwrap().contains(odd));

    program(
        &fixture.dir.path().join("package/check"),
        &format!("#!/bin/sh\necho '{found}'\nexit 1\n"),
    );
    let outcome = fixture.run();
    assert!(outcome.output.contains("findings"), "{}", outcome.output);
    assert!(!outcome.output.contains(SECRET));
    assert!(!outcome.output.contains(r#"quote\"and\\slash"#));
}

#[test]
fn a_secret_cut_in_two_by_the_output_limit_leaves_no_part_behind() {
    for stream in ["1", "2"] {
        let long = "k".repeat(4000) + "-the-end";
        let mut fixture = check(&format!(
            "i=0\nwhile [ $i -lt 262 ]; do printf %s \"$TOKEN\"; i=$((i+1)); done >&{stream}\nexit 1"
        ));
        fixture.package.secrets = vec!["TOKEN".into()];
        fixture.secrets = [("TOKEN".to_owned(), long)].into();
        let outcome = fixture.run();
        assert_eq!(
            outcome.verdict,
            Verdict::CouldNotRun(Reason::OutputTooLarge),
            "{stream}"
        );
        assert!(!outcome.output.is_empty(), "{stream}");
        assert!(
            !outcome.output.contains("kk"),
            "part of the secret is left on {stream}"
        );
    }
}

#[test]
fn a_wrapped_secret_on_one_stream_is_hidden_when_only_the_other_is_cut() {
    let mut fixture = check(
        "printf 'said %s\\n%s' \"${TOKEN%????????}\" \"${TOKEN#?????????}\" >&2\nhead -c 1100000 /dev/zero | tr '\\0' 'y'",
    );
    fixture.package.secrets = vec!["TOKEN".into()];
    fixture.secrets = [("TOKEN".to_owned(), "xK9v-Tq27-Lm4-Zrx".to_owned())].into();
    let outcome = fixture.run();
    assert_eq!(
        outcome.verdict,
        Verdict::CouldNotRun(Reason::OutputTooLarge)
    );
    assert_eq!(&outcome.output[..12], "said ***yyyy");
}

#[test]
fn the_end_of_a_whole_stream_is_kept_when_only_the_other_is_cut() {
    let mut fixture = check("printf 'a box' >&2\nhead -c 1100000 /dev/zero | tr '\\0' 'y'");
    fixture.package.secrets = vec!["TOKEN".into()];
    fixture.secrets = [("TOKEN".to_owned(), "xK9v-Tq27-Lm4-Zrx".to_owned())].into();
    assert_eq!(&fixture.run().output[..9], "a boxyyyy");
}

#[test]
fn a_package_for_another_contract_or_stage_is_refused_and_nothing_starts() {
    for (contract, stage, reason, detail) in [
        (2, "review", Reason::WrongContract, "2"),
        (1, "intake", Reason::WrongStage, "intake"),
    ] {
        let mut fixture = pass_after("touch started");
        fixture.package.contract = contract;
        fixture.package.stage = stage.into();
        fixture.package.secrets = vec!["TOKEN".into()];
        let outcome = fixture.run();
        assert_eq!(outcome.verdict, Verdict::CouldNotRun(reason));
        assert!(outcome.detail.contains(detail), "{}", outcome.detail);
        assert!(!fixture.dir.path().join("package/started").exists());
    }
}

#[test]
fn a_whole_secret_at_the_end_of_the_output_is_hidden_when_its_ends_overlap() {
    for (first, second) in [
        ("xK9v-Tq27-Lm4x", "other"),
        ("abcK9v-Tq27-Lm4abc", "other"),
        ("K9v-Tq27-Lm4-join", "join-Zr81-Wp6"),
    ] {
        for exit in [0, 1] {
            let mut fixture = pass_after(&format!(
                "printf 'said %s' \"$FIRST\" >&2\n[ {exit} = 0 ] || exit {exit}"
            ));
            fixture.package.secrets = vec!["FIRST".into(), "SECOND".into()];
            fixture.secrets = [("FIRST", first), ("SECOND", second)]
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .into();
            let outcome = fixture.run();
            assert_eq!(outcome.output, "said ***", "{first} {exit}");
        }
    }
}

#[test]
fn the_output_kept_is_64_kib_at_most() {
    let mut fixture = pass_after("head -c 200000 /dev/zero | tr '\\0' 'x' >&2");
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass);
    assert_eq!(outcome.output.len(), 64 * 1024);
    fixture.package.minutes = 1;
    assert_eq!(fixture.run().verdict, Verdict::Pass);
}

#[test]
fn a_check_with_a_network_has_a_proxy_that_refuses_this_machine() {
    let ask = "for name in HTTP_PROXY HTTPS_PROXY http_proxy https_proxy; do\n\
               eval \"echo \\$$name\"; done | sort -u > proxies\n\
               port=${HTTP_PROXY##*:}\n\
               /bin/bash -c \"exec 3<>/dev/tcp/127.0.0.1/$port\n\
               printf 'GET http://127.0.0.1/ HTTP/1.1\\r\\n\\r\\n' >&3\n\
               head -1 <&3 > said\"";
    let mut fixture = pass_after(ask);
    fixture.package.network = true;
    let outcome = fixture.run();
    assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
    let proxies = fixture.seen("proxies");
    assert_eq!(proxies.lines().count(), 1, "{proxies}");
    assert!(proxies.starts_with("http://127.0.0.1:"), "{proxies}");
    assert!(fixture.seen("said").starts_with("HTTP/1.1 403 "));
    assert_eq!(fixture.left(), 0);
}

#[test]
fn a_new_runner_removes_what_a_killed_daemon_left() {
    let fixture = pass_after("true");
    let old = fixture.dir.path().join("scratch/old");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("p"), "").unwrap();
    let _runner = fixture.runner();
    assert_eq!(fixture.left(), 0);
}
