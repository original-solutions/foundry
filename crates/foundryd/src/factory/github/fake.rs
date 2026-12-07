//! A tracker in memory, for tests.
//!
//! [`FakeTracker`] answers each `gh` call from a script, as the runner's tests script `gh`:
//! [`FakeTracker::on`] answers a call with exactly the arguments given, and
//! [`FakeTracker::then`] answers, in order, the calls no script for their arguments answers.
//! Its answers go through [`finish`], so a scripted failure reads as the real `gh`'s would. A
//! call nothing answers fails as a `gh` that could not start. Every call is recorded, in order,
//! and a label write it answers well is counted for its repo, as the `gh` seam counts it.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, PoisonError};

use super::gh::{Answer, command_text, finish, label_write_of};
use super::{TextCheck, Tracker, TrackerError};

/// A tracker that answers from a script and records every call.
#[derive(Debug, Default)]
pub struct FakeTracker {
    script: Mutex<Script>,
}

#[derive(Debug, Default)]
struct Script {
    /// Answers for exact argument lists, each answered in order.
    by_args: Vec<(Vec<String>, VecDeque<Answer>)>,
    /// Answers for any call no `by_args` entry answers, in order.
    next: VecDeque<Answer>,
    calls: Vec<Vec<String>>,
    /// The label writes answered well, by repo, as the `gh` seam counts them.
    label_writes: BTreeMap<String, u64>,
}

impl FakeTracker {
    /// A tracker with nothing scripted.
    pub fn new() -> Self {
        Self::default()
    }

    /// A tracker that answers the calls in order with `answers`, whatever their arguments.
    pub fn answering(answers: impl IntoIterator<Item = Answer>) -> Self {
        let fake = Self::new();
        for answer in answers {
            fake.then(answer);
        }
        fake
    }

    /// Answers the next call with exactly `args` with `answer`. Several answers for the same
    /// arguments answer their calls in the order they were scripted.
    pub fn on<I, S>(&self, args: I, answer: Answer) -> &Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let args: Vec<String> = args.into_iter().map(Into::into).collect();
        let mut script = self.lock();
        match script.by_args.iter_mut().find(|(known, _)| *known == args) {
            Some((_, answers)) => answers.push_back(answer),
            None => script.by_args.push((args, VecDeque::from([answer]))),
        }
        self
    }

    /// Answers the next call that no script for its arguments answers with `answer`.
    pub fn then(&self, answer: Answer) -> &Self {
        self.lock().next.push_back(answer);
        self
    }

    /// Every call so far, in order.
    pub fn calls(&self) -> Vec<Vec<String>> {
        self.lock().calls.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Tracker for FakeTracker {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let answer = {
            let mut script = self.lock();
            script.calls.push(args.to_vec());
            let scripted = script
                .by_args
                .iter_mut()
                .find(|(known, answers)| known.as_slice() == args && !answers.is_empty())
                .and_then(|(_, answers)| answers.pop_front());
            scripted.or_else(|| script.next.pop_front())
        };
        let answer = answer.unwrap_or_else(|| {
            Answer::NotStarted(format!("no answer scripted for `{}`", command_text(args)))
        });
        let finished = finish(args, answer);
        if finished.is_ok()
            && let Some(repo) = label_write_of(args)
        {
            *self.lock().label_writes.entry(repo.to_owned()).or_insert(0) += 1;
        }
        finished
    }

    fn label_writes(&self, repo: &str) -> u64 {
        self.lock().label_writes.get(repo).copied().unwrap_or(0)
    }
}

/// The tip [`TextChecked`] gives the default branch, `main`.
pub const CONFIG_TIP: &str = "0123456789abcdef0123456789abcdef01234567";

/// A [`FakeTracker`] for the reads a retry makes beside its `gh` calls: the repo's config at the
/// tip of its default branch (`main` at [`CONFIG_TIP`]) reads as `config` (`None`: there is no
/// file), and the text check answers `check`, keeping each check's `since` and instructors.
/// [`TextChecked::failing_check`] and [`TextChecked::failing_tip`] make those reads fail
/// instead. Every other call goes to `fake`.
#[derive(Debug)]
pub struct TextChecked {
    pub fake: FakeTracker,
    config: Option<String>,
    check: Result<TextCheck, TrackerError>,
    tip: Result<String, TrackerError>,
    checked: Mutex<Vec<(String, Vec<String>)>>,
}

impl TextChecked {
    pub fn new(fake: FakeTracker, config: Option<&str>, check: TextCheck) -> Self {
        Self {
            fake,
            config: config.map(str::to_owned),
            check: Ok(check),
            tip: Ok(CONFIG_TIP.into()),
            checked: Mutex::default(),
        }
    }

    /// The same, with every text check failing with `error`.
    pub fn failing_check(mut self, error: TrackerError) -> Self {
        self.check = Err(error);
        self
    }

    /// The same, with the read of the default branch's tip, before the config, failing with
    /// `error`.
    pub fn failing_tip(mut self, error: TrackerError) -> Self {
        self.tip = Err(error);
        self
    }

    /// Each text check's `since` and instructors, in order.
    pub fn checked(&self) -> Vec<(String, Vec<String>)> {
        self.checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Tracker for TextChecked {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        self.fake.gh(args)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        self.fake.label_writes(repo)
    }

    fn default_branch(&self, _: &str) -> Result<String, TrackerError> {
        Ok("main".into())
    }

    fn branch_tip(&self, _: &str, branch: &str) -> Result<String, TrackerError> {
        assert_eq!(branch, "main");
        self.tip.clone()
    }

    fn file_at(&self, _: &str, path: &str, sha: &str) -> Result<String, TrackerError> {
        assert_eq!((path, sha), (".dw/config.yml", CONFIG_TIP));
        self.config.clone().ok_or(TrackerError::NotFound {
            command: "gh api".into(),
            status: 1,
            stderr: "HTTP 404: Not Found".into(),
        })
    }

    fn text_check(
        &self,
        _: &str,
        _: u64,
        since: &str,
        instructors: &[String],
        _: Option<&str>,
    ) -> Result<TextCheck, TrackerError> {
        self.checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((since.to_owned(), instructors.to_vec()));
        self.check.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::github::OtherKind;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn a_call_is_answered_by_the_script_for_its_arguments() {
        let fake = FakeTracker::new();
        fake.on(["api", "user"], Answer::ok("{\"login\":\"rawphp\"}"))
            .on(["api", "repos/o/r"], Answer::ok("{}"));
        assert_eq!(fake.gh(&args(&["api", "repos/o/r"])).unwrap(), "{}");
        assert_eq!(
            fake.gh(&args(&["api", "user"])).unwrap(),
            "{\"login\":\"rawphp\"}"
        );
    }

    #[test]
    fn answers_for_the_same_arguments_come_in_the_order_scripted() {
        let fake = FakeTracker::new();
        fake.on(["api", "user"], Answer::ok("one"))
            .on(["api", "user"], Answer::ok("two"));
        assert_eq!(fake.gh(&args(&["api", "user"])).unwrap(), "one");
        assert_eq!(fake.gh(&args(&["api", "user"])).unwrap(), "two");
    }

    #[test]
    fn a_call_no_script_answers_takes_the_next_answer_in_order() {
        let fake = FakeTracker::answering([Answer::ok("first"), Answer::ok("second")]);
        fake.on(["api", "user"], Answer::ok("by args"));
        assert_eq!(fake.gh(&args(&["issue", "list"])).unwrap(), "first");
        assert_eq!(fake.gh(&args(&["api", "user"])).unwrap(), "by args");
        assert_eq!(fake.gh(&args(&["api", "user"])).unwrap(), "second");
    }

    #[test]
    fn a_call_nothing_answers_is_a_gh_that_could_not_start() {
        let fake = FakeTracker::new();
        assert_eq!(
            fake.gh(&args(&["api", "user"])).unwrap_err(),
            TrackerError::Other {
                kind: OtherKind::NotStarted,
                message: "cannot start `gh api user`: no answer scripted for `gh api user`".into()
            }
        );
    }

    #[test]
    fn a_scripted_failure_reads_as_the_real_ghs_would() {
        let fake = FakeTracker::answering([
            Answer::fail(1, "gh: Too Many Requests (HTTP 429)"),
            Answer::TimedOut,
            Answer::fail(1, "HTTP 404: Not Found"),
        ]);
        let call = args(&["api", "user"]);
        assert!(matches!(
            fake.gh(&call).unwrap_err(),
            TrackerError::RateLimited { .. }
        ));
        assert!(matches!(
            fake.gh(&call).unwrap_err(),
            TrackerError::Timeout { seconds: 30, .. }
        ));
        assert!(matches!(
            fake.gh(&call).unwrap_err(),
            TrackerError::NotFound { .. }
        ));
    }

    #[test]
    fn every_call_is_recorded_in_order() {
        let fake = FakeTracker::answering([Answer::ok(""), Answer::ok("")]);
        fake.gh(&args(&["issue", "list"])).unwrap();
        fake.gh(&args(&["api", "user"])).unwrap();
        let _ = fake.gh(&args(&["unanswered"]));
        assert_eq!(
            fake.calls(),
            vec![
                args(&["issue", "list"]),
                args(&["api", "user"]),
                args(&["unanswered"])
            ]
        );
    }

    #[test]
    fn a_fake_is_a_tracker_other_tasks_can_share() {
        let fake = std::sync::Arc::new(FakeTracker::new());
        let tracker: std::sync::Arc<dyn Tracker> = fake.clone();
        fake.then(Answer::ok("shared"));
        assert_eq!(tracker.gh(&args(&["api", "user"])).unwrap(), "shared");
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn a_label_write_that_succeeded_is_counted_for_its_repo_as_the_seam_counts_it() {
        let edit = args(&["issue", "edit", "5", "--repo", "o/r", "--add-label", "x"]);
        let fake =
            FakeTracker::answering([Answer::ok(""), Answer::ok(""), Answer::fail(1, "HTTP 422")]);
        fake.gh(&edit).unwrap();
        fake.gh(&args(&[
            "issue", "comment", "5", "--repo", "o/r", "--body", "x",
        ]))
        .unwrap();
        fake.gh(&edit).unwrap_err();
        assert_eq!(fake.label_writes("o/r"), 1);
        assert_eq!(fake.label_writes("o/s"), 0);
    }

    #[test]
    fn a_hiding_tracker_reads_the_label_writes_of_the_tracker_it_wraps() {
        let fake = std::sync::Arc::new(FakeTracker::answering([Answer::ok("")]));
        let hiding = crate::factory::github::Hiding::new(
            fake.clone(),
            std::sync::Arc::new(|text: &str| text.to_string()),
        );
        fake.gh(&args(&["issue", "close", "5", "--repo", "o/r"]))
            .unwrap();
        assert_eq!(hiding.label_writes("o/r"), 1);
    }
}

#[cfg(test)]
mod fake_tracker_as_gh {
    use std::sync::Arc;

    use super::FakeTracker;
    use crate::factory::github::{Answer, Gh, Hiding, Tracker};

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn a_fake_tracker_is_the_raw_gh_seam() {
        let fake = FakeTracker::answering([Answer::ok("raw")]);
        let gh: &dyn Gh = &fake;
        assert_eq!(gh.gh(&args(&["api", "user"])).unwrap(), "raw");
        assert_eq!(fake.calls(), vec![args(&["api", "user"])]);
    }

    #[test]
    fn a_fake_tracker_reads_typed_through_the_gh_it_scripts() {
        let fake = FakeTracker::new();
        fake.on(
            ["api", "repos/o/r"],
            Answer::ok("{\"default_branch\":\"trunk\"}"),
        );
        let tracker: &dyn Tracker = &fake;
        assert_eq!(tracker.default_branch("o/r").unwrap(), "trunk");
    }

    #[test]
    fn a_hiding_tracker_forwards_typed_reads_to_the_tracker_it_wraps() {
        let fake = Arc::new(FakeTracker::new());
        fake.on(
            ["api", "repos/o/r"],
            Answer::ok("{\"default_branch\":\"trunk\"}"),
        );
        let hiding = Hiding::new(fake.clone(), Arc::new(|text: &str| text.to_string()));
        assert_eq!(hiding.default_branch("o/r").unwrap(), "trunk");
        assert_eq!(fake.calls(), vec![args(&["api", "repos/o/r"])]);
    }
}

#[cfg(test)]
mod fake_github {
    use std::sync::Arc;
    use std::time::Duration;

    use foundry_proto::factory::{RunId, TurnMode};
    use foundry_proto::ids::MachineId;

    use super::{FakeGitHub, FakeIssue, FakePull, Op};
    use crate::factory::github::{
        Activity, Blocker, ChangedFile, CheckState, CheckStatus, Claim, Commenting,
        FactoryIdentity, Feedback, FeedbackKind, Hiding, MARKER, OtherKind, Retried, STATUS_MARKER,
        Tracker, TrackerError, newest_claim,
    };
    use crate::factory::lifecycle::State;
    use crate::factory::lifecycle::approval::{Approval, Refusal, TextCheck};
    use crate::factory::worker::Target;

    const REPO: &str = "o/r";
    const LOGIN: &str = "foundry-bot";
    const TIP: &str = "0123456789abcdef0123456789abcdef01234567";
    const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";

    fn identity() -> FactoryIdentity {
        FactoryIdentity {
            logins: vec![LOGIN.into()],
            bot: None,
        }
    }

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new(LOGIN);
        hub.add_repo(REPO, "main");
        hub
    }

    fn labelled(title: &str, labels: &[&str]) -> FakeIssue {
        FakeIssue {
            title: title.into(),
            labels: labels.iter().map(|label| label.to_string()).collect(),
            ..FakeIssue::default()
        }
    }

    fn failed(message: &str) -> TrackerError {
        TrackerError::Other {
            kind: OtherKind::Failed,
            message: message.into(),
        }
    }

    fn is_not_found(error: &TrackerError) -> bool {
        matches!(error, TrackerError::NotFound { .. })
    }

    fn instructors() -> Vec<String> {
        vec!["alice".into()]
    }

    #[test]
    fn a_repo_answers_its_default_branch_its_tips_and_its_files() {
        let hub = hub();
        hub.set_tip(REPO, "main", TIP);
        hub.put_file(REPO, ".dw/config.yml", TIP, "factory: {}\n");
        assert_eq!(hub.default_branch(REPO).unwrap(), "main");
        assert_eq!(hub.branch_tip(REPO, "main").unwrap(), TIP);
        assert_eq!(
            hub.file_at(REPO, ".dw/config.yml", TIP).unwrap(),
            "factory: {}\n"
        );
        assert!(is_not_found(&hub.branch_tip(REPO, "other").unwrap_err()));
        assert!(is_not_found(
            &hub.file_at(REPO, ".dw/config.yml", HEAD).unwrap_err()
        ));
        assert!(is_not_found(&hub.default_branch("o/none").unwrap_err()));
    }

    #[test]
    fn issues_are_listed_by_their_state_label_and_read_whole() {
        let hub = hub();
        hub.put_issue(REPO, 1, labelled("ready one", &["factory:ready", "bug"]));
        hub.put_issue(REPO, 2, labelled("building", &["factory:building"]));
        hub.put_issue(REPO, 3, labelled("plain", &["bug"]));
        hub.put_issue(
            REPO,
            4,
            FakeIssue {
                closed: true,
                ..labelled("closed", &["factory:ready"])
            },
        );
        let ready = hub.list_issues(REPO, State::Ready).unwrap();
        assert_eq!(
            ready.items.iter().map(|i| i.number).collect::<Vec<_>>(),
            [1]
        );
        assert!(!ready.cut);
        let snapshot = hub.snapshot(REPO, Duration::from_secs(9)).unwrap();
        assert_eq!(snapshot.read_at, Duration::from_secs(9));
        assert_eq!(
            snapshot.issues.iter().map(|i| i.number).collect::<Vec<_>>(),
            [1, 2]
        );
        let one = hub.issue(REPO, 1).unwrap();
        assert_eq!(one.title, "ready one");
        assert_eq!(one.state, Some(State::Ready));
        assert!(!one.closed);
        assert!(is_not_found(&hub.issue(REPO, 99).unwrap_err()));
        let labels = hub.issue_labels(REPO, &[2, 4, 99]).unwrap();
        assert_eq!(labels.keys().copied().collect::<Vec<_>>(), [2, 4]);
        assert!(labels[&4].closed);
        assert_eq!(labels[&2].labels, ["factory:building"]);
    }

    #[test]
    fn set_state_moves_the_factory_label_and_counts_one_label_write() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &["factory:ready", "bug"]));
        hub.set_state(REPO, 6, State::Building).unwrap();
        assert_eq!(
            hub.issue(REPO, 6).unwrap().labels,
            ["bug", "factory:building"]
        );
        assert_eq!(hub.label_writes(REPO), 1);
        hub.set_state(REPO, 6, State::Building).unwrap();
        assert_eq!(hub.label_writes(REPO), 1);
        let snapshot = hub.snapshot(REPO, Duration::ZERO).unwrap();
        assert_eq!(snapshot.label_writes, 1);
    }

    #[test]
    fn a_stuck_issue_is_retried_only_when_its_text_is_as_approved() {
        let hub = hub();
        hub.set_tip(REPO, "main", TIP);
        hub.put_file(
            REPO,
            ".dw/config.yml",
            TIP,
            "factory:\n  instructors: [alice]\n  gate: [\"true\"]\n",
        );
        hub.put_issue(REPO, 1, labelled("stuck", &["factory:stuck"]));
        hub.put_issue(REPO, 2, labelled("ready", &["factory:ready"]));
        hub.put_issue(
            REPO,
            3,
            FakeIssue {
                text_check: TextCheck::Changed,
                ..labelled("edited", &["factory:stuck"])
            },
        );
        assert_eq!(
            hub.retry_stuck(REPO, 1, "2026-01-01T00:00:00Z").unwrap(),
            Retried::Ready
        );
        assert_eq!(hub.issue(REPO, 1).unwrap().state, Some(State::Ready));
        assert_eq!(
            hub.retry_stuck(REPO, 2, "2026-01-01T00:00:00Z").unwrap(),
            Retried::NotStuck
        );
        assert_eq!(
            hub.retry_stuck(REPO, 3, "2026-01-01T00:00:00Z").unwrap(),
            Retried::TextNotApproved
        );
        assert_eq!(hub.issue(REPO, 3).unwrap().state, Some(State::Stuck));
    }

    #[test]
    fn a_stuck_issue_in_a_repo_with_no_config_names_no_instructors() {
        let hub = hub();
        hub.set_tip(REPO, "main", TIP);
        hub.put_issue(REPO, 1, labelled("stuck", &["factory:stuck"]));
        assert!(matches!(
            hub.retry_stuck(REPO, 1, "2026-01-01T00:00:00Z").unwrap(),
            Retried::NoInstructors(_)
        ));
        assert_eq!(hub.issue(REPO, 1).unwrap().state, Some(State::Stuck));
    }

    #[test]
    fn assign_and_unassign_change_the_assignees() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &[]));
        hub.assign(REPO, 6, LOGIN).unwrap();
        assert_eq!(hub.issue(REPO, 6).unwrap().assignees, [LOGIN]);
        hub.unassign(REPO, 6, LOGIN).unwrap();
        assert!(hub.issue(REPO, 6).unwrap().assignees.is_empty());
        assert_eq!(hub.label_writes(REPO), 0);
    }

    #[test]
    fn the_judged_reads_answer_what_the_issue_was_given() {
        let hub = hub();
        let approved = Approval::Approved {
            labeled_at: "2026-01-01T00:00:00Z".into(),
            labeled_by: "alice".into(),
        };
        let activity = Activity {
            comments: vec![],
            body_edit: None,
            dropped: vec![],
        };
        let blocker = Blocker {
            repo: REPO.into(),
            number: 2,
        };
        hub.put_issue(
            REPO,
            1,
            FakeIssue {
                approval: approved.clone(),
                text_check: TextCheck::Unjudged,
                text_edited: true,
                blocked_by: vec![blocker.clone()],
                activity: activity.clone(),
                ..labelled("t", &["factory:ready"])
            },
        );
        hub.put_issue(REPO, 2, labelled("blocker", &[]));
        hub.put_issue(REPO, 5, labelled("t", &[]));
        assert_eq!(
            hub.approval(REPO, 1, &instructors(), None).unwrap(),
            approved
        );
        assert_eq!(
            hub.claimed_approval(REPO, 1, &identity(), &instructors())
                .unwrap(),
            approved
        );
        assert_eq!(
            hub.approval(REPO, 5, &instructors(), None).unwrap(),
            Approval::Refused(Refusal::LabelNotFound)
        );
        assert_eq!(
            hub.text_check(REPO, 1, "2026-01-01T00:00:00Z", &instructors(), None)
                .unwrap(),
            TextCheck::Unjudged
        );
        assert!(
            hub.text_edited_since(REPO, 1, "2026-01-01T00:00:00Z")
                .unwrap()
        );
        assert!(
            !hub.text_edited_since(REPO, 5, "2026-01-01T00:00:00Z")
                .unwrap()
        );
        assert_eq!(hub.open_blockers(REPO, 1).unwrap(), [blocker]);
        assert_eq!(
            hub.activity_since(REPO, 1, "2026-01-01T00:00:00Z", &instructors())
                .unwrap(),
            activity
        );
    }

    #[test]
    fn a_closed_blocker_no_longer_blocks() {
        let hub = hub();
        hub.put_issue(
            REPO,
            1,
            FakeIssue {
                blocked_by: vec![Blocker {
                    repo: REPO.into(),
                    number: 2,
                }],
                ..labelled("t", &[])
            },
        );
        hub.put_issue(
            REPO,
            2,
            FakeIssue {
                closed: true,
                ..labelled("done", &[])
            },
        );
        assert!(hub.open_blockers(REPO, 1).unwrap().is_empty());
    }

    #[test]
    fn the_text_blockers_are_the_open_issues_the_depends_on_section_names() {
        let hub = hub();
        hub.put_issue(REPO, 7, labelled("open", &[]));
        hub.put_issue(
            REPO,
            8,
            FakeIssue {
                closed: true,
                ..labelled("closed", &[])
            },
        );
        let body = "Text.\n\n## Depends on\n\n- #7\n- #8\n";
        assert_eq!(
            hub.text_blockers(REPO, 1, body).unwrap(),
            [Blocker {
                repo: REPO.into(),
                number: 7
            }]
        );
        assert!(is_not_found(
            &hub.text_blockers(REPO, 1, "## Depends on\n- #99\n")
                .unwrap_err()
        ));
    }

    #[test]
    fn a_posted_comment_is_hidden_marked_and_listed_as_the_logins_own() {
        let hub = FakeGitHub::new(LOGIN)
            .with_hider(Arc::new(|text: &str| text.replace("secret", "[hidden]")));
        hub.add_repo(REPO, "main");
        hub.put_issue(REPO, 6, labelled("t", &[]));
        hub.add_comment(REPO, 6, Some("alice"), "a question");
        hub.post_comment(REPO, 6, "the secret is out").unwrap();
        let comments = hub.issue_comments(REPO, 6).unwrap();
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0].author.as_deref(), Some("alice"));
        assert_eq!(comments[1].author.as_deref(), Some(LOGIN));
        assert_eq!(comments[1].body, format!("the [hidden] is out\n\n{MARKER}"));
        assert!(comments[0].id < comments[1].id);
        assert!(!comments[1].created_at.is_empty());
    }

    #[test]
    fn newest_own_is_the_newest_marked_comment_of_the_factory() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &[]));
        hub.post_comment(REPO, 6, "first").unwrap();
        hub.post_comment(REPO, 6, "second").unwrap();
        hub.add_comment(REPO, 6, Some(LOGIN), "unmarked, by hand");
        hub.add_comment(REPO, 6, Some("alice"), &format!("copied\n\n{MARKER}"));
        let own = hub.newest_own(REPO, 6, &identity()).unwrap().unwrap();
        assert_eq!(own.body, format!("second\n\n{MARKER}"));
        assert!(!own.created_at.is_empty());
        hub.put_issue(REPO, 7, labelled("t", &[]));
        assert!(hub.newest_own(REPO, 7, &identity()).unwrap().is_none());
    }

    #[test]
    fn the_status_comment_is_posted_once_and_then_edited_in_place() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &[]));
        hub.upsert_status_comment(REPO, 6, &identity(), "building")
            .unwrap();
        hub.upsert_status_comment(REPO, 6, &identity(), "stuck")
            .unwrap();
        let comments = hub.issue_comments(REPO, 6).unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].body, format!("stuck\n\n{STATUS_MARKER}"));
    }

    #[test]
    fn a_claim_is_posted_so_newest_claim_reads_it_back() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &[]));
        let run = RunId::new(REPO, 6, 1).unwrap();
        let target = Target::Machine(MachineId(
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".parse().unwrap(),
        ));
        hub.post_claim(REPO, 6, &run, &target, TurnMode::Headless)
            .unwrap();
        let comments = hub.issue_comments(REPO, 6).unwrap();
        assert_eq!(
            newest_claim(&comments, &identity()),
            Some(Claim::Foundry {
                run,
                target,
                mode: TurnMode::Headless
            })
        );
    }

    #[test]
    fn a_pull_request_comment_is_kept_on_the_pull_request() {
        let hub = hub();
        hub.put_pull(REPO, FakePull::new(7, "fac/6-1", HEAD));
        hub.comment_on_pr(REPO, 7, "review this").unwrap();
        assert_eq!(
            hub.pr_comments(REPO, 7),
            [format!("review this\n\n{MARKER}")]
        );
    }

    #[test]
    fn pull_requests_are_read_by_number_by_head_and_by_the_issue_they_close() {
        let hub = hub();
        hub.put_pull(
            REPO,
            FakePull {
                closes: vec![6],
                files: vec![ChangedFile {
                    filename: "src/a.rs".into(),
                    previous_filename: None,
                }],
                ..FakePull::new(7, "fac/6-1", HEAD)
            },
        );
        let mut closed = FakePull::new(8, "fac/6-1", HEAD);
        closed.pull.open = false;
        closed.closes = vec![6];
        hub.put_pull(REPO, closed);
        let pull = hub.pull_request(REPO, 7).unwrap().unwrap();
        assert_eq!(pull.head_ref, "fac/6-1");
        assert_eq!(pull.head_sha, HEAD);
        assert!(hub.pull_request(REPO, 99).unwrap().is_none());
        let on_head = hub.open_pull_requests_on_head(REPO, "fac/6-1").unwrap();
        assert_eq!(on_head.iter().map(|p| p.number).collect::<Vec<_>>(), [7]);
        assert_eq!(on_head[0].url, "https://github.com/o/r/pull/7");
        let closing = hub.open_pull_requests_closing(REPO, 6).unwrap();
        assert_eq!(closing.iter().map(|p| p.number).collect::<Vec<_>>(), [7]);
        let files = hub.pull_request_files(REPO, 7).unwrap();
        assert!(files.complete);
        assert_eq!(files.files[0].filename, "src/a.rs");
    }

    #[test]
    fn a_pull_request_goes_ready_and_back_to_draft() {
        let hub = hub();
        hub.put_pull(REPO, FakePull::new(7, "fac/6-1", HEAD));
        assert!(hub.pull_request(REPO, 7).unwrap().unwrap().is_draft);
        hub.mark_pr_ready(REPO, 7).unwrap();
        assert!(!hub.pull_request(REPO, 7).unwrap().unwrap().is_draft);
        hub.mark_pr_ready(REPO, 7).unwrap();
        hub.mark_pr_draft(REPO, 7).unwrap();
        assert!(hub.pull_request(REPO, 7).unwrap().unwrap().is_draft);
        assert!(is_not_found(&hub.mark_pr_ready(REPO, 99).unwrap_err()));
    }

    #[test]
    fn checks_answer_each_name_asked_in_order_and_missing_when_never_run() {
        let hub = hub();
        let passed = CheckStatus {
            name: "check".into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: None,
        };
        hub.put_checks(REPO, HEAD, vec![passed.clone()]);
        hub.put_actions_checks(
            REPO,
            HEAD,
            vec![CheckStatus {
                state: CheckState::Failed,
                conclusion: "neutral".into(),
                ..passed.clone()
            }],
        );
        let names = vec!["lint".to_string(), "check".to_string()];
        let read = hub.checks(REPO, HEAD, &names).unwrap();
        assert_eq!(read[0].name, "lint");
        assert_eq!(read[0].state, CheckState::Missing);
        assert_eq!(read[1], passed);
        let actions = hub.actions_checks(REPO, HEAD, &names).unwrap();
        assert_eq!(actions[1].state, CheckState::Failed);
    }

    #[test]
    fn pr_feedback_is_the_instructors_feedback_after_since() {
        let hub = hub();
        let feedback = |id: &str, author: &str, at: &str| Feedback {
            id: id.into(),
            author: author.into(),
            kind: FeedbackKind::PrComment,
            created_at: at.into(),
            body: "fix it".into(),
            inline: vec![],
            inline_unread: 0,
        };
        hub.put_pull(
            REPO,
            FakePull {
                feedback: vec![
                    feedback("pr-comment:1", "alice", "2026-01-01T00:00:00Z"),
                    feedback("pr-comment:2", "alice", "2026-01-02T00:00:00Z"),
                    feedback("pr-comment:3", "mallory", "2026-01-03T00:00:00Z"),
                ],
                ..FakePull::new(7, "fac/6-1", HEAD)
            },
        );
        let read = hub
            .pr_feedback(
                REPO,
                7,
                "2026-01-01T00:00:00Z",
                "2025-12-01T00:00:00Z",
                &instructors(),
            )
            .unwrap();
        assert_eq!(
            read.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(),
            ["pr-comment:2"]
        );
    }

    #[test]
    fn the_factory_labels_the_repo_lacks_are_created_in_lifecycle_order() {
        let hub = hub();
        hub.create_label(REPO, "factory:ready", "0e8a16", "Approved for the factory.")
            .unwrap();
        assert!(
            hub.create_label(REPO, "factory:ready", "0e8a16", "again")
                .is_err()
        );
        let created = hub.ensure_labels(REPO).unwrap();
        let expected: Vec<State> = State::ALL
            .into_iter()
            .filter(|state| *state != State::Ready)
            .collect();
        assert_eq!(created, expected);
        assert_eq!(hub.label_names(REPO).unwrap().len(), State::ALL.len());
        assert!(hub.ensure_labels(REPO).unwrap().is_empty());
    }

    #[test]
    fn an_injected_error_fails_the_next_call_of_its_operation_alone() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &["factory:ready"]));
        hub.fail(Op::Issue, failed("injected"));
        assert_eq!(hub.issue(REPO, 6).unwrap_err(), failed("injected"));
        assert_eq!(hub.issue(REPO, 6).unwrap().number, 6);
        hub.fail(
            Op::SetState,
            TrackerError::Timeout {
                command: "gh issue edit".into(),
                seconds: 30,
            },
        );
        assert!(matches!(
            hub.set_state(REPO, 6, State::Building).unwrap_err(),
            TrackerError::Timeout { .. }
        ));
        assert_eq!(hub.issue(REPO, 6).unwrap().state, Some(State::Ready));
        assert_eq!(hub.label_writes(REPO), 0);
    }

    #[test]
    fn an_injected_error_on_a_post_leaves_no_comment() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &[]));
        hub.fail(Op::PostComment, failed("refused"));
        assert_eq!(
            hub.post_comment(REPO, 6, "x").unwrap_err(),
            failed("refused")
        );
        assert!(hub.issue_comments(REPO, 6).unwrap().is_empty());
        hub.post_comment(REPO, 6, "x").unwrap();
        assert_eq!(hub.issue_comments(REPO, 6).unwrap().len(), 1);
    }

    #[test]
    fn a_fake_github_is_a_commenting_tracker_hiding_can_wrap() {
        let hub = Arc::new(hub());
        hub.put_issue(REPO, 6, labelled("t", &[]));
        let shared: Arc<dyn Commenting> = hub.clone();
        shared.post_comment(REPO, 6, "direct").unwrap();
        let hiding = Hiding::new(
            hub.clone(),
            Arc::new(|text: &str| text.replace("direct", "wrapped")),
        );
        hiding.post_comment(REPO, 6, "direct").unwrap();
        hiding.set_state(REPO, 6, State::Building).unwrap();
        let bodies: Vec<String> = hub
            .issue_comments(REPO, 6)
            .unwrap()
            .into_iter()
            .map(|comment| comment.body)
            .collect();
        assert_eq!(
            bodies,
            [
                format!("direct\n\n{MARKER}"),
                format!("wrapped\n\n{MARKER}")
            ]
        );
        assert_eq!(hiding.label_writes(REPO), 1);
    }
}
