use std::fmt;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use url::{Host, Url};
use uuid::Uuid;

use super::contract::{
    CONNECTION_HEADER, CONTRACT, CONTRACT_HEADER, Claim, ClaimAsk, Connection, Hello, People,
    Person, Posted, Release, Report, Scope, Scopes, Ticket, Tickets, WRITE_KEY_HEADER, Words,
};

pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
pub const ANSWER_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the token is empty, or has a character a header cannot carry")]
pub struct BadToken;

impl Token {
    pub fn parse(text: &str) -> Result<Self, BadToken> {
        let text = text.trim();
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(BadToken);
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(hidden)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Address(Url);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BadAddress {
    #[error("the address is not a URL")]
    NotAUrl,
    #[error("the address must start with https://")]
    NotHttps,
    #[error("the address must have no user name, password, query or fragment")]
    Extra,
}

impl Address {
    pub fn parse(text: &str) -> Result<Self, BadAddress> {
        let url = Url::parse(text.trim()).map_err(|_| BadAddress::NotAUrl)?;
        if url.scheme() != "https" {
            return Err(BadAddress::NotHttps);
        }
        Self::checked(url)
    }

    pub fn for_test(text: &str) -> Result<Self, BadAddress> {
        let url = Url::parse(text.trim()).map_err(|_| BadAddress::NotAUrl)?;
        if url.scheme() == "http" && is_loopback(&url) {
            return Self::checked(url);
        }
        Self::parse(text)
    }

    fn checked(url: Url) -> Result<Self, BadAddress> {
        let extra = !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some();
        if extra {
            return Err(BadAddress::Extra);
        }
        Ok(Self(url))
    }

    fn join(&self, parts: &[&str], query: &[(&str, &str)]) -> Option<String> {
        if parts.iter().any(|part| matches!(*part, "" | "." | "..")) {
            return None;
        }
        let mut url = self.0.clone();
        {
            let mut path = url.path_segments_mut().ok()?;
            path.pop_if_empty();
            if parts.is_empty() {
                path.push("");
            }
            path.extend(parts);
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Some(url.into())
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address(hidden)")
    }
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(name)) => name == "localhost",
        None => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteKey(Uuid);

impl WriteKey {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for WriteKey {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for WriteKey {
    fn from(id: Uuid) -> Self {
        Self(id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{call}: {kind}")]
pub struct CallError {
    pub call: &'static str,
    pub kind: Kind,
    pub wait: Option<Duration>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Kind {
    #[error("the tracker did not accept the token (401)")]
    Unauthorized,
    #[error("the ticket is no longer as it was read (409)")]
    Conflict,
    #[error("the tracker asks for fewer calls (429)")]
    TooMany,
    #[error("the tracker failed ({status})")]
    Server { status: u16 },
    #[error("the tracker did not answer in time")]
    TimedOut,
    #[error("the answer is not what the contract says, at line {line}, column {column}")]
    Unparsed { line: usize, column: usize },
    #[error("the answer is larger than {ANSWER_LIMIT} bytes")]
    TooLarge,
    #[error("the tracker answered with a redirect ({status}), which is not followed")]
    Redirected { status: u16 },
    #[error("the answer does not name version {CONTRACT} of the contract")]
    OtherVersion,
    #[error("the tracker refused the call ({status})")]
    Refused { status: u16 },
    #[error("the tracker could not be reached: {reason}")]
    Unreachable { reason: String },
    #[error("a key or an id is empty, or is a path of its own")]
    BadPart,
}

impl Kind {
    pub fn may_pass(&self) -> bool {
        matches!(
            self,
            Self::TooMany | Self::Server { .. } | Self::TimedOut | Self::Unreachable { .. }
        )
    }
}

const UNKNOWN_CALL: Kind = Kind::Server { status: 501 };

pub struct Client {
    agent: ureq::Agent,
    address: Address,
    token: Token,
    connection: Uuid,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("connection", &self.connection)
            .finish_non_exhaustive()
    }
}

struct Call<'a> {
    name: &'static str,
    method: &'static str,
    parts: &'a [&'a str],
    query: &'a [(&'a str, &'a str)],
    key: Option<&'a WriteKey>,
}

impl Call<'_> {
    fn failed(&self, kind: Kind) -> CallError {
        CallError {
            call: self.name,
            kind,
            wait: None,
        }
    }
}

impl Client {
    pub fn new(address: Address, token: Token, connection: Uuid) -> Self {
        Self::with_timeout(address, token, connection, CALL_TIMEOUT)
    }

    pub fn with_timeout(
        address: Address,
        token: Token,
        connection: Uuid,
        timeout: Duration,
    ) -> Self {
        let mut config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(timeout));
        if is_loopback(&address.0) {
            config = config.proxy(None);
        }
        Self {
            agent: config.build().into(),
            address,
            token,
            connection,
        }
    }

    pub fn connection(&self) -> Uuid {
        self.connection
    }

    pub fn hello(&self) -> Result<Hello, CallError> {
        let call = read("GET /", &[], &[]);
        let hello: Hello = self.ask(&call)?;
        if hello.contract != CONTRACT {
            return Err(call.failed(Kind::OtherVersion));
        }
        Ok(hello)
    }

    pub fn scopes(&self) -> Result<Vec<Scope>, CallError> {
        self.ask(&read("GET /scopes", &["scopes"], &[]))
            .map(|answer: Scopes| answer.scopes)
    }

    pub fn people(&self, scope: &str) -> Result<Vec<Person>, CallError> {
        self.ask(&read("GET /people", &["people"], &[("scope", scope)]))
            .map(|answer: People| answer.people)
    }

    pub fn connect(&self, connection: &Connection, key: &WriteKey) -> Result<(), CallError> {
        let call = write("PUT /connection", "PUT", &["connection"], key);
        self.tell(&call, connection)
    }

    pub fn disconnect(&self, key: &WriteKey) -> Result<(), CallError> {
        let call = write("DELETE /connection", "DELETE", &["connection"], key);
        self.send(&call, None).map(|_| ())
    }

    pub fn ready(&self, scope: &str) -> Result<Vec<Ticket>, CallError> {
        self.list("GET /issues?ready=true", scope, "ready")
    }

    pub fn claimed(&self, scope: &str) -> Result<Vec<Ticket>, CallError> {
        self.list("GET /issues?claimed=true", scope, "claimed")
    }

    fn list(&self, name: &'static str, scope: &str, which: &str) -> Result<Vec<Ticket>, CallError> {
        self.ask(&read(
            name,
            &["issues"],
            &[("scope", scope), (which, "true")],
        ))
        .map(|answer: Tickets| answer.issues)
    }

    pub fn ticket(&self, ticket: &str) -> Result<Ticket, CallError> {
        self.ask(&read("GET /issues/{key}", &["issues", ticket], &[]))
    }

    pub fn claim(&self, ticket: &str, ask: &ClaimAsk, key: &WriteKey) -> Result<Claim, CallError> {
        let parts = ["issues", ticket, "claim"];
        let call = write("POST /issues/{key}/claim", "POST", &parts, key);
        self.tell_and_ask(&call, ask)
    }

    pub fn release(
        &self,
        ticket: &str,
        release: &Release,
        key: &WriteKey,
    ) -> Result<(), CallError> {
        let parts = ["issues", ticket, "release"];
        let call = write("POST /issues/{key}/release", "POST", &parts, key);
        self.tell(&call, release)
    }

    pub fn report(&self, ticket: &str, report: &Report, key: &WriteKey) -> Result<(), CallError> {
        let parts = ["issues", ticket, "state"];
        let call = write("POST /issues/{key}/state", "POST", &parts, key);
        self.tell(&call, report)
    }

    pub fn comment(
        &self,
        ticket: &str,
        words: &Words,
        key: &WriteKey,
    ) -> Result<Posted, CallError> {
        let parts = ["issues", ticket, "comments"];
        let call = write("POST /issues/{key}/comments", "POST", &parts, key);
        self.tell_and_ask(&call, words)
    }

    pub fn edit_comment(
        &self,
        ticket: &str,
        comment: &str,
        words: &Words,
        key: &WriteKey,
    ) -> Result<(), CallError> {
        let parts = ["issues", ticket, "comments", comment];
        let call = write("PUT /issues/{key}/comments/{id}", "PUT", &parts, key);
        self.tell(&call, words)
    }

    pub(super) fn try_to_press(&self, ticket: &Ticket, me: &Person) -> Result<(), CallError> {
        let press = serde_json::json!({
            "ready": { "id": Uuid::new_v4(), "by": me, "revision": ticket.revision },
        });
        let button = ["issues", ticket.key.as_str(), "ready"];
        let whole = ["issues", ticket.key.as_str()];
        for (name, method, parts) in [
            ("POST /issues/{key}/ready", "POST", &button[..]),
            ("PUT /issues/{key}", "PUT", &whole[..]),
            ("PATCH /issues/{key}", "PATCH", &whole[..]),
        ] {
            let key = WriteKey::new();
            match self.tell(&write(name, method, parts, &key), &press) {
                Err(error) if error.kind.may_pass() && error.kind != UNKNOWN_CALL => {
                    return Err(error);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn ask<A: DeserializeOwned>(&self, call: &Call<'_>) -> Result<A, CallError> {
        self.parse(call, self.send(call, None)?)
    }

    fn tell(&self, call: &Call<'_>, body: &impl Serialize) -> Result<(), CallError> {
        self.send(call, Some(encoded(body))).map(|_| ())
    }

    fn tell_and_ask<A: DeserializeOwned>(
        &self,
        call: &Call<'_>,
        body: &impl Serialize,
    ) -> Result<A, CallError> {
        self.parse(call, self.send(call, Some(encoded(body)))?)
    }

    fn parse<A: DeserializeOwned>(
        &self,
        call: &Call<'_>,
        mut answer: ureq::http::Response<ureq::Body>,
    ) -> Result<A, CallError> {
        let bytes = answer
            .body_mut()
            .with_config()
            .limit(ANSWER_LIMIT)
            .read_to_vec()
            .map_err(|error| call.failed(transport(&error)))?;
        serde_json::from_slice(&bytes).map_err(|error| {
            call.failed(Kind::Unparsed {
                line: error.line(),
                column: error.column(),
            })
        })
    }

    fn send(
        &self,
        call: &Call<'_>,
        body: Option<Vec<u8>>,
    ) -> Result<ureq::http::Response<ureq::Body>, CallError> {
        let url = self
            .address
            .join(call.parts, call.query)
            .ok_or_else(|| call.failed(Kind::BadPart))?;
        let mut request = ureq::http::Request::builder()
            .method(call.method)
            .uri(url)
            .header("authorization", format!("Bearer {}", self.token.0))
            .header("accept", "application/json")
            .header(CONTRACT_HEADER, CONTRACT)
            .header(CONNECTION_HEADER, self.connection.to_string());
        if let Some(WriteKey(key)) = call.key {
            request = request.header(WRITE_KEY_HEADER, key.to_string());
        }
        let sent = match body {
            Some(body) => request
                .header("content-type", "application/json")
                .body(body)
                .map(|request| self.agent.run(request)),
            None => request.body(()).map(|request| self.agent.run(request)),
        };
        let answer = sent
            .map_err(|_| call.failed(Kind::BadPart))?
            .map_err(|error| call.failed(transport(&error)))?;
        let status = answer.status().as_u16();
        let kind = match status {
            200..=299 => {
                let version = answer.headers().get(CONTRACT_HEADER);
                if version
                    .is_some_and(|version| version.as_bytes() == CONTRACT.to_string().as_bytes())
                {
                    return Ok(answer);
                }
                Kind::OtherVersion
            }
            300..=399 => Kind::Redirected { status },
            401 => Kind::Unauthorized,
            409 => Kind::Conflict,
            429 => Kind::TooMany,
            500..=599 => Kind::Server { status },
            _ => Kind::Refused { status },
        };
        let wait = (kind == Kind::TooMany).then(|| seconds_to_wait(answer.headers()));
        Err(CallError {
            wait: wait.flatten(),
            ..call.failed(kind)
        })
    }
}

fn read<'a>(name: &'static str, parts: &'a [&'a str], query: &'a [(&'a str, &'a str)]) -> Call<'a> {
    Call {
        name,
        method: "GET",
        parts,
        query,
        key: None,
    }
}

fn write<'a>(
    name: &'static str,
    method: &'static str,
    parts: &'a [&'a str],
    key: &'a WriteKey,
) -> Call<'a> {
    Call {
        name,
        method,
        parts,
        query: &[],
        key: Some(key),
    }
}

fn seconds_to_wait(headers: &ureq::http::HeaderMap) -> Option<Duration> {
    let seconds = headers.get("retry-after")?.to_str().ok()?;
    seconds.trim().parse().ok().map(Duration::from_secs)
}

fn encoded(body: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(body).unwrap_or_default()
}

fn transport(error: &ureq::Error) -> Kind {
    let reason = match error {
        ureq::Error::Timeout(_) => return Kind::TimedOut,
        ureq::Error::BodyExceedsLimit(_) => return Kind::TooLarge,
        ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            return Kind::TimedOut;
        }
        ureq::Error::Io(error) => error.kind().to_string(),
        ureq::Error::HostNotFound => "its host was not found".to_owned(),
        ureq::Error::ConnectionFailed => "the connection failed".to_owned(),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => {
            "its TLS certificate or handshake was not accepted".to_owned()
        }
        _ => "the call broke off".to_owned(),
    };
    Kind::Unreachable { reason }
}
