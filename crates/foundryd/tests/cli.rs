//! The command line: `--version` works, `join` names a bad port, `secret set` stores a gateway
//! key or a GitHub token without printing it, `github default` stores a login, `factory export`
//! writes the runner's own run file back byte for byte, and `docs/install.md` runs only commands
//! `foundryd --help` lists. Every test that runs the binary uses a temporary data directory and
//! skips the copy from the login keychain.

// A release build ignores `FOUNDRY_SECRETS`, so on macOS these runs of the binary would move
// secrets out of the login keychain.
#[cfg(all(target_os = "macos", not(debug_assertions)))]
compile_error!(
    "run these tests in a debug build: a release build on macOS copies secrets out of the login keychain"
);

use std::io::Write as _;
use std::process::{Command, Output, Stdio};

use foundry_proto::factory::{FactoryBody, FactoryRecord, RunEvent, RunId};
use foundry_proto::ids::MachineId;
use foundryd::secrets::{FileSecrets, LOGIN_RULE, Secrets};
use foundryd::store::{Applied, Store};

/// `foundryd` with a data directory and `HOME` of its own and no copy from the keychain, so no
/// run touches the login keychain or the real home.
fn isolated(args: &[&str], home: &tempfile::TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_foundryd"));
    command
        .args(args)
        .env("FOUNDRY_HOME", home.path())
        .env("FOUNDRY_SECRETS", "file")
        .env("HOME", home.path());
    command
}

fn foundryd(args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    isolated(args, &home).output().expect("foundryd runs")
}

#[test]
fn a_command_with_no_data_directory_exits_1_and_says_what_to_set() {
    for (args, named) in [
        (vec!["keys", "show"], "keys show"),
        (vec!["secret", "set", "gateway"], "secret set"),
        (vec!["secret", "clear", "gateway"], "secret clear"),
        (vec!["github", "default", "softfac-bot"], "github default"),
        (vec!["factory", "export", "out"], "factory export"),
        (vec!["lessons", "write-here", "on"], "lessons write-here"),
        (vec!["join", "100.64.0.1", "a-code"], "join"),
        (vec!["capacity"], "capacity"),
        (vec!["plugin", "add", "folder"], "plugin add"),
        (vec!["plugin", "list"], "plugin list"),
        (vec!["plugin", "remove", "acme"], "plugin remove"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_foundryd"))
            .args(&args)
            .env("FOUNDRY_SECRETS", "file")
            .env_remove("FOUNDRY_HOME")
            .env_remove("FOUNDRY_PORT")
            .env_remove("HOME")
            .stdin(Stdio::null())
            .output()
            .expect("foundryd runs");

        assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
        assert_eq!(
            words(&out.stderr),
            format!("foundryd {named}: set FOUNDRY_HOME or HOME"),
            "{args:?}"
        );
    }
}

#[test]
fn version_prints_the_crate_version() {
    let out = foundryd(&["--version"]);

    assert!(out.status.success(), "exit: {:?}", out.status);
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("foundryd {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn join_with_a_port_that_is_not_a_number_exits_1_and_names_it() {
    let home = tempfile::tempdir().unwrap();
    let out = isolated(&["join", "100.64.0.1", "ABCDEFGHJK"], &home)
        .env("FOUNDRY_PORT", "not-a-port")
        .output()
        .expect("foundryd runs");
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
    assert!(stderr.contains("FOUNDRY_PORT"), "stderr: {stderr}");
}

/// Runs `foundryd secret set <name>` with `input` on stdin, in a data directory of its own.
/// A refused name exits before stdin is read, so the write can find the pipe closed.
fn secret_set(home: &tempfile::TempDir, name: &str, input: &str) -> Output {
    fed(isolated(&["secret", "set", name], home), input)
}

fn fed(mut command: Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("foundryd runs");
    match child.stdin.take().unwrap().write_all(input.as_bytes()) {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => panic!("stdin: {error}"),
        _ => {}
    }
    child.wait_with_output().unwrap()
}

fn held(home: &tempfile::TempDir, name: &str) -> Option<String> {
    FileSecrets::new(home.path().join("secrets.json"))
        .get(name)
        .unwrap()
}

#[test]
fn secret_set_stores_the_gateway_keys_and_never_prints_them() {
    for name in ["gateway", "gateway-management"] {
        let home = tempfile::tempdir().unwrap();

        let out = secret_set(&home, name, "sk-abc\n");

        assert_eq!(out.status.code(), Some(0), "{name}: {:?}", out.status);
        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(!printed.contains("sk-abc"), "{name} printed: {printed}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(!stdout.contains("restart foundryd"), "{name}: {stdout}");
        // A running daemon reads a new session key at each start, but keeps a management key
        // the gateway takes.
        let says = match name {
            "gateway" => "no restart is needed",
            _ => "unless it already holds a key the gateway takes",
        };
        assert!(stdout.contains(says), "{name}: {stdout}");
        assert_eq!(held(&home, name).as_deref(), Some("sk-abc"));
    }
}

#[test]
fn secret_set_with_no_value_exits_1_and_stores_nothing() {
    for input in ["", "\n"] {
        let home = tempfile::tempdir().unwrap();

        let out = secret_set(&home, "gateway", input);

        assert_eq!(
            out.status.code(),
            Some(1),
            "input {input:?}: {:?}",
            out.status
        );
        assert_eq!(held(&home, "gateway"), None);
    }
}

#[test]
fn secret_set_with_any_other_name_exits_1_and_stores_nothing() {
    for name in ["machine", "machine-keys", "other"] {
        let home = tempfile::tempdir().unwrap();

        let out = secret_set(&home, name, "x\n");

        assert_eq!(out.status.code(), Some(1), "{name}: {:?}", out.status);
        assert_eq!(held(&home, name), None, "{name} was stored");
    }
}

#[test]
fn dashboard_with_no_daemon_running_exits_1_and_says_so() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let home = tempfile::tempdir().unwrap();
    let out = isolated(&["dashboard"], &home)
        .env("FOUNDRY_PORT", port.to_string())
        .output()
        .expect("foundryd runs");
    let stderr = String::from_utf8_lossy(&out.stderr);

    assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
    assert!(
        stderr.contains(&format!("no daemon is running on 127.0.0.1:{port}")),
        "stderr: {stderr}"
    );
}

#[test]
fn github_default_stores_the_login() {
    let home = tempfile::tempdir().unwrap();

    let out = isolated(&["github", "default", "octocat"], &home)
        .output()
        .expect("foundryd runs");

    assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
    assert_eq!(held(&home, "github-default").as_deref(), Some("octocat"));
}

#[test]
fn github_default_with_a_bad_login_exits_1_and_stores_nothing() {
    let home = tempfile::tempdir().unwrap();

    let out = isolated(&["github", "default", "bad/name"], &home)
        .output()
        .expect("foundryd runs");

    assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
    assert_eq!(held(&home, "github-default"), None);
}

#[test]
fn github_default_refusing_an_argument_does_not_print_it() {
    let home = tempfile::tempdir().unwrap();

    let out = isolated(&["github", "default", "ghp_secret_like/x"], &home)
        .output()
        .expect("foundryd runs");

    assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("ghp_secret_like"), "stderr: {stderr}");
    assert!(stderr.contains("not a GitHub login"), "stderr: {stderr}");
    assert!(words(&out.stderr).contains(LOGIN_RULE), "stderr: {stderr}");
}

#[test]
fn secret_set_stores_a_github_token_and_never_prints_it() {
    let home = tempfile::tempdir().unwrap();

    let out = secret_set(&home, "github:octocat", "ghp_clitoken\n");

    assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!printed.contains("ghp_clitoken"), "printed: {printed}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("no restart is needed"), "stdout: {stdout}");
    assert_eq!(
        held(&home, "github:octocat").as_deref(),
        Some("ghp_clitoken")
    );
}

#[test]
fn secret_set_stores_a_token_for_a_login_with_an_underscore_and_github_default_takes_it() {
    let home = tempfile::tempdir().unwrap();

    let out = secret_set(&home, "github:octo_acme", "ghp_emutoken\n");
    assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
    assert_eq!(
        held(&home, "github:octo_acme").as_deref(),
        Some("ghp_emutoken")
    );

    let out = isolated(&["github", "default", "octo_acme"], &home)
        .output()
        .expect("foundryd runs");
    assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
    assert_eq!(held(&home, "github-default").as_deref(), Some("octo_acme"));
}

#[test]
fn secret_set_with_a_bad_github_login_exits_1_and_stores_nothing() {
    for name in ["github:bad/name", "github:"] {
        let home = tempfile::tempdir().unwrap();

        let out = secret_set(&home, name, "ghp_clitoken\n");

        assert_eq!(out.status.code(), Some(1), "{name}: {:?}", out.status);
        assert_eq!(held(&home, name), None, "{name} was stored");
    }
}

#[test]
fn secret_set_help_names_github_tokens() {
    let out = foundryd(&["secret", "--help"]);
    assert!(out.status.success(), "exit: {:?}", out.status);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("GitHub token"), "help: {help}");

    let out = foundryd(&["secret", "set", "--help"]);
    assert!(out.status.success(), "exit: {:?}", out.status);
    // Help is wrapped to the terminal: compare with its white space made single spaces.
    let help = words(&out.stdout);
    for words in ["gateway-management", "github:<login>", LOGIN_RULE] {
        assert!(help.contains(words), "{words} missing from help: {help}");
    }
    assert_eq!(help.matches("notify-webhook").count(), 2, "help: {help}");
    assert!(help.contains("`tracker:<project>`"), "help: {help}");
}

/// `bytes` as text with every run of white space made one space.
fn words(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The runner's run file the export test compares with: copied byte for byte from the runner's
/// own ledger, as `tests/fixtures/runner/README.md` says.
const RUNNER_RUN: &str = "original-solutions__foundry__179__1";

fn runner_file() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/runner")
            .join(format!("{RUNNER_RUN}.jsonl")),
    )
    .unwrap()
}

/// Stores each line of the runner's run file as a run event of one machine, at lease
/// generation 1, in the store of the data directory `home`, as the daemon keeps it.
fn store_runner_run(home: &tempfile::TempDir) {
    let run: RunId = RUNNER_RUN.parse().unwrap();
    let owner = MachineId(uuid::Uuid::from_u128(7));
    let mut store = Store::open(home.path().join("store.sqlite")).unwrap();
    let file = runner_file();
    for (n, line) in std::str::from_utf8(&file).unwrap().lines().enumerate() {
        let mut line: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(line).unwrap();
        let record = FactoryRecord {
            owner,
            version: u64::try_from(n).unwrap() + 1,
            body: FactoryBody::RunEvent(RunEvent {
                run: run.clone(),
                generation: 1,
                ts: line["ts"].as_str().unwrap().to_owned(),
                ms: line["ms"].as_u64().unwrap(),
                event: line["event"].as_str().unwrap().to_owned(),
                data: line.remove("data").unwrap(),
                cause: line.remove("cause"),
            }),
        };
        assert_eq!(
            store.apply_factory(&record, owner).unwrap(),
            Applied::Stored
        );
    }
}

#[test]
fn factory_export_writes_the_runners_own_run_file_byte_for_byte() {
    let home = tempfile::tempdir().unwrap();
    store_runner_run(&home);
    let out = tempfile::tempdir().unwrap();

    let ran = isolated(&["factory", "export", out.path().to_str().unwrap()], &home)
        .output()
        .expect("foundryd runs");

    assert!(
        ran.status.success(),
        "exit: {:?} stderr: {}",
        ran.status,
        words(&ran.stderr)
    );
    let exported = std::fs::read(out.path().join("runs").join(format!("{RUNNER_RUN}.jsonl")))
        .expect("the run's file was written");
    assert!(
        exported == runner_file(),
        "exported:\n{}",
        String::from_utf8_lossy(&exported)
    );
    assert!(
        words(&ran.stdout).contains("1 run written"),
        "stdout: {}",
        words(&ran.stdout)
    );
}

#[test]
fn factory_export_on_a_machine_with_no_store_writes_no_run_and_makes_no_store() {
    let home = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();

    let ran = isolated(&["factory", "export", out.path().to_str().unwrap()], &home)
        .output()
        .expect("foundryd runs");

    assert!(
        ran.status.success(),
        "exit: {:?} stderr: {}",
        ran.status,
        words(&ran.stderr)
    );
    assert_eq!(
        std::fs::read_dir(out.path().join("runs")).unwrap().count(),
        0
    );
    assert!(!home.path().join("store.sqlite").exists());
    assert!(
        words(&ran.stdout).contains("0 runs"),
        "stdout: {}",
        words(&ran.stdout)
    );
}

/// Runs `foundryd factory export <dir>` with the data directory `home`.
fn export(home: &tempfile::TempDir, dir: &std::path::Path) -> Output {
    isolated(&["factory", "export"], home)
        .arg(dir)
        .output()
        .expect("foundryd runs")
}

fn assert_exported_runner_run(ran: &Output, dir: &std::path::Path) {
    assert!(
        ran.status.success(),
        "exit: {:?} stderr: {}",
        ran.status,
        words(&ran.stderr)
    );
    let exported = std::fs::read(dir.join("runs").join(format!("{RUNNER_RUN}.jsonl")))
        .expect("the run's file was written");
    assert!(
        exported == runner_file(),
        "exported:\n{}",
        String::from_utf8_lossy(&exported)
    );
}

/// How many schema steps the store at `path` has had.
fn schema_steps(path: &std::path::Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

/// The export opens the store as the daemon does, so a store an older build left is brought up
/// to this build's schema, rows kept. The store's schema steps only add, so the older build
/// keeps working on it.
#[test]
fn factory_export_opens_a_store_an_older_build_left_as_the_daemon_does_and_keeps_its_rows() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("store.sqlite");
    // A store that has had none of this build's schema steps, as one an older build left.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE kept (x INTEGER); INSERT INTO kept VALUES (1);")
        .unwrap();
    let current = tempfile::tempdir().unwrap();
    let current = current.path().join("store.sqlite");
    drop(Store::open(&current).unwrap());
    let out = tempfile::tempdir().unwrap();

    let ran = export(&home, out.path());

    assert!(
        ran.status.success(),
        "exit: {:?} stderr: {}",
        ran.status,
        words(&ran.stderr)
    );
    assert!(
        words(&ran.stdout).contains("0 runs"),
        "stdout: {}",
        words(&ran.stdout)
    );
    assert_eq!(schema_steps(&path), schema_steps(&current));
    let kept: i64 = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("SELECT x FROM kept", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

/// A daemon killed in the middle of a write leaves the store, its write-ahead log and its
/// shared-memory index beside it. The log holds the run, committed but not yet copied into
/// the store file, and after it the unfinished write's pages with no commit. The export reads
/// the run from the log and leaves the unfinished write out, as the daemon's next start would.
#[test]
fn factory_export_reads_a_store_a_killed_daemon_left_in_the_middle_of_a_write() {
    let home = tempfile::tempdir().unwrap();
    let live = home.path().join("store.sqlite");
    drop(Store::open(&live).unwrap());
    // The daemon's connection, open from before the run is written, so no close copies the
    // log into the store file.
    let writer = rusqlite::Connection::open(&live).unwrap();
    let _: i64 = writer
        .query_row("SELECT COUNT(*) FROM factory_records", [], |row| row.get(0))
        .unwrap();
    store_runner_run(&home);
    // The unfinished write removes the run's own events, then writes enough beside them that
    // SQLite moves its changes into the log before any commit.
    writer
        .execute_batch(
            "PRAGMA cache_size = 2; BEGIN IMMEDIATE; DELETE FROM factory_records;
             CREATE TABLE scratch (x BLOB);",
        )
        .unwrap();
    for _ in 0..200 {
        writer
            .execute("INSERT INTO scratch VALUES (zeroblob(4096))", [])
            .unwrap();
    }
    // The store, its log and its index as a kill at this moment leaves them.
    let crashed = tempfile::tempdir().unwrap();
    let store = crashed.path().join("store.sqlite");
    for suffix in ["", "-wal", "-shm"] {
        std::fs::copy(
            home.path().join(format!("store.sqlite{suffix}")),
            crashed.path().join(format!("store.sqlite{suffix}")),
        )
        .unwrap();
    }
    writer.execute_batch("ROLLBACK").unwrap();
    let logged = std::fs::metadata(crashed.path().join("store.sqlite-wal"))
        .unwrap()
        .len();
    assert!(logged > 200 * 4096, "the unfinished write reached the log");
    // A read of the store file without its log would find none of the run's events.
    let alone = tempfile::tempdir().unwrap();
    std::fs::copy(&store, alone.path().join("store.sqlite")).unwrap();
    let held: i64 = rusqlite::Connection::open(alone.path().join("store.sqlite"))
        .unwrap()
        .query_row("SELECT COUNT(*) FROM factory_records", [], |row| row.get(0))
        .unwrap();
    assert_eq!(held, 0, "the committed run never reached the store file");
    let out = tempfile::tempdir().unwrap();

    let ran = export(&crashed, out.path());

    assert_exported_runner_run(&ran, out.path());
}

#[test]
fn factory_export_into_a_file_exits_1_and_names_it() {
    let home = tempfile::tempdir().unwrap();
    store_runner_run(&home);
    let out = tempfile::tempdir().unwrap();
    let blocked = out.path().join("blocked");
    std::fs::write(&blocked, "a file").unwrap();

    let ran = isolated(&["factory", "export", blocked.to_str().unwrap()], &home)
        .output()
        .expect("foundryd runs");

    assert_eq!(ran.status.code(), Some(1), "exit: {:?}", ran.status);
    assert!(
        words(&ran.stderr).contains("blocked"),
        "stderr: {}",
        words(&ran.stderr)
    );
}

#[test]
fn secret_set_with_a_token_in_place_of_the_login_never_prints_it() {
    let home = tempfile::tempdir().unwrap();
    let name = "github:ghp_secretlikex123456789abcdefghijklmnop";

    let out = secret_set(&home, name, "x\n");

    assert_eq!(out.status.code(), Some(1), "{:?}", out.status);
    assert_eq!(held(&home, name), None, "{name} was stored");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains("ghp_secretlikex123456789abcdefghijklmnop"),
        "stdout: {stdout}"
    );
    assert!(
        !stderr.contains("ghp_secretlikex123456789abcdefghijklmnop"),
        "stderr: {stderr}"
    );
}

#[test]
fn github_default_with_a_40_character_token_exits_1_and_does_not_print_it() {
    let home = tempfile::tempdir().unwrap();
    let token = "0123456789abcdef0123456789abcdef01234567";

    let out = isolated(&["github", "default", token], &home)
        .output()
        .expect("foundryd runs");

    assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
    assert_eq!(held(&home, "github-default"), None);
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!printed.contains(token), "printed: {printed}");
}

/// The commands `foundryd <args> --help` lists, `help` among them; none for a command that has
/// no subcommands.
fn listed_commands(args: &[&str]) -> Vec<String> {
    let mut args = args.to_vec();
    args.push("--help");
    let out = foundryd(&args);
    assert!(out.status.success(), "{args:?}: {:?}", out.status);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip_while(|line| *line != "Commands:")
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
        .collect()
}

/// The text of every code span and code block of the Markdown `doc`.
fn code_of(doc: &str) -> Vec<&str> {
    doc.split("```")
        .enumerate()
        .flat_map(|(n, part)| {
            if n % 2 == 1 {
                vec![part]
            } else {
                part.split('`').skip(1).step_by(2).collect()
            }
        })
        .collect()
}

/// Each `foundryd` command the code of `doc` runs, as the words after the binary's name: at
/// most two, each starting with a letter, so a flag, a placeholder or an argument such as an
/// address ends it. A binary is named `foundryd` or by a path ending in it.
fn named_commands(doc: &str) -> Vec<Vec<String>> {
    let mut named = Vec::new();
    for line in code_of(doc).into_iter().flat_map(str::lines) {
        let words: Vec<&str> = line.split_whitespace().collect();
        for (at, word) in words.iter().enumerate() {
            if *word != "foundryd" && !word.ends_with("/foundryd") {
                continue;
            }
            let command: Vec<String> = words[at + 1..]
                .iter()
                .take(2)
                .take_while(|word| word.starts_with(|c: char| c.is_ascii_alphabetic()))
                .map(|word| (*word).to_owned())
                .collect();
            if !command.is_empty() {
                named.push(command);
            }
        }
    }
    named
}

#[test]
fn install_doc_names_only_commands_foundryd_help_lists() {
    let doc = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/install.md"),
    )
    .unwrap();
    // The commands a machine is set up for the factory with, and the export `retro` reads.
    let code = code_of(&doc).join("\n");
    for command in [
        "foundryd secret set github:<login>",
        "foundryd github default <login>",
        "foundryd factory export",
        "foundryd factory check",
        "foundryd factory init",
    ] {
        assert!(
            code.contains(command),
            "docs/install.md never runs `{command}`"
        );
    }

    let named = named_commands(&doc);

    let top = listed_commands(&[]);
    for words in &named {
        let command = &words[0];
        assert!(
            top.contains(command),
            "docs/install.md runs `foundryd {}`, which `foundryd --help` does not list: {top:?}",
            words.join(" ")
        );
        let under = listed_commands(&[command]);
        if let (false, Some(sub)) = (under.is_empty(), words.get(1)) {
            assert!(
                under.contains(sub),
                "docs/install.md runs `foundryd {command} {sub}`, which `foundryd {command} \
                 --help` does not list: {under:?}"
            );
        }
    }
}

mod gateway_url_clear {
    use super::*;

    fn store(home: &tempfile::TempDir, name: &str, value: &str) {
        FileSecrets::new(home.path().join("secrets.json"))
            .set(name, value)
            .unwrap();
    }

    #[test]
    fn secret_clear_gateway_url_empties_it_keeps_the_rest_and_never_prints_it() {
        let home = tempfile::tempdir().unwrap();
        store(&home, "gateway-url", "http://gw.test:4000");
        store(&home, "gateway", "sk-kept");

        let out = isolated(&["secret", "clear", "gateway-url"], &home)
            .output()
            .expect("foundryd runs");

        assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stdout.contains("gw.test") && !stderr.contains("gw.test"));
        assert_eq!(
            stdout,
            "foundryd secret clear gateway-url: cleared; no restart is needed\n"
        );
        assert_eq!(held(&home, "gateway-url").as_deref(), Some(""));
        assert_eq!(held(&home, "gateway").as_deref(), Some("sk-kept"));
    }

    #[test]
    fn secret_clear_of_any_other_name_exits_1_and_clears_nothing() {
        for name in ["vims", "github:octocat", "gateway-url2"] {
            let home = tempfile::tempdir().unwrap();
            store(&home, name, "sk-kept");

            let out = isolated(&["secret", "clear", name], &home)
                .output()
                .expect("foundryd runs");

            assert_eq!(out.status.code(), Some(1), "{name}: {:?}", out.status);
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                "foundryd secret clear: only gateway, gateway-management and gateway-url can be cleared\n",
                "{name}"
            );
            assert_eq!(held(&home, name).as_deref(), Some("sk-kept"), "{name}");
        }
    }

    #[test]
    fn secret_help_names_the_clear() {
        let out = foundryd(&["secret", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        let help = words(&out.stdout);
        assert!(help.contains("clear"), "help: {help}");
        let out = foundryd(&["secret", "clear", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        assert!(words(&out.stdout).contains("gateway-url"));
    }

    mod clearing_gateway_keys {
        use super::*;

        #[test]
        fn secret_clear_empties_either_gateway_key_keeps_the_rest_and_never_prints_it() {
            for (name, other) in [
                ("gateway", "gateway-management"),
                ("gateway-management", "gateway"),
            ] {
                let home = tempfile::tempdir().unwrap();
                store(&home, name, "sk-cleared-value");
                store(&home, other, "sk-kept");

                let out = isolated(&["secret", "clear", name], &home)
                    .output()
                    .expect("foundryd runs");

                assert_eq!(out.status.code(), Some(0), "{name}: {:?}", out.status);
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(
                    !stdout.contains("sk-cleared-value") && !stderr.contains("sk-cleared-value"),
                    "{name}"
                );
                assert!(
                    stdout.starts_with(&format!("foundryd secret clear {name}: cleared")),
                    "{name}: {stdout}"
                );
                assert_eq!(held(&home, name).as_deref(), Some(""), "{name}");
                assert_eq!(held(&home, other).as_deref(), Some("sk-kept"), "{name}");
            }
        }

        #[test]
        fn secret_clear_of_a_gateway_key_that_is_not_set_exits_0() {
            for name in ["gateway", "gateway-management"] {
                let home = tempfile::tempdir().unwrap();
                store(&home, "vims", "sk-kept");

                let out = isolated(&["secret", "clear", name], &home)
                    .output()
                    .expect("foundryd runs");

                assert_eq!(out.status.code(), Some(0), "{name}: {:?}", out.status);
                assert_eq!(held(&home, "vims").as_deref(), Some("sk-kept"), "{name}");
            }
        }

        #[test]
        fn secret_clear_says_when_a_running_daemon_sees_each_gateway_key_gone() {
            for (name, said) in [
                (
                    "gateway",
                    "foundryd secret clear gateway: cleared; no restart is needed\n",
                ),
                (
                    "gateway-management",
                    "foundryd secret clear gateway-management: cleared; in static \
                     key mode a running foundryd keeps checking the gateway with a management \
                     key it already holds until its next restart\n",
                ),
            ] {
                let home = tempfile::tempdir().unwrap();
                store(&home, name, "sk-cleared-value");

                let out = isolated(&["secret", "clear", name], &home)
                    .output()
                    .expect("foundryd runs");

                assert_eq!(out.status.code(), Some(0), "{name}: {:?}", out.status);
                assert_eq!(String::from_utf8_lossy(&out.stdout), said, "{name}");
            }
        }

        #[test]
        fn secret_clear_help_names_all_three() {
            let out = foundryd(&["secret", "clear", "--help"]);
            assert!(out.status.success(), "exit: {:?}", out.status);
            let help = words(&out.stdout);
            for name in ["`gateway`", "`gateway-management`", "`gateway-url`"] {
                assert!(help.contains(name), "{name}: {help}");
            }
            assert!(!help.contains("only `gateway-url`"), "{help}");
        }
    }

    #[test]
    fn secret_set_help_names_the_gateway_url() {
        let out = foundryd(&["secret", "set", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        let help = words(&out.stdout);
        assert!(
            help.contains("(`gateway-url`, an http or https URL)"),
            "help: {help}"
        );
        assert!(help.contains("`gateway-url`,"), "help: {help}");
    }
}

mod factory_init {
    use super::*;

    fn init(args: &[&str]) -> Output {
        let mut all = vec!["factory", "init"];
        all.extend_from_slice(args);
        foundryd(&all)
    }

    fn printed(args: &[&str]) -> String {
        let out = init(args);
        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(words(&out.stderr), "");
        String::from_utf8(out.stdout).unwrap()
    }

    fn parsed(args: &[&str]) -> foundryd::factory::config::ProjectConfig {
        let text = printed(args);
        foundryd::factory::config::parse(&text)
            .unwrap_or_else(|refused| panic!("{text}: {:?}", refused.errors))
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn its_output_written_to_a_file_passes_factory_check() {
        let text = printed(&["--login", "octo", "--gate", "cargo test"]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yml");
        std::fs::write(&path, &text).unwrap();

        let out = foundryd(&["factory", "check", path.to_str().unwrap()]);

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(words(&out.stdout), "");
        assert_eq!(words(&out.stderr), "");
    }

    #[test]
    fn it_names_the_login_the_default_base_and_the_gate() {
        let config = parsed(&["--login", "octo", "--gate", "cargo test"]);

        assert_eq!(config.instructors, strs(&["octo"]));
        assert_eq!(config.base, "main");
        assert_eq!(config.gate, strs(&["cargo test"]));
        assert!(config.provision.is_empty());
        assert_eq!(config.limits.gate_retries, 2);
    }

    #[test]
    fn it_holds_only_the_keys_the_loader_needs() {
        let text = printed(&["--login", "octo", "--gate", "cargo test"]);
        let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&text).unwrap();
        let root = value.as_mapping().unwrap();
        let top: Vec<&str> = root.keys().map(|key| key.as_str().unwrap()).collect();
        assert_eq!(top, ["factory"]);
        let factory = root.get("factory").unwrap().as_mapping().unwrap();
        let keys: Vec<&str> = factory.keys().map(|key| key.as_str().unwrap()).collect();
        assert_eq!(
            keys,
            [
                "instructors",
                "base",
                "provision",
                "gate",
                "limits",
                "autonomy"
            ]
        );
        let limits = factory.get("limits").unwrap().as_mapping().unwrap();
        let limit_keys: Vec<&str> = limits.keys().map(|key| key.as_str().unwrap()).collect();
        assert_eq!(limit_keys, ["gate_retries"]);
        assert_eq!(factory.get("autonomy").unwrap().as_str(), Some("pr"));
        let (_, set) = foundryd::factory::config::parse_with_set_limits(&text).unwrap();
        assert_eq!(set.into_iter().collect::<Vec<_>>(), ["gate_retries"]);
    }

    #[test]
    fn two_gates_keep_their_order() {
        let config = parsed(&[
            "--login",
            "octo",
            "--gate",
            "cargo fmt --check",
            "--gate",
            "cargo test",
        ]);

        assert_eq!(config.gate, strs(&["cargo fmt --check", "cargo test"]));
    }

    #[test]
    fn a_gate_with_a_colon_and_a_hash_reads_back_unchanged() {
        let config = parsed(&["--login", "octo", "--gate", "echo \"a: #b\""]);

        assert_eq!(config.gate, strs(&["echo \"a: #b\""]));
    }

    #[test]
    fn values_yaml_would_read_as_something_else_read_back_unchanged() {
        for value in [
            "-x",
            "- item",
            "'single'",
            "\"double\"",
            "true",
            "null",
            "~",
            "1.5",
            "[a, b]",
            "{ a: b }",
            "a # b",
            "*anchor",
            "&anchor",
            "!tag",
            "|",
            "> folded",
            "%directive",
            "@at",
            "`tick`",
            " padded ",
            "line\nbreak",
            "tab\there",
        ] {
            let gate = format!("--gate={value}");
            let login = format!("--login={value}");
            let base = format!("--base={value}");
            let config = parsed(&[&login, &gate, &base]);

            assert_eq!(config.instructors, strs(&[value]), "{value:?}");
            assert_eq!(config.gate, strs(&[value]), "{value:?}");
            assert_eq!(config.base, value, "{value:?}");
        }
    }

    #[test]
    fn base_sets_the_branch() {
        let config = parsed(&["--login", "octo", "--gate", "cargo test", "--base", "trunk"]);

        assert_eq!(config.base, "trunk");
    }

    #[test]
    fn no_login_exits_2_naming_the_flag() {
        let out = init(&["--gate", "cargo test"]);

        assert_eq!(out.status.code(), Some(2), "exit: {:?}", out.status);
        assert!(
            words(&out.stderr).contains("--login"),
            "stderr: {}",
            words(&out.stderr)
        );
        assert_eq!(words(&out.stdout), "");
    }

    #[test]
    fn no_gate_exits_2_naming_the_flag() {
        let out = init(&["--login", "octo"]);

        assert_eq!(out.status.code(), Some(2), "exit: {:?}", out.status);
        assert!(
            words(&out.stderr).contains("--gate"),
            "stderr: {}",
            words(&out.stderr)
        );
        assert_eq!(words(&out.stdout), "");
    }

    #[test]
    fn an_empty_value_exits_2_so_the_output_always_loads() {
        for (flag, args) in [
            ("--login", ["--login=", "--gate=cargo test", "--base=main"]),
            ("--gate", ["--login=octo", "--gate=", "--base=main"]),
            ("--base", ["--login=octo", "--gate=cargo test", "--base="]),
        ] {
            let out = init(&args);

            assert_eq!(out.status.code(), Some(2), "{args:?}: {:?}", out.status);
            let stderr = words(&out.stderr);
            assert!(stderr.contains(flag), "{args:?}: {stderr}");
            assert!(!stderr.contains("unrecognized"), "{args:?}: {stderr}");
            assert_eq!(words(&out.stdout), "", "{args:?}");
        }
    }

    #[test]
    fn it_reads_no_file_and_writes_none() {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();

        let out = isolated(
            &["factory", "init", "--login", "octo", "--gate", "make"],
            &home,
        )
        .current_dir(cwd.path())
        .output()
        .expect("foundryd runs");

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    }

    #[test]
    fn its_help_says_it_prints_to_stdout_and_writes_no_file() {
        let out = foundryd(&["factory", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        let listed = listed_commands(&["factory"]);
        let at = |name: &str| listed.iter().position(|command| command == name);
        assert_eq!(at("init"), at("check").map(|check| check + 1), "{listed:?}");

        let out = foundryd(&["factory", "init", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        let help = words(&out.stdout);
        assert!(help.contains("stdout"), "help: {help}");
        assert!(help.contains("writes no file"), "help: {help}");
        for flag in ["--login", "--gate", "--base"] {
            assert!(help.contains(flag), "help: {help}");
        }
    }
}

mod factory_check {
    use super::*;

    const BLOCK: &str = "factory:
  instructors: [tomkaczocha]
  base: main
  provision: [cargo fetch]
  gate: [cargo test]
  autonomy: pr
";

    const LOADS: &str = "factory:
  instructors: [tomkaczocha]
  base: main
  provision: [cargo fetch]
  gate: [cargo test]
  autonomy: pr
  limits: { minutes: 90, gate_retries: 2 }
";

    fn root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn check_file_at(text: &str) -> (Output, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yml");
        std::fs::write(&path, text).unwrap();
        let path = path.to_str().unwrap().to_owned();
        (foundryd(&["factory", "check", &path]), path)
    }

    fn check_file(text: &str) -> Output {
        check_file_at(text).0
    }

    fn rendered_at(text: &str, path: &str) -> Vec<String> {
        foundryd::factory::config::parse(text)
            .unwrap_err()
            .errors
            .into_iter()
            .map(|mut error| {
                error.file = path.to_owned();
                error.to_string()
            })
            .collect()
    }

    #[test]
    fn foundrys_own_config_exits_0_and_prints_nothing() {
        let path = root().join(".dw/config.yml");

        let out = foundryd(&["factory", "check", path.to_str().unwrap()]);

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(words(&out.stdout), "");
        assert_eq!(words(&out.stderr), "");
    }

    #[test]
    fn with_no_path_it_checks_the_dw_config_of_the_current_directory() {
        let home = tempfile::tempdir().unwrap();

        let out = isolated(&["factory", "check"], &home)
            .current_dir(root())
            .output()
            .expect("foundryd runs");

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));

        let elsewhere = tempfile::tempdir().unwrap();
        let out = isolated(&["factory", "check"], &home)
            .current_dir(elsewhere.path())
            .output()
            .expect("foundryd runs");

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            ".dw/config.yml: cannot be read\n"
        );
    }

    #[test]
    fn a_negative_stuck_rounds_exits_1_and_prints_the_loaders_error() {
        let text =
            format!("{BLOCK}  limits: {{ minutes: 90, gate_retries: 2, stuck_rounds: -1 }}\n");
        let (out, path) = check_file_at(&text);

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(&format!("{path}: factory.limits.stuck_rounds: ")),
            "stderr: {stderr}"
        );
        let expected: String = rendered_at(&text, &path)
            .iter()
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(stderr, expected);
        assert_eq!(words(&out.stdout), "");
    }

    #[test]
    fn every_error_of_the_file_prints_on_its_own_line() {
        let text = "factory:
  instructors: []
  base: main
  provision: [cargo fetch]
  gate: []
  limits: { stuck_rounds: -1 }
";
        let (out, path) = check_file_at(text);

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        let expected = rendered_at(text, &path);
        assert!(expected.len() >= 2, "{expected:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let lines: Vec<&str> = stderr.lines().collect();
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_file_that_is_not_yaml_exits_1() {
        let (out, path) = check_file_at("factory: [unclosed\n");

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        assert!(
            words(&out.stderr).starts_with(&format!("{path}: not valid YAML")),
            "stderr: {}",
            words(&out.stderr)
        );
    }

    #[test]
    fn a_missing_path_exits_1_and_says_it_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.yml");

        let out = foundryd(&["factory", "check", path.to_str().unwrap()]);

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("{}: cannot be read\n", path.display())
        );
        assert_eq!(words(&out.stdout), "");
    }

    #[test]
    fn a_directory_in_place_of_the_file_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();

        let out = foundryd(&["factory", "check", dir.path().to_str().unwrap()]);

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            format!("{}: cannot be read\n", dir.path().display())
        );
    }

    #[test]
    fn a_file_setting_the_owner_exits_0_and_prints_its_note() {
        let out = check_file(&format!("{LOADS}  owner: foundry-w1\n"));

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "note: factory.owner: is ignored; the lease decides which machine acts\n"
        );
        assert_eq!(words(&out.stderr), "");
    }

    #[test]
    fn a_file_setting_the_arbiter_exits_0_and_prints_its_note() {
        let out = check_file(&format!("{LOADS}  arbiter: true\n"));

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "note: factory.arbiter: is ignored; turn rulings on in Settings → Director\n"
        );
        assert_eq!(words(&out.stderr), "");
    }

    #[test]
    fn a_file_asking_for_merge_without_council_exits_0_and_prints_the_autonomy_note() {
        let out = check_file(&LOADS.replace("autonomy: pr", "autonomy: merge"));

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "note: factory.autonomy: merge needs factory.review: council; the factory will not merge.\n"
        );
        assert_eq!(words(&out.stderr), "");
    }

    #[test]
    fn a_file_asking_for_merge_with_council_prints_no_note() {
        let out = check_file(&format!(
            "{}  review: council\n",
            LOADS.replace("autonomy: pr", "autonomy: merge")
        ));

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    }

    #[test]
    fn a_merge_note_prints_after_the_arbiter_note() {
        let out = check_file(&format!(
            "{}  arbiter: true\n  merge:\n    max_lines: 0\n",
            LOADS
        ));

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "note: factory.arbiter: is ignored; turn rulings on in Settings → Director\n\
             note: factory.merge.max_lines: must be an integer of at least 1; the factory will not merge.\n"
        );
    }

    #[test]
    fn a_file_setting_both_prints_both_notes() {
        let out = check_file(&format!("{LOADS}  owner: foundry-w1\n  arbiter: false\n"));

        assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "note: factory.owner: is ignored; the lease decides which machine acts\n\
             note: factory.arbiter: is ignored; turn rulings on in Settings → Director\n"
        );
    }

    #[test]
    fn a_note_does_not_hide_an_error() {
        let out = check_file(&format!(
            "{BLOCK}  owner: foundry-w1\n  limits: {{ minutes: 90, gate_retries: 2, stuck_rounds: -1 }}\n"
        ));

        assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
        assert!(
            words(&out.stderr).contains("factory.limits.stuck_rounds"),
            "stderr: {}",
            words(&out.stderr)
        );
    }

    mod workflows_the_merge_queue_would_trip_over {
        use super::*;

        fn repo(config: &str, workflows: &[(&str, &str)]) -> tempfile::TempDir {
            let dir = tempfile::tempdir().unwrap();
            for made in [".git", ".dw", ".github/workflows"] {
                std::fs::create_dir_all(dir.path().join(made)).unwrap();
            }
            std::fs::write(dir.path().join(".dw/config.yml"), config).unwrap();
            for (name, text) in workflows {
                std::fs::write(dir.path().join(".github/workflows").join(name), text).unwrap();
            }
            dir
        }

        fn check_in(dir: &std::path::Path, args: &[&str]) -> Output {
            let home = tempfile::tempdir().unwrap();
            isolated(&[&["factory", "check"], args].concat(), &home)
                .current_dir(dir)
                .output()
                .expect("foundryd runs")
        }

        fn note(name: &str) -> String {
            format!(
                "note: .github/workflows/{name}: runs on a push to a foundry-queue-build/ branch; \
                 this build makes none, so leave those branches out only while a machine on an \
                 older build can coordinate the fleet\n"
            )
        }

        #[test]
        fn each_one_a_scratch_branch_starts_prints_a_note_and_the_check_exits_0() {
            let matching = [
                ("a-bare.yml", "on: push"),
                ("a-list.yml", "on: [pull_request, push]"),
                ("a-null.yaml", "on:\n  push:\n  pull_request:"),
                ("a-paths.yml", "on: { push: { paths: ['src/**'] } }"),
                ("a-quoted-key.yml", "'on': push"),
                ("b-double-star.yml", "on: { push: { branches: ['**'] } }"),
                ("b-one-string.yml", "on: { push: { branches: '**' } }"),
                (
                    "b-prefix.yml",
                    "on: { push: { branches: [main, 'foundry-queue*/**'] } }",
                ),
                ("b-segments.yml", "on: { push: { branches: ['*/*'] } }"),
                (
                    "b-signs.yml",
                    "on: { push: { branches: ['x?foundry-queue-[a-z]+/[0-9]+-1'] } }",
                ),
                (
                    "b-taken-back.yml",
                    "on: { push: { branches: ['!foundry-queue-build/**', '**'] } }",
                ),
                (
                    "b-with-tags.yml",
                    "on: { push: { branches: ['**'], tags: ['v*'] } }",
                ),
                (
                    "c-ignore.yml",
                    "on: { push: { branches-ignore: [main, 'foundry-queue/**'] } }",
                ),
                (
                    "c-ignore-star.yml",
                    "on: { push: { branches-ignore: ['*'] } }",
                ),
            ];
            let leaving_it_out = [
                ("d-pull-request.yml", "on: pull_request"),
                ("d-list.yml", "on: [pull_request, workflow_dispatch]"),
                (
                    "d-schedule.yml",
                    "on: { schedule: [{ cron: '0 4 * * *' }] }",
                ),
                (
                    "e-main.yml",
                    "on: { push: { branches: [main, 'foundry-queue/**'] } }",
                ),
                ("e-star.yml", "on: { push: { branches: ['*'] } }"),
                (
                    "e-dot.yml",
                    "on: { push: { branches: ['foundry-queue.build/**'] } }",
                ),
                (
                    "e-longer.yml",
                    "on: { push: { branches: ['foundry-queue-build/**/x'] } }",
                ),
                (
                    "e-escaped.yml",
                    "on: { push: { branches: ['foundry-queue-build/\\**'] } }",
                ),
                (
                    "e-negated.yml",
                    "on: { push: { branches: ['**', '!foundry-queue-build/**'] } }",
                ),
                (
                    "e-ignored.yml",
                    "on: { push: { branches-ignore: ['foundry-queue-build/**'] } }",
                ),
                ("f-tags.yml", "on: { push: { tags: ['v*.*.*'] } }"),
                (
                    "f-tags-ignore.yml",
                    "on: { push: { tags-ignore: ['v0*'] } }",
                ),
                ("g-not-yaml.yml", "on: [push"),
                ("g-not-a-workflow.md", "on: push"),
            ];
            let dir = repo(LOADS, &[&matching[..], &leaving_it_out[..]].concat());

            let out = check_in(dir.path(), &[]);

            assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
            let mut names = matching.map(|(name, _)| name);
            names.sort_unstable();
            let expected: String = names.into_iter().map(note).collect();
            assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
            assert_eq!(words(&out.stderr), "");
        }

        #[test]
        fn are_those_of_the_repository_the_file_is_in_wherever_the_check_runs() {
            let dir = repo(LOADS, &[("ci.yml", "on: push")]);
            std::fs::remove_dir(dir.path().join(".git")).unwrap();
            std::fs::write(dir.path().join(".git"), "gitdir: elsewhere\n").unwrap();
            let elsewhere = repo(LOADS, &[("other.yml", "on: push")]);
            let path = dir.path().join(".dw/config.yml");

            let from_elsewhere = check_in(elsewhere.path(), &[path.to_str().unwrap()]);
            let from_beside = check_in(&dir.path().join(".dw"), &["config.yml"]);

            for out in [from_elsewhere, from_beside] {
                assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
                assert_eq!(String::from_utf8_lossy(&out.stdout), note("ci.yml"));
            }
        }

        #[test]
        fn are_not_looked_for_without_a_repository_or_workflows() {
            let no_repository = repo(LOADS, &[("ci.yml", "on: push")]);
            std::fs::remove_dir(no_repository.path().join(".git")).unwrap();
            let no_workflows = repo(LOADS, &[]);
            std::fs::remove_dir_all(no_workflows.path().join(".github")).unwrap();

            for dir in [no_repository, no_workflows] {
                let out = check_in(dir.path(), &[]);
                assert_eq!(out.status.code(), Some(0), "stderr: {}", words(&out.stderr));
                assert_eq!(words(&out.stdout), "");
                assert_eq!(words(&out.stderr), "");
            }
        }

        #[test]
        fn print_after_the_files_own_notes_and_beside_an_error_too() {
            let workflows = [("ci.yml", "on: push")];
            let noted = repo(&format!("{LOADS}  arbiter: true\n"), &workflows);
            let refused = repo("factory: {}\n", &workflows);

            let out = check_in(noted.path(), &[]);
            assert_eq!(
                String::from_utf8_lossy(&out.stdout),
                format!(
                    "note: factory.arbiter: is ignored; turn rulings on in Settings → Director\n{}",
                    note("ci.yml")
                )
            );

            let out = check_in(refused.path(), &[]);
            assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
            assert!(!words(&out.stderr).is_empty(), "no error printed");
            assert_eq!(String::from_utf8_lossy(&out.stdout), note("ci.yml"));
        }

        #[test]
        fn are_not_printed_when_the_file_cannot_be_read() {
            let dir = repo(LOADS, &[("ci.yml", "on: push")]);
            std::fs::remove_file(dir.path().join(".dw/config.yml")).unwrap();

            let out = check_in(dir.path(), &[]);

            assert_eq!(out.status.code(), Some(1), "exit: {:?}", out.status);
            assert_eq!(words(&out.stdout), "");
        }
    }

    #[test]
    fn its_help_says_what_it_cannot_check_and_that_it_reads_no_network_or_secret() {
        let out = foundryd(&["factory", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        assert!(
            words(&out.stdout).contains("check"),
            "help: {}",
            words(&out.stdout)
        );

        let out = foundryd(&["factory", "check", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        let help = words(&out.stdout);
        assert!(help.contains("[PATH]"), "help: {help}");
        assert!(
            help.contains("`<file>: <field>: <message>`, or `<file>: <message>`"),
            "help: {help}"
        );
        assert!(help.contains(".dw/config.yml"), "help: {help}");
        assert!(
            help.contains("cannot check rules that compare the file with the fleet's settings"),
            "help: {help}"
        );
        assert!(
            help.contains("logins against its `instructors`"),
            "help: {help}"
        );
        assert!(help.contains("`foundry-queue-build/`"), "help: {help}");
        assert!(
            help.contains("reads no network and no secret"),
            "help: {help}"
        );
    }

    #[test]
    fn its_help_says_only_an_older_builds_queue_makes_the_branches_it_notes() {
        let out = foundryd(&["factory", "check", "--help"]);
        assert!(out.status.success(), "exit: {:?}", out.status);
        let help = words(&out.stdout);
        assert!(
            help.contains(
                "The merge queue of this build makes no such branch: only a machine on an older build that coordinates the fleet builds candidates there."
            ),
            "help: {help}"
        );
        assert!(
            !help.contains("where the merge queue builds a candidate"),
            "help: {help}"
        );
    }
}

mod lessons_switch {
    use super::*;

    #[test]
    fn lessons_write_here_on_then_off_stores_the_choice_in_the_data_dir() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        let run = |choice: &str| {
            isolated(&["lessons", "write-here", choice], &home)
                .env("FOUNDRY_HOME", &data)
                .output()
                .expect("foundryd runs")
        };

        let out = run("on");
        assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
        assert!(foundryd::lessons::writes_here(&data));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("writes"), "stdout: {stdout}");

        let again = run("on");
        assert_eq!(again.status.code(), Some(0), "exit: {:?}", again.status);
        assert!(foundryd::lessons::writes_here(&data));

        let out = run("off");
        assert_eq!(out.status.code(), Some(0), "exit: {:?}", out.status);
        assert!(!foundryd::lessons::writes_here(&data));
    }

    #[test]
    fn lessons_write_here_with_neither_on_nor_off_exits_2_and_stores_nothing() {
        let home = tempfile::tempdir().unwrap();

        let out = isolated(&["lessons", "write-here", "maybe"], &home)
            .output()
            .expect("foundryd runs");

        assert_eq!(out.status.code(), Some(2), "exit: {:?}", out.status);
        assert!(!foundryd::lessons::writes_here(home.path()));
    }
}

mod factory_build_install {
    use foundryd::skills::hub::FACTORY_BUILD_INSTALL;

    use super::*;

    #[test]
    fn install_doc_runs_both_halves_of_the_command_a_stuck_reason_ends_with() {
        let doc = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/install.md"),
        )
        .unwrap();
        let code = code_of(&doc).join("\n");
        for half in [
            "git clone https://github.com/rawphp/skills ~/rawphp-skills",
            "cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh",
        ] {
            assert!(code.contains(half), "docs/install.md never runs `{half}`");
            assert!(
                FACTORY_BUILD_INSTALL.contains(half),
                "FACTORY_BUILD_INSTALL does not run `{half}`: {FACTORY_BUILD_INSTALL}"
            );
        }
    }
}

mod agy_event {
    use super::*;
    use serde_json::{Value, json};
    use std::path::Path;

    fn agy_event(home: &tempfile::TempDir, folder: &Path, source: &str, input: &[u8]) -> Output {
        let folder = folder.to_str().unwrap();
        let curl = home.path().join("no-curl-settings");
        let mut child = isolated(
            &[
                "agy-event",
                "--session-dir",
                folder,
                "--curl",
                curl.to_str().unwrap(),
                source,
            ],
            home,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("foundryd runs");
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    fn assert_ran(out: &Output, printed: &str) {
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), printed, "{out:?}");
    }

    #[test]
    fn a_hook_and_a_status_each_add_a_line_with_a_start_time_and_exit_0() {
        let home = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let hook = json!({"hookEventName": "Stop", "conversationId": "c"});
        let status = json!({"agent_state": "tool_use", "tool_confirmation_pending": true});

        let ran = agy_event(&home, folder.path(), "hook", hook.to_string().as_bytes());
        assert_ran(&ran, "{}");
        let ran = agy_event(
            &home,
            folder.path(),
            "status",
            status.to_string().as_bytes(),
        );
        assert_ran(&ran, "");

        let journal = std::fs::read_to_string(folder.path().join("events.jsonl")).unwrap();
        let lines: Vec<Value> = journal
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2, "{journal}");
        assert_eq!(lines[0]["hook_event_name"], "Stop");
        assert_eq!(lines[0]["session_id"], "c");
        assert_eq!(lines[1]["agent_state"], "tool_use");
        assert_eq!(lines[1]["tool_confirmation_pending"], true);
        for line in &lines {
            assert!(line["started"].as_u64() > Some(0), "{line}");
        }
    }

    #[test]
    fn a_missing_folder_and_input_it_cannot_read_exit_0_and_write_nothing() {
        let home = tempfile::tempdir().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("missing");
        for (source, good, printed) in [
            ("hook", r#"{"hookEventName":"Stop"}"#, "{}"),
            ("status", r#"{"agent_state":"idle"}"#, ""),
        ] {
            assert_ran(
                &agy_event(&home, &missing, source, good.as_bytes()),
                printed,
            );
            for bad in [b"".as_slice(), b"not json", b"\xff{"] {
                assert_ran(&agy_event(&home, folder.path(), source, bad), printed);
            }
        }
        assert!(!missing.exists());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn help_does_not_list_it() {
        let out = foundryd(&["--help"]);
        assert!(out.status.success(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("agy-event"));
    }
}

mod plugin {
    use super::*;
    use std::path::{Path, PathBuf};

    const SECRET: &str = "plugin:acme:ACME_KEY";
    const VALUE: &str = "unique-check-secret-mark";

    fn package() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let package = serde_json::json!({
            "name": "acme",
            "version": "1.2.0",
            "contract": 1,
            "stage": "review",
            "run": ["./check"],
            "minutes": 10,
            "secrets": ["ACME_KEY"]
        });
        std::fs::write(folder.path().join("plugin.json"), package.to_string()).unwrap();
        std::fs::write(folder.path().join("check"), "exit 0\n").unwrap();
        folder
    }

    fn plugin(
        home: &tempfile::TempDir,
        args: &[&str],
        answer: &str,
    ) -> (Option<i32>, String, String) {
        let args: Vec<&str> = std::iter::once("plugin")
            .chain(args.iter().copied())
            .collect();
        let out = fed(isolated(&args, home), answer);
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    fn digests(home: &tempfile::TempDir) -> Vec<PathBuf> {
        std::fs::read_dir(home.path().join("plugins/acme"))
            .map(|found| found.map(|item| item.unwrap().path()).collect())
            .unwrap_or_default()
    }

    fn too_deep_to_delete(folder: &Path) {
        std::fs::create_dir_all(folder).unwrap();
        let parts = tempfile::tempdir_in(folder.parent().unwrap()).unwrap();
        let mut deep = parts.path().join("0");
        std::fs::create_dir(&deep).unwrap();
        for part in 1..12 {
            let top = parts.path().join(part.to_string());
            let bottom = top.join("d".repeat(200)).join("d".repeat(200));
            std::fs::create_dir_all(&bottom).unwrap();
            std::fs::rename(&deep, bottom.join("d")).unwrap();
            deep = top;
        }
        std::fs::rename(&deep, folder.join("deep")).unwrap();
    }

    #[test]
    fn a_check_is_kept_listed_and_removed_and_a_no_changes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let source = package();
        let folder = source.path().to_str().unwrap();

        let (code, out, err) = plugin(&home, &["add", folder], "n\n");
        assert_eq!(code, Some(1));
        assert!(
            out.contains("Keep this check on this machine? [y/N]"),
            "{out}"
        );
        assert_eq!(err, "foundryd plugin add: nothing was kept\n");
        assert!(!home.path().join("plugins").exists());

        let (code, out, err) = plugin(&home, &["add", folder, "--yes"], "");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        let kept = digests(&home);
        assert_eq!(kept.len(), 1);
        assert_eq!(
            std::fs::read_to_string(kept[0].join("check")).unwrap(),
            "exit 0\n"
        );
        let digest = kept[0].file_name().unwrap().to_str().unwrap();
        assert!(
            out.contains(&format!("acme 1.2.0 is kept as {digest}\n")),
            "{out}"
        );

        assert!(
            secret_set(&home, SECRET, &format!("{VALUE}\n"))
                .status
                .success()
        );
        let (code, out, err) = plugin(&home, &["list"], "");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        assert_eq!(out, format!("acme 1.2.0 {digest}\n  ACME_KEY: set\n"));

        let (code, _, err) = plugin(&home, &["remove", "acme"], "n\n");
        assert_eq!(code, Some(1));
        assert_eq!(err, "foundryd plugin remove: nothing was removed\n");
        assert_eq!(digests(&home), kept);
        assert_eq!(held(&home, SECRET).as_deref(), Some(VALUE));

        let (code, out, err) = plugin(&home, &["remove", "acme", "--yes"], "");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        assert_eq!(out, "acme: 1 kept, 1 of its secrets set\nacme is removed\n");
        assert!(!home.path().join("plugins/acme").exists());
        assert_eq!(held(&home, SECRET), None);

        let (code, _, err) = plugin(&home, &["remove", "acme", "--yes"], "");
        assert_eq!(code, Some(1));
        assert!(err.contains("no check of that name"), "{err}");
    }

    #[test]
    fn files_that_cannot_be_deleted_are_named_and_stop_no_later_command() {
        let home = tempfile::tempdir().unwrap();
        let source = package();
        let folder = source.path().to_str().unwrap();
        too_deep_to_delete(&home.path().join("plugins/acme"));
        assert!(secret_set(&home, SECRET, "v\n").status.success());

        let (code, out, err) = plugin(&home, &["remove", "acme", "--yes"], "");
        assert_eq!(code, Some(1));
        assert!(!out.contains("acme is removed"), "{out}");
        let left = home.path().join("plugins/.passing-");
        assert!(
            err.starts_with("foundryd plugin remove: it is no longer kept"),
            "{err}"
        );
        assert!(err.contains(left.to_str().unwrap()), "{err}");
        assert_eq!(err.lines().count(), 1, "{err}");

        let (code, _, err) = plugin(&home, &["add", folder, "--yes"], "");
        assert_eq!(code, Some(0), "{err}");
        assert!(err.starts_with("warning: "), "{err}");
        assert!(err.contains(left.to_str().unwrap()), "{err}");
        assert_eq!(digests(&home).len(), 1);
        let (code, _, err) = plugin(&home, &["remove", "acme", "--yes"], "");
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(digests(&home).len(), 0);
    }

    #[test]
    fn a_script_is_kept_listed_and_removed_with_its_secret() {
        let home = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let manifest = serde_json::json!({
            "kind": "script",
            "contract": 1,
            "name": "acme",
            "version": "0.1.0",
            "run": ["./main.py"],
            "secrets": ["ACME_KEY"]
        });
        std::fs::write(source.path().join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(source.path().join("main.py"), "").unwrap();
        let folder = source.path().to_str().unwrap();

        let (code, out, err) = plugin(&home, &["add", folder], "y\n");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        assert!(
            out.contains(
                "This script runs as you, with no sandbox. It can read and change anything you \
                 can."
            ),
            "{out}"
        );
        assert!(secret_set(&home, SECRET, "v\n").status.success());
        let (_, out, _) = plugin(&home, &["list"], "");
        assert!(out.starts_with("scripts:\nacme 0.1.0 "), "{out}");
        assert!(out.ends_with("\n  ACME_KEY: set\n"), "{out}");
        let (code, _, err) = plugin(&home, &["remove", "acme"], "y\n");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        assert_eq!(held(&home, SECRET), None);
        assert!(!home.path().join("scripts/acme").exists());
    }

    #[test]
    fn help_does_not_say_a_check_runs() {
        let out = foundryd(&["plugin", "--help"]);
        assert!(
            words(&out.stdout).contains("does not run them yet"),
            "{out:?}"
        );
    }
}

mod script_new_and_try {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    const EVENTS: [&str; 12] = [
        "run.claimed",
        "run.needs_info",
        "run.stuck",
        "run.ended",
        "build.started",
        "build.pull_request",
        "gate.passed",
        "gate.failed",
        "review.passed",
        "review.findings",
        "pull_request.ready",
        "pull_request.merged",
    ];

    const SAYS_WHAT_IT_WAS_GIVEN: &str = "import os, sys\nsys.stderr.write(sys.stdin.read())\n";

    fn ran(mut command: Command) -> (Option<i32>, String, String) {
        let out = command
            .stdin(Stdio::null())
            .output()
            .expect("foundryd runs");
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (out.status.code(), text(out.stdout), text(out.stderr))
    }

    fn tried(home: &tempfile::TempDir, folder: &Path, more: &[&str]) -> Command {
        let folder = folder.to_str().unwrap();
        let args = [&["plugin", "try", folder], more].concat();
        isolated(&args, home)
    }

    fn script(main: &str, more: &Value) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let mut manifest = json!({
            "kind": "script",
            "contract": 1,
            "name": "acme",
            "version": "0.1.0",
            "run": ["python3", "main.py"]
        });
        for (name, value) in more.as_object().unwrap() {
            manifest[name] = value.clone();
        }
        std::fs::write(folder.path().join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(folder.path().join("main.py"), main).unwrap();
        folder
    }

    fn given(log: &str) -> Value {
        let line = log
            .lines()
            .find(|line| line.trim_start().starts_with("{\"contract\""))
            .unwrap_or_else(|| panic!("no input in {log}"));
        serde_json::from_str(line.trim()).unwrap()
    }

    #[test]
    fn a_new_script_prints_a_badge_with_nothing_edited() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let mut new = isolated(&["plugin", "new", "my-badge"], &home);
        new.current_dir(work.path());
        let (code, out, err) = ran(new);
        assert_eq!((code, err.as_str()), (Some(0), ""));
        assert!(out.contains("foundryd plugin try my-badge"), "{out}");
        let folder = work.path().join("my-badge");
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(folder.join("plugin.json")).unwrap()).unwrap();
        assert_eq!(manifest["name"], "my-badge");
        assert_eq!(manifest["run"], json!(["python3", "main.py"]));

        let mut trial = isolated(&["plugin", "try", "my-badge"], &home);
        trial.current_dir(work.path());
        let (code, out, err) = ran(trial);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        assert!(out.contains("\n  [PR opened] good · my-badge\n"), "{out}");
        assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_new_script_is_refused_a_bad_name_and_a_folder_that_is_there() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let new = |name: &str| {
            let mut new = isolated(&["plugin", "new", name], &home);
            new.current_dir(work.path());
            ran(new)
        };
        for name in ["../up", "Upper", "council", ""] {
            let (code, _, err) = new(name);
            assert_eq!(code, Some(1), "{name}");
            assert!(err.contains("name: must be"), "{name}: {err}");
        }
        std::fs::create_dir(work.path().join("mine")).unwrap();
        std::fs::write(work.path().join("mine/main.py"), "kept").unwrap();
        let (code, _, err) = new("mine");
        assert_eq!(code, Some(1));
        assert_eq!(err, "foundryd plugin new: mine is already there\n");
        assert_eq!(
            std::fs::read(work.path().join("mine/main.py")).unwrap(),
            b"kept"
        );
        assert_eq!(std::fs::read_dir(work.path()).unwrap().count(), 1);
    }

    #[test]
    fn it_says_first_that_the_script_really_runs_as_you() {
        let home = tempfile::tempdir().unwrap();
        let folder = script("", &json!({}));
        let (code, out, err) = ran(tried(&home, folder.path(), &[]));
        assert_eq!((code, err.as_str()), (Some(0), ""));
        assert!(
            out.starts_with(
                "This script runs as you, with no sandbox. It can read and change anything you \
                 can. What it does outside Foundry is real.\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn each_of_the_twelve_events_is_given_with_no_data_directory() {
        let home = tempfile::tempdir().unwrap();
        let folder = script(SAYS_WHAT_IT_WAS_GIVEN, &json!({}));
        for event in EVENTS {
            let mut command = tried(&home, folder.path(), &["--event", event]);
            command.env_remove("FOUNDRY_HOME").env_remove("HOME");
            let (code, out, err) = ran(command);
            assert_eq!((code, err.as_str()), (Some(0), ""), "{event}");
            let given = given(&out);
            assert_eq!(given["event"]["event"], event);
            assert_eq!(given["settings"], json!({}));
            let has = |name: &str| given["event"].get(name).is_some();
            assert_eq!(has("code"), event == "run.stuck", "{event}");
            let early = [
                "run.claimed",
                "run.needs_info",
                "run.stuck",
                "build.started",
            ];
            assert_eq!(has("pull_request"), !early.contains(&event), "{event}");
            let on_a_head = [
                "gate.passed",
                "gate.failed",
                "review.passed",
                "review.findings",
                "pull_request.ready",
            ];
            assert_eq!(has("head"), on_a_head.contains(&event), "{event}");
        }
    }

    #[test]
    fn a_merged_run_has_no_card_so_its_badge_and_facts_are_on_the_settings_page() {
        let home = tempfile::tempdir().unwrap();
        let main = format!(
            "print('''{}''')\n",
            json!({
                "badge": { "text": "Built", "tone": "warn" },
                "facts": [{ "name": "Address", "value": "up" }],
                "message": "It is being built."
            })
        );
        let folder = script(
            &main,
            &json!({ "actions": [{ "id": "rebuild", "label": "Rebuild preview" }] }),
        );
        let merged = ["--event", "pull_request.merged"];
        let (code, out, err) = ran(tried(&home, folder.path(), &merged));
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        for shown in [
            "\nIts badge, on its settings page, as a merged run has no card:\n  [Built] warn · acme\n",
            "\nIts facts, on its settings page:\n  acme\n    Address: up\n",
            "\nIn Settings, beside this start:\n  It is being built.\n",
        ] {
            assert!(out.contains(shown), "no {shown:?} in {out}");
        }
        for absent in ["On the run's card", "button:", "To the person who pressed"] {
            assert!(!out.contains(absent), "{absent:?} in {out}");
        }
    }

    #[test]
    fn with_no_event_asked_it_is_given_the_first_its_manifest_names() {
        let home = tempfile::tempdir().unwrap();
        let folder = script(
            SAYS_WHAT_IT_WAS_GIVEN,
            &json!({ "events": ["gate.failed", "run.stuck"] }),
        );
        let (code, out, err) = ran(tried(&home, folder.path(), &[]));
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        assert_eq!(given(&out)["event"]["event"], "gate.failed");
        assert!(!out.contains("plugin.json does not name"), "{out}");

        let other = ["--event", "run.claimed"];
        let (code, out, err) = ran(tried(&home, folder.path(), &other));
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        assert_eq!(given(&out)["event"]["event"], "run.claimed");
        assert!(
            out.contains(
                "plugin.json does not name run.claimed, so Foundry would not start it for one.\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn an_action_is_given_as_a_press_and_each_place_is_printed() {
        let home = tempfile::tempdir().unwrap();
        let main = format!(
            "{SAYS_WHAT_IT_WAS_GIVEN}print('''{}''')\n",
            json!({
                "badge": { "text": "Built", "tone": "warn" },
                "facts": [{ "name": "Address", "value": "up", "link": "https://a.example/1" }],
                "message": "It is being built."
            })
        );
        let folder = script(
            &main,
            &json!({
                "about": "Builds a preview",
                "actions": [{ "id": "rebuild", "label": "Rebuild preview" }],
                "link": { "label": "Previews", "url": "https://a.example/all" },
                "settings": [
                    { "id": "days", "label": "Keep for", "section": "Time", "type": "number",
                      "min": 1, "max": 30, "unit": "days", "default": 7 },
                    { "id": "on", "label": "Loud", "type": "switch", "default": false,
                      "help": "Says more" },
                    { "id": "size", "label": "Size", "type": "choice",
                      "options": ["Small", "Full"], "default": "Small", "per_project": true }
                ]
            }),
        );
        let (code, out, err) = ran(tried(
            &home,
            folder.path(),
            &["--action", "rebuild", "--set", "days=3", "--set", "on=true"],
        ));
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        let given = given(&out);
        assert_eq!(given["action"]["id"], "rebuild");
        assert!(given.get("event").is_none());
        assert_eq!(
            given["settings"],
            json!({ "days": 3, "on": true, "size": "Small" })
        );
        for shown in [
            "\nOn the run's card:\n  [Built] warn · acme\n",
            "\nIn the run's peek and Jump to:\n  acme\n    Address: up (https://a.example/1)\n    \
             button: Rebuild preview\n",
            "\nTo the person who pressed:\n  It is being built.\n",
            "\nOn its settings page:\n  acme\n  Builds a preview\n  version 0.1.0\n",
            "  Previews: https://a.example/all\n",
            "  Time\n    Keep for: 3 days (a number from 1 to 30)\n    Loud: On\n      Says more\n    \
             Size: Small (Small, Full; can differ by project)\n",
            "\nIts log:\n  {\"contract\"",
        ] {
            assert!(out.contains(shown), "no {shown:?} in {out}");
        }
    }

    #[test]
    fn what_is_asked_wrongly_is_refused_by_name_and_nothing_runs() {
        let home = tempfile::tempdir().unwrap();
        let folder = script(
            "open('ran', 'w')\n",
            &json!({ "settings": [
                { "id": "days", "label": "Days", "type": "number", "min": 1, "max": 30,
                  "default": 7 },
                { "id": "on", "label": "On", "type": "switch", "default": false }
            ] }),
        );
        for (args, named) in [
            (
                ["--event", "run.gone"],
                "--event: must be one of run.claimed, ",
            ),
            (
                ["--action", "gone"],
                "--action: the script has no action gone",
            ),
            (["--set", "gone=1"], "--set: the script has no setting gone"),
            (["--set", "days"], "--set: must be <id>=<value>"),
            (["--set", "days=31"], "--set days: must be"),
            (["--set", "days=x"], "--set days: must be"),
            (["--set", "on=maybe"], "--set on: must be"),
        ] {
            let (code, out, err) = ran(tried(&home, folder.path(), &args));
            assert_eq!(code, Some(1), "{args:?}: {out}");
            assert!(
                err.starts_with(&format!("foundryd plugin try: {named}")),
                "{args:?}: {err}"
            );
        }
        let both = ["--event", "run.claimed", "--action", "gone"];
        assert_eq!(ran(tried(&home, folder.path(), &both)).0, Some(2));
        assert!(!folder.path().join("ran").exists());
        assert!(!folder.path().join("__pycache__").exists());
    }

    #[test]
    fn each_field_of_the_answer_that_breaks_a_rule_is_named_with_the_log() {
        let home = tempfile::tempdir().unwrap();
        let folder = script(
            "import sys\nprint('here', file=sys.stderr)\n\
             print('{\"badge\":{\"text\":\"x\",\"tone\":\"loud\"},\"message\":4}')\n",
            &json!({}),
        );
        let (code, out, err) = ran(tried(&home, folder.path(), &[]));
        assert_eq!(code, Some(1));
        assert_eq!(err, "foundryd plugin try: its answer breaks a rule\n");
        assert!(
            out.contains("  badge.tone: must be neutral, good, warn or bad\n"),
            "{out}"
        );
        assert!(out.contains("  message: must be "), "{out}");
        assert!(out.contains("\nIts log:\n  here\n"), "{out}");
        assert!(out.contains("\nOn its settings page:\n"), "{out}");
        assert!(!out.contains("On the run's card"), "{out}");
    }

    #[test]
    fn it_prints_only_its_own_environment_and_its_temporary_folder_is_gone() {
        let home = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        for (name, value) in [
            ("plugin:acme:ACME_KEY", "acme-secret-mark\n"),
            ("plugin:other:OTHER_KEY", "other-secret-mark\n"),
        ] {
            assert!(secret_set(&home, name, value).status.success());
        }
        let folder = script(
            "import json, os, sys\n\
             open(os.path.join(os.environ['TMPDIR'], 'left'), 'w')\n\
             os.environ.pop('LC_CTYPE', None)\n\
             os.environ.pop('__CF_USER_TEXT_ENCODING', None)\n\
             print(json.dumps(dict(os.environ)), file=sys.stderr)\n",
            &json!({ "secrets": ["ACME_KEY", "NOT_THERE"] }),
        );
        let mut command = tried(&home, folder.path(), &[]);
        command
            .env("GH_TOKEN", "github-mark")
            .env("ANTHROPIC_AUTH_TOKEN", "gateway-mark")
            .env("LANG", "C")
            .env("TMPDIR", temp.path());
        let (code, out, err) = ran(command);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        let line = out.lines().find(|line| line.starts_with("  {")).unwrap();
        let env: Value = serde_json::from_str(line.trim()).unwrap();
        let names: Vec<&String> = env.as_object().unwrap().keys().collect();
        assert_eq!(names, ["ACME_KEY", "HOME", "LANG", "PATH", "TMPDIR"]);
        for mark in ["github-mark", "gateway-mark", "secret-mark"] {
            assert!(!out.contains(mark), "{mark} in {out}");
        }
        assert!(
            env["TMPDIR"]
                .as_str()
                .unwrap()
                .starts_with(temp.path().to_str().unwrap())
        );
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
        assert!(
            out.contains("NOT_THERE is not set: foundryd secret set plugin:acme:NOT_THERE\n"),
            "{out}"
        );
        assert!(!out.contains("ACME_KEY is not set"), "{out}");
        assert!(
            out.contains("  ACME_KEY: set\n  NOT_THERE: not set\n"),
            "{out}"
        );
    }

    #[test]
    fn a_control_character_of_the_script_does_not_reach_the_terminal() {
        let home = tempfile::tempdir().unwrap();
        let folder = script(
            "import sys\nsys.stderr.write('\\x1b[2Jcleared\\n')\n\
             print('{\"message\":\"\\\\u001b[2Jgone\\\\nnext\"}')\n",
            &json!({}),
        );
        let (code, out, _) = ran(tried(&home, folder.path(), &[]));
        assert_eq!(code, Some(0));
        assert!(!out.contains('\u{1b}'), "{out:?}");
        assert!(out.contains("  \\u{1b}[2Jcleared\n"), "{out}");
        assert!(out.contains("  \\u{1b}[2Jgone\n  next\n"), "{out}");
    }

    #[test]
    fn a_stop_from_the_keyboard_ends_the_script_and_leaves_nothing() {
        let home = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let folder = script(
            "import os, subprocess, time\n\
             child = subprocess.Popen(['sleep', '300'])\n\
             open('pid.part', 'w').write(str(child.pid))\n\
             os.rename('pid.part', 'pid')\n\
             time.sleep(300)\n",
            &json!({}),
        );
        let pid = folder.path().join("pid");
        let mut command = tried(&home, folder.path(), &[]);
        let child = command
            .env("TMPDIR", temp.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let begun = Instant::now();
        while !pid.exists() {
            assert!(
                begun.elapsed() < Duration::from_secs(30),
                "it never started"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let signalled = nix::unistd::Pid::from_raw(child.id().try_into().unwrap());
        nix::sys::signal::kill(signalled, nix::sys::signal::Signal::SIGINT).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(begun.elapsed() < Duration::from_secs(45));
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(words(&out.stderr), "foundryd plugin try: it was stopped");
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
        let left: i32 = std::fs::read_to_string(&pid).unwrap().parse().unwrap();
        let state = std::fs::read_to_string(format!("/proc/{left}/stat")).unwrap_or_default();
        assert!(state.is_empty() || state.contains(") Z "), "{state}");
    }

    #[test]
    fn the_new_script_can_also_be_started_by_itself() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let mut new = isolated(&["plugin", "new", "mine"], &home);
        new.current_dir(work.path());
        assert_eq!(ran(new).0, Some(0));
        let main = std::fs::metadata(work.path().join("mine/main.py")).unwrap();
        assert_eq!(main.permissions().mode() & 0o111, 0o111);
    }
}

mod review_try {
    use std::io::{BufRead as _, BufReader, Read as _};

    use foundry_proto::ids::ProjectId;
    use foundry_proto::messages::PROTOCOL;
    use foundry_proto::settings::Project;

    use super::*;

    #[test]
    fn help_says_it_spends_model_calls_reads_no_token_and_posts_nothing() {
        let out = foundryd(&["review-round", "try", "--help"]);

        assert!(out.status.success());
        let said = words(&out.stdout);
        for part in [
            "spends model calls",
            "reads no GitHub token",
            "posts nothing",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }

    #[test]
    fn help_asks_only_for_instructors_comments_on_the_issue() {
        let out = foundryd(&["review-round", "try", "--help"]);

        let said = words(&out.stdout);
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            said.contains("Instructors' comments on the issue, one file for each"),
            "{said}"
        );
        assert!(
            said.contains("Leave out comments on the pull request"),
            "{said}"
        );
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let done = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status()
            .expect("git runs");
        assert!(done.success(), "{args:?}");
    }

    fn request(stream: &std::net::TcpStream) -> String {
        let mut from = BufReader::new(stream);
        let mut line = String::new();
        from.read_line(&mut line).unwrap();
        let mut length = 0;
        loop {
            let mut header = String::new();
            from.read_line(&mut header).unwrap();
            if header.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = header.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
        }
        std::io::copy(&mut from.take(length), &mut std::io::sink()).unwrap();
        let (asked, _) = line.trim().rsplit_once(' ').unwrap();
        asked.to_owned()
    }

    #[test]
    fn a_daemon_that_forgot_the_review_ends_the_command_and_names_the_workspace() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        for message in ["first", "second"] {
            git(&repo, &["commit", "-q", "--allow-empty", "-m", message]);
        }
        let mut settings = Store::open(home.path().join("store.sqlite"))
            .unwrap()
            .settings()
            .unwrap();
        settings.projects.push(Project {
            id: ProjectId::random(),
            name: "demo".to_owned(),
            repo: "https://github.com/acme/demo".to_owned(),
            login: None,
        });
        let state = serde_json::json!({
            "type": "state", "protocol": PROTOCOL, "records": [], "settings": settings,
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let daemon = std::thread::spawn(move || {
            let answers = [
                ("200 OK", state.to_string()),
                ("201 Created", r#"{"id": "the-workspace"}"#.to_owned()),
                ("404 Not Found", r#"{"error": "no review here"}"#.to_owned()),
            ];
            answers.map(|(status, body)| {
                let (mut stream, _) = listener.accept().unwrap();
                let asked = request(&stream);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                asked
            })
        });

        let out = isolated(
            &[
                "review-round",
                "try",
                "--project",
                "demo",
                "--repo",
                repo.to_str().unwrap(),
                "--base",
                "HEAD~1",
                "--head",
                "HEAD",
            ],
            &home,
        )
        .env("FOUNDRY_PORT", port.to_string())
        .output()
        .unwrap();

        let said = words(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(
            said.contains("the daemon no longer knows this review"),
            "{said}"
        );
        assert!(said.contains("Archive workspace the-workspace"), "{said}");
        assert!(out.stdout.is_empty(), "{out:?}");
        assert_eq!(
            daemon.join().unwrap(),
            [
                "GET /api/state",
                "POST /api/review-tries",
                "GET /api/review-tries/the-workspace",
            ]
        );
    }
}
