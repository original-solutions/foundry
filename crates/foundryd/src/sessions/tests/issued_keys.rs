use std::collections::VecDeque;

use foundry_proto::factory::KeysMode;

use super::optional_gateway::{own_login, refused};
use super::*;
use crate::clock::FakeClock;
use crate::secrets::{Edit, GATEWAY_MANAGEMENT, GATEWAY_URL};
use crate::session_keys::{Answer, Refusal, SessionKeys, Transport, Unreached};

const GATEWAY_AT: &str = "http://127.0.0.1:9/gateway";
const AUTH: &str = "sk-ant-oat-inherited-auth-6631";
const API: &str = "sk-ant-api-inherited-key-7742";
const NOT_ENROLLED: &str = "sessions cannot start: this machine is not enrolled with the gateway (run `foundryd keys show` and enroll it)";
const REVOKED: &str = "sessions cannot start: the gateway has revoked this machine";
const STALE: &str =
    "sessions cannot start: this machine's clock is more than 2 minutes off the gateway's";
const NOT_ISSUED: &str =
    "sessions cannot start: the gateway did not issue a session key; see the daemon log";
const HELPED: &str = "
- hook: {event: SessionStart}
- print_env: ANTHROPIC_BASE_URL
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_API_KEY
- print_env: CLAUDE_CODE_API_KEY_HELPER_TTL_MS
- print: STARTED
- wait_input
- key_helper
- print: FIRST
- wait_input
- key_helper
- print: SECOND
- wait_input
";

#[derive(Default)]
pub(in crate::sessions) struct Issuer {
    urls: Mutex<Vec<String>>,
    asked: Mutex<Vec<(String, String)>>,
    minted: Mutex<Vec<String>>,
    queued: Mutex<VecDeque<(u16, String)>>,
}

impl Issuer {
    pub(in crate::sessions) fn queue(&self, status: u16, body: &str) {
        lock(&self.queued).push_back((status, body.to_owned()));
    }

    pub(in crate::sessions) fn urls(&self) -> Vec<String> {
        lock(&self.urls).clone()
    }

    pub(in crate::sessions) fn issues(&self) -> usize {
        self.urls()
            .iter()
            .filter(|url| url.ends_with("/v0/foundry/session-keys"))
            .count()
    }

    pub(in crate::sessions) fn revokes(&self) -> usize {
        self.urls()
            .iter()
            .filter(|url| url.ends_with("/revoke"))
            .count()
    }

    pub(in crate::sessions) fn minted(&self) -> Vec<String> {
        lock(&self.minted).clone()
    }

    fn asked_on(&self, route: &str) -> Vec<String> {
        lock(&self.asked)
            .iter()
            .filter(|(url, _)| url.ends_with(route))
            .map(|(_, session)| session.clone())
            .collect()
    }

    pub(in crate::sessions) fn issued_for(&self) -> Vec<String> {
        self.asked_on("/v0/foundry/session-keys")
    }

    pub(in crate::sessions) fn revoked_for(&self) -> Vec<String> {
        self.asked_on("/revoke")
    }
}

impl Transport for Issuer {
    fn post(
        &self,
        url: &str,
        _: &[(&'static str, String)],
        body: &[u8],
    ) -> Result<Answer, Unreached> {
        lock(&self.urls).push(url.to_owned());
        let session = serde_json::from_slice::<serde_json::Value>(body)
            .ok()
            .and_then(|asked| asked["session"].as_str().map(str::to_owned))
            .unwrap_or_default();
        lock(&self.asked).push((url.to_owned(), session));
        let answer = |status: u16, body: String| {
            Ok(Answer {
                status,
                retry_after: None,
                body: body.into_bytes(),
            })
        };
        if url.ends_with("/revoke") {
            return answer(204, String::new());
        }
        if let Some((status, body)) = lock(&self.queued).pop_front() {
            return answer(status, body);
        }
        let key = format!(
            "fsk_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        lock(&self.minted).push(key.clone());
        answer(
            200,
            format!(
                r#"{{"key":"{key}","expires_at":"2026-12-20T12:00:00Z","ttl_seconds":3600,"epoch":1}}"#
            ),
        )
    }
}

pub(in crate::sessions) struct Keyed {
    pub(in crate::sessions) issuer: Arc<Issuer>,
    pub(in crate::sessions) clock: Arc<FakeClock>,
    pub(in crate::sessions) keys: Arc<SessionKeys>,
}

pub(in crate::sessions) fn keyed(mode: KeysMode, data: &Path) -> Keyed {
    let issuer = Arc::new(Issuer::default());
    let clock = Arc::new(FakeClock::new());
    let keys = Arc::new(
        SessionKeys::new(
            clock.clone(),
            issuer.clone(),
            crate::join::Keys::open(Arc::new(MemorySecrets::default())).unwrap(),
        )
        .with_mode(mode, data),
    );
    Keyed {
        issuer,
        clock,
        keys,
    }
}

async fn serve_on(f: &mut Fixture, listener: tokio::net::TcpListener) {
    let router = f.sessions.router();
    f.server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
}

async fn rebuild(
    f: &mut Fixture,
    config: Config,
    secrets: Arc<dyn Secrets>,
    mode: KeysMode,
) -> Keyed {
    f.server.abort();
    let _ = (&mut f.server).await;
    let keyed = keyed(mode, f.data.path());
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        config,
    )
    .with_secrets(secrets)
    .with_folders(crate::workspaces::folder_in)
    .with_session_keys(mode, keyed.keys.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
        .await
        .unwrap();
    serve_on(f, listener).await;
    keyed
}

async fn in_mode(f: &mut Fixture, mode: KeysMode) -> Keyed {
    let config = f.sessions.inner.config.clone();
    let secrets = f.secrets.clone();
    rebuild(f, config, secrets, mode).await
}

async fn replaced_on_a_new_port(
    f: &mut Fixture,
    mode: KeysMode,
) -> (Keyed, tokio::net::TcpListener) {
    f.server.abort();
    let _ = (&mut f.server).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Config {
        hook_port: port,
        ..f.sessions.inner.config.clone()
    };
    let keyed = keyed(mode, f.data.path());
    let new = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        config,
    )
    .with_secrets(f.secrets.clone())
    .with_folders(crate::workspaces::folder_in)
    .with_session_keys(mode, keyed.keys.clone());
    drop(std::mem::replace(&mut f.sessions, new));
    (keyed, listener)
}

async fn adopted_on(f: &mut Fixture, listener: tokio::net::TcpListener) {
    let port = listener.local_addr().unwrap().port();
    f.sessions.adopt().await;
    f.port = port;
    serve_on(f, listener).await;
}

async fn adopted_on_a_new_port(f: &mut Fixture, mode: KeysMode) -> Keyed {
    let (keyed, listener) = replaced_on_a_new_port(f, mode).await;
    adopted_on(f, listener).await;
    keyed
}

fn keycurl_file(f: &Fixture, id: SessionId) -> PathBuf {
    f.data.path().join("sessions").join(format!("{id}.keycurl"))
}

fn settings(f: &Fixture, id: SessionId) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(f.settings_file(id)).unwrap()).unwrap()
}

async fn seen(f: &Fixture, id: SessionId, done: impl Fn(&str) -> bool) -> String {
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    read_until(&snapshot.bytes, &mut output, done).await
}

fn line_of(seen: &str, name: &str) -> String {
    seen.lines()
        .map(str::trim)
        .find(|line| line.starts_with(&format!("{name}=")) || line.starts_with(&format!("{name} ")))
        .unwrap_or_else(|| panic!("no line for {name} in {seen}"))
        .to_owned()
}

fn lengths(seen: &str) -> Vec<String> {
    seen.lines()
        .map(str::trim)
        .filter(|line| line.starts_with("KEY_LENGTH="))
        .map(str::to_owned)
        .collect()
}

pub(in crate::sessions) async fn get_key(url: String, token: Option<String>) -> (u16, String) {
    tokio::task::spawn_blocking(move || {
        let mut request = ureq::get(&url);
        if let Some(token) = token {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        match request.call() {
            Ok(mut response) => (
                response.status().as_u16(),
                response.body_mut().read_to_string().unwrap(),
            ),
            Err(ureq::Error::StatusCode(code)) => (code, String::new()),
            Err(other) => panic!("the request failed: {other}"),
        }
    })
    .await
    .unwrap()
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_under(&path));
        } else {
            found.push(path);
        }
    }
    found
}

fn holding(f: &Fixture, value: &str) -> Vec<PathBuf> {
    files_under(f.data.path())
        .into_iter()
        .filter(|path| {
            std::fs::read(path)
                .map(|bytes| String::from_utf8_lossy(&bytes).contains(value))
                .unwrap_or(false)
        })
        .collect()
}

fn files_left(f: &Fixture) -> usize {
    ["sessions", "terminals"]
        .iter()
        .map(|dir| {
            std::fs::read_dir(f.data.path().join(dir))
                .map(|dir| dir.flatten().count())
                .unwrap_or(0)
        })
        .sum()
}

async fn to_the_end(f: &Fixture, id: SessionId) {
    for _ in 0..3 {
        f.enter(id).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    until("the session's files to go", || f.files_gone(id)).await;
}

#[tokio::test]
async fn an_issued_start_gives_the_child_the_url_and_empty_credentials_though_the_daemon_holds_both()
 {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    f.sessions
        .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);

    let id = f.start().await;

    let seen = seen(&f, id, |seen| seen.contains("STARTED")).await;
    assert_eq!(
        line_of(&seen, "ANTHROPIC_BASE_URL"),
        format!("ANTHROPIC_BASE_URL={GATEWAY_AT}")
    );
    assert_eq!(
        line_of(&seen, "ANTHROPIC_AUTH_TOKEN"),
        "ANTHROPIC_AUTH_TOKEN="
    );
    assert_eq!(line_of(&seen, "ANTHROPIC_API_KEY"), "ANTHROPIC_API_KEY=");
    assert_eq!(
        line_of(&seen, "CLAUDE_CODE_API_KEY_HELPER_TTL_MS"),
        "CLAUDE_CODE_API_KEY_HELPER_TTL_MS=300000"
    );
    for secret in [f.key.as_str(), AUTH, API] {
        assert!(!seen.contains(secret), "{seen}");
    }
    assert_eq!(
        keyed.issuer.urls(),
        [format!("{GATEWAY_AT}/v0/foundry/session-keys")]
    );
    assert_eq!(std::fs::read_to_string(f.given_file(id)).unwrap(), "{}");
    let given = lock(&f.sessions.inner.live)[&id].given.clone();
    assert!(given.is_empty(), "{given:?}");
}

#[tokio::test]
async fn the_settings_name_the_helper_and_the_keycurl_holds_the_token_and_the_key_route() {
    let mut f = Fixture::new(HELPED).await;
    in_mode(&mut f, KeysMode::Issued).await;

    let id = f.start().await;

    let keycurl = keycurl_file(&f, id);
    let settings = settings(&f, id);
    assert_eq!(
        settings["apiKeyHelper"],
        format!(
            "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
            claude::shell_quote(&keycurl.to_string_lossy())
        )
    );
    assert_eq!(
        settings["env"],
        serde_json::json!({
            "ANTHROPIC_BASE_URL": GATEWAY_AT,
            "ANTHROPIC_AUTH_TOKEN": "",
            "ANTHROPIC_API_KEY": "",
            "CLAUDE_CODE_API_KEY_HELPER_TTL_MS": "300000",
        })
    );
    let text = std::fs::read_to_string(&keycurl).unwrap();
    assert!(
        text.contains(&format!(
            "header = \"Authorization: Bearer {}\"",
            f.token(id)
        )),
        "{text}"
    );
    assert!(text.contains("noproxy = \"*\""), "{text}");
    assert!(
        text.contains(&format!("url = \"{}/key\"", f.url(id))),
        "{text}"
    );
    assert_eq!(
        std::fs::metadata(&keycurl).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[tokio::test]
async fn the_helper_gets_the_issued_key_and_no_file_under_the_data_directory_holds_it() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    f.enter(id).await;

    let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
    let minted = keyed.issuer.minted();
    assert_eq!(minted.len(), 1);
    assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[0].len())]);
    assert!(!seen.contains(&minted[0]), "{seen}");
    assert_eq!(holding(&f, &minted[0]), Vec::<PathBuf>::new());
    let env_files: Vec<PathBuf> = files_under(&f.data.path().join("terminals"))
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "env"))
        .collect();
    assert_eq!(env_files, Vec::<PathBuf>::new());
    assert!(
        !std::fs::read_to_string(f.given_file(id))
            .unwrap()
            .contains(&f.key)
    );
}

fn capturing_holder(scripts: &Path, kept: &Path) -> PathBuf {
    let path = scripts.join("capturing-holder");
    std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nprev=\nfor arg in \"$@\"; do\n  if [ \"$prev\" = --env-file ]; then cp \"$arg\" '{}'/\"$(basename \"$arg\")\"; fi\n  prev=$arg\ndone\nexec '{}' \"$@\"\n",
                kept.display(),
                holder().display()
            ),
        )
        .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[tokio::test]
async fn the_launch_env_file_names_the_gateway_and_holds_no_key() {
    let mut f = Fixture::new(HELPED).await;
    let scripts = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    f.terminals = Arc::new(Terminals::new(
        f.me,
        f.store.clone(),
        f.data.path(),
        capturing_holder(scripts.path(), kept.path()),
    ));
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    f.sessions
        .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    let minted = keyed.issuer.minted();
    assert_eq!(minted.len(), 1);
    let launched: Vec<(PathBuf, String)> = files_under(kept.path())
        .into_iter()
        .map(|path| {
            let held = std::fs::read_to_string(&path).unwrap();
            (path, held)
        })
        .collect();
    assert!(!launched.is_empty());
    for (path, held) in &launched {
        assert!(path.extension().is_some_and(|ext| ext == "env"), "{path:?}");
        assert!(held.contains("ANTHROPIC_BASE_URL"), "{path:?}");
        assert!(held.contains(GATEWAY_AT), "{path:?}");
        for key in [minted[0].as_str(), f.key.as_str(), AUTH, API] {
            assert!(!held.contains(key), "{path:?}");
        }
    }
}

#[tokio::test]
async fn the_key_route_answers_only_the_sessions_own_token() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    let one = f.start().await;
    let other = f.start().await;

    assert_eq!(
        get_key(format!("{}/key", f.url(one)), Some(f.token(other)))
            .await
            .0,
        403
    );
    assert_eq!(get_key(format!("{}/key", f.url(one)), None).await.0, 403);
    let (status, body) = get_key(format!("{}/key", f.url(one)), Some(f.token(one))).await;
    assert_eq!(status, 200);
    assert!(keyed.issuer.minted().contains(&body), "{body}");
}

#[tokio::test]
async fn the_key_route_refuses_a_static_key_session_and_static_mode_never_asks_the_issuer() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Static).await;

    let id = f.start().await;

    let seen = seen(&f, id, |seen| seen.contains("STARTED")).await;
    assert_eq!(
        line_of(&seen, "ANTHROPIC_AUTH_TOKEN"),
        format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
    );
    assert!(settings(&f, id).get("apiKeyHelper").is_none());
    assert!(!keycurl_file(&f, id).exists());
    assert_eq!(
        get_key(format!("{}/key", f.url(id)), Some(f.token(id)))
            .await
            .0,
        403
    );
    f.enter(id).await;
    let seen = super::issued_keys::seen(&f, id, |seen| seen.contains("FIRST")).await;
    assert_eq!(lengths(&seen), ["KEY_LENGTH=0"]);
    to_the_end(&f, id).await;
    assert_eq!(keyed.issuer.urls(), Vec::<String>::new());
    assert!(!keyed.keys.static_key_in_use());
}

#[tokio::test]
async fn the_key_route_refuses_a_session_with_no_gateway() {
    let mut f = Fixture::new(HELPED).await;
    own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
    let config = f.sessions.inner.config.clone();
    let secrets = f.secrets.clone();
    let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

    let id = f.start().await;

    assert!(settings(&f, id).get("apiKeyHelper").is_none());
    assert_eq!(
        get_key(format!("{}/key", f.url(id)), Some(f.token(id)))
            .await
            .0,
        403
    );
    assert_eq!(keyed.issuer.urls(), Vec::<String>::new());
}

#[tokio::test]
async fn a_changed_stored_gateway_url_leaves_a_running_session_on_the_gateway_it_started_on() {
    let mut f = Fixture::new(HELPED).await;
    let config = Config {
        gateway_url: None,
        ..f.sessions.inner.config.clone()
    };
    f.secrets
        .set(GATEWAY_URL, "http://127.0.0.1:9/first")
        .unwrap();
    let secrets = f.secrets.clone();
    let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;
    f.secrets
        .set(GATEWAY_URL, "http://127.0.0.1:9/second")
        .unwrap();
    keyed.clock.advance(Duration::from_secs(3000));

    f.enter(id).await;

    let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
    let minted = keyed.issuer.minted();
    assert_eq!(minted.len(), 2, "{:?}", keyed.issuer.urls());
    assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[1].len())]);
    for url in keyed.issuer.urls() {
        assert!(url.starts_with("http://127.0.0.1:9/first/"), "{url}");
    }
    assert_eq!(
        settings(&f, id)["env"]["ANTHROPIC_BASE_URL"],
        "http://127.0.0.1:9/first"
    );
}

#[tokio::test]
async fn the_helper_prints_nothing_against_a_503_or_a_403() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;
    keyed.issuer.queue(503, "");
    keyed.clock.advance(Duration::from_secs(3700));

    f.enter(id).await;

    let first = seen(&f, id, |seen| seen.contains("FIRST")).await;
    assert_eq!(lengths(&first), ["KEY_LENGTH=0"]);
    let keycurl = keycurl_file(&f, id);
    let text = std::fs::read_to_string(&keycurl).unwrap();
    std::fs::write(&keycurl, text.replace(&f.token(id), &"0".repeat(64))).unwrap();
    f.enter(id).await;
    let second = seen(&f, id, |seen| seen.contains("SECOND")).await;
    assert_eq!(lengths(&second), ["KEY_LENGTH=0", "KEY_LENGTH=0"]);
}

#[tokio::test]
async fn an_adopting_daemon_rewrites_the_keycurl_sends_no_revoke_and_issues_at_the_next_helper_call()
 {
    let mut f = Fixture::new(HELPED).await;
    let before = in_mode(&mut f, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

    let text = std::fs::read_to_string(keycurl_file(&f, id)).unwrap();
    assert!(
        text.contains(&format!(
            "url = \"http://127.0.0.1:{}/hooks/{id}/key\"",
            f.port
        )),
        "{text}"
    );
    assert_eq!(before.issuer.revokes(), 0);
    assert_eq!(after.issuer.urls(), Vec::<String>::new());
    f.enter(id).await;
    let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
    let minted = after.issuer.minted();
    assert_eq!(minted.len(), 1);
    assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[0].len())]);
    assert!(!after.keys.static_key_in_use());
}

#[tokio::test]
async fn an_issued_session_adopted_in_static_mode_renews_and_is_revoked_once_at_its_end() {
    let mut f = Fixture::new(HELPED).await;
    in_mode(&mut f, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    let after = adopted_on_a_new_port(&mut f, KeysMode::Static).await;

    let text = std::fs::read_to_string(keycurl_file(&f, id)).unwrap();
    assert!(
        text.contains(&format!(
            "url = \"http://127.0.0.1:{}/hooks/{id}/key\"",
            f.port
        )),
        "{text}"
    );
    f.enter(id).await;
    let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
    let minted = after.issuer.minted();
    assert_eq!(minted.len(), 1);
    assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[0].len())]);
    assert!(!after.keys.static_key_in_use());
    to_the_end(&f, id).await;
    until("the revoke", || after.issuer.revokes() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(after.issuer.revokes(), 1);
}

#[tokio::test]
async fn an_issued_session_adopted_with_no_given_file_gets_no_static_key_on_disk() {
    let mut f = Fixture::new(HELPED).await;
    in_mode(&mut f, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;
    std::fs::remove_file(f.given_file(id)).unwrap();
    assert_eq!(f.secrets.get(GATEWAY).unwrap(), Some(f.key.clone()));

    for mode in [KeysMode::Issued, KeysMode::Static] {
        let after = adopted_on_a_new_port(&mut f, mode).await;

        assert_eq!(holding(&f, &f.key), Vec::<PathBuf>::new(), "{mode:?}");
        assert!(!after.keys.static_key_in_use(), "{mode:?}");
    }
}

#[tokio::test]
async fn a_static_key_session_adopted_with_its_given_file_missing_or_unreadable_is_counted() {
    for left in [None, Some("not json"), Some("[]")] {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Static).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        match left {
            None => std::fs::remove_file(f.given_file(id)).unwrap(),
            Some(text) => std::fs::write(f.given_file(id), text).unwrap(),
        }

        let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

        assert!(after.keys.static_key_in_use(), "{left:?}");
        if left.is_none() {
            assert_eq!(
                lock(&f.sessions.inner.live)[&id].given,
                std::slice::from_ref(&f.key)
            );
        }
    }
}

#[tokio::test]
async fn an_adopted_session_on_an_inherited_token_and_no_gateway_is_not_counted() {
    let mut f = Fixture::new(HELPED).await;
    own_login(&mut f, None, "printf '{\"loggedIn\": true}'; exit 0");
    in_mode(&mut f, KeysMode::Static).await;
    f.sessions.set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH)]);
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;
    assert!(
        std::fs::read_to_string(f.given_file(id))
            .unwrap()
            .contains(AUTH)
    );

    let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

    assert!(!after.keys.static_key_in_use());
}

#[tokio::test]
async fn a_sessions_end_sends_one_revoke_and_removes_the_keycurl() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    to_the_end(&f, id).await;

    until("the revoke", || keyed.issuer.revokes() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(keyed.issuer.revokes(), 1);
    assert!(!keycurl_file(&f, id).exists());
}

#[tokio::test]
async fn each_refusal_refuses_the_start_with_its_sentence_and_writes_nothing() {
    let logged = Logged::everywhere();
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    let cases = [
        (403, r#"{"error":"not-enrolled"}"#, NOT_ENROLLED),
        (403, r#"{"error":"revoked"}"#, REVOKED),
        (401, r#"{"error":"stale-request"}"#, STALE),
        (
            500,
            r#"{"error":"upstream-broke","detail":"body-sentinel-5150"}"#,
            NOT_ISSUED,
        ),
        (
            403,
            r#"{"error":"suspended","detail":"body-sentinel-5150"}"#,
            NOT_ISSUED,
        ),
        (
            429,
            r#"{"error":"rate-limited","detail":"body-sentinel-5150"}"#,
            NOT_ISSUED,
        ),
        (
            503,
            r#"{"error":"draining","detail":"body-sentinel-5150"}"#,
            NOT_ISSUED,
        ),
    ];
    for (status, body, sentence) in cases {
        keyed.issuer.queue(status, body);
        let before = logged.text().len();

        assert_eq!(refused(&f).await, sentence, "{status} {body}");

        assert_eq!(session_records(&f.store, f.me), 0);
        assert_eq!(files_left(&f), 0, "{status} {body}");
        if sentence == NOT_ISSUED {
            let now = logged.text()[before..].to_owned();
            let code: serde_json::Value = serde_json::from_str(body).unwrap();
            let code = code["error"].as_str().unwrap();
            assert!(now.contains(&format!("status {status}")), "{now}");
            assert!(now.contains(&format!("error code {code}")), "{now}");
        }
        keyed.clock.advance(Duration::from_secs(31));
    }
    assert!(
        !logged.text().contains("body-sentinel-5150"),
        "{}",
        logged.text()
    );
}

#[tokio::test]
async fn a_second_start_within_the_back_off_after_revoked_is_refused_as_revoked_with_no_call() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::Issued).await;
    keyed.issuer.queue(403, r#"{"error":"revoked"}"#);

    assert_eq!(refused(&f).await, REVOKED);
    keyed.clock.advance(Duration::from_secs(20));
    assert_eq!(refused(&f).await, REVOKED);

    assert_eq!(keyed.issuer.urls().len(), 1);
    assert_eq!(session_records(&f.store, f.me), 0);
}

#[tokio::test]
async fn under_the_opt_in_a_refused_start_runs_on_the_static_key_in_use_until_it_ends() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
    keyed.issuer.queue(403, r#"{"error":"not-enrolled"}"#);

    let id = f.start().await;

    assert!(keyed.keys.static_key_in_use());
    let started = seen(&f, id, |seen| seen.contains("STARTED")).await;
    assert_eq!(
        line_of(&started, "ANTHROPIC_AUTH_TOKEN"),
        format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
    );
    assert!(settings(&f, id).get("apiKeyHelper").is_none());
    assert!(!keycurl_file(&f, id).exists());
    to_the_end(&f, id).await;
    until("the static key to be let go", || {
        !keyed.keys.static_key_in_use()
    })
    .await;
    assert_eq!(keyed.issuer.minted(), Vec::<String>::new());

    keyed.clock.advance(Duration::from_secs(31));
    let id = f.start().await;
    assert!(settings(&f, id).get("apiKeyHelper").is_some());
    assert!(!keyed.keys.static_key_in_use());
}

#[tokio::test]
async fn under_the_opt_in_a_refused_start_with_no_static_key_stored_is_refused_and_not_counted() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
    f.secrets.set(GATEWAY, "").unwrap();
    keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);

    assert_eq!(
        refused(&f).await,
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );

    assert!(!keyed.keys.static_key_in_use());
    assert_eq!(session_records(&f.store, f.me), 0);
}

#[tokio::test]
async fn under_the_opt_in_a_revoked_start_is_refused_and_uses_no_static_key() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
    keyed.issuer.queue(403, r#"{"error":"revoked"}"#);

    assert_eq!(refused(&f).await, REVOKED);

    assert!(!keyed.keys.static_key_in_use());
    assert_eq!(session_records(&f.store, f.me), 0);
}

#[tokio::test]
async fn an_issued_or_static_session_started_with_an_issued_key_renews() {
    let mut f = Fixture::new(HELPED).await;
    let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
    let id = f.start().await;
    let started = seen(&f, id, |seen| seen.contains("STARTED")).await;
    assert_eq!(
        line_of(&started, "ANTHROPIC_AUTH_TOKEN"),
        "ANTHROPIC_AUTH_TOKEN="
    );
    assert!(settings(&f, id).get("apiKeyHelper").is_some());
    assert!(!keyed.keys.static_key_in_use());
    let (status, first) = get_key(format!("{}/key", f.url(id)), Some(f.token(id))).await;
    assert_eq!(status, 200);
    assert_eq!(keyed.issuer.minted(), std::slice::from_ref(&first));
    keyed.clock.advance(Duration::from_secs(3000));

    f.enter(id).await;

    let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
    let minted = keyed.issuer.minted();
    assert_eq!(minted.len(), 2, "{:?}", keyed.issuer.urls());
    assert_ne!(minted[1], first);
    assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[1].len())]);
    let (status, renewed) = get_key(format!("{}/key", f.url(id)), Some(f.token(id))).await;
    assert_eq!((status, renewed), (200, minted[1].clone()));
    assert_eq!(keyed.issuer.issues(), 2);
    assert!(!keyed.keys.static_key_in_use());
}

pub(in crate::sessions) struct NoGatewayReads<S>(pub(in crate::sessions) Arc<S>);

impl<S: Secrets> Secrets for NoGatewayReads<S> {
    fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
        if name == GATEWAY || name == GATEWAY_MANAGEMENT {
            return Err(SecretsError::Unreadable {
                path: PathBuf::from("/data/secrets.json"),
            });
        }
        self.0.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
        self.0.set(name, value)
    }
    fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
        self.0.update(name, edit)
    }
    fn names(&self) -> Result<Vec<String>, SecretsError> {
        self.0.names()
    }
    fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
        self.0.entries()
    }
    fn hidden(&self) -> Result<Vec<String>, SecretsError> {
        self.0.hidden()
    }
    fn hider(&self) -> Result<Arc<crate::secrets::Hider>, SecretsError> {
        self.0.hider()
    }
    fn last_gateway_url(&self) -> Option<Option<String>> {
        self.0.last_gateway_url()
    }
    fn hold(&self, holder: &str, values: Vec<String>) {
        self.0.hold(holder, values);
    }
    fn release(&self, holder: &str) {
        self.0.release(holder);
    }
}

#[tokio::test]
async fn a_store_that_cannot_read_the_gateway_keys_still_starts_an_issued_session() {
    let mut f = Fixture::new(HELPED).await;
    let config = f.sessions.inner.config.clone();
    let secrets = Arc::new(NoGatewayReads(f.secrets.clone()));
    let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

    let id = f.start().await;

    let seen = seen(&f, id, |seen| seen.contains("STARTED")).await;
    assert_eq!(
        line_of(&seen, "ANTHROPIC_AUTH_TOKEN"),
        "ANTHROPIC_AUTH_TOKEN="
    );
    assert_eq!(keyed.issuer.issues(), 1);
}

#[tokio::test]
async fn a_static_key_session_adopted_in_issued_mode_keeps_its_env_is_counted_and_uncounted_at_its_end()
 {
    let mut f = Fixture::new(HELPED).await;
    in_mode(&mut f, KeysMode::Static).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

    assert!(after.keys.static_key_in_use());
    assert!(settings(&f, id).get("apiKeyHelper").is_none());
    assert!(!keycurl_file(&f, id).exists());
    assert_eq!(
        get_key(format!("{}/key", f.url(id)), Some(f.token(id)))
            .await
            .0,
        403
    );
    to_the_end(&f, id).await;
    until("the static key to be let go", || {
        !after.keys.static_key_in_use()
    })
    .await;
    assert_eq!(after.issuer.urls(), Vec::<String>::new());
}

#[tokio::test]
async fn a_static_key_session_adopted_in_static_mode_is_not_counted() {
    let mut f = Fixture::new(HELPED).await;
    in_mode(&mut f, KeysMode::Static).await;
    let id = f.start().await;
    seen(&f, id, |seen| seen.contains("STARTED")).await;

    let after = adopted_on_a_new_port(&mut f, KeysMode::Static).await;

    assert!(!after.keys.static_key_in_use());
    assert_eq!(after.issuer.urls(), Vec::<String>::new());
}

#[tokio::test]
async fn the_static_key_stays_in_use_until_the_last_adopted_static_key_session_ends() {
    let mut f = Fixture::new(HELPED).await;
    in_mode(&mut f, KeysMode::Static).await;
    let first = f.start().await;
    seen(&f, first, |seen| seen.contains("STARTED")).await;
    let second = f.start().await;
    seen(&f, second, |seen| seen.contains("STARTED")).await;

    let after = adopted_on_a_new_port(&mut f, KeysMode::Issued).await;

    assert!(after.keys.static_key_in_use());
    to_the_end(&f, first).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(after.keys.static_key_in_use());
    to_the_end(&f, second).await;
    until("the last static key to be let go", || {
        !after.keys.static_key_in_use()
    })
    .await;
}

fn a_gateway() -> Result<Gateway, String> {
    Ok(Gateway {
        base_url: GATEWAY_AT.to_owned(),
        key: KEY.to_owned(),
    })
}

#[test]
fn a_starts_choice_with_the_static_key_allowed_gives_the_auth_token_and_no_helper() {
    let chosen = refused_choice(&Refusal::NotEnrolled, true, a_gateway)
        .map(Credential::Static)
        .unwrap();

    assert!(
        chosen
            .env()
            .contains(&("ANTHROPIC_AUTH_TOKEN".to_owned(), KEY.to_owned()))
    );
    assert_eq!(chosen.helper(), None);
}

#[test]
fn a_starts_choice_with_the_static_key_not_allowed_refuses_with_the_sentence() {
    let mut asked = false;
    let Err(refused) = refused_choice(&Refusal::Revoked, false, || {
        asked = true;
        a_gateway()
    }) else {
        panic!("the start was not refused");
    };

    assert_eq!(refused, REVOKED);
    assert!(!asked, "the gateway secret was read");
}

#[test]
fn each_refusal_has_its_sentence() {
    let cases = [
        (Refusal::NotEnrolled, NOT_ENROLLED),
        (Refusal::Revoked, REVOKED),
        (Refusal::StaleRequest, STALE),
        (Refusal::BadSignature, NOT_ISSUED),
        (Refusal::NonceReused, NOT_ISSUED),
        (Refusal::RateLimited, NOT_ISSUED),
        (Refusal::Unavailable, NOT_ISSUED),
        (Refusal::TimedOut, NOT_ISSUED),
        (Refusal::Failed { status: None }, NOT_ISSUED),
        (Refusal::Failed { status: Some(500) }, NOT_ISSUED),
    ];
    for (why, sentence) in cases {
        assert_eq!(refusal_sentence(&why), sentence, "{why:?}");
    }
}

#[test]
fn an_issued_credential_gives_the_url_the_ttl_and_empty_credentials_and_names_the_helper() {
    let chosen = Credential::Issued {
        base_url: GATEWAY_AT.to_owned(),
    };

    let env = chosen.env();

    for (name, value) in [
        ("ANTHROPIC_BASE_URL", GATEWAY_AT),
        ("ANTHROPIC_AUTH_TOKEN", ""),
        ("ANTHROPIC_API_KEY", ""),
        ("CLAUDE_CODE_API_KEY_HELPER_TTL_MS", "300000"),
    ] {
        assert!(
            env.contains(&(name.to_owned(), value.to_owned())),
            "{env:?}"
        );
    }
    assert_eq!(chosen.helper(), Some(GATEWAY_AT));
}

mod a_key_the_issuer_may_hold {
    use super::*;

    const NO_HELPER: &str = "
- hook: {event: SessionStart}
- print: STARTED
- wait_input
";

    fn keycurls_left(f: &Fixture) -> Vec<PathBuf> {
        files_under(&f.data.path().join("sessions"))
            .into_iter()
            .filter(|path| path.extension().is_some_and(|ext| ext == "keycurl"))
            .collect()
    }

    fn terminal_ended(f: &Fixture, terminal: TerminalId) -> bool {
        f.store
            .lock()
            .unwrap()
            .terminal(terminal)
            .unwrap()
            .is_some_and(|t| has_ended(&t))
    }

    async fn revoked_once(keyed: &Keyed) {
        until("the revoke", || keyed.issuer.revokes() >= 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(keyed.issuer.revokes(), 1, "{:?}", keyed.issuer.urls());
    }

    #[tokio::test]
    async fn an_adopted_session_that_ends_before_its_helper_runs_sends_one_revoke() {
        for mode in [KeysMode::Issued, KeysMode::Static] {
            let mut f = Fixture::new(NO_HELPER).await;
            let before = in_mode(&mut f, KeysMode::Issued).await;
            let id = f.start().await;
            seen(&f, id, |seen| seen.contains("STARTED")).await;
            let after = adopted_on_a_new_port(&mut f, mode).await;

            f.enter(id).await;

            until("the session's files to go", || f.files_gone(id)).await;
            revoked_once(&after).await;
            assert_eq!(after.issuer.issues(), 0, "{mode:?}");
            assert_eq!(before.issuer.revokes(), 0, "{mode:?}");
        }
    }

    #[tokio::test]
    async fn a_session_whose_terminal_exited_while_no_daemon_followed_it_sends_one_revoke_when_adopted()
     {
        let mut f = Fixture::new(NO_HELPER).await;
        let before = in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        let terminal = f.record(id).unwrap().body.terminal;
        let (after, listener) = replaced_on_a_new_port(&mut f, KeysMode::Issued).await;
        f.enter(id).await;
        until("the terminal to end", || terminal_ended(&f, terminal)).await;

        adopted_on(&mut f, listener).await;

        until("the session's files to go", || f.files_gone(id)).await;
        revoked_once(&after).await;
        assert_eq!(after.issuer.issues(), 0);
        assert_eq!(before.issuer.revokes(), 0);
    }

    #[tokio::test]
    async fn a_start_the_gateway_answered_with_no_usable_key_sends_one_revoke_and_a_refused_one_none()
     {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        keyed.issuer.queue(500, r#"{"error":"upstream-broke"}"#);

        assert_eq!(refused(&f).await, NOT_ISSUED);

        revoked_once(&keyed).await;
        keyed.clock.advance(Duration::from_secs(31));
        keyed.issuer.queue(403, r#"{"error":"not-enrolled"}"#);
        assert_eq!(refused(&f).await, NOT_ENROLLED);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(keyed.issuer.issues(), 2);
        assert_eq!(keyed.issuer.revokes(), 1, "{:?}", keyed.issuer.urls());
    }

    #[tokio::test]
    async fn an_issued_start_whose_command_cannot_start_revokes_its_key_and_leaves_no_keycurl() {
        let mut f = Fixture::new("- wait_input\n").await;
        let config = Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["/nonexistent/claude".into()],
            claude_json: f.claude_json(),
            hook_port: f.port,
            gateway_url: Some(GATEWAY_AT.into()),
            sandbox: None,
        };
        let secrets = f.secrets.clone();
        let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

        let error = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::Terminal(_)), "{error:?}");
        assert_eq!(keyed.issuer.issues(), 1);
        revoked_once(&keyed).await;
        assert_eq!(keycurls_left(&f), Vec::<PathBuf>::new());
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn an_issued_start_with_an_unusable_claude_json_revokes_its_key_and_leaves_no_keycurl() {
        let mut f = Fixture::new("- wait_input\n").await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        std::fs::write(f.claude_json(), r#"{"oauthAccount": "x" nope"#).unwrap();

        let error = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap_err();

        assert!(
            matches!(error, SessionError::ClaudeState { .. }),
            "{error:?}"
        );
        assert_eq!(keyed.issuer.issues(), 1);
        revoked_once(&keyed).await;
        assert_eq!(keycurls_left(&f), Vec::<PathBuf>::new());
        assert_eq!(session_records(&f.store, f.me), 0);
    }

    #[tokio::test]
    async fn an_issued_start_whose_first_prompt_is_refused_revokes_its_key_and_writes_no_record() {
        let mut f = Fixture::new("- wait_input\n").await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let prompt = format!("/{}\nmore", "n".repeat(480));

        let error = f
            .sessions
            .start_with(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                Some(&prompt),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::PromptLine), "{error:?}");
        assert_eq!(keyed.issuer.issues(), 1);
        revoked_once(&keyed).await;
        assert_eq!(keycurls_left(&f), Vec::<PathBuf>::new());
        assert_eq!(session_records(&f.store, f.me), 0);
    }
}

mod a_gateway_url_that_cannot_be_read {
    use super::*;

    struct NoUrlReads<S>(Arc<S>);

    impl<S: Secrets> Secrets for NoUrlReads<S> {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            if name == GATEWAY_URL {
                return Err(SecretsError::Unreadable {
                    path: PathBuf::from("/data/secrets.json"),
                });
            }
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.0.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.0.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.0.names()
        }
        fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
            self.0.entries()
        }
        fn hidden(&self) -> Result<Vec<String>, SecretsError> {
            self.0.hidden()
        }
        fn hider(&self) -> Result<Arc<crate::secrets::Hider>, SecretsError> {
            self.0.hider()
        }
        fn last_gateway_url(&self) -> Option<Option<String>> {
            self.0.last_gateway_url()
        }
    }

    #[tokio::test]
    async fn an_issued_start_whose_gateway_url_cannot_be_read_is_refused_with_no_issue_and_no_record()
     {
        let mut f = Fixture::new(HELPED).await;
        let config = Config {
            gateway_url: None,
            ..f.sessions.inner.config.clone()
        };
        let secrets = Arc::new(NoUrlReads(f.secrets.clone()));
        let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

        assert_eq!(refused(&f).await, NOT_ISSUED);

        assert_eq!(keyed.issuer.urls(), Vec::<String>::new());
        assert_eq!(session_records(&f.store, f.me), 0);
        assert!(!keyed.keys.static_key_in_use());
    }

    #[tokio::test]
    async fn a_static_key_session_adopted_with_no_url_to_read_is_counted() {
        for cleared in [false, true] {
            let mut f = Fixture::new(HELPED).await;
            in_mode(&mut f, KeysMode::Static).await;
            let id = f.start().await;
            seen(&f, id, |seen| seen.contains("STARTED")).await;
            let config = Config {
                gateway_url: None,
                ..f.sessions.inner.config.clone()
            };
            let secrets: Arc<dyn Secrets> = if cleared {
                f.secrets.clone()
            } else {
                Arc::new(NoUrlReads(f.secrets.clone()))
            };
            let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

            f.sessions.adopt().await;

            assert!(keyed.keys.static_key_in_use(), "cleared: {cleared}");
        }
    }

    #[tokio::test]
    async fn an_issued_session_adopted_while_the_url_cannot_be_read_is_not_counted() {
        let mut f = Fixture::new(HELPED).await;
        in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        let config = Config {
            gateway_url: None,
            ..f.sessions.inner.config.clone()
        };
        let secrets = Arc::new(NoUrlReads(f.secrets.clone()));
        let keyed = rebuild(&mut f, config, secrets, KeysMode::Issued).await;

        f.sessions.adopt().await;

        assert!(!keyed.keys.static_key_in_use());
    }
}

mod issued_or_static {
    use std::collections::BTreeSet;

    use foundry_proto::settings::SharedSettings;

    use super::*;
    use crate::gateway::{Reader, SessionKeyItems};
    use crate::raise::{Fleet, Source};

    const IN_USE: &str = "Sessions use the static gateway key";
    const REFUSES: &str = "Gateway refuses session keys";

    fn raised(f: &Fixture, keyed: &Keyed) -> Vec<String> {
        let reader = Arc::new(Reader::new(Some(GATEWAY_AT.to_owned()), f.secrets.clone()));
        SessionKeyItems::new(keyed.keys.clone(), reader)
            .items(&Fleet {
                me: f.me,
                accounts: Vec::new(),
                records: Vec::new(),
                settings: SharedSettings::default(),
                online: BTreeSet::from([f.me]),
            })
            .into_iter()
            .filter_map(|item| item.title)
            .collect()
    }

    async fn revoked_with_no_static_key(f: &Fixture, keyed: &Keyed, when: &str) {
        assert_eq!(refused(f).await, REVOKED, "{when}");
        assert_eq!(session_records(&f.store, f.me), 0, "{when}");
        assert_eq!(raised(f, keyed), [REFUSES], "{when}");
    }

    async fn token_given(f: &Fixture, id: SessionId) -> String {
        let started = seen(f, id, |seen| seen.contains("STARTED")).await;
        line_of(&started, "ANTHROPIC_AUTH_TOKEN")
    }

    #[tokio::test]
    async fn a_503_starts_the_session_on_the_static_key_and_the_item_clears_when_it_ends() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        assert_eq!(raised(&f, &keyed), Vec::<String>::new());
        keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);

        let id = f.start().await;

        assert_eq!(
            token_given(&f, id).await,
            format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
        );
        assert_eq!(raised(&f, &keyed), [REFUSES, IN_USE]);

        to_the_end(&f, id).await;
        until("the static key's item to clear", || {
            !raised(&f, &keyed).contains(&IN_USE.to_owned())
        })
        .await;
    }

    #[tokio::test]
    async fn a_revoke_refuses_every_start_with_no_static_key_until_a_key_is_issued() {
        let mut f = Fixture::new(HELPED).await;
        assert_eq!(f.secrets.get(GATEWAY).unwrap(), Some(f.key.clone()));
        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        let past_the_back_off = crate::session_keys::BACK_OFF + Duration::from_secs(1);

        keyed.issuer.queue(403, r#"{"error":"revoked"}"#);
        revoked_with_no_static_key(&f, &keyed, "the revoke").await;

        keyed.clock.advance(past_the_back_off);
        keyed.issuer.queue(403, r#"{"error":"revoked"}"#);
        revoked_with_no_static_key(&f, &keyed, "after the back-off").await;

        keyed.clock.advance(past_the_back_off);
        keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);
        revoked_with_no_static_key(&f, &keyed, "after a later 503").await;
        assert_eq!(keyed.issuer.issues(), 3);

        let keyed = in_mode(&mut f, KeysMode::IssuedOrStatic).await;
        assert_eq!(raised(&f, &keyed), [REFUSES]);
        keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);
        revoked_with_no_static_key(&f, &keyed, "after a restart").await;
        assert_eq!(keyed.issuer.issues(), 1);

        keyed.clock.advance(past_the_back_off);
        let id = f.start().await;
        assert_eq!(token_given(&f, id).await, "ANTHROPIC_AUTH_TOKEN=");
        assert_eq!(keyed.issuer.minted().len(), 1);
        assert_eq!(raised(&f, &keyed), Vec::<String>::new());

        keyed.issuer.queue(503, r#"{"error":"unavailable"}"#);
        let id = f.start().await;
        assert_eq!(
            token_given(&f, id).await,
            format!("ANTHROPIC_AUTH_TOKEN={}", f.key)
        );
        assert_eq!(raised(&f, &keyed), [REFUSES, IN_USE]);
    }
}

mod the_key_route_from_another_address {
    use super::*;

    #[tokio::test]
    async fn a_key_call_from_a_non_loopback_address_is_refused_and_gives_no_key() {
        let mut f = Fixture::new(HELPED).await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let id = f.start().await;
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {}", f.token(id))).unwrap(),
        );

        let call = |peer: &str| {
            let answered = hooks::key(
                State(f.sessions.inner.clone()),
                ConnectInfo(peer.parse::<SocketAddr>().unwrap()),
                UrlPath(id.to_string()),
                headers.clone(),
            );
            async move {
                let answer = answered.await;
                let status = answer.status();
                let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
                    .await
                    .unwrap();
                (status, String::from_utf8(body.to_vec()).unwrap())
            }
        };

        for peer in ["100.64.0.7:40000", "[2001:db8::1]:40000"] {
            let (status, body) = call(peer).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{peer}");
            assert_eq!(body, "", "{peer}");
            for minted in keyed.issuer.minted() {
                assert!(!body.contains(&minted), "{peer}");
            }
        }

        let (status, body) = call("[::ffff:127.0.0.1]:40000").await;
        assert_eq!(status, StatusCode::OK);
        assert!(keyed.issuer.minted().contains(&body), "{body}");
    }
}

mod a_session_resumed_by_hand {
    use std::sync::atomic::Ordering;

    use super::*;

    async fn no_restore(
        _: WorkspaceId,
        _: Option<String>,
    ) -> Result<Result<(), String>, SessionError> {
        panic!("nothing is restored");
    }

    async fn unsettle(f: &Fixture, id: SessionId) -> Result<Unsettled, SessionError> {
        let worktree = f.worktree.path().to_path_buf();
        f.sessions
            .unsettle(id, no_restore, |resume| async move {
                f.sessions.start_resumed(&worktree, &resume).await
            })
            .await
    }

    fn replacements(f: &Fixture, old: SessionId) -> Vec<Record<Session>> {
        f.store
            .lock()
            .unwrap()
            .sessions_of(f.me)
            .unwrap()
            .into_iter()
            .filter(|r| r.body.resumed_from == Some(old))
            .collect()
    }

    async fn ended_with_its_one_revoke(f: &Fixture, keyed: &Keyed) -> SessionId {
        let transcript = f.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        std::fs::write(
            f.data.path().join("script.yaml"),
            format!(
                "
- hook: {{event: SessionStart}}
- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{}'}}
- wait_input
- exit: 0
",
                transcript.to_string_lossy()
            ),
        )
        .unwrap();
        let old = f.start().await;
        until("conversation", || {
            f.record(old).and_then(|r| r.body.conversation).is_some()
        })
        .await;
        f.enter(old).await;
        f.until_state(old, SessionState::Finished).await;
        until("the old session's one revoke", || {
            keyed.issuer.revokes() == 1
        })
        .await;
        until("the old session's files to go", || f.files_gone(old)).await;
        assert_eq!(keyed.issuer.issued_for(), [old.to_string()]);
        assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
        std::fs::write(f.data.path().join("script.yaml"), HELPED).unwrap();
        old
    }

    #[tokio::test]
    async fn the_new_session_gets_its_own_issued_key_helper_and_key_route() {
        let mut f = Fixture::new("").await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let old = ended_with_its_one_revoke(&f, &keyed).await;

        let outcome = unsettle(&f, old).await;

        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        let new = replacements(&f, old);
        assert_eq!(new.len(), 1);
        let id = new[0].body.id;
        assert_ne!(id, old);
        assert_eq!(new[0].body.resumed_from, Some(old));
        assert_eq!(keyed.issuer.issued_for(), [old.to_string(), id.to_string()]);
        let keycurl = keycurl_file(&f, id);
        assert_eq!(
            settings(&f, id)["apiKeyHelper"],
            format!(
                "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
                claude::shell_quote(&keycurl.to_string_lossy())
            )
        );
        let text = std::fs::read_to_string(&keycurl).unwrap();
        assert!(
            text.contains(&format!(
                "header = \"Authorization: Bearer {}\"",
                f.token(id)
            )),
            "{text}"
        );
        assert!(
            text.contains(&format!("url = \"{}/key\"", f.url(id))),
            "{text}"
        );
        let minted = keyed.issuer.minted();
        assert_eq!(minted.len(), 2);
        assert_eq!(
            get_key(format!("{}/key", f.url(id)), Some(f.token(id))).await,
            (200, minted[1].clone())
        );
        seen(&f, id, |seen| seen.contains("STARTED")).await;
        f.enter(id).await;
        let seen = seen(&f, id, |seen| seen.contains("FIRST")).await;
        assert_eq!(lengths(&seen), [format!("KEY_LENGTH={}", minted[1].len())]);
        assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
    }

    #[tokio::test]
    async fn a_resume_whose_marker_cannot_be_written_revokes_the_new_key_once() {
        let mut f = Fixture::new("").await;
        let keyed = in_mode(&mut f, KeysMode::Issued).await;
        let old = ended_with_its_one_revoke(&f, &keyed).await;
        f.sessions.inner.fail_marker.store(true, Ordering::SeqCst);

        assert!(unsettle(&f, old).await.is_err());

        assert!(replacements(&f, old).is_empty());
        let issued = keyed.issuer.issued_for();
        assert_eq!(issued.len(), 2, "{issued:?}");
        assert_eq!(issued[0], old.to_string());
        assert_ne!(issued[1], old.to_string());
        until("the new key's revoke", || keyed.issuer.revokes() == 2).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            keyed.issuer.revoked_for(),
            [old.to_string(), issued[1].clone()]
        );
    }
}

mod a_new_port {
    use super::*;

    #[tokio::test]
    async fn a_fixture_moved_to_a_new_port_listens_below_every_ephemeral_range() {
        let mut f = Fixture::new(HELPED).await;
        let first = f.port;
        adopted_on_a_new_port(&mut f, KeysMode::Issued).await;
        assert_ne!(f.port, first);
        assert!(f.port < 32768, "{}", f.port);
    }
}
