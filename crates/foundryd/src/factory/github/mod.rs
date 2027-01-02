//! The tracker behind a trait: GitHub through `gh`, or a fake in tests.
//!
//! [`Gh`] has one required call, [`Gh::gh`], which runs `gh` once with the arguments given, and
//! every [`Gh`] is an [`IssueHost`] and a [`CodeHost`] whose reads are in [`read`] and whose writes are in
//! [`write`](mod@write), so the real [`GhCli`] and the [`FakeTracker`] read and write GitHub by the same code,
//! and a test scripts the fake by the `gh` arguments as the runner's tests script `gh`. Ported
//! from the runner's `src/tracker/github.ts` and `src/tracker/approvalHistory.ts`.
//!
//! Only a tracker built with a hider can post a comment: the comment writes are on
//! [`Commenting`], which [`Hiding`] implements and a bare [`GhCli`] or [`FakeTracker`] does not.
//! Every comment body goes through the hider and then `text::for_comment`, and the factory's
//! own markers are added after both. Nothing in the daemon builds a [`Hiding`] yet: the run
//! code that will (tasks 22 and on) is to pass a hider that calls `secrets::hide_known` on the
//! machine's store (task 7), and neither that function nor that code exists today.

pub mod app;
pub mod fake;
pub mod gh;
pub mod read;
pub mod write;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::factory::{IssueKey, RunId, TurnMode};

use super::lifecycle::State;
use super::lifecycle::approval::{Approval, TextCheck};
use super::text;
use super::worker::Target;

pub use fake::{DirectorCall, FakeGitHub, FakeIssue, FakeMerge, FakePull, FakeTracker};
pub use gh::{
    Answer, Budget, Budgets, GhCli, LoginBudget, Quota, Spent, UNKNOWN_RESET_WAIT, budget_of,
    command_key, label_write_of,
};
pub use read::{
    Activity, Actor, Blocker, BodyEdit, BranchRules, ChangedFile, ChangedFiles, CheckState,
    CheckStatus, ChecksRule, Comment, CommitShape, ComparedFile, Comparison, DropReason, Dropped,
    FactoryIdentity, Feedback, FeedbackKind, InlineComment, InstructorComment, InstructorComments,
    InstructorWords, IssueDetail, IssueLabels, IssueSnapshot, IssueSummary, LatestReview, Listing,
    MergeState, Mergeable, MergedHold, MergedPull, OpenPullRequest, PullChange, PullFile, PullHead,
    PullRequest, PullSummary, PullToMerge, RefCheck, RefCheckState, RefJob, RefRun, ReviewState,
    RulesetView, RunPull, SnapshotIssue, WorkflowRun,
};
pub use write::{
    Claim, CommentBody, FailedRuns, GhCouncil, GhDirector, IssueComment, MARKER, OwnComment,
    QueueRefGone, Retried, STATUS_MARKER, SquashMerge, as_posted_body, claim_comment,
    claim_comment_in, claim_marker, marked, newest_claim, newest_opening, own_among, own_comments,
};

/// Hides the secrets it knows in text that is about to leave the machine. The factory's is to
/// be `secrets::hide_known` over the machine's secret store, read at the time of each call;
/// that function and the code that passes it are not written yet.
pub type Hider = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// A tracker built with a hider: `gh` as the tracker it wraps, and every comment body through
/// the hider.
pub struct Hiding {
    hosts: Hosts,
    hider: Hider,
    poster: Option<Posting>,
    arbiter: Option<ArbiterPosting>,
    ruling: Option<RulingPosting>,
    director: Option<DirectorPosting>,
    council: Option<CouncilPosting>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Poster {
    pub login: String,
    pub token: String,
}

impl Poster {
    pub(crate) fn without_token(&self, text: &str) -> String {
        if self.token.is_empty() {
            text.to_owned()
        } else {
            text.replace(&self.token, "***")
        }
    }
}

impl std::fmt::Debug for Poster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Poster")
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum NoPoster {
    Never(String),
    Missing(String),
    Later(TrackerError),
}

impl From<app::MintError> for NoPoster {
    fn from(error: app::MintError) -> Self {
        use app::MintError;
        let message = error.to_string();
        match error {
            MintError::RateLimited { .. } => Self::Later(TrackerError::RateLimited {
                command: "mint the review token".into(),
                stderr: message,
            }),
            MintError::Network { .. } | MintError::Answer { .. } | MintError::Store { .. } => {
                Self::Later(TrackerError::Other {
                    kind: OtherKind::NoAnswer,
                    message,
                })
            }
            MintError::Refused { status, .. } if status >= 500 => {
                Self::Later(TrackerError::Other {
                    kind: OtherKind::NoAnswer,
                    message,
                })
            }
            MintError::NoApp { .. }
            | MintError::KeyRefused { .. }
            | MintError::NoInstallation { .. }
            | MintError::Refused { .. } => Self::Never(message),
        }
    }
}

pub type Posting = Arc<dyn Fn() -> Result<Poster, NoPoster> + Send + Sync>;

pub type ArbiterPosting = Arc<dyn Fn() -> Result<Poster, NoPoster> + Send + Sync>;

pub trait DirectorPoster: Send + Sync + std::fmt::Debug {
    fn login(&self) -> &str;

    fn as_posted(&self, text: &str) -> Result<String, TrackerError> {
        Ok(text::for_comment(text))
    }

    fn post_comment(&self, repo: &str, issue: IssueKey, text: &str)
    -> Result<String, TrackerError>;

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<IssueComment>, TrackerError>;

    fn post_pr_comment(&self, repo: &str, pr: u64, text: &str) -> Result<String, TrackerError>;

    fn pr_comments(&self, repo: &str, pr: u64) -> Result<Vec<IssueComment>, TrackerError>;

    fn move_label(
        &self,
        repo: &str,
        issue: IssueKey,
        from: State,
        to: State,
    ) -> Result<(), TrackerError>;
}

pub trait CouncilPoster: Send + Sync + std::fmt::Debug {
    fn login(&self) -> &str;

    fn post(&self, repo: &str, pr: u64, text: &str, marker: &str) -> Result<u64, TrackerError>;

    fn marked(&self, repo: &str, pr: u64, marker: &str) -> Result<Option<u64>, TrackerError>;
}

pub type RulingPosting = Arc<dyn Fn(Poster) -> Arc<dyn DirectorPoster> + Send + Sync>;

pub type CouncilPosting = Arc<dyn Fn(Poster) -> Arc<dyn CouncilPoster> + Send + Sync>;

type DirectorEver = Arc<dyn Fn() -> Result<(), NoPoster> + Send + Sync>;

type DirectorBuild = Arc<dyn Fn() -> Result<Arc<dyn DirectorPoster>, NoPoster> + Send + Sync>;

#[derive(Clone)]
pub struct DirectorPosting {
    ever: DirectorEver,
    poster: DirectorBuild,
}

impl DirectorPosting {
    pub fn new(
        ever: impl Fn() -> Result<(), NoPoster> + Send + Sync + 'static,
        poster: impl Fn() -> Result<Arc<dyn DirectorPoster>, NoPoster> + Send + Sync + 'static,
    ) -> Self {
        Self {
            ever: Arc::new(ever),
            poster: Arc::new(poster),
        }
    }

    pub fn never(reason: String) -> Self {
        let again = reason.clone();
        Self::new(
            move || Err(NoPoster::Never(reason.clone())),
            move || Err(NoPoster::Never(again.clone())),
        )
    }

    pub fn could_post(&self) -> Result<(), NoPoster> {
        (self.ever)()
    }

    pub fn poster(&self) -> Result<Arc<dyn DirectorPoster>, NoPoster> {
        (self.poster)()
    }
}

pub trait DirectorPostings: Send + Sync {
    fn director_posting(
        &self,
        settings: &foundry_proto::settings::SharedSettings,
        repo: &str,
    ) -> DirectorPosting;
}

#[derive(Clone)]
pub struct Hosts {
    pub issues: Arc<dyn IssueHost>,
    pub code: Arc<dyn CodeHost>,
}

impl<T: IssueHost + CodeHost + 'static> From<Arc<T>> for Hosts {
    fn from(both: Arc<T>) -> Self {
        Self {
            issues: both.clone(),
            code: both,
        }
    }
}

impl Hiding {
    /// `hosts` with every comment body it posts also through `hider`.
    pub fn new(hosts: impl Into<Hosts>, hider: Hider) -> Self {
        Self {
            hosts: hosts.into(),
            hider,
            poster: None,
            arbiter: None,
            ruling: None,
            director: None,
            council: None,
        }
    }

    pub fn with_poster(mut self, poster: Posting) -> Self {
        self.poster = Some(poster);
        self
    }

    pub fn with_arbiter_poster(mut self, arbiter: ArbiterPosting) -> Self {
        self.arbiter = Some(arbiter);
        self
    }

    pub fn with_ruling_poster(mut self, ruling: RulingPosting) -> Self {
        self.ruling = Some(ruling);
        self
    }

    pub fn with_director_poster(mut self, director: DirectorPosting) -> Self {
        self.director = Some(director);
        self
    }

    pub fn with_council_poster(mut self, council: CouncilPosting) -> Self {
        self.council = Some(council);
        self
    }

    fn issues(&self) -> &dyn IssueHost {
        self.hosts.issues.as_ref()
    }

    fn code(&self) -> &dyn CodeHost {
        self.hosts.code.as_ref()
    }
}

impl std::fmt::Debug for Hiding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hiding").finish_non_exhaustive()
    }
}

impl IssueHost for Hiding {
    forward_tracker!(issues => ISSUES);

    fn retry_stuck(
        &self,
        repo: &str,
        issue: IssueKey,
        approved_at: &str,
    ) -> Result<Retried, TrackerError> {
        self.hosts.issues.retry_stuck(repo, issue, approved_at)
    }
}

impl CodeHost for Hiding {
    forward_tracker!(code => CODE);
}

impl Commenting for Hiding {
    fn hide(&self, text: &str) -> String {
        (self.hider)(text)
    }

    fn review_poster(&self) -> Result<Poster, NoPoster> {
        match &self.poster {
            Some(poster) => poster(),
            None => Err(NoPoster::Never(
                "this tracker names no one to post a review".into(),
            )),
        }
    }

    fn arbiter_poster(&self) -> Result<Poster, NoPoster> {
        match &self.arbiter {
            Some(arbiter) => arbiter(),
            None => Err(NoPoster::Never(
                "this tracker names no arbiter to post a ruling".into(),
            )),
        }
    }

    fn ruling_poster(&self) -> Result<Arc<dyn DirectorPoster>, NoPoster> {
        match &self.ruling {
            Some(ruling) => self.arbiter_poster().map(|poster| ruling(poster)),
            None => Err(NoPoster::Never(NO_RULING_POSTER.into())),
        }
    }

    fn director_could_post(&self) -> Result<(), NoPoster> {
        match &self.director {
            Some(director) => director.could_post(),
            None => Err(NoPoster::Never(NO_DIRECTOR.into())),
        }
    }

    fn director_poster(&self) -> Result<Arc<dyn DirectorPoster>, NoPoster> {
        match &self.director {
            Some(director) => director.poster(),
            None => Err(NoPoster::Never(NO_DIRECTOR.into())),
        }
    }

    fn council_poster(&self) -> Result<Arc<dyn CouncilPoster>, NoPoster> {
        match &self.council {
            Some(council) => self.review_poster().map(|poster| council(poster)),
            None => Err(NoPoster::Never(NO_COUNCIL_POSTER.into())),
        }
    }
}

const NO_RULING_POSTER: &str = "this tracker names no one to post the Director's rulings";

const NO_COUNCIL_POSTER: &str = "this tracker names no one to post a council review";

const NO_DIRECTOR: &str = "this tracker names no director to post as";

macro_rules! forward_tracker {
    ($to:ident => ISSUES) => {
        $crate::factory::github::forward_tracker!(@issues $to []);
    };
    ($to:ident => ISSUES except $($skip:ident),+ $(,)?) => {
        $crate::factory::github::forward_tracker!(@issues $to [$($skip)+]);
    };
    ($to:ident => CODE) => {
        $crate::factory::github::forward_tracker!(@code $to []);
    };
    ($to:ident => CODE except $($skip:ident),+ $(,)?) => {
        $crate::factory::github::forward_tracker!(@code $to [$($skip)+]);
    };
    ($to:ident => $($method:ident),+ $(,)?) => {
        $($crate::factory::github::forward_tracker!(@ $to $method);)+
    };
    (@issues $to:ident $skips:tt) => {
        $crate::factory::github::forward_tracker!(@each $to $skips label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, merged_hold, open_blockers, text_blockers, open_blocked, activity_since, set_state, set_issue_label, close_not_planned, assign, unassign, issue_comments, instructor_comments, trusted_comments, create_issue_comment, edit_issue_comment, label_names, create_label, ensure_labels);
    };
    (@code $to:ident $skips:tt) => {
        $crate::factory::github::forward_tracker!(@each $to $skips pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, default_branch, branch_tip, file_at, typed_comments, pr_comments, create_pr_comment, mark_pr_ready, mark_pr_draft, merge_pull_request, put_file, open_pull_request, delete_queue_ref, pull_label_names, create_pull_label, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, failed_pull_runs, rerun_failed_jobs, cancel_queue_runs);
    };
    (@each $to:ident $skips:tt $($method:ident),+) => {
        $($crate::factory::github::forward_tracker!(@unless $to $method $skips);)+
    };
    (@unless $to:ident label_writes [label_writes $($rest:ident)*]) => {};
    (@unless $to:ident snapshot [snapshot $($rest:ident)*]) => {};
    (@unless $to:ident list_issues [list_issues $($rest:ident)*]) => {};
    (@unless $to:ident issue [issue $($rest:ident)*]) => {};
    (@unless $to:ident issue_labels [issue_labels $($rest:ident)*]) => {};
    (@unless $to:ident approval [approval $($rest:ident)*]) => {};
    (@unless $to:ident claimed_approval [claimed_approval $($rest:ident)*]) => {};
    (@unless $to:ident text_check [text_check $($rest:ident)*]) => {};
    (@unless $to:ident text_edited_since [text_edited_since $($rest:ident)*]) => {};
    (@unless $to:ident merged_hold [merged_hold $($rest:ident)*]) => {};
    (@unless $to:ident open_blockers [open_blockers $($rest:ident)*]) => {};
    (@unless $to:ident text_blockers [text_blockers $($rest:ident)*]) => {};
    (@unless $to:ident open_blocked [open_blocked $($rest:ident)*]) => {};
    (@unless $to:ident close_not_planned [close_not_planned $($rest:ident)*]) => {};
    (@unless $to:ident activity_since [activity_since $($rest:ident)*]) => {};
    (@unless $to:ident pr_feedback [pr_feedback $($rest:ident)*]) => {};
    (@unless $to:ident pull_request [pull_request $($rest:ident)*]) => {};
    (@unless $to:ident pull_request_text [pull_request_text $($rest:ident)*]) => {};
    (@unless $to:ident pull_request_summary [pull_request_summary $($rest:ident)*]) => {};
    (@unless $to:ident open_pull_requests_on_head [open_pull_requests_on_head $($rest:ident)*]) => {};
    (@unless $to:ident branch_merged [branch_merged $($rest:ident)*]) => {};
    (@unless $to:ident open_pull_requests_closing [open_pull_requests_closing $($rest:ident)*]) => {};
    (@unless $to:ident checks [checks $($rest:ident)*]) => {};
    (@unless $to:ident pull_request_files [pull_request_files $($rest:ident)*]) => {};
    (@unless $to:ident pull_request_change [pull_request_change $($rest:ident)*]) => {};
    (@unless $to:ident actions_checks [actions_checks $($rest:ident)*]) => {};
    (@unless $to:ident branch_rules [branch_rules $($rest:ident)*]) => {};
    (@unless $to:ident ruleset [ruleset $($rest:ident)*]) => {};
    (@unless $to:ident pull_to_merge [pull_to_merge $($rest:ident)*]) => {};
    (@unless $to:ident pull_head [pull_head $($rest:ident)*]) => {};
    (@unless $to:ident workflow_run [workflow_run $($rest:ident)*]) => {};
    (@unless $to:ident review_state [review_state $($rest:ident)*]) => {};
    (@unless $to:ident instructor_wrote [instructor_wrote $($rest:ident)*]) => {};
    (@unless $to:ident squash_message [squash_message $($rest:ident)*]) => {};
    (@unless $to:ident squash_merge [squash_merge $($rest:ident)*]) => {};
    (@unless $to:ident default_branch [default_branch $($rest:ident)*]) => {};
    (@unless $to:ident branch_tip [branch_tip $($rest:ident)*]) => {};
    (@unless $to:ident file_at [file_at $($rest:ident)*]) => {};
    (@unless $to:ident set_state [set_state $($rest:ident)*]) => {};
    (@unless $to:ident set_issue_label [set_issue_label $($rest:ident)*]) => {};
    (@unless $to:ident assign [assign $($rest:ident)*]) => {};
    (@unless $to:ident unassign [unassign $($rest:ident)*]) => {};
    (@unless $to:ident issue_comments [issue_comments $($rest:ident)*]) => {};
    (@unless $to:ident typed_comments [typed_comments $($rest:ident)*]) => {};
    (@unless $to:ident pr_comments [pr_comments $($rest:ident)*]) => {};
    (@unless $to:ident instructor_comments [instructor_comments $($rest:ident)*]) => {};
    (@unless $to:ident trusted_comments [trusted_comments $($rest:ident)*]) => {};
    (@unless $to:ident create_issue_comment [create_issue_comment $($rest:ident)*]) => {};
    (@unless $to:ident create_pr_comment [create_pr_comment $($rest:ident)*]) => {};
    (@unless $to:ident edit_issue_comment [edit_issue_comment $($rest:ident)*]) => {};
    (@unless $to:ident label_names [label_names $($rest:ident)*]) => {};
    (@unless $to:ident create_label [create_label $($rest:ident)*]) => {};
    (@unless $to:ident ensure_labels [ensure_labels $($rest:ident)*]) => {};
    (@unless $to:ident mark_pr_ready [mark_pr_ready $($rest:ident)*]) => {};
    (@unless $to:ident mark_pr_draft [mark_pr_draft $($rest:ident)*]) => {};
    (@unless $to:ident merge_pull_request [merge_pull_request $($rest:ident)*]) => {};
    (@unless $to:ident put_file [put_file $($rest:ident)*]) => {};
    (@unless $to:ident open_pull_request [open_pull_request $($rest:ident)*]) => {};
    (@unless $to:ident delete_queue_ref [delete_queue_ref $($rest:ident)*]) => {};
    (@unless $to:ident pull_label_names [pull_label_names $($rest:ident)*]) => {};
    (@unless $to:ident create_pull_label [create_pull_label $($rest:ident)*]) => {};
    (@unless $to:ident set_pull_label [set_pull_label $($rest:ident)*]) => {};
    (@unless $to:ident commit_shape [commit_shape $($rest:ident)*]) => {};
    (@unless $to:ident tree_links [tree_links $($rest:ident)*]) => {};
    (@unless $to:ident compare_commits [compare_commits $($rest:ident)*]) => {};
    (@unless $to:ident has_pull_label [has_pull_label $($rest:ident)*]) => {};
    (@unless $to:ident queue_refs [queue_refs $($rest:ident)*]) => {};
    (@unless $to:ident ref_checks [ref_checks $($rest:ident)*]) => {};
    (@unless $to:ident cancel_pull_runs [cancel_pull_runs $($rest:ident)*]) => {};
    (@unless $to:ident rerun_cancelled_pull_runs [rerun_cancelled_pull_runs $($rest:ident)*]) => {};
    (@unless $to:ident failed_pull_runs [failed_pull_runs $($rest:ident)*]) => {};
    (@unless $to:ident rerun_failed_jobs [rerun_failed_jobs $($rest:ident)*]) => {};
    (@unless $to:ident cancel_queue_runs [cancel_queue_runs $($rest:ident)*]) => {};
    (@unless $to:ident $method:ident [$first:ident $($rest:ident)*]) => {
        $crate::factory::github::forward_tracker!(@unless $to $method [$($rest)*]);
    };
    (@unless $to:ident $method:ident []) => {
        $crate::factory::github::forward_tracker!(@ $to $method);
    };
    (@ $to:ident label_writes) => {
        fn label_writes(&self, repo: &str) -> u64 {
            $crate::factory::github::IssueHost::label_writes(self.$to(), repo)
        }
    };
    (@ $to:ident snapshot) => {
        fn snapshot(&self, repo: &str, read_at: ::std::time::Duration) -> ::std::result::Result<$crate::factory::github::IssueSnapshot, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::snapshot(self.$to(), repo, read_at)
        }
    };
    (@ $to:ident list_issues) => {
        fn list_issues(&self, repo: &str, state: $crate::factory::lifecycle::State) -> ::std::result::Result<$crate::factory::github::Listing<$crate::factory::github::IssueSummary>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::list_issues(self.$to(), repo, state)
        }
    };
    (@ $to:ident issue) => {
        fn issue(&self, repo: &str, number: ::foundry_proto::factory::IssueKey) -> ::std::result::Result<$crate::factory::github::IssueDetail, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::issue(self.$to(), repo, number)
        }
    };
    (@ $to:ident issue_labels) => {
        fn issue_labels(&self, repo: &str, numbers: &[::foundry_proto::factory::IssueKey]) -> ::std::result::Result<::std::collections::BTreeMap<::foundry_proto::factory::IssueKey, $crate::factory::github::IssueLabels>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::issue_labels(self.$to(), repo, numbers)
        }
    };
    (@ $to:ident approval) => {
        fn approval(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, instructors: &[String], bots: &[String]) -> ::std::result::Result<$crate::factory::lifecycle::approval::Approval, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::approval(self.$to(), repo, issue, instructors, bots)
        }
    };
    (@ $to:ident claimed_approval) => {
        fn claimed_approval(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, identity: &$crate::factory::github::FactoryIdentity, instructors: &[String]) -> ::std::result::Result<$crate::factory::lifecycle::approval::Approval, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::claimed_approval(self.$to(), repo, issue, identity, instructors)
        }
    };
    (@ $to:ident text_check) => {
        fn text_check(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, since: &str, instructors: &[String], bots: &[String]) -> ::std::result::Result<$crate::factory::lifecycle::approval::TextCheck, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::text_check(self.$to(), repo, issue, since, instructors, bots)
        }
    };
    (@ $to:ident text_edited_since) => {
        fn text_edited_since(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, since: &str) -> ::std::result::Result<bool, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::text_edited_since(self.$to(), repo, issue, since)
        }
    };
    (@ $to:ident merged_hold) => {
        fn merged_hold(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, prs: &::std::collections::BTreeSet<u64>, branches: &::std::collections::BTreeSet<String>, instructors: &[String]) -> ::std::result::Result<$crate::factory::github::MergedHold, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::merged_hold(self.$to(), repo, issue, prs, branches, instructors)
        }
    };
    (@ $to:ident open_blocked) => {
        fn open_blocked(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey) -> ::std::result::Result<Vec<$crate::factory::github::Blocker>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::open_blocked(self.$to(), repo, issue)
        }
    };
    (@ $to:ident close_not_planned) => {
        fn close_not_planned(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::close_not_planned(self.$to(), repo, issue)
        }
    };
    (@ $to:ident open_blockers) => {
        fn open_blockers(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey) -> ::std::result::Result<Vec<$crate::factory::github::Blocker>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::open_blockers(self.$to(), repo, issue)
        }
    };
    (@ $to:ident text_blockers) => {
        fn text_blockers(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, body: &str) -> ::std::result::Result<Vec<$crate::factory::github::Blocker>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::text_blockers(self.$to(), repo, issue, body)
        }
    };
    (@ $to:ident activity_since) => {
        fn activity_since(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, since: &str, instructors: &[String]) -> ::std::result::Result<$crate::factory::github::Activity, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::activity_since(self.$to(), repo, issue, since, instructors)
        }
    };
    (@ $to:ident pr_feedback) => {
        fn pr_feedback(&self, repo: &str, pr: u64, since: &str, floor: &str, instructors: &[String]) -> ::std::result::Result<Vec<$crate::factory::github::Feedback>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pr_feedback(self.$to(), repo, pr, since, floor, instructors)
        }
    };
    (@ $to:ident pull_request) => {
        fn pull_request(&self, repo: &str, number: u64) -> ::std::result::Result<Option<$crate::factory::github::PullRequest>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_request(self.$to(), repo, number)
        }
    };
    (@ $to:ident pull_request_text) => {
        fn pull_request_text(&self, repo: &str, number: u64) -> ::std::result::Result<(String, String), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_request_text(self.$to(), repo, number)
        }
    };
    (@ $to:ident pull_request_summary) => {
        fn pull_request_summary(&self, repo: &str, number: u64) -> ::std::result::Result<$crate::factory::github::PullSummary, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_request_summary(self.$to(), repo, number)
        }
    };
    (@ $to:ident open_pull_requests_on_head) => {
        fn open_pull_requests_on_head(&self, repo: &str, head: &str) -> ::std::result::Result<Vec<$crate::factory::github::OpenPullRequest>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::open_pull_requests_on_head(self.$to(), repo, head)
        }
    };
    (@ $to:ident branch_merged) => {
        fn branch_merged(&self, repo: &str, branch: &str) -> ::std::result::Result<bool, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::branch_merged(self.$to(), repo, branch)
        }
    };
    (@ $to:ident open_pull_requests_closing) => {
        fn open_pull_requests_closing(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey) -> ::std::result::Result<Vec<$crate::factory::github::OpenPullRequest>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::open_pull_requests_closing(self.$to(), repo, issue)
        }
    };
    (@ $to:ident checks) => {
        fn checks(&self, repo: &str, sha: &str, names: &[String]) -> ::std::result::Result<Vec<$crate::factory::github::CheckStatus>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::checks(self.$to(), repo, sha, names)
        }
    };
    (@ $to:ident pull_request_files) => {
        fn pull_request_files(&self, repo: &str, pr: u64) -> ::std::result::Result<$crate::factory::github::ChangedFiles, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_request_files(self.$to(), repo, pr)
        }
    };
    (@ $to:ident pull_request_change) => {
        fn pull_request_change(&self, repo: &str, pr: u64) -> ::std::result::Result<$crate::factory::github::PullChange, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_request_change(self.$to(), repo, pr)
        }
    };
    (@ $to:ident actions_checks) => {
        fn actions_checks(&self, repo: &str, sha: &str, names: &[String]) -> ::std::result::Result<Vec<$crate::factory::github::CheckStatus>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::actions_checks(self.$to(), repo, sha, names)
        }
    };
    (@ $to:ident branch_rules) => {
        fn branch_rules(&self, repo: &str, branch: &str) -> ::std::result::Result<$crate::factory::github::BranchRules, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::branch_rules(self.$to(), repo, branch)
        }
    };
    (@ $to:ident ruleset) => {
        fn ruleset(&self, repo: &str, id: u64) -> ::std::result::Result<$crate::factory::github::RulesetView, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::ruleset(self.$to(), repo, id)
        }
    };
    (@ $to:ident pull_to_merge) => {
        fn pull_to_merge(&self, repo: &str, pr: u64) -> ::std::result::Result<$crate::factory::github::PullToMerge, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_to_merge(self.$to(), repo, pr)
        }
    };
    (@ $to:ident workflow_run) => {
        fn workflow_run(&self, repo: &str, check_url: &str) -> ::std::result::Result<$crate::factory::github::WorkflowRun, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::workflow_run(self.$to(), repo, check_url)
        }
    };
    (@ $to:ident pull_head) => {
        fn pull_head(&self, repo: &str, pr: u64) -> ::std::result::Result<$crate::factory::github::PullHead, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_head(self.$to(), repo, pr)
        }
    };
    (@ $to:ident review_state) => {
        fn review_state(&self, repo: &str, pr: u64, bots: &[String]) -> ::std::result::Result<$crate::factory::github::ReviewState, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::review_state(self.$to(), repo, pr, bots)
        }
    };
    (@ $to:ident instructor_wrote) => {
        fn instructor_wrote(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, pr: u64, instructors: &[String]) -> ::std::result::Result<$crate::factory::github::InstructorWords, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::instructor_wrote(self.$to(), repo, issue, pr, instructors)
        }
    };
    (@ $to:ident squash_message) => {
        fn squash_message(&self, repo: &str, pr: u64) -> ::std::result::Result<String, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::squash_message(self.$to(), repo, pr)
        }
    };
    (@ $to:ident squash_merge) => {
        fn squash_merge(&self, repo: &str, pr: u64, sha: &str, message: &str) -> ::std::result::Result<$crate::factory::github::SquashMerge, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::squash_merge(self.$to(), repo, pr, sha, message)
        }
    };
    (@ $to:ident default_branch) => {
        fn default_branch(&self, repo: &str) -> ::std::result::Result<String, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::default_branch(self.$to(), repo)
        }
    };
    (@ $to:ident branch_tip) => {
        fn branch_tip(&self, repo: &str, branch: &str) -> ::std::result::Result<String, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::branch_tip(self.$to(), repo, branch)
        }
    };
    (@ $to:ident file_at) => {
        fn file_at(&self, repo: &str, path: &str, sha: &str) -> ::std::result::Result<String, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::file_at(self.$to(), repo, path, sha)
        }
    };
    (@ $to:ident set_state) => {
        fn set_state(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, state: $crate::factory::lifecycle::State) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::set_state(self.$to(), repo, issue, state)
        }
    };
    (@ $to:ident set_issue_label) => {
        fn set_issue_label(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, label: &str, on: bool) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::set_issue_label(self.$to(), repo, issue, label, on)
        }
    };
    (@ $to:ident retry_stuck) => {
        fn retry_stuck(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, approved_at: &str) -> ::std::result::Result<$crate::factory::github::Retried, $crate::factory::github::TrackerError> {
            $crate::factory::github::write::retry_stuck(self.$to(), self, repo, $crate::factory::github::gh_number(repo, issue)?, approved_at)
        }
    };
    (@ $to:ident assign) => {
        fn assign(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, login: &str) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::assign(self.$to(), repo, issue, login)
        }
    };
    (@ $to:ident unassign) => {
        fn unassign(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, login: &str) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::unassign(self.$to(), repo, issue, login)
        }
    };
    (@ $to:ident pr_comments) => {
        fn pr_comments(&self, repo: &str, pr: u64) -> ::std::result::Result<Vec<$crate::factory::github::IssueComment>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pr_comments(self.$to(), repo, pr)
        }
    };
    (@ $to:ident typed_comments) => {
        fn typed_comments(&self, repo: &str, issue: u64) -> ::std::result::Result<Vec<$crate::factory::council::Comment>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::typed_comments(self.$to(), repo, issue)
        }
    };
    (@ $to:ident instructor_comments) => {
        fn instructor_comments(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, instructors: &[String]) -> ::std::result::Result<$crate::factory::github::InstructorComments, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::instructor_comments(self.$to(), repo, issue, instructors)
        }
    };
    (@ $to:ident trusted_comments) => {
        fn trusted_comments(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, instructors: &[String], factory: &$crate::factory::github::FactoryIdentity) -> ::std::result::Result<Vec<$crate::factory::github::InstructorComment>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::trusted_comments(self.$to(), repo, issue, instructors, factory)
        }
    };
    (@ $to:ident issue_comments) => {
        fn issue_comments(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey) -> ::std::result::Result<Vec<$crate::factory::github::IssueComment>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::issue_comments(self.$to(), repo, issue)
        }
    };
    (@ $to:ident create_issue_comment) => {
        fn create_issue_comment(&self, repo: &str, issue: ::foundry_proto::factory::IssueKey, body: &$crate::factory::github::CommentBody) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::create_issue_comment(self.$to(), repo, issue, body)
        }
    };
    (@ $to:ident create_pr_comment) => {
        fn create_pr_comment(&self, repo: &str, pr: u64, body: &$crate::factory::github::CommentBody) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::create_pr_comment(self.$to(), repo, pr, body)
        }
    };
    (@ $to:ident edit_issue_comment) => {
        fn edit_issue_comment(&self, repo: &str, id: u64, body: &$crate::factory::github::CommentBody) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::edit_issue_comment(self.$to(), repo, id, body)
        }
    };
    (@ $to:ident label_names) => {
        fn label_names(&self, repo: &str) -> ::std::result::Result<Vec<String>, $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::label_names(self.$to(), repo)
        }
    };
    (@ $to:ident create_label) => {
        fn create_label(&self, repo: &str, name: &str, color: &str, description: &str) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::IssueHost::create_label(self.$to(), repo, name, color, description)
        }
    };
    (@ $to:ident ensure_labels) => {
        fn ensure_labels(&self, repo: &str) -> ::std::result::Result<Vec<$crate::factory::lifecycle::State>, $crate::factory::github::TrackerError> {
            $crate::factory::github::write::ensure_labels(self, repo)
        }
    };
    (@ $to:ident mark_pr_ready) => {
        fn mark_pr_ready(&self, repo: &str, pr: u64) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::mark_pr_ready(self.$to(), repo, pr)
        }
    };
    (@ $to:ident mark_pr_draft) => {
        fn mark_pr_draft(&self, repo: &str, pr: u64) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::mark_pr_draft(self.$to(), repo, pr)
        }
    };
    (@ $to:ident merge_pull_request) => {
        fn merge_pull_request(&self, repo: &str, pr: u64, sha: &str, may_send: &mut dyn FnMut() -> bool) -> ::std::result::Result<bool, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::merge_pull_request(self.$to(), repo, pr, sha, may_send)
        }
    };
    (@ $to:ident put_file) => {
        fn put_file(&self, repo: &str, from_sha: &str, branch: &str, path: &str, text: &str, message: &str) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::put_file(self.$to(), repo, from_sha, branch, path, text, message)
        }
    };
    (@ $to:ident open_pull_request) => {
        fn open_pull_request(&self, repo: &str, head: &str, base: &str, title: &str, body: &str) -> ::std::result::Result<(u64, String), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::open_pull_request(self.$to(), repo, head, base, title, body)
        }
    };
    (@ $to:ident delete_queue_ref) => {
        fn delete_queue_ref(&self, repo: &str, branch: &str) -> ::std::result::Result<$crate::factory::github::QueueRefGone, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::delete_queue_ref(self.$to(), repo, branch)
        }
    };
    (@ $to:ident pull_label_names) => {
        fn pull_label_names(&self, repo: &str) -> ::std::result::Result<::std::vec::Vec<::std::string::String>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::pull_label_names(self.$to(), repo)
        }
    };
    (@ $to:ident create_pull_label) => {
        fn create_pull_label(&self, repo: &str, name: &str, color: &str, description: &str) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::create_pull_label(self.$to(), repo, name, color, description)
        }
    };
    (@ $to:ident set_pull_label) => {
        fn set_pull_label(&self, repo: &str, pr: u64, label: &str, on: bool) -> ::std::result::Result<(), $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::set_pull_label(self.$to(), repo, pr, label, on)
        }
    };
    (@ $to:ident commit_shape) => {
        fn commit_shape(&self, repo: &str, sha: &str) -> ::std::result::Result<$crate::factory::github::CommitShape, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::commit_shape(self.$to(), repo, sha)
        }
    };
    (@ $to:ident tree_links) => {
        fn tree_links(&self, repo: &str, sha: &str) -> ::std::result::Result<::std::option::Option<::std::collections::BTreeSet<::std::string::String>>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::tree_links(self.$to(), repo, sha)
        }
    };
    (@ $to:ident compare_commits) => {
        fn compare_commits(&self, repo: &str, base: &str, head: &str) -> ::std::result::Result<$crate::factory::github::Comparison, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::compare_commits(self.$to(), repo, base, head)
        }
    };
    (@ $to:ident has_pull_label) => {
        fn has_pull_label(&self, repo: &str, pr: u64, label: &str) -> ::std::result::Result<bool, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::has_pull_label(self.$to(), repo, pr, label)
        }
    };
    (@ $to:ident queue_refs) => {
        fn queue_refs(&self, repo: &str) -> ::std::result::Result<Vec<String>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::queue_refs(self.$to(), repo)
        }
    };
    (@ $to:ident ref_checks) => {
        fn ref_checks(&self, repo: &str, sha: &str, event: &str, branch: &str, names: &[String]) -> ::std::result::Result<Vec<$crate::factory::github::RefCheck>, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::ref_checks(self.$to(), repo, sha, event, branch, names)
        }
    };
    (@ $to:ident cancel_pull_runs) => {
        fn cancel_pull_runs(&self, repo: &str, sha: &str) -> ::std::result::Result<usize, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::cancel_pull_runs(self.$to(), repo, sha)
        }
    };
    (@ $to:ident cancel_queue_runs) => {
        fn cancel_queue_runs(&self, repo: &str, branch: &str) -> ::std::result::Result<usize, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::cancel_queue_runs(self.$to(), repo, branch)
        }
    };
    (@ $to:ident rerun_cancelled_pull_runs) => {
        fn rerun_cancelled_pull_runs(&self, repo: &str, sha: &str) -> ::std::result::Result<usize, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::rerun_cancelled_pull_runs(self.$to(), repo, sha)
        }
    };
    (@ $to:ident failed_pull_runs) => {
        fn failed_pull_runs(&self, repo: &str, sha: &str) -> ::std::result::Result<$crate::factory::github::FailedRuns, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::failed_pull_runs(self.$to(), repo, sha)
        }
    };
    (@ $to:ident rerun_failed_jobs) => {
        fn rerun_failed_jobs(&self, repo: &str, runs: &[u64]) -> ::std::result::Result<usize, $crate::factory::github::TrackerError> {
            $crate::factory::github::CodeHost::rerun_failed_jobs(self.$to(), repo, runs)
        }
    };
}

pub(crate) use forward_tracker;

/// Why a `gh` call gave no answer. The text names the command with every comment body shown
/// as its size, and never holds a token: a token reaches `gh` only through its environment.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TrackerError {
    /// `gh` was still running at its time limit and was killed with everything it started.
    #[error("`{command}` timed out after {seconds} s")]
    Timeout { command: String, seconds: u64 },
    /// GitHub or `gh` refused the project's credential (a login's or the App's).
    #[error("`{command}` was refused GitHub's authentication: {}", stderr.trim())]
    Auth { command: String, stderr: String },
    /// GitHub is rate limiting the project's credential (a login or `app:<owner>`): the primary limit, the secondary limit or an HTTP 429.
    #[error("`{command}` hit GitHub's rate limit: {}", stderr.trim())]
    RateLimited { command: String, stderr: String },
    /// The credential's budget (a login's or `app:<owner>`'s) for the command is spent: the call was refused before `gh` ran.
    #[error("GitHub's {budget} limit for {login} is spent until {until}")]
    Paused {
        login: String,
        budget: Budget,
        until: String,
    },
    /// GitHub said the thing asked for is not there: `gh` failed with an HTTP 404.
    #[error("`{command}` exited with status {status}: {}", stderr.trim_end())]
    NotFound {
        command: String,
        status: i32,
        stderr: String,
    },
    /// Anything else, with its kind: `gh` could not start, failed, printed too much or printed
    /// what the call did not expect, or an argument was refused before any call.
    #[error("{message}")]
    Other { kind: OtherKind, message: String },
}

impl TrackerError {
    pub fn gave_no_answer(&self) -> bool {
        matches!(
            self,
            Self::Timeout { .. }
                | Self::Other {
                    kind: OtherKind::NoAnswer,
                    ..
                }
        )
    }

    pub fn refused(&self) -> bool {
        matches!(
            self,
            Self::NotFound { .. }
                | Self::Other {
                    kind: OtherKind::Failed | OtherKind::InvalidArgument,
                    ..
                }
        )
    }
}

/// Which failure a [`TrackerError::Other`] is, so a caller tells them apart without reading the
/// text. These are the failures the runner tags apart and its callers switch on
/// (`GitHubSpawnError`, `GitHubInvalidArgument`, `GitHubParse`), and two for the rest: no
/// answer from GitHub, and any other failure, read as a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OtherKind {
    /// `gh` could not be started.
    NotStarted,
    /// An argument was refused before any call.
    InvalidArgument,
    /// `gh` answered with output the call did not expect.
    Parse,
    /// `gh` got no answer from GitHub: the call was ended by a signal or printed more than its
    /// limit, or `gh` said so in one of the shapes `github::gh::finish` names. Asking again
    /// may get one.
    NoAnswer,
    /// `gh` failed in a way no other variant names, read as GitHub refusing the call.
    Failed,
}

pub trait Gh: Send + Sync {
    /// Runs `gh` once with `args` and answers its stdout, or why it gave none.
    fn gh(&self, args: &[String]) -> Result<String, TrackerError>;

    /// How many label writes of `repo` succeeded through this `gh` seam: an `issue edit` that
    /// adds or removes a label, an `issue close`, an `issue reopen`. It only grows, so a snapshot
    /// that kept it can tell a write came after it. A seam that does not count answers 0. A
    /// tracker that wraps another must forward [`IssueHost::label_writes`] to it (as [`Hiding`]
    /// does): 0 would keep the pass on a snapshot up to [`SNAPSHOT_EVERY`] old after its own
    /// label writes, and nothing would say so.
    ///
    /// [`SNAPSHOT_EVERY`]: crate::factory::pass::SNAPSHOT_EVERY
    fn label_writes(&self, repo: &str) -> u64 {
        let _ = repo;
        0
    }
}

/// GitHub read and written by typed calls. Each call names the repo (`owner/name`) it reads,
/// so one tracker serves every repo of a login.
pub trait IssueHost: Send + Sync {
    fn label_writes(&self, repo: &str) -> u64;

    /// The project's open issues with any `factory:*` label, read by one GraphQL search, and
    /// `read_at`, the clock reading as the read begins: [`read::snapshot`].
    fn snapshot(&self, repo: &str, read_at: Duration) -> Result<IssueSnapshot, TrackerError>;

    /// The open issues with the state's label, at most [`read::LIST_LIMIT`].
    fn list_issues(&self, repo: &str, state: State) -> Result<Listing<IssueSummary>, TrackerError>;

    /// One issue with its labels, assignees and body.
    fn issue(&self, repo: &str, number: IssueKey) -> Result<IssueDetail, TrackerError>;

    /// The labels and open or closed state of each issue numbered, read 100 to a call; a number
    /// GitHub has no issue for is not in the answer.
    fn issue_labels(
        &self,
        repo: &str,
        numbers: &[IssueKey],
    ) -> Result<std::collections::BTreeMap<IssueKey, IssueLabels>, TrackerError>;

    /// Whether an instructor or one of the GitHub App bots `bots` applied the `factory:ready`
    /// label in force and every edit since was an instructor's or a bot's.
    fn approval(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
        bots: &[String],
    ) -> Result<Approval, TrackerError>;

    fn claimed_approval(
        &self,
        repo: &str,
        issue: IssueKey,
        identity: &FactoryIdentity,
        instructors: &[String],
    ) -> Result<Approval, TrackerError>;

    /// Whether the issue text is as an instructor left it at `since`, edited since by
    /// instructors and the GitHub App bots `bots` alone.
    fn text_check(
        &self,
        repo: &str,
        issue: IssueKey,
        since: &str,
        instructors: &[String],
        bots: &[String],
    ) -> Result<TextCheck, TrackerError>;

    /// Whether anyone, an instructor included, edited the body or renamed the title at or
    /// after `since`.
    fn text_edited_since(
        &self,
        repo: &str,
        issue: IssueKey,
        since: &str,
    ) -> Result<bool, TrackerError>;

    fn merged_hold(
        &self,
        repo: &str,
        issue: IssueKey,
        prs: &BTreeSet<u64>,
        branches: &BTreeSet<String>,
        instructors: &[String],
    ) -> Result<MergedHold, TrackerError>;

    /// The open issues GitHub's dependency links say block `issue`.
    fn open_blockers(&self, repo: &str, issue: IssueKey) -> Result<Vec<Blocker>, TrackerError>;

    fn open_blocked(&self, repo: &str, issue: IssueKey) -> Result<Vec<Blocker>, TrackerError>;

    fn close_not_planned(&self, repo: &str, issue: IssueKey) -> Result<(), TrackerError>;

    /// The issues the `## Depends on` section of `body`, issue `issue`'s body, names that are
    /// not closed.
    fn text_blockers(
        &self,
        repo: &str,
        issue: IssueKey,
        body: &str,
    ) -> Result<Vec<Blocker>, TrackerError>;

    /// What the instructors wrote on the issue after `since`: comments and a body edit.
    fn activity_since(
        &self,
        repo: &str,
        issue: IssueKey,
        since: &str,
        instructors: &[String],
    ) -> Result<Activity, TrackerError>;

    /// Moves the issue to `state`: adds its label, removes every other `factory:*` label, and
    /// touches nothing else. Makes no edit when the labels are already so.
    fn set_state(&self, repo: &str, issue: IssueKey, state: State) -> Result<(), TrackerError>;

    fn set_issue_label(
        &self,
        repo: &str,
        issue: IssueKey,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError>;

    /// Moves a stuck issue to ready: reads its labels and, only when it carries `factory:stuck`
    /// and its text is still as an instructor approved it at `approved_at`, makes the one edit
    /// that swaps it for `factory:ready`. Writes nothing otherwise.
    fn retry_stuck(
        &self,
        repo: &str,
        issue: IssueKey,
        approved_at: &str,
    ) -> Result<Retried, TrackerError>;

    /// Assigns `login` to the issue.
    fn assign(&self, repo: &str, issue: IssueKey, login: &str) -> Result<(), TrackerError>;

    /// Takes `login` off the issue's assignees.
    fn unassign(&self, repo: &str, issue: IssueKey, login: &str) -> Result<(), TrackerError>;

    /// Every comment on the issue, in the order GitHub lists them, for [`newest_claim`].
    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<IssueComment>, TrackerError>;

    fn instructor_comments(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
    ) -> Result<InstructorComments, TrackerError>;

    fn trusted_comments(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
        factory: &FactoryIdentity,
    ) -> Result<Vec<InstructorComment>, TrackerError>;

    /// The names of every label the repo has.
    fn label_names(&self, repo: &str) -> Result<Vec<String>, TrackerError>;

    /// Creates a label. `color` is six hex digits without the `#`. One that exists is an error.
    fn create_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), TrackerError>;

    /// Creates the factory labels the repo lacks, in lifecycle order, and answers their states.
    fn ensure_labels(&self, repo: &str) -> Result<Vec<State>, TrackerError>;

    fn create_issue_comment(
        &self,
        repo: &str,
        issue: IssueKey,
        body: &CommentBody,
    ) -> Result<(), TrackerError>;

    fn edit_issue_comment(
        &self,
        repo: &str,
        id: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError>;
}

pub trait CodeHost: Send + Sync {
    /// The instructors' reviews and comments on pull request `pr` after `since`, oldest first,
    /// reading back no further than `floor`.
    fn pr_feedback(
        &self,
        repo: &str,
        pr: u64,
        since: &str,
        floor: &str,
        instructors: &[String],
    ) -> Result<Vec<Feedback>, TrackerError>;

    /// The pull request with its head and state; `None` for a number the repo does not have.
    fn pull_request(&self, repo: &str, number: u64) -> Result<Option<PullRequest>, TrackerError>;

    fn pull_request_text(&self, repo: &str, number: u64) -> Result<(String, String), TrackerError>;

    fn pull_request_summary(&self, repo: &str, number: u64) -> Result<PullSummary, TrackerError>;

    /// The open pull requests from the branch `head`, forks included.
    fn open_pull_requests_on_head(
        &self,
        repo: &str,
        head: &str,
    ) -> Result<Vec<OpenPullRequest>, TrackerError>;

    fn branch_merged(&self, repo: &str, branch: &str) -> Result<bool, TrackerError>;

    /// How each named check stands on the commit `sha`, in the order asked.
    fn checks(
        &self,
        repo: &str,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError>;

    /// The files pull request `pr` changes, and whether GitHub listed them all. The CI gate reads
    /// them to choose where an attempt is gated.
    fn pull_request_files(&self, repo: &str, pr: u64) -> Result<ChangedFiles, TrackerError>;
    fn pull_request_change(&self, repo: &str, pr: u64) -> Result<PullChange, TrackerError>;

    /// How each named check stands on the commit `sha`, by the GitHub Actions runs alone. An
    /// attempt gated in CI is decided by it.
    fn actions_checks(
        &self,
        repo: &str,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError>;

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<BranchRules, TrackerError>;

    fn ruleset(&self, repo: &str, id: u64) -> Result<RulesetView, TrackerError>;

    fn pull_to_merge(&self, repo: &str, pr: u64) -> Result<PullToMerge, TrackerError>;

    fn workflow_run(&self, repo: &str, check_url: &str) -> Result<WorkflowRun, TrackerError>;

    fn pull_head(&self, repo: &str, pr: u64) -> Result<PullHead, TrackerError>;

    fn review_state(
        &self,
        repo: &str,
        pr: u64,
        bots: &[String],
    ) -> Result<ReviewState, TrackerError>;

    fn instructor_wrote(
        &self,
        repo: &str,
        issue: IssueKey,
        pr: u64,
        instructors: &[String],
    ) -> Result<InstructorWords, TrackerError>;

    fn squash_message(&self, repo: &str, pr: u64) -> Result<String, TrackerError>;

    fn squash_merge(
        &self,
        repo: &str,
        pr: u64,
        sha: &str,
        message: &str,
    ) -> Result<SquashMerge, TrackerError>;

    /// The repo's default branch.
    fn default_branch(&self, repo: &str) -> Result<String, TrackerError>;

    /// The full commit id at the tip of `branch`.
    fn branch_tip(&self, repo: &str, branch: &str) -> Result<String, TrackerError>;

    /// The text of the file at `path` in the commit `sha`.
    fn file_at(&self, repo: &str, path: &str, sha: &str) -> Result<String, TrackerError>;

    fn typed_comments(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Vec<crate::factory::council::Comment>, TrackerError>;

    fn pr_comments(&self, repo: &str, pr: u64) -> Result<Vec<IssueComment>, TrackerError>;

    /// Takes pull request `pr` out of draft. One already ready counts as done.
    fn mark_pr_ready(&self, repo: &str, pr: u64) -> Result<(), TrackerError>;

    /// Puts pull request `pr` back to draft. One already a draft, or no longer open, counts as
    /// done.
    fn mark_pr_draft(&self, repo: &str, pr: u64) -> Result<(), TrackerError>;

    fn merge_pull_request(
        &self,
        repo: &str,
        pr: u64,
        sha: &str,
        may_send: &mut dyn FnMut() -> bool,
    ) -> Result<bool, TrackerError>;

    fn put_file(
        &self,
        repo: &str,
        from_sha: &str,
        branch: &str,
        path: &str,
        text: &str,
        message: &str,
    ) -> Result<(), TrackerError>;

    fn open_pull_request(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(u64, String), TrackerError>;

    fn open_pull_requests_closing(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<OpenPullRequest>, TrackerError>;

    fn create_pr_comment(
        &self,
        repo: &str,
        pr: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError>;
    fn delete_queue_ref(&self, repo: &str, branch: &str) -> Result<QueueRefGone, TrackerError>;
    fn pull_label_names(&self, repo: &str) -> Result<Vec<String>, TrackerError>;
    fn create_pull_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), TrackerError>;
    fn set_pull_label(
        &self,
        repo: &str,
        pr: u64,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError>;
    fn commit_shape(&self, repo: &str, sha: &str) -> Result<CommitShape, TrackerError>;
    fn tree_links(&self, repo: &str, sha: &str) -> Result<Option<BTreeSet<String>>, TrackerError>;
    fn compare_commits(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Comparison, TrackerError>;
    fn has_pull_label(&self, repo: &str, pr: u64, label: &str) -> Result<bool, TrackerError>;
    fn queue_refs(&self, repo: &str) -> Result<Vec<String>, TrackerError>;
    fn ref_checks(
        &self,
        repo: &str,
        sha: &str,
        event: &str,
        branch: &str,
        names: &[String],
    ) -> Result<Vec<RefCheck>, TrackerError>;
    fn cancel_pull_runs(&self, repo: &str, sha: &str) -> Result<usize, TrackerError> {
        let _ = (repo, sha);
        Ok(0)
    }
    fn rerun_cancelled_pull_runs(&self, repo: &str, sha: &str) -> Result<usize, TrackerError> {
        let _ = (repo, sha);
        Ok(0)
    }
    fn failed_pull_runs(&self, repo: &str, sha: &str) -> Result<FailedRuns, TrackerError> {
        let _ = (repo, sha);
        Ok(FailedRuns::default())
    }
    fn rerun_failed_jobs(&self, repo: &str, runs: &[u64]) -> Result<usize, TrackerError> {
        let _ = (repo, runs);
        Ok(0)
    }
    fn cancel_queue_runs(&self, repo: &str, branch: &str) -> Result<usize, TrackerError> {
        let _ = (repo, branch);
        Ok(0)
    }
}

pub(crate) fn gh_number(repo: &str, issue: IssueKey) -> Result<u64, TrackerError> {
    issue.plain().ok_or_else(|| TrackerError::Other {
        kind: OtherKind::InvalidArgument,
        message: format!("{issue} is not an issue of the GitHub repo {repo}"),
    })
}

impl<T: Gh> IssueHost for T {
    fn label_writes(&self, repo: &str) -> u64 {
        Gh::label_writes(self, repo)
    }

    fn snapshot(&self, repo: &str, read_at: Duration) -> Result<IssueSnapshot, TrackerError> {
        read::snapshot(self, repo, read_at)
    }

    fn list_issues(&self, repo: &str, state: State) -> Result<Listing<IssueSummary>, TrackerError> {
        read::list_issues(self, repo, state)
    }

    fn issue(&self, repo: &str, number: IssueKey) -> Result<IssueDetail, TrackerError> {
        read::issue(self, repo, gh_number(repo, number)?)
    }

    fn issue_labels(
        &self,
        repo: &str,
        numbers: &[IssueKey],
    ) -> Result<std::collections::BTreeMap<IssueKey, IssueLabels>, TrackerError> {
        let numbers = numbers
            .iter()
            .map(|number| gh_number(repo, *number))
            .collect::<Result<Vec<u64>, _>>()?;
        read::issue_labels(self, repo, &numbers)
    }

    fn approval(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
        bots: &[String],
    ) -> Result<Approval, TrackerError> {
        read::approval(self, repo, gh_number(repo, issue)?, instructors, bots)
    }

    fn claimed_approval(
        &self,
        repo: &str,
        issue: IssueKey,
        identity: &FactoryIdentity,
        instructors: &[String],
    ) -> Result<Approval, TrackerError> {
        read::claimed_approval(self, repo, gh_number(repo, issue)?, identity, instructors)
    }

    fn text_check(
        &self,
        repo: &str,
        issue: IssueKey,
        since: &str,
        instructors: &[String],
        bots: &[String],
    ) -> Result<TextCheck, TrackerError> {
        read::text_check(
            self,
            repo,
            gh_number(repo, issue)?,
            since,
            instructors,
            bots,
        )
    }

    fn text_edited_since(
        &self,
        repo: &str,
        issue: IssueKey,
        since: &str,
    ) -> Result<bool, TrackerError> {
        read::text_edited_since(self, repo, gh_number(repo, issue)?, since)
    }

    fn merged_hold(
        &self,
        repo: &str,
        issue: IssueKey,
        prs: &BTreeSet<u64>,
        branches: &BTreeSet<String>,
        instructors: &[String],
    ) -> Result<MergedHold, TrackerError> {
        read::merged_hold(
            self,
            repo,
            gh_number(repo, issue)?,
            prs,
            branches,
            instructors,
        )
    }

    fn open_blockers(&self, repo: &str, issue: IssueKey) -> Result<Vec<Blocker>, TrackerError> {
        read::open_blockers(self, repo, gh_number(repo, issue)?)
    }

    fn open_blocked(&self, repo: &str, issue: IssueKey) -> Result<Vec<Blocker>, TrackerError> {
        read::open_blocked(self, repo, gh_number(repo, issue)?)
    }

    fn close_not_planned(&self, repo: &str, issue: IssueKey) -> Result<(), TrackerError> {
        write::close_not_planned(self, repo, gh_number(repo, issue)?)
    }

    fn text_blockers(
        &self,
        repo: &str,
        issue: IssueKey,
        body: &str,
    ) -> Result<Vec<Blocker>, TrackerError> {
        read::text_blockers(self, repo, gh_number(repo, issue)?, body)
    }

    fn activity_since(
        &self,
        repo: &str,
        issue: IssueKey,
        since: &str,
        instructors: &[String],
    ) -> Result<Activity, TrackerError> {
        read::activity_since(self, repo, gh_number(repo, issue)?, since, instructors)
    }

    fn set_state(&self, repo: &str, issue: IssueKey, state: State) -> Result<(), TrackerError> {
        write::set_state(self, repo, gh_number(repo, issue)?, state)
    }

    fn set_issue_label(
        &self,
        repo: &str,
        issue: IssueKey,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError> {
        write::set_issue_label(self, repo, gh_number(repo, issue)?, label, on)
    }

    fn retry_stuck(
        &self,
        repo: &str,
        issue: IssueKey,
        approved_at: &str,
    ) -> Result<Retried, TrackerError> {
        write::retry_stuck(self, self, repo, gh_number(repo, issue)?, approved_at)
    }

    fn assign(&self, repo: &str, issue: IssueKey, login: &str) -> Result<(), TrackerError> {
        write::assign(self, repo, gh_number(repo, issue)?, login)
    }

    fn unassign(&self, repo: &str, issue: IssueKey, login: &str) -> Result<(), TrackerError> {
        write::unassign(self, repo, gh_number(repo, issue)?, login)
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<IssueComment>, TrackerError> {
        write::issue_comments(self, repo, gh_number(repo, issue)?)
    }

    fn instructor_comments(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
    ) -> Result<InstructorComments, TrackerError> {
        read::instructor_comments(self, repo, gh_number(repo, issue)?, instructors)
    }

    fn trusted_comments(
        &self,
        repo: &str,
        issue: IssueKey,
        instructors: &[String],
        factory: &FactoryIdentity,
    ) -> Result<Vec<InstructorComment>, TrackerError> {
        read::trusted_comments(self, repo, gh_number(repo, issue)?, instructors, factory)
    }

    fn create_issue_comment(
        &self,
        repo: &str,
        issue: IssueKey,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        write::create_issue_comment(self, repo, gh_number(repo, issue)?, body)
    }

    fn edit_issue_comment(
        &self,
        repo: &str,
        id: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        write::edit_issue_comment(self, repo, id, body)
    }

    fn label_names(&self, repo: &str) -> Result<Vec<String>, TrackerError> {
        write::label_names(self, repo)
    }

    fn create_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), TrackerError> {
        write::create_label(self, repo, name, color, description)
    }

    fn ensure_labels(&self, repo: &str) -> Result<Vec<State>, TrackerError> {
        write::ensure_labels(self, repo)
    }
}

impl<T: Gh> CodeHost for T {
    fn pr_feedback(
        &self,
        repo: &str,
        pr: u64,
        since: &str,
        floor: &str,
        instructors: &[String],
    ) -> Result<Vec<Feedback>, TrackerError> {
        read::pr_feedback(self, repo, pr, since, floor, instructors)
    }

    fn pull_request(&self, repo: &str, number: u64) -> Result<Option<PullRequest>, TrackerError> {
        read::pull_request(self, repo, number)
    }

    fn pull_request_text(&self, repo: &str, number: u64) -> Result<(String, String), TrackerError> {
        read::pull_request_text(self, repo, number)
    }

    fn pull_request_summary(&self, repo: &str, number: u64) -> Result<PullSummary, TrackerError> {
        read::pull_request_summary(self, repo, number)
    }

    fn open_pull_requests_on_head(
        &self,
        repo: &str,
        head: &str,
    ) -> Result<Vec<OpenPullRequest>, TrackerError> {
        read::open_pull_requests_on_head(self, repo, head)
    }

    fn branch_merged(&self, repo: &str, branch: &str) -> Result<bool, TrackerError> {
        read::branch_merged(self, repo, branch)
    }

    fn open_pull_requests_closing(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<OpenPullRequest>, TrackerError> {
        read::open_pull_requests_closing(self, repo, gh_number(repo, issue)?)
    }

    fn checks(
        &self,
        repo: &str,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError> {
        read::checks(self, repo, sha, names)
    }

    fn pull_request_files(&self, repo: &str, pr: u64) -> Result<ChangedFiles, TrackerError> {
        read::pull_request_files(self, repo, pr)
    }

    fn pull_request_change(&self, repo: &str, pr: u64) -> Result<PullChange, TrackerError> {
        read::pull_request_change(self, repo, pr)
    }

    fn actions_checks(
        &self,
        repo: &str,
        sha: &str,
        names: &[String],
    ) -> Result<Vec<CheckStatus>, TrackerError> {
        read::actions_checks(self, repo, sha, names)
    }

    fn branch_rules(&self, repo: &str, branch: &str) -> Result<BranchRules, TrackerError> {
        read::branch_rules(self, repo, branch)
    }

    fn ruleset(&self, repo: &str, id: u64) -> Result<RulesetView, TrackerError> {
        read::ruleset(self, repo, id)
    }

    fn pull_to_merge(&self, repo: &str, pr: u64) -> Result<PullToMerge, TrackerError> {
        read::pull_to_merge(self, repo, pr)
    }

    fn workflow_run(&self, repo: &str, check_url: &str) -> Result<WorkflowRun, TrackerError> {
        read::workflow_run(self, repo, check_url)
    }

    fn pull_head(&self, repo: &str, pr: u64) -> Result<PullHead, TrackerError> {
        read::pull_head(self, repo, pr)
    }

    fn review_state(
        &self,
        repo: &str,
        pr: u64,
        bots: &[String],
    ) -> Result<ReviewState, TrackerError> {
        read::review_state(self, repo, pr, bots)
    }

    fn instructor_wrote(
        &self,
        repo: &str,
        issue: IssueKey,
        pr: u64,
        instructors: &[String],
    ) -> Result<InstructorWords, TrackerError> {
        read::instructor_wrote(self, repo, gh_number(repo, issue)?, pr, instructors)
    }

    fn squash_message(&self, repo: &str, pr: u64) -> Result<String, TrackerError> {
        write::squash_message(self, repo, pr)
    }

    fn squash_merge(
        &self,
        repo: &str,
        pr: u64,
        sha: &str,
        message: &str,
    ) -> Result<SquashMerge, TrackerError> {
        write::squash_merge(self, repo, pr, sha, message)
    }

    fn default_branch(&self, repo: &str) -> Result<String, TrackerError> {
        read::default_branch(self, repo)
    }

    fn branch_tip(&self, repo: &str, branch: &str) -> Result<String, TrackerError> {
        read::branch_tip(self, repo, branch)
    }

    fn file_at(&self, repo: &str, path: &str, sha: &str) -> Result<String, TrackerError> {
        read::file_at(self, repo, path, sha)
    }

    fn typed_comments(
        &self,
        repo: &str,
        issue: u64,
    ) -> Result<Vec<crate::factory::council::Comment>, TrackerError> {
        read::typed_comments(self, repo, issue)
    }

    fn pr_comments(&self, repo: &str, pr: u64) -> Result<Vec<IssueComment>, TrackerError> {
        write::issue_comments(self, repo, pr)
    }

    fn create_pr_comment(
        &self,
        repo: &str,
        pr: u64,
        body: &CommentBody,
    ) -> Result<(), TrackerError> {
        write::create_pr_comment(self, repo, pr, body)
    }

    fn mark_pr_ready(&self, repo: &str, pr: u64) -> Result<(), TrackerError> {
        write::mark_pr_ready(self, repo, pr)
    }

    fn mark_pr_draft(&self, repo: &str, pr: u64) -> Result<(), TrackerError> {
        write::mark_pr_draft(self, repo, pr)
    }

    fn merge_pull_request(
        &self,
        repo: &str,
        pr: u64,
        sha: &str,
        may_send: &mut dyn FnMut() -> bool,
    ) -> Result<bool, TrackerError> {
        write::merge_pull_request(self, repo, pr, sha, may_send)
    }

    fn put_file(
        &self,
        repo: &str,
        from_sha: &str,
        branch: &str,
        path: &str,
        text: &str,
        message: &str,
    ) -> Result<(), TrackerError> {
        write::put_file(self, repo, from_sha, branch, path, text, message)
    }

    fn open_pull_request(
        &self,
        repo: &str,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(u64, String), TrackerError> {
        write::open_pull_request(self, repo, head, base, title, body)
    }
    fn delete_queue_ref(&self, repo: &str, branch: &str) -> Result<QueueRefGone, TrackerError> {
        write::delete_queue_ref(self, repo, branch)
    }
    fn pull_label_names(&self, repo: &str) -> Result<Vec<String>, TrackerError> {
        write::label_names(self, repo)
    }
    fn create_pull_label(
        &self,
        repo: &str,
        name: &str,
        color: &str,
        description: &str,
    ) -> Result<(), TrackerError> {
        write::create_label(self, repo, name, color, description)
    }
    fn set_pull_label(
        &self,
        repo: &str,
        pr: u64,
        label: &str,
        on: bool,
    ) -> Result<(), TrackerError> {
        write::set_pull_label(self, repo, pr, label, on)
    }
    fn commit_shape(&self, repo: &str, sha: &str) -> Result<CommitShape, TrackerError> {
        read::commit_shape(self, repo, sha)
    }
    fn tree_links(&self, repo: &str, sha: &str) -> Result<Option<BTreeSet<String>>, TrackerError> {
        read::tree_links(self, repo, sha)
    }
    fn compare_commits(
        &self,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Comparison, TrackerError> {
        read::compare_commits(self, repo, base, head)
    }
    fn has_pull_label(&self, repo: &str, pr: u64, label: &str) -> Result<bool, TrackerError> {
        read::has_pull_label(self, repo, pr, label)
    }
    fn queue_refs(&self, repo: &str) -> Result<Vec<String>, TrackerError> {
        read::queue_refs(self, repo)
    }
    fn ref_checks(
        &self,
        repo: &str,
        sha: &str,
        event: &str,
        branch: &str,
        names: &[String],
    ) -> Result<Vec<RefCheck>, TrackerError> {
        read::ref_checks(self, repo, sha, event, branch, names)
    }

    fn cancel_pull_runs(&self, repo: &str, sha: &str) -> Result<usize, TrackerError> {
        write::cancel_pull_runs(self, repo, sha)
    }

    fn rerun_cancelled_pull_runs(&self, repo: &str, sha: &str) -> Result<usize, TrackerError> {
        write::rerun_cancelled_pull_runs(self, repo, sha)
    }

    fn failed_pull_runs(&self, repo: &str, sha: &str) -> Result<FailedRuns, TrackerError> {
        write::failed_pull_runs(self, repo, sha)
    }

    fn rerun_failed_jobs(&self, repo: &str, runs: &[u64]) -> Result<usize, TrackerError> {
        write::rerun_failed_jobs(self, repo, runs)
    }

    fn cancel_queue_runs(&self, repo: &str, branch: &str) -> Result<usize, TrackerError> {
        write::cancel_queue_runs(self, repo, branch)
    }
}

/// A tracker that may post comments: one built with a hider. Every body goes through
/// [`Commenting::hide`] and then `text::for_comment`, and the marker is added after both.
///
/// A post is not idempotent. An error once `gh` has run, a [`TrackerError::Timeout`] above all,
/// does not say whether GitHub made the comment, so posting again can post it twice. A caller
/// that must not double a comment reads [`IssueHost::issue_comments`] before it posts again: for a
/// claim, [`newest_claim`] says whether its marker is already there.
///
/// Outside the test fakes only [`Hiding`] implements it, so a tracker with no hider cannot post:
///
/// ```compile_fail
/// use foundryd::factory::github::{Commenting, FakeTracker};
///
/// FakeTracker::new().post_comment("o/r", 1.into(), "x").unwrap_err();
/// ```
///
/// Built with one, it can:
///
/// ```
/// use std::sync::Arc;
///
/// use foundryd::factory::github::{Commenting, FakeTracker, Hiding};
///
/// let tracker = Hiding::new(Arc::new(FakeTracker::new()), Arc::new(|text: &str| text.to_string()));
/// tracker.post_comment("o/r", 1.into(), "x").unwrap_err();
/// ```
pub trait Commenting: IssueHost + CodeHost {
    /// `text` with the secrets this tracker's hider knows hidden, before it goes into a comment.
    fn hide(&self, text: &str) -> String;

    fn review_poster(&self) -> Result<Poster, NoPoster> {
        Err(NoPoster::Never(
            "this tracker names no one to post a review".into(),
        ))
    }

    fn arbiter_poster(&self) -> Result<Poster, NoPoster> {
        Err(NoPoster::Never(
            "this tracker names no arbiter to post a ruling".into(),
        ))
    }

    fn ruling_poster(&self) -> Result<Arc<dyn DirectorPoster>, NoPoster> {
        Err(NoPoster::Never(NO_RULING_POSTER.into()))
    }

    fn director_could_post(&self) -> Result<(), NoPoster> {
        Err(NoPoster::Never(NO_DIRECTOR.into()))
    }

    fn director_poster(&self) -> Result<Arc<dyn DirectorPoster>, NoPoster> {
        Err(NoPoster::Never(NO_DIRECTOR.into()))
    }

    fn council_poster(&self) -> Result<Arc<dyn CouncilPoster>, NoPoster> {
        Err(NoPoster::Never(NO_COUNCIL_POSTER.into()))
    }

    /// Posts a comment on the issue, hidden, ending with [`MARKER`].
    fn post_comment(&self, repo: &str, issue: IssueKey, body: &str) -> Result<(), TrackerError> {
        write::post_comment(self, repo, issue, body)
    }

    fn post_decision(
        &self,
        repo: &str,
        issue: IssueKey,
        run: &RunId,
        body: &str,
    ) -> Result<(), TrackerError> {
        write::post_decision(self, repo, issue, run, body)
    }

    fn post_marked(
        &self,
        repo: &str,
        issue: IssueKey,
        marker: &str,
        body: &str,
    ) -> Result<(), TrackerError> {
        write::post_marked(self, repo, issue, marker, body)
    }

    /// Posts a comment on pull request `pr`, hidden, ending with [`MARKER`].
    fn comment_on_pr(&self, repo: &str, pr: u64, body: &str) -> Result<(), TrackerError> {
        write::comment_on_pr(self, repo, pr, body)
    }

    fn upsert_status_comment(
        &self,
        repo: &str,
        issue: IssueKey,
        identity: &FactoryIdentity,
        body: &str,
    ) -> Result<(), TrackerError> {
        write::upsert_status_comment(self, repo, issue, identity, body)
    }

    /// Posts Foundry's claim comment for `run` at `target`: [`claim_comment`].
    fn post_claim(
        &self,
        repo: &str,
        issue: IssueKey,
        run: &RunId,
        target: &Target,
        mode: TurnMode,
    ) -> Result<(), TrackerError> {
        write::post_claim(self, repo, issue, run, target, mode)
    }

    fn newest_own(
        &self,
        repo: &str,
        issue: IssueKey,
        identity: &FactoryIdentity,
    ) -> Result<Option<OwnComment>, TrackerError> {
        write::newest_own(self, repo, issue, identity)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod forwards_all_but {
    use std::sync::Arc;

    use super::{CodeHost, FakeGitHub, FakeTracker, IssueHost, TrackerError};

    struct OwnBranch {
        hub: FakeGitHub,
        gh: FakeTracker,
    }

    impl OwnBranch {
        fn hub(&self) -> &FakeGitHub {
            &self.hub
        }

        fn gh(&self) -> &FakeTracker {
            &self.gh
        }
    }

    impl IssueHost for OwnBranch {
        super::forward_tracker!(hub => ISSUES);
        super::forward_tracker!(gh => retry_stuck);
    }

    impl CodeHost for OwnBranch {
        super::forward_tracker!(hub => CODE except default_branch, branch_tip);

        fn default_branch(&self, _: &str) -> Result<String, TrackerError> {
            Ok("the wrapper's branch".into())
        }

        fn branch_tip(&self, _: &str, _: &str) -> Result<String, TrackerError> {
            Ok("the wrapper's tip".into())
        }
    }

    #[test]
    fn a_wrapper_answers_the_methods_it_names_and_forwards_the_rest() {
        let fake = FakeGitHub::new("factory", Arc::new(|text: &str| text.to_owned()));
        fake.set_tip("o/r", "main", "the fake's tip");
        fake.put_file("o/r", "README.md", "sha", "the fake's file");
        fake.put_repo_label("o/r", "the fake's label");
        let wrapper = OwnBranch {
            hub: fake,
            gh: FakeTracker::new(),
        };

        assert_eq!(
            wrapper.default_branch("o/r").unwrap(),
            "the wrapper's branch"
        );
        assert_eq!(
            wrapper.branch_tip("o/r", "main").unwrap(),
            "the wrapper's tip"
        );
        assert_eq!(
            wrapper.file_at("o/r", "README.md", "sha").unwrap(),
            "the fake's file"
        );
        let labels = wrapper.label_names("o/r").unwrap();
        assert!(labels.contains(&"the fake's label".to_owned()));
        assert_eq!(labels, wrapper.hub().label_names("o/r").unwrap());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod an_issue_key_with_a_prefix {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use foundry_proto::factory::IssueKey;

    use super::{
        CodeHost, Commenting, FactoryIdentity, Gh, IssueHost, State, TrackerError, gh_number, write,
    };

    #[derive(Default)]
    struct Counted(Mutex<Vec<Vec<String>>>);

    impl Gh for Counted {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            self.0.lock().unwrap().push(args.to_vec());
            Ok("{}".to_owned())
        }
    }

    fn key(text: &str) -> IssueKey {
        text.parse().unwrap()
    }

    #[test]
    fn is_no_issue_number_on_github() {
        assert_eq!(gh_number("acme/app", key("123")).unwrap(), 123);
        assert!(gh_number("acme/app", key("ISS-123")).is_err());
    }

    struct Wrapped(Counted);

    impl Wrapped {
        fn hub(&self) -> &Counted {
            &self.0
        }
    }

    impl IssueHost for Wrapped {
        super::forward_tracker!(hub => ISSUES);
        super::forward_tracker!(hub => retry_stuck);
    }

    impl CodeHost for Wrapped {
        super::forward_tracker!(hub => CODE);
    }

    impl Commenting for Counted {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    impl Commenting for Wrapped {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    fn refused_by_every_method(host: &impl Commenting, issue: IssueKey) {
        const REPO: &str = "acme/app";
        const SINCE: &str = "2026-07-01T00:00:00Z";
        let people = ["tom".to_owned()];
        let bots = ["factory-bot".to_owned()];
        let own = FactoryIdentity {
            logins: vec!["factory".to_owned()],
            bots: bots.to_vec(),
        };
        let answers = [
            ("issue", host.issue(REPO, issue).is_err()),
            (
                "issue_labels",
                host.issue_labels(REPO, &[key("7"), issue]).is_err(),
            ),
            (
                "approval",
                host.approval(REPO, issue, &people, &bots).is_err(),
            ),
            (
                "claimed_approval",
                host.claimed_approval(REPO, issue, &own, &people).is_err(),
            ),
            (
                "text_check",
                host.text_check(REPO, issue, SINCE, &people, &bots).is_err(),
            ),
            (
                "text_edited_since",
                host.text_edited_since(REPO, issue, SINCE).is_err(),
            ),
            (
                "merged_hold",
                host.merged_hold(REPO, issue, &BTreeSet::new(), &BTreeSet::new(), &people)
                    .is_err(),
            ),
            ("open_blockers", host.open_blockers(REPO, issue).is_err()),
            (
                "text_blockers",
                host.text_blockers(REPO, issue, "## Depends on\n\n- #7\n")
                    .is_err(),
            ),
            (
                "activity_since",
                host.activity_since(REPO, issue, SINCE, &people).is_err(),
            ),
            (
                "set_state",
                host.set_state(REPO, issue, State::Building).is_err(),
            ),
            (
                "set_issue_label",
                host.set_issue_label(REPO, issue, "priority:high", true)
                    .is_err(),
            ),
            ("retry_stuck", host.retry_stuck(REPO, issue, SINCE).is_err()),
            ("assign", host.assign(REPO, issue, "factory").is_err()),
            ("unassign", host.unassign(REPO, issue, "factory").is_err()),
            ("issue_comments", host.issue_comments(REPO, issue).is_err()),
            (
                "instructor_comments",
                host.instructor_comments(REPO, issue, &people).is_err(),
            ),
            (
                "trusted_comments",
                host.trusted_comments(REPO, issue, &people, &own).is_err(),
            ),
            (
                "create_issue_comment",
                write::post_comment(host, REPO, issue, "text").is_err(),
            ),
            (
                "open_pull_requests_closing",
                host.open_pull_requests_closing(REPO, issue).is_err(),
            ),
            (
                "instructor_wrote",
                host.instructor_wrote(REPO, issue, 12, &people).is_err(),
            ),
        ];
        let answered: Vec<&str> = answers
            .iter()
            .filter(|(_, refused)| !refused)
            .map(|(method, _)| *method)
            .collect();
        assert_eq!(answered, Vec::<&str>::new());
    }

    #[test]
    fn never_reaches_the_github_issue_of_its_number() {
        let wrapped = Wrapped(Counted::default());
        refused_by_every_method(&wrapped.0, key("ISS-123"));
        refused_by_every_method(&wrapped, key("ISS-123"));
        let gh = &wrapped.0;
        assert_eq!(*gh.0.lock().unwrap(), Vec::<Vec<String>>::new());

        let _ = gh.issue("acme/app", key("123"));
        assert_eq!(gh.0.lock().unwrap().len(), 1);
    }
}
