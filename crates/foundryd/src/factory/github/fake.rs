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
