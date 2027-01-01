use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use foundry_proto::factory::{DirectorDraft, DirectorState, ProjectFactory, RunId};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{DirectorResponses, NeedsInfoMode, Project, ProjectNeedsInfo, Stamp};
use foundryd::factory::gate;

use super::{
    FakeTracker, Harness, INSTRUCTOR, LOGIN, ORIGINS, Options, REPO, WAIT, git, github, isolated,
};
use crate::{Logged, lock, until};

const OFF_REPO: &str = "acme/gadgets";
const FOLLOWS: u64 = 12;
const OFF: u64 = 31;

const ASKS: &str = r#"agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "1. Which part should be faster?\n2. How much faster?\nFACTORY-STOP: needs-info"}
- wait_input'
"#;

const ANSWERS: &str = r#"agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "Make the whole of it faster.\n\nissue\n\nFACTORY-DIRECTOR: answer"}
- wait_input'
"#;

async fn a_project_at_off(h: &Harness) -> Arc<FakeTracker> {
    let origins = PathBuf::from(std::env::var_os(ORIGINS).unwrap()).join("acme");
    git(&origins, &["init", "-q", "--bare", "gadgets.git"]);
    let url = format!("https://github.com/{OFF_REPO}.git");
    git(&h.work, &["push", "-q", &url, "HEAD:refs/heads/main"]);
    let github = Arc::new(FakeTracker::new(
        OFF_REPO,
        LOGIN,
        origins.join("gadgets.git"),
    ));
    h.github.beside(github.clone());

    let project = ProjectId::random();
    let by: MachineId = h.fleet.daemons[0].id;
    h.edit_settings(|settings| {
        settings.director.needs_info = NeedsInfoMode::Draft;
        if !settings.projects.iter().any(|p| p.id == project) {
            settings.projects.push(Project {
                id: project,
                name: "gadgets".into(),
                repo: url.clone(),
                login: None,
            });
        }
        settings.project_factory.insert(
            project,
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                paused: false,
                director_responses: DirectorResponses {
                    needs_info: Some(ProjectNeedsInfo::Off),
                    ..DirectorResponses::default()
                },
                ..ProjectFactory::default()
            },
        );
        settings
            .director_stamps
            .entry(project)
            .or_insert(Stamp { seq: 1, by });
    })
    .await;
    github
}

fn finished(h: &Harness, repo: &str, issue: u64) -> bool {
    let run = RunId::new(repo, issue, 1).unwrap();
    lock(&h.fleet.daemons[0].store)
        .run_events(&run)
        .unwrap()
        .iter()
        .any(|event| event.event == "finished")
}

fn warnings(logged: &Logged) -> String {
    let text = logged.text();
    let lines: BTreeSet<&str> = text
        .lines()
        .filter(|line| line.contains(" WARN ") || line.contains(" ERROR "))
        .filter_map(|line| line.split_once(' ').map(|(_, said)| said.trim()))
        .collect();
    lines.into_iter().take(60).collect::<Vec<_>>().join("\n")
}

#[test]
fn only_the_project_that_follows_the_fleet_gets_a_draft() {
    isolated(
        module_path!(),
        "only_the_project_that_follows_the_fleet_gets_a_draft",
        || async {
            let logged = Logged::everywhere();
            let h = Harness::start(Options::default()).await;
            let off = a_project_at_off(&h).await;
            h.script(OFF, ASKS);
            h.script(FOLLOWS, ASKS);
            h.script_at("HEAD", ANSWERS);

            off.issue(OFF, "Make the gadgets faster", "Make the gadgets better.");
            off.label(OFF, "factory:ready", INSTRUCTOR);
            let waits = BTreeSet::from(["factory:needs-info".to_owned()]);
            until(WAIT, "the project at off waits for information", || {
                github::factory_labels(&off.labels(OFF)) == waits && finished(&h, OFF_REPO, OFF)
            })
            .await;

            h.ready(FOLLOWS, "Make the widgets faster");
            h.reaches(FOLLOWS, "factory:needs-info").await;
            let drafts = |repo: &str| {
                lock(&h.fleet.daemons[0].store)
                    .director_records(repo)
                    .unwrap()
            };
            let start = Instant::now();
            while !drafts(REPO)
                .iter()
                .any(|held| held.record.state == DirectorState::Drafted)
            {
                assert!(
                    start.elapsed() <= WAIT,
                    "the project that follows has no draft within {WAIT:?}\nrecords: {:#?}\nunknown calls: {:?}\nwarnings:\n{}",
                    drafts(REPO),
                    h.github.unknown(),
                    warnings(&logged),
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }

            let drafted = drafts(REPO);
            assert_eq!(drafted.len(), 1, "{drafted:?}");
            assert!(
                matches!(
                    &drafted[0].record.draft,
                    Some(DirectorDraft::Answer { text, .. })
                        if text.contains("Make the whole of it faster.")
                ),
                "{drafted:?}"
            );
            assert!(finished(&h, REPO, FOLLOWS));
            let director = |repo: &str, issue: u64| {
                h.workspaces_named(&gate::director_name(&RunId::new(repo, issue, 1).unwrap()))
            };
            assert_eq!(director(REPO, FOLLOWS).len(), 1);

            assert!(drafts(OFF_REPO).is_empty(), "{:?}", drafts(OFF_REPO));
            assert!(director(OFF_REPO, OFF).is_empty());
            let asked = off.comments_on(OFF).join("\n");
            assert!(asked.contains("Which part should be faster?"), "{asked}");
            assert_eq!(github::factory_labels(&off.labels(OFF)), waits);
            h.no_unknown_calls();
            assert_eq!(off.unknown(), Vec::<String>::new());
        },
    );
}
