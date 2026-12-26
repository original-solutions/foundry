use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::factory::{DirectorDecision, DirectorLearning, DirectorStop};
use foundry_proto::ids::ProjectId;
use foundry_proto::settings::{
    AnswersPerIssue, CompactAt, DaysKept, DirectorSettings, DisputedFindingMode, Edit, EditId,
    LEARNING_TEXT_RULE, NeedsInfoMode, SettingKey, SharedSettings, Stamp, StampKey, StuckRetryMode,
    learning_text,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{ApiError, Body, edit_status, on_store, parse_id, unprocessable, unprocessable_field};
use crate::coordinator::{Coordinator, CoordinatorError};
use crate::factory::director_records::{DECIDED_SAMPLE, newest_decided};
use crate::store::Store;

struct Held {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/director/settings", post(save))
        .route("/api/director/counts", get(counts))
        .route(
            "/api/director/learnings",
            get(list_learnings).post(add_learning),
        )
        .route(
            "/api/director/learnings/{project}/{number}",
            post(change_learning),
        )
        .route(
            "/api/director/learnings/{project}/{number}/remove",
            post(remove_learning),
        )
        .with_state(Arc::new(Held { coordinator, store }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorSaved {
    settings: DirectorSettings,
}

async fn save(
    State(held): State<Arc<Held>>,
    Body(mut sent): Body<Map<String, Value>>,
) -> Result<Response, ApiError> {
    let kept = on_store(&held.store, |store| store.settings())
        .await?
        .director;
    let mut words = Map::from(kept.clone());
    let loaded = match sent.remove("loaded") {
        Some(Value::Object(loaded)) => loaded,
        None => {
            return Err(unprocessable(
                "loaded is missing; send the Director values the page loaded beside the ones \
                 it saves"
                    .to_owned(),
            ));
        }
        Some(other) => {
            return Err(unprocessable(format!(
                "loaded takes the Director values the page loaded, not {other}"
            )));
        }
    };
    let changed: Vec<(&'static str, Value)> = values(&loaded, &sent)?
        .into_iter()
        .filter(|(name, value)| loaded.get(*name) != Some(value))
        .collect();
    if changed.is_empty() {
        return Ok(Json(DirectorSaved { settings: kept }).into_response());
    }
    let fields = changed.iter().map(|(name, _)| (*name).to_owned()).collect();
    for (name, value) in changed {
        words.insert(name.to_owned(), value);
    }
    let settings = DirectorSettings::from(words);
    match held
        .coordinator
        .edit(Edit::SetDirector {
            settings: settings.clone(),
            fields,
        })
        .await
    {
        Ok(_) => Ok(Json(DirectorSaved { settings }).into_response()),
        Err(e) => Err(ApiError::Rejected(edit_status(&e), e.to_string())),
    }
}

const NUMBER_WAIT: Duration = Duration::from_secs(10);

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorLearnings {
    learnings: Vec<DirectorLearning>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorLearningAdded {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    number: Option<u64>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorLearningSaved {}

#[derive(Deserialize)]
struct LearningsOf {
    project: String,
}

#[derive(Deserialize)]
struct LearningAdd {
    project: String,
    text: String,
    #[serde(default)]
    id: Option<EditId>,
}

#[derive(Deserialize)]
struct LearningText {
    text: String,
}

async fn held_settings(held: &Held) -> Result<SharedSettings, ApiError> {
    Ok(on_store(&held.store, |store| store.settings()).await?)
}

fn known_project(settings: &SharedSettings, text: &str) -> Result<ProjectId, ApiError> {
    let id = parse_id(text, "project", ProjectId)?;
    if settings.projects.iter().any(|p| p.id == id) {
        Ok(id)
    } else {
        Err(ApiError::NotFound(format!("no project {text:?} here")))
    }
}

fn learnings_project(settings: &SharedSettings, text: &str) -> Result<ProjectId, ApiError> {
    let id = parse_id(text, "project", ProjectId)?;
    let held = settings.projects.iter().any(|p| p.id == id)
        || settings
            .learnings
            .get(&id)
            .is_some_and(|learnings| !learnings.is_empty());
    if held {
        Ok(id)
    } else {
        Err(ApiError::NotFound(format!("no project {text:?} here")))
    }
}

fn known_number(
    settings: &SharedSettings,
    project: ProjectId,
    number: u64,
) -> Result<(), ApiError> {
    if settings
        .learnings
        .get(&project)
        .is_some_and(|learnings| learnings.contains_key(&number))
    {
        Ok(())
    } else {
        Err(ApiError::NotFound(format!("no learning {number} here")))
    }
}

fn checked_text(text: &str) -> Result<(), ApiError> {
    learning_text(text)
        .map(|_| ())
        .map_err(|rule| unprocessable_field(rule.to_owned(), "text"))
}

pub(super) fn learning_refusal(error: CoordinatorError) -> ApiError {
    if let CoordinatorError::Refused {
        reason,
        field: Some(field),
    }
    | CoordinatorError::Conflict {
        reason,
        field: Some(field),
        ..
    } = &error
    {
        match field.as_str() {
            "text" => return unprocessable_field(LEARNING_TEXT_RULE.to_owned(), "text"),
            "project" | "number" => return ApiError::NotFound(reason.clone()),
            _ => {}
        }
    }
    ApiError::Rejected(edit_status(&error), error.to_string())
}

struct Added {
    project: ProjectId,
    number: u64,
    text: String,
}

fn added_under(settings: &SharedSettings, stamp: Stamp) -> Option<Added> {
    settings.learnings.iter().find_map(|(project, learnings)| {
        learnings.iter().find_map(|(number, learning)| {
            (settings
                .stamps
                .get(&StampKey::Setting(SettingKey::Learning(*project, *number)))
                == Some(&stamp))
            .then(|| Added {
                project: *project,
                number: *number,
                text: learning.text.clone(),
            })
        })
    })
}

async fn wait_for_added(
    store: &Arc<Mutex<Store>>,
    stamp: Stamp,
    within: Duration,
) -> Option<Added> {
    let mut changes = crate::lock::lock(store).changes();
    let look = async {
        loop {
            let settings = on_store(store, |store| store.settings()).await.ok()?;
            if let Some(added) = added_under(&settings, stamp) {
                return Some(added);
            }
            changes.changed().await.ok()?;
        }
    };
    tokio::time::timeout(within, look).await.ok().flatten()
}

fn same_add(added: Option<Added>, project: ProjectId, text: &str) -> Result<u64, ApiError> {
    match added {
        Some(added) if added.project == project && added.text == text.trim() => Ok(added.number),
        _ => Err(ApiError::Refused {
            status: axum::http::StatusCode::CONFLICT,
            message: "this id was used for another learning; send the add under a new id".into(),
            field: Some("id".into()),
            runs: Vec::new(),
        }),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorCount {
    decided: u32,
    unchanged: u32,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorCounts {
    needs_info: DirectorCount,
    stuck_retry: DirectorCount,
}

fn counted(decisions: &[DirectorDecision]) -> DirectorCount {
    let unchanged = decisions
        .iter()
        .filter(|decision| matches!(decision, DirectorDecision::Sent { .. }))
        .count();
    DirectorCount {
        decided: u32::try_from(decisions.len()).unwrap_or(u32::MAX),
        unchanged: u32::try_from(unchanged).unwrap_or(u32::MAX),
    }
}

async fn counts(
    State(held): State<Arc<Held>>,
    Query(of): Query<LearningsOf>,
) -> Result<Response, ApiError> {
    let settings = held_settings(&held).await?;
    let project = known_project(&settings, &of.project)?;
    let repo = settings
        .projects
        .iter()
        .find(|p| p.id == project)
        .and_then(|p| crate::factory::github_repo(&p.repo))
        .unwrap_or_default();
    let (needs_info, stuck_retry) = on_store(&held.store, move |store| {
        Ok((
            newest_decided(
                store,
                &repo,
                |stop| matches!(stop, DirectorStop::NeedsInfo { .. }),
                DECIDED_SAMPLE,
            )?,
            newest_decided(
                store,
                &repo,
                |stop| matches!(stop, DirectorStop::StuckRetry { .. }),
                DECIDED_SAMPLE,
            )?,
        ))
    })
    .await?;
    Ok(Json(DirectorCounts {
        needs_info: counted(&needs_info),
        stuck_retry: counted(&stuck_retry),
    })
    .into_response())
}

async fn list_learnings(
    State(held): State<Arc<Held>>,
    Query(of): Query<LearningsOf>,
) -> Result<Response, ApiError> {
    let settings = held_settings(&held).await?;
    let project = learnings_project(&settings, &of.project)?;
    let learnings = settings
        .learnings
        .get(&project)
        .into_iter()
        .flatten()
        .map(|(number, learning)| DirectorLearning {
            number: *number,
            text: learning.text.clone(),
        })
        .collect();
    Ok(Json(DirectorLearnings { learnings }).into_response())
}

async fn add_learning(
    State(held): State<Arc<Held>>,
    Body(add): Body<LearningAdd>,
) -> Result<Response, ApiError> {
    let settings = held_settings(&held).await?;
    let project = known_project(&settings, &add.project)?;
    checked_text(&add.text)?;
    let id = add.id.unwrap_or_else(EditId::random);
    if let Some(stamp) = settings.numbered.get(&id) {
        let number = same_add(added_under(&settings, *stamp), project, &add.text)?;
        return Ok(Json(DirectorLearningAdded {
            number: Some(number),
        })
        .into_response());
    }
    let stamp = held
        .coordinator
        .edit_as(
            id,
            Edit::AddLearning {
                project,
                text: add.text.clone(),
            },
        )
        .await
        .map_err(learning_refusal)?;
    let number = match wait_for_added(&held.store, stamp, NUMBER_WAIT).await {
        Some(added) => Some(same_add(Some(added), project, &add.text)?),
        None => None,
    };
    Ok(Json(DirectorLearningAdded { number }).into_response())
}

async fn change_learning(
    State(held): State<Arc<Held>>,
    Path((project, number)): Path<(String, u64)>,
    Body(change): Body<LearningText>,
) -> Result<Response, ApiError> {
    let settings = held_settings(&held).await?;
    let project = known_project(&settings, &project)?;
    known_number(&settings, project, number)?;
    checked_text(&change.text)?;
    held.coordinator
        .edit(Edit::SetLearning {
            project,
            number,
            text: change.text,
        })
        .await
        .map_err(learning_refusal)?;
    Ok(Json(DirectorLearningSaved {}).into_response())
}

async fn remove_learning(
    State(held): State<Arc<Held>>,
    Path((project, number)): Path<(String, u64)>,
) -> Result<Response, ApiError> {
    let settings = held_settings(&held).await?;
    let project = learnings_project(&settings, &project)?;
    known_number(&settings, project, number)?;
    held.coordinator
        .edit(Edit::RemoveLearning { project, number })
        .await
        .map_err(learning_refusal)?;
    Ok(Json(DirectorLearningSaved {}).into_response())
}

fn values(
    base: &Map<String, Value>,
    sent: &Map<String, Value>,
) -> Result<Vec<(&'static str, Value)>, ApiError> {
    let fields = DirectorSettings::FIELDS;
    if let Some(other) = sent
        .iter()
        .find(|(name, value)| !fields.contains(&name.as_str()) && base.get(*name) != Some(value))
        .map(|(name, _)| name)
    {
        let [
            needs_info,
            stuck_retry,
            answers_per_issue,
            paused,
            disputed_finding,
            compact_at,
            days_kept,
        ] = fields;
        return Err(unprocessable(format!(
            "{other} is not a Director setting; send {needs_info}, {stuck_retry}, \
             {answers_per_issue}, {paused}, {disputed_finding}, {compact_at} and {days_kept}"
        )));
    }
    let [
        needs_info,
        stuck_retry,
        answers_per_issue,
        paused,
        disputed_finding,
        compact_at,
        days_kept,
    ] = fields;
    Ok(vec![
        field::<NeedsInfoMode>(base, sent, needs_info, "off or draft")?,
        field::<StuckRetryMode>(base, sent, stuck_retry, "off, draft or send")?,
        field::<AnswersPerIssue>(base, sent, answers_per_issue, "a whole number from 1 to 5")?,
        field::<bool>(base, sent, paused, "true or false")?,
        field::<DisputedFindingMode>(base, sent, disputed_finding, "off or rule")?,
        field::<CompactAt>(
            base,
            sent,
            compact_at,
            "a whole number of tokens from 50000 to 500000",
        )?,
        field::<DaysKept>(base, sent, days_kept, "a whole number of days from 1 to 14")?,
    ])
}

fn field<T: DeserializeOwned + Serialize>(
    base: &Map<String, Value>,
    sent: &Map<String, Value>,
    name: &'static str,
    takes: &str,
) -> Result<(&'static str, Value), ApiError> {
    let value = sent
        .get(name)
        .ok_or_else(|| unprocessable_field(format!("{name} is missing; it takes {takes}"), name))?;
    let unchanged = base.get(name) == Some(value);
    let read_back = || {
        serde_json::from_value::<T>(value.clone())
            .ok()
            .and_then(|read| serde_json::to_value(read).ok())
            .is_some_and(|back| back == *value)
    };
    if unchanged || read_back() {
        Ok((name, value.clone()))
    } else {
        Err(unprocessable_field(
            format!("{name} takes {takes}, not {value}"),
            name,
        ))
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::io;
    use std::sync::Mutex;
    use std::time::Duration;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::{
        AnswersPerIssue, DisputedFindingMode, Machine, NeedsInfoMode, SharedSettings,
        StuckRetryMode,
    };
    use futures::future::BoxFuture;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
            Box::pin(async { Err(io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines.push(Machine {
                id: me,
                name: "studio".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            });
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let app = router(coordinator, store.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                store,
                addr,
                _server: server,
            }
        }

        fn hold(&self, director: DirectorSettings) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.director = director;
            store.apply_settings(held).unwrap();
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        async fn post(&self, body: &Value) -> (u16, Value) {
            let mut body = body.clone();
            if body.get("loaded").is_none() {
                body["loaded"] = serde_json::to_value(&self.settings().director).unwrap();
            }
            self.send(&body).await
        }

        async fn send(&self, body: &Value) -> (u16, Value) {
            let body = body.to_string();
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST /api/director/settings HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                .await
                .expect("the route answers in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
            )
        }

        async fn refused(&self, body: Value) -> (String, Value) {
            let before = self.settings();
            let (status, answer) = self.post(&body).await;
            assert_eq!(status, 422, "{body} answered {answer}");
            let after = self.settings();
            assert_eq!(after.seq, before.seq, "{body} was sent");
            assert_eq!(after.director, before.director, "{body} was saved");
            (
                answer["error"].as_str().unwrap_or_default().to_owned(),
                answer["field"].clone(),
            )
        }
    }

    fn whole(field: &str, value: Value) -> Value {
        let mut body = serde_json::json!({
            "needs_info": "off",
            "stuck_retry": "off",
            "answers_per_issue": 1,
            "paused": false,
            "disputed_finding": "off",
            "compact_at": 150000,
            "days_kept": 7,
        });
        body[field] = value;
        body
    }

    mod director {
        use super::*;

        #[tokio::test]
        async fn a_save_stores_all_four_values_through_the_coordinator_and_answers_them() {
            let served = Served::new().await;
            let before = served.settings();
            assert_eq!(before.director, DirectorSettings::default());

            let body = serde_json::json!({
                "needs_info": "off",
                "stuck_retry": "off",
                "answers_per_issue": 4,
                "paused": true,
                "disputed_finding": "rule",
                "compact_at": 150000,
                "days_kept": 7,
            });
            let (status, answer) = served.post(&body).await;

            assert_eq!(status, 200, "{answer}");
            let wanted = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(4).unwrap(),
                true,
                DisputedFindingMode::Rule,
            );
            assert_eq!(answer, serde_json::json!({ "settings": body }));
            let after = served.settings();
            assert_eq!(after.director, wanted);
            assert!(after.seq > before.seq);
            assert!(
                after.stamps.keys().any(|key| key.setting().is_director()),
                "{:?}",
                after.stamps
            );
        }

        #[tokio::test]
        async fn a_save_without_the_values_the_page_loaded_is_422_and_sends_nothing() {
            let served = Served::new().await;
            served.hold(DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(1).unwrap(),
                true,
                DisputedFindingMode::Off,
            ));
            let before = served.settings();

            let body = whole("answers_per_issue", Value::from(2));
            let (status, answer) = served.send(&body).await;

            assert_eq!(status, 422, "{answer}");
            let error = answer["error"].as_str().unwrap_or_default();
            assert!(error.starts_with("loaded is missing"), "{error}");
            let after = served.settings();
            assert_eq!(after.seq, before.seq, "{body} was sent");
            assert_eq!(after.director, before.director);
        }

        fn loaded(body: Value, loaded: Value) -> Value {
            let mut body = body;
            body["loaded"] = loaded;
            body
        }

        #[tokio::test]
        async fn a_page_behind_the_fleet_lands_only_what_it_changed_from_the_values_it_loaded() {
            let served = Served::new().await;
            served.hold(DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(1).unwrap(),
                true,
                DisputedFindingMode::Off,
            ));
            let page = whole("paused", Value::Bool(false));

            let body = loaded(whole("answers_per_issue", Value::from(2)), page.clone());
            let (status, answer) = served.post(&body).await;

            assert_eq!(status, 200, "{answer}");
            let wanted = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(2).unwrap(),
                true,
                DisputedFindingMode::Off,
            );
            assert_eq!(served.settings().director, wanted);
            assert_eq!(answer["settings"], serde_json::to_value(&wanted).unwrap());

            let lift = loaded(whole("answers_per_issue", Value::from(2)), {
                let mut was = page.clone();
                was["answers_per_issue"] = Value::from(2);
                was["paused"] = Value::Bool(true);
                was
            });
            assert_eq!(served.post(&lift).await.0, 200);
            assert!(!served.settings().director.paused);
        }

        #[tokio::test]
        async fn a_press_the_copy_here_already_holds_still_lands_when_the_page_changed_it() {
            let served = Served::new().await;
            let paused = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(1).unwrap(),
                true,
                DisputedFindingMode::Off,
            );
            served.hold(paused.clone());
            let before = served.settings();

            let body = loaded(
                whole("paused", Value::Bool(true)),
                whole("paused", Value::Bool(false)),
            );
            let (status, answer) = served.post(&body).await;

            assert_eq!(status, 200, "{answer}");
            let after = served.settings();
            assert!(
                after.seq > before.seq,
                "{body} was not sent to the coordinator"
            );
            assert_eq!(after.director, paused);
        }

        #[tokio::test]
        async fn a_save_that_changes_nothing_from_the_values_it_loaded_sends_no_edit() {
            let served = Served::new().await;
            let held = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::new(3).unwrap(),
                false,
                DisputedFindingMode::Off,
            );
            served.hold(held.clone());
            let before = served.settings();
            let page = whole("paused", Value::Bool(false));

            let (status, answer) = served.post(&loaded(page.clone(), page)).await;

            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.settings().seq, before.seq);
            assert_eq!(answer["settings"], serde_json::to_value(&held).unwrap());
        }

        #[tokio::test]
        async fn what_the_page_loaded_is_what_a_value_is_checked_against() {
            let served = Served::new().await;
            served.hold(
                serde_json::from_value(serde_json::json!({
                    "needs_info": "off",
                    "stuck_retry": "off",
                    "answers_per_issue": 1,
                    "paused": false,
                    "budget": 5,
                }))
                .unwrap(),
            );
            let page = serde_json::json!({
                "needs_info": "off",
                "stuck_retry": "off",
                "answers_per_issue": 9,
                "paused": false,
                "disputed_finding": "off",
                "compact_at": 150000,
                "days_kept": 7,
                "budget": 4,
            });
            let mut pause = page.clone();
            pause["paused"] = Value::Bool(true);

            let (status, answer) = served.post(&loaded(pause, page.clone())).await;

            assert_eq!(status, 200, "{answer}");
            let held = serde_json::to_value(&served.settings().director).unwrap();
            assert_eq!(
                held,
                serde_json::json!({
                    "needs_info": "off",
                    "stuck_retry": "off",
                    "answers_per_issue": 1,
                    "paused": true,
                    "budget": 5,
                })
            );

            let mut changed = page.clone();
            changed["budget"] = Value::from(6);
            let (error, _) = served.refused(loaded(changed, page.clone())).await;
            assert!(
                error.starts_with("budget is not a Director setting"),
                "{error}"
            );
            let mut changed = page.clone();
            changed["answers_per_issue"] = Value::from(8);
            let (_, field) = served.refused(loaded(changed, page)).await;
            assert_eq!(field, "answers_per_issue");
        }

        #[tokio::test]
        async fn loaded_that_is_not_the_values_the_page_loaded_is_422() {
            let served = Served::new().await;
            for wrong in [Value::from(1), Value::from("off"), Value::Array(Vec::new())] {
                let (error, _) = served
                    .refused(loaded(whole("paused", Value::Bool(true)), wrong))
                    .await;
                assert!(error.starts_with("loaded takes"), "{error}");
            }
        }

        #[tokio::test]
        async fn a_save_back_to_the_defaults_reads_as_never_saved() {
            let served = Served::new().await;
            let paused = whole("paused", Value::Bool(true));
            assert_eq!(served.post(&paused).await.0, 200);
            let (status, answer) = served.post(&whole("paused", Value::Bool(false))).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.settings().director, DirectorSettings::default());
        }

        #[tokio::test]
        async fn a_mode_word_it_does_not_know_is_422_naming_its_field() {
            let served = Served::new().await;
            for (field, value) in [
                ("needs_info", Value::from("maybe")),
                ("needs_info", Value::from("Off")),
                ("needs_info", Value::from(1)),
                ("stuck_retry", Value::from("always")),
                ("stuck_retry", Value::Null),
                ("disputed_finding", Value::from("maybe")),
            ] {
                let (error, named) = served.refused(whole(field, value.clone())).await;
                assert_eq!(named, field, "{value}: {error}");
                assert!(error.contains(field), "{value}: {error}");
                assert!(!error.contains("not built yet"), "{value}: {error}");
            }
        }

        #[tokio::test]
        async fn a_needs_info_draft_is_saved_through_the_coordinator_and_answered() {
            let served = Served::new().await;
            let (status, answer) = served.post(&whole("needs_info", "draft".into())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["needs_info"], "draft", "{answer}");
            assert_eq!(served.settings().director.needs_info, NeedsInfoMode::Draft);

            let (status, answer) = served.post(&whole("needs_info", "off".into())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.settings().director.needs_info, NeedsInfoMode::Off);
        }

        #[tokio::test]
        async fn a_mode_already_held_is_kept_so_pause_still_saves_beside_it() {
            let served = Served::new().await;
            let held = DirectorSettings::new(
                NeedsInfoMode::Draft,
                StuckRetryMode::Draft,
                AnswersPerIssue::default(),
                false,
                DisputedFindingMode::Off,
            );
            served.hold(held.clone());
            let mut body = whole("paused", Value::Bool(true));
            body["needs_info"] = "draft".into();
            body["stuck_retry"] = "draft".into();
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            let mut paused = held.clone();
            paused.paused = true;
            assert_eq!(served.settings().director, paused);

            body["stuck_retry"] = "send".into();
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.settings().director.stuck_retry, StuckRetryMode::Send);

            let held_send = DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Send,
                AnswersPerIssue::default(),
                false,
                DisputedFindingMode::Off,
            );
            served.hold(held_send.clone());
            let mut kept_send = whole("paused", Value::Bool(true));
            kept_send["stuck_retry"] = "send".into();
            let (status, answer) = served.post(&kept_send).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.settings().director.stuck_retry, StuckRetryMode::Send);
        }

        #[tokio::test]
        async fn a_save_onto_a_director_from_a_later_build_changes_only_what_it_sends_different() {
            let served = Served::new().await;
            let later = serde_json::json!({
                "needs_info": "ask",
                "stuck_retry": "draft",
                "answers_per_issue": 9,
                "paused": false,
                "disputed_finding": "off",
                "compact_at": 150000,
                "days_kept": 7,
                "budget": 4,
            });
            served.hold(serde_json::from_value(later.clone()).unwrap());
            let stored = || serde_json::to_value(served.settings().director).unwrap();

            let mut pause = later.clone();
            pause["paused"] = Value::Bool(true);
            let (status, answer) = served.post(&pause).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(stored(), pause);
            assert_eq!(answer["settings"], pause);

            let form = serde_json::json!({
                "needs_info": "ask",
                "stuck_retry": "draft",
                "answers_per_issue": 2,
                "paused": true,
                "disputed_finding": "off",
                "compact_at": 150000,
                "days_kept": 7,
            });
            let (status, answer) = served.post(&form).await;
            assert_eq!(status, 200, "{answer}");
            let mut wanted = pause.clone();
            wanted["answers_per_issue"] = 2.into();
            assert_eq!(stored(), wanted);
            assert_eq!(answer["settings"], wanted);

            let mut off = form.clone();
            off["needs_info"] = "off".into();
            let (status, answer) = served.post(&off).await;
            assert_eq!(status, 200, "{answer}");
            wanted["needs_info"] = "off".into();
            assert_eq!(stored(), wanted);

            let mut budget = wanted.clone();
            budget["budget"] = 5.into();
            let (error, _) = served.refused(budget).await;
            assert!(
                error.contains("budget is not a Director setting"),
                "{error}"
            );
            let mut ask = wanted.clone();
            ask["needs_info"] = "ask".into();
            let (error, named) = served.refused(ask).await;
            assert_eq!(named, "needs_info", "{error}");
            assert_eq!(stored(), wanted);
        }

        #[tokio::test]
        async fn a_value_this_build_reads_as_another_is_kept_until_the_save_changes_it() {
            let served = Served::new().await;
            let odd = serde_json::json!({
                "needs_info": "off",
                "stuck_retry": "",
                "answers_per_issue": 4.0,
                "paused": false,
                "disputed_finding": "off",
                "compact_at": 150000,
                "days_kept": 7,
            });
            served.hold(serde_json::from_value(odd.clone()).unwrap());
            let mut pause = odd.clone();
            pause["paused"] = Value::Bool(true);
            let (status, answer) = served.post(&pause).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                serde_json::to_value(served.settings().director).unwrap(),
                pause
            );

            let (status, answer) = served
                .post(&serde_json::json!({
                    "needs_info": "off",
                    "stuck_retry": "off",
                    "answers_per_issue": 3,
                    "paused": true,
                    "disputed_finding": "off",
                    "compact_at": 150000,
                    "days_kept": 7,
                }))
                .await;
            assert_eq!(status, 200, "{answer}");
            let director = served.settings().director;
            assert!(!director.has_unread(), "{director:?}");
            assert_eq!(director.answers_per_issue.get(), 3);
        }

        #[tokio::test]
        async fn answers_per_issue_outside_one_to_five_is_422_naming_it() {
            let served = Served::new().await;
            for value in [
                Value::from(0),
                Value::from(6),
                Value::from(-1),
                Value::from(2.5),
                Value::from("3"),
            ] {
                let (error, named) = served
                    .refused(whole("answers_per_issue", value.clone()))
                    .await;
                assert_eq!(named, "answers_per_issue", "{value}: {error}");
                assert!(error.contains("1 to 5"), "{value}: {error}");
            }
            for count in 1..=5 {
                let (status, answer) = served.post(&whole("answers_per_issue", count.into())).await;
                assert_eq!(status, 200, "{count}: {answer}");
            }
        }

        #[tokio::test]
        async fn paused_that_is_no_true_or_false_is_422_naming_it() {
            let served = Served::new().await;
            let (error, named) = served.refused(whole("paused", "yes".into())).await;
            assert_eq!(named, "paused", "{error}");
        }

        #[tokio::test]
        async fn each_value_is_sent_whole_and_nothing_else_is_taken() {
            let served = Served::new().await;
            for left_out in [
                "needs_info",
                "stuck_retry",
                "answers_per_issue",
                "paused",
                "disputed_finding",
                "compact_at",
                "days_kept",
            ] {
                let mut body = whole("paused", Value::Bool(true));
                body.as_object_mut().unwrap().remove(left_out);
                let (error, _) = served.refused(body).await;
                assert!(error.contains(left_out), "{left_out}: {error}");
            }
            let mut body = whole("paused", Value::Bool(true));
            body["learnings"] = Value::Bool(true);
            let (error, _) = served.refused(body).await;
            assert!(error.contains("learnings"), "{error}");
        }
    }

    mod director_learnings {
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::{
            LEARNING_TEXT_RULE, Learning, Project, SettingKey, Stamp, StampKey,
        };

        use super::super::wait_for_added;
        use super::*;

        impl Served {
            fn project(&self) -> ProjectId {
                let mut store = self.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                let id = ProjectId::random();
                held.projects.push(Project {
                    id,
                    name: "demo".into(),
                    repo: "acme/demo".into(),
                });
                store.apply_settings(held).unwrap();
                id
            }

            async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
                let body = body.map(Value::to_string).unwrap_or_default();
                let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
                let request = format!(
                    "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    self.addr,
                    body.len()
                );
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                    .await
                    .expect("the route answers in time")
                    .unwrap();
                let response = String::from_utf8(response).unwrap();
                let (head, body) = response.split_once("\r\n\r\n").unwrap();
                (
                    head.split(' ').nth(1).unwrap().parse().unwrap(),
                    serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
                )
            }

            async fn list(&self, project: ProjectId) -> (u16, Value) {
                self.call(
                    "GET",
                    &format!("/api/director/learnings?project={project}"),
                    None,
                )
                .await
            }

            async fn add(&self, project: ProjectId, text: &str) -> (u16, Value) {
                let body = serde_json::json!({ "project": project.to_string(), "text": text });
                self.call("POST", "/api/director/learnings", Some(&body))
                    .await
            }

            async fn change(&self, project: ProjectId, number: u64, text: &str) -> (u16, Value) {
                let body = serde_json::json!({ "text": text });
                self.call(
                    "POST",
                    &format!("/api/director/learnings/{project}/{number}"),
                    Some(&body),
                )
                .await
            }

            async fn remove(&self, project: ProjectId, number: u64) -> (u16, Value) {
                self.call(
                    "POST",
                    &format!("/api/director/learnings/{project}/{number}/remove"),
                    None,
                )
                .await
            }

            fn texts(&self, project: ProjectId) -> Vec<(u64, String)> {
                self.settings()
                    .learnings
                    .get(&project)
                    .map(|learnings| {
                        learnings
                            .iter()
                            .map(|(n, l)| (*n, l.text.clone()))
                            .collect()
                    })
                    .unwrap_or_default()
            }
        }

        #[tokio::test]
        async fn a_removed_projects_learnings_are_listed_and_removed_but_not_added_to_or_changed() {
            let served = Served::new().await;
            let project = served.project();
            assert_eq!(served.add(project, "first").await.0, 200);
            assert_eq!(served.add(project, "second").await.0, 200);
            {
                let mut store = served.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.projects.retain(|p| p.id != project);
                store.apply_settings(held).unwrap();
            }
            let (status, answer) = served.list(project).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer,
                serde_json::json!({ "learnings": [
                    { "number": 1, "text": "first" },
                    { "number": 2, "text": "second" },
                ] })
            );
            assert_eq!(served.add(project, "third").await.0, 404);
            assert_eq!(served.change(project, 1, "x").await.0, 404);
            let (status, answer) = served.remove(project, 1).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.texts(project), vec![(2, "second".to_owned())]);
            assert_eq!(served.remove(project, 2).await.0, 200);
            assert_eq!(served.texts(project), Vec::new());
            assert_eq!(served.list(project).await.0, 404);
        }

        #[tokio::test]
        async fn an_add_sent_again_under_its_id_answers_the_same_number_and_adds_nothing() {
            let served = Served::new().await;
            let project = served.project();
            let id = uuid::Uuid::new_v4().to_string();
            let body = serde_json::json!({
                "project": project.to_string(),
                "text": "Read the whole thread.",
                "id": id,
            });
            let (status, first) = served
                .call("POST", "/api/director/learnings", Some(&body))
                .await;
            assert_eq!(status, 200, "{first}");
            assert_eq!(first, serde_json::json!({ "number": 1 }));
            let (status, again) = served
                .call("POST", "/api/director/learnings", Some(&body))
                .await;
            assert_eq!(status, 200, "{again}");
            assert_eq!(again, serde_json::json!({ "number": 1 }));
            assert_eq!(
                served.texts(project),
                vec![(1, "Read the whole thread.".to_owned())]
            );
            let (status, other) = served.add(project, "Read the whole thread.").await;
            assert_eq!(status, 200, "{other}");
            assert_eq!(other, serde_json::json!({ "number": 2 }));
        }

        #[tokio::test]
        async fn an_add_under_an_id_already_used_for_another_text_or_project_is_refused_naming_id()
        {
            let served = Served::new().await;
            let project = served.project();
            let other = served.project();
            let id = uuid::Uuid::new_v4().to_string();
            let body = |project: ProjectId, text: &str| serde_json::json!({ "project": project.to_string(), "text": text, "id": id });
            let (status, first) = served
                .call(
                    "POST",
                    "/api/director/learnings",
                    Some(&body(project, "Read the whole thread.")),
                )
                .await;
            assert_eq!(status, 200, "{first}");
            for (project, text) in [
                (project, "Name the file."),
                (other, "Read the whole thread."),
            ] {
                let started = std::time::Instant::now();
                let (status, answer) = served
                    .call(
                        "POST",
                        "/api/director/learnings",
                        Some(&body(project, text)),
                    )
                    .await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(answer["field"], "id", "{answer}");
                assert!(started.elapsed() < Duration::from_secs(2), "{answer}");
            }
            assert_eq!(
                served.texts(project),
                vec![(1, "Read the whole thread.".to_owned())]
            );
            assert_eq!(served.texts(other), Vec::new());
        }

        #[tokio::test]
        async fn an_add_whose_id_the_coordinator_numbered_for_another_learning_is_refused_naming_id_after_the_wait()
         {
            let served = Served::new().await;
            let project = served.project();
            let other = served.project();
            let id = uuid::Uuid::new_v4().to_string();
            let body = |project: ProjectId, text: &str| serde_json::json!({ "project": project.to_string(), "text": text, "id": id });
            let (status, first) = served
                .call(
                    "POST",
                    "/api/director/learnings",
                    Some(&body(project, "Read the whole thread.")),
                )
                .await;
            assert_eq!(status, 200, "{first}");
            for (project, text) in [
                (project, "Name the file."),
                (other, "Read the whole thread."),
            ] {
                {
                    let mut store = served.store.lock().unwrap();
                    let mut held = store.settings().unwrap();
                    held.seq += 1;
                    held.numbered.clear();
                    store.apply_settings(held).unwrap();
                }
                let (status, answer) = served
                    .call(
                        "POST",
                        "/api/director/learnings",
                        Some(&body(project, text)),
                    )
                    .await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(answer["field"], "id", "{answer}");
            }
            assert_eq!(
                served.texts(project),
                vec![(1, "Read the whole thread.".to_owned())]
            );
            assert_eq!(served.texts(other), Vec::new());
        }

        #[tokio::test]
        async fn an_add_with_an_id_that_is_not_a_uuid_is_refused() {
            let served = Served::new().await;
            let project = served.project();
            let body = serde_json::json!({
                "project": project.to_string(),
                "text": "Read the whole thread.",
                "id": "seven",
            });
            let (status, answer) = served
                .call("POST", "/api/director/learnings", Some(&body))
                .await;
            assert!((400..500).contains(&status), "{status} {answer}");
            assert_eq!(served.texts(project), Vec::new());
        }

        #[tokio::test]
        async fn a_project_with_no_learnings_lists_none() {
            let served = Served::new().await;
            let project = served.project();
            let (status, answer) = served.list(project).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer, serde_json::json!({ "learnings": [] }));
        }

        #[tokio::test]
        async fn the_list_is_in_number_order() {
            let served = Served::new().await;
            let project = served.project();
            {
                let mut store = served.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                let learnings = held.learnings.entry(project).or_default();
                for n in [10, 2, 3] {
                    learnings.insert(
                        n,
                        Learning {
                            text: format!("learning {n}"),
                        },
                    );
                }
                store.apply_settings(held).unwrap();
            }
            let (status, answer) = served.list(project).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer,
                serde_json::json!({ "learnings": [
                    { "number": 2, "text": "learning 2" },
                    { "number": 3, "text": "learning 3" },
                    { "number": 10, "text": "learning 10" },
                ] })
            );
        }

        #[tokio::test]
        async fn an_add_answers_the_number_it_was_given_and_the_next_add_the_next() {
            let served = Served::new().await;
            let project = served.project();
            let (status, first) = served.add(project, "  Read the whole thread.  ").await;
            assert_eq!(status, 200, "{first}");
            assert_eq!(first, serde_json::json!({ "number": 1 }));
            let (status, second) = served.add(project, "Name the file.").await;
            assert_eq!(status, 200, "{second}");
            assert_eq!(second, serde_json::json!({ "number": 2 }));
            assert_eq!(
                served.texts(project),
                vec![
                    (1, "Read the whole thread.".to_owned()),
                    (2, "Name the file.".to_owned())
                ]
            );
        }

        #[tokio::test]
        async fn an_add_after_the_highest_was_removed_gets_a_fresh_number() {
            let served = Served::new().await;
            let project = served.project();
            served.add(project, "one").await;
            served.add(project, "two").await;
            let (status, answer) = served.remove(project, 2).await;
            assert_eq!(status, 200, "{answer}");
            let (status, answer) = served.add(project, "three").await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer, serde_json::json!({ "number": 3 }));
        }

        #[tokio::test]
        async fn a_change_replaces_the_text() {
            let served = Served::new().await;
            let project = served.project();
            served.add(project, "before").await;
            let (status, answer) = served.change(project, 1, "after").await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.texts(project), vec![(1, "after".to_owned())]);
        }

        #[tokio::test]
        async fn a_remove_drops_the_learning() {
            let served = Served::new().await;
            let project = served.project();
            served.add(project, "one").await;
            served.add(project, "two").await;
            let (status, answer) = served.remove(project, 1).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.texts(project), vec![(2, "two".to_owned())]);
            let (_, listed) = served.list(project).await;
            assert_eq!(
                listed,
                serde_json::json!({ "learnings": [{ "number": 2, "text": "two" }] })
            );
        }

        #[tokio::test]
        async fn text_that_is_empty_or_too_long_is_422_naming_text_on_add_and_change() {
            let served = Served::new().await;
            let project = served.project();
            served.add(project, "kept").await;
            let before = served.settings().seq;
            let too_long = "x".repeat(501);
            for text in ["", "   ", too_long.as_str()] {
                let (status, answer) = served.add(project, text).await;
                assert_eq!(status, 422, "{answer}");
                assert_eq!(answer["field"], "text", "{answer}");
                assert_eq!(answer["error"], LEARNING_TEXT_RULE, "{answer}");
                let (status, answer) = served.change(project, 1, text).await;
                assert_eq!(status, 422, "{answer}");
                assert_eq!(answer["field"], "text", "{answer}");
                assert_eq!(answer["error"], LEARNING_TEXT_RULE, "{answer}");
            }
            assert_eq!(served.settings().seq, before);
            assert_eq!(served.texts(project), vec![(1, "kept".to_owned())]);
            let longest = "y".repeat(500);
            let (status, answer) = served.add(project, &longest).await;
            assert_eq!(status, 200, "{answer}");
        }

        #[tokio::test]
        async fn a_coordinator_refusal_naming_text_is_422_naming_text_and_one_naming_number_is_404()
        {
            let response = learning_refusal(CoordinatorError::Refused {
                reason: format!("mac {LEARNING_TEXT_RULE}"),
                field: Some("text".into()),
            })
            .into_response();
            assert_eq!(response.status(), 422);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["field"], "text", "{body}");
            assert_eq!(body["error"], LEARNING_TEXT_RULE, "{body}");
            let response = learning_refusal(CoordinatorError::Refused {
                reason: "no learning 4 here".into(),
                field: Some("number".into()),
            })
            .into_response();
            assert_eq!(response.status(), 404);
        }

        #[test]
        fn a_conflict_answers_as_a_refusal_naming_the_same_field_does() {
            for (field, status) in [("text", 422), ("project", 404), ("number", 404)] {
                let refused = CoordinatorError::Refused {
                    reason: "it is gone".into(),
                    field: Some(field.into()),
                };
                let conflict = CoordinatorError::Conflict {
                    reason: "it is gone".into(),
                    field: Some(field.into()),
                    runs: vec![],
                };
                for error in [refused, conflict] {
                    let response = learning_refusal(error).into_response();
                    assert_eq!(response.status(), status, "{field}");
                }
            }
        }

        #[tokio::test]
        async fn an_unknown_project_is_404_on_every_route() {
            let served = Served::new().await;
            let nobody = ProjectId::random();
            assert_eq!(served.list(nobody).await.0, 404);
            assert_eq!(served.add(nobody, "text").await.0, 404);
            assert_eq!(served.change(nobody, 1, "text").await.0, 404);
            assert_eq!(served.remove(nobody, 1).await.0, 404);
        }

        #[tokio::test]
        async fn an_unknown_number_is_404_on_change_and_remove() {
            let served = Served::new().await;
            let project = served.project();
            served.add(project, "one").await;
            assert_eq!(served.change(project, 9, "text").await.0, 404);
            assert_eq!(served.remove(project, 9).await.0, 404);
            assert_eq!(served.texts(project), vec![(1, "one".to_owned())]);
        }

        fn stamped(served: &Served, project: ProjectId, number: u64, stamp: Stamp) {
            let mut store = served.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.learnings.entry(project).or_default().insert(
                number,
                Learning {
                    text: "late".into(),
                },
            );
            held.stamps.insert(
                StampKey::Setting(SettingKey::Learning(project, number)),
                stamp,
            );
            store.apply_settings(held).unwrap();
        }

        #[tokio::test]
        async fn the_wait_finds_the_number_a_later_copy_brings() {
            let served = Served::new().await;
            let project = served.project();
            let stamp = Stamp {
                seq: 500,
                by: MachineId::random(),
            };
            let waiting = wait_for_added(&served.store, stamp, Duration::from_secs(5));
            let arriving = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                stamped(&served, project, 7, stamp);
            };
            let (found, ()) = tokio::join!(waiting, arriving);
            assert_eq!(
                found.map(|added| (added.project, added.number)),
                Some((project, 7))
            );
        }

        #[tokio::test]
        async fn the_wait_finds_a_held_number_after_a_panic_poisoned_the_store() {
            let served = Served::new().await;
            let project = served.project();
            let stamp = Stamp {
                seq: 500,
                by: MachineId::random(),
            };
            stamped(&served, project, 7, stamp);
            let store = served.store.clone();
            let panicked = std::thread::spawn(move || {
                let _held = store.lock().unwrap();
                panic!("panics while holding the store");
            })
            .join();
            assert!(panicked.is_err());
            assert!(served.store.is_poisoned());
            let found = wait_for_added(&served.store, stamp, Duration::from_secs(5)).await;
            assert_eq!(
                found.map(|added| (added.project, added.number)),
                Some((project, 7))
            );
        }

        #[tokio::test]
        async fn the_wait_gives_up_with_no_number_when_the_copy_never_comes() {
            let served = Served::new().await;
            let stamp = Stamp {
                seq: 500,
                by: MachineId::random(),
            };
            let found = wait_for_added(&served.store, stamp, Duration::from_millis(150)).await;
            assert!(found.is_none());
        }
    }

    mod disputed_finding {
        use super::*;

        #[tokio::test]
        async fn rule_and_off_are_saved_through_the_coordinator_naming_the_field() {
            let served = Served::new().await;
            let (status, answer) = served.post(&whole("disputed_finding", "rule".into())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["disputed_finding"], "rule", "{answer}");
            assert_eq!(
                served.settings().director.disputed_finding,
                DisputedFindingMode::Rule
            );

            let (status, answer) = served.post(&whole("disputed_finding", "off".into())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["disputed_finding"], "off", "{answer}");
            assert_eq!(
                served.settings().director.disputed_finding,
                DisputedFindingMode::Off
            );
            assert_eq!(served.settings().director, DirectorSettings::default());
        }

        #[tokio::test]
        async fn rule_lands_beside_a_pause_saved_from_a_page_that_loaded_it_off() {
            let served = Served::new().await;
            served.hold(DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::default(),
                true,
                DisputedFindingMode::Off,
            ));
            let page = whole("paused", Value::Bool(false));
            let mut body = whole("disputed_finding", "rule".into());
            body["loaded"] = page;
            let (status, answer) = served.post(&body).await;
            assert_eq!(status, 200, "{answer}");
            let held = served.settings().director;
            assert_eq!(held.disputed_finding, DisputedFindingMode::Rule);
            assert!(held.paused);
        }

        #[tokio::test]
        async fn any_other_value_is_422_naming_disputed_finding() {
            let served = Served::new().await;
            for value in [
                Value::from("maybe"),
                Value::from("Rule"),
                Value::from("draft"),
                Value::from(""),
                Value::from(1),
                Value::Bool(true),
                Value::Null,
            ] {
                let (error, named) = served
                    .refused(whole("disputed_finding", value.clone()))
                    .await;
                assert_eq!(named, "disputed_finding", "{value}: {error}");
                assert!(error.contains("off or rule"), "{value}: {error}");
            }
        }

        #[tokio::test]
        async fn a_save_with_no_disputed_finding_is_refused_as_missing() {
            let served = Served::new().await;
            let mut body = whole("paused", Value::Bool(true));
            body.as_object_mut().unwrap().remove("disputed_finding");
            let (error, named) = served.refused(body).await;
            assert_eq!(named, "disputed_finding", "{error}");
            assert!(error.starts_with("disputed_finding is missing"), "{error}");
        }
    }

    mod director_thread {
        use super::*;

        #[tokio::test]
        async fn compact_at_outside_50000_to_500000_is_422_naming_it() {
            let served = Served::new().await;
            for value in [
                Value::from(49_999),
                Value::from(500_001),
                Value::from(0),
                Value::from(-1),
                Value::from(60_000.5),
                Value::from(150_000.0),
                Value::from("150000"),
                Value::Null,
            ] {
                let (error, named) = served.refused(whole("compact_at", value.clone())).await;
                assert_eq!(named, "compact_at", "{value}: {error}");
                assert_eq!(
                    error,
                    format!(
                        "compact_at takes a whole number of tokens from 50000 to 500000, not {value}"
                    )
                );
            }
        }

        #[tokio::test]
        async fn days_kept_outside_1_to_14_is_422_naming_it() {
            let served = Served::new().await;
            for value in [
                Value::from(0),
                Value::from(15),
                Value::from(-1),
                Value::from(2.5),
                Value::from(7.0),
                Value::from("7"),
                Value::Null,
            ] {
                let (error, named) = served.refused(whole("days_kept", value.clone())).await;
                assert_eq!(named, "days_kept", "{value}: {error}");
                assert_eq!(
                    error,
                    format!("days_kept takes a whole number of days from 1 to 14, not {value}")
                );
            }
        }

        #[tokio::test]
        async fn each_is_saved_alone_and_leaves_the_other_values_as_they_were() {
            for (field, value) in [
                ("compact_at", 50_000),
                ("compact_at", 500_000),
                ("compact_at", 90_001),
                ("days_kept", 1),
                ("days_kept", 14),
            ] {
                let served = Served::new().await;
                let mut wanted = serde_json::to_value(served.settings().director).unwrap();
                let (status, answer) = served.post(&whole(field, value.into())).await;
                assert_eq!(status, 200, "{field} {value}: {answer}");
                wanted[field] = value.into();
                assert_eq!(answer["settings"], wanted, "{field} {value}");
                assert_eq!(
                    serde_json::to_value(served.settings().director).unwrap(),
                    wanted,
                    "{field} {value}"
                );
            }
        }

        #[tokio::test]
        async fn a_save_from_a_page_that_loaded_another_number_changes_only_the_one_it_names() {
            let served = Served::new().await;
            let (status, answer) = served.post(&whole("days_kept", 3.into())).await;
            assert_eq!(status, 200, "{answer}");
            let mut body = whole("compact_at", 200_000.into());
            body["loaded"] = whole("paused", Value::Bool(false));
            let (status, answer) = served.send(&body).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["compact_at"], 200_000, "{answer}");
            assert_eq!(answer["settings"]["days_kept"], 3, "{answer}");
        }

        #[tokio::test]
        async fn a_save_without_one_of_them_is_refused_as_missing() {
            let served = Served::new().await;
            for (field, takes) in [
                (
                    "compact_at",
                    "a whole number of tokens from 50000 to 500000",
                ),
                ("days_kept", "a whole number of days from 1 to 14"),
            ] {
                let mut body = whole("paused", Value::Bool(true));
                body.as_object_mut().unwrap().remove(field);
                let (error, named) = served.refused(body).await;
                assert_eq!(named, field, "{error}");
                assert_eq!(error, format!("{field} is missing; it takes {takes}"));
            }
        }

        #[tokio::test]
        async fn a_name_that_is_no_director_setting_is_answered_with_every_name_that_is() {
            let served = Served::new().await;
            let mut body = whole("paused", Value::Bool(true));
            body["compact"] = Value::from(1);
            let (error, _) = served.refused(body).await;
            assert_eq!(
                error,
                "compact is not a Director setting; send needs_info, stuck_retry, \
                 answers_per_issue, paused, disputed_finding, compact_at and days_kept"
            );
        }
    }

    mod director_retry_draft {
        use super::*;

        #[tokio::test]
        async fn a_retry_draft_saves_and_can_be_set_back_to_off() {
            let served = Served::new().await;
            let (status, answer) = served.post(&whole("stuck_retry", "draft".into())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["stuck_retry"], "draft", "{answer}");
            assert_eq!(
                served.settings().director.stuck_retry,
                StuckRetryMode::Draft
            );

            let (status, answer) = served.post(&whole("stuck_retry", "off".into())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(served.settings().director.stuck_retry, StuckRetryMode::Off);
        }

        #[tokio::test]
        async fn sending_retries_saves_from_off_or_draft() {
            let served = Served::new().await;
            for from in [StuckRetryMode::Off, StuckRetryMode::Draft] {
                let held = DirectorSettings::new(
                    NeedsInfoMode::Off,
                    from,
                    AnswersPerIssue::default(),
                    false,
                    DisputedFindingMode::Off,
                );
                served.hold(held.clone());
                let (status, answer) = served.post(&whole("stuck_retry", "send".into())).await;
                assert_eq!(status, 200, "{from:?}: {answer}");
                assert_eq!(answer["settings"]["stuck_retry"], "send", "{answer}");
                assert_eq!(
                    served.settings().director.stuck_retry,
                    StuckRetryMode::Send,
                    "{from:?}"
                );
            }
        }
    }

    mod director_counts {
        use foundry_proto::factory::{
            DirectorDecision, DirectorDraft, DirectorState, DirectorStateName, DirectorStop, RunId,
        };
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::Project;

        use super::*;
        use crate::factory::director_records::{DirectorRecords, Move, New};
        use crate::factory::ledger::testing::shown;

        const NEEDS_INFO: DirectorStop = DirectorStop::NeedsInfo {
            mode: NeedsInfoMode::Draft,
        };
        const STUCK_RETRY: DirectorStop = DirectorStop::StuckRetry {
            mode: StuckRetryMode::Draft,
        };

        enum Ends {
            Undecided,
            Decided(DirectorDecision),
            BackToDrafted,
        }

        impl Served {
            fn project_of(&self, repo: &str) -> ProjectId {
                self.project_at(&format!("https://github.com/{repo}.git"))
            }

            fn project_at(&self, repo: &str) -> ProjectId {
                let mut store = self.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                let id = ProjectId::random();
                held.projects.push(Project {
                    id,
                    name: repo.into(),
                    repo: repo.into(),
                });
                store.apply_settings(held).unwrap();
                id
            }

            fn stopped(&self, repo: &str, issue: u64, stop: DirectorStop, ends: Ends) {
                let records =
                    DirectorRecords::new(self.store.clone(), MachineId::random(), 1, shown());
                let run = RunId::new(repo, issue, 1).unwrap();
                records
                    .write(New {
                        run: run.clone(),
                        stop,
                        title: "Count the drafts",
                        body: "## Outcome\n\nA count.",
                        approved_at: "2026-12-18T09:00:00Z",
                        approved_by: "tomkaczocha",
                        apps: &[],
                        state: DirectorState::Waiting,
                        reason: None,
                    })
                    .unwrap();
                let draft = match stop {
                    DirectorStop::NeedsInfo { .. } => DirectorDraft::Answer {
                        text: "Use the generation.".into(),
                        citations: Vec::new(),
                        learnings: Vec::new(),
                    },
                    DirectorStop::StuckRetry { .. } => DirectorDraft::Retry {
                        reason: "The model answered 529.".into(),
                        checks: Vec::new(),
                        default_commit: None,
                    },
                };
                records
                    .move_to(
                        &run,
                        DirectorStateName::Waiting,
                        Move {
                            draft: Some(draft),
                            ..Move::to(DirectorState::Drafted)
                        },
                    )
                    .unwrap();
                let back = matches!(ends, Ends::BackToDrafted);
                let decision = match ends {
                    Ends::Undecided => return,
                    Ends::Decided(decision) => decision,
                    Ends::BackToDrafted => DirectorDecision::Sent {
                        machine: MachineId::random(),
                    },
                };
                let to = match decision {
                    DirectorDecision::Left { .. } => DirectorState::Left,
                    _ => DirectorState::Sending,
                };
                records
                    .move_to(
                        &run,
                        DirectorStateName::Drafted,
                        Move {
                            decision: Some(decision),
                            ..Move::to(to)
                        },
                    )
                    .unwrap();
                if back {
                    records
                        .move_to(
                            &run,
                            DirectorStateName::Sending,
                            Move::to(DirectorState::Drafted),
                        )
                        .unwrap();
                }
            }

            async fn counts(&self, project: &str) -> (u16, Value) {
                let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
                let request = format!(
                    "GET /api/director/counts?project={project} HTTP/1.1\r\nHost: {}\r\n\
                     Connection: close\r\n\r\n",
                    self.addr
                );
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                    .await
                    .expect("the route answers in time")
                    .unwrap();
                let response = String::from_utf8(response).unwrap();
                let (head, body) = response.split_once("\r\n\r\n").unwrap();
                (
                    head.split(' ').nth(1).unwrap().parse().unwrap(),
                    serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
                )
            }

            async fn counted(&self, project: ProjectId) -> Value {
                let (status, answer) = self.counts(&project.to_string()).await;
                assert_eq!(status, 200, "{answer}");
                answer
            }
        }

        fn sent() -> Ends {
            Ends::Decided(DirectorDecision::Sent {
                machine: MachineId::random(),
            })
        }

        fn edited() -> Ends {
            Ends::Decided(DirectorDecision::SentEdited {
                machine: MachineId::random(),
                text: "Use the generation, then the version.".into(),
            })
        }

        fn left() -> Ends {
            Ends::Decided(DirectorDecision::Left {
                machine: MachineId::random(),
            })
        }

        fn count(decided: u32, unchanged: u32) -> Value {
            serde_json::json!({ "decided": decided, "unchanged": unchanged })
        }

        #[tokio::test]
        async fn a_project_with_no_decided_draft_counts_nothing_for_either_kind() {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            assert_eq!(
                served.counted(project).await,
                serde_json::json!({ "needs_info": count(0, 0), "stuck_retry": count(0, 0) })
            );
        }

        #[tokio::test]
        async fn sent_edited_and_left_are_decided_and_only_sent_is_unchanged() {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            served.stopped("acme/demo", 1, NEEDS_INFO, sent());
            served.stopped("acme/demo", 2, NEEDS_INFO, edited());
            served.stopped("acme/demo", 3, NEEDS_INFO, left());
            assert_eq!(served.counted(project).await["needs_info"], count(3, 1));
        }

        #[tokio::test]
        async fn fewer_than_twenty_decided_answers_the_smaller_sample() {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            served.stopped("acme/demo", 1, STUCK_RETRY, sent());
            served.stopped("acme/demo", 2, STUCK_RETRY, left());
            served.stopped("acme/demo", 3, STUCK_RETRY, sent());
            assert_eq!(served.counted(project).await["stuck_retry"], count(3, 2));
        }

        #[tokio::test]
        async fn only_the_newest_twenty_decided_count() {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            for issue in 1..=5 {
                served.stopped("acme/demo", issue, NEEDS_INFO, sent());
            }
            for issue in 6..=23 {
                served.stopped("acme/demo", issue, NEEDS_INFO, left());
            }
            for issue in 24..=25 {
                served.stopped("acme/demo", issue, NEEDS_INFO, sent());
            }
            assert_eq!(served.counted(project).await["needs_info"], count(20, 2));
        }

        #[tokio::test]
        async fn a_directors_decision_an_undecided_draft_and_one_returned_to_drafted_are_left_out()
        {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            served.stopped("acme/demo", 1, NEEDS_INFO, sent());
            served.stopped(
                "acme/demo",
                2,
                NEEDS_INFO,
                Ends::Decided(DirectorDecision::Director),
            );
            served.stopped("acme/demo", 3, NEEDS_INFO, Ends::Undecided);
            served.stopped("acme/demo", 4, NEEDS_INFO, Ends::BackToDrafted);
            served.stopped(
                "acme/demo",
                5,
                STUCK_RETRY,
                Ends::Decided(DirectorDecision::Director),
            );
            assert_eq!(
                served.counted(project).await,
                serde_json::json!({ "needs_info": count(1, 1), "stuck_retry": count(0, 0) })
            );
        }

        #[tokio::test]
        async fn two_projects_and_two_kinds_are_counted_apart() {
            let served = Served::new().await;
            let demo = served.project_of("acme/demo");
            let other = served.project_of("acme/other");
            served.stopped("acme/demo", 1, NEEDS_INFO, sent());
            served.stopped("acme/demo", 2, NEEDS_INFO, sent());
            served.stopped("acme/demo", 3, STUCK_RETRY, left());
            served.stopped("acme/other", 1, NEEDS_INFO, left());
            served.stopped("acme/other", 2, STUCK_RETRY, sent());
            served.stopped("acme/other", 3, STUCK_RETRY, edited());
            served.stopped("acme/other", 4, STUCK_RETRY, sent());
            assert_eq!(
                served.counted(demo).await,
                serde_json::json!({ "needs_info": count(2, 2), "stuck_retry": count(1, 0) })
            );
            assert_eq!(
                served.counted(other).await,
                serde_json::json!({ "needs_info": count(1, 0), "stuck_retry": count(3, 2) })
            );
        }

        #[tokio::test]
        async fn a_project_saved_with_its_github_url_counts_the_records_of_its_owner_and_name() {
            let served = Served::new().await;
            let https = served.project_at("https://github.com/acme/demo");
            let ssh = served.project_at("git@github.com:acme/other.git");
            served.stopped("acme/demo", 1, NEEDS_INFO, sent());
            served.stopped("acme/demo", 2, NEEDS_INFO, left());
            served.stopped("acme/other", 1, STUCK_RETRY, sent());
            assert_eq!(
                served.counted(https).await,
                serde_json::json!({ "needs_info": count(2, 1), "stuck_retry": count(0, 0) })
            );
            assert_eq!(
                served.counted(ssh).await,
                serde_json::json!({ "needs_info": count(0, 0), "stuck_retry": count(1, 1) })
            );
        }

        #[tokio::test]
        async fn the_counts_are_read_again_each_time_they_are_asked_for() {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            served.stopped("acme/demo", 1, NEEDS_INFO, sent());
            assert_eq!(served.counted(project).await["needs_info"], count(1, 1));
            served.stopped("acme/demo", 2, NEEDS_INFO, left());
            assert_eq!(served.counted(project).await["needs_info"], count(2, 1));
        }

        #[tokio::test]
        async fn an_unknown_project_is_404_and_a_malformed_one_is_refused() {
            let served = Served::new().await;
            served.project_of("acme/demo");
            assert_eq!(served.counts(&ProjectId::random().to_string()).await.0, 404);
            let (status, _) = served.counts("not-a-project").await;
            assert!((400..500).contains(&status), "{status}");
        }

        mod director_sends_retries {
            use super::*;

            #[tokio::test]
            async fn send_is_saved_for_stuck_retry_with_none_of_twenty_unchanged() {
                let served = Served::new().await;
                let project = served.project_of("acme/demo");
                for issue in 1..=20 {
                    served.stopped("acme/demo", issue, STUCK_RETRY, edited());
                }
                assert_eq!(served.counted(project).await["stuck_retry"], count(20, 0));
                let (status, answer) = served.post(&whole("stuck_retry", "send".into())).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["settings"]["stuck_retry"], "send", "{answer}");
                assert_eq!(served.settings().director.stuck_retry, StuckRetryMode::Send);
            }

            #[tokio::test]
            async fn send_is_still_refused_for_needs_info_under_the_most_permissive_settings() {
                let served = Served::new().await;
                served.hold(DirectorSettings::new(
                    NeedsInfoMode::Draft,
                    StuckRetryMode::Send,
                    AnswersPerIssue::new(AnswersPerIssue::LAST).unwrap(),
                    false,
                    DisputedFindingMode::Rule,
                ));
                let held = served.settings().director;
                let mut body = whole("needs_info", "send".into());
                body["stuck_retry"] = "send".into();
                body["answers_per_issue"] = AnswersPerIssue::LAST.into();
                body["disputed_finding"] = "rule".into();
                let (error, named) = served.refused(body).await;
                assert_eq!(named, "needs_info", "{error}");
                assert!(error.contains("off or draft"), "{error}");
                assert_eq!(served.settings().director, held);
            }
        }

        #[tokio::test]
        async fn every_value_the_settings_route_takes_is_saved_with_none_of_twenty_unchanged() {
            let served = Served::new().await;
            let project = served.project_of("acme/demo");
            for issue in 1..=20 {
                served.stopped("acme/demo", issue, NEEDS_INFO, left());
                served.stopped("acme/demo", 100 + issue, STUCK_RETRY, edited());
            }
            assert_eq!(
                served.counted(project).await,
                serde_json::json!({ "needs_info": count(20, 0), "stuck_retry": count(20, 0) })
            );
            let taken = [
                ("needs_info", vec![Value::from("draft"), Value::from("off")]),
                ("stuck_retry", vec![Value::from("off")]),
                (
                    "answers_per_issue",
                    (1..=5).rev().map(Value::from).collect(),
                ),
                ("paused", vec![Value::Bool(true), Value::Bool(false)]),
                (
                    "disputed_finding",
                    vec![Value::from("rule"), Value::from("off")],
                ),
                (
                    "compact_at",
                    vec![Value::from(50_000), Value::from(500_000)],
                ),
                ("days_kept", (1..=14).rev().map(Value::from).collect()),
            ];
            for (name, values) in taken {
                for value in values {
                    let mut body = serde_json::to_value(&served.settings().director).unwrap();
                    body[name] = value.clone();
                    let (status, answer) = served.post(&body).await;
                    assert_eq!(status, 200, "{name} {value}: {answer}");
                    assert_eq!(answer["settings"][name], value, "{name}: {answer}");
                    let held = serde_json::to_value(&served.settings().director).unwrap();
                    assert_eq!(held[name], value, "{name} was not saved");
                }
            }
        }
    }
}
