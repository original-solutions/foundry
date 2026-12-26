//! The Vims worker and its view, against `FakeVims`, an in-memory store and a tracker that
//! answers a branch's tip and the config at a commit.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use foundry_proto::factory::{
    FactoryRecord, HostKind, HostRunBody, HostWorkspace, RunId, VimsOptions, VimsWorkspace,
};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::state::TerminalState;

use super::*;
use crate::factory::github::{Gh, OtherKind, Tracker, TrackerError};
use crate::factory::runs::progress::{build_name, feedback_name, resume_name};
use crate::factory::runs::testing::HeldFor;
use crate::factory::vims::fake::real;
use crate::factory::vims::ids::{session_id, setup_terminal, workspace_id};
use crate::factory::vims::room::{Ask, NotReady, Sizes};
use crate::factory::vims::{Call, FakeVims, Reply, Role, Vims, VimsError};
use crate::factory::worker::{
    AlwaysHeld, CreateWorkspace, HostPlace, HostState, Lost, Target, Worker, WorkerError,
};
use crate::store::Store;
use crate::workspaces::{Checkout, FactoryTag, Setup};

const BASE: &str = "1111111111111111111111111111111111111111";
const BRANCH: &str = "2222222222222222222222222222222222222222";
const NEW_OP: &str = r#"{"id":"op_new","status":"running","workspaceId":"wsp_1"}"#;
const NEW_DONE: &str = r#"{"id":"op_new","status":"succeeded","workspaceId":"wsp_1"}"#;
const VIMS: Target = Target::Host(HostKind::Vims);

fn template() -> String {
    real::template(
        "widgets",
        Some("golden:abc123"),
        &[("acme/widgets", "/workspace/widgets")],
        None,
    )
}

fn tom() -> String {
    real::github(&[("acme", "tom")])
}

fn run() -> RunId {
    RunId::new("acme/widgets", 7, 1).unwrap()
}

fn project() -> ProjectId {
    ProjectId(uuid::Uuid::from_u128(0x77))
}

fn me() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x11))
}

fn config(provision: &[&str]) -> String {
    format!(
        "tracker: 5\nmodels: [a]\nfactory:\n  instructors: [a]\n  base: main\n  provision: {}\n  gate: [make]\n  limits: {{ minutes: 1, gate_retries: 0 }}\n  autonomy: pr\n",
        serde_json::to_string(provision).unwrap()
    )
}

/// A tracker that answers `branch_tip` and `file_at` from what it was given and keeps the order
/// of its reads.
#[derive(Default)]
struct Hub {
    tips: Mutex<BTreeMap<String, Result<String, TrackerError>>>,
    files: Mutex<BTreeMap<String, Result<String, TrackerError>>>,
    reads: Mutex<Vec<String>>,
}

fn not_found() -> TrackerError {
    TrackerError::NotFound {
        command: "gh api".into(),
        status: 1,
        stderr: "HTTP 404: Not Found".into(),
    }
}

impl Hub {
    fn tip(&self, branch: &str, sha: &str) {
        self.tips
            .lock()
            .unwrap()
            .insert(branch.into(), Ok(sha.into()));
    }

    fn file(&self, sha: &str, text: String) {
        self.files.lock().unwrap().insert(sha.into(), Ok(text));
    }

    fn reads(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }
}

struct NoGh;

impl Gh for NoGh {
    fn gh(&self, _: &[String]) -> Result<String, TrackerError> {
        Err(TrackerError::Other {
            kind: OtherKind::NotStarted,
            message: "the hub answers no gh call".into(),
        })
    }
}

impl Hub {
    fn no_gh(&self) -> &NoGh {
        &NoGh
    }
}

impl Tracker for Hub {
    crate::factory::github::forward_tracker!(no_gh => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, merged_hold, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, instructor_words, squash_message, squash_merge, set_state, set_issue_label, retry_stuck, assign, unassign, issue_comments, typed_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, merge_pull_request, put_file, open_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, compare_commits, has_pull_label, queue_refs, ref_checks);

    fn default_branch(&self, _: &str) -> Result<String, TrackerError> {
        self.reads.lock().unwrap().push("default branch".into());
        Ok("main".into())
    }

    fn branch_tip(&self, _: &str, branch: &str) -> Result<String, TrackerError> {
        self.reads.lock().unwrap().push(format!("tip {branch}"));
        self.tips
            .lock()
            .unwrap()
            .get(branch)
            .cloned()
            .unwrap_or_else(|| Err(not_found()))
    }

    fn file_at(&self, _: &str, path: &str, sha: &str) -> Result<String, TrackerError> {
        assert_eq!(path, ".dw/config.yml");
        self.reads.lock().unwrap().push(format!("file {sha}"));
        self.files
            .lock()
            .unwrap()
            .get(sha)
            .cloned()
            .unwrap_or_else(|| Err(not_found()))
    }
}

/// A `Vims` that keeps, for each call that changes something, the record the store held at that
/// moment: the proof the record is written before the call is sent.
struct Spy {
    inner: Arc<FakeVims>,
    store: Arc<Mutex<Store>>,
    seen: Mutex<Vec<(Call, Option<VimsWorkspace>)>>,
}

impl Vims for Spy {
    fn call(&self, call: &Call) -> Result<String, VimsError> {
        // The store's lock is the whole daemon's: no call to Vims may be made holding it.
        assert!(
            self.store.try_lock().is_ok(),
            "`{}` was sent with the store locked",
            call.command()
        );
        if call.key().is_some() {
            let held = self
                .store
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .host_runs("acme/widgets")
                .unwrap();
            let entry = held.into_iter().find_map(|h| {
                let HostRunBody::Vims(v) = h.body;
                v.workspaces.into_iter().next()
            });
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((call.clone(), entry));
        }
        self.inner.call(call)
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    store: Arc<Mutex<Store>>,
    fake: Arc<FakeVims>,
    spy: Arc<Spy>,
    hub: Hub,
    state: Arc<VimsState>,
    /// The ledger's wall clock the workers read, in milliseconds: a paced worker sets it to its
    /// pass's `now`, so the spans `limits.minutes` leaves out have bounds a test can name.
    wall: Arc<AtomicU64>,
    skills: std::path::PathBuf,
}

pub(super) const SKILLS_OP: &str = r#"{"id":"op_skills","status":"running"}"#;
pub(super) const SKILLS_DELIVERED: &str = r#"{"id":"op_skills","status":"succeeded","exitCode":0}"#;

fn write_hub_skill(hub: &std::path::Path, name: &str, text: &str) {
    std::fs::create_dir_all(hub.join(name)).unwrap();
    std::fs::write(hub.join(name).join("SKILL.md"), text).unwrap();
}

fn factory_build_text() -> String {
    "---\nname: factory-build\ndescription: Build one issue.\n---\nbody\n".to_owned()
}

impl Rig {
    fn new() -> Self {
        let rig = Self::unstubbed();
        for _ in 0..40 {
            rig.fake
                .when("exec", "foundry:skills", Reply::ok(SKILLS_OP));
            rig.fake
                .when("operation show", "op_skills", Reply::ok(SKILLS_DELIVERED));
        }
        rig
    }

    fn unstubbed() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let fake = Arc::new(FakeVims::new());
        let spy = Arc::new(Spy {
            inner: fake.clone(),
            store: store.clone(),
            seen: Mutex::default(),
        });
        let hub = Hub::default();
        hub.tip("main", BASE);
        hub.file(BASE, config(&["cargo fetch"]));
        hub.tip("feature/x", BRANCH);
        hub.file(BRANCH, config(&["npm ci"]));
        let skills = dir.path().join("home").join(".claude").join("skills");
        write_hub_skill(&skills, "factory-build", &factory_build_text());
        Self {
            skills,
            _dir: dir,
            store,
            fake,
            spy,
            hub,
            state: Arc::default(),
            wall: Arc::default(),
        }
    }

    fn wall(&self) -> WallClock {
        let wall = self.wall.clone();
        Arc::new(move || wall.load(Ordering::SeqCst))
    }

    fn scope() -> Scope {
        Scope {
            me: me(),
            repo: "acme/widgets".into(),
            project: project(),
            login: "tomkaczocha".into(),
            options: VimsOptions {
                template: "widgets".into(),
                gate_template: String::new(),
            },
            hide: Arc::new(|text: &str| text.replace("hunter2-known", "\u{2022}\u{2022}\u{2022}")),
        }
    }

    fn worker(&self) -> VimsWorker<'_> {
        self.worker_with(self.state.clone())
    }

    /// A worker with a state of its own: a coordinator that was killed and started again.
    fn worker_with(&self, state: Arc<VimsState>) -> VimsWorker<'_> {
        VimsWorker::read(
            Some(self.spy.clone()),
            state,
            &self.store,
            &AlwaysHeld(3),
            &self.hub,
            Self::scope(),
        )
        .unwrap()
        .with_wall(self.wall())
        .with_skills(self.skills.clone())
    }

    /// A worker on a machine that cannot reach Vims: every call to it waits.
    fn worker_without_vims(&self) -> VimsWorker<'_> {
        VimsWorker::read(
            None,
            self.state.clone(),
            &self.store,
            &AlwaysHeld(3),
            &self.hub,
            Self::scope(),
        )
        .unwrap()
        .with_wall(self.wall())
    }

    fn on(&self, command: &str, reply: &str) -> &Self {
        self.fake.on(command, Reply::ok(reply));
        self
    }

    /// Everything a build needs from Vims for `execs` steps after the create, each of which
    /// takes a pass to start and one to be seen finished.
    fn script_build(&self, execs: usize) {
        self.on("templates show", &template()).on("new", NEW_OP);
        self.on("operation show", NEW_DONE);
        for n in 1..=execs {
            self.on("exec", &format!(r#"{{"id":"op_{n}","status":"running"}}"#));
            self.on(
                "operation show",
                &format!(r#"{{"id":"op_{n}","status":"succeeded","exitCode":0}}"#),
            );
        }
    }

    fn record(&self) -> Vec<VimsWorkspace> {
        let held = self
            .store
            .lock()
            .unwrap()
            .host_runs("acme/widgets")
            .unwrap();
        held.into_iter()
            .flat_map(|h| {
                let HostRunBody::Vims(v) = h.body;
                v.workspaces
            })
            .collect()
    }

    fn entry(&self) -> VimsWorkspace {
        self.record().into_iter().next().expect("a record")
    }

    fn commands(&self) -> Vec<String> {
        self.fake
            .calls()
            .iter()
            .map(|c| c.command().to_owned())
            .collect()
    }

    fn calls_of(&self, command: &str) -> Vec<Call> {
        self.fake
            .calls()
            .into_iter()
            .filter(|c| c.command() == command)
            .collect()
    }

    fn exec_keys(&self) -> Vec<String> {
        self.calls_of("exec")
            .iter()
            .map(|c| c.key().unwrap().to_owned())
            .collect()
    }

    fn create_build(&self) -> Result<WorkspaceId, WorkerError> {
        self.worker().create(VIMS, new_branch("fac/7-1", "main"))
    }
}

fn request(name: &str, checkout: Checkout) -> CreateWorkspace {
    CreateWorkspace {
        project: project(),
        name: name.into(),
        checkout,
        setup: Setup::Own,
        tag: FactoryTag {
            project: project(),
            run: run().to_string(),
        },
        turn_mode: Default::default(),
        login: None,
    }
}

fn new_branch(name: &str, base: &str) -> CreateWorkspace {
    request(
        name,
        Checkout::NewBranch {
            base: base.into(),
            branch: Some(name.into()),
        },
    )
}

fn existing(name: &str, branch: &str) -> CreateWorkspace {
    request(
        name,
        Checkout::Branch {
            name: branch.into(),
        },
    )
}

fn build_id() -> WorkspaceId {
    workspace_id(&run(), Role::Build)
}

const FETCH_MAIN: &str = "git -c core.hooksPath=/dev/null fetch --quiet --no-tags -- origin '+refs/heads/main:refs/remotes/origin/main'";

// The create.

#[test]
fn a_create_writes_the_record_before_it_sends_new() {
    let rig = Rig::new();
    rig.script_build(0);
    let id = rig.create_build().unwrap();
    assert_eq!(id, build_id());
    assert_eq!(rig.commands(), ["operation list", "templates show", "new"]);
    let seen = rig.spy.seen.lock().unwrap();
    let [(call, Some(held))] = seen.as_slice() else {
        panic!("one changing call, with its record already written: {seen:?}");
    };
    assert_eq!(
        call.key(),
        Some("foundry:acme__widgets__7__1:build:create:1")
    );
    assert_eq!(held.role, Role::Build);
    assert_eq!(held.source, "golden:abc123");
    assert_eq!(held.commit, BASE);
    assert_eq!(held.attempts, BTreeMap::from([("create".to_owned(), 1)]));
    assert_eq!(
        held.setup,
        [FETCH_MAIN, &checkout_new("fac/7-1"), "cargo fetch"]
    );
    assert_eq!(held.vims_id, None);
    drop(seen);
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
}

fn checkout_new(branch: &str) -> String {
    format!(
        "git -c core.hooksPath=/dev/null branch --quiet --no-track -- '{branch}' '{BASE}' && git -c core.hooksPath=/dev/null switch --quiet -- '{branch}'"
    )
}

#[test]
fn a_new_branch_fetches_the_base_and_makes_the_branch_from_its_head() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    assert_eq!(rig.hub.reads(), ["tip main", &format!("file {BASE}")]);
    assert_eq!(
        rig.entry().setup,
        [FETCH_MAIN, &checkout_new("fac/7-1"), "cargo fetch"]
    );
}

#[test]
fn an_existing_branch_is_fetched_and_checked_out_with_its_provision_read_at_its_head() {
    let rig = Rig::new();
    rig.script_build(0);
    let id = rig
        .worker()
        .create(VIMS, existing("fac/7-1-f1", "feature/x"))
        .unwrap();
    assert_eq!(id, workspace_id(&run(), Role::Feedback(1)));
    assert_eq!(
        rig.hub.reads(),
        ["tip feature/x", &format!("file {BRANCH}")]
    );
    let entry = rig.entry();
    assert_eq!(entry.role, Role::Feedback(1));
    assert_eq!(entry.commit, BRANCH);
    assert_eq!(
        entry.setup,
        [
            "git -c core.hooksPath=/dev/null fetch --quiet --no-tags -- origin '+refs/heads/feature/x:refs/remotes/origin/feature/x'".to_owned(),
            format!("git -c core.hooksPath=/dev/null branch --quiet --no-track --force -- 'feature/x' '{BRANCH}' && git -c core.hooksPath=/dev/null switch --quiet -- 'feature/x'"),
            "npm ci".to_owned(),
        ]
    );
    assert_eq!(
        rig.calls_of("new")[0].key(),
        Some("foundry:acme__widgets__7__1:f1:create:1")
    );
}

#[test]
fn a_resume_before_any_push_makes_the_resume_branch_from_the_base() {
    let rig = Rig::new();
    rig.script_build(0);
    let id = rig
        .worker()
        .create(VIMS, new_branch("fac/7-1-r2", "main"))
        .unwrap();
    assert_eq!(id, workspace_id(&run(), Role::Resume(2)));
    let entry = rig.entry();
    assert_eq!(entry.role, Role::Resume(2));
    assert_eq!(entry.setup[1], checkout_new("fac/7-1-r2"));
    assert_eq!(rig.hub.reads(), ["tip main", &format!("file {BASE}")]);
}

#[test]
fn a_missing_config_is_no_provision_and_one_that_does_not_load_is_a_failure() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.hub.files.lock().unwrap().remove(BASE);
    rig.create_build().unwrap();
    assert_eq!(rig.entry().setup.len(), 2);

    let rig = Rig::new();
    rig.script_build(0);
    rig.hub.file(BASE, "not: [valid".into());
    let Err(WorkerError::Failed(said)) = rig.create_build() else {
        panic!("a config that does not load fails the create");
    };
    assert!(said.contains(".dw/config.yml"), "{said}");
    assert!(rig.calls_of("new").is_empty());
    assert!(rig.record().is_empty());
}

#[test]
fn a_tracker_that_cannot_be_reached_is_unreachable_and_one_that_refuses_is_a_failure() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.hub.tips.lock().unwrap().insert(
        "main".into(),
        Err(TrackerError::Timeout {
            command: "gh api".into(),
            seconds: 30,
        }),
    );
    assert!(matches!(
        rig.create_build(),
        Err(WorkerError::Unreachable(_))
    ));
    rig.hub.tips.lock().unwrap().remove("main");
    rig.on("templates show", &template());
    assert!(matches!(rig.create_build(), Err(WorkerError::Failed(_))));
    assert!(rig.calls_of("new").is_empty());
    assert!(rig.record().is_empty());
}

#[test]
fn a_refused_branch_name_sends_nothing() {
    let rig = Rig::new();
    rig.script_build(0);
    for bad in ["-x", "a..b", "a b", "a//b", "a/./b", ""] {
        let worker = rig.worker();
        let made = worker.create(VIMS, new_branch("fac/7-1", bad));
        assert!(matches!(made, Err(WorkerError::Failed(_))), "base {bad:?}");
        let made = worker.create(
            VIMS,
            request(
                "fac/7-1",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: Some(bad.into()),
                },
            ),
        );
        assert!(
            matches!(made, Err(WorkerError::Failed(_))),
            "branch {bad:?}"
        );
        let made = worker.create(VIMS, existing("fac/7-1-f1", bad));
        assert!(matches!(made, Err(WorkerError::Failed(_))), "name {bad:?}");
    }
    let made = rig.worker().create(
        VIMS,
        request(
            "fac/7-1",
            Checkout::NewBranch {
                base: "main".into(),
                branch: None,
            },
        ),
    );
    assert!(matches!(made, Err(WorkerError::Failed(_))));
    assert!(rig.fake.calls().is_empty());
    assert!(rig.hub.reads().is_empty());
    assert!(rig.record().is_empty());
}

#[test]
fn a_workspace_this_run_does_not_name_is_refused() {
    let rig = Rig::new();
    for request in [new_branch("fac/9-1", "main"), new_branch("other", "main")] {
        let Err(WorkerError::Failed(said)) = rig.worker().create(VIMS, request) else {
            panic!("refused");
        };
        assert!(said.contains("no workspace named"), "{said}");
    }
    assert!(rig.fake.calls().is_empty());
}

#[test]
fn a_create_for_a_machine_or_without_a_token_does_nothing() {
    let rig = Rig::new();
    let machine = Target::Machine(me());
    assert!(matches!(
        rig.worker().create(machine, new_branch("fac/7-1", "main")),
        Err(WorkerError::Failed(_))
    ));
    let worker = VimsWorker::read(
        None,
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        Rig::scope(),
    )
    .unwrap();
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("no token is unreachable");
    };
    assert!(said.contains("token"), "{said}");
    assert!(rig.record().is_empty());
}

#[test]
fn a_template_that_names_no_source_for_the_repo_or_no_key_fails_before_anything_is_written() {
    for template in [
        real::template("widgets", Some("golden:abc"), &[("acme/other", "/w")], None),
        real::template("widgets", None, &[("acme/widgets", "/w")], None),
        real::template(
            "widgets",
            Some("golden:abc"),
            &[("acme/a", "/a"), ("acme/b", "/b")],
            None,
        ),
    ] {
        let rig = Rig::new();
        rig.on("templates show", &template);
        assert!(matches!(rig.create_build(), Err(WorkerError::Failed(_))));
        assert!(rig.calls_of("new").is_empty());
        assert!(rig.record().is_empty());
    }
    let rig = Rig::new();
    let mut scope = Rig::scope();
    scope.options.template = " ".into();
    let worker = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        scope,
    )
    .unwrap();
    assert!(matches!(
        worker.create(VIMS, new_branch("fac/7-1", "main")),
        Err(WorkerError::Failed(_))
    ));
    assert_eq!(rig.commands(), ["operation list"]);
}

#[test]
fn a_template_source_named_by_url_or_by_owner_and_name_is_the_checkout() {
    for source in [
        r#"{"repository":"https://github.com/Acme/Widgets.git","path":"/srv/w"}"#,
        r#"{"repository":"ACME/widgets.git","path":"/srv/w"}"#,
    ] {
        let rig = Rig::new();
        rig.on(
            "templates show",
            &real::template_sources(
                "widgets",
                Some("golden:abc"),
                serde_json::json!([serde_json::from_str::<serde_json::Value>(source).unwrap()]),
                None,
            ),
        );
        rig.on("new", NEW_OP);
        rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
        rig.on("operation show", NEW_DONE);
        rig.create_build().unwrap();
        rig.worker().advance(build_id()).unwrap();
        let argv = rig.calls_of("exec")[0].argv();
        let at = argv.iter().position(|a| a == "--cwd").unwrap();
        assert_eq!(argv[at + 1], "srv/w");
    }
}

#[test]
fn a_template_whose_sources_name_no_repo_fails_create_and_sends_no_new() {
    for sources in [
        r#"[{"path":"/srv/w"}]"#,
        r#"[{"path":"/srv/a"},{"path":"/srv/b"}]"#,
    ] {
        let rig = Rig::new();
        rig.on(
            "templates show",
            &real::template_sources("widgets", Some("golden:abc"), sources_json(sources), None),
        );
        rig.on("new", NEW_OP);
        let Err(WorkerError::Failed(said)) = rig.create_build() else {
            panic!("a template whose sources name no repo is refused: {sources}");
        };
        assert!(said.contains("has no source for acme/widgets"), "{said}");
        assert!(rig.calls_of("new").is_empty(), "{sources}");
        assert!(rig.record().is_empty(), "{sources}");
    }
}

fn sources_json(sources: &str) -> serde_json::Value {
    serde_json::from_str(sources).unwrap()
}

/// What each check makes of a template with `sources`: the path of the source the rule finds,
/// the checkout create sends (`None` when create fails and sends no `new`), and whether turn-on
/// and a pass's readiness each accept the template.
fn the_source_at_each_check(sources: &str) -> (Option<String>, Option<String>, bool, bool) {
    let template = real::template_sources(
        "widgets",
        Some("golden:abc"),
        sources_json(sources),
        Some(4),
    );
    let rule = crate::factory::vims::rules::repo_source(
        &crate::factory::vims::Template::read(&real::data(&template)).unwrap(),
        "acme/widgets",
    )
    .map(|source| source.path.clone());

    let rig = Rig::new();
    rig.on("templates show", &template);
    rig.on("new", NEW_OP);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.on("operation show", NEW_DONE);
    let create = match rig.create_build() {
        Ok(id) => {
            rig.worker().advance(id).unwrap();
            let argv = rig.calls_of("exec")[0].argv();
            let at = argv.iter().position(|a| a == "--cwd").unwrap();
            Some(format!("/{}", argv[at + 1]))
        }
        Err(WorkerError::Failed(_)) => {
            assert!(rig.calls_of("new").is_empty(), "{sources}");
            None
        }
        Err(other) => panic!("{sources}: {other:?}"),
    };

    let links = real::github(&[("acme", "tomkaczocha")]);
    let vims = Arc::new(FakeVims::new());
    vims.on("github", Reply::ok(links));
    vims.on("templates show", Reply::ok(template.clone()));
    let ask = crate::factory::vims::rules::VimsAsk {
        repo: "acme/widgets".into(),
        login: Some("tomkaczocha".into()),
        template: "widgets".into(),
        gate_template: None,
    };
    let until = tokio::time::Instant::now() + Duration::from_secs(60);
    let turn_on = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::factory::vims::rules::ask_vims(vims, ask, until));
    let turn_on = match turn_on {
        Ok(()) => true,
        Err(refusal) => {
            assert_eq!(
                refusal.why,
                "cannot turn vims on: the template does not have the project's repo as its source",
                "{sources}"
            );
            false
        }
    };

    let vims = FakeVims::new();
    vims.on("templates show", Reply::ok(template));
    let options = VimsOptions {
        template: "widgets".into(),
        gate_template: String::new(),
    };
    let ask = Ask {
        login: "tomkaczocha",
        repo: "acme/widgets",
        options: &options,
    };
    let github = Ok(crate::factory::vims::GithubLinks {
        links: vec![crate::factory::vims::GithubLink {
            owner: "acme".into(),
            login: "tomkaczocha".into(),
            repos: None,
        }],
    });
    let readiness = match crate::factory::vims::room::ready(&vims, &ask, &github) {
        Ok(_) => true,
        Err(why) => {
            assert_eq!(
                why,
                NotReady::Refused(
                    "the build template does not have the project's repo as its source".into()
                ),
                "{sources}"
            );
            false
        }
    };
    (rule, create, turn_on, readiness)
}

#[test]
fn the_source_rule_answers_alike_at_create_turn_on_and_readiness() {
    for (sources, found) in [
        (
            r#"[{"repository":"https://github.com/Acme/Widgets.git","path":"/srv/w"}]"#,
            Some("/srv/w"),
        ),
        (
            r#"[{"repository":"acme/other","path":"/srv/o"},{"repository":"ACME/widgets","path":"/srv/w"}]"#,
            Some("/srv/w"),
        ),
        (r#"[{"path":"/srv/w"}]"#, None),
        (r#"[{"path":"/srv/a"},{"path":"/srv/b"}]"#, None),
    ] {
        let found = found.map(str::to_owned);
        let accepted = found.is_some();
        assert_eq!(
            the_source_at_each_check(sources),
            (found.clone(), found, accepted, accepted),
            "{sources}"
        );
    }
}

#[test]
fn a_repeat_create_is_answered_with_the_first_and_sends_nothing() {
    let rig = Rig::new();
    rig.script_build(0);
    let first = rig.create_build().unwrap();
    let before = rig.fake.calls().len();
    let reads = rig.hub.reads().len();
    assert_eq!(rig.create_build().unwrap(), first);
    assert_eq!(rig.fake.calls().len(), before);
    assert_eq!(rig.hub.reads().len(), reads);
    assert_eq!(rig.record().len(), 1);
}

/// The build workspace removed: its create's operation read, and its remove done. A later round's
/// workspace is made only after that (P2c, "No stale push").
fn removed_build(rig: &Rig) {
    rig.on("remove", "{}");
    rig.worker().archive(build_id()).unwrap();
    assert!(rig.record().iter().all(|w| w.role != Role::Build));
}

#[test]
fn a_later_round_reads_the_template_again_and_never_copies_the_key_of_another_role() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.on(
        "templates show",
        &real::template(
            "widgets",
            Some("golden:newer"),
            &[("acme/widgets", "/workspace/widgets")],
            None,
        ),
    );
    rig.on(
        "new",
        r#"{"id":"op_f","status":"running","workspaceId":"wsp_2"}"#,
    );
    rig.create_build().unwrap();
    assert_eq!(rig.entry().source, "golden:abc123");
    removed_build(&rig);
    rig.worker()
        .create(VIMS, existing("fac/7-1-f1", "feature/x"))
        .unwrap();
    assert_eq!(rig.calls_of("templates show").len(), 2);
    let record = rig.record();
    assert_eq!(record.len(), 1);
    assert_eq!(record[0].role, Role::Feedback(1));
    assert_eq!(record[0].source, "golden:newer");
    let news = rig.calls_of("new");
    assert_eq!(news[0].argv()[1], "golden:abc123");
    assert_eq!(news[1].argv()[1], "golden:newer");
}

#[test]
fn a_record_that_cannot_be_written_sends_nothing() {
    let rig = Rig::new();
    rig.script_build(0);
    let worker = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &Lost,
        &rig.hub,
        Rig::scope(),
    )
    .unwrap();
    assert!(matches!(
        worker.create(VIMS, new_branch("fac/7-1", "main")),
        Err(WorkerError::Failed(_))
    ));
    assert!(rig.calls_of("new").is_empty());
    assert!(rig.record().is_empty());
}

mod turn_mode {
    use super::*;
    use foundry_proto::factory::TurnMode;

    fn held_mode(rig: &Rig) -> (u64, TurnMode) {
        let held = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
        assert_eq!(held.len(), 1);
        let HostRunBody::Vims(v) = &held[0].body;
        (held[0].generation, v.turn_mode)
    }

    fn create_in(rig: &Rig, mode: TurnMode) {
        rig.script_build(0);
        rig.worker()
            .create(
                VIMS,
                CreateWorkspace {
                    turn_mode: mode,
                    ..new_branch("fac/7-1", "main")
                },
            )
            .unwrap();
    }

    #[test]
    fn a_create_on_the_relay_records_relay_in_the_host_run() {
        let rig = Rig::new();
        create_in(&rig, TurnMode::Relay);
        assert_eq!(held_mode(&rig).1, TurnMode::Relay);
    }

    #[test]
    fn a_headless_create_records_headless() {
        let rig = Rig::new();
        create_in(&rig, TurnMode::Headless);
        assert_eq!(held_mode(&rig).1, TurnMode::Headless);
    }

    #[test]
    fn a_new_lease_holder_keeps_the_relay_mode_of_the_run() {
        let rig = Rig::new();
        create_in(&rig, TurnMode::Relay);
        let worker = VimsWorker::read(
            Some(rig.spy.clone()),
            Arc::default(),
            &rig.store,
            &AlwaysHeld(9),
            &rig.hub,
            Rig::scope(),
        )
        .unwrap();
        rig.on("operation show", NEW_DONE).on("stop", "{}");
        worker.keep(build_id()).unwrap();
        assert_eq!(held_mode(&rig), (9, TurnMode::Relay));
    }
}

#[test]
fn a_record_of_an_older_generation_is_carried_into_the_new_generations() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    let worker = VimsWorker::read(
        Some(rig.spy.clone()),
        Arc::default(),
        &rig.store,
        &AlwaysHeld(9),
        &rig.hub,
        Rig::scope(),
    )
    .unwrap();
    rig.on("operation show", NEW_DONE).on("stop", "{}");
    worker.keep(build_id()).unwrap();
    let held = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].generation, 9);
    let HostRunBody::Vims(v) = &held[0].body;
    assert_eq!(v.workspaces.len(), 1);
    assert_eq!(v.workspaces[0].role, Role::Build);
    assert_eq!(v.workspaces[0].attempts.get("create"), Some(&1));
    assert_eq!(v.workspaces[0].attempts.get("stop"), Some(&1));
}

// The steps after the create.

#[test]
fn each_exec_runs_the_command_through_bash_as_one_argument_in_the_checkout() {
    let rig = Rig::new();
    rig.hub.file(BASE, config(&["echo 'a b'; make -j4"]));
    rig.script_build(3);
    rig.create_build().unwrap();
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
    }
    let execs = rig.calls_of("exec");
    assert_eq!(execs.len(), 3);
    let keys = rig.exec_keys();
    assert_eq!(
        keys,
        [
            "foundry:acme__widgets__7__1:build:fetch:1",
            "foundry:acme__widgets__7__1:build:checkout:1",
            "foundry:acme__widgets__7__1:build:provision:1:1",
        ]
    );
    let setup = rig.entry().setup;
    for (call, command) in execs.iter().zip(&setup) {
        let expected: Vec<String> = [
            "exec",
            "wsp_1",
            "--no-wait",
            "--cwd",
            "workspace/widgets",
            "--timeout",
            "1800",
            "--idempotency-key",
            call.key().unwrap(),
            "--json",
            "--",
            "bash",
            "-lc",
            command,
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(call.argv(), expected);
    }
    assert_eq!(setup[2], "echo 'a b'; make -j4");
}

#[test]
fn every_changing_call_is_sent_after_the_record_holds_its_attempt_and_one_step_goes_each_pass() {
    let rig = Rig::new();
    rig.script_build(3);
    rig.create_build().unwrap();
    let mut sent = vec![rig.exec_keys().len()];
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
        sent.push(rig.exec_keys().len());
    }
    assert_eq!(sent, [0, 1, 2, 3, 3]);
    let seen = rig.spy.seen.lock().unwrap();
    assert_eq!(seen.len(), 4);
    for (call, held) in seen.iter() {
        let key = call.key().unwrap();
        let (step, attempt) = key
            .strip_prefix(&format!("{KEY}:"))
            .and_then(|rest| rest.rsplit_once(':'))
            .unwrap();
        let held = held.as_ref().expect("a record before the call");
        assert_eq!(
            held.attempts.get(step).map(u32::to_string).as_deref(),
            Some(attempt)
        );
    }
    let entry = rig.entry();
    assert_eq!(entry.attempts.len(), 4);
    assert_eq!(entry.vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(rig.state.setup(build_id()), SetupState::Done);
}

#[test]
fn no_pass_sends_the_next_step_while_the_step_before_runs() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.on("operation show", r#"{"id":"op_new","status":"running"}"#);
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#);
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert!(rig.calls_of("exec").is_empty());
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys().len(), 1);
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys().len(), 1);
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
}

#[test]
fn a_create_whose_answer_is_lost_is_found_by_its_key_and_sent_no_second_time() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::ok(NEW_OP).dropped());
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    assert_eq!(rig.create_build().unwrap(), build_id());
    assert_eq!(rig.entry().vims_id, None);
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    let lookup = rig.calls_of("operation list");
    assert_eq!(lookup.len(), 2);
    assert!(
        lookup[1]
            .argv()
            .contains(&"foundry:acme__widgets__7__1:build:create:1".to_owned())
    );
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(
        rig.exec_keys(),
        ["foundry:acme__widgets__7__1:build:fetch:1"]
    );
}

#[test]
fn a_lookup_that_gets_no_answer_sends_nothing_and_the_step_waits() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::ok(NEW_OP).dropped());
    rig.create_build().unwrap();
    rig.fake.on("operation list", Reply::timeout());
    let Err(WorkerError::Unreachable(_)) = rig.worker().advance(build_id()) else {
        panic!("a lookup with no answer is unreachable");
    };
    assert_eq!(rig.calls_of("new").len(), 1);
    assert!(rig.calls_of("exec").is_empty());
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
}

#[test]
fn a_create_vims_never_took_is_sent_again_under_the_same_key() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::not_run("no vims"));
    rig.on("new", NEW_OP);
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    assert_eq!(rig.create_build().unwrap(), build_id());
    rig.worker().advance(build_id()).unwrap();
    let keys: Vec<String> = rig
        .calls_of("new")
        .iter()
        .map(|c| c.key().unwrap().to_owned())
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
    assert!(rig.exec_keys().is_empty());
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys().len(), 1);
}

#[test]
fn a_send_that_gets_no_answer_is_looked_up_by_its_key_before_it_is_sent_again() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake.on(
        "exec",
        Reply::ok(r#"{"id":"op_1","status":"running"}"#).dropped(),
    );
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys().len(), 1);
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#);
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys().len(), 1);
    assert_eq!(rig.calls_of("operation list").len(), 2);
}

#[test]
fn a_coordinator_killed_between_two_setup_commands_runs_neither_twice() {
    let rig = Rig::new();
    rig.script_build(3);
    rig.create_build().unwrap();
    // Each pass is a coordinator that knows nothing but the record and the keys, so it reads
    // the template's checkout path again before each command it sends.
    for _ in 0..3 {
        rig.on("templates show", &template());
    }
    for _ in 0..4 {
        rig.worker_with(Arc::default()).advance(build_id()).unwrap();
    }
    let keys = rig.exec_keys();
    assert_eq!(
        keys,
        [
            "foundry:acme__widgets__7__1:build:fetch:1",
            "foundry:acme__widgets__7__1:build:checkout:1",
            "foundry:acme__widgets__7__1:build:provision:1:1",
        ]
    );
    assert_eq!(rig.calls_of("new").len(), 1);
    assert_eq!(rig.entry().attempts.len(), 4);
}

#[test]
fn a_coordinator_killed_after_the_record_and_before_the_send_sends_the_same_key() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.on("operation show", NEW_DONE);
    rig.fake.on("exec", Reply::not_run("killed"));
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.entry().attempts["fetch"], 1);
    rig.on("templates show", &template());
    rig.worker_with(Arc::default()).advance(build_id()).unwrap();
    assert_eq!(
        rig.exec_keys(),
        [
            "foundry:acme__widgets__7__1:build:fetch:1",
            "foundry:acme__widgets__7__1:build:fetch:1"
        ]
    );
    assert_eq!(rig.entry().attempts["fetch"], 1);
}

// A failed or unknown setup.

/// A build taken to the pass that sees its one provision command end as `ended`, whatever the
/// first two steps did well. Answers the last advance.
fn build_ending(rig: &Rig, ended: &str) -> Result<(), WorkerError> {
    rig.script_build(2);
    rig.on("exec", r#"{"id":"op_3","status":"running"}"#);
    rig.create_build().unwrap();
    for _ in 0..3 {
        rig.worker().advance(build_id()).unwrap();
    }
    rig.on("operation show", ended);
    rig.worker().advance(build_id())
}

const NOISY: &str =
    "downloaded abcdefghij0123456789klmnopqr from https://github.com/o/r/pull/1 failed";

#[test]
fn a_provision_failure_is_never_run_again_and_reads_as_its_exit_code_with_the_logs_as_its_tail() {
    let rig = Rig::new();
    rig.on("operation logs", NOISY);
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    let view = view_of(&rig, Some(rig.spy.clone() as Arc<dyn Vims>), Duration::ZERO);
    let terminal = setup_terminal(&run(), Role::Build);
    assert_eq!(
        view.terminal(terminal),
        Some((TerminalState::Exited, Some(2)))
    );
    let tail = rig.worker().tail(terminal).unwrap();
    assert!(tail.contains("https://github.com/o/r/pull/1"), "{tail}");
    assert!(!tail.contains("abcdefghij0123456789klmnopqr"), "{tail}");
    let before = rig.fake.calls().len();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.fake.calls().len(), before);
    assert_eq!(rig.exec_keys().len(), 3);
}

#[test]
fn a_failure_reads_the_same_after_a_restart() {
    let rig = Rig::new();
    rig.on("operation logs", NOISY);
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    let fresh: Arc<VimsState> = Arc::default();
    rig.on(
        "operation show",
        r#"{"id":"op_3","status":"succeeded","exitCode":2}"#,
    );
    rig.on("operation logs", NOISY);
    rig.worker_with(fresh.clone()).advance(build_id()).unwrap();
    assert!(matches!(
        fresh.setup(build_id()),
        SetupState::Failed { code: Some(2), .. }
    ));
    assert_eq!(rig.exec_keys().len(), 3);
}

#[test]
fn a_provision_failure_s_tail_holds_what_it_printed_on_stderr() {
    let rig = Rig::new();
    rig.on(
        "operation logs",
        &real::streamed("fatal: could not read from remote repository\n", "", 2),
    );
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    let tail = rig
        .worker()
        .tail(setup_terminal(&run(), Role::Build))
        .unwrap();
    assert!(
        tail.contains("fatal: could not read from remote repository"),
        "{tail}"
    );
}

// A failed step whose logs cannot be read (#702).

#[test]
fn a_failed_step_whose_logs_answer_on_the_second_read_settles_with_them() {
    let rig = Rig::new();
    rig.fake
        .on("operation logs", Reply::not_run("vims did not start"));
    rig.on("operation logs", NOISY);
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    // The read errored: the failure waits for its output.
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
    rig.worker().advance(build_id()).unwrap();
    assert!(
        matches!(
            rig.state.setup(build_id()),
            SetupState::Failed { code: Some(2), .. }
        ),
        "{:?}",
        rig.state.setup(build_id())
    );
    let tail = rig
        .worker()
        .tail(setup_terminal(&run(), Role::Build))
        .unwrap();
    assert!(tail.contains("https://github.com/o/r/pull/1"), "{tail}");
    assert!(!tail.contains("abcdefghij0123456789klmnopqr"), "{tail}");
    assert!(!tail.contains("could not be read"), "{tail}");
    assert_eq!(rig.calls_of("operation logs").len(), 2);
    // The step is a result, run never again.
    assert_eq!(rig.exec_keys().len(), 3);
}

#[test]
fn a_failed_step_whose_logs_never_answer_settles_after_three_passes_with_the_fallback_and_says_so()
{
    let rig = Rig::new();
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
    rig.worker().advance(build_id()).unwrap();
    assert!(
        matches!(
            rig.state.setup(build_id()),
            SetupState::Failed { code: Some(2), .. }
        ),
        "{:?}",
        rig.state.setup(build_id())
    );
    let tail = rig
        .worker()
        .tail(setup_terminal(&run(), Role::Build))
        .unwrap();
    assert!(
        tail.contains("provision:1") && tail.contains("exit code 2"),
        "{tail}"
    );
    assert!(tail.contains("could not be read"), "{tail}");
    assert_eq!(rig.calls_of("operation logs").len(), 3);
    // Settled: no failure waits for its logs, and nothing more is read or sent.
    assert_eq!(rig.state.unread_code(build_id(), "op_3"), None);
    let before = rig.fake.calls().len();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.fake.calls().len(), before);
    assert_eq!(rig.exec_keys().len(), 3);
}

#[test]
fn reads_of_a_failed_step_s_logs_in_one_pass_count_as_one_pass() {
    let rig = Rig::new();
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    // One pass that advances the workspace twice reads twice and counts once.
    let pass = rig.worker();
    pass.advance(build_id()).unwrap();
    pass.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("operation logs").len(), 3);
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
    rig.worker().advance(build_id()).unwrap();
    assert!(
        matches!(
            rig.state.setup(build_id()),
            SetupState::Failed { code: Some(2), .. }
        ),
        "{:?}",
        rig.state.setup(build_id())
    );
}

#[test]
fn a_failure_waiting_for_its_logs_is_known_only_by_its_operation_and_until_it_settles() {
    let state = VimsState::default();
    let workspace = build_id();
    assert_eq!(state.logs_unread(workspace, "op_a", 2, 1), 1);
    assert_eq!(state.unread_code(workspace, "op_a"), Some(2));
    // Another operation of the workspace is no failure waiting for its logs.
    assert_eq!(state.unread_code(workspace, "op_b"), None);
    assert_eq!(state.logs_unread(workspace, "op_a", 2, 2), 2);
    state.logs_settled(workspace);
    assert_eq!(state.unread_code(workspace, "op_a"), None);
    // A settled failure counts afresh.
    assert_eq!(state.logs_unread(workspace, "op_a", 2, 3), 1);
}

#[test]
fn a_failed_step_whose_logs_answer_empty_at_once_settles_with_the_fallback_alone() {
    let rig = Rig::new();
    rig.on("operation logs", "");
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { code: Some(2), .. }
    ));
    let tail = rig
        .worker()
        .tail(setup_terminal(&run(), Role::Build))
        .unwrap();
    assert!(
        tail.contains("provision:1") && tail.contains("exit code 2"),
        "{tail}"
    );
    assert!(!tail.contains("could not be read"), "{tail}");
    assert_eq!(rig.calls_of("operation logs").len(), 1);
}

#[test]
fn a_command_past_its_limit_reads_as_124() {
    let rig = Rig::new();
    build_ending(
        &rig,
        r#"{"id":"op_3","status":"failed","error":{"code":"HOST_COMMAND_TIMEOUT","message":"too long"}}"#,
    )
    .unwrap();
    // The logs could not be read: they are read again on the next two passes.
    for _ in 0..2 {
        rig.worker().advance(build_id()).unwrap();
    }
    let terminal = setup_terminal(&run(), Role::Build);
    let view = view_of(&rig, None, Duration::ZERO);
    assert_eq!(
        view.terminal(terminal),
        Some((TerminalState::Exited, Some(124)))
    );
    assert_eq!(rig.exec_keys().len(), 3);
    // Still unread: the output names the step and its code, and says so.
    let tail = rig.worker().tail(terminal).unwrap();
    assert!(
        tail.contains("provision:1") && tail.contains("124") && tail.contains("could not be read"),
        "{tail}"
    );
}

#[test]
fn a_failed_command_with_an_exit_code_is_a_result_and_never_zero() {
    let rig = Rig::new();
    rig.on("operation logs", "");
    build_ending(&rig, r#"{"id":"op_3","status":"failed","exitCode":0}"#).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { code: Some(1), .. } | SetupState::Failed { code: None, .. }
    ));
    let view = view_of(&rig, None, Duration::ZERO);
    let (state, code) = view.terminal(setup_terminal(&run(), Role::Build)).unwrap();
    assert_eq!(state, TerminalState::Exited);
    assert_ne!(code, Some(0));
}

#[test]
fn an_outcome_that_stays_unknown_reads_as_exited_with_no_code_and_its_reason_is_the_tail() {
    let rig = Rig::new();
    rig.script_build(2);
    rig.on("exec", r#"{"id":"op_3","status":"running"}"#);
    rig.create_build().unwrap();
    for _ in 0..3 {
        rig.worker().advance(build_id()).unwrap();
    }
    rig.fake.on(
        "operation show",
        Reply::refused("NOT_FOUND", "no such operation"),
    );
    rig.worker().advance(build_id()).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Unknown { .. }
    ));
    let terminal = setup_terminal(&run(), Role::Build);
    let view = view_of(&rig, None, Duration::ZERO);
    assert_eq!(view.terminal(terminal), Some((TerminalState::Exited, None)));
    let tail = rig.worker().tail(terminal).unwrap();
    assert!(tail.contains("provision:1"), "{tail}");
    let before = rig.fake.calls().len();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.fake.calls().len(), before);
}

#[test]
fn a_finished_exec_with_no_exit_code_is_an_unknown_outcome() {
    let rig = Rig::new();
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded"}"#).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Unknown { .. }
    ));
}

#[test]
fn an_operation_vims_no_longer_knows_is_an_unknown_outcome() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on("new", NEW_OP);
    // The create's operation is known from its answer; Vims then says it does not know it.
    rig.create_build().unwrap();
    rig.fake
        .on("operation show", Reply::refused("NOT_FOUND", "gone"));
    rig.worker().advance(build_id()).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Unknown { .. }
    ));
    assert!(rig.calls_of("exec").is_empty());
}

// What the run reads.

fn view_of(rig: &Rig, vims: Option<Arc<dyn Vims>>, now: Duration) -> VimsView {
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    VimsView::read(vims.as_deref(), &rig.state, &runs, project(), me(), now)
}

fn read_at(rig: &Rig, answer: Option<Reply>, now: u64) -> VimsView {
    if let Some(answer) = answer {
        rig.fake.on("github", answer);
        view_of(rig, Some(rig.spy.clone()), Duration::from_secs(now))
    } else {
        view_of(rig, None, Duration::from_secs(now))
    }
}

#[test]
fn vims_is_online_while_github_answers_even_with_a_refusal_and_not_otherwise() {
    let rig = Rig::new();
    let ok = Reply::ok(tom());
    assert!(read_at(&rig, Some(ok), 0).online());
    let refused = Reply::refused("UNAUTHORIZED", "no");
    assert!(read_at(&rig, Some(refused), 0).online());
    assert!(!read_at(&rig, Some(Reply::timeout()), 0).online());
    assert!(!read_at(&rig, Some(Reply::not_run("no vims")), 0).online());
    assert!(!read_at(&rig, Some(Reply::exit(1, "", "boom")), 0).online());
    assert!(!read_at(&rig, None, 0).online());
}

#[test]
fn a_github_answer_that_cannot_be_read_is_online_and_not_unreachable_but_not_ready() {
    let unreadable = [
        real::edited(real::GITHUB, |data| {
            data.as_object_mut().unwrap().remove("connections");
        }),
        real::edited(real::GITHUB, |data| {
            *data = serde_json::json!({"login": "tomkaczocha"});
        }),
        real::edited(real::GITHUB, |data| {
            data["connections"][0].as_object_mut().unwrap().remove("as");
        }),
    ];
    let options = VimsOptions {
        template: "widgets".into(),
        gate_template: String::new(),
    };
    let ask = Ask {
        login: "tomkaczocha",
        repo: "Care-Vicinity/widgets",
        options: &options,
    };
    for answer in unreadable {
        let rig = Rig::new();
        assert!(read_at(&rig, Some(Reply::ok(tom())), 100).online());
        let view = read_at(&rig, Some(Reply::ok(answer.clone())), 110);
        assert!(view.online(), "{answer}");
        assert_eq!(view.unreachable_for(), Duration::ZERO, "{answer}");
        rig.on("github", &answer);
        let before = rig.calls_of("github").len();
        let view = VimsView::read_asked(
            Some(rig.spy.as_ref()),
            &rig.state,
            &[],
            project(),
            me(),
            Duration::from_secs(150),
            &ask,
        );
        assert_eq!(rig.calls_of("github").len(), before + 1, "{answer}");
        assert!(view.online(), "{answer}");
        assert_eq!(view.unreachable_for(), Duration::ZERO, "{answer}");
        match view.readiness() {
            Some(Err(NotReady::Unasked(why))) => {
                assert!(why.contains("gave no answer Foundry can read"), "{why}")
            }
            other => panic!("{answer}: {other:?}"),
        }
        assert!(!read_at(&rig, Some(Reply::timeout()), 160).online());
        assert_eq!(
            read_at(&rig, Some(Reply::timeout()), 200).unreachable_for(),
            Duration::from_secs(40),
            "{answer}"
        );
    }
}

#[test]
fn a_view_makes_one_read_of_vims() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    let before = rig.fake.calls().len();
    let view = read_at(&rig, Some(Reply::ok(tom())), 0);
    assert!(view.online());
    let calls = rig.fake.calls();
    assert_eq!(calls.len(), before + 1);
    assert_eq!(calls[before].command(), "github");
}

#[test]
fn unreachable_for_counts_only_while_vims_does_not_answer_and_is_zero_once_it_does() {
    let rig = Rig::new();
    let ok = || Some(Reply::ok(tom()));
    assert_eq!(read_at(&rig, ok(), 100).unreachable_for(), Duration::ZERO);
    assert_eq!(
        read_at(&rig, Some(Reply::timeout()), 110).unreachable_for(),
        Duration::ZERO
    );
    assert_eq!(
        read_at(&rig, Some(Reply::timeout()), 150).unreachable_for(),
        Duration::from_secs(40)
    );
    assert_eq!(
        read_at(&rig, None, 400).unreachable_for(),
        Duration::from_secs(290)
    );
    assert_eq!(read_at(&rig, ok(), 500).unreachable_for(), Duration::ZERO);
    assert_eq!(
        read_at(&rig, Some(Reply::timeout()), 600).unreachable_for(),
        Duration::ZERO
    );
    assert_eq!(
        read_at(&rig, Some(Reply::timeout()), 700).unreachable_for(),
        Duration::from_secs(100)
    );
}

#[test]
fn a_view_answers_the_workspace_named_from_the_host_run_record() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    let view = read_at(&rig, None, 0);
    let found = view.workspaces_named(project(), "fac/7-1");
    assert_eq!(found.len(), 1);
    let record = found[0];
    assert_eq!(record.body.id, build_id());
    assert_eq!(record.body.project, project());
    assert_eq!(record.body.branch, "fac/7-1");
    assert_eq!(record.body.setup, Some(setup_terminal(&run(), Role::Build)));
    assert_eq!(record.owner, me());
    assert!(!record.deleted);
    assert!(view.workspaces_named(project(), "fac/8-1").is_empty());
    assert!(
        view.workspaces_named(ProjectId(uuid::Uuid::from_u128(1)), "fac/7-1")
            .is_empty()
    );
}

#[test]
fn a_setup_that_is_still_running_reads_as_running_and_an_unknown_terminal_as_none() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    let view = read_at(&rig, None, 0);
    let terminal = setup_terminal(&run(), Role::Build);
    assert_eq!(
        view.terminal(terminal),
        Some((TerminalState::Running, None))
    );
    assert_eq!(
        view.terminal(foundry_proto::ids::TerminalId::random()),
        None
    );
    assert!(matches!(
        rig.worker().tail(foundry_proto::ids::TerminalId::random()),
        Err(WorkerError::Failed(_))
    ));
}

#[test]
fn a_finished_setup_reads_as_exited_with_zero() {
    let rig = Rig::new();
    rig.script_build(3);
    rig.create_build().unwrap();
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
    }
    let view = read_at(&rig, None, 0);
    assert_eq!(
        view.terminal(setup_terminal(&run(), Role::Build)),
        Some((TerminalState::Exited, Some(0)))
    );
}

// Who owns what.

#[test]
fn the_worker_owns_the_workspace_session_and_terminal_of_each_role_in_the_record() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    let worker = rig.worker();
    assert!(worker.owns_workspace(build_id()));
    assert!(worker.owns_session(session_id(&run(), Role::Build)));
    assert!(worker.owns_terminal(setup_terminal(&run(), Role::Build)));
    assert!(!worker.owns_workspace(workspace_id(&run(), Role::Resume(1))));
    assert!(!worker.owns_workspace(WorkspaceId::random()));
    assert!(!worker.owns_session(foundry_proto::ids::SessionId::random()));
    assert!(!worker.owns_terminal(foundry_proto::ids::TerminalId::random()));
}

#[test]
fn a_workspace_and_a_session_the_records_do_not_hold_are_left_alone() {
    let rig = Rig::new();
    let worker = rig.worker();
    let id = build_id();
    // No workspace, no session.
    assert!(matches!(
        worker.turn(session_id(&run(), Role::Build), 1),
        Err(WorkerError::Failed(_))
    ));
    // Foundry touches only the workspaces of its own host_run records.
    for done in [
        worker.rest(id),
        worker.wake(id),
        worker.keep(id),
        worker.end_sessions(id),
        worker.archive(id),
    ] {
        assert_eq!(done, Ok(()));
    }
    worker.tidy();
    assert!(rig.fake.calls().is_empty());
}

#[test]
fn the_ids_and_the_vims_id_stay_out_of_what_a_failure_says() {
    let rig = Rig::new();
    build_ending(&rig, r#"{"id":"op_3","status":"succeeded","exitCode":2}"#).unwrap();
    let entry = rig.entry();
    assert_eq!(entry.session, None);
    let tail = rig
        .worker()
        .tail(setup_terminal(&run(), Role::Build))
        .unwrap();
    assert!(!tail.contains("wsp_1"));
    assert!(!tail.contains(&build_id().to_string()));
}

// The one rule for what is tried again: only a create refused for a limit (P2c, V10).

const FETCH_1: &str = "foundry:acme__widgets__7__1:build:fetch:1";

#[test]
fn a_lasting_refusal_ends_the_setup_at_once_with_no_resend() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake.on("exec", Reply::refused("FORBIDDEN", "no"));
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [FETCH_1]);
    let SetupState::Failed { output, .. } = rig.state.setup(build_id()) else {
        panic!("setup failed");
    };
    assert!(output.contains("FORBIDDEN"), "{output}");
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [FETCH_1]);
}

#[test]
fn a_create_refused_for_good_ends_the_setup_when_it_is_sent() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake
        .on("new", Reply::refused("UNAUTHORIZED", "bad token"));
    assert_eq!(rig.create_build().unwrap(), build_id());
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { .. }
    ));
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_create_refused_for_a_limit_waits_and_is_tried_again_under_each_next_attempt() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    for _ in 0..5 {
        rig.fake.on(
            "new",
            Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
        );
    }
    rig.create_build().unwrap();
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
    }
    assert_eq!(rig.calls_of("new").len(), 5);
    assert_eq!(rig.entry().attempts["create"], 6);
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
}

#[test]
fn a_command_whose_operation_ended_with_no_exit_code_is_never_sent_again() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.on(
        "operation show",
        r#"{"id":"op_1","status":"failed","error":{"code":"WORKSPACE_LOST","message":"gone"}}"#,
    );
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    rig.worker().advance(build_id()).unwrap();
    let SetupState::Unknown { reason } = rig.state.setup(build_id()) else {
        panic!("an unknown outcome");
    };
    assert!(
        reason.contains("fetch") && reason.contains("WORKSPACE_LOST"),
        "{reason}"
    );
    assert_eq!(rig.exec_keys(), [FETCH_1]);
    let view = view_of(&rig, None, Duration::ZERO);
    assert_eq!(
        view.terminal(setup_terminal(&run(), Role::Build)),
        Some((TerminalState::Exited, None))
    );
}

// What a restarted holder reads again, and a second workspace of a run.

#[test]
fn a_restarted_worker_reads_the_checkout_path_of_a_retired_template_and_goes_on() {
    let rig = Rig::new();
    rig.script_build(1);
    rig.create_build().unwrap();
    rig.on(
        "templates show",
        &real::retired(&real::template(
            "widgets",
            None,
            &[("acme/widgets", "/moved/widgets")],
            None,
        )),
    );
    rig.worker_with(Arc::default()).advance(build_id()).unwrap();
    let argv = rig.calls_of("exec")[0].argv();
    let at = argv.iter().position(|a| a == "--cwd").unwrap();
    assert_eq!(argv[at + 1], "moved/widgets");
}

#[test]
fn a_restarted_worker_waits_for_a_template_it_cannot_read_and_fails_one_that_lost_the_repo() {
    let rig = Rig::new();
    rig.script_build(1);
    rig.create_build().unwrap();
    rig.fake.on("templates show", Reply::timeout());
    let Err(WorkerError::Unreachable(_)) = rig.worker_with(Arc::default()).advance(build_id())
    else {
        panic!("an unreadable template waits");
    };
    assert!(rig.exec_keys().is_empty());
    rig.on(
        "templates show",
        &real::template("widgets", None, &[("acme/other", "/o")], None),
    );
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    let SetupState::Failed { output, .. } = state.setup(build_id()) else {
        panic!("setup failed");
    };
    assert!(output.contains("acme/widgets"), "{output}");
    assert!(rig.exec_keys().is_empty());
}

#[test]
fn a_second_workspace_of_a_run_is_made_and_set_up_once_the_first_is_removed() {
    let rig = Rig::new();
    rig.script_build(3);
    rig.create_build().unwrap();
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
    }
    removed_build(&rig);
    rig.on("templates show", &template());
    rig.on(
        "new",
        r#"{"id":"op_f","status":"running","workspaceId":"wsp_2"}"#,
    );
    rig.on(
        "operation show",
        r#"{"id":"op_f","status":"succeeded","workspaceId":"wsp_2"}"#,
    );
    rig.on("exec", r#"{"id":"op_f1","status":"running"}"#);
    let feedback = workspace_id(&run(), Role::Feedback(1));
    let templates = rig.calls_of("templates show").len();
    assert_eq!(
        rig.worker()
            .create(VIMS, existing("fac/7-1-f1", "feature/x"))
            .unwrap(),
        feedback
    );
    assert_eq!(rig.calls_of("templates show").len(), templates + 1);
    // A restarted holder: only the new workspace's keys are looked up and written.
    rig.on("templates show", &template());
    let lists = rig.calls_of("operation list").len();
    rig.worker_with(Arc::default()).advance(feedback).unwrap();
    let record = rig.record();
    assert_eq!(record.len(), 1);
    assert_eq!(record[0].role, Role::Feedback(1));
    assert_eq!(record[0].attempts.len(), 2);
    assert_eq!(record[0].vims_id.as_deref(), Some("wsp_2"));
    let lookups: Vec<String> = rig.calls_of("operation list")[lists..]
        .iter()
        .flat_map(|c| c.argv())
        .filter(|a| a.starts_with("foundry:"))
        .collect();
    assert!(!lookups.is_empty());
    assert!(lookups.iter().all(|k| k.contains(":f1:")), "{lookups:?}");
    let last = rig.calls_of("exec").pop().unwrap();
    assert_eq!(last.key(), Some("foundry:acme__widgets__7__1:f1:fetch:1"));
    assert_eq!(last.argv()[1], "wsp_2");
}

// Routing reads one snapshot of the records.

#[test]
fn what_the_worker_owns_is_known_from_the_records_it_started_with_whatever_the_store_does() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    let worker = rig.worker();
    // A row the store cannot read turns up after the pass began.
    let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
    conn.execute(
        "INSERT INTO factory_records (kind, id, owner, version, record)
         VALUES ('host_run', 'acme__widgets__9__1/1', ?1, 99, 'not json')",
        rusqlite::params![me().to_string()],
    )
    .unwrap();
    assert!(worker.owns_workspace(build_id()));
    assert!(worker.owns_terminal(setup_terminal(&run(), Role::Build)));
    assert!(worker.owns_session(session_id(&run(), Role::Build)));
}

#[test]
fn a_worker_keeps_its_own_writes_for_the_pass() {
    let rig = Rig::new();
    rig.script_build(0);
    let worker = rig.worker();
    assert!(!worker.owns_workspace(build_id()));
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    assert!(worker.owns_workspace(build_id()));
}

#[test]
fn a_new_refused_for_a_quota_is_tried_again_under_create_2_and_its_workspace_set_up() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.on("new", NEW_OP);
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.create_build().unwrap();
    assert_eq!(rig.entry().vims_id, None);
    rig.worker().advance(build_id()).unwrap();
    rig.worker().advance(build_id()).unwrap();
    let keys: Vec<String> = rig
        .calls_of("new")
        .iter()
        .map(|c| c.key().unwrap().to_owned())
        .collect();
    assert_eq!(keys[1], "foundry:acme__widgets__7__1:build:create:2");
    assert_eq!(rig.exec_keys(), [FETCH_1]);
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
}

#[test]
fn a_new_refused_with_a_precondition_fails_the_setup_with_no_second_new() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake
        .on("new", Reply::refused("PRECONDITION_FAILED", "busy"));
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    let SetupState::Failed { output, .. } = rig.state.setup(build_id()) else {
        panic!("setup failed");
    };
    assert!(output.contains("PRECONDITION_FAILED"), "{output}");
}

#[test]
fn an_exec_refused_with_a_reused_key_fails_the_setup_with_no_resend() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake
        .on("exec", Reply::refused("IDEMPOTENCY_KEY_REUSED", "reused"));
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [FETCH_1]);
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { .. }
    ));
}

#[test]
fn an_exec_refused_for_a_limit_fails_the_setup_with_no_resend() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.fake.on(
        "exec",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [FETCH_1]);
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { .. }
    ));
}

#[test]
fn a_create_op_that_failed_fails_the_setup_and_the_record_keeps_its_workspace() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.on(
        "new",
        r#"{"id":"op_a","status":"running","workspaceId":"wsp_A"}"#,
    );
    rig.on("operation show", r#"{"id":"op_a","status":"failed"}"#);
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { .. }
    ));
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_A"));
    assert_eq!(rig.entry().attempts["create"], 1);
}

// A workspace a create's operation names is recorded before anything else is decided.

#[test]
fn a_create_found_failed_naming_a_workspace_the_record_lacks_records_it_and_fails_the_setup() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    // The answer is lost, and the operation Vims took names a workspace.
    rig.fake.on(
        "new",
        Reply::ok(r#"{"id":"op_a","status":"running"}"#).dropped(),
    );
    rig.on(
        "operation show",
        r#"{"id":"op_a","status":"failed","workspaceId":"wsp_A"}"#,
    );
    rig.create_build().unwrap();
    rig.on(
        "operation list",
        r#"[{"id":"op_a","status":"running","workspaceId":"wsp_A"}]"#,
    );
    assert_eq!(rig.entry().vims_id, None);
    rig.worker().advance(build_id()).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { .. }
    ));
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_A"));
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_create_still_running_naming_a_workspace_the_record_lacks_records_it_and_waits() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::ok(r#"{"id":"op_a","status":"running"}"#).dropped(),
    );
    rig.on(
        "operation show",
        r#"{"id":"op_a","status":"running","workspaceId":"wsp_A"}"#,
    );
    rig.create_build().unwrap();
    rig.on(
        "operation list",
        r#"[{"id":"op_a","status":"running","workspaceId":"wsp_A"}]"#,
    );
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_A"));
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
}

#[test]
fn a_template_read_that_vims_refuses_fails_the_setup_and_one_with_no_answer_waits() {
    let rig = Rig::new();
    rig.script_build(1);
    rig.create_build().unwrap();
    rig.fake.on(
        "templates show",
        Reply::refused("NOT_FOUND", "no such template"),
    );
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    let SetupState::Failed { output, .. } = state.setup(build_id()) else {
        panic!("setup failed");
    };
    assert!(output.contains("NOT_FOUND"), "{output}");
    assert!(rig.exec_keys().is_empty());
}

// Rest, wake, keep, end and removal (P2c, V7 and V12; "How a run maps").

/// A build workspace whose setup (fetch, checkout and one provision) has finished.
fn set_up(rig: &Rig) {
    rig.script_build(3);
    rig.create_build().unwrap();
    for _ in 0..4 {
        rig.worker().advance(build_id()).unwrap();
    }
    assert_eq!(rig.state.setup(build_id()), SetupState::Done);
}

/// A build workspace whose fetch runs as `op_1`.
fn fetching(rig: &Rig) {
    rig.script_build(0);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
}

const KEY: &str = "foundry:acme__widgets__7__1:build";

fn keys_of(rig: &Rig, command: &str) -> Vec<String> {
    rig.calls_of(command)
        .iter()
        .map(|c| c.key().unwrap().to_owned())
        .collect()
}

/// What a status written now lists as still to be removed: the worker's records as they stand,
/// asked through the trait as the pass asks it.
fn to_remove(rig: &Rig) -> Vec<HostWorkspace> {
    HostWorker::to_remove(&rig.worker()).expect("the Vims worker reads its records")
}

/// One pass's carry-on, through the trait as the pass calls it.
fn tidy(worker: &VimsWorker<'_>) {
    HostWorker::tidy(worker);
}

#[test]
fn rest_pauses_once_under_pause_1_and_wake_starts_under_start_1_then_each_counts_on() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
    assert!(matches!(
        rig.worker().rest(build_id()),
        Err(WorkerError::Unreachable(_))
    ));
    assert_eq!(keys_of(&rig, "pause"), [format!("{KEY}:pause:1:1")]);
    assert_eq!(rig.calls_of("pause")[0].argv()[1], "wsp_1");
    assert_eq!(rig.entry().attempts.get("pause:1"), Some(&1));
    // A rest asked again of a workspace at rest sends no second pause.
    rig.on("operation show", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(rig.calls_of("pause").len(), 1);
    // The wake waits until Vims has started it, so nothing is sent to a sleeping workspace.
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    let Err(WorkerError::Unreachable(said)) = rig.worker().wake(build_id()) else {
        panic!("a start still running is waited on");
    };
    assert!(said.contains("start"), "{said}");
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
    rig.on("operation show", r#"{"id":"op_s1","status":"succeeded"}"#);
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(rig.calls_of("start").len(), 1);
    // A wake of a workspace that is awake does nothing.
    let before = rig.fake.calls().len();
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(rig.fake.calls().len(), before);
    // The second gate round's pause and wake are the second of each.
    rig.on("pause", "{}").on("start", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "pause")[1], format!("{KEY}:pause:2:1"));
    assert_eq!(keys_of(&rig, "start")[1], format!("{KEY}:start:2:1"));
}

#[test]
fn a_start_sent_for_a_workspace_vims_put_to_sleep_is_no_wake_and_the_next_rest_and_wake_count_on() {
    let rig = Rig::new();
    set_up(&rig);
    // Vims put the workspace to sleep while a turn ran, and the pass started it: `start:1`,
    // which no pause came before.
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("start:1".into(), 1);
            e.sleep_starts.insert(1);
        })
        .unwrap();
    // A wake of a workspace that was never put at rest sends nothing.
    rig.worker().wake(build_id()).unwrap();
    assert!(rig.calls_of("start").is_empty());
    // The first rest is `pause:1`: the start Vims's sleep needed is no wake that ends a rest.
    rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
    // The rest waits until the pause has finished (#364).
    assert!(rig.worker().rest(build_id()).is_err());
    assert_eq!(keys_of(&rig, "pause"), [format!("{KEY}:pause:1:1")]);
    // The wake after it is `start:2`, the second start of the workspace whatever caused it.
    rig.on("operation show", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.on("start", r#"{"id":"op_s2","status":"running"}"#);
    assert!(rig.worker().wake(build_id()).is_err());
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:2:1")]);
    rig.on("operation show", r#"{"id":"op_s2","status":"succeeded"}"#);
    rig.worker().wake(build_id()).unwrap();
    // Awake again: a wake sends nothing, and the second gate round's rest is `pause:2` and its
    // wake `start:3`.
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(rig.calls_of("start").len(), 1);
    rig.on("pause", "{}").on("start", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "pause")[1], format!("{KEY}:pause:2:1"));
    assert_eq!(keys_of(&rig, "start")[1], format!("{KEY}:start:3:1"));
}

#[test]
fn a_wake_vims_refuses_for_quota_or_credit_waits_and_is_sent_again_under_the_next_attempt() {
    for code in ["QUOTA_EXCEEDED", "CREDIT_EXHAUSTED"] {
        let rig = Rig::new();
        set_up(&rig);
        rig.on("pause", "{}");
        rig.worker().rest(build_id()).unwrap();
        rig.fake.on("start", Reply::refused(code, "no room"));
        let Err(WorkerError::Unreachable(said)) = rig.worker().wake(build_id()) else {
            panic!("a wake refused for {code} waits and does not fail the run");
        };
        assert!(said.contains(code), "{said}");
        assert_eq!(rig.entry().attempts.get("start:1"), Some(&2), "{code}");
        rig.on(
            "start",
            r#"{"workspace":{"id":"wsp_1","status":"running"}}"#,
        );
        rig.worker().wake(build_id()).unwrap();
        assert_eq!(
            keys_of(&rig, "start"),
            [format!("{KEY}:start:1:1"), format!("{KEY}:start:1:2")],
            "{code}"
        );
    }
}

#[test]
fn end_sessions_cancels_what_still_runs_and_keep_then_stops_the_workspace_under_stop() {
    let rig = Rig::new();
    fetching(&rig);
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#)
        .on("operation cancel", r#"{"id":"op_c","status":"running"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    assert_eq!(rig.entry().attempts.get("cancel:op_1"), Some(&1));
    let cancels = rig.calls_of("operation cancel");
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].argv()[2], "op_1");
    assert_eq!(cancels[0].key(), Some(&*format!("{KEY}:cancel:op_1:1")));
    rig.on("operation show", r#"{"id":"op_1","status":"cancelled"}"#)
        .on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().keep(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert_eq!(rig.calls_of("stop")[0].argv()[1], "wsp_1");
    assert_eq!(rig.calls_of("operation cancel").len(), 1);
    // A kept workspace is never removed by keep.
    assert!(rig.calls_of("remove").is_empty());
}

#[test]
fn stop_with_the_build_workspace_paused_and_no_quota_to_start_it_is_complete_with_no_wake() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.worker().rest(build_id()).unwrap();
    // Vims would refuse a start for quota: none must be sent.
    rig.fake
        .on("start", Reply::refused("QUOTA_EXCEEDED", "8 of 8 vCPU"));
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    rig.worker().keep(build_id()).unwrap();
    assert!(to_remove(&rig)[0].waits_on.is_some(), "the stop is pending");
    rig.on("operation show", r#"{"id":"op_stop","status":"succeeded"}"#);
    rig.worker().tidy();
    let listed = to_remove(&rig);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "fac/7-1");
    assert_eq!(listed[0].waits_on, None, "the stop is complete");
    // It is not started again, by a send or anything else.
    let Err(WorkerError::Failed(said)) = rig.worker().wake(build_id()) else {
        panic!("a stopped run's workspace is not woken");
    };
    assert!(said.contains("not started again"), "{said}");
    // And it is removed later, still without a start.
    rig.on("remove", "{}");
    rig.worker().archive(build_id()).unwrap();
    assert!(rig.calls_of("start").is_empty());
    assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    assert!(rig.record().is_empty());
    assert!(to_remove(&rig).is_empty());
}

#[test]
fn stop_is_pending_while_vims_cannot_be_reached_and_complete_only_after_every_step() {
    let rig = Rig::new();
    fetching(&rig);
    let calls = rig.fake.calls().len();
    // Stop is asked while Vims cannot be reached: the steps are recorded and nothing is sent.
    let away = rig.worker_without_vims();
    away.end_sessions(build_id()).unwrap();
    away.keep(build_id()).unwrap();
    away.tidy();
    assert_eq!(rig.fake.calls().len(), calls);
    let entry = rig.entry();
    assert_eq!(entry.attempts.get("stop"), Some(&1));
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("may still be running"), "{waits}");
    // And says why: this machine holds no Vims token.
    assert!(waits.contains("no Vims token"), "{waits}");
    // The first pass that reaches Vims sends the cancel and the stop.
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#)
        .on("operation cancel", r#"{"id":"op_c","status":"running"}"#)
        .on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "operation cancel"),
        [format!("{KEY}:cancel:op_1:1")]
    );
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert!(
        to_remove(&rig)[0].waits_on.is_some(),
        "the steps are under way"
    );
    // The cancel is seen through and the stop still runs: pending.
    rig.on("operation show", r#"{"id":"op_1","status":"cancelled"}"#)
        .on("operation show", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().tidy();
    assert!(
        to_remove(&rig)[0].waits_on.is_some(),
        "compute has not stopped"
    );
    // Its compute has stopped: complete. The fetch, seen cancelled, is not read again.
    rig.on("operation show", r#"{"id":"op_stop","status":"succeeded"}"#);
    rig.worker().tidy();
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    assert_eq!(rig.calls_of("stop").len(), 1);
    assert_eq!(rig.calls_of("operation cancel").len(), 1);
    assert!(rig.calls_of("start").is_empty());
}

#[test]
fn a_stuck_run_s_workspace_that_sleeps_is_stopped_with_no_vims_start() {
    let rig = Rig::new();
    set_up(&rig);
    // Vims put it to sleep: Foundry paused nothing.
    rig.on("stop", r#"{"id":"wsp_1","status":"stopped"}"#);
    rig.worker().end_sessions(build_id()).unwrap();
    rig.worker().keep(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    assert!(rig.worker().wake(build_id()).is_err());
    rig.worker().tidy();
    assert!(rig.calls_of("start").is_empty());
    assert_eq!(rig.calls_of("stop").len(), 1);
}

#[test]
fn a_resume_is_held_back_until_the_earlier_workspace_is_removed() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
    rig.worker().archive(build_id()).unwrap();
    let resume = || {
        rig.worker()
            .create(VIMS, existing(&resume_name(&run(), 1), "fac/7-1"))
    };
    rig.hub.tip("fac/7-1", BRANCH);
    let Err(WorkerError::Unreachable(said)) = resume() else {
        panic!("no resume while the earlier workspace may still run");
    };
    assert!(said.contains("removed"), "{said}");
    assert_eq!(rig.calls_of("new").len(), 1, "only the build's");
    // A remove that is still running, or whose answer is lost, is no success.
    rig.on("operation show", r#"{"id":"op_rm","status":"running"}"#);
    rig.worker().tidy();
    let Err(WorkerError::Unreachable(said)) = resume() else {
        panic!("a remove still running is no success");
    };
    assert!(said.contains("removed"), "{said}");
    assert_eq!(rig.calls_of("new").len(), 1);
    // Vims says it has gone: the record lets it go, and the resume is made.
    rig.on("operation show", r#"{"id":"op_rm","status":"succeeded"}"#);
    rig.worker().tidy();
    assert!(rig.record().iter().all(|w| w.role != Role::Build));
    rig.on("templates show", &template()).on("new", NEW_OP);
    resume().unwrap();
    assert_eq!(rig.calls_of("new").len(), 2);
    assert_eq!(rig.entry().role, Role::Resume(1));
}

#[test]
fn a_remove_vims_refuses_is_sent_again_under_the_next_attempt_each_pass_until_it_has_gone() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake
        .on("remove", Reply::refused("PRECONDITION_FAILED", "in use"));
    // A refused remove is no failure of the run.
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.entry().attempts.get("remove"), Some(&2));
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("PRECONDITION_FAILED"), "{waits}");
    rig.fake
        .on("remove", Reply::refused("PRECONDITION_FAILED", "in use"));
    tidy(&rig.worker());
    rig.on("remove", "{}");
    tidy(&rig.worker());
    assert_eq!(
        keys_of(&rig, "remove"),
        [
            format!("{KEY}:remove:1"),
            format!("{KEY}:remove:2"),
            format!("{KEY}:remove:3"),
        ]
    );
    assert_eq!(
        rig.calls_of("remove")[0].argv()[1..3],
        ["wsp_1", "--in-use"]
    );
    assert!(rig.record().is_empty());
    assert!(to_remove(&rig).is_empty());
}

#[test]
fn a_remove_whose_answer_is_lost_is_found_by_its_key_and_the_workspace_kept_until_then() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on(
        "remove",
        Reply::ok(r#"{"id":"op_rm","status":"running"}"#).dropped(),
    );
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.record().len(), 1, "a timeout is no success");
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("may still be running"), "{waits}");
    assert!(waits.contains("no answer within"), "{waits}");
    // A holder started again finds the setup's last step ended, and the remove by its key.
    rig.on(
        "operation show",
        r#"{"id":"op_3","status":"succeeded","exitCode":0}"#,
    )
    .on("operation show", r#"{"id":"op_rm","status":"succeeded"}"#);
    rig.worker_with(Arc::default()).tidy();
    assert_eq!(rig.calls_of("remove").len(), 1);
    assert!(rig.record().is_empty());
}

#[test]
fn a_workspace_vims_never_made_is_let_go_on_its_removal_with_nothing_sent() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::timeout());
    rig.create_build().unwrap();
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    assert!(rig.calls_of("remove").is_empty());
    assert!(rig.record().is_empty());
}

#[test]
fn a_workspace_whose_create_vims_took_is_found_by_its_key_and_removed() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::ok(NEW_OP).dropped());
    rig.create_build().unwrap();
    assert_eq!(rig.entry().vims_id, None);
    rig.on("operation show", NEW_DONE).on("remove", "{}");
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.calls_of("remove")[0].argv()[1], "wsp_1");
    assert!(rig.record().is_empty());
}

#[test]
fn a_lost_lease_sends_nothing() {
    let rig = Rig::new();
    set_up(&rig);
    // A stop owed, recorded while Vims could not be reached, which tidy would carry on.
    rig.worker_without_vims().keep(build_id()).unwrap();
    let calls = rig.fake.calls().len();
    let lost = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &Lost,
        &rig.hub,
        Rig::scope(),
    )
    .unwrap();
    // The stop is already owed, so keep records nothing; archive must write, and cannot.
    lost.keep(build_id()).unwrap();
    assert!(lost.archive(build_id()).is_err());
    lost.tidy();
    assert_eq!(rig.fake.calls().len(), calls);
    assert_eq!(rig.entry().attempts.get("remove"), None);
}

#[test]
fn end_sessions_alone_leaves_the_workspace_live_so_it_is_paused_woken_and_not_listed() {
    // P2 ends a workspace's sessions before it starts one again in the same workspace.
    let rig = Rig::new();
    set_up(&rig);
    assert!(
        to_remove(&rig).is_empty(),
        "a workspace that is not ending is not listed"
    );
    rig.worker().end_sessions(build_id()).unwrap();
    assert!(to_remove(&rig).is_empty());
    rig.on("pause", "{}").on("start", "{}");
    rig.worker().rest(build_id()).unwrap();
    assert!(to_remove(&rig).is_empty());
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "pause"), [format!("{KEY}:pause:1:1")]);
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
}

#[test]
fn a_change_vims_answers_with_a_workspace_not_yet_there_waits_and_is_seen_through_by_show() {
    let rig = Rig::new();
    set_up(&rig);
    // A start answered "starting" is no wake yet.
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.on(
        "start",
        r#"{"workspace":{"id":"wsp_1","status":"starting"}}"#,
    );
    assert!(matches!(
        rig.worker().wake(build_id()),
        Err(WorkerError::Unreachable(_))
    ));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(rig.calls_of("start").len(), 1);
    // A stop answered "stopping" leaves the Stop pending until Vims shows it stopped.
    rig.on("stop", r#"{"id":"wsp_1","status":"stopping"}"#);
    rig.worker().keep(build_id()).unwrap();
    assert!(to_remove(&rig)[0].waits_on.is_some());
    rig.on("show", r#"{"id":"wsp_1","status":"stopping"}"#);
    rig.worker().tidy();
    assert!(to_remove(&rig)[0].waits_on.is_some());
    rig.on("show", r#"{"id":"wsp_1","status":"stopped"}"#);
    rig.worker().tidy();
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    // A remove answered with the workspace keeps it in the record until Vims no longer has it.
    rig.on("remove", r#"{"id":"wsp_1","status":"removing"}"#);
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.record().len(), 1);
    rig.on("show", r#"{"id":"wsp_1","status":"removing"}"#);
    rig.worker().tidy();
    assert_eq!(rig.record().len(), 1);
    rig.fake
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
    rig.worker().tidy();
    assert!(rig.record().is_empty());
    assert_eq!(rig.calls_of("stop").len(), 1);
    assert_eq!(rig.calls_of("remove").len(), 1);
}

#[test]
fn a_remove_vims_answers_not_found_lets_the_workspace_go_and_a_resume_be_made() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake
        .on("remove", Reply::refused("NOT_FOUND", "no such workspace"));
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.calls_of("remove").len(), 1);
    assert!(rig.record().is_empty());
    rig.hub.tip("fac/7-1", BRANCH);
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.worker()
        .create(VIMS, existing(&resume_name(&run(), 1), "fac/7-1"))
        .unwrap();
}

#[test]
fn a_stop_refused_on_a_workspace_vims_shows_stopped_is_done_and_not_sent_again() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on(
        "stop",
        Reply::refused("PRECONDITION_FAILED", "already stopped"),
    );
    rig.on("show", r#"{"id":"wsp_1","status":"stopped"}"#);
    rig.worker().keep(build_id()).unwrap();
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    rig.worker().tidy();
    assert_eq!(rig.calls_of("stop").len(), 1);
    assert_eq!(rig.entry().attempts.get("stop"), Some(&1));
}

#[test]
fn a_start_refused_for_anything_but_a_limit_stands_only_when_the_workspace_does_not_run() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.fake
        .on("start", Reply::refused("PRECONDITION_FAILED", "running"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    rig.worker().wake(build_id()).unwrap();
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(rig.calls_of("start").len(), 1, "awake: no second start");

    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.fake.on("start", Reply::refused("UNAUTHORIZED", "no"));
    rig.on("show", r#"{"id":"wsp_1","status":"stopped"}"#);
    let Err(WorkerError::Failed(said)) = rig.worker().wake(build_id()) else {
        panic!("a lasting refusal of a start fails");
    };
    assert!(said.contains("UNAUTHORIZED"), "{said}");
    assert_eq!(rig.entry().attempts.get("start:1"), Some(&1));
}

#[test]
fn a_create_whose_outcome_cannot_be_told_keeps_its_workspace_listed_and_holds_back_a_resume() {
    // No answer to the lookup, a create still running with no workspace, and a create Vims
    // no longer knows.
    for (list, show, says) in [
        (Reply::timeout(), None, "may still be running"),
        (
            Reply::ok(r#"[{"id":"op_new","status":"running"}]"#),
            Some(Reply::ok(r#"{"id":"op_new","status":"running"}"#)),
            "its create",
        ),
        (
            Reply::ok(r#"[{"id":"op_new","status":"running"}]"#),
            Some(Reply::refused("NOT_FOUND", "no such operation")),
            "its create",
        ),
    ] {
        let rig = Rig::new();
        rig.on("templates show", &template());
        rig.fake.on("new", Reply::timeout());
        rig.create_build().unwrap();
        rig.fake.on("operation list", list);
        if let Some(show) = show {
            rig.fake.on("operation show", show);
        }
        rig.worker().archive(build_id()).unwrap();
        assert_eq!(rig.record().len(), 1);
        let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
        assert!(waits.contains(says), "{says}: {waits}");
        rig.hub.tip("fac/7-1", BRANCH);
        assert!(matches!(
            rig.worker()
                .create(VIMS, existing(&resume_name(&run(), 1), "fac/7-1")),
            Err(WorkerError::Unreachable(_))
        ));
        assert!(rig.calls_of("remove").is_empty());
    }
}

#[test]
fn a_removal_waits_while_what_runs_in_the_workspace_is_being_cancelled() {
    let rig = Rig::new();
    fetching(&rig);
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#)
        .on("operation cancel", r#"{"id":"op_c","status":"running"}"#);
    rig.worker().archive(build_id()).unwrap();
    assert!(rig.calls_of("remove").is_empty());
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("waits until nothing runs"), "{waits}");
    rig.on("operation show", r#"{"id":"op_1","status":"cancelled"}"#)
        .on("remove", "{}");
    rig.worker().tidy();
    assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    assert!(rig.record().is_empty());
}

#[test]
fn an_ending_workspace_sends_no_further_setup_step_and_no_pause() {
    let rig = Rig::new();
    fetching(&rig);
    rig.on(
        "operation show",
        r#"{"id":"op_1","status":"succeeded","exitCode":0}"#,
    )
    .on("stop", "{}");
    rig.worker().keep(build_id()).unwrap();
    let (execs, calls) = (rig.calls_of("exec").len(), rig.fake.calls().len());
    rig.worker().advance(build_id()).unwrap();
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(rig.calls_of("exec").len(), execs);
    assert!(rig.calls_of("pause").is_empty());
    assert_eq!(rig.fake.calls().len(), calls);
}

#[test]
fn a_later_attempt_of_the_issue_waits_for_the_earlier_attempt_s_workspace_and_another_issue_does_not()
 {
    let rig = Rig::new();
    set_up(&rig);
    rig.worker_without_vims().keep(build_id()).unwrap();
    let attempt = |issue: u64, n: u32| {
        let run = RunId::new("acme/widgets", issue, n).unwrap();
        let mut request = new_branch(&format!("fac/{issue}-{n}"), "main");
        request.tag.run = run.to_string();
        rig.worker().create(VIMS, request)
    };
    let Err(WorkerError::Unreachable(said)) = attempt(7, 2) else {
        panic!("attempt 2 waits while attempt 1's workspace may still run");
    };
    assert!(said.contains("removed"), "{said}");
    rig.on("templates show", &template()).on("new", NEW_OP);
    attempt(8, 1).unwrap();
    assert_eq!(rig.calls_of("new").len(), 2, "issue 8's build is made");
    // Attempt 1's workspace has gone: attempt 2 is made.
    rig.on("stop", "{}").on("remove", "{}");
    rig.worker().archive(build_id()).unwrap();
    rig.on("templates show", &template()).on("new", NEW_OP);
    attempt(7, 2).unwrap();
    assert_eq!(rig.calls_of("new").len(), 3);
}

#[test]
fn what_is_left_to_remove_is_read_from_the_records_as_the_worker_has_just_written_them() {
    let rig = Rig::new();
    set_up(&rig);
    let worker = rig.worker();
    assert!(worker.to_remove().is_empty());
    rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
    worker.archive(build_id()).unwrap();
    let listed = worker.to_remove();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].run, run());
    assert!(listed[0].waits_on.as_deref().unwrap().contains("removal"));
    rig.on("operation show", r#"{"id":"op_rm","status":"succeeded"}"#);
    worker.tidy();
    assert!(worker.to_remove().is_empty());
}

#[test]
fn a_new_holder_sees_through_a_change_vims_answered_with_the_workspace_and_sends_no_new_attempt() {
    // A stop answered "stopping", then the holder restarts.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("stop", r#"{"id":"wsp_1","status":"stopping"}"#);
    rig.worker().keep(build_id()).unwrap();
    // The new holder reads the setup's last step ended, then sees the stop through.
    rig.on(
        "operation show",
        r#"{"id":"op_3","status":"succeeded","exitCode":0}"#,
    );
    rig.on("show", r#"{"id":"wsp_1","status":"stopped"}"#);
    let fresh = rig.worker_with(Arc::default());
    tidy(&fresh);
    tidy(&fresh);
    assert_eq!(HostWorker::to_remove(&fresh).unwrap()[0].waits_on, None);
    let stops = keys_of(&rig, "stop");
    assert!(
        stops.iter().all(|k| *k == format!("{KEY}:stop:1")),
        "{stops:?}"
    );

    // A start answered "starting", then the holder restarts.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.on(
        "start",
        r#"{"workspace":{"id":"wsp_1","status":"starting"}}"#,
    );
    assert!(rig.worker().wake(build_id()).is_err());
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    rig.worker_with(Arc::default()).wake(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
}

#[test]
fn a_rest_whose_key_cannot_be_looked_up_waits_and_is_not_taken_as_sent() {
    let rig = Rig::new();
    set_up(&rig);
    // The pause is recorded and its key's lookup cannot be read; Vims shows the workspace awake.
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    assert!(matches!(
        rig.worker().rest(build_id()),
        Err(WorkerError::Unreachable(_))
    ));
    assert!(rig.calls_of("pause").is_empty());
    // The next pass looks the key up, finds it never taken, and sends the pause.
    rig.on("pause", "{}");
    rig.worker_with(Arc::default()).rest(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "pause"), [format!("{KEY}:pause:1:1")]);
}

#[test]
fn a_remove_or_stop_whose_lookup_cannot_be_read_is_settled_once_vims_no_longer_has_the_workspace() {
    // The remove was sent and its answer lost; the next pass's lookup of the key cannot be
    // read, and Vims no longer has the workspace.
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on("remove", Reply::timeout());
    rig.worker().archive(build_id()).unwrap();
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.fake
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
    tidy(&rig.worker());
    assert!(rig.record().is_empty());
    assert_eq!(rig.calls_of("remove").len(), 1);

    // The same for a stop: it is done, with no second stop sent.
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on("stop", Reply::timeout());
    rig.worker().keep(build_id()).unwrap();
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.fake
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"))
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
    let worker = rig.worker();
    tidy(&worker);
    assert_eq!(HostWorker::to_remove(&worker).unwrap()[0].waits_on, None);
    assert_eq!(rig.calls_of("stop").len(), 1);
}

#[test]
fn a_new_holder_settles_a_removal_whose_lookups_cannot_be_read_once_vims_no_longer_has_the_workspace()
 {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on("remove", Reply::timeout());
    rig.worker().archive(build_id()).unwrap();
    // A new holder: the setup's last step and the remove are both looked up, and neither
    // lookup can be read; Vims no longer has the workspace.
    rig.fake
        .on("operation list", Reply::exit(1, "", "boom"))
        .on("operation list", Reply::exit(1, "", "boom"));
    rig.fake
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"))
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
    tidy(&rig.worker_with(Arc::default()));
    assert!(rig.record().is_empty());
    assert_eq!(rig.calls_of("remove").len(), 1);
}

#[test]
fn a_setup_lookup_that_cannot_be_read_holds_back_only_the_removal_and_the_stop_is_sent() {
    let rig = Rig::new();
    set_up(&rig);
    // Stop is asked while Vims cannot be reached: the stop and the removal are recorded.
    let away = rig.worker_without_vims();
    away.keep(build_id()).unwrap();
    away.archive(build_id()).unwrap();
    assert!(rig.calls_of("stop").is_empty());
    // A new holder reaches Vims, but the lookup of the setup's last step cannot be read, and
    // Vims still has the workspace.
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#)
        .on("stop", r#"{"id":"op_stop","status":"running"}"#);
    let worker = rig.worker_with(Arc::default());
    tidy(&worker);
    // V7's stop waits for nothing; only the removal waits until what runs can be read.
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert!(rig.calls_of("remove").is_empty());
    let waits = HostWorker::to_remove(&worker).unwrap()[0]
        .waits_on
        .clone()
        .unwrap();
    assert!(waits.contains("cannot be read"), "{waits}");
    assert!(!waits.contains("cannot be reached"), "{waits}");
}

#[test]
fn a_remove_whose_operation_ends_failed_keeps_the_workspace_and_is_sent_again_under_the_next_attempt()
 {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("remove", r#"{"id":"op_rm","status":"running"}"#);
    rig.worker().archive(build_id()).unwrap();
    rig.on(
        "operation show",
        r#"{"id":"op_rm","status":"failed","error":{"code":"PRECONDITION_FAILED"}}"#,
    );
    rig.worker().tidy();
    // A failed remove is no removal: the record keeps the workspace, and a resume waits.
    assert_eq!(rig.record().len(), 1);
    assert_eq!(rig.entry().attempts.get("remove"), Some(&2));
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("removal failed"), "{waits}");
    rig.hub.tip("fac/7-1", BRANCH);
    assert!(matches!(
        rig.worker()
            .create(VIMS, existing(&resume_name(&run(), 1), "fac/7-1")),
        Err(WorkerError::Unreachable(_))
    ));
    // The next pass sends it again under the next attempt.
    rig.on("remove", "{}");
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "remove"),
        [format!("{KEY}:remove:1"), format!("{KEY}:remove:2")]
    );
    assert!(rig.record().is_empty());
}

#[test]
fn a_stop_vims_refuses_on_a_running_workspace_or_whose_operation_fails_is_sent_again() {
    // Refused while Vims shows the workspace running.
    let rig = Rig::new();
    set_up(&rig);
    rig.fake
        .on("stop", Reply::refused("PRECONDITION_FAILED", "busy"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    rig.worker().keep(build_id()).unwrap();
    assert_eq!(rig.entry().attempts.get("stop"), Some(&2));
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("PRECONDITION_FAILED"), "{waits}");
    rig.on("stop", r#"{"id":"op_stop","status":"succeeded"}"#);
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "stop"),
        [format!("{KEY}:stop:1"), format!("{KEY}:stop:2")]
    );
    assert_eq!(to_remove(&rig)[0].waits_on, None);

    // Its operation ends failed.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().keep(build_id()).unwrap();
    rig.on("operation show", r#"{"id":"op_stop","status":"failed"}"#);
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("stop"), Some(&2));
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("stop failed"), "{waits}");
    rig.on("stop", "{}");
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "stop"),
        [format!("{KEY}:stop:1"), format!("{KEY}:stop:2")]
    );
    assert_eq!(to_remove(&rig)[0].waits_on, None);
    assert!(rig.calls_of("start").is_empty());
}

#[test]
fn a_cancel_vims_refuses_or_whose_operation_fails_is_sent_again_and_the_removal_waits() {
    let rig = Rig::new();
    fetching(&rig);
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#);
    rig.fake.on(
        "operation cancel",
        Reply::refused("PRECONDITION_FAILED", "not now"),
    );
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(rig.entry().attempts.get("cancel:op_1"), Some(&2));
    assert!(rig.calls_of("remove").is_empty());
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("refused to cancel"), "{waits}");
    // The second cancel's operation ends failed: a third is owed, and the removal still waits.
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#)
        .on("operation cancel", r#"{"id":"op_c","status":"failed"}"#);
    rig.worker().tidy();
    assert_eq!(rig.entry().attempts.get("cancel:op_1"), Some(&3));
    assert!(rig.calls_of("remove").is_empty());
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(
        waits.contains("cancel of what runs in it failed"),
        "{waits}"
    );
    // What ran has ended: no third cancel, and the workspace is removed.
    rig.on("operation show", r#"{"id":"op_1","status":"cancelled"}"#)
        .on("remove", "{}");
    rig.worker().tidy();
    assert_eq!(
        keys_of(&rig, "operation cancel"),
        [
            format!("{KEY}:cancel:op_1:1"),
            format!("{KEY}:cancel:op_1:2")
        ]
    );
    assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    assert!(rig.record().is_empty());
}

#[test]
fn a_cancel_with_no_answer_to_read_holds_back_only_the_removal_and_the_stop_is_sent() {
    let rig = Rig::new();
    fetching(&rig);
    let away = rig.worker_without_vims();
    away.keep(build_id()).unwrap();
    away.archive(build_id()).unwrap();
    // The fetch still runs, and the lookup of the cancel's key cannot be read.
    rig.on("operation show", r#"{"id":"op_1","status":"running"}"#);
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.on("stop", r#"{"id":"op_stop","status":"running"}"#);
    rig.worker().tidy();
    // V7's stop waits for nothing; the removal waits until nothing runs.
    assert_eq!(keys_of(&rig, "stop"), [format!("{KEY}:stop:1")]);
    assert!(rig.calls_of("remove").is_empty());
    let waits = to_remove(&rig)[0].waits_on.clone().unwrap();
    assert!(waits.contains("cancel"), "{waits}");
    assert!(!waits.contains("cannot be reached"), "{waits}");
}

#[test]
fn a_wake_whose_start_operation_fails_for_a_limit_waits_and_one_that_fails_otherwise_fails() {
    // Failed for quota: the start waits, and is sent again under the next attempt.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    assert!(matches!(
        rig.worker().wake(build_id()),
        Err(WorkerError::Unreachable(_))
    ));
    rig.on(
        "operation show",
        r#"{"id":"op_s1","status":"failed","error":{"code":"QUOTA_EXCEEDED"}}"#,
    );
    let Err(WorkerError::Unreachable(said)) = rig.worker().wake(build_id()) else {
        panic!("a start that failed for quota waits and does not fail the run");
    };
    assert!(said.contains("QUOTA_EXCEEDED"), "{said}");
    assert_eq!(rig.entry().attempts.get("start:1"), Some(&2));
    rig.on(
        "start",
        r#"{"workspace":{"id":"wsp_1","status":"running"}}"#,
    );
    rig.worker().wake(build_id()).unwrap();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:1:2")]
    );

    // Failed for anything else: the wake fails, and nothing is sent again.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    assert!(rig.worker().wake(build_id()).is_err());
    rig.on(
        "operation show",
        r#"{"id":"op_s1","status":"failed","error":{"code":"INTERNAL"}}"#,
    );
    let Err(WorkerError::Failed(said)) = rig.worker().wake(build_id()) else {
        panic!("a start that failed for anything but a limit fails the wake");
    };
    assert!(said.contains("INTERNAL"), "{said}");
    assert_eq!(rig.entry().attempts.get("start:1"), Some(&1));
    assert_eq!(rig.calls_of("start").len(), 1);
}

#[test]
fn a_stop_with_no_answer_to_read_does_not_hold_back_an_owed_removal() {
    let rig = Rig::new();
    set_up(&rig);
    // A stuck run's stop is sent and its answer lost.
    rig.fake.on("stop", Reply::timeout());
    rig.worker().keep(build_id()).unwrap();
    // Later the workspace is to be removed; the stop's lookup cannot be read, and Vims shows
    // the workspace still running. The removal ends it anyway.
    rig.fake.on("operation list", Reply::exit(1, "", "boom"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#)
        .on("remove", "{}");
    rig.worker().archive(build_id()).unwrap();
    assert_eq!(keys_of(&rig, "remove"), [format!("{KEY}:remove:1")]);
    assert_eq!(rig.calls_of("stop").len(), 1);
    assert!(rig.record().is_empty());
}

mod gate;

mod skills {
    use super::*;
    use crate::factory::vims::Refusal;

    #[test]
    fn a_skills_send_refused_for_a_workspace_not_running_is_sent_again_only_below_the_bound() {
        let not_running = Refusal::new(PRECONDITION_FAILED, "not running");
        for attempt in 1..PRECONDITION_ATTEMPTS {
            assert!(matches!(
                retry(&Step::Skills, attempt, &not_running),
                Retry::Again
            ));
        }
        assert!(matches!(
            retry(&Step::Skills, PRECONDITION_ATTEMPTS, &not_running),
            Retry::Fail(_)
        ));
        assert!(matches!(
            retry(&Step::Skills, 1, &Refusal::new("INVALID_ARGUMENT", "no")),
            Retry::Fail(_)
        ));
    }
}

// Claiming (P2c, "Claiming"; #364): room, readiness, waits.

fn paced_room(limit: u32, now: u64) -> Room {
    Room {
        ready: Ok(Sizes { build: 4, gate: 4 }),
        vcpu_limit: limit,
        retry_after: Duration::from_secs(60),
        now: Duration::from_secs(now),
        poll: Duration::from_secs(30),
        asker: None,
    }
}

fn run_of(issue: u64) -> RunId {
    RunId::new("acme/widgets", issue, 1).unwrap()
}

fn request_of(run: &RunId) -> CreateWorkspace {
    new_branch_for(run, &build_name(run))
}

fn new_branch_for(run: &RunId, name: &str) -> CreateWorkspace {
    CreateWorkspace {
        project: project(),
        name: name.into(),
        checkout: Checkout::NewBranch {
            base: "main".into(),
            branch: Some(name.into()),
        },
        setup: Setup::Own,
        tag: FactoryTag {
            project: project(),
            run: run.to_string(),
        },
        turn_mode: Default::default(),
        login: None,
    }
}

impl Rig {
    /// A worker paced at `now` seconds, with the wall clock at `now` seconds too.
    fn paced(&self, limit: u32, now: u64) -> VimsWorker<'_> {
        self.wall.store(now * 1_000, Ordering::SeqCst);
        self.worker().paced(paced_room(limit, now))
    }

    fn paced_with(&self, room: Room) -> VimsWorker<'_> {
        let millis = u64::try_from(room.now.as_millis()).unwrap();
        self.wall.store(millis, Ordering::SeqCst);
        self.worker().paced(room)
    }

    /// The build workspace of `issue`, made by a worker with no room to count: it runs.
    fn running(&self, issue: u64) -> WorkspaceId {
        self.on("templates show", &template());
        self.on(
            "new",
            &format!(r#"{{"id":"op_new{issue}","status":"running","workspaceId":"wsp_{issue}"}}"#),
        );
        self.worker()
            .create(VIMS, request_of(&run_of(issue)))
            .unwrap()
    }

    fn place(&self, worker: &VimsWorker<'_>) -> HostPlace {
        HostWorker::host_place(worker, &run()).expect("a place")
    }
}

/// The build workspace of run 7, set up and put at rest with its pause done.
fn at_rest(rig: &Rig) {
    set_up(rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
}

#[test]
fn a_rest_answers_only_once_its_pause_has_finished() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
    let Err(WorkerError::Unreachable(said)) = rig.worker().rest(build_id()) else {
        panic!("a pause under way is waited on");
    };
    assert_eq!(said, "the build workspace's pause is under way");
    rig.on("operation show", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(rig.calls_of("pause").len(), 1);
}

#[test]
fn a_create_held_back_for_room_sends_nothing_records_nothing_and_waits_with_the_reason() {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    rig.on("templates show", &template());
    let worker = rig.paced(8, 100);
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a create with no room waits");
    };
    assert_eq!(
        said,
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4"
    );
    assert_eq!(rig.calls_of("new").len(), 2);
    assert_eq!(rig.record().len(), 2, "no record for the held create");
    let place = HostWorker::host_place(&worker, &run()).expect("a place");
    assert_eq!(place.waits_on.as_deref(), Some(said.as_str()));
    // Held back for our own count, not refused by Vims: the project's "waits" is for refusals.
    assert_eq!(HostWorker::host_state(&worker).unwrap().waits, None);
}

const LOOKUP_REFUSED: &str = "looking up the create of the build workspace: \
     Vims refused it: INVALID_ARGUMENT: idempotencyKey is invalid";

fn lookup_refused(rig: &Rig) {
    rig.fake.on(
        "operation list",
        Reply::refused("INVALID_ARGUMENT", "idempotencyKey is invalid"),
    );
}

#[test]
fn a_create_whose_lookup_vims_refuses_waits_on_the_reason_until_a_later_pass_gets_past_it() {
    let rig = Rig::new();
    lookup_refused(&rig);
    let Err(WorkerError::Unreachable(said)) = rig.create_build() else {
        panic!("a lookup Vims refuses stops the create");
    };
    assert_eq!(said, LOOKUP_REFUSED);
    assert_eq!(rig.calls_of("new").len(), 0);
    assert_eq!(
        rig.place(&rig.worker()).waits_on.as_deref(),
        Some(LOOKUP_REFUSED)
    );
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.create_build().unwrap();
    assert_eq!(rig.place(&rig.worker()).waits_on, None);
}

#[test]
fn a_create_sent_after_its_lookup_was_refused_no_longer_waits_though_vims_does_not_answer_it() {
    let rig = Rig::new();
    lookup_refused(&rig);
    rig.create_build().unwrap_err();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::timeout());
    let _ = rig.create_build();
    assert_eq!(rig.calls_of("new").len(), 1);
    assert_eq!(rig.place(&rig.worker()).waits_on, None);
}

#[test]
fn a_recorded_create_vims_no_longer_lists_no_longer_waits_on_the_lookup_that_found_it_gone() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    let _ = rig.create_build();
    assert_eq!(rig.entry().commit, "");
    let state: Arc<VimsState> = Arc::default();
    lookup_refused(&rig);
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap_err();
    assert_eq!(
        rig.place(&rig.worker_with(state.clone()))
            .waits_on
            .as_deref(),
        Some(LOOKUP_REFUSED)
    );
    rig.fake.when(
        "operation list",
        &format!("{KEY}:create:1"),
        Reply::ok("[]"),
    );
    let Err(error) = rig
        .worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a create whose workspace is known is never sent again");
    };
    assert!(error.into_reason().contains("no longer shows"));
    assert_eq!(rig.place(&rig.worker_with(state.clone())).waits_on, None);
}

#[test]
fn a_create_whose_template_cannot_be_read_waits_on_the_reason() {
    let rig = Rig::new();
    rig.fake.on("templates show", Reply::timeout());
    let Err(error) = rig.create_build() else {
        panic!("a template Vims does not show stops the create");
    };
    let said = error.into_reason();
    assert_eq!(rig.calls_of("new").len(), 0);
    assert_eq!(
        rig.place(&rig.worker()).waits_on.as_deref(),
        Some(said.as_str())
    );
}

#[test]
fn a_create_whose_base_cannot_be_read_waits_on_the_reason() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.hub.tips.lock().unwrap().insert(
        "main".into(),
        Err(TrackerError::Timeout {
            command: "gh api".into(),
            seconds: 30,
        }),
    );
    let Err(error) = rig.create_build() else {
        panic!("a base the hub does not answer stops the create");
    };
    let said = error.into_reason();
    assert!(rig.record().is_empty());
    assert_eq!(
        rig.place(&rig.worker()).waits_on.as_deref(),
        Some(said.as_str())
    );
}

#[test]
fn a_create_whose_gate_template_cannot_be_read_waits_on_the_reason() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("templates show", Reply::timeout());
    let mut scope = Rig::scope();
    scope.options.gate_template = "gates".into();
    let worker = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        scope,
    )
    .unwrap()
    .with_wall(rig.wall());
    let Err(error) = worker.create(VIMS, new_branch("fac/7-1", "main")) else {
        panic!("a gate template Vims does not show stops the create");
    };
    let said = error.into_reason();
    assert_eq!(rig.calls_of("templates show").len(), 2);
    assert_eq!(rig.calls_of("new").len(), 0);
    assert_eq!(
        rig.place(&rig.worker()).waits_on.as_deref(),
        Some(said.as_str())
    );
}

#[test]
fn a_create_found_taken_after_its_lookup_was_refused_no_longer_waits() {
    let rig = Rig::new();
    lookup_refused(&rig);
    rig.create_build().unwrap_err();
    assert_eq!(
        rig.place(&rig.worker()).waits_on.as_deref(),
        Some(LOOKUP_REFUSED)
    );
    rig.on(
        "operation list",
        r#"[{"id":"op_new","status":"running","workspaceId":"wsp_1"}]"#,
    );
    rig.on("operation show", NEW_OP);
    rig.on("templates show", &template());
    rig.on(
        "show",
        r#"{"id":"wsp_1","status":"running","versions":{"base":{"variantDigest":"sha256:abc123"}}}"#,
    );
    assert_eq!(rig.create_build().unwrap(), build_id());
    assert_eq!(rig.calls_of("new").len(), 0);
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(rig.place(&rig.worker()).waits_on, None);
}

#[test]
fn a_create_found_taken_whose_record_cannot_be_written_no_longer_waits_on_its_lookup() {
    let rig = Rig::new();
    lookup_refused(&rig);
    rig.create_build().unwrap_err();
    rig.on(
        "operation list",
        r#"[{"id":"op_new","status":"running","workspaceId":"wsp_1"}]"#,
    );
    let guard = HeldFor::new(0).at(3);
    let Err(error) =
        lapsing(&rig, rig.state.clone(), &guard).create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a lost lease stops the create");
    };
    assert!(error.into_reason().contains("lease"));
    assert!(rig.record().is_empty());
    assert_eq!(
        HostWorker::host_place(&rig.worker(), &run()).and_then(|place| place.waits_on),
        None
    );
}

fn a_lost_create_vims_refused(rig: &Rig) -> Arc<VimsState> {
    old_new(rig, 1, Reply::refused("INVALID_ARGUMENT", "no such source"));
    Arc::default()
}

fn waits_on_its_error(rig: &Rig, worker: &VimsWorker<'_>, state: &Arc<VimsState>) -> String {
    let Err(error) = worker.create(VIMS, new_branch("fac/7-1", "main")) else {
        panic!("a create that cannot go ahead is an error");
    };
    let said = error.into_reason();
    assert!(rig.record().is_empty());
    assert_eq!(
        rig.place(&rig.worker_with(state.clone()))
            .waits_on
            .as_deref(),
        Some(said.as_str())
    );
    said
}

#[test]
fn a_create_found_refused_whose_template_cannot_be_read_waits_on_the_reason_until_it_is_recorded() {
    let rig = Rig::new();
    let state = a_lost_create_vims_refused(&rig);
    rig.fake.on("templates show", Reply::timeout());
    waits_on_its_error(&rig, &rig.worker_with(state.clone()), &state);
    rig.on("templates show", &template());
    let worker = rig.worker_with(state.clone());
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    assert_eq!(rig.entry().attempts["create"], 1);
    assert_eq!(rig.place(&worker).waits_on, None);
}

#[test]
fn a_create_found_refused_whose_base_cannot_be_read_waits_on_the_reason() {
    let rig = Rig::new();
    let state = a_lost_create_vims_refused(&rig);
    rig.on("templates show", &template());
    rig.hub.tips.lock().unwrap().insert(
        "main".into(),
        Err(TrackerError::Timeout {
            command: "gh api".into(),
            seconds: 30,
        }),
    );
    waits_on_its_error(&rig, &rig.worker_with(state.clone()), &state);
}

#[test]
fn a_create_found_refused_whose_gate_template_cannot_be_read_waits_on_the_reason() {
    let rig = Rig::new();
    let state = a_lost_create_vims_refused(&rig);
    rig.on("templates show", &template());
    rig.fake.on("templates show", Reply::timeout());
    let mut scope = Rig::scope();
    scope.options.gate_template = "gates".into();
    let worker = VimsWorker::read(
        Some(rig.spy.clone()),
        state.clone(),
        &rig.store,
        &AlwaysHeld(3),
        &rig.hub,
        scope,
    )
    .unwrap()
    .with_wall(rig.wall());
    waits_on_its_error(&rig, &worker, &state);
    assert_eq!(rig.calls_of("templates show").len(), 2);
}

#[test]
fn a_create_found_refused_whose_record_cannot_be_written_waits_on_the_reason() {
    let rig = Rig::new();
    let state = a_lost_create_vims_refused(&rig);
    rig.on("templates show", &template());
    let guard = HeldFor::new(0).at(3);
    let said = waits_on_its_error(&rig, &lapsing(&rig, state.clone(), &guard), &state);
    assert!(said.contains("lease"), "{said}");
}

#[test]
fn a_create_whose_record_cannot_be_written_waits_on_the_reason_and_sends_nothing() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    let guard = HeldFor::new(0).at(3);
    let said = waits_on_its_error(&rig, &lapsing(&rig, state.clone(), &guard), &state);
    assert!(said.contains("lease"), "{said}");
    assert_eq!(rig.calls_of("templates show").len(), 1);
    assert!(rig.calls_of("new").is_empty());
}

#[test]
fn a_create_that_cannot_go_ahead_counts_toward_the_run_s_minutes() {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    rig.on("templates show", &template());
    rig.paced(8, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap_err();
    lookup_refused(&rig);
    rig.paced(8, 160)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap_err();
    assert_eq!(
        rig.place(&rig.paced(8, 400)).waits_on.as_deref(),
        Some(LOOKUP_REFUSED)
    );
    assert_eq!(rig.state.excused(&run(), 400_000), [(100_000, 160_000)]);
}

#[test]
fn the_holder_warns_once_when_a_run_s_create_wait_begins_and_once_when_its_reason_changes() {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new();
    lookup_refused(&rig);
    rig.create_build().unwrap_err();
    lookup_refused(&rig);
    rig.create_build().unwrap_err();
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains(&run().to_string()), "{warnings:?}");
    assert!(warnings[0].contains(LOOKUP_REFUSED), "{warnings:?}");
    rig.fake.on("operation list", Reply::timeout());
    let Err(error) = rig.create_build() else {
        panic!("a lookup with no answer stops the create");
    };
    let changed = error.into_reason();
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[1].contains(&changed), "{warnings:?}");
}

#[test]
fn a_create_found_whose_template_cannot_be_read_while_it_waits_on_a_limit_refusal_keeps_that_wait_excused_and_warns_nothing()
 {
    let logged = crate::test_log::Logged::default();
    let _capture = logged.capture();
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    let refused = "Vims refused it: QUOTA_EXCEEDED: the quota is spent";
    rig.state.refuse(
        build_id(),
        &run(),
        refused,
        Limit::Quota,
        Duration::from_secs(100),
        100_000,
    );
    rig.fake.on("templates show", Reply::timeout());
    let Err(error) = rig
        .paced(8, 160)
        .create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a template Vims does not show stops the create");
    };
    assert!(error.into_reason().contains("template"));
    assert!(rig.record().is_empty());
    assert_eq!(rig.calls_of("new").len(), 1);
    assert_eq!(
        rig.place(&rig.paced(8, 400)).waits_on.as_deref(),
        Some(refused)
    );
    let warnings = logged.warnings();
    assert!(
        !warnings.iter().any(|w| w.contains("cannot go ahead")),
        "{warnings:?}"
    );
    assert_eq!(rig.state.excused(&run(), 400_000), [(100_000, 400_000)]);
}

fn peer() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x22))
}

fn sized_room(limit: u32, now: u64, sizes: Sizes) -> Room {
    Room {
        ready: Ok(sizes),
        ..paced_room(limit, now)
    }
}

impl Rig {
    fn beside(&self, generation: u64, workspace: serde_json::Value) {
        self.beside_at(generation, generation, workspace);
    }

    fn beside_at(&self, generation: u64, version: u64, workspace: serde_json::Value) {
        self.beside_holding(generation, version, serde_json::json!([workspace]));
    }

    fn beside_holding(&self, generation: u64, version: u64, workspaces: serde_json::Value) {
        let host: HostRun = serde_json::from_value(serde_json::json!({
            "run": "acme__gadgets__1__1",
            "generation": generation,
            "kind": "vims",
            "workspaces": workspaces,
        }))
        .unwrap();
        let record = FactoryRecord {
            owner: peer(),
            version,
            body: FactoryBody::HostRun(host),
        };
        self.store
            .lock()
            .unwrap()
            .apply_factory(&record, peer())
            .unwrap();
    }

    fn gadgets_worker(&self, room: Room) -> VimsWorker<'_> {
        let scope = Scope {
            repo: "acme/gadgets".into(),
            project: ProjectId(uuid::Uuid::from_u128(0x78)),
            ..Self::scope()
        };
        VimsWorker::read(
            Some(self.spy.clone()),
            self.state.clone(),
            &self.store,
            &AlwaysHeld(3),
            &self.hub,
            scope,
        )
        .unwrap()
        .with_wall(self.wall())
        .paced(room)
    }
}

fn shown_gadgets(status: &str) -> Reply {
    Reply::ok(format!(
        r#"{{"workspace":{{"id":"wsp_g","name":"gadgets","status":"{status}"}}}}"#
    ))
}

#[test]
fn a_create_records_the_vcpu_of_its_machine() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.paced_with(sized_room(8, 100, Sizes { build: 4, gate: 2 }))
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.entry_of(&run()).vcpu, Some(4));
}

#[test]
fn this_projects_own_workspace_counts_at_the_vcpu_its_record_holds() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on(
        "new",
        r#"{"id":"op_new7","status":"running","workspaceId":"wsp_7"}"#,
    );
    rig.paced_with(sized_room(100, 100, Sizes { build: 8, gate: 2 }))
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let Err(why) = HostWorker::room(&rig.paced(8, 101), false) else {
        panic!("a workspace made at 8 vCPU leaves no room under a limit of 8");
    };
    assert_eq!(
        why,
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4"
    );
}

#[test]
fn another_projects_workspace_woken_after_its_pause_runs_whatever_vims_shows_as_this_projects_own_do()
 {
    for shown in ["Asleep", "Paused", "Running"] {
        let rig = Rig::new();
        rig.beside(
            1,
            serde_json::json!({
                "role": "build", "source": "golden:g", "commit": "abc",
                "attempts": {"create": 1, "pause:1": 1, "start:1": 1}, "vims_id": "wsp_g", "vcpu": 8,
            }),
        );
        let wake = crate::factory::vims::keys::key(&gadgets(), Role::Build, &Step::Start(1), 1);
        rig.fake.when(
            "operation list",
            &wake,
            Reply::ok(r#"[{"id":"op_gw","status":"running"}]"#),
        );
        rig.fake.when("show", "wsp_g", shown_gadgets(shown));
        let Err(why) = HostWorker::room(&rig.paced(8, 100), false) else {
            panic!("{shown}: a woken workspace counts");
        };
        assert!(why.contains("8 of 8 vCPU in use"), "{shown}: {why}");
        assert!(rig.calls_of("show").is_empty(), "{shown}");
    }
}

fn gadgets() -> RunId {
    RunId::new("acme/gadgets", 1, 1).unwrap()
}

#[test]
fn another_projects_wake_vims_never_took_counts_by_what_vims_shows() {
    for (shown, runs) in [("Paused", false), ("Asleep", false), ("Running", true)] {
        let rig = Rig::new();
        rig.beside(
            1,
            serde_json::json!({
                "role": "build", "source": "golden:g", "commit": "abc",
                "attempts": {"create": 1, "pause:1": 1, "start:1": 1}, "vims_id": "wsp_g", "vcpu": 8,
            }),
        );
        let wake = crate::factory::vims::keys::key(&gadgets(), Role::Build, &Step::Start(1), 1);
        rig.fake.when("operation list", &wake, Reply::ok("[]"));
        rig.fake.when("show", "wsp_g", shown_gadgets(shown));
        let room = HostWorker::room(&rig.paced(8, 100), false);
        assert_eq!(room.is_err(), runs, "{shown}: {room:?}");
        assert_eq!(rig.calls_of("show").len(), 1, "{shown}");
    }
}

#[test]
fn another_projects_stop_seen_through_is_forgotten_once_no_record_holds_its_workspace() {
    let rig = Rig::new();
    rig.beside_at(
        1,
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
        }),
    );
    rig.fake.when("show", "wsp_g", shown_gadgets("Stopped"));
    assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
    assert_eq!(rig.state.lock().stopped_elsewhere.len(), 1);
    rig.beside_holding(1, 2, serde_json::json!([]));
    tidy(&rig.paced(8, 101));
    assert!(rig.state.lock().stopped_elsewhere.is_empty());
}

#[test]
fn another_projects_stop_seen_through_is_kept_by_a_pass_that_cannot_read_the_records() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
        }),
    );
    rig.fake.when("show", "wsp_g", shown_gadgets("Stopped"));
    assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
    let pass = rig.paced(8, 101);
    rename_records(&rig, "factory_records", "factory_records_gone");
    tidy(&pass);
    rename_records(&rig, "factory_records_gone", "factory_records");
    assert_eq!(rig.state.lock().stopped_elsewhere.len(), 1);
}

#[test]
fn another_projects_stop_seen_through_is_kept_through_that_projects_own_passes() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
        }),
    );
    rig.fake.when("show", "wsp_g", shown_gadgets("Stopped"));
    assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
    let gadgets = rig.gadgets_worker(paced_room(100, 101));
    assert!(HostWorker::room(&gadgets, false).is_ok());
    tidy(&gadgets);
    tidy(&rig.paced(8, 102));
    assert_eq!(rig.state.lock().stopped_elsewhere.len(), 1);
}

fn unreadable_beside(rig: &Rig) {
    rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "host_run",
                "acme__gadgets__1__1/1",
                peer().to_string(),
                1,
                r#"{"kind":"host_run"}"#
            ],
        )
        .unwrap();
}

#[test]
fn a_hold_for_a_store_that_cannot_be_read_is_not_excused() {
    let rig = Rig::new();
    let worker = rig.paced(100, 100);
    rename_records(&rig, "factory_records", "factory_records_gone");
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a create whose room cannot be counted waits");
    };
    assert!(said.contains("could not be read"), "{said}");
    assert!(rig.place(&worker).excused.is_empty());
    assert!(
        !worker.behind(Turn::Claim),
        "no later step is held for room"
    );
}

fn rename_records(rig: &Rig, from: &str, to: &str) {
    rusqlite::Connection::open(rig._dir.path().join("foundry.db"))
        .unwrap()
        .execute(&format!("ALTER TABLE {from} RENAME TO {to}"), [])
        .unwrap();
}

#[test]
fn a_wake_held_by_a_store_that_cannot_be_read_ends_the_excused_span_of_its_wait_for_room() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    assert!(rig.paced(4, 100).wake(build_id()).is_err());
    let worker = rig.paced(100, 200);
    rename_records(&rig, "factory_records", "factory_records_gone");
    let Err(WorkerError::Unreachable(said)) = worker.wake(build_id()) else {
        panic!("a wake whose room cannot be counted waits");
    };
    rename_records(&rig, "factory_records_gone", "factory_records");
    assert!(said.contains("could not be read"), "{said}");
    assert!(
        !worker.behind(Turn::Claim),
        "no later step is held for room"
    );
    assert_eq!(
        rig.place(&rig.paced(100, 900)).excused,
        [(100_000, 200_000)]
    );
}

#[test]
fn another_projects_running_workspace_counts_against_the_limit_at_the_vcpu_its_record_holds() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1}, "vims_id": "wsp_g", "vcpu": 6,
        }),
    );
    let worker = rig.paced(8, 100);
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("another project's workspace leaves no room");
    };
    assert_eq!(
        why,
        "host:vims.vcpu_limit: 6 of 8 vCPU in use by running workspaces, and the template takes 4"
    );
    rig.on("templates show", &template());
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a create with no room waits");
    };
    assert_eq!(said, why);
    assert!(rig.calls_of("new").is_empty());
    assert!(
        rig.calls_of("show").is_empty(),
        "a workspace never paused or stopped runs"
    );
}

#[test]
fn another_projects_workspace_whose_record_holds_no_vcpu_counts_at_this_projects_size_for_its_role()
{
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "g1", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1}, "vims_id": "wsp_g",
        }),
    );
    let worker = rig.paced_with(sized_room(4, 100, Sizes { build: 4, gate: 2 }));
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("the gate of another project leaves no room for a build");
    };
    assert_eq!(
        why,
        "host:vims.vcpu_limit: 2 of 4 vCPU in use by running workspaces, and the template takes 4"
    );
    assert!(HostWorker::room(&worker, true).is_ok(), "a gate of 2 fits");
}

#[test]
fn another_projects_workspace_with_a_stop_or_pause_counts_until_vims_shows_it_stopped_or_paused() {
    for (step, at_rest) in [
        ("stop", "Stopped"),
        ("pause:1", "Paused"),
        ("pause:1", "Asleep"),
    ] {
        let rig = Rig::new();
        rig.beside(
            1,
            serde_json::json!({
                "role": "build", "source": "golden:g", "commit": "abc",
                "attempts": {"create": 1, step: 1}, "vims_id": "wsp_g", "vcpu": 8,
            }),
        );
        rig.fake.on(
            "operation list",
            Reply::ok(r#"[{"id":"wsp_g","status":"stopped"}]"#),
        );
        rig.fake.when("show", "wsp_g", shown_gadgets("Running"));
        let Err(why) = HostWorker::room(&rig.paced(8, 100), false) else {
            panic!("{step}: a workspace Vims shows running counts");
        };
        assert!(why.contains("8 of 8 vCPU in use"), "{step}: {why}");
        rig.fake.when("show", "wsp_g", shown_gadgets(at_rest));
        assert!(
            HostWorker::room(&rig.paced(8, 101), false).is_ok(),
            "{step}: a workspace Vims shows {at_rest} counts nothing"
        );
        assert_eq!(rig.calls_of("show").len(), 2, "{step}: one show a pass");
        assert!(rig.calls_of("stop").is_empty() && rig.calls_of("pause").is_empty());
    }
}

#[test]
fn another_projects_workspace_vims_no_longer_has_counts_nothing_and_one_it_cannot_show_counts() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1, "stop": 1, "remove": 1}, "vims_id": "wsp_g", "vcpu": 8,
        }),
    );
    rig.fake.when("show", "wsp_g", Reply::timeout());
    let Err(why) = HostWorker::room(&rig.paced(8, 100), false) else {
        panic!("a workspace Vims does not answer for counts");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
    rig.fake.when(
        "show",
        "wsp_g",
        Reply::refused("NOT_FOUND", "no such workspace"),
    );
    assert!(HostWorker::room(&rig.paced(8, 101), false).is_ok());
    rig.fake
        .when("show", "wsp_g", Reply::refused("FORBIDDEN", "not yours"));
    let fresh = rig.worker_with(Arc::default()).paced(paced_room(8, 102));
    assert!(HostWorker::room(&fresh, false).is_err());
}

#[test]
fn another_projects_stopped_workspace_is_shown_once_across_passes() {
    for answer in [
        shown_gadgets("Stopped"),
        Reply::refused("NOT_FOUND", "no such workspace"),
    ] {
        let rig = Rig::new();
        rig.beside(
            1,
            serde_json::json!({
                "role": "build", "source": "golden:g", "commit": "abc",
                "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
            }),
        );
        rig.fake.when("show", "wsp_g", answer);
        assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
        assert!(HostWorker::room(&rig.paced(8, 101), false).is_ok());
        assert_eq!(rig.calls_of("show").len(), 1);
    }
}

#[test]
fn another_projects_stop_seen_through_by_the_count_is_left_undone_for_its_own_worker() {
    for answer in [
        shown_gadgets("Stopped"),
        Reply::refused("NOT_FOUND", "no such workspace"),
    ] {
        let rig = Rig::new();
        rig.beside(
            1,
            serde_json::json!({
                "role": "build", "source": "golden:g", "commit": "abc",
                "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
            }),
        );
        rig.fake.when("show", "wsp_g", answer);
        assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
        let gadgets = RunId::new("acme/gadgets", 1, 1).unwrap();
        let stop = crate::factory::vims::keys::key(&gadgets, Role::Build, &Step::Stop, 1);
        assert!(
            !rig.state
                .is_done(workspace_id(&gadgets, Role::Build), &stop)
        );
    }
}

#[test]
fn another_projects_stop_vims_could_not_show_is_asked_about_again_and_counts_meanwhile() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
        }),
    );
    rig.fake.when("show", "wsp_g", Reply::timeout());
    let Err(why) = HostWorker::room(&rig.paced(8, 100), false) else {
        panic!("a workspace Vims does not answer for counts");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
    rig.fake.when("show", "wsp_g", shown_gadgets("Running"));
    let Err(why) = HostWorker::room(&rig.paced(8, 101), false) else {
        panic!("a stop not seen through still counts");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
    assert_eq!(
        rig.calls_of("show").len(),
        2,
        "the stop is asked about again"
    );
}

#[test]
fn another_projects_workspace_shown_paused_after_its_stop_is_asked_about_again() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_g", "vcpu": 8,
        }),
    );
    rig.fake.when("show", "wsp_g", shown_gadgets("Paused"));
    assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
    rig.fake.when("show", "wsp_g", shown_gadgets("Running"));
    let Err(why) = HostWorker::room(&rig.paced(8, 101), false) else {
        panic!("a stop not yet seen through is asked about again");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
}

#[test]
fn another_projects_workspace_with_no_vims_id_counts_once_its_create_was_taken() {
    let rig = Rig::new();
    rig.beside(
        1,
        serde_json::json!({
            "role": "build", "source": "golden:g", "commit": "abc",
            "attempts": {"create": 1}, "vcpu": 8,
        }),
    );
    let create = "foundry:acme__gadgets__1__1:build:create:1";
    rig.fake.when("operation list", create, Reply::ok("[]"));
    assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
    rig.fake.when(
        "operation list",
        create,
        Reply::ok(r#"[{"id":"op_gc","status":"running"}]"#),
    );
    let Err(why) = HostWorker::room(&rig.paced(8, 101), false) else {
        panic!("a create Vims took counts");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
}

#[test]
fn another_projects_answer_holds_across_this_workers_writes_and_is_asked_again_when_its_record_changes()
 {
    let rig = Rig::new();
    let paused = serde_json::json!({
        "role": "build", "source": "golden:g", "commit": "abc",
        "attempts": {"create": 1, "pause:1": 1}, "vims_id": "wsp_g", "vcpu": 4,
    });
    rig.beside_at(1, 1, paused);
    rig.fake.when("show", "wsp_g", shown_gadgets("Paused"));
    let worker = rig.paced(8, 100);
    assert!(HostWorker::room(&worker, false).is_ok());
    rig.on("templates show", &template()).on("new", NEW_OP);
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    assert!(HostWorker::room(&worker, false).is_ok(), "4 of 8 in use");
    assert_eq!(
        rig.calls_of("show").len(),
        1,
        "this worker's writes change nothing of it"
    );
    let woken = serde_json::json!({
        "role": "build", "source": "golden:g", "commit": "abc",
        "attempts": {"create": 1, "pause:1": 1, "start:1": 1}, "vims_id": "wsp_g", "vcpu": 4,
    });
    rig.beside_at(1, 2, woken);
    let wake = crate::factory::vims::keys::key(&gadgets(), Role::Build, &Step::Start(1), 1);
    rig.fake.when(
        "operation list",
        &wake,
        Reply::ok(r#"[{"id":"op_gw","status":"running"}]"#),
    );
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("the woken workspace is counted");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
    assert_eq!(rig.calls_of("show").len(), 1);
}

#[test]
fn room_counts_a_create_another_projects_pass_on_this_machine_recorded_after_it_began() {
    let rig = Rig::new();
    let gadgets = rig.gadgets_worker(paced_room(8, 100));
    assert!(HostWorker::room(&gadgets, false).is_ok());
    rig.running(8);
    rig.running(9);
    let Err(why) = HostWorker::room(&gadgets, false) else {
        panic!("the widgets' two creates leave no room");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
}

#[test]
fn an_unreadable_record_of_another_project_is_left_out_of_the_count() {
    let rig = Rig::new();
    set_up(&rig);
    unreadable_beside(&rig);
    assert!(HostWorker::room(&rig.paced(8, 100), false).is_ok());
    let Err(why) = HostWorker::room(&rig.paced(4, 101), false) else {
        panic!("this project's own workspace still counts");
    };
    assert!(why.contains("4 of 4 vCPU in use"), "{why}");
}

#[test]
fn a_create_goes_ahead_when_the_running_workspaces_leave_room_for_its_machine() {
    let rig = Rig::new();
    rig.running(8);
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.paced(8, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.calls_of("new").len(), 2);
    assert_eq!(rig.entry_of(&run()).vims_id.as_deref(), Some("wsp_1"));
}

impl Rig {
    fn entry_of(&self, run: &RunId) -> VimsWorkspace {
        let held = self
            .store
            .lock()
            .unwrap()
            .host_runs("acme/widgets")
            .unwrap();
        held.into_iter()
            .filter(|h| h.run == *run)
            .flat_map(|h| {
                let HostRunBody::Vims(v) = h.body;
                v.workspaces
            })
            .next()
            .expect("a record")
    }
}

#[test]
fn a_claim_and_a_start_are_held_back_while_the_running_workspaces_leave_no_room_and_quota_show_is_never_read()
 {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    rig.running(9);
    // Vims's own quota is scripted to report 0 in use: it is never asked for room.
    rig.on("quota show", r#"{"vcpu":{"used":0,"limit":8}}"#);
    let worker = rig.paced(8, 100);
    // A claim: no room under the limit.
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("no room for a claim");
    };
    assert!(why.contains("8 of 8 vCPU in use"), "{why}");
    // A start: held back, nothing sent.
    let Err(WorkerError::Unreachable(said)) = worker.wake(build_id()) else {
        panic!("a wake with no room waits");
    };
    assert!(said.contains("8 of 8 vCPU in use"), "{said}");
    assert!(rig.calls_of("start").is_empty());
    assert!(!rig.commands().iter().any(|c| c == "quota show"));
    let place = rig.place(&worker);
    assert!(place.rested);
    assert_eq!(place.waits_on.as_deref(), Some(said.as_str()));
    // With room (the limit raised), the same start goes.
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    assert!(HostWorker::room(&rig.paced(12, 101), false).is_ok());
    let _ = rig.paced(12, 101).wake(build_id());
    assert_eq!(rig.calls_of("start").len(), 1);
}

#[test]
fn a_workspace_at_rest_counts_nothing_and_one_whose_pause_is_still_under_way_counts() {
    let rig = Rig::new();
    set_up(&rig);
    rig.running(8);
    rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
    let _ = rig.worker().rest(build_id());
    // Run 7 (4) is pausing and run 8 (4) runs: 8 in use.
    let Err(why) = HostWorker::room(&rig.paced(8, 100), true) else {
        panic!("a pause under way still counts");
    };
    assert!(why.contains("8 of 8"), "{why}");
    rig.on("operation show", r#"{"id":"op_p1","status":"succeeded"}"#);
    assert!(HostWorker::room(&rig.paced(8, 101), true).is_ok());
}

#[test]
fn a_wake_and_a_gate_in_one_pass_whose_two_sends_would_go_over_the_limit_send_only_the_wake() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    // 4 in use; the limit is 8: the wake (4) fits, and the gate (4) after it does not.
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    let worker = rig.paced(8, 100);
    assert!(
        HostWorker::room(&worker, true).is_ok(),
        "the gate fits before the wake"
    );
    let _ = worker.wake(build_id());
    assert_eq!(rig.calls_of("start").len(), 1);
    let Err(why) = HostWorker::room(&worker, true) else {
        panic!("the gate would go over the limit");
    };
    assert_eq!(
        why,
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4"
    );
}

#[test]
fn a_start_this_pass_sent_with_no_answer_counts_as_running() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    rig.fake.on("start", Reply::timeout());
    let worker = rig.paced(8, 100);
    let _ = worker.wake(build_id());
    // Run 7's start has no answer yet and run 8 runs: 8 in use.
    assert!(HostWorker::room(&worker, false).is_err());
}

#[test]
fn a_start_with_no_answer_counts_as_running_for_its_own_pass_only() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    rig.fake.on("start", Reply::timeout());
    let worker = rig.paced(8, 100);
    let _ = worker.wake(build_id());
    // A worker made meanwhile, as another project's pass makes one, changes nothing for this one.
    let _other = rig.paced(8, 100);
    assert!(HostWorker::room(&worker, false).is_err());
    // The next pass looks the start up by its key: Vims never took it, so it counts nothing.
    assert_eq!(HostWorker::room(&rig.paced(8, 160), false), Ok(()));
}

#[test]
fn a_create_this_pass_sent_with_no_answer_counts_as_running() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::timeout());
    let worker = rig.paced(4, 100);
    worker.create(VIMS, request_of(&run_of(8))).unwrap();
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, request_of(&run_of(9))) else {
        panic!("the unanswered create holds the room");
    };
    assert!(said.contains("4 of 4 vCPU in use"), "{said}");
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_create_refused_for_quota_waits_with_vims_s_reason_holds_no_slot_and_spends_nothing() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    let worker = rig.paced(100, 100);
    worker.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    assert_eq!(rig.entry().attempts["create"], 2);
    assert_eq!(rig.state.setup(build_id()), SetupState::Running);
    let place = rig.place(&worker);
    assert!(place.slotless, "a refused create holds no slot");
    assert!(
        place
            .waits_on
            .as_deref()
            .unwrap()
            .contains("QUOTA_EXCEEDED"),
        "{place:?}"
    );
    let state = HostWorker::host_state(&worker).unwrap();
    assert!(
        state.waits.as_deref().unwrap().contains("QUOTA_EXCEEDED"),
        "{state:?}"
    );
    assert_eq!(state.refused, None);
}

#[test]
fn a_refused_create_is_sent_again_only_once_the_pass_grants_a_slot() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // A pass after `feedback_seconds` with no slot for it sends nothing.
    let held = rig.paced(100, 160);
    held.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    assert!(rig.place(&held).slotless);
    // A pass that took it a slot sends the next attempt, on the first pass with room.
    rig.on("new", NEW_OP);
    let granted = rig.paced(100, 161);
    HostWorker::grant(&granted, &run());
    granted.advance(build_id()).unwrap();
    assert_eq!(
        keys_of(&rig, "new"),
        [format!("{KEY}:create:1"), format!("{KEY}:create:2")]
    );
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert!(!rig.place(&granted).slotless);
    assert_eq!(HostWorker::host_state(&granted).unwrap().waits, None);
}

#[test]
fn a_refused_create_s_wait_for_a_slot_stays_left_out_of_the_time_limit_until_its_retry_is_sent() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // A pass with no slot for the retry: the refusal's wait goes on, excused.
    rig.paced(100, 160).advance(build_id()).unwrap();
    assert_eq!(
        rig.place(&rig.paced(100, 200)).excused,
        [(100_000, 200_000)]
    );
    // The pass that grants a slot sends the retry, and the span ends there.
    rig.on("new", NEW_OP);
    let granted = rig.paced(100, 250);
    HostWorker::grant(&granted, &run());
    granted.advance(build_id()).unwrap();
    assert_eq!(
        rig.place(&rig.paced(100, 900)).excused,
        [(100_000, 250_000)]
    );
}

#[test]
fn a_refused_create_waits_for_room_by_our_own_count_before_it_is_sent_again() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(8, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.running(8);
    rig.running(9);
    // After `feedback_seconds`, with a slot: our own count leaves no room.
    let worker = rig.paced(8, 160);
    HostWorker::grant(&worker, &run());
    worker.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 3, "run 7's create is not sent");
    rig.on("new", NEW_OP);
    let worker = rig.paced(16, 161);
    HostWorker::grant(&worker, &run());
    worker.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 4);
}

#[test]
fn a_refused_create_s_retry_held_by_a_store_that_cannot_be_read_stays_excused_as_the_refusal_s_wait()
 {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let granted = rig.paced(100, 250);
    HostWorker::grant(&granted, &run());
    rename_records(&rig, "factory_records", "factory_records_gone");
    granted.advance(build_id()).unwrap();
    rename_records(&rig, "factory_records_gone", "factory_records");
    assert_eq!(rig.calls_of("new").len(), 1, "the retry is not sent");
    assert!(
        !granted.behind(Turn::Claim),
        "no later step is held for room"
    );
    let place = rig.place(&rig.paced(100, 900));
    assert!(
        place
            .waits_on
            .as_deref()
            .unwrap()
            .contains("QUOTA_EXCEEDED"),
        "{place:?}"
    );
    assert_eq!(place.excused, [(100_000, 900_000)]);
}

#[test]
fn a_create_refused_for_credit_is_sent_again_only_after_feedback_seconds() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake
        .on("new", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let early = rig.paced(100, 130);
    HostWorker::grant(&early, &run());
    early.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1, "30 s after a credit refusal");
    rig.on("new", NEW_OP);
    let late = rig.paced(100, 160);
    HostWorker::grant(&late, &run());
    late.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 2, "60 s after it");
}

#[test]
fn the_wait_on_a_refusal_is_kept_as_a_span_open_while_it_lasts_and_closed_once_it_ends() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // Open, it runs from the refusal to now.
    let open = rig.place(&rig.paced(100, 160));
    assert_eq!(open.excused, [(100_000, 160_000)]);
    rig.on("new", NEW_OP);
    let granted = rig.paced(100, 250);
    HostWorker::grant(&granted, &run());
    granted.advance(build_id()).unwrap();
    // Closed, it ends on the pass whose create Vims took.
    let closed = rig.place(&rig.paced(100, 900));
    assert_eq!(closed.excused, [(100_000, 250_000)]);
    let again = rig.place(&rig.paced(100, 1_500));
    assert_eq!(again.excused, closed.excused, "a closed span does not grow");
    assert_eq!(closed.waits_on, None);
}

const WAITED_FROM: u64 = 10_000;

const OWN_SPAN: (u64, u64) = ((WAITED_FROM + 3_700) * 1_000, (WAITED_FROM + 3_701) * 1_000);

impl Rig {
    fn holder(&self, generation: u64, state: Arc<VimsState>, now: u64) -> VimsWorker<'_> {
        self.wall.store(now * 1_000, Ordering::SeqCst);
        let guard: &'static AlwaysHeld = Box::leak(Box::new(AlwaysHeld(generation)));
        VimsWorker::read(
            Some(self.spy.clone()),
            state,
            &self.store,
            guard,
            &self.hub,
            Self::scope(),
        )
        .unwrap()
        .with_wall(self.wall())
        .paced(paced_room(100, now))
    }

    fn recorded(&self) -> (u64, Vec<(u64, u64)>) {
        let runs = self
            .store
            .lock()
            .unwrap()
            .host_runs("acme/widgets")
            .unwrap();
        let host = runs.into_iter().find(|h| h.run == run()).expect("a record");
        let HostRunBody::Vims(vims) = host.body;
        (host.generation, vims.excused)
    }

    fn has_record(&self) -> bool {
        let runs = self
            .store
            .lock()
            .unwrap()
            .host_runs("acme/widgets")
            .unwrap();
        runs.iter().any(|h| h.run == run())
    }

    fn version(&self) -> u64 {
        let mut store = self.store.lock().unwrap();
        store.own_next_factory_version().unwrap()
    }

    fn waited_on_quota(&self, minutes: u64) {
        self.on("templates show", &template());
        self.fake.on(
            "new",
            Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
        );
        self.paced(100, WAITED_FROM)
            .create(VIMS, new_branch("fac/7-1", "main"))
            .unwrap();
        for k in 1..=minutes / 10 {
            self.paced(100, WAITED_FROM + k * 600).tidy();
        }
    }

    fn quota_returns(&self, at: u64) {
        self.on("new", NEW_OP);
        let granted = self.paced(100, at);
        HostWorker::grant(&granted, &run());
        granted.advance(build_id()).unwrap();
        granted.tidy();
    }
}

fn worked_by(place: &HostPlace, now: u64) -> u64 {
    let now_ms = now * 1_000;
    let seen = crate::factory::runs::progress::Seen {
        working_since: Some(now_ms - 120 * 60_000),
        ..Default::default()
    };
    crate::factory::runs::progress::worked_ms_at(&seen, now_ms, &place.excused)
}

#[test]
fn a_run_that_waited_an_hour_on_quota_is_not_over_its_limit_after_a_restart_and_one_that_did_not_wait_is()
 {
    let limit = 90 * 60_000;
    let now = WAITED_FROM + 7_200;
    let rig = Rig::new();
    rig.waited_on_quota(60);
    rig.quota_returns(WAITED_FROM + 3_600);
    let restarted = rig.holder(3, Arc::default(), now);
    let place = rig.place(&restarted);
    assert_eq!(
        place.excused,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 3_600) * 1_000)]
    );
    assert_eq!(worked_by(&place, now), 60 * 60_000);
    assert!(worked_by(&place, now) <= limit, "{:?}", place.excused);

    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.on("new", NEW_OP);
    rig.paced(100, WAITED_FROM)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.paced(100, WAITED_FROM + 3_600).tidy();
    let restarted = rig.holder(3, Arc::default(), now);
    let place = rig.place(&restarted);
    assert!(worked_by(&place, now) > limit, "{:?}", place.excused);
}

#[test]
fn a_lease_move_keeps_the_excused_time_of_the_holder_before() {
    let now = WAITED_FROM + 3_700;
    let rig = Rig::new();
    rig.waited_on_quota(60);
    let (generation, spans) = rig.recorded();
    assert_eq!(generation, 3);
    assert_eq!(
        spans,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 3_600) * 1_000)]
    );
    let state: Arc<VimsState> = Arc::default();
    let lookup = rig.holder(4, state.clone(), now);
    assert_eq!(rig.place(&lookup).excused, spans);
    HostWorker::grant(&lookup, &run());
    lookup.advance(build_id()).unwrap();
    rig.on("new", NEW_OP);
    let second = rig.holder(4, state.clone(), now + 60);
    HostWorker::grant(&second, &run());
    second.advance(build_id()).unwrap();
    second.tidy();
    let (generation, kept) = rig.recorded();
    assert_eq!(generation, 4);
    assert_eq!(kept[0], spans[0], "{kept:?}");
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert_eq!(kept[1], (now * 1_000, (now + 60) * 1_000), "{kept:?}");
    let mut placed = rig.place(&second).excused;
    placed.sort_unstable();
    assert_eq!(placed, kept);
    let third = rig.holder(5, Arc::default(), now + 600);
    assert_eq!(rig.place(&third).excused, kept);
}

#[test]
fn a_restarted_holder_with_a_wait_of_its_own_places_the_record_s_span_and_its_own() {
    let now = WAITED_FROM + 3_700;
    let rig = Rig::new();
    rig.waited_on_quota(60);
    let (_, spans) = rig.recorded();
    let state: Arc<VimsState> = Arc::default();
    let lookup = rig.holder(3, state.clone(), now);
    HostWorker::grant(&lookup, &run());
    lookup.advance(build_id()).unwrap();
    let second = rig.holder(3, state.clone(), now + 1);
    HostWorker::grant(&second, &run());
    let _ = second.advance(build_id());
    let mut placed = rig.place(&second).excused;
    placed.sort_unstable();
    assert_eq!(placed, [spans[0], OWN_SPAN]);
}

#[test]
fn a_first_create_held_for_room_writes_no_record_while_it_waits_and_its_create_s_record_keeps_the_wait()
 {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    rig.on("templates show", &template());
    assert!(
        rig.paced(8, WAITED_FROM)
            .create(VIMS, new_branch("fac/7-1", "main"))
            .is_err()
    );
    for k in 1..=6 {
        rig.paced(8, WAITED_FROM + k * 600).tidy();
    }
    assert!(!rig.has_record(), "a run with no record is not written");
    let hour = [(WAITED_FROM * 1_000, (WAITED_FROM + 3_600) * 1_000)];
    rig.on("new", NEW_OP);
    let room = rig.paced(100, WAITED_FROM + 3_600);
    room.create(VIMS, new_branch("fac/7-1", "main")).unwrap();
    room.tidy();
    let held = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    let host = held.into_iter().find(|h| h.run == run()).expect("a record");
    let HostRunBody::Vims(vims) = host.body;
    assert_eq!(vims.workspaces.len(), 1);
    assert_eq!(vims.excused, hour);
    let restarted = rig.holder(3, Arc::default(), WAITED_FROM + 3_700);
    assert_eq!(rig.place(&restarted).excused, hour);
}

#[test]
fn a_first_create_held_for_room_stops_excusing_on_the_pass_that_finds_room_though_the_tracker_fails()
 {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    rig.on("templates show", &template());
    assert!(
        rig.paced(8, WAITED_FROM)
            .create(VIMS, new_branch("fac/7-1", "main"))
            .is_err()
    );
    rig.paced(8, WAITED_FROM + 600).tidy();
    rig.hub.tips.lock().unwrap().insert(
        "main".into(),
        Err(TrackerError::Timeout {
            command: "gh api".into(),
            seconds: 30,
        }),
    );
    let found = rig.paced(100, WAITED_FROM + 1_200);
    assert!(matches!(
        found.create(VIMS, new_branch("fac/7-1", "main")),
        Err(WorkerError::Unreachable(_))
    ));
    let ended = rig.place(&found).excused;
    for k in 3..=9 {
        let later = rig.paced(100, WAITED_FROM + k * 600);
        later.tidy();
        assert_eq!(rig.place(&later).excused, ended);
    }
    assert_eq!(
        ended,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 1_200) * 1_000)]
    );
    assert!(!rig.has_record());
}

#[test]
fn a_wait_still_open_is_recorded_once_it_has_grown_five_minutes_and_one_that_ended_at_the_next_pass()
 {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, WAITED_FROM)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.paced(100, WAITED_FROM + 299).tidy();
    assert_eq!(rig.recorded().1, []);
    rig.paced(100, WAITED_FROM + 300).tidy();
    assert_eq!(
        rig.recorded().1,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 300) * 1_000)]
    );
    rig.paced(100, WAITED_FROM + 400).tidy();
    let before = rig.version();
    rig.paced(100, WAITED_FROM + 500).tidy();
    assert_eq!(rig.version(), before + 1, "no record was written");
    rig.quota_returns(WAITED_FROM + 520);
    assert_eq!(
        rig.recorded().1,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 520) * 1_000)]
    );
    let before = rig.version();
    rig.paced(100, WAITED_FROM + 900).tidy();
    assert_eq!(rig.version(), before + 1, "a closed span is written once");
}

#[test]
fn a_wait_under_five_minutes_that_ended_is_recorded_on_the_next_pass() {
    let rig = Rig::new();
    rig.waited_on_quota(0);
    rig.quota_returns(WAITED_FROM + 60);
    assert_eq!(
        rig.recorded().1,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 60) * 1_000)]
    );
}

#[test]
fn a_hold_for_a_failing_condition_is_not_excused_and_one_for_room_is() {
    let rig = Rig::new();
    let mut room = paced_room(100, 100);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let worker = rig.worker().paced(room);
    assert!(worker.create(VIMS, new_branch("fac/7-1", "main")).is_err());
    assert!(rig.place(&worker).excused.is_empty());
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    let worker = rig.paced(8, 100);
    assert!(worker.create(VIMS, new_branch("fac/7-1", "main")).is_err());
    assert_eq!(rig.place(&worker).excused.len(), 1);
}

#[test]
fn a_wake_refused_for_credit_keeps_the_workspace_and_its_slot_and_is_sent_again_after_the_wait() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake
        .on("start", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
    let first = rig.paced(100, 100);
    let Err(WorkerError::Unreachable(said)) = first.wake(build_id()) else {
        panic!("a refused wake waits");
    };
    assert!(said.contains("CREDIT_EXHAUSTED"), "{said}");
    let place = rig.place(&first);
    assert!(!place.slotless, "a workspace that exists keeps its slot");
    assert!(place.rested);
    assert!(
        HostWorker::host_state(&first)
            .unwrap()
            .waits
            .unwrap()
            .contains("CREDIT_EXHAUSTED")
    );
    // Before feedback_seconds: nothing is sent.
    let early = rig.paced(100, 130);
    assert!(early.wake(build_id()).is_err());
    assert_eq!(rig.calls_of("start").len(), 1);
    rig.on("start", "{}");
    let late = rig.paced(100, 160);
    late.wake(build_id()).unwrap();
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:1:2")]
    );
    assert_eq!(HostWorker::host_state(&late).unwrap().waits, None);
}

#[test]
fn a_wake_refused_for_quota_is_sent_again_on_the_first_pass_with_room_after_feedback_seconds() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake
        .on("start", Reply::refused("QUOTA_EXCEEDED", "no room"));
    assert!(rig.paced(100, 100).wake(build_id()).is_err());
    // After `feedback_seconds`, our own count leaves no room: nothing is sent.
    rig.running(8);
    rig.running(9);
    assert!(rig.paced(8, 160).wake(build_id()).is_err());
    assert_eq!(rig.calls_of("start").len(), 1);
    rig.on("start", "{}");
    rig.paced(16, 161).wake(build_id()).unwrap();
    assert_eq!(rig.calls_of("start").len(), 2);
}

/// The highest version of the `host_run` records written so far.
fn host_run_version(rig: &Rig) -> i64 {
    let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
    conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM factory_records WHERE kind = 'host_run'",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn a_create_refused_for_quota_while_our_count_shows_room_is_sent_again_only_after_feedback_seconds()
{
    let rig = Rig::new();
    rig.on("templates show", &template());
    // Vims refuses every create for quota.
    for _ in 0..13 {
        rig.fake.on(
            "new",
            Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
        );
    }
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let written = host_run_version(&rig);
    assert!(written > 0, "the refusal's record is written");
    // Ten passes inside `feedback_seconds`, each with a slot and room by our own count. Each
    // still waits on Vims's reason, so the pass counts it toward "factory idle".
    for now in (101..160).step_by(6) {
        let pass = rig.paced(100, now);
        assert!(
            HostWorker::room(&pass, false).is_ok(),
            "our count shows room"
        );
        HostWorker::grant(&pass, &run());
        pass.advance(build_id()).unwrap();
        let waits = HostWorker::host_state(&pass).unwrap().waits;
        assert!(
            waits.as_deref().unwrap().contains("QUOTA_EXCEEDED"),
            "{waits:?}"
        );
        assert!(rig.place(&pass).slotless, "a refused create holds no slot");
    }
    assert_eq!(rig.calls_of("new").len(), 1, "no create is sent again");
    assert_eq!(
        host_run_version(&rig),
        written,
        "no host_run record is written"
    );
    // The first pass at `feedback_seconds` with a slot and room sends it once, under the next
    // attempt number.
    let due = rig.paced(100, 160);
    HostWorker::grant(&due, &run());
    due.advance(build_id()).unwrap();
    assert_eq!(
        keys_of(&rig, "new"),
        [format!("{KEY}:create:1"), format!("{KEY}:create:2")]
    );
}

#[test]
fn a_wake_refused_for_quota_while_our_count_shows_room_is_sent_again_only_after_feedback_seconds() {
    let rig = Rig::new();
    at_rest(&rig);
    // Vims refuses every start for quota.
    for _ in 0..12 {
        rig.fake
            .on("start", Reply::refused("QUOTA_EXCEEDED", "no room"));
    }
    assert!(rig.paced(100, 100).wake(build_id()).is_err());
    let written = host_run_version(&rig);
    assert!(written > 0, "the refusal's record is written");
    // Ten passes inside `feedback_seconds`, each with room by our own count. Each still waits
    // on Vims's reason, so the pass counts it toward "factory idle".
    for now in (101..160).step_by(6) {
        let pass = rig.paced(100, now);
        assert!(
            HostWorker::room(&pass, false).is_ok(),
            "our count shows room"
        );
        assert!(pass.wake(build_id()).is_err());
        let waits = HostWorker::host_state(&pass).unwrap().waits;
        assert!(
            waits.as_deref().unwrap().contains("QUOTA_EXCEEDED"),
            "{waits:?}"
        );
    }
    assert_eq!(rig.calls_of("start").len(), 1, "no start is sent again");
    assert_eq!(
        host_run_version(&rig),
        written,
        "no host_run record is written"
    );
    // The first pass at `feedback_seconds` with room sends it once, under the next attempt
    // number.
    assert!(rig.paced(100, 160).wake(build_id()).is_err());
    assert_eq!(
        keys_of(&rig, "start"),
        [format!("{KEY}:start:1:1"), format!("{KEY}:start:1:2")]
    );
}

#[test]
fn a_create_found_after_a_restart_holds_its_slot_until_it_is_looked_up_then_waits_to_be_sent_again()
{
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let fresh: Arc<VimsState> = Arc::default();
    // Whether Vims took attempt 2 is not known yet: the run holds its slot.
    let first = rig.worker_with(fresh.clone()).paced(paced_room(100, 200));
    assert!(!rig.place(&first).slotless);
    assert_eq!(HostWorker::host_state(&first).unwrap().waits, None);
    HostWorker::grant(&first, &run());
    first.advance(build_id()).unwrap();
    assert_eq!(
        rig.calls_of("new").len(),
        1,
        "nothing is sent on the lookup pass"
    );
    // The lookup found it never taken: it waits, with no slot, to be sent again.
    let second = rig.worker_with(fresh.clone()).paced(paced_room(100, 201));
    assert!(rig.place(&second).slotless);
    assert_eq!(
        HostWorker::host_state(&second).unwrap().waits.as_deref(),
        Some(RESTART_WAIT)
    );
    // Nothing is known of the earlier refusal: the retry waits `feedback_seconds` from the lookup.
    HostWorker::grant(&second, &run());
    second.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    rig.on("new", NEW_OP);
    let due = rig.worker_with(fresh.clone()).paced(paced_room(100, 260));
    HostWorker::grant(&due, &run());
    due.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 2);
}

#[test]
fn a_granted_retry_that_gets_no_answer_still_holds_its_slot_and_is_found_by_its_key() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.fake.on("new", Reply::ok(NEW_OP).dropped());
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let granted = rig.paced(100, 160);
    HostWorker::grant(&granted, &run());
    granted.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 2);
    assert!(
        !rig.place(&granted).slotless,
        "Vims has not answered: the slot is held"
    );
    assert!(!rig.place(&rig.paced(100, 161)).slotless);
    // The next pass finds the operation by its key: the wait ends and stops growing.
    rig.on(
        "operation show",
        r#"{"id":"op_new","status":"running","workspaceId":"wsp_1"}"#,
    );
    let found = rig.paced(100, 200);
    found.advance(build_id()).unwrap();
    assert_eq!(HostWorker::host_state(&found).unwrap().waits, None);
    let closed = rig.place(&found);
    assert_eq!(closed.waits_on, None);
    assert_eq!(rig.place(&rig.paced(100, 900)).excused, closed.excused);
    assert_eq!(rig.calls_of("new").len(), 2, "never sent a third time");
}

#[test]
fn a_start_refused_for_credit_waits_on_nothing_once_the_workspace_is_kept() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake
        .on("start", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
    let worker = rig.paced(100, 100);
    assert!(worker.wake(build_id()).is_err());
    assert!(HostWorker::host_state(&worker).unwrap().waits.is_some());
    rig.on("stop", "{}");
    worker.keep(build_id()).unwrap();
    assert_eq!(HostWorker::host_state(&worker).unwrap().waits, None);
    assert_eq!(rig.place(&worker).waits_on, None);
}

#[test]
fn a_pause_vims_refused_is_sent_again_and_the_rest_waits_unless_the_workspace_is_paused() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake
        .on("pause", Reply::refused("PRECONDITION_FAILED", "busy"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    assert!(matches!(
        rig.worker().rest(build_id()),
        Err(WorkerError::Unreachable(_))
    ));
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(
        keys_of(&rig, "pause"),
        [format!("{KEY}:pause:1:1"), format!("{KEY}:pause:1:2")]
    );
    // A refusal for a workspace Vims shows paused is done.
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on(
        "pause",
        Reply::refused("PRECONDITION_FAILED", "already paused"),
    );
    rig.on("show", r#"{"id":"wsp_1","status":"paused"}"#);
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(rig.calls_of("pause").len(), 1);
}

#[test]
fn a_gate_workspace_counts_at_the_gate_template_s_machine_and_a_build_at_the_build_s() {
    let rig = Rig::new();
    rig.running(8);
    let sized = |limit: u32| {
        let mut room = paced_room(limit, 100);
        room.ready = Ok(Sizes { build: 4, gate: 2 });
        rig.worker().paced(room)
    };
    // One build runs (4): a gate (2) fits under 6 and a build (4) does not.
    assert_eq!(HostWorker::room(&sized(6), true), Ok(()));
    assert!(HostWorker::room(&sized(6), false).is_err());
    // A running gate workspace counts 2, not 4.
    sized(100)
        .write(&run_of(9), |v| {
            v.workspaces.push(VimsWorkspace {
                role: Role::Gate(1),
                source: "golden:abc123".into(),
                commit: BASE.into(),
                setup: Vec::new(),
                attempts: BTreeMap::from([("create".to_owned(), 1)]),
                vims_id: Some("wsp_g".into()),
                session: None,
                model: None,
                effort: None,
                launch: None,
                sleep_starts: std::collections::BTreeSet::new(),
                gate_source: None,
                provisions: None,
                gate_path: None,
                grant_connection: None,
                rederived: false,
                vcpu: None,
            });
        })
        .unwrap();
    let mut room = paced_room(8, 100);
    room.ready = Ok(Sizes { build: 4, gate: 2 });
    let worker = rig.worker().paced(room);
    // 4 (the build) + 2 (the gate) in use: another gate fits under 8, and another build does not.
    assert_eq!(HostWorker::room(&worker, true), Ok(()));
    assert!(HostWorker::room(&worker, false).is_err());
}

#[test]
fn a_stopped_workspace_and_a_create_vims_never_took_count_nothing() {
    // (a) A workspace whose stop is done is not running.
    let rig = Rig::new();
    let eight = rig.running(8);
    rig.on("stop", "{}");
    rig.worker().keep(eight).unwrap();
    assert_eq!(HostWorker::room(&rig.paced(4, 100), false), Ok(()));
    // (b) A create Vims refused for quota made no workspace: it counts nothing.
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.worker().create(VIMS, request_of(&run_of(8))).unwrap();
    assert_eq!(HostWorker::room(&rig.paced(4, 100), false), Ok(()));
}

#[test]
fn a_wake_takes_the_last_room_before_a_claim_can() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.on("start", r#"{"id":"op_s1","status":"running"}"#);
    let worker = rig.paced(4, 100);
    assert_eq!(
        HostWorker::room(&worker, false),
        Ok(()),
        "a claim has room before the wake"
    );
    let _ = worker.wake(build_id());
    assert_eq!(rig.calls_of("start").len(), 1);
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("the wake took the room");
    };
    assert!(why.contains("4 of 4 vCPU in use"), "{why}");
}

#[test]
fn a_pass_asks_vims_once_however_often_room_is_asked() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.worker().create(VIMS, request_of(&run_of(8))).unwrap();
    let worker = rig.paced(100, 100);
    let before = rig.calls_of("operation list").len();
    for _ in 0..4 {
        assert_eq!(HostWorker::room(&worker, false), Ok(()));
    }
    assert_eq!(rig.calls_of("operation list").len() - before, 1);
}

#[test]
fn a_condition_that_fails_holds_back_a_create_and_a_wake_and_is_the_projects_reason() {
    let rig = Rig::new();
    at_rest(&rig);
    let why = "the Vims profile does not hold the factory-build skill";
    let mut room = paced_room(100, 100);
    room.ready = Err(NotReady::Refused(why.into()));
    let worker = rig.worker().paced(room);
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, request_of(&run_of(8))) else {
        panic!("a create waits on a failed condition");
    };
    assert_eq!(said, why);
    assert!(worker.wake(build_id()).is_err());
    assert!(rig.calls_of("start").is_empty());
    assert_eq!(HostWorker::room(&worker, false), Err(why.to_owned()));
    assert_eq!(HostWorker::room(&worker, true), Err(why.to_owned()));
    assert_eq!(
        HostWorker::host_state(&worker),
        Some(HostState {
            refused: Some(why.into()),
            ..HostState::default()
        })
    );
    // A pass that could not ask holds back the same, but is no refusal of a condition.
    let mut room = paced_room(100, 101);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let worker = rig.worker().paced(room);
    assert!(HostWorker::room(&worker, false).is_err());
    assert_eq!(HostWorker::host_state(&worker).unwrap().refused, None);
}

#[test]
fn a_worker_with_nothing_to_pace_it_holds_nothing_back() {
    let rig = Rig::new();
    let worker = rig.worker();
    assert_eq!(HostWorker::room(&worker, false), Ok(()));
    assert_eq!(HostWorker::room(&worker, true), Ok(()));
    assert_eq!(HostWorker::host_state(&worker), Some(HostState::default()));
}

#[test]
fn what_a_run_s_place_says_is_its_newest_live_workspace_and_whether_it_is_at_rest() {
    let rig = Rig::new();
    at_rest(&rig);
    let worker = rig.worker();
    let place = rig.place(&worker);
    assert_eq!(place.workspace, "fac/7-1");
    assert!(place.rested);
    assert!(!place.slotless);
    assert!(place.excused.is_empty());
    assert_eq!(HostWorker::host_place(&worker, &run_of(99)), None);
    // Once it is woken it is not at rest.
    rig.on("start", "{}");
    rig.worker().wake(build_id()).unwrap();
    assert!(!rig.place(&rig.worker()).rested);
}

#[test]
fn a_view_read_with_the_project_asked_makes_one_read_of_github_and_says_if_the_project_is_ready() {
    let rig = Rig::new();
    rig.on("github", &real::github(&[("acme", "tomkaczocha")]));
    rig.on(
        "templates show",
        &real::template(
            "widgets",
            Some("golden:abc"),
            &[("acme/widgets", "/w")],
            Some(4),
        ),
    );
    let options = VimsOptions {
        template: "widgets".into(),
        gate_template: String::new(),
    };
    let ask = Ask {
        login: "tomkaczocha",
        repo: "acme/widgets",
        options: &options,
    };
    let view = VimsView::read_asked(
        Some(rig.spy.as_ref()),
        &rig.state,
        &[],
        project(),
        me(),
        Duration::ZERO,
        &ask,
    );
    assert!(view.online());
    assert_eq!(view.readiness(), Some(Ok(Sizes { build: 4, gate: 4 })));
    assert_eq!(rig.calls_of("github").len(), 1);
    // A view read with no ask reads no conditions.
    let plain = read_at(&rig, Some(Reply::ok(tom())), 1);
    assert_eq!(plain.readiness(), None);
}

#[test]
fn a_room_hold_then_an_unasked_pass_ends_the_excused_span_at_the_outage() {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    let worker = rig.paced(8, 100);
    assert!(worker.create(VIMS, new_branch("fac/7-1", "main")).is_err());
    rig.wall.store(100_500, Ordering::SeqCst);
    assert_eq!(rig.place(&worker).excused, [(100_000, 100_500)]);
    rig.wall.store(101_000, Ordering::SeqCst);
    let mut room = paced_room(8, 101);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let outage = rig.worker().paced(room);
    assert!(outage.create(VIMS, new_branch("fac/7-1", "main")).is_err());
    // The span ends at the pass that found Vims out, and does not grow while it stays out.
    assert_eq!(rig.place(&outage).excused, [(100_000, 101_000)]);
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&outage).excused, [(100_000, 101_000)]);
}

#[test]
fn a_create_with_no_answer_then_a_kept_workspace_counts_nothing() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::timeout());
    let id = {
        let worker = rig.worker();
        worker.create(VIMS, request_of(&run_of(8))).unwrap()
    };
    rig.on("stop", "{}");
    rig.worker().keep(id).unwrap();
    assert_eq!(HostWorker::room(&rig.paced(4, 100), false), Ok(()));
}

#[test]
fn a_pause_refused_three_times_is_sent_no_more_and_the_gate_waits_until_vims_shows_it_at_rest() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    for _ in 0..3 {
        rig.fake
            .on("pause", Reply::refused("PRECONDITION_FAILED", "busy"));
        rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    }
    // Three refusals: each rest waits, and the gate is not made while the build workspace runs.
    for _ in 0..3 {
        assert!(rig.worker().rest(build_id()).is_err());
    }
    // A fourth rest sends no pause: it only looks, and still waits while Vims shows it running.
    assert!(rig.worker().rest(build_id()).is_err());
    assert_eq!(rig.calls_of("pause").len(), 3);
    // Once Vims shows it at rest, the rest is done and the gate may be made.
    rig.on("show", r#"{"id":"wsp_1","status":"paused"}"#);
    assert_eq!(rig.worker().rest(build_id()), Ok(()));
    assert_eq!(rig.calls_of("pause").len(), 3);
    // A show with no answer waits and spends no attempt.
    let rig = Rig::new();
    set_up(&rig);
    rig.fake
        .on("pause", Reply::refused("PRECONDITION_FAILED", "busy"));
    rig.fake.on("show", Reply::timeout());
    assert!(rig.worker().rest(build_id()).is_err());
    assert_eq!(rig.entry().attempts.get("pause:1"), Some(&1));
}

#[test]
fn a_refused_pause_shown_paused_counts_nothing() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake.on(
        "pause",
        Reply::refused("PRECONDITION_FAILED", "already paused"),
    );
    rig.on("show", r#"{"id":"wsp_1","status":"paused"}"#);
    rig.worker().rest(build_id()).unwrap();
    assert_eq!(HostWorker::room(&rig.paced(4, 100), false), Ok(()));
}

#[test]
fn a_gate_held_back_for_room_waits_as_its_run_s_excused_wait_until_a_pass_finds_the_room() {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    let no_room =
        "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";
    let full = rig.paced(8, 100);
    assert_eq!(
        HostWorker::gate_room(&full, &run(), 1),
        Err(no_room.to_owned())
    );
    let waiting = rig.place(&rig.paced(8, 160));
    assert_eq!(waiting.waits_on.as_deref(), Some(no_room));
    assert_eq!(waiting.excused, [(100_000, 160_000)]);
    // Held back by our own count, not refused by Vims: no claim is held back for it.
    assert_eq!(HostWorker::host_state(&full).unwrap().waits, None);
    // The pass that finds the room ends the wait there and keeps its span.
    let room = rig.paced(12, 250);
    assert_eq!(HostWorker::gate_room(&room, &run(), 1), Ok(()));
    let made = rig.place(&rig.paced(12, 900));
    assert_eq!(made.waits_on, None);
    assert_eq!(made.excused, [(100_000, 250_000)]);
    // A condition that fails holds the gate back too, and that wait is counted.
    let rig = Rig::new();
    let mut room = paced_room(100, 100);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let unasked = rig.worker().paced(room);
    assert!(HostWorker::gate_room(&unasked, &run(), 1).is_err());
    let place = rig.place(&unasked);
    assert_eq!(place.waits_on.as_deref(), Some("Vims could not be asked"));
    assert!(place.excused.is_empty());
}

#[test]
fn a_run_keeps_its_excused_waits_when_its_last_workspace_is_let_go_and_it_goes_on() {
    // A start refused for quota, then taken: a closed span.
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake.on(
        "start",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    assert!(rig.paced(100, 100).wake(build_id()).is_err());
    rig.on("start", "{}");
    rig.paced(100, 250).wake(build_id()).unwrap();
    // The resume removes the build workspace before it makes the next.
    rig.fake
        .on("remove", Reply::refused("NOT_FOUND", "no such workspace"));
    rig.paced(100, 300).archive(build_id()).unwrap();
    assert!(rig.record().is_empty());
    assert_eq!(
        rig.place(&rig.paced(100, 900)).excused,
        [(100_000, 250_000)]
    );
    // A wait still open when its workspace is let go ends there, and is kept.
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake.on(
        "start",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    assert!(rig.paced(100, 100).wake(build_id()).is_err());
    rig.fake
        .on("remove", Reply::refused("NOT_FOUND", "no such workspace"));
    rig.paced(100, 300).archive(build_id()).unwrap();
    assert!(rig.record().is_empty());
    let place = rig.place(&rig.paced(100, 900));
    assert_eq!(place.excused, [(100_000, 300_000)]);
    assert_eq!(place.waits_on, None);
}

#[test]
fn a_rest_that_waits_on_its_pause_is_the_run_s_wait_and_counts_until_the_pause_is_seen_done() {
    let rig = Rig::new();
    set_up(&rig);
    rig.fake
        .on("pause", Reply::refused("PRECONDITION_FAILED", "busy"));
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    assert!(rig.paced(100, 100).rest(build_id()).is_err());
    let waiting = rig.place(&rig.paced(100, 160));
    assert_eq!(
        waiting.waits_on.as_deref(),
        Some("the build workspace's pause was refused and is sent again")
    );
    assert!(waiting.excused.is_empty(), "a pause is not a wait on room");
    rig.on("pause", "{}");
    rig.paced(100, 200).rest(build_id()).unwrap();
    assert_eq!(rig.place(&rig.paced(100, 300)).waits_on, None);
}

#[test]
fn a_refusal_s_excused_wait_stops_at_a_pass_that_cannot_ask_vims_and_goes_on_once_one_can() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // A pass that cannot ask Vims ends the excused span there: an outage counts (P2c, V11).
    rig.wall.store(160_000, Ordering::SeqCst);
    let mut room = paced_room(100, 160);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let outage = rig.worker().paced(room);
    assert_eq!(rig.place(&outage).excused, [(100_000, 160_000)]);
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&outage).excused, [(100_000, 160_000)]);
    // The first pass that asks Vims again excuses the refusal's wait from there.
    let back = rig.paced(100, 500);
    rig.wall.store(600_000, Ordering::SeqCst);
    assert_eq!(
        rig.place(&back).excused,
        [(100_000, 160_000), (500_000, 600_000)]
    );
    assert!(
        rig.place(&back)
            .waits_on
            .unwrap()
            .contains("QUOTA_EXCEEDED")
    );
}

#[test]
fn a_gate_s_wait_for_room_ends_when_its_run_goes_on_without_that_gate() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    rig.running(9);
    let full = rig.paced(8, 100);
    assert!(HostWorker::gate_room(&full, &run(), 1).is_err());
    // A later gate of the run ends the wait of the one before it.
    let next = rig.paced(8, 150);
    assert!(HostWorker::gate_room(&next, &run(), 2).is_err());
    let place = rig.place(&rig.paced(8, 160));
    assert_eq!(place.excused, [(100_000, 150_000), (150_000, 160_000)]);
    // The run goes on with its session, its build workspace started again: the gate's wait ends.
    rig.on("start", "{}");
    rig.paced(12, 250).wake(build_id()).unwrap();
    let place = rig.place(&rig.paced(12, 900));
    assert_eq!(place.excused, [(100_000, 150_000), (150_000, 250_000)]);
    assert_eq!(place.waits_on, None);
    // So does a run that goes on to a new workspace, here a resume held back for room itself.
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    assert!(HostWorker::gate_room(&rig.paced(8, 100), &run(), 1).is_err());
    rig.hub.tip("fac/7-1", BRANCH);
    let resume = rig.paced(8, 300);
    assert!(
        resume
            .create(VIMS, existing(&resume_name(&run(), 1), "fac/7-1"))
            .is_err()
    );
    let place = rig.place(&rig.paced(8, 400));
    assert_eq!(place.excused[0], (100_000, 300_000));
    assert!(
        place.waits_on.is_some_and(|why| why.contains("vcpu_limit")),
        "the resume's own wait"
    );
}

#[test]
fn a_room_hold_then_a_pass_whose_condition_fails_ends_the_excused_span_there() {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    assert!(
        rig.paced(8, 100)
            .create(VIMS, new_branch("fac/7-1", "main"))
            .is_err()
    );
    rig.wall.store(200_000, Ordering::SeqCst);
    let mut room = paced_room(8, 200);
    room.ready = Err(NotReady::Refused("the build template is retired".into()));
    let refused = rig.worker().paced(room);
    assert!(refused.create(VIMS, new_branch("fac/7-1", "main")).is_err());
    assert_eq!(rig.place(&refused).excused, [(100_000, 200_000)]);
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&refused).excused, [(100_000, 200_000)]);
}

#[test]
fn a_holder_with_no_vims_token_is_idle_with_that_reason_at_once_and_its_waits_are_not_excused() {
    let rig = Rig::new();
    let options = VimsOptions {
        template: "widgets".into(),
        gate_template: String::new(),
    };
    let ask = Ask {
        login: "tomkaczocha",
        repo: "acme/widgets",
        options: &options,
    };
    let view = VimsView::read_asked(None, &rig.state, &[], project(), me(), Duration::ZERO, &ask);
    let no_token = "this machine holds no Vims token, so Vims is not asked";
    assert_eq!(
        view.readiness(),
        Some(Err(NotReady::Refused(no_token.into())))
    );
    // A room hold made while Vims could be asked stops being excused at the pass with no token.
    rig.running(8);
    rig.running(9);
    assert!(
        rig.paced(8, 100)
            .create(VIMS, new_branch("fac/7-1", "main"))
            .is_err()
    );
    rig.wall.store(160_000, Ordering::SeqCst);
    let mut room = paced_room(8, 160);
    room.ready = view.readiness().unwrap();
    let holder = rig.worker_without_vims().paced(room);
    assert_eq!(
        HostWorker::host_state(&holder).unwrap().refused.as_deref(),
        Some(no_token)
    );
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&holder).excused, [(100_000, 160_000)]);
}

#[test]
fn a_refusal_s_wait_stops_being_excused_on_a_pass_whose_condition_fails_and_goes_on_after() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // The sign-in is refused from 200 on: a condition that fails, whose time counts.
    rig.wall.store(200_000, Ordering::SeqCst);
    let mut room = paced_room(100, 200);
    room.ready = Err(NotReady::Refused(
        "this machine cannot sign in to Vims: UNAUTHENTICATED".into(),
    ));
    let refused = rig.worker().paced(room);
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&refused).excused, [(100_000, 200_000)]);
    // The sign-in works again at 500: the refusal's wait is excused from there.
    let back = rig.paced(100, 500);
    rig.wall.store(600_000, Ordering::SeqCst);
    assert_eq!(
        rig.place(&back).excused,
        [(100_000, 200_000), (500_000, 600_000)]
    );
}

#[test]
fn a_credit_refusal_s_wait_is_not_excused_again_by_its_interval_on_a_pass_that_cannot_ask_vims() {
    // A create refused for credit at 100, its retry not due before 160.
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake
        .on("new", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // Vims cannot be asked at 120, and the pass granted the run a slot: the retry is held for
    // its interval, and the wait stays unexcused from the pass that found Vims out.
    rig.wall.store(120_000, Ordering::SeqCst);
    let mut room = paced_room(100, 120);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let out = rig.worker().paced(room);
    HostWorker::grant(&out, &run());
    out.advance(build_id()).unwrap();
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&out).excused, [(100_000, 120_000)]);
    // So does a wake held for its interval after a refusal for credit.
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake
        .on("start", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
    assert!(rig.paced(100, 100).wake(build_id()).is_err());
    rig.wall.store(120_000, Ordering::SeqCst);
    let mut room = paced_room(100, 120);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let out = rig.worker().paced(room);
    assert!(out.wake(build_id()).is_err());
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&out).excused, [(100_000, 120_000)]);
}

#[test]
fn a_create_s_refusal_wait_ends_when_its_retry_fails_or_its_outcome_cannot_be_told() {
    // The retry is refused with a code that is no limit: the setup fails.
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.fake
        .on("new", Reply::refused("NOT_FOUND", "no such template"));
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let granted = rig.paced(100, 200);
    HostWorker::grant(&granted, &run());
    granted.advance(build_id()).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Failed { .. }
    ));
    let later = rig.paced(100, 400);
    assert_eq!(HostWorker::host_state(&later).unwrap().waits, None);
    let place = rig.place(&later);
    assert_eq!(place.waits_on, None);
    assert_eq!(place.excused, [(100_000, 200_000)]);
    // The retry's answer is lost and Vims no longer knows its operation: the outcome is unknown.
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.fake.on("new", Reply::ok(NEW_OP).dropped());
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let granted = rig.paced(100, 160);
    HostWorker::grant(&granted, &run());
    granted.advance(build_id()).unwrap();
    rig.fake.on(
        "operation show",
        Reply::refused("NOT_FOUND", "no such operation"),
    );
    rig.paced(100, 200).advance(build_id()).unwrap();
    assert!(matches!(
        rig.state.setup(build_id()),
        SetupState::Unknown { .. }
    ));
    let later = rig.paced(100, 400);
    assert_eq!(HostWorker::host_state(&later).unwrap().waits, None);
    let place = rig.place(&later);
    assert_eq!(place.waits_on, None);
    assert_eq!(place.excused.last().map(|span| span.1), Some(200_000));
}

#[test]
fn a_template_whose_machine_is_bigger_than_the_vcpu_limit_is_a_condition_that_fails() {
    let rig = Rig::new();
    let mut room = paced_room(4, 100);
    room.ready = Ok(Sizes { build: 4, gate: 8 });
    let worker = rig.worker().paced(room);
    let why = "the gate template's machine takes 8 vCPU, more than host:vims.vcpu_limit (4)";
    assert_eq!(
        HostWorker::host_state(&worker).unwrap().refused.as_deref(),
        Some(why)
    );
    assert_eq!(
        HostWorker::gate_room(&worker, &run(), 1),
        Err(why.to_owned())
    );
    assert!(rig.place(&worker).excused.is_empty(), "the wait counts");
    let mut room = paced_room(2, 100);
    room.ready = Ok(Sizes { build: 4, gate: 2 });
    let worker = rig.worker().paced(room);
    assert_eq!(
        HostWorker::host_state(&worker).unwrap().refused.as_deref(),
        Some("the build template's machine takes 4 vCPU, more than host:vims.vcpu_limit (2)")
    );
}

#[test]
fn a_hold_for_room_then_a_rest_that_waits_on_its_pause_ends_the_excused_span_there() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    rig.running(9);
    // The wake waits for room at 100: excused.
    assert!(rig.paced(8, 100).wake(build_id()).is_err());
    // On a ready pass at 200 the rest sends the next pause, `pause:2` (the wake owed `start:1`,
    // so the workspace is no longer at rest), and waits on it under way: that wait counts.
    rig.on("pause", r#"{"id":"op_p2","status":"running"}"#);
    assert_eq!(
        rig.paced(8, 200).rest(build_id()),
        Err(WorkerError::Unreachable(
            "the build workspace's pause is under way".into()
        ))
    );
    assert_eq!(
        keys_of(&rig, "pause"),
        [format!("{KEY}:pause:1:1"), format!("{KEY}:pause:2:1")]
    );
    assert_eq!(rig.place(&rig.paced(8, 400)).excused, [(100_000, 200_000)]);
}

#[test]
fn a_wake_held_for_room_stops_excusing_on_the_pass_that_finds_room_though_vims_gives_no_answer() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    rig.running(9);
    assert!(rig.paced(8, 100).wake(build_id()).is_err());
    rig.fake.on(
        "start",
        Reply::ok(r#"{"id":"op_s1","status":"running"}"#).dropped(),
    );
    assert!(rig.paced(100, 200).wake(build_id()).is_err());
    let ended = rig.place(&rig.paced(100, 200)).excused;
    assert_eq!(ended, [(100_000, 200_000)]);
    for k in 1..=6 {
        let later = rig.paced(100, 200 + k * 600);
        assert!(later.wake(build_id()).is_err());
        later.tidy();
        assert_eq!(rig.place(&later).excused, ended);
    }
    assert_eq!(rig.recorded().1, ended);
}

#[test]
fn a_step_held_back_for_room_keeps_this_pass_s_claims_back() {
    let rig = Rig::new();
    rig.running(8);
    let mut room = paced_room(8, 100);
    room.ready = Ok(Sizes { build: 4, gate: 8 });
    let worker = rig.worker().paced(room);
    // 4 in use: a claim's 4 would fit, and it does while nothing waits.
    assert_eq!(HostWorker::room(&worker, false), Ok(()));
    // The gate needs 8 and waits for room: the room goes to it first, so no claim takes it.
    assert!(HostWorker::gate_room(&worker, &run(), 1).is_err());
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("a claim waits while a gate waits for room");
    };
    assert!(why.contains("waits for room"), "{why}");
    // Nor does a resume or a feedback round, which come after gates: its create waits too.
    let resume = new_branch_for(&run_of(9), &resume_name(&run_of(9), 1));
    let Err(WorkerError::Unreachable(said)) = worker.create(VIMS, resume) else {
        panic!("a resume waits while a gate waits for room");
    };
    assert!(said.contains("waits for room"), "{said}");
    assert_eq!(rig.calls_of("new").len(), 1, "only run 8's create was sent");
}

#[test]
fn a_wake_held_back_for_room_keeps_the_pass_s_gate_back_though_the_gate_would_fit() {
    let rig = Rig::new();
    at_rest(&rig);
    rig.running(8);
    let mut room = paced_room(6, 100);
    room.ready = Ok(Sizes { build: 4, gate: 2 });
    let worker = rig.worker().paced(room);
    // 4 in use under 6: the wake's 4 does not fit, and the gate's 2 would.
    assert!(worker.wake(build_id()).is_err());
    assert_eq!(
        HostWorker::gate_room(&worker, &run_of(9), 1),
        Err(HELD_FOR_ROOM.to_owned())
    );
}

#[test]
fn a_refused_create_s_retry_waits_while_the_pass_s_gate_waits_for_room() {
    let rig = Rig::new();
    rig.running(8);
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // 4 in use under 8: run 9's gate (8) waits for room, and run 7's retry (4) would fit.
    rig.wall.store(200_000, Ordering::SeqCst);
    let mut room = paced_room(8, 200);
    room.ready = Ok(Sizes { build: 4, gate: 8 });
    let worker = rig.worker().paced(room);
    assert!(HostWorker::gate_room(&worker, &run_of(9), 1).is_err());
    HostWorker::grant(&worker, &run());
    worker.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 2, "the retry is not sent");
    assert_eq!(
        rig.place(&worker).waits_on.as_deref(),
        Some("Vims refused it: QUOTA_EXCEEDED: the quota is spent")
    );
    assert!(rig.place(&worker).slotless);
}

#[test]
fn a_workspace_at_rest_reads_as_at_rest_on_the_first_pass_after_a_restart() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.worker().rest(build_id()).unwrap();
    assert!(rig.place(&rig.worker()).rested);
    // A holder that knows nothing of the pause looks it up by its key, read-only, so its first
    // pass gives the wake its turn first.
    let fresh: Arc<VimsState> = Arc::default();
    rig.on("operation show", r#"{"id":"op_p1","status":"succeeded"}"#);
    let after = rig.worker_with(fresh).paced(paced_room(100, 200));
    assert!(rig.place(&after).rested);
    assert!(rig.calls_of("pause").len() == 1, "nothing is sent");
}

#[test]
fn a_lookup_with_no_answer_after_a_restart_counts_the_workspace_as_running() {
    // Run 8's create was sent and not answered; a new holder knows nothing of it, and its
    // lookup by key gets no answer either: it counts as running, so a claim waits.
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::timeout());
    rig.worker().create(VIMS, request_of(&run_of(8))).unwrap();
    rig.fake.on("operation list", Reply::timeout());
    let fresh: Arc<VimsState> = Arc::default();
    let Err(why) = HostWorker::room(&rig.worker_with(fresh).paced(paced_room(4, 100)), false)
    else {
        panic!("a create that cannot be looked up counts as running");
    };
    assert!(why.contains("4 of 4 vCPU in use"), "{why}");
    // A workspace whose pause cannot be looked up after a restart is not taken as at rest.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.worker().rest(build_id()).unwrap();
    rig.fake.on("operation list", Reply::timeout());
    let fresh: Arc<VimsState> = Arc::default();
    let Err(why) = HostWorker::room(&rig.worker_with(fresh).paced(paced_room(4, 100)), false)
    else {
        panic!("a pause that cannot be looked up counts as running");
    };
    assert!(why.contains("4 of 4 vCPU in use"), "{why}");
    // Nor is a woken workspace whose pause is found done but whose wake cannot be looked up.
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.worker().rest(build_id()).unwrap();
    rig.on("start", r#"{"id":"op_s1","status":"succeeded"}"#);
    rig.worker().wake(build_id()).unwrap();
    rig.on("operation show", r#"{"id":"op_p1","status":"succeeded"}"#);
    rig.fake.when(
        "operation list",
        &format!("{KEY}:start:1:1"),
        Reply::timeout(),
    );
    let fresh: Arc<VimsState> = Arc::default();
    let after = rig.worker_with(fresh).paced(paced_room(4, 100));
    let Err(why) = HostWorker::room(&after, false) else {
        panic!("a wake that cannot be looked up counts as running");
    };
    assert!(why.contains("4 of 4 vCPU in use"), "{why}");
    assert!(!rig.place(&after).rested);
}

#[test]
fn a_holder_that_gets_the_lease_back_ends_what_it_kept_of_the_project_s_waits_at_its_last_pass() {
    let rig = Rig::new();
    rig.running(8);
    rig.running(9);
    assert!(HostWorker::gate_room(&rig.paced(8, 100), &run(), 1).is_err());
    rig.paced(8, 200);
    // The lease moved to another holder and came back, under a later generation.
    rig.wall.store(5_000_000, Ordering::SeqCst);
    let back = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(5),
        &rig.hub,
        Rig::scope(),
    )
    .unwrap()
    .with_wall(rig.wall())
    .paced(paced_room(8, 5_000));
    let place = rig.place(&back);
    assert_eq!(place.excused, [(100_000, 200_000)]);
    assert_eq!(place.waits_on, None);
}

#[test]
fn a_pass_writes_no_record_for_another_project_s_run_that_has_none() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, WAITED_FROM)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let other = RunId::new("acme/gadgets", 3, 1).unwrap();
    rig.state.wait_for_test(&other);
    rig.paced(100, WAITED_FROM + 600).tidy();
    assert!(
        rig.store
            .lock()
            .unwrap()
            .host_runs("acme/gadgets")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        rig.recorded().1,
        [(WAITED_FROM * 1_000, (WAITED_FROM + 600) * 1_000)]
    );
}

#[test]
fn a_pass_that_cannot_ask_vims_for_one_project_leaves_another_project_s_waits_excused() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // Another project's wait, in the same daemon's state.
    let other = RunId::new("acme/gadgets", 3, 1).unwrap();
    let theirs = workspace_id(&other, Role::Build);
    rig.state.refuse(
        theirs,
        &other,
        "QUOTA_EXCEEDED: the quota is spent",
        Limit::Quota,
        Duration::from_secs(100),
        100_000,
    );
    rig.wall.store(160_000, Ordering::SeqCst);
    let mut room = paced_room(100, 160);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let outage = rig.worker().paced(room);
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(rig.place(&outage).excused, [(100_000, 160_000)]);
    assert_eq!(rig.state.excused(&other, 400_000), [(100_000, 400_000)]);
}

#[test]
fn a_pass_that_cannot_ask_vims_says_so_in_the_project_s_standing() {
    let rig = Rig::new();
    let mut room = paced_room(100, 100);
    room.ready = Err(NotReady::Unasked("Vims could not be asked".into()));
    let worker = rig.worker().paced(room);
    assert_eq!(
        HostWorker::host_state(&worker).unwrap().unasked.as_deref(),
        Some("Vims could not be asked")
    );
    assert_eq!(
        HostWorker::host_state(&rig.paced(100, 160))
            .unwrap()
            .unasked,
        None
    );
}

#[test]
fn a_run_that_ended_leaves_nothing_of_its_waits_behind() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.fake
        .on("remove", Reply::refused("NOT_FOUND", "no such workspace"));
    rig.paced(100, 200).archive(build_id()).unwrap();
    assert_eq!(
        rig.place(&rig.paced(100, 300)).excused,
        [(100_000, 200_000)]
    );
    HostWorker::ended(&rig.paced(100, 300), &run());
    assert_eq!(HostWorker::host_place(&rig.paced(100, 400), &run()), None);
}

mod relay;
mod turns;

#[test]
fn a_wake_s_refusal_wait_ends_when_its_retry_settles_another_way() {
    let running = r#"{"id":"wsp_1","status":"running"}"#;
    let paused = r#"{"id":"wsp_1","status":"paused"}"#;
    for (retry, shown, done) in [
        (
            Reply::refused("PRECONDITION_FAILED", "busy"),
            Some(running),
            true,
        ),
        (
            Reply::refused("PRECONDITION_FAILED", "busy"),
            Some(paused),
            false,
        ),
        (
            Reply::ok(r#"{"id":"op_s2","status":"failed"}"#),
            None,
            false,
        ),
    ] {
        let rig = Rig::new();
        at_rest(&rig);
        rig.fake
            .on("start", Reply::refused("CREDIT_EXHAUSTED", "out of credit"));
        assert!(rig.paced(100, 100).wake(build_id()).is_err());
        rig.fake.on("start", retry);
        if let Some(shown) = shown {
            rig.on("show", shown);
        }
        assert_eq!(rig.paced(100, 200).wake(build_id()).is_ok(), done);
        let after = rig.paced(100, 400);
        assert_eq!(HostWorker::host_state(&after).unwrap().waits, None);
        let place = rig.place(&after);
        assert_eq!(place.waits_on, None);
        assert_eq!(place.excused, [(100_000, 200_000)]);
    }
}

#[test]
fn a_feedback_round_s_or_a_resume_s_create_refused_for_quota_holds_no_slot_and_is_sent_again_once_granted()
 {
    for name in [feedback_name(&run(), 1), resume_name(&run(), 1)] {
        let rig = Rig::new();
        rig.hub.tip("fac/7-1", BRANCH);
        rig.on("templates show", &template());
        rig.fake.on(
            "new",
            Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
        );
        let id = rig
            .paced(100, 100)
            .create(VIMS, existing(&name, "fac/7-1"))
            .unwrap();
        let waiting = rig.place(&rig.paced(100, 150));
        assert!(waiting.slotless, "{name}");
        // A pass that gives it no slot sends nothing.
        rig.paced(100, 160).advance(id).unwrap();
        assert_eq!(rig.calls_of("new").len(), 1, "{name}");
        // The pass that grants it a slot sends the next attempt.
        rig.on("new", NEW_OP);
        let granted = rig.paced(100, 200);
        HostWorker::grant(&granted, &run());
        granted.advance(id).unwrap();
        let keys = keys_of(&rig, "new");
        assert_eq!(keys.len(), 2, "{name}");
        assert!(keys[1].ends_with(":create:2"), "{keys:?}");
        assert!(!rig.place(&granted).slotless, "{name}");
    }
}

#[test]
fn a_grant_taken_back_holds_the_retry_again() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    // The pass granted a slot and gave it back before this step: the retry is not sent.
    let worker = rig.paced(100, 200);
    HostWorker::grant(&worker, &run());
    HostWorker::revoke(&worker, &run());
    worker.advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), 1);
    assert!(rig.place(&worker).slotless);
}

#[test]
fn a_pass_whose_lease_check_fails_stops_excusing_and_keeps_the_spans_already_closed() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(!rig.place(&rig.paced(100, 150)).excused.is_empty());
    // A pass of the project whose lease check fails: a push that failed for a while, or the
    // lease gone. Nothing says another holder has it, so what was excused stays excused.
    rig.wall.store(200_000, Ordering::SeqCst);
    let lost = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &Lost,
        &rig.hub,
        Rig::scope(),
    )
    .unwrap()
    .with_wall(rig.wall())
    .paced(paced_room(100, 200));
    drop(lost);
    rig.wall.store(250_000, Ordering::SeqCst);
    let place = rig.place(&rig.worker());
    assert!(
        place
            .waits_on
            .is_some_and(|why| why.contains("QUOTA_EXCEEDED"))
    );
    assert_eq!(place.excused, [(100_000, 200_000)]);
    // The lease checks again under the same generation: the refusal's wait is excused again.
    let held = rig.paced(100, 300);
    rig.wall.store(400_000, Ordering::SeqCst);
    assert_eq!(
        rig.place(&held).excused,
        [(100_000, 200_000), (300_000, 400_000)]
    );
}

#[test]
fn a_repo_forgotten_leaves_another_repo_s_waits_alone() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
    );
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let other = RunId::new("acme/gadgets", 3, 1).unwrap();
    rig.state.refuse(
        workspace_id(&other, Role::Build),
        &other,
        "QUOTA_EXCEEDED: the quota is spent",
        Limit::Quota,
        Duration::from_secs(100),
        100_000,
    );
    rig.state.forget_repo("acme/widgets");
    rig.wall.store(200_000, Ordering::SeqCst);
    let place = rig.place(&rig.worker());
    assert_eq!(place.waits_on, None);
    assert!(place.excused.is_empty());
    assert_eq!(rig.state.excused(&other, 200_000), [(100_000, 200_000)]);
}

#[test]
fn a_wait_noted_after_its_repo_was_forgotten_is_let_go_by_the_next_pass_here() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on("new", Reply::timeout());
    rig.paced(100, 100)
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(
        rig.state.unanswered_of(build_id()),
        Some(Unanswered::Create)
    );
    rig.state.forget_repo("acme/widgets");
    assert_eq!(
        rig.state.unanswered_of(build_id()),
        None,
        "what was sent is forgotten"
    );
    // A pass of the project still under way notes a wait after the forget.
    rig.state.wait_for_test(&run());
    // The next pass of the project here lets it go.
    let next = rig.paced(100, 500);
    let place = rig.place(&next);
    assert_eq!(place.waits_on, None);
    assert!(place.excused.is_empty(), "{:?}", place.excused);
}

#[test]
fn a_run_s_place_looks_a_pause_under_way_up_once_a_pass_whatever_is_sent_meanwhile() {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", r#"{"id":"op_p1","status":"running"}"#);
    assert!(rig.worker().rest(build_id()).is_err());
    for _ in 0..3 {
        rig.on("operation show", r#"{"id":"op_p1","status":"running"}"#);
    }
    let worker = rig.paced(100, 100);
    let shows = || rig.calls_of("operation show").len();
    let before = shows();
    assert!(!rig.place(&worker).rested);
    // A call sent and a record written in the same pass do not make the place ask again.
    worker.sending("another key");
    assert!(!rig.place(&worker).rested);
    assert!(!rig.place(&worker).rested);
    assert_eq!(shows() - before, 1);
}

fn old_new(rig: &Rig, attempt: u32, reply: Reply) {
    rig.fake.on("new", reply);
    let _ = rig.fake.new_workspace(
        "golden:old999",
        Egress::Open,
        &format!("{KEY}:create:{attempt}"),
    );
}

const OLD_SHOWN: &str = r#"{"workspace":{"id":"wsp_1","status":"running","versions":{"base":{"variantDigest":"sha256:old999"}}}}"#;

#[test]
fn a_coordinator_killed_after_vims_took_a_new_and_before_its_record_synced_is_followed_by_one_that_finds_the_workspace_by_its_key()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    let sent = rig.calls_of("new").len();
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    let id = rig
        .worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(id, build_id());
    assert_eq!(rig.calls_of("new").len(), sent);
    let entry = rig.entry();
    assert_eq!(entry.vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(entry.attempts, BTreeMap::from([("create".to_owned(), 1)]));
    assert_eq!(entry.commit, BASE);
    assert_eq!(
        entry.setup,
        [FETCH_MAIN, &checkout_new("fac/7-1"), "cargo fetch"]
    );
    rig.worker_with(state).advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), sent);
    assert_eq!(rig.exec_keys(), [format!("{KEY}:fetch:1")]);
    let calls = rig.fake.calls();
    let sent_at = calls.iter().position(|c| c.command() == "exec").unwrap();
    let looked = calls[..sent_at]
        .iter()
        .rposition(|c| {
            c.command() == "operation list" && c.argv().contains(&format!("{KEY}:fetch:1"))
        })
        .expect("the fetch's key is looked up before it is sent");
    assert!(looked < sent_at);
}

#[test]
fn the_same_after_two_refusals_and_a_third_attempt_vims_took_none_of_them_synced() {
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    old_new(
        &rig,
        2,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    old_new(&rig, 3, Reply::ok(NEW_OP));
    let sent = rig.calls_of("new").len();
    assert_eq!(sent, 3);
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.calls_of("new").len(), sent, "no `new` is sent");
    let entry = rig.entry();
    assert_eq!(entry.attempts, BTreeMap::from([("create".to_owned(), 3)]));
    assert_eq!(entry.vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(entry.source, "golden:old999");
}

#[test]
fn a_takeover_that_finds_only_refusals_waits_for_a_slot_at_the_attempt_after_them_and_sends_nothing_now()
 {
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    let sent = rig.calls_of("new").len();
    rig.on("templates show", &template());
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.calls_of("new").len(), sent);
    let entry = rig.entry();
    assert_eq!(entry.attempts, BTreeMap::from([("create".to_owned(), 2)]));
    assert_eq!(entry.vims_id, None);
    assert_eq!(entry.source, "golden:abc123");
}

#[test]
fn a_takeover_that_finds_only_refusals_sends_the_next_attempt_once_after_feedback_seconds_with_a_slot()
 {
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let pass = |now: u64, slot: bool| {
        let worker = rig.worker_with(state.clone()).paced(paced_room(100, now));
        if slot {
            HostWorker::grant(&worker, &run());
        }
        worker.advance(build_id()).unwrap();
    };
    pass(100, true);
    pass(101, true);
    pass(160, false);
    assert_eq!(keys_of(&rig, "new"), [format!("{KEY}:create:1")]);
    rig.on("new", NEW_OP);
    pass(161, true);
    assert_eq!(
        keys_of(&rig, "new"),
        [format!("{KEY}:create:1"), format!("{KEY}:create:2")]
    );
    assert_eq!(rig.calls_of("new")[1].argv()[1], "golden:abc123");
}

#[test]
fn a_create_or_a_wake_an_earlier_holder_retried_at_a_later_attempt_counts_as_running() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU").dropped(),
    );
    let _ = rig.create_build();
    assert_eq!(rig.entry().attempts["create"], 1);
    assert_eq!(rig.entry().vims_id, None);
    old_new(&rig, 2, Reply::ok(NEW_OP));
    let worker = rig.worker_with(Arc::default()).paced(paced_room(4, 200));
    let Err(why) = HostWorker::room(&worker, false) else {
        panic!("the create Vims took at attempt 2 runs");
    };
    assert!(why.contains("4 of 4"), "{why}");
    let rig = Rig::new();
    at_rest(&rig);
    rig.fake.on(
        "start",
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU").dropped(),
    );
    let _ = rig.worker().wake(build_id());
    assert_eq!(rig.entry().attempts["start:1"], 1);
    rig.fake
        .on("start", Reply::ok(r#"{"id":"op_s2","status":"running"}"#));
    assert_eq!(HostWorker::room(&rig.paced(4, 200), false), Ok(()));
    let _ = rig.fake.start("wsp_1", &format!("{KEY}:start:1:2"));
    let Err(why) = HostWorker::room(&rig.paced(4, 201), false) else {
        panic!("the wake Vims took at attempt 2 runs");
    };
    assert!(why.contains("4 of 4"), "{why}");
}

#[test]
fn a_create_an_earlier_holder_retried_at_a_later_attempt_that_still_runs_is_cancelled_by_the_end() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU").dropped(),
    );
    let _ = rig.create_build();
    assert_eq!(rig.entry().attempts["create"], 1);
    old_new(&rig, 2, Reply::ok(NEW_OP));
    rig.on("operation show", NEW_OP)
        .on("operation show", NEW_OP)
        .on("operation cancel", r#"{"id":"op_c","status":"running"}"#);
    rig.worker_with(Arc::default())
        .end_sessions(build_id())
        .unwrap();
    let cancels = rig.calls_of("operation cancel");
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0].argv()[2], "op_new");
}

#[test]
fn a_record_behind_vims_follows_to_the_attempt_vims_took_and_sends_nothing_new() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.on(
        "new",
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    rig.create_build().unwrap();
    assert_eq!(rig.entry().attempts["create"], 2);
    old_new(
        &rig,
        2,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    old_new(&rig, 3, Reply::ok(NEW_OP));
    let sent = rig.calls_of("new").len();
    rig.on("operation show", NEW_DONE);
    rig.on("templates show", &template());
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), sent);
    assert_eq!(rig.entry().attempts["create"], 3);
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(rig.exec_keys(), [format!("{KEY}:fetch:1")]);
}

#[test]
fn a_takeover_whose_create_has_no_workspace_yet_lists_it_and_fills_its_key_once_vims_names_the_workspace()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(r#"{"id":"op_new","status":"running"}"#));
    let sent = rig.calls_of("new").len();
    rig.on("templates show", &template());
    rig.on("operation show", r#"{"id":"op_new","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let entry = rig.entry();
    assert_eq!(entry.attempts, BTreeMap::from([("create".to_owned(), 1)]));
    assert_eq!(entry.vims_id, None);
    assert_eq!(entry.source, "");
    assert_eq!(rig.record().len(), 1);
    rig.on("operation show", r#"{"id":"op_new","status":"running"}"#);
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    assert_eq!(rig.entry().vims_id, None);
    rig.on("operation show", NEW_DONE);
    rig.on("show", OLD_SHOWN);
    rig.worker_with(state).advance(build_id()).unwrap();
    let entry = rig.entry();
    assert_eq!(entry.vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(entry.gate_source.as_deref(), Some("golden:old999"));
    assert_eq!(entry.gate_path.as_deref(), Some("workspace/widgets"));
    assert_eq!(rig.calls_of("new").len(), sent);
}

#[test]
fn a_lookup_that_cannot_be_read_in_a_takeover_sends_nothing_and_writes_nothing() {
    let rig = Rig::new();
    rig.fake.on("operation list", Reply::timeout());
    let Err(WorkerError::Unreachable(_)) = rig
        .worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a lookup with no answer waits");
    };
    assert!(rig.calls_of("new").is_empty());
    assert!(rig.calls_of("templates show").is_empty());
    assert!(rig.record().is_empty());
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("templates show", &template());
    for shown in [
        Reply::timeout(),
        Reply::ok(r#"{"id":"wsp_1","status":"running"}"#),
    ] {
        rig.fake.on("show", shown);
        let Err(WorkerError::Unreachable(_)) = rig
            .worker_with(Arc::default())
            .create(VIMS, new_branch("fac/7-1", "main"))
        else {
            panic!("a workspace whose key cannot be read waits");
        };
        let held = rig.record();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].vims_id.as_deref(), Some("wsp_1"));
        assert_eq!(held[0].source, "");
    }
    assert_eq!(rig.calls_of("new").len(), 1);
    let _ = rig.worker_with(Arc::default()).keep(build_id());
    let listed = HostWorker::to_remove(&rig.worker()).unwrap();
    assert_eq!(listed.len(), 1);
}

#[test]
fn a_step_after_an_adopted_outcome_is_looked_up_and_one_vims_took_is_not_sent_again() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.create_build().unwrap();
    rig.fake
        .on("exec", Reply::ok(r#"{"id":"op_old","status":"running"}"#));
    let old = Exec {
        cwd: Some("/workspace/widgets".into()),
        timeout_seconds: Some(1800),
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), FETCH_MAIN.into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_1", &old, &format!("{KEY}:fetch:1"))
        .unwrap();
    let execs = rig.calls_of("exec").len();
    rig.on("templates show", &template());
    rig.on("operation show", NEW_DONE);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    assert_eq!(
        rig.calls_of("exec").len(),
        execs,
        "the fetch is not sent again"
    );
    assert_eq!(rig.entry().attempts["fetch"], 1);
    rig.fake.when(
        "operation show",
        "op_old",
        Reply::ok(r#"{"id":"op_old","status":"succeeded","exitCode":0}"#),
    );
    rig.on("exec", r#"{"id":"op_2","status":"running"}"#);
    rig.worker_with(state).advance(build_id()).unwrap();
    assert_eq!(
        rig.exec_keys().last().unwrap(),
        &format!("{KEY}:checkout:1")
    );
    assert_eq!(rig.calls_of("exec").len(), execs + 1);
}

const FAILED_FOR_QUOTA: &str =
    r#"[{"id":"op_a","status":"failed","error":{"code":"QUOTA_EXCEEDED","message":"no room"}}]"#;

#[test]
fn a_create_vims_took_that_later_failed_for_quota_is_not_a_refusal_and_is_not_followed() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.on("operation list", FAILED_FOR_QUOTA);
    rig.on("operation show", r#"{"id":"op_a","status":"failed"}"#);
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(rig.calls_of("new").is_empty(), "no second workspace");
    assert_eq!(rig.entry().attempts["create"], 1);
    assert_eq!(rig.record().len(), 1);
}

#[test]
fn a_takeover_that_finds_a_create_refused_for_no_limit_follows_nothing_and_fails_the_setup() {
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("INVALID_ARGUMENT", "no such source"),
    );
    let sent = rig.calls_of("new").len();
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.calls_of("new").len(), sent);
    assert_eq!(rig.entry().attempts["create"], 1);
    let SetupState::Failed { output, .. } = state.setup(build_id()) else {
        panic!("the setup failed with Vims's words");
    };
    assert!(output.contains("INVALID_ARGUMENT"), "{output}");
}

#[test]
fn a_create_found_whose_later_reads_fail_stays_in_the_record_and_is_completed_by_the_next_create() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    assert!(matches!(
        rig.worker_with(Arc::default())
            .create(VIMS, new_branch("fac/7-1", "main")),
        Err(WorkerError::Unreachable(_))
    ));
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    rig.worker_with(Arc::default()).advance(build_id()).unwrap();
    assert!(rig.calls_of("exec").is_empty());
    rig.on("show", OLD_SHOWN);
    rig.on("templates show", &template());
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let entry = rig.entry();
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(entry.commit, BASE);
    assert_eq!(rig.record().len(), 1);
    assert_eq!(rig.calls_of("new").len(), 1);
}

fn lapsing<'a>(rig: &'a Rig, state: Arc<VimsState>, guard: &'a HeldFor) -> VimsWorker<'a> {
    VimsWorker::read(
        Some(rig.spy.clone()),
        state,
        &rig.store,
        guard,
        &rig.hub,
        Rig::scope(),
    )
    .unwrap()
}

#[test]
fn a_lease_lost_while_a_found_create_is_completed_is_no_failure_of_the_create_and_the_next_holder_completes_it()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    let state: Arc<VimsState> = Arc::default();
    let guard = HeldFor::new(1).at(3);
    let Err(WorkerError::Failed(why)) =
        lapsing(&rig, state.clone(), &guard).create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("a lost lease is the lease's, not the create's");
    };
    assert!(why.contains("lease"), "{why}");
    assert_eq!(state.setup(build_id()), SetupState::Running);
    assert!(rig.entry().commit.is_empty());
    rig.on("operation show", NEW_DONE);
    rig.on("show", OLD_SHOWN);
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let entry = rig.entry();
    assert_eq!(entry.commit, BASE);
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(state.setup(build_id()), SetupState::Running);
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_lease_lost_while_a_found_create_s_key_is_filled_is_no_failure_of_the_create() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(r#"{"id":"op_new","status":"running"}"#));
    rig.on("templates show", &template());
    rig.on("operation show", r#"{"id":"op_new","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.on("operation show", NEW_DONE);
    rig.on("show", OLD_SHOWN);
    let guard = HeldFor::new(1).at(3);
    let Err(WorkerError::Failed(why)) = lapsing(&rig, state.clone(), &guard).advance(build_id())
    else {
        panic!("a lost lease is the lease's, not the create's");
    };
    assert!(why.contains("lease"), "{why}");
    assert_eq!(state.setup(build_id()), SetupState::Running);
    assert_eq!(rig.entry().source, "");
    rig.on("operation show", NEW_DONE);
    rig.on("show", OLD_SHOWN);
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    assert_eq!(rig.entry().source, "golden:old999");
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_found_build_with_no_source_key_whose_create_vims_no_longer_lists_sends_no_second_new() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(r#"{"id":"op_new","status":"running"}"#));
    rig.on("templates show", &template());
    rig.on("operation show", r#"{"id":"op_new","status":"running"}"#);
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.entry().source, "");
    assert_eq!(rig.entry().commit, BASE);
    let news = rig.calls_of("new").len();
    rig.fake.when(
        "operation list",
        &format!("{KEY}:create:1"),
        Reply::ok("[]"),
    );
    let Err(WorkerError::Failed(why)) = rig.worker_with(Arc::default()).advance(build_id()) else {
        panic!("a create with no source key is never sent");
    };
    assert!(why.contains("no source key"), "{why}");
    assert_eq!(rig.calls_of("new").len(), news);
    let held = rig.record();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].vims_id, None);
}

#[test]
fn a_create_found_by_its_key_records_the_vcpu_of_this_project_s_machine() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    let _ = rig
        .paced_with(sized_room(8, 100, Sizes { build: 4, gate: 2 }))
        .create(VIMS, new_branch("fac/7-1", "main"));
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(rig.entry().vcpu, Some(4));
}

#[test]
fn a_create_found_by_its_key_on_a_pass_whose_conditions_fail_gets_its_vcpu_on_the_first_pass_they_hold()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    let mut failing = sized_room(8, 100, Sizes { build: 4, gate: 2 });
    failing.ready = Err(NotReady::Refused("the build template is retired".into()));
    let _ = rig
        .paced_with(failing)
        .create(VIMS, new_branch("fac/7-1", "main"));
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(rig.entry().vcpu, None);
    let mut failing = sized_room(8, 101, Sizes { build: 4, gate: 2 });
    failing.ready = Err(NotReady::Refused("the build template is retired".into()));
    tidy(&rig.paced_with(failing));
    assert_eq!(rig.entry().vcpu, None);
    tidy(&rig.paced_with(sized_room(8, 102, Sizes { build: 4, gate: 2 })));
    assert_eq!(rig.entry().vcpu, Some(4));
}

#[test]
fn a_create_followed_past_vims_s_refusal_records_the_vcpu_of_this_project_s_machine() {
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    rig.on("templates show", &template());
    let _ = rig
        .paced_with(sized_room(8, 100, Sizes { build: 4, gate: 2 }))
        .create(VIMS, new_branch("fac/7-1", "main"));
    assert_eq!(rig.entry().attempts["create"], 2);
    assert_eq!(rig.entry().vcpu, Some(4));
}

#[test]
fn a_create_called_again_for_a_found_entry_looks_its_key_up_from_the_attempt_the_record_holds() {
    let rig = Rig::new();
    for attempt in [1, 2] {
        old_new(
            &rig,
            attempt,
            Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
        );
    }
    old_new(&rig, 3, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    assert!(matches!(
        rig.worker_with(Arc::default())
            .create(VIMS, new_branch("fac/7-1", "main")),
        Err(WorkerError::Unreachable(_))
    ));
    assert_eq!(rig.entry().attempts["create"], 3);
    rig.fake.when(
        "operation list",
        &format!("{KEY}:create:1"),
        Reply::ok("[]"),
    );
    rig.on("show", OLD_SHOWN);
    rig.on("templates show", &template());
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let entry = rig.entry();
    assert_eq!(entry.commit, BASE);
    assert_eq!(entry.source, "golden:old999");
    assert_eq!(entry.attempts["create"], 3);
    assert_eq!(rig.calls_of("new").len(), 3);
}

#[test]
fn a_create_listed_rejected_for_a_limit_is_followed_and_one_listed_refused_with_no_code_is_not_taken()
 {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.when(
        "operation list",
        &format!("{KEY}:create:1"),
        Reply::ok(
            r#"[{"id":"op_x","status":"rejected","error":{"code":"QUOTA_EXCEEDED","message":"no room"}}]"#,
        ),
    );
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(rig.calls_of("new").is_empty());
    assert_eq!(rig.entry().attempts["create"], 2);
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake.when(
        "operation list",
        &format!("{KEY}:create:1"),
        Reply::ok(r#"[{"id":"op_x","status":"refused"}]"#),
    );
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(rig.calls_of("new").is_empty());
    assert!(rig.calls_of("operation show").is_empty());
    assert!(rig.calls_of("show").is_empty());
    assert_eq!(rig.entry().attempts["create"], 1);
    assert!(matches!(state.setup(build_id()), SetupState::Failed { .. }));
}

#[test]
fn a_recorded_create_with_a_workspace_whose_key_vims_no_longer_lists_waits_and_sends_no_second_new()
{
    for found in [true, false] {
        let rig = Rig::new();
        if found {
            old_new(&rig, 1, Reply::ok(NEW_OP));
            rig.on("templates show", &template());
            rig.on("show", OLD_SHOWN);
            rig.worker_with(Arc::default())
                .create(VIMS, new_branch("fac/7-1", "main"))
                .unwrap();
        } else {
            rig.on("templates show", &template()).on("new", NEW_OP);
            rig.create_build().unwrap();
        }
        let entry = rig.entry();
        assert_eq!(entry.vims_id.as_deref(), Some("wsp_1"), "{found}");
        assert!(!entry.source.is_empty(), "{found}");
        let news = rig.calls_of("new").len();
        rig.fake.when(
            "operation list",
            &format!("{KEY}:create:1"),
            Reply::ok("[]"),
        );
        let Err(WorkerError::Unreachable(why)) =
            rig.worker_with(Arc::default()).advance(build_id())
        else {
            panic!("{found}: a create whose workspace is known is never sent again");
        };
        assert!(why.contains("no longer shows"), "{found}: {why}");
        assert_eq!(rig.calls_of("new").len(), news, "{found}");
        assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"), "{found}");
    }
}

#[test]
fn a_setup_step_after_the_fetch_that_an_earlier_holder_sent_is_not_adopted_under_commands_worked_out_now()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    for (step, op) in [("fetch", "op_f"), ("checkout", "op_c")] {
        rig.fake.on(
            "exec",
            Reply::ok(format!(r#"{{"id":"{op}","status":"running"}}"#)),
        );
        let old = Exec {
            cwd: Some("/workspace/widgets".into()),
            timeout_seconds: Some(1800),
            no_wait: true,
            argv: vec!["bash".into(), "-lc".into(), "an older command".into()],
            stdin: Vec::new(),
        };
        rig.fake
            .exec("wsp_1", &old, &format!("{KEY}:{step}:1"))
            .unwrap();
    }
    let execs = rig.calls_of("exec").len();
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.on("operation show", NEW_DONE);
    rig.fake.when(
        "operation show",
        "op_f",
        Reply::ok(r#"{"id":"op_f","status":"succeeded","exitCode":0}"#),
    );
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    for _ in 0..2 {
        rig.worker_with(state.clone()).advance(build_id()).unwrap();
    }
    let SetupState::Unknown { reason } = state.setup(build_id()) else {
        panic!("what the earlier holder ran cannot be told");
    };
    assert!(reason.contains("earlier holder"), "{reason}");
    assert_eq!(rig.calls_of("exec").len(), execs, "nothing is sent");
    rig.worker_with(state).advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("exec").len(), execs);
}

#[test]
fn a_build_fetch_an_earlier_holder_sent_is_not_adopted_under_a_commit_worked_out_now() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake
        .on("exec", Reply::ok(r#"{"id":"op_f","status":"running"}"#));
    let old = Exec {
        cwd: Some("/workspace/widgets".into()),
        timeout_seconds: Some(1800),
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "an older fetch".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_1", &old, &format!("{KEY}:fetch:1"))
        .unwrap();
    let execs = rig.calls_of("exec").len();
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.on("operation show", NEW_DONE);
    rig.fake.when(
        "operation show",
        "op_f",
        Reply::ok(r#"{"id":"op_f","status":"succeeded","exitCode":0}"#),
    );
    rig.on("exec", r#"{"id":"op_c","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    for _ in 0..3 {
        rig.worker_with(state.clone()).advance(build_id()).unwrap();
    }
    let SetupState::Unknown { reason } = state.setup(build_id()) else {
        panic!("a fetch that ran before the commit was worked out again cannot be told");
    };
    assert!(reason.contains("fetch"), "{reason}");
    assert_eq!(rig.calls_of("exec").len(), execs, "no checkout is sent");
}

#[test]
fn a_lookup_error_before_the_step_after_an_adopted_outcome_sends_nothing_and_the_next_pass_looks_again()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.on("operation show", NEW_DONE);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.fake.on("operation list", Reply::timeout());
    let Err(WorkerError::Unreachable(why)) = rig.worker_with(state.clone()).advance(build_id())
    else {
        panic!("a lookup with no answer waits");
    };
    assert!(why.contains("fetch"), "{why}");
    assert!(rig.calls_of("exec").is_empty());
    assert_eq!(rig.entry().attempts["fetch"], 1);
    rig.worker_with(state).advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [format!("{KEY}:fetch:1")]);
}

#[test]
fn a_step_sent_under_an_earlier_lease_is_not_proof_that_nobody_went_past_it() {
    let rig = Rig::new();
    rig.script_build(0);
    rig.on("exec", r#"{"id":"op_1","status":"running"}"#);
    rig.create_build().unwrap();
    rig.worker().advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [format!("{KEY}:fetch:1")]);
    rig.on(
        "operation show",
        r#"{"id":"op_1","status":"succeeded","exitCode":0}"#,
    );
    rig.on("exec", r#"{"id":"op_2","status":"running"}"#);
    let worker = VimsWorker::read(
        Some(rig.spy.clone()),
        rig.state.clone(),
        &rig.store,
        &AlwaysHeld(4),
        &rig.hub,
        Rig::scope(),
    )
    .unwrap();
    let before = rig.calls_of("operation list").len();
    worker.advance(build_id()).unwrap();
    let lookups = rig.calls_of("operation list");
    assert_eq!(lookups.len() - before, 1);
    assert!(
        lookups[before]
            .argv()
            .contains(&format!("{KEY}:checkout:1"))
    );
    assert_eq!(
        rig.exec_keys().last().unwrap(),
        &format!("{KEY}:checkout:1")
    );
}

#[test]
fn a_start_refused_for_quota_that_an_earlier_holder_got_taken_under_the_next_attempt_is_followed_not_sent()
 {
    let rig = Rig::new();
    set_up(&rig);
    rig.on("pause", "{}");
    rig.worker().rest(build_id()).unwrap();
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("start:1".into(), 1);
        })
        .unwrap();
    rig.fake
        .on("start", Reply::refused("QUOTA_EXCEEDED", "no room"));
    rig.fake
        .on("start", Reply::ok(r#"{"id":"op_s2","status":"running"}"#));
    let _ = rig.fake.start("wsp_1", &format!("{KEY}:start:1:1"));
    rig.fake
        .start("wsp_1", &format!("{KEY}:start:1:2"))
        .unwrap();
    let sent = rig.calls_of("start").len();
    let state: Arc<VimsState> = Arc::default();
    assert!(rig.worker_with(state.clone()).wake(build_id()).is_err());
    assert_eq!(rig.entry().attempts["start:1"], 2);
    rig.fake.when(
        "operation show",
        "op_s2",
        Reply::ok(r#"{"id":"op_s2","status":"succeeded"}"#),
    );
    rig.worker_with(state).wake(build_id()).unwrap();
    assert_eq!(rig.calls_of("start").len(), sent, "no start of its own");
}

#[test]
fn a_pause_refused_that_an_earlier_holder_got_taken_under_the_next_attempt_is_followed_not_sent() {
    let rig = Rig::new();
    set_up(&rig);
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("pause:1".into(), 1);
        })
        .unwrap();
    rig.fake
        .on("pause", Reply::refused("PRECONDITION_FAILED", "busy"));
    rig.fake
        .on("pause", Reply::ok(r#"{"id":"op_p2","status":"running"}"#));
    let _ = rig.fake.pause("wsp_1", &format!("{KEY}:pause:1:1"));
    rig.fake
        .pause("wsp_1", &format!("{KEY}:pause:1:2"))
        .unwrap();
    let sent = rig.calls_of("pause").len();
    rig.on("show", r#"{"id":"wsp_1","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    assert!(rig.worker_with(state.clone()).rest(build_id()).is_err());
    assert_eq!(rig.entry().attempts["pause:1"], 2);
    rig.fake.when(
        "operation show",
        "op_p2",
        Reply::ok(r#"{"id":"op_p2","status":"succeeded"}"#),
    );
    rig.worker_with(state).rest(build_id()).unwrap();
    assert_eq!(rig.calls_of("pause").len(), sent, "no pause of its own");
}

#[test]
fn a_create_the_record_holds_behind_vims_is_found_by_the_end_and_its_workspace_removed_not_let_go()
{
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake
        .on("new", Reply::refused("QUOTA_EXCEEDED", "no room"));
    rig.create_build().unwrap();
    assert_eq!(rig.entry().attempts["create"], 2);
    old_new(&rig, 2, Reply::refused("QUOTA_EXCEEDED", "no room"));
    old_new(&rig, 3, Reply::ok(NEW_OP));
    rig.on("operation show", NEW_DONE);
    rig.on("remove", r#"{"id":"op_gone","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).archive(build_id()).unwrap();
    assert_eq!(rig.calls_of("remove").len(), 1);
    assert_eq!(rig.calls_of("remove")[0].argv()[1], "wsp_1");
    assert_eq!(rig.record().len(), 1);
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
}

#[test]
fn the_view_lists_a_found_build_that_waits_to_be_completed_with_no_setup_and_a_complete_one_with() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    assert!(
        rig.worker_with(Arc::default())
            .create(VIMS, new_branch("fac/7-1", "main"))
            .is_err()
    );
    let named = workspace_name(&run(), Role::Build);
    let view = view_of(&rig, None, Duration::ZERO);
    let listed = view.workspaces_named(project(), &named);
    assert_eq!(listed.len(), 1, "the entry is listed");
    assert_eq!(listed[0].body.setup, None, "with no setup to wait on");
    rig.on("show", OLD_SHOWN);
    rig.on("templates show", &template());
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let view = view_of(&rig, None, Duration::ZERO);
    assert!(
        view.workspaces_named(project(), &named)[0]
            .body
            .setup
            .is_some()
    );
}

#[test]
fn a_found_workspace_vims_no_longer_has_settles_its_setup_as_unknown_and_stays_recorded() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let SetupState::Unknown { reason } = state.setup(build_id()) else {
        panic!("a workspace that is gone has no setup to carry on");
    };
    assert!(reason.contains("no such workspace"), "{reason}");
    assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_1"));
    assert_eq!(rig.calls_of("new").len(), 1);
}

#[test]
fn a_record_behind_vims_whose_next_create_was_refused_for_good_settles_as_that_refusal() {
    let rig = Rig::new();
    rig.on("templates show", &template());
    rig.fake
        .on("new", Reply::refused("QUOTA_EXCEEDED", "no room"));
    rig.create_build().unwrap();
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("create".into(), 1);
        })
        .unwrap();
    old_new(
        &rig,
        2,
        Reply::refused("INVALID_ARGUMENT", "no such source"),
    );
    let sent = rig.calls_of("new").len();
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    assert_eq!(rig.calls_of("new").len(), sent);
    assert_eq!(rig.entry().attempts["create"], 2);
    let SetupState::Failed { output, .. } = state.setup(build_id()) else {
        panic!("the setup failed with Vims's words");
    };
    assert!(output.contains("INVALID_ARGUMENT"), "{output}");
}

#[test]
fn a_create_waiting_to_be_completed_that_vims_no_longer_shows_sends_no_second_new() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    assert!(
        rig.worker_with(Arc::default())
            .create(VIMS, new_branch("fac/7-1", "main"))
            .is_err()
    );
    rig.fake.on("operation list", Reply::ok("[]"));
    let Err(WorkerError::Unreachable(_)) = rig
        .worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
    else {
        panic!("the create waits");
    };
    assert_eq!(rig.calls_of("new").len(), 1);
    assert_eq!(rig.record().len(), 1);
}

#[test]
fn a_takeover_with_no_record_carries_on_to_done_with_the_steps_it_sends_itself() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.on("operation show", NEW_DONE);
    for n in 1..=3 {
        rig.on("exec", &format!(r#"{{"id":"op_{n}","status":"running"}}"#));
        rig.on(
            "operation show",
            &format!(r#"{{"id":"op_{n}","status":"succeeded","exitCode":0}}"#),
        );
    }
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    for _ in 0..8 {
        rig.worker_with(state.clone()).advance(build_id()).unwrap();
    }
    assert_eq!(state.setup(build_id()), SetupState::Done);
    assert_eq!(rig.exec_keys().len(), 3);
}

#[test]
fn a_checkout_an_earlier_holder_sent_is_not_adopted_when_the_record_already_names_it() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake
        .on("exec", Reply::ok(r#"{"id":"op_c","status":"running"}"#));
    let old = Exec {
        cwd: None,
        timeout_seconds: None,
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "an older command".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_1", &old, &format!("{KEY}:checkout:1"))
        .unwrap();
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("fetch".into(), 1);
            e.attempts.insert("checkout".into(), 1);
        })
        .unwrap();
    let execs = rig.calls_of("exec").len();
    rig.on("operation show", r#"{"id":"op_c","status":"running"}"#);
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    let SetupState::Unknown { reason } = state.setup(build_id()) else {
        panic!("the step is not adopted");
    };
    assert!(reason.contains("earlier holder"), "{reason}");
    assert_eq!(rig.calls_of("exec").len(), execs);
}

#[test]
fn a_second_takeover_does_not_adopt_a_checkout_the_first_holder_sent_once_another_re_derived_the_setup()
 {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake
        .on("exec", Reply::ok(r#"{"id":"op_c","status":"running"}"#));
    let old = Exec {
        cwd: None,
        timeout_seconds: None,
        no_wait: true,
        argv: vec!["bash".into(), "-lc".into(), "an older command".into()],
        stdin: Vec::new(),
    };
    rig.fake
        .exec("wsp_1", &old, &format!("{KEY}:checkout:1"))
        .unwrap();
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(rig.entry().rederived);
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("fetch".into(), 1);
            e.attempts.insert("checkout".into(), 1);
        })
        .unwrap();
    let execs = rig.calls_of("exec").len();
    rig.on("operation show", r#"{"id":"op_c","status":"running"}"#);
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    let SetupState::Unknown { reason } = state.setup(build_id()) else {
        panic!("the checkout is not adopted under the re-derived commands");
    };
    assert!(reason.contains("earlier holder"), "{reason}");
    assert_eq!(rig.calls_of("exec").len(), execs);
}

#[test]
fn a_restart_after_a_takeover_re_derived_the_setup_adopts_the_steps_that_holder_sent_itself() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    rig.on("operation show", NEW_DONE);
    for n in 1..=3 {
        rig.on("exec", &format!(r#"{{"id":"op_{n}","status":"running"}}"#));
        rig.on(
            "operation show",
            &format!(r#"{{"id":"op_{n}","status":"succeeded","exitCode":0}}"#),
        );
    }
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(rig.entry().rederived);
    for _ in 0..2 {
        rig.worker_with(state.clone()).advance(build_id()).unwrap();
    }
    assert_eq!(
        rig.exec_keys(),
        [format!("{KEY}:fetch:1"), format!("{KEY}:checkout:1")]
    );
    assert!(!rig.entry().rederived);
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    for _ in 0..8 {
        rig.worker_with(state.clone()).advance(build_id()).unwrap();
    }
    assert_eq!(state.setup(build_id()), SetupState::Done);
    assert_eq!(rig.exec_keys().len(), 3);
}

#[test]
fn a_step_a_re_deriving_holder_sends_after_finding_it_untaken_clears_the_mark_for_a_restart() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("templates show", &template());
    rig.on("show", OLD_SHOWN);
    for n in 1..=3 {
        rig.on("exec", &format!(r#"{{"id":"op_{n}","status":"running"}}"#));
        rig.on(
            "operation show",
            &format!(r#"{{"id":"op_{n}","status":"succeeded","exitCode":0}}"#),
        );
    }
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    rig.worker()
        .write_entry(&run(), Role::Build, |e| {
            e.attempts.insert("fetch".into(), 1);
        })
        .unwrap();
    assert!(rig.entry().rederived);
    rig.worker_with(state.clone()).advance(build_id()).unwrap();
    assert_eq!(rig.exec_keys(), [format!("{KEY}:fetch:1")]);
    assert!(!rig.entry().rederived);
    rig.on("templates show", &template());
    let state: Arc<VimsState> = Arc::default();
    for _ in 0..8 {
        rig.worker_with(state.clone()).advance(build_id()).unwrap();
    }
    assert_eq!(state.setup(build_id()), SetupState::Done);
    let keys = rig.exec_keys();
    assert_eq!(keys.len(), 3);
    assert_eq!(
        keys.iter()
            .filter(|k| **k == format!("{KEY}:fetch:1"))
            .count(),
        1
    );
}

#[test]
fn a_build_made_by_this_holder_is_not_marked_re_derived() {
    let rig = Rig::new();
    rig.on("templates show", &template()).on("new", NEW_OP);
    rig.create_build().unwrap();
    assert!(!rig.entry().rederived);
}

#[test]
fn a_build_a_takeover_makes_after_finding_only_refusals_is_not_marked_re_derived() {
    let rig = Rig::new();
    old_new(
        &rig,
        1,
        Reply::refused("QUOTA_EXCEEDED", "no room for 4 vCPU"),
    );
    rig.on("templates show", &template());
    rig.worker_with(Arc::default())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert_eq!(rig.entry().attempts["create"], 2);
    assert!(!rig.entry().rederived);
}

#[test]
fn a_found_build_whose_setup_settled_is_listed_with_its_setup_terminal_read_as_exited() {
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.on("show", OLD_SHOWN);
    rig.fake.on(
        "templates show",
        Reply::refused("NOT_FOUND", "no such template"),
    );
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    assert!(matches!(state.setup(build_id()), SetupState::Failed { .. }));
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    let view = VimsView::read(None, &state, &runs, project(), me(), Duration::ZERO);
    let named = workspace_name(&run(), Role::Build);
    let listed = view.workspaces_named(project(), &named);
    let terminal = listed[0].body.setup.expect("a setup terminal once settled");
    let (terminal_state, code) = view.terminal(terminal).unwrap();
    assert_eq!(terminal_state, TerminalState::Exited);
    assert_ne!(code, Some(0));
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake
        .on("show", Reply::refused("NOT_FOUND", "no such workspace"));
    let state: Arc<VimsState> = Arc::default();
    rig.worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"))
        .unwrap();
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    let view = VimsView::read(None, &state, &runs, project(), me(), Duration::ZERO);
    let listed = view.workspaces_named(project(), &named);
    let terminal = listed[0].body.setup.expect("a setup terminal once settled");
    assert_eq!(view.terminal(terminal), Some((TerminalState::Exited, None)));
    let rig = Rig::new();
    old_new(&rig, 1, Reply::ok(NEW_OP));
    rig.fake.on("show", Reply::timeout());
    let state: Arc<VimsState> = Arc::default();
    let _ = rig
        .worker_with(state.clone())
        .create(VIMS, new_branch("fac/7-1", "main"));
    let runs = rig.store.lock().unwrap().host_runs("acme/widgets").unwrap();
    let view = VimsView::read(None, &state, &runs, project(), me(), Duration::ZERO);
    assert_eq!(view.workspaces_named(project(), &named)[0].body.setup, None);
}

mod power {
    use foundry_proto::factory::{OnHost, Power};

    use super::*;

    const CREATED: &str = "2026-12-03T00:17:45.060Z";

    fn listing(rig: &Rig, items: &[(&str, &str, &str, &str)]) {
        rig.fake.on("ls", Reply::ok(real::list(items)));
    }

    fn widgets_build(power: Power, created: Option<&str>) -> OnHost {
        OnHost {
            name: build_name(&run()),
            role: "build".into(),
            vcpu: Some(4),
            power,
            created: created.map(str::to_owned),
        }
    }

    fn gadgets_build(rig: &Rig, attempts: serde_json::Value) {
        rig.beside(
            1,
            serde_json::json!({
                "role": "build", "source": "golden:g", "commit": "abc",
                "attempts": attempts, "vims_id": "wsp_g", "vcpu": 8,
            }),
        );
    }

    #[test]
    fn a_place_takes_its_workspaces_power_from_the_listing_matched_by_vims_id() {
        let rig = Rig::new();
        rig.running(7);
        assert_eq!(rig.entry().vims_id.as_deref(), Some("wsp_7"));
        listing(
            &rig,
            &[("wsp_7", "a-name-vims-gave-it", "paused", "AUTO_SLEEP")],
        );
        let place = rig.place(&rig.paced(8, 100));
        assert_eq!(place.power, Some(Power::Asleep));
        assert_eq!(
            place.workspaces,
            [widgets_build(Power::Asleep, Some(CREATED))]
        );
        assert_eq!(rig.calls_of("ls").len(), 1);
    }

    #[test]
    fn a_workspace_the_listing_names_only_by_its_name_is_unknown() {
        let rig = Rig::new();
        rig.running(7);
        listing(
            &rig,
            &[
                ("wsp_other", &build_name(&run()), "ready", "READY"),
                ("wsp_8", "foundry-8", "ready", "READY"),
            ],
        );
        let place = rig.place(&rig.paced(8, 100));
        assert_eq!(place.power, Some(Power::Unknown));
        assert_eq!(place.workspaces, [widgets_build(Power::Unknown, None)]);
    }

    #[test]
    fn a_listing_vims_does_not_answer_leaves_the_power_unknown() {
        let rig = Rig::new();
        rig.running(7);
        rig.fake.on("ls", Reply::timeout());
        let place = rig.place(&rig.paced(8, 100));
        assert_eq!(place.power, Some(Power::Unknown));
        assert_eq!(place.workspaces, [widgets_build(Power::Unknown, None)]);
    }

    #[test]
    fn one_listing_serves_every_vims_project_of_the_machine_in_a_pass() {
        let rig = Rig::new();
        rig.running(7);
        gadgets_build(&rig, serde_json::json!({"create": 1}));
        listing(
            &rig,
            &[
                ("wsp_7", "widgets", "ready", "READY"),
                ("wsp_g", "gadgets", "paused", "USER_PAUSED"),
            ],
        );
        let widgets = rig.paced(8, 100);
        let gadgets = rig.gadgets_worker(paced_room(8, 100));
        assert_eq!(rig.place(&widgets).power, Some(Power::Running));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        assert_eq!(place.power, Some(Power::Paused));
        assert_eq!(
            place.workspaces,
            [OnHost {
                name: build_name(&super::gadgets()),
                role: "build".into(),
                vcpu: Some(8),
                power: Power::Paused,
                created: Some(CREATED.into()),
            }]
        );
        assert_eq!(rig.place(&widgets).power, Some(Power::Running));
        assert_eq!(rig.calls_of("ls").len(), 1);
    }

    #[test]
    fn a_projects_next_pass_lists_again_however_soon_it_comes() {
        let rig = Rig::new();
        rig.running(7);
        listing(&rig, &[("wsp_7", "widgets", "ready", "READY")]);
        listing(&rig, &[("wsp_7", "widgets", "stopped", "USER_STOPPED")]);
        assert_eq!(rig.place(&rig.paced(8, 100)).power, Some(Power::Running));
        assert_eq!(rig.place(&rig.paced(8, 129)).power, Some(Power::Stopped));
        assert_eq!(rig.calls_of("ls").len(), 2);
    }

    #[test]
    fn another_projects_pass_takes_a_listing_made_after_its_clock_was_read_and_none_older_than_a_poll()
     {
        let rig = Rig::new();
        rig.running(7);
        gadgets_build(&rig, serde_json::json!({"create": 1}));
        listing(
            &rig,
            &[
                ("wsp_7", "widgets", "ready", "READY"),
                ("wsp_g", "gadgets", "ready", "READY"),
            ],
        );
        listing(
            &rig,
            &[
                ("wsp_7", "widgets", "stopped", "USER_STOPPED"),
                ("wsp_g", "gadgets", "stopped", "USER_STOPPED"),
            ],
        );
        let gadgets = rig.gadgets_worker(paced_room(8, 101));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        assert_eq!(place.power, Some(Power::Running));
        assert_eq!(rig.place(&rig.paced(8, 100)).power, Some(Power::Running));
        assert_eq!(rig.calls_of("ls").len(), 1);
        let gadgets = rig.gadgets_worker(paced_room(8, 131));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        assert_eq!(place.power, Some(Power::Stopped));
        assert_eq!(rig.calls_of("ls").len(), 2);
    }

    #[test]
    fn a_listing_that_failed_is_shared_for_the_pass_and_the_next_pass_lists_again() {
        let rig = Rig::new();
        rig.running(7);
        gadgets_build(&rig, serde_json::json!({"create": 1}));
        rig.fake.on("ls", Reply::timeout());
        listing(&rig, &[("wsp_7", "widgets", "ready", "READY")]);
        assert_eq!(rig.place(&rig.paced(8, 100)).power, Some(Power::Unknown));
        let gadgets = rig.gadgets_worker(paced_room(8, 105));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        assert_eq!(place.power, Some(Power::Unknown));
        assert_eq!(rig.calls_of("ls").len(), 1);
        assert_eq!(rig.place(&rig.paced(8, 110)).power, Some(Power::Running));
        assert_eq!(rig.calls_of("ls").len(), 2);
    }

    #[test]
    fn a_run_takes_its_active_workspaces_power_and_lists_only_the_workspaces_not_ending() {
        let rig = Rig::new();
        rig.beside_holding(
            1,
            1,
            serde_json::json!([
                {"role": "build", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_old", "vcpu": 4},
                {"role": "r1", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1}, "vims_id": "wsp_new", "vcpu": 4},
                {"role": "g1", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1}, "vims_id": "wsp_gate", "vcpu": 2},
            ]),
        );
        listing(
            &rig,
            &[
                ("wsp_old", "old", "stopped", "USER_STOPPED"),
                ("wsp_gate", "gate", "paused", "AUTO_SLEEP"),
                ("wsp_new", "new", "ready", "READY"),
            ],
        );
        let gadgets = rig.gadgets_worker(paced_room(8, 100));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        assert_eq!(place.workspace, resume_name(&super::gadgets(), 1));
        assert_eq!(place.power, Some(Power::Running));
        assert_eq!(
            place.workspaces,
            [
                OnHost {
                    name: resume_name(&super::gadgets(), 1),
                    role: "r1".into(),
                    vcpu: Some(4),
                    power: Power::Running,
                    created: Some(CREATED.into()),
                },
                OnHost {
                    name: crate::factory::gate::name(&super::gadgets(), 1),
                    role: "g1".into(),
                    vcpu: Some(2),
                    power: Power::Asleep,
                    created: Some(CREATED.into()),
                },
            ]
        );
    }

    #[test]
    fn a_workspace_whose_record_holds_no_vcpu_takes_its_templates_size() {
        let rig = Rig::new();
        rig.beside_holding(
            1,
            1,
            serde_json::json!([
                {"role": "build", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1}, "vims_id": "wsp_g"},
                {"role": "g1", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1}, "vims_id": "wsp_gate"},
            ]),
        );
        listing(&rig, &[("wsp_g", "gadgets", "ready", "READY")]);
        let gadgets = rig.gadgets_worker(sized_room(16, 100, Sizes { build: 6, gate: 3 }));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        let vcpus: Vec<Option<u32>> = place.workspaces.iter().map(|w| w.vcpu).collect();
        assert_eq!(vcpus, [Some(6), Some(3)]);
    }

    #[test]
    fn a_machine_that_does_not_hold_the_lease_lists_nothing() {
        let rig = Rig::new();
        rig.running(7);
        listing(&rig, &[("wsp_7", "widgets", "ready", "READY")]);
        let worker = VimsWorker::read(
            Some(rig.spy.clone()),
            rig.state.clone(),
            &rig.store,
            &Lost,
            &rig.hub,
            Rig::scope(),
        )
        .unwrap()
        .with_wall(rig.wall())
        .paced(paced_room(8, 100));
        assert_eq!(rig.place(&worker).power, Some(Power::Unknown));
        assert!(rig.calls_of("ls").is_empty());
    }

    #[test]
    fn a_workspace_still_to_remove_keeps_its_role_vcpu_power_and_age() {
        let rig = Rig::new();
        gadgets_build(&rig, serde_json::json!({"create": 1, "stop": 1}));
        listing(&rig, &[("wsp_g", "gadgets", "stopped", "USER_STOPPED")]);
        let gadgets = rig.gadgets_worker(paced_room(8, 100));
        let left = HostWorker::to_remove(&gadgets).expect("the Vims worker reads its records");
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, build_name(&super::gadgets()));
        assert_eq!(
            left[0].on_host,
            Some(OnHost {
                name: build_name(&super::gadgets()),
                role: "build".into(),
                vcpu: Some(8),
                power: Power::Stopped,
                created: Some(CREATED.into()),
            })
        );
    }

    #[test]
    fn a_place_and_the_workspaces_to_remove_in_one_pass_share_one_listing() {
        let rig = Rig::new();
        rig.beside_holding(
            1,
            1,
            serde_json::json!([
                {"role": "build", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1, "stop": 1}, "vims_id": "wsp_old", "vcpu": 4},
                {"role": "r1", "source": "golden:g", "commit": "abc",
                 "attempts": {"create": 1}, "vims_id": "wsp_new", "vcpu": 4},
            ]),
        );
        listing(
            &rig,
            &[
                ("wsp_old", "old", "stopped", "USER_STOPPED"),
                ("wsp_new", "new", "ready", "READY"),
            ],
        );
        listing(
            &rig,
            &[
                ("wsp_old", "old", "ready", "READY"),
                ("wsp_new", "new", "stopped", "USER_STOPPED"),
            ],
        );
        let gadgets = rig.gadgets_worker(paced_room(8, 100));
        let place = HostWorker::host_place(&gadgets, &super::gadgets()).expect("a place");
        assert_eq!(place.power, Some(Power::Running));
        let left = HostWorker::to_remove(&gadgets).expect("the Vims worker reads its records");
        assert_eq!(left.len(), 1);
        assert_eq!(
            left[0].on_host.as_ref().map(|on_host| on_host.power),
            Some(Power::Stopped)
        );
        assert_eq!(rig.calls_of("ls").len(), 1);
    }

    #[test]
    fn the_workspaces_to_remove_list_nothing_when_none_is_ending() {
        let rig = Rig::new();
        gadgets_build(&rig, serde_json::json!({"create": 1}));
        listing(&rig, &[("wsp_g", "gadgets", "ready", "READY")]);
        let gadgets = rig.gadgets_worker(paced_room(8, 100));
        let left = HostWorker::to_remove(&gadgets).expect("the Vims worker reads its records");
        assert!(left.is_empty(), "{left:?}");
        assert!(rig.calls_of("ls").is_empty());
    }
}

mod room_granted {
    use axum::body::Bytes;

    use super::*;
    use crate::factory::vims::admission::{AskKind, Asker, Carry, NO_ROUTE, RoomAsk};
    use crate::sync::call::{Answer, CallError};

    struct Acting {
        status: u16,
        reply: serde_json::Value,
        asked: Mutex<Vec<RoomAsk>>,
    }

    impl Carry for Acting {
        fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
            self.asked
                .lock()
                .unwrap()
                .push(serde_json::from_slice(body).unwrap());
            Ok(Answer {
                status: self.status,
                body: Bytes::from(self.reply.to_string()),
            })
        }
    }

    fn acting(status: u16, reply: serde_json::Value) -> Arc<Acting> {
        Arc::new(Acting {
            status,
            reply,
            asked: Mutex::default(),
        })
    }

    fn granting() -> Arc<Acting> {
        acting(200, serde_json::json!({ "granted": true }))
    }

    fn asking(coordinator: &Arc<Acting>, now: u64) -> Room {
        Room {
            asker: Some(Asker::new(coordinator.clone())),
            ..paced_room(100, now)
        }
    }

    fn asked(coordinator: &Acting) -> Vec<(String, AskKind, u32)> {
        coordinator
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|ask| (ask.key.clone(), ask.kind, ask.vcpu))
            .collect()
    }

    #[test]
    fn a_wake_asks_the_acting_coordinator_by_its_start_key_and_waits_with_its_reason_until_granted()
    {
        let rig = Rig::new();
        at_rest(&rig);
        let full = acting(
            200,
            serde_json::json!({ "granted": false, "reason": "Vims full: 8 of 8 vCPU" }),
        );
        let pass = rig.paced_with(asking(&full, 100));
        let Err(WorkerError::Unreachable(why)) = pass.wake(build_id()) else {
            panic!("a wake with no grant waits");
        };
        assert!(why.contains("Vims full"), "{why}");
        assert!(rig.calls_of("start").is_empty(), "our own count had room");
        assert_eq!(
            rig.place(&pass).waits_on.as_deref(),
            Some("Vims full: 8 of 8 vCPU")
        );
        assert_eq!(
            asked(&full),
            [(format!("{KEY}:start:1:1"), AskKind::Wake, 4)]
        );
        rig.on("start", "{}");
        let granted = granting();
        let _ = rig.paced_with(asking(&granted, 130)).wake(build_id());
        assert_eq!(keys_of(&rig, "start"), [format!("{KEY}:start:1:1")]);
        assert_eq!(
            asked(&granted),
            [(format!("{KEY}:start:1:1"), AskKind::Wake, 4)]
        );
    }

    #[test]
    fn a_refusal_from_vims_while_the_coordinator_grants_room_is_a_wait() {
        for code in [
            "QUOTA_EXCEEDED",
            "CREDIT_EXHAUSTED",
            "MEMBER_LIMIT_EXCEEDED",
        ] {
            let rig = Rig::new();
            at_rest(&rig);
            rig.fake.on("start", Reply::refused(code, "no"));
            let granted = granting();
            let pass = rig.paced_with(asking(&granted, 100));
            assert!(pass.wake(build_id()).is_err(), "{code}");
            let waits = HostWorker::host_state(&pass).unwrap().waits;
            assert!(waits.as_deref().unwrap().contains(code), "{waits:?}");
            assert_eq!(rig.calls_of("start").len(), 1, "{code}");
            let again = rig.paced_with(asking(&granted, 110));
            assert!(again.wake(build_id()).is_err());
            assert_eq!(rig.calls_of("start").len(), 1, "{code}: no retry spent");
        }
    }

    #[test]
    fn a_coordinator_whose_build_has_no_room_route_leaves_every_vims_step_waiting_with_its_reason()
    {
        let older = acting(400, serde_json::json!({ "error": "not carried" }));
        let rig = Rig::new();
        at_rest(&rig);
        let pass = rig.paced_with(asking(&older, 100));
        let Err(WorkerError::Unreachable(why)) = pass.wake(build_id()) else {
            panic!("a wake with no grant waits");
        };
        assert_eq!(why, NO_ROUTE);
        assert!(rig.calls_of("start").is_empty());
        assert_eq!(
            HostWorker::room(&rig.paced_with(asking(&older, 110)), false),
            Err(NO_ROUTE.to_owned())
        );
        assert_eq!(
            HostWorker::gate_room(&rig.paced_with(asking(&older, 120)), &run(), 1),
            Err(NO_ROUTE.to_owned())
        );

        let rig = Rig::new();
        rig.on("templates show", &template());
        let pass = rig.paced_with(asking(&older, 100));
        let Err(WorkerError::Unreachable(why)) = pass.create(VIMS, new_branch("fac/7-1", "main"))
        else {
            panic!("a create with no grant waits");
        };
        assert_eq!(why, NO_ROUTE);
        assert!(rig.calls_of("new").is_empty());
        let kinds: Vec<AskKind> = asked(&older).iter().map(|(_, kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [AskKind::Wake, AskKind::Claim, AskKind::Gate, AskKind::Claim]
        );
    }

    #[test]
    fn a_claim_asks_under_its_projects_claim_key_and_its_build_create_under_the_create_key() {
        let rig = Rig::new();
        rig.on("templates show", &template());
        rig.on("new", r#"{"id":"op_new","status":"running"}"#);
        let granted = granting();
        let pass = rig.paced_with(asking(&granted, 100));
        assert_eq!(HostWorker::room(&pass, false), Ok(()));
        let _ = pass.create(VIMS, new_branch("fac/7-1", "main"));
        assert_eq!(
            asked(&granted),
            [
                ("foundry/acme/widgets/claim:1".to_owned(), AskKind::Claim, 4),
                (format!("{KEY}:create:1"), AskKind::Claim, 4),
            ]
        );
        assert_eq!(keys_of(&rig, "new"), [format!("{KEY}:create:1")]);
    }

    #[test]
    fn two_claims_in_one_pass_ask_under_two_keys() {
        let rig = Rig::new();
        let granted = granting();
        let pass = rig.paced_with(asking(&granted, 100));
        assert_eq!(HostWorker::room(&pass, false), Ok(()));
        assert_eq!(HostWorker::room(&pass, false), Ok(()));
        let asked = asked(&granted);
        assert_eq!(asked.len(), 2);
        assert_ne!(asked[0].0, asked[1].0, "one grant admits one claim");
    }

    #[test]
    fn a_rounds_create_and_its_retry_and_a_gate_ask_under_the_keys_they_are_sent_under() {
        let rig = Rig::new();
        rig.hub.tip("fac/7-1", BRANCH);
        rig.on("templates show", &template());
        rig.fake.on(
            "new",
            Reply::refused("QUOTA_EXCEEDED", "the quota is spent"),
        );
        let granted = granting();
        let name = feedback_name(&run(), 1);
        let id = rig
            .paced_with(asking(&granted, 100))
            .create(VIMS, existing(&name, "fac/7-1"))
            .unwrap();
        rig.on("new", NEW_OP);
        let retry = rig.paced_with(asking(&granted, 200));
        HostWorker::grant(&retry, &run());
        retry.advance(id).unwrap();
        let sent = keys_of(&rig, "new");
        assert_eq!(sent.len(), 2);
        let asked = asked(&granted);
        assert_eq!(
            asked,
            [
                (sent[0].clone(), AskKind::Resume, 4),
                (sent[1].clone(), AskKind::Resume, 4),
            ]
        );
        let gates = granting();
        assert_eq!(
            HostWorker::gate_room(&rig.paced_with(asking(&gates, 300)), &run(), 1),
            Ok(())
        );
        assert_eq!(
            self::asked(&gates),
            [(
                key(&run(), Role::Gate(1), &Step::Create, 1),
                AskKind::Gate,
                4
            )]
        );
    }

    #[test]
    fn with_no_room_route_every_step_of_one_pass_waits_with_that_reason() {
        let older = acting(400, serde_json::json!({ "error": "not carried" }));
        let rig = Rig::new();
        at_rest(&rig);
        let pass = rig.paced_with(asking(&older, 100));
        let Err(WorkerError::Unreachable(why)) = pass.wake(build_id()) else {
            panic!("a wake with no grant waits");
        };
        assert_eq!(why, NO_ROUTE);
        assert_eq!(HostWorker::room(&pass, false), Err(NO_ROUTE.to_owned()));
        assert_eq!(
            HostWorker::gate_room(&pass, &run(), 1),
            Err(NO_ROUTE.to_owned())
        );
    }
}

mod host_hooks {
    use super::*;
    use foundry_proto::factory::HostKind;

    #[test]
    fn a_vims_worker_is_its_own_host() {
        let rig = Rig::new();
        let worker = rig.worker();
        let host = Worker::host(&worker).expect("a Vims worker is a host");
        assert_eq!(host.kind(), HostKind::Vims);
        assert!(std::ptr::addr_eq(host, &raw const worker));
    }
}

mod gate_session {
    use super::*;
    use crate::factory::worker::FactoryFile;
    use crate::sessions::factory::GateStart;

    #[test]
    fn a_vims_host_refuses_a_gate_start_and_a_factory_file_read_with_no_vims_call() {
        let rig = Rig::new();
        let worker = rig.worker();
        let gate = GateStart {
            project: project(),
            model: "m".into(),
            effort: "high".into(),
        };
        let first = Message {
            line: "go".into(),
            body: None,
        };

        let started = worker.start_gate_session(build_id(), gate, first);
        let read = worker.factory_file(build_id(), FactoryFile::AcReceipt, &"a".repeat(40));

        assert!(
            matches!(started, Err(WorkerError::Failed(_))),
            "{started:?}"
        );
        assert!(matches!(read, Err(WorkerError::Failed(_))), "{read:?}");
        assert!(rig.fake.calls().is_empty());
    }
}

mod review_session {
    use super::*;
    use crate::factory::worker::ReviewStart;
    use crate::workspaces::ReviewSetup;

    #[test]
    fn a_vims_host_refuses_a_review_start_and_a_state_read_with_no_vims_call() {
        let rig = Rig::new();
        let worker = rig.worker();
        let start = ReviewStart {
            project: project(),
            model: "m".into(),
            effort: "high".into(),
            review: ReviewSetup::default(),
        };

        let started = worker.start_review(build_id(), start);
        let state = worker.review_state(build_id(), &"a".repeat(40));

        assert!(
            matches!(&started, Err(WorkerError::Failed(why)) if why.contains("review session")),
            "{started:?}"
        );
        assert!(matches!(state, Err(WorkerError::Failed(_))), "{state:?}");
        assert!(rig.fake.calls().is_empty());
    }
}

mod director {
    use super::*;
    use crate::factory::worker::{DirectorRequest, DirectorStart};

    #[test]
    fn a_vims_host_refuses_a_director_start_and_a_state_read_with_no_vims_call() {
        let rig = Rig::new();
        let worker = rig.worker();
        let start = DirectorStart {
            run: "9-1-d1".into(),
            project: project(),
            effort: "high".into(),
            head: "a".repeat(40),
            request: DirectorRequest {
                issue: 9,
                title: "t".into(),
                issue_body: "b".into(),
                instructor_comments: Vec::new(),
                other_comments: Vec::new(),
                pull_request: None,
                question: "q".into(),
                learnings: Vec::new(),
            },
        };

        let started = worker.start_director(build_id(), start);
        let state = worker.director_state(build_id(), "9-1-d1", &"a".repeat(40));

        for refused in [started.err(), state.err()] {
            assert_eq!(
                refused,
                Some(WorkerError::Failed(
                    "a Vims host runs no director session".into()
                ))
            );
        }
        assert!(rig.fake.calls().is_empty());
    }
}
