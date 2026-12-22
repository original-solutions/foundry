//! A daemon whose update trial has used up its starts rolls back: it exits 0, `current` goes
//! back to the previous version and the tag is refused. A daemon asked to install its ready
//! release answers `202`, points `current` at it with a trial and exits; asked from another site,
//! it answers `403` and changes nothing. The binary runs from `<home>/current`, as the service
//! runs it, with the file secret store and a data directory of its own.

// A release build ignores `FOUNDRY_SECRETS`, so on macOS this run would copy secrets out of the
// login keychain.
#[cfg(all(target_os = "macos", not(debug_assertions)))]
compile_error!(
    "run these tests in a debug build: a release build on macOS copies secrets out of the login keychain"
);

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

const PROJECT: &str = "0b0e7a52-6d0f-4c58-9a51-0c1f6a3f2b11";
const BUILD: &str = "7c1b0f4e-52a1-4a57-8a0e-6f6f0f3f7a01";
const CONVERSATION: &str = "7c1b0f4e-52a1-4a57-8a0e-6f6f0f3f7a02";
const EARLIER: &str = "7c1b0f4e-52a1-4a57-8a0e-6f6f0f3f7a03";

fn plant_marks(home: &Path) {
    for (session, mark) in [
        (BUILD, format!("{PROJECT}\nbuild\n")),
        (CONVERSATION, "director\nconversation\n".to_owned()),
        (EARLIER, PROJECT.to_owned()),
    ] {
        let folder = home.join("sessions").join(session);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("factory"), mark).unwrap();
        fs::set_permissions(folder.join("factory"), fs::Permissions::from_mode(0o600)).unwrap();
    }
}

fn whole_marks() -> [String; 3] {
    [
        format!("{PROJECT}\nbuild\n"),
        "director\nconversation\n".to_owned(),
        PROJECT.to_owned(),
    ]
}

fn marks(home: &Path) -> [String; 3] {
    [BUILD, CONVERSATION, EARLIER].map(|session| {
        let mark = home.join("sessions").join(session).join("factory");
        assert_eq!(
            fs::metadata(&mark).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::read_to_string(mark).unwrap()
    })
}

fn stopped_with_current_at(version: &str) -> [String; 3] {
    stopped(Ready::start(), version)
}

fn stopped(mut ready: Ready, version: &str) -> [String; 3] {
    plant_marks(ready.home.path());
    let link = ready.home.path().join("current");
    fs::remove_file(&link).unwrap();
    symlink(Path::new("versions").join(version), &link).unwrap();
    let pid = nix::unistd::Pid::from_raw(ready.child.id().try_into().unwrap());
    nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGTERM).unwrap();
    let status = exited(&mut ready.child, Duration::from_secs(10), &ready.log);
    assert_eq!(status.code(), Some(0), "{status:?}; {}", ready.log());
    marks(ready.home.path())
}

#[test]
fn a_daemon_stopped_for_an_earlier_version_leaves_marks_that_version_reads() {
    assert_eq!(
        stopped_with_current_at("0.0.1"),
        [PROJECT, "director\nconversation\n", PROJECT]
    );
}

#[test]
fn a_daemon_stopped_for_its_own_or_a_later_version_leaves_its_marks_alone() {
    for version in [VERSION, "999.0.0"] {
        assert_eq!(stopped_with_current_at(version), whole_marks(), "{version}");
    }
}

#[test]
fn a_daemon_stopped_for_an_earlier_version_that_reads_the_kind_leaves_its_marks_alone() {
    let ready = Ready::start();
    let versions = ready.home.path().join("versions");
    let earlier = versions.join("0.0.1");
    fs::create_dir(&earlier).unwrap();
    for file in fs::read_dir(versions.join(VERSION)).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), earlier.join(file.file_name())).unwrap();
    }
    assert_eq!(stopped(ready, "0.0.1"), whole_marks());
}

#[test]
fn a_daemon_that_does_not_run_from_current_leaves_the_marks_alone() {
    for exe in ["elsewhere/foundryd", "versions/0.0.2/foundryd"] {
        let ready = Ready::start_at(exe, "0.0.1");
        assert_eq!(stopped(ready, "0.0.1"), whole_marks(), "{exe}");
    }
}

#[test]
fn a_trial_that_used_its_starts_rolls_back_and_exits_cleanly() {
    let home = tempfile::tempdir().unwrap();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let user = tempfile::tempdir().unwrap();
    let running = home.path().join("versions").join(VERSION);
    fs::create_dir_all(&running).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_foundryd"), running.join("foundryd")).unwrap();
    fs::write(running.join("foundry-holder"), "holder").unwrap();
    let previous = home.path().join("versions/0.0.1");
    fs::create_dir_all(&previous).unwrap();
    fs::write(previous.join("foundryd"), "old").unwrap();
    fs::write(previous.join("foundry-holder"), "old").unwrap();
    symlink(
        Path::new("versions").join(VERSION),
        home.path().join("current"),
    )
    .unwrap();
    fs::write(
        home.path().join("update.json"),
        format!(
            r#"{{"trial":{{"version":"{VERSION}","previous":"0.0.1","starts":3}},"refused":null}}"#
        ),
    )
    .unwrap();
    plant_marks(home.path());

    let mut child = Command::new(home.path().join("current/foundryd"))
        .arg("run")
        .env("FOUNDRY_HOME", home.path())
        .env("FOUNDRY_SECRETS", "file")
        .env("HOME", user.path())
        .spawn()
        .expect("foundryd runs");
    let end = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the daemon did not exit within 10 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    };

    assert_eq!(status.code(), Some(0), "{status:?}");
    assert_eq!(
        fs::read_link(home.path().join("current")).unwrap(),
        Path::new("versions/0.0.1")
    );
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(home.path().join("update.json")).unwrap()).unwrap();
    assert_eq!(state["refused"], format!("v{VERSION}"));
    assert!(state["trial"].is_null(), "{state}");
    assert_eq!(
        marks(home.path()),
        [PROJECT, "director\nconversation\n", PROJECT]
    );
}

/// Waits up to `limit` for `child` to exit, and kills it if it has not.
fn exited(child: &mut Child, limit: Duration, log: &Path) -> std::process::ExitStatus {
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the daemon did not exit within {limit:?}; {}",
                fs::read_to_string(log).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A daemon run from `<home>/current` on this build's version, with `v999.0.0` ready in
/// `update.json` and its binaries on disk, answering on a loopback port.
struct Ready {
    home: tempfile::TempDir,
    _user: tempfile::TempDir,
    child: Child,
    port: u16,
    /// The daemon's machine id.
    me: String,
    log: std::path::PathBuf,
}

impl Drop for Ready {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Ready {
    fn start() -> Self {
        Self::start_at("current/foundryd", VERSION)
    }

    fn start_at(exe: &str, current: &str) -> Self {
        // A terminal's socket path is at most about 100 bytes, which the system's own
        // temporary folder on macOS would take most of.
        let home = tempfile::Builder::new()
            .prefix("fu")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let user = tempfile::tempdir().unwrap();
        let running = home.path().join("versions").join(VERSION);
        fs::create_dir_all(&running).unwrap();
        fs::copy(env!("CARGO_BIN_EXE_foundryd"), running.join("foundryd")).unwrap();
        fs::write(running.join("foundry-holder"), "holder").unwrap();
        let next = home.path().join("versions/999.0.0");
        fs::create_dir_all(&next).unwrap();
        fs::write(next.join("foundryd"), "new").unwrap();
        fs::write(next.join("foundry-holder"), "new").unwrap();
        symlink(
            Path::new("versions").join(current),
            home.path().join("current"),
        )
        .unwrap();
        let exe = home.path().join(exe);
        if !exe.exists() {
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::copy(env!("CARGO_BIN_EXE_foundryd"), &exe).unwrap();
        }
        fs::write(home.path().join("update.json"), r#"{"ready":"v999.0.0"}"#).unwrap();
        // A stand-in for the Tailscale CLI that answers as a stopped Tailscale does.
        let tailscale = user.path().join("tailscale");
        fs::write(
            &tailscale,
            "#!/bin/sh\necho 'Tailscale is stopped (fake).' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&tailscale, fs::Permissions::from_mode(0o755)).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let log = user.path().join("daemon.log");

        let child = Command::new(&exe)
            .arg("run")
            .env("FOUNDRY_HOME", home.path())
            .env("FOUNDRY_PORT", port.to_string())
            .env("FOUNDRY_SECRETS", "file")
            .env("FOUNDRY_TAILSCALE", &tailscale)
            .env("FOUNDRY_CLOCK_AHEAD", user.path().join("clock-ahead"))
            .env("HOME", user.path())
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("FOUNDRY_GATEWAY_URL")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .expect("foundryd runs");
        let mut ready = Self {
            home,
            _user: user,
            child,
            port,
            me: String::new(),
            log,
        };
        let end = Instant::now() + Duration::from_secs(30);
        ready.me = loop {
            if let Some(status) = ready.child.try_wait().unwrap() {
                panic!("the daemon exited at start: {status}; {}", ready.log());
            }
            if let Ok(mut answer) = agent().get(format!("{}/api/machine", ready.base())).call()
                && answer.status() == 200
            {
                let machine: serde_json::Value = answer.body_mut().read_json().unwrap();
                break machine["id"].as_str().unwrap().to_owned();
            }
            assert!(
                Instant::now() < end,
                "the daemon did not answer; {}",
                ready.log()
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        ready
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Where `current` points and what `update.json` holds.
    fn snapshot(&self) -> (std::path::PathBuf, String) {
        (
            fs::read_link(self.home.path().join("current")).unwrap(),
            fs::read_to_string(self.home.path().join("update.json")).unwrap(),
        )
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}

#[test]
fn a_daemon_asked_to_install_its_ready_release_answers_202_and_exits_onto_it_on_trial() {
    let mut ready = Ready::start();

    let answer = agent()
        .post(format!("{}/api/machines/{}/update", ready.base(), ready.me))
        .header("content-type", "application/json")
        .send(r#"{"tag":"v999.0.0"}"#);
    let status = match answer {
        Ok(mut answer) => {
            // Read whole, to its last chunk: a stop before the answer was written cuts it off.
            let body = answer.body_mut().read_to_string().unwrap();
            assert_eq!(answer.status(), 202, "{body}");
            assert_eq!(body, "");
            exited(&mut ready.child, Duration::from_secs(10), &ready.log)
        }
        Err(error) => panic!("the install was not answered: {error}"),
    };

    assert_eq!(status.code(), Some(0), "{status:?}");
    let log = ready.log();
    let stopping = log
        .find("update: stopping")
        .unwrap_or_else(|| panic!("{log}"));
    let after = &log[stopping..];
    let own = format!("SIGTERM from pid {} (", ready.child.id());
    let kernel = "SIGTERM from the kernel";
    if cfg!(target_os = "linux") {
        assert!(after.contains(&own), "{log}");
    } else {
        assert!(after.contains(&own) || after.contains(kernel), "{log}");
    }
    assert_eq!(
        fs::read_link(ready.home.path().join("current")).unwrap(),
        Path::new("versions/999.0.0")
    );
    let state: serde_json::Value =
        serde_json::from_slice(&fs::read(ready.home.path().join("update.json")).unwrap()).unwrap();
    assert_eq!(state["trial"]["version"], "999.0.0", "{state}");
    assert_eq!(state["trial"]["previous"], VERSION, "{state}");
    assert!(state["ready"].is_null(), "{state}");
}

#[test]
fn a_daemon_refuses_an_install_from_another_site_and_changes_and_stops_nothing() {
    use std::io::{Read as _, Write as _};
    let mut ready = Ready::start();
    let before = ready.snapshot();
    let path = format!("/api/machines/{}/update", ready.me);
    let body = r#"{"tag":"v999.0.0"}"#;
    let here = format!("127.0.0.1:{}", ready.port);

    // An install the daemon would make, sent from a page on another site and through a host
    // name that is not this machine's. A refused request is answered before its body is read; a
    // body that arrives after the daemon closed resets the link, and macOS then drops an answer
    // not yet read. Sent in one write, the body comes with the head, so that is rare; a reset
    // asks again, and the snapshot below says whether anything changed.
    for (host, origin) in [
        (here.as_str(), Some("http://evil.example")),
        ("evil.example", None),
    ] {
        let origin = origin.map_or_else(String::new, |o| format!("Origin: {o}\r\n"));
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\n{origin}Content-Type: application/json\r\n\
             Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let response = (0..5)
            .find_map(|_| {
                let mut stream = std::net::TcpStream::connect(("127.0.0.1", ready.port)).unwrap();
                stream.write_all(request.as_bytes()).unwrap();
                let mut response = String::new();
                match stream.read_to_string(&mut response) {
                    Ok(_) => Some(response),
                    Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => None,
                    Err(e) => panic!("reading the answer: {e}"),
                }
            })
            .expect("the daemon reset the link five times in a row");
        let status = response.split(' ').nth(1).unwrap();
        assert_eq!(status, "403", "{host} {origin}: {response}");
    }

    std::thread::sleep(Duration::from_secs(1));
    assert!(
        ready.child.try_wait().unwrap().is_none(),
        "the daemon stopped; {}",
        ready.log()
    );
    assert_eq!(ready.snapshot(), before);
}
