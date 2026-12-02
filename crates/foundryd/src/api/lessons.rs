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
    let text = file.map(normalised);
    let file = text.as_deref().map(LessonsFile::read);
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

fn normalised(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}')
        .unwrap_or(&text)
        .replace("\r\n", "\n")
}

struct LessonsFile<'a> {
    lines: Vec<&'a str>,
    entries: BTreeSet<String>,
}

impl<'a> LessonsFile<'a> {
    fn read(text: &'a str) -> Self {
        let lines: Vec<&str> = text.split('\n').collect();
        let mut entries = BTreeSet::new();
        let mut from = 0;
        for (at, line) in lines.iter().enumerate() {
            if starts_entry(line) {
                entries.extend(trimmed(&lines[from..at]));
                from = at;
            }
        }
        entries.extend(trimmed(&lines[from..]));
        Self { lines, entries }
    }

    fn holds(&self, lesson: &str) -> bool {
        self.entries.contains(lesson) || self.stands_alone(lesson)
    }

    fn stands_alone(&self, lesson: &str) -> bool {
        let want: Vec<&str> = lesson.split('\n').collect();
        let mut back = vec![0; want.len()];
        let mut matched = 0;
        for at in 1..want.len() {
            while matched > 0 && want[at] != want[matched] {
                matched = back[matched - 1];
            }
            if want[at] == want[matched] {
                matched += 1;
            }
            back[at] = matched;
        }
        let blank = |at: Option<usize>| {
            at.and_then(|at| self.lines.get(at))
                .is_none_or(|line| is_blank(line))
        };
        let mut matched = 0;
        for (at, line) in self.lines.iter().enumerate() {
            while matched > 0 && *line != want[matched] {
                matched = back[matched - 1];
            }
            if *line == want[matched] {
                matched += 1;
            }
            if matched == want.len() {
                if blank((at + 1 - matched).checked_sub(1)) && blank(Some(at + 1)) {
                    return true;
                }
                matched = back[matched - 1];
            }
        }
        false
    }
}

fn starts_entry(line: &str) -> bool {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    line.starts_with("- ")
        || line.starts_with("* ")
        || line.starts_with('#')
        || (digits > 0 && line[digits..].starts_with(". "))
}

fn is_blank(line: &str) -> bool {
    line.chars()
        .all(|c| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn trimmed(piece: &[&str]) -> Option<String> {
    let from = piece.iter().position(|line| !is_blank(line))?;
    let to = piece.iter().rposition(|line| !is_blank(line))?;
    Some(piece[from..=to].join("\n"))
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
    let mut held: Vec<&Lesson> = settings
        .lessons
        .values()
        .filter(|lesson| settings.skills.values().any(|s| s.name == lesson.skill))
        .collect();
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

        async fn export(&self, ids: &[String]) -> (u16, String) {
            self.post("/api/lessons/exported", Some(json!({ "ids": ids })))
                .await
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

    fn export_of(edit: &Edit) -> Option<LessonId> {
        match edit {
            Edit::ExportLesson { id } => Some(*id),
            _ => None,
        }
    }

    mod taken_and_of_skill {
        use super::*;

        #[test]
        fn a_reupload_takes_the_written_lessons_and_those_whose_text_the_new_file_holds() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- written before", true),
                lesson(2, "weekly-deps", "- in the new file", false),
                lesson(3, "weekly-deps", "- captured since the write", false),
                lesson(4, "other-skill", "- in the new file", true),
                lesson(5, "weekly-deps", "## A section\n\nwith a body", false),
            ]);
            let file = b"# weekly-deps field lessons\n\n- in the new file\n\n## A section\n\nwith a body\n";
            assert_eq!(
                taken(&settings, "weekly-deps", Some(file)),
                vec![id(1), id(2), id(5)]
            );
        }

        #[test]
        fn a_new_lesson_absent_from_the_new_file_stays() {
            let settings = holding(&[lesson(1, "weekly-deps", "- captured since", false)]);
            let file = b"# weekly-deps field lessons\n\n- something else\n";
            assert!(taken(&settings, "weekly-deps", Some(file)).is_empty());
        }

        #[test]
        fn with_no_lessons_file_only_the_written_lessons_are_taken() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- written", true),
                lesson(2, "weekly-deps", "- new", false),
            ]);
            assert_eq!(taken(&settings, "weekly-deps", None), vec![id(1)]);
        }

        #[test]
        fn a_new_file_with_crlf_line_ends_still_holds_a_lesson_of_several_lines() {
            let settings = holding(&[lesson(1, "weekly-deps", "## Head\n\nbody line", false)]);
            let file = b"# weekly-deps field lessons\r\n\r\n## Head\r\n\r\nbody line\r\n";
            assert_eq!(taken(&settings, "weekly-deps", Some(file)), vec![id(1)]);
        }

        #[test]
        fn a_lesson_equal_to_an_entry_is_taken() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- use pnpm", false),
                lesson(2, "weekly-deps", "3. pin the lockfile", false),
                lesson(3, "weekly-deps", "## Head\n\nbody line", false),
                lesson(4, "weekly-deps", "* keep it", false),
            ]);
            let file = b"# weekly-deps field lessons\n- use pnpm\n* keep it\n3. pin the lockfile\n## Head\n\nbody line\n\n\n- next\n";
            assert_eq!(
                taken(&settings, "weekly-deps", Some(file)),
                vec![id(1), id(2), id(3), id(4)]
            );
        }

        #[test]
        fn a_lesson_that_is_only_part_of_a_longer_entry_is_not_taken() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- use pnpm", false),
                lesson(2, "weekly-deps", "## Head", false),
                lesson(3, "weekly-deps", "- a", false),
                lesson(4, "weekly-deps", "- keep", false),
                lesson(5, "weekly-deps", "- rule", false),
                lesson(6, "weekly-deps", "1. step", false),
                lesson(7, "weekly-deps", "* star", false),
            ]);
            let file = b"# weekly-deps field lessons\n\n- use pnpm workspaces for installs\n\n## Head\nbody line\n\n- a b\n\n- keep\n. more\n\n- rule\n---\n\n1. step\n2.5 more\n\n* star\n**bold**\n";
            assert!(taken(&settings, "weekly-deps", Some(file)).is_empty());
        }

        #[test]
        fn an_indented_bullet_stays_in_the_entry_above_it() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- use pnpm", false),
                lesson(
                    2,
                    "weekly-deps",
                    "- pin it\n  - for workspaces\n\t* and tools",
                    false,
                ),
            ]);
            let file = b"# weekly-deps field lessons\n- use pnpm\n  - for workspaces only\n- pin it\n  - for workspaces\n\t* and tools\n";
            assert_eq!(taken(&settings, "weekly-deps", Some(file)), vec![id(2)]);
        }

        #[test]
        fn a_lesson_standing_as_a_block_of_whole_lines_is_taken_and_part_of_one_is_not() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "plain words\nsecond line", false),
                lesson(2, "weekly-deps", "plain", false),
                lesson(3, "weekly-deps", "second line", false),
            ]);
            let file = b"# weekly-deps field lessons\n\nplain words\nsecond line";
            assert_eq!(taken(&settings, "weekly-deps", Some(file)), vec![id(1)]);
        }

        #[test]
        fn the_files_first_and_last_entries_are_taken() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "plain words\nsecond", false),
                lesson(2, "weekly-deps", "- b", false),
            ]);
            let file = b"\nplain words\nsecond\n- a\n- b";
            assert_eq!(
                taken(&settings, "weekly-deps", Some(file)),
                vec![id(1), id(2)]
            );
        }

        #[test]
        fn a_lesson_longer_than_the_file_is_not_taken() {
            let settings = holding(&[lesson(1, "weekly-deps", "## Head\n\nbody line", false)]);
            let file = b"# weekly-deps field lessons\n";
            assert!(taken(&settings, "weekly-deps", Some(file)).is_empty());
        }

        #[test]
        fn a_lesson_at_the_size_cap_is_looked_for_in_time_linear_in_the_file() {
            let text = format!("{}b", "a\n\n".repeat(1364));
            assert!(text.len() <= foundry_proto::settings::LESSON_MAX_BYTES);
            let settings = holding(&[lesson(1, "weekly-deps", &text, false)]);
            let file = "a\n\n".repeat(400_000);
            let started = std::time::Instant::now();
            assert!(taken(&settings, "weekly-deps", Some(file.as_bytes())).is_empty());
            assert!(
                started.elapsed() < std::time::Duration::from_secs(3),
                "{:?}",
                started.elapsed()
            );
        }

        #[test]
        fn a_crlf_file_is_read_as_its_lf_form() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- use pnpm", false),
                lesson(2, "weekly-deps", "- a", false),
                lesson(3, "weekly-deps", "plain words", false),
            ]);
            let file =
                b"# weekly-deps field lessons\r\n\r\n- use pnpm workspaces\r\n- a\r\n## Notes\r\n\r\nplain words\r\n";
            assert_eq!(
                taken(&settings, "weekly-deps", Some(file)),
                vec![id(2), id(3)]
            );
        }

        #[test]
        fn a_leading_byte_order_mark_is_dropped_as_the_browser_reads_it() {
            let settings = holding(&[lesson(1, "weekly-deps", "- a", false)]);
            let file = "\u{feff}- a\n- b\n".as_bytes();
            assert_eq!(taken(&settings, "weekly-deps", Some(file)), vec![id(1)]);
        }

        #[test]
        fn a_line_of_whitespace_is_blank_as_the_browser_trims_it() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- a", false),
                lesson(2, "weekly-deps", "- b", false),
            ]);
            let file = "- a\n\u{feff}\n- b\n\u{85}\n".as_bytes();
            assert_eq!(taken(&settings, "weekly-deps", Some(file)), vec![id(1)]);
        }

        #[derive(serde::Deserialize)]
        struct HoldsCases {
            cases: Vec<HoldsCase>,
        }

        #[derive(serde::Deserialize)]
        struct HoldsCase {
            file: String,
            lesson: String,
            holds: bool,
        }

        #[test]
        fn every_shared_holds_case_is_taken_as_the_browser_skips_it() {
            let HoldsCases { cases } =
                serde_json::from_str(include_str!("../../../../web/src/lesson_holds_cases.json"))
                    .unwrap();
            assert!(!cases.is_empty());
            for HoldsCase {
                file,
                lesson: text,
                holds,
            } in cases
            {
                let settings = holding(&[lesson(1, "weekly-deps", &text, false)]);
                let want = if holds { vec![id(1)] } else { vec![] };
                assert_eq!(
                    taken(&settings, "weekly-deps", Some(file.as_bytes())),
                    want,
                    "{text:?} in {file:?}"
                );
            }
        }

        #[test]
        fn a_removal_takes_every_lesson_of_the_skill_new_and_written_and_no_other() {
            let settings = holding(&[
                lesson(1, "weekly-deps", "- new", false),
                lesson(2, "weekly-deps", "- written", true),
                lesson(3, "other-skill", "- new", false),
            ]);
            assert_eq!(of_skill(&settings, "weekly-deps"), vec![id(1), id(2)]);
            assert!(of_skill(&settings, "no-such-skill").is_empty());
        }
    }

    mod routes {
        use super::*;

        #[tokio::test]
        async fn the_list_holds_the_lessons_of_held_skills_by_skill_then_stamp_then_id() {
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
                [3, 9, 1, 2].map(|n| id(n).to_string()).to_vec(),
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

        #[tokio::test]
        async fn an_export_marks_each_new_lesson_written_once_and_answers_204() {
            let served = Served::new(|me, s| {
                s.seq = 20;
                hold_skill(s, "weekly-deps");
                let at = Stamp { seq: 3, by: me };
                hold(s, lesson(1, "weekly-deps", "- one", false), at);
                hold(s, lesson(2, "weekly-deps", "- already written", true), at);
                hold(s, lesson(4, "weekly-deps", "- four", false), at);
                hold(s, lesson(5, "weekly-deps", "- not asked", false), at);
            })
            .await;
            let before = served.settings();
            let asked = [1, 1, 2, 3, 4].map(|n| id(n).to_string());
            let (status, body) = served.export(&asked).await;
            assert_eq!(status, 204, "{body}");
            let after = served.settings();
            assert!(after.lessons[&id(1)].exported);
            assert!(after.lessons[&id(4)].exported);
            assert!(!after.lessons[&id(5)].exported);
            assert!(!after.lessons.contains_key(&id(3)));
            let stamp =
                |s: &SharedSettings, n| s.stamps[&StampKey::Setting(SettingKey::Lesson(id(n)))];
            assert_eq!(stamp(&after, 2), stamp(&before, 2));
            assert_eq!(stamp(&after, 5), stamp(&before, 5));
            assert_ne!(stamp(&after, 1), stamp(&before, 1));
            assert_ne!(stamp(&after, 4), stamp(&before, 4));
        }

        #[tokio::test]
        async fn an_export_sends_one_edit_per_new_lesson_held_and_none_for_the_rest() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                peer_listed(peer)(me, s);
                hold_skill(s, "weekly-deps");
                let at = Stamp { seq: 3, by: me };
                hold(s, lesson(1, "weekly-deps", "- one", false), at);
                hold(s, lesson(2, "weekly-deps", "- written", true), at);
                hold(s, lesson(4, "weekly-deps", "- four", false), at);
            })
            .await;
            let got = served.acting(peer, numbered).await;
            let asked = [4, 1, 4, 2, 3, 1].map(|n| id(n).to_string());
            let (status, body) = served.export(&asked).await;
            assert_eq!(status, 204, "{body}");
            let sent: Vec<LessonId> = got.lock().unwrap().iter().filter_map(export_of).collect();
            assert_eq!(sent, vec![id(4), id(1)]);
        }

        #[tokio::test]
        async fn an_export_of_a_bad_id_or_of_501_ids_is_422_and_exports_nothing() {
            let served = Served::new(|me, s| {
                hold_skill(s, "weekly-deps");
                hold(
                    s,
                    lesson(1, "weekly-deps", "- one", false),
                    Stamp { seq: 1, by: me },
                );
            })
            .await;
            let good = id(1).to_string();
            let many: Vec<String> = std::iter::once(good.clone())
                .chain((0..500).map(|_| LessonId([7; 16]).to_string()))
                .collect();
            for asked in [
                vec![good.clone(), "not-an-id".to_owned()],
                vec![
                    good.clone(),
                    LessonId([0xab; 16]).to_string().to_uppercase(),
                ],
                vec![good.clone(), good[..31].to_owned()],
                many,
            ] {
                let (status, body) = served.export(&asked).await;
                assert_eq!(status, 422, "{} ids: {body}", asked.len());
                assert!(body.contains("\"error\""), "{body}");
                assert!(!served.settings().lessons[&id(1)].exported);
            }
            for body in [json!({}), json!({ "ids": "nope" }), json!({ "ids": [1] })] {
                let (status, text) = served.post("/api/lessons/exported", Some(body)).await;
                assert_eq!(status, 422, "{text}");
            }
        }

        #[tokio::test]
        async fn an_export_of_500_ids_is_taken() {
            let served = Served::new(|me, s| {
                hold_skill(s, "weekly-deps");
                hold(
                    s,
                    lesson(1, "weekly-deps", "- one", false),
                    Stamp { seq: 1, by: me },
                );
            })
            .await;
            let asked: Vec<String> = std::iter::once(id(1).to_string())
                .chain((0..499).map(|_| LessonId([7; 16]).to_string()))
                .collect();
            let (status, body) = served.export(&asked).await;
            assert_eq!(status, 204, "{body}");
            assert!(served.settings().lessons[&id(1)].exported);
        }

        #[tokio::test]
        async fn an_export_batch_with_one_id_discarded_elsewhere_still_exports_the_rest() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                peer_listed(peer)(me, s);
                hold_skill(s, "weekly-deps");
                let at = Stamp { seq: 3, by: me };
                for n in 1..=3 {
                    hold(s, lesson(n, "weekly-deps", &format!("- {n}"), false), at);
                }
            })
            .await;
            let got = served
                .acting(peer, |edit, peer| match edit {
                    Edit::ExportLesson { id } if *id == LessonId([2; 16]) => Outcome::Refused {
                        reason: "holds no lesson with that id".into(),
                        conflict: true,
                        field: Some("lesson".into()),
                    },
                    edit => numbered(edit, peer),
                })
                .await;
            let asked = [1, 2, 3].map(|n| id(n).to_string());
            let (status, body) = served.export(&asked).await;
            assert_eq!(status, 204, "{body}");
            let sent: Vec<LessonId> = got.lock().unwrap().iter().filter_map(export_of).collect();
            assert_eq!(sent, vec![id(1), id(2), id(3)]);
        }

        #[tokio::test]
        async fn an_export_the_acting_machine_refuses_otherwise_stops_the_batch_with_its_status() {
            let peer = MachineId::random();
            let served = Served::new(move |me, s| {
                peer_listed(peer)(me, s);
                hold_skill(s, "weekly-deps");
                let at = Stamp { seq: 3, by: me };
                for n in 1..=3 {
                    hold(s, lesson(n, "weekly-deps", &format!("- {n}"), false), at);
                }
            })
            .await;
            let got = served
                .acting(peer, |edit, peer| match edit {
                    Edit::ExportLesson { id } if *id == LessonId([2; 16]) => Outcome::Refused {
                        reason: "the store is read-only".into(),
                        conflict: false,
                        field: None,
                    },
                    edit => numbered(edit, peer),
                })
                .await;
            let asked = [1, 2, 3].map(|n| id(n).to_string());
            let (status, body) = served.export(&asked).await;
            assert_eq!(status, 502, "{body}");
            assert!(body.contains("read-only"), "{body}");
            let sent: Vec<LessonId> = got.lock().unwrap().iter().filter_map(export_of).collect();
            assert_eq!(sent, vec![id(1), id(2)]);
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
