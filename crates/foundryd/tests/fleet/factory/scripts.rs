use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{FactoryBody, FactoryRecord, MachineHeld, ProjectFactory, RunId};
use foundry_proto::ids::ProjectId;
use foundry_proto::script::HeldScript;
use foundry_proto::settings::Project;
use foundryd::api::scripts::{Parts, router};
use foundryd::script_runs::Service;
use foundryd::store::Applied;
use foundryd::wall::SystemWall;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::build::{builds_and_opens, gone};
use super::github::FakeTracker;
use super::{Harness, INSTRUCTOR, LOGIN, Options, REPO, WAIT, config, git, github, isolated, lock};
use crate::until;

const NAME: &str = "opened";
const BESIDE: &str = "acme/gadgets";
const PROGRAM: &str = env!("CARGO_BIN_EXE_foundryd");

struct Serving {
    addrs: Vec<String>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Serving {
    async fn start(h: &Harness) -> Self {
        let (mut addrs, mut tasks) = (Vec::new(), Vec::new());
        for (daemon, machine) in h.fleet.daemons.iter().zip(&h.machines) {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let coordinator = daemon.coordinator.clone().unwrap();
            let routes = router(Parts {
                me: daemon.id,
                home: machine.data.path().to_path_buf(),
                coordinator: coordinator.clone(),
                store: daemon.store.clone(),
                peers: daemon.peers.clone(),
            });
            tasks.push(tokio::spawn(async move {
                axum::serve(listener, routes).await.unwrap();
            }));
            let service = Service {
                me: daemon.id,
                store: daemon.store.clone(),
                home: machine.data.path().to_path_buf(),
                secrets: machine.secrets.clone(),
                leases: machine.leases.clone(),
                program: PathBuf::from(PROGRAM),
                port: addr.port(),
                coordinator,
                wall: Arc::new(SystemWall),
            };
            tasks.push(tokio::spawn(service.serve()));
            addrs.push(format!("http://{addr}/api/scripts"));
        }
        Self { addrs, tasks }
    }

    async fn shown(&self, machine: usize) -> Value {
        let url = self.addrs[machine].clone();
        tokio::task::spawn_blocking(move || {
            let text = ureq::get(&url)
                .call()
                .unwrap()
                .body_mut()
                .read_to_string()
                .unwrap();
            serde_json::from_str(&text).unwrap()
        })
        .await
        .unwrap()
    }

    async fn turn_on(&self, projects: Vec<ProjectId>) {
        let url = format!("{}/{NAME}/on", self.addrs[0]);
        let body = json!({ "projects": projects }).to_string();
        tokio::task::spawn_blocking(move || {
            ureq::post(&url)
                .header("content-type", "application/json")
                .send(body)
                .unwrap();
        })
        .await
        .unwrap();
    }

    async fn badge_reaches(&self, machine: usize, run: &RunId) -> Value {
        let limit = tokio::time::Instant::now() + WAIT;
        loop {
            let shown = self.shown(machine).await;
            if let Some(badge) = badge_of(&shown, run) {
                return badge;
            }
            assert!(
                tokio::time::Instant::now() < limit,
                "machine {machine} shows no badge for {run}: {shown}"
            );
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

fn badge_of(shown: &Value, run: &RunId) -> Option<Value> {
    shown["runs"]
        .as_array()?
        .iter()
        .find(|shown| shown["run"] == json!(run))?["scripts"]
        .as_array()?
        .iter()
        .find(|script| script["name"] == NAME)?
        .get("badge")
        .cloned()
}

fn plugin(home: &Path, folder: &Path, args: &[&str]) -> String {
    let done = Command::new(PROGRAM)
        .arg("plugin")
        .args(args)
        .current_dir(folder)
        .env("FOUNDRY_HOME", home)
        .output()
        .unwrap();
    assert!(done.status.success(), "plugin {args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

fn kept_on_the_coordinator(h: &Harness, events: &[&str], main: &str) {
    let home = h.machines[0].data.path();
    let folder = tempfile::tempdir().unwrap();
    plugin(home, folder.path(), &["new", NAME]);
    let package = folder.path().join(NAME);
    let file = package.join("plugin.json");
    let mut manifest: Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    manifest["events"] = json!(events);
    std::fs::write(&file, manifest.to_string()).unwrap();
    std::fs::write(package.join("main.py"), main).unwrap();
    plugin(home, folder.path(), &["add", NAME, "--yes"]);
    let shelf = home.join("scripts").join(NAME);
    let digest = std::fs::read_dir(&shelf)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .find(|name| shelf.join(name).join("plugin.json").is_file())
        .unwrap();
    let daemon = &h.fleet.daemons[0];
    let mut store = lock(&daemon.store);
    let record = FactoryRecord {
        owner: daemon.id,
        version: store.own_next_factory_version().unwrap(),
        body: FactoryBody::Held(MachineHeld {
            logins: vec![LOGIN.into()],
            sandbox: Some(true),
            scripts: vec![HeldScript {
                digest,
                manifest: serde_json::from_value(manifest).unwrap(),
                secrets: Vec::new(),
            }],
            ..Default::default()
        }),
    };
    assert_eq!(
        store.apply_factory(&record, daemon.id).unwrap(),
        Applied::Stored
    );
}

async fn gadgets_beside(h: &Harness) -> (Arc<FakeTracker>, ProjectId) {
    let origin = h.origin.with_file_name("gadgets.git");
    let owner = origin.parent().unwrap();
    git(owner, &["init", "-q", "--bare", "gadgets.git"]);
    let folder = tempfile::tempdir().unwrap();
    let url = format!("https://github.com/{BESIDE}.git");
    git(folder.path(), &["clone", "-q", &url, "work"]);
    let work = folder.path().join("work");
    std::fs::create_dir_all(work.join(".dw")).unwrap();
    std::fs::write(work.join("README"), "gadgets\n").unwrap();
    std::fs::write(
        work.join(".dw/config.yml"),
        config(&[], &["test -f feature.txt"], 2),
    )
    .unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "first"]);
    git(&work, &["push", "-q", "origin", "HEAD:main"]);
    let github = Arc::new(FakeTracker::new(BESIDE, LOGIN, origin));
    h.github.put_beside(github.clone());
    let project = ProjectId::random();
    h.edit_settings(|settings| {
        if settings.project(project).is_none() {
            settings.projects.push(Project {
                id: project,
                name: "gadgets".into(),
                repo: url.clone(),
            });
        }
        settings.project_factory.insert(
            project,
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..Default::default()
            },
        );
    })
    .await;
    (github, project)
}

fn widgets(h: &Harness) -> ProjectId {
    h.fleet.daemons[0]
        .settings()
        .projects
        .iter()
        .find(|project| project.name == "widgets")
        .unwrap()
        .id
}

fn steps_to_the_archive(h: &Harness, run: &RunId) -> Option<Vec<String>> {
    let mut names: Vec<String> = lock(&h.fleet.daemons[0].store)
        .run_events(run)
        .unwrap()
        .into_iter()
        .filter(|event| event.event == "step_changed")
        .filter_map(|event| {
            let step = event.data["step"].as_str()?;
            step.split_whitespace().next().map(str::to_owned)
        })
        .filter(|name| !name.ends_with("-waiting"))
        .collect();
    let archived = names.iter().position(|name| name == "build-archived")?;
    names.truncate(archived + 1);
    names.dedup();
    Some(names)
}

#[test]
fn a_script_on_for_one_of_two_projects_puts_a_badge_on_its_run_and_never_starts_for_the_other() {
    isolated(
        module_path!(),
        "a_script_on_for_one_of_two_projects_puts_a_badge_on_its_run_and_never_starts_for_the_other",
        on_for_one_of_two,
    );
}

async fn on_for_one_of_two() {
    let h = Harness::start(Options::default()).await;
    let (gadgets, _) = gadgets_beside(&h).await;
    let given = h.marks.join("given");
    kept_on_the_coordinator(
        &h,
        &["build.pull_request"],
        &format!(
            "import json, sys\ntext = sys.stdin.read()\nopen({:?}, 'a').write(text.strip() + '\\n')\nprint(json.dumps({{'badge': {{'text': 'PR opened', 'tone': 'good'}}}}))\n",
            given.display().to_string()
        ),
    );
    let serving = Serving::start(&h).await;
    serving.turn_on(vec![widgets(&h)]).await;

    h.github.pull(101, "fac/12-1", 12);
    h.script(12, &builds_and_opens(101));
    gadgets.pull(201, "fac/21-1", 21);
    h.script(
        21,
        &builds_and_opens(201).replace("acme/widgets", "acme/gadgets"),
    );
    h.ready(12, "Make the widgets faster");
    gadgets.issue(21, "Make the gadgets faster", "Make the gadgets better.");
    gadgets.label(21, "factory:ready", INSTRUCTOR);
    h.reaches(12, "factory:pr-open").await;
    let open = BTreeSet::from(["factory:pr-open".to_owned()]);
    until(WAIT, "the gadgets' issue is at pr-open", || {
        github::factory_labels(&gadgets.labels(21)) == open
    })
    .await;

    let with = RunId::new(REPO, 12, 1).unwrap();
    let without = RunId::new(BESIDE, 21, 1).unwrap();
    let badge = json!({"text": "PR opened", "tone": "good"});
    assert_eq!(serving.badge_reaches(0, &with).await, badge);
    assert_eq!(serving.badge_reaches(1, &with).await, badge);
    for machine in 0..2 {
        assert_eq!(badge_of(&serving.shown(machine).await, &without), None);
    }
    let given = std::fs::read_to_string(given).unwrap();
    let given: Vec<Value> = given
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(given.len(), 1, "{given:?}");
    assert_eq!(given[0]["event"]["event"], "build.pull_request");
    assert_eq!(given[0]["event"]["run"], json!(with));
    for daemon in &h.fleet.daemons {
        assert!(
            lock(&daemon.store)
                .script_runs(&without)
                .unwrap()
                .is_empty()
        );
    }
    gone(&h, "fac/12-1").await;
    gone(&h, "fac/21-1").await;
    until(WAIT, "both runs have archived their build", || {
        steps_to_the_archive(&h, &with).is_some() && steps_to_the_archive(&h, &without).is_some()
    })
    .await;
    assert_eq!(
        steps_to_the_archive(&h, &with),
        steps_to_the_archive(&h, &without)
    );
}

#[test]
fn a_script_that_hangs_does_not_hold_the_factorys_pass() {
    isolated(
        module_path!(),
        "a_script_that_hangs_does_not_hold_the_factorys_pass",
        hangs,
    );
}

async fn hangs() {
    let h = Harness::start(Options::default()).await;
    let started = h.marks.join("started");
    kept_on_the_coordinator(
        &h,
        &["run.claimed"],
        &format!(
            "import time\nopen({:?}, 'a').write('x')\ntime.sleep(3000)\n",
            started.display().to_string()
        ),
    );
    let serving = Serving::start(&h).await;
    serving.turn_on(vec![widgets(&h)]).await;
    h.github.pull(101, "fac/12-1", 12);
    h.script(12, &builds_and_opens(101));
    h.ready(12, "Make the widgets faster");
    until(WAIT, "the script hangs", || started.exists()).await;
    h.reaches(12, "factory:pr-open").await;
    let shown = serving.shown(0).await;
    assert_eq!(badge_of(&shown, &RunId::new(REPO, 12, 1).unwrap()), None);
}
