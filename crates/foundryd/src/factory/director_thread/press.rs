use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::IssueKey;
use serde_json::Value;

use super::acts::{Cards, Pressed};
use crate::factory::github::IssueHost;
use crate::factory::{Trackers, watched};
use crate::lock::lock;
use crate::store::Store;
use crate::sync::call::{CALL_LIMIT, loopback};

const LONGER_THAN_A_CARRIED_CALL: Duration = Duration::from_secs(30);

pub struct Presses {
    api: SocketAddr,
    store: Arc<Mutex<Store>>,
    trackers: Trackers,
}

impl Presses {
    pub fn new(api: SocketAddr, store: Arc<Mutex<Store>>, trackers: Trackers) -> Self {
        Self {
            api,
            store,
            trackers,
        }
    }
}

impl Cards for Presses {
    fn press(&self, path: &str, body: Option<&Value>) -> Pressed {
        let limit = CALL_LIMIT + LONGER_THAN_A_CARRIED_CALL;
        let agent: ureq::Agent = loopback(ureq::Agent::config_builder(), limit)
            .build()
            .into();
        let request = agent.post(format!("http://{}{path}", self.api));
        let sent = match body {
            Some(body) => request
                .content_type("application/json")
                .send(body.to_string()),
            None => request.send_empty(),
        };
        match sent {
            Ok(mut answer) => {
                let status = answer.status().as_u16();
                match answer.body_mut().read_to_vec() {
                    Ok(read) => Pressed::Answered {
                        status,
                        body: serde_json::from_slice(&read).unwrap_or(Value::Null),
                    },
                    Err(error) => Pressed::Lost(error.to_string()),
                }
            }
            Err(error) => Pressed::Lost(error.to_string()),
        }
    }

    fn labels(&self, repo: &str, issue: IssueKey) -> Option<Vec<String>> {
        let settings = lock(&self.store).settings().ok()?;
        let watched = watched(&settings)
            .into_iter()
            .find(|watched| watched.repo.eq_ignore_ascii_case(repo))?;
        let (gh, _) = self.trackers.tracker(&watched.repo, &watched.logins)?;
        let held = gh.issue_labels(&watched.repo, &[issue]).ok()?;
        held.get(&issue).map(|read| read.labels.clone())
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::mpsc;

    use axum::Router;
    use axum::extract::OriginalUri;
    use axum::http::StatusCode;
    use serde_json::json;

    use super::*;
    use crate::api::test_secrets::Switch;
    use crate::clock::FakeClock;
    use crate::factory::ledger::testing::open_store;

    fn presses(api: SocketAddr) -> (tempfile::TempDir, Presses) {
        let (dir, store) = open_store();
        let secrets = Arc::new(Switch::default());
        let trackers = Trackers::new(secrets, Arc::new(FakeClock::new()));
        (dir, Presses::new(api, store, trackers))
    }

    fn serve() -> SocketAddr {
        let (told, address) = mpsc::channel();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    told.send(listener.local_addr().unwrap()).unwrap();
                    let app = Router::new().fallback(
                        |OriginalUri(uri): OriginalUri, body: String| async move {
                            let heard = json!({ "path": uri.path(), "body": body });
                            (StatusCode::CONFLICT, heard.to_string())
                        },
                    );
                    axum::serve(listener, app).await.unwrap();
                });
        });
        address.recv().unwrap()
    }

    #[test]
    fn a_press_posts_the_body_and_gives_back_the_status_and_the_answer() {
        let (_dir, presses) = presses(serve());
        let sent = json!({ "text": "yes" });
        for (body, heard) in [(Some(&sent), sent.to_string()), (None, String::new())] {
            let Pressed::Answered { status, body } = presses.press("/api/a", body) else {
                panic!("the press was lost");
            };
            assert_eq!(status, 409);
            assert_eq!(body, json!({ "path": "/api/a", "body": heard }));
        }
    }

    #[test]
    fn a_press_nobody_answers_is_lost() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = free.local_addr().unwrap();
        drop(free);
        let (_dir, presses) = presses(address);
        assert!(matches!(presses.press("/api/a", None), Pressed::Lost(_)));
    }

    fn reading(answer: &str) -> (tempfile::TempDir, tempfile::TempDir, Presses) {
        let (dir, store) = open_store();
        let project = foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(1));
        {
            let mut store = lock(&store);
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.push(foundry_proto::settings::Project {
                id: project,
                name: "app".into(),
                repo: "https://github.com/acme/app".into(),
                login: None,
            });
            settings.project_factory.insert(
                project,
                foundry_proto::factory::ProjectFactory {
                    on: true,
                    logins: vec!["softfac-bot".into()],
                    ..Default::default()
                },
            );
            assert!(store.apply_settings(settings).unwrap());
        }
        let secrets = Arc::new(Switch::default());
        crate::secrets::Secrets::set(&*secrets, "github:softfac-bot", "t0ken").unwrap();
        let bin = tempfile::tempdir().unwrap();
        let named = json!({ "data": { "repository": { "nameWithOwner": "acme/app" } } });
        let gh = crate::factory::github::gh::testing::fake_gh(
            bin.path(),
            &format!(
                "case \"$*\" in\n*u12=https://github.com/acme/app/issues/12*) {answer} ;;\n\
                 *) printf '%s' '{named}' ;;\nesac"
            ),
        );
        let trackers = Trackers::new(secrets, Arc::new(FakeClock::new())).with_program(gh);
        let presses = Presses::new(([127, 0, 0, 1], 9).into(), store, trackers);
        (dir, bin, presses)
    }

    #[test]
    fn the_labels_are_those_github_gives_for_the_issue_of_the_projects_repo() {
        let held = json!({ "data": { "i12": {
            "number": 12,
            "state": "OPEN",
            "labels": { "nodes": [{ "name": "factory:stuck" }, { "name": "bug" }] },
        } } });
        let (_dir, _bin, presses) = reading(&format!("printf '%s' '{held}'"));
        assert_eq!(
            presses.labels("Acme/App", 12.into()),
            Some(vec!["factory:stuck".to_owned(), "bug".to_owned()])
        );
        assert_eq!(presses.labels("acme/other", 12.into()), None);
    }

    #[test]
    fn the_labels_are_not_known_when_github_fails_or_has_no_such_issue() {
        let missing = json!({ "data": { "i12": null } });
        for answer in [
            format!("printf '%s' '{missing}'"),
            "echo 'HTTP 502' >&2; exit 1".to_owned(),
        ] {
            let (_dir, _bin, presses) = reading(&answer);
            assert_eq!(presses.labels("acme/app", 12.into()), None, "{answer}");
        }
    }

    #[test]
    fn the_labels_of_a_repo_no_project_names_are_not_known() {
        let (_dir, presses) = presses(([127, 0, 0, 1], 9).into());
        assert_eq!(presses.labels("acme/app", 12.into()), None);
    }
}
