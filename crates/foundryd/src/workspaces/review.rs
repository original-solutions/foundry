use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::Duration;

use foundryd::clock::{self, Clock};
use foundryd::process::{Ran, run_bounded};
use serde::Deserialize;
use serde_json::Value;

const LIMIT: Duration = Duration::from_secs(50 * 60);
const PYTHON: &str = "python3";
const GIT: &str = "git";
const RESULT: &str = ".factory/review-result.txt";
const STATE: &str = ".factory/review-state.json";
const OUTPUT_LIMIT: usize = 64 * 1024 * 1024;
const REVIEW_FILE: &str = ".review.md";

const DONE: u8 = 0;
const BAD_REQUEST: u8 = 2;
const DIFF_FAILED: u8 = 3;
const STATE_FAILED: u8 = 4;
const BRANCH_FAILED: u8 = 5;
const REVIEW_FAILED: u8 = 6;
const POST_FAILED: u8 = 7;
const TIMED_OUT: u8 = 8;
const WRITE_FAILED: u8 = 9;
const OPEN: u8 = 10;
const INCOMPLETE: u8 = 11;
const HANDED_OFF: u8 = 12;
const FILE_CHANGED: u8 = 13;
const NO_CHANGE: u8 = 14;
const STALE: u8 = 15;

struct Tools {
    python: PathBuf,
    git: PathBuf,
    limit: Duration,
    clock: Arc<dyn Clock>,
}

impl Tools {
    fn system() -> Self {
        Tools {
            python: PathBuf::from(PYTHON),
            git: PathBuf::from(GIT),
            limit: LIMIT,
            clock: clock::system(),
        }
    }
}

#[derive(Deserialize)]
struct Request {
    repo: String,
    pr: u64,
    issue: u64,
    attempt: u64,
    k: u64,
    base: String,
    head: String,
    title: String,
    body: String,
    login: String,
    checkout: PathBuf,
    out: PathBuf,
}

#[derive(Deserialize)]
struct State {
    round: u64,
    head: String,
    #[serde(default)]
    findings: Vec<StateFinding>,
}

#[derive(Deserialize)]
struct StateFinding {
    #[serde(default)]
    severity: String,
    #[serde(default)]
    status: String,
}

#[derive(Deserialize)]
struct Verdict {
    status: String,
    round: u64,
    score: Value,
    head: String,
    #[serde(default)]
    counts: Option<Counts>,
    #[serde(default)]
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
struct Counts {
    #[serde(default)]
    blocker: u64,
    #[serde(default)]
    action: u64,
}

#[derive(Deserialize)]
struct Finding {
    id: Value,
    severity: String,
    status: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    fix: Option<String>,
    #[serde(default)]
    sites: Vec<Value>,
}

struct Ended {
    code: u8,
    state: Option<String>,
    findings: Vec<String>,
    last: Option<String>,
}

impl Ended {
    fn before_state(code: u8) -> Self {
        Ended {
            code,
            state: None,
            findings: Vec::new(),
            last: None,
        }
    }

    fn render(&self, head: &str) -> String {
        let mut text = format!("commit: {head}\nexit: {}\n", self.code);
        if let Some(state) = &self.state {
            text.push_str(&format!("review-gate-state: {state}\n"));
        }
        for finding in &self.findings {
            text.push_str(&format!("finding: {finding}\n"));
        }
        if let Some(last) = &self.last {
            text.push_str(&format!("last: {last}\n"));
        }
        text
    }
}

struct Exited {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

struct Posted {
    code: u8,
    findings: Vec<String>,
    last: String,
}

pub fn command(request: &Path) -> ExitCode {
    let dir = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("foundryd review-round: the working directory cannot be read: {error}");
            return ExitCode::from(BAD_REQUEST);
        }
    };
    let tools = Tools::system();
    ExitCode::from(run(request, &dir, &tools, &mut std::io::stdout().lock()))
}

fn run(request: &Path, dir: &Path, tools: &Tools, out: &mut dyn Write) -> u8 {
    let request = match read_request(&dir.join(request)) {
        Ok(request) => request,
        Err(why) => {
            eprintln!("foundryd review-round: {why}");
            return BAD_REQUEST;
        }
    };
    let result = dir.join(RESULT);
    if let Err(error) = fs::remove_file(&result)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("foundryd review-round: an earlier result cannot be removed: {error}");
        return WRITE_FAILED;
    }
    let round = Round {
        request: &request,
        dir,
        tools,
        started: tools.clock.now(),
    };
    let ended = round.steps();
    let text = ended.render(&request.head);
    if let Err(error) = write_result(&result, &text) {
        eprintln!("foundryd review-round: the result cannot be written: {error}");
        return WRITE_FAILED;
    }
    if let Err(error) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        eprintln!("foundryd review-round: the result cannot be printed: {error}");
        return WRITE_FAILED;
    }
    ended.code
}

fn read_request(path: &Path) -> Result<Request, String> {
    let bytes = fs::read(path).map_err(|error| format!("the request cannot be read: {error}"))?;
    let request: Request = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the request does not parse: {error}"))?;
    let commit = request.head.len() == 40
        && request
            .head
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !commit {
        return Err("the request's head is not a commit id".to_string());
    }
    for (name, value) in [
        ("repo", &request.repo),
        ("base", &request.base),
        ("login", &request.login),
    ] {
        if value.is_empty() || value.starts_with('-') || value.contains(char::is_whitespace) {
            return Err(format!("the request's {name} is not a name"));
        }
    }
    Ok(request)
}

fn write_result(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let partial = path.with_extension("txt.partial");
    fs::write(&partial, text)?;
    fs::rename(&partial, path)
}

struct Round<'a> {
    request: &'a Request,
    dir: &'a Path,
    tools: &'a Tools,
    started: Duration,
}

impl Round<'_> {
    fn steps(&self) -> Ended {
        match self.review_file_changed() {
            Ok(false) => {}
            Ok(true) => return Ended::before_state(FILE_CHANGED),
            Err(code) => return Ended::before_state(code),
        }
        let state = match self.pr_state() {
            Ok(state) => state,
            Err(code) => return Ended::before_state(code),
        };
        let line = match &state {
            Some(state) => format!("round {} head {}", state.round, one_line(&state.head)),
            None => "none".to_string(),
        };
        let (code, findings, last) = match self.after_state(state.as_ref()) {
            Ok(posted) => (posted.code, posted.findings, Some(posted.last)),
            Err(code) => (code, Vec::new(), None),
        };
        Ended {
            code,
            state: Some(line),
            findings,
            last,
        }
    }

    fn after_state(&self, state: Option<&State>) -> Result<Posted, u8> {
        if let Some(state) = state
            && state.head.eq_ignore_ascii_case(&self.request.head)
            && state
                .findings
                .iter()
                .any(|f| open_blocker_or_action(&f.severity, &f.status))
        {
            return Err(NO_CHANGE);
        }
        let branch = format!(
            "review/{}-{}-{}",
            self.request.issue, self.request.attempt, self.request.k
        );
        self.make_branch(&branch)?;
        let verdict = self.review(&branch)?;
        let code = match verdict.status.as_str() {
            "done" => DONE,
            "open" => OPEN,
            "incomplete" => return Err(INCOMPLETE),
            _ => {
                eprintln!("foundryd review-round: review wrote an unknown status");
                return Err(REVIEW_FAILED);
            }
        };
        let url = self.post()?;
        Ok(summary(&verdict, code, &url))
    }

    fn review_file_changed(&self) -> Result<bool, u8> {
        let range = format!("origin/{}...{}", self.request.base, self.request.head);
        let mut git = Command::new(&self.tools.git);
        git.args(["diff", "--name-only", "--no-renames", &range, "--"]);
        let Exited { code, stdout, .. } = self.execute(git, "git diff", DIFF_FAILED)?;
        if code != Some(0) {
            eprintln!("foundryd review-round: git diff exited {code:?}");
            return Err(DIFF_FAILED);
        }
        Ok(String::from_utf8_lossy(&stdout)
            .lines()
            .any(|path| path == REVIEW_FILE))
    }

    fn pr_state(&self) -> Result<Option<State>, u8> {
        let pr = self.request.pr.to_string();
        let command = self.python([
            "pr-state",
            "--repo",
            &self.request.repo,
            "--pr",
            &pr,
            "--poster",
            &self.request.login,
        ]);
        let Exited { code, stdout, .. } = self.execute(command, "pr-state", STATE_FAILED)?;
        match code {
            Some(0) => {}
            Some(3) => return Err(HANDED_OFF),
            _ => {
                eprintln!("foundryd review-round: pr-state exited {code:?}");
                return Err(STATE_FAILED);
            }
        }
        let path = self.dir.join(STATE);
        let written = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&path, &stdout));
        if let Err(error) = written {
            eprintln!("foundryd review-round: the state file cannot be written: {error}");
            return Err(STATE_FAILED);
        }
        if stdout.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        serde_json::from_slice::<Option<State>>(&stdout).map_err(|error| {
            eprintln!("foundryd review-round: pr-state printed no state: {error}");
            STATE_FAILED
        })
    }

    fn make_branch(&self, branch: &str) -> Result<(), u8> {
        let mut git = Command::new(&self.tools.git);
        git.args(["branch", "--force", branch, &self.request.head]);
        let Exited { code, .. } = self.execute(git, "git branch", BRANCH_FAILED)?;
        if code != Some(0) {
            eprintln!("foundryd review-round: git branch exited {code:?}");
            return Err(BRANCH_FAILED);
        }
        Ok(())
    }

    fn review(&self, branch: &str) -> Result<Verdict, u8> {
        let out = self.dir.join(&self.request.out);
        let verdict = out.join("verdict.json");
        let cleared = fs::create_dir_all(&out).and_then(|()| match fs::remove_file(&verdict) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        });
        if let Err(error) = cleared {
            eprintln!("foundryd review-round: the output folder cannot be made ready: {error}");
            return Err(REVIEW_FAILED);
        }
        let pr = self.request.pr.to_string();
        let base = format!("origin/{}", self.request.base);
        let title = format!("--title={}", self.request.title);
        let body = format!("--body={}", self.request.body);
        let command = self.python([
            OsStr::new("review"),
            OsStr::new("--format"),
            OsStr::new("plain"),
            OsStr::new("--base"),
            OsStr::new(&base),
            OsStr::new("--head"),
            OsStr::new(branch),
            OsStr::new("--pr"),
            OsStr::new(&pr),
            OsStr::new("--state-file"),
            self.dir.join(STATE).as_os_str(),
            OsStr::new("--out"),
            self.request.out.as_os_str(),
            OsStr::new(&title),
            OsStr::new(&body),
        ]);
        let Exited { code, .. } = self.execute(command, "review", REVIEW_FAILED)?;
        if !matches!(code, Some(0 | 1)) {
            eprintln!("foundryd review-round: review exited {code:?}");
            return Err(REVIEW_FAILED);
        }
        let bytes = fs::read(&verdict).map_err(|error| {
            eprintln!("foundryd review-round: review wrote no verdict: {error}");
            REVIEW_FAILED
        })?;
        serde_json::from_slice(&bytes).map_err(|error| {
            eprintln!("foundryd review-round: the verdict does not parse: {error}");
            REVIEW_FAILED
        })
    }

    fn post(&self) -> Result<String, u8> {
        let pr = self.request.pr.to_string();
        let command = self.python([
            OsStr::new("post"),
            OsStr::new("--repo"),
            OsStr::new(&self.request.repo),
            OsStr::new("--pr"),
            OsStr::new(&pr),
            OsStr::new("--poster"),
            OsStr::new(&self.request.login),
            OsStr::new("--out"),
            self.request.out.as_os_str(),
        ]);
        let Exited {
            code,
            stdout,
            stderr,
        } = self.execute(command, "post", POST_FAILED)?;
        let stdout = String::from_utf8_lossy(&stdout);
        let stderr = String::from_utf8_lossy(&stderr);
        if says_moved(&stdout) || says_moved(&stderr) {
            return Err(STALE);
        }
        if code != Some(0) {
            eprintln!("foundryd review-round: post exited {code:?}");
            return Err(POST_FAILED);
        }
        match stdout.split_whitespace().next() {
            Some(url) => Ok(url.to_string()),
            None => {
                eprintln!("foundryd review-round: post printed no comment URL");
                Err(POST_FAILED)
            }
        }
    }

    fn python<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = Command::new(&self.tools.python);
        command
            .args(["-P", "-m", "review_gate"])
            .args(args)
            .env("PYTHONPATH", &self.request.checkout);
        command
    }

    fn execute(&self, mut command: Command, name: &str, failed: u8) -> Result<Exited, u8> {
        let spent = self.tools.clock.now().saturating_sub(self.started);
        let left = self.tools.limit.saturating_sub(spent);
        if left.is_zero() {
            eprintln!("foundryd review-round: the round ran out of time before {name}");
            return Err(TIMED_OUT);
        }
        command.current_dir(self.dir);
        match run_bounded(&mut command, left, OUTPUT_LIMIT, &*self.tools.clock, None) {
            Ran::Exit { held: true, .. } | Ran::TimedOut => {
                eprintln!("foundryd review-round: {name} ran out of time");
                Err(TIMED_OUT)
            }
            Ran::Exit {
                truncated: true, ..
            } => {
                eprintln!("foundryd review-round: {name} printed too much");
                Err(failed)
            }
            Ran::Exit {
                code,
                stdout,
                stderr,
                ..
            } => Ok(Exited {
                code,
                stdout,
                stderr,
            }),
            Ran::NotStarted(error) => {
                eprintln!("foundryd review-round: {name} did not start: {error}");
                Err(failed)
            }
        }
    }
}

fn open_blocker_or_action(severity: &str, status: &str) -> bool {
    status == "open" && matches!(severity, "blocker" | "action")
}

fn summary(verdict: &Verdict, code: u8, url: &str) -> Posted {
    let open: Vec<&Finding> = verdict
        .findings
        .iter()
        .filter(|f| open_blocker_or_action(&f.severity, &f.status))
        .collect();
    let findings = open
        .iter()
        .map(|f| {
            format!(
                "{} | {} | {} | {} | fix: {}",
                scalar(&f.id),
                one_line(&f.severity),
                site(f.sites.first()),
                one_line(f.title.as_deref().unwrap_or("")),
                one_line(f.fix.as_deref().unwrap_or(""))
            )
        })
        .collect();
    let (blockers, actions) = match &verdict.counts {
        Some(counts) => (counts.blocker, counts.action),
        None => (
            open.iter().filter(|f| f.severity == "blocker").count() as u64,
            open.iter().filter(|f| f.severity == "action").count() as u64,
        ),
    };
    let last = format!(
        "review-gate: {} round {} score {}/5 head {} open {blockers}/{actions} comment {}",
        one_line(&verdict.status),
        verdict.round,
        scalar(&verdict.score),
        one_line(&verdict.head),
        one_line(url)
    );
    Posted {
        code,
        findings,
        last,
    }
}

fn site(site: Option<&Value>) -> String {
    let Some(site) = site else {
        return "-".to_string();
    };
    if let Value::Object(fields) = site {
        let file = fields.get("file").or_else(|| fields.get("path"));
        return match (file, fields.get("line")) {
            (Some(file), Some(line)) if !line.is_null() => {
                format!("{}:{}", scalar(file), scalar(line))
            }
            (Some(file), _) => scalar(file),
            (None, _) => "-".to_string(),
        };
    }
    scalar(site)
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => one_line(text),
        other => one_line(&other.to_string()),
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn says_moved(output: &str) -> bool {
    output
        .split_whitespace()
        .filter(|word| !word.starts_with("http://") && !word.starts_with("https://"))
        .map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .any(|word| word.eq_ignore_ascii_case("stale") || word.eq_ignore_ascii_case("superseded"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;

    use clap::{CommandFactory as _, Parser as _};
    use serde_json::json;

    use super::*;

    const STUB: &str = r#"#!/bin/sh
d='@STUB@'
n=$(ls "$d/calls" | grep -c argv)
printf '%s\0' "$@" > "$d/calls/$n.argv"
printf '%s' "$PYTHONPATH" > "$d/calls/$n.pythonpath"
[ -e .factory/review-result.txt ] && touch "$d/calls/$n.result-present"
prev=
out=
state=
for a in "$@"; do
  [ "$prev" = --out ] && out=$a
  [ "$prev" = --state-file ] && state=$a
  prev=$a
done
[ -n "$state" ] && cat "$state" > "$d/calls/$n.state"
[ -f "$d/$4.sleep" ] && sleep "$(cat "$d/$4.sleep")"
[ -f "$d/$4.out" ] && cat "$d/$4.out"
[ -f "$d/$4.err" ] && cat "$d/$4.err" >&2
[ "$4" = review ] && [ -f "$d/verdict.json" ] && cp "$d/verdict.json" "$out/verdict.json"
[ -f "$d/$4.touch" ] && touch "$(cat "$d/$4.touch")"
if [ -f "$d/$4.code" ]; then exit "$(cat "$d/$4.code")"; fi
[ "$4" = review ] && exit 1
exit 0
"#;

    const URL: &str = "https://github.com/o/r/pull/7#issuecomment-1";

    struct Fixture {
        _root: tempfile::TempDir,
        ws: PathBuf,
        stub: PathBuf,
        python: PathBuf,
        checkout: PathBuf,
        head: String,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn fixture_with(base: &[(&str, &str)], change: impl FnOnce(&Path)) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        git(&ws, &["init", "-q"]);
        fs::write(ws.join("a.txt"), "a\n").unwrap();
        for (path, text) in base {
            fs::write(ws.join(path), text).unwrap();
        }
        git(&ws, &["add", "-A"]);
        git(&ws, &["commit", "-q", "-m", "base"]);
        git(&ws, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        change(&ws);
        git(&ws, &["add", "-A"]);
        git(&ws, &["commit", "-q", "-m", "head"]);
        let head = git(&ws, &["rev-parse", "HEAD"]);
        git(&ws, &["checkout", "-q", "--detach"]);
        let stub = root.path().join("stub");
        fs::create_dir_all(stub.join("calls")).unwrap();
        fs::create_dir_all(stub.join("bin")).unwrap();
        let python = stub.join("bin").join("python3");
        fs::write(&python, STUB.replace("@STUB@", stub.to_str().unwrap())).unwrap();
        fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
        let checkout = root.path().join("checkout");
        fs::create_dir_all(&checkout).unwrap();
        Fixture {
            _root: root,
            ws,
            stub,
            python,
            checkout,
            head,
        }
    }

    fn fixture() -> Fixture {
        fixture_with(&[], |ws| fs::write(ws.join("b.txt"), "b\n").unwrap())
    }

    impl Fixture {
        fn request(&self) -> serde_json::Value {
            json!({
                "repo": "o/r",
                "pr": 7,
                "issue": 954,
                "attempt": 1,
                "k": 2,
                "base": "main",
                "head": self.head,
                "title": "feat: a change",
                "body": "the body",
                "login": "factory-bot",
                "checkout": self.checkout,
                "out": ".factory/review-out",
            })
        }

        fn canned(&self, name: &str, text: &str) {
            fs::write(self.stub.join(name), text).unwrap();
        }

        fn verdict(&self, verdict: serde_json::Value) {
            self.canned("verdict.json", &verdict.to_string());
        }

        fn tools(&self) -> Tools {
            Tools {
                python: self.python.clone(),
                git: PathBuf::from(GIT),
                limit: LIMIT,
                clock: clock::system(),
            }
        }

        fn run_with(&self, request: serde_json::Value, tools: &Tools) -> (u8, String) {
            let path = self.ws.join(".factory").join("review-request.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, request.to_string()).unwrap();
            let mut out = Vec::new();
            let code = run(
                Path::new(".factory/review-request.json"),
                &self.ws,
                tools,
                &mut out,
            );
            (code, String::from_utf8(out).unwrap())
        }

        fn run(&self) -> (u8, String) {
            self.run_with(self.request(), &self.tools())
        }

        fn result_file(&self) -> String {
            fs::read_to_string(self.ws.join(".factory/review-result.txt")).unwrap()
        }

        fn calls(&self) -> Vec<Vec<String>> {
            let mut calls = Vec::new();
            for n in 0.. {
                let Ok(bytes) = fs::read(self.stub.join("calls").join(format!("{n}.argv"))) else {
                    break;
                };
                let text = String::from_utf8(bytes).unwrap();
                let mut args: Vec<String> = text.split('\0').map(str::to_string).collect();
                args.pop();
                calls.push(args);
            }
            calls
        }

        fn call_file(&self, n: usize, ext: &str) -> Option<String> {
            fs::read_to_string(self.stub.join("calls").join(format!("{n}.{ext}"))).ok()
        }

        fn state_file(&self) -> String {
            self.ws
                .join(".factory/review-state.json")
                .to_str()
                .unwrap()
                .to_string()
        }

        fn done(&self) {
            self.verdict(json!({
                "status": "done",
                "round": 1,
                "score": 5,
                "head": self.head,
                "counts": {"blocker": 0, "action": 0, "nit": 0},
                "findings": [],
            }));
            self.canned("post.out", &format!("{URL}\nposted\n"));
        }
    }

    fn sub(call: &[String]) -> &str {
        call.get(3).map(String::as_str).unwrap_or("")
    }

    mod review_round {
        use super::*;

        #[test]
        fn a_done_round_runs_each_program_once_and_writes_what_it_prints() {
            let f = fixture();
            f.done();
            let (code, printed) = f.run();
            assert_eq!(code, 0);
            let expected = format!(
                "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 comment {URL}\n",
                head = f.head
            );
            assert_eq!(printed, expected);
            assert_eq!(f.result_file(), expected);
            let state = f.state_file();
            let out = ".factory/review-out".to_string();
            let calls = f.calls();
            let expected_calls: Vec<Vec<String>> = vec![
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "pr-state",
                    "--repo",
                    "o/r",
                    "--pr",
                    "7",
                    "--poster",
                    "factory-bot",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "review",
                    "--format",
                    "plain",
                    "--base",
                    "origin/main",
                    "--head",
                    "review/954-1-2",
                    "--pr",
                    "7",
                    "--state-file",
                    &state,
                    "--out",
                    &out,
                    "--title=feat: a change",
                    "--body=the body",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "post",
                    "--repo",
                    "o/r",
                    "--pr",
                    "7",
                    "--poster",
                    "factory-bot",
                    "--out",
                    &out,
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            ];
            assert_eq!(calls, expected_calls);
            for n in 0..calls.len() {
                assert_eq!(
                    f.call_file(n, "pythonpath").as_deref(),
                    f.checkout.to_str(),
                    "call {n}"
                );
            }
            assert_eq!(
                git(&f.ws, &["rev-parse", "refs/heads/review/954-1-2"]),
                f.head
            );
        }

        #[test]
        fn the_real_programs_are_python3_and_git_and_a_round_stops_after_fifty_minutes() {
            let tools = Tools::system();
            assert_eq!(tools.python, PathBuf::from("python3"));
            assert_eq!(tools.git, PathBuf::from("git"));
            assert_eq!(tools.limit, Duration::from_secs(50 * 60));
        }

        #[test]
        fn a_round_past_its_limit_is_stopped_and_says_so() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "30");
            let mut tools = f.tools();
            tools.limit = Duration::from_secs(2);
            let started = std::time::Instant::now();
            let (code, printed) = f.run_with(f.request(), &tools);
            assert!(started.elapsed() < Duration::from_secs(20));
            assert_eq!(code, TIMED_OUT);
            assert_eq!(
                printed,
                format!(
                    "commit: {}\nexit: {TIMED_OUT}\nreview-gate-state: none\n",
                    f.head
                )
            );
            assert_eq!(f.result_file(), printed);
            assert!(!f.calls().iter().any(|call| sub(call) == "post"));
        }

        #[test]
        fn open_findings_exit_ten_with_one_line_each_for_blockers_and_actions_only() {
            let f = fixture();
            f.verdict(json!({
                "status": "open",
                "round": 3,
                "score": 3,
                "head": f.head,
                "counts": {"blocker": 1, "action": 1, "nit": 1},
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": "two\nlines", "fix": "do\nthis", "sites": [{"file": "src/a.rs", "line": 12}, {"file": "src/b.rs", "line": 1}]},
                    {"id": "F2", "severity": "action", "status": "open", "title": "no site", "fix": "add one", "sites": []},
                    {"id": "F3", "severity": "nit", "status": "open", "title": "a nit", "fix": "x", "sites": ["src/c.rs:3"]},
                    {"id": "F4", "severity": "blocker", "status": "fixed", "title": "fixed", "fix": "x", "sites": ["src/d.rs:4"]},
                    {"id": "F5", "severity": "action", "status": "open", "title": "string site", "fix": "y", "sites": ["src/e.rs:5"]},
                ],
            }));
            f.canned("post.out", &format!("{URL}\n"));
            let (code, printed) = f.run();
            assert_eq!(code, 10);
            assert_eq!(
                printed,
                format!(
                    concat!(
                        "commit: {head}\n",
                        "exit: 10\n",
                        "review-gate-state: none\n",
                        "finding: F1 | blocker | src/a.rs:12 | two lines | fix: do this\n",
                        "finding: F2 | action | - | no site | fix: add one\n",
                        "finding: F5 | action | src/e.rs:5 | string site | fix: y\n",
                        "last: review-gate: open round 3 score 3/5 head {head} open 1/1 comment {url}\n",
                    ),
                    head = f.head,
                    url = URL
                )
            );
            assert_eq!(f.result_file(), printed);
        }

        #[test]
        fn a_title_and_a_body_reach_review_as_text_and_nothing_runs_them() {
            let f = fixture();
            f.done();
            let mut request = f.request();
            request["title"] = json!("$(touch x)");
            request["body"] = json!("-rf `touch y`; touch z\n\n## Issue #954\n\n- [ ] item");
            let (code, _) = f.run_with(request, &f.tools());
            assert_eq!(code, 0);
            let review = f
                .calls()
                .into_iter()
                .find(|call| sub(call) == "review")
                .unwrap();
            assert!(review.contains(&"--title=$(touch x)".to_string()));
            assert!(review.contains(
                &"--body=-rf `touch y`; touch z\n\n## Issue #954\n\n- [ ] item".to_string()
            ));
            for name in ["x", "y", "z"] {
                assert!(!f.ws.join(name).exists(), "{name}");
                assert!(!f.stub.join(name).exists(), "{name}");
            }
        }

        #[test]
        fn the_state_file_is_passed_every_round_and_is_empty_on_the_first() {
            let f = fixture();
            f.done();
            let (code, _) = f.run();
            assert_eq!(code, 0);
            let review = f
                .calls()
                .iter()
                .position(|call| sub(call) == "review")
                .unwrap();
            assert_eq!(f.call_file(review, "state").as_deref(), Some(""));

            let g = fixture();
            g.done();
            let state = json!({"round": 1, "head": "0".repeat(40), "findings": []}).to_string();
            g.canned("pr-state.out", &state);
            let (code, printed) = g.run();
            assert_eq!(code, 0);
            let calls = g.calls();
            let review = calls.iter().position(|call| sub(call) == "review").unwrap();
            assert!(calls[review].contains(&g.state_file()));
            assert_eq!(g.call_file(review, "state"), Some(state));
            assert!(printed.contains(&format!(
                "\nreview-gate-state: round 1 head {}\n",
                "0".repeat(40)
            )));
        }

        #[test]
        fn a_changed_review_file_exits_thirteen_before_pr_state() {
            let added = fixture_with(&[], |ws| fs::write(ws.join(".review.md"), "x\n").unwrap());
            let renamed = fixture_with(&[(".review.md", "rules\n")], |ws| {
                git(ws, &["mv", ".review.md", "docs.md"]);
            });
            let renamed_in = fixture_with(&[("rules.md", "rules\n")], |ws| {
                git(ws, &["mv", "rules.md", ".review.md"]);
            });
            for f in [added, renamed, renamed_in] {
                f.done();
                let (code, printed) = f.run();
                assert_eq!(code, 13);
                assert_eq!(printed, format!("commit: {}\nexit: 13\n", f.head));
                assert_eq!(f.result_file(), printed);
                assert!(f.calls().is_empty());
            }
        }

        #[test]
        fn pr_state_exit_three_exits_twelve_with_no_state_line() {
            let f = fixture();
            f.done();
            f.canned("pr-state.code", "3");
            let (code, printed) = f.run();
            assert_eq!(code, 12);
            assert_eq!(printed, format!("commit: {}\nexit: 12\n", f.head));
            assert_eq!(f.calls().len(), 1);
        }

        #[test]
        fn an_open_finding_on_the_gated_head_exits_fourteen_read_from_findings_not_counts() {
            for severity in ["blocker", "action"] {
                let f = fixture();
                f.done();
                f.canned(
                    "pr-state.out",
                    &json!({
                        "round": 2,
                        "head": f.head,
                        "counts": {"blocker": 0, "action": 0},
                        "findings": [
                            {"id": "F1", "severity": "nit", "status": "open"},
                            {"id": "F2", "severity": severity, "status": "open"},
                        ],
                    })
                    .to_string(),
                );
                let (code, printed) = f.run();
                assert_eq!(code, 14);
                assert_eq!(
                    printed,
                    format!(
                        "commit: {head}\nexit: 14\nreview-gate-state: round 2 head {head}\n",
                        head = f.head
                    )
                );
                assert_eq!(f.calls().len(), 1);
            }
        }

        #[test]
        fn every_open_finding_settled_on_the_gated_head_runs_review() {
            let f = fixture();
            f.done();
            f.canned(
                "pr-state.out",
                &json!({
                    "round": 2,
                    "head": f.head,
                    "counts": {"blocker": 1, "action": 1},
                    "findings": [
                        {"id": "F1", "severity": "blocker", "status": "settled"},
                        {"id": "F2", "severity": "action", "status": "settled"},
                        {"id": "F3", "severity": "nit", "status": "open"},
                        {"id": "F4", "severity": "blocker", "status": "fixed"},
                    ],
                })
                .to_string(),
            );
            let (code, _) = f.run();
            assert_eq!(code, 0);
            let subs: Vec<String> = f.calls().iter().map(|c| sub(c).to_string()).collect();
            assert_eq!(subs, ["pr-state", "review", "post"]);
        }

        #[test]
        fn an_incomplete_review_exits_eleven_and_posts_nothing() {
            let f = fixture();
            f.done();
            f.verdict(json!({
                "status": "incomplete",
                "round": 1,
                "score": 0,
                "head": f.head,
                "counts": {"blocker": 0, "action": 0},
                "findings": [],
            }));
            let (code, printed) = f.run();
            assert_eq!(code, 11);
            assert_eq!(
                printed,
                format!("commit: {}\nexit: 11\nreview-gate-state: none\n", f.head)
            );
            let subs: Vec<String> = f.calls().iter().map(|c| sub(c).to_string()).collect();
            assert_eq!(subs, ["pr-state", "review"]);
        }

        #[test]
        fn post_saying_stale_or_superseded_exits_fifteen() {
            for (said, code) in [("stale", "1"), ("superseded", "0")] {
                let f = fixture();
                f.done();
                f.canned("post.out", "");
                f.canned(
                    "post.err",
                    &format!("the round is {said}: the head moved\n"),
                );
                f.canned("post.code", code);
                let (exit, printed) = f.run();
                assert_eq!(exit, 15, "{said}");
                assert_eq!(
                    printed,
                    format!("commit: {}\nexit: 15\nreview-gate-state: none\n", f.head)
                );
            }
        }

        #[test]
        fn a_comment_url_that_holds_the_word_stale_is_not_stale() {
            let f = fixture();
            f.done();
            let url = "https://github.com/o/stale/pull/7#issuecomment-1";
            f.canned("post.out", &format!("{url}\n"));
            let (code, printed) = f.run();
            assert_eq!(code, 0);
            assert!(printed.ends_with(&format!(" comment {url}\n")));
        }

        #[test]
        fn the_result_is_written_after_every_program_has_exited() {
            struct AfterPost(PathBuf, Vec<u8>);
            impl Write for AfterPost {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    assert!(self.0.exists(), "printed before post exited");
                    self.1.extend_from_slice(buf);
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let f = fixture();
            f.done();
            let marker = f.stub.join("post-exited");
            f.canned("post.sleep", "1");
            f.canned("post.touch", marker.to_str().unwrap());
            let path = f.ws.join("request.json");
            fs::write(&path, f.request().to_string()).unwrap();
            let mut out = AfterPost(marker, Vec::new());
            assert_eq!(run(&path, &f.ws, &f.tools(), &mut out), 0);
            assert_eq!(String::from_utf8(out.1).unwrap(), f.result_file());
        }

        #[test]
        fn a_result_left_by_an_earlier_round_is_gone_before_the_first_program_runs() {
            let f = fixture();
            f.done();
            fs::create_dir_all(f.ws.join(".factory")).unwrap();
            fs::write(f.ws.join(".factory/review-result.txt"), "commit: old\n").unwrap();
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert!(f.call_file(0, "result-present").is_none());
        }

        #[test]
        fn a_request_that_does_not_parse_exits_two_and_writes_no_result() {
            let f = fixture();
            for request in [
                json!({"repo": "o/r"}),
                {
                    let mut r = f.request();
                    r["head"] = json!("HEAD");
                    r
                },
                {
                    let mut r = f.request();
                    r["repo"] = json!("--help");
                    r
                },
            ] {
                let (code, printed) = f.run_with(request, &f.tools());
                assert_eq!(code, BAD_REQUEST);
                assert_eq!(printed, "");
                assert!(!f.ws.join(".factory/review-result.txt").exists());
                assert!(f.calls().is_empty());
            }
        }

        #[test]
        fn review_round_is_a_hidden_subcommand_that_takes_the_request_file() {
            let parsed =
                crate::Cli::try_parse_from(["foundryd", "review-round", "req.json"]).unwrap();
            assert!(matches!(
                parsed.command,
                crate::Command::ReviewRound { request } if request == Path::new("req.json")
            ));
            let cli = crate::Cli::command();
            let sub = cli
                .get_subcommands()
                .find(|c| c.get_name() == "review-round")
                .unwrap();
            assert!(sub.is_hide_set());
        }
    }
}
