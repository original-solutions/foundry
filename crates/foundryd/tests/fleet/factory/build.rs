//! Fleet tests of a run from claim to `pr-open`.

use std::collections::{BTreeMap, BTreeSet};
use std::process::{Command, Stdio};
use std::time::Duration;

use foundry_proto::factory::FactoryStatus;
use foundryd::factory::runs::gating::CONFIG_DIFFERS;
use foundryd::factory::vims::fake::real;
use foundryd::factory::vims::{FakeVims, Reply};

use super::{
    HELPER_SECRET, Harness, INSTRUCTOR, LOGIN, Options, REPO, TOKEN, WAIT, config, git,
    holding_statuses, isolated, live, lock,
};
use crate::until;

/// The steps of an agent that takes the launch message and reports pull request `pr`.
fn opens(pr: u64) -> String {
    format!(
        r#"agent '- hook: {{event: SessionStart}}
- wait_prompt
- stop: {{last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/{pr}"}}
- wait_input'
"#
    )
}

/// A session that commits the feature, pushes the run's branch and reports pull request `pr`.
fn builds_and_opens(pr: u64) -> String {
    format!(
        "commit feature.txt 'the feature' 'add the feature'\ngit push -q origin HEAD\n{}",
        opens(pr)
    )
}

/// Waits until the workspaces named `name` are all archived and their sessions all ended.
async fn gone(h: &Harness, name: &str) {
    eprintln!("fleet: waiting for {name} to be gone");
    until(
        WAIT,
        &format!("{name} is archived with its sessions ended"),
        || {
            let made = h.workspaces_named(name);
            !made.is_empty()
                && made.iter().all(|w| w.deleted)
                && made.iter().all(|w| {
                    let sessions = h.sessions_in(w.body.id);
                    !sessions.is_empty() && !sessions.iter().any(live)
                })
        },
    )
    .await;
}

/// The events of attempt 1 of `issue` named `name`.
fn named(h: &Harness, issue: u64, name: &str) -> Vec<serde_json::Value> {
    h.events(issue, 1)
        .into_iter()
        .filter(|e| e.event == name)
        .map(|e| e.data)
        .collect()
}

/// The start of the P2 test that takes an issue to `pr-open`, which the Vims test shares so that
/// it is that test with the host switched: issue 12, "Make the widgets faster", whose build
/// opens pull request 101, made ready for the factory to claim.
async fn issue_12_ready(options: Options) -> Harness {
    let h = Harness::start(options).await;
    h.github.pull(101, "fac/12-1", 12);
    h.script(12, &builds_and_opens(101));
    h.ready(12, "Make the widgets faster");
    h
}

#[test]
fn an_issue_reaches_pr_open_with_its_build_session_ended_and_its_workspace_gone() {
    isolated(
        module_path!(),
        "an_issue_reaches_pr_open_with_its_build_session_ended_and_its_workspace_gone",
        || async {
            let h = issue_12_ready(Options::default()).await;

            h.reaches(12, "factory:pr-open").await;

            assert!(!h.github.is_draft(101), "the pull request is marked ready");
            assert_eq!(
                h.workspaces_named("fac/12-1").len(),
                1,
                "one build workspace"
            );
            gone(&h, "fac/12-1").await;
            // The pass that moves the run to pr-open ends the build session itself, before the
            // workspace is archived: the archive's own end of its sessions is not the step.
            let steps: Vec<String> = named(&h, 12, "step_changed")
                .iter()
                .filter_map(|d| d["step"].as_str().map(str::to_owned))
                .collect();
            let ended = steps.iter().position(|s| s == "build-session-ended");
            let archiving = steps.iter().position(|s| s == "build-archiving");
            assert!(
                matches!((ended, archiving), (Some(e), Some(a)) if e < a),
                "the build session is ended before its workspace is archived: {steps:?}"
            );
            let builder = h.owner_of("fac/12-1").unwrap();
            assert_ne!(
                builder, h.fleet.daemons[0].id,
                "the coordinator builds nothing"
            );
            let gates = h.workspaces_named("fac/12-1-g1");
            assert!(
                !gates.is_empty() && gates.iter().all(|w| w.deleted),
                "the gate workspace is gone too: {gates:?}"
            );
            let first = &h.sent()[0];
            assert!(
                first.line.starts_with("/factory-build acme/widgets#12"),
                "{first:?}"
            );
            h.no_unknown_calls();
        },
    );
}

/// The template the project names, with its source key and the checkout of the project's repo.
pub(super) fn template() -> String {
    real::template(
        "widgets",
        Some("golden:abc123"),
        &[("acme/widgets", "/workspace/widgets")],
        Some(4),
    )
}

/// The Vims profile, which holds the skill the factory's builds need.
pub(super) fn profile() -> String {
    real::profile(&["factory-build"])
}

/// A Vims that answers every step of a build's setup: `vims github` answers, the template and the
/// profile are read each pass, `new` gives an operation that names the workspace, each `exec`
/// gives an operation, and `operation show` says each of the create, the fetch and the checkout
/// succeeded with exit code 0. The provision's `operation show` is `provision`.
fn vims_ending(provision: Reply) -> std::sync::Arc<FakeVims> {
    vims_after(Vec::new(), provision)
}

/// [`vims_ending`] whose `new` answers each of `refusals` first, one a call.
fn vims_after(refusals: Vec<Reply>, provision: Reply) -> std::sync::Arc<FakeVims> {
    const OK: &str = r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#;
    let fake = std::sync::Arc::new(FakeVims::new());
    let (github, template, profile) = (real::github(&[("acme", LOGIN)]), template(), profile());
    for _ in 0..600 {
        fake.on("github", Reply::ok(github.clone()));
        fake.on("templates show", Reply::ok(template.clone()));
        fake.on("profile show", Reply::ok(profile.clone()));
    }
    for refusal in refusals {
        fake.on("new", refusal);
    }
    fake.on(
        "new",
        Reply::ok(r#"{"id":"op_new","status":"running","workspaceId":"wsp_1"}"#),
    );
    for n in 1..=3 {
        fake.on(
            "exec",
            Reply::ok(format!(r#"{{"id":"op_{n}","status":"running"}}"#)),
        );
    }
    for _ in 0..3 {
        fake.on("operation show", Reply::ok(OK));
    }
    fake.on("operation show", provision);
    for _ in 0..50 {
        fake.on("operation show", Reply::ok(OK));
    }
    fake
}

/// A Vims whose sign-in answers and whose profile and template reads answer `profile` and
/// `template` on every pass: the conditions of P2c's "Claiming".
fn vims_conditions(profile: Reply, template: Reply) -> std::sync::Arc<FakeVims> {
    let fake = std::sync::Arc::new(FakeVims::new());
    let github = real::github(&[("acme", LOGIN)]);
    for _ in 0..600 {
        fake.on("github", Reply::ok(github.clone()));
        fake.on("templates show", template.clone());
        fake.on("profile show", profile.clone());
    }
    fake
}

/// P2c, "Claiming": a Vims profile without the `factory-build` skill is a condition that fails.
/// A ready issue stays in `ready` with no claim comment and no create, and the project is idle
/// with the reason at once.
#[test]
fn a_vims_profile_without_the_skill_keeps_a_ready_issue_in_ready_and_says_why() {
    isolated(
        module_path!(),
        "a_vims_profile_without_the_skill_keeps_a_ready_issue_in_ready_and_says_why",
        || async {
            let fake = vims_conditions(Reply::ok(real::profile(&[])), Reply::ok(template()));
            let h = issue_12_ready(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            until(WAIT, "the project is idle with the missing skill", || {
                h.statuses()
                    .into_iter()
                    .any(|(_, _, idle)| idle.is_some_and(|idle| idle.contains("factory-build")))
            })
            .await;
            assert_eq!(h.state(12), BTreeSet::from(["factory:ready".to_owned()]));
            assert!(h.github.comments_on(12).is_empty());
            assert!(new_keys(&h).is_empty());
        },
    );
}

/// P2c, "Claiming" and V11: a template read Vims never answers holds a ready issue in `ready`,
/// and the project raises "factory idle" on the third pass of it and not before, though its
/// sign-in answers.
#[test]
fn a_template_read_vims_never_answers_keeps_a_ready_issue_in_ready_and_idles_on_the_third_pass() {
    isolated(
        module_path!(),
        "a_template_read_vims_never_answers_keeps_a_ready_issue_in_ready_and_idles_on_the_third_pass",
        || async {
            let fake = vims_conditions(Reply::ok(profile()), Reply::timeout());
            let h = issue_12_ready(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            let mut seen: Vec<(u64, Option<String>)> = Vec::new();
            until(WAIT, "the project is idle for the unanswered reads", || {
                let statuses = h.statuses();
                seen.extend(statuses.iter().map(|(pass, _, idle)| (*pass, idle.clone())));
                statuses.into_iter().any(|(_, _, idle)| idle.is_some())
            })
            .await;
            let idle = seen
                .iter()
                .find_map(|(pass, idle)| idle.clone().map(|idle| (*pass, idle)))
                .unwrap();
            assert!(
                idle.1.contains("Vims has not answered for 3 passes"),
                "{idle:?}"
            );
            assert!(
                seen.iter()
                    .filter(|(_, idle)| idle.is_some())
                    .all(|(pass, _)| *pass >= 3),
                "idle before the third pass: {seen:?}"
            );
            assert_eq!(h.state(12), BTreeSet::from(["factory:ready".to_owned()]));
            assert!(h.github.comments_on(12).is_empty());
            assert!(new_keys(&h).is_empty());
        },
    );
}

/// A Vims whose every step succeeds.
fn vims() -> std::sync::Arc<FakeVims> {
    vims_ending(Reply::ok(
        r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#,
    ))
}

/// The P2 test that takes issue 12 to `pr-open`, run against the fake Vims host: the same start
/// ([`issue_12_ready`]) with the project's host switched to Vims. It stops where setup reaches,
/// the build workspace made and every setup command run, one step per pass: sessions and turns
/// are #362's and the gate's workspace is #363's, which extend it.
#[test]
fn an_issue_on_vims_is_claimed_and_its_build_workspace_set_up_one_step_per_pass() {
    isolated(
        module_path!(),
        "an_issue_on_vims_is_claimed_and_its_build_workspace_set_up_one_step_per_pass",
        || async {
            let h = issue_12_ready(Options {
                vims: Some(vims()),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            let vims = h.vims.clone().expect("the project is on Vims");

            until(WAIT, "the last setup step is seen finished", || {
                let calls = vims.calls();
                calls
                    .iter()
                    .position(|c| c.key().is_some_and(|k| k.contains(":provision:1:")))
                    .is_some_and(|at| calls[at..].iter().any(|c| c.command() == "operation show"))
            })
            .await;

            // The claim is at the host.
            let comments = h.github.comments_on(12);
            assert!(
                comments.iter().any(|c| c.contains("foundry:claim")
                    && c.trim_end().ends_with("-->")
                    && c.contains("__12__1 vims -->")),
                "{comments:#?}"
            );
            // The calls, in order, with the keys of P2c.
            let run = "foundry:acme__widgets__12__1:build";
            let sent: Vec<(String, Option<String>)> = vims
                .calls()
                .iter()
                .filter(|c| matches!(c.command(), "new" | "exec"))
                .map(|c| (c.command().to_owned(), c.key().map(str::to_owned)))
                .collect();
            let exec = |step: &str| ("exec".to_owned(), Some(format!("{run}:{step}:1")));
            assert_eq!(
                sent,
                vec![
                    ("new".to_owned(), Some(format!("{run}:create:1"))),
                    exec("fetch"),
                    exec("checkout"),
                    exec("provision:1"),
                ]
            );
            let news: Vec<_> = vims
                .calls()
                .into_iter()
                .filter(|c| c.command() == "new")
                .collect();
            assert_eq!(news[0].argv()[1], "golden:abc123");
            // The template and the profile are read before the first workspace is asked for.
            let commands: Vec<String> = vims
                .calls()
                .iter()
                .map(|c| c.command().to_owned())
                .collect();
            let first = |name: &str| commands.iter().position(|c| c == name).unwrap();
            assert!(first("templates show") < first("new"), "{commands:?}");
            assert!(first("profile show") < first("new"), "{commands:?}");
            // Each changing call was sent after a record that holds its attempt.
            let changing = vims.changing();
            assert_eq!(changing.len(), 4);
            for (call, held) in &changing {
                let key = call.key().unwrap();
                let (step, attempt) = key
                    .strip_prefix(&format!("{run}:"))
                    .and_then(|rest| rest.rsplit_once(':'))
                    .unwrap();
                let held = held
                    .as_ref()
                    .unwrap_or_else(|| panic!("no record before {key}"));
                assert_eq!(
                    held.attempts.get(step).map(u32::to_string).as_deref(),
                    Some(attempt),
                    "{key}"
                );
            }
            // The record at the end.
            let record = lock(&h.fleet.daemons[0].store).host_runs(REPO).unwrap();
            assert_eq!(record.len(), 1);
            let foundry_proto::factory::HostRunBody::Vims(held) = &record[0].body;
            let [workspace] = held.workspaces.as_slice() else {
                panic!("one workspace: {held:?}");
            };
            assert_eq!(workspace.vims_id.as_deref(), Some("wsp_1"));
            assert_eq!(workspace.source, "golden:abc123");
            assert_eq!(workspace.commit, git(&h.origin, &["rev-parse", "main"]));
            assert_eq!(workspace.setup.len(), 3);
            assert_eq!(workspace.setup[2], "make deps");
            let steps: Vec<(&str, u32)> = workspace
                .attempts
                .iter()
                .map(|(step, attempt)| (step.as_str(), *attempt))
                .collect();
            assert_eq!(
                steps,
                [
                    ("checkout", 1),
                    ("create", 1),
                    ("fetch", 1),
                    ("provision:1", 1)
                ]
            );
            // No fleet workspace was made, and the Vims id is in no run event.
            assert!(h.workspaces_named("fac/12-1").is_empty());
            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(!events.contains("wsp_1"), "{events}");
            h.no_unknown_calls();
        },
    );
}

/// The key of every `new` the Vims host was sent, in order.
fn new_keys(h: &Harness) -> Vec<String> {
    h.vims
        .as_ref()
        .expect("the project is on Vims")
        .calls()
        .iter()
        .filter(|c| c.command() == "new")
        .filter_map(|c| c.key().map(str::to_owned))
        .collect()
}

fn waiting_by_pass(
    statuses: impl IntoIterator<Item = FactoryStatus>,
) -> Vec<(u64, (bool, Option<String>))> {
    statuses
        .into_iter()
        .map(|status| {
            let waits = status.runs.iter().any(|run| {
                run.host
                    .as_ref()
                    .and_then(|host| host.waits_on.as_deref())
                    .is_some_and(|why| why.contains("QUOTA_EXCEEDED"))
            });
            (status.pass, (waits, status.idle))
        })
        .collect()
}

fn quota() -> Reply {
    Reply::refused("QUOTA_EXCEEDED", "the quota is spent")
}

/// P2c, "Claiming": a create Vims refuses for quota waits where it is. The run stays in `triage`
/// with its one claim comment and its one workspace, the create is sent again under the next
/// attempt once `feedback_seconds` have passed, and Vims's own count of the quota is never read
/// for room.
#[test]
fn a_claim_that_waits_on_quota_across_passes_stays_in_triage_with_one_comment_and_one_workspace() {
    isolated(
        module_path!(),
        "a_claim_that_waits_on_quota_across_passes_stays_in_triage_with_one_comment_and_one_workspace",
        || async {
            let fake = vims_after(
                vec![quota(), quota()],
                Reply::ok(
                    r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#,
                ),
            );
            let h = issue_12_ready(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            let vims = h.vims.clone().expect("the project is on Vims");
            until(WAIT, "the create is sent under its third attempt", || {
                new_keys(&h).len() >= 3
            })
            .await;
            let run = "foundry:acme__widgets__12__1:build";
            assert_eq!(
                &new_keys(&h)[..3],
                [
                    format!("{run}:create:1"),
                    format!("{run}:create:2"),
                    format!("{run}:create:3")
                ]
            );
            // Waiting on the quota, the run is claimed and has no session: it is still in triage.
            assert_eq!(h.state(12), BTreeSet::from(["factory:triage".to_owned()]));
            let claims = h
                .github
                .comments_on(12)
                .into_iter()
                .filter(|c| c.contains("foundry:claim"))
                .count();
            assert_eq!(claims, 1, "{:#?}", h.github.comments_on(12));
            until(WAIT, "the workspace Vims made is in the record", || {
                let record = lock(&h.fleet.daemons[0].store).host_runs(REPO).unwrap();
                let [host] = record.as_slice() else {
                    return false;
                };
                let foundry_proto::factory::HostRunBody::Vims(held) = &host.body;
                matches!(held.workspaces.as_slice(), [w] if w.vims_id.as_deref() == Some("wsp_1"))
            })
            .await;
            let record = lock(&h.fleet.daemons[0].store).host_runs(REPO).unwrap();
            assert_eq!(record.len(), 1);
            let foundry_proto::factory::HostRunBody::Vims(held) = &record[0].body;
            assert_eq!(held.workspaces.len(), 1);
            assert_eq!(held.workspaces[0].attempts.get("create"), Some(&3));
            assert!(
                vims.calls().iter().all(|c| c.command() != "quota show"),
                "room is Foundry's own count"
            );
        },
    );
}

/// P2c, "Claiming": while a step waits on a refusal, a ready issue stays in `ready` with no
/// claim comment, and the project raises "factory idle" with Vims's reason on the third pass of
/// the wait and not the second.
#[test]
fn a_refusal_keeps_a_ready_issue_in_ready_and_factory_idle_comes_on_the_third_pass_of_the_wait() {
    isolated(
        module_path!(),
        "a_refusal_keeps_a_ready_issue_in_ready_and_factory_idle_comes_on_the_third_pass_of_the_wait",
        || async {
            let fake = vims_after(
                (0..300).map(|_| quota()).collect(),
                Reply::ok(
                    r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#,
                ),
            );
            let h = Harness::start(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            // With `feedback_seconds` at 0 a quota refusal is sent again on every pass.
            h.edit_settings(|settings| {
                if let Some(factory) = settings.factory.as_mut() {
                    factory.feedback_seconds = 0;
                }
            })
            .await;
            h.ready(12, "Make the widgets faster");
            h.ready(13, "Make the gadgets faster");
            let vims = h.vims.clone().expect("the project is on Vims");
            let mut seen: BTreeMap<u64, (bool, Option<String>)> = BTreeMap::new();
            until(WAIT, "the project is idle with Vims's reason", || {
                let held = holding_statuses(&lock(&h.fleet.daemons[0].store));
                seen.extend(waiting_by_pass(
                    vims.statuses_at_sign_in().into_iter().chain(held),
                ));
                seen.values().any(|(_, idle)| idle.is_some())
            })
            .await;
            let began = seen
                .iter()
                .find_map(|(pass, (waits, _))| waits.then_some(*pass))
                .unwrap_or_else(|| panic!("no pass shows the wait: {seen:?}"));
            let (idle_pass, idle) = seen
                .iter()
                .find_map(|(pass, (_, idle))| idle.clone().map(|idle| (*pass, idle)))
                .unwrap();
            assert!(
                matches!(seen.get(&(began + 1)), Some((true, None))),
                "the second pass of the wait is unseen or idle: {seen:?}"
            );
            assert_eq!(
                idle_pass,
                began + 2,
                "idle on pass {idle_pass} of a wait that began on pass {began}: {seen:?}"
            );
            assert!(idle.contains("for 3 passes"), "{idle}");
            assert!(idle.contains("QUOTA_EXCEEDED"), "{idle}");
            // The other issue stays in `ready` with no comment, and only one claim was made.
            assert_eq!(h.state(13), BTreeSet::from(["factory:ready".to_owned()]));
            assert!(h.github.comments_on(13).is_empty());
            assert_eq!(h.state(12), BTreeSet::from(["factory:triage".to_owned()]));
        },
    );
}

/// P2c, "Claiming": a create Vims refuses for credit is sent again under the next attempt once
/// the factory's `feedback_seconds` have passed, here 60 against a pass every 10: not on the next
/// pass, and not at the default's 600.
#[test]
fn a_create_refused_for_credit_is_sent_again_once_the_factory_s_feedback_seconds_have_passed() {
    isolated(
        module_path!(),
        "a_create_refused_for_credit_is_sent_again_once_the_factory_s_feedback_seconds_have_passed",
        || async {
            let fake = vims_after(
                vec![Reply::refused("CREDIT_EXHAUSTED", "out of credit")],
                Reply::ok(
                    r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#,
                ),
            );
            let h = Harness::start(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            h.edit_settings(|settings| {
                if let Some(factory) = settings.factory.as_mut() {
                    factory.feedback_seconds = 60;
                }
            })
            .await;
            h.github.pull(101, "fac/12-1", 12);
            h.script(12, &builds_and_opens(101));
            h.ready(12, "Make the widgets faster");
            // The refusal came after the last look that found no create sent, and no later than the
            // first look that found one; the create was sent again after the last look that found
            // it not yet sent, and no later than the first look that found it.
            let mut before = h.clock_now();
            until(WAIT, "the first create is sent", || {
                let sent = !new_keys(&h).is_empty();
                if !sent {
                    before = h.clock_now();
                }
                sent
            })
            .await;
            let refused_by = h.clock_now();
            let mut not_yet = refused_by;
            until(WAIT, "the create is sent again", || {
                let again = new_keys(&h).len() >= 2;
                if !again {
                    not_yet = h.clock_now();
                }
                again
            })
            .await;
            let again_by = h.clock_now();
            let run = "foundry:acme__widgets__12__1:build";
            assert_eq!(
                &new_keys(&h)[..2],
                [format!("{run}:create:1"), format!("{run}:create:2")]
            );
            let waited = not_yet.saturating_sub(refused_by);
            assert!(
                waited >= Duration::from_secs(50),
                "sent again {waited:?} after the refusal"
            );
            // Well under the default's 600, with room for passes slowed by a loaded machine.
            let waited_at_most = again_by.saturating_sub(before);
            assert!(
                waited_at_most < Duration::from_secs(300),
                "sent again up to {waited_at_most:?} after the refusal"
            );
        },
    );
}

/// P2c, "Claiming": room is Foundry's own count against `host:vims.vcpu_limit`. With the limit
/// set to 4, one 4-vCPU workspace fills it: a second ready issue stays in `ready`, with no claim
/// comment and no create, and says why.
#[test]
fn a_vcpu_limit_of_one_template_keeps_a_second_ready_issue_in_ready_while_the_first_runs() {
    isolated(
        module_path!(),
        "a_vcpu_limit_of_one_template_keeps_a_second_ready_issue_in_ready_while_the_first_runs",
        || async {
            use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
            let fake = vims_ending(Reply::ok(
                r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#,
            ));
            let h = issue_12_ready(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            until(WAIT, "issue 12's create is sent", || {
                !new_keys(&h).is_empty()
            })
            .await;
            h.edit_settings(|settings| {
                let mut vims = match settings.host.get(&HostKind::Vims) {
                    Some(HostSettings::Vims(vims)) => vims.clone(),
                    None => VimsSettings {
                        login: "tomkaczocha".into(),
                        ..VimsSettings::default()
                    },
                };
                vims.vcpu_limit = 4;
                settings
                    .host
                    .insert(HostKind::Vims, HostSettings::Vims(vims));
            })
            .await;
            h.ready(13, "Make the gadgets faster");
            until(WAIT, "issue 13 waits for room", || {
                h.waiting(13).is_some_and(|reason| reason.contains("vCPU"))
            })
            .await;
            let reason = h.waiting(13).unwrap();
            assert_eq!(
                reason,
                "host:vims.vcpu_limit: 4 of 4 vCPU in use by running workspaces, and the template takes 4"
            );
            assert_eq!(
                new_keys(&h),
                ["foundry:acme__widgets__12__1:build:create:1"]
            );
            assert_eq!(h.state(13), BTreeSet::from(["factory:ready".to_owned()]));
            assert!(h.github.comments_on(13).is_empty());
        },
    );
}

fn gadgets_record(
    h: &Harness,
    owner: foundry_proto::ids::MachineId,
    generation: u64,
    attempts: serde_json::Value,
) {
    use foundry_proto::factory::{FactoryBody, FactoryRecord, HostRun};
    let host: HostRun = serde_json::from_value(serde_json::json!({
        "run": "acme__gadgets__1__1",
        "generation": generation,
        "kind": "vims",
        "workspaces": [{
            "role": "build", "source": "golden:gadgets", "commit": "abc",
            "attempts": attempts, "vims_id": "wsp_g", "vcpu": 8,
        }],
    }))
    .unwrap();
    let record = FactoryRecord {
        owner,
        version: generation,
        body: FactoryBody::HostRun(host),
    };
    for daemon in &h.fleet.daemons {
        lock(&daemon.store).apply_factory(&record, owner).unwrap();
    }
}

#[test]
fn another_vims_projects_running_workspace_holds_a_claim_until_it_stops() {
    isolated(
        module_path!(),
        "another_vims_projects_running_workspace_holds_a_claim_until_it_stops",
        || async {
            let fake = vims_ending(Reply::ok(
                r#"{"id":"op_x","status":"succeeded","exitCode":0,"workspaceId":"wsp_1"}"#,
            ));
            for _ in 0..600 {
                fake.when(
                    "show",
                    "wsp_g",
                    Reply::ok(
                        r#"{"workspace":{"id":"wsp_g","name":"gadgets","status":"Stopped"}}"#,
                    ),
                );
            }
            let h = Harness::start(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            let peer = foundry_proto::ids::MachineId::random();
            gadgets_record(&h, peer, 1, serde_json::json!({"create": 1}));
            h.github.pull(101, "fac/12-1", 12);
            h.script(12, &builds_and_opens(101));
            h.ready(12, "Make the widgets faster");
            until(WAIT, "issue 12 waits for room", || {
                h.waiting(12).is_some_and(|reason| reason.contains("vCPU"))
            })
            .await;
            assert_eq!(
                h.waiting(12).unwrap(),
                "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4"
            );
            assert!(new_keys(&h).is_empty(), "{:?}", new_keys(&h));
            assert_eq!(h.state(12), BTreeSet::from(["factory:ready".to_owned()]));
            assert!(h.github.comments_on(12).is_empty());

            gadgets_record(&h, peer, 2, serde_json::json!({"create": 1, "stop": 1}));
            until(WAIT, "issue 12's create is sent", || {
                !new_keys(&h).is_empty()
            })
            .await;
            assert_eq!(
                new_keys(&h),
                ["foundry:acme__widgets__12__1:build:create:1"]
            );
            assert!(!h.github.comments_on(12).is_empty(), "issue 12 is claimed");
        },
    );
}

const NOISY: &str = "build failed: abcdefghij0123456789klmnopqr, see https://github.com/acme/widgets/pull/1 for more";

/// Takes issue 12 to the stuck label with a provision that ends as `provision`, and answers the
/// harness and the stuck comment's run events as one text.
async fn stuck_on_provision(provision: Reply) -> (Harness, String) {
    let fake = vims_ending(provision);
    fake.on("operation logs", Reply::ok(NOISY));
    let h = issue_12_ready(Options {
        vims: Some(fake),
        config: config(&["make deps"], &["test -f feature.txt"], 2),
        ..Options::default()
    })
    .await;
    h.reaches(12, "factory:stuck").await;
    let events = serde_json::to_string(&h.events(12, 1)).unwrap();
    (h, events)
}

#[test]
fn a_provision_that_fails_on_vims_ends_as_a_failed_setup_with_its_output_in_the_stuck_comment() {
    isolated(
        module_path!(),
        "a_provision_that_fails_on_vims_ends_as_a_failed_setup_with_its_output_in_the_stuck_comment",
        || async {
            let (h, events) = stuck_on_provision(Reply::ok(
                r#"{"id":"op_3","status":"succeeded","exitCode":3}"#,
            ))
            .await;
            assert!(events.contains("setup-failed"), "{events}");
            let comments = h.github.comments_on(12).join("\n");
            assert!(
                comments.contains("https://github.com/acme/widgets/pull/1"),
                "{comments}"
            );
            assert!(
                !comments.contains("abcdefghij0123456789klmnopqr"),
                "{comments}"
            );
            let vims = h.vims.clone().unwrap();
            let provisions = vims
                .calls()
                .iter()
                .filter(|c| {
                    c.command() == "exec" && c.key().is_some_and(|k| k.contains("provision:1"))
                })
                .count();
            assert_eq!(provisions, 1, "the provision is never sent twice");
        },
    );
}

/// P2c, V7: a run that goes stuck on Vims ends its build workspace's sessions and stops it with
/// `vims stop`, keyed `stop`, before the label moves. It is kept, never started again and not
/// removed while the issue is stuck, and the stuck comment says when it is removed.
#[test]
fn a_run_stuck_on_vims_has_its_workspace_stopped_and_kept_and_its_comment_says_when_it_goes() {
    isolated(
        module_path!(),
        "a_run_stuck_on_vims_has_its_workspace_stopped_and_kept_and_its_comment_says_when_it_goes",
        || async {
            let fake = vims_ending(Reply::ok(
                r#"{"id":"op_3","status":"succeeded","exitCode":3}"#,
            ));
            fake.on("operation logs", Reply::ok("make deps failed"));
            fake.on("stop", Reply::ok(r#"{"id":"wsp_1","status":"stopped"}"#));
            let h = issue_12_ready(Options {
                vims: Some(fake),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            h.reaches(12, "factory:stuck").await;
            let vims = h.vims.clone().unwrap();
            let stops: Vec<String> = vims
                .calls()
                .iter()
                .filter(|c| c.command() == "stop")
                .filter_map(|c| c.key().map(str::to_owned))
                .collect();
            assert_eq!(stops, ["foundry:acme__widgets__12__1:build:stop:1"]);
            let comments = h.github.comments_on(12).join("\n");
            assert!(
                comments.contains(
                    "Its Vims workspace is being stopped and is kept. It is removed when this issue leaves `factory:stuck`, or 14 days after this run stopped, whichever comes first."
                ),
                "{comments}"
            );
            // More passes go by: it is not started again, stopped again or removed.
            tokio::time::sleep(Duration::from_secs(3)).await;
            let calls = vims.calls();
            assert!(
                calls
                    .iter()
                    .all(|c| !matches!(c.command(), "start" | "remove")),
                "{calls:?}"
            );
            assert_eq!(calls.iter().filter(|c| c.command() == "stop").count(), 1);
        },
    );
}

/// A word of 24 or more mixed letters and digits, as a token Vims issued looks.
const WORD: &str = "ghp_aB3dE5gH7jK9mN1pQ3rS5tU7vW9xY1zA3bC";

/// A Vims whose build is set up and whose first turn publishes `result` as its result file: the
/// body and the turn are launched, the supervisor has gone when it is first looked for, and every
/// command after the stop of a stuck run answers.
fn vims_with_a_turn(result: &str) -> std::sync::Arc<FakeVims> {
    let done = |id: &str| format!(r#"{{"id":"{id}","status":"succeeded","exitCode":0}}"#);
    let running = |id: &str| format!(r#"{{"id":"{id}","status":"running"}}"#);
    let fake = vims();
    fake.when("exec", "foundry:body", Reply::ok(running("op_body1")));
    fake.when("operation show", "op_body1", Reply::ok(done("op_body1")));
    fake.when("exec", "foundry:turn", Reply::ok(running("op_turn1")));
    for _ in 0..60 {
        fake.when("operation show", "op_turn1", Reply::ok(done("op_turn1")));
        fake.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
    }
    for n in 1..=8 {
        let id = format!("op_probe{n}");
        fake.when("exec", "foundry:probe", Reply::ok(running(&id)));
        fake.when("operation show", &id, Reply::ok(done(&id)));
        fake.when(
            "operation logs",
            &id,
            Reply::ok(format!("gone published\n{result}\n")),
        );
    }
    fake.when("exec", "foundry:end-turn", Reply::ok(running("op_end1")));
    for _ in 0..60 {
        fake.when("operation show", "op_end1", Reply::ok(done("op_end1")));
    }
    fake.on("stop", Reply::ok(r#"{"id":"wsp_1","status":"stopped"}"#));
    fake
}

/// P2c, "How a run maps" and "Testing": the first turn of a run on Vims is its body written by
/// `vims exec` with the bytes on standard input, then Claude Code launched with the factory's
/// model and effort and the line on standard input; its result is read from the file the
/// supervisor published. A turn's text that holds a word of 24 or more mixed letters and digits
/// and a pull request link reaches the stuck comment and the run's events with the word hidden
/// and the link whole, and the result line was read from the text as it came.
#[test]
fn a_turn_on_vims_is_launched_once_and_its_text_is_hidden_after_its_result_line_is_read() {
    isolated(
        module_path!(),
        "a_turn_on_vims_is_launched_once_and_its_text_is_hidden_after_its_result_line_is_read",
        || async {
            let text = format!(
                "I could not push with {WORD}; see https://github.com/acme/widgets/pull/9 for more.\nFACTORY-STOP: stuck"
            );
            let result = serde_json::json!({
                "type": "result", "subtype": "success", "is_error": false,
                "result": text, "session_id": "claude-sess-1"
            })
            .to_string();
            let h = issue_12_ready(Options {
                vims: Some(vims_with_a_turn(&result)),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                ..Options::default()
            })
            .await;
            h.reaches(12, "factory:stuck").await;
            let vims = h.vims.clone().unwrap();
            let run = "foundry:acme__widgets__12__1:build";
            let execs: Vec<_> = vims
                .calls()
                .into_iter()
                .filter(|c| c.command() == "exec")
                .collect();
            let with = |marker: &str| {
                execs
                    .iter()
                    .filter(|c| c.argv().iter().any(|arg| arg.contains(marker)))
                    .cloned()
                    .collect::<Vec<_>>()
            };
            // The body, then the turn: each once, under its key.
            let (body, turn) = (with("foundry:body"), with("foundry:turn"));
            assert_eq!(body.len(), 1, "{body:?}");
            assert_eq!(turn.len(), 1, "{turn:?}");
            assert_eq!(body[0].key(), Some(&format!("{run}:body:1:1")[..]));
            assert_eq!(turn[0].key(), Some(&format!("{run}:turn:1:1")[..]));
            let at = |key: Option<&str>| execs.iter().position(|c| c.key() == key).unwrap();
            assert!(at(body[0].key()) < at(turn[0].key()));
            // The body is on standard input, and the line too: neither is an argument.
            let body_text = String::from_utf8_lossy(body[0].stdin()).into_owned();
            assert!(
                body_text.contains("The GitHub token in this workspace is Vims's, for"),
                "{body_text}"
            );
            assert!(
                body[0]
                    .argv()
                    .iter()
                    .all(|arg| !arg.contains("launched this session"))
            );
            let line = String::from_utf8_lossy(turn[0].stdin()).into_owned();
            assert!(
                line.starts_with("/factory-build acme/widgets#12 /workspace/.foundry/")
                    && line.trim_end().ends_with("/body-1.md"),
                "{line}"
            );
            assert!(
                turn[0]
                    .argv()
                    .iter()
                    .all(|arg| !arg.contains("factory-build"))
            );
            let argv = turn[0].argv();
            assert!(argv.iter().any(|arg| arg == "--model"), "{argv:?}");
            assert!(argv.iter().any(|arg| arg == "--effort"), "{argv:?}");
            assert!(!argv.iter().any(|arg| arg == "--resume"), "{argv:?}");
            // The result line was read from the text as it came: the run is stuck on it.
            let comments = h.github.comments_on(12).join("\n");
            assert!(!comments.contains(WORD), "{comments}");
            assert!(
                comments.contains("https://github.com/acme/widgets/pull/9"),
                "{comments}"
            );
            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(!events.contains(WORD), "{events}");
            assert!(
                events.contains("https://github.com/acme/widgets/pull/9"),
                "{events}"
            );
            // Stuck: the turn is ended before the stop, the workspace is never started or removed
            // and no second turn is launched.
            let calls = vims.calls();
            assert!(
                calls
                    .iter()
                    .all(|c| !matches!(c.command(), "start" | "remove")),
                "{calls:?}"
            );
            assert_eq!(with("foundry:turn").len(), 1);
            // The turn's processes are ended once, before the workspace is stopped.
            let ends = with("foundry:end-turn");
            assert_eq!(ends.len(), 1, "{ends:?}");
            assert_eq!(ends[0].key(), Some(&format!("{run}:end-turn:1:1")[..]));
            let ended_at = calls.iter().position(|c| c.key() == ends[0].key()).unwrap();
            let stopped_at = calls.iter().position(|c| c.command() == "stop").unwrap();
            assert!(
                ended_at < stopped_at,
                "the end of the turn comes before the stop"
            );
        },
    );
}

/// The production wiring: a secret the coordinator's store holds is hidden in the body a run
/// writes into a Vims workspace, as the fleet hides it in the body it types.
#[test]
fn a_secret_the_coordinator_holds_is_hidden_in_the_body_written_to_a_vims_workspace() {
    isolated(
        module_path!(),
        "a_secret_the_coordinator_holds_is_hidden_in_the_body_written_to_a_vims_workspace",
        || async {
            const SECRET: &str = "Nobody is in the chat.";
            let h = issue_12_ready(Options {
                vims: Some(vims_with_a_turn("{}")),
                config: config(&["make deps"], &["test -f feature.txt"], 2),
                known_secrets: vec![SECRET.to_owned()],
                ..Options::default()
            })
            .await;
            let vims = h.vims.clone().unwrap();
            until(WAIT, "the body is written", || {
                vims.calls().iter().any(|c| {
                    c.command() == "exec" && c.argv().iter().any(|a| a.contains("foundry:body"))
                })
            })
            .await;
            let body = vims
                .calls()
                .into_iter()
                .find(|c| c.argv().iter().any(|a| a.contains("foundry:body")))
                .unwrap();
            let text = String::from_utf8_lossy(body.stdin()).into_owned();
            assert!(!text.contains(SECRET), "{text}");
            assert!(text.contains("***"), "{text}");
            assert!(text.contains("launched this session unattended"), "{text}");
            let record = lock(&h.fleet.daemons[0].store).host_runs(REPO).unwrap();
            assert!(
                !serde_json::to_string(&record).unwrap().contains(SECRET),
                "the record holds the secret"
            );
        },
    );
}

#[test]
fn an_outcome_that_stays_unknown_on_vims_makes_the_run_stuck_with_that_in_its_comment() {
    isolated(
        module_path!(),
        "an_outcome_that_stays_unknown_on_vims_makes_the_run_stuck_with_that_in_its_comment",
        || async {
            let (h, events) =
                stuck_on_provision(Reply::refused("NOT_FOUND", "no such operation")).await;
            assert!(events.contains("setup-failed"), "{events}");
            let comments = h.github.comments_on(12).join("\n");
            assert!(
                comments.contains("no longer knows the operation of the provision:1 step"),
                "{comments}"
            );
        },
    );
}

#[test]
fn a_failed_gate_is_sent_back_and_passes_on_the_retry_spending_one_of_gate_retries() {
    isolated(
        module_path!(),
        "a_failed_gate_is_sent_back_and_passes_on_the_retry_spending_one_of_gate_retries",
        || async {
            // One retry: a second failure would leave the run stuck.
            let h = Harness::start(Options {
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            h.github.pull(102, "fac/12-1", 12);
            h.script(
                12,
                r#"commit feature.txt 'the feature' 'add the feature'
git push -q origin HEAD
agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}'
agent '- wait_prompt'
commit fixed.txt 'fixed' 'make the gate pass'
git push -q origin HEAD
agent '- stop: {last_assistant_message: "Fixed the gate.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}
- wait_input'
"#,
            );
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            assert_eq!(
                named(&h, 12, "gate_sent_back").len(),
                1,
                "one failure sent back"
            );
            let gates: Vec<u64> = named(&h, 12, "gate_checkout")
                .iter()
                .map(|d| d["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(gates, vec![1, 2], "the first gate and one retry");
            assert!(
                named(&h, 12, "session_interrupted").is_empty(),
                "a live session is sent the failure, not resumed"
            );
            let sent = h.sent();
            let failures: Vec<_> = sent
                .iter()
                .filter(|m| m.line.starts_with("The factory gate failed"))
                .collect();
            assert_eq!(failures.len(), 1, "one failure sent back: {sent:?}");
            assert!(
                failures[0].text().contains("test -f fixed.txt"),
                "the failure names the command: {:?}",
                failures[0]
            );
            assert!(
                !failures[0].text().contains(CONFIG_DIFFERS),
                "the configs are the same: {:?}",
                failures[0]
            );
            assert!(!h.github.is_draft(102));
            gone(&h, "fac/12-1").await;
            h.no_unknown_calls();
        },
    );
}

async fn dead_build_session_when_the_gate_fails(
    exit_code: u32,
    gate_retries: u32,
    interruption_resumes: u32,
) -> Harness {
    let h = Harness::start(Options {
        config: config(&[], &["test -f fixed.txt"], gate_retries).replace(
            "interruption_resumes: 2",
            &format!("interruption_resumes: {interruption_resumes}"),
        ),
        ..Options::default()
    })
    .await;
    h.github.pull(102, "fac/12-1", 12);
    h.script(
        12,
        &format!(
            r#"commit feature.txt 'the feature' 'add the feature'
git push -q origin HEAD
agent '- hook: {{event: SessionStart}}
- wait_prompt
- stop: {{last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}}'
exit {exit_code}
"#
        ),
    );
    h.script(
        12,
        r#"commit fixed.txt 'fixed' 'make the gate pass'
git push -q origin HEAD
agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "Fixed the gate.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}
- wait_input'
"#,
    );
    h.ready(12, "Make the widgets faster");
    h
}

async fn a_failure_owed_to_an_ended_session_resumes_it_with_that_failure(exit_code: u32) {
    let h = dead_build_session_when_the_gate_fails(exit_code, 1, 2).await;

    h.reaches(12, "factory:pr-open").await;

    assert_eq!(
        named(&h, 12, "session_interrupted").len(),
        1,
        "the ended session is one interruption"
    );
    assert_eq!(named(&h, 12, "gate_sent_back").len(), 1);
    let sent_back = &named(&h, 12, "gate_sent_back")[0];
    assert_eq!(sent_back["attempt"], 1, "{sent_back}");
    assert_eq!(sent_back["run_ordinal"], 0, "{sent_back}");
    assert_eq!(h.workspaces_named("fac/12-1-r1").len(), 1, "one resume");
    let kinds: Vec<String> = h
        .events(12, 1)
        .into_iter()
        .map(|e| e.event)
        .filter(|e| {
            [
                "pr_opened",
                "session_interrupted",
                "session_launched",
                "gate_sent_back",
            ]
            .contains(&e.as_str())
        })
        .collect();
    let interrupted = kinds.iter().position(|k| k == "session_interrupted");
    let sent = kinds.iter().position(|k| k == "gate_sent_back");
    assert!(
        interrupted < sent,
        "the interruption is written before the failure is recorded as sent: {kinds:?}"
    );
    assert_eq!(
        kinds.last().map(String::as_str),
        Some("pr_opened"),
        "{kinds:?}"
    );
    let gates: Vec<u64> = named(&h, 12, "gate_checkout")
        .iter()
        .map(|d| d["attempt"].as_u64().unwrap())
        .collect();
    assert_eq!(
        gates,
        vec![1, 2],
        "the first gate and the resumed session's"
    );
    let sent = h.sent();
    assert!(
        sent.iter()
            .all(|m| !m.line.starts_with("The factory gate failed")),
        "the ended session was sent nothing: {sent:?}"
    );
    let resumed: Vec<_> = sent
        .iter()
        .filter(|m| m.line.starts_with("/factory-build "))
        .collect();
    assert_eq!(resumed.len(), 2, "the launch and the resume: {sent:?}");
    let body = resumed[1].body.clone().unwrap_or_default();
    assert!(
        body.contains(foundryd::factory::messages::GATE_FAILED_AFTER_END),
        "{body}"
    );
    assert!(
        body.contains(foundryd::factory::messages::END_WITH_DONE),
        "{body}"
    );
    assert!(body.contains("test -f fixed.txt"), "{body}");
    super::git(&h.origin, &["cat-file", "-e", "fac/12-1:fixed.txt"]);
    h.no_unknown_calls();
}

#[test]
fn a_gate_failure_owed_to_a_failed_session_resumes_it_with_that_failure() {
    isolated(
        module_path!(),
        "a_gate_failure_owed_to_a_failed_session_resumes_it_with_that_failure",
        || a_failure_owed_to_an_ended_session_resumes_it_with_that_failure(3),
    );
}

#[test]
fn a_gate_failure_owed_to_a_finished_session_resumes_it_with_that_failure() {
    isolated(
        module_path!(),
        "a_gate_failure_owed_to_a_finished_session_resumes_it_with_that_failure",
        || a_failure_owed_to_an_ended_session_resumes_it_with_that_failure(0),
    );
}

async fn a_failure_owed_to_an_ended_session_with_no_resume_left_is_stuck(
    exit_code: u32,
    what: &str,
) {
    let h = dead_build_session_when_the_gate_fails(exit_code, 1, 0).await;

    h.reaches(12, "factory:stuck").await;

    let reason = foundryd::factory::runs::resume::gate_failure_unsent(what, 1);
    let comments = h.github.comments_on(12).join("\n");
    assert!(comments.contains(&reason), "{reason}: {comments}");
    assert!(named(&h, 12, "session_interrupted").is_empty());
    assert!(named(&h, 12, "gate_sent_back").is_empty());
    assert!(h.workspaces_named("fac/12-1-r1").is_empty(), "no resume");
    let gates: Vec<u64> = named(&h, 12, "gate_checkout")
        .iter()
        .map(|d| d["attempt"].as_u64().unwrap())
        .collect();
    assert_eq!(gates, vec![1], "one gate");
    h.no_unknown_calls();
}

#[test]
fn a_gate_failure_owed_to_a_failed_session_with_no_interruption_resume_left_leaves_the_run_stuck() {
    isolated(
        module_path!(),
        "a_gate_failure_owed_to_a_failed_session_with_no_interruption_resume_left_leaves_the_run_stuck",
        || a_failure_owed_to_an_ended_session_with_no_resume_left_is_stuck(3, "failed"),
    );
}

#[test]
fn a_gate_failure_owed_to_a_finished_session_with_no_interruption_resume_left_leaves_the_run_stuck()
{
    isolated(
        module_path!(),
        "a_gate_failure_owed_to_a_finished_session_with_no_interruption_resume_left_leaves_the_run_stuck",
        || a_failure_owed_to_an_ended_session_with_no_resume_left_is_stuck(0, "finished"),
    );
}

#[test]
fn a_gate_that_fails_with_no_retry_left_after_the_session_failed_is_stuck_as_the_retries_are_used_up()
 {
    isolated(
        module_path!(),
        "a_gate_that_fails_with_no_retry_left_after_the_session_failed_is_stuck_as_the_retries_are_used_up",
        || async {
            let h = dead_build_session_when_the_gate_fails(3, 0, 2).await;

            h.reaches(12, "factory:stuck").await;

            let comments = h.github.comments_on(12).join("\n");
            assert!(comments.contains("the gate failed after"), "{comments}");
            assert!(comments.contains("test -f fixed.txt"), "{comments}");
            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(events.contains("gate-retries-used-up"), "{events}");
            assert!(named(&h, 12, "session_interrupted").is_empty());
            assert!(named(&h, 12, "gate_sent_back").is_empty());
            assert!(h.workspaces_named("fac/12-1-r1").is_empty(), "no resume");
            h.no_unknown_calls();
        },
    );
}

/// A turn's result file, as Claude Code writes it, whose final message is `text`.
pub(super) fn turn_result(text: &str) -> String {
    serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false,
        "result": text, "session_id": "claude-sess-1"
    })
    .to_string()
}

/// A Vims for the P2 test that sends a failed gate back, with the turns scripted as the other
/// Vims fleet tests script them: the build set up, turn 1 reporting pull request 102, gate 1's
/// command failing with `log` as its output, turn 2 after the failure was sent back reporting it
/// again, and gate 2 passing; then the build's turn ended and every workspace removed. Each reply
/// is scripted by the key of the call it answers, or by its operation, so none depends on the
/// order of the calls.
fn vims_gated(log: &str) -> std::sync::Arc<FakeVims> {
    vims_gated_with(log, None)
}

/// [`vims_gated`], with `grant1` as the answer to gate 1's grant when it is not the default.
fn vims_gated_with(log: &str, grant1: Option<Reply>) -> std::sync::Arc<FakeVims> {
    let fixed =
        turn_result("Fixed the gate.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102");
    vims_gated_reading(log, grant1, &format!("gone published\n{fixed}\n"))
}

/// [`vims_gated_with`], whose probes after the first read `later` as their logs.
fn vims_gated_reading(log: &str, grant1: Option<Reply>, later: &str) -> std::sync::Arc<FakeVims> {
    vims_gated_core(log, grant1, later, false)
}

fn vims_gated_core(
    log: &str,
    grant1: Option<Reply>,
    later: &str,
    hold_gate1: bool,
) -> std::sync::Arc<FakeVims> {
    let running = |id: &str| Reply::ok(format!(r#"{{"id":"{id}","status":"running"}}"#));
    let ended = |id: &str, code: i32| {
        Reply::ok(format!(
            r#"{{"id":"{id}","status":"succeeded","exitCode":{code}}}"#
        ))
    };
    let fake = std::sync::Arc::new(FakeVims::new());
    // Each answered as often as a pass may ask it.
    let often = |command: &str, needle: &str, reply: Reply| {
        for _ in 0..60 {
            fake.when(command, needle, reply.clone());
        }
    };
    // The sign-in and the conditions of P2c's "Claiming", read each pass.
    let (github, template, profile) = (real::github(&[("acme", LOGIN)]), template(), profile());
    for _ in 0..5000 {
        fake.on("github", Reply::ok(github.clone()));
        fake.on("templates show", Reply::ok(template.clone()));
        fake.on("profile show", Reply::ok(profile.clone()));
    }
    for _ in 0..10 {
        fake.on(
            "connection list",
            Reply::ok(r#"[{"id":"conn_gh","provider":"github"}]"#),
        );
        fake.on("pause", Reply::ok("{}"));
        fake.on("start", Reply::ok("{}"));
        fake.on("remove", Reply::ok("{}"));
    }
    for _ in 0..600 {
        fake.on("show", Reply::ok(r#"{"id":"wsp_1","status":"running"}"#));
    }
    // The build workspace, made open from the template and set up.
    let made = |workspace: &str, id: &str, done: bool| {
        Reply::ok(format!(
            r#"{{"id":"{id}","status":"{}","workspaceId":"{workspace}"}}"#,
            if done { "succeeded" } else { "running" }
        ))
    };
    fake.when("new", ":build:create:", made("wsp_1", "op_bnew", false));
    often("operation show", "op_bnew", made("wsp_1", "op_bnew", true));
    for step in ["fetch", "checkout"] {
        let op = format!("op_b_{step}");
        fake.when("exec", &format!(":build:{step}:"), running(&op));
        often("operation show", &op, ended(&op, 0));
    }
    // The turns: each body and launch once, each read by a probe once its supervisor has gone.
    for n in 1..=2 {
        let (body, turn) = (format!("op_body{n}"), format!("op_turn{n}"));
        fake.when("exec", "foundry:body", running(&body));
        often("operation show", &body, ended(&body, 0));
        fake.when("exec", "foundry:turn", running(&turn));
        often("operation show", &turn, ended(&turn, 0));
    }
    let opened = turn_result(
        "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102",
    );
    let opened = format!("gone published\n{opened}\n");
    for n in 1..=20 {
        let probe = format!("op_probe{n:03}");
        fake.when("exec", "foundry:probe", running(&probe));
        often("operation show", &probe, ended(&probe, 0));
        let logs = if n == 1 { opened.as_str() } else { later };
        often("operation logs", &probe, Reply::ok(logs));
    }
    fake.when("exec", "foundry:end-turn", running("op_end"));
    often("operation show", "op_end", ended("op_end", 0));
    // The gates: each a closed workspace of its own, granted, fetched, ungranted and checked
    // out; gate 1's command fails with `log`, gate 2's passes.
    for k in 1..=2 {
        let (workspace, new) = (format!("wsp_g{k}"), format!("op_g{k}new"));
        fake.when(
            "new",
            &format!(":g{k}:create:"),
            made(&workspace, &new, false),
        );
        often("operation show", &new, made(&workspace, &new, true));
        for (command, step) in [
            ("workspace turn-grant put", "grant"),
            ("workspace turn-grant rm", "ungrant"),
        ] {
            let reply = match (&grant1, k, step) {
                (Some(reply), 1, "grant") => reply.clone(),
                _ => Reply::ok("{}"),
            };
            fake.when(command, &format!(":g{k}:{step}:"), reply);
        }
        for step in ["fetch", "checkout", "gate:1"] {
            let op = format!("op_g{k}_{}", step.replace(':', ""));
            let code = i32::from(k == 1 && step == "gate:1");
            fake.when("exec", &format!(":g{k}:{step}:"), running(&op));
            if !(hold_gate1 && k == 1 && step == "gate:1") {
                often("operation show", &op, ended(&op, code));
            }
        }
    }
    often("operation logs", "op_g1_gate1", Reply::ok(log));
    fake
}

/// The P2 test that sends a failed gate back, run against the fake Vims host, with its turns
/// scripted as the other Vims fleet tests script them (P2c, "Testing"). Each gate is a fresh
/// workspace made with `--egress closed`, whose grant is gone before its checkout; the failed
/// gate's workspace has gone before the build workspace is woken for turn 2, and the second
/// gate round pauses the build again. The gate's log reaches the run's events and the failure
/// sent back with a long mixed word hidden and its pull request link whole.
#[test]
fn a_failed_gate_is_sent_back_and_passes_on_the_retry_spending_one_of_gate_retries_on_vims() {
    isolated(
        module_path!(),
        "a_failed_gate_is_sent_back_and_passes_on_the_retry_spending_one_of_gate_retries_on_vims",
        || async {
            let log = format!(
                "fixed.txt is missing; token {WORD} was read; see https://github.com/acme/widgets/pull/9 for more\n"
            );
            // One retry: a second failure would leave the run stuck.
            let h = Harness::start(Options {
                vims: Some(vims_gated(&log)),
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            // The branch the session pushes, as Vims's token would push it.
            git(&h.work, &["checkout", "-q", "-b", "fac/12-1"]);
            std::fs::write(h.work.join("feature.txt"), "the feature\n").unwrap();
            git(&h.work, &["add", "feature.txt"]);
            git(&h.work, &["commit", "-q", "-m", "add the feature"]);
            git(&h.work, &["push", "-q", "origin", "fac/12-1"]);
            let head = git(&h.work, &["rev-parse", "HEAD"]);
            h.github.pull(102, "fac/12-1", 12);
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            assert_eq!(
                named(&h, 12, "gate_sent_back").len(),
                1,
                "one failure sent back"
            );
            let gates: Vec<u64> = named(&h, 12, "gate_checkout")
                .iter()
                .map(|d| d["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(gates, vec![1, 2], "the first gate and one retry");
            assert!(
                named(&h, 12, "session_interrupted").is_empty(),
                "a live session is sent the failure, not resumed"
            );
            assert!(!h.github.is_draft(102));
            let vims = h.vims.clone().unwrap();
            let calls = vims.calls();
            let keyed = |key: &str| {
                calls
                    .iter()
                    .position(|c| c.key().is_some_and(|k| k.ends_with(key)))
                    .unwrap_or_else(|| panic!("no call keyed {key}: {calls:#?}"))
            };
            let run = "foundry:acme__widgets__12__1";
            // Each gate is a fresh workspace of its own, made closed from the round's gate key.
            let news: Vec<_> = calls.iter().filter(|c| c.command() == "new").collect();
            assert_eq!(news.len(), 3, "the build and two gates: {news:#?}");
            for k in 1..=2 {
                let gate = &calls[keyed(&format!("{run}:g{k}:create:1"))];
                assert_eq!(
                    gate.argv()[..5],
                    ["new", "golden:abc123", "--no-wait", "--egress", "closed"]
                );
                // Granted, fetched, the grant gone, then checked out at the head with no branch.
                let order = ["grant", "fetch", "ungrant", "checkout", "gate:1"]
                    .map(|step| keyed(&format!("{run}:g{k}:{step}:1")));
                assert!(order.is_sorted(), "gate {k}: {order:?}");
                let checkout = calls[order[3]].argv();
                assert!(
                    checkout
                        .last()
                        .unwrap()
                        .ends_with(&format!("switch --quiet --detach -- '{head}'")),
                    "{checkout:?}"
                );
                assert_eq!(
                    calls[order[4]].argv().last().map(String::as_str),
                    Some("test -f fixed.txt")
                );
            }
            // The build is paused for each gate round, and woken for the failure only once the
            // failed gate's workspace has gone.
            let (first_pause, removed, woken, second_pause) = (
                keyed(&format!("{run}:build:pause:1:1")),
                keyed(&format!("{run}:g1:remove:1")),
                keyed(&format!("{run}:build:start:1:1")),
                keyed(&format!("{run}:build:pause:2:1")),
            );
            assert!(first_pause < keyed(&format!("{run}:g1:create:1")));
            assert!(removed < woken, "the gate has gone before the wake");
            assert!(woken < keyed(&format!("{run}:build:turn:2:1")));
            assert!(woken < second_pause);
            assert!(second_pause < keyed(&format!("{run}:g2:create:1")));
            // The failure was sent back as turn 2, its body naming the command, with the gate's
            // log hidden and its link whole.
            let body = calls
                .iter()
                .find(|c| c.key().is_some_and(|k| k.ends_with(":build:body:2:1")))
                .unwrap();
            let body = String::from_utf8_lossy(body.stdin()).into_owned();
            assert!(body.contains("test -f fixed.txt"), "{body}");
            assert!(!body.contains(WORD), "{body}");
            assert!(
                body.contains("https://github.com/acme/widgets/pull/9"),
                "{body}"
            );
            assert!(!body.contains(CONFIG_DIFFERS), "{body}");
            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(!events.contains(WORD), "{events}");
            assert!(
                events.contains("https://github.com/acme/widgets/pull/9"),
                "{events}"
            );
            let comments = h.github.comments_on(12).join("\n");
            assert!(!comments.contains(WORD), "{comments}");
            // Every workspace of the run is removed, and none was a fleet workspace.
            until(WAIT, "every Vims workspace of the run is removed", || {
                lock(&h.fleet.daemons[0].store)
                    .host_runs(REPO)
                    .unwrap()
                    .iter()
                    .all(|held| {
                        let foundry_proto::factory::HostRunBody::Vims(vims) = &held.body;
                        vims.workspaces.is_empty()
                    })
            })
            .await;
            assert!(h.workspaces_named("fac/12-1").is_empty());
            h.no_unknown_calls();
        },
    );
}

/// Waits until no `host_run` record holds a gate workspace, then checks that gates 1 to `gates`
/// of run 12 were each removed under their own key, at their own Vims id.
async fn every_gate_removed(h: &Harness, gates: u32) {
    until(WAIT, "every gate workspace of the run is removed", || {
        lock(&h.fleet.daemons[0].store)
            .host_runs(REPO)
            .unwrap()
            .iter()
            .all(|held| {
                let foundry_proto::factory::HostRunBody::Vims(vims) = &held.body;
                vims.workspaces
                    .iter()
                    .all(|w| !matches!(w.role, foundry_proto::factory::WorkspaceRole::Gate(_)))
            })
    })
    .await;
    let calls = h.vims.clone().unwrap().calls();
    for k in 1..=gates {
        let key = format!("foundry:acme__widgets__12__1:g{k}:remove:1");
        let remove = calls
            .iter()
            .find(|c| c.key() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("no call keyed {key}: {calls:#?}"));
        assert_eq!(remove.argv()[1], format!("wsp_g{k}"));
    }
}

/// The Vims run whose gate fails with no retry to spend: the run is stuck. The gate's log reaches
/// the run's events with the long mixed word hidden and the pull request link whole. No P2 path
/// puts gate output in a comment, so the stuck comment says which command failed and holds
/// neither the word nor the log.
#[test]
fn a_gate_that_fails_with_no_retry_left_leaves_the_run_stuck_with_its_log_hidden_on_vims() {
    isolated(
        module_path!(),
        "a_gate_that_fails_with_no_retry_left_leaves_the_run_stuck_with_its_log_hidden_on_vims",
        || async {
            let log = format!(
                "fixed.txt is missing; token {WORD} was read; see https://github.com/acme/widgets/pull/9 for more\n"
            );
            let h = Harness::start(Options {
                vims: Some(vims_gated(&log)),
                config: config(&[], &["test -f fixed.txt"], 0),
                ..Options::default()
            })
            .await;
            git(&h.work, &["checkout", "-q", "-b", "fac/12-1"]);
            std::fs::write(h.work.join("feature.txt"), "the feature\n").unwrap();
            git(&h.work, &["add", "feature.txt"]);
            git(&h.work, &["commit", "-q", "-m", "add the feature"]);
            git(&h.work, &["push", "-q", "origin", "fac/12-1"]);
            h.github.pull(102, "fac/12-1", 12);
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:stuck").await;

            let comments = h.github.comments_on(12).join("\n");
            assert!(comments.contains("the gate failed after"), "{comments}");
            assert!(comments.contains("test -f fixed.txt"), "{comments}");
            assert!(!comments.contains(WORD), "{comments}");
            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(!events.contains(WORD), "{events}");
            assert!(
                events.contains("https://github.com/acme/widgets/pull/9"),
                "{events}"
            );
            // The gate's workspace, which ran the pull request's code, is removed though the run
            // is stuck.
            every_gate_removed(&h, 1).await;
            h.no_unknown_calls();
        },
    );
}

/// A gate whose grant Vims refuses could not run: the run records which Vims step failed and why,
/// tries again, and the second gate passes.
#[test]
fn a_vims_gate_that_could_not_run_records_the_step_that_failed_and_is_tried_again() {
    isolated(
        module_path!(),
        "a_vims_gate_that_could_not_run_records_the_step_that_failed_and_is_tried_again",
        || async {
            let h = Harness::start(Options {
                vims: Some(vims_gated_with(
                    "",
                    Some(Reply::refused("FORBIDDEN", "the grant is not allowed")),
                )),
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            git(&h.work, &["checkout", "-q", "-b", "fac/12-1"]);
            std::fs::write(h.work.join("feature.txt"), "the feature\n").unwrap();
            git(&h.work, &["add", "feature.txt"]);
            git(&h.work, &["commit", "-q", "-m", "add the feature"]);
            git(&h.work, &["push", "-q", "origin", "fac/12-1"]);
            h.github.pull(102, "fac/12-1", 12);
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            let events = serde_json::to_string(&h.events(12, 1)).unwrap();
            assert!(events.contains("gate-could-not-run"), "{events}");
            assert!(
                events.contains("the grant step of the g1 workspace"),
                "the reason names the step: {events}"
            );
            assert!(events.contains("FORBIDDEN"), "{events}");
            assert_eq!(named(&h, 12, "gate_sent_back").len(), 0);
            // Both gates' workspaces are removed: the one that could not run and the one that
            // passed.
            every_gate_removed(&h, 2).await;
            h.no_unknown_calls();
        },
    );
}

/// #631: a session whose gate sent a failure back, and which then fails during the turn that
/// failure started, before that turn is recorded, is an interruption: the run is resumed once,
/// and the turn from before the send-back is not read as its answer, so the pull request is not
/// reported again from it.
#[test]
fn a_session_that_fails_in_the_turn_after_a_send_back_is_resumed_not_read_as_done_again() {
    isolated(
        module_path!(),
        "a_session_that_fails_in_the_turn_after_a_send_back_is_resumed_not_read_as_done_again",
        || async {
            // One retry: a second failed gate would leave the run stuck.
            let h = Harness::start(Options {
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            h.github.pull(102, "fac/12-1", 12);
            // The build reports its pull request, takes the gate's failure and dies in that turn.
            h.script(
                12,
                r#"commit feature.txt 'the feature' 'add the feature'
git push -q origin HEAD
agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}'
agent '- wait_prompt'
exit 3
"#,
            );
            // The resume fixes the gate.
            h.script(
                12,
                r#"commit fixed.txt 'fixed' 'make the gate pass'
git push -q origin HEAD
agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "Fixed the gate.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}
- wait_input'
"#,
            );
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            assert_eq!(named(&h, 12, "gate_sent_back").len(), 1);
            assert_eq!(
                named(&h, 12, "session_interrupted").len(),
                1,
                "the failed turn is one interruption"
            );
            assert_eq!(h.workspaces_named("fac/12-1-r1").len(), 1, "one resume");
            // The pull request is reported by the first turn and by the resumed session: the
            // turn from before the send-back is not read again.
            let kinds: Vec<String> = h
                .events(12, 1)
                .into_iter()
                .map(|e| e.event)
                .filter(|e| {
                    ["pr_opened", "gate_sent_back", "session_interrupted"].contains(&e.as_str())
                })
                .collect();
            assert_eq!(
                kinds,
                [
                    "pr_opened",
                    "gate_sent_back",
                    "session_interrupted",
                    "pr_opened"
                ],
                "{kinds:?}"
            );
            let gates: Vec<u64> = named(&h, 12, "gate_checkout")
                .iter()
                .map(|d| d["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(
                gates,
                vec![1, 2],
                "the first gate and the resumed session's"
            );
            super::git(&h.origin, &["cat-file", "-e", "fac/12-1:fixed.txt"]);
            h.no_unknown_calls();
        },
    );
}

/// #631: a session that reports its pull request again in the turn the gate's failure started,
/// and fails after that turn ended, has that report read as it is today: no interruption.
#[test]
fn a_session_that_fails_after_reporting_in_the_turn_after_a_send_back_has_that_report_read() {
    isolated(
        module_path!(),
        "a_session_that_fails_after_reporting_in_the_turn_after_a_send_back_has_that_report_read",
        || async {
            let h = Harness::start(Options {
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            h.github.pull(102, "fac/12-1", 12);
            h.script(
                12,
                r#"commit feature.txt 'the feature' 'add the feature'
git push -q origin HEAD
agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}'
agent '- wait_prompt'
commit fixed.txt 'fixed' 'make the gate pass'
git push -q origin HEAD
agent '- stop: {last_assistant_message: "Fixed the gate.\nFACTORY-DONE: https://github.com/acme/widgets/pull/102"}'
exit 3
"#,
            );
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:pr-open").await;

            assert_eq!(named(&h, 12, "gate_sent_back").len(), 1);
            assert!(
                named(&h, 12, "session_interrupted").is_empty(),
                "a report read is no interruption"
            );
            assert!(h.workspaces_named("fac/12-1-r1").is_empty(), "no resume");
            assert_eq!(named(&h, 12, "pr_opened").len(), 2);
            let gates: Vec<u64> = named(&h, 12, "gate_checkout")
                .iter()
                .map(|d| d["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(gates, vec![1, 2], "the first gate and the retry");
            h.no_unknown_calls();
        },
    );
}

/// #631 on the fake Vims: the same case as the fleet's. Turn 1 reports pull request 102, the gate
/// fails on the branch and sends that back, and turn 2, which that send started, is lost: its
/// supervisor is gone and nothing is published. That is one interruption and a resume, and
/// turn 1's report is not read again.
#[test]
fn a_vims_session_that_fails_in_the_turn_after_a_send_back_is_resumed_not_read_as_done_again() {
    isolated(
        module_path!(),
        "a_vims_session_that_fails_in_the_turn_after_a_send_back_is_resumed_not_read_as_done_again",
        || async {
            // Turn 1 reports pull request 102 and gate 1 fails; every later probe finds turn 2
            // gone, with nothing published.
            let fake = vims_gated_reading("fixed.txt is missing\n", None, "gone none\n");
            let h = Harness::start(Options {
                vims: Some(fake),
                config: config(&[], &["test -f fixed.txt"], 1),
                ..Options::default()
            })
            .await;
            h.github.pull(102, "fac/12-1", 12);
            // The branch the session pushes, as Vims's token would push it.
            git(
                &h.work,
                &["checkout", "-q", "-B", "fac/12-1", "origin/main"],
            );
            std::fs::write(h.work.join("feature.txt"), "the feature").unwrap();
            git(&h.work, &["add", "--", "feature.txt"]);
            git(&h.work, &["commit", "-q", "-m", "add the feature"]);
            git(&h.work, &["push", "-q", "origin", "HEAD:fac/12-1"]);
            h.ready(12, "Make the widgets faster");

            until(WAIT, "the lost turn is an interruption", || {
                named(&h, 12, "session_interrupted").len() == 1
            })
            .await;
            // A few more passes: no second report and no second gate.
            let from = h.clock_now();
            until(WAIT, "the factory passes a while", || {
                h.clock_now() > from + Duration::from_secs(120)
            })
            .await;

            assert_eq!(named(&h, 12, "gate_sent_back").len(), 1);
            let gates: Vec<u64> = named(&h, 12, "gate_checkout")
                .iter()
                .map(|d| d["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(
                gates,
                vec![1],
                "one gate: turn 1's report is not gated again"
            );
            assert_eq!(named(&h, 12, "session_interrupted").len(), 1);
            let kinds: Vec<String> = h
                .events(12, 1)
                .into_iter()
                .map(|e| e.event)
                .filter(|e| {
                    ["pr_opened", "gate_sent_back", "session_interrupted"].contains(&e.as_str())
                })
                .collect();
            assert_eq!(
                kinds,
                ["pr_opened", "gate_sent_back", "session_interrupted"],
                "{kinds:?}"
            );
            let steps: Vec<String> = named(&h, 12, "step_changed")
                .iter()
                .filter_map(|d| d["step"].as_str().map(str::to_owned))
                .collect();
            assert!(
                steps.iter().any(|s| s.starts_with("resume")),
                "the resume has begun: {steps:?}"
            );
            h.no_unknown_calls();
        },
    );
}

async fn restart_with_vims(h: &mut Harness, i: usize) {
    let (data, home) = {
        let old = &mut h._machines[i];
        for server in old.servers.drain(..) {
            server.abort();
        }
        let data = std::mem::replace(&mut old.data, tempfile::tempdir().unwrap());
        let home = std::mem::replace(&mut old._home, tempfile::tempdir().unwrap());
        (data, home)
    };
    h.fleet.restart(i).await;
    let machine = super::Machine::start(
        &h.fleet.daemons[i],
        super::Held::new(true),
        &h.scripts,
        &h.marks,
        h.github.clone(),
        h.clock.clone(),
        h.sent.clone(),
        Some((data, home)),
        h.vims
            .clone()
            .map(|vims| vims as std::sync::Arc<dyn foundryd::factory::vims::Vims>),
    )
    .await;
    h._machines[i] = machine;
}

fn vims_resume_workspace(fake: &FakeVims) {
    let made = |id: &str, done: bool| {
        Reply::ok(format!(
            r#"{{"id":"{id}","status":"{}","workspaceId":"wsp_r1"}}"#,
            if done { "succeeded" } else { "running" }
        ))
    };
    fake.when("new", ":r1:create:", made("op_r1new", false));
    for _ in 0..60 {
        fake.when("operation show", "op_r1new", made("op_r1new", true));
    }
    for step in ["fetch", "checkout"] {
        let op = format!("op_r1_{step}");
        fake.when(
            "exec",
            &format!(":r1:{step}:"),
            Reply::ok(format!(r#"{{"id":"{op}","status":"running"}}"#)),
        );
        for _ in 0..60 {
            fake.when(
                "operation show",
                &op,
                Reply::ok(format!(
                    r#"{{"id":"{op}","status":"succeeded","exitCode":0}}"#
                )),
            );
        }
    }
}

async fn vims_gate_ends_failing_after_the_build_session_was_lost(
    interruption_resumes: u32,
) -> Harness {
    let fake = vims_gated_core("fixed.txt is missing\n", None, "gone none\n", true);
    vims_resume_workspace(&fake);
    let h = Harness::start(Options {
        vims: Some(fake.clone()),
        config: config(&[], &["test -f fixed.txt"], 1).replace(
            "interruption_resumes: 2",
            &format!("interruption_resumes: {interruption_resumes}"),
        ),
        ..Options::default()
    })
    .await;
    h.github.pull(102, "fac/12-1", 12);
    git(
        &h.work,
        &["checkout", "-q", "-B", "fac/12-1", "origin/main"],
    );
    std::fs::write(h.work.join("feature.txt"), "the feature").unwrap();
    git(&h.work, &["add", "--", "feature.txt"]);
    git(&h.work, &["commit", "-q", "-m", "add the feature"]);
    git(&h.work, &["push", "-q", "origin", "HEAD:fac/12-1"]);
    h.ready(12, "Make the widgets faster");
    let mut h = h;
    until(WAIT, "gate 1 is running on its workspace", || {
        named(&h, 12, "gate_checkout").len() == 1
    })
    .await;
    assert_eq!(named(&h, 12, "pr_opened").len(), 1);
    assert!(named(&h, 12, "gate_command").is_empty(), "gate 1 is held");
    restart_with_vims(&mut h, 0).await;
    let from = h.clock_now();
    until(WAIT, "the factory passes a while", || {
        h.clock_now() > from + Duration::from_secs(60)
    })
    .await;
    assert!(named(&h, 12, "gate_command").is_empty(), "gate 1 is held");
    for _ in 0..60 {
        fake.when(
            "operation show",
            "op_g1_gate1",
            Reply::ok(r#"{"id":"op_g1_gate1","status":"succeeded","exitCode":1}"#),
        );
    }
    h
}

#[test]
fn a_vims_gate_failure_owed_to_a_build_session_lost_after_its_report_resumes_it() {
    isolated(
        module_path!(),
        "a_vims_gate_failure_owed_to_a_build_session_lost_after_its_report_resumes_it",
        || async {
            let h = vims_gate_ends_failing_after_the_build_session_was_lost(2).await;

            until(WAIT, "the lost session is an interruption", || {
                named(&h, 12, "session_interrupted").len() == 1
            })
            .await;
            until(WAIT, "the failure is sent to the resumed session", || {
                named(&h, 12, "gate_sent_back").len() == 1
            })
            .await;

            let steps: Vec<String> = named(&h, 12, "step_changed")
                .iter()
                .filter_map(|d| d["step"].as_str().map(str::to_owned))
                .collect();
            assert!(
                steps.iter().any(|s| s == "gate-failing 1 command"),
                "the failure is settled: {steps:?}"
            );
            assert!(
                steps.iter().any(|s| s.starts_with("resume")),
                "the resume has begun: {steps:?}"
            );
            assert!(
                steps.iter().any(|s| s == "resume-machine 1 vims"),
                "the resume is placed at the Vims host: {steps:?}"
            );
            assert_eq!(named(&h, 12, "session_interrupted").len(), 1);
            let sent_back = named(&h, 12, "gate_sent_back");
            assert_eq!(
                sent_back.len(),
                1,
                "the failure goes to the resumed session"
            );
            assert_eq!(sent_back[0]["attempt"], 1, "{sent_back:?}");
            let gates: Vec<u64> = named(&h, 12, "gate_checkout")
                .iter()
                .map(|d| d["attempt"].as_u64().unwrap())
                .collect();
            assert_eq!(gates, vec![1], "only the first gate ran");
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_vims_gate_failure_owed_to_a_build_session_lost_after_its_report_with_no_resume_left_is_stuck()
{
    isolated(
        module_path!(),
        "a_vims_gate_failure_owed_to_a_build_session_lost_after_its_report_with_no_resume_left_is_stuck",
        || async {
            let h = vims_gate_ends_failing_after_the_build_session_was_lost(0).await;

            h.reaches(12, "factory:stuck").await;

            let reason = foundryd::factory::runs::resume::gate_failure_unsent("failed", 1);
            let comments = h.github.comments_on(12).join("\n");
            assert!(comments.contains(&reason), "{reason}: {comments}");
            assert!(named(&h, 12, "session_interrupted").is_empty());
            assert!(named(&h, 12, "gate_sent_back").is_empty());
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_session_that_needs_info_posts_its_questions_and_ends_the_run() {
    isolated(
        module_path!(),
        "a_session_that_needs_info_posts_its_questions_and_ends_the_run",
        || async {
            let h = Harness::start(Options::default()).await;
            h.script(
                12,
                r#"agent '- hook: {event: SessionStart}
- wait_prompt
- stop: {last_assistant_message: "1. Which widgets should be faster?\n2. How much faster?\nFACTORY-STOP: needs-info"}
- wait_input'
"#,
            );
            h.ready(12, "Make the widgets faster");

            h.reaches(12, "factory:needs-info").await;

            let comments = h.github.comments_on(12);
            let asked = comments
                .iter()
                .find(|c| c.contains("Which widgets should be faster?"))
                .unwrap_or_else(|| panic!("the questions are posted: {comments:?}"));
            assert!(asked.contains("How much faster?"), "{asked}");
            assert_eq!(named(&h, 12, "questions_posted").len(), 1);
            gone(&h, "fac/12-1").await;
            until(WAIT, "the run ends", || {
                named(&h, 12, "finished").len() == 1
            })
            .await;
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_feedback_round_waits_in_pr_open_while_every_run_slot_is_held_then_starts() {
    isolated(
        module_path!(),
        "a_feedback_round_waits_in_pr_open_while_every_run_slot_is_held_then_starts",
        || async {
            let h = Harness::start(Options {
                max_runs: 1,
                ..Options::default()
            })
            .await;
            h.github.pull(101, "fac/12-1", 12);
            h.script(12, &builds_and_opens(101));
            h.ready(12, "Make the widgets faster");
            h.reaches(12, "factory:pr-open").await;

            // Issue 13 takes the one run slot and keeps it until the test lets it go.
            h.github.pull(103, "fac/13-1", 13);
            h.script(
                13,
                    r#"agent '- hook: {event: SessionStart}
- wait_prompt'
while [ ! -e "$MARKS/release-13" ]; do sleep 0.1; done
commit feature.txt 'the other feature' 'add the other feature'
git push -q origin HEAD
agent '- stop: {last_assistant_message: "Opened the pull request.\nFACTORY-DONE: https://github.com/acme/widgets/pull/103"}
- wait_input'
"#,
            );
            h.ready(13, "Make the widgets lighter");
            h.reaches(13, "factory:building").await;

            // GitHub's times are to the second: the comment comes after the run's last read.
            h.script(
                12,
                &format!(
                    "commit blue.txt 'blue' 'make them blue'\ngit push -q origin HEAD\n{}",
                    opens(101)
                ),
            );
            tokio::time::sleep(Duration::from_millis(1100)).await;
            h.github
                .comment_as(101, INSTRUCTOR, "Please also make them blue.");

            // Many feedback reads go by, on the clock the factory reads, and the round waits.
            let start = h.clock_now();
            until(WAIT, "ten feedback periods pass", || {
                h.clock_now() - start > Duration::from_secs(100)
            })
            .await;
            assert_eq!(
                h.state(12),
                BTreeSet::from(["factory:pr-open".to_owned()]),
                "the round waits in pr-open"
            );
            assert!(
                h.workspaces_named("fac/12-1-f1").is_empty(),
                "no round workspace while the slot is held"
            );
            assert_eq!(h.state(13), BTreeSet::from(["factory:building".to_owned()]));
            // It read the comment, and has a round to start once a slot frees.
            assert!(
                named(&h, 12, "step_changed").iter().any(|d| {
                    let step = d["step"].as_str().unwrap_or_default();
                    step.starts_with("feedback-read ") && step.ends_with(" found")
                }),
                "the round found the feedback and waits"
            );

            std::fs::write(h.marks.join("release-13"), "").unwrap();
            h.reaches(13, "factory:pr-open").await;
            h.made("fac/12-1-f1").await;
            h.reaches(12, "factory:pr-open").await;
            // The round's commit is on the pull request's branch.
            super::git(&h.origin, &["cat-file", "-e", "fac/12-1:blue.txt"]);
            gone(&h, "fac/12-1-f1").await;
            let feedback = h
                .sent()
                .into_iter()
                .find(|m| m.text().contains("Please also make them blue."));
            assert!(feedback.is_some(), "the round's session got the comment");
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_feedback_round_on_the_machine_that_built_the_run_starts_from_origins_branch() {
    isolated(
        module_path!(),
        "a_feedback_round_on_the_machine_that_built_the_run_starts_from_origins_branch",
        || async {
            // Only machine 1 can build, so the round runs where the build ran.
            let h = Harness::start(Options {
                builders: vec![1],
                ..Options::default()
            })
            .await;
            h.github.pull(101, "fac/12-1", 12);
            h.script(12, &builds_and_opens(101));
            h.ready(12, "Make the widgets faster");
            h.reaches(12, "factory:pr-open").await;
            gone(&h, "fac/12-1").await;

            // A person pushes to the pull request's branch, then asks for more.
            let pushed = h.push_to("fac/12-1", "person.txt", "a person's change\n");
            h.script(
                12,
                &format!(
                    "git rev-parse HEAD > \"$MARKS/round-head\"\ncommit blue.txt 'blue' 'make them blue'\ngit push -q origin HEAD\n{}",
                    opens(101)
                ),
            );
            tokio::time::sleep(Duration::from_millis(1100)).await;
            h.github
                .comment_as(101, INSTRUCTOR, "Please also make them blue.");

            let round = h.made("fac/12-1-f1").await;
            h.reaches(12, "factory:pr-open").await;
            assert_eq!(
                round.owner, h.fleet.daemons[1].id,
                "the round runs on the builder"
            );
            assert_eq!(h.owner_of("fac/12-1"), Some(h.fleet.daemons[1].id));
            let head = std::fs::read_to_string(h.marks.join("round-head")).unwrap();
            assert_eq!(head.trim(), pushed, "the round starts at origin's branch");
            gone(&h, "fac/12-1-f1").await;
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_pull_request_that_changes_provision_and_gate_is_gated_with_the_default_branchs_commands() {
    isolated(
        module_path!(),
        "a_pull_request_that_changes_provision_and_gate_is_gated_with_the_default_branchs_commands",
        || async {
            let h = Harness::start(Options {
                config: config(
                    &["git symbolic-ref -q HEAD || echo detached >> {marks}/main-provision"],
                    &["touch {marks}/main-gate", "exit 1"],
                    1,
                ),
                ..Options::default()
            })
            .await;
            let changed = config(
                &["touch {marks}/branch-provision"],
                &["touch {marks}/branch-gate"],
                1,
            )
            .replace("{marks}", &h.marks.display().to_string());
            h.github.pull(101, "fac/12-1", 12);
            h.script(
                12,
                &format!(
                    "commit .dw/config.yml '{changed}' 'gate with something easier'\ngit push -q origin HEAD\n{}",
                    opens(101)
                ),
            );
            h.ready(12, "Make the widgets faster");

            let failure = || {
                h.sent()
                    .into_iter()
                    .find(|m| m.line.starts_with("The factory gate failed"))
            };
            until(WAIT, "the gate failure is sent back", || {
                failure().is_some()
            })
            .await;

            let failure = failure().unwrap();
            assert!(failure.text().contains(CONFIG_DIFFERS), "{failure:?}");
            assert!(failure.text().contains("exit 1"), "{failure:?}");
            // The build's own setup runs main's provision too; only a gate is on no branch.
            let provisioned = std::fs::read_to_string(h.marks.join("main-provision")).unwrap();
            assert!(
                provisioned.contains("detached"),
                "main's provision ran in the gate"
            );
            assert!(h.marks.join("main-gate").exists(), "main's gate ran");
            assert!(
                !h.marks.join("branch-provision").exists(),
                "the branch's did not"
            );
            assert!(
                !h.marks.join("branch-gate").exists(),
                "the branch's did not"
            );
            h.no_unknown_calls();
        },
    );
}

#[test]
fn a_gate_terminal_holds_no_token_and_its_git_gets_none_from_the_machines_helper() {
    isolated(
        module_path!(),
        "a_gate_terminal_holds_no_token_and_its_git_gets_none_from_the_machines_helper",
        || async {
            let h = Harness::start(Options {
                config: config(
                    &[],
                    &[
                        "env > {marks}/gate-env",
                        "printf 'protocol=https\\nhost=github.com\\n\\n' | git credential fill > {marks}/gate-credential 2>&1 || true",
                    ],
                    1,
                ),
                ..Options::default()
            })
            .await;
            // The helper is set for the machine: git outside a terminal gets its password.
            let mut fill = Command::new("git")
                .args(["credential", "fill"])
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            {
                use std::io::Write as _;
                let mut stdin = fill.stdin.take().unwrap();
                stdin
                    .write_all(b"protocol=https\nhost=github.com\n\n")
                    .unwrap();
            }
            let filled = fill.wait_with_output().unwrap();
            assert!(
                String::from_utf8_lossy(&filled.stdout).contains(HELPER_SECRET),
                "the machine's helper answers outside a terminal"
            );

            h.github.pull(101, "fac/12-1", 12);
            h.script(12, &builds_and_opens(101));
            h.ready(12, "Make the widgets faster");
            h.reaches(12, "factory:pr-open").await;

            let env = std::fs::read_to_string(h.marks.join("gate-env")).unwrap();
            assert!(
                !env.contains(TOKEN),
                "the gate's environment holds the token"
            );
            assert!(!env.contains(HELPER_SECRET));
            assert!(
                env.lines()
                    .all(|line| !line.starts_with("GH_TOKEN=") || line == "GH_TOKEN="),
                "{env}"
            );
            let credential = std::fs::read_to_string(h.marks.join("gate-credential")).unwrap();
            assert!(!credential.contains(HELPER_SECRET), "{credential}");
            assert!(!credential.contains(TOKEN), "{credential}");
            assert!(
                !credential.contains("password="),
                "the gate's git got a password: {credential}"
            );
            assert!(
                credential.contains("terminal prompts disabled")
                    || credential.contains("could not read Username"),
                "the gate's git ran and was refused: {credential}"
            );
            h.no_unknown_calls();
        },
    );
}
