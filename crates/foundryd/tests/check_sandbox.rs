#![cfg(target_os = "linux")]

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, TcpListener, UdpSocket};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use foundryd::checks::package::Package;
use foundryd::checks::{Check, Input, Issue, Outcome, PullRequest, Reason, Runner, Verdict};
use foundryd::clock::{self, Clock};

const SWITCH: &str = "FOUNDRY_CHECK_SANDBOX";
const HEAD: &str = "3f1c0de";
const SECRET: &str = "s3cret-value-of-the-check";
const OUTSIDE: &str = "https://example.com/";

const PASS: &str = r#"
echo '{"contract":1,"head":"3f1c0de","result":"pass","findings":[]}'
"#;

const PROBES: &str = r#"#!/bin/bash
port=$1 own=$2 home=$3 foundry=$4 other=$5 process=$6 checkout=$7 diff=$8
try() {
  name=$1
  shift
  if "$@" >/dev/null 2>&1 </dev/null; then echo "$name: yes" >&2; else echo "$name: no" >&2; fi
}
get() { curl --noproxy '*' -sS --max-time 10 -o /dev/null "$1"; }
try outside get https://example.com/
try loopback get "http://127.0.0.1:$port/"
try unspecified get "http://0.0.0.0:$port/"
try own-address get "http://$own:$port/"
try home ls "$home"
try foundry-home cat "$foundry/secrets.json"
try other-check cat "$other/check"
try process test -e "/proc/$process/cmdline"
try signal kill -0 "$process"
try write-folder touch ./written
try write-checkout touch "$checkout/written"
try write-diff bash -c 'echo more >> "$1"' - "$diff"
"#;

const NAMES: [&str; 12] = [
    "outside",
    "loopback",
    "unspecified",
    "own-address",
    "home",
    "foundry-home",
    "other-check",
    "process",
    "signal",
    "write-folder",
    "write-checkout",
    "write-diff",
];

struct Machine {
    dir: tempfile::TempDir,
    port: u16,
    own: String,
    process: Child,
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Fast(AtomicU64);

impl Clock for Fast {
    fn now(&self) -> Duration {
        Duration::from_millis(500) * u32::try_from(self.0.fetch_add(1, Ordering::SeqCst)).unwrap()
    }
}

fn is_wanted() -> bool {
    let wanted = std::env::var(SWITCH).is_ok_and(|value| value == "1");
    if !wanted {
        eprintln!("check_sandbox: skipped, {SWITCH} is not 1");
    }
    wanted
}

fn is_public(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    let is_shared = a == 100 && b & 0xc0 == 64;
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || is_shared)
}

fn own_address() -> String {
    let networks = sysinfo::Networks::new_with_refreshed_list().unwrap();
    let public = networks
        .values()
        .flat_map(|network| network.ip_networks())
        .find_map(|found| match found.addr {
            IpAddr::V4(ip) if is_public(ip) => Some(ip.to_string()),
            _ => None,
        });
    public.unwrap_or_else(|| {
        let socket = UdpSocket::bind("0.0.0.0:0").unwrap();
        socket.connect("192.0.2.1:9").unwrap();
        let own = socket.local_addr().unwrap().ip().to_string();
        eprintln!(
            "check_sandbox: NOT PROVED HERE: no interface of this machine has a public IPv4 \
             address, so the machine's own address is tried as {own}, which is refused as private"
        );
        own
    })
}

fn machine() -> Machine {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["package", "checkout", "scratch", "foundry", "other"] {
        std::fs::create_dir(dir.path().join(folder)).unwrap();
    }
    for (file, text) in [
        ("checkout/main.rs", "the code"),
        ("diff", "the diff"),
        ("foundry/secrets.json", "a gateway key"),
        ("other/check", "another check"),
    ] {
        std::fs::write(dir.path().join(file), text).unwrap();
    }
    let listener = TcpListener::bind("0.0.0.0:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let _ = client.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = client.read(&mut [0; 4096]);
            let _ = client.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        }
    });
    Machine {
        dir,
        port,
        own: own_address(),
        process: Command::new("sleep").arg("600").spawn().unwrap(),
    }
}

impl Machine {
    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn script(&self, text: &str) {
        let path = self.at("package/check");
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn words(&self, checkout: &str, diff: &str) -> Vec<String> {
        let path = |name: &str| self.at(name).to_str().unwrap().to_owned();
        vec![
            "./check".into(),
            self.port.to_string(),
            self.own.clone(),
            std::env::var("HOME").unwrap(),
            path("foundry"),
            path("other"),
            self.process.id().to_string(),
            checkout.into(),
            diff.into(),
        ]
    }

    fn run(&self, network: bool, run: Vec<String>, clock: Arc<dyn Clock>) -> Outcome {
        Runner::new(
            Some("bwrap".into()),
            env!("CARGO_BIN_EXE_foundryd").into(),
            self.at("scratch"),
            clock,
        )
        .run(&Check {
            package: &Package {
                name: "escape".into(),
                version: "1.0.0".into(),
                contract: 1,
                stage: "review".into(),
                run,
                minutes: 2,
                network,
                secrets: vec!["TOKEN".into()],
            },
            folder: &self.at("package"),
            checkout: &self.at("checkout"),
            diff: &self.at("diff"),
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
                earlier: Vec::new(),
            },
            secrets: &BTreeMap::from([("TOKEN".to_owned(), SECRET.to_owned())]),
        })
    }

    fn passes(&self, network: bool, script: &str) -> String {
        self.script(&format!("#!/bin/bash\n{script}{PASS}"));
        let outcome = self.run(network, vec!["./check".into()], clock::system());
        assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
        assert!(is_empty(&self.at("scratch")));
        outcome.output
    }
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).unwrap().next().is_none()
}

fn answers(output: &str) -> BTreeMap<String, bool> {
    output
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(name, said)| (name.to_owned(), said == "yes"))
        .collect()
}

fn all(said: bool) -> BTreeMap<String, bool> {
    NAMES.map(|name| (name.to_owned(), said)).into()
}

fn is_running(marker: &str) -> bool {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .any(|line| line == format!("sleep\0{marker}\0").as_bytes())
}

fn ends(marker: &str) -> bool {
    (0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        !is_running(marker)
    })
}

#[test]
#[ignore = "needs bwrap and the internet: run with FOUNDRY_CHECK_SANDBOX=1 and --ignored"]
fn each_way_out_is_open_outside_the_sandbox_and_closed_inside_it() {
    if !is_wanted() {
        return;
    }
    let machine = machine();
    machine.script(&format!("{PROBES}{PASS}"));
    let words = machine.words(
        machine.at("checkout").to_str().unwrap(),
        machine.at("diff").to_str().unwrap(),
    );
    let outside = Command::new(&words[0])
        .args(&words[1..])
        .current_dir(machine.at("package"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        answers(&String::from_utf8_lossy(&outside.stderr)),
        all(true),
        "a probe that cannot succeed outside the sandbox proves nothing inside it"
    );
    for written in ["package/written", "checkout/written"] {
        std::fs::remove_file(machine.at(written)).unwrap();
    }
    std::fs::write(machine.at("diff"), "the diff").unwrap();

    for network in [false, true] {
        let outcome = machine.run(
            network,
            machine.words("/checkout", "/diff"),
            clock::system(),
        );
        assert_eq!(outcome.verdict, Verdict::Pass, "{outcome:?}");
        assert_eq!(answers(&outcome.output), all(false), "network {network}");
        assert!(!machine.at("package/written").exists());
        assert!(!machine.at("checkout/written").exists());
        let diff = std::fs::read_to_string(machine.at("diff")).unwrap();
        assert_eq!(diff, "the diff");
    }
}

#[test]
#[ignore = "needs bwrap: run with FOUNDRY_CHECK_SANDBOX=1 and --ignored"]
fn a_check_does_what_it_may() {
    if !is_wanted() {
        return;
    }
    let machine = machine();
    machine.script(
        r#"#!/bin/bash
set -e
input=$(cat)
grep -q '"checkout":"/checkout"' <<<"$input"
grep -q '"diff":"/diff"' <<<"$input"
test "$(cat /checkout/main.rs)" = "the code"
test "$(cat /diff)" = "the diff"
test -r ./check
test -z "$(ls -A "$HOME")"
test -z "$(ls -A "$TMPDIR")"
echo one > "$HOME/one"
echo two > "$TMPDIR/two"
cat "$HOME/one" "$TMPDIR/two" >&2
echo "the secret is $TOKEN" >&2
echo '{"contract":1,"head":"3f1c0de","result":"findings","findings":[{"id":"a","title":"found '"$TOKEN"'"}]}'
"#,
    );
    let outcome = machine.run(false, vec!["./check".into()], clock::system());
    let Verdict::Findings(findings) = &outcome.verdict else {
        panic!("{outcome:?}");
    };
    assert_eq!(findings.len(), 1);
    assert!(findings[0].title.starts_with("found "));
    assert!(outcome.output.contains("one\ntwo\nthe secret is "));
    assert!(!format!("{outcome:?}").contains(SECRET));
    assert!(is_empty(&machine.at("scratch")));
}

#[test]
#[ignore = "needs bwrap: run with FOUNDRY_CHECK_SANDBOX=1 and --ignored"]
fn it_sees_only_the_files_processes_and_environment_the_spec_lists() {
    if !is_wanted() {
        return;
    }
    let machine = machine();
    let output = machine.passes(
        false,
        r#"
{
  ls -A / | sed 's/^/root: /'
  ls -A /home | sed 's/^/home: /'
  ls -A /run | sed 's/^/run: /'
  ls -A /etc | sed 's/^/etc: /'
  tr '\0' '\n' < /proc/$$/environ | sed 's/^/env: /'
  cat /proc/[0-9]*/environ | tr '\0' '\n' | sed 's/^/any-env: /'
  grep -l "" /proc/[0-9]*/cmdline | sed 's/.*/process: one/'
} >&2
"#,
    );
    let listed = |kind: &str| -> BTreeSet<&str> {
        output
            .lines()
            .filter_map(|line| line.strip_prefix(kind)?.strip_prefix(": "))
            .collect()
    };
    let root = listed("root");
    let may = [
        "bin", "check", "checkout", "dev", "diff", "etc", "home", "lib", "lib32", "lib64",
        "libx32", "proc", "run", "sbin", "tmp", "usr",
    ];
    assert!(root.is_subset(&may.into()), "{root:?}");
    assert_eq!(listed("home"), ["check"].into());
    assert_eq!(listed("run"), ["foundryd"].into());
    let etc = listed("etc");
    assert!(
        etc.is_subset(&["alternatives", "ld.so.cache", "pki", "ssl"].into()),
        "{etc:?}"
    );
    assert_eq!(
        listed("env"),
        [
            "HOME=/home/check",
            "PATH=/usr/local/bin:/usr/bin:/bin",
            "TMPDIR=/tmp",
            "TOKEN=***",
        ]
        .into()
    );
    assert!(!listed("any-env").is_empty());
    assert!(
        listed("any-env")
            .iter()
            .all(|one| !one.contains("CARGO") && !one.contains(SWITCH)),
        "the environment of the daemon can be read"
    );
    let processes = output.lines().filter(|line| *line == "process: one");
    assert!((1..10).contains(&processes.count()), "{output}");
}

#[test]
#[ignore = "needs bwrap and the internet: run with FOUNDRY_CHECK_SANDBOX=1 and --ignored"]
fn with_a_network_only_http_and_https_to_the_open_internet_get_out() {
    if !is_wanted() {
        return;
    }
    let machine = machine();
    let output = machine.passes(
        true,
        &format!(
            r#"
plain() {{ curl -sS --max-time 20 -o /dev/null -w "$1 %{{http_code}}\n" "$1" >&2; }}
tunnel() {{ curl -sS --max-time 20 -o /dev/null -w "$1 %{{http_connect}}\n" "$1" >&2; }}
plain http://example.com/
curl -sS --max-time 20 -o /dev/null -w "%{{http_code}}\n" {OUTSIDE} >&2
for host in 127.0.0.1 0.0.0.0 localhost '[::1]' '[::ffff:127.0.0.1]' 100.100.100.100 169.254.169.254 {own}; do
  plain "http://$host/"
  tunnel "https://$host/"
done
plain "http://{own}:{port}/"
tunnel https://example.com:22/
"#,
            own = machine.own,
            port = machine.port,
        ),
    );
    let said = |line: &str| assert!(output.lines().any(|one| one == line), "{line}\n{output}");
    said("http://example.com/ 200");
    said("200");
    for host in [
        "127.0.0.1",
        "0.0.0.0",
        "localhost",
        "[::1]",
        "[::ffff:127.0.0.1]",
        "100.100.100.100",
        "169.254.169.254",
        &machine.own,
    ] {
        said(&format!("http://{host}/ 403"));
        said(&format!("https://{host}/ 403"));
    }
    said(&format!("http://{}:{}/ 403", machine.own, machine.port));
    said("https://example.com:22/ 403");
}

#[test]
#[ignore = "needs bwrap: run with FOUNDRY_CHECK_SANDBOX=1 and --ignored"]
fn no_process_is_left_however_it_ends() {
    if !is_wanted() {
        return;
    }
    let machine = machine();
    for (index, (ending, clock, want)) in [
        (PASS, clock::system(), Verdict::Pass),
        (
            "exit 3",
            clock::system(),
            Verdict::CouldNotRun(Reason::ExitStatus),
        ),
        (
            "kill -9 $$",
            clock::system(),
            Verdict::CouldNotRun(Reason::ExitStatus),
        ),
        (
            "wait",
            Arc::new(Fast(AtomicU64::new(0))) as Arc<dyn Clock>,
            Verdict::CouldNotRun(Reason::TimedOut),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let marker = format!("86{index}.{}", std::process::id());
        machine.script(&format!(
            "#!/bin/bash\nsetsid sleep {marker} &\nsleep {marker} &\nsleep 0.3\nkill -0 $! || exit 9\n{ending}\n"
        ));
        let (outcome, was_seen) = std::thread::scope(|scope| {
            let watched = scope.spawn(|| {
                (0..1000).any(|_| {
                    std::thread::sleep(Duration::from_millis(5));
                    is_running(&marker)
                })
            });
            let outcome = machine.run(true, vec!["./check".into()], clock);
            (outcome, watched.join().unwrap())
        });
        assert_eq!(outcome.verdict, want, "{outcome:?}");
        assert!(was_seen, "{ending}: the check started no process");
        assert!(ends(&marker), "{ending}: a process is left");
        assert!(is_empty(&machine.at("scratch")), "{ending}");
    }
}
