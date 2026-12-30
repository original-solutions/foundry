//! A tracker in memory, for tests.
//!
//! [`FakeTracker`] answers each `gh` call from a script, as the runner's tests script `gh`:
//! [`FakeTracker::on`] answers a call with exactly the arguments given, and
//! [`FakeTracker::then`] answers, in order, the calls no script for their arguments answers.
//! Its answers go through [`finish`], so a scripted failure reads as the real `gh`'s would. A
//! call nothing answers fails as a `gh` that could not start. Every call is recorded, in order,
//! and a label write it answers well is counted for its repo, as the `gh` seam counts it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{RunId, TurnMode};

use super::gh::{Answer, command_text, finish, label_write_of};
use super::read::{
    self, Activity, Actor, ApprovalIssue, Blocker, BodyHistory, BranchRules, ChangedFile,
    ChangedFiles, CheckState, CheckStatus, CommitShape, ComparedFile, Comparison, EditEntry,
    EditHistory, FactoryIdentity, Feedback, InstructorComment, InstructorComments, InstructorWords,
    IssueDetail, IssueLabels, IssueSnapshot, IssueSummary, LabelChange, LabelName, Listing,
    MAX_COMPARED_FILES, MergeState, Mergeable, MergedHold, MergedPull, OpenPullRequest, PullChange,
    PullFile, PullHead, PullRequest, PullSummary, PullToMerge, RefAsked, RefCheck, RefJob, RefRun,
    ReviewState, RulesetView, SnapshotIssue, Timeline, TimelineNode, WorkflowRun, edited_since,
    factory_state, full_id, is_instructor, judge_approval, judge_claimed_approval,
    judge_merged_hold, plain_label, text_changes_since, timeline_reaches,
};
use super::write::{
    CANDIDATES, IssueComment, OwnComment, QueueMerge, QueueRef, QueueRefGone, Retried, SquashMerge,
    TreeCommit, queue_branch,
};
use super::{
    CommentBody, Commenting, CouncilPoster, CouncilPosting, DirectorPoster, Gh, Hider, NoPoster,
    OtherKind, Poster, TextCheck, Tracker, TrackerError, forward_tracker,
};
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::Approval;
use crate::factory::text::sha256;
use crate::factory::worker::Target;
use crate::lock::lock;
use crate::workspaces::{Checks, PrState, Review};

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

    pub fn label_writes(&self, repo: &str) -> u64 {
        self.lock().label_writes.get(repo).copied().unwrap_or(0)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Script> {
        lock(&self.script)
    }
}

impl Gh for FakeTracker {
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
        FakeTracker::label_writes(self, repo)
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
        lock(&self.checked).clone()
    }

    fn fake_ref(&self) -> &FakeTracker {
        &self.fake
    }
}

impl Tracker for TextChecked {
    forward_tracker!(fake_ref => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_edited_since, merged_hold, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, set_state, set_issue_label, retry_stuck, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, merge_pull_request, put_file, open_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

    fn default_branch(&self, _: &str) -> Result<String, TrackerError> {
        Ok("main".into())
    }

    fn branch_tip(&self, _: &str, branch: &str) -> Result<String, TrackerError> {
        assert_eq!(branch, "main");
        self.tip.clone()
    }

    fn file_at(&self, _: &str, path: &str, sha: &str) -> Result<String, TrackerError> {
        assert_eq!((path, sha), (".dw/config.yml", CONFIG_TIP));
        self.config.clone().ok_or_else(not_found)
    }

    fn text_check(
        &self,
        _: &str,
        _: u64,
        since: &str,
        instructors: &[String],
        _: &[String],
    ) -> Result<TextCheck, TrackerError> {
        lock(&self.checked).push((since.to_owned(), instructors.to_vec()));
        self.check.clone()
    }
}

fn not_found() -> TrackerError {
    TrackerError::NotFound {
        command: "gh api".into(),
        status: 1,
        stderr: "HTTP 404: Not Found".into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Op {
    Snapshot,
    ListIssues,
    Issue,
    IssueLabels,
    Approval,
    ClaimedApproval,
    TextCheck,
    TextEditedSince,
    MergedHold,
    OpenBlockers,
    TextBlockers,
    ActivitySince,
    PrFeedback,
    PullRequest,
    PullRequestText,
    PullRequestSummary,
    OpenPullRequestsOnHead,
    BranchMerged,
    OpenPullRequestsClosing,
    Checks,
    PullRequestFiles,
    PullRequestChange,
    ActionsChecks,
    BranchRules,
    Ruleset,
    PullToMerge,
    WorkflowRun,
    PullHead,
    ReviewState,
    InstructorWrote,
    SquashMessage,
    DefaultBranch,
    BranchTip,
    FileAt,
    SetState,
    SetIssueLabel,
    RetryStuck,
    Assign,
    Unassign,
    IssueComments,
    TypedComments,
    InstructorComments,
    CreateIssueComment,
    CreatePrComment,
    EditIssueComment,
    LabelNames,
    CreateLabel,
    EnsureLabels,
    MarkPrReady,
    MarkPrDraft,
    MergePullRequest,
    SquashMerge,
    PutFile,
    OpenPullRequest,
    PostComment,
    CommentOnPr,
    UpsertStatusComment,
    PostClaim,
    NewestOwn,
    DirectorPost,
    DirectorComments,
    DirectorMoveLabel,
    CouncilPost,
    CouncilMarked,
    CreateQueueRef,
    DeleteQueueRef,
    MergeIntoQueueRef,
    CommitTree,
    SetPullLabel,
    CancelPullRuns,
    RerunCancelledPullRuns,
    CancelQueueRuns,
    CommitShape,
    TreeLinks,
    CompareCommits,
    HasPullLabel,
    QueueRefs,
    RefChecks,
}

impl Op {
    fn writes(self) -> bool {
        match self {
            Op::SetState
            | Op::SetIssueLabel
            | Op::RetryStuck
            | Op::Assign
            | Op::Unassign
            | Op::CreateIssueComment
            | Op::CreatePrComment
            | Op::EditIssueComment
            | Op::CreateLabel
            | Op::EnsureLabels
            | Op::MarkPrReady
            | Op::MarkPrDraft
            | Op::MergePullRequest
            | Op::SquashMerge
            | Op::PutFile
            | Op::OpenPullRequest
            | Op::PostComment
            | Op::CommentOnPr
            | Op::UpsertStatusComment
            | Op::PostClaim
            | Op::DirectorPost
            | Op::DirectorMoveLabel
            | Op::CouncilPost
            | Op::CreateQueueRef
            | Op::DeleteQueueRef
            | Op::MergeIntoQueueRef
            | Op::CommitTree
            | Op::SetPullLabel
            | Op::CancelPullRuns
            | Op::RerunCancelledPullRuns
            | Op::CancelQueueRuns => true,
            Op::Snapshot
            | Op::ListIssues
            | Op::Issue
            | Op::IssueLabels
            | Op::Approval
            | Op::ClaimedApproval
            | Op::TextCheck
            | Op::TextEditedSince
            | Op::MergedHold
            | Op::OpenBlockers
            | Op::TextBlockers
            | Op::ActivitySince
            | Op::PrFeedback
            | Op::PullRequest
            | Op::PullRequestText
            | Op::PullRequestSummary
            | Op::OpenPullRequestsOnHead
            | Op::BranchMerged
            | Op::OpenPullRequestsClosing
            | Op::Checks
            | Op::PullRequestFiles
            | Op::PullRequestChange
            | Op::ActionsChecks
            | Op::BranchRules
            | Op::Ruleset
            | Op::PullToMerge
            | Op::WorkflowRun
            | Op::PullHead
            | Op::ReviewState
            | Op::InstructorWrote
            | Op::SquashMessage
            | Op::DefaultBranch
            | Op::BranchTip
            | Op::FileAt
            | Op::IssueComments
            | Op::TypedComments
            | Op::InstructorComments
            | Op::CouncilMarked
            | Op::LabelNames
            | Op::NewestOwn
            | Op::DirectorComments
            | Op::CommitShape
            | Op::TreeLinks
            | Op::CompareCommits
            | Op::HasPullLabel
            | Op::QueueRefs
            | Op::RefChecks => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeIssue {
    pub title: String,
    pub body: String,
    pub author: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub closed: bool,
    pub history: ApprovalIssue,
    pub blocked_by: Vec<Blocker>,
    pub activity: Activity,
}

pub fn approval_history(
    labeled_at: &str,
    labeled_by: &str,
    edits_by: &[(&str, &str)],
) -> ApprovalIssue {
    let user = |login: &str| {
        Some(Actor {
            typename: Some("User".into()),
            login: login.into(),
        })
    };
    let last = edits_by.last();
    ApprovalIssue {
        timeline_items: Timeline {
            total_count: 1,
            nodes: vec![TimelineNode::LabeledEvent(LabelChange {
                created_at: labeled_at.into(),
                actor: user(labeled_by),
                label: LabelName {
                    name: State::Ready.label().into(),
                },
            })],
        },
        last_edited_at: last.map(|(at, _)| (*at).to_owned()),
        editor: last.and_then(|(_, by)| user(by)),
        user_content_edits: EditHistory {
            total_count: edits_by.len() as u64,
            nodes: edits_by
                .iter()
                .rev()
                .map(|(at, by)| EditEntry {
                    edited_at: (*at).into(),
                    editor: user(by),
                })
                .collect(),
        },
    }
}

impl Default for FakeIssue {
    fn default() -> Self {
        Self {
            title: String::new(),
            body: String::new(),
            author: None,
            assignees: Vec::new(),
            labels: Vec::new(),
            closed: false,
            history: ApprovalIssue {
                timeline_items: Timeline {
                    total_count: 0,
                    nodes: Vec::new(),
                },
                last_edited_at: None,
                editor: None,
                user_content_edits: EditHistory {
                    total_count: 0,
                    nodes: Vec::new(),
                },
            },
            blocked_by: Vec::new(),
            activity: Activity {
                comments: Vec::new(),
                body_edit: None,
                dropped: Vec::new(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakePull {
    pub pull: PullRequest,
    pub title: String,
    pub body: String,
    pub closes: Vec<u64>,
    pub files: Vec<ChangedFile>,
    pub feedback: Vec<Feedback>,
    pub checks: Checks,
    pub checks_running: bool,
    pub review: Review,
}

impl FakePull {
    pub fn new(number: u64, head_ref: &str, head_sha: &str) -> Self {
        Self {
            pull: PullRequest {
                number,
                is_draft: true,
                open: true,
                merged: false,
                head_ref: head_ref.into(),
                cross_repository: false,
                base_ref: "main".into(),
                head_sha: head_sha.into(),
                mergeable: Mergeable::Mergeable,
                merge_state: MergeState::Clean,
                created_at: "2026-01-01T00:00:00Z".into(),
            },
            title: String::new(),
            body: String::new(),
            closes: Vec::new(),
            files: Vec::new(),
            feedback: Vec::new(),
            checks: Checks::None,
            checks_running: false,
            review: Review::None,
        }
    }
}

#[derive(Debug, Default)]
struct Repo {
    default_branch: String,
    tips: BTreeMap<String, String>,
    files: BTreeMap<(String, String), String>,
    issues: BTreeMap<u64, FakeIssue>,
    comments: BTreeMap<u64, Vec<IssueComment>>,
    typed: BTreeMap<u64, (String, u64)>,
    comment_edits: BTreeMap<u64, (String, String)>,
    pulls: BTreeMap<u64, FakePull>,
    pr_comments: BTreeMap<u64, Vec<String>>,
    checks: BTreeMap<String, Vec<CheckStatus>>,
    actions_checks: BTreeMap<String, Vec<CheckStatus>>,
    cancels_turn_checks: bool,
    branch_rules: BTreeMap<String, BranchRules>,
    rulesets: BTreeMap<u64, RulesetView>,
    workflow_runs: BTreeMap<String, WorkflowRun>,
    pull_heads: BTreeMap<u64, PullHead>,
    review_states: BTreeMap<u64, ReviewState>,
    written_on: BTreeMap<u64, InstructorWords>,
    authors: BTreeMap<u64, Actor>,
    merges: BTreeMap<u64, (Actor, String)>,
    merged_at: BTreeMap<u64, String>,
    refusals: BTreeMap<u64, String>,
    commit_refusal: Option<String>,
    queue_ref_refusal: Option<String>,
    labels: Vec<String>,
    label_writes: u64,
    commits: BTreeMap<String, CommitShape>,
    links: BTreeMap<String, Option<BTreeSet<String>>>,
    trees: BTreeMap<String, Contents>,
    scripted_merges: BTreeMap<(String, String), FakeMerge>,
    stacked: BTreeMap<String, String>,
    comparisons: BTreeMap<(String, String), Option<Comparison>>,
    test_merges: BTreeMap<u64, TestMerge>,
    move_before_send: Option<(String, String)>,
    move_during_send: Option<(String, String)>,
    commit_messages: BTreeMap<u64, Vec<String>>,
    ref_runs: Vec<(RefRun, Vec<RefJob>)>,
    pull_labels: BTreeMap<u64, Vec<String>>,
    made: u64,
}

pub const SQUASHED_AS: &str = "5151515151515151515151515151515151515151";
const MERGED_AT: &str = "2026-01-01T00:00:00Z";

fn person(login: &str) -> Actor {
    Actor {
        typename: Some("User".into()),
        login: login.to_owned(),
    }
}

const CANCELLED: &str = "cancelled";
const COMPLETED: &str = "completed";

fn cancelled(check: &mut CheckStatus) {
    check.state = CheckState::Failed;
    check.conclusion = CANCELLED.into();
}

fn pending_again(check: &mut CheckStatus) {
    check.state = CheckState::Pending;
    check.conclusion = "queued".into();
}

impl Repo {
    fn turn_checks(
        &mut self,
        sha: &str,
        of: fn(&CheckStatus) -> bool,
        turn: fn(&mut CheckStatus),
    ) -> usize {
        if !self.cancels_turn_checks {
            return 0;
        }
        let mut turned = 0;
        for checks in [&mut self.checks, &mut self.actions_checks] {
            for check in checks.get_mut(sha).into_iter().flatten() {
                if of(check) {
                    turn(check);
                    turned += 1;
                }
            }
        }
        turned
    }

    fn cancel_push_runs(&mut self, branch: &str) -> usize {
        let mut ended = 0;
        for (run, jobs) in &mut self.ref_runs {
            if run.event != "push"
                || run.head_branch.as_deref() != Some(branch)
                || run.status == COMPLETED
            {
                continue;
            }
            run.status = COMPLETED.into();
            for job in jobs.iter_mut().filter(|job| job.status != COMPLETED) {
                job.status = COMPLETED.into();
                job.conclusion = Some(CANCELLED.into());
            }
            ended += 1;
        }
        ended
    }

    fn issue(&self, number: u64) -> Result<&FakeIssue, TrackerError> {
        self.issues.get(&number).ok_or_else(not_found)
    }

    fn issue_mut(&mut self, number: u64) -> Result<&mut FakeIssue, TrackerError> {
        self.issues.get_mut(&number).ok_or_else(not_found)
    }

    fn pull_mut(&mut self, number: u64) -> Result<&mut FakePull, TrackerError> {
        self.pulls.get_mut(&number).ok_or_else(not_found)
    }

    fn open_pulls(
        &self,
        keep: impl Fn(&FakePull) -> bool,
        repo: &str,
        login: &str,
    ) -> Vec<OpenPullRequest> {
        self.pulls
            .values()
            .filter(|fake| fake.pull.open && keep(fake))
            .map(|fake| OpenPullRequest {
                number: fake.pull.number,
                url: crate::factory::pull_url(repo, fake.pull.number),
                head_ref: fake.pull.head_ref.clone(),
                base_ref: fake.pull.base_ref.clone(),
                cross_repository: fake.pull.cross_repository,
                author: Some(login.to_owned()),
            })
            .collect()
    }

    fn set_label(&mut self, number: u64, label: &str, on: bool) -> Result<(), TrackerError> {
        let known = self
            .labels
            .iter()
            .any(|name| name.eq_ignore_ascii_case(label));
        let issue = self.issue_mut(number)?;
        let held = issue
            .labels
            .iter()
            .position(|name| name.eq_ignore_ascii_case(label));
        match (held, on) {
            (None, true) if !known => {
                return Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: format!("'{label}' not found"),
                });
            }
            (None, true) => issue.labels.push(label.to_owned()),
            (Some(at), false) => {
                issue.labels.remove(at);
            }
            _ => return Ok(()),
        }
        self.label_writes += 1;
        Ok(())
    }

    fn move_to(&mut self, number: u64, state: State) -> Result<(), TrackerError> {
        let issue = self.issue_mut(number)?;
        let label = state.label();
        let present = issue.labels.iter().any(|name| name == label);
        let stale = issue
            .labels
            .iter()
            .any(|name| name.starts_with(State::PREFIX) && name != label);
        if present && !stale {
            return Ok(());
        }
        issue
            .labels
            .retain(|name| !name.starts_with(State::PREFIX) || name == label);
        if !present {
            issue.labels.push(label.to_owned());
        }
        self.label_writes += 1;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
enum Fault {
    Fail,
    Lose,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeMerge {
    Tree(String),
    Conflict,
    Refused(String),
    NoAnswer,
}

#[derive(Clone, Debug)]
struct Contents {
    root: String,
    heads: BTreeSet<String>,
    reverts: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct TestMerge {
    head: String,
    sha: String,
}

fn hashed(parts: &[&str]) -> String {
    sha256(&parts.join("\n"))[..40].to_owned()
}

fn no_answer() -> TrackerError {
    TrackerError::Other {
        kind: OtherKind::NoAnswer,
        message: "GitHub gave no answer".into(),
    }
}

impl Repo {
    fn learn(&mut self, sha: &str) -> CommitShape {
        if let Some(known) = self.commits.get(sha) {
            return known.clone();
        }
        let contents = Contents {
            root: sha.to_owned(),
            heads: BTreeSet::new(),
            reverts: BTreeSet::new(),
        };
        let shape = CommitShape {
            tree: self.keep_tree(contents),
            parents: Vec::new(),
        };
        self.commits.insert(sha.to_owned(), shape.clone());
        shape
    }

    fn known(&mut self, sha: &str) -> Option<CommitShape> {
        let here = self.commits.contains_key(sha)
            || self.tips.values().any(|tip| tip == sha)
            || self.pulls.values().any(|fake| fake.pull.head_sha == sha);
        here.then(|| self.learn(sha))
    }

    fn keep_tree(&mut self, contents: Contents) -> String {
        let id = hashed(
            &["tree", &contents.root]
                .into_iter()
                .chain(contents.heads.iter().map(String::as_str))
                .chain(
                    contents
                        .reverts
                        .iter()
                        .flat_map(|head| ["part reverted by", head.as_str()]),
                )
                .collect::<Vec<_>>(),
        );
        self.trees.insert(id.clone(), contents);
        id
    }

    fn contents(&self, tree: &str) -> Result<Contents, TrackerError> {
        self.trees.get(tree).cloned().ok_or_else(not_found)
    }

    fn holds(&self, from: &str, sha: &str) -> bool {
        let mut waiting = vec![from];
        let mut seen = BTreeSet::new();
        while let Some(at) = waiting.pop() {
            if at == sha {
                return true;
            }
            if seen.insert(at)
                && let Some(shape) = self.commits.get(at)
            {
                waiting.extend(shape.parents.iter().map(String::as_str));
            }
        }
        false
    }

    fn scripted_merge(&self, branch: &str, onto: &str, head: &str) -> Option<FakeMerge> {
        [branch, onto].into_iter().find_map(|at| {
            self.scripted_merges
                .get(&(at.to_owned(), head.to_owned()))
                .cloned()
        })
    }

    fn joined_tree(&mut self, onto: &str, head: &str, tree: Option<String>) -> String {
        let base = self.learn(onto).tree;
        let mut contents = self.trees[&base].clone();
        let fresh = contents.heads.insert(head.to_owned());
        if let Some(below) = self.stacked.get(head)
            && (self.holds(onto, below) || !contents.heads.contains(below))
        {
            contents.reverts.insert(head.to_owned());
        }
        if fresh {
            let stacked = &self.stacked;
            contents
                .reverts
                .retain(|above| stacked.get(above).is_none_or(|below| below != head));
        }
        match tree {
            Some(id) => {
                self.trees.entry(id.clone()).or_insert(contents);
                id
            }
            None if fresh => self.keep_tree(contents),
            None => base,
        }
    }

    fn join(&mut self, branch: &str, onto: &str, head: &str) -> FakeMerge {
        let tree = match self.scripted_merge(branch, onto, head) {
            Some(FakeMerge::Tree(id)) => Some(id),
            Some(other) => return other,
            None => None,
        };
        FakeMerge::Tree(self.joined_tree(onto, head, tree))
    }

    fn move_tip(&mut self, branch: &str, sha: &str) {
        let waiting: Vec<u64> = self
            .pulls
            .values()
            .filter(|fake| fake.pull.base_ref == branch)
            .map(|fake| fake.pull.number)
            .collect();
        for pr in waiting {
            self.test_merge(pr);
        }
        if let Some(old) = self.tips.insert(branch.to_owned(), sha.to_owned()) {
            self.learn(&old);
        }
    }

    fn mergeable(&self, pull: &PullRequest) -> Mergeable {
        let conflicts = pull.open
            && self.tips.get(&pull.base_ref).is_some_and(|tip| {
                self.scripted_merge(&pull.base_ref, tip, &pull.head_sha)
                    == Some(FakeMerge::Conflict)
            });
        if conflicts {
            Mergeable::Conflicting
        } else {
            pull.mergeable
        }
    }

    fn test_merge(&mut self, pr: u64) -> Option<String> {
        let pull = self.pulls.get(&pr)?.pull.clone();
        if !pull.open || self.mergeable(&pull) != Mergeable::Mergeable {
            self.test_merges.remove(&pr);
            return None;
        }
        if let Some(kept) = self
            .test_merges
            .get(&pr)
            .filter(|kept| kept.head == pull.head_sha)
        {
            return Some(kept.sha.clone());
        }
        let tip = self.tips.get(&pull.base_ref)?.clone();
        let tree = match self.scripted_merge(&pull.base_ref, &tip, &pull.head_sha) {
            Some(FakeMerge::Tree(id)) => Some(id),
            _ => None,
        };
        let tree = self.joined_tree(&tip, &pull.head_sha, tree);
        let sha = hashed(&["test merge", &pr.to_string(), &tip, &pull.head_sha]);
        let parents = vec![tip, pull.head_sha.clone()];
        self.commits
            .insert(sha.clone(), CommitShape { tree, parents });
        self.test_merges.insert(
            pr,
            TestMerge {
                head: pull.head_sha,
                sha: sha.clone(),
            },
        );
        Some(sha)
    }

    fn fresh_id(&mut self, kind: &str) -> String {
        self.made += 1;
        hashed(&[kind, &self.made.to_string()])
    }

    fn squash(&mut self, pr: u64, by: Actor) -> Result<SquashMerge, TrackerError> {
        let pull = self.pull_mut(pr)?.pull.clone();
        let tip = self.tips.get(&pull.base_ref).cloned();
        let made = match &tip {
            Some(tip) => self.join(&pull.base_ref, tip, &pull.head_sha),
            None => FakeMerge::Tree(self.learn(&pull.head_sha).tree),
        };
        let tree = match made {
            FakeMerge::Tree(tree) => tree,
            FakeMerge::Conflict => {
                return Ok(SquashMerge::Refused {
                    message: "Pull Request has merge conflicts".into(),
                });
            }
            FakeMerge::Refused(message) => return Ok(SquashMerge::Refused { message }),
            FakeMerge::NoAnswer => return Err(no_answer()),
        };
        let sha = if self.commits.contains_key(SQUASHED_AS) {
            self.fresh_id("squash")
        } else {
            SQUASHED_AS.to_owned()
        };
        if let Some(tip) = &tip {
            let kept: Vec<_> = self
                .files
                .iter()
                .filter(|((_, at), _)| at == tip)
                .map(|((path, _), text)| ((path.clone(), sha.clone()), text.clone()))
                .collect();
            self.files.extend(kept);
        }
        let parents = tip.into_iter().collect();
        self.commits
            .insert(sha.clone(), CommitShape { tree, parents });
        let landed = &mut self.pull_mut(pr)?.pull;
        landed.merged = true;
        landed.open = false;
        self.merges.insert(pr, (by, sha.clone()));
        self.move_tip(&pull.base_ref, &sha);
        Ok(SquashMerge::Merged { sha })
    }

    fn merge_into_ref(
        &mut self,
        branch: &str,
        base: &str,
        head: &str,
    ) -> Result<QueueMerge, TrackerError> {
        let base_tree = self.known(base).ok_or_else(not_found)?.tree;
        let tip = self.tips.get(branch).cloned().ok_or_else(not_found)?;
        self.known(head).ok_or_else(not_found)?;
        self.learn(&tip);
        let moved = || TrackerError::Other {
            kind: OtherKind::Parse,
            message: "the merge is not of the two commits asked for".into(),
        };
        if self.holds(&tip, head) {
            return if tip == base {
                Ok(QueueMerge::Nothing)
            } else {
                Err(moved())
            };
        }
        let tree = match self.join(branch, &tip, head) {
            FakeMerge::Tree(tree) => tree,
            FakeMerge::Conflict => return Ok(QueueMerge::Conflict),
            FakeMerge::Refused(message) => return Ok(QueueMerge::Refused { message }),
            FakeMerge::NoAnswer => return Err(no_answer()),
        };
        let sha = self.fresh_id("merge");
        let shape = CommitShape {
            tree: tree.clone(),
            parents: vec![tip.clone(), head.to_owned()],
        };
        self.commits.insert(sha.clone(), shape);
        self.move_tip(branch, &sha);
        if tip != base {
            return Err(moved());
        }
        if tree == base_tree {
            return Ok(QueueMerge::Nothing);
        }
        Ok(QueueMerge::Made { sha, tree })
    }

    fn compare(&mut self, base: &str, head: &str) -> Result<Comparison, TrackerError> {
        let scripted = (base.to_owned(), head.to_owned());
        if let Some(known) = self.comparisons.get(&scripted) {
            return known.clone().ok_or_else(not_found);
        }
        let from = self.known(base).ok_or_else(not_found)?.tree;
        let to = self.known(head).ok_or_else(not_found)?.tree;
        let (from, to) = (self.contents(&from)?, self.contents(&to)?);
        let holds_base = self.holds(head, base);
        let mut files: BTreeMap<String, ComparedFile> = BTreeMap::new();
        for added in to.heads.difference(&from.heads) {
            let Some(fake) = self
                .pulls
                .values()
                .find(|fake| fake.pull.head_sha == *added)
            else {
                continue;
            };
            for file in &fake.files {
                let status = match file.previous_filename {
                    Some(_) => "renamed",
                    None => "modified",
                };
                files.insert(
                    file.filename.clone(),
                    ComparedFile {
                        filename: file.filename.clone(),
                        previous_filename: file.previous_filename.clone(),
                        status: status.into(),
                    },
                );
            }
        }
        Ok(Comparison {
            holds_base,
            files: files.into_values().take(MAX_COMPARED_FILES).collect(),
        })
    }

    fn labels_of_pull(&mut self, pr: u64) -> Result<&mut Vec<String>, TrackerError> {
        self.pull_mut(pr)?;
        Ok(self.pull_labels.entry(pr).or_default())
    }
}

fn key(repo: &str) -> String {
    repo.to_ascii_lowercase()
}

pub const BASE_MOVED: &str = "Base branch was modified. Review and try the merge again.";

pub struct Stopped;

#[derive(Debug, Default)]
struct Hub {
    repos: BTreeMap<String, Repo>,
    next_comment: u64,
    calls: Vec<(Op, String)>,
    fails: Vec<(Op, usize)>,
    loses: Vec<(Op, usize)>,
    fail_at: Option<(usize, bool)>,
    close_after: Option<(String, u64, Op, usize)>,
    quiet: Option<std::thread::ThreadId>,
    director: Option<String>,
    director_calls: Vec<DirectorCall>,
    director_later: usize,
    holds: Vec<Hold>,
    hooks: Vec<Hook>,
    review_bots: Vec<Vec<String>>,
}

type HookRun = Box<dyn FnOnce(&FakeGitHub) + Send>;

struct Hook {
    op: Op,
    after: bool,
    run: Option<HookRun>,
}

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "hook on {:?}", self.op)
    }
}

#[derive(Debug)]
struct Hold {
    op: Op,
    arrived: tokio::sync::oneshot::Sender<()>,
    go: std::sync::mpsc::Receiver<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectorCall {
    Post {
        login: String,
        repo: String,
        issue: u64,
        text: String,
    },
    MoveLabel {
        login: String,
        repo: String,
        issue: u64,
        from: State,
        to: State,
    },
}

fn entered(mut hub: std::sync::MutexGuard<'_, Hub>, op: Op, line: String) -> Option<Fault> {
    let fault = hub.enter(op, line);
    let held = hub.holds.iter().position(|hold| hold.op == op);
    let held = held.map(|at| hub.holds.remove(at));
    drop(hub);
    if let Some(hold) = held {
        let _ = hold.arrived.send(());
        let _ = hold.go.recv();
    }
    fault
}

#[derive(Debug)]
struct FakeDirector {
    login: String,
    hub: Arc<Mutex<Hub>>,
}

impl FakeDirector {
    fn lock(&self) -> std::sync::MutexGuard<'_, Hub> {
        lock(&self.hub)
    }

    fn call<T>(
        &self,
        op: Op,
        line: String,
        run: impl FnOnce() -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        self.stops(op, false);
        let answer = match entered(self.lock(), op, line) {
            None => run(),
            Some(Fault::Fail) => Err(injected(op, "injected failure")),
            Some(Fault::Lose) => run().and_then(|_| Err(injected(op, "answer lost"))),
        };
        self.stops(op, true);
        answer
    }

    fn stops(&self, op: Op, after: bool) {
        let hook = self.lock().take_hook(op, after);
        if let Some(hook) = hook {
            assert!(hook.run.is_none(), "{op:?} takes a stop and no change");
            std::panic::resume_unwind(Box::new(Stopped));
        }
    }
}

#[derive(Debug)]
struct FakeCouncil(FakeDirector);

impl CouncilPoster for FakeCouncil {
    fn login(&self) -> &str {
        &self.0.login
    }

    fn post(&self, repo: &str, pr: u64, text: &str, marker: &str) -> Result<u64, TrackerError> {
        let body = super::write::with_marker(text.trim_end(), marker);
        self.0.call(Op::CouncilPost, format!("{pr} {body}"), || {
            let mut hub = self.0.lock();
            hub.repo(repo)?;
            let id = hub.comment_id();
            let at = hub.repo_mut(repo)?;
            at.typed.insert(id, ("Bot".into(), id * 1_000));
            at.comments.entry(pr).or_default().push(IssueComment {
                id,
                author: Some(self.0.login.clone()),
                body,
                created_at: stamp(id),
            });
            Ok(id)
        })
    }

    fn marked(&self, repo: &str, pr: u64, marker: &str) -> Result<Option<u64>, TrackerError> {
        self.0.call(Op::CouncilMarked, pr.to_string(), || {
            let hub = self.0.lock();
            let comments = hub.repo(repo)?.comments.get(&pr);
            Ok(comments
                .and_then(|comments| super::write::marked_by(comments, &self.0.login, marker)))
        })
    }
}

impl DirectorPoster for FakeDirector {
    fn login(&self) -> &str {
        &self.login
    }

    fn post_comment(&self, repo: &str, issue: u64, text: &str) -> Result<String, TrackerError> {
        let body = self.as_posted(text)?;
        self.call(Op::DirectorPost, format!("{issue} {text}"), || {
            let mut hub = self.lock();
            hub.repo(repo)?;
            let id = hub.comment_id();
            hub.repos
                .entry(key(repo))
                .or_default()
                .comments
                .entry(issue)
                .or_default()
                .push(IssueComment {
                    id,
                    author: Some(self.login.clone()),
                    body: body.clone(),
                    created_at: stamp(id),
                });
            hub.director_calls.push(DirectorCall::Post {
                login: self.login.clone(),
                repo: repo.to_owned(),
                issue,
                text: body,
            });
            Ok(format!(
                "{}#issuecomment-{id}",
                crate::factory::issue_url(repo, issue)
            ))
        })
    }

    fn issue_comments(&self, repo: &str, issue: u64) -> Result<Vec<IssueComment>, TrackerError> {
        self.call(Op::DirectorComments, issue.to_string(), || {
            let hub = self.lock();
            Ok(hub
                .repo(repo)?
                .comments
                .get(&issue)
                .cloned()
                .unwrap_or_default())
        })
    }

    fn move_label(
        &self,
        repo: &str,
        issue: u64,
        from: State,
        to: State,
    ) -> Result<(), TrackerError> {
        if from == to {
            return Ok(());
        }
        self.call(
            Op::DirectorMoveLabel,
            format!("{issue} {} {}", from.label(), to.label()),
            || {
                let mut hub = self.lock();
                let known = hub
                    .repos
                    .get_mut(&key(repo))
                    .and_then(|at| at.issues.get_mut(&issue))
                    .ok_or_else(not_found)?;
                if !known.labels.iter().any(|label| label == from.label()) {
                    return Err(super::write::not_carrying(repo, issue, from, to));
                }
                known
                    .labels
                    .retain(|label| !label.starts_with(State::PREFIX) || label == to.label());
                if !known.labels.iter().any(|label| label == to.label()) {
                    known.labels.push(to.label().to_owned());
                }
                hub.director_calls.push(DirectorCall::MoveLabel {
                    login: self.login.clone(),
                    repo: repo.to_owned(),
                    issue,
                    from,
                    to,
                });
                Ok(())
            },
        )
    }
}

impl Hub {
    fn repo(&self, repo: &str) -> Result<&Repo, TrackerError> {
        self.repos.get(&key(repo)).ok_or_else(not_found)
    }

    fn repo_mut(&mut self, repo: &str) -> Result<&mut Repo, TrackerError> {
        self.repos.get_mut(&key(repo)).ok_or_else(not_found)
    }

    fn comment_id(&mut self) -> u64 {
        self.next_comment += 1;
        self.next_comment
    }

    fn take_hook(&mut self, op: Op, after: bool) -> Option<Hook> {
        if self.quiet == Some(std::thread::current().id()) {
            return None;
        }
        let at = self
            .hooks
            .iter()
            .position(|hook| hook.op == op && hook.after == after)?;
        Some(self.hooks.remove(at))
    }

    fn enter(&mut self, op: Op, line: String) -> Option<Fault> {
        if self.quiet == Some(std::thread::current().id()) {
            return None;
        }
        if let Some((repo, issue, watched, times)) = &self.close_after
            && *watched == op
            && line.split(' ').next() == Some(issue.to_string().as_str())
            && self
                .calls
                .iter()
                .filter(|(known, at)| {
                    *known == op && at.split(' ').next() == Some(issue.to_string().as_str())
                })
                .count()
                >= *times
        {
            if let Some(known) = self
                .repos
                .get_mut(&key(repo))
                .and_then(|at| at.issues.get_mut(issue))
            {
                known.closed = true;
            }
            self.close_after = None;
        }
        self.calls.push((op, line));
        let index = self.calls.len() - 1;
        if let Some((at, lose)) = self.fail_at
            && at == index
        {
            self.fail_at = None;
            return Some(if lose { Fault::Lose } else { Fault::Fail });
        }
        if take(&mut self.fails, op) {
            return Some(Fault::Fail);
        }
        if take(&mut self.loses, op) {
            return Some(Fault::Lose);
        }
        None
    }
}

fn take(faults: &mut [(Op, usize)], op: Op) -> bool {
    match faults
        .iter_mut()
        .find(|(known, left)| *known == op && *left > 0)
    {
        Some((_, left)) => {
            *left -= 1;
            true
        }
        None => false,
    }
}

fn injected(op: Op, why: &str) -> TrackerError {
    TrackerError::Other {
        kind: OtherKind::Failed,
        message: format!("`{op:?}` failed: {why}"),
    }
}

fn joined(names: &[String]) -> String {
    names.join(",")
}

fn utc(at_ms: u64) -> String {
    let at = i64::try_from(at_ms / 1_000)
        .ok()
        .and_then(|at| jiff::Timestamp::from_second(at).ok())
        .expect("a time GitHub can give");
    at.to_string()
}

fn stamp(id: u64) -> String {
    format!(
        "2026-01-01T{:02}:{:02}:{:02}Z",
        id / 3600 % 24,
        id / 60 % 60,
        id % 60
    )
}

fn checks_named(known: Option<&Vec<CheckStatus>>, names: &[String]) -> Vec<CheckStatus> {
    names
        .iter()
        .map(|name| {
            known
                .and_then(|checks| checks.iter().find(|check| check.name == *name))
                .cloned()
                .unwrap_or_else(|| CheckStatus {
                    name: name.clone(),
                    state: CheckState::Missing,
                    conclusion: String::new(),
                    url: None,
                })
        })
        .collect()
}

pub struct FakeGitHub {
    login: String,
    hider: Hider,
    hub: Arc<Mutex<Hub>>,
}

impl std::fmt::Debug for FakeGitHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeGitHub")
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

impl FakeGitHub {
    pub fn new(login: &str, hider: Hider) -> Self {
        Self {
            login: login.to_owned(),
            hider,
            hub: Arc::default(),
        }
    }

    pub fn add_repo(&self, repo: &str, default_branch: &str) {
        self.lock()
            .repos
            .entry(key(repo))
            .or_default()
            .default_branch = default_branch.to_owned();
    }

    pub fn set_default_branch(&self, repo: &str, branch: &str) {
        self.edit(repo, |at| branch.clone_into(&mut at.default_branch));
    }

    pub fn set_tip(&self, repo: &str, branch: &str, sha: &str) {
        self.edit(repo, |at| at.move_tip(branch, sha));
    }

    pub fn move_tip_before_send(&self, repo: &str, branch: &str, sha: &str) {
        self.edit(repo, |at| {
            at.move_before_send = Some((branch.to_owned(), sha.to_owned()));
        });
    }

    pub fn before(&self, op: Op, run: impl FnOnce(&FakeGitHub) + Send + 'static) {
        self.lock().hooks.push(Hook {
            op,
            after: false,
            run: Some(Box::new(run)),
        });
    }

    pub fn stop_before(&self, op: Op) {
        self.stop(op, false);
    }

    pub fn stop_after(&self, op: Op) {
        self.stop(op, true);
    }

    fn stop(&self, op: Op, after: bool) {
        self.lock().hooks.push(Hook {
            op,
            after,
            run: None,
        });
    }

    pub fn move_tip_during_send(&self, repo: &str, branch: &str, sha: &str) {
        self.edit(repo, |at| {
            at.move_during_send = Some((branch.to_owned(), sha.to_owned()));
        });
    }

    pub fn put_commit_messages(&self, repo: &str, pr: u64, messages: &[&str]) {
        let messages = messages.iter().map(|text| (*text).to_owned()).collect();
        self.edit(repo, |at| {
            at.commit_messages.insert(pr, messages);
        });
    }

    pub fn put_merge(&self, repo: &str, onto: &str, head: &str, merge: FakeMerge) {
        self.edit(repo, |at| {
            at.scripted_merges
                .insert((onto.to_owned(), head.to_owned()), merge);
        });
    }

    pub fn forget_faults(&self) {
        let mut hub = self.lock();
        hub.fails.clear();
        hub.loses.clear();
        hub.hooks.clear();
    }

    pub fn put_head_on(&self, repo: &str, head: &str, onto: &str) {
        self.edit(repo, |at| {
            let tree = at.joined_tree(onto, head, None);
            let parents = vec![onto.to_owned()];
            at.commits
                .insert(head.to_owned(), CommitShape { tree, parents });
        });
    }

    pub fn put_commit(&self, repo: &str, sha: &str, parents: &[&str]) {
        self.edit(repo, |at| {
            for parent in parents {
                at.learn(parent);
            }
            at.commits.remove(sha);
            at.learn(sha);
            if let Some(commit) = at.commits.get_mut(sha) {
                commit.parents = parents.iter().map(|&parent| parent.to_owned()).collect();
            }
        });
    }

    pub fn put_links(&self, repo: &str, sha: &str, links: Option<&[&str]>) {
        self.edit(repo, |at| {
            let links = links.map(|paths| paths.iter().map(|&path| path.to_owned()).collect());
            at.links.insert(sha.to_owned(), links);
        });
    }

    pub fn put_empty_head_on(&self, repo: &str, head: &str, onto: &str) {
        self.edit(repo, |at| {
            let tree = at.learn(onto).tree;
            let parents = vec![onto.to_owned()];
            at.commits
                .insert(head.to_owned(), CommitShape { tree, parents });
        });
    }

    pub fn stack_reverting_part(&self, repo: &str, above: &str, below: &str) {
        self.edit(repo, |at| {
            at.stacked.insert(above.to_owned(), below.to_owned());
        });
    }

    pub fn forget_merges(&self, repo: &str) {
        self.edit(repo, |at| at.scripted_merges.clear());
    }

    pub fn put_comparison(&self, repo: &str, base: &str, head: &str, comparison: Comparison) {
        self.edit(repo, |at| {
            at.comparisons
                .insert((base.to_owned(), head.to_owned()), Some(comparison));
        });
    }

    pub fn lose_comparison(&self, repo: &str, base: &str, head: &str) {
        self.edit(repo, |at| {
            at.comparisons
                .insert((base.to_owned(), head.to_owned()), None);
        });
    }

    pub fn put_ref_run(&self, repo: &str, run: RefRun, jobs: Vec<RefJob>) {
        self.edit(repo, |at| at.ref_runs.push((run, jobs)));
    }

    pub fn put_file(&self, repo: &str, path: &str, sha: &str, text: &str) {
        self.edit(repo, |at| {
            at.files
                .insert((path.to_owned(), sha.to_owned()), text.to_owned());
        });
    }

    pub fn put_issue(&self, repo: &str, number: u64, issue: FakeIssue) {
        self.edit(repo, |at| {
            at.issues.insert(number, issue);
        });
    }

    pub fn put_pull(&self, repo: &str, pull: FakePull) {
        self.edit(repo, |at| {
            at.pulls.insert(pull.pull.number, pull);
        });
    }

    pub fn remove_pull(&self, repo: &str, pr: u64) {
        self.edit(repo, |at| {
            at.pulls.remove(&pr);
        });
    }

    pub fn put_checks(&self, repo: &str, sha: &str, checks: Vec<CheckStatus>) {
        self.edit(repo, |at| {
            at.checks.insert(sha.to_owned(), checks);
        });
    }

    pub fn put_actions_checks(&self, repo: &str, sha: &str, checks: Vec<CheckStatus>) {
        self.edit(repo, |at| {
            at.actions_checks.insert(sha.to_owned(), checks);
        });
    }

    pub fn cancels_turn_checks(&self, repo: &str) {
        self.edit(repo, |at| at.cancels_turn_checks = true);
    }

    pub fn put_branch_rules(&self, repo: &str, branch: &str, rules: BranchRules) {
        self.edit(repo, |at| {
            at.branch_rules.insert(branch.to_owned(), rules);
        });
    }

    pub fn put_ruleset(&self, repo: &str, id: u64, view: RulesetView) {
        self.edit(repo, |at| {
            at.rulesets.insert(id, view);
        });
    }

    pub fn put_workflow_run(&self, repo: &str, check_url: &str, run: WorkflowRun) {
        self.edit(repo, |at| {
            at.workflow_runs.insert(check_url.to_owned(), run);
        });
    }

    pub fn put_pull_head(&self, repo: &str, pr: u64, head: PullHead) {
        self.edit(repo, |at| {
            at.pull_heads.insert(pr, head);
        });
    }

    pub fn put_review_state(&self, repo: &str, pr: u64, state: ReviewState) {
        self.edit(repo, |at| {
            at.review_states.insert(pr, state);
        });
    }

    pub fn set_instructor_wrote(&self, repo: &str, pr: u64, words: InstructorWords) {
        self.edit(repo, |at| {
            at.written_on.insert(pr, words);
        });
    }

    pub fn set_pull_author(&self, repo: &str, pr: u64, author: Actor) {
        self.edit(repo, |at| {
            at.authors.insert(pr, author);
        });
    }

    pub fn refuse_merge(&self, repo: &str, pr: u64, message: &str) {
        self.edit(repo, |at| {
            at.refusals.insert(pr, message.to_owned());
        });
    }

    pub fn accept_merge(&self, repo: &str, pr: u64) {
        self.edit(repo, |at| {
            at.refusals.remove(&pr);
        });
    }

    pub fn refuse_queue_ref(&self, repo: &str, message: &str) {
        self.edit(repo, |at| at.queue_ref_refusal = Some(message.to_owned()));
    }

    pub fn refuse_commit_tree(&self, repo: &str, message: &str) {
        self.edit(repo, |at| at.commit_refusal = Some(message.to_owned()));
    }

    pub fn merge_at(&self, repo: &str, pr: u64, branch: &str, at: &str) {
        self.edit(repo, |known| {
            let fake = known
                .pulls
                .entry(pr)
                .or_insert_with(|| FakePull::new(pr, branch, SQUASHED_AS));
            fake.pull.merged = true;
            fake.pull.open = false;
            known.merged_at.insert(pr, at.to_owned());
        });
    }

    pub fn merged_by(&self, repo: &str, pr: u64, by: Actor, sha: &str) {
        self.edit(repo, |at| {
            if let Some(fake) = at.pulls.get_mut(&pr) {
                fake.pull.merged = true;
                fake.pull.open = false;
            }
            at.merges.insert(pr, (by, sha.to_owned()));
        });
    }

    pub fn set_director(&self, login: Option<&str>) {
        self.lock().director = login.map(str::to_owned);
    }

    pub fn director_calls(&self) -> Vec<DirectorCall> {
        self.lock().director_calls.clone()
    }

    pub fn add_comment(&self, repo: &str, issue: u64, author: Option<&str>, body: &str) {
        let mut hub = self.lock();
        let id = hub.comment_id();
        hub.repos
            .entry(key(repo))
            .or_default()
            .comments
            .entry(issue)
            .or_default()
            .push(IssueComment {
                id,
                author: author.map(str::to_owned),
                body: body.to_owned(),
                created_at: stamp(id),
            });
    }

    pub fn add_typed_comment(
        &self,
        repo: &str,
        issue: u64,
        (author, typename): (&str, &str),
        at_ms: u64,
        body: &str,
    ) {
        self.add_comment(repo, issue, Some(author), body);
        let mut hub = self.lock();
        let id = hub.next_comment;
        hub.repos
            .entry(key(repo))
            .or_default()
            .typed
            .insert(id, (typename.to_owned(), at_ms));
    }

    pub fn edit_last_comment(&self, repo: &str, issue: u64, editor: &str, at: &str, body: &str) {
        self.edit(repo, |known| {
            let comment = known
                .comments
                .get_mut(&issue)
                .and_then(|comments| comments.last_mut())
                .expect("a comment to edit");
            body.clone_into(&mut comment.body);
            known
                .comment_edits
                .insert(comment.id, (editor.to_owned(), at.to_owned()));
        });
    }

    pub fn comments_on(&self, repo: &str, issue: u64) -> Vec<IssueComment> {
        self.lock()
            .repos
            .get(&key(repo))
            .and_then(|at| at.comments.get(&issue))
            .cloned()
            .unwrap_or_default()
    }

    pub fn council_posting(&self) -> CouncilPosting {
        let hub = self.hub.clone();
        Arc::new(move |poster: Poster| {
            Arc::new(FakeCouncil(FakeDirector {
                login: poster.login,
                hub: hub.clone(),
            }))
        })
    }

    pub fn pr_comments(&self, repo: &str, pr: u64) -> Vec<String> {
        self.lock()
            .repos
            .get(&key(repo))
            .and_then(|at| at.pr_comments.get(&pr))
            .cloned()
            .unwrap_or_default()
    }

    pub fn review_bots(&self) -> Vec<Vec<String>> {
        self.lock().review_bots.clone()
    }

    pub fn calls(&self) -> Vec<(Op, String)> {
        self.lock().calls.clone()
    }

    pub fn writes(&self) -> Vec<(Op, String)> {
        self.calls_where(Op::writes)
    }

    pub fn feedback_reads(&self) -> Vec<(Op, String)> {
        self.calls_where(|op| matches!(op, Op::PrFeedback | Op::ActivitySince))
    }

    pub fn fail(&self, op: Op, times: usize) {
        self.lock().fails.push((op, times));
    }

    pub fn lose(&self, op: Op, times: usize) {
        self.lock().loses.push((op, times));
    }

    pub fn hold(
        &self,
        op: Op,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (arrived, seen) = tokio::sync::oneshot::channel();
        let (release, go) = std::sync::mpsc::channel();
        self.lock().holds.push(Hold { op, arrived, go });
        (seen, release)
    }

    pub fn director_later(&self, times: usize) {
        self.lock().director_later = times;
    }

    pub fn fail_at(&self, index: usize, lose: bool) {
        self.lock().fail_at = Some((index, lose));
    }

    pub fn close_after(&self, repo: &str, issue: u64, op: Op, times: usize) {
        self.lock().close_after = Some((repo.to_owned(), issue, op, times));
    }

    pub fn set_pull(&self, repo: &str, pull: PullRequest) {
        self.edit(repo, |at| match at.pulls.get_mut(&pull.number) {
            Some(known) => known.pull = pull,
            None => {
                let number = pull.number;
                let mut fresh = FakePull::new(number, &pull.head_ref, &pull.head_sha);
                fresh.pull = pull;
                at.pulls.insert(number, fresh);
            }
        });
    }

    pub fn set_feedback(&self, repo: &str, pr: u64, feedback: Vec<Feedback>) {
        self.edit(repo, |at| {
            at.pulls
                .get_mut(&pr)
                .unwrap_or_else(|| panic!("no pull {pr} in {repo}"))
                .feedback = feedback;
        });
    }

    pub fn set_closed(&self, repo: &str, issue: u64, closed: bool) {
        self.edit_issue(repo, issue, |known| known.closed = closed);
    }

    pub fn set_body(&self, repo: &str, issue: u64, body: &str) {
        self.edit_issue(repo, issue, |known| body.clone_into(&mut known.body));
    }

    pub fn set_labels(&self, repo: &str, issue: u64, labels: &[&str]) {
        self.edit_issue(repo, issue, |known| {
            known.labels = labels.iter().map(|label| (*label).to_owned()).collect();
        });
    }

    pub fn set_assignees(&self, repo: &str, issue: u64, assignees: &[&str]) {
        self.edit_issue(repo, issue, |known| {
            known.assignees = assignees.iter().map(|login| (*login).to_owned()).collect();
        });
    }

    pub fn set_activity(&self, repo: &str, issue: u64, activity: Activity) {
        self.edit_issue(repo, issue, |known| known.activity = activity);
    }

    pub fn set_history(&self, repo: &str, issue: u64, history: ApprovalIssue) {
        self.edit_issue(repo, issue, |known| known.history = history);
    }

    pub fn comments(&self, repo: &str, issue: u64) -> Vec<String> {
        self.lock()
            .repos
            .get(&key(repo))
            .and_then(|at| at.comments.get(&issue))
            .map(|comments| comments.iter().map(|c| c.body.clone()).collect())
            .unwrap_or_default()
    }

    pub fn labels(&self, repo: &str, issue: u64) -> Vec<String> {
        self.known_issue(repo, issue).labels
    }

    pub fn put_repo_label(&self, repo: &str, name: &str) {
        self.edit(repo, |at| at.labels.push(name.to_owned()));
    }

    pub fn repo_labels(&self, repo: &str) -> Vec<String> {
        self.lock()
            .repos
            .get(&key(repo))
            .map(|at| at.labels.clone())
            .unwrap_or_default()
    }

    pub fn assignees(&self, repo: &str, issue: u64) -> Vec<String> {
        self.known_issue(repo, issue).assignees
    }

    fn calls_where(&self, keep: impl Fn(Op) -> bool) -> Vec<(Op, String)> {
        self.lock()
            .calls
            .iter()
            .filter(|(op, _)| keep(*op))
            .cloned()
            .collect()
    }

    fn known_issue(&self, repo: &str, issue: u64) -> FakeIssue {
        self.lock()
            .repos
            .get(&key(repo))
            .and_then(|at| at.issues.get(&issue))
            .cloned()
            .unwrap_or_else(|| panic!("no issue {issue} in {repo}"))
    }

    fn edit_issue(&self, repo: &str, issue: u64, change: impl FnOnce(&mut FakeIssue)) {
        change(
            self.lock()
                .repos
                .get_mut(&key(repo))
                .and_then(|at| at.issues.get_mut(&issue))
                .unwrap_or_else(|| panic!("no issue {issue} in {repo}")),
        );
    }

    fn call<T>(
        &self,
        op: Op,
        line: String,
        run: impl FnOnce() -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        self.hooked(op, false);
        let answer = match entered(self.lock(), op, line) {
            None => run(),
            Some(Fault::Fail) => Err(injected(op, "injected failure")),
            Some(Fault::Lose) => run().and_then(|_| Err(injected(op, "answer lost"))),
        };
        self.hooked(op, true);
        answer
    }

    fn hooked(&self, op: Op, after: bool) {
        let hook = self.lock().take_hook(op, after);
        match hook {
            None => {}
            Some(Hook { run: Some(run), .. }) => self.quietly(|| run(self)),
            Some(Hook { run: None, .. }) => std::panic::resume_unwind(Box::new(Stopped)),
        }
    }

    pub(in crate::factory) fn quietly<T>(&self, run: impl FnOnce() -> T) -> T {
        let before = self.lock().quiet.replace(std::thread::current().id());
        let answer = run();
        self.lock().quiet = before;
        answer
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Hub> {
        lock(&self.hub)
    }

    fn edit(&self, repo: &str, change: impl FnOnce(&mut Repo)) {
        change(self.lock().repos.entry(key(repo)).or_default());
    }

    fn read<T>(
        &self,
        op: Op,
        line: String,
        repo: &str,
        answer: impl FnOnce(&Repo) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        self.call(op, line, || answer(self.lock().repo(repo)?))
    }

    fn write<T>(
        &self,
        op: Op,
        line: String,
        repo: &str,
        change: impl FnOnce(&mut Repo) -> Result<T, TrackerError>,
    ) -> Result<T, TrackerError> {
        self.call(op, line, || change(self.lock().repo_mut(repo)?))
    }

    fn open_blockers_of(&self, repo: &str, issue: u64) -> Result<Vec<Blocker>, TrackerError> {
        let hub = self.lock();
        let blocked_by = hub.repo(repo)?.issue(issue)?.blocked_by.clone();
        Ok(blocked_by
            .into_iter()
            .filter(|blocker| {
                !hub.repos
                    .get(&key(&blocker.repo))
                    .and_then(|at| at.issues.get(&blocker.number))
                    .is_some_and(|known| known.closed)
            })
            .collect())
    }

    fn text_blockers_of(&self, repo: &str, body: &str) -> Result<Vec<Blocker>, TrackerError> {
        let hub = self.lock();
        let mut open = Vec::new();
        for named in crate::factory::lifecycle::depends_on::blockers(body) {
            let in_repo = named.repo.unwrap_or_else(|| repo.to_owned());
            let readable = match hub.repo(&in_repo).and_then(|at| at.issue(named.number)) {
                Ok(known) if known.closed => continue,
                Ok(_) => true,
                Err(TrackerError::NotFound { .. }) => false,
                Err(error) => return Err(error),
            };
            open.push(Blocker {
                repo: in_repo,
                number: named.number,
                readable,
            });
        }
        Ok(open)
    }

    fn retry_stuck_of(&self, repo: &str, issue: u64, since: &str) -> Result<Retried, TrackerError> {
        let stuck = self
            .lock()
            .repo(repo)?
            .issue(issue)?
            .labels
            .iter()
            .any(|l| l == State::Stuck.label());
        if !stuck {
            return Ok(Retried::NotStuck);
        }
        let instructors = match crate::factory::config::instructors(self, repo)? {
            Ok(instructors) => instructors,
            Err(why) => return Ok(Retried::NoInstructors(why)),
        };
        if self.text_check(repo, issue, since, &instructors, &[])? != TextCheck::Unchanged {
            return Ok(Retried::TextNotApproved);
        }
        self.lock().repo_mut(repo)?.move_to(issue, State::Ready)?;
        Ok(Retried::Ready)
    }

    fn add_own_comment(
        &self,
        repo: &str,
        issue: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        let mut hub = self.lock();
        let id = hub.comment_id();
        let at = hub.repo_mut(repo)?;
        if !at.issues.contains_key(&issue) && !at.pulls.contains_key(&issue) {
            return Err(not_found());
        }
        at.comments.entry(issue).or_default().push(IssueComment {
            id,
            author: Some(self.login.clone()),
            body: body.text().to_owned(),
            created_at: stamp(id),
        });
        Ok(())
    }
}

impl Tracker for FakeGitHub {
    fn label_writes(&self, repo: &str) -> u64 {
        self.lock()
            .repos
            .get(&key(repo))
            .map_or(0, |at| at.label_writes)
    }

    fn snapshot(&self, repo: &str, read_at: Duration) -> Result<IssueSnapshot, TrackerError> {
        self.read(Op::Snapshot, String::new(), repo, |at| {
            Ok(IssueSnapshot {
                read_at,
                label_writes: at.label_writes,
                issues: at
                    .issues
                    .iter()
                    .filter(|(_, issue)| {
                        !issue.closed && issue.labels.iter().any(|l| l.starts_with(State::PREFIX))
                    })
                    .map(|(number, issue)| SnapshotIssue {
                        number: *number,
                        title: issue.title.clone(),
                        body: issue.body.clone(),
                        updated_at: "2026-01-01T00:00:00Z".into(),
                        author: issue.author.clone(),
                        assignees: issue.assignees.clone(),
                        labels: issue.labels.clone(),
                    })
                    .collect(),
                cut: false,
            })
        })
    }

    fn list_issues(&self, repo: &str, state: State) -> Result<Listing<IssueSummary>, TrackerError> {
        self.read(Op::ListIssues, state.label().to_owned(), repo, |at| {
            Ok(Listing {
                items: at
                    .issues
                    .iter()
                    .filter(|(_, issue)| {
                        !issue.closed && issue.labels.iter().any(|l| l == state.label())
                    })
                    .map(|(number, issue)| IssueSummary {
                        number: *number,
                        title: issue.title.clone(),
                        assignees: issue.assignees.clone(),
                        labels: issue.labels.clone(),
                    })
                    .collect(),
                cut: false,
            })
        })
    }

    fn issue(&self, repo: &str, number: u64) -> Result<IssueDetail, TrackerError> {
        self.read(Op::Issue, number.to_string(), repo, |at| {
            let issue = at.issue(number)?;
            Ok(IssueDetail {
                number,
                title: issue.title.clone(),
                body: issue.body.clone(),
                labels: issue.labels.clone(),
                assignees: issue.assignees.clone(),
                author: issue.author.clone(),
                state: factory_state(&issue.labels),
                closed: issue.closed,
            })
        })
    }

    fn issue_labels(
        &self,
        repo: &str,
        numbers: &[u64],
    ) -> Result<BTreeMap<u64, IssueLabels>, TrackerError> {
        self.read(
            Op::IssueLabels,
            numbers
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(","),
            repo,
            |at| {
                Ok(numbers
                    .iter()
                    .filter_map(|number| {
                        at.issues.get(number).map(|issue| {
                            (
                                *number,
                                IssueLabels {
                                    number: *number,
                                    labels: issue.labels.clone(),
                                    closed: issue.closed,
                                },
                            )
                        })
                    })
                    .collect())
            },
        )
    }

    fn approval(
        &self,
        repo: &str,
        issue: u64,
        instructors: &[String],
        bots: &[String],
    ) -> Result<Approval, TrackerError> {
        let line = format!("{issue} {}", joined(instructors));
        self.read(Op::Approval, line, repo, |at| {
            Ok(judge_approval(
                &at.issue(issue)?.history,
                State::Ready.label(),
                instructors,
                bots,
            ))
        })
    }

    fn claimed_approval(
        &self,
        repo: &str,
        issue: u64,
        identity: &FactoryIdentity,
        instructors: &[String],
    ) -> Result<Approval, TrackerError> {
        let line = format!("{issue} {}", joined(instructors));
        self.read(Op::ClaimedApproval, line, repo, |at| {
            Ok(judge_claimed_approval(
                &at.issue(issue)?.history,
                State::Ready.label(),
                identity,
                instructors,
            ))
        })
    }

    fn text_check(
        &self,
        repo: &str,
        issue: u64,
        since: &str,
        instructors: &[String],
        bots: &[String],
    ) -> Result<TextCheck, TrackerError> {
        let line = format!("{issue} {since} {}", joined(instructors));
        self.read(Op::TextCheck, line, repo, |at| {
            let history = &at.issue(issue)?.history;
            Ok(text_changes_since(
                history,
                since,
                instructors,
                bots,
                timeline_reaches(history, since),
            ))
        })
    }

    fn text_edited_since(&self, repo: &str, issue: u64, since: &str) -> Result<bool, TrackerError> {
        self.read(
            Op::TextEditedSince,
            format!("{issue} {since}"),
            repo,
            |at| Ok(edited_since(&at.issue(issue)?.history, since)),
        )
    }

    fn merged_hold(
        &self,
        repo: &str,
        issue: u64,
        prs: &BTreeSet<u64>,
        branches: &BTreeSet<String>,
        instructors: &[String],
    ) -> Result<MergedHold, TrackerError> {
        if prs.is_empty() && branches.is_empty() {
            return Ok(MergedHold::Clear);
        }
        self.read(Op::MergedHold, issue.to_string(), repo, |at| {
            let history = &at.issue(issue)?.history;
            let merges = at
                .pulls
                .iter()
                .filter(|(number, fake)| {
                    fake.pull.merged
                        && (prs.contains(number)
                            || !fake.pull.cross_repository
                                && branches.contains(&fake.pull.head_ref))
                })
                .map(|(number, _)| MergedPull {
                    number: *number,
                    merged_at: at
                        .merged_at
                        .get(number)
                        .cloned()
                        .unwrap_or_else(|| MERGED_AT.to_owned()),
                });
            let body = BodyHistory {
                last_edited_at: history.last_edited_at.clone(),
                editor: history.editor.clone(),
                user_content_edits: history.user_content_edits.clone(),
            };
            Ok(judge_merged_hold(merges, &body, instructors))
        })
    }

    fn open_blockers(&self, repo: &str, issue: u64) -> Result<Vec<Blocker>, TrackerError> {
        self.call(Op::OpenBlockers, issue.to_string(), || {
            self.open_blockers_of(repo, issue)
        })
    }

    fn text_blockers(
        &self,
        repo: &str,
        issue: u64,
        body: &str,
    ) -> Result<Vec<Blocker>, TrackerError> {
        self.call(Op::TextBlockers, issue.to_string(), || {
            self.text_blockers_of(repo, body)
        })
    }

    fn activity_since(
        &self,
        repo: &str,
        issue: u64,
        since: &str,
        instructors: &[String],
    ) -> Result<Activity, TrackerError> {
        let line = format!("{issue} {since} {}", joined(instructors));
        self.read(Op::ActivitySince, line, repo, |at| {
            Ok(at.issue(issue)?.activity.clone())
        })
    }

    fn pr_feedback(
        &self,
        repo: &str,
        pr: u64,
        since: &str,
        floor: &str,
        instructors: &[String],
    ) -> Result<Vec<Feedback>, TrackerError> {
        let line = format!("{pr} {since} {floor} {}", joined(instructors));
        self.read(Op::PrFeedback, line, repo, |at| {
            let fake = at.pulls.get(&pr).ok_or_else(not_found)?;
            Ok(fake
                .feedback
                .iter()
                .filter(|item| {
                    item.created_at.as_str() > since
                        && item.created_at.as_str() >= floor
                        && is_instructor(Some(&item.author), instructors)
                })
                .cloned()
                .collect())
        })
    }

    fn pull_request(&self, repo: &str, number: u64) -> Result<Option<PullRequest>, TrackerError> {
        self.read(Op::PullRequest, number.to_string(), repo, |at| {
            Ok(at.pulls.get(&number).map(|fake| PullRequest {
                mergeable: at.mergeable(&fake.pull),
                ..fake.pull.clone()
            }))
        })
    }

    fn pull_request_text(&self, repo: &str, number: u64) -> Result<(String, String), TrackerError> {
        self.read(Op::PullRequestText, number.to_string(), repo, |at| {
            let fake = at.pulls.get(&number).ok_or_else(not_found)?;
            Ok((fake.title.clone(), fake.body.clone()))
        })
    }

    fn pull_request_summary(&self, repo: &str, number: u64) -> Result<PullSummary, TrackerError> {
        self.read(Op::PullRequestSummary, number.to_string(), repo, |at| {
            let fake = at.pulls.get(&number).ok_or_else(not_found)?;
            let state = match (fake.pull.merged, fake.pull.open) {
                (true, _) => PrState::Merged,
                (false, true) => PrState::Open,
                (false, false) => PrState::Closed,
            };
            Ok(PullSummary {
                pr: crate::workspaces::PullRequest {
                    number,
                    title: fake.title.clone(),
                    url: crate::factory::pull_url(repo, number),
                    state,
                    draft: fake.pull.is_draft,
                    checks: fake.checks,
                    review: fake.review,
                    head: fake.pull.head_sha.clone(),
                },
                checks_running: fake.checks_running || fake.checks == Checks::Pending,
                mergeable: at.mergeable(&fake.pull),
                base: fake.pull.base_ref.clone(),
                added: 0,
                removed: 0,
                changed: fake.files.len() as u64,
                files: fake
                    .files
                    .iter()
                    .map(|file| PullFile {
                        path: file.filename.clone(),
                        added: 0,
                        removed: 0,
                    })
                    .collect(),
            })
        })
    }

    fn open_pull_requests_on_head(
        &self,
        repo: &str,
        head: &str,
    ) -> Result<Vec<OpenPullRequest>, TrackerError> {
        self.read(Op::OpenPullRequestsOnHead, head.to_owned(), repo, |at| {
            Ok(at.open_pulls(|fake| fake.pull.head_ref == head, repo, &self.login))
        })
    }

    fn branch_merged(&self, repo: &str, branch: &str) -> Result<bool, TrackerError> {
        self.read(Op::BranchMerged, branch.to_owned(), repo, |at| {
            Ok(at.pulls.values().any(|fake| {
                fake.pull.merged && !fake.pull.cross_repository && fake.pull.head_ref == branch
            }))
        })
    }

    fn open_pull_requests_closing(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Vec<OpenPullRequest>, TrackerError> {
        self.read(Op::OpenPullRequestsClosing, issue.to_string(), repo, |at| {
            Ok(at.open_pulls(
                |fake| fake.closes.contains(&issue) && fake.pull.base_ref == at.default_branch,
                repo,
                &self.login,
            ))
        })
    }

    fn checks(
        &self,
        repo: &str,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError> {
        self.read(Op::Checks, sha.to_owned(), repo, |at| {
            Ok(checks_named(at.checks.get(sha), names))
        })
    }

    fn pull_request_files(&self, repo: &str, pr: u64) -> Result<ChangedFiles, TrackerError> {
        self.read(Op::PullRequestFiles, pr.to_string(), repo, |at| {
            let fake = at.pulls.get(&pr).ok_or_else(not_found)?;
            Ok(ChangedFiles {
                files: fake.files.clone(),
                complete: true,
            })
        })
    }

    fn pull_request_change(&self, repo: &str, pr: u64) -> Result<PullChange, TrackerError> {
        self.read(Op::PullRequestChange, pr.to_string(), repo, |at| {
            let fake = at.pulls.get(&pr).ok_or_else(not_found)?;
            Ok(PullChange {
                title: fake.title.clone(),
                files: fake
                    .files
                    .iter()
                    .map(|file| PullFile {
                        path: file.filename.clone(),
                        added: 1,
                        removed: 0,
                    })
                    .collect(),
            })
        })
    }

    fn actions_checks(
        &self,
        repo: &str,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError> {
        self.read(Op::ActionsChecks, sha.to_owned(), repo, |at| {
            Ok(checks_named(at.actions_checks.get(sha), names))
        })
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<BranchRules, TrackerError> {
        self.read(Op::BranchRules, branch.to_owned(), repo, |at| {
            Ok(at.branch_rules.get(branch).cloned().unwrap_or_default())
        })
    }

    fn ruleset(&self, repo: &str, id: u64) -> Result<RulesetView, TrackerError> {
        self.read(Op::Ruleset, id.to_string(), repo, |at| {
            at.rulesets.get(&id).cloned().ok_or_else(not_found)
        })
    }

    fn pull_to_merge(&self, repo: &str, pr: u64) -> Result<PullToMerge, TrackerError> {
        let login = self.login.clone();
        self.write(Op::PullToMerge, pr.to_string(), repo, |at| {
            let test_merge = at.test_merge(pr);
            let pull = &at.pulls.get(&pr).ok_or_else(not_found)?.pull;
            let merge = at.merges.get(&pr);
            let author = at.authors.get(&pr).cloned();
            Ok(PullToMerge {
                author: Some(author.unwrap_or_else(|| person(&login))),
                open: pull.open,
                draft: pull.is_draft,
                merged: pull.merged,
                merged_by: merge.map(|(by, _)| by.clone()),
                merge_commit_sha: merge.map(|(_, sha)| sha.clone()).or(test_merge),
                head_sha: pull.head_sha.clone(),
                head_repo: Some(if pull.cross_repository {
                    "stranger/fork".to_owned()
                } else {
                    repo.to_owned()
                }),
                base_ref: pull.base_ref.clone(),
                mergeable: at.mergeable(pull),
            })
        })
    }

    fn workflow_run(&self, repo: &str, check_url: &str) -> Result<WorkflowRun, TrackerError> {
        self.read(Op::WorkflowRun, check_url.to_owned(), repo, |at| {
            at.workflow_runs
                .get(check_url)
                .cloned()
                .ok_or_else(not_found)
        })
    }

    fn pull_head(&self, repo: &str, pr: u64) -> Result<PullHead, TrackerError> {
        self.read(Op::PullHead, pr.to_string(), repo, |at| {
            if let Some(head) = at.pull_heads.get(&pr) {
                return Ok(head.clone());
            }
            let pull = &at.pulls.get(&pr).ok_or_else(not_found)?.pull;
            Ok(PullHead {
                branch: pull.head_ref.clone(),
                retargeted: false,
                shared: false,
                gone: false,
            })
        })
    }

    fn review_state(
        &self,
        repo: &str,
        pr: u64,
        bots: &[String],
    ) -> Result<ReviewState, TrackerError> {
        self.lock().review_bots.push(bots.to_vec());
        self.read(Op::ReviewState, pr.to_string(), repo, |at| {
            Ok(at.review_states.get(&pr).cloned().unwrap_or_default())
        })
    }

    fn instructor_wrote(
        &self,
        repo: &str,
        issue: u64,
        pr: u64,
        instructors: &[String],
    ) -> Result<InstructorWords, TrackerError> {
        let line = format!("{issue} {pr} {}", joined(instructors));
        self.read(Op::InstructorWrote, line, repo, |at| {
            Ok(at
                .written_on
                .get(&pr)
                .copied()
                .unwrap_or(InstructorWords::Nothing))
        })
    }

    fn squash_message(&self, repo: &str, pr: u64) -> Result<String, TrackerError> {
        self.read(Op::SquashMessage, pr.to_string(), repo, |at| {
            let title = &at.pulls.get(&pr).ok_or_else(not_found)?.title;
            let messages = at.commit_messages.get(&pr);
            Ok(messages.map_or_else(
                || format!("* {title}"),
                |messages| super::write::squash_body(messages.iter().map(String::as_str)),
            ))
        })
    }

    fn squash_merge(
        &self,
        repo: &str,
        pr: u64,
        sha: &str,
        message: &str,
    ) -> Result<SquashMerge, TrackerError> {
        let login = self.login.clone();
        let line = format!("{pr} {sha} {message}");
        self.write(Op::SquashMerge, line, repo, |at| {
            if let Some((branch, tip)) = at.move_before_send.take() {
                at.move_tip(&branch, &tip);
            }
            if let Some((branch, tip)) = at.move_during_send.take() {
                at.move_tip(&branch, &tip);
                return Ok(SquashMerge::Refused {
                    message: BASE_MOVED.into(),
                });
            }
            let refusal = at.refusals.get(&pr).cloned();
            let pull = &at.pull_mut(pr)?.pull;
            let refusal = refusal.or_else(|| {
                if !pull.open || pull.is_draft {
                    Some("Pull Request is not mergeable".to_owned())
                } else if !pull.head_sha.eq_ignore_ascii_case(sha) {
                    Some("Head branch was modified. Review and try the merge again.".to_owned())
                } else {
                    None
                }
            });
            if let Some(message) = refusal {
                return Ok(SquashMerge::Refused { message });
            }
            at.squash(pr, person(&login))
        })
    }

    fn default_branch(&self, repo: &str) -> Result<String, TrackerError> {
        self.read(Op::DefaultBranch, String::new(), repo, |at| {
            Ok(at.default_branch.clone())
        })
    }

    fn branch_tip(&self, repo: &str, branch: &str) -> Result<String, TrackerError> {
        self.read(Op::BranchTip, branch.to_owned(), repo, |at| {
            at.tips.get(branch).cloned().ok_or_else(not_found)
        })
    }

    fn file_at(&self, repo: &str, path: &str, sha: &str) -> Result<String, TrackerError> {
        self.read(Op::FileAt, format!("{path} {sha}"), repo, |at| {
            at.files
                .get(&(path.to_owned(), sha.to_owned()))
                .cloned()
                .ok_or_else(not_found)
        })
    }

    fn set_state(&self, repo: &str, issue: u64, state: State) -> Result<(), TrackerError> {
        self.write(
            Op::SetState,
            format!("{issue} {}", state.label()),
            repo,
            |at| at.move_to(issue, state),
        )
    }

    fn set_issue_label(
        &self,
        repo: &str,
        issue: u64,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError> {
        self.write(
            Op::SetIssueLabel,
            format!("{issue} {label} {on}"),
            repo,
            |at| at.set_label(issue, label, on),
        )
    }

    fn retry_stuck(&self, repo: &str, issue: u64, since: &str) -> Result<Retried, TrackerError> {
        self.call(Op::RetryStuck, format!("{issue} {since}"), || {
            self.quietly(|| self.retry_stuck_of(repo, issue, since))
        })
    }

    fn assign(&self, repo: &str, issue: u64, login: &str) -> Result<(), TrackerError> {
        self.write(Op::Assign, format!("{issue} {login}"), repo, |at| {
            let known = at.issue_mut(issue)?;
            if !known.assignees.iter().any(|a| a == login) {
                known.assignees.push(login.to_owned());
            }
            Ok(())
        })
    }

    fn unassign(&self, repo: &str, issue: u64, login: &str) -> Result<(), TrackerError> {
        self.write(Op::Unassign, format!("{issue} {login}"), repo, |at| {
            at.issue_mut(issue)?.assignees.retain(|a| a != login);
            Ok(())
        })
    }

    fn issue_comments(&self, repo: &str, issue: u64) -> Result<Vec<IssueComment>, TrackerError> {
        self.read(Op::IssueComments, issue.to_string(), repo, |at| {
            if !at.issues.contains_key(&issue) && !at.pulls.contains_key(&issue) {
                return Err(not_found());
            }
            Ok(at.comments.get(&issue).cloned().unwrap_or_default())
        })
    }

    fn instructor_comments(
        &self,
        repo: &str,
        issue: u64,
        instructors: &[String],
    ) -> Result<InstructorComments, TrackerError> {
        self.read(Op::InstructorComments, issue.to_string(), repo, |at| {
            let history = &at.issue(issue)?.history;
            let mut comments: Vec<(u64, InstructorComment)> = at
                .comments
                .get(&issue)
                .into_iter()
                .flatten()
                .filter_map(|comment| {
                    let author = comment.author.clone()?;
                    let (typename, at_ms) = at
                        .typed
                        .get(&comment.id)
                        .cloned()
                        .unwrap_or_else(|| ("User".into(), comment.id * 1_000));
                    let edit = at.comment_edits.get(&comment.id);
                    let kept =
                        read::is_instructor_comment(&author, &typename, &comment.body, instructors)
                            && edit.is_none_or(|(editor, _)| {
                                read::is_instructor(Some(editor), instructors)
                            });
                    kept.then(|| {
                        (
                            at_ms,
                            InstructorComment {
                                author,
                                written_at: utc(at_ms),
                                edited_at: edit.map(|(_, at)| at.clone()),
                                body: comment.body.clone(),
                            },
                        )
                    })
                })
                .collect();
            comments.sort_by_key(|(at_ms, _)| *at_ms);
            let comments: Vec<InstructorComment> =
                comments.into_iter().map(|(_, comment)| comment).collect();
            let body_edited_at = comments.first().and_then(|oldest| {
                read::instructors_body_edit(
                    &history.user_content_edits,
                    history.last_edited_at.as_deref(),
                    history.editor.as_ref(),
                    &oldest.written_at,
                    instructors,
                )
            });
            Ok(InstructorComments {
                comments,
                body_edited_at,
            })
        })
    }

    fn typed_comments(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Vec<crate::factory::council::Comment>, TrackerError> {
        self.read(Op::TypedComments, issue.to_string(), repo, |at| {
            if !at.issues.contains_key(&issue) && !at.pulls.contains_key(&issue) {
                return Err(not_found());
            }
            let comments = at.comments.get(&issue).cloned().unwrap_or_default();
            Ok(comments
                .into_iter()
                .map(|comment| {
                    let (typename, at_ms) = at
                        .typed
                        .get(&comment.id)
                        .cloned()
                        .unwrap_or_else(|| ("User".into(), comment.id * 1_000));
                    crate::factory::council::Comment {
                        author: comment.author,
                        typename,
                        at_ms,
                        body: comment.body,
                    }
                })
                .collect())
        })
    }

    fn label_names(&self, repo: &str) -> Result<Vec<String>, TrackerError> {
        self.read(Op::LabelNames, String::new(), repo, |at| {
            Ok(at.labels.clone())
        })
    }

    fn create_label(&self, repo: &str, name: &str, _: &str, _: &str) -> Result<(), TrackerError> {
        self.write(Op::CreateLabel, name.to_owned(), repo, |at| {
            if at.labels.iter().any(|known| known == name) {
                return Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: format!("label with name \"{name}\" already exists"),
                });
            }
            at.labels.push(name.to_owned());
            Ok(())
        })
    }

    fn ensure_labels(&self, repo: &str) -> Result<Vec<State>, TrackerError> {
        self.call(Op::EnsureLabels, String::new(), || {
            self.quietly(|| super::write::ensure_labels(self, repo))
        })
    }

    fn mark_pr_ready(&self, repo: &str, pr: u64) -> Result<(), TrackerError> {
        self.write(Op::MarkPrReady, pr.to_string(), repo, |at| {
            at.pull_mut(pr)?.pull.is_draft = false;
            Ok(())
        })
    }

    fn mark_pr_draft(&self, repo: &str, pr: u64) -> Result<(), TrackerError> {
        self.write(Op::MarkPrDraft, pr.to_string(), repo, |at| {
            at.pull_mut(pr)?.pull.is_draft = true;
            Ok(())
        })
    }

    fn merge_pull_request(
        &self,
        repo: &str,
        pr: u64,
        sha: &str,
        may_send: &mut dyn FnMut() -> bool,
    ) -> Result<bool, TrackerError> {
        if !may_send() {
            return Ok(false);
        }
        self.write(Op::MergePullRequest, format!("{pr} {sha}"), repo, |at| {
            let pull = &mut at.pull_mut(pr)?.pull;
            if pull.merged {
                return Ok(true);
            }
            if !pull.open {
                return Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: "the pull request is closed".into(),
                });
            }
            if !pull.head_sha.eq_ignore_ascii_case(sha) {
                return Err(TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: "Head branch was modified. Review and try the merge again.".into(),
                });
            }
            pull.merged = true;
            pull.open = false;
            Ok(true)
        })
    }

    fn put_file(
        &self,
        repo: &str,
        from_sha: &str,
        branch: &str,
        path: &str,
        _: &str,
        _: &str,
    ) -> Result<(), TrackerError> {
        self.write(
            Op::PutFile,
            format!("{branch} {path} {from_sha}"),
            repo,
            |at| {
                at.tips.insert(branch.to_owned(), from_sha.to_owned());
                Ok(())
            },
        )
    }

    fn open_pull_request(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(u64, String), TrackerError> {
        self.write(Op::OpenPullRequest, format!("{head} {base}"), repo, |at| {
            let number = at
                .issues
                .keys()
                .chain(at.pulls.keys())
                .max()
                .map_or(1, |last| last + 1);
            let head_sha = at.tips.get(head).cloned().unwrap_or_default();
            let mut opened = FakePull::new(number, head, &head_sha);
            opened.pull.is_draft = false;
            opened.pull.base_ref = base.to_owned();
            opened.title = title.to_owned();
            opened.body = body.to_owned();
            at.pulls.insert(number, opened);
            Ok((number, crate::factory::pull_url(repo, number)))
        })
    }

    fn create_issue_comment(
        &self,
        repo: &str,
        issue: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        self.call(
            Op::CreateIssueComment,
            format!("{issue} {}", body.text()),
            || self.add_own_comment(repo, issue, body),
        )
    }

    fn create_pr_comment(
        &self,
        repo: &str,
        pr: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        self.write(
            Op::CreatePrComment,
            format!("{pr} {}", body.text()),
            repo,
            |at| {
                if !at.pulls.contains_key(&pr) {
                    return Err(not_found());
                }
                at.pr_comments
                    .entry(pr)
                    .or_default()
                    .push(body.text().to_owned());
                Ok(())
            },
        )
    }

    fn edit_issue_comment(
        &self,
        repo: &str,
        id: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        self.write(
            Op::EditIssueComment,
            format!("{id} {}", body.text()),
            repo,
            |at| {
                let comment = at
                    .comments
                    .values_mut()
                    .flatten()
                    .find(|comment| comment.id == id)
                    .ok_or_else(not_found)?;
                comment.body = body.text().to_owned();
                Ok(())
            },
        )
    }

    fn create_queue_ref(
        &self,
        repo: &str,
        branch: &str,
        sha: &str,
    ) -> Result<QueueRef, TrackerError> {
        queue_branch(branch)?;
        full_id(sha)?;
        self.write(Op::CreateQueueRef, format!("{branch} {sha}"), repo, |at| {
            if let Some(message) = at.queue_ref_refusal.take() {
                return Ok(QueueRef::Refused { message });
            }
            if at.tips.contains_key(branch) {
                return Ok(QueueRef::Exists);
            }
            if at.known(sha).is_none() {
                return Ok(QueueRef::Refused {
                    message: "Object does not exist".into(),
                });
            }
            at.tips.insert(branch.to_owned(), sha.to_owned());
            Ok(QueueRef::Made)
        })
    }

    fn cancel_pull_runs(&self, repo: &str, sha: &str) -> Result<usize, TrackerError> {
        full_id(sha)?;
        self.write(Op::CancelPullRuns, sha.to_owned(), repo, |at| {
            Ok(at.turn_checks(sha, |check| check.state == CheckState::Pending, cancelled))
        })
    }

    fn rerun_cancelled_pull_runs(&self, repo: &str, sha: &str) -> Result<usize, TrackerError> {
        full_id(sha)?;
        self.write(Op::RerunCancelledPullRuns, sha.to_owned(), repo, |at| {
            Ok(at.turn_checks(sha, |check| check.conclusion == CANCELLED, pending_again))
        })
    }

    fn cancel_queue_runs(&self, repo: &str, branch: &str) -> Result<usize, TrackerError> {
        if !branch.starts_with(CANDIDATES) {
            return Ok(0);
        }
        queue_branch(branch)?;
        self.write(Op::CancelQueueRuns, branch.to_owned(), repo, |at| {
            Ok(at.cancel_push_runs(branch))
        })
    }

    fn delete_queue_ref(&self, repo: &str, branch: &str) -> Result<QueueRefGone, TrackerError> {
        queue_branch(branch)?;
        self.write(Op::DeleteQueueRef, branch.to_owned(), repo, |at| {
            let Some(old) = at.tips.remove(branch) else {
                return Ok(QueueRefGone::Missing);
            };
            at.learn(&old);
            Ok(QueueRefGone::Deleted)
        })
    }

    fn merge_into_queue_ref(
        &self,
        repo: &str,
        branch: &str,
        base: &str,
        head: &str,
    ) -> Result<QueueMerge, TrackerError> {
        queue_branch(branch)?;
        full_id(base)?;
        full_id(head)?;
        let line = format!("{branch} {base} {head}");
        self.write(Op::MergeIntoQueueRef, line, repo, |at| {
            at.merge_into_ref(branch, base, head)
        })
    }

    fn commit_tree(
        &self,
        repo: &str,
        tree: &str,
        parent: &str,
        message: &str,
    ) -> Result<TreeCommit, TrackerError> {
        full_id(tree)?;
        full_id(parent)?;
        let line = format!("{tree} {parent} {message}");
        self.write(Op::CommitTree, line, repo, |at| {
            if let Some(message) = at.commit_refusal.take() {
                return Ok(TreeCommit::Refused { message });
            }
            if !at.trees.contains_key(tree) {
                return Ok(TreeCommit::Refused {
                    message: "Tree SHA does not exist".into(),
                });
            }
            if at.known(parent).is_none() {
                return Ok(TreeCommit::Refused {
                    message: "Parent SHA does not exist or is not a commit object".into(),
                });
            }
            let sha = at.fresh_id("commit");
            let shape = CommitShape {
                tree: tree.to_owned(),
                parents: vec![parent.to_owned()],
            };
            at.commits.insert(sha.clone(), shape);
            Ok(TreeCommit::Made { sha })
        })
    }

    fn commit_shape(&self, repo: &str, sha: &str) -> Result<CommitShape, TrackerError> {
        full_id(sha)?;
        self.write(Op::CommitShape, sha.to_owned(), repo, |at| {
            at.known(sha).ok_or_else(not_found)
        })
    }

    fn tree_links(&self, repo: &str, sha: &str) -> Result<Option<BTreeSet<String>>, TrackerError> {
        full_id(sha)?;
        self.write(Op::TreeLinks, sha.to_owned(), repo, |at| {
            at.known(sha).ok_or_else(not_found)?;
            Ok(at
                .links
                .get(sha)
                .cloned()
                .unwrap_or_else(|| Some(BTreeSet::new())))
        })
    }

    fn compare_commits(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Comparison, TrackerError> {
        full_id(base)?;
        full_id(head)?;
        self.write(Op::CompareCommits, format!("{base} {head}"), repo, |at| {
            at.compare(base, head)
        })
    }

    fn has_pull_label(&self, repo: &str, pr: u64, label: &str) -> Result<bool, TrackerError> {
        plain_label(label)?;
        self.write(Op::HasPullLabel, format!("{pr} {label}"), repo, |at| {
            let held = at.labels_of_pull(pr)?;
            Ok(held.iter().any(|name| name.eq_ignore_ascii_case(label)))
        })
    }

    fn queue_refs(&self, repo: &str) -> Result<Vec<String>, TrackerError> {
        self.write(Op::QueueRefs, repo.to_owned(), repo, |at| {
            let names = at.tips.keys().map(|name| name.to_string());
            Ok(names.filter(|name| queue_branch(name).is_ok()).collect())
        })
    }

    fn set_pull_label(
        &self,
        repo: &str,
        pr: u64,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError> {
        plain_label(label)?;
        self.write(Op::SetPullLabel, format!("{pr} {label} {on}"), repo, |at| {
            let held = at.labels_of_pull(pr)?;
            let known = held.iter().any(|name| name.eq_ignore_ascii_case(label));
            if !on {
                held.retain(|name| !name.eq_ignore_ascii_case(label));
            } else if !known {
                held.push(label.to_owned());
            }
            Ok(())
        })
    }

    fn ref_checks(
        &self,
        repo: &str,
        sha: &str,
        event: &str,
        branch: &str,
        names: &[String],
    ) -> Result<Vec<RefCheck>, TrackerError> {
        let asked = RefAsked::new(sha, event, branch)?;
        let line = format!("{sha} {event} {branch} {}", joined(names));
        self.read(Op::RefChecks, line, repo, |at| {
            let runs = at.ref_runs.iter().map(|(run, _)| run.clone()).collect();
            asked.judge(runs, names, |run| {
                Ok(at
                    .ref_runs
                    .iter()
                    .find(|(known, _)| known.id == run.id)
                    .map(|(_, jobs)| jobs.clone())
                    .unwrap_or_default())
            })
        })
    }
}

const NO_FAKE_DIRECTOR: &str = "this fake names no director to post as";

impl Commenting for FakeGitHub {
    fn hide(&self, text: &str) -> String {
        (self.hider)(text)
    }

    fn director_could_post(&self) -> Result<(), NoPoster> {
        match self.lock().director {
            Some(_) => Ok(()),
            None => Err(NoPoster::Never(NO_FAKE_DIRECTOR.into())),
        }
    }

    fn director_poster(&self) -> Result<Arc<dyn DirectorPoster>, NoPoster> {
        let mut hub = self.lock();
        if let Some(left) = hub.director_later.checked_sub(1) {
            hub.director_later = left;
            return Err(NoPoster::Later(injected(
                Op::DirectorPost,
                "no token could be minted",
            )));
        }
        match hub.director.clone() {
            Some(login) => Ok(Arc::new(FakeDirector {
                login,
                hub: self.hub.clone(),
            })),
            None => Err(NoPoster::Never(NO_FAKE_DIRECTOR.into())),
        }
    }

    fn post_comment(&self, repo: &str, issue: u64, body: &str) -> Result<(), TrackerError> {
        self.call(Op::PostComment, format!("{issue} {body}"), || {
            self.quietly(|| super::write::post_comment(self, repo, issue, body))
        })
    }

    fn post_decision(
        &self,
        repo: &str,
        issue: u64,
        run: &RunId,
        body: &str,
    ) -> Result<(), TrackerError> {
        self.call(Op::PostComment, format!("{issue} {body}"), || {
            self.quietly(|| super::write::post_decision(self, repo, issue, run, body))
        })
    }

    fn comment_on_pr(&self, repo: &str, pr: u64, body: &str) -> Result<(), TrackerError> {
        self.call(Op::CommentOnPr, format!("{pr} {body}"), || {
            self.quietly(|| super::write::comment_on_pr(self, repo, pr, body))
        })
    }

    fn upsert_status_comment(
        &self,
        repo: &str,
        issue: u64,
        identity: &FactoryIdentity,
        body: &str,
    ) -> Result<(), TrackerError> {
        self.call(Op::UpsertStatusComment, format!("{issue} {body}"), || {
            self.quietly(|| super::write::upsert_status_comment(self, repo, issue, identity, body))
        })
    }

    fn post_claim(
        &self,
        repo: &str,
        issue: u64,
        run: &RunId,
        target: &Target,
        mode: TurnMode,
    ) -> Result<(), TrackerError> {
        self.call(Op::PostClaim, issue.to_string(), || {
            self.quietly(|| super::write::post_claim(self, repo, issue, run, target, mode))
        })
    }

    fn newest_own(
        &self,
        repo: &str,
        issue: u64,
        identity: &FactoryIdentity,
    ) -> Result<Option<OwnComment>, TrackerError> {
        self.call(Op::NewestOwn, issue.to_string(), || {
            self.quietly(|| super::write::newest_own(self, repo, issue, identity))
        })
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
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
        let tracker: std::sync::Arc<dyn Gh> = fake.clone();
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
#[cfg(not(macos_check))]
mod fake_tracker_as_gh {
    use std::sync::Arc;

    use super::FakeTracker;
    use crate::factory::github::{Answer, Gh, Hiding, Tracker, TrackerError};
    use crate::factory::lifecycle::State;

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

    struct Labelled(FakeTracker);

    impl Labelled {
        fn fake(&self) -> &FakeTracker {
            &self.0
        }
    }

    impl Tracker for Labelled {
        crate::factory::github::forward_tracker!(fake => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, merged_hold, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, default_branch, branch_tip, file_at, set_state, set_issue_label, retry_stuck, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, merge_pull_request, put_file, open_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

        fn label_names(&self, _: &str) -> Result<Vec<String>, TrackerError> {
            Ok(State::ALL
                .iter()
                .map(|state| state.label().to_string())
                .collect())
        }
    }

    #[test]
    fn a_forwarded_ensure_labels_reads_the_labels_the_wrapper_answers() {
        let labelled = Labelled(FakeTracker::new());
        assert!(labelled.ensure_labels("o/r").unwrap().is_empty());
        assert!(labelled.0.calls().is_empty());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod fake_github {
    use std::sync::Arc;
    use std::time::Duration;

    use foundry_proto::factory::{RunId, TurnMode};
    use foundry_proto::ids::MachineId;

    use super::{FakeGitHub, FakeIssue, FakePull, Op, approval_history};
    use crate::factory::github::read::ApprovalIssue;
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
            bots: Vec::new(),
        }
    }

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new(LOGIN, Arc::new(|text: &str| text.to_owned()));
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

    fn is_not_found(error: &TrackerError) -> bool {
        matches!(error, TrackerError::NotFound { .. })
    }

    fn instructors() -> Vec<String> {
        vec!["alice".into()]
    }

    fn edited_by_a_stranger() -> ApprovalIssue {
        approval_history(
            "2026-01-01T00:00:00Z",
            "alice",
            &[("2026-01-01T00:05:00Z", "mallory")],
        )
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
    fn set_state_writes_nothing_when_the_label_is_there_and_no_other_factory_label_is() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &["factory:building", "help wanted"]));
        hub.set_state(REPO, 6, State::Building).unwrap();
        assert_eq!(
            hub.issue(REPO, 6).unwrap().labels,
            ["factory:building", "help wanted"]
        );
        assert_eq!(hub.label_writes(REPO), 0);
    }

    #[test]
    fn set_state_removes_a_stale_factory_label_and_keeps_the_others_in_place() {
        let hub = hub();
        hub.put_issue(
            REPO,
            6,
            labelled("t", &["factory:building", "bug", "factory:stuck"]),
        );
        hub.set_state(REPO, 6, State::Building).unwrap();
        assert_eq!(
            hub.issue(REPO, 6).unwrap().labels,
            ["factory:building", "bug"]
        );
        assert_eq!(hub.label_writes(REPO), 1);
    }

    #[test]
    fn a_stuck_issue_is_retried_only_when_its_text_is_as_approved() {
        let hub = hub();
        hub.set_tip(REPO, "main", TIP);
        hub.put_file(
            REPO,
            ".dw/config.yml",
            TIP,
            "factory:\n  instructors: [alice]\n  base: main\n  provision: []\n  gate: [\"true\"]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n",
        );
        hub.put_issue(REPO, 1, labelled("stuck", &["factory:stuck"]));
        hub.put_issue(REPO, 2, labelled("ready", &["factory:ready"]));
        hub.put_issue(
            REPO,
            3,
            FakeIssue {
                history: edited_by_a_stranger(),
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
    fn the_judged_reads_judge_the_history_the_issue_was_given() {
        let hub = hub();
        let activity = Activity {
            comments: vec![],
            body_edit: None,
            dropped: vec![],
        };
        let blocker = Blocker {
            repo: REPO.into(),
            number: 2,
            readable: true,
        };
        hub.put_issue(
            REPO,
            1,
            FakeIssue {
                history: edited_by_a_stranger(),
                blocked_by: vec![blocker.clone()],
                activity: activity.clone(),
                ..labelled("t", &["factory:ready"])
            },
        );
        hub.put_issue(REPO, 2, labelled("blocker", &[]));
        hub.put_issue(REPO, 5, labelled("t", &[]));
        let refused = Approval::Refused(Refusal::EditedAfterLabel {
            labeled_at: "2026-01-01T00:00:00Z".into(),
        });
        assert_eq!(hub.approval(REPO, 1, &instructors(), &[]).unwrap(), refused);
        assert_eq!(
            hub.claimed_approval(REPO, 1, &identity(), &instructors())
                .unwrap(),
            refused
        );
        assert_eq!(
            hub.approval(REPO, 5, &instructors(), &[]).unwrap(),
            Approval::Refused(Refusal::LabelNotFound)
        );
        assert_eq!(
            hub.text_check(REPO, 1, "2026-01-01T00:00:00Z", &instructors(), &[])
                .unwrap(),
            TextCheck::Changed
        );
        assert_eq!(
            hub.text_check(REPO, 5, "2026-01-01T00:00:00Z", &instructors(), &[])
                .unwrap(),
            TextCheck::Unchanged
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
                    readable: true,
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
                number: 7,
                readable: true,
            }]
        );
        assert_eq!(
            hub.text_blockers(REPO, 1, "## Depends on\n- #99\n")
                .unwrap(),
            [Blocker {
                repo: REPO.into(),
                number: 99,
                readable: false,
            }]
        );
    }

    #[test]
    fn a_posted_comment_is_hidden_marked_and_listed_as_the_logins_own() {
        let hub = FakeGitHub::new(
            LOGIN,
            Arc::new(|text: &str| text.replace("secret", "[hidden]")),
        );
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
    fn a_pull_request_it_opens_is_listed_on_its_head_and_the_next_one_gets_a_new_number() {
        let hub = hub();
        hub.put_pull(REPO, FakePull::new(7, "fac/6-1", HEAD));
        Tracker::put_file(
            &hub,
            REPO,
            TIP,
            "foundry/config-1",
            ".dw/config.yml",
            "a",
            "m",
        )
        .unwrap();
        let (first, url) = hub
            .open_pull_request(REPO, "foundry/config-1", "main", "title", "body")
            .unwrap();
        assert_eq!(first, 8);
        assert_eq!(url, "https://github.com/o/r/pull/8");
        let (second, _) = hub
            .open_pull_request(REPO, "foundry/config-1", "main", "title", "body")
            .unwrap();
        assert_eq!(second, 9);
        let opened = hub.pull_request(REPO, 8).unwrap().unwrap();
        assert_eq!(opened.head_ref, "foundry/config-1");
        assert_eq!(opened.base_ref, "main");
        assert_eq!(opened.head_sha, TIP);
        assert!(opened.open && !opened.is_draft);
        assert_eq!(
            hub.pull_request_text(REPO, 8).unwrap(),
            ("title".to_owned(), "body".to_owned())
        );
        let on_head = hub
            .open_pull_requests_on_head(REPO, "foundry/config-1")
            .unwrap();
        assert_eq!(on_head.iter().map(|p| p.number).collect::<Vec<_>>(), [8, 9]);
    }

    #[test]
    fn a_pull_request_onto_another_base_is_not_read_as_closing_the_issue() {
        let hub = hub();
        let mut release = FakePull::new(7, "fac/6-1", HEAD);
        release.pull.base_ref = "release".into();
        release.closes = vec![6];
        hub.put_pull(REPO, release);
        hub.put_pull(
            REPO,
            FakePull {
                closes: vec![6],
                ..FakePull::new(8, "fac/6-2", HEAD)
            },
        );
        let closing = hub.open_pull_requests_closing(REPO, 6).unwrap();
        assert_eq!(closing.iter().map(|p| p.number).collect::<Vec<_>>(), [8]);
        assert_eq!(closing[0].base_ref, "main");
    }

    #[test]
    fn a_pull_requests_title_and_body_are_read_by_number() {
        let hub = hub();
        hub.put_pull(
            REPO,
            FakePull {
                title: "Split the tracker".into(),
                body: "Closes #6".into(),
                ..FakePull::new(7, "fac/6-1", HEAD)
            },
        );
        assert_eq!(
            hub.pull_request_text(REPO, 7).unwrap(),
            ("Split the tracker".to_string(), "Closes #6".to_string())
        );
        assert!(is_not_found(&hub.pull_request_text(REPO, 99).unwrap_err()));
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

    mod the_pull_request_runs_of_a_commit {
        use super::*;

        fn check(name: &str, state: CheckState, conclusion: &str) -> CheckStatus {
            CheckStatus {
                name: name.into(),
                state,
                conclusion: conclusion.into(),
                url: None,
            }
        }

        fn states(hub: &FakeGitHub) -> Vec<(CheckState, String)> {
            let names = vec!["lint".to_string(), "test".to_string()];
            hub.actions_checks(REPO, HEAD, &names)
                .unwrap()
                .into_iter()
                .map(|check| (check.state, check.conclusion))
                .collect()
        }

        fn running() -> FakeGitHub {
            let hub = hub();
            hub.put_actions_checks(
                REPO,
                HEAD,
                vec![
                    check("lint", CheckState::Passed, "success"),
                    check("test", CheckState::Pending, "in_progress"),
                ],
            );
            hub
        }

        #[test]
        fn each_call_is_recorded_with_its_commit_and_leaves_the_checks_alone() {
            let hub = running();
            let before = states(&hub);
            hub.cancel_pull_runs(REPO, HEAD).unwrap();
            hub.rerun_cancelled_pull_runs(REPO, HEAD).unwrap();
            assert_eq!(states(&hub), before);
            let lines = hub.writes();
            assert_eq!(
                lines,
                vec![
                    (Op::CancelPullRuns, HEAD.to_string()),
                    (Op::RerunCancelledPullRuns, HEAD.to_string())
                ]
            );
        }

        #[test]
        fn a_cancel_turns_only_pending_checks_and_a_rerun_turns_them_back() {
            let hub = running();
            hub.cancels_turn_checks(REPO);
            let passed = (CheckState::Passed, "success".to_string());
            assert_eq!(hub.cancel_pull_runs(REPO, HEAD).unwrap(), 1);
            assert_eq!(
                states(&hub),
                vec![passed.clone(), (CheckState::Failed, "cancelled".into())]
            );
            assert_eq!(hub.rerun_cancelled_pull_runs(REPO, HEAD).unwrap(), 1);
            assert_eq!(
                states(&hub),
                vec![passed, (CheckState::Pending, "queued".into())]
            );
        }

        #[test]
        fn each_call_can_be_refused() {
            let hub = running();
            hub.fail(Op::CancelPullRuns, 1);
            hub.fail(Op::RerunCancelledPullRuns, 1);
            assert!(hub.cancel_pull_runs(REPO, HEAD).is_err());
            assert!(hub.rerun_cancelled_pull_runs(REPO, HEAD).is_err());
            assert!(hub.cancel_pull_runs(REPO, HEAD).is_ok());
            assert!(hub.rerun_cancelled_pull_runs(REPO, HEAD).is_ok());
        }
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
        hub.fail(Op::Issue, 1);
        assert!(matches!(
            hub.issue(REPO, 6).unwrap_err(),
            TrackerError::Other {
                kind: OtherKind::Failed,
                ..
            }
        ));
        assert_eq!(hub.issue(REPO, 6).unwrap().number, 6);
        hub.fail(Op::SetState, 1);
        assert!(matches!(
            hub.set_state(REPO, 6, State::Building).unwrap_err(),
            TrackerError::Other { .. }
        ));
        assert_eq!(hub.issue(REPO, 6).unwrap().state, Some(State::Ready));
        assert_eq!(hub.label_writes(REPO), 0);
    }

    #[test]
    fn an_injected_error_on_a_post_leaves_no_comment() {
        let hub = hub();
        hub.put_issue(REPO, 6, labelled("t", &[]));
        hub.fail(Op::PostComment, 1);
        assert!(matches!(
            hub.post_comment(REPO, 6, "x").unwrap_err(),
            TrackerError::Other { .. }
        ));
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

#[cfg(test)]
#[cfg(not(macos_check))]
mod fake_github_typed_calls {
    use std::sync::Arc;

    use super::{FakeGitHub, FakeIssue, FakePull, Op, approval_history};
    use crate::factory::github::read::{
        Activity, ApprovalIssue, Comment, FactoryIdentity, Feedback, FeedbackKind,
    };
    use crate::factory::github::{Commenting, MARKER, Tracker, TrackerError};
    use crate::factory::lifecycle::State;
    use crate::factory::lifecycle::approval::{Approval, Refusal, TextCheck};

    const REPO: &str = "o/r";
    const LOGIN: &str = "foundry-bot";
    const LABELED_AT: &str = "2026-10-04T10:00:00Z";

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new(LOGIN, Arc::new(|text: &str| text.to_owned()));
        hub.add_repo(REPO, "main");
        hub
    }

    fn history(labeled_by: &str, edits_by: &[(&str, &str)]) -> ApprovalIssue {
        approval_history(LABELED_AT, labeled_by, edits_by)
    }

    fn ready(history: ApprovalIssue) -> FakeIssue {
        FakeIssue {
            title: "t".into(),
            labels: vec![State::Ready.label().into()],
            history,
            ..FakeIssue::default()
        }
    }

    fn instructors() -> Vec<String> {
        vec!["alice".into()]
    }

    fn identity() -> FactoryIdentity {
        FactoryIdentity {
            logins: vec![LOGIN.into()],
            bots: Vec::new(),
        }
    }

    fn line(op: Op, text: &str) -> (Op, String) {
        (op, text.to_owned())
    }

    fn feedback(id: &str, author: &str, created_at: &str) -> Feedback {
        Feedback {
            id: id.into(),
            author: author.into(),
            kind: FeedbackKind::PrComment,
            created_at: created_at.into(),
            body: "please".into(),
            inline: vec![],
            inline_unread: 0,
        }
    }

    fn activity(body: &str) -> Activity {
        Activity {
            comments: vec![Comment {
                id: "c1".into(),
                author: "alice".into(),
                created_at: LABELED_AT.into(),
                body: body.into(),
            }],
            body_edit: None,
            dropped: vec![],
        }
    }

    #[test]
    fn every_call_is_logged_typed_and_in_order_a_refused_one_included() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.issue(REPO, 6).unwrap();
        hub.fail(Op::SetState, 1);
        hub.set_state(REPO, 6, State::Building).unwrap_err();
        hub.assign(REPO, 6, LOGIN).unwrap();
        hub.post_comment(REPO, 6, "hi").unwrap();
        assert_eq!(
            hub.calls(),
            [
                line(Op::Issue, "6"),
                line(Op::SetState, "6 factory:building"),
                line(Op::Assign, "6 foundry-bot"),
                line(Op::PostComment, "6 hi"),
            ]
        );
        assert_eq!(
            hub.writes(),
            [
                line(Op::SetState, "6 factory:building"),
                line(Op::Assign, "6 foundry-bot"),
                line(Op::PostComment, "6 hi"),
            ]
        );
        assert_eq!(hub.comments(REPO, 6), [format!("hi\n\n{MARKER}")]);
    }

    #[test]
    fn every_op_that_changes_github_is_a_write_and_no_other_is() {
        macro_rules! sorted {
            (writes: $($write:ident),+; reads: $($read:ident),+ $(,)?) => {{
                let exhaustive = |op: Op| match op {
                    $(Op::$write => true,)+
                    $(Op::$read => false,)+
                };
                [$(Op::$write),+]
                    .into_iter()
                    .chain([$(Op::$read),+])
                    .map(move |op| (op, exhaustive(op)))
            }};
        }
        let misfiled: Vec<Op> = sorted!(
            writes:
                SetState, SetIssueLabel, RetryStuck, Assign, Unassign, CreateIssueComment, CreatePrComment,
                EditIssueComment, CreateLabel, EnsureLabels, MarkPrReady, MarkPrDraft, MergePullRequest, SquashMerge, PutFile,
                OpenPullRequest, PostComment, CommentOnPr, UpsertStatusComment, PostClaim,
                DirectorPost, DirectorMoveLabel, CouncilPost,
                CreateQueueRef, DeleteQueueRef, MergeIntoQueueRef, CommitTree, SetPullLabel,
                CancelPullRuns, RerunCancelledPullRuns, CancelQueueRuns;
            reads:
                Snapshot, ListIssues, Issue, IssueLabels, Approval, ClaimedApproval, TextCheck,
                TextEditedSince, MergedHold, OpenBlockers, TextBlockers, ActivitySince, PrFeedback, PullRequest,
                PullRequestText, PullRequestSummary, OpenPullRequestsOnHead, BranchMerged, OpenPullRequestsClosing, Checks,
                PullRequestFiles, PullRequestChange, ActionsChecks, BranchRules, Ruleset, PullToMerge, WorkflowRun, PullHead,
                ReviewState, InstructorWrote,
                SquashMessage, DefaultBranch, BranchTip, FileAt, IssueComments,
                LabelNames, NewestOwn, DirectorComments, TypedComments, InstructorComments, CouncilMarked,
                CommitShape, TreeLinks, CompareCommits, HasPullLabel, QueueRefs, RefChecks,
        )
        .filter(|(op, writes)| op.writes() != *writes)
        .map(|(op, _)| op)
        .collect();
        assert_eq!(misfiled, Vec::<Op>::new());
    }

    #[test]
    fn a_composite_call_logs_itself_alone_and_the_calls_after_it_are_logged_again() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.post_comment(REPO, 6, "hi").unwrap();
        hub.issue(REPO, 6).unwrap();
        assert_eq!(
            hub.calls(),
            [line(Op::PostComment, "6 hi"), line(Op::Issue, "6")]
        );
    }

    #[test]
    fn the_reads_are_the_feedback_and_activity_reads_with_their_window() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.put_pull(REPO, FakePull::new(12, "feat", "0"));
        hub.issue(REPO, 6).unwrap();
        hub.pr_feedback(
            REPO,
            12,
            "2026-10-04T10:00:00Z",
            "2026-10-04T09:00:00Z",
            &instructors(),
        )
        .unwrap();
        hub.activity_since(REPO, 6, "2026-10-04T10:00:00Z", &instructors())
            .unwrap();
        assert_eq!(
            hub.feedback_reads(),
            [
                line(
                    Op::PrFeedback,
                    "12 2026-10-04T10:00:00Z 2026-10-04T09:00:00Z alice"
                ),
                line(Op::ActivitySince, "6 2026-10-04T10:00:00Z alice"),
            ]
        );
    }

    #[test]
    fn a_failed_call_is_refused_with_no_effect_as_many_times_as_asked() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.fail(Op::SetState, 2);
        for _ in 0..2 {
            assert!(matches!(
                hub.set_state(REPO, 6, State::Building).unwrap_err(),
                TrackerError::Other { .. }
            ));
        }
        assert_eq!(hub.labels(REPO, 6), ["factory:ready"]);
        assert_eq!(hub.label_writes(REPO), 0);
        hub.set_state(REPO, 6, State::Building).unwrap();
        assert_eq!(hub.labels(REPO, 6), ["factory:building"]);
        assert_eq!(hub.calls().len(), 3);
    }

    #[test]
    fn a_lost_call_takes_effect_and_answers_an_error() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.lose(Op::PostComment, 1);
        hub.post_comment(REPO, 6, "once").unwrap_err();
        assert_eq!(hub.comments(REPO, 6), [format!("once\n\n{MARKER}")]);
        hub.post_comment(REPO, 6, "twice").unwrap();
        assert_eq!(
            hub.comments(REPO, 6),
            [format!("once\n\n{MARKER}"), format!("twice\n\n{MARKER}")]
        );
    }

    #[test]
    fn the_call_at_an_index_fails_with_its_effect_kept_or_not() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.fail_at(1, false);
        hub.issue(REPO, 6).unwrap();
        hub.assign(REPO, 6, LOGIN).unwrap_err();
        hub.assign(REPO, 6, "carol").unwrap();
        assert_eq!(hub.assignees(REPO, 6), ["carol"]);
        hub.fail_at(3, true);
        hub.assign(REPO, 6, LOGIN).unwrap_err();
        assert_eq!(hub.assignees(REPO, 6), ["carol", LOGIN]);
        hub.unassign(REPO, 6, LOGIN).unwrap();
        assert_eq!(hub.assignees(REPO, 6), ["carol"]);
    }

    #[test]
    fn the_issue_closes_once_its_op_was_called_as_many_times_as_asked() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.close_after(REPO, 6, Op::Issue, 2);
        assert!(!hub.issue(REPO, 6).unwrap().closed);
        hub.issue_comments(REPO, 6).unwrap();
        assert!(!hub.issue(REPO, 6).unwrap().closed);
        assert!(hub.issue(REPO, 6).unwrap().closed);
    }

    #[test]
    fn the_issue_closes_on_its_own_calls_only_and_only_once() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.put_issue(REPO, 7, ready(history("alice", &[])));
        hub.close_after(REPO, 6, Op::Issue, 1);
        hub.issue(REPO, 7).unwrap();
        assert!(!hub.issue(REPO, 6).unwrap().closed);
        hub.issue(REPO, 7).unwrap();
        assert!(!hub.known_issue(REPO, 6).closed);
        assert!(hub.issue(REPO, 6).unwrap().closed);
        hub.set_closed(REPO, 6, false);
        assert!(!hub.issue(REPO, 6).unwrap().closed);
    }

    fn edited_by_mallory() -> ApprovalIssue {
        history("alice", &[("2026-10-04T10:05:00Z", "mallory")])
    }

    fn cut_off(mut history: ApprovalIssue) -> ApprovalIssue {
        history.timeline_items.total_count = 2;
        history
    }

    fn edited_after_the_label() -> Approval {
        Approval::Refused(Refusal::EditedAfterLabel {
            labeled_at: LABELED_AT.into(),
        })
    }

    fn approved_by_alice() -> Approval {
        Approval::Approved {
            labeled_at: LABELED_AT.into(),
            labeled_by: "alice".into(),
        }
    }

    #[test]
    fn approval_approves_an_instructors_label_and_refuses_a_strangers_later_edit() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.put_issue(REPO, 7, ready(edited_by_mallory()));
        assert_eq!(
            hub.approval(REPO, 6, &instructors(), &[]).unwrap(),
            approved_by_alice()
        );
        assert_eq!(
            hub.approval(REPO, 7, &instructors(), &[]).unwrap(),
            edited_after_the_label()
        );
    }

    #[test]
    fn claimed_approval_approves_an_instructors_label_and_refuses_a_strangers_later_edit() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.put_issue(REPO, 7, ready(edited_by_mallory()));
        assert_eq!(
            hub.claimed_approval(REPO, 6, &identity(), &instructors())
                .unwrap(),
            approved_by_alice()
        );
        assert_eq!(
            hub.claimed_approval(REPO, 7, &identity(), &instructors())
                .unwrap(),
            edited_after_the_label()
        );
    }

    #[test]
    fn text_check_passes_an_unedited_issue_and_refuses_a_strangers_edit_or_a_cut_off_timeline() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.put_issue(REPO, 7, ready(edited_by_mallory()));
        hub.put_issue(REPO, 8, ready(cut_off(history("alice", &[]))));
        let check = |issue| {
            hub.text_check(REPO, issue, LABELED_AT, &instructors(), &[])
                .unwrap()
        };
        assert_eq!(check(6), TextCheck::Unchanged);
        assert_eq!(check(7), TextCheck::Changed);
        assert_eq!(check(8), TextCheck::Unjudged);
    }

    #[test]
    fn text_check_passes_an_issue_an_instructor_edited_twice_after_the_label() {
        let hub = hub();
        hub.put_issue(
            REPO,
            6,
            ready(history(
                "alice",
                &[
                    ("2026-10-04T10:05:00Z", "alice"),
                    ("2026-10-04T10:10:00Z", "alice"),
                ],
            )),
        );
        assert_eq!(
            hub.text_check(REPO, 6, LABELED_AT, &instructors(), &[])
                .unwrap(),
            TextCheck::Unchanged
        );
    }

    #[test]
    fn text_edited_since_sees_an_edit_only_after_the_label_and_a_cut_off_timeline_as_edited() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.put_issue(REPO, 7, ready(edited_by_mallory()));
        hub.put_issue(REPO, 8, ready(cut_off(history("alice", &[]))));
        assert!(!hub.text_edited_since(REPO, 6, LABELED_AT).unwrap());
        assert!(hub.text_edited_since(REPO, 7, LABELED_AT).unwrap());
        assert!(
            !hub.text_edited_since(REPO, 7, "2026-10-04T10:06:00Z")
                .unwrap()
        );
        assert!(hub.text_edited_since(REPO, 8, LABELED_AT).unwrap());
    }

    #[test]
    fn a_strangers_label_refuses_and_a_history_set_later_is_judged() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("mallory", &[])));
        assert_eq!(
            hub.approval(REPO, 6, &instructors(), &[]).unwrap(),
            Approval::Refused(Refusal::LabeledByNonInstructor {
                by: Some("mallory".into()),
                labeled_at: LABELED_AT.into(),
            })
        );
        hub.set_history(REPO, 6, history("alice", &[]));
        assert!(matches!(
            hub.approval(REPO, 6, &instructors(), &[]).unwrap(),
            Approval::Approved { .. }
        ));
    }

    #[test]
    fn the_setters_change_what_the_reads_answer() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.set_labels(REPO, 6, &["factory:pr-open"]);
        hub.set_assignees(REPO, 6, &[LOGIN]);
        hub.set_closed(REPO, 6, true);
        let detail = hub.issue(REPO, 6).unwrap();
        assert_eq!(detail.labels, ["factory:pr-open"]);
        assert_eq!(detail.assignees, [LOGIN]);
        assert!(detail.closed);
        assert_eq!(hub.labels(REPO, 6), ["factory:pr-open"]);
        assert_eq!(hub.assignees(REPO, 6), [LOGIN]);
        hub.set_activity(REPO, 6, activity("more"));
        assert_eq!(
            hub.activity_since(REPO, 6, LABELED_AT, &instructors())
                .unwrap(),
            activity("more")
        );
    }

    #[test]
    fn a_pull_set_over_a_known_one_keeps_its_feedback_and_feedback_is_filtered() {
        let hub = hub();
        let mut pull = FakePull::new(12, "feat", "0").pull;
        hub.set_pull(REPO, pull.clone());
        hub.set_feedback(
            REPO,
            12,
            vec![
                feedback("a", "alice", "2026-10-04T11:00:00Z"),
                feedback("b", "mallory", "2026-10-04T11:00:00Z"),
                feedback("c", "alice", "2026-10-04T09:00:00Z"),
            ],
        );
        pull.is_draft = false;
        hub.set_pull(REPO, pull.clone());
        assert_eq!(hub.pull_request(REPO, 12).unwrap(), Some(pull));
        assert_eq!(
            hub.pr_feedback(REPO, 12, LABELED_AT, LABELED_AT, &instructors())
                .unwrap(),
            [feedback("a", "alice", "2026-10-04T11:00:00Z")]
        );
    }

    #[test]
    fn a_repo_is_found_whatever_the_case_of_its_name() {
        let hub = hub();
        hub.put_issue("O/R", 6, ready(history("alice", &[])));
        hub.set_labels(REPO, 6, &["factory:pr-open"]);
        assert_eq!(hub.default_branch("O/R").unwrap(), "main");
        assert_eq!(hub.labels("O/R", 6), ["factory:pr-open"]);
    }

    #[test]
    fn the_comments_read_their_bodies_in_order() {
        let hub = hub();
        hub.put_issue(REPO, 6, ready(history("alice", &[])));
        hub.add_comment(REPO, 6, Some("alice"), "first");
        hub.post_comment(REPO, 6, "second").unwrap();
        assert_eq!(
            hub.comments(REPO, 6),
            ["first".to_owned(), format!("second\n\n{MARKER}")]
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod merge_from_the_board {
    use std::sync::Arc;

    use super::{FakeGitHub, FakePull, Op};
    use crate::factory::github::{OtherKind, Tracker, TrackerError};

    const REPO: &str = "o/r";
    const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
    const OTHER: &str = "0123456789abcdef0123456789abcdef01234567";

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new("foundry-bot", Arc::new(|text: &str| text.to_owned()));
        hub.add_repo(REPO, "main");
        hub.put_pull(REPO, FakePull::new(7, "fac/6-1", HEAD));
        hub
    }

    #[test]
    fn a_merge_at_the_head_merges_the_pull_request_and_is_recorded_with_its_commit() {
        let hub = hub();
        hub.merge_pull_request(REPO, 7, HEAD, &mut || true).unwrap();
        let pull = hub.pull_request(REPO, 7).unwrap().unwrap();
        assert!(pull.merged);
        assert!(!pull.open);
        assert_eq!(hub.writes(), [(Op::MergePullRequest, format!("7 {HEAD}"))]);
    }

    #[test]
    fn a_merge_that_may_no_longer_be_sent_is_not_sent() {
        let hub = hub();
        assert!(
            !hub.merge_pull_request(REPO, 7, HEAD, &mut || false)
                .unwrap()
        );
        assert_eq!(hub.calls(), []);
        assert!(!hub.pull_request(REPO, 7).unwrap().unwrap().merged);
    }

    #[test]
    fn a_merge_of_a_pull_request_already_merged_is_done() {
        let hub = hub();
        hub.merge_pull_request(REPO, 7, HEAD, &mut || true).unwrap();
        hub.merge_pull_request(REPO, 7, HEAD, &mut || true).unwrap();
        assert!(hub.pull_request(REPO, 7).unwrap().unwrap().merged);
    }

    #[test]
    fn a_merge_pinned_to_a_commit_that_is_not_the_head_is_refused_and_merges_nothing() {
        let hub = hub();
        let error = hub
            .merge_pull_request(REPO, 7, OTHER, &mut || true)
            .unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::Failed, message } if message.contains("Head branch was modified")),
            "{error:?}"
        );
        let pull = hub.pull_request(REPO, 7).unwrap().unwrap();
        assert!(!pull.merged);
        assert!(pull.open);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod fake_github_director {
    use std::sync::Arc;

    use super::{DirectorCall, FakeGitHub, FakeIssue, Op};
    use crate::factory::github::{Commenting, NoPoster};
    use crate::factory::lifecycle::State;

    const REPO: &str = "o/r";

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new("foundry-bot", Arc::new(|text: &str| text.to_owned()));
        hub.add_repo(REPO, "main");
        hub.put_issue(
            REPO,
            6,
            FakeIssue {
                title: "a question".into(),
                labels: vec!["factory:needs-info".into(), "bug".into()],
                ..FakeIssue::default()
            },
        );
        hub
    }

    #[test]
    fn a_hub_naming_no_director_never_posts() {
        match hub().director_poster() {
            Err(NoPoster::Never(_)) => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_director_s_posts_and_moves_are_recorded_with_its_login() {
        let hub = hub();
        hub.set_director(Some("foundry-director"));
        let poster = hub.director_poster().unwrap();
        assert_eq!(poster.login(), "foundry-director");
        let url = poster.post_comment(REPO, 6, "The answer.").unwrap();
        assert!(
            url.starts_with("https://github.com/o/r/issues/6#issuecomment-"),
            "{url}"
        );
        poster
            .move_label(REPO, 6, State::NeedsInfo, State::Ready)
            .unwrap();
        assert_eq!(
            hub.director_calls(),
            vec![
                DirectorCall::Post {
                    login: "foundry-director".into(),
                    repo: REPO.into(),
                    issue: 6,
                    text: "The answer.".into(),
                },
                DirectorCall::MoveLabel {
                    login: "foundry-director".into(),
                    repo: REPO.into(),
                    issue: 6,
                    from: State::NeedsInfo,
                    to: State::Ready,
                },
            ]
        );
        assert_eq!(hub.labels(REPO, 6), vec!["bug", "factory:ready"]);
        let comments = poster.issue_comments(REPO, 6).unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].author.as_deref(), Some("foundry-director"));
        assert_eq!(comments[0].body, "The answer.");
        assert!(url.ends_with(&comments[0].id.to_string()), "{url}");
    }

    #[test]
    fn a_move_from_a_label_the_issue_no_longer_carries_changes_and_records_nothing() {
        let hub = hub();
        hub.set_director(Some("foundry-director"));
        let poster = hub.director_poster().unwrap();
        assert!(
            poster
                .move_label(REPO, 6, State::Stuck, State::Ready)
                .is_err()
        );
        assert_eq!(hub.labels(REPO, 6), vec!["factory:needs-info", "bug"]);
        assert_eq!(hub.director_calls(), Vec::new());
    }

    #[test]
    fn a_move_removes_every_other_factory_label_the_issue_carries() {
        let hub = hub();
        hub.put_issue(
            REPO,
            7,
            FakeIssue {
                labels: vec![
                    "factory:stuck".into(),
                    "factory:building".into(),
                    "bug".into(),
                ],
                ..FakeIssue::default()
            },
        );
        hub.set_director(Some("foundry-director"));
        hub.director_poster()
            .unwrap()
            .move_label(REPO, 7, State::Stuck, State::Ready)
            .unwrap();
        assert_eq!(hub.labels(REPO, 7), vec!["bug", "factory:ready"]);
    }

    #[test]
    fn a_move_on_an_issue_the_fake_does_not_hold_records_nothing() {
        let hub = hub();
        hub.set_director(Some("foundry-director"));
        assert!(
            hub.director_poster()
                .unwrap()
                .move_label(REPO, 99, State::NeedsInfo, State::Ready)
                .is_err()
        );
        assert_eq!(hub.director_calls(), Vec::new());
    }

    #[test]
    fn an_injected_failure_of_a_post_or_a_move_writes_and_records_nothing() {
        let hub = hub();
        hub.set_director(Some("foundry-director"));
        hub.fail(Op::DirectorPost, 1);
        hub.fail(Op::DirectorMoveLabel, 1);
        let poster = hub.director_poster().unwrap();
        assert!(poster.post_comment(REPO, 6, "The answer.").is_err());
        assert!(
            poster
                .move_label(REPO, 6, State::NeedsInfo, State::Ready)
                .is_err()
        );
        assert_eq!(hub.director_calls(), Vec::new());
        assert_eq!(poster.issue_comments(REPO, 6).unwrap(), Vec::new());
        assert_eq!(hub.labels(REPO, 6), vec!["factory:needs-info", "bug"]);
        poster.post_comment(REPO, 6, "The answer.").unwrap();
        assert_eq!(hub.director_calls().len(), 1);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director_without_its_token {
    use std::sync::Arc;

    use super::FakeGitHub;
    use crate::factory::github::{Commenting, NoPoster};

    #[test]
    fn a_hub_naming_no_director_could_never_post_and_one_naming_a_director_could() {
        let hub = FakeGitHub::new("foundry-bot", Arc::new(|text: &str| text.to_owned()));
        match hub.director_could_post() {
            Err(NoPoster::Never(reason)) => {
                assert_eq!(reason, "this fake names no director to post as")
            }
            other => panic!("{other:?}"),
        }
        hub.set_director(Some("foundry-director"));
        hub.director_could_post().unwrap();
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod fake_github_issue_labels {
    use std::sync::Arc;

    use super::{FakeGitHub, FakeIssue, Op};
    use crate::factory::github::Tracker;

    const REPO: &str = "o/r";

    fn hub_with(labels: &[&str]) -> FakeGitHub {
        let hub = FakeGitHub::new("foundry-bot", Arc::new(|text: &str| text.to_owned()));
        hub.add_repo(REPO, "main");
        hub.put_repo_label(REPO, "priority:high");
        hub.put_repo_label(REPO, "postponed");
        hub.put_issue(
            REPO,
            6,
            FakeIssue {
                title: "t".into(),
                labels: labels.iter().map(|label| label.to_string()).collect(),
                ..FakeIssue::default()
            },
        );
        hub
    }

    #[test]
    fn a_label_is_added_and_counted_as_one_label_write() {
        let hub = hub_with(&["bug"]);
        hub.set_issue_label(REPO, 6, "priority:high", true).unwrap();
        assert_eq!(hub.labels(REPO, 6), ["bug", "priority:high"]);
        assert_eq!(hub.label_writes(REPO), 1);
        assert_eq!(
            hub.writes(),
            [(Op::SetIssueLabel, "6 priority:high true".to_string())]
        );
    }

    #[test]
    fn a_label_is_removed_whatever_its_case() {
        let hub = hub_with(&["Postponed", "bug"]);
        hub.set_issue_label(REPO, 6, "postponed", false).unwrap();
        assert_eq!(hub.labels(REPO, 6), ["bug"]);
        assert_eq!(hub.label_writes(REPO), 1);
    }

    #[test]
    fn a_change_that_changes_nothing_counts_no_label_write() {
        let hub = hub_with(&["Postponed"]);
        hub.set_issue_label(REPO, 6, "postponed", true).unwrap();
        hub.set_issue_label(REPO, 6, "priority:high", false)
            .unwrap();
        assert_eq!(hub.labels(REPO, 6), ["Postponed"]);
        assert_eq!(hub.label_writes(REPO), 0);
    }

    #[test]
    fn adding_a_label_the_repo_lacks_is_refused_as_gh_refuses_it() {
        let hub = hub_with(&["bug"]);
        let error = hub.set_issue_label(REPO, 6, "phase:1", true).unwrap_err();
        assert_eq!(error.to_string(), "'phase:1' not found");
        assert_eq!(hub.labels(REPO, 6), ["bug"]);
        assert_eq!(hub.label_writes(REPO), 0);
    }

    #[test]
    fn a_repo_label_in_another_case_is_the_same_label() {
        let hub = hub_with(&["bug"]);
        hub.set_issue_label(REPO, 6, "Priority:High", true).unwrap();
        assert_eq!(hub.labels(REPO, 6), ["bug", "Priority:High"]);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod council {
    use super::*;

    const REPO: &str = "rawphp/softfac";

    #[test]
    fn the_council_poster_finds_its_own_comment_after_a_lost_answer_and_the_types_are_kept() {
        let hub = FakeGitHub::new("tom", Arc::new(str::to_owned));
        hub.add_repo(REPO, "main");
        hub.put_pull(REPO, FakePull::new(12, "feat", "0"));
        hub.add_typed_comment(REPO, 12, ("amy", "User"), 7, "settle c1: ok");
        let poster = hub.council_posting()(Poster {
            login: "app[bot]".into(),
            token: "t".into(),
        });
        assert_eq!(poster.marked(REPO, 12, "<!-- m -->"), Ok(None));
        hub.lose(Op::CouncilPost, 1);
        poster.post(REPO, 12, "record", "<!-- m -->").unwrap_err();
        assert_eq!(poster.marked(REPO, 12, "<!-- m -->"), Ok(Some(2)));
        let types: Vec<(Option<String>, String, u64)> = hub
            .typed_comments(REPO, 12)
            .unwrap()
            .into_iter()
            .map(|comment| (comment.author, comment.typename, comment.at_ms))
            .collect();
        assert_eq!(
            types,
            [
                (Some("amy".into()), "User".into(), 7),
                (Some("app[bot]".into()), "Bot".into(), 2_000),
            ]
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod merge_queue {
    use std::sync::Arc;

    use super::super::gh::testing::fake_gh;
    use super::super::gh::{Budgets, GhCli};
    use super::super::read::{
        CommitShape, ComparedFile, Comparison, RefCheck, RefCheckState, RefJob, RefRun,
    };
    use super::super::write::{QueueMerge, QueueRef, QueueRefGone, TreeCommit};
    use super::*;

    const REPO: &str = "o/r";
    const TIP: &str = "1111111111111111111111111111111111111111";
    const HEAD: &str = "2222222222222222222222222222222222222222";
    const LATER: &str = "3333333333333333333333333333333333333333";
    const TREE: &str = "4444444444444444444444444444444444444444";
    const SECOND: &str = "6666666666666666666666666666666666666666";
    const MADE: &str = "7777777777777777777777777777777777777777";
    const BUILD: &str = "foundry-queue-build/1-1";
    const CANDIDATE: &str = "foundry-queue/1-1";
    const LANDING: &str = "foundry-queue-build/1-1-tip";
    const LABEL: &str = "queue:out";

    fn changed(name: &str, before: Option<&str>) -> ChangedFile {
        ChangedFile {
            filename: name.into(),
            previous_filename: before.map(Into::into),
        }
    }

    fn ready(number: u64, head: &str, files: Vec<ChangedFile>) -> FakePull {
        let mut pull = FakePull::new(number, &format!("feat-{number}"), head);
        pull.pull.is_draft = false;
        pull.files = files;
        pull
    }

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new("tom", Arc::new(str::to_owned));
        hub.add_repo(REPO, "main");
        hub.set_tip(REPO, "main", TIP);
        hub.put_pull(REPO, ready(12, HEAD, vec![changed("a.rs", None)]));
        hub.put_pull(
            REPO,
            ready(13, SECOND, vec![changed("new.rs", Some("old.rs"))]),
        );
        hub
    }

    fn merged(hub: &FakeGitHub, branch: &str, base: &str, head: &str) -> (String, String) {
        assert_eq!(
            hub.create_queue_ref(REPO, branch, base).unwrap(),
            QueueRef::Made
        );
        match hub.merge_into_queue_ref(REPO, branch, base, head).unwrap() {
            QueueMerge::Made { sha, tree } => (sha, tree),
            other => panic!("{other:?}"),
        }
    }

    fn candidate(hub: &FakeGitHub, name: &str, base: &str, head: &str) -> (String, String) {
        let build = format!("foundry-queue-build/{name}");
        let (_, tree) = merged(hub, &build, base, head);
        let made = hub.commit_tree(REPO, &tree, base, name).unwrap();
        let TreeCommit::Made { sha } = made else {
            panic!("{made:?}")
        };
        let queue = format!("foundry-queue/{name}");
        assert_eq!(
            hub.create_queue_ref(REPO, &queue, &sha).unwrap(),
            QueueRef::Made
        );
        assert_eq!(
            hub.delete_queue_ref(REPO, &build).unwrap(),
            QueueRefGone::Deleted
        );
        (sha, tree)
    }

    fn squashed(hub: &FakeGitHub, pr: u64, head: &str) -> String {
        match hub.squash_merge(REPO, pr, head, "m").unwrap() {
            SquashMerge::Merged { sha } => sha,
            other => panic!("{other:?}"),
        }
    }

    fn tree_of(hub: &FakeGitHub, sha: &str) -> String {
        hub.commit_shape(REPO, sha).unwrap().tree
    }

    fn tip(hub: &FakeGitHub, branch: &str) -> String {
        hub.branch_tip(REPO, branch).unwrap()
    }

    #[test]
    fn a_candidate_has_one_parent_and_the_tree_of_its_landing_and_of_its_squash() {
        let hub = hub();
        let (first, first_tree) = candidate(&hub, "1-1", TIP, HEAD);
        let (second, second_tree) = candidate(&hub, "2-1", &first, SECOND);
        assert_eq!(
            hub.commit_shape(REPO, &second).unwrap(),
            CommitShape {
                tree: second_tree.clone(),
                parents: vec![first.clone()],
            }
        );
        assert_ne!(first_tree, second_tree);
        assert_ne!(tree_of(&hub, TIP), first_tree);
        let landed = squashed(&hub, 12, HEAD);
        assert_eq!(
            hub.commit_shape(REPO, &landed).unwrap(),
            CommitShape {
                tree: first_tree,
                parents: vec![TIP.into()],
            }
        );
        assert_eq!(tip(&hub, "main"), landed);
        let (_, landing) = merged(&hub, "foundry-queue-build/2-1-tip", &landed, SECOND);
        assert_eq!(landing, second_tree);
        let last = squashed(&hub, 13, SECOND);
        assert_ne!(last, landed);
        assert_eq!(tip(&hub, "main"), last);
        assert_eq!(tree_of(&hub, &last), second_tree);
    }

    #[test]
    fn a_stacked_branch_takes_part_of_the_one_below_out_only_where_its_history_holds_it() {
        let trees = |stacked: bool| {
            let hub = hub();
            if stacked {
                hub.stack_reverting_part(REPO, SECOND, HEAD);
            }
            let (below, _) = candidate(&hub, "1-1", TIP, HEAD);
            let (_, after_a_squash) = candidate(&hub, "2-1", &below, SECOND);
            let (two_parents, _) = merged(&hub, BUILD, TIP, HEAD);
            let build = "foundry-queue-build/2-2";
            let (_, after_a_merge) = merged(&hub, build, &two_parents, SECOND);
            (after_a_squash, after_a_merge)
        };
        let (plain_squash, plain_merge) = trees(false);
        assert_eq!(plain_squash, plain_merge);
        let (after_a_squash, after_a_merge) = trees(true);
        assert_eq!(after_a_squash, plain_squash);
        assert_ne!(after_a_merge, plain_merge);
    }

    #[test]
    fn a_merge_moves_its_queue_ref_and_no_other_and_a_deleted_ref_is_gone() {
        let hub = hub();
        let (sha, _) = merged(&hub, BUILD, TIP, HEAD);
        assert_eq!(tip(&hub, BUILD), sha);
        assert_eq!(tip(&hub, "main"), TIP);
        assert_eq!(
            hub.commit_shape(REPO, &sha).unwrap().parents,
            [TIP.to_owned(), HEAD.to_owned()]
        );
        hub.delete_queue_ref(REPO, BUILD).unwrap();
        assert!(matches!(
            hub.branch_tip(REPO, BUILD).unwrap_err(),
            TrackerError::NotFound { .. }
        ));
        assert_eq!(tip(&hub, "main"), TIP);
    }

    #[test]
    fn a_merge_onto_the_tip_differs_conflicts_or_gives_no_answer_when_told_to() {
        let hub = hub();
        let (_, tested) = candidate(&hub, "1-1", TIP, HEAD);
        hub.set_tip(REPO, "main", LATER);
        hub.put_merge(REPO, LATER, HEAD, FakeMerge::Tree(TREE.into()));
        let (_, landing) = merged(&hub, LANDING, LATER, HEAD);
        assert_eq!(landing, TREE);
        assert_ne!(landing, tested);
        hub.delete_queue_ref(REPO, LANDING).unwrap();

        hub.put_merge(REPO, LANDING, HEAD, FakeMerge::Conflict);
        hub.create_queue_ref(REPO, LANDING, LATER).unwrap();
        let ask = || hub.merge_into_queue_ref(REPO, LANDING, LATER, HEAD);
        assert_eq!(ask().unwrap(), QueueMerge::Conflict);
        hub.put_merge(REPO, LANDING, HEAD, FakeMerge::NoAnswer);
        assert!(matches!(
            ask().unwrap_err(),
            TrackerError::Other {
                kind: OtherKind::NoAnswer,
                ..
            }
        ));
        assert_eq!(tip(&hub, LANDING), LATER);
    }

    #[test]
    fn a_squash_gives_the_scripted_tree_or_is_refused_for_a_conflict_or_gives_no_answer() {
        let hub = hub();
        hub.put_merge(REPO, "main", HEAD, FakeMerge::Conflict);
        assert_eq!(
            hub.squash_merge(REPO, 12, HEAD, "m").unwrap(),
            SquashMerge::Refused {
                message: "Pull Request has merge conflicts".into()
            }
        );
        hub.put_merge(REPO, "main", HEAD, FakeMerge::NoAnswer);
        hub.squash_merge(REPO, 12, HEAD, "m").unwrap_err();
        assert_eq!(tip(&hub, "main"), TIP);
        assert!(hub.pull_to_merge(REPO, 12).unwrap().open);
        hub.put_merge(REPO, "main", HEAD, FakeMerge::Tree(TREE.into()));
        let landed = squashed(&hub, 12, HEAD);
        assert_eq!(tree_of(&hub, &landed), TREE);
    }

    #[test]
    fn an_open_pulls_test_merge_stays_on_its_old_parent_when_the_tip_moves() {
        let hub = hub();
        hub.set_tip(REPO, "main", LATER);
        let before = hub.pull_to_merge(REPO, 13).unwrap();
        let test = before.merge_commit_sha.clone().unwrap();
        let shape = hub.commit_shape(REPO, &test).unwrap();
        assert_eq!(shape.parents, [TIP.to_owned(), SECOND.to_owned()]);
        squashed(&hub, 12, HEAD);
        let after = hub.pull_to_merge(REPO, 13).unwrap();
        assert_eq!(after, before);
        assert_eq!(after.mergeable, Mergeable::Mergeable);
        let (_, landing) = merged(&hub, LANDING, SQUASHED_AS, SECOND);
        assert_ne!(landing, shape.tree);
        hub.put_pull(REPO, ready(13, MADE, Vec::new()));
        let pushed = hub.pull_to_merge(REPO, 13).unwrap().merge_commit_sha;
        assert_eq!(
            hub.commit_shape(REPO, &pushed.unwrap()).unwrap().parents,
            [SQUASHED_AS.to_owned(), MADE.to_owned()]
        );
    }

    #[test]
    fn an_open_pull_that_comes_to_conflict_reads_as_not_mergeable() {
        let hub = hub();
        hub.put_merge(REPO, LATER, HEAD, FakeMerge::Conflict);
        assert_eq!(
            hub.pull_request(REPO, 12).unwrap().unwrap().mergeable,
            Mergeable::Mergeable
        );
        hub.set_tip(REPO, "main", LATER);
        let pull = hub.pull_to_merge(REPO, 12).unwrap();
        assert_eq!(pull.mergeable, Mergeable::Conflicting);
        assert_eq!(pull.merge_commit_sha, None);
        assert_eq!(
            hub.pull_request(REPO, 12).unwrap().unwrap().mergeable,
            Mergeable::Conflicting
        );
        assert_eq!(
            hub.pull_to_merge(REPO, 13).unwrap().mergeable,
            Mergeable::Mergeable
        );
    }

    #[test]
    fn a_tip_moved_just_before_a_send_is_the_parent_of_the_squash() {
        let hub = hub();
        let (_, tested) = candidate(&hub, "1-1", TIP, HEAD);
        hub.move_tip_before_send(REPO, "main", LATER);
        assert_eq!(tip(&hub, "main"), TIP);
        let landed = squashed(&hub, 12, HEAD);
        let shape = hub.commit_shape(REPO, &landed).unwrap();
        assert_eq!(shape.parents, [LATER.to_owned()]);
        assert_ne!(shape.tree, tested);
        let next = squashed(&hub, 13, SECOND);
        assert_eq!(hub.commit_shape(REPO, &next).unwrap().parents, [landed]);
    }

    #[test]
    fn an_answer_lost_after_the_write_leaves_the_write_done() {
        let hub = hub();
        hub.lose(Op::CreateQueueRef, 1);
        hub.create_queue_ref(REPO, BUILD, TIP).unwrap_err();
        assert_eq!(
            hub.create_queue_ref(REPO, BUILD, TIP).unwrap(),
            QueueRef::Exists
        );
        hub.lose(Op::MergeIntoQueueRef, 1);
        hub.merge_into_queue_ref(REPO, BUILD, TIP, HEAD)
            .unwrap_err();
        assert_ne!(tip(&hub, BUILD), TIP);
        hub.lose(Op::DeleteQueueRef, 1);
        hub.delete_queue_ref(REPO, BUILD).unwrap_err();
        assert_eq!(
            hub.delete_queue_ref(REPO, BUILD).unwrap(),
            QueueRefGone::Missing
        );
        hub.lose(Op::SetPullLabel, 1);
        hub.set_pull_label(REPO, 12, LABEL, true).unwrap_err();
        assert!(hub.has_pull_label(REPO, 12, LABEL).unwrap());
        hub.lose(Op::SquashMerge, 1);
        hub.squash_merge(REPO, 12, HEAD, "m").unwrap_err();
        assert_eq!(tip(&hub, "main"), SQUASHED_AS);
        let pull = hub.pull_to_merge(REPO, 12).unwrap();
        assert!(pull.merged);
        assert_eq!(pull.merge_commit_sha.as_deref(), Some(SQUASHED_AS));
    }

    #[test]
    fn a_squash_keeps_the_files_that_were_read_at_the_tip() {
        let hub = hub();
        hub.put_file(REPO, ".dw/config.yml", TIP, "factory: {}");
        let landed = squashed(&hub, 12, HEAD);
        assert_eq!(
            hub.file_at(REPO, ".dw/config.yml", &landed).unwrap(),
            "factory: {}"
        );
    }

    #[test]
    fn a_comparison_lists_the_files_of_the_pulls_between_and_a_scripted_one_wins() {
        let hub = hub();
        let (first, _) = candidate(&hub, "1-1", TIP, HEAD);
        let (second, _) = candidate(&hub, "2-1", &first, SECOND);
        let one = hub.compare_commits(REPO, &first, &second).unwrap();
        assert_eq!(
            one,
            Comparison {
                files: vec![ComparedFile {
                    filename: "new.rs".into(),
                    previous_filename: Some("old.rs".into()),
                    status: "renamed".into(),
                }],
                holds_base: true,
            }
        );
        let both = hub.compare_commits(REPO, TIP, &second).unwrap();
        assert_eq!(both.files.len(), 2);
        assert!(both.holds_base);
        let back = hub.compare_commits(REPO, &second, TIP).unwrap();
        assert!(!back.holds_base);
        let part = Comparison {
            files: Vec::new(),
            holds_base: false,
        };
        hub.put_comparison(REPO, &first, &second, part.clone());
        assert_eq!(hub.compare_commits(REPO, &first, &second).unwrap(), part);
    }

    #[test]
    fn a_comparison_says_whether_the_head_holds_the_base_until_it_is_lost() {
        let hub = hub();
        let (first, _) = candidate(&hub, "1-1", TIP, HEAD);
        let (second, _) = candidate(&hub, "2-1", &first, SECOND);
        let holds = |base: &str, head: &str| {
            let read = hub.compare_commits(REPO, base, head);
            read.map(|read| read.holds_base)
        };
        assert_eq!(holds(&first, &second), Ok(true));
        assert_eq!(holds(TIP, &second), Ok(true));
        assert_eq!(holds(TIP, TIP), Ok(true));
        assert_eq!(holds(&second, TIP), Ok(false));
        assert_eq!(holds(TIP, MADE), Err(not_found()));
        hub.lose_comparison(REPO, &first, &second);
        assert_eq!(holds(&first, &second), Err(not_found()));
        assert_eq!(holds(TIP, &second), Ok(true));
    }

    #[test]
    fn the_fake_refuses_what_is_out_of_bounds_before_a_call_is_recorded() {
        let hub = hub();
        let refused = |error: TrackerError| {
            assert!(
                matches!(
                    error,
                    TrackerError::Other {
                        kind: OtherKind::InvalidArgument,
                        ..
                    }
                ),
                "{error:?}"
            );
        };
        for branch in [
            "main",
            "foundry-queue/",
            "foundry-queue/a/b",
            "foundry-queue",
        ] {
            refused(hub.create_queue_ref(REPO, branch, TIP).unwrap_err());
            refused(hub.delete_queue_ref(REPO, branch).unwrap_err());
            refused(
                hub.merge_into_queue_ref(REPO, branch, TIP, HEAD)
                    .unwrap_err(),
            );
        }
        refused(hub.create_queue_ref(REPO, BUILD, "1111111").unwrap_err());
        refused(
            hub.merge_into_queue_ref(REPO, BUILD, "main", HEAD)
                .unwrap_err(),
        );
        refused(
            hub.merge_into_queue_ref(REPO, BUILD, TIP, "feat")
                .unwrap_err(),
        );
        refused(hub.commit_tree(REPO, "main", TIP, "m").unwrap_err());
        refused(hub.commit_tree(REPO, TREE, "main", "m").unwrap_err());
        refused(hub.commit_shape(REPO, "main").unwrap_err());
        refused(hub.compare_commits(REPO, "main", HEAD).unwrap_err());
        refused(hub.compare_commits(REPO, TIP, "feat").unwrap_err());
        refused(hub.set_pull_label(REPO, 12, " ", true).unwrap_err());
        refused(hub.has_pull_label(REPO, 12, "").unwrap_err());
        refused(
            hub.ref_checks(REPO, "main", "push", "main", &[])
                .unwrap_err(),
        );
        assert!(hub.calls().is_empty());
        assert_eq!(tip(&hub, "main"), TIP);
    }

    fn a_run(id: u64, branch: &str, status: &str) -> RefRun {
        RefRun {
            id,
            workflow_id: 5,
            event: "push".into(),
            head_sha: TIP.into(),
            head_branch: Some(branch.into()),
            same_repo: true,
            status: status.into(),
            html_url: format!("https://github.com/o/r/actions/runs/{id}"),
        }
    }

    fn a_job(name: &str, status: &str, conclusion: Option<&str>) -> RefJob {
        RefJob {
            name: name.into(),
            status: status.into(),
            conclusion: conclusion.map(Into::into),
        }
    }

    mod the_push_runs_of_a_queue_branch {
        use super::*;

        const OTHER: &str = "foundry-queue/13-1";

        fn running() -> FakeGitHub {
            let hub = hub();
            for (id, branch) in [(1, CANDIDATE), (2, OTHER)] {
                hub.put_ref_run(
                    REPO,
                    a_run(id, branch, "in_progress"),
                    vec![a_job("check", "in_progress", None)],
                );
            }
            hub
        }

        fn state(hub: &FakeGitHub, branch: &str) -> (RefCheckState, String) {
            let names = ["check".to_owned()];
            let check = hub
                .ref_checks(REPO, TIP, "push", branch, &names)
                .unwrap()
                .remove(0);
            (check.state, check.conclusion)
        }

        #[test]
        fn a_cancel_ends_only_the_unfinished_runs_of_its_branch_and_is_recorded() {
            let hub = running();
            let before = state(&hub, OTHER);
            assert_eq!(hub.cancel_queue_runs(REPO, CANDIDATE), Ok(1));
            assert_eq!(
                state(&hub, CANDIDATE),
                (RefCheckState::Interrupted, "cancelled".into())
            );
            assert_eq!(state(&hub, OTHER), before);
            assert_eq!(hub.cancel_queue_runs(REPO, CANDIDATE), Ok(0));
            let asked = (Op::CancelQueueRuns, CANDIDATE.to_string());
            assert_eq!(hub.writes(), vec![asked.clone(), asked]);
        }

        #[test]
        fn a_branch_that_is_not_a_candidates_is_left_without_a_call() {
            let hub = running();
            for branch in ["foundry-queue-build/12-1", "main"] {
                assert_eq!(hub.cancel_queue_runs(REPO, branch), Ok(0));
            }
            assert!(hub.cancel_queue_runs(REPO, "foundry-queue/a/b").is_err());
            assert!(hub.calls().is_empty());
        }

        #[test]
        fn a_cancel_can_be_refused() {
            let hub = running();
            hub.fail(Op::CancelQueueRuns, 1);
            assert!(hub.cancel_queue_runs(REPO, CANDIDATE).is_err());
            assert_eq!(hub.cancel_queue_runs(REPO, CANDIDATE), Ok(1));
        }
    }

    #[test]
    fn a_run_on_a_queue_branch_never_changes_how_the_tip_reads() {
        let hub = hub();
        let names = ["check".to_owned()];
        hub.put_ref_run(
            REPO,
            a_run(9, CANDIDATE, "completed"),
            vec![a_job("check", "completed", Some("failure"))],
        );
        let at = |branch: &str| {
            hub.ref_checks(REPO, TIP, "push", branch, &names)
                .unwrap()
                .remove(0)
        };
        assert_eq!(at("main").state, RefCheckState::NoRun);
        hub.put_ref_run(
            REPO,
            a_run(8, "main", "completed"),
            vec![a_job("check", "completed", Some("success"))],
        );
        assert_eq!(
            at("main"),
            RefCheck {
                name: "check".into(),
                state: RefCheckState::Passed,
                conclusion: "success".into(),
                run: Some("https://github.com/o/r/actions/runs/8".into()),
            }
        );
        assert_eq!(at(CANDIDATE).state, RefCheckState::Failed);
    }

    type Ask = Box<dyn Fn(&dyn Tracker) -> String>;

    struct Case {
        name: &'static str,
        gh: Vec<(Vec<String>, Answer)>,
        fake: Box<dyn Fn(&FakeGitHub)>,
        ask: Ask,
        says: &'static str,
    }

    fn shown<T: std::fmt::Debug>(answer: Result<T, TrackerError>) -> String {
        match answer {
            Ok(answer) => {
                let text = format!("{answer:?}");
                match text.strip_prefix("Made {") {
                    Some(_) => "Made".into(),
                    None => text,
                }
            }
            Err(TrackerError::NotFound { .. }) => "Err(NotFound)".into(),
            Err(TrackerError::Other { kind, .. }) => format!("Err({kind:?})"),
            Err(other) => format!("Err({other:?})"),
        }
    }

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    const SHAPE: &str = "{sha, tree: .tree.sha, parents: [.parents[].sha]}";
    const LINKS: &str =
        r#"{truncated, links: [.tree[] | select(.mode == "120000" or .mode == "160000") | .path]}"#;

    fn shape_call(sha: &str) -> Vec<String> {
        args(&[
            "api",
            &format!("repos/{REPO}/git/commits/{sha}"),
            "--jq",
            SHAPE,
        ])
    }

    fn links_call(sha: &str) -> Vec<String> {
        args(&[
            "api",
            &format!("repos/{REPO}/git/trees/{sha}?recursive=1"),
            "--jq",
            LINKS,
        ])
    }

    fn links_answer(truncated: bool, links: &[&str]) -> Answer {
        Answer::ok(serde_json::json!({ "truncated": truncated, "links": links }).to_string())
    }

    fn shape_answer(sha: &str, tree: &str, parents: &[&str]) -> Answer {
        Answer::ok(serde_json::json!({ "sha": sha, "tree": tree, "parents": parents }).to_string())
    }

    fn create_call(branch: &str, sha: &str) -> Vec<String> {
        args(&[
            "api",
            "-X",
            "POST",
            &format!("repos/{REPO}/git/refs"),
            "-f",
            &format!("ref=refs/heads/{branch}"),
            "-f",
            &format!("sha={sha}"),
        ])
    }

    fn delete_call(branch: &str) -> Vec<String> {
        args(&[
            "api",
            "-X",
            "DELETE",
            &format!("repos/{REPO}/git/refs/heads/{branch}"),
        ])
    }

    fn tip_call(branch: &str) -> Vec<String> {
        args(&["api", &format!("repos/{REPO}/git/ref/heads/{branch}")])
    }

    fn tip_answer(sha: &str) -> Answer {
        Answer::ok(serde_json::json!({"object": {"type": "commit", "sha": sha}}).to_string())
    }

    fn merge_call(head: &str) -> Vec<String> {
        args(&[
            "api",
            "-X",
            "POST",
            &format!("repos/{REPO}/merges"),
            "-f",
            &format!("base={BUILD}"),
            "-f",
            &format!("head={head}"),
            "--jq",
            "{sha, tree: .commit.tree.sha, parents: [.parents[].sha]}",
        ])
    }

    fn commit_call(tree: &str) -> Vec<String> {
        args(&[
            "api",
            "-X",
            "POST",
            &format!("repos/{REPO}/git/commits"),
            "-f",
            "message=m",
            "-f",
            &format!("tree={tree}"),
            "-f",
            &format!("parents[]={TIP}"),
            "--jq",
            SHAPE,
        ])
    }

    fn compare_call() -> Vec<String> {
        args(&[
            "api",
            &format!("repos/{REPO}/compare/{TIP}...{HEAD}"),
            "--jq",
            "{merge_base: .merge_base_commit.sha, files: [.files | .[] | {filename, previous_filename, status}]}",
        ])
    }

    fn labels_call(pr: u64) -> Vec<String> {
        args(&[
            "api",
            &format!("repos/{REPO}/issues/{pr}/labels?per_page=100"),
            "--paginate",
            "--jq",
            "[.[].name]",
        ])
    }

    fn runs_call() -> Vec<String> {
        args(&[
            "api",
            &format!(
                "repos/{REPO}/actions/runs?head_sha={TIP}&event=push&branch=main&per_page=100"
            ),
            "--paginate",
            "--jq",
            "[.workflow_runs[] | {id, workflow_id, event, head_sha, head_branch, status, html_url, same_repo: (.head_repository.full_name == .repository.full_name)}]",
        ])
    }

    fn jobs_call(id: u64) -> Vec<String> {
        args(&[
            "api",
            &format!("repos/{REPO}/actions/runs/{id}/jobs?filter=latest&per_page=100"),
            "--paginate",
            "--jq",
            "[.jobs[] | {name, status, conclusion}]",
        ])
    }

    fn create(branch: &'static str, sha: &'static str) -> Ask {
        Box::new(move |on| shown(on.create_queue_ref(REPO, branch, sha)))
    }

    fn delete(branch: &'static str) -> Ask {
        Box::new(move |on| shown(on.delete_queue_ref(REPO, branch)))
    }

    fn merge(base: &'static str, head: &'static str) -> Ask {
        Box::new(move |on| shown(on.merge_into_queue_ref(REPO, BUILD, base, head)))
    }

    fn built(script: Option<FakeMerge>) -> Box<dyn Fn(&FakeGitHub)> {
        Box::new(move |hub| {
            hub.create_queue_ref(REPO, BUILD, TIP).unwrap();
            if let Some(merge) = &script {
                hub.put_merge(REPO, TIP, HEAD, merge.clone());
            }
        })
    }

    fn ref_cases() -> Vec<Case> {
        vec![
            Case {
                name: "a ref is made",
                gh: vec![(create_call(BUILD, TIP), Answer::ok("{}"))],
                fake: Box::new(|_| {}),
                ask: create(BUILD, TIP),
                says: "Made",
            },
            Case {
                name: "a ref that is there",
                gh: vec![(
                    create_call(BUILD, TIP),
                    Answer::fail(1, "gh: Reference already exists (HTTP 422)"),
                )],
                fake: built(None),
                ask: create(BUILD, TIP),
                says: "Exists",
            },
            Case {
                name: "a ref at no commit",
                gh: vec![(
                    create_call(BUILD, MADE),
                    Answer::fail(1, "gh: Object does not exist (HTTP 422)"),
                )],
                fake: Box::new(|_| {}),
                ask: create(BUILD, MADE),
                says: r#"Refused { message: "Object does not exist" }"#,
            },
            Case {
                name: "a ref out of bounds",
                gh: Vec::new(),
                fake: Box::new(|_| {}),
                ask: create("main", TIP),
                says: "Err(InvalidArgument)",
            },
            Case {
                name: "a ref is deleted",
                gh: vec![(delete_call(BUILD), Answer::ok(""))],
                fake: built(None),
                ask: delete(BUILD),
                says: "Deleted",
            },
            Case {
                name: "a ref that is not there",
                gh: vec![(
                    delete_call(BUILD),
                    Answer::fail(1, "gh: Reference does not exist (HTTP 422)"),
                )],
                fake: Box::new(|_| {}),
                ask: delete(BUILD),
                says: "Missing",
            },
        ]
    }

    fn merge_cases() -> Vec<Case> {
        let base = || (shape_call(TIP), shape_answer(TIP, TREE, &[]));
        let landed = || {
            (
                shape_call(SQUASHED_AS),
                shape_answer(SQUASHED_AS, TREE, &[TIP]),
            )
        };
        vec![
            Case {
                name: "a merge is made",
                gh: vec![
                    base(),
                    (merge_call(HEAD), shape_answer(MADE, LATER, &[TIP, HEAD])),
                ],
                fake: built(None),
                ask: merge(TIP, HEAD),
                says: "Made",
            },
            Case {
                name: "a merge conflicts",
                gh: vec![
                    base(),
                    (
                        merge_call(HEAD),
                        Answer::fail(1, "gh: Merge conflict (HTTP 409)"),
                    ),
                ],
                fake: built(Some(FakeMerge::Conflict)),
                ask: merge(TIP, HEAD),
                says: "Conflict",
            },
            Case {
                name: "a head that is in the base",
                gh: vec![
                    base(),
                    (merge_call(TIP), Answer::ok("")),
                    (tip_call(BUILD), tip_answer(TIP)),
                ],
                fake: built(None),
                ask: merge(TIP, TIP),
                says: "Nothing",
            },
            Case {
                name: "a merge sent again after its answer was lost",
                gh: vec![
                    base(),
                    (merge_call(HEAD), Answer::ok("")),
                    (tip_call(BUILD), tip_answer(MADE)),
                ],
                fake: Box::new(|hub| {
                    hub.create_queue_ref(REPO, BUILD, TIP).unwrap();
                    hub.lose(Op::MergeIntoQueueRef, 1);
                    hub.merge_into_queue_ref(REPO, BUILD, TIP, HEAD)
                        .unwrap_err();
                }),
                ask: merge(TIP, HEAD),
                says: "Err(Parse)",
            },
            Case {
                name: "a head whose squash is in the base",
                gh: vec![
                    landed(),
                    (
                        merge_call(HEAD),
                        shape_answer(MADE, TREE, &[SQUASHED_AS, HEAD]),
                    ),
                ],
                fake: Box::new(|hub| {
                    squashed(hub, 12, HEAD);
                    hub.create_queue_ref(REPO, BUILD, SQUASHED_AS).unwrap();
                }),
                ask: merge(SQUASHED_AS, HEAD),
                says: "Nothing",
            },
            Case {
                name: "a merge with no answer",
                gh: vec![base(), (merge_call(HEAD), Answer::signal_killed())],
                fake: built(Some(FakeMerge::NoAnswer)),
                ask: merge(TIP, HEAD),
                says: "Err(NoAnswer)",
            },
            Case {
                name: "a merge into a ref that is not there",
                gh: vec![
                    base(),
                    (
                        merge_call(HEAD),
                        Answer::fail(1, "gh: Base does not exist (HTTP 404)"),
                    ),
                ],
                fake: Box::new(|_| {}),
                ask: merge(TIP, HEAD),
                says: "Err(NotFound)",
            },
            Case {
                name: "a merge onto a ref that is not at the base",
                gh: vec![
                    base(),
                    (merge_call(HEAD), shape_answer(MADE, LATER, &[SECOND, HEAD])),
                ],
                fake: Box::new(|hub| {
                    hub.create_queue_ref(REPO, BUILD, SECOND).unwrap();
                }),
                ask: merge(TIP, HEAD),
                says: "Err(Parse)",
            },
        ]
    }

    fn commit_cases() -> Vec<Case> {
        vec![
            Case {
                name: "a commit is made",
                gh: vec![
                    (shape_call(TIP), shape_answer(TIP, TREE, &[])),
                    (commit_call(TREE), shape_answer(MADE, TREE, &[TIP])),
                ],
                fake: Box::new(|_| {}),
                ask: Box::new(|on| {
                    let tree = on.commit_shape(REPO, TIP).unwrap().tree;
                    shown(on.commit_tree(REPO, &tree, TIP, "m"))
                }),
                says: "Made",
            },
            Case {
                name: "a commit of no tree",
                gh: vec![(
                    commit_call(TREE),
                    Answer::fail(1, "gh: Tree SHA does not exist (HTTP 422)"),
                )],
                fake: Box::new(|_| {}),
                ask: Box::new(|on| shown(on.commit_tree(REPO, TREE, TIP, "m"))),
                says: r#"Refused { message: "Tree SHA does not exist" }"#,
            },
            Case {
                name: "the shape of no commit",
                gh: vec![(
                    shape_call(MADE),
                    Answer::fail(1, "gh: Not Found (HTTP 404)"),
                )],
                fake: Box::new(|_| {}),
                ask: Box::new(|on| shown(on.commit_shape(REPO, MADE))),
                says: "Err(NotFound)",
            },
            Case {
                name: "the links of a commit",
                gh: vec![(links_call(TIP), links_answer(false, &["src/link"]))],
                fake: Box::new(|hub| hub.put_links(REPO, TIP, Some(&["src/link"]))),
                ask: Box::new(|on| shown(on.tree_links(REPO, TIP))),
                says: r#"Some({"src/link"})"#,
            },
            Case {
                name: "the links of a tree cut short",
                gh: vec![(links_call(TIP), links_answer(true, &[]))],
                fake: Box::new(|hub| hub.put_links(REPO, TIP, None)),
                ask: Box::new(|on| shown(on.tree_links(REPO, TIP))),
                says: "None",
            },
            Case {
                name: "the links of no commit",
                gh: vec![(
                    links_call(MADE),
                    Answer::fail(1, "gh: Not Found (HTTP 404)"),
                )],
                fake: Box::new(|_| {}),
                ask: Box::new(|on| shown(on.tree_links(REPO, MADE))),
                says: "Err(NotFound)",
            },
        ]
    }

    fn compare_cases() -> Vec<Case> {
        let answer = |base: &str, count: usize| {
            let files: Vec<_> = (0..count)
                .map(|n| serde_json::json!({ "filename": format!("f{n}"), "previous_filename": null, "status": "modified" }))
                .collect();
            Answer::ok(serde_json::json!({ "merge_base": base, "files": files }).to_string())
        };
        let files = |count: usize| -> Box<dyn Fn(&FakeGitHub)> {
            Box::new(move |hub| {
                let files = (0..count).map(|n| changed(&format!("f{n}"), None));
                hub.put_pull(REPO, ready(14, LATER, files.collect()));
                let (sha, _) = merged(hub, BUILD, TIP, LATER);
                let whole = hub.compare_commits(REPO, TIP, &sha).unwrap();
                hub.put_comparison(REPO, TIP, HEAD, whole);
            })
        };
        let ask = || -> Ask {
            Box::new(|on| {
                shown(
                    on.compare_commits(REPO, TIP, HEAD)
                        .map(|seen| (seen.files.len(), seen.holds_base)),
                )
            })
        };
        vec![
            Case {
                name: "a whole comparison",
                gh: vec![(compare_call(), answer(TIP, 299))],
                fake: files(299),
                ask: ask(),
                says: "(299, true)",
            },
            Case {
                name: "a comparison at the limit",
                gh: vec![(compare_call(), answer(TIP, 300))],
                fake: files(301),
                ask: ask(),
                says: "(300, true)",
            },
            Case {
                name: "a head that does not hold the base",
                gh: vec![(compare_call(), answer(LATER, 0))],
                fake: Box::new(|_| {}),
                ask: ask(),
                says: "(0, false)",
            },
            Case {
                name: "a comparison GitHub does not have",
                gh: vec![(compare_call(), Answer::fail(1, "gh: Not Found (HTTP 404)"))],
                fake: Box::new(|hub| hub.lose_comparison(REPO, TIP, HEAD)),
                ask: ask(),
                says: "Err(NotFound)",
            },
        ]
    }

    fn label_cases() -> Vec<Case> {
        let on_twelve = |on: bool| -> Ask {
            Box::new(move |tracker| {
                shown(
                    tracker
                        .set_pull_label(REPO, 12, LABEL, on)
                        .and_then(|()| tracker.has_pull_label(REPO, 12, LABEL)),
                )
            })
        };
        vec![
            Case {
                name: "a label that is on",
                gh: vec![
                    (labels_call(12), Answer::ok(r#"["Queue:Out"]"#)),
                    (labels_call(12), Answer::ok(r#"["Queue:Out"]"#)),
                ],
                fake: Box::new(|hub| {
                    hub.set_pull_label(REPO, 12, "Queue:Out", true).unwrap();
                }),
                ask: on_twelve(true),
                says: "true",
            },
            Case {
                name: "a label that is off",
                gh: vec![
                    (labels_call(12), Answer::ok("[]")),
                    (labels_call(12), Answer::ok("[]")),
                ],
                fake: Box::new(|_| {}),
                ask: on_twelve(false),
                says: "false",
            },
            Case {
                name: "a label is added",
                gh: vec![
                    (labels_call(12), Answer::ok("[]")),
                    (
                        args(&[
                            "api",
                            "-X",
                            "POST",
                            &format!("repos/{REPO}/issues/12/labels"),
                            "-f",
                            "labels[]=queue:out",
                        ]),
                        Answer::ok("[]"),
                    ),
                    (labels_call(12), Answer::ok(r#"["queue:out"]"#)),
                ],
                fake: Box::new(|_| {}),
                ask: on_twelve(true),
                says: "true",
            },
            Case {
                name: "a label is removed",
                gh: vec![
                    (labels_call(12), Answer::ok(r#"["queue:out"]"#)),
                    (
                        args(&[
                            "api",
                            "-X",
                            "DELETE",
                            &format!("repos/{REPO}/issues/12/labels/queue%3Aout"),
                        ]),
                        Answer::ok("[]"),
                    ),
                    (labels_call(12), Answer::ok("[]")),
                ],
                fake: Box::new(|hub| {
                    hub.set_pull_label(REPO, 12, LABEL, true).unwrap();
                }),
                ask: on_twelve(false),
                says: "false",
            },
            Case {
                name: "a label on no pull request",
                gh: vec![(labels_call(99), Answer::fail(1, "gh: Not Found (HTTP 404)"))],
                fake: Box::new(|_| {}),
                ask: Box::new(|on| shown(on.set_pull_label(REPO, 99, LABEL, true))),
                says: "Err(NotFound)",
            },
        ]
    }

    fn check_cases() -> Vec<Case> {
        fn case(
            name: &'static str,
            run: Option<RefRun>,
            jobs: Vec<RefJob>,
            says: &'static str,
        ) -> Case {
            let rows: Vec<_> = run
                .iter()
                .map(|run| {
                    serde_json::json!({
                        "id": run.id, "workflow_id": run.workflow_id, "event": run.event,
                        "head_sha": run.head_sha, "head_branch": run.head_branch,
                        "same_repo": run.same_repo, "status": run.status,
                        "html_url": run.html_url,
                    })
                })
                .collect();
            let listed: Vec<_> = jobs
                .iter()
                .map(|job| {
                    serde_json::json!({ "name": job.name, "status": job.status, "conclusion": job.conclusion })
                })
                .collect();
            Case {
                name,
                gh: vec![
                    (
                        runs_call(),
                        Answer::ok(serde_json::Value::from(rows).to_string()),
                    ),
                    (
                        jobs_call(8),
                        Answer::ok(serde_json::Value::from(listed).to_string()),
                    ),
                ],
                fake: Box::new(move |hub| {
                    if let Some(run) = &run {
                        hub.put_ref_run(REPO, run.clone(), jobs.clone());
                    }
                }),
                ask: Box::new(|on| {
                    let names = ["check".to_owned()];
                    shown(
                        on.ref_checks(REPO, TIP, "push", "main", &names)
                            .map(|seen| {
                                let check = &seen[0];
                                (check.state, check.conclusion.clone(), check.run.is_some())
                            }),
                    )
                }),
                says,
            }
        }
        let done = |conclusion| {
            (
                Some(a_run(8, "main", "completed")),
                vec![a_job("check", "completed", Some(conclusion))],
            )
        };
        let mut cases: Vec<Case> = [
            ("a passed check", "success", r#"(Passed, "success", true)"#),
            ("a failed check", "failure", r#"(Failed, "failure", true)"#),
            ("a neutral check", "neutral", r#"(Failed, "neutral", true)"#),
            (
                "a skipped check",
                "skipped",
                r#"(Missing, "skipped", true)"#,
            ),
            (
                "a cancelled check",
                "cancelled",
                r#"(Interrupted, "cancelled", true)"#,
            ),
            (
                "a timed out check",
                "timed_out",
                r#"(Interrupted, "timed_out", true)"#,
            ),
        ]
        .into_iter()
        .map(|(name, conclusion, says)| {
            let (run, jobs) = done(conclusion);
            case(name, run, jobs, says)
        })
        .collect();
        cases.push(case(
            "a running check",
            Some(a_run(8, "main", "in_progress")),
            vec![a_job("check", "in_progress", None)],
            r#"(Pending, "in_progress", true)"#,
        ));
        cases.push(case(
            "a check a completed run does not name",
            Some(a_run(8, "main", "completed")),
            Vec::new(),
            r#"(Missing, "", true)"#,
        ));
        cases.push(case(
            "a run on another ref",
            Some(a_run(8, CANDIDATE, "completed")),
            vec![a_job("check", "completed", Some("failure"))],
            r#"(NoRun, "", false)"#,
        ));
        cases.push(case("no run", None, Vec::new(), r#"(NoRun, "", false)"#));
        cases
    }

    #[test]
    fn the_real_client_and_the_fake_give_the_same_variant_for_each_case() {
        let cases = [
            ref_cases(),
            merge_cases(),
            commit_cases(),
            compare_cases(),
            label_cases(),
            check_cases(),
        ];
        for case in cases.into_iter().flatten() {
            let gh = FakeTracker::new();
            for (call, answer) in case.gh {
                gh.on(call, answer);
            }
            let hub = hub();
            (case.fake)(&hub);
            assert_eq!((case.ask)(&gh), case.says, "gh: {}", case.name);
            assert_eq!((case.ask)(&hub), case.says, "fake: {}", case.name);
        }
    }

    #[test]
    fn an_error_from_any_queue_call_holds_no_token() {
        const TOKEN: &str = "ghs_queueSecretQueueSecretQueueSecret";
        let names = ["check".to_owned()];
        let asks: Vec<(&str, Ask)> = vec![
            ("create", create(BUILD, TIP)),
            ("delete", delete(BUILD)),
            ("merge", merge(TIP, HEAD)),
            (
                "commit",
                Box::new(|on| whole(on.commit_tree(REPO, TREE, TIP, "m"))),
            ),
            ("shape", Box::new(|on| whole(on.commit_shape(REPO, TIP)))),
            ("links", Box::new(|on| whole(on.tree_links(REPO, TIP)))),
            (
                "compare",
                Box::new(|on| whole(on.compare_commits(REPO, TIP, HEAD))),
            ),
            (
                "has label",
                Box::new(|on| whole(on.has_pull_label(REPO, 12, LABEL))),
            ),
            ("branches", Box::new(|on| whole(on.queue_refs(REPO)))),
            (
                "set label",
                Box::new(|on| whole(on.set_pull_label(REPO, 12, LABEL, true))),
            ),
            (
                "checks",
                Box::new(move |on| whole(on.ref_checks(REPO, TIP, "push", "main", &names))),
            ),
        ];
        fn whole<T: std::fmt::Debug>(answer: Result<T, TrackerError>) -> String {
            match answer {
                Ok(answer) => format!("{answer:?}"),
                Err(error) => format!("{error} {error:?}"),
            }
        }
        for body in [
            r#"[ -n "$GH_TOKEN" ] && echo "gh: refused $* (HTTP 422)" >&2; exit 1"#,
            r#"[ -n "$GH_TOKEN" ] && echo "gh: server error $* (HTTP 502)" >&2; exit 1"#,
            r#"[ -n "$GH_TOKEN" ] && echo "gh: not found $* (HTTP 404)" >&2; exit 1"#,
            r#"echo "$GH_TOKEN""#,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::FakeClock::new());
            let gh = GhCli::new("tom", TOKEN, clock, Budgets::default().of("tom"))
                .with_program(fake_gh(dir.path(), body));
            for (name, ask) in &asks {
                let said = ask(&gh);
                assert!(!said.contains(TOKEN), "{name}: {said}");
            }
        }
    }
}
