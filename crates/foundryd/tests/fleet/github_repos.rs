use foundryd::api;
use foundryd::github_http::{Http, Reply, Request};
use serde_json::{Value, json};

use crate::github_sign_in::{Served, TOKEN, linked};
use crate::*;

const WAIT: Duration = Duration::from_secs(20);

struct Echo;

impl Http for Echo {
    fn send(&self, request: &Request) -> Result<Reply, String> {
        assert_eq!(request.bearer, TOKEN);
        let (status, body) = match request.path.as_str() {
            "/user/repos?sort=pushed&direction=desc&per_page=100&page=1" => (
                200,
                json!([{
                    "owner": {"login": "acme"},
                    "name": "shop",
                    "default_branch": "main",
                    "private": true,
                    "pushed_at": "2027-01-01T00:00:00Z",
                    "archived": false,
                    "permissions": {"push": true},
                }]),
            ),
            "/repos/acme/shop" => (200, json!({"default_branch": "main"})),
            "/repos/acme/shop/contents/.dw/config.yml?ref=main" => {
                (404, json!({"message": "Not Found"}))
            }
            "/repos/acme/shop/commits?sha=main&per_page=1" => (200, json!([{"sha": "abc"}])),
            _ => (401, json!({"message": format!("bad token {TOKEN}")})),
        };
        Ok(Reply {
            status,
            body: body.to_string(),
            more: status == 200,
        })
    }

    fn api(&self) -> &str {
        "http://github.test"
    }
}

fn paths(machine: foundry_proto::ids::MachineId) -> [String; 2] {
    ["repos", "repo-config"].map(|last| format!("/api/machines/{machine}/github/{last}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repo_list_and_a_config_check_run_on_the_machine_that_holds_the_token() {
    let logged = Logged::everywhere();
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::with(a, api::carries, Arc::new(Echo)).await;
    let on_b = Served::with(b, api::carries, Arc::new(Echo)).await;
    on_b.hold("Octo-Cat");
    linked(a, b).await;

    let [list, config] = paths(b.id);
    let (status, text) = on_a
        .post(&list, &json!({"login": "octo-cat", "page": 1}))
        .await;
    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["repos"][0]["name"], "shop");
    assert_eq!(answer["next"], 2);

    let repo = json!({"login": "octo-cat", "owner": "acme", "name": "shop"});
    let (status, text) = on_a.post(&config, &repo).await;
    assert_eq!(status, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(answer["state"], "absent", "{text}");

    let (status, text) = on_a
        .post(&list, &json!({"login": "octo-cat", "page": 2}))
        .await;
    assert_eq!(status, 502, "{text}");
    assert!(!text.contains(TOKEN), "{text}");

    for path in paths(a.id) {
        let (status, text) = on_a.post(&path, &repo).await;
        assert_eq!(status, 422, "{text}");
    }
    for daemon in &fleet.daemons {
        for record in daemon.dump() {
            assert!(!record.contains(TOKEN), "a record holds the token");
        }
    }
    assert!(!logged.text().contains(TOKEN), "the log holds the token");
}

fn before_github_repos(path: &str) -> bool {
    !path.contains("/github/repo") && api::carries(path)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repo_list_naming_a_machine_without_the_routes_says_to_update_it() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::with(a, api::carries, Arc::new(Echo)).await;
    let _on_b = Served::with(b, before_github_repos, Arc::new(Echo)).await;
    linked(a, b).await;
    let name = a
        .settings()
        .machines
        .iter()
        .find(|machine| machine.id == b.id)
        .unwrap()
        .name
        .clone();
    for path in paths(b.id) {
        let (status, text) = on_a
            .post(
                &path,
                &json!({"login": "octo-cat", "owner": "acme", "name": "shop"}),
            )
            .await;
        assert_eq!(status, 503, "{path}: {text}");
        let answer: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            answer["error"],
            format!(
                "{name} runs an older Foundry, which cannot read your GitHub repos: update {name}"
            )
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repo_list_naming_a_machine_that_is_cut_off_is_503() {
    let fleet = Fleet::start_coordinated(2);
    let (a, b) = (&fleet.daemons[0], &fleet.daemons[1]);
    let on_a = Served::with(a, api::carries, Arc::new(Echo)).await;
    linked(a, b).await;
    fleet.cut(1);
    until(WAIT, "A sees B's link down", || {
        !a.peers.linked().contains(&b.id)
    })
    .await;
    for path in paths(b.id) {
        let (status, text) = on_a.post(&path, &json!({"login": "octo-cat"})).await;
        assert_eq!(status, 503, "{path}: {text}");
    }
}
