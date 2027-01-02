use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::director_thread::{DirectorAct, DirectorAction, DirectorActionState};
use foundry_proto::factory::RunId;
use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
use foundryd::api::director_thread;
use foundryd::factory::director_thread::acts::{Cards, Pressed};
use foundryd::factory::director_thread::conversation::{self, Driver};
use foundryd::factory::director_thread::sessions::ThreadSessions;
use foundryd::factory::fleet::FleetThreads;
use foundryd::factory::ledger::Hide;
use foundryd::factory::pass::Book;
use foundryd::factory::worker::{CreateWorkspace, Target, Worker as _};
use foundryd::secrets::Secrets;
use foundryd::workspaces::{Checkout, FactoryTag, Setup, WorkspaceError};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::{Harness, Held, LOGIN, Options, REPO, TOKEN, WAIT, git, isolated, live};
use crate::{lock, until};

const MARK: &str = "From the Director, for a person's message";
const QUESTION: &str = "Do you still need the branch?";
const ANSWER: &str = "yes, until Friday";

struct NoCards;

impl Cards for NoCards {
    fn press(&self, path: &str, _: Option<&Value>) -> Pressed {
        panic!("a message presses no card, and this pressed {path}");
    }

    fn labels(&self, _: &str, _: foundry_proto::factory::IssueKey) -> Option<Vec<String>> {
        None
    }
}

pub(super) fn whole(scripts: &Path, name: &str, steps: &str) {
    let path = scripts.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let partial = path.with_extension("partial");
    std::fs::write(&partial, format!("agent '{steps}'\n")).unwrap();
    std::fs::rename(partial, path).unwrap();
}

pub(super) fn first_turn(conversation: &str, said: &str) -> String {
    let said = serde_json::to_string(said).unwrap();
    let at = format!("session_id: {conversation}, transcript_path: /t/{conversation}.jsonl");
    format!(
        "- hook: {{event: SessionStart, {at}}}\n\
         - hook: {{event: UserPromptSubmit, {at}}}\n\
         - hook: {{event: Stop, {at}, last_assistant_message: {said}}}\n"
    )
}

async fn a_persons_session(h: &Harness, machine: usize) -> (SessionId, TerminalId) {
    let sha = git(&h.work, &["rev-parse", "HEAD"]);
    let project = h.fleet.daemons[0].settings().projects[0].id;
    let on = h.fleet.daemons[machine].id;
    let request = CreateWorkspace {
        project,
        name: "a-person".into(),
        checkout: Checkout::Commit { sha },
        setup: Setup::None,
        tag: FactoryTag {
            project,
            run: RunId::new(REPO, 41, 1).unwrap().to_string(),
        },
        turn_mode: Default::default(),
        login: Some(LOGIN.into()),
    };
    let worker = h.worker(0);
    let workspace: WorkspaceId =
        tokio::task::spawn_blocking(move || worker.create(Target::Machine(on), request))
            .await
            .unwrap()
            .expect("the worker makes the workspace");
    let api = &h.machines[machine].api;
    let sessions = api.sessions.clone();
    let session = api
        .workspaces
        .start_in(workspace, move |folder: PathBuf| async move {
            Ok::<_, WorkspaceError>(sessions.start(workspace, &folder, "opus").await)
        })
        .await
        .expect("the workspace is there")
        .expect("the session starts");
    let terminal = h
        .sessions_in(workspace)
        .into_iter()
        .find(|held| held.body.id == session && live(held))
        .expect("the session is live")
        .body
        .terminal;
    (session, terminal)
}

pub(super) struct Director {
    url: String,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Director {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Director {
    pub(super) async fn start(h: &Harness) -> Self {
        Self::start_with(h, Arc::new(NoCards)).await
    }

    pub(super) async fn start_with(h: &Harness, cards: Arc<dyn Cards>) -> Self {
        let daemon = &h.fleet.daemons[0];
        let (me, store, peers) = (daemon.id, daemon.store.clone(), daemon.peers.clone());
        let secrets: Arc<dyn Secrets> = Held::new(true);
        let hide: Hide = {
            let secrets = secrets.clone();
            Arc::new(move |text: &str| foundryd::secrets::hide_known(text, &*secrets))
        };
        let threads: Arc<dyn ThreadSessions> = Arc::new(FleetThreads::new(
            foundryd::api::factory::reach(&h.machines[0].api),
            tokio::runtime::Handle::current(),
            Arc::new(Book::default()),
        ));
        let online = peers.clone();
        let driver = conversation::run(Driver {
            me,
            store: store.clone(),
            hide: hide.clone(),
            wall: Arc::new(foundryd::wall::system_ms),
            issues: Arc::new(|_: &str| None),
            online: Arc::new(move || online.online()),
            github: Arc::new(|_, _| Ok(None)),
            clock: h.clock.clone(),
            acts: daemon.coordinator(),
            sessions: threads.clone(),
            cards,
        });
        let routes = director_thread::messages(daemon.coordinator(), store.clone(), peers, hide)
            .merge(director_thread::router(
                store,
                me,
                secrets,
                None,
                h.machines[0].data.path().to_path_buf(),
                threads,
            ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let serving = async move { axum::serve(listener, routes).await.unwrap() };
        Self {
            url,
            tasks: vec![tokio::spawn(driver), tokio::spawn(serving)],
        }
    }

    pub(super) async fn call(&self, path: &str, body: Option<Value>) -> Value {
        let url = format!("{}{path}", self.url);
        tokio::task::spawn_blocking(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .proxy(None)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(20)))
                .build()
                .into();
            let mut answer = match body {
                Some(body) => agent
                    .post(url)
                    .header("content-type", "application/json")
                    .send(body.to_string()),
                None => agent.get(url).call(),
            }
            .unwrap();
            let status = answer.status();
            let text = answer.body_mut().read_to_string().unwrap();
            assert!(status.is_success(), "{status}: {text}");
            serde_json::from_str(&text).unwrap()
        })
        .await
        .unwrap()
    }
}

fn message_action(h: &Harness, machine: usize) -> Option<DirectorAction> {
    lock(&h.fleet.daemons[machine].store)
        .director_actions()
        .unwrap()
        .into_iter()
        .find(|action| matches!(action.act, DirectorAct::Message { .. }))
}

async fn a_question_is_answered_in_the_thread() {
    let h = Harness::start(Options::default()).await;
    let answer = format!("{ANSWER}, with {TOKEN}");
    let target = format!(
        "- hook: {{event: SessionStart}}\n- wait_prompt\n\
         - stop: {{last_assistant_message: {}}}\n- wait_input",
        serde_json::to_string(&answer).unwrap(),
    );
    whole(&h.scripts, "HEAD/1.sh", &target);
    let (session, terminal) = a_persons_session(&h, 1).await;

    let actions = json!([{
        "do": "message",
        "session": session,
        "text": QUESTION,
        "answer": true,
    }]);
    let reply = format!("I will ask it.\n\n```actions\n{actions}\n```");
    let conversation = format!("{}- wait_input", first_turn("conv-director", &reply));
    whole(&h.scripts, "1.sh", &conversation);
    let director = Director::start(&h).await;
    director
        .call(
            "/api/director/messages",
            Some(json!({"text": "Ask the session if it still needs the branch."})),
        )
        .await;

    until(WAIT, "the message has its result", || {
        message_action(&h, 0).is_some_and(|action| action.state.ended())
    })
    .await;
    let done = message_action(&h, 0).unwrap();
    assert_eq!(done.state, DirectorActionState::Done, "{done:?}");
    let brought = done.result.clone().expect("the answer was asked for");
    assert!(brought.contains(ANSWER), "{brought}");
    assert!(!brought.contains(TOKEN), "a known secret is hidden");

    let typed = h.machines[1]
        .api
        .terminals
        .tail(terminal, 64 * 1024)
        .await
        .unwrap();
    assert_eq!(typed.matches("PROMPT=").count(), 1, "{typed}");
    assert!(typed.contains(MARK), "{typed}");
    assert!(typed.contains(QUESTION), "{typed}");

    let thread = director.call("/api/director/thread", None).await;
    let shown = thread["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["actions"].as_array())
        .flatten()
        .find(|line| line["act"]["do"] == "message")
        .unwrap_or_else(|| panic!("the thread shows the action: {thread:#}"));
    assert_eq!(shown["state"], "done");
    assert_eq!(shown["result"], json!(brought));

    until(WAIT, "another machine holds the same result", || {
        message_action(&h, 2).is_some_and(|action| action.result == done.result)
    })
    .await;
}

#[test]
fn the_director_asks_a_session_on_another_machine_and_its_answer_shows_in_the_thread() {
    isolated(
        module_path!(),
        "the_director_asks_a_session_on_another_machine_and_its_answer_shows_in_the_thread",
        a_question_is_answered_in_the_thread,
    );
}
