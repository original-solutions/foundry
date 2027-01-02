use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64};

use super::*;
use crate::factory::github::{Budget, Spent};
use crate::factory::ledger::format_ts;
use crate::github_http::{Http, Method, Reply, Request};
use crate::secrets::MemorySecrets;
use crate::test_log::Logged;

const OWNER: &str = "original-solutions";
const REPO: &str = "original-solutions/foundry";
const NOW: u64 = 1_795_688_592_000;
const HOUR: u64 = 3_600_000;
const LOGIN_TOKEN: &str = "ghp_loginToken1234567890";

struct Github {
    wall: Arc<AtomicU64>,
    all: bool,
    mint: AtomicU16,
    minted: AtomicU64,
    mints: AtomicU64,
    listing: AtomicU16,
    listing_body: Mutex<String>,
    includes: AtomicBool,
    listed: AtomicU64,
    installed: AtomicBool,
    app: AtomicU16,
    slug: Mutex<String>,
    permissions: Mutex<String>,
    calls: Mutex<Vec<String>>,
}

impl Http for Github {
    fn send(&self, request: &Request) -> Result<Reply, String> {
        let method = match request.method {
            Method::Get => "GET",
            Method::Post => "POST",
        };
        let reply = |status: u16, body: String| {
            Ok(Reply {
                status,
                body,
                more: false,
            })
        };
        let call = format!("{method} {}", request.path);
        self.calls.lock().unwrap().push(call.clone());
        match call.as_str() {
            "GET /app" => reply(
                self.app.load(Ordering::SeqCst),
                format!(r#"{{"id":5972789,"slug":"{}"}}"#, self.slug.lock().unwrap()),
            ),
            "GET /app/installations?per_page=100&page=1"
                if !self.installed.load(Ordering::SeqCst) =>
            {
                reply(200, "[]".into())
            }
            "GET /app/installations?per_page=100&page=1" => reply(
                200,
                format!(
                    r#"[{{"id":11,"account":{{"login":"{OWNER}"}},"repository_selection":"{}"}}]"#,
                    if self.all { "all" } else { "selected" }
                ),
            ),
            "POST /app/installations/11/access_tokens" => {
                self.mints.fetch_add(1, Ordering::SeqCst);
                let status = self.mint.load(Ordering::SeqCst);
                if status != 201 {
                    return reply(status, "{}".into());
                }
                let n = self.minted.fetch_add(1, Ordering::SeqCst) + 1;
                let expires = format_ts(self.wall.load(Ordering::SeqCst) + HOUR);
                reply(
                    201,
                    format!(
                        r#"{{"token":"ghs_{n}","expires_at":"{expires}"{}}}"#,
                        self.permissions.lock().unwrap()
                    ),
                )
            }
            "GET /installation/repositories?per_page=100&page=1" => {
                self.listed.fetch_add(1, Ordering::SeqCst);
                let status = self.listing.load(Ordering::SeqCst);
                if status != 200 {
                    return reply(status, self.listing_body.lock().unwrap().clone());
                }
                let name = if self.includes.load(Ordering::SeqCst) {
                    REPO
                } else {
                    "original-solutions/other"
                };
                reply(
                    200,
                    format!(r#"{{"total_count":1,"repositories":[{{"full_name":"{name}"}}]}}"#),
                )
            }
            other => panic!("unexpected call {other}"),
        }
    }

    fn api(&self) -> &str {
        "fake"
    }
}

struct Rig {
    dir: tempfile::TempDir,
    secrets: Arc<MemorySecrets>,
    github: Arc<Github>,
    wall: Arc<AtomicU64>,
    clock: Arc<FakeClock>,
    trackers: Trackers,
}

impl Rig {
    fn new(app: bool, all: bool) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set("github:rawphp", LOGIN_TOKEN).unwrap();
        if app {
            secrets
                .set(
                    &format!("github-app:{OWNER}"),
                    &format!("5972789\n{}", crate::secrets::test_app_pem()),
                )
                .unwrap();
        }
        let wall = Arc::new(AtomicU64::new(NOW));
        let github = Arc::new(Github {
            wall: wall.clone(),
            all,
            mint: AtomicU16::new(201),
            minted: AtomicU64::new(0),
            mints: AtomicU64::new(0),
            listing: AtomicU16::new(200),
            listing_body: Mutex::new("{}".into()),
            includes: AtomicBool::new(false),
            listed: AtomicU64::new(0),
            installed: AtomicBool::new(true),
            app: AtomicU16::new(200),
            slug: Mutex::new("original-solutions-foundry".into()),
            permissions: Mutex::default(),
            calls: Mutex::default(),
        });
        let clock_of = wall.clone();
        let minter = Arc::new(github::app::AppTokens::new(
            secrets.clone(),
            github.clone(),
            Arc::new(move || clock_of.load(Ordering::SeqCst)),
        ));
        let program = dir.path().join("gh");
        std::fs::write(
            &program,
            "#!/bin/sh\necho \"$GH_TOKEN\" >> \"$(dirname \"$0\")/tokens.log\"\necho '{}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let held: Arc<dyn Secrets> = secrets.clone();
        let clock = Arc::new(FakeClock::new());
        let wall_of = wall.clone();
        let trackers = Trackers::with_app_tokens(held, clock.clone(), minter)
            .with_wall(Arc::new(move || wall_of.load(Ordering::SeqCst)))
            .with_program(program);
        Rig {
            dir,
            secrets,
            github,
            wall,
            clock,
            trackers,
        }
    }

    fn ran_with(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("tokens.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn call(&self, repo: &str, logins: &[&str]) -> Result<String, TrackerError> {
        let logins: Vec<String> = logins.iter().map(|l| (*l).to_owned()).collect();
        let (gh, _) = self.trackers.tracker(repo, &logins).expect("a credential");
        gh.gh(&["api".into(), format!("repos/{repo}")])
    }
}

fn names(logins: &[&str]) -> Vec<String> {
    logins.iter().map(|l| (*l).to_owned()).collect()
}

fn counted(rig: &Rig, label: &str) -> usize {
    rig.trackers
        .budget(label)
        .lock()
        .unwrap()
        .counts
        .values()
        .map(|n| usize::try_from(*n).unwrap())
        .sum()
}

mod project_connection {
    use super::*;

    fn posted_as(rig: &Rig, logins: &[&str]) -> String {
        let posting = rig.trackers.director_posting(REPO, &names(logins));
        posting.could_post().unwrap();
        let poster = posting.poster().unwrap();
        poster.post_comment(REPO, 6.into(), "x").unwrap();
        poster.login().to_owned()
    }

    #[test]
    fn an_app_that_reaches_the_repo_posts_the_directors_text_as_its_bot() {
        let rig = Rig::new(true, true);
        rig.secrets
            .set("github:foundry-director", "ghp_directorTokenValue01234567")
            .unwrap();
        for logins in [&["rawphp"][..], &["tomkaczocha"], &[]] {
            assert_eq!(posted_as(&rig, logins), "original-solutions-foundry[bot]");
        }
        assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1", "ghs_1"]);
        assert_eq!(counted(&rig, "app:original-solutions"), 3);
        assert_eq!(counted(&rig, "rawphp"), 0);
    }

    #[test]
    fn an_app_that_does_not_reach_the_repo_leaves_the_projects_login() {
        let rig = Rig::new(true, false);
        assert_eq!(posted_as(&rig, &["rawphp"]), "rawphp");
        assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
        assert_eq!(counted(&rig, "rawphp"), 1);
    }

    #[test]
    fn an_app_that_cannot_mint_now_leaves_the_login_and_with_none_waits() {
        let rig = Rig::new(true, true);
        rig.github.mint.store(500, Ordering::SeqCst);
        assert_eq!(posted_as(&rig, &["rawphp"]), "rawphp");
        let posting = rig
            .trackers
            .director_posting(REPO, &names(&["tomkaczocha"]));
        let Err(github::NoPoster::Later(error)) = posting.could_post() else {
            panic!("an App that may mint again is no reason to give up");
        };
        assert!(error.to_string().contains("original-solutions"), "{error}");
        assert!(matches!(posting.poster(), Err(github::NoPoster::Later(_))));
    }

    #[test]
    fn an_app_that_does_not_reach_the_repo_beside_no_login_token_never_posts() {
        let rig = Rig::new(true, false);
        let posting = rig
            .trackers
            .director_posting(REPO, &names(&["tomkaczocha"]));
        assert!(matches!(
            posting.could_post(),
            Err(github::NoPoster::Never(_))
        ));
    }
}

mod app_lacks_actions {
    use super::*;

    fn lacking(permissions: &str) -> bool {
        let rig = Rig::new(true, true);
        *rig.github.permissions.lock().unwrap() = permissions.into();
        let (_, acting) = rig.trackers.tracker(REPO, &names(&["rawphp"])).unwrap();
        assert_eq!(acting.to_string(), "app original-solutions-foundry");
        rig.trackers.app_lacks_actions(REPO)
    }

    #[test]
    fn the_app_lacks_actions_only_when_its_installation_answers_it_may_not_write_them() {
        assert!(lacking(r#","permissions":{"actions":"read"}"#));
        assert!(lacking(r#","permissions":{"contents":"write"}"#));
        assert!(!lacking(r#","permissions":{"actions":"write"}"#));
        assert!(!lacking(""));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemon_says_it_of_the_repo_it_watches() {
        let rig = Rig::new(true, true);
        *rig.github.permissions.lock().unwrap() = r#","permissions":{}"#.into();
        let data = tempfile::tempdir().unwrap();
        let mut host = room_grants::daemon(data.path());
        host.trackers = rig.trackers.clone();
        tokio::task::spawn_blocking(move || {
            let mut watched = Watched {
                project: project(1),
                repo: REPO.into(),
                login: "rawphp".into(),
                logins: names(&["rawphp"]),
                host: None,
                host_login: None,
                director: String::new(),
            };
            host.tracker(&watched).unwrap();
            assert!(host.app_lacks_actions(&watched));
            watched.repo = "rawphp/foundry".into();
            assert!(!host.app_lacks_actions(&watched));
        })
        .await
        .unwrap();
    }
}

mod app_to_install {
    use super::*;

    const SLUG: &str = "original-solutions-foundry";
    const OTHER: &str = "original-solutions/other-repo";

    fn not_installed() -> Rig {
        let rig = Rig::new(true, true);
        rig.github.installed.store(false, Ordering::SeqCst);
        rig
    }

    fn pass_on(rig: &Rig, repo: &str) -> (String, Option<String>) {
        let (_, acting) = rig.trackers.tracker(repo, &names(&["rawphp"])).unwrap();
        (acting.to_string(), rig.trackers.app_to_install(repo))
    }

    fn pass(rig: &Rig) -> (String, Option<String>) {
        pass_on(rig, REPO)
    }

    fn login(app: Option<&str>) -> (String, Option<String>) {
        ("login rawphp".into(), app.map(str::to_owned))
    }

    fn calls(rig: &Rig) -> Vec<String> {
        std::mem::take(&mut *rig.github.calls.lock().unwrap())
    }

    fn hold_another_app(rig: &Rig) {
        rig.secrets
            .set(
                &format!("github-app:{OWNER}"),
                &format!("6000000\n{}", crate::secrets::test_app_pem()),
            )
            .unwrap();
        *rig.github.slug.lock().unwrap() = "another-app".into();
    }

    #[test]
    fn an_app_that_does_not_reach_the_repo_is_the_one_to_install() {
        let rig = Rig::new(true, false);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        calls(&rig);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(calls(&rig), Vec::<String>::new());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_daemon_names_the_app_to_install_on_the_repo_it_watches() {
        let rig = Rig::new(true, false);
        let data = tempfile::tempdir().unwrap();
        let mut host = room_grants::daemon(data.path());
        host.trackers = rig.trackers.clone();
        tokio::task::spawn_blocking(move || {
            let mut watched = Watched {
                project: project(1),
                repo: REPO.into(),
                login: "rawphp".into(),
                logins: names(&["rawphp"]),
                host: None,
                host_login: None,
                director: String::new(),
            };
            let (_, acting) = host.tracker(&watched).unwrap();
            assert_eq!(acting.to_string(), "login rawphp");
            assert_eq!(host.app_to_install(&watched), Some(SLUG.into()));
            watched.repo = "rawphp/foundry".into();
            assert_eq!(host.app_to_install(&watched), None);
        })
        .await
        .unwrap();
    }

    #[test]
    fn an_app_with_no_installation_is_named_on_two_passes_inside_the_backoff_at_no_further_call() {
        let rig = not_installed();
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(
            calls(&rig),
            ["GET /app", "GET /app/installations?per_page=100&page=1"]
        );
        rig.clock.advance(MINT_BACKOFF - Duration::from_secs(1));
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(calls(&rig), Vec::<String>::new());
        rig.clock.advance(Duration::from_secs(1));
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(calls(&rig).len(), 2);
    }

    #[test]
    fn an_app_with_no_installation_is_named_for_every_repo_of_its_owner() {
        let rig = not_installed();
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(pass_on(&rig, OTHER), login(Some(SLUG)));
        assert_eq!(rig.trackers.app_to_install("rawphp/foundry"), None);
    }

    #[test]
    fn an_app_that_reaches_the_repo_is_not_one_to_install() {
        let rig = Rig::new(true, true);
        assert_eq!(pass(&rig), (format!("app {SLUG}"), None));
    }

    #[test]
    fn no_app_held_is_none_to_install() {
        let rig = Rig::new(false, true);
        assert_eq!(pass(&rig), login(None));
    }

    #[test]
    fn an_app_that_could_not_be_checked_is_none_to_install() {
        for (app, mint, listing) in [
            (401, 201, 200),
            (429, 201, 200),
            (200, 500, 200),
            (200, 201, 500),
        ] {
            let rig = Rig::new(true, false);
            rig.github.app.store(app, Ordering::SeqCst);
            rig.github.mint.store(mint, Ordering::SeqCst);
            rig.github.listing.store(listing, Ordering::SeqCst);
            assert_eq!(pass(&rig), login(None), "{app} {mint} {listing}");
            assert_eq!(pass(&rig), login(None), "{app} {mint} {listing}");
        }
        let rig = Rig::new(true, false);
        rig.secrets
            .set(&format!("github-app:{OWNER}"), "no App")
            .unwrap();
        assert_eq!(pass(&rig), login(None));
    }

    #[test]
    fn an_answer_already_given_for_the_repo_stands_while_the_app_cannot_be_checked() {
        let rig = Rig::new(true, false);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        rig.github.listing.store(500, Ordering::SeqCst);
        rig.clock.advance(REACH_KEPT);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(rig.trackers.app_to_install(OTHER), None);
    }

    #[test]
    fn an_answer_the_reviews_got_first_is_the_one_a_pass_gives() {
        let rig = Rig::new(true, false);
        rig.trackers
            .review_poster(REPO, &names(&["rawphp"]))
            .unwrap();
        calls(&rig);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(calls(&rig), Vec::<String>::new());
    }

    #[test]
    fn an_app_installed_on_the_repo_is_no_longer_one_to_install() {
        let rig = not_installed();
        assert_eq!(pass(&rig), login(Some(SLUG)));
        rig.github.installed.store(true, Ordering::SeqCst);
        rig.clock.advance(MINT_BACKOFF);
        assert_eq!(pass(&rig), (format!("app {SLUG}"), None));

        let rig = Rig::new(true, false);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        rig.github.includes.store(true, Ordering::SeqCst);
        rig.clock.advance(REACH_KEPT);
        assert_eq!(pass(&rig), (format!("app {SLUG}"), None));
        rig.github.listing.store(500, Ordering::SeqCst);
        rig.clock.advance(REACH_KEPT);
        assert_eq!(pass(&rig), login(None));
    }

    #[test]
    fn an_app_installed_on_the_owner_but_not_the_repo_is_still_one_to_install_there_only() {
        let rig = Rig::new(true, false);
        rig.github.installed.store(false, Ordering::SeqCst);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        rig.github.installed.store(true, Ordering::SeqCst);
        rig.clock.advance(MINT_BACKOFF);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        assert_eq!(rig.trackers.app_to_install(OTHER), None);
    }

    #[test]
    fn an_app_uninstalled_while_its_reach_is_kept_is_named_until_it_is_installed_again() {
        let rig = Rig::new(true, true);
        assert_eq!(pass(&rig), (format!("app {SLUG}"), None));
        rig.wall.fetch_add(2 * HOUR, Ordering::SeqCst);
        rig.github.installed.store(false, Ordering::SeqCst);
        assert_eq!(pass(&rig), login(Some(SLUG)));
        rig.github.installed.store(true, Ordering::SeqCst);
        rig.clock.advance(MINT_BACKOFF);
        assert_eq!(pass(&rig), (format!("app {SLUG}"), None));
    }

    #[test]
    fn an_app_whose_mint_fails_while_its_reach_is_kept_is_none_to_install() {
        let rig = Rig::new(true, true);
        assert_eq!(pass(&rig), (format!("app {SLUG}"), None));
        rig.wall.fetch_add(2 * HOUR, Ordering::SeqCst);
        rig.github.mint.store(500, Ordering::SeqCst);
        assert_eq!(pass(&rig), login(None));
    }

    #[test]
    fn an_answer_already_given_stands_while_the_held_app_cannot_be_read() {
        for rig in [not_installed(), Rig::new(true, false)] {
            assert_eq!(pass(&rig), login(Some(SLUG)));
            rig.secrets
                .set(&format!("github-app:{OWNER}"), "no App")
                .unwrap();
            assert_eq!(pass(&rig), login(Some(SLUG)));
        }
    }

    #[test]
    fn an_app_whose_key_is_removed_or_replaced_is_not_named_again() {
        for rig in [not_installed(), Rig::new(true, false)] {
            assert_eq!(pass(&rig), login(Some(SLUG)));
            rig.secrets.remove(&format!("github-app:{OWNER}")).unwrap();
            assert_eq!(pass(&rig), login(None));
        }
        for rig in [not_installed(), Rig::new(true, false)] {
            assert_eq!(pass(&rig), login(Some(SLUG)));
            hold_another_app(&rig);
            calls(&rig);
            assert_eq!(pass(&rig), login(None));
            assert_eq!(calls(&rig), Vec::<String>::new());
            rig.clock.advance(REACH_KEPT);
            assert_eq!(pass(&rig), login(Some("another-app")));
        }
    }
}

#[test]
fn an_app_that_reaches_the_repo_is_the_credential_and_counts_in_its_own_budget() {
    let rig = Rig::new(true, true);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), ["ghs_1"]);
    assert_eq!(counted(&rig, "app:original-solutions"), 1);
    assert_eq!(counted(&rig, "rawphp"), 0);
    let credential = rig.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
    assert_eq!(credential.label(), "app:original-solutions");
    let (_, acting) = rig.trackers.tracker(REPO, &names(&["rawphp"])).unwrap();
    assert_eq!(acting.to_string(), "app original-solutions-foundry");
    let shown = format!("{credential:?}");
    assert!(!shown.contains("ghs_"), "{shown}");
    assert!(!shown.contains(LOGIN_TOKEN), "{shown}");
}

#[test]
fn an_app_that_reaches_the_repo_serves_a_project_none_of_whose_logins_holds_a_token_here() {
    let rig = Rig::new(true, true);
    let logins = names(&["tomkaczocha"]);
    assert_eq!(
        first_login_with_token(&*rig.secrets, &logins).unwrap(),
        None
    );
    rig.call(REPO, &["tomkaczocha"]).unwrap();
    assert_eq!(rig.ran_with(), ["ghs_1"]);
    assert_eq!(counted(&rig, "app:original-solutions"), 1);
    let (label, token) = rig.trackers.git_token(REPO, &logins).unwrap();
    assert_eq!(label, "app:original-solutions");
    assert_eq!(token, "ghs_1");
}

#[test]
fn an_app_whose_installation_does_not_list_the_repo_leaves_the_first_login() {
    let rig = Rig::new(true, false);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
    assert_eq!(counted(&rig, "rawphp"), 1);
    assert_eq!(counted(&rig, "app:original-solutions"), 0);
}

#[test]
fn with_no_app_the_first_login_holding_a_token_is_the_credential() {
    let rig = Rig::new(false, true);
    rig.call(REPO, &["nobody", "rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
    assert_eq!(counted(&rig, "rawphp"), 1);
    let (_, acting) = rig
        .trackers
        .tracker(REPO, &names(&["nobody", "rawphp"]))
        .unwrap();
    assert_eq!(acting.to_string(), "login rawphp");
    assert!(rig.trackers.credential(REPO, &names(&["nobody"])).is_none());
    assert!(rig.trackers.tracker(REPO, &[]).is_none());
}

#[test]
fn a_failed_mint_uses_the_logins_and_is_logged_once_until_a_mint_succeeds_again() {
    let logged = Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new(true, true);
    rig.github.mint.store(401, Ordering::SeqCst);
    for _ in 0..3 {
        rig.call(REPO, &["rawphp"]).unwrap();
        rig.clock.advance(MINT_BACKOFF);
    }
    assert_eq!(count(&rig.github.mints), 3);
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 3]);
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(OWNER), "{warnings:?}");
    assert!(!logged.text().contains(LOGIN_TOKEN), "{}", logged.text());
    rig.github.mint.store(201, Ordering::SeqCst);
    rig.clock.advance(MINT_BACKOFF);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with().last().unwrap(), "ghs_1");
    rig.wall.fetch_add(2 * HOUR, Ordering::SeqCst);
    rig.github.mint.store(401, Ordering::SeqCst);
    rig.call(REPO, &["rawphp"]).unwrap();
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(logged.warnings().len(), 2, "{}", logged.text());
}

#[test]
fn an_owner_with_no_app_is_not_a_failed_mint_and_logs_nothing() {
    let logged = Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new(false, true);
    for _ in 0..2 {
        rig.call(REPO, &["rawphp"]).unwrap();
    }
    assert!(logged.warnings().is_empty(), "{}", logged.text());
}

#[test]
fn a_spent_app_budget_makes_no_call_as_a_login_that_holds_a_token() {
    let rig = Rig::new(true, true);
    rig.trackers
        .budget("app:original-solutions")
        .lock()
        .unwrap()
        .spent_until
        .insert(
            Budget::Rest,
            Spent {
                until: Duration::from_secs(3600),
                until_text: "2026-11-26T11:23:12Z".into(),
                read_at: None,
            },
        );
    for _ in 0..2 {
        match rig.call(REPO, &["rawphp"]) {
            Err(TrackerError::Paused { login, .. }) => {
                assert_eq!(login, "app:original-solutions");
            }
            other => panic!("expected the App's pause, got {other:?}"),
        }
    }
    assert!(rig.ran_with().is_empty(), "{:?}", rig.ran_with());
    assert_eq!(counted(&rig, "rawphp"), 0);
}

#[test]
fn two_projects_of_one_owner_share_one_app_budget_and_a_logins_is_apart() {
    let rig = Rig::new(true, true);
    let logins = names(&["rawphp"]);
    let one = rig
        .trackers
        .tracker("original-solutions/one", &logins)
        .unwrap()
        .0;
    let two = rig
        .trackers
        .tracker("original-solutions/two", &logins)
        .unwrap()
        .0;
    assert!(Arc::ptr_eq(one.budget(), two.budget()));
    assert!(Arc::ptr_eq(
        one.budget(),
        &rig.trackers.budget("app:original-solutions")
    ));
    assert!(!Arc::ptr_eq(one.budget(), &rig.trackers.budget("rawphp")));
    one.gh(&["api".into(), "repos/original-solutions/one".into()])
        .unwrap();
    two.gh(&["api".into(), "repos/original-solutions/two".into()])
        .unwrap();
    assert_eq!(counted(&rig, "app:original-solutions"), 2);
    assert_eq!(counted(&rig, "rawphp"), 0);
}

fn count(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::SeqCst)
}

fn pause_the_app(rig: &Rig) {
    rig.trackers
        .budget("app:original-solutions")
        .lock()
        .unwrap()
        .spent_until
        .insert(
            Budget::Rest,
            Spent {
                until: Duration::from_secs(3 * 3600),
                until_text: "2026-11-26T11:23:12Z".into(),
                read_at: None,
            },
        );
}

#[test]
fn the_first_login_with_a_token_is_found_once_for_every_reader() {
    let secrets = MemorySecrets::default();
    secrets.set("github:blank", "  ").unwrap();
    secrets.set("github:rawphp", "ghp_a").unwrap();
    secrets.set("github:other", "ghp_b").unwrap();
    let found = |logins: &[&str]| first_login_with_token(&secrets, &names(logins)).unwrap();
    assert_eq!(
        found(&["nobody", "blank", "rawphp", "other"]).as_deref(),
        Some("rawphp")
    );
    assert_eq!(found(&["nobody", "blank"]), None);
    assert_eq!(found(&[]), None);
}

fn refused_listing_after_a_kept_answer(reaches: bool, status: u16) -> Rig {
    let rig = Rig::new(true, false);
    rig.github.includes.store(reaches, Ordering::SeqCst);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.listed), 1);
    listing_answers(&rig, status, RATE_LIMITED);
    rig.clock.advance(REACH_KEPT);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.listed), 2);
    rig
}

fn no_pause_was_recorded(rig: &Rig) {
    let budget = rig.trackers.budget("app:original-solutions");
    assert!(budget.lock().unwrap().spent_until.is_empty());
}

#[test]
fn a_refused_listing_for_a_repo_last_known_not_reached_leaves_the_login() {
    for status in [403, 429] {
        let rig = refused_listing_after_a_kept_answer(false, status);
        assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 2], "{status}");
        assert_eq!(counted(&rig, "app:original-solutions"), 0);
        no_pause_was_recorded(&rig);
    }
}

#[test]
fn a_listing_refused_with_403_for_a_repo_last_known_reached_keeps_the_app() {
    let rig = refused_listing_after_a_kept_answer(true, 403);
    assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1"]);
    assert_eq!(counted(&rig, "rawphp"), 0);
    no_pause_was_recorded(&rig);
}

#[test]
fn a_listing_refused_with_429_for_a_repo_last_known_reached_keeps_the_app() {
    let rig = refused_listing_after_a_kept_answer(true, 429);
    assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1"]);
    assert_eq!(counted(&rig, "rawphp"), 0);
    no_pause_was_recorded(&rig);
}

const RATE_LIMITED: &str = r#"{"message":"API rate limit exceeded for installation ID 11."}"#;
const SUSPENDED: &str = r#"{"message":"This installation has been suspended"}"#;

fn listing_answers(rig: &Rig, status: u16, body: &str) {
    rig.github.listing.store(status, Ordering::SeqCst);
    *rig.github.listing_body.lock().unwrap() = body.into();
}

#[test]
fn a_rate_limited_listing_for_a_repo_never_known_is_the_app_and_no_call_as_a_login() {
    let logged = Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new(true, false);
    listing_answers(&rig, 429, "{}");
    for _ in 0..3 {
        rig.call(REPO, &["rawphp"]).unwrap();
        rig.clock.advance(MINT_BACKOFF);
    }
    assert_eq!(rig.ran_with(), ["ghs_1"; 3]);
    assert_eq!(counted(&rig, "rawphp"), 0);
    assert_eq!(count(&rig.github.listed), 1);
    let warnings = logged.warnings();
    assert!(warnings.is_empty(), "{warnings:?}");
    no_pause_was_recorded(&rig);
}

#[test]
fn a_listing_refused_otherwise_for_a_repo_never_known_is_a_failed_mint() {
    let logged = Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new(true, false);
    listing_answers(&rig, 403, SUSPENDED);
    for _ in 0..3 {
        rig.call(REPO, &["rawphp"]).unwrap();
        rig.clock.advance(MINT_BACKOFF);
    }
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 3]);
    assert_eq!(count(&rig.github.listed), 3);
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(OWNER), "{warnings:?}");
    no_pause_was_recorded(&rig);
}

#[test]
fn a_suspended_installation_after_a_kept_answer_goes_to_the_logins() {
    let rig = Rig::new(true, false);
    rig.github.includes.store(true, Ordering::SeqCst);
    rig.call(REPO, &["rawphp"]).unwrap();
    listing_answers(&rig, 403, SUSPENDED);
    rig.clock.advance(REACH_KEPT);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), ["ghs_1", LOGIN_TOKEN]);
    assert_eq!(counted(&rig, "rawphp"), 1);
}

#[test]
fn a_rate_limited_listing_for_one_repo_does_not_back_the_owner_off_for_another() {
    let rig = Rig::new(true, false);
    let a = "original-solutions/a";
    let b = "original-solutions/b";
    rig.trackers
        .reached
        .lock()
        .unwrap()
        .insert(a.into(), (true, rig.clock.now()));
    listing_answers(&rig, 429, "{}");
    rig.call(b, &["rawphp"]).unwrap();
    rig.call(a, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), ["ghs_1", "ghs_1"]);
    assert_eq!(counted(&rig, "rawphp"), 0);
}

#[test]
fn a_rate_limited_listing_is_tried_again_only_after_the_kept_time() {
    let rig = Rig::new(true, false);
    rig.github.includes.store(true, Ordering::SeqCst);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.listed), 1);
    listing_answers(&rig, 403, RATE_LIMITED);
    for round in 2..=4 {
        rig.clock.advance(REACH_KEPT);
        for _ in 0..3 {
            rig.call(REPO, &["rawphp"]).unwrap();
            rig.clock.advance(Duration::from_secs(10));
        }
        assert_eq!(count(&rig.github.listed), round);
    }
    assert_eq!(counted(&rig, "rawphp"), 0);
    pause_the_app(&rig);
    for _ in 0..3 {
        rig.clock.advance(REACH_KEPT);
        assert!(matches!(
            rig.call(REPO, &["rawphp"]),
            Err(TrackerError::Paused { .. })
        ));
        rig.trackers
            .credential("original-solutions/other", &names(&["rawphp"]))
            .unwrap();
    }
    assert_eq!(count(&rig.github.listed), 4);
}

#[test]
fn a_paused_app_leaves_a_repo_it_was_seen_not_to_reach_on_its_login() {
    let rig = Rig::new(true, false);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN]);
    assert_eq!(count(&rig.github.listed), 1);
    pause_the_app(&rig);
    rig.clock.advance(REACH_KEPT);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 2]);
    assert_eq!(count(&rig.github.listed), 1);
    assert_eq!(counted(&rig, "app:original-solutions"), 0);
}

#[test]
fn a_paused_app_with_a_rate_limited_listing_keeps_every_repo_of_the_owner_on_it() {
    let logged = Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new(true, false);
    rig.github.includes.store(true, Ordering::SeqCst);
    rig.call(REPO, &["rawphp"]).unwrap();
    pause_the_app(&rig);
    listing_answers(&rig, 403, RATE_LIMITED);
    rig.clock.advance(REACH_KEPT);
    let other = rig
        .trackers
        .credential("original-solutions/other", &names(&["rawphp"]))
        .unwrap();
    assert_eq!(other.label(), "app:original-solutions");
    assert!(matches!(
        rig.call(REPO, &["rawphp"]),
        Err(TrackerError::Paused { ref login, .. }) if login == "app:original-solutions"
    ));
    assert_eq!(counted(&rig, "rawphp"), 0);
    let (label, _) = rig.trackers.git_token(REPO, &names(&["rawphp"])).unwrap();
    assert_ne!(label, "rawphp");
    let warnings = logged.warnings();
    assert!(
        warnings
            .iter()
            .all(|w| !w.contains("no token could be minted")),
        "{warnings:?}"
    );
}

#[test]
fn the_first_login_with_a_token_is_the_stores_error_when_the_store_cannot_be_read() {
    struct Unreadable;
    impl Secrets for Unreadable {
        fn get(&self, _: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
            Err(crate::secrets::SecretsError::Unreadable {
                path: PathBuf::from("secrets.json"),
            })
        }
        fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
            unreachable!()
        }
        fn update(
            &self,
            _: &str,
            _: crate::secrets::Edit<'_>,
        ) -> Result<(), crate::secrets::SecretsError> {
            unreachable!()
        }
    }
    let error = first_login_with_token(&Unreadable, &names(&["rawphp"])).unwrap_err();
    assert!(
        matches!(error, crate::secrets::SecretsError::Unreadable { .. }),
        "{error}"
    );
}

#[test]
fn a_spent_app_the_repo_was_reached_through_is_not_asked_again_to_reach_it() {
    let rig = Rig::new(true, false);
    rig.github.includes.store(true, Ordering::SeqCst);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.listed), 1);
    pause_the_app(&rig);
    rig.github.listing.store(403, Ordering::SeqCst);
    rig.clock.advance(REACH_KEPT + Duration::from_secs(1));
    for _ in 0..2 {
        assert!(matches!(
            rig.call(REPO, &["rawphp"]),
            Err(TrackerError::Paused { .. })
        ));
    }
    assert_eq!(count(&rig.github.listed), 1);
    assert_eq!(rig.ran_with(), ["ghs_1"]);
}

#[test]
fn whether_the_installation_reaches_a_repo_is_kept_five_minutes_per_repo() {
    let rig = Rig::new(true, false);
    rig.github.includes.store(true, Ordering::SeqCst);
    for _ in 0..3 {
        rig.call(REPO, &["rawphp"]).unwrap();
        rig.trackers.git_token(REPO, &names(&["rawphp"])).unwrap();
        rig.clock.advance(Duration::from_secs(60));
    }
    assert_eq!(count(&rig.github.listed), 1);
    rig.trackers
        .credential("original-solutions/Other", &names(&["rawphp"]))
        .unwrap();
    assert_eq!(count(&rig.github.listed), 2);
    rig.clock.advance(REACH_KEPT);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.listed), 3);
}

#[test]
fn a_repo_with_no_credential_is_not_listed_again_every_lease_tick() {
    let rig = Rig::new(true, false);
    let logins = names(&["nobody"]);
    for _ in 0..3 {
        assert_eq!(rig.trackers.git_token(REPO, &logins), None);
        rig.clock.advance(Duration::from_secs(10));
    }
    assert_eq!(count(&rig.github.listed), 1);
}

#[test]
fn a_failed_mint_is_not_tried_again_for_a_minute() {
    let rig = Rig::new(true, true);
    rig.github.mint.store(401, Ordering::SeqCst);
    let logins = names(&["rawphp"]);
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.mints), 1);
    for _ in 0..3 {
        rig.clock.advance(Duration::from_secs(15));
        rig.call(REPO, &["rawphp"]).unwrap();
        assert_eq!(
            rig.trackers.git_token(REPO, &logins),
            Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
        );
    }
    assert_eq!(rig.ran_with(), [LOGIN_TOKEN; 4]);
    assert_eq!(count(&rig.github.mints), 1);
    rig.clock.advance(Duration::from_secs(15));
    rig.call(REPO, &["rawphp"]).unwrap();
    assert_eq!(count(&rig.github.mints), 2);
}

#[test]
fn a_remembered_login_is_served_only_while_the_projects_logins_hold_it() {
    let rig = Rig::new(false, true);
    rig.secrets.set("github:bob", "ghp_bob").unwrap();
    rig.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
    assert_eq!(
        rig.trackers.git_token(REPO, &names(&["rawphp"])),
        Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
    );
    assert_eq!(
        rig.trackers.git_token(REPO, &names(&["bob"])),
        Some(("bob".to_owned(), "ghp_bob".to_owned()))
    );
    rig.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
    assert_eq!(
        rig.trackers.git_token(REPO, &names(&["RawPhp", "bob"])),
        Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
    );
}

#[test]
fn a_remembered_app_that_can_no_longer_mint_falls_to_the_logins_for_the_lease() {
    let rig = Rig::new(true, true);
    let logins = names(&["rawphp"]);
    assert_eq!(
        rig.trackers.credential(REPO, &logins).unwrap().label(),
        "app:original-solutions"
    );
    rig.wall.fetch_add(2 * HOUR, Ordering::SeqCst);
    rig.github.mint.store(401, Ordering::SeqCst);
    assert_eq!(
        rig.trackers.git_token(REPO, &logins),
        Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
    );
}

#[test]
fn the_lease_source_gives_git_the_apps_token_where_it_reaches_the_repo_else_the_logins() {
    fn token_of(auth: &crate::git_auth::GitAuth) -> String {
        let mut command = std::process::Command::new("git");
        auth.apply(&mut command);
        let var = command
            .get_envs()
            .find(|(key, _)| *key == crate::git_auth::TOKEN_VAR)
            .and_then(|(_, value)| value)
            .expect("the token variable");
        var.to_string_lossy().into_owned()
    }
    let app = Rig::new(true, true);
    let source = lease_source(
        app.trackers.clone(),
        REPO.to_owned(),
        names(&["rawphp"]),
        app.dir.path().to_owned(),
    );
    app.trackers.credential(REPO, &names(&["rawphp"])).unwrap();
    let auth = source().expect("an auth");
    assert_eq!(auth.login(), "app:original-solutions");
    assert_eq!(token_of(&auth), "ghs_1");

    let none = Rig::new(true, false);
    let source = lease_source(
        none.trackers.clone(),
        REPO.to_owned(),
        names(&["rawphp"]),
        none.dir.path().to_owned(),
    );
    let auth = source().expect("an auth");
    assert_eq!(auth.login(), "rawphp");
    assert_eq!(token_of(&auth), LOGIN_TOKEN);
    none.secrets.set("github:rawphp", "  ").unwrap();
    assert!(source().is_none());
}

#[test]
fn the_lease_takes_the_choice_of_the_tracker_and_a_new_token_when_one_is_minted() {
    let rig = Rig::new(true, true);
    let logins = names(&["rawphp"]);
    rig.trackers.credential(REPO, &logins).unwrap();
    let held = |rig: &Rig| rig.trackers.git_token(REPO, &logins).unwrap();
    assert_eq!(
        held(&rig),
        ("app:original-solutions".to_owned(), "ghs_1".to_owned())
    );
    let mark = token_mark_in(&*rig.secrets, "rawphp").unwrap();
    assert_eq!(held(&rig).1, "ghs_1");
    rig.wall.fetch_add(HOUR - 60_000, Ordering::SeqCst);
    assert_eq!(held(&rig).1, "ghs_2");
    assert_eq!(token_mark_in(&*rig.secrets, "rawphp").unwrap(), mark);
    assert!(mark.is_some());
}

#[test]
fn without_an_app_the_lease_takes_the_first_login_with_a_token() {
    let rig = Rig::new(false, true);
    let logins = names(&["nobody", "rawphp"]);
    for _ in 0..2 {
        assert_eq!(
            rig.trackers.git_token(REPO, &logins),
            Some(("rawphp".to_owned(), LOGIN_TOKEN.to_owned()))
        );
        rig.trackers.credential(REPO, &logins).unwrap();
    }
    rig.secrets.set("github:nobody", "ghp_second").unwrap();
    rig.secrets.set("github:rawphp", "  ").unwrap();
    assert_eq!(
        rig.trackers.git_token(REPO, &logins),
        Some(("nobody".to_owned(), "ghp_second".to_owned()))
    );
}
