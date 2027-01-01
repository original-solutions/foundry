use std::time::Duration;

pub const API: &str = "https://api.github.com";

const ACCEPT: &str = "application/vnd.github+json";

const API_VERSION: &str = "2022-11-28";

const ANSWER_WITHIN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
}

pub struct Request {
    pub method: Method,
    pub path: String,
    pub bearer: String,
    pub body: Option<String>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("bearer", &"[hidden]")
            .field("body", &self.body)
            .finish()
    }
}

pub struct Reply {
    pub status: u16,
    pub body: String,
    pub more: bool,
}

impl Reply {
    pub fn rate_limited(&self) -> bool {
        self.status == 429
            || (self.status == 403 && self.body.to_ascii_lowercase().contains("rate limit"))
    }
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .finish()
    }
}

pub trait Http: Send + Sync {
    fn send(&self, request: &Request) -> Result<Reply, String>;

    fn api(&self) -> &str;
}

pub struct UreqHttp {
    base: String,
    agent: ureq::Agent,
}

impl UreqHttp {
    pub fn github() -> Self {
        Self::at(API)
    }

    pub fn at(base: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(ANSWER_WITHIN))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            base: base.trim_end_matches('/').to_owned(),
            agent,
        }
    }
}

impl std::fmt::Debug for UreqHttp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UreqHttp")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl Http for UreqHttp {
    fn send(&self, request: &Request) -> Result<Reply, String> {
        let url = format!("{}{}", self.base, request.path);
        let bearer = format!("Bearer {}", request.bearer);
        let answer = match request.method {
            Method::Get => with_headers(self.agent.get(&url), &bearer).call(),
            Method::Post => match &request.body {
                Some(body) => with_headers(self.agent.post(&url), &bearer)
                    .header("Content-Type", "application/json")
                    .send(body.as_str()),
                None => with_headers(self.agent.post(&url), &bearer).send_empty(),
            },
        };
        let why = |error: ureq::Error| {
            let text = error.to_string();
            if request.bearer.is_empty() {
                text
            } else {
                text.replace(&request.bearer, "***")
            }
        };
        let mut response = answer.map_err(why)?;
        let status = response.status().as_u16();
        let more = names_a_next_page(response.headers());
        let body = response.body_mut().read_to_string().map_err(why)?;
        Ok(Reply { status, body, more })
    }

    fn api(&self) -> &str {
        &self.base
    }
}

fn names_a_next_page(headers: &ureq::http::HeaderMap) -> bool {
    headers
        .get_all("link")
        .iter()
        .filter_map(|link| link.to_str().ok())
        .any(|link| link.contains(r#"rel="next""#))
}

fn with_headers<B>(request: ureq::RequestBuilder<B>, bearer: &str) -> ureq::RequestBuilder<B> {
    request
        .header("Authorization", bearer)
        .header("Accept", ACCEPT)
        .header("X-GitHub-Api-Version", API_VERSION)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read as _, Write as _};
    use std::net::TcpListener;

    use super::*;

    fn read_request(stream: &std::net::TcpStream) -> (String, Vec<(String, String)>, String) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut headers = Vec::new();
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).unwrap();
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap();
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        let length = headers
            .iter()
            .find(|(name, _)| name == "content-length")
            .map_or(0, |(_, value)| value.parse().unwrap());
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        (
            line.trim_end().to_owned(),
            headers,
            String::from_utf8(body).unwrap(),
        )
    }

    #[test]
    fn the_http_client_sends_the_bearer_and_githubs_headers_and_gives_any_status() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for answer in ["201 Created", "404 Not Found"] {
                let (mut stream, _) = listener.accept().unwrap();
                seen.push(read_request(&stream));
                let body = r#"{"ok":true}"#;
                write!(
                    stream,
                    "HTTP/1.1 {answer}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
            seen
        });
        let http = UreqHttp::at(&base);
        let posted = http
            .send(&Request {
                method: Method::Post,
                path: "/app/installations/11/access_tokens".into(),
                bearer: "the-jwt".into(),
                body: Some(r#"{"repositories":["foundry"]}"#.into()),
            })
            .unwrap();
        assert_eq!(
            (posted.status, posted.body.as_str()),
            (201, r#"{"ok":true}"#)
        );
        let missing = http
            .send(&Request {
                method: Method::Get,
                path: "/app".into(),
                bearer: "the-token".into(),
                body: None,
            })
            .unwrap();
        assert_eq!(missing.status, 404);
        let seen = server.join().unwrap();
        assert_eq!(
            seen[0].0,
            "POST /app/installations/11/access_tokens HTTP/1.1"
        );
        assert_eq!(seen[1].0, "GET /app HTTP/1.1");
        assert_eq!(seen[0].2, r#"{"repositories":["foundry"]}"#);
        assert_eq!(seen[1].2, "");
        for ((_, headers, _), bearer) in seen.iter().zip(["the-jwt", "the-token"]) {
            let header = |name: &str| {
                headers
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| v.as_str())
            };
            assert_eq!(header("authorization"), Some(&*format!("Bearer {bearer}")));
            assert_eq!(header("accept"), Some("application/vnd.github+json"));
            assert_eq!(header("x-github-api-version"), Some("2022-11-28"));
        }
        let content_type = |at: usize| {
            seen[at]
                .1
                .iter()
                .find(|(n, _)| n == "content-type")
                .map(|(_, v)| v.clone())
        };
        assert_eq!(content_type(0).as_deref(), Some("application/json"));
        assert_eq!(content_type(1), None);
    }

    #[test]
    fn a_reply_has_more_only_when_its_link_header_names_a_next_page() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let links = [
            (
                "link: <https://x.test/r?page=1>; rel=\"prev\", <https://x.test/r?page=3>; rel=\"next\"\r\n",
                true,
            ),
            (
                "link: <https://x.test/r?page=1>; rel=\"prev\", <https://x.test/r?page=1>; rel=\"first\"\r\n",
                false,
            ),
            ("", false),
        ];
        let server = std::thread::spawn(move || {
            for (link, _) in links {
                let (mut stream, _) = listener.accept().unwrap();
                read_request(&stream);
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\n{link}content-length: 2\r\nconnection: close\r\n\r\n[]"
                )
                .unwrap();
            }
        });
        for (link, more) in links {
            let reply = UreqHttp::at(&base)
                .send(&Request {
                    method: Method::Get,
                    path: "/user/repos".into(),
                    bearer: "the-token".into(),
                    body: None,
                })
                .unwrap();
            assert_eq!(reply.more, more, "{link}");
        }
        server.join().unwrap();
    }

    #[test]
    fn the_http_client_says_why_github_could_not_be_reached_and_no_bearer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let reason = UreqHttp::at(&base)
            .send(&Request {
                method: Method::Get,
                path: "/app".into(),
                bearer: "the-jwt-0123456789".into(),
                body: None,
            })
            .unwrap_err();
        assert!(!reason.is_empty());
        assert!(!reason.contains("the-jwt-0123456789"), "{reason}");
    }

    #[test]
    fn a_requests_debug_form_hides_its_bearer_and_a_replys_gives_only_its_bodys_length() {
        let request = Request {
            method: Method::Get,
            path: "/user".into(),
            bearer: "the-token".into(),
            body: None,
        };
        let shown = format!("{request:?}");
        assert!(shown.contains("[hidden]"), "{shown}");
        assert!(!shown.contains("the-token"), "{shown}");
        let reply = Reply {
            status: 201,
            body: "a-minted-token".into(),
            more: false,
        };
        assert_eq!(
            format!("{reply:?}"),
            "Reply { status: 201, body_bytes: 14 }"
        );
    }
}
