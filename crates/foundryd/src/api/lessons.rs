use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::ids::LessonId;
use foundry_proto::settings::{Edit, Lesson, SettingKey, SharedSettings, StampKey};
use serde::{Deserialize, Serialize};

use super::{ApiError, Body, edit_status, on_store, unprocessable};
use crate::coordinator::{Coordinator, CoordinatorError};
use crate::lessons::LessonsFile;
use crate::store::Store;

pub const EXPORT_MOST: usize = 500;

struct Lessons {
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
}

pub fn router(coordinator: Arc<Coordinator>, store: Arc<Mutex<Store>>) -> Router {
    Router::new()
        .route("/api/lessons", get(list))
        .route("/api/lessons/exported", post(exported))
        .route("/api/lessons/{id}/remove", post(remove))
        .with_state(Arc::new(Lessons { coordinator, store }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct LessonList {
    lessons: Vec<HeldLesson>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct HeldLesson {
    #[serde(flatten)]
    lesson: Lesson,
    project_name: Option<String>,
}

pub fn taken(settings: &SharedSettings, skill: &str, file: Option<&[u8]>) -> Vec<LessonId> {
    let file = file.map(|bytes| LessonsFile::read(&String::from_utf8_lossy(bytes)));
    settings
        .lessons
        .values()
        .filter(|lesson| lesson.skill == skill)
        .filter(|lesson| {
            lesson.exported || file.as_ref().is_some_and(|file| file.holds(&lesson.text))
        })
        .map(|lesson| lesson.id)
        .collect()
}

pub fn of_skill(settings: &SharedSettings, skill: &str) -> Vec<LessonId> {
    settings
        .lessons
        .values()
        .filter(|lesson| lesson.skill == skill)
        .map(|lesson| lesson.id)
        .collect()
}

fn seq(settings: &SharedSettings, id: LessonId) -> u64 {
    settings
        .stamps
        .get(&StampKey::Setting(SettingKey::Lesson(id)))
        .map_or(0, |stamp| stamp.seq)
}

async fn list(State(lessons): State<Arc<Lessons>>) -> Result<Response, ApiError> {
    let settings = on_store(&lessons.store, |store| store.settings()).await?;
    let mut held: Vec<&Lesson> = settings.lessons.values().collect();
    held.sort_by_key(|lesson| (lesson.skill.as_str(), seq(&settings, lesson.id), lesson.id));
    let lessons = held
        .into_iter()
        .map(|lesson| HeldLesson {
            project_name: lesson.project.and_then(|id| {
                settings
                    .projects
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
            }),
            lesson: lesson.clone(),
        })
        .collect();
    Ok(Json(LessonList { lessons }).into_response())
}

#[derive(Deserialize)]
struct Exported {
    ids: Vec<String>,
}

async fn exported(
    State(lessons): State<Arc<Lessons>>,
    Body(asked): Body<Exported>,
) -> Result<Response, ApiError> {
    if asked.ids.len() > EXPORT_MOST {
        return Err(unprocessable(format!(
            "ids: at most {EXPORT_MOST} lessons are exported at once"
        )));
    }
    let ids = asked
        .ids
        .iter()
        .map(|text| text.parse::<LessonId>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| unprocessable(format!("ids: {e}")))?;
    let settings = on_store(&lessons.store, |store| store.settings()).await?;
    let mut seen = BTreeSet::new();
    for id in ids {
        let new = settings.lessons.get(&id).is_some_and(|l| !l.exported);
        if !new || !seen.insert(id) {
            continue;
        }
        match lessons.coordinator.edit(Edit::ExportLesson { id }).await {
            Ok(_) | Err(CoordinatorError::Conflict { .. }) => {}
            Err(e) => return Err(ApiError::Rejected(edit_status(&e), e.to_string())),
        }
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn remove(
    State(lessons): State<Arc<Lessons>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Ok(id) = id.parse::<LessonId>() else {
        return Err(ApiError::NotFound(format!("no lesson {id:?} here")));
    };
    let settings = on_store(&lessons.store, |store| store.settings()).await?;
    if !settings.lessons.contains_key(&id) {
        return Err(ApiError::NotFound(format!("no lesson {id} here")));
    }
    lessons
        .coordinator
        .edit(Edit::RemoveLesson { id })
        .await
        .map_err(|e| ApiError::Rejected(edit_status(&e), e.to_string()))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{LessonId, MachineId, ProjectId, SessionId, SkillId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::settings::{
        Edit, Lesson, Machine, Outcome, Project, SettingKey, SharedSettings, Skill, Stamp, StampKey,
    };
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::coordinator::Coordinator;
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};

    const WAIT: Duration = Duration::from_secs(20);

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    type Answer = fn(&Edit, MachineId) -> Outcome;

    impl Served {
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = router(coordinator, store.clone());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            Self {
                _data: data,
                store,
                peers,
                addr,
                _server: server,
            }
        }

        async fn send(&self, method: &str, path: &str, body: Option<Value>) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
                .await
                .expect("the routes answer in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                body.to_owned(),
            )
        }

        async fn get(&self, path: &str) -> (u16, String) {
            self.send("GET", path, None).await
        }

        async fn post(&self, path: &str, body: Option<Value>) -> (u16, String) {
            self.send("POST", path, body).await
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        async fn acting(&self, peer: MachineId, answer: Answer) -> Arc<Mutex<Vec<Edit>>> {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
            };
            let nothing = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let got = Arc::new(Mutex::new(Vec::new()));
            tokio::spawn({
                let got = got.clone();
                async move {
                    while let Some(text) = recv.recv().await {
                        let Ok(PeerMessage::Edit {
                            id: Some(id), edit, ..
                        }) = serde_json::from_str(&text)
                        else {
                            continue;
                        };
                        let outcome = answer(&edit, peer);
                        got.lock().unwrap().push(edit);
                        let answer = PeerMessage::Answer {
                            protocol: PROTOCOL,
                            id,
                            outcome,
                        };
                        let text = serde_json::to_string(&answer).unwrap();
                        if send.send(text).await.is_err() {
                            return;
                        }
                    }
                }
            });
            let deadline = tokio::time::Instant::now() + WAIT;
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            got
        }
    }

    fn skill(name: &str) -> Skill {
        Skill {
            id: SkillId::random(),
            name: name.into(),
            description: "d".into(),
            digest: "a".repeat(64),
            size: 1,
            files: 1,
        }
    }

    fn lesson(n: u8, skill: &str, text: &str, exported: bool) -> Lesson {
        Lesson {
            id: LessonId([n; 16]),
            skill: skill.into(),
            text: text.into(),
            session: SessionId::random(),
            project: None,
            at: 1_700_000_000_000,
            exported,
        }
    }

    fn hold_skill(settings: &mut SharedSettings, name: &str) {
        let skill = skill(name);
        settings.skills.insert(skill.id, skill);
    }

    fn hold(settings: &mut SharedSettings, lesson: Lesson, stamp: Stamp) {
        settings
            .stamps
            .insert(StampKey::Setting(SettingKey::Lesson(lesson.id)), stamp);
        settings.lessons.insert(lesson.id, lesson);
    }

    fn holding(lessons: &[Lesson]) -> SharedSettings {
        let mut settings = SharedSettings::default();
        for lesson in lessons {
            settings.lessons.insert(lesson.id, lesson.clone());
        }
        settings
    }

    fn id(n: u8) -> LessonId {
        LessonId([n; 16])
    }

    fn peer_listed(peer: MachineId) -> impl FnOnce(MachineId, &mut SharedSettings) {
        move |me, s| {
            s.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            s.priority = vec![peer, me];
        }
    }

    fn numbered(_: &Edit, peer: MachineId) -> Outcome {
        Outcome::Numbered {
            stamp: Stamp { seq: 1, by: peer },
        }
    }

    mod routes {
        use super::*;

        #[tokio::test]
        async fn the_list_holds_every_lesson_by_skill_then_stamp_then_id() {
            let foundry = ProjectId::random();
            let served = Served::new(move |me, s| {
                hold_skill(s, "beta-skill");
                hold_skill(s, "alpha-skill");
                s.projects = vec![Project {
                    id: foundry,
                    name: "foundry".into(),
                    repo: "https://github.com/o/foundry.git".into(),
                }];
                let at = |seq| Stamp { seq, by: me };
                hold(s, lesson(1, "alpha-skill", "- late", false), at(5));
                hold(s, lesson(9, "alpha-skill", "- second", true), at(2));
                hold(
                    s,
                    Lesson {
                        project: Some(foundry),
                        ..lesson(3, "alpha-skill", "- first", false)
                    },
                    at(2),
                );
                hold(
                    s,
                    Lesson {
                        project: Some(ProjectId::random()),
                        ..lesson(2, "beta-skill", "- beta", false)
                    },
                    at(1),
                );
                hold(s, lesson(4, "gone-skill", "- orphan", false), at(1));
            })
            .await;
            let (status, body) = served.get("/api/lessons").await;
            assert_eq!(status, 200, "{body}");
            let body: Value = serde_json::from_str(&body).unwrap();
            let lessons = body["lessons"].as_array().unwrap();
            let ids: Vec<String> = lessons
                .iter()
                .map(|l| l["id"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(
                ids,
                [3, 9, 1, 2, 4].map(|n| id(n).to_string()).to_vec(),
                "{body}"
            );
            assert_eq!(lessons[0]["project_name"], "foundry");
            assert_eq!(lessons[0]["project"], json!(foundry));
            assert_eq!(lessons[0]["skill"], "alpha-skill");
            assert_eq!(lessons[0]["text"], "- first");
            assert_eq!(lessons[0]["exported"], false);
            assert_eq!(lessons[0]["at"], 1_700_000_000_000_u64);
            assert!(lessons[0]["session"].is_string());
            assert_eq!(lessons[1]["exported"], true);
            assert_eq!(lessons[1]["project_name"], Value::Null);
            assert_eq!(lessons[3]["project_name"], Value::Null);
            assert_eq!(lessons[4]["skill"], "gone-skill");
        }

        mod lessons_for_any_skill {
            use super::*;

            #[tokio::test]
            async fn the_list_holds_a_lesson_whose_skill_no_setting_holds() {
                let served = Served::new(|me, s| {
                    hold(
                        s,
                        lesson(4, "gone-skill", "- orphan", false),
                        Stamp { seq: 1, by: me },
                    );
                })
                .await;
                let (status, body) = served.get("/api/lessons").await;
                assert_eq!(status, 200, "{body}");
                let body: Value = serde_json::from_str(&body).unwrap();
                let lessons = body["lessons"].as_array().unwrap();
                assert_eq!(lessons.len(), 1, "{body}");
                assert_eq!(lessons[0]["skill"], "gone-skill");
            }
        }

        #[tokio::test]
        async fn a_machine_with_no_lessons_lists_none() {
            let served = Served::new(|_, _| {}).await;
            let (status, body) = served.get("/api/lessons").await;
            assert_eq!(status, 200, "{body}");
            assert_eq!(
                serde_json::from_str::<Value>(&body).unwrap(),
                json!({ "lessons": [] })
            );
        }

        mod lessons_switch {
            use super::*;

            #[tokio::test]
            async fn the_exported_route_is_gone_and_a_post_to_it_marks_nothing() {
                let served = Served::new(|me, s| {
                    hold_skill(s, "weekly-deps");
                    hold(
                        s,
                        lesson(1, "weekly-deps", "- one", false),
                        Stamp { seq: 1, by: me },
                    );
                })
                .await;
                let (status, body) = served
                    .post(
                        "/api/lessons/exported",
                        Some(json!({ "ids": [id(1).to_string()] })),
                    )
                    .await;
                assert_eq!(status, 404, "{body}");
                assert!(!served.settings().lessons[&id(1)].exported);
            }
        }

        #[tokio::test]
        async fn a_remove_of_a_held_lesson_is_204_and_of_any_other_404() {
            let served = Served::new(|me, s| {
                hold_skill(s, "weekly-deps");
                let at = Stamp { seq: 1, by: me };
                hold(s, lesson(1, "weekly-deps", "- new", false), at);
                hold(s, lesson(2, "weekly-deps", "- written", true), at);
            })
            .await;
            for n in [1, 2] {
                let path = format!("/api/lessons/{}/remove", id(n));
                let (status, body) = served.post(&path, None).await;
                assert_eq!(status, 204, "{body}");
                assert!(!served.settings().lessons.contains_key(&id(n)));
                let (status, body) = served.post(&path, None).await;
                assert_eq!(status, 404, "{body}");
            }
            for other in [
                id(3).to_string(),
                id(3).to_string().to_uppercase(),
                "not-an-id".to_owned(),
            ] {
                let (status, body) = served
                    .post(&format!("/api/lessons/{other}/remove"), None)
                    .await;
                assert_eq!(status, 404, "{other}: {body}");
            }
        }

        #[tokio::test]
        async fn a_remove_the_acting_machine_refuses_answers_its_status_and_keeps_the_lesson() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                peer_listed(peer)(me, s);
                hold_skill(s, "weekly-deps");
                hold(
                    s,
                    lesson(1, "weekly-deps", "- new", false),
                    Stamp { seq: 1, by: me },
                );
            })
            .await;
            let got = served
                .acting(peer, |_, _| Outcome::Refused {
                    reason: "holds no lesson with that id".into(),
                    conflict: true,
                    field: Some("lesson".into()),
                    runs: Vec::new(),
                })
                .await;
            let (status, body) = served
                .post(&format!("/api/lessons/{}/remove", id(1)), None)
                .await;
            assert_eq!(status, 409, "{body}");
            assert!(served.settings().lessons.contains_key(&id(1)));
            assert_eq!(*got.lock().unwrap(), vec![Edit::RemoveLesson { id: id(1) }]);
        }
    }
}
