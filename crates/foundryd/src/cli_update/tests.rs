use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;

use super::*;
use crate::test_log::Logged;

const HOUR: Duration = Duration::from_secs(60 * 60);
const ALL: [Provider; 4] = [
    Provider::Claude,
    Provider::Codex,
    Provider::Antigravity,
    Provider::Grok,
];

type Answers = Arc<Mutex<BTreeMap<String, (u16, String)>>>;

struct Vendors {
    url: String,
    answers: Answers,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Vendors {
    async fn new() -> Self {
        let answers = Answers::default();
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let app = Router::new().route(
            "/{cli}",
            get({
                let (answers, asked) = (answers.clone(), asked.clone());
                move |axum::extract::Path(cli): axum::extract::Path<String>| async move {
                    lock(&asked).push(cli.clone());
                    let answer = lock(&answers).get(&cli).cloned();
                    match answer {
                        Some((status, body)) => (StatusCode::from_u16(status).unwrap(), body),
                        None => std::future::pending().await,
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            url,
            answers,
            asked,
        }
    }

    fn say(&self, cli: &str, status: u16, body: &str) {
        lock(&self.answers).insert(cli.to_owned(), (status, body.to_owned()));
    }

    fn codex(&self, version: &str) {
        self.say(
            "codex",
            200,
            &format!(r#"{{"tag_name":"rust-v{version}"}}"#),
        );
    }

    fn asked(&self, cli: &str) -> usize {
        lock(&self.asked)
            .iter()
            .filter(|asked| *asked == cli)
            .count()
    }
}

fn updates(vendors: &Vendors, commands: [(Provider, Vec<String>); 4]) -> CliUpdates {
    CliUpdates::new(commands, Some(Latest::stand_in(&vendors.url)), || {
        "bench".to_owned()
    })
}

fn no_commands() -> [(Provider, Vec<String>); 4] {
    ALL.map(|provider| (provider, vec!["/nonexistent/cli".to_owned()]))
}

fn within(mut updates: CliUpdates, answer: Duration, update: Duration) -> CliUpdates {
    let inner = Arc::get_mut(&mut updates.0).unwrap();
    inner.answer_within = answer;
    inner.update_within = update;
    updates
}

fn at(version: &str) -> Seen {
    Seen {
        version: Some(version.to_owned()),
        ..Seen::default()
    }
}

fn gone() -> Seen {
    Seen {
        asked: true,
        ..Seen::default()
    }
}

fn only(provider: Provider, seen: Seen) -> [(Provider, Seen); 4] {
    ALL.map(|each| {
        let seen = if each == provider {
            seen.clone()
        } else {
            gone()
        };
        (each, seen)
    })
}

fn codex(seen: Seen) -> [(Provider, Seen); 4] {
    only(Provider::Codex, seen)
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..2000 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never: {what}");
}

async fn checked(updates: &CliUpdates) {
    until("every check answered", || {
        lock(&updates.0.clis).values().all(|cli| !cli.checking)
    })
    .await;
}

async fn offered(vendors: &Vendors, updates: &CliUpdates) {
    vendors.codex("0.180.0");
    updates.note(Duration::ZERO, codex(at("0.179.0")));
    checked(updates).await;
    assert_eq!(
        updates.note(HOUR / 2, codex(at("0.179.0"))).updates.len(),
        1
    );
}

async fn ended(updates: &CliUpdates, provider: Provider) {
    until("the command ended", || {
        lock(&updates.0.clis)[&provider]
            .update
            .as_ref()
            .is_some_and(|update| matches!(update.step, Step::Ended(_)))
    })
    .await;
}

fn script(dir: &Path, name: &str, body: &str) -> Vec<String> {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    vec![path.to_string_lossy().into_owned()]
}

fn with(provider: Provider, argv: Vec<String>) -> [(Provider, Vec<String>); 4] {
    no_commands().map(|(each, none)| {
        let argv = if each == provider { argv.clone() } else { none };
        (each, argv)
    })
}

fn offer(installed: &str, latest: &str) -> CliUpdate {
    CliUpdate {
        provider: Provider::Codex,
        installed: installed.to_owned(),
        latest: latest.to_owned(),
        running: false,
        failed: None,
    }
}

mod the_latest_version {
    use super::*;

    #[test]
    fn is_waited_for_ten_seconds_and_an_update_for_ten_minutes() {
        let updates = CliUpdates::none();
        assert_eq!(updates.0.answer_within, Duration::from_secs(10));
        assert_eq!(updates.0.update_within, Duration::from_secs(600));
    }

    #[test]
    fn is_read_from_what_each_vendor_answers() {
        for (provider, answer, version) in [
            (Provider::Claude, "2.1.358\n", "2.1.358"),
            (Provider::Grok, "1.0.122", "1.0.122"),
            (
                Provider::Codex,
                r#"{"tag_name":"rust-v0.180.0","x":1}"#,
                "0.180.0",
            ),
            (
                Provider::Antigravity,
                r#"{"version":"1.2.3","url":"u"}"#,
                "1.2.3",
            ),
        ] {
            assert_eq!(version_in(provider, answer).as_deref(), Ok(version));
        }
    }

    #[test]
    fn is_not_read_from_an_answer_that_is_not_a_version() {
        for provider in ALL {
            for answer in [
                "",
                "<!doctype html><html></html>",
                "{}",
                r#"{"tag_name":"v0.180.0","version":"latest"}"#,
                r#"{"tag_name":"0.180.0","version":7}"#,
                r#"{"tag_name":"rust-v"}"#,
            ] {
                assert_eq!(
                    version_in(provider, answer),
                    Err("its answer is not a version".to_owned()),
                    "{provider:?} {answer}"
                );
            }
        }
    }

    #[tokio::test]
    async fn is_offered_only_while_it_is_above_the_installed_one_as_numbers() {
        for (installed, latest, offered) in [
            ("1.9.9", "1.10.0", true),
            ("1.10.0", "1.10.0", false),
            ("1.10.0", "1.9.9", false),
        ] {
            let vendors = Vendors::new().await;
            vendors.codex(latest);
            let updates = updates(&vendors, no_commands());
            assert!(
                updates
                    .note(Duration::ZERO, codex(at(installed)))
                    .updates
                    .is_empty()
            );
            checked(&updates).await;
            assert!(updates.woken());
            let noted = updates.note(Duration::ZERO, codex(at(installed)));
            assert!(!updates.woken());
            let expected: Vec<_> = offered
                .then(|| offer(installed, latest))
                .into_iter()
                .collect();
            assert_eq!(noted.updates, expected, "{installed} {latest}");
        }
    }

    #[tokio::test]
    async fn is_read_when_the_installed_one_is_first_known_and_then_once_an_hour() {
        let vendors = Vendors::new().await;
        vendors.codex("0.180.0");
        let updates = updates(&vendors, no_commands());
        updates.note(Duration::ZERO, codex(gone()));
        checked(&updates).await;
        assert!(lock(&vendors.asked).is_empty());

        let start = Duration::from_secs(7);
        for (now, asked) in [
            (start, 1),
            (start + HOUR - Duration::from_secs(1), 1),
            (start + HOUR, 2),
            (start + HOUR * 2 - Duration::from_secs(1), 2),
            (start + HOUR * 2, 3),
        ] {
            updates.note(now, codex(at("0.179.0")));
            checked(&updates).await;
            assert_eq!(vendors.asked("codex"), asked, "{now:?}");
        }
        assert_eq!(lock(&vendors.asked).len(), 3, "only codex is installed");
    }

    #[tokio::test]
    async fn is_kept_when_a_read_fails_and_each_cause_is_warned_of_once() {
        let logged = Logged::everywhere();
        let vendors = Vendors::new().await;
        let updates = updates(&vendors, no_commands());
        offered(&vendors, &updates).await;
        let secret = "<html>someone@example.com</html>";
        for (hour, (status, body)) in [(503, "down"), (503, "down"), (200, secret), (200, secret)]
            .into_iter()
            .enumerate()
        {
            vendors.say("codex", status, body);
            let now = HOUR * (u32::try_from(hour).unwrap() + 1);
            updates.note(now, codex(at("0.179.0")));
            checked(&updates).await;
            let noted = updates.note(now, codex(at("0.179.0")));
            assert_eq!(noted.updates, [offer("0.179.0", "0.180.0")]);
        }
        assert_eq!(vendors.asked("codex"), 5);
        let warnings = logged.warnings();
        let of = |why: &str| warnings.iter().filter(|said| said.contains(why)).count();
        assert_eq!(of("it answered 503"), 1, "{warnings:?}");
        assert_eq!(of("its answer is not a version"), 1, "{warnings:?}");
        assert!(!logged.text().contains("someone@example.com"));

        vendors.codex("0.181.0");
        updates.note(HOUR * 9, codex(at("0.179.0")));
        checked(&updates).await;
        let noted = updates.note(HOUR * 9, codex(at("0.179.0")));
        assert_eq!(noted.updates, [offer("0.179.0", "0.181.0")]);
    }

    #[tokio::test]
    async fn of_one_cli_is_not_held_up_by_a_slow_address_for_another() {
        let vendors = Vendors::new().await;
        vendors.codex("0.180.0");
        let updates = within(
            updates(&vendors, no_commands()),
            Duration::from_secs(1),
            HOUR,
        );
        let seen = || ALL.map(|provider| (provider, at("0.179.0")));
        updates.note(Duration::ZERO, seen());
        until("codex is offered", || {
            updates.note(Duration::ZERO, seen()).updates == [offer("0.179.0", "0.180.0")]
        })
        .await;
        assert!(lock(&updates.0.clis)[&Provider::Claude].checking);
        checked(&updates).await;
        let clis = lock(&updates.0.clis);
        for provider in [Provider::Claude, Provider::Antigravity, Provider::Grok] {
            let why = clis[&provider].unable.clone().unwrap();
            assert!(why.contains("timeout"), "{provider:?}: {why}");
        }
    }

    #[tokio::test]
    async fn is_not_read_from_an_answer_that_never_ends() {
        let vendors = Vendors::new().await;
        vendors.say("grok", 200, &" ".repeat(100_000));
        let updates = updates(&vendors, no_commands());
        updates.note(Duration::ZERO, only(Provider::Grok, at("1.0.0")));
        checked(&updates).await;
        let clis = lock(&updates.0.clis);
        let why = clis[&Provider::Grok].unable.clone().unwrap();
        assert!(why.contains("limit"), "{why}");
    }

    #[tokio::test]
    async fn installs_nothing_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let argv = script(dir.path(), "codex", &format!("touch {}", ran.display()));
        let vendors = Vendors::new().await;
        let updates = updates(&vendors, with(Provider::Codex, argv));
        offered(&vendors, &updates).await;
        for hour in 1..4 {
            updates.note(HOUR * hour, codex(at("0.179.0")));
            checked(&updates).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!ran.exists());
        assert!(lock(&updates.0.clis)[&Provider::Codex].update.is_none());
    }
}

mod an_update {
    use super::*;

    #[test]
    fn runs_the_configured_command_without_the_names_a_session_is_kept_from() {
        let argv = ["npx".to_owned(), "codex".to_owned()];
        for (provider, kept) in [
            (Provider::Claude, "ANTHROPIC_API_KEY"),
            (Provider::Codex, "OPENAI_API_KEY"),
            (Provider::Antigravity, "GEMINI_API_KEY"),
            (Provider::Grok, "ANTHROPIC_AUTH_TOKEN"),
        ] {
            let built = command(provider, &argv, vec![("GROK_BIN_DIR", "/b".into())]).unwrap();
            let built = built.as_std();
            assert_eq!(built.get_program(), "npx");
            assert_eq!(built.get_args().collect::<Vec<_>>(), ["codex", "update"]);
            let env: BTreeMap<_, _> = built
                .get_envs()
                .map(|(name, value)| (name.to_str().unwrap().to_owned(), value))
                .collect();
            for name in ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "GROK_HOME", kept] {
                assert_eq!(env.get(name), Some(&None), "{provider:?} {name}");
            }
            assert_eq!(env["GROK_BIN_DIR"], Some("/b".as_ref()));
        }
        assert!(command(Provider::Codex, &[], Vec::new()).is_none());
    }

    #[test]
    fn gets_the_two_names_an_install_sets() {
        let home = std::env::var_os("HOME").unwrap();
        assert_eq!(
            cli_install::update_vars(),
            [
                ("CODEX_NON_INTERACTIVE", "1".into()),
                (
                    "GROK_BIN_DIR",
                    Path::new(&home).join(".local/bin").into_os_string()
                ),
            ]
        );
    }

    #[tokio::test]
    async fn is_running_until_its_command_ends_and_is_gone_once_the_new_version_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let (go, said) = (dir.path().join("go"), dir.path().join("said"));
        let argv = script(
            dir.path(),
            "codex",
            &format!(
                "echo \"$* in:$(cat) set:$CODEX_NON_INTERACTIVE\" > {}\n\
                 while [ ! -e {} ]; do sleep 0.01; done",
                said.display(),
                go.display()
            ),
        );
        let vendors = Vendors::new().await;
        let updates = updates(&vendors, with(Provider::Codex, argv));
        offered(&vendors, &updates).await;
        assert_eq!(updates.start(Provider::Codex), Ok(()));
        assert!(updates.woken());
        let running = CliUpdate {
            running: true,
            ..offer("0.179.0", "0.180.0")
        };
        for seen in [at("0.179.0"), gone(), at("0.180.0")] {
            let noted = updates.note(HOUR / 2, codex(seen));
            assert_eq!(noted.updates, std::slice::from_ref(&running));
            assert!(noted.read_again.is_empty());
        }
        assert_eq!(
            updates.start(Provider::Codex),
            Err("Codex is already being updated on bench.".to_owned())
        );
        std::fs::write(&go, "").unwrap();
        ended(&updates, Provider::Codex).await;
        assert_eq!(
            std::fs::read_to_string(&said).unwrap(),
            "update in: set:1\n"
        );

        until("the end wakes the record", || updates.woken()).await;
        let reading = Seen {
            reading: true,
            ..at("0.179.0")
        };
        let noted = updates.note(HOUR / 2, codex(reading.clone()));
        assert!(noted.read_again.is_empty(), "a read already begun is stale");
        let noted = updates.note(HOUR / 2, codex(at("0.179.0")));
        assert_eq!(noted.read_again, [Provider::Codex]);
        assert_eq!(noted.updates, std::slice::from_ref(&running));
        let noted = updates.note(HOUR / 2, codex(reading));
        assert_eq!(noted.updates, [running]);
        assert!(noted.read_again.is_empty());
        let noted = updates.note(HOUR / 2, codex(at("0.180.0")));
        assert!(noted.updates.is_empty() && noted.read_again.is_empty());
        assert_eq!(
            updates.start(Provider::Codex),
            Err("Codex has no update to install on bench.".to_owned())
        );
    }

    #[tokio::test]
    async fn of_one_cli_runs_beside_an_update_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let slow = script(dir.path(), "slow", "exec sleep 47");
        let vendors = Vendors::new().await;
        vendors.codex("0.180.0");
        vendors.say("grok", 200, "1.0.122");
        let commands = no_commands().map(|(provider, _)| (provider, slow.clone()));
        let updates = updates(&vendors, commands);
        let seen = || {
            ALL.map(|provider| match provider {
                Provider::Codex => (provider, at("0.179.0")),
                Provider::Grok => (provider, at("1.0.121")),
                _ => (provider, gone()),
            })
        };
        updates.note(Duration::ZERO, seen());
        checked(&updates).await;
        assert_eq!(updates.start(Provider::Codex), Ok(()));
        assert_eq!(updates.start(Provider::Grok), Ok(()));
        let noted = updates.note(Duration::ZERO, seen());
        let running: Vec<_> = noted
            .updates
            .iter()
            .map(|update| (update.provider, update.running))
            .collect();
        assert_eq!(running, [(Provider::Codex, true), (Provider::Grok, true)]);
        assert!(updates.start(Provider::Claude).is_err());
        assert!(updates.start(Provider::Unknown).is_err());
    }

    async fn settled(body: &str, seen: Seen) -> (CliUpdates, Option<CliUpdate>) {
        let dir = tempfile::tempdir().unwrap();
        let argv = script(dir.path(), "codex", body);
        let vendors = Vendors::new().await;
        let updates = within(
            updates(&vendors, with(Provider::Codex, argv)),
            ANSWER_WITHIN,
            Duration::from_secs(1),
        );
        offered(&vendors, &updates).await;
        updates.start(Provider::Codex).unwrap();
        ended(&updates, Provider::Codex).await;
        updates.note(HOUR / 2, codex(at("0.179.0")));
        let mut noted = updates.note(HOUR / 2, codex(seen)).updates;
        assert!(noted.len() < 2);
        (updates, noted.pop())
    }

    #[tokio::test]
    async fn that_does_not_reach_the_latest_says_why_and_never_what_the_command_printed() {
        let logged = Logged::everywhere();
        for (body, installed, failed) in [
            (
                "echo a@example.com; echo a@example.com >&2; exit 3",
                "0.179.0",
                "`codex update` failed. Run it on bench to see why.",
            ),
            (
                "echo a@example.com; exec sleep 47",
                "0.179.0",
                "`codex update` did not finish within 10 minutes.",
            ),
            (
                "echo a@example.com",
                "0.179.5",
                "`codex update` ran, and Codex is still 0.179.5.",
            ),
        ] {
            let (_, noted) = settled(body, at(installed)).await;
            assert_eq!(
                noted,
                Some(CliUpdate {
                    failed: Some(failed.to_owned()),
                    ..offer(installed, "0.180.0")
                })
            );
        }
        assert!(!logged.text().contains("a@example.com"));
    }

    #[tokio::test]
    async fn that_reached_the_latest_leaves_no_entry_whatever_its_command_answered() {
        for body in ["exit 0", "exit 3"] {
            assert_eq!(settled(body, at("0.180.0")).await.1, None);
        }
    }

    #[tokio::test]
    async fn whose_command_cannot_start_failed() {
        let vendors = Vendors::new().await;
        let updates = updates(&vendors, no_commands());
        offered(&vendors, &updates).await;
        updates.start(Provider::Codex).unwrap();
        ended(&updates, Provider::Codex).await;
        updates.note(HOUR / 2, codex(at("0.179.0")));
        let noted = updates.note(HOUR / 2, codex(at("0.179.0")));
        assert_eq!(
            noted.updates[0].failed.as_deref(),
            Some("`codex update` failed. Run it on bench to see why.")
        );
    }

    #[tokio::test]
    async fn waits_for_a_version_it_can_read_before_it_says_the_update_changed_nothing() {
        let unread = Seen {
            unread: true,
            ..at("0.179.0")
        };
        let (updates, noted) = settled("exit 0", unread.clone()).await;
        assert!(noted.unwrap().running);
        let noted = updates.note(HOUR / 2, codex(at("0.180.0")));
        assert!(noted.updates.is_empty());

        let (_, noted) = settled("exit 3", unread).await;
        assert!(noted.unwrap().failed.is_some());
    }

    #[tokio::test]
    async fn that_failed_is_forgotten_by_a_new_update_and_by_another_version() {
        let (updates, noted) = settled("exit 3", at("0.179.0")).await;
        assert!(noted.unwrap().failed.is_some());
        let again = || updates.note(HOUR / 2, codex(at("0.179.0"))).updates;
        assert!(again()[0].failed.is_some(), "it is kept until then");
        updates.start(Provider::Codex).unwrap();
        assert_eq!(again()[0].failed, None);
        assert!(again()[0].running);

        let (updates, _) = settled("exit 3", at("0.179.0")).await;
        let noted = updates.note(HOUR / 2, codex(at("0.179.9")));
        assert_eq!(noted.updates, [offer("0.179.9", "0.180.0")]);
    }

    #[tokio::test]
    async fn that_reached_the_version_it_was_offered_did_not_fail_when_a_newer_one_came_out() {
        let dir = tempfile::tempdir().unwrap();
        let argv = script(dir.path(), "codex", "exit 0");
        let vendors = Vendors::new().await;
        let updates = updates(&vendors, with(Provider::Codex, argv));
        offered(&vendors, &updates).await;
        updates.start(Provider::Codex).unwrap();
        ended(&updates, Provider::Codex).await;
        vendors.codex("0.181.0");
        updates.note(HOUR, codex(at("0.179.0")));
        checked(&updates).await;
        let noted = updates.note(HOUR, codex(at("0.180.0")));
        assert_eq!(noted.updates, [offer("0.180.0", "0.181.0")]);
    }

    #[test]
    fn is_named_as_a_person_would_type_and_say_it() {
        let texts = ALL.map(|provider| said(provider, Outcome::Succeeded, "1.0.0", &String::new));
        assert_eq!(
            texts,
            [
                "`claude update` ran, and Claude Code is still 1.0.0.",
                "`codex update` ran, and Codex is still 1.0.0.",
                "`agy update` ran, and Antigravity is still 1.0.0.",
                "`grok update` ran, and Grok is still 1.0.0.",
            ]
        );
    }
}
