use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router, middleware};
use foundry_proto::ids::MachineId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::form_urlencoded::byte_serialize;

use super::accounts::refused;
use super::{Api, carry, error, unprocessable};
use crate::git_auth::usable_token;
use crate::github_http::{Http, Method, Reply, Request};
use crate::secrets::{Secrets, is_login};
use crate::sessions::claude::shell_quote;

const SETUP_TASK: &str = r#"Set this repo up for Foundry's factory. Find out how its dependencies are installed and how its tests run. Then add a `factory` block to `.dw/config.yml`, starting from what `"$FOUNDRY_BIN" factory init --login <login> --base <branch> --gate '<test command>'` prints, with the install commands under `provision`. Keep anything the file already holds. Run the install and test commands to check they pass, and run `"$FOUNDRY_BIN" factory check`. If you cannot find a test command, ask me. Open a pull request with the change and do not merge it."#;

struct Github {
    me: MachineId,
    secrets: Arc<dyn Secrets>,
    http: Arc<dyn Http>,
}

pub fn router(api: Api, me: MachineId, secrets: Arc<dyn Secrets>, http: Arc<dyn Http>) -> Router {
    bare(me, secrets, http).layer(middleware::from_fn_with_state(api, carry::carry))
}

pub(crate) fn bare(me: MachineId, secrets: Arc<dyn Secrets>, http: Arc<dyn Http>) -> Router {
    Router::new()
        .route("/api/machines/{id}/github/repos", post(repos))
        .route("/api/machines/{id}/github/repo-config", post(repo_config))
        .with_state(Arc::new(Github { me, secrets, http }))
}

#[derive(Deserialize)]
struct ReposWanted {
    login: String,
    #[serde(default = "first_page")]
    page: u32,
}

fn first_page() -> u32 {
    1
}

#[derive(Serialize)]
struct Repos {
    repos: Vec<Repo>,
    next: Option<u32>,
}

#[derive(Serialize)]
struct Repo {
    owner: String,
    name: String,
    default_branch: String,
    private: bool,
    pushed_at: Option<String>,
}

#[derive(Deserialize)]
struct ConfigWanted {
    login: String,
    owner: String,
    name: String,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum RepoConfig {
    Present {
        default_branch: String,
    },
    Absent {
        default_branch: String,
        setup_task: String,
    },
    Empty,
    Unknown,
}

async fn repos(State(github): State<Arc<Github>>, Path(id): Path<String>, body: Bytes) -> Response {
    answered(github, &id, &body, |github, wanted: ReposWanted| {
        if wanted.page == 0 {
            return unprocessable("the first page of repos is page 1".into()).into_response();
        }
        let token = match github.token(&wanted.login) {
            Ok(token) => token,
            Err(answer) => return *answer,
        };
        match github.list(&token, wanted.page) {
            Ok(repos) => Json(repos).into_response(),
            Err(failure) => {
                tracing::warn!(cause = %failure.cause(), "GitHub did not list a login's repos");
                error(StatusCode::BAD_GATEWAY, failure.sentence(&wanted.login))
            }
        }
    })
    .await
}

async fn repo_config(
    State(github): State<Arc<Github>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    answered(github, &id, &body, |github, wanted: ConfigWanted| {
        if !is_login(&wanted.owner) || !is_repo_name(&wanted.name) {
            return unprocessable("the request names no GitHub repo".into()).into_response();
        }
        let token = match github.token(&wanted.login) {
            Ok(token) => token,
            Err(answer) => return *answer,
        };
        let config = github.config(&token, &wanted).unwrap_or_else(|cause| {
            tracing::warn!(%cause, "GitHub did not say whether a repo has a factory config");
            RepoConfig::Unknown
        });
        Json(config).into_response()
    })
    .await
}

async fn answered<T: DeserializeOwned + Send + 'static>(
    github: Arc<Github>,
    id: &str,
    body: &[u8],
    answer: impl FnOnce(&Github, T) -> Response + Send + 'static,
) -> Response {
    if let Some(answer) = refused(github.me, id) {
        return answer;
    }
    let Ok(wanted) = serde_json::from_slice(body) else {
        return unprocessable("the request is missing a field or has one of the wrong kind".into())
            .into_response();
    };
    tokio::task::spawn_blocking(move || answer(&github, wanted))
        .await
        .unwrap_or_else(|cause| {
            tracing::error!(error = %cause, "a question to GitHub ended early");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "GitHub could not be asked; see the daemon log".into(),
            )
        })
}

fn is_repo_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

enum Failure {
    Unreachable(String),
    Refused(u16),
    RateLimited(u16),
}

impl Failure {
    fn of(reply: &Reply) -> Self {
        match reply.status {
            429 => Self::RateLimited(429),
            403 if says(reply, "rate limit") => Self::RateLimited(403),
            status @ (401 | 403) => Self::Refused(status),
            status => Self::Unreachable(format!("it answered {status}")),
        }
    }

    fn cause(&self) -> String {
        match self {
            Self::Unreachable(cause) => cause.clone(),
            Self::Refused(status) => format!("it refused the token with {status}"),
            Self::RateLimited(status) => format!("it rate limited the login with {status}"),
        }
    }

    fn sentence(&self, login: &str) -> String {
        match self {
            Self::Unreachable(_) => {
                "GitHub could not be reached, or gave no answer Foundry can read: try again".into()
            }
            Self::Refused(_) => {
                format!("GitHub refused the token of {login}: sign in with GitHub again")
            }
            Self::RateLimited(_) => {
                format!("GitHub has rate limited {login}: wait a few minutes, then try again")
            }
        }
    }
}

fn says(reply: &Reply, words: &str) -> bool {
    #[derive(Deserialize)]
    struct Message {
        message: String,
    }
    serde_json::from_str::<Message>(&reply.body)
        .is_ok_and(|said| said.message.to_ascii_lowercase().contains(words))
}

#[derive(Deserialize)]
struct Listed {
    name: String,
    owner: Owner,
    default_branch: String,
    private: bool,
    pushed_at: Option<String>,
    archived: bool,
    #[serde(default)]
    permissions: Permissions,
}

#[derive(Deserialize)]
struct Owner {
    login: String,
}

#[derive(Deserialize, Default)]
struct Permissions {
    #[serde(default)]
    push: bool,
}

#[derive(Deserialize)]
struct Found {
    default_branch: String,
}

#[derive(Deserialize)]
struct Contents {
    #[serde(rename = "type")]
    kind: String,
    encoding: String,
    content: String,
}

impl Github {
    fn token(&self, login: &str) -> Result<String, Box<Response>> {
        if !is_login(login) {
            return Err(unprocessable("the request names no GitHub login".into())
                .into_response()
                .into());
        }
        match usable_token(self.secrets.as_ref(), login) {
            Ok(Some(token)) => Ok(token),
            Ok(None) => Err(unprocessable(format!(
                "this machine holds no GitHub token for {login}"
            ))
            .into_response()
            .into()),
            Err(cause) => {
                tracing::warn!(error = %cause, "a login's GitHub token could not be read");
                Err(error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("the GitHub token of {login} could not be read; see the daemon log"),
                )
                .into())
            }
        }
    }

    fn get(&self, token: &str, path: String) -> Result<Reply, String> {
        self.http.send(&Request {
            method: Method::Get,
            path,
            bearer: token.to_owned(),
            body: None,
        })
    }

    fn list(&self, token: &str, page: u32) -> Result<Repos, Failure> {
        let path = format!("/user/repos?sort=pushed&direction=desc&per_page=100&page={page}");
        let reply = self.get(token, path).map_err(Failure::Unreachable)?;
        if reply.status != 200 {
            return Err(Failure::of(&reply));
        }
        let listed: Vec<Listed> = serde_json::from_str(&reply.body)
            .map_err(|_| Failure::Unreachable("its answer is not a list of repos".into()))?;
        Ok(Repos {
            repos: listed
                .into_iter()
                .filter(|repo| repo.permissions.push && !repo.archived)
                .map(|repo| Repo {
                    owner: repo.owner.login,
                    name: repo.name,
                    default_branch: repo.default_branch,
                    private: repo.private,
                    pushed_at: repo.pushed_at,
                })
                .collect(),
            next: reply.more.then(|| page.saturating_add(1)),
        })
    }

    fn config(&self, token: &str, wanted: &ConfigWanted) -> Result<RepoConfig, String> {
        let repo = format!("/repos/{}/{}", wanted.owner, wanted.name);
        let reply = self.get(token, repo.clone())?;
        if reply.status != 200 {
            return Err(format!("it answered {} for the repo", reply.status));
        }
        let Found { default_branch } = serde_json::from_str(&reply.body)
            .map_err(|_| "its answer for the repo names no default branch")?;
        let at: String = byte_serialize(default_branch.as_bytes()).collect();

        let reply = self.get(token, format!("{repo}/contents/.dw/config.yml?ref={at}"))?;
        let has_factory = match reply.status {
            200 => has_factory(&reply.body)?,
            404 => {
                let commits = self.get(token, format!("{repo}/commits?sha={at}&per_page=1"))?;
                if commits.status == 409 && says(&commits, "empty") {
                    return Ok(RepoConfig::Empty);
                }
                if !has_commits(&commits) {
                    return Err(format!(
                        "it answered 404 for the config and {} for the commits",
                        commits.status
                    ));
                }
                false
            }
            status => return Err(format!("it answered {status} for the config")),
        };
        Ok(if has_factory {
            RepoConfig::Present { default_branch }
        } else {
            RepoConfig::Absent {
                setup_task: setup_task(&wanted.login, &default_branch),
                default_branch,
            }
        })
    }
}

fn has_commits(reply: &Reply) -> bool {
    reply.status == 200
        && serde_json::from_str::<Vec<serde_json::Value>>(&reply.body)
            .is_ok_and(|commits| !commits.is_empty())
}

fn has_factory(body: &str) -> Result<bool, &'static str> {
    let file = serde_json::from_str::<Contents>(body)
        .ok()
        .filter(|file| file.kind == "file" && file.encoding == "base64")
        .ok_or("its answer for the config holds no file")?;
    let text = crate::base64::decode(&file.content)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or("the config is not text")?;
    let config: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&text).map_err(|_| "the config is not YAML")?;
    Ok(config.get("factory").is_some())
}

fn setup_task(login: &str, branch: &str) -> String {
    let plain = branch
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
    let branch = if plain {
        branch.to_owned()
    } else {
        shell_quote(branch)
    };
    SETUP_TASK
        .replace("<login>", login)
        .replace("<branch>", &branch)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod store {
    use super::*;
    use crate::secrets::{Edit, SecretsError};

    struct Unreadable;

    impl Secrets for Unreadable {
        fn get(&self, _: &str) -> Result<Option<String>, SecretsError> {
            Err(SecretsError::CannotList)
        }

        fn set(&self, _: &str, _: &str) -> Result<(), SecretsError> {
            unreachable!()
        }

        fn update(&self, _: &str, _: Edit<'_>) -> Result<(), SecretsError> {
            unreachable!()
        }

        fn names(&self) -> Result<Vec<String>, SecretsError> {
            Err(SecretsError::CannotList)
        }

        fn entries(&self) -> Result<std::collections::BTreeMap<String, String>, SecretsError> {
            Err(SecretsError::CannotList)
        }
    }

    struct Unasked;

    impl Http for Unasked {
        fn send(&self, _: &Request) -> Result<Reply, String> {
            unreachable!()
        }

        fn api(&self) -> &str {
            unreachable!()
        }
    }

    #[tokio::test]
    async fn a_store_that_cannot_be_read_is_a_500_and_not_a_login_that_is_not_held() {
        let me = MachineId(uuid::Uuid::new_v4());
        let github = Arc::new(Github {
            me,
            secrets: Arc::new(Unreadable),
            http: Arc::new(Unasked),
        });
        let path = || Path(me.to_string());
        let body = Bytes::from_static(br#"{"login":"octo-cat","owner":"acme","name":"shop"}"#);
        let list = repos(State(github.clone()), path(), body.clone()).await;
        assert_eq!(list.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let config = repo_config(State(github), path(), body).await;
        assert_eq!(config.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }
}
