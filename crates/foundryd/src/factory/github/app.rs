#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    use super::*;
    use crate::factory::ledger::format_ts;
    use crate::secrets::{GithubApp, MemorySecrets, Secrets, test_app_pem};

    /// 2026-11-26T10:23:12Z, in Unix epoch milliseconds.
    const NOW: u64 = 1_795_688_592_000;
    const HOUR: u64 = 3_600_000;

    /// A clock that stands where the test puts it.
    #[derive(Clone)]
    struct Wall(Arc<AtomicU64>);
    impl Wall {
        fn at(ms: u64) -> Self {
            Self(Arc::new(AtomicU64::new(ms)))
        }
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
        fn set(&self, ms: u64) {
            self.0.store(ms, Ordering::SeqCst);
        }
        fn clock(&self) -> crate::factory::ledger::WallClock {
            let wall = self.clone();
            Arc::new(move || wall.now())
        }
    }

    type Script = Box<dyn Fn(&str, &str) -> Result<Reply, String> + Send + Sync>;

    /// GitHub as a script: each request is answered by `script`, given `"METHOD path"` and its
    /// bearer, and kept as `"METHOD path"` with its bearer.
    struct FakeGitHub {
        script: Script,
        calls: Mutex<Vec<(String, String)>>,
    }
    impl FakeGitHub {
        fn new(
            script: impl Fn(&str, &str) -> Result<Reply, String> + Send + Sync + 'static,
        ) -> Self {
            Self {
                script: Box::new(script),
                calls: Mutex::default(),
            }
        }
        fn calls(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(call, _)| call.clone())
                .collect()
        }
        fn bearers(&self) -> Vec<String> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .map(|(_, bearer)| bearer.clone())
                .collect()
        }
        fn count(&self, call: &str) -> usize {
            self.calls().iter().filter(|c| *c == call).count()
        }
    }
    impl Http for FakeGitHub {
        fn send(&self, request: &Request) -> Result<Reply, String> {
            let method = match request.method {
                Method::Get => "GET",
                Method::Post => "POST",
            };
            let call = format!("{method} {}", request.path);
            self.calls
                .lock()
                .unwrap()
                .push((call.clone(), request.bearer.clone()));
            (self.script)(&call, &request.bearer)
        }
    }

    fn ok(status: u16, body: &str) -> Result<Reply, String> {
        Ok(Reply {
            status,
            body: body.to_owned(),
        })
    }

    const SLUG: &str = r#"{"id":5972789,"slug":"original-solutions-foundry"}"#;
    const INSTALLATIONS: &str = r#"[
        {"id":11,"account":{"login":"Original-Solutions"},"repository_selection":"all"},
        {"id":12,"account":{"login":"rawphp"},"repository_selection":"selected"}
    ]"#;
    const PAGE_ONE: &str = "GET /app/installations?per_page=100&page=1";
    const MINT_11: &str = "POST /app/installations/11/access_tokens";
    const MINT_12: &str = "POST /app/installations/12/access_tokens";

    /// GitHub with the App installed on original-solutions (all repos) and rawphp (selected:
    /// `rawphp/one` and `rawphp/two`). Each mint answers `ghs_<installation>_<n>`, expiring an
    /// hour after the wall clock's time then.
    fn github(wall: &Wall) -> FakeGitHub {
        let wall = wall.clone();
        let minted = AtomicU64::new(0);
        FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, INSTALLATIONS),
            MINT_11 | MINT_12 => {
                let n = minted.fetch_add(1, Ordering::SeqCst) + 1;
                let id = if call == MINT_11 { 11 } else { 12 };
                let expires = format_ts(wall.now() + HOUR);
                ok(
                    201,
                    &format!(r#"{{"token":"ghs_{id}_{n}","expires_at":"{expires}"}}"#),
                )
            }
            "GET /installation/repositories?per_page=100&page=1" => ok(
                200,
                r#"{"total_count":2,"repositories":[{"full_name":"rawphp/one"},{"full_name":"rawphp/two"}]}"#,
            ),
            other => panic!("unexpected call {other}"),
        })
    }

    fn holding(owners: &[&str]) -> Arc<MemorySecrets> {
        let secrets = MemorySecrets::default();
        for owner in owners {
            secrets
                .set(
                    &format!("github-app:{owner}"),
                    &format!("5972789\n{}", test_app_pem()),
                )
                .unwrap();
        }
        Arc::new(secrets)
    }

    fn minter(secrets: Arc<MemorySecrets>, github: Arc<FakeGitHub>, wall: &Wall) -> AppTokens {
        AppTokens::new(secrets, github, wall.clock())
    }

    /// A JWT's part as bytes: base64url without padding, decoded.
    fn part(text: &str) -> Vec<u8> {
        let mut standard: String = text
            .chars()
            .map(|c| match c {
                '-' => '+',
                '_' => '/',
                c => c,
            })
            .collect();
        while standard.len() % 4 != 0 {
            standard.push('=');
        }
        crate::base64::decode(&standard).unwrap()
    }

    fn key_lines() -> Vec<String> {
        test_app_pem()
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .map(str::to_owned)
            .collect()
    }

    /// Whether `jwt` is signed RS256 by the test key, with its claims at `now_secs`.
    fn assert_signed_at(jwt: &str, now_secs: u64) {
        let app = GithubApp {
            app_id: 5_972_789,
            private_key: test_app_pem(),
        };
        let key = app.key_pair().unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3, "{jwt}");
        let header: serde_json::Value = serde_json::from_slice(&part(parts[0])).unwrap();
        assert_eq!(header, serde_json::json!({"alg": "RS256", "typ": "JWT"}));
        let claims: serde_json::Value = serde_json::from_slice(&part(parts[1])).unwrap();
        assert_eq!(
            claims,
            serde_json::json!({"iat": now_secs - 60, "exp": now_secs + 540, "iss": 5_972_789})
        );
        let signed = format!("{}.{}", parts[0], parts[1]);
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public().as_ref())
            .verify(signed.as_bytes(), &part(parts[2]))
            .expect("signed by the App's key");
    }

    #[test]
    fn a_jwt_is_signed_rs256_with_the_key_and_claims_iat_exp_and_iss() {
        let app = GithubApp {
            app_id: 5_972_789,
            private_key: test_app_pem(),
        };
        let key = app.key_pair().unwrap();
        let jwt = jwt(&key, app.app_id, NOW / 1000).unwrap();
        assert_signed_at(&jwt, NOW / 1000);
    }

    #[test]
    fn a_token_is_minted_by_reading_the_app_its_installations_and_posting_for_a_token() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let token = tokens.token("original-solutions").unwrap();
        assert_eq!(token.token, "ghs_11_1");
        assert_eq!(token.expires_at, NOW + HOUR);
        assert_eq!(token.bot, "original-solutions-foundry[bot]");
        assert_eq!(token.installation, 11);
        assert_eq!(github.calls(), ["GET /app", PAGE_ONE, MINT_11]);
        for bearer in github.bearers() {
            assert_signed_at(&bearer, NOW / 1000);
        }
    }

    #[test]
    fn the_installation_is_found_by_its_accounts_login_whatever_its_case() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["ORIGINAL-solutions"]), github, &wall);
        assert_eq!(tokens.token("ORIGINAL-solutions").unwrap().installation, 11);
    }

    #[test]
    fn a_token_is_reused_until_five_minutes_before_it_expires_then_minted_again() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let first = tokens.token("original-solutions").unwrap();
        let renew_at = first.expires_at - 5 * 60 * 1000;

        wall.set(renew_at - 1);
        let again = tokens.token("original-solutions").unwrap();
        assert_eq!(again.token, first.token);
        assert_eq!(github.count(MINT_11), 1);

        wall.set(renew_at);
        let renewed = tokens.token("original-solutions").unwrap();
        assert_eq!(renewed.token, "ghs_11_2");
        assert_eq!(renewed.expires_at, renew_at + HOUR);
        assert_eq!(github.count(MINT_11), 2);
        // The App's slug is read once.
        assert_eq!(github.count("GET /app"), 1);
    }

    #[test]
    fn a_second_owner_is_minted_apart_and_each_keeps_its_own_token() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(
            holding(&["original-solutions", "rawphp"]),
            github.clone(),
            &wall,
        );
        let first = tokens.token("original-solutions").unwrap();
        let second = tokens.token("rawphp").unwrap();
        assert_eq!(second.installation, 12);
        assert_ne!(first.token, second.token);
        assert_eq!(
            tokens.token("original-solutions").unwrap().token,
            first.token
        );
        assert_eq!(tokens.token("rawphp").unwrap().token, second.token);
        assert_eq!(github.count(MINT_11), 1);
        assert_eq!(github.count(MINT_12), 1);
    }

    #[test]
    fn minting_writes_nothing_to_the_secret_store() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = holding(&["original-solutions"]);
        let before: BTreeMap<String, String> = secrets.entries().unwrap();
        let tokens = minter(secrets.clone(), github, &wall);
        tokens.token("original-solutions").unwrap();
        assert_eq!(secrets.entries().unwrap(), before);
    }

    #[test]
    fn an_installation_on_all_repos_reaches_any_repo_of_its_owner_without_listing() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        assert!(tokens.reaches("original-solutions/foundry").unwrap());
        assert!(tokens.reaches("Original-Solutions/anything").unwrap());
        assert_eq!(github.calls(), ["GET /app", PAGE_ONE, MINT_11]);
    }

    #[test]
    fn a_selected_installation_reaches_only_the_repos_it_lists() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        assert!(tokens.reaches("rawphp/one").unwrap());
        assert!(tokens.reaches("RawPHP/Two").unwrap());
        assert!(!tokens.reaches("rawphp/three").unwrap());
        // The listing is read with the installation's token, not the App's JWT.
        let calls = github.calls.lock().unwrap().clone();
        let listings: Vec<&(String, String)> = calls
            .iter()
            .filter(|(call, _)| call.starts_with("GET /installation/repositories"))
            .collect();
        assert_eq!(listings.len(), 3);
        assert!(listings.iter().all(|(_, bearer)| bearer == "ghs_12_1"));
    }

    #[test]
    fn a_selected_installation_is_listed_page_by_page() {
        let wall = Wall::at(NOW);
        let page = |from: usize, to: usize| {
            let names: Vec<String> = (from..to)
                .map(|n| format!(r#"{{"full_name":"rawphp/repo-{n}"}}"#))
                .collect();
            format!(
                r#"{{"total_count":150,"repositories":[{}]}}"#,
                names.join(",")
            )
        };
        let (first, second) = (page(0, 100), page(100, 150));
        let wall_then = wall.clone();
        let github = Arc::new(FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, INSTALLATIONS),
            MINT_12 => ok(
                201,
                &format!(
                    r#"{{"token":"ghs_12","expires_at":"{}"}}"#,
                    format_ts(wall_then.now() + HOUR)
                ),
            ),
            "GET /installation/repositories?per_page=100&page=1" => ok(200, &first),
            "GET /installation/repositories?per_page=100&page=2" => ok(200, &second),
            other => panic!("unexpected call {other}"),
        }));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        assert!(tokens.reaches("rawphp/repo-140").unwrap());
        assert!(!tokens.reaches("rawphp/repo-150").unwrap());
        assert_eq!(
            github.count("GET /installation/repositories?per_page=100&page=3"),
            0
        );
    }

    #[test]
    fn installations_are_listed_page_by_page() {
        let wall = Wall::at(NOW);
        let others: Vec<String> = (0..100)
            .map(|n| {
                format!(
                    r#"{{"id":{},"account":{{"login":"other-{n}"}},"repository_selection":"all"}}"#,
                    1000 + n
                )
            })
            .collect();
        let first = format!("[{}]", others.join(","));
        let wall_then = wall.clone();
        let github = Arc::new(FakeGitHub::new(move |call, _| match call {
            "GET /app" => ok(200, SLUG),
            PAGE_ONE => ok(200, &first),
            "GET /app/installations?per_page=100&page=2" => ok(200, INSTALLATIONS),
            MINT_12 => ok(
                201,
                &format!(
                    r#"{{"token":"ghs_12","expires_at":"{}"}}"#,
                    format_ts(wall_then.now() + HOUR)
                ),
            ),
            other => panic!("unexpected call {other}"),
        }));
        let tokens = minter(holding(&["rawphp"]), github, &wall);
        assert_eq!(tokens.token("rawphp").unwrap().installation, 12);
    }

    /// The text and the debug form of `error` name `owner` and hold no secret.
    fn names_only(error: &MintError, owner: &str, planted: &[&str]) {
        let text = error.to_string();
        let debug = format!("{error:?}");
        for shown in [&text, &debug] {
            assert!(shown.contains(owner), "{shown}");
            for secret in planted {
                assert!(!shown.contains(secret), "{secret} in {shown}");
            }
            for line in key_lines() {
                assert!(!shown.contains(&line[..16]), "{shown}");
            }
            assert!(!shown.contains("eyJ"), "a JWT in {shown}");
        }
    }

    #[test]
    fn no_app_held_is_its_own_failure_and_calls_nothing() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["rawphp"]), github.clone(), &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::NoApp { .. }), "{error}");
        names_only(&error, "acme", &[]);
        assert!(matches!(
            tokens.token("bad/name").unwrap_err(),
            MintError::NoApp { .. }
        ));
        assert!(github.calls().is_empty());
    }

    #[test]
    fn a_key_that_does_not_load_is_its_own_failure_and_calls_nothing() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = MemorySecrets::default();
        let broken = test_app_pem().replacen(&key_lines()[4], "", 1);
        secrets
            .set("github-app:acme", &format!("5972789\n{broken}"))
            .unwrap();
        let tokens = minter(Arc::new(secrets), github.clone(), &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::KeyRefused { .. }), "{error}");
        names_only(&error, "acme", &[]);
        assert!(github.calls().is_empty());
    }

    #[test]
    fn a_store_that_cannot_be_read_is_a_failure_naming_the_owner() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let secrets = MemorySecrets::default();
        secrets
            .set("github-app:acme", "not-digits\nthe-key-itself")
            .unwrap();
        let tokens = minter(Arc::new(secrets), github, &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::Store { .. }), "{error}");
        names_only(&error, "acme", &["the-key-itself", "not-digits"]);
    }

    #[test]
    fn no_installation_for_the_owner_is_its_own_failure() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["acme"]), github.clone(), &wall);
        let error = tokens.token("acme").unwrap_err();
        assert!(matches!(error, MintError::NoInstallation { .. }), "{error}");
        names_only(&error, "acme", &[]);
        assert_eq!(github.count(MINT_11) + github.count(MINT_12), 0);
    }

    #[test]
    fn a_refusal_by_github_gives_its_status_code_only() {
        let planted = "ghs_planted_token_0123456789";
        for refused in ["GET /app", PAGE_ONE, MINT_11] {
            let wall = Wall::at(NOW);
            let fine = github(&wall);
            let github = Arc::new(FakeGitHub::new(move |call, bearer| {
                if call == refused {
                    // GitHub's body is never read into the error, even when it echoes a secret.
                    ok(401, &format!(r#"{{"message":"bad {bearer} {planted}"}}"#))
                } else {
                    (fine.script)(call, bearer)
                }
            }));
            let tokens = minter(holding(&["original-solutions"]), github, &wall);
            let error = tokens.token("original-solutions").unwrap_err();
            assert!(
                matches!(error, MintError::Refused { status: 401, .. }),
                "{refused}: {error}"
            );
            assert!(error.to_string().contains("401"), "{error}");
            names_only(&error, "original-solutions", &[planted]);
        }
    }

    #[test]
    fn a_refused_listing_of_a_selected_installation_gives_its_status_code() {
        let planted = "ghs_planted_token_0123456789";
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if call.starts_with("GET /installation/repositories") {
                ok(403, &format!(r#"{{"message":"{bearer} {planted}"}}"#))
            } else {
                (fine.script)(call, bearer)
            }
        }));
        let tokens = minter(holding(&["rawphp"]), github, &wall);
        let error = tokens.reaches("rawphp/one").unwrap_err();
        assert!(
            matches!(error, MintError::Refused { status: 403, .. }),
            "{error}"
        );
        names_only(&error, "rawphp", &[planted, "ghs_12_1"]);
    }

    #[test]
    fn a_network_failure_is_its_own_failure() {
        let wall = Wall::at(NOW);
        let github = Arc::new(FakeGitHub::new(|_, _| Err("the connection failed".into())));
        let tokens = minter(holding(&["original-solutions"]), github, &wall);
        let error = tokens.token("original-solutions").unwrap_err();
        assert!(matches!(error, MintError::Network { .. }), "{error}");
        assert!(
            error.to_string().contains("the connection failed"),
            "{error}"
        );
        names_only(&error, "original-solutions", &[]);
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_a_failure_that_quotes_none_of_it() {
        let planted = "ghs_planted_token_0123456789";
        for broken in ["GET /app", PAGE_ONE, MINT_11] {
            let wall = Wall::at(NOW);
            let fine = github(&wall);
            let github = Arc::new(FakeGitHub::new(move |call, bearer| {
                if call == broken {
                    ok(
                        200,
                        &format!(r#"{{"token":"{planted}","expires_at":"soon"}}"#),
                    )
                } else {
                    (fine.script)(call, bearer)
                }
            }));
            let tokens = minter(holding(&["original-solutions"]), github, &wall);
            let error = tokens.token("original-solutions").unwrap_err();
            assert!(
                matches!(error, MintError::Answer { .. }),
                "{broken}: {error}"
            );
            names_only(&error, "original-solutions", &[planted]);
        }
    }

    #[test]
    fn a_failed_mint_keeps_nothing_and_the_next_call_tries_again() {
        let wall = Wall::at(NOW);
        let fine = github(&wall);
        let refuse = Arc::new(AtomicU64::new(1));
        let refusing = refuse.clone();
        let github = Arc::new(FakeGitHub::new(move |call, bearer| {
            if call == MINT_11 && refusing.load(Ordering::SeqCst) == 1 {
                ok(502, "{}")
            } else {
                (fine.script)(call, bearer)
            }
        }));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        assert!(tokens.token("original-solutions").is_err());
        refuse.store(0, Ordering::SeqCst);
        assert_eq!(
            tokens.token("original-solutions").unwrap().token,
            "ghs_11_1"
        );
        assert_eq!(github.count(MINT_11), 2);
    }

    #[test]
    fn the_debug_forms_hold_no_token_jwt_or_key() {
        let wall = Wall::at(NOW);
        let github = Arc::new(github(&wall));
        let tokens = minter(holding(&["original-solutions"]), github.clone(), &wall);
        let token = tokens.token("original-solutions").unwrap();
        let jwt = github.bearers()[0].clone();
        let request = Request {
            method: Method::Get,
            path: "/app".into(),
            bearer: jwt.clone(),
        };
        for debug in [
            format!("{token:?}"),
            format!("{tokens:?}"),
            format!("{request:?}"),
        ] {
            assert!(!debug.contains("ghs_11_1"), "{debug}");
            assert!(!debug.contains(&jwt), "{debug}");
            for line in key_lines() {
                assert!(!debug.contains(&line[..16]), "{debug}");
            }
        }
        assert!(format!("{token:?}").contains("original-solutions-foundry[bot]"));
    }

    /// One HTTP request read off a socket: its request line and headers, lower-cased names.
    fn read_request(stream: &std::net::TcpStream) -> (String, Vec<(String, String)>) {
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
        (line.trim_end().to_owned(), headers)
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
            })
            .unwrap();
        assert_eq!(missing.status, 404);
        let seen = server.join().unwrap();
        assert_eq!(
            seen[0].0,
            "POST /app/installations/11/access_tokens HTTP/1.1"
        );
        assert_eq!(seen[1].0, "GET /app HTTP/1.1");
        for ((_, headers), bearer) in seen.iter().zip(["the-jwt", "the-token"]) {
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
    }

    #[test]
    fn the_http_client_says_why_github_could_not_be_reached_and_no_bearer() {
        // A port nothing listens on: bound, then let go.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let reason = UreqHttp::at(&base)
            .send(&Request {
                method: Method::Get,
                path: "/app".into(),
                bearer: "the-jwt-0123456789".into(),
            })
            .unwrap_err();
        assert!(!reason.is_empty());
        assert!(!reason.contains("the-jwt-0123456789"), "{reason}");
    }

    #[test]
    fn the_daemons_minter_calls_githubs_api() {
        assert_eq!(API, "https://api.github.com");
        assert_eq!(RENEW_BEFORE, std::time::Duration::from_secs(300));
    }
}
