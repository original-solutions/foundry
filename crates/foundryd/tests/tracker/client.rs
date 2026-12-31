use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use foundryd::factory::tracker::client::{
    Address, BadAddress, CALL_TIMEOUT, Client, Kind, Token, WriteKey,
};
use foundryd::factory::tracker::contract::{
    ClaimAsk, Connection, Release, Report, RunState, Take, Text, Words,
};
use foundryd::factory::tracker::fake::{Board, FIRST, SAM, SCOPE, TOKEN};
use serde_json::{Value, json};
use uuid::Uuid;

const SECRET: &str = "tok-very-secret";
const WORDS: &str = "the words of a ticket";

fn read_request(stream: &mut TcpStream) -> String {
    let mut seen = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let read = stream.read(&mut chunk).unwrap_or(0);
        seen.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&seen).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .map(str::to_owned)
                })
                .map_or(0, |length| length.parse().unwrap());
            if body.len() >= length {
                return text;
            }
        }
        if read == 0 {
            return text;
        }
    }
}

struct Raw {
    address: String,
    requests: mpsc::Receiver<String>,
}

fn serve(answers: Vec<Vec<u8>>) -> Raw {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (sent, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = sent.send(read_request(&mut stream));
            let _ = stream.write_all(&answer);
        }
    });
    Raw { address, requests }
}

fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: {}\r\n{headers}\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn good(body: &Value) -> Vec<u8> {
    answer("200 OK", "foundry-contract: 1\r\n", &body.to_string())
}

fn to(address: &str) -> Client {
    Client::with_timeout(
        Address::for_test(address).unwrap(),
        Token::parse(SECRET).unwrap(),
        Uuid::nil(),
        Duration::from_secs(5),
    )
}

fn ticket() -> Value {
    json!({
        "key": "ISS-1", "url": "https://t.example/1", "title": "A title", "body": WORDS,
        "revision": "7", "assignee": null, "ready": null, "claim": null, "closed": false,
        "blocked_by": [], "comments": [], "added_later": true
    })
}

fn claim() -> Value {
    json!({ "id": "c1", "connection": Uuid::nil(), "attempt": 2, "title": "A", "body": WORDS })
}

fn kind_of(raw: Vec<u8>) -> Kind {
    let server = serve(vec![raw]);
    let error = to(&server.address).ticket("ISS-1").unwrap_err();
    assert_eq!(error.call, "GET /issues/{key}");
    for shown in [error.to_string(), format!("{error:?}")] {
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(!shown.contains(WORDS), "{shown}");
        assert!(!shown.contains("ISS-1"), "{shown}");
    }
    error.kind
}

fn body_of(request: &str) -> Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null)
}

#[test]
fn a_call_has_thirty_seconds() {
    assert_eq!(CALL_TIMEOUT, Duration::from_secs(30));
}

#[test]
fn every_call_of_the_table_is_sent_as_the_contract_says() {
    let person = json!({ "id": "p1", "name": "Sam" });
    let empty = answer("204 No Content", "foundry-contract: 1\r\n", "");
    let server = serve(vec![
        good(&json!({ "contract": 1, "name": "T", "person": person })),
        good(&json!({ "scopes": [{ "id": "s", "name": "S", "prefix": "ISS" }] })),
        good(&json!({ "people": [person] })),
        empty.clone(),
        empty.clone(),
        good(&json!({ "issues": [ticket()] })),
        good(&json!({ "issues": [] })),
        good(&ticket()),
        good(&claim()),
        empty.clone(),
        empty.clone(),
        good(&json!({ "id": "m1" })),
        empty,
    ]);
    let client = to(&format!("{}/api/foundry/", server.address));
    let key = WriteKey::from(Uuid::from_u128(9));
    let words = Words {
        claim: "c1".to_owned(),
        assignee: None,
        body: Text::new("hello"),
    };

    assert_eq!(client.hello().unwrap().person.name, "Sam");
    assert_eq!(client.scopes().unwrap()[0].prefix, "ISS");
    assert_eq!(client.people("a b&c").unwrap()[0].id, "p1");
    let people = Take::People {
        people: vec!["p1".to_owned()],
    };
    let connection = Connection {
        scope: "s".to_owned(),
        take: people,
    };
    client.connect(&connection, &key).unwrap();
    client.disconnect(&key).unwrap();
    assert_eq!(client.ready("s").unwrap()[0].body.as_str(), WORDS);
    assert!(client.claimed("s").unwrap().is_empty());
    assert_eq!(client.ticket("a/b ?#").unwrap().revision, "7");
    let ask = ClaimAsk {
        ready: "r1".to_owned(),
        revision: "7".to_owned(),
        assignee: None,
    };
    assert_eq!(client.claim("ISS-1", &ask, &key).unwrap().attempt, 2);
    let release = Release {
        claim: "c1".to_owned(),
    };
    client.release("ISS-1", &release, &key).unwrap();
    let report = Report {
        claim: "c1".to_owned(),
        assignee: Some("p1".to_owned()),
        state: RunState::InReview {
            pull_request: "https://pr".to_owned(),
        },
    };
    client.report("ISS-1", &report, &key).unwrap();
    assert_eq!(client.comment("ISS-1", &words, &key).unwrap().id, "m1");
    client.edit_comment("ISS-1", "m/1", &words, &key).unwrap();

    let said = json!({ "claim": "c1", "assignee": null, "body": "hello" });
    let expected = [
        ("GET /api/foundry/", Value::Null),
        ("GET /api/foundry/scopes", Value::Null),
        ("GET /api/foundry/people?scope=a+b%26c", Value::Null),
        (
            "PUT /api/foundry/connection",
            json!({ "scope": "s", "take": { "from": "people", "people": ["p1"] } }),
        ),
        ("DELETE /api/foundry/connection", Value::Null),
        ("GET /api/foundry/issues?scope=s&ready=true", Value::Null),
        ("GET /api/foundry/issues?scope=s&claimed=true", Value::Null),
        ("GET /api/foundry/issues/a%2Fb%20%3F%23", Value::Null),
        (
            "POST /api/foundry/issues/ISS-1/claim",
            json!({ "ready": "r1", "revision": "7", "assignee": null }),
        ),
        (
            "POST /api/foundry/issues/ISS-1/release",
            json!({ "claim": "c1" }),
        ),
        (
            "POST /api/foundry/issues/ISS-1/state",
            json!({
                "claim": "c1", "assignee": "p1",
                "state": "in_review", "pull_request": "https://pr"
            }),
        ),
        ("POST /api/foundry/issues/ISS-1/comments", said.clone()),
        ("PUT /api/foundry/issues/ISS-1/comments/m%2F1", said),
    ];
    for (line, body) in expected {
        let request = server.requests.recv().unwrap();
        assert!(
            request.starts_with(&format!("{line} HTTP/1.1\r\n")),
            "{request}"
        );
        let head = request.to_ascii_lowercase();
        assert!(head.contains(&format!("\r\nauthorization: bearer {SECRET}\r\n")));
        assert!(head.contains(&format!("\r\nfoundry-connection: {}\r\n", Uuid::nil())));
        assert!(head.contains("\r\nfoundry-contract: 1\r\n"));
        let keyed = format!("\r\nidempotency-key: {}\r\n", Uuid::from_u128(9));
        assert_eq!(head.contains(&keyed), !line.starts_with("GET"), "{request}");
        assert_eq!(body_of(&request), body, "{line}");
    }
}

#[test]
fn each_way_a_call_fails_is_its_own_kind() {
    let status = |status: &str| kind_of(answer(status, "", WORDS));
    assert_eq!(status("401 Unauthorized"), Kind::Unauthorized);
    assert_eq!(status("409 Conflict"), Kind::Conflict);
    assert_eq!(status("429 Too Many Requests"), Kind::TooMany);
    assert_eq!(status("500 Oops"), Kind::Server { status: 500 });
    assert_eq!(status("503 Oops"), Kind::Server { status: 503 });
    assert_eq!(status("404 Not Found"), Kind::Refused { status: 404 });
    let version = "foundry-contract: 1\r\n";
    assert!(matches!(
        kind_of(answer("200 OK", version, WORDS)),
        Kind::Unparsed { line: 1, .. }
    ));
    let mut wrong = ticket();
    wrong["closed"] = json!(WORDS);
    assert!(matches!(
        kind_of(answer("200 OK", version, &wrong.to_string())),
        Kind::Unparsed { .. }
    ));
    assert_eq!(
        kind_of(answer("200 OK", "", &ticket().to_string())),
        Kind::OtherVersion
    );
    assert_eq!(
        kind_of(answer(
            "200 OK",
            "foundry-contract: 2\r\n",
            &ticket().to_string()
        )),
        Kind::OtherVersion
    );
}

#[test]
fn a_tracker_that_says_hello_in_another_version_is_told_apart() {
    let server = serve(vec![good(&json!({
        "contract": 2, "name": "T", "person": { "id": "p", "name": "P" }
    }))]);
    let error = to(&server.address).hello().unwrap_err();
    assert_eq!(error.kind, Kind::OtherVersion);
}

#[test]
fn a_tracker_that_never_answers_or_stops_half_way_times_out() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let half = b"HTTP/1.1 200 OK\r\nfoundry-contract: 1\r\ncontent-length: 90\r\n\r\n{\"key\"";
    let server = std::thread::spawn(move || {
        let (mut silent, _) = listener.accept().unwrap();
        read_request(&mut silent);
        let (mut slow, _) = listener.accept().unwrap();
        read_request(&mut slow);
        slow.write_all(half).unwrap();
        (silent, slow)
    });
    for _ in 0..2 {
        let client = Client::with_timeout(
            Address::for_test(&address).unwrap(),
            Token::parse(SECRET).unwrap(),
            Uuid::nil(),
            Duration::from_millis(300),
        );
        assert_eq!(client.ticket("ISS-1").unwrap_err().kind, Kind::TimedOut);
    }
    drop(server.join().unwrap());
}

#[test]
fn a_tracker_that_is_not_there_is_unreachable() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let error = to(&address).ticket("ISS-1").unwrap_err();
    assert!(matches!(error.kind, Kind::Unreachable { .. }), "{error}");
    assert!(!error.to_string().contains("127.0.0.1"), "{error}");
}

#[test]
fn an_answer_past_the_limit_is_refused() {
    let mut large = ticket();
    large["body"] = json!("x".repeat(9 * 1024 * 1024));
    assert_eq!(kind_of(good(&large)), Kind::TooLarge);
}

#[test]
fn a_redirect_is_not_followed_so_the_token_stays_with_its_host() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    other.set_nonblocking(true).unwrap();
    let location = format!("location: http://{}/\r\n", other.local_addr().unwrap());
    for status in ["301 Moved", "302 Found", "307 Temporary", "308 Permanent"] {
        assert!(matches!(
            kind_of(answer(status, &location, "")),
            Kind::Redirected { .. }
        ));
    }
    assert_eq!(
        other.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn an_address_is_https_except_loopback_in_a_test() {
    for good in ["https://t.example", "https://t.example/api/foundry/"] {
        assert!(Address::parse(good).is_ok());
        assert!(Address::for_test(good).is_ok());
    }
    for loopback in [
        "http://127.0.0.1:80",
        "http://[::1]:80/x",
        "http://localhost:9",
    ] {
        assert_eq!(Address::parse(loopback).unwrap_err(), BadAddress::NotHttps);
        assert!(Address::for_test(loopback).is_ok());
    }
    for bad in [
        "http://t.example",
        "http://localhost.example",
        "http://10.0.0.1",
        "ftp://127.0.0.1",
    ] {
        assert_eq!(Address::parse(bad).unwrap_err(), BadAddress::NotHttps);
        assert_eq!(Address::for_test(bad).unwrap_err(), BadAddress::NotHttps);
    }
    for extra in [
        "https://me:pw@t.example",
        "https://t.example?token=1",
        "https://t.example/#x",
    ] {
        assert_eq!(Address::parse(extra).unwrap_err(), BadAddress::Extra);
    }
    assert_eq!(Address::parse("tracker").unwrap_err(), BadAddress::NotAUrl);
}

#[test]
fn a_key_that_would_change_the_path_is_not_sent() {
    let client = to("http://127.0.0.1:9");
    for key in ["", ".", ".."] {
        assert_eq!(client.ticket(key).unwrap_err().kind, Kind::BadPart);
    }
}

#[test]
fn a_token_and_a_tickets_text_do_not_show_in_debug_output() {
    let token = Token::parse(SECRET).unwrap();
    assert!(!format!("{token:?}").contains(SECRET));
    assert!(!format!("{:?}", to("http://127.0.0.1:9")).contains(SECRET));
    let ticket: foundryd::factory::tracker::contract::Ticket =
        serde_json::from_value(ticket()).unwrap();
    assert!(!format!("{ticket:?}").contains(WORDS));
    for bad in ["", "  \n", "two words", "new\nline", "\u{e9}"] {
        assert!(Token::parse(bad).is_err());
    }
}

#[derive(Clone, Default)]
struct Logged(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logged {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn neither_the_token_nor_a_tickets_text_is_logged() {
    use tracing_subscriber::util::SubscriberInitExt;

    let logged = Logged::default();
    let writer = logged.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish()
        .init();
    let board = Board::start().unwrap();
    let client = crate::client(&board);
    let connection = Connection {
        scope: SCOPE.to_owned(),
        take: Take::Everyone,
    };
    client.connect(&connection, &WriteKey::new()).unwrap();
    board.press(SAM, FIRST).unwrap();
    let ticket = client.ticket(FIRST).unwrap();
    let claim = client
        .claim(FIRST, &crate::ask(&ticket), &WriteKey::new())
        .unwrap();
    let words = Words {
        claim: claim.id,
        assignee: client
            .ticket(FIRST)
            .unwrap()
            .assignee_id()
            .map(str::to_owned),
        body: Text::new("a comment nobody may log"),
    };
    client.comment(FIRST, &words, &WriteKey::new()).unwrap();
    client
        .release(
            FIRST,
            &Release {
                claim: words.claim.clone(),
            },
            &WriteKey::new(),
        )
        .unwrap();
    client.comment(FIRST, &words, &WriteKey::new()).unwrap_err();

    tracing::error!("the log is on");
    let logged = String::from_utf8(logged.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("the log is on"));
    for hidden in [
        TOKEN,
        "The first ticket",
        "It works",
        "a comment nobody may log",
    ] {
        assert!(!logged.contains(hidden), "{hidden}\n{logged}");
    }
}

#[test]
fn how_long_a_tracker_asks_to_wait_is_read_from_its_answer() {
    let wait = |headers: &str| {
        let raw = serve(vec![answer("429 Too Many Requests", headers, "")]);
        to(&raw.address).hello().unwrap_err().wait
    };
    assert_eq!(
        wait("retry-after: 7\r\n"),
        Some(std::time::Duration::from_secs(7))
    );
    assert_eq!(wait(""), None);
    assert_eq!(wait("retry-after: Fri, 01 Jan 2100 00:00:00 GMT\r\n"), None);
}
