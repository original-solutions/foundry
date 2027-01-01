use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;

use serde_json::{Value, json};

use super::*;
use crate::github_http::{Http, Reply as GithubReply, Request as GithubRequest, UreqHttp};

const TOKEN: &str = "gho_ReposFixtureToken0123456789abcdef";

const BY_PUSH: &str = "/user/repos?sort=pushed&direction=desc&per_page=100&page=";

struct Said {
    status: u16,
    next: bool,
    body: String,
}

fn said(status: u16, body: impl ToString) -> Said {
    Said {
        status,
        next: false,
        body: body.to_string(),
    }
}

fn message(status: u16, text: &str) -> Said {
    said(status, json!({ "message": text }))
}

type Asked = Arc<Mutex<Vec<(String, String)>>>;

struct Github {
    base: String,
    asked: Asked,
}

impl Github {
    fn that(answer: impl Fn(&str) -> Said + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked = Asked::default();
        let (heard, own) = (asked.clone(), base.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(&stream).lines().map(Result::unwrap);
                let path = lines.next().unwrap().split(' ').nth(1).unwrap().to_owned();
                let bearer = lines
                    .take_while(|line| !line.is_empty())
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .starts_with("authorization: bearer ")
                            .then(|| line["authorization: bearer ".len()..].to_owned())
                    })
                    .unwrap_or_default();
                let said = answer(&path);
                heard.lock().unwrap().push((path, bearer));
                let link = if said.next {
                    format!("link: <{own}/user/repos?page=9>; rel=\"next\"\r\n")
                } else {
                    String::new()
                };
                write!(
                    stream,
                    "HTTP/1.1 {} Said\r\n{link}content-length: {}\r\nconnection: close\r\n\r\n{}",
                    said.status,
                    said.body.len(),
                    said.body
                )
                .unwrap();
            }
        });
        Self { base, asked }
    }

    async fn daemon(&self) -> Daemon {
        holding(Arc::new(UreqHttp::at(&self.base))).await
    }

    fn paths(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        for (path, bearer) in asked.iter() {
            assert_eq!(bearer, TOKEN, "{path}");
        }
        asked.iter().map(|(path, _)| path.clone()).collect()
    }
}

struct Down(&'static str);

impl Http for Down {
    fn send(&self, _: &GithubRequest) -> Result<GithubReply, String> {
        Err(self.0.into())
    }

    fn api(&self) -> &str {
        "http://github.test"
    }
}

async fn holding(github: Arc<dyn Http>) -> Daemon {
    let daemon = Daemon::with_github(github).await;
    daemon.secrets.set("github:Octo-Cat", TOKEN).unwrap();
    daemon
}

fn repo(name: &str, archived: bool, push: bool) -> Value {
    json!({
        "name": name,
        "full_name": format!("acme/{name}"),
        "owner": {"login": "acme", "id": 7},
        "default_branch": "trunk",
        "private": name == "shop",
        "pushed_at": "2027-01-01T00:00:00Z",
        "archived": archived,
        "permissions": {"admin": false, "push": push, "pull": true},
    })
}

async fn repos(daemon: &Daemon, body: Value) -> Reply {
    daemon
        .call("POST", &daemon.store_path("github/repos"), Some(body))
        .await
}

async fn config(daemon: &Daemon) -> Value {
    let reply = daemon
        .call(
            "POST",
            &daemon.store_path("github/repo-config"),
            Some(json!({"login": "octo-cat", "owner": "acme", "name": "shop"})),
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    reply.json()
}

fn file(text: impl AsRef<[u8]>) -> Said {
    let wrapped = crate::base64::encode(text.as_ref())
        .as_bytes()
        .chunks(60)
        .map(|line| format!("{}\n", std::str::from_utf8(line).unwrap()))
        .collect::<String>();
    said(
        200,
        json!({"type": "file", "encoding": "base64", "content": wrapped}),
    )
}

fn shop(
    branch: &'static str,
    contents: impl Fn() -> Said + Send + 'static,
    commits: impl Fn() -> Said + Send + 'static,
) -> Github {
    Github::that(move |path| {
        if path == "/repos/acme/shop" {
            said(200, json!({ "default_branch": branch }))
        } else if path.starts_with("/repos/acme/shop/contents/.dw/config.yml?ref=") {
            contents()
        } else if path.starts_with("/repos/acme/shop/commits?") {
            commits()
        } else {
            panic!("nothing asks GitHub for {path}")
        }
    })
}

fn no_file() -> Said {
    message(404, "Not Found")
}

fn commits() -> Said {
    said(200, json!([{"sha": "abc"}]))
}

#[tokio::test]
async fn walking_next_gives_every_repo_the_login_can_push_to_in_githubs_order() {
    let github = Github::that(|path| match path.strip_prefix(BY_PUSH) {
        Some("1") => Said {
            next: true,
            ..said(
                200,
                json!([
                    repo("shop", false, true),
                    repo("old", true, true),
                    repo("api", false, true),
                ]),
            )
        },
        Some("2") => said(
            200,
            json!([repo("read-only", false, false), repo("web", false, true)]),
        ),
        _ => panic!("nothing asks GitHub for {path}"),
    });
    let daemon = github.daemon().await;

    let (mut page, mut names) = (json!(1), Vec::new());
    while !page.is_null() {
        let reply = repos(&daemon, json!({"login": "octo-cat", "page": page})).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let answer = reply.json();
        assert_eq!(keys_of(&answer), ["next", "repos"]);
        if page == 1 {
            assert_eq!(
                answer["repos"][0],
                json!({
                    "owner": "acme",
                    "name": "shop",
                    "default_branch": "trunk",
                    "private": true,
                    "pushed_at": "2027-01-01T00:00:00Z",
                })
            );
            assert_eq!(answer["repos"][1]["private"], false);
            assert_eq!(answer["next"], 2);
        }
        for repo in answer["repos"].as_array().unwrap() {
            names.push(repo["name"].as_str().unwrap().to_owned());
        }
        page = answer["next"].clone();
    }

    assert_eq!(names, ["shop", "api", "web"]);
    assert_eq!(
        github.paths(),
        [format!("{BY_PUSH}1"), format!("{BY_PUSH}2")]
    );
}

#[tokio::test]
async fn a_page_with_every_repo_filtered_out_still_gives_its_next() {
    let github = Github::that(|_| Said {
        next: true,
        ..said(
            200,
            json!([repo("old", true, true), repo("read-only", false, false)]),
        )
    });
    let daemon = github.daemon().await;
    let reply = repos(&daemon, json!({"login": "octo-cat", "page": 4})).await;
    assert_eq!(reply.json(), json!({"repos": [], "next": 5}));
}

#[tokio::test]
async fn a_repo_never_pushed_to_or_with_no_permissions_does_not_fail_the_page() {
    let github = Github::that(|_| {
        let mut never = repo("new", false, true);
        never["pushed_at"] = Value::Null;
        let mut unsaid = repo("unsaid", false, true);
        unsaid.as_object_mut().unwrap().remove("permissions");
        said(200, json!([never, unsaid]))
    });
    let daemon = github.daemon().await;
    let answer = repos(&daemon, json!({"login": "OCTO-CAT", "page": 1}))
        .await
        .json();
    assert_eq!(answer["repos"].as_array().unwrap().len(), 1);
    assert_eq!(answer["repos"][0]["name"], "new");
    assert_eq!(answer["repos"][0]["pushed_at"], Value::Null);
    assert_eq!(answer["next"], Value::Null);
}

#[tokio::test]
async fn a_login_not_held_or_a_request_that_names_nothing_is_a_422_and_asks_github_nothing() {
    let github = Github::that(|path| panic!("nothing asks GitHub for {path}"));
    let daemon = github.daemon().await;
    for (suffix, body) in [
        ("repos", json!({"login": "someone", "page": 1})),
        ("repos", json!({"login": "not a login", "page": 1})),
        ("repos", json!({"login": "octo-cat", "page": 0})),
        ("repos", json!({"page": 1})),
        (
            "repo-config",
            json!({"login": "someone", "owner": "acme", "name": "shop"}),
        ),
        (
            "repo-config",
            json!({"login": "octo-cat", "owner": "a/b", "name": "shop"}),
        ),
        (
            "repo-config",
            json!({"login": "octo-cat", "owner": "acme", "name": ".."}),
        ),
        (
            "repo-config",
            json!({"login": "octo-cat", "owner": "acme", "name": "shop?x=1"}),
        ),
        ("repo-config", json!({"login": "octo-cat"})),
    ] {
        let path = daemon.store_path(&format!("github/{suffix}"));
        let reply = daemon.call("POST", &path, Some(body.clone())).await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{}", reply.body);
    }
    assert!(github.paths().is_empty());
}

#[tokio::test]
async fn a_carried_call_naming_another_machine_is_misdirected() {
    let daemon = holding(Arc::new(Down("unused"))).await;
    let other = uuid::Uuid::new_v4();
    for suffix in ["repos", "repo-config"] {
        let reply = daemon
            .settings(
                &format!("/api/machines/{other}/github/{suffix}"),
                r#"{"login":"octo-cat","owner":"acme","name":"shop"}"#,
                true,
            )
            .await;
        assert_eq!(reply.status, 421, "{}", reply.body);
    }
}

#[tokio::test]
async fn a_list_that_fails_is_a_502_that_says_which_failure_it_was() {
    for (status, text, says) in [
        (401, "Bad credentials", "refused the token"),
        (403, "Resource not accessible", "refused the token"),
        (403, "API rate limit exceeded for user", "rate limited"),
        (
            403,
            "You have exceeded a secondary RATE LIMIT",
            "rate limited",
        ),
        (429, "Too many requests", "rate limited"),
        (500, "Server Error", "could not be reached"),
        (200, "not a list", "could not be reached"),
    ] {
        let daemon = Github::that(move |_| message(status, text)).daemon().await;
        let reply = repos(&daemon, json!({"login": "octo-cat", "page": 1})).await;
        assert_eq!(reply.status, 502, "{status} {text}: {}", reply.body);
        let why = reply.json()["error"].as_str().unwrap().to_owned();
        for other in ["refused the token", "rate limited", "could not be reached"] {
            assert_eq!(why.contains(other), other == says, "{status} {text}: {why}");
        }
    }
    let daemon = holding(Arc::new(Down("timeout: global"))).await;
    let reply = repos(&daemon, json!({"login": "octo-cat", "page": 1})).await;
    assert_eq!(reply.status, 502);
    assert!(
        reply.body.contains("could not be reached"),
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn a_rate_limit_told_on_a_page_that_is_not_json_is_still_a_rate_limit() {
    let page = "<html><body>API Rate Limit exceeded</body></html>";
    let daemon = Github::that(move |_| said(403, page)).daemon().await;
    let reply = repos(&daemon, json!({"login": "octo-cat", "page": 1})).await;
    assert_eq!(reply.status, 502, "{}", reply.body);
    let why = reply.json()["error"].as_str().unwrap().to_owned();
    assert!(why.contains("rate limited"), "{why}");
}

#[tokio::test]
async fn a_token_github_echoes_back_is_in_no_answer_and_no_log_line() {
    let logged = Logged::everywhere();
    for status in [200, 401, 403, 404, 429, 500] {
        let daemon = Github::that(move |_| message(status, &format!("no: {TOKEN}")))
            .daemon()
            .await;
        let list = repos(&daemon, json!({"login": "octo-cat", "page": 1})).await;
        assert_eq!(list.status, 502, "{status}: {}", list.body);
        let config = config(&daemon).await;
        assert_eq!(config, json!({"state": "unknown"}), "{status}");
        for answer in [list.body, config.to_string()] {
            assert!(!answer.contains(TOKEN), "{status}: {answer}");
        }
    }
    let log = logged.text();
    assert!(log.contains("GitHub"), "nothing was logged");
    assert!(!log.contains(TOKEN), "the log holds the token");
}

#[tokio::test]
async fn a_config_with_a_factory_key_is_present_even_when_it_does_not_load() {
    for text in [
        "factory:\n  gate: [\"true\"]\n",
        "factory: 7\n",
        "models: {}\nfactory:\n",
    ] {
        let github = shop("main", move || file(text), commits);
        assert_eq!(
            config(&github.daemon().await).await,
            json!({"state": "present", "default_branch": "main"}),
            "{text}"
        );
    }
}

#[tokio::test]
async fn no_file_or_no_factory_key_is_absent_and_gives_the_setup_task() {
    let none = shop("main", no_file, commits);
    let answer = config(&none.daemon().await).await;
    assert_eq!(answer["state"], "absent");
    assert_eq!(answer["default_branch"], "main");
    assert_eq!(
        none.paths(),
        [
            "/repos/acme/shop",
            "/repos/acme/shop/contents/.dw/config.yml?ref=main",
            "/repos/acme/shop/commits?sha=main&per_page=1",
        ]
    );
    for text in ["", "# nothing yet\n", "models: {}\n", "- a\n"] {
        let github = shop("main", move || file(text), commits);
        let same = config(&github.daemon().await).await;
        assert_eq!(same, answer, "{text}");
    }
}

#[tokio::test]
async fn the_setup_task_names_the_login_the_branch_and_the_sessions_own_foundryd() {
    let github = shop("release/2.x", no_file, commits);
    let answer = config(&github.daemon().await).await;
    let task = answer["setup_task"].as_str().unwrap();
    assert!(
        task.contains(
            r#"`"$FOUNDRY_BIN" factory init --login octo-cat --base release/2.x --gate '<test command>'`"#
        ),
        "{task}"
    );
    assert!(
        task.contains(r#"run `"$FOUNDRY_BIN" factory check`"#),
        "{task}"
    );
    for left in ["<foundryd>", "<login>", "<branch>"] {
        assert!(!task.contains(left), "{task}");
    }

    let odd = shop("it's;$x", no_file, commits);
    let answer = config(&odd.daemon().await).await;
    assert_eq!(answer["default_branch"], "it's;$x");
    let task = answer["setup_task"].as_str().unwrap();
    assert!(task.contains(r"--base 'it'\''s;$x' --gate"), "{task}");
    assert_eq!(
        odd.paths()[1],
        "/repos/acme/shop/contents/.dw/config.yml?ref=it%27s%3B%24x"
    );
}

#[tokio::test]
async fn a_repo_with_no_commits_is_empty() {
    let github = shop(
        "main",
        || message(404, "This repository is empty."),
        || message(409, "Git Repository is empty."),
    );
    assert_eq!(
        config(&github.daemon().await).await,
        json!({"state": "empty"})
    );
}

#[tokio::test]
async fn every_other_answer_is_unknown_and_never_absent() {
    let not_files: [fn() -> Said; 9] = [
        || message(401, "Bad credentials"),
        || message(403, "API rate limit exceeded"),
        || message(429, "slow down"),
        || message(500, "Server Error"),
        || said(200, "not json"),
        || said(200, json!([{"type": "file", "name": "a"}])),
        || {
            said(
                200,
                json!({"type": "file", "encoding": "none", "content": ""}),
            )
        },
        || file("factory: [unclosed"),
        || file([0xff, 0xfe, 0x00]),
    ];
    for (n, contents) in not_files.into_iter().enumerate() {
        let github = shop("main", contents, commits);
        assert_eq!(
            config(&github.daemon().await).await,
            json!({"state": "unknown"}),
            "contents {n}"
        );
    }
    let not_sure: [fn() -> Said; 6] = [
        || message(401, "Bad credentials"),
        || message(403, "API rate limit exceeded"),
        || message(404, "Not Found"),
        || message(409, "Conflict"),
        || message(500, "Server Error"),
        || said(200, json!([])),
    ];
    for (n, commits) in not_sure.into_iter().enumerate() {
        let github = shop("main", no_file, commits);
        assert_eq!(
            config(&github.daemon().await).await,
            json!({"state": "unknown"}),
            "commits {n}"
        );
    }
    for status in [401, 403, 404, 429, 500] {
        let github = Github::that(move |_| message(status, "no"));
        assert_eq!(
            config(&github.daemon().await).await,
            json!({"state": "unknown"}),
            "repo {status}"
        );
    }
    let daemon = holding(Arc::new(Down("timeout: global"))).await;
    assert_eq!(config(&daemon).await, json!({"state": "unknown"}));
}

#[tokio::test]
async fn the_setup_task_reads_word_for_word_as_the_spec_has_it() {
    let github = shop("trunk", no_file, commits);
    let answer = config(&github.daemon().await).await;
    assert_eq!(
        answer["setup_task"],
        r#"Set this repo up for Foundry's factory. Find out how its dependencies are installed and how its tests run. Then add a `factory` block to `.dw/config.yml`, starting from what `"$FOUNDRY_BIN" factory init --login octo-cat --base trunk --gate '<test command>'` prints, with the install commands under `provision`. Keep anything the file already holds. Run the install and test commands to check they pass, and run `"$FOUNDRY_BIN" factory check`. If you cannot find a test command, ask me. Open a pull request with the change and do not merge it."#
    );
}
