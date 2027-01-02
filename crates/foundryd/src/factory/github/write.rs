//! Writes to GitHub: labels, comments and claims.
//!
//! Each write runs `gh` through [`Gh::gh`], so the real `gh` and the fake are written to
//! alike. Ported from the writing half of the runner's `src/tracker/github.ts`. Every comment
//! body goes through the tracker's hider ([`Commenting::hide`]) and then [`text::for_comment`],
//! and the factory's own marker is added after both, since `for_comment` would hide the run id
//! and the machine id in a claim marker. Only a tracker built with a hider posts: see
//! [`Commenting`].

use std::collections::BTreeMap;
use std::str::FromStr;

use foundry_proto::factory::{IssueKey, RunId, TurnMode};
use serde::Deserialize;

use super::gh::{invalid_argument, parse_error};
use super::read::{
    FactoryIdentity, gh_json, gh_pages, held_pull_label, is_branch_path, is_plain_file_path,
    is_plain_ref_name, is_safe_branch_name, plain_owner_and_name, pull_request,
};
use super::{CodeHost, Commenting, Gh, IssueHost, OtherKind, TextCheck, TrackerError, gh_number};
use crate::factory::decision;
use crate::factory::lifecycle::State;
use crate::factory::text;
use crate::factory::worker::Target;
use crate::git_auth::percent_encoded;

/// Ends every comment the factory posts, so it can tell its own comments from instructors'.
pub const MARKER: &str = "<!-- softfac -->";

/// Ends the issue's one status comment in place of [`MARKER`]. It is the runner's marker, so on
/// a login the runner also used, Foundry takes over the runner's status comment and keeps it.
pub const STATUS_MARKER: &str = "<!-- softfac:status -->";

/// How Foundry's claim marker starts: `<!-- foundry:claim <run id> <machine or host kind> -->`.
const CLAIM_PREFIX: &str = "<!-- foundry:claim ";

/// How the runner's claim marker starts: `<!-- softfac:claim <machine> -->`.
const RUNNER_CLAIM_PREFIX: &str = "<!-- softfac:claim ";

/// How every claim marker ends.
const MARKER_END: &str = " -->";

/// What Foundry's claim comment says above its marker. Fixed words: nothing in them is hidden.
const CLAIM_TEXT: &str = "Claimed by Foundry.";

/// `body` and then `marker`, after a blank line.
pub(super) fn with_marker(body: &str, marker: &str) -> String {
    format!("{body}\n\n{marker}")
}

/// `body` as a comment may carry it: through the tracker's hider, then [`text::for_comment`],
/// then `marker` after both. The hider runs first, so a secret it knows goes whole before
/// `for_comment` can hide part of it and leave the rest unrecognised.
fn comment_body<G: Commenting + ?Sized>(gh: &G, body: &str, marker: &str) -> String {
    with_marker(&cleaned(gh, body), marker)
}

fn cleaned<G: Commenting + ?Sized>(gh: &G, body: &str) -> String {
    text::for_comment(&gh.hide(body))
}

/// `parts` and then `--repo <repo>`.
fn repo_args(parts: &[&str], repo: &str) -> Vec<String> {
    let mut args: Vec<String> = parts.iter().map(|part| part.to_string()).collect();
    args.push("--repo".into());
    args.push(repo.into());
    args
}

/// Runs a write and drops its stdout.
fn call<G: Gh + ?Sized>(gh: &G, args: &[String]) -> Result<(), TrackerError> {
    gh.gh(args).map(drop)
}

/// Whether `error` is `gh` failing with `said` on stderr.
fn failed_saying(error: &TrackerError, said: &str) -> bool {
    matches!(error, TrackerError::Other { kind: OtherKind::Failed, message } if message.contains(said))
}

// ---------------------------------------------------------------------------------------------
// The state label and assignees.
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct LabelsView {
    labels: Vec<LabelRow>,
}

#[derive(Deserialize)]
struct LabelRow {
    name: String,
}

/// The issue's labels, read with one `gh issue view`.
fn labels<G: Gh + ?Sized>(gh: &G, repo: &str, issue: u64) -> Result<Vec<String>, TrackerError> {
    let mut view = repo_args(&["issue", "view", &issue.to_string()], repo);
    view.extend(["--json".to_string(), "labels".to_string()]);
    let current: LabelsView = gh_json(gh, &view, "an object with `labels`")?;
    Ok(current.labels.into_iter().map(|row| row.name).collect())
}

/// Moves the issue to `state` from the `current` labels: adds its label, removes every other
/// `factory:*` label, and touches nothing else. Makes no edit when the labels are already so.
fn move_to<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    current: &[String],
    state: State,
) -> Result<(), TrackerError> {
    let label = state.label();
    let present = current.iter().any(|name| name == label);
    let stale: Vec<&str> = current
        .iter()
        .map(String::as_str)
        .filter(|name| name.starts_with(State::PREFIX) && *name != label)
        .collect();
    if present && stale.is_empty() {
        return Ok(());
    }
    let mut edit = repo_args(&["issue", "edit", &issue.to_string()], repo);
    if !present {
        edit.extend(["--add-label".to_string(), label.to_string()]);
    }
    for name in stale {
        edit.extend(["--remove-label".to_string(), name.to_string()]);
    }
    call(gh, &edit)
}

/// Moves the issue to `state`: adds its label, removes every other `factory:*` label, and
/// touches nothing else. Makes no edit when the labels are already so.
pub fn set_state<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    state: State,
) -> Result<(), TrackerError> {
    let current = labels(gh, repo, issue)?;
    move_to(gh, repo, issue, &current, state)
}

pub fn set_issue_label<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    label: &str,
    on: bool,
) -> Result<(), TrackerError> {
    let current = labels(gh, repo, issue)?;
    let held = current.iter().find(|name| name.eq_ignore_ascii_case(label));
    let flag = match (held, on) {
        (None, true) => ["--add-label".to_string(), label.to_string()],
        (Some(name), false) => ["--remove-label".to_string(), name.clone()],
        _ => return Ok(()),
    };
    let mut edit = repo_args(&["issue", "edit", &issue.to_string()], repo);
    edit.extend(flag);
    call(gh, &edit)
}

/// What [`retry_stuck`] did.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Retried {
    /// The issue was stuck and now carries `factory:ready` in its place.
    Ready,
    /// The issue does not carry `factory:stuck`, so nothing was written.
    NotStuck,
    /// The issue text is not as an instructor approved it, or that cannot be told, so nothing
    /// was written: a retry would approve it unread.
    TextNotApproved,
    /// The repo's config, which names the instructors, is missing or does not load (the
    /// reason), so nothing was written.
    NoInstructors(String),
}

/// Moves a stuck issue back to ready without approving any new text: reads its labels and,
/// only when it carries `factory:stuck` and its text is still as an instructor approved it at
/// `approved_at` (the factory's own text check, against the instructors of the repo's config on
/// its default branch), makes the one edit [`set_state`] makes to ready. Writes nothing
/// otherwise. GitHub has no conditional label edit, so an edit landing between the check and
/// the label edit is not seen, as when a person reads an issue and labels it by hand.
pub fn retry_stuck<G: Gh + ?Sized, T: IssueHost + CodeHost + ?Sized>(
    gh: &G,
    tracker: &T,
    repo: &str,
    issue: u64,
    approved_at: &str,
) -> Result<Retried, TrackerError> {
    let current = labels(gh, repo, issue)?;
    if !current.iter().any(|name| name == State::Stuck.label()) {
        return Ok(Retried::NotStuck);
    }
    match approved_text(tracker, tracker, repo, issue.into(), approved_at)? {
        ApprovedText::Same => {}
        ApprovedText::Changed => return Ok(Retried::TextNotApproved),
        ApprovedText::NoInstructors(why) => return Ok(Retried::NoInstructors(why)),
    }
    move_to(gh, repo, issue, &current, State::Ready)?;
    Ok(Retried::Ready)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovedText {
    Same,
    Changed,
    NoInstructors(String),
}

pub fn approved_text<I: IssueHost + ?Sized, C: CodeHost + ?Sized>(
    issues: &I,
    code: &C,
    repo: &str,
    issue: IssueKey,
    approved_at: &str,
) -> Result<ApprovedText, TrackerError> {
    let instructors = match crate::factory::config::instructors(code, repo)? {
        Ok(instructors) => instructors,
        Err(why) => return Ok(ApprovedText::NoInstructors(why)),
    };
    Ok(
        match issues.text_check(repo, issue, approved_at, &instructors, &[])? {
            TextCheck::Unchanged => ApprovedText::Same,
            _ => ApprovedText::Changed,
        },
    )
}

/// Assigns `login` to the issue.
pub fn assign<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    login: &str,
) -> Result<(), TrackerError> {
    let mut args = repo_args(&["issue", "edit", &issue.to_string()], repo);
    args.extend(["--add-assignee".to_string(), login.to_string()]);
    call(gh, &args)
}

/// Takes `login` off the issue's assignees.
pub fn unassign<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    login: &str,
) -> Result<(), TrackerError> {
    let mut args = repo_args(&["issue", "edit", &issue.to_string()], repo);
    args.extend(["--remove-assignee".to_string(), login.to_string()]);
    call(gh, &args)
}

// ---------------------------------------------------------------------------------------------
// Comments.
// ---------------------------------------------------------------------------------------------

/// One comment on an issue as GitHub's REST listing gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueComment {
    /// GitHub's id for the comment. Ids only rise, so a higher one is a newer comment.
    pub id: u64,
    /// Its author's login; `None` for a deleted account.
    pub author: Option<String>,
    pub body: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnComment {
    pub id: u64,
    pub body: String,
    pub created_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentBody(String);

impl CommentBody {
    pub fn text(&self) -> &str {
        &self.0
    }
}

#[derive(Deserialize)]
struct CommentRow {
    id: u64,
    #[serde(default)]
    user: Option<UserRow>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct UserRow {
    login: String,
}

/// The call that lists every comment on the issue.
pub(super) fn comments_call(repo: &str, issue: u64) -> Vec<String> {
    vec![
        "api".into(),
        format!("repos/{repo}/issues/{issue}/comments?per_page=100"),
        "--paginate".into(),
    ]
}

/// Every comment on the issue, in the order GitHub lists them.
pub fn issue_comments<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
) -> Result<Vec<IssueComment>, TrackerError> {
    let rows: Vec<CommentRow> =
        gh_pages(gh, &comments_call(repo, issue), "JSON arrays of comments")?;
    Ok(rows
        .into_iter()
        .map(|row| IssueComment {
            id: row.id,
            author: row.user.map(|user| user.login),
            body: row.body.unwrap_or_default(),
            created_at: row.created_at.unwrap_or_default(),
        })
        .collect())
}

pub fn as_posted_body(body: &str) -> String {
    body.replace("\r\n", "\n").trim_end().to_owned()
}

pub fn own_comments<G: IssueHost + ?Sized>(
    tracker: &G,
    repo: &str,
    issue: IssueKey,
    identity: &FactoryIdentity,
) -> Result<Vec<OwnComment>, TrackerError> {
    Ok(own_among(&tracker.issue_comments(repo, issue)?, identity))
}

pub fn own_among(comments: &[IssueComment], identity: &FactoryIdentity) -> Vec<OwnComment> {
    comments
        .iter()
        .filter(|comment| identity.is_own_comment(comment.author.as_deref()))
        .filter_map(marked)
        .collect()
}

pub fn marked(comment: &IssueComment) -> Option<OwnComment> {
    let body = as_posted_body(&comment.body);
    let ours = body.ends_with(MARKER) || body.lines().last().is_some_and(decision::is_marker);
    ours.then(|| OwnComment {
        id: comment.id,
        body,
        created_at: comment.created_at.clone(),
    })
}

pub fn newest_opening(
    comments: impl IntoIterator<Item = OwnComment>,
    opener: &str,
    above: u64,
) -> Option<OwnComment> {
    comments
        .into_iter()
        .filter(|comment| comment.id > above && comment.body.starts_with(opener))
        .max_by_key(|comment| comment.id)
}

pub fn newest_own<G: IssueHost + ?Sized>(
    tracker: &G,
    repo: &str,
    issue: IssueKey,
    identity: &FactoryIdentity,
) -> Result<Option<OwnComment>, TrackerError> {
    Ok(own_comments(tracker, repo, issue, identity)?
        .into_iter()
        .max_by_key(|comment| comment.id))
}

pub fn create_issue_comment<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    body: &CommentBody,
) -> Result<(), TrackerError> {
    let mut args = repo_args(&["issue", "comment", &issue.to_string()], repo);
    args.extend(["--body".to_string(), body.text().to_string()]);
    call(gh, &args)
}

pub fn close_not_planned<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
) -> Result<(), TrackerError> {
    let mut args = repo_args(&["issue", "close", &issue.to_string()], repo);
    args.extend(["--reason".to_string(), "not planned".to_string()]);
    call(gh, &args)
}

pub struct GhDirector<G: Gh> {
    poster: super::Poster,
    hider: super::Hider,
    gh: G,
}

impl<G: Gh> GhDirector<G> {
    pub fn new(
        login: impl Into<String>,
        token: impl Into<String>,
        hider: super::Hider,
        gh: G,
    ) -> Self {
        Self {
            poster: super::Poster {
                login: login.into(),
                token: token.into(),
            },
            hider,
            gh,
        }
    }

    fn hide(&self, text: &str) -> String {
        (self.hider)(&self.poster.without_token(text))
    }

    fn posted(
        &self,
        repo: &str,
        issue: u64,
        body: &str,
        answer: &str,
    ) -> Result<String, TrackerError> {
        let args = vec![
            "api".to_string(),
            format!("repos/{repo}/issues/{issue}/comments"),
            "--method".into(),
            "POST".into(),
            "--raw-field".into(),
            format!("body={body}"),
            "--jq".into(),
            answer.into(),
        ];
        self.gh.gh(&args).map_err(|error| self.without_token(error))
    }

    fn shown(&self, text: &str) -> Result<String, TrackerError> {
        crate::secrets::if_read(text, self.hide(text)).ok_or_else(|| TrackerError::Other {
            kind: OtherKind::NoAnswer,
            message: "the secret store could not be read, so nothing it holds could be hidden"
                .into(),
        })
    }

    fn without_token(&self, error: TrackerError) -> TrackerError {
        match error {
            TrackerError::Timeout { command, seconds } => TrackerError::Timeout {
                command: self.hide(&command),
                seconds,
            },
            TrackerError::Auth { command, stderr } => TrackerError::Auth {
                command: self.hide(&command),
                stderr: self.hide(&stderr),
            },
            TrackerError::RateLimited { command, stderr } => TrackerError::RateLimited {
                command: self.hide(&command),
                stderr: self.hide(&stderr),
            },
            TrackerError::Paused {
                login,
                budget,
                until,
            } => TrackerError::Paused {
                login: self.hide(&login),
                budget,
                until: self.hide(&until),
            },
            TrackerError::NotFound {
                command,
                status,
                stderr,
            } => TrackerError::NotFound {
                command: self.hide(&command),
                status,
                stderr: self.hide(&stderr),
            },
            TrackerError::Other { kind, message } => TrackerError::Other {
                kind,
                message: self.hide(&message),
            },
        }
    }
}

impl<G: Gh> std::fmt::Debug for GhDirector<G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GhDirector")
            .field("login", &self.poster.login)
            .finish_non_exhaustive()
    }
}

pub struct GhCouncil<G: Gh>(GhDirector<G>);

impl<G: Gh> GhCouncil<G> {
    pub fn new(poster: super::Poster, hider: super::Hider, gh: G) -> Self {
        Self(GhDirector::new(poster.login, poster.token, hider, gh))
    }
}

impl<G: Gh> std::fmt::Debug for GhCouncil<G> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GhCouncil")
            .field("login", &self.0.poster.login)
            .finish_non_exhaustive()
    }
}

pub(super) fn marked_by(comments: &[IssueComment], login: &str, marker: &str) -> Option<u64> {
    comments
        .iter()
        .filter(|comment| {
            comment
                .author
                .as_deref()
                .is_some_and(|author| author.eq_ignore_ascii_case(login))
                && as_posted_body(&comment.body).lines().last() == Some(marker)
        })
        .map(|comment| comment.id)
        .min()
}

impl<G: Gh> super::CouncilPoster for GhCouncil<G> {
    fn login(&self) -> &str {
        &self.0.poster.login
    }

    fn post(&self, repo: &str, pr: u64, text: &str, marker: &str) -> Result<u64, TrackerError> {
        let body = with_marker(text::for_comment(&self.0.shown(text)?).trim_end(), marker);
        let id = self.0.posted(repo, pr, &body, ".id")?;
        id.trim().parse().map_err(|_| TrackerError::Other {
            kind: OtherKind::Parse,
            message: format!("gh answered no comment id for the comment on {repo}#{pr}"),
        })
    }

    fn marked(&self, repo: &str, pr: u64, marker: &str) -> Result<Option<u64>, TrackerError> {
        let comments =
            issue_comments(&self.0.gh, repo, pr).map_err(|error| self.0.without_token(error))?;
        Ok(marked_by(&comments, &self.0.poster.login, marker))
    }
}

impl<G: Gh> GhDirector<G> {
    fn comment_at(&self, repo: &str, number: u64, text: &str) -> Result<String, TrackerError> {
        let body = super::DirectorPoster::as_posted(self, text)?;
        let url = self.posted(repo, number, &body, ".html_url")?;
        match url.trim() {
            "" => Err(TrackerError::Other {
                kind: OtherKind::Parse,
                message: format!("gh answered no URL for the comment on {repo}#{number}"),
            }),
            url => Ok(self.hide(url)),
        }
    }

    fn comments_at(&self, repo: &str, number: u64) -> Result<Vec<IssueComment>, TrackerError> {
        let comments =
            issue_comments(&self.gh, repo, number).map_err(|error| self.without_token(error))?;
        comments
            .into_iter()
            .map(|comment| {
                Ok(IssueComment {
                    author: comment
                        .author
                        .map(|author| self.shown(&author))
                        .transpose()?,
                    body: self.shown(&comment.body)?,
                    created_at: self.shown(&comment.created_at)?,
                    ..comment
                })
            })
            .collect()
    }
}

impl<G: Gh> super::DirectorPoster for GhDirector<G> {
    fn login(&self) -> &str {
        &self.poster.login
    }

    fn as_posted(&self, text: &str) -> Result<String, TrackerError> {
        Ok(text::for_comment(&self.shown(text)?))
    }

    fn post_comment(
        &self,
        repo: &str,
        issue: IssueKey,
        text: &str,
    ) -> Result<String, TrackerError> {
        self.comment_at(repo, gh_number(repo, issue)?, text)
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueKey,
    ) -> Result<Vec<IssueComment>, TrackerError> {
        self.comments_at(repo, gh_number(repo, issue)?)
    }

    fn post_pr_comment(&self, repo: &str, pr: u64, text: &str) -> Result<String, TrackerError> {
        self.comment_at(repo, pr, text)
    }

    fn pr_comments(&self, repo: &str, pr: u64) -> Result<Vec<IssueComment>, TrackerError> {
        self.comments_at(repo, pr)
    }

    fn move_label(
        &self,
        repo: &str,
        issue: IssueKey,
        from: State,
        to: State,
    ) -> Result<(), TrackerError> {
        if from == to {
            return Ok(());
        }
        let number = gh_number(repo, issue)?;
        let current = labels(&self.gh, repo, number).map_err(|error| self.without_token(error))?;
        if !current.iter().any(|name| name == from.label()) {
            return Err(not_carrying(repo, issue, from, to));
        }
        move_to(&self.gh, repo, number, &current, to).map_err(|error| self.without_token(error))
    }
}

pub(super) fn not_carrying(repo: &str, issue: IssueKey, from: State, to: State) -> TrackerError {
    TrackerError::Other {
        kind: OtherKind::InvalidArgument,
        message: format!(
            "{repo}#{issue} no longer carries {}, so its label was not moved to {}",
            from.label(),
            to.label()
        ),
    }
}

pub fn create_pr_comment<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    body: &CommentBody,
) -> Result<(), TrackerError> {
    let mut args = repo_args(&["pr", "comment", &pr.to_string()], repo);
    args.extend(["--body".to_string(), body.text().to_string()]);
    call(gh, &args)
}

pub fn edit_issue_comment<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    id: u64,
    body: &CommentBody,
) -> Result<(), TrackerError> {
    call(
        gh,
        &[
            "api".into(),
            "-X".into(),
            "PATCH".into(),
            format!("repos/{repo}/issues/comments/{id}"),
            "-f".into(),
            format!("body={}", body.text()),
        ],
    )
}

/// Posts a comment on the issue, hidden, ending with [`MARKER`].
pub fn post_comment<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    issue: IssueKey,
    body: &str,
) -> Result<(), TrackerError> {
    post_comment_if(gh, repo, issue, body, |_| true).map(drop)
}

pub fn post_comment_if<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    issue: IssueKey,
    body: &str,
    keep: impl FnOnce(&str) -> bool,
) -> Result<bool, TrackerError> {
    let hidden = cleaned(gh, body);
    if !keep(&hidden) {
        return Ok(false);
    }
    gh.create_issue_comment(repo, issue, &CommentBody(with_marker(&hidden, MARKER)))
        .map(|()| true)
}

pub fn post_decision<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    issue: IssueKey,
    run: &RunId,
    body: &str,
) -> Result<(), TrackerError> {
    let body = CommentBody(comment_body(gh, body, &decision::marker(run)));
    gh.create_issue_comment(repo, issue, &body)
}

pub fn post_marked<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    issue: IssueKey,
    marker: &str,
    body: &str,
) -> Result<(), TrackerError> {
    gh.create_issue_comment(repo, issue, &CommentBody(comment_body(gh, body, marker)))
}

pub fn has_own_marked(comments: &[IssueComment], identity: &FactoryIdentity, marker: &str) -> bool {
    comments.iter().any(|comment| {
        identity.is_own_comment(comment.author.as_deref())
            && as_posted_body(&comment.body).lines().last() == Some(marker)
    })
}

/// Posts a comment on pull request `pr`, hidden, ending with [`MARKER`].
pub fn comment_on_pr<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    body: &str,
) -> Result<(), TrackerError> {
    gh.create_pr_comment(repo, pr, &CommentBody(comment_body(gh, body, MARKER)))
}

pub fn upsert_status_comment<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    issue: IssueKey,
    identity: &FactoryIdentity,
    body: &str,
) -> Result<(), TrackerError> {
    let existing = gh.issue_comments(repo, issue)?;
    let status = existing.iter().find(|comment| {
        identity.is_own_comment(comment.author.as_deref())
            && comment.body.trim_end().ends_with(STATUS_MARKER)
    });
    let text = CommentBody(comment_body(gh, body, STATUS_MARKER));
    match status {
        None => gh.create_issue_comment(repo, issue, &text),
        Some(status) => gh.edit_issue_comment(repo, status.id, &text),
    }
}

// ---------------------------------------------------------------------------------------------
// Claims.
// ---------------------------------------------------------------------------------------------

/// Whose an issue's newest claim comment says the issue is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claim {
    /// Foundry's own: the run and the target its marker names.
    Foundry {
        run: RunId,
        target: Target,
        mode: TurnMode,
    },
    /// Another factory's: the runner's marker in the login's comment, or a Foundry marker that
    /// does not parse. A claim marker in another login's comment is no claim at all.
    Foreign { comment_id: u64 },
}

/// Foundry's claim marker for `run` at `target`, the machine's id or the host's kind:
/// `<!-- foundry:claim <run id> <target> -->`, or `<run id> <host kind> relay` for a relay run.
pub fn claim_marker(run: &RunId, target: &Target, mode: TurnMode) -> String {
    match mode {
        TurnMode::Headless => format!("{CLAIM_PREFIX}{run} {target}{MARKER_END}"),
        TurnMode::Relay => format!("{CLAIM_PREFIX}{run} {target} {mode}{MARKER_END}"),
    }
}

/// Foundry's claim comment for `run` at `target`, with [`claim_marker`] as its last line.
pub fn claim_comment(run: &RunId, target: &Target) -> String {
    claim_comment_in(run, target, TurnMode::Headless)
}

pub fn claim_comment_in(run: &RunId, target: &Target, mode: TurnMode) -> String {
    with_marker(CLAIM_TEXT, &claim_marker(run, target, mode))
}

/// Posts Foundry's claim comment for `run` at `target`. Its words go through the hider and
/// [`text::for_comment`] like any comment's; its marker is added after them, whole.
pub fn post_claim<G: Commenting + ?Sized>(
    gh: &G,
    repo: &str,
    issue: IssueKey,
    run: &RunId,
    target: &Target,
    mode: TurnMode,
) -> Result<(), TrackerError> {
    let text = comment_body(gh, CLAIM_TEXT, &claim_marker(run, target, mode));
    gh.create_issue_comment(repo, issue, &CommentBody(text))
}

/// What a comment's last line says when it is a claim marker: Foundry's, with what it names
/// when that parses, or another factory's.
enum Marker {
    Foundry(Option<(RunId, Target, TurnMode)>),
    Runner,
}

/// The claim marker that is `body`'s last line, after trailing whitespace, if there is one.
fn claim_marker_of(body: &str) -> Option<Marker> {
    let last = body.trim_end().lines().last()?.trim();
    if let Some(named) = last
        .strip_prefix(CLAIM_PREFIX)
        .and_then(|rest| rest.strip_suffix(MARKER_END))
    {
        return Some(Marker::Foundry(parse_foundry_claim(named)));
    }
    let named = last
        .strip_prefix(RUNNER_CLAIM_PREFIX)?
        .strip_suffix(MARKER_END)?;
    (!named.is_empty() && !named.contains(char::is_whitespace)).then_some(Marker::Runner)
}

/// The run, target and turn mode of Foundry's marker: `<run id> <target>` is headless and
/// `<run id> <host kind> relay` is a relay run, each in the one form Foundry writes it ([`Target`]
/// reads only that form). A host kind or a third word this build does not know does not parse.
fn parse_foundry_claim(named: &str) -> Option<(RunId, Target, TurnMode)> {
    let (run, rest) = named.split_once(' ')?;
    let (target, mode) = match rest.split_once(' ') {
        None => (rest, TurnMode::Headless),
        Some((target, word)) if word == TurnMode::Relay.as_str() => (target, TurnMode::Relay),
        Some(_) => return None,
    };
    let parsed_run = RunId::from_str(run).ok()?;
    let parsed_target = Target::from_str(target).ok()?;
    if mode == TurnMode::Relay && !matches!(parsed_target, Target::Host(_)) {
        return None;
    }
    (parsed_run.to_string() == run).then_some((parsed_run, parsed_target, mode))
}

pub fn newest_claim(comments: &[IssueComment], identity: &FactoryIdentity) -> Option<Claim> {
    let (comment, marker) = comments
        .iter()
        .filter(|comment| identity.is_own_comment(comment.author.as_deref()))
        .filter_map(|comment| claim_marker_of(&comment.body).map(|marker| (comment, marker)))
        .max_by_key(|(comment, _)| comment.id)?;
    Some(match marker {
        Marker::Foundry(Some((run, target, mode))) => Claim::Foundry { run, target, mode },
        Marker::Foundry(None) | Marker::Runner => Claim::Foreign {
            comment_id: comment.id,
        },
    })
}

// ---------------------------------------------------------------------------------------------
// Labels.
// ---------------------------------------------------------------------------------------------

/// The names of every label the repo has.
pub fn label_names<G: Gh + ?Sized>(gh: &G, repo: &str) -> Result<Vec<String>, TrackerError> {
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/labels?per_page=100"),
        "--paginate".to_string(),
    ];
    let rows: Vec<LabelRow> = gh_pages(gh, &args, "JSON arrays of labels")?;
    Ok(rows.into_iter().map(|row| row.name).collect())
}

/// Creates a label. `color` is six hex digits without the `#`. One that exists is an error.
pub fn create_label<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    name: &str,
    color: &str,
    description: &str,
) -> Result<(), TrackerError> {
    let mut args = repo_args(&["label", "create", name], repo);
    args.extend([
        "--color".to_string(),
        color.to_string(),
        "--description".to_string(),
        description.to_string(),
    ]);
    call(gh, &args)
}

pub fn ensure_labels<G: IssueHost + ?Sized>(
    tracker: &G,
    repo: &str,
) -> Result<Vec<State>, TrackerError> {
    let existing = tracker.label_names(repo)?;
    let mut created = Vec::new();
    let mut refused = None;
    for state in State::ALL {
        let label = state.label();
        let made = create_label_if_missing(
            tracker,
            repo,
            &existing,
            label,
            state.color(),
            state.description(),
            |known, name| known == name,
        );
        let other = existing
            .iter()
            .find(|name| name.eq_ignore_ascii_case(label));
        match (made, other) {
            (Ok(made), _) => created.extend(made.then_some(state)),
            (Err(TrackerError::Other { kind, message }), Some(other)) => {
                refused.get_or_insert(TrackerError::Other {
                    kind,
                    message: format!("{message}: the repo has `{other}`; rename it to `{label}`"),
                });
            }
            (Err(error), _) => return Err(error),
        }
    }
    refused.map_or(Ok(created), Err)
}

pub fn create_label_if_missing<G: IssueHost + ?Sized>(
    tracker: &G,
    repo: &str,
    known: &[String],
    name: &str,
    color: &str,
    description: &str,
    same: fn(&str, &str) -> bool,
) -> Result<bool, TrackerError> {
    create_unless_known(
        known,
        name,
        same,
        || tracker.create_label(repo, name, color, description),
        || tracker.label_names(repo),
    )
}

pub fn create_pull_label_if_missing<G: CodeHost + ?Sized>(
    host: &G,
    repo: &str,
    known: &[String],
    name: &str,
    color: &str,
    description: &str,
) -> Result<bool, TrackerError> {
    create_unless_known(
        known,
        name,
        str::eq_ignore_ascii_case,
        || host.create_pull_label(repo, name, color, description),
        || host.pull_label_names(repo),
    )
}

fn create_unless_known(
    known: &[String],
    name: &str,
    same: fn(&str, &str) -> bool,
    create: impl FnOnce() -> Result<(), TrackerError>,
    names_now: impl FnOnce() -> Result<Vec<String>, TrackerError>,
) -> Result<bool, TrackerError> {
    let has = |names: &[String]| names.iter().any(|known| same(known, name));
    if has(known) {
        return Ok(false);
    }
    match create() {
        Ok(()) => Ok(true),
        Err(error) => match names_now() {
            Ok(names) if has(&names) => Ok(false),
            _ => Err(error),
        },
    }
}

// ---------------------------------------------------------------------------------------------
// Pull requests: ready and draft.
// ---------------------------------------------------------------------------------------------

/// Takes pull request `pr` out of draft. One that is already ready counts as done: `gh` warns
/// `Pull request <repo>#<n> is already "ready for review"` and exits 0, and should a version
/// fail on it the pull request is still ready. An answer lost on the way back leaves a caller
/// asking again.
pub fn mark_pr_ready<G: Gh + ?Sized>(gh: &G, repo: &str, pr: u64) -> Result<(), TrackerError> {
    match call(gh, &repo_args(&["pr", "ready", &pr.to_string()], repo)) {
        Err(error) if failed_saying(&error, "is already \"ready for review\"") => Ok(()),
        done => done,
    }
}

/// Puts pull request `pr` back to draft (`gh pr ready --undo`). One already a draft counts as
/// done (`gh` warns and exits 0), and so does one no longer open, so a resumed decision does
/// not fail on it. On any other failure the pull request is read and its state decides, not
/// the error's words; a failed read, one that is gone or one still open leaves the original
/// error.
pub fn mark_pr_draft<G: Gh + ?Sized>(gh: &G, repo: &str, pr: u64) -> Result<(), TrackerError> {
    let mut args = repo_args(&["pr", "ready", &pr.to_string()], repo);
    args.push("--undo".into());
    let Err(original) = call(gh, &args) else {
        return Ok(());
    };
    if failed_saying(&original, "is already \"in draft\"") {
        return Ok(());
    }
    match pull_request(gh, repo, pr) {
        Ok(Some(pull)) if !pull.open => Ok(()),
        _ => Err(original),
    }
}

#[derive(Deserialize)]
struct PullCommit {
    commit: CommitText,
}

#[derive(Deserialize)]
struct CommitText {
    message: String,
}

const MAX_LISTED_COMMITS: usize = 250;

const TRUNCATED_NOTE: &str = "GitHub lists at most 250 of a pull request's commits, so any commits after these are not listed.";

pub(super) fn squash_body<'a>(messages: impl IntoIterator<Item = &'a str>) -> String {
    let mut items: Vec<String> = messages
        .into_iter()
        .map(|message| {
            let mut lines: Vec<&str> = message
                .lines()
                .filter(|line| !is_co_author_line(line))
                .collect();
            while lines.last().is_some_and(|line| line.trim().is_empty()) {
                lines.pop();
            }
            format!("* {}", lines.join("\n"))
        })
        .collect();
    if items.len() >= MAX_LISTED_COMMITS {
        items.push(TRUNCATED_NOTE.to_owned());
    }
    items.join("\n\n")
}

fn is_co_author_line(line: &str) -> bool {
    const TRAILER: &str = "co-authored-by:";
    line.trim_start()
        .get(..TRAILER.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(TRAILER))
}

pub fn merge_pull_request<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    sha: &str,
    may_send: &mut dyn FnMut() -> bool,
) -> Result<bool, TrackerError> {
    if !text::is_commit_id(sha) {
        return Err(invalid_argument(sha, "a full commit id"));
    }
    let body = squash_message(gh, repo, pr)?;
    if !may_send() {
        return Ok(false);
    }
    let mut args = repo_args(&["pr", "merge", &pr.to_string()], repo);
    args.extend([
        "--squash".to_owned(),
        "--match-head-commit".to_owned(),
        sha.to_owned(),
        "--body".to_owned(),
        body,
    ]);
    let Err(original) = call(gh, &args) else {
        return Ok(true);
    };
    match pull_request(gh, repo, pr) {
        Ok(Some(pull)) if pull.merged => Ok(true),
        _ => Err(original),
    }
}

pub fn squash_message<G: Gh + ?Sized>(gh: &G, repo: &str, pr: u64) -> Result<String, TrackerError> {
    let read = vec![
        "api".to_string(),
        format!("repos/{repo}/pulls/{pr}/commits?per_page=100"),
        "--paginate".into(),
    ];
    let commits: Vec<PullCommit> = gh_pages(gh, &read, "JSON arrays of commits")?;
    Ok(squash_body(
        commits.iter().map(|row| row.commit.message.as_str()),
    ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SquashMerge {
    Merged { sha: String },
    Refused { message: String },
}

#[derive(Deserialize)]
struct MergeAnswer {
    merged: bool,
    sha: String,
}

pub(super) fn github_refusal(error: &TrackerError) -> Option<(u16, String)> {
    let TrackerError::Other {
        kind: OtherKind::Failed,
        message,
    } = error
    else {
        return None;
    };
    let (_, ended) = message.rsplit_once("` exited with status ")?;
    let (_, stderr) = ended.split_once(": ")?;
    let mut lines = stderr.lines();
    let first = lines.find_map(|line| line.strip_prefix("gh: "))?.trim();
    if let Some(status) = first.strip_prefix("HTTP ") {
        return Some((status.parse().ok()?, first.to_owned()));
    }
    let mut words = String::new();
    for line in std::iter::once(first).chain(lines.map(str::trim_end)) {
        let ended = line
            .strip_suffix(')')
            .and_then(|line| line.rsplit_once(" (HTTP "));
        if let Some((last, status)) = ended {
            words.push_str(last);
            return Some((status.parse().ok()?, words));
        }
        words.push_str(line);
        words.push('\n');
    }
    None
}

fn merge_refusal(error: &TrackerError) -> Option<String> {
    let (status, words) = github_refusal(error)?;
    (matches!(status, 405 | 409 | 422) && !words.contains('\n')).then_some(words)
}

pub fn squash_merge<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    sha: &str,
    message: &str,
) -> Result<SquashMerge, TrackerError> {
    if !text::is_commit_id(sha) {
        return Err(invalid_argument(sha, "a full commit id"));
    }
    let args = vec![
        "api".to_string(),
        "--method".into(),
        "PUT".into(),
        format!("repos/{repo}/pulls/{pr}/merge"),
        "-f".into(),
        "merge_method=squash".into(),
        "-f".into(),
        format!("sha={sha}"),
        "-f".into(),
        format!("commit_message={message}"),
    ];
    let expected = "a merge with its commit";
    match gh_json::<MergeAnswer, G>(gh, &args, expected) {
        Ok(answer) if answer.merged && text::is_commit_id(&answer.sha) => {
            Ok(SquashMerge::Merged { sha: answer.sha })
        }
        Ok(_) => Err(parse_error(&args, expected)),
        Err(error) => match merge_refusal(&error) {
            Some(message) => Ok(SquashMerge::Refused { message }),
            None => Err(error),
        },
    }
}

#[derive(Deserialize)]
struct Blob {
    sha: String,
}

#[derive(Deserialize)]
struct Opened {
    number: u64,
    html_url: String,
}

fn is_plain_branch(branch: &str) -> bool {
    is_branch_path(branch) && is_safe_branch_name(branch)
}

pub fn put_file<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    from_sha: &str,
    branch: &str,
    path: &str,
    text: &str,
    message: &str,
) -> Result<(), TrackerError> {
    if !is_plain_file_path(path) {
        return Err(invalid_argument(path, "a plain file path"));
    }
    if !text::is_commit_id(from_sha) {
        return Err(invalid_argument(from_sha, "a full commit id"));
    }
    if !is_plain_branch(branch) {
        return Err(invalid_argument(branch, "a plain branch name"));
    }
    let read = vec![
        "api".to_string(),
        format!("repos/{repo}/contents/{path}?ref={from_sha}"),
    ];
    let replaced = match gh_json::<Blob, _>(gh, &read, "the file's blob sha") {
        Ok(blob) => Some(blob.sha),
        Err(TrackerError::NotFound { .. }) => None,
        Err(error) => return Err(error),
    };
    call(
        gh,
        &[
            "api".to_string(),
            "-X".to_string(),
            "POST".to_string(),
            format!("repos/{repo}/git/refs"),
            "-f".to_string(),
            format!("ref=refs/heads/{branch}"),
            "-f".to_string(),
            format!("sha={from_sha}"),
        ],
    )?;
    let mut commit = vec![
        "api".to_string(),
        "-X".to_string(),
        "PUT".to_string(),
        format!("repos/{repo}/contents/{path}"),
        "-f".to_string(),
        format!("message={message}"),
        "-f".to_string(),
        format!("content={}", crate::base64::encode(text.as_bytes())),
        "-f".to_string(),
        format!("branch={branch}"),
    ];
    if let Some(blob) = replaced {
        commit.push("-f".to_string());
        commit.push(format!("sha={blob}"));
    }
    call(gh, &commit)
}

pub fn open_pull_request<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    head: &str,
    base: &str,
    title: &str,
    body: &str,
) -> Result<(u64, String), TrackerError> {
    for name in [head, base] {
        if !is_plain_ref_name(name) {
            return Err(invalid_argument(name, "a plain branch name"));
        }
    }
    let args = vec![
        "api".to_string(),
        "-X".to_string(),
        "POST".to_string(),
        format!("repos/{repo}/pulls"),
        "-f".to_string(),
        format!("title={title}"),
        "-f".to_string(),
        format!("head={head}"),
        "-f".to_string(),
        format!("base={base}"),
        "-f".to_string(),
        format!("body={body}"),
    ];
    let opened: Opened = gh_json(gh, &args, "the pull request's number and url")?;
    Ok((opened.number, opened.html_url))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueRefGone {
    Deleted,
    Missing,
    Refused { message: String },
}

pub(super) const CANDIDATES: &str = "foundry-queue/";
const QUEUE_BRANCHES: [&str; 2] = [CANDIDATES, "foundry-queue-build/"];

pub(super) fn queue_branch(branch: &str) -> Result<(), TrackerError> {
    let plain = |name: &str| {
        !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    if QUEUE_BRANCHES
        .iter()
        .any(|prefix| branch.strip_prefix(prefix).is_some_and(plain))
    {
        return Ok(());
    }
    Err(invalid_argument(
        branch,
        "one name under foundry-queue/ or foundry-queue-build/",
    ))
}

fn refused_with(error: &TrackerError) -> Option<(u16, String)> {
    let (status, words) = github_refusal(error)?;
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(status, 403 | 409 | 422).then_some((status, words))
}

pub fn delete_queue_ref<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    branch: &str,
) -> Result<QueueRefGone, TrackerError> {
    queue_branch(branch)?;
    let gone = gh.gh(&[
        "api".into(),
        "-X".into(),
        "DELETE".into(),
        format!("repos/{repo}/git/refs/heads/{branch}"),
    ]);
    match gone {
        Ok(_) => Ok(QueueRefGone::Deleted),
        Err(error) => match refused_with(&error) {
            Some((422, words)) if words == "Reference does not exist" => Ok(QueueRefGone::Missing),
            Some((_, message)) => Ok(QueueRefGone::Refused { message }),
            None => Err(error),
        },
    }
}

pub fn set_pull_label<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    label: &str,
    on: bool,
) -> Result<(), TrackerError> {
    let held = held_pull_label(gh, repo, pr, label)?;
    let labels = format!("repos/{repo}/issues/{pr}/labels");
    match held {
        None if on => gh
            .gh(&[
                "api".into(),
                "-X".into(),
                "POST".into(),
                labels,
                "-f".into(),
                format!("labels[]={label}"),
            ])
            .map(drop),
        Some(name) if !on => match gh.gh(&[
            "api".into(),
            "-X".into(),
            "DELETE".into(),
            format!("{labels}/{}", percent_encoded(&name)),
        ]) {
            Err(TrackerError::NotFound { stderr, .. })
                if stderr.contains("Label does not exist") =>
            {
                Ok(())
            }
            answer => answer.map(drop),
        },
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
struct OwnRun {
    id: u64,
    workflow_id: u64,
    status: String,
    conclusion: Option<String>,
    same_repo: bool,
}

const OWN_RUNS: &str = "[.workflow_runs[] | {id, workflow_id, status, conclusion, same_repo: (.head_repository.full_name == .repository.full_name)}]";

fn own_pull_runs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<Vec<OwnRun>, TrackerError> {
    if sha.len() != 40 || !sha.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_argument(sha, "a 40-character commit id"));
    }
    own_runs(gh, repo, &format!("head_sha={sha}&event=pull_request"))
}

fn own_runs<G: Gh + ?Sized>(gh: &G, repo: &str, asked: &str) -> Result<Vec<OwnRun>, TrackerError> {
    if plain_owner_and_name(repo).is_none() {
        return Err(invalid_argument(repo, "a repo written as owner/name"));
    }
    let mut runs: Vec<OwnRun> = gh_pages(
        gh,
        &[
            "api".into(),
            format!("repos/{repo}/actions/runs?{asked}&per_page=100"),
            "--paginate".into(),
            "--jq".into(),
            OWN_RUNS.into(),
        ],
        "JSON arrays of workflow runs",
    )?;
    runs.retain(|run| run.same_repo);
    Ok(runs)
}

fn post_to_run<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    id: u64,
    verb: &str,
) -> Result<(), TrackerError> {
    gh.gh(&[
        "api".into(),
        "-X".into(),
        "POST".into(),
        format!("repos/{repo}/actions/runs/{id}/{verb}"),
    ])
    .map(drop)
}

pub fn cancel_pull_runs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<usize, TrackerError> {
    cancel_unfinished(gh, repo, &own_pull_runs(gh, repo, sha)?)
}

pub fn cancel_queue_runs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    branch: &str,
) -> Result<usize, TrackerError> {
    if !branch.starts_with(CANDIDATES) {
        return Ok(0);
    }
    queue_branch(branch)?;
    let runs = own_runs(gh, repo, &format!("branch={branch}&event=push"))?;
    cancel_unfinished(gh, repo, &runs)
}

fn cancel_unfinished<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    runs: &[OwnRun],
) -> Result<usize, TrackerError> {
    let mut cancelled = 0;
    let mut failed = None;
    for run in runs.iter().filter(|run| run.status != "completed") {
        match post_to_run(gh, repo, run.id, "cancel") {
            Ok(()) => cancelled += 1,
            Err(error) if matches!(refused_with(&error), Some((409, _))) => {}
            Err(error) => {
                failed.get_or_insert(error);
            }
        }
    }
    failed.map_or(Ok(cancelled), Err)
}

pub fn rerun_cancelled_pull_runs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<usize, TrackerError> {
    let cancelled = newest_pull_runs(gh, repo, sha)?
        .into_iter()
        .filter(|run| run.status == "completed" && run.conclusion.as_deref() == Some("cancelled"))
        .map(|run| run.id);
    post_to_each(gh, repo, cancelled, "rerun")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FailedRuns {
    pub failed: Vec<u64>,
    pub going: Vec<u64>,
}

const FAILED: [&str; 3] = ["failure", "timed_out", "cancelled"];

pub fn failed_pull_runs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<FailedRuns, TrackerError> {
    let mut found = FailedRuns::default();
    for run in newest_pull_runs(gh, repo, sha)? {
        if run.status != "completed" {
            found.going.push(run.id);
        } else if run
            .conclusion
            .is_some_and(|conclusion| FAILED.contains(&conclusion.as_str()))
        {
            found.failed.push(run.id);
        }
    }
    Ok(found)
}

pub fn rerun_failed_jobs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    runs: &[u64],
) -> Result<usize, TrackerError> {
    if plain_owner_and_name(repo).is_none() {
        return Err(invalid_argument(repo, "a repo written as owner/name"));
    }
    post_to_each(gh, repo, runs.iter().copied(), "rerun-failed-jobs")
}

fn newest_pull_runs<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<Vec<OwnRun>, TrackerError> {
    let mut newest: BTreeMap<u64, OwnRun> = BTreeMap::new();
    for run in own_pull_runs(gh, repo, sha)? {
        if newest
            .get(&run.workflow_id)
            .is_none_or(|kept| kept.id < run.id)
        {
            newest.insert(run.workflow_id, run);
        }
    }
    Ok(newest.into_values().collect())
}

fn post_to_each<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    runs: impl Iterator<Item = u64>,
    verb: &str,
) -> Result<usize, TrackerError> {
    let mut rerun = 0;
    let mut refused = None;
    let mut unanswered = None;
    for id in runs {
        match post_to_run(gh, repo, id, verb) {
            Ok(()) => rerun += 1,
            Err(error) if error.refused() => {
                refused.get_or_insert(error);
            }
            Err(error) => {
                unanswered.get_or_insert(error);
            }
        }
    }
    unanswered.or(refused).map_or(Ok(rerun), Err)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::Arc;

    use foundry_proto::factory::{HostKind, RunId};
    use foundry_proto::ids::MachineId;
    use serde_json::json;

    use super::*;
    use crate::factory::github::fake::TextChecked;
    use crate::factory::github::{
        Answer, CodeHost, Commenting, FakeTracker, Hider, Hiding, IssueHost, OtherKind,
    };
    use crate::factory::lifecycle::State;
    use crate::factory::text::for_comment;

    const REPO: &str = "rawphp/softfac";

    fn rawphp(bot: Option<&str>) -> FactoryIdentity {
        FactoryIdentity {
            logins: vec!["rawphp".into()],
            bots: bot.map(str::to_string).into_iter().collect(),
        }
    }
    const HEAD_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const MACHINE: &str = "6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b";

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn labels_reply(names: &[&str]) -> String {
        let labels: Vec<String> = names
            .iter()
            .map(|name| {
                format!("{{\"id\":\"LA_1\",\"name\":\"{name}\",\"description\":\"d\",\"color\":\"0e8a16\"}}")
            })
            .collect();
        format!("{{\"labels\":[{}]}}", labels.join(","))
    }

    fn edit_call(rest: &[&str]) -> Vec<String> {
        let mut call = args(&["issue", "edit", "6", "--repo", REPO]);
        call.extend(args(rest));
        call
    }

    fn view_labels_call() -> Vec<String> {
        args(&["issue", "view", "6", "--repo", REPO, "--json", "labels"])
    }

    fn comment_call(issue: &str, body: &str) -> Vec<String> {
        args(&["issue", "comment", issue, "--repo", REPO, "--body", body])
    }

    fn list_comments_call() -> Vec<String> {
        args(&[
            "api",
            "repos/rawphp/softfac/issues/6/comments?per_page=100",
            "--paginate",
        ])
    }

    fn patch_call(id: &str, body: &str) -> Vec<String> {
        vec![
            "api".into(),
            "-X".into(),
            "PATCH".into(),
            format!("repos/rawphp/softfac/issues/comments/{id}"),
            "-f".into(),
            format!("body={body}"),
        ]
    }

    /// The label table: each state, its colour and its description.
    const LABEL_TABLE: [(&str, &str, &str); 7] = [
        (
            "proposed",
            "c5def5",
            "A bot filed it. The factory ignores it until a person sets `factory:ready`.",
        ),
        ("ready", "0e8a16", "Approved for the factory."),
        (
            "triage",
            "fbca04",
            "Claimed. The session is being launched.",
        ),
        (
            "needs-info",
            "d93f0b",
            "The factory asked questions on the issue. Answer them, then set `factory:ready`.",
        ),
        ("building", "1d76db", "A session is building it."),
        (
            "pr-open",
            "5319e7",
            "The PR is open and has passed the gate.",
        ),
        (
            "stuck",
            "b60205",
            "The factory gave up and said why in a comment.",
        ),
    ];

    fn create_call(state: &str, color: &str, description: &str) -> Vec<String> {
        vec![
            "label".into(),
            "create".into(),
            format!("factory:{state}"),
            "--repo".into(),
            REPO.into(),
            "--color".into(),
            color.into(),
            "--description".into(),
            description.into(),
        ]
    }

    fn is_failed(error: &TrackerError) -> bool {
        matches!(
            error,
            TrackerError::Other {
                kind: OtherKind::Failed,
                ..
            }
        )
    }

    fn is_parse(error: &TrackerError) -> bool {
        matches!(
            error,
            TrackerError::Other {
                kind: OtherKind::Parse,
                ..
            }
        )
    }

    /// A fake that may post, with a hider that knows no secret: the body reaches `gh` as
    /// `for_comment` leaves it.
    struct Plain<'a>(&'a FakeTracker);

    impl Gh for Plain<'_> {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            Gh::gh(self.0, args)
        }
    }

    impl Commenting for Plain<'_> {
        fn hide(&self, text: &str) -> String {
            text.to_string()
        }
    }

    fn plain(fake: &FakeTracker) -> Plain<'_> {
        Plain(fake)
    }

    // -----------------------------------------------------------------------------------------
    // Labels.
    // -----------------------------------------------------------------------------------------

    #[test]
    fn ensure_labels_on_an_empty_repo_creates_all_seven_labels_exactly() {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        for _ in LABEL_TABLE {
            fake.then(Answer::ok(""));
        }
        let created = fake.ensure_labels(REPO).unwrap();
        assert_eq!(created, State::ALL.to_vec());
        let expected: Vec<Vec<String>> = LABEL_TABLE
            .iter()
            .map(|(state, color, description)| create_call(state, color, description))
            .collect();
        assert_eq!(fake.calls()[1..].to_vec(), expected);
    }

    #[test]
    fn label_names_lists_every_page_with_the_exact_call() {
        let fake = FakeTracker::answering([
            Answer::ok("[{\"name\":\"bug\",\"color\":\"d73a4a\"}]"),
            Answer::ok("[]"),
            Answer::ok("[{\"name\":\"a\"}][{\"name\":\"b\"}]"),
        ]);
        assert_eq!(fake.label_names(REPO).unwrap(), vec!["bug".to_string()]);
        assert_eq!(
            fake.calls()[0],
            args(&[
                "api",
                "repos/rawphp/softfac/labels?per_page=100",
                "--paginate"
            ])
        );
        // One array per page reads the same as one merged array.
        fake.label_names(REPO).unwrap();
        assert_eq!(
            fake.label_names(REPO).unwrap(),
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn label_names_of_a_repo_gh_cannot_read_is_the_gh_failure() {
        let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
        assert!(matches!(
            fake.label_names(REPO).unwrap_err(),
            TrackerError::NotFound { status: 1, .. }
        ));
    }

    #[test]
    fn create_label_sends_the_name_colour_and_description_as_arguments() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        fake.create_label(REPO, "factory:ready", "0e8a16", "Approved for the factory")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![args(&[
                "label",
                "create",
                "factory:ready",
                "--repo",
                REPO,
                "--color",
                "0e8a16",
                "--description",
                "Approved for the factory",
            ])]
        );
    }

    #[test]
    fn a_refused_create_label_is_the_gh_failure() {
        let fake = FakeTracker::answering([Answer::fail(1, "HTTP 403: Resource not accessible")]);
        let error = fake
            .create_label(REPO, "factory:ready", "0e8a16", "d")
            .unwrap_err();
        assert!(is_failed(&error), "{error}");
    }

    #[test]
    fn ensure_labels_creates_only_the_missing_factory_labels_in_table_order() {
        let fake = FakeTracker::answering([Answer::ok(
            "[{\"name\":\"bug\"},{\"name\":\"factory:ready\"}][{\"name\":\"factory:stuck\"}]",
        )]);
        for _ in 0..5 {
            fake.then(Answer::ok(""));
        }
        let created = fake.ensure_labels(REPO).unwrap();
        assert_eq!(
            created,
            vec![
                State::Proposed,
                State::Triage,
                State::NeedsInfo,
                State::Building,
                State::PrOpen
            ]
        );
        let calls = fake.calls();
        assert_eq!(calls.len(), 6);
        assert_eq!(
            calls[1],
            create_call(
                "proposed",
                "c5def5",
                "A bot filed it. The factory ignores it until a person sets `factory:ready`.",
            )
        );
        assert_eq!(
            calls[2..]
                .iter()
                .map(|call| call[2].as_str())
                .collect::<Vec<_>>(),
            vec![
                "factory:triage",
                "factory:needs-info",
                "factory:building",
                "factory:pr-open"
            ]
        );
    }

    #[test]
    fn ensure_labels_creates_nothing_when_every_label_exists() {
        let names: Vec<_> = LABEL_TABLE
            .iter()
            .map(|(state, _, _)| json!({ "name": format!("factory:{state}") }))
            .collect();
        let fake = FakeTracker::answering([Answer::ok(json!(names).to_string())]);
        assert_eq!(fake.ensure_labels(REPO).unwrap(), Vec::<State>::new());
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn ensure_labels_stops_at_the_first_failure() {
        let fake = FakeTracker::answering([
            Answer::ok("[]"),
            Answer::ok(""),
            Answer::fail(1, "HTTP 403"),
            Answer::ok("[]"),
            Answer::ok(""),
        ]);
        let error = fake.ensure_labels(REPO).unwrap_err();
        assert!(is_failed(&error), "{error}");
        let calls = fake.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls[3][..2],
            ["api", "repos/rawphp/softfac/labels?per_page=100"]
        );
    }

    // -----------------------------------------------------------------------------------------
    // The state label and assignees.
    // -----------------------------------------------------------------------------------------

    #[test]
    fn set_state_from_one_wrong_label() {
        let fake =
            FakeTracker::answering([Answer::ok(labels_reply(&["factory:ready"])), Answer::ok("")]);
        fake.set_state(REPO, 6.into(), State::Triage).unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                view_labels_call(),
                edit_call(&[
                    "--add-label",
                    "factory:triage",
                    "--remove-label",
                    "factory:ready"
                ]),
            ]
        );
    }

    #[test]
    fn set_state_from_two_factory_labels() {
        let fake = FakeTracker::answering([
            Answer::ok(labels_reply(&["factory:ready", "factory:stuck"])),
            Answer::ok(""),
        ]);
        fake.set_state(REPO, 6.into(), State::Building).unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                view_labels_call(),
                edit_call(&[
                    "--add-label",
                    "factory:building",
                    "--remove-label",
                    "factory:ready",
                    "--remove-label",
                    "factory:stuck",
                ]),
            ]
        );
    }

    #[test]
    fn set_state_removes_extras_when_the_target_is_already_present() {
        let fake = FakeTracker::answering([
            Answer::ok(labels_reply(&["factory:triage", "factory:ready"])),
            Answer::ok(""),
        ]);
        fake.set_state(REPO, 6.into(), State::Triage).unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                view_labels_call(),
                edit_call(&["--remove-label", "factory:ready"])
            ]
        );
    }

    #[test]
    fn set_state_adds_when_there_is_no_factory_label() {
        let fake = FakeTracker::answering([Answer::ok(labels_reply(&["phase:1"])), Answer::ok("")]);
        fake.set_state(REPO, 6.into(), State::Ready).unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                view_labels_call(),
                edit_call(&["--add-label", "factory:ready"])
            ]
        );
    }

    #[test]
    fn set_state_already_correct_makes_no_edit() {
        let fake =
            FakeTracker::answering([Answer::ok(labels_reply(&["phase:1", "factory:building"]))]);
        fake.set_state(REPO, 6.into(), State::Building).unwrap();
        assert_eq!(fake.calls(), vec![view_labels_call()]);
    }

    #[test]
    fn set_state_leaves_non_factory_labels_alone() {
        let fake = FakeTracker::answering([
            Answer::ok(labels_reply(&[
                "phase:1",
                "factory:ready",
                "bug",
                "factory-ish",
            ])),
            Answer::ok(""),
        ]);
        fake.set_state(REPO, 6.into(), State::Triage).unwrap();
        assert_eq!(
            fake.calls()[1],
            edit_call(&[
                "--add-label",
                "factory:triage",
                "--remove-label",
                "factory:ready"
            ])
        );
    }

    #[test]
    fn set_state_reads_the_real_view_shape() {
        let real = "{\"assignees\":[{\"login\":\"rawphp\"}],\"labels\":[{\"id\":\"x\",\"name\":\"factory:ready\",\"description\":\"d\",\"color\":\"0e8a16\"},{\"name\":\"phase:1\"}]}";
        let fake = FakeTracker::answering([Answer::ok(real), Answer::ok("")]);
        fake.set_state(REPO, 6.into(), State::Triage).unwrap();
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn set_state_surfaces_a_failing_edit() {
        let fake = FakeTracker::answering([
            Answer::ok(labels_reply(&["factory:ready"])),
            Answer::fail(1, "label does not exist"),
        ]);
        let error = fake.set_state(REPO, 6.into(), State::Triage).unwrap_err();
        assert!(is_failed(&error), "{error}");
        let message = error.to_string();
        assert!(message.contains("label does not exist"), "{message}");
        assert!(message.starts_with("`gh issue edit 6 "), "{message}");
        assert_eq!(fake.calls().len(), 2);
    }

    /// A config whose only instructor is `tomkaczocha`.
    const CONFIG: &str = "tracker:\n  backend: do-work-io\nfactory:\n  instructors: [tomkaczocha]\n  base: main\n  provision: []\n  gate: [make check]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

    /// The approval a retried run records.
    const APPROVED: &str = "2026-11-20T10:00:00Z";

    #[test]
    fn retry_stuck_swaps_stuck_for_ready_while_the_text_is_as_an_instructor_approved_it() {
        let gh = TextChecked::new(
            FakeTracker::answering([
                Answer::ok(labels_reply(&["phase:1", "factory:stuck"])),
                Answer::ok(""),
            ]),
            Some(CONFIG),
            TextCheck::Unchanged,
        );
        assert_eq!(
            gh.retry_stuck(REPO, 6.into(), APPROVED).unwrap(),
            Retried::Ready
        );
        assert_eq!(
            gh.checked(),
            vec![(APPROVED.to_owned(), vec!["tomkaczocha".to_owned()])]
        );
        assert_eq!(
            gh.fake.calls(),
            vec![
                view_labels_call(),
                edit_call(&[
                    "--add-label",
                    "factory:ready",
                    "--remove-label",
                    "factory:stuck"
                ]),
            ]
        );
    }

    #[test]
    fn a_hiding_tracker_retries_through_the_tracker_it_wraps() {
        let checked = Arc::new(TextChecked::new(
            FakeTracker::answering([Answer::ok(labels_reply(&["factory:stuck"])), Answer::ok("")]),
            Some(CONFIG),
            TextCheck::Unchanged,
        ));
        let hiding = Hiding::new(checked.clone(), hider());
        assert_eq!(
            hiding.retry_stuck(REPO, 6.into(), APPROVED).unwrap(),
            Retried::Ready
        );
        assert_eq!(checked.checked().len(), 1);
        assert_eq!(
            checked.fake.calls(),
            vec![
                view_labels_call(),
                edit_call(&[
                    "--add-label",
                    "factory:ready",
                    "--remove-label",
                    "factory:stuck"
                ]),
            ]
        );
    }

    #[test]
    fn retry_stuck_writes_nothing_when_the_issue_is_no_longer_stuck() {
        for names in [&["factory:ready"][..], &["phase:1"][..], &[][..]] {
            let gh = TextChecked::new(
                FakeTracker::answering([Answer::ok(labels_reply(names))]),
                Some(CONFIG),
                TextCheck::Unchanged,
            );
            assert_eq!(
                gh.retry_stuck(REPO, 6.into(), APPROVED).unwrap(),
                Retried::NotStuck
            );
            assert_eq!(gh.fake.calls(), vec![view_labels_call()]);
        }
    }

    #[test]
    fn retry_stuck_writes_nothing_when_the_text_is_not_as_an_instructor_approved_it() {
        for check in [TextCheck::Changed, TextCheck::Unjudged] {
            let gh = TextChecked::new(
                FakeTracker::answering([Answer::ok(labels_reply(&["factory:stuck"]))]),
                Some(CONFIG),
                check,
            );
            assert_eq!(
                gh.retry_stuck(REPO, 6.into(), APPROVED).unwrap(),
                Retried::TextNotApproved,
                "{check:?}"
            );
            assert_eq!(gh.fake.calls(), vec![view_labels_call()], "{check:?}");
        }
    }

    #[test]
    fn retry_stuck_writes_nothing_when_the_config_naming_the_instructors_does_not_load() {
        for (config, why) in [
            (None, "is missing"),
            (Some("factory: 5\n"), "does not load"),
        ] {
            let gh = TextChecked::new(
                FakeTracker::answering([Answer::ok(labels_reply(&["factory:stuck"]))]),
                config,
                TextCheck::Unchanged,
            );
            let Retried::NoInstructors(reason) = gh.retry_stuck(REPO, 6.into(), APPROVED).unwrap()
            else {
                panic!("{why}: not refused");
            };
            assert!(reason.contains(".dw/config.yml on main"), "{reason}");
            assert!(reason.contains(why), "{reason}");
            assert!(gh.checked().is_empty());
            assert_eq!(gh.fake.calls(), vec![view_labels_call()]);
        }
    }

    #[test]
    fn retry_stuck_writes_nothing_when_the_text_check_or_the_config_read_fails() {
        let timeout = TrackerError::Timeout {
            command: "gh api graphql".into(),
            seconds: 60,
        };
        let refused = TrackerError::Other {
            kind: OtherKind::Failed,
            message: "HTTP 500".into(),
        };
        let stuck = || FakeTracker::answering([Answer::ok(labels_reply(&["factory:stuck"]))]);
        let failing_check = TextChecked::new(stuck(), Some(CONFIG), TextCheck::Unchanged)
            .failing_check(timeout.clone());
        let failing_tip = TextChecked::new(stuck(), Some(CONFIG), TextCheck::Unchanged)
            .failing_tip(refused.clone());
        for (gh, error, checks) in [(failing_check, timeout, 1), (failing_tip, refused, 0)] {
            assert_eq!(gh.retry_stuck(REPO, 6.into(), APPROVED).unwrap_err(), error);
            assert_eq!(gh.checked().len(), checks, "{error}");
            assert_eq!(gh.fake.calls(), vec![view_labels_call()], "{error}");
        }
    }

    #[test]
    fn retry_stuck_surfaces_a_failing_edit() {
        let gh = TextChecked::new(
            FakeTracker::answering([
                Answer::ok(labels_reply(&["factory:stuck"])),
                Answer::fail(1, "label does not exist"),
            ]),
            Some(CONFIG),
            TextCheck::Unchanged,
        );
        let error = gh.retry_stuck(REPO, 6.into(), APPROVED).unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert_eq!(gh.fake.calls().len(), 2);
    }

    #[test]
    fn unassign_removes_the_user() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        fake.unassign(REPO, 6.into(), "rawphp").unwrap();
        assert_eq!(
            fake.calls(),
            vec![edit_call(&["--remove-assignee", "rawphp"])]
        );
    }

    #[test]
    fn assign_adds_the_user_and_a_failure_is_an_error() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        fake.assign(REPO, 6.into(), "rawphp").unwrap();
        assert_eq!(fake.calls(), vec![edit_call(&["--add-assignee", "rawphp"])]);

        let failing = FakeTracker::answering([Answer::fail(1, "HTTP 403\n")]);
        let error = failing.assign(REPO, 6.into(), "rawphp").unwrap_err();
        assert!(is_failed(&error), "{error}");
    }

    // -----------------------------------------------------------------------------------------
    // Comments.
    // -----------------------------------------------------------------------------------------

    #[test]
    fn post_comment_appends_the_marker() {
        let fake = FakeTracker::answering([Answer::ok(
            "https://github.com/rawphp/softfac/issues/6#issuecomment-1\n",
        )]);
        plain(&fake).post_comment(REPO, 6.into(), "hello").unwrap();
        assert_eq!(
            fake.calls(),
            vec![comment_call("6", "hello\n\n<!-- softfac -->")]
        );
        assert_eq!(MARKER, "<!-- softfac -->");
        assert_eq!(STATUS_MARKER, "<!-- softfac:status -->");
    }

    mod a_decision {
        use super::*;

        fn run() -> RunId {
            RunId::new(REPO, 6, 2).unwrap()
        }

        #[test]
        fn is_posted_with_its_own_marker_last_and_not_the_common_one() {
            let fake = FakeTracker::answering([Answer::ok("")]);
            post_decision(&plain(&fake), REPO, 6.into(), &run(), "Which?").unwrap();
            assert_eq!(
                fake.calls(),
                vec![comment_call("6", "Which?\n\n<!-- foundry-decision 6-2 -->")]
            );
        }

        #[test]
        fn an_ordinary_comment_never_carries_its_marker() {
            let fake = FakeTracker::answering([Answer::ok("")]);
            plain(&fake).post_comment(REPO, 6.into(), "hello").unwrap();
            assert!(!fake.calls()[0].concat().contains("foundry-decision"));
        }
    }

    mod a_marked_comment {
        use super::*;

        const OURS: &str = "<!-- foundry-director-act 1-a-0 -->";

        fn written(author: Option<&str>, body: &str) -> IssueComment {
            IssueComment {
                id: 1,
                author: author.map(str::to_owned),
                body: body.to_owned(),
                created_at: "2026-12-01T00:00:00Z".into(),
            }
        }

        #[test]
        fn is_posted_with_the_marker_as_its_last_line() {
            let fake = FakeTracker::answering([Answer::ok("")]);
            plain(&fake)
                .post_marked(REPO, 6.into(), OURS, "Use the queue")
                .unwrap();
            assert_eq!(
                fake.calls(),
                vec![comment_call("6", &format!("Use the queue\n\n{OURS}"))]
            );
        }

        #[test]
        fn is_the_factorys_own_only_by_its_author_and_its_last_line_together() {
            let ours = format!("Use the queue\n\n{OURS}");
            let quoted = format!("{OURS}\n\nSomeone quoted it");
            let held =
                |author, body: &str| has_own_marked(&[written(author, body)], &rawphp(None), OURS);
            assert!(held(Some("rawphp"), &ours));
            assert!(!held(Some("a-stranger"), &ours), "the marker alone");
            assert!(!held(None, &ours), "a deleted account");
            assert!(!held(Some("rawphp"), "Use the queue"), "the login alone");
            assert!(!held(Some("rawphp"), &quoted), "the marker is not last");
        }
    }

    #[test]
    fn an_issue_is_closed_as_not_planned() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        fake.close_not_planned(REPO, 6.into()).unwrap();
        assert_eq!(
            fake.calls(),
            vec![args(&[
                "issue",
                "close",
                "6",
                "--repo",
                REPO,
                "--reason",
                "not planned",
            ])]
        );
    }

    #[test]
    fn untrusted_bodies_arrive_as_one_unmodified_argument() {
        let nasty = "$(rm -rf ~) `id` \"q\" 'q' ; | && > /tmp/x\nsecond line\n--add-label evil";
        let expected = format!("{nasty}\n\n{MARKER}");
        let status = format!("{nasty}\n\n{STATUS_MARKER}");

        let post = FakeTracker::answering([Answer::ok("")]);
        plain(&post).post_comment(REPO, 6.into(), nasty).unwrap();
        assert_eq!(post.calls(), vec![comment_call("6", &expected)]);

        let create = FakeTracker::answering([Answer::ok("[]"), Answer::ok("")]);
        plain(&create)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), nasty)
            .unwrap();
        assert_eq!(create.calls()[1], comment_call("6", &status));

        let patch = FakeTracker::answering([
            Answer::ok(
                "[{\"id\":77,\"user\":{\"login\":\"rawphp\"},\"body\":\"old\\n\\n<!-- softfac:status -->\"}]",
            ),
            Answer::ok(""),
        ]);
        plain(&patch)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), nasty)
            .unwrap();
        assert_eq!(patch.calls()[1], patch_call("77", &status));
    }

    #[test]
    fn post_comment_errors_carry_the_status_and_stderr() {
        let fake = FakeTracker::answering([Answer::fail(1, "issue is locked")]);
        let error = plain(&fake).post_comment(REPO, 6.into(), "x").unwrap_err();
        assert!(is_failed(&error), "{error}");
        let message = error.to_string();
        assert!(message.contains("exited with status 1"), "{message}");
        assert!(message.contains("issue is locked"), "{message}");
    }

    #[test]
    fn the_status_comment_is_created_when_absent() {
        let listing = "[{\"id\":1,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-10-04T10:13:16Z\",\"body\":\"a person's comment\"},{\"id\":2,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-10-04T10:14:16Z\",\"body\":\"questions\\n\\n<!-- softfac -->\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "state: building")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                comment_call("6", "state: building\n\n<!-- softfac:status -->"),
            ]
        );
    }

    #[test]
    fn the_status_comment_is_patched_by_id_when_present() {
        let listing = "[{\"id\":1,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-10-04T10:13:16Z\",\"body\":\"hi\"},{\"id\":5978910929,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-10-04T10:14:16Z\",\"body\":\"state: triage\\n\\n<!-- softfac:status -->\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("{}")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "state: building")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                patch_call("5978910929", "state: building\n\n<!-- softfac:status -->"),
            ]
        );
    }

    #[test]
    fn the_status_comment_is_never_created_twice() {
        let created = format!(
            "[{{\"id\":42,\"user\":{{\"login\":\"rawphp\"}},\"created_at\":\"2026-10-04T10:13:16Z\",\"body\":\"one\\n\\n{STATUS_MARKER}\"}}]"
        );
        let fake = FakeTracker::answering([
            Answer::ok("[]"),
            Answer::ok(""),
            Answer::ok(created),
            Answer::ok("{}"),
        ]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "one")
            .unwrap();
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "two")
            .unwrap();
        let calls = fake.calls();
        assert_eq!(calls.len(), 4);
        assert_eq!(
            calls
                .iter()
                .filter(|call| call[0] == "issue" && call[1] == "comment")
                .count(),
            1
        );
        assert_eq!(
            calls[3][..4].to_vec(),
            args(&[
                "api",
                "-X",
                "PATCH",
                "repos/rawphp/softfac/issues/comments/42"
            ])
        );
    }

    #[test]
    fn of_several_status_comments_by_the_login_the_first_listed_is_patched() {
        // The runner takes the first in the listing: not the last, and not the highest or
        // lowest id.
        let listing = "[{\"id\":20,\"user\":{\"login\":\"rawphp\"},\"body\":\"a\\n\\n<!-- softfac:status -->\"},{\"id\":10,\"user\":{\"login\":\"rawphp\"},\"body\":\"b\\n\\n<!-- softfac:status -->\"},{\"id\":30,\"user\":{\"login\":\"rawphp\"},\"body\":\"c\\n\\n<!-- softfac:status -->\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("{}")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "s")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                patch_call("20", "s\n\n<!-- softfac:status -->"),
            ]
        );
    }

    #[test]
    fn a_status_marker_posted_by_someone_else_is_not_adopted() {
        let listing = "[{\"id\":10,\"user\":{\"login\":\"stranger\"},\"created_at\":\"2026-10-04T10:13:16Z\",\"body\":\"gotcha\\n\\n<!-- softfac:status -->\"},{\"id\":11,\"user\":null,\"created_at\":\"2026-10-04T10:14:16Z\",\"body\":\"ghost\\n\\n<!-- softfac:status -->\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "real status")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                comment_call("6", "real status\n\n<!-- softfac:status -->"),
            ]
        );
    }

    /// The bot login of the project's GitHub App: how the REST comment listing names it.
    const APP_BOT: &str = "original-solutions-foundry[bot]";

    #[test]
    fn a_status_comment_the_projects_app_bot_wrote_is_edited_in_place() {
        for author in [APP_BOT, "Original-Solutions-Foundry[bot]"] {
            let listing = format!(
                "[{{\"id\":10,\"user\":{{\"login\":\"stranger\"}},\"body\":\"x\\n\\n{STATUS_MARKER}\"}},{{\"id\":12,\"user\":{{\"login\":\"{author}\"}},\"body\":\"state: triage\\n\\n{STATUS_MARKER}\"}}]"
            );
            let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("{}")]);
            plain(&fake)
                .upsert_status_comment(REPO, 6.into(), &rawphp(Some(APP_BOT)), "s")
                .unwrap();
            assert_eq!(
                fake.calls(),
                vec![
                    list_comments_call(),
                    patch_call("12", "s\n\n<!-- softfac:status -->"),
                ],
                "{author}"
            );
        }
    }

    #[test]
    fn a_status_comment_by_another_app_or_by_the_bot_with_no_app_held_is_not_adopted() {
        let listing = format!(
            "[{{\"id\":10,\"user\":{{\"login\":\"other-app[bot]\"}},\"body\":\"x\\n\\n{STATUS_MARKER}\"}},{{\"id\":11,\"user\":{{\"login\":\"original-solutions-foundry\"}},\"body\":\"x\\n\\n{STATUS_MARKER}\"}}]"
        );
        let fake = FakeTracker::answering([Answer::ok(listing.clone()), Answer::ok("")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(Some(APP_BOT)), "s")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                comment_call("6", "s\n\n<!-- softfac:status -->"),
            ]
        );
        let bots = format!(
            "[{{\"id\":12,\"user\":{{\"login\":\"{APP_BOT}\"}},\"body\":\"x\\n\\n{STATUS_MARKER}\"}}]"
        );
        let fake = FakeTracker::answering([Answer::ok(bots), Answer::ok("")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "s")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                comment_call("6", "s\n\n<!-- softfac:status -->"),
            ]
        );
    }

    #[test]
    fn a_status_marker_in_the_middle_of_the_factorys_comment_is_not_adopted() {
        let listing = "[{\"id\":10,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-10-04T10:13:16Z\",\"body\":\"quoting <!-- softfac:status --> and more text\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "s")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                comment_call("6", "s\n\n<!-- softfac:status -->"),
            ]
        );
    }

    #[test]
    fn the_factorys_own_status_comment_is_found_despite_case_and_trailing_whitespace() {
        let listing = "[{\"id\":10,\"user\":{\"login\":\"stranger\"},\"body\":\"fake\\n\\n<!-- softfac:status -->\"},{\"id\":12,\"user\":{\"login\":\"RawPhp\"},\"body\":\"state: triage\\n\\n<!-- softfac:status -->\\n\\n\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("{}")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "s")
            .unwrap();
        assert_eq!(
            fake.calls()[1],
            patch_call("12", "s\n\n<!-- softfac:status -->")
        );
    }

    #[test]
    fn the_status_comment_user_match_is_exact_not_a_prefix() {
        let listing = "[{\"id\":10,\"user\":{\"login\":\"rawphp-bot\"},\"body\":\"a\\n\\n<!-- softfac:status -->\"},{\"id\":11,\"user\":{\"login\":\"raw\"},\"body\":\"b\\n\\n<!-- softfac:status -->\"}]";
        let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "s")
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                list_comments_call(),
                comment_call("6", "s\n\n<!-- softfac:status -->"),
            ]
        );
    }

    #[test]
    fn the_status_comment_is_found_on_a_later_page() {
        // `gh api --paginate` may print each page as its own array.
        let pages = "[{\"id\":1,\"body\":\"a\"}][{\"id\":2,\"body\":\"b\"},{\"id\":3,\"user\":{\"login\":\"rawphp\"},\"body\":\"state\\n\\n<!-- softfac:status -->\"}]";
        let fake = FakeTracker::answering([Answer::ok(pages), Answer::ok("{}")]);
        plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "x")
            .unwrap();
        assert_eq!(fake.calls()[1][3], "repos/rawphp/softfac/issues/comments/3");
    }

    #[test]
    fn status_comment_errors() {
        let spawn = FakeTracker::new();
        assert!(matches!(
            plain(&spawn)
                .upsert_status_comment(REPO, 6.into(), &rawphp(None), "x")
                .unwrap_err(),
            TrackerError::Other {
                kind: OtherKind::NotStarted,
                ..
            }
        ));

        let oops = FakeTracker::answering([Answer::ok("oops")]);
        let error = plain(&oops)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "x")
            .unwrap_err();
        assert!(is_parse(&error), "{error}");
        assert_eq!(oops.calls().len(), 1);

        let empty = FakeTracker::answering([Answer::ok("")]);
        let error = plain(&empty)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "x")
            .unwrap_err();
        assert!(is_parse(&error), "{error}");
        let message = error.to_string();
        assert!(
            message.starts_with(
                "`gh api repos/rawphp/softfac/issues/6/comments?per_page=100 --paginate`"
            ),
            "{message}"
        );
        assert!(message.contains("output was empty"), "{message}");

        let failing = FakeTracker::answering([Answer::ok("[]"), Answer::fail(1, "rate limited")]);
        let error = plain(&failing)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "x")
            .unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert!(error.to_string().contains("rate limited"), "{error}");
    }

    #[test]
    fn the_status_comment_surfaces_a_failing_patch() {
        let listing = "[{\"id\":12,\"user\":{\"login\":\"rawphp\"},\"body\":\"state: triage\\n\\n<!-- softfac:status -->\"}]";
        let fake =
            FakeTracker::answering([Answer::ok(listing), Answer::fail(1, "validation failed")]);
        let error = plain(&fake)
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), "s")
            .unwrap_err();
        assert!(is_failed(&error), "{error}");
        let message = error.to_string();
        assert!(message.contains("validation failed"), "{message}");
        assert!(message.starts_with("`gh api -X PATCH "), "{message}");
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn comment_on_pr_appends_the_marker() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        plain(&fake).comment_on_pr(REPO, 9, "gate passed").unwrap();
        assert_eq!(
            fake.calls(),
            vec![args(&[
                "pr",
                "comment",
                "9",
                "--repo",
                REPO,
                "--body",
                "gate passed\n\n<!-- softfac -->",
            ])]
        );

        let failed = FakeTracker::new();
        assert!(matches!(
            plain(&failed).comment_on_pr(REPO, 9, "x").unwrap_err(),
            TrackerError::Other {
                kind: OtherKind::NotStarted,
                ..
            }
        ));
    }

    #[test]
    fn issue_comments_reads_every_page_with_the_exact_call() {
        let pages = "[{\"id\":1,\"user\":{\"login\":\"rawphp\"},\"author_association\":\"MEMBER\",\"created_at\":\"2026-10-04T10:13:16Z\",\"body\":\"a\"}][{\"id\":2,\"user\":null,\"body\":null},{\"id\":3}]";
        let fake = FakeTracker::answering([Answer::ok(pages)]);
        let comments = fake.issue_comments(REPO, 6.into()).unwrap();
        assert_eq!(fake.calls(), vec![list_comments_call()]);
        assert_eq!(
            comments,
            vec![
                IssueComment {
                    id: 1,
                    author: Some("rawphp".into()),
                    body: "a".into(),
                    created_at: "2026-10-04T10:13:16Z".into(),
                },
                IssueComment {
                    id: 2,
                    author: None,
                    body: String::new(),
                    created_at: String::new(),
                },
                IssueComment {
                    id: 3,
                    author: None,
                    body: String::new(),
                    created_at: String::new(),
                },
            ]
        );
    }

    // -----------------------------------------------------------------------------------------
    // Hiding what a comment carries.
    // -----------------------------------------------------------------------------------------

    /// A hider that knows one secret, in place of the store-backed hider the run code will pass.
    fn hider() -> Hider {
        Arc::new(|text: &str| text.replace("hunter2", "[known]"))
    }

    const KEY: &str = "sk9f8e7d6c5b4a39281706f5e4d3c2b1a0";

    #[test]
    fn every_comment_body_goes_through_the_trackers_hider_and_then_for_comment() {
        let body = format!("pass hunter2 and key {KEY} at https://user:pw@example.com/x");
        let shown = for_comment(&body.replace("hunter2", "[known]"));
        assert!(!shown.contains("hunter2") && !shown.contains(KEY) && !shown.contains("pw@"));

        let fake = Arc::new(FakeTracker::new());
        let tracker = Hiding::new(fake.clone(), hider());
        fake.then(Answer::ok(""))
            .then(Answer::ok(""))
            .then(Answer::ok("[]"))
            .then(Answer::ok(""))
            .then(Answer::ok(
                "[{\"id\":77,\"user\":{\"login\":\"rawphp\"},\"body\":\"old\\n\\n<!-- softfac:status -->\"}]",
            ))
            .then(Answer::ok(""));
        tracker.post_comment(REPO, 6.into(), &body).unwrap();
        tracker.comment_on_pr(REPO, 9, &body).unwrap();
        tracker
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), &body)
            .unwrap();
        tracker
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), &body)
            .unwrap();
        let calls = fake.calls();
        assert_eq!(calls[0], comment_call("6", &format!("{shown}\n\n{MARKER}")));
        assert_eq!(
            calls[1],
            args(&[
                "pr",
                "comment",
                "9",
                "--repo",
                REPO,
                "--body",
                &format!("{shown}\n\n{MARKER}"),
            ])
        );
        assert_eq!(
            calls[3],
            comment_call("6", &format!("{shown}\n\n{STATUS_MARKER}"))
        );
        assert_eq!(
            calls[5],
            patch_call("77", &format!("{shown}\n\n{STATUS_MARKER}"))
        );
    }

    #[test]
    fn the_hider_runs_before_for_comment_so_a_known_secret_goes_whole() {
        // `for_comment` alone would hide only the long run, and leave `Xy9.Kq2.` to be posted.
        const SECRET: &str = "Xy9.Kq2.abcdefghijklmnopqrstuvwx12";
        assert!(for_comment(SECRET).contains("Xy9.Kq2."));
        let fake = Arc::new(FakeTracker::new());
        let tracker = Hiding::new(
            fake.clone(),
            Arc::new(|text: &str| text.replace(SECRET, "[known]")),
        );
        fake.then(Answer::ok(""))
            .then(Answer::ok(""))
            .then(Answer::ok("[]"))
            .then(Answer::ok(""))
            .then(Answer::ok(
                "[{\"id\":77,\"user\":{\"login\":\"rawphp\"},\"body\":\"old\\n\\n<!-- softfac:status -->\"}]",
            ))
            .then(Answer::ok(""));
        let body = format!("the key is {SECRET}.");
        tracker.post_comment(REPO, 6.into(), &body).unwrap();
        tracker.comment_on_pr(REPO, 9, &body).unwrap();
        tracker
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), &body)
            .unwrap();
        tracker
            .upsert_status_comment(REPO, 6.into(), &rawphp(None), &body)
            .unwrap();
        let posted: Vec<String> = fake
            .calls()
            .into_iter()
            .filter(|call| call[0] != "api" || call[1] == "-X")
            .map(|call| call.last().unwrap().trim_start_matches("body=").to_string())
            .collect();
        assert_eq!(posted.len(), 4);
        for body in posted {
            assert!(body.starts_with("the key is [known]."), "{body}");
            assert!(!body.contains("Xy9") && !body.contains("Kq2"), "{body}");
        }
    }

    #[test]
    fn a_pull_request_url_stays_whole_through_the_hider_and_for_comment() {
        let fake = Arc::new(FakeTracker::answering([Answer::ok("")]));
        let tracker = Hiding::new(fake.clone(), hider());
        tracker
            .post_comment(
                REPO,
                6.into(),
                "hunter2 https://github.com/rawphp/softfac/pull/123",
            )
            .unwrap();
        assert_eq!(
            fake.calls()[0][6],
            format!("[known] https://github.com/rawphp/softfac/pull/123\n\n{MARKER}")
        );
    }

    // -----------------------------------------------------------------------------------------
    // Pull requests: ready and draft.
    // -----------------------------------------------------------------------------------------

    fn ready_call() -> Vec<String> {
        args(&["pr", "ready", "9", "--repo", REPO])
    }

    fn undo_call() -> Vec<String> {
        let mut call = ready_call();
        call.push("--undo".into());
        call
    }

    fn pr_view(state: &str, draft: bool) -> String {
        format!(
            "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"headRefOid\":\"{HEAD_SHA}\",\"isCrossRepository\":false,\"isDraft\":{draft},\"mergeable\":\"MERGEABLE\",\"number\":9,\"state\":\"{state}\"}}"
        )
    }

    fn pr_view_call(number: &str) -> Vec<String> {
        args(&[
            "pr",
            "view",
            number,
            "--repo",
            REPO,
            "--json",
            "number,isDraft,state,headRefName,isCrossRepository,baseRefName,headRefOid,mergeable,mergeStateStatus,createdAt",
        ])
    }

    #[test]
    fn mark_pr_ready_runs_gh_pr_ready() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        fake.mark_pr_ready(REPO, 9).unwrap();
        assert_eq!(fake.calls(), vec![ready_call()]);

        let failed = FakeTracker::answering([Answer::fail(1, "not a draft")]);
        let error = failed.mark_pr_ready(REPO, 9).unwrap_err();
        assert!(is_failed(&error), "{error}");
    }

    #[test]
    fn mark_pr_ready_on_a_pr_that_is_already_ready_is_success() {
        // What `gh` 2.102 does: it warns on stderr and exits 0.
        let stderr = "! Pull request rawphp/softfac#9 is already \"ready for review\"\n";
        let warned = FakeTracker::answering([Answer::ok_warning("", stderr)]);
        warned.mark_pr_ready(REPO, 9).unwrap();

        // Should a version exit non-zero for it, the PR is still ready: that is success too.
        let failed = FakeTracker::answering([Answer::fail(1, stderr)]);
        failed.mark_pr_ready(REPO, 9).unwrap();
        assert_eq!(failed.calls(), vec![ready_call()]);
    }

    #[test]
    fn mark_pr_ready_still_fails_for_a_closed_pr_or_any_other_error() {
        for stderr in [
            "! Pull request rawphp/softfac#9 is closed. Only draft pull requests can be marked as \"ready for review\"\n",
            "GraphQL: Resource not accessible by integration\n",
            "",
        ] {
            let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
            let error = fake.mark_pr_ready(REPO, 9).unwrap_err();
            assert!(is_failed(&error), "{stderr}: {error}");
        }
    }

    #[test]
    fn mark_pr_draft_runs_gh_pr_ready_undo() {
        let fake = FakeTracker::answering([Answer::ok("")]);
        fake.mark_pr_draft(REPO, 9).unwrap();
        assert_eq!(fake.calls(), vec![undo_call()]);

        let failed = FakeTracker::answering([Answer::fail(
            1,
            "GraphQL: Resource not accessible by integration\n",
        )]);
        let error = failed.mark_pr_draft(REPO, 9).unwrap_err();
        assert!(is_failed(&error), "{error}");
    }

    #[test]
    fn mark_pr_draft_on_a_pr_that_is_already_a_draft_is_success() {
        // What `gh` does for `--undo` on a draft: it warns on stderr and exits 0. Should a
        // version exit non-zero for it, the PR is still a draft: that is success too.
        let stderr = "! Pull request rawphp/softfac#9 is already \"in draft\"\n";
        let warned = FakeTracker::answering([Answer::ok_warning("", stderr)]);
        warned.mark_pr_draft(REPO, 9).unwrap();

        let failed = FakeTracker::answering([Answer::fail(1, stderr)]);
        failed.mark_pr_draft(REPO, 9).unwrap();
        assert_eq!(failed.calls(), vec![undo_call()]);
    }

    #[test]
    fn mark_pr_draft_on_a_pr_that_is_closed_or_merged_is_done_whatever_gh_says() {
        // The words of the refusal are not relied on: the pull request's state decides.
        for state in ["CLOSED", "MERGED"] {
            for stderr in [
                "! Pull request rawphp/softfac#9 is closed. Only open pull requests can be converted to draft\n",
                "GraphQL: Something unforeseen\n",
            ] {
                let fake = FakeTracker::answering([
                    Answer::fail(1, stderr),
                    Answer::ok(pr_view(state, false)),
                ]);
                fake.mark_pr_draft(REPO, 9).unwrap();
                assert_eq!(
                    fake.calls(),
                    vec![undo_call(), pr_view_call("9")],
                    "{state}: {stderr}"
                );
            }
        }
    }

    #[test]
    fn mark_pr_draft_reads_the_state_after_any_failure_not_only_a_non_zero_exit() {
        // A timed out, rate limited or oversized undo on a PR that is closed by now is done too.
        for first in [
            Answer::TimedOut,
            Answer::fail(1, "gh: API rate limit exceeded (HTTP 403)"),
            Answer::TooLarge,
        ] {
            let fake = FakeTracker::answering([first, Answer::ok(pr_view("CLOSED", false))]);
            fake.mark_pr_draft(REPO, 9).unwrap();
            assert_eq!(fake.calls(), vec![undo_call(), pr_view_call("9")]);
        }
        // On one that is still open the original error comes back, whatever kind it was.
        let open = FakeTracker::answering([Answer::TimedOut, Answer::ok(pr_view("OPEN", false))]);
        assert!(matches!(
            open.mark_pr_draft(REPO, 9).unwrap_err(),
            TrackerError::Timeout { .. }
        ));
    }

    #[test]
    fn mark_pr_draft_that_fails_on_an_open_pr_or_cannot_read_it_is_the_original_error() {
        // Open: the failure is real.
        let open = FakeTracker::answering([
            Answer::fail(1, "GraphQL: Resource not accessible by integration\n"),
            Answer::ok(pr_view("OPEN", false)),
        ]);
        let error = open.mark_pr_draft(REPO, 9).unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert!(error.to_string().contains("not accessible"), "{error}");

        // The read fails too: still the original error.
        let unread = FakeTracker::answering([
            Answer::fail(1, "GraphQL: Resource not accessible by integration\n"),
            Answer::fail(1, "HTTP 502: Bad Gateway"),
        ]);
        let error = unread.mark_pr_draft(REPO, 9).unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert!(error.to_string().contains("not accessible"), "{error}");

        // One that is gone: nothing to draft either.
        let gone = FakeTracker::answering([
            Answer::fail(1, "boom"),
            Answer::fail(
                1,
                "GraphQL: Could not resolve to a PullRequest with the number of 9.",
            ),
        ]);
        let error = gone.mark_pr_draft(REPO, 9).unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert!(error.to_string().contains("boom"), "{error}");
    }

    // -----------------------------------------------------------------------------------------
    // Claims.
    // -----------------------------------------------------------------------------------------

    fn run() -> RunId {
        RunId::new(REPO, 6, 1).unwrap()
    }

    fn machine() -> MachineId {
        MachineId(MACHINE.parse().unwrap())
    }

    fn target() -> Target {
        Target::Machine(machine())
    }

    fn vims() -> Target {
        Target::Host(HostKind::Vims)
    }

    fn comment(id: u64, author: Option<&str>, body: &str) -> IssueComment {
        IssueComment {
            id,
            author: author.map(str::to_string),
            body: body.into(),
            created_at: String::new(),
        }
    }

    fn foundry_claim(id: u64, author: &str) -> IssueComment {
        comment(id, Some(author), &claim_comment(&run(), &target()))
    }

    fn runner_claim(id: u64, author: &str) -> IssueComment {
        comment(
            id,
            Some(author),
            "Claimed by machine mac-mini.\n\n<!-- softfac:claim mac-mini -->",
        )
    }

    fn ours() -> Option<Claim> {
        Some(Claim::Foundry {
            run: run(),
            target: target(),
            mode: TurnMode::Headless,
        })
    }

    #[test]
    fn a_claim_comment_has_foundrys_marker_as_its_last_line() {
        let body = claim_comment(&run(), &target());
        assert_eq!(
            body.lines().last().unwrap(),
            format!("<!-- foundry:claim rawphp__softfac__6__1 {MACHINE} -->")
        );
        assert_eq!(
            body,
            format!(
                "Claimed by Foundry.\n\n<!-- foundry:claim rawphp__softfac__6__1 {MACHINE} -->"
            )
        );
    }

    #[test]
    fn a_host_claim_comment_names_the_kind_and_is_foundrys_claim() {
        let body = claim_comment(&run(), &vims());
        assert_eq!(
            body.lines().last().unwrap(),
            "<!-- foundry:claim rawphp__softfac__6__1 vims -->"
        );
        let comments = [comment(5, Some("rawphp"), &body)];
        assert_eq!(
            newest_claim(&comments, &rawphp(None)),
            Some(Claim::Foundry {
                run: run(),
                target: vims(),
                mode: TurnMode::Headless,
            })
        );
        // The machine form still names a machine.
        assert_eq!(
            newest_claim(&[foundry_claim(6, "rawphp")], &rawphp(None)),
            Some(Claim::Foundry {
                run: run(),
                target: Target::Machine(machine()),
                mode: TurnMode::Headless,
            })
        );
    }

    mod a_prefixed_key {
        use super::*;
        use foundry_proto::factory::IssueKey;

        #[test]
        fn a_claim_marker_of_its_run_reads_back_to_that_run() {
            let key: IssueKey = "ISS-123".parse().unwrap();
            let run = RunId::new("acme/widgets", key, 2).unwrap();
            assert_eq!(
                claim_marker(&run, &vims(), TurnMode::Headless),
                "<!-- foundry:claim acme__widgets__ISS-123__2 vims -->"
            );
            for target in [vims(), target()] {
                let comments = [comment(5, Some("rawphp"), &claim_comment(&run, &target))];
                assert_eq!(
                    newest_claim(&comments, &rawphp(None)),
                    Some(Claim::Foundry {
                        run: run.clone(),
                        target,
                        mode: TurnMode::Headless,
                    })
                );
            }
        }
    }

    #[test]
    fn a_foundry_marker_naming_a_kind_this_build_does_not_know_is_foreign() {
        let body = format!(
            "Claimed by Foundry.\n\n<!-- foundry:claim {} kubernetes -->",
            run()
        );
        let comments = [comment(8, Some("rawphp"), &body)];
        assert_eq!(
            newest_claim(&comments, &rawphp(None)),
            Some(Claim::Foreign { comment_id: 8 })
        );
    }

    #[test]
    fn a_posted_claim_is_the_claim_comment_with_its_marker_whole_after_hiding() {
        let fake = Arc::new(FakeTracker::answering([Answer::ok("")]));
        let tracker = Hiding::new(fake.clone(), hider());
        tracker
            .post_claim(REPO, 6.into(), &run(), &target(), TurnMode::Headless)
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![comment_call("6", &claim_comment(&run(), &target()))]
        );
        // `for_comment` alone would hide the machine id, a long word of letters and digits.
        assert!(!for_comment(MACHINE).contains(MACHINE));
    }

    mod turn_mode {
        use super::*;
        use foundry_proto::factory::TurnMode;

        #[test]
        fn a_relay_claim_names_the_mode_after_the_kind_and_reads_back_as_relay() {
            let body = claim_comment_in(&run(), &vims(), TurnMode::Relay);
            assert_eq!(
                body.lines().last().unwrap(),
                "<!-- foundry:claim rawphp__softfac__6__1 vims relay -->"
            );
            assert_eq!(
                claim_marker(&run(), &vims(), TurnMode::Relay),
                "<!-- foundry:claim rawphp__softfac__6__1 vims relay -->"
            );
            let comments = [comment(5, Some("rawphp"), &body)];
            assert_eq!(
                newest_claim(&comments, &rawphp(None)),
                Some(Claim::Foundry {
                    run: run(),
                    target: vims(),
                    mode: TurnMode::Relay,
                })
            );
        }

        #[test]
        fn vims_and_vims_relay_both_read_as_host_vims_with_the_mode_from_the_third_word() {
            for (marker, mode) in [
                (
                    "<!-- foundry:claim rawphp__softfac__6__1 vims -->",
                    TurnMode::Headless,
                ),
                (
                    "<!-- foundry:claim rawphp__softfac__6__1 vims relay -->",
                    TurnMode::Relay,
                ),
            ] {
                let comments = [comment(5, Some("rawphp"), &format!("x\n\n{marker}"))];
                assert_eq!(
                    newest_claim(&comments, &rawphp(None)),
                    Some(Claim::Foundry {
                        run: run(),
                        target: vims(),
                        mode,
                    }),
                    "{marker}"
                );
            }
        }

        #[test]
        fn a_headless_claim_is_written_as_before_with_no_third_word() {
            assert_eq!(
                claim_comment_in(&run(), &vims(), TurnMode::Headless),
                claim_comment(&run(), &vims())
            );
            assert_eq!(
                claim_marker(&run(), &vims(), TurnMode::Headless),
                "<!-- foundry:claim rawphp__softfac__6__1 vims -->"
            );
            assert_eq!(
                claim_marker(&run(), &target(), TurnMode::Headless),
                format!("<!-- foundry:claim rawphp__softfac__6__1 {MACHINE} -->")
            );
        }

        #[test]
        fn a_third_word_that_is_not_relay_or_relay_after_a_machine_is_foreign() {
            for marker in [
                "<!-- foundry:claim rawphp__softfac__6__1 vims headless -->",
                "<!-- foundry:claim rawphp__softfac__6__1 vims Relay -->",
                "<!-- foundry:claim rawphp__softfac__6__1 vims relay relay -->",
                "<!-- foundry:claim rawphp__softfac__6__1 vims  relay -->",
                "<!-- foundry:claim rawphp__softfac__6__1 6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b relay -->",
            ] {
                let comments = [comment(5, Some("rawphp"), &format!("x\n\n{marker}"))];
                assert_eq!(
                    newest_claim(&comments, &rawphp(None)),
                    Some(Claim::Foreign { comment_id: 5 }),
                    "{marker}"
                );
            }
        }

        #[test]
        fn a_posted_relay_claim_carries_its_marker_whole_after_hiding() {
            let fake = Arc::new(FakeTracker::answering([Answer::ok("")]));
            let tracker = Hiding::new(fake.clone(), hider());
            tracker
                .post_claim(REPO, 6.into(), &run(), &vims(), TurnMode::Relay)
                .unwrap();
            assert_eq!(
                fake.calls(),
                vec![comment_call(
                    "6",
                    &claim_comment_in(&run(), &vims(), TurnMode::Relay)
                )]
            );
        }
    }

    #[test]
    fn foundrys_own_claim_comment_is_foundrys_claim() {
        let comments = [foundry_claim(5, "rawphp")];
        assert_eq!(newest_claim(&comments, &rawphp(None)), ours());
    }

    #[test]
    fn the_login_matches_ignoring_ascii_case() {
        let comments = [foundry_claim(5, "RawPHP")];
        assert_eq!(newest_claim(&comments, &rawphp(None)), ours());
    }

    #[test]
    fn a_comment_with_foundrys_marker_written_by_another_login_is_not_foundrys_claim() {
        // Another login's marker counts for nothing, whoever wrote it.
        let alone = [foundry_claim(5, "someone-else")];
        assert_eq!(newest_claim(&alone, &rawphp(None)), None);
        // Written after Foundry's own claim, it takes nothing from it.
        let after = [foundry_claim(5, "rawphp"), foundry_claim(6, "mallory")];
        assert_eq!(newest_claim(&after, &rawphp(None)), ours());
        // Nor does a deleted account's.
        let ghost = [comment(7, None, &claim_comment(&run(), &target()))];
        assert_eq!(newest_claim(&ghost, &rawphp(None)), None);
    }

    #[test]
    fn the_runners_softfac_claim_comment_is_foreign() {
        // The runner and Foundry act as one GitHub login during the cutover.
        let comments = [runner_claim(9, "rawphp")];
        assert_eq!(
            newest_claim(&comments, &rawphp(None)),
            Some(Claim::Foreign { comment_id: 9 })
        );
        // Another login's runner marker counts for nothing, as another login's Foundry one.
        let elsewhere = [foundry_claim(5, "rawphp"), runner_claim(9, "tomkaczocha")];
        assert_eq!(newest_claim(&elsewhere, &rawphp(None)), ours());
    }

    #[test]
    fn of_two_claim_comments_the_newest_counts() {
        let runner_then_foundry = [runner_claim(9, "rawphp"), foundry_claim(12, "rawphp")];
        assert_eq!(newest_claim(&runner_then_foundry, &rawphp(None)), ours());

        let foundry_then_runner = [foundry_claim(9, "rawphp"), runner_claim(12, "rawphp")];
        assert_eq!(
            newest_claim(&foundry_then_runner, &rawphp(None)),
            Some(Claim::Foreign { comment_id: 12 })
        );

        // Newest is the higher comment id, whatever order the list is in.
        let later_run = RunId::new(REPO, 6, 2).unwrap();
        let newer = comment(30, Some("rawphp"), &claim_comment(&later_run, &target()));
        let comments = [newer, foundry_claim(20, "rawphp")];
        assert_eq!(
            newest_claim(&comments, &rawphp(None)),
            Some(Claim::Foundry {
                run: later_run,
                target: target(),
                mode: TurnMode::Headless,
            })
        );
    }

    #[test]
    fn a_marker_that_is_not_the_last_line_is_no_claim() {
        let quoted = format!("{}\n\nquoted above", claim_comment(&run(), &target()));
        let comments = [
            comment(5, Some("rawphp"), &quoted),
            comment(
                6,
                Some("rawphp"),
                "see <!-- softfac:claim mac-mini --> here",
            ),
            comment(7, Some("rawphp"), "a person's comment"),
        ];
        assert_eq!(newest_claim(&comments, &rawphp(None)), None);
        // Trailing whitespace after the marker still leaves it the last line.
        let trailing = [comment(
            8,
            Some("rawphp"),
            &format!("{}\n\n", claim_comment(&run(), &target())),
        )];
        assert_eq!(newest_claim(&trailing, &rawphp(None)), ours());
    }

    #[test]
    fn a_runner_marker_that_names_no_one_machine_is_no_claim() {
        for marker in [
            "<!-- softfac:claim  -->",
            "<!-- softfac:claim a b -->",
            "<!-- softfac:claim -->",
        ] {
            let comments = [comment(5, Some("rawphp"), &format!("x\n\n{marker}"))];
            assert_eq!(newest_claim(&comments, &rawphp(None)), None, "{marker}");
        }
    }

    #[test]
    fn a_foundry_marker_that_does_not_parse_is_foreign() {
        for marker in [
            "<!-- foundry:claim not-a-run 6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b -->",
            "<!-- foundry:claim rawphp__softfac__6__1 not-a-machine -->",
            "<!-- foundry:claim rawphp__softfac__6__1 -->",
            "<!-- foundry:claim rawphp__softfac__6__1 6f1c2a8e-3b4d-4e5f-9a0b-1c2d3e4f5a6b extra -->",
            "<!-- foundry:claim rawphp__softfac__6__1 6F1C2A8E-3B4D-4E5F-9A0B-1C2D3E4F5A6B -->",
        ] {
            let comments = [comment(5, Some("rawphp"), &format!("x\n\n{marker}"))];
            assert_eq!(
                newest_claim(&comments, &rawphp(None)),
                Some(Claim::Foreign { comment_id: 5 }),
                "{marker}"
            );
        }
    }

    #[test]
    fn no_claim_comment_is_no_claim() {
        assert_eq!(newest_claim(&[], &rawphp(None)), None);
        let comments = [
            comment(1, Some("rawphp"), "hello\n\n<!-- softfac -->"),
            comment(2, Some("rawphp"), "s\n\n<!-- softfac:status -->"),
        ];
        assert_eq!(newest_claim(&comments, &rawphp(None)), None);
    }

    #[test]
    fn a_claim_the_projects_app_bot_posted_is_found() {
        for author in [APP_BOT, "ORIGINAL-SOLUTIONS-FOUNDRY[bot]"] {
            let comments = [
                foundry_claim(5, "rawphp"),
                runner_claim(6, "rawphp"),
                foundry_claim(7, author),
            ];
            assert_eq!(
                newest_claim(&comments, &rawphp(Some(APP_BOT))),
                ours(),
                "{author}"
            );
            // The newest by either is the claim: here the login's, after the bot's.
            let comments = [foundry_claim(7, author), runner_claim(8, "rawphp")];
            assert_eq!(
                newest_claim(&comments, &rawphp(Some(APP_BOT))),
                Some(Claim::Foreign { comment_id: 8 }),
                "{author}"
            );
        }
    }

    #[test]
    fn a_claim_by_another_app_or_by_the_bot_with_no_app_held_is_no_claim() {
        let comments = [foundry_claim(7, "other-app[bot]")];
        assert_eq!(newest_claim(&comments, &rawphp(Some(APP_BOT))), None);
        let comments = [foundry_claim(7, "original-solutions-foundry")];
        assert_eq!(newest_claim(&comments, &rawphp(Some(APP_BOT))), None);
        let comments = [foundry_claim(7, APP_BOT)];
        assert_eq!(newest_claim(&comments, &rawphp(None)), None);
    }

    mod factory_identity {
        use super::*;

        fn fallen_back() -> FactoryIdentity {
            FactoryIdentity {
                logins: vec!["second".into(), "rawphp".into()],
                bots: Vec::new(),
            }
        }

        #[test]
        fn a_claim_by_an_earlier_login_is_the_newest_claim_after_a_fallback() {
            let comments = [foundry_claim(7, "rawphp")];
            assert_eq!(newest_claim(&comments, &fallen_back()), ours());
            let comments = [foundry_claim(7, "RAWPHP"), runner_claim(8, "second")];
            assert_eq!(
                newest_claim(&comments, &fallen_back()),
                Some(Claim::Foreign { comment_id: 8 })
            );
            let only_second = FactoryIdentity {
                logins: vec!["second".into()],
                bots: Vec::new(),
            };
            assert_eq!(
                newest_claim(&[foundry_claim(7, "rawphp")], &only_second),
                None
            );
        }

        #[test]
        fn a_status_comment_by_an_earlier_login_is_edited_in_place_after_a_fallback() {
            let listing = format!(
                "[{{\"id\":10,\"user\":{{\"login\":\"stranger\"}},\"body\":\"x\\n\\n{STATUS_MARKER}\"}},{{\"id\":12,\"user\":{{\"login\":\"rawphp\"}},\"body\":\"state: triage\\n\\n{STATUS_MARKER}\"}}]"
            );
            let fake = FakeTracker::answering([Answer::ok(listing), Answer::ok("{}")]);
            plain(&fake)
                .upsert_status_comment(REPO, 6.into(), &fallen_back(), "s")
                .unwrap();
            assert_eq!(
                fake.calls(),
                vec![
                    list_comments_call(),
                    patch_call("12", "s\n\n<!-- softfac:status -->"),
                ]
            );
        }
    }

    mod set_issue_label_from_the_board {
        use super::*;

        fn create(name: &str) -> Vec<String> {
            args(&[
                "label",
                "create",
                name,
                "--repo",
                REPO,
                "--color",
                "e99695",
                "--description",
                "d",
            ])
        }

        fn known(names: &[&str]) -> Vec<String> {
            names.iter().map(|name| name.to_string()).collect()
        }

        #[test]
        fn a_missing_label_is_created_and_answered_as_made() {
            let fake = FakeTracker::answering([Answer::ok("")]);
            let made = create_label_if_missing(
                &fake,
                REPO,
                &known(&["bug"]),
                "priority:high",
                "e99695",
                "d",
                str::eq_ignore_ascii_case,
            )
            .unwrap();
            assert!(made);
            assert_eq!(fake.calls(), vec![create("priority:high")]);
        }

        #[test]
        fn a_label_the_repo_has_in_another_case_is_not_created() {
            let fake = FakeTracker::answering([]);
            let made = create_label_if_missing(
                &fake,
                REPO,
                &known(&["Priority:High"]),
                "priority:high",
                "e99695",
                "d",
                str::eq_ignore_ascii_case,
            )
            .unwrap();
            assert!(!made);
            assert!(fake.calls().is_empty());
        }

        #[test]
        fn a_refused_create_of_a_label_another_caller_made_goes_on() {
            let fake = FakeTracker::answering([
                Answer::fail(1, "label with name \"priority:high\" already exists"),
                Answer::ok("[{\"name\":\"Priority:High\"}]"),
            ]);
            let made = create_label_if_missing(
                &fake,
                REPO,
                &known(&[]),
                "priority:high",
                "e99695",
                "d",
                str::eq_ignore_ascii_case,
            )
            .unwrap();
            assert!(!made);
            assert_eq!(fake.calls().len(), 2);
        }

        #[test]
        fn a_refused_create_of_a_label_still_absent_is_the_create_failure() {
            let fake = FakeTracker::answering([
                Answer::fail(1, "HTTP 403: Resource not accessible"),
                Answer::ok("[{\"name\":\"bug\"}]"),
            ]);
            let error = create_label_if_missing(
                &fake,
                REPO,
                &known(&[]),
                "priority:high",
                "e99695",
                "d",
                str::eq_ignore_ascii_case,
            )
            .unwrap_err();
            assert!(is_failed(&error), "{error}");
            assert!(error.to_string().contains("HTTP 403"), "{error}");
        }

        #[test]
        fn a_refused_create_whose_reread_fails_is_the_create_failure() {
            let fake = FakeTracker::answering([
                Answer::fail(1, "HTTP 403: Resource not accessible"),
                Answer::fail(1, "gh: Not Found (HTTP 404)"),
            ]);
            let error = create_label_if_missing(
                &fake,
                REPO,
                &known(&[]),
                "priority:high",
                "e99695",
                "d",
                str::eq_ignore_ascii_case,
            )
            .unwrap_err();
            assert!(error.to_string().contains("HTTP 403"), "{error}");
        }

        #[test]
        fn an_exact_match_does_not_take_a_label_in_another_case_for_the_one_asked() {
            let fake = FakeTracker::answering([
                Answer::fail(1, "label with name \"factory:ready\" already exists"),
                Answer::ok("[{\"name\":\"Factory:Ready\"}]"),
            ]);
            let error = create_label_if_missing(
                &fake,
                REPO,
                &known(&["Factory:Ready"]),
                "factory:ready",
                "e99695",
                "d",
                |known, name| known == name,
            )
            .unwrap_err();
            assert!(error.to_string().contains("already exists"), "{error}");
            assert_eq!(fake.calls().len(), 2);
            assert_eq!(fake.calls()[0][..3], ["label", "create", "factory:ready"]);
        }

        #[test]
        fn ensure_labels_fails_when_the_repo_has_a_factory_label_only_in_another_case() {
            let fake = FakeTracker::answering([
                Answer::ok("[{\"name\":\"Factory:Ready\"}]"),
                Answer::ok(""),
                Answer::fail(1, "label with name \"factory:ready\" already exists"),
                Answer::ok("[{\"name\":\"Factory:Ready\"},{\"name\":\"factory:proposed\"}]"),
            ]);
            for _ in 0..5 {
                fake.then(Answer::ok(""));
            }
            let error = fake.ensure_labels(REPO).unwrap_err();
            assert!(error.to_string().contains("already exists"), "{error}");
            let calls = fake.calls();
            assert_eq!(calls.len(), 9);
            assert_eq!(calls[2][..3], ["label", "create", "factory:ready"]);
            assert_eq!(
                calls[4..]
                    .iter()
                    .map(|call| call[2].as_str())
                    .collect::<Vec<_>>(),
                [
                    "factory:triage",
                    "factory:needs-info",
                    "factory:building",
                    "factory:pr-open",
                    "factory:stuck"
                ]
            );
        }

        #[test]
        fn a_factory_label_in_another_case_is_named_with_the_name_to_give_it() {
            let fake = FakeTracker::answering([
                Answer::ok("[{\"name\":\"Factory:Proposed\"}]"),
                Answer::fail(1, "label with name \"factory:proposed\" already exists"),
                Answer::ok("[{\"name\":\"Factory:Proposed\"}]"),
            ]);
            for _ in 0..6 {
                fake.then(Answer::ok(""));
            }
            let error = fake.ensure_labels(REPO).unwrap_err().to_string();
            assert!(
                error.ends_with("the repo has `Factory:Proposed`; rename it to `factory:proposed`"),
                "{error}"
            );
        }

        #[test]
        fn the_board_labels_are_priority_high_and_postponed_with_their_colours() {
            assert_eq!(
                crate::factory::pass::BOARD_LABELS.map(|(name, color, _)| (name, color)),
                [("priority:high", "e99695"), ("postponed", "bfd4f2")]
            );
        }

        #[test]
        fn adds_an_absent_label() {
            let fake =
                FakeTracker::answering([Answer::ok(labels_reply(&["phase:1"])), Answer::ok("")]);
            fake.set_issue_label(REPO, 6.into(), "priority:high", true)
                .unwrap();
            assert_eq!(
                fake.calls(),
                vec![
                    view_labels_call(),
                    edit_call(&["--add-label", "priority:high"])
                ]
            );
            assert_eq!(fake.label_writes(REPO), 1);
        }

        #[test]
        fn removes_a_present_label_by_the_issues_spelling() {
            let fake = FakeTracker::answering([
                Answer::ok(labels_reply(&["Postponed", "bug"])),
                Answer::ok(""),
            ]);
            fake.set_issue_label(REPO, 6.into(), "postponed", false)
                .unwrap();
            assert_eq!(
                fake.calls(),
                vec![
                    view_labels_call(),
                    edit_call(&["--remove-label", "Postponed"])
                ]
            );
            assert_eq!(fake.label_writes(REPO), 1);
        }

        #[test]
        fn adding_a_present_label_in_another_case_writes_nothing() {
            let fake = FakeTracker::answering([Answer::ok(labels_reply(&["Postponed"]))]);
            fake.set_issue_label(REPO, 6.into(), "postponed", true)
                .unwrap();
            assert_eq!(fake.calls(), vec![view_labels_call()]);
            assert_eq!(fake.label_writes(REPO), 0);
        }

        #[test]
        fn removing_an_absent_label_writes_nothing() {
            let fake = FakeTracker::answering([Answer::ok(labels_reply(&["bug"]))]);
            fake.set_issue_label(REPO, 6.into(), "priority:high", false)
                .unwrap();
            assert_eq!(fake.calls(), vec![view_labels_call()]);
            assert_eq!(fake.label_writes(REPO), 0);
        }

        #[test]
        fn a_failing_edit_is_an_error() {
            let fake = FakeTracker::answering([
                Answer::ok(labels_reply(&[])),
                Answer::fail(1, "HTTP 403"),
            ]);
            let error = fake
                .set_issue_label(REPO, 6.into(), "priority:high", true)
                .unwrap_err();
            assert!(is_failed(&error));
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod finding_a_stop_comment {
    use super::*;

    const OPENER: &str = "Stopped.";

    fn by(id: u64, author: &str, body: &str) -> IssueComment {
        IssueComment {
            id,
            author: Some(author.into()),
            body: body.into(),
            created_at: String::new(),
        }
    }

    fn found(comments: &[IssueComment], above: u64) -> Option<u64> {
        let identity = FactoryIdentity {
            logins: vec!["tom".into()],
            bots: vec!["softfac[bot]".into()],
        };
        newest_opening(own_among(comments, &identity), OPENER, above).map(|own| own.id)
    }

    #[test]
    fn it_is_the_newest_own_marked_comment_that_opens_as_one_above_the_id() {
        let stop = "Stopped. Why.\r\n\r\n<!-- softfac -->\r\n";
        let comments = [
            by(1, "tom", stop),
            by(2, "softfac[bot]", stop),
            by(3, "tom", "Picked up.\n\n<!-- softfac -->"),
            by(4, "tom", "Stopped. No marker."),
            by(5, "tom", "I read: Stopped.\n\n<!-- softfac -->"),
            by(6, "a-stranger", stop),
            by(7, "other[bot]", stop),
        ];

        assert_eq!(found(&comments, 0), Some(2));
        assert_eq!(found(&comments, 1), Some(2));
        assert_eq!(found(&comments, 2), None);
        assert_eq!(found(&comments[..1], 0), Some(1));
        assert_eq!(found(&comments[2..], 0), None);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod as_posted_body_form {
    use super::as_posted_body;

    #[test]
    fn as_posted_body_ends_lines_with_lf_and_trims_the_end_only() {
        assert_eq!(
            as_posted_body("  said\r\nmore \r\n\r\n<!-- m -->\r\n \n"),
            "  said\nmore \n\n<!-- m -->"
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod proposing_a_file {
    use std::sync::Arc;

    use crate::factory::github::{Answer, CodeHost, FakeTracker, Hiding, OtherKind, TrackerError};

    const REPO: &str = "rawphp/softfac";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const BLOB: &str = "89abcdef0123456789abcdef0123456789abcdef";
    const BRANCH: &str = "foundry/config-1765324800";
    const TEXT: &str = "factory:\n  gate: []\n";
    const ENCODED: &str = "ZmFjdG9yeToKICBnYXRlOiBbXQo=";
    const MESSAGE: &str = "chore: update the factory config";

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn read_call() -> Vec<String> {
        args(&[
            "api",
            "repos/rawphp/softfac/contents/.dw/config.yml?ref=0123456789abcdef0123456789abcdef01234567",
        ])
    }

    fn branch_call() -> Vec<String> {
        args(&[
            "api",
            "-X",
            "POST",
            "repos/rawphp/softfac/git/refs",
            "-f",
            "ref=refs/heads/foundry/config-1765324800",
            "-f",
            "sha=0123456789abcdef0123456789abcdef01234567",
        ])
    }

    fn commit_call(content: &str, blob: Option<&str>) -> Vec<String> {
        let mut call = args(&[
            "api",
            "-X",
            "PUT",
            "repos/rawphp/softfac/contents/.dw/config.yml",
            "-f",
            "message=chore: update the factory config",
            "-f",
        ]);
        call.push(format!("content={content}"));
        call.extend(args(&["-f", "branch=foundry/config-1765324800"]));
        if let Some(blob) = blob {
            call.extend(args(&["-f", &format!("sha={blob}")]));
        }
        call
    }

    fn file_reply() -> String {
        format!(
            "{{\"type\":\"file\",\"sha\":\"{BLOB}\",\"size\":3,\"encoding\":\"base64\",\"content\":\"YWJj\"}}"
        )
    }

    fn not_found() -> Answer {
        Answer::fail(1, "gh: Not Found (HTTP 404)\n")
    }

    fn kind_of(error: &TrackerError) -> Option<OtherKind> {
        match error {
            TrackerError::Other { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    #[test]
    fn put_file_replaces_a_file_on_a_new_branch_made_at_the_sha_naming_the_blob_it_replaces() {
        let fake = FakeTracker::new();
        fake.on(read_call(), Answer::ok(file_reply()))
            .on(branch_call(), Answer::ok("{}"))
            .on(commit_call(ENCODED, Some(BLOB)), Answer::ok("{}"));
        fake.put_file(REPO, HEAD, BRANCH, ".dw/config.yml", TEXT, MESSAGE)
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![read_call(), branch_call(), commit_call(ENCODED, Some(BLOB))]
        );
    }

    #[test]
    fn put_file_creates_a_file_the_sha_does_not_hold_without_naming_a_blob() {
        let fake = FakeTracker::new();
        fake.on(read_call(), not_found())
            .on(branch_call(), Answer::ok("{}"))
            .on(commit_call(ENCODED, None), Answer::ok("{}"));
        fake.put_file(REPO, HEAD, BRANCH, ".dw/config.yml", TEXT, MESSAGE)
            .unwrap();
        assert_eq!(
            fake.calls(),
            vec![read_call(), branch_call(), commit_call(ENCODED, None)]
        );
    }

    #[test]
    fn put_file_sends_the_text_as_padded_standard_base64() {
        let fake = FakeTracker::new();
        fake.on(read_call(), not_found())
            .on(branch_call(), Answer::ok("{}"))
            .on(commit_call("76+/eA==", None), Answer::ok("{}"));
        fake.put_file(REPO, HEAD, BRANCH, ".dw/config.yml", "\u{fbff}x", MESSAGE)
            .unwrap();
        assert_eq!(fake.calls()[2], commit_call("76+/eA==", None));
    }

    #[test]
    fn put_file_that_cannot_read_the_file_it_replaces_makes_no_branch() {
        let fake = FakeTracker::answering([Answer::fail(1, "HTTP 422: boom\n")]);
        let error = fake
            .put_file(REPO, HEAD, BRANCH, ".dw/config.yml", TEXT, MESSAGE)
            .unwrap_err();
        assert_eq!(kind_of(&error), Some(OtherKind::Failed), "{error}");
        assert_eq!(fake.calls(), vec![read_call()]);
    }

    #[test]
    fn put_file_whose_branch_is_refused_commits_nothing() {
        let fake = FakeTracker::new();
        fake.on(read_call(), Answer::ok(file_reply())).on(
            branch_call(),
            Answer::fail(1, "Reference already exists (HTTP 422)\n"),
        );
        let error = fake
            .put_file(REPO, HEAD, BRANCH, ".dw/config.yml", TEXT, MESSAGE)
            .unwrap_err();
        assert_eq!(kind_of(&error), Some(OtherKind::Failed), "{error}");
        assert_eq!(fake.calls(), vec![read_call(), branch_call()]);
    }

    #[test]
    fn put_file_whose_commit_fails_answers_the_commit_error_and_calls_nothing_more() {
        let fake = FakeTracker::new();
        fake.on(read_call(), Answer::ok(file_reply()))
            .on(branch_call(), Answer::ok("{}"))
            .on(
                commit_call(ENCODED, Some(BLOB)),
                Answer::fail(1, "sha does not match (HTTP 409)\n"),
            );
        let error = fake
            .put_file(REPO, HEAD, BRANCH, ".dw/config.yml", TEXT, MESSAGE)
            .unwrap_err();
        assert!(error.to_string().contains("sha does not match"), "{error}");
        assert_eq!(
            fake.calls(),
            vec![read_call(), branch_call(), commit_call(ENCODED, Some(BLOB))]
        );
    }

    #[test]
    fn put_file_reads_and_writes_the_same_paths_file_at_reads() {
        let fake = FakeTracker::new();
        let read = args(&[
            "api",
            "repos/rawphp/softfac/contents/docs/a..b.yml?ref=0123456789abcdef0123456789abcdef01234567",
        ]);
        let mut commit = commit_call(ENCODED, None);
        commit[3] = "repos/rawphp/softfac/contents/docs/a..b.yml".to_owned();
        fake.on(read, not_found())
            .on(branch_call(), Answer::ok("{}"))
            .on(commit, Answer::ok("{}"));
        fake.put_file(REPO, HEAD, BRANCH, "docs/a..b.yml", TEXT, MESSAGE)
            .unwrap();
    }

    #[test]
    fn put_file_refuses_a_path_a_sha_or_a_branch_that_could_leave_its_place_before_any_call() {
        let fake = FakeTracker::new();
        for (sha, branch, path) in [
            (HEAD, BRANCH, "../config.yml"),
            (HEAD, BRANCH, ".dw/con fig.yml"),
            ("main", BRANCH, ".dw/config.yml"),
            (HEAD, "foundry/../main", ".dw/config.yml"),
            (HEAD, "-foundry", ".dw/config.yml"),
            (HEAD, "foundry//config", ".dw/config.yml"),
            (HEAD, "foundry/con fig", ".dw/config.yml"),
            (HEAD, "", ".dw/config.yml"),
        ] {
            let error = fake
                .put_file(REPO, sha, branch, path, TEXT, MESSAGE)
                .unwrap_err();
            assert_eq!(
                kind_of(&error),
                Some(OtherKind::InvalidArgument),
                "{sha} {branch} {path}: {error}"
            );
        }
        assert!(fake.calls().is_empty());
    }

    fn pull_call() -> Vec<String> {
        args(&[
            "api",
            "-X",
            "POST",
            "repos/rawphp/softfac/pulls",
            "-f",
            "title=chore: update the factory config",
            "-f",
            "head=foundry/config-1765324800",
            "-f",
            "base=main",
            "-f",
            "body=Proposed\nthrough Foundry.",
        ])
    }

    #[test]
    fn open_pull_request_answers_the_number_and_url_github_gives() {
        let fake = FakeTracker::new();
        fake.on(
            pull_call(),
            Answer::ok(
                "{\"number\":42,\"html_url\":\"https://github.com/rawphp/softfac/pull/42\",\"state\":\"open\"}",
            ),
        );
        let opened = fake
            .open_pull_request(REPO, BRANCH, "main", MESSAGE, "Proposed\nthrough Foundry.")
            .unwrap();
        assert_eq!(
            opened,
            (42, "https://github.com/rawphp/softfac/pull/42".to_owned())
        );
        assert_eq!(fake.calls(), vec![pull_call()]);
    }

    #[test]
    fn open_pull_request_with_an_answer_that_names_no_pull_request_is_a_parse_error() {
        let fake = FakeTracker::answering([Answer::ok("{\"message\":\"ok\"}")]);
        let error = fake
            .open_pull_request(REPO, BRANCH, "main", MESSAGE, "b")
            .unwrap_err();
        assert_eq!(kind_of(&error), Some(OtherKind::Parse), "{error}");
    }

    #[test]
    fn open_pull_request_refuses_a_branch_name_that_is_an_option_before_any_call() {
        let fake = FakeTracker::new();
        for (head, base) in [("-x", "main"), (BRANCH, ""), (BRANCH, "ma in")] {
            let error = fake
                .open_pull_request(REPO, head, base, MESSAGE, "b")
                .unwrap_err();
            assert_eq!(
                kind_of(&error),
                Some(OtherKind::InvalidArgument),
                "{head} {base}: {error}"
            );
        }
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn a_hiding_tracker_puts_a_file_and_opens_a_pull_request_through_the_tracker_it_wraps() {
        let fake = Arc::new(FakeTracker::new());
        fake.on(read_call(), not_found())
            .on(branch_call(), Answer::ok("{}"))
            .on(commit_call(ENCODED, None), Answer::ok("{}"))
            .on(
                pull_call(),
                Answer::ok(
                    "{\"number\":7,\"html_url\":\"https://github.com/rawphp/softfac/pull/7\"}",
                ),
            );
        let hiding = Hiding::new(fake.clone(), Arc::new(|text: &str| text.to_owned()));
        hiding
            .put_file(REPO, HEAD, BRANCH, ".dw/config.yml", TEXT, MESSAGE)
            .unwrap();
        let opened = hiding
            .open_pull_request(REPO, BRANCH, "main", MESSAGE, "Proposed\nthrough Foundry.")
            .unwrap();
        assert_eq!(opened.0, 7);
        assert_eq!(
            fake.calls(),
            vec![
                read_call(),
                branch_call(),
                commit_call(ENCODED, None),
                pull_call()
            ]
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod merge_from_the_board {
    use serde_json::json;

    use crate::factory::github::{Answer, CodeHost, FakeTracker, OtherKind, TrackerError};

    const REPO: &str = "rawphp/softfac";
    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn commits_reply(messages: &[&str]) -> String {
        let rows: Vec<_> = messages
            .iter()
            .map(|message| json!({"sha": SHA, "commit": {"message": message, "author": {"email": "foundry@localhost"}}}))
            .collect();
        serde_json::Value::Array(rows).to_string()
    }

    fn one_commit() -> String {
        commits_reply(&["fix: the merge\n\nCo-authored-by: foundry <foundry@localhost>"])
    }

    fn commits_call() -> Vec<String> {
        args(&[
            "api",
            "repos/rawphp/softfac/pulls/9/commits?per_page=100",
            "--paginate",
        ])
    }

    fn merge_call() -> Vec<String> {
        args(&[
            "pr",
            "merge",
            "9",
            "--repo",
            REPO,
            "--squash",
            "--match-head-commit",
            SHA,
            "--body",
            "* fix: the merge",
        ])
    }

    fn pr_view(state: &str) -> String {
        format!(
            "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"headRefOid\":\"{SHA}\",\"isCrossRepository\":false,\"isDraft\":false,\"mergeable\":\"MERGEABLE\",\"number\":9,\"state\":\"{state}\"}}"
        )
    }

    fn pr_view_call() -> Vec<String> {
        args(&[
            "pr",
            "view",
            "9",
            "--repo",
            REPO,
            "--json",
            "number,isDraft,state,headRefName,isCrossRepository,baseRefName,headRefOid,mergeable,mergeStateStatus,createdAt",
        ])
    }

    mod squash {
        use super::*;
        use crate::factory::github::SquashMerge;

        fn squash_call(message: &str) -> Vec<String> {
            args(&[
                "api",
                "--method",
                "PUT",
                &format!("repos/{REPO}/pulls/9/merge"),
                "-f",
                "merge_method=squash",
                "-f",
                &format!("sha={SHA}"),
                "-f",
                &format!("commit_message={message}"),
            ])
        }

        #[test]
        fn a_squash_merge_is_one_put_pinned_to_the_head_with_a_body_free_of_co_authors() {
            let fake = FakeTracker::answering([
                Answer::ok(commits_reply(&[
                    "first\n\nIssue: #9\n\nCo-authored-by: Foundry worker <foundry@foundry-w3.localdomain>",
                    "second",
                ])),
                Answer::ok(
                    json!({
                        "sha": "6dcb09b5b57875f334f61aebed695e2e4193db5e",
                        "merged": true,
                        "message": "Pull Request successfully merged",
                    })
                    .to_string(),
                ),
            ]);
            let message = fake.squash_message(REPO, 9).unwrap();
            assert_eq!(
                fake.squash_merge(REPO, 9, SHA, &message).unwrap(),
                SquashMerge::Merged {
                    sha: "6dcb09b5b57875f334f61aebed695e2e4193db5e".into()
                }
            );
            assert_eq!(
                fake.calls(),
                vec![
                    commits_call(),
                    squash_call("* first\n\nIssue: #9\n\n* second"),
                ]
            );
        }

        fn answered(answer: Answer) -> Result<SquashMerge, TrackerError> {
            let fake = FakeTracker::answering([answer]);
            let got = fake.squash_merge(REPO, 9, SHA, "* first");
            assert_eq!(fake.calls(), vec![squash_call("* first")]);
            got
        }

        #[test]
        fn a_405_409_or_422_is_a_refusal_with_githubs_words() {
            for (stderr, message) in [
                (
                    "gh: Pull Request is not mergeable (HTTP 405)\n",
                    "Pull Request is not mergeable",
                ),
                (
                    "gh: Head branch was modified. Review and try the merge again. (HTTP 409)\n",
                    "Head branch was modified. Review and try the merge again.",
                ),
                (
                    "gh: Validation Failed (HTTP 422)\nsha is invalid\n",
                    "Validation Failed",
                ),
                ("gh: HTTP 405\n", "HTTP 405"),
            ] {
                assert_eq!(
                    answered(Answer::fail(1, stderr)).unwrap(),
                    SquashMerge::Refused {
                        message: message.into()
                    },
                    "{stderr}"
                );
            }
        }

        #[test]
        fn any_other_failure_is_no_refusal() {
            for answer in [
                Answer::fail(1, "gh: Server Error (HTTP 500)"),
                Answer::fail(1, "gh: the 405 page is gone (HTTP 502)"),
                Answer::fail(1, "gh: Forbidden (HTTP 403)"),
                Answer::fail(1, "gh: Not Found (HTTP 404)"),
                Answer::fail(1, "gh: API rate limit exceeded (HTTP 403)"),
                Answer::TimedOut,
                Answer::fail(1, "gh: Rule violations found\n\nNo merge (HTTP 422)"),
                Answer::ok("not json"),
                Answer::ok(json!({"merged": false, "message": "no"}).to_string()),
                Answer::ok(json!({"merged": true, "sha": "short"}).to_string()),
            ] {
                let said = format!("{answer:?}");
                assert!(answered(answer).is_err(), "{said}");
            }
        }

        #[test]
        fn a_commit_message_that_quotes_a_refusal_is_not_read_as_one() {
            let quoted = "* fix: ` exited with status 1: gh: nope (HTTP 405)\ngh: nope (HTTP 405)";
            let fake = FakeTracker::answering([Answer::fail(1, "gh: Server Error (HTTP 500)")]);
            fake.squash_merge(REPO, 9, SHA, quoted).unwrap_err();
        }

        #[test]
        fn what_is_no_full_commit_id_is_refused_before_any_call() {
            let fake = FakeTracker::answering([]);
            fake.squash_merge(REPO, 9, "0123456", "* first")
                .unwrap_err();
            assert_eq!(fake.calls(), Vec::<Vec<String>>::new());
        }
    }

    #[test]
    fn merge_pull_request_squash_merges_pinned_to_the_commit() {
        let fake = FakeTracker::answering([Answer::ok(one_commit()), Answer::ok("")]);
        fake.merge_pull_request(REPO, 9, SHA, &mut || true).unwrap();
        assert_eq!(fake.calls(), vec![commits_call(), merge_call()]);
    }

    #[test]
    fn merge_pull_request_writes_the_commit_messages_without_co_author_trailers() {
        let fake = FakeTracker::answering([
            Answer::ok(commits_reply(&[
                "first\n\nIssue: #9\n\nCo-authored-by: Foundry worker <foundry@foundry-w3.localdomain>",
                "second\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>",
            ])),
            Answer::ok(""),
        ]);
        fake.merge_pull_request(REPO, 9, SHA, &mut || true).unwrap();
        let calls = fake.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(calls[0], commits_call());
        let merge = &calls[1];
        assert!(!merge.iter().any(|arg| arg == "--subject"), "{merge:?}");
        assert_eq!(
            merge[merge.len() - 2..],
            args(&["--body", "* first\n\nIssue: #9\n\n* second"])[..]
        );
    }

    #[test]
    fn merge_pull_request_asks_whether_it_still_may_after_the_commits_and_sends_nothing_when_it_may_not()
     {
        let fake = FakeTracker::answering([Answer::ok(one_commit())]);
        let mut asked_after = Vec::new();
        let sent = fake.merge_pull_request(REPO, 9, SHA, &mut || {
            asked_after.push(fake.calls());
            false
        });
        assert!(!sent.unwrap());
        assert_eq!(asked_after, [vec![commits_call()]]);
        assert_eq!(fake.calls(), vec![commits_call()]);
    }

    #[test]
    fn merge_pull_request_reads_every_page_of_commits() {
        let pages = format!("{}\n{}", commits_reply(&["one"]), commits_reply(&["two\n"]));
        let fake = FakeTracker::answering([Answer::ok(pages), Answer::ok("")]);
        fake.merge_pull_request(REPO, 9, SHA, &mut || true).unwrap();
        let calls = fake.calls();
        assert_eq!(calls[1].last().map(String::as_str), Some("* one\n\n* two"));
    }

    #[test]
    fn merge_pull_request_whose_commits_cannot_be_read_is_that_error_and_no_merge() {
        let fake = FakeTracker::answering([Answer::fail(1, "HTTP 502: Bad Gateway")]);
        let error = fake
            .merge_pull_request(REPO, 9, SHA, &mut || true)
            .unwrap_err();
        assert!(error.to_string().contains("Bad Gateway"), "{error}");
        assert_eq!(fake.calls(), vec![commits_call()]);

        let garbled = FakeTracker::answering([Answer::ok("not json")]);
        let error = garbled
            .merge_pull_request(REPO, 9, SHA, &mut || true)
            .unwrap_err();
        assert!(
            matches!(
                error,
                TrackerError::Other {
                    kind: OtherKind::Parse,
                    ..
                }
            ),
            "{error}"
        );
        assert_eq!(garbled.calls(), vec![commits_call()]);
    }

    #[test]
    fn merge_pull_request_refuses_what_is_no_full_commit_id_before_any_call() {
        for sha in ["", "0123456", "not-a-commit", "--help"] {
            let fake = FakeTracker::answering([]);
            let error = fake
                .merge_pull_request(REPO, 9, sha, &mut || true)
                .unwrap_err();
            assert!(
                matches!(
                    error,
                    TrackerError::Other {
                        kind: OtherKind::InvalidArgument,
                        ..
                    }
                ),
                "{sha}: {error}"
            );
            assert!(fake.calls().is_empty(), "{sha}");
        }
    }

    #[test]
    fn merge_pull_request_of_a_pull_request_already_merged_is_done() {
        let fake = FakeTracker::answering([
            Answer::ok(one_commit()),
            Answer::fail(1, "X Pull request rawphp/softfac#9 was already merged\n"),
            Answer::ok(pr_view("MERGED")),
        ]);
        fake.merge_pull_request(REPO, 9, SHA, &mut || true).unwrap();
        assert_eq!(
            fake.calls(),
            vec![commits_call(), merge_call(), pr_view_call()]
        );
    }

    #[test]
    fn merge_pull_request_whose_head_moved_is_the_original_error() {
        let moved = "GraphQL: Head branch was modified. Review and try the merge again. (mergePullRequest)\n";
        let fake = FakeTracker::answering([
            Answer::ok(one_commit()),
            Answer::fail(1, moved),
            Answer::ok(pr_view("OPEN")),
        ]);
        let error = fake
            .merge_pull_request(REPO, 9, SHA, &mut || true)
            .unwrap_err();
        assert!(
            error.to_string().contains("Head branch was modified"),
            "{error}"
        );
        assert_eq!(
            fake.calls(),
            vec![commits_call(), merge_call(), pr_view_call()]
        );

        let unread = FakeTracker::answering([
            Answer::ok(one_commit()),
            Answer::fail(1, moved),
            Answer::fail(1, "HTTP 502: Bad Gateway"),
        ]);
        let error = unread
            .merge_pull_request(REPO, 9, SHA, &mut || true)
            .unwrap_err();
        assert!(
            error.to_string().contains("Head branch was modified"),
            "{error}"
        );

        let closed = FakeTracker::answering([
            Answer::ok(one_commit()),
            Answer::fail(1, moved),
            Answer::ok(pr_view("CLOSED")),
        ]);
        assert!(
            closed
                .merge_pull_request(REPO, 9, SHA, &mut || true)
                .is_err()
        );
    }

    #[test]
    fn squash_body_of_250_commits_says_github_lists_no_more() {
        let many: Vec<String> = (1..=250).map(|n| format!("commit {n}")).collect();
        let body = super::squash_body(many.iter().map(String::as_str));
        assert!(body.contains("* commit 250\n\n"), "{body}");
        assert!(body.ends_with(super::TRUNCATED_NOTE), "{body}");

        let fewer: Vec<String> = (1..=249).map(|n| format!("commit {n}")).collect();
        let body = super::squash_body(fewer.iter().map(String::as_str));
        assert!(body.ends_with("* commit 249"), "{body}");
        assert!(!body.contains(super::TRUNCATED_NOTE), "{body}");
    }

    #[test]
    fn merge_pull_request_of_250_commits_merges_with_the_note() {
        let many: Vec<String> = (1..=250).map(|n| format!("commit {n}")).collect();
        let reply = commits_reply(&many.iter().map(String::as_str).collect::<Vec<_>>());
        let fake = FakeTracker::answering([Answer::ok(reply), Answer::ok("")]);
        fake.merge_pull_request(REPO, 9, SHA, &mut || true).unwrap();
        let calls = fake.calls();
        let body = calls[1].last().unwrap();
        assert!(body.ends_with(super::TRUNCATED_NOTE), "{body}");
    }

    #[test]
    fn squash_body_drops_co_author_lines_in_any_case_and_indent_and_trims_trailing_blanks() {
        let messages = [
            "fix: one\r\n\r\n  CO-AUTHORED-BY: a <a@b>\r\nIssue: #1\r\n\r\n",
            "chore: two\n\nco-authored-by:b <b@c>\n   \n",
            "docs: credits co-authored-by: nobody in the subject",
        ];
        assert_eq!(
            super::squash_body(messages),
            "* fix: one\n\nIssue: #1\n\n* chore: two\n\n* docs: credits co-authored-by: nobody in the subject"
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director {
    use super::GhDirector;
    use std::sync::Arc;

    use crate::factory::github::{
        Answer, DirectorPoster, FakeTracker, Hider, IssueComment, MARKER, OtherKind, TrackerError,
    };
    use crate::factory::lifecycle::State;

    const REPO: &str = "rawphp/softfac";
    const TOKEN: &str = "ghp_directorTokenValue0123456789";

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    const FLEET_SECRET: &str = "fleetHeldSecretValue";

    fn fleet_hider() -> Hider {
        Arc::new(|text: &str| text.replace(FLEET_SECRET, "[fleet]"))
    }

    fn director(answers: impl IntoIterator<Item = Answer>) -> GhDirector<FakeTracker> {
        GhDirector::new(
            "foundry-director",
            TOKEN,
            fleet_hider(),
            FakeTracker::answering(answers),
        )
    }

    fn labels_reply(names: &[&str]) -> String {
        let labels: Vec<String> = names
            .iter()
            .map(|name| format!("{{\"name\":\"{name}\"}}"))
            .collect();
        format!("{{\"labels\":[{}]}}", labels.join(","))
    }

    fn view_labels_call() -> Vec<String> {
        args(&["issue", "view", "6", "--repo", REPO, "--json", "labels"])
    }

    #[test]
    fn an_issue_key_with_a_prefix_is_refused_before_any_call() {
        let poster = director([]);
        let issue = "ISS-123".parse().unwrap();
        assert!(poster.post_comment(REPO, issue, "text").is_err());
        assert!(poster.issue_comments(REPO, issue).is_err());
        assert!(
            poster
                .move_label(REPO, issue, State::Building, State::Ready)
                .is_err()
        );
        assert!(poster.gh.calls().is_empty());
    }

    #[test]
    fn a_post_is_one_call_with_the_text_as_given_and_answers_its_url() {
        let poster = director([Answer::ok(
            "https://github.com/rawphp/softfac/issues/6#issuecomment-41\n",
        )]);
        let text = "The answer.\n\n<!-- foundry-director 6-1 -->";
        assert_eq!(
            poster.post_comment(REPO, 6.into(), text).unwrap(),
            "https://github.com/rawphp/softfac/issues/6#issuecomment-41"
        );
        let calls = poster.gh.calls();
        assert_eq!(
            calls,
            vec![args(&[
                "api",
                "repos/rawphp/softfac/issues/6/comments",
                "--method",
                "POST",
                "--raw-field",
                &format!("body={text}"),
                "--jq",
                ".html_url",
            ])]
        );
        assert!(!calls[0].concat().contains(MARKER));
    }

    #[test]
    fn a_pull_request_is_commented_on_and_read_by_its_number() {
        let poster = director([Answer::ok("https://x/12#issuecomment-41"), Answer::ok("[]")]);
        poster.post_pr_comment(REPO, 12, "The ruling.").unwrap();
        assert_eq!(poster.pr_comments(REPO, 12).unwrap(), []);
        let calls = poster.gh.calls();
        assert_eq!(calls.len(), 2);
        for call in calls {
            assert!(
                call.iter()
                    .any(|arg| arg.contains("repos/rawphp/softfac/issues/12/comments"))
            );
        }
    }

    #[test]
    fn a_post_that_answers_no_url_is_an_error() {
        let poster = director([Answer::ok("  \n")]);
        assert!(poster.post_comment(REPO, 6.into(), "x").is_err());
    }

    #[test]
    fn the_comments_are_one_paginated_read_with_id_author_and_text() {
        let poster = director([Answer::ok(
            "[{\"id\":7,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-12-18T10:00:00Z\",\"body\":\"a question\"}]",
        )]);
        assert_eq!(
            poster.issue_comments(REPO, 6.into()).unwrap(),
            vec![IssueComment {
                id: 7,
                author: Some("rawphp".into()),
                body: "a question".into(),
                created_at: "2026-12-18T10:00:00Z".into(),
            }]
        );
        assert_eq!(
            poster.gh.calls(),
            vec![args(&[
                "api",
                "repos/rawphp/softfac/issues/6/comments?per_page=100",
                "--paginate",
            ])]
        );
    }

    #[test]
    fn a_move_reads_the_labels_then_adds_the_one_factory_label_and_removes_the_other_in_one_edit() {
        let poster = director([
            Answer::ok(labels_reply(&["factory:needs-info", "bug"])),
            Answer::ok(""),
        ]);
        poster
            .move_label(REPO, 6.into(), State::NeedsInfo, State::Ready)
            .unwrap();
        assert_eq!(
            poster.gh.calls(),
            vec![
                view_labels_call(),
                args(&[
                    "issue",
                    "edit",
                    "6",
                    "--repo",
                    REPO,
                    "--add-label",
                    "factory:ready",
                    "--remove-label",
                    "factory:needs-info",
                ]),
            ]
        );
    }

    #[test]
    fn a_move_removes_every_other_factory_label_the_issue_carries() {
        let poster = director([
            Answer::ok(labels_reply(&["factory:stuck", "factory:building", "bug"])),
            Answer::ok(""),
        ]);
        poster
            .move_label(REPO, 6.into(), State::Stuck, State::Ready)
            .unwrap();
        assert_eq!(
            poster.gh.calls()[1],
            args(&[
                "issue",
                "edit",
                "6",
                "--repo",
                REPO,
                "--add-label",
                "factory:ready",
                "--remove-label",
                "factory:stuck",
                "--remove-label",
                "factory:building",
            ])
        );
    }

    #[test]
    fn a_move_from_a_label_the_issue_no_longer_carries_writes_nothing_and_says_so() {
        let poster = director([Answer::ok(labels_reply(&["factory:building", "bug"]))]);
        let error = poster
            .move_label(REPO, 6.into(), State::NeedsInfo, State::Ready)
            .unwrap_err();
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::InvalidArgument,
                message: "rawphp/softfac#6 no longer carries factory:needs-info, so its label \
                          was not moved to factory:ready"
                    .into(),
            }
        );
        assert_eq!(poster.gh.calls(), vec![view_labels_call()]);
    }

    #[test]
    fn a_move_to_the_label_it_has_makes_no_call() {
        let poster = director([]);
        poster
            .move_label(REPO, 6.into(), State::Ready, State::Ready)
            .unwrap();
        assert_eq!(poster.gh.calls(), Vec::<Vec<String>>::new());
    }

    #[test]
    fn an_error_holding_the_token_has_it_replaced_on_every_call() {
        let echo = format!("HTTP 401: Bad credentials for {TOKEN}");
        let poster = director([
            Answer::fail(1, echo.clone()),
            Answer::fail(1, echo.clone()),
            Answer::fail(1, echo.clone()),
            Answer::fail(1, format!("HTTP 404: Not Found {TOKEN}")),
        ]);
        let errors: Vec<TrackerError> = vec![
            poster.post_comment(REPO, 6.into(), "x").unwrap_err(),
            poster.issue_comments(REPO, 6.into()).unwrap_err(),
            poster
                .move_label(REPO, 6.into(), State::Stuck, State::Ready)
                .unwrap_err(),
            poster.post_comment(REPO, 6.into(), "x").unwrap_err(),
        ];
        for error in errors {
            let text = format!("{error} {error:?}");
            assert!(!text.contains(TOKEN), "{text}");
            assert!(text.contains("***"), "{text}");
        }
    }

    #[test]
    fn the_answers_hold_no_token() {
        let poster = director([
            Answer::ok(format!("https://x/{TOKEN}")),
            Answer::ok(format!(
                "[{{\"id\":7,\"user\":{{\"login\":\"rawphp\"}},\"body\":\"{TOKEN}\"}}]"
            )),
        ]);
        assert_eq!(
            poster.post_comment(REPO, 6.into(), "x").unwrap(),
            "https://x/***"
        );
        assert_eq!(
            poster.issue_comments(REPO, 6.into()).unwrap()[0].body,
            "***"
        );
    }

    #[test]
    fn a_text_holding_the_token_is_posted_with_it_replaced() {
        let poster = director([Answer::ok("https://x/1")]);
        poster
            .post_comment(REPO, 6.into(), &format!("see {TOKEN} here"))
            .unwrap();
        let calls = poster.gh.calls();
        assert!(
            calls[0].contains(&"body=see *** here".to_string()),
            "{calls:?}"
        );
        assert!(!calls[0].concat().contains(TOKEN), "{calls:?}");
    }

    fn rate_limited_and_refused_errors_hold_no_token(
        stderr: &str,
        is_kind: fn(&TrackerError) -> bool,
    ) {
        let poster = director([
            Answer::fail(1, stderr),
            Answer::fail(1, stderr),
            Answer::fail(1, stderr),
            Answer::ok(labels_reply(&["factory:stuck"])),
            Answer::fail(1, stderr),
        ]);
        let errors: Vec<TrackerError> = vec![
            poster.post_comment(REPO, 6.into(), "x").unwrap_err(),
            poster.issue_comments(REPO, 6.into()).unwrap_err(),
            poster
                .move_label(REPO, 6.into(), State::Stuck, State::Ready)
                .unwrap_err(),
            poster
                .move_label(REPO, 6.into(), State::Stuck, State::Ready)
                .unwrap_err(),
        ];
        for error in errors {
            assert!(is_kind(&error), "{error:?}");
            let text = format!("{error} {error:?}");
            assert!(!text.contains(TOKEN), "{text}");
            assert!(text.contains("***"), "{text}");
        }
    }

    #[test]
    fn a_rate_limit_that_echoes_the_token_has_it_replaced_on_every_call() {
        rate_limited_and_refused_errors_hold_no_token(
            &format!("API rate limit exceeded for {TOKEN}"),
            |error| matches!(error, TrackerError::RateLimited { .. }),
        );
    }

    #[test]
    fn a_refusal_that_echoes_the_token_has_it_replaced_on_every_call() {
        rate_limited_and_refused_errors_hold_no_token(
            &format!("HTTP 422: Validation Failed {TOKEN}"),
            |error| {
                matches!(
                    error,
                    TrackerError::Other {
                        kind: OtherKind::Failed,
                        ..
                    }
                )
            },
        );
    }

    #[test]
    fn a_text_holding_a_secret_the_fleet_holds_is_posted_hidden_as_every_comment_is() {
        let poster = director([Answer::ok("https://x/1")]);
        let word = "abcd1234efgh5678ijkl9012mnop";
        poster
            .post_comment(
                REPO,
                6.into(),
                &format!("see {FLEET_SECRET}, https://user:pass@example.com/x and {word}"),
            )
            .unwrap();
        let body = poster.gh.calls()[0][5].clone();
        assert!(
            body.starts_with("body=see [fleet], https://***@example.com/x and "),
            "{body}"
        );
        assert!(!body.contains(FLEET_SECRET), "{body}");
        assert!(!body.contains("user:pass"), "{body}");
        assert!(!body.contains(word), "{body}");
    }

    #[test]
    fn an_answer_or_error_holding_a_secret_the_fleet_holds_has_it_hidden() {
        let poster = director([
            Answer::ok(format!("https://x/{FLEET_SECRET}")),
            Answer::ok(format!(
                "[{{\"id\":7,\"user\":{{\"login\":\"rawphp\"}},\"body\":\"{FLEET_SECRET}\"}}]"
            )),
            Answer::fail(1, format!("HTTP 422: Validation Failed {FLEET_SECRET}")),
        ]);
        assert_eq!(
            poster.post_comment(REPO, 6.into(), "x").unwrap(),
            "https://x/[fleet]"
        );
        assert_eq!(
            poster.issue_comments(REPO, 6.into()).unwrap()[0].body,
            "[fleet]"
        );
        let error = poster
            .move_label(REPO, 6.into(), State::Stuck, State::Ready)
            .unwrap_err();
        let text = format!("{error} {error:?}");
        assert!(!text.contains(FLEET_SECRET), "{text}");
    }

    fn unreadable(answers: impl IntoIterator<Item = Answer>) -> GhDirector<FakeTracker> {
        GhDirector::new(
            "foundry-director",
            TOKEN,
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
            FakeTracker::answering(answers),
        )
    }

    fn a_later(result: Result<impl std::fmt::Debug, TrackerError>) {
        match result {
            Err(TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message,
            }) => assert!(message.contains("secret store"), "{message}"),
            other => panic!("expected a later, got {other:?}"),
        }
    }

    #[test]
    fn a_post_while_the_secret_store_cannot_be_read_posts_nothing_and_is_a_later() {
        let poster = unreadable([Answer::ok(
            "https://github.com/rawphp/softfac/issues/6#issuecomment-41",
        )]);
        a_later(poster.post_comment(REPO, 6.into(), "The answer."));
        assert!(poster.gh.calls().is_empty());
    }

    #[test]
    fn comments_read_while_the_secret_store_cannot_be_read_are_a_later_not_placeholders() {
        let poster = unreadable([Answer::ok(
            "[{\"id\":7,\"user\":{\"login\":\"rawphp\"},\"created_at\":\"2026-12-18T10:00:00Z\",\"body\":\"a question\"}]",
        )]);
        a_later(poster.issue_comments(REPO, 6.into()));
    }

    #[test]
    fn its_debug_form_names_the_login_and_not_the_token() {
        let shown = format!("{:?}", director([]));
        assert!(shown.contains("foundry-director"), "{shown}");
        assert!(!shown.contains(TOKEN), "{shown}");
        assert_eq!(director([]).login(), "foundry-director");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod council {
    use std::sync::Arc;

    use super::GhCouncil;
    use crate::factory::github::{
        Answer, CouncilPoster, FakeTracker, Hider, OtherKind, Poster, TrackerError,
    };

    const REPO: &str = "rawphp/softfac";
    const LOGIN: &str = "softfac-app[bot]";
    const TOKEN: &str = "ghs_councilTokenValue0123456789";
    const MARKER: &str = "<!-- foundry-council 8-1 r1 0123456789abcdef0123456789abcdef01234567 -->";

    fn council(answers: impl IntoIterator<Item = Answer>) -> GhCouncil<FakeTracker> {
        let hider: Hider = Arc::new(|text: &str| text.replace("fleetHeldSecretValue", "[fleet]"));
        GhCouncil::new(
            Poster {
                login: LOGIN.into(),
                token: TOKEN.into(),
            },
            hider,
            FakeTracker::answering(answers),
        )
    }

    #[test]
    fn a_post_ends_with_the_whole_marker_hides_every_secret_and_answers_the_comments_id() {
        let poster = council([Answer::ok("4412\n")]);
        assert_eq!(poster.login(), LOGIN);
        let text = format!("found {TOKEN} and fleetHeldSecretValue\n");
        assert_eq!(poster.post(REPO, 12, &text, MARKER), Ok(4412));
        assert_eq!(
            poster.0.gh.calls(),
            [[
                "api",
                "repos/rawphp/softfac/issues/12/comments",
                "--method",
                "POST",
                "--raw-field",
                &format!("body=found *** and [fleet]\n\n{MARKER}"),
                "--jq",
                ".id",
            ]
            .map(str::to_owned)]
        );
    }

    #[test]
    fn an_answer_with_no_id_is_an_error_and_so_is_a_secret_store_that_cannot_be_read() {
        assert!(matches!(
            council([Answer::ok("")]).post(REPO, 12, "x", MARKER),
            Err(TrackerError::Other {
                kind: OtherKind::Parse,
                ..
            })
        ));
        let blind = GhCouncil::new(
            Poster {
                login: LOGIN.into(),
                token: TOKEN.into(),
            },
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
            FakeTracker::new(),
        );
        blind.post(REPO, 12, "x", MARKER).unwrap_err();
        assert!(blind.0.gh.calls().is_empty());
    }

    #[test]
    fn the_token_is_in_no_error_and_no_debug_text() {
        let poster = council([Answer::fail(1, format!("bad {TOKEN}"))]);
        let error = poster.post(REPO, 12, "x", MARKER).unwrap_err();
        for shown in [
            error.to_string(),
            format!("{error:?}"),
            format!("{poster:?}"),
        ] {
            assert!(!shown.contains(TOKEN), "{shown}");
        }
    }

    #[test]
    fn only_the_posters_own_comment_that_ends_with_the_marker_is_the_record() {
        let row = |id: u64, login: &str, body: String| {
            serde_json::json!({"id": id, "user": {"login": login, "type": "Bot"},
                "created_at": "2026-10-04T10:00:00Z", "body": body})
        };
        let quoted = format!("{MARKER}\n\nwhat is this?");
        let rows = serde_json::Value::Array(vec![
            row(1, "mallory", format!("x\n\n{MARKER}")),
            row(2, LOGIN, quoted),
            row(3, LOGIN, format!("x\r\n\r\n{MARKER}\n")),
            row(4, LOGIN, format!("x\n\n{MARKER}")),
        ])
        .to_string();
        assert_eq!(
            council([Answer::ok(rows)]).marked(REPO, 12, MARKER),
            Ok(Some(3))
        );
        assert_eq!(
            council([Answer::ok("[]")]).marked(REPO, 12, MARKER),
            Ok(None)
        );
        council([Answer::fail(1, "no")])
            .marked(REPO, 12, MARKER)
            .unwrap_err();
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod merge_queue {
    use super::super::fake::FakeTracker;
    use super::super::gh::Answer;
    use super::*;

    const REPO: &str = "rawphp/softfac";
    const BUILD: &str = "foundry-queue-build/2256-1";
    const QUEUE: &str = "foundry-queue/2256-1";

    fn scripted(answers: impl IntoIterator<Item = Answer>) -> FakeTracker {
        FakeTracker::answering(answers)
    }

    fn refused(said: &str) -> Answer {
        Answer::fail(1, format!("gh: {said}\n"))
    }

    fn is_invalid<T: std::fmt::Debug>(answer: Result<T, TrackerError>) -> bool {
        matches!(
            answer,
            Err(TrackerError::Other {
                kind: OtherKind::InvalidArgument,
                ..
            })
        )
    }

    #[test]
    fn a_ref_is_deleted_with_one_exact_call() {
        let gh = scripted([Answer::ok("")]);
        assert_eq!(gh.delete_queue_ref(REPO, BUILD), Ok(QueueRefGone::Deleted));
        assert_eq!(
            gh.calls(),
            [[
                "api",
                "-X",
                "DELETE",
                "repos/rawphp/softfac/git/refs/heads/foundry-queue-build/2256-1",
            ]]
        );
    }

    #[test]
    fn a_ref_already_gone_is_told_from_one_github_will_not_delete() {
        for (said, answer) in [
            ("Reference does not exist (HTTP 422)", QueueRefGone::Missing),
            (
                "Repository rule violations found (HTTP 422)",
                QueueRefGone::Refused {
                    message: "Repository rule violations found".into(),
                },
            ),
        ] {
            let gh = scripted([refused(said)]);
            assert_eq!(gh.delete_queue_ref(REPO, BUILD), Ok(answer), "{said}");
        }
    }

    #[test]
    fn a_refusal_keeps_the_words_of_every_line_up_to_its_status_and_none_after() {
        for (said, message) in [
            (
                "Repository rule violations found\n\nCannot create ref (HTTP 422)\nref is invalid (HTTP 500)",
                "Repository rule violations found Cannot create ref",
            ),
            ("HTTP 403", "HTTP 403"),
        ] {
            assert_eq!(
                scripted([refused(said)]).delete_queue_ref(REPO, QUEUE),
                Ok(QueueRefGone::Refused {
                    message: message.into()
                }),
                "{said}"
            );
        }
    }

    #[test]
    fn only_a_queue_branch_is_ever_named_in_a_ref_call() {
        for branch in [
            "main",
            "fac/2256-1",
            "foundry-queue",
            "foundry-queue/",
            "foundry-queue-build/",
            "foundry-queue-other/2256-1",
            "Foundry-queue/2256-1",
            "refs/heads/foundry-queue/2256-1",
            "/foundry-queue/2256-1",
            "foundry-queue/../main",
            "foundry-queue/..",
            "foundry-queue/a/b",
            "foundry-queue/a b",
            "foundry-queue/a%2F..",
            "foundry-queue/a?x=1",
            "foundry-queue/a#b",
            "foundry-queue/a\nb",
            "",
        ] {
            let gh = scripted([]);
            assert!(is_invalid(gh.delete_queue_ref(REPO, branch)), "{branch}");
            assert_eq!(gh.calls(), Vec::<Vec<String>>::new(), "{branch}");
        }
    }

    const LABELS: &str = "repos/rawphp/softfac/issues/12/labels";

    #[test]
    fn a_pull_request_label_is_made_when_the_repo_lacks_it_in_any_case() {
        let make = |answers: Vec<Answer>| {
            let gh = scripted(answers);
            let known = gh.pull_label_names(REPO).unwrap();
            let made =
                create_pull_label_if_missing(&gh, REPO, &known, "queue:out", "ededed", "Left out");
            (made, gh.calls())
        };
        let (made, calls) = make(vec![Answer::ok(r#"[{"name":"Queue:Out"}]"#)]);
        assert!(!made.unwrap());
        assert_eq!(calls.len(), 1);

        let (made, calls) = make(vec![Answer::ok(r#"[{"name":"bug"}]"#), Answer::ok("")]);
        assert!(made.unwrap());
        assert_eq!(
            calls[1],
            [
                "label",
                "create",
                "queue:out",
                "--repo",
                REPO,
                "--color",
                "ededed",
                "--description",
                "Left out"
            ]
        );

        let refused = || Answer::fail(1, "HTTP 422: Validation Failed");
        let (made, _) = make(vec![
            Answer::ok("[]"),
            refused(),
            Answer::ok(r#"[{"name":"queue:out"}]"#),
        ]);
        assert!(!made.unwrap(), "another caller made it first");
        let (made, _) = make(vec![Answer::ok("[]"), refused(), Answer::ok("[]")]);
        assert!(made.is_err());
    }

    #[test]
    fn a_label_is_added_to_a_pull_request_only_when_it_lacks_it() {
        let gh = scripted([Answer::ok(r#"["bug"]"#), Answer::ok("[]")]);
        gh.set_pull_label(REPO, 12, "queue:out", true).unwrap();
        assert_eq!(
            gh.calls()[1..],
            [["api", "-X", "POST", LABELS, "-f", "labels[]=queue:out"]]
        );
        let gh = scripted([Answer::ok(r#"["Queue:Out"]"#)]);
        gh.set_pull_label(REPO, 12, "queue:out", true).unwrap();
        assert_eq!(gh.calls().len(), 1);
    }

    #[test]
    fn a_label_is_removed_by_the_name_the_pull_request_holds_and_only_when_it_has_it() {
        let gh = scripted([Answer::ok(r#"["bug","Queue:Out now/é"]"#), Answer::ok("[]")]);
        gh.set_pull_label(REPO, 12, "queue:out now/é", false)
            .unwrap();
        assert_eq!(
            gh.calls()[1..],
            [[
                "api",
                "-X",
                "DELETE",
                &format!("{LABELS}/Queue%3AOut%20now%2F%C3%A9")
            ]]
        );
        let gh = scripted([Answer::ok(r#"["bug"]"#)]);
        gh.set_pull_label(REPO, 12, "queue:out", false).unwrap();
        assert_eq!(gh.calls().len(), 1);
    }

    #[test]
    fn a_label_taken_off_meanwhile_is_off_and_a_missing_pull_request_is_an_error() {
        let held = || Answer::ok(r#"["queue:out"]"#);
        scripted([held(), refused("Label does not exist (HTTP 404)")])
            .set_pull_label(REPO, 12, "queue:out", false)
            .unwrap();
        scripted([held(), refused("Not Found (HTTP 404)")])
            .set_pull_label(REPO, 12, "queue:out", false)
            .unwrap_err();
        scripted([Answer::ok("[]"), refused("Label does not exist (HTTP 404)")])
            .set_pull_label(REPO, 12, "queue:out", true)
            .unwrap_err();
    }

    #[test]
    fn a_blank_label_is_refused_before_any_call() {
        for on in [true, false] {
            let gh = scripted([]);
            assert!(is_invalid(gh.set_pull_label(REPO, 12, " ", on)));
            assert_eq!(gh.calls(), Vec::<Vec<String>>::new());
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod pull_request_runs {
    use super::super::fake::FakeTracker;
    use super::super::gh::Answer;
    use super::*;

    const REPO: &str = "rawphp/softfac";
    const SHA: &str = "4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead";
    const CHECK: u64 = 70;
    const DOCS: u64 = 71;

    #[derive(Clone, Copy)]
    struct Run {
        id: u64,
        workflow: u64,
        status: &'static str,
        conclusion: Option<&'static str>,
        same_repo: bool,
    }

    fn going(id: u64, workflow: u64, status: &'static str) -> Run {
        Run {
            id,
            workflow,
            status,
            conclusion: None,
            same_repo: true,
        }
    }

    fn ended(id: u64, workflow: u64, conclusion: &'static str) -> Run {
        Run {
            conclusion: Some(conclusion),
            ..going(id, workflow, "completed")
        }
    }

    fn of_a_fork(run: Run) -> Run {
        Run {
            same_repo: false,
            ..run
        }
    }

    fn page(runs: &[Run]) -> String {
        serde_json::Value::Array(
            runs.iter()
                .map(|run| {
                    serde_json::json!({"id": run.id, "workflow_id": run.workflow,
                        "status": run.status, "conclusion": run.conclusion,
                        "same_repo": run.same_repo})
                })
                .collect(),
        )
        .to_string()
    }

    fn hub(runs: &[Run], posts: impl IntoIterator<Item = Answer>) -> FakeTracker {
        FakeTracker::answering(std::iter::once(Answer::ok(page(runs))).chain(posts))
    }

    fn refused(said: &str) -> Answer {
        Answer::fail(1, format!("gh: {said}\n"))
    }

    fn unanswered() -> Answer {
        Answer::fail(1, "error connecting to api.github.com\n")
    }

    fn posted(gh: &FakeTracker) -> Vec<String> {
        gh.calls()[1..]
            .iter()
            .map(|call| {
                assert_eq!(call[..3], ["api", "-X", "POST"]);
                assert_eq!(call.len(), 4);
                call[3]
                    .strip_prefix("repos/rawphp/softfac/actions/runs/")
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    fn failed_kind(error: &TrackerError) -> OtherKind {
        match error {
            TrackerError::Other { kind, .. } => *kind,
            other => panic!("{other:?}"),
        }
    }

    type Call = fn(&FakeTracker, &str, &str) -> Result<usize, TrackerError>;
    const BOTH: [Call; 2] = [
        |gh, repo, sha| gh.cancel_pull_runs(repo, sha),
        |gh, repo, sha| gh.rerun_cancelled_pull_runs(repo, sha),
    ];

    #[test]
    fn both_list_the_pull_request_runs_of_the_commit_and_post_nothing_when_there_are_none() {
        for call in BOTH {
            let gh = hub(&[], []);
            assert_eq!(call(&gh, REPO, SHA), Ok(0));
            assert_eq!(
                gh.calls(),
                [[
                    "api",
                    &format!(
                        "repos/{REPO}/actions/runs?head_sha={SHA}&event=pull_request&per_page=100"
                    ),
                    "--paginate",
                    "--jq",
                    "[.workflow_runs[] | {id, workflow_id, status, conclusion, same_repo: \
                     (.head_repository.full_name == .repository.full_name)}]",
                ]]
            );
        }
    }

    #[test]
    fn an_invalid_repo_or_commit_id_is_refused_before_any_call() {
        let long = "4ead".repeat(16);
        let not_hex = "z".repeat(40);
        let repos = ["", "softfac", "rawphp/soft/fac", "rawphp/softfac?x=1"].map(|r| (r, SHA));
        let shas = ["", "main", "4ead4ead", &not_hex, &long].map(|sha| (REPO, sha));
        for call in BOTH {
            for (repo, sha) in repos.into_iter().chain(shas) {
                let gh = FakeTracker::answering([]);
                let error = call(&gh, repo, sha).unwrap_err();
                assert_eq!(
                    failed_kind(&error),
                    OtherKind::InvalidArgument,
                    "{repo} {sha}"
                );
                assert_eq!(gh.calls(), Vec::<Vec<String>>::new(), "{repo} {sha}");
            }
        }
    }

    #[test]
    fn a_listing_that_fails_is_the_error_and_nothing_is_posted() {
        for call in BOTH {
            let gh = FakeTracker::answering([refused("Server Error (HTTP 502)")]);
            call(&gh, REPO, SHA).unwrap_err();
            assert_eq!(gh.calls().len(), 1);
        }
    }

    mod cancel_pull_runs {
        use super::*;

        #[test]
        fn every_run_not_completed_is_cancelled_and_counted() {
            let statuses = ["queued", "in_progress", "requested", "waiting", "pending"];
            let mut runs: Vec<Run> = (1..).zip(statuses).map(|(k, s)| going(k, k, s)).collect();
            runs.push(ended(6, 6, "success"));
            let gh = hub(&runs, (0..5).map(|_| Answer::ok("{}")));
            assert_eq!(gh.cancel_pull_runs(REPO, SHA), Ok(5));
            assert_eq!(
                posted(&gh),
                ["1/cancel", "2/cancel", "3/cancel", "4/cancel", "5/cancel"]
            );
        }

        #[test]
        fn a_run_of_a_fork_is_left_alone() {
            let gh = hub(
                &[
                    of_a_fork(going(1, CHECK, "queued")),
                    going(2, CHECK, "queued"),
                ],
                [Answer::ok("{}")],
            );
            assert_eq!(gh.cancel_pull_runs(REPO, SHA), Ok(1));
            assert_eq!(posted(&gh), ["2/cancel"]);
        }

        #[test]
        fn the_runs_of_every_page_are_cancelled() {
            let pages = [going(1, CHECK, "queued"), going(2, DOCS, "queued")]
                .map(|run| page(&[run]))
                .concat();
            let gh =
                FakeTracker::answering([Answer::ok(pages), Answer::ok("{}"), Answer::ok("{}")]);
            assert_eq!(gh.cancel_pull_runs(REPO, SHA), Ok(2));
            assert_eq!(posted(&gh), ["1/cancel", "2/cancel"]);
        }

        #[test]
        fn a_run_that_finished_meanwhile_is_not_an_error_and_is_not_counted() {
            let gh = hub(
                &[going(1, CHECK, "queued"), going(2, DOCS, "queued")],
                [
                    refused("Cannot cancel a workflow run that is completed. (HTTP 409)"),
                    Answer::ok("{}"),
                ],
            );
            assert_eq!(gh.cancel_pull_runs(REPO, SHA), Ok(1));
            assert_eq!(posted(&gh), ["1/cancel", "2/cancel"]);
        }

        #[test]
        fn another_error_is_returned_after_the_remaining_cancels() {
            let gh = hub(
                &[
                    going(1, CHECK, "queued"),
                    going(2, DOCS, "queued"),
                    going(3, 72, "queued"),
                ],
                [
                    refused("Resource not accessible by integration (HTTP 403)"),
                    refused("Not Found (HTTP 404)"),
                    Answer::ok("{}"),
                ],
            );
            let error = gh.cancel_pull_runs(REPO, SHA).unwrap_err();
            assert!(error.to_string().contains("HTTP 403"), "{error}");
            assert_eq!(posted(&gh), ["1/cancel", "2/cancel", "3/cancel"]);
        }
    }

    mod cancel_queue_runs {
        use super::*;

        const BRANCH: &str = "foundry-queue/12-1";

        #[test]
        fn the_push_runs_of_the_branch_are_listed_and_nothing_is_posted_when_there_are_none() {
            let gh = hub(&[], []);
            assert_eq!(gh.cancel_queue_runs(REPO, BRANCH), Ok(0));
            assert_eq!(
                gh.calls(),
                [[
                    "api",
                    "repos/rawphp/softfac/actions/runs?branch=foundry-queue/12-1&event=push\
                     &per_page=100",
                    "--paginate",
                    "--jq",
                    "[.workflow_runs[] | {id, workflow_id, status, conclusion, same_repo: \
                     (.head_repository.full_name == .repository.full_name)}]",
                ]]
            );
        }

        #[test]
        fn every_run_not_completed_is_cancelled_and_counted() {
            let statuses = ["queued", "in_progress", "requested", "waiting", "pending"];
            let mut runs: Vec<Run> = (1..).zip(statuses).map(|(k, s)| going(k, k, s)).collect();
            runs.push(ended(6, 6, "success"));
            runs.push(ended(7, 7, "failure"));
            let gh = hub(&runs, (0..5).map(|_| Answer::ok("{}")));
            assert_eq!(gh.cancel_queue_runs(REPO, BRANCH), Ok(5));
            assert_eq!(
                posted(&gh),
                ["1/cancel", "2/cancel", "3/cancel", "4/cancel", "5/cancel"]
            );
        }

        #[test]
        fn the_runs_of_every_page_are_cancelled() {
            let pages = [going(1, CHECK, "queued"), going(2, DOCS, "queued")]
                .map(|run| page(&[run]))
                .concat();
            let gh =
                FakeTracker::answering([Answer::ok(pages), Answer::ok("{}"), Answer::ok("{}")]);
            assert_eq!(gh.cancel_queue_runs(REPO, BRANCH), Ok(2));
            assert_eq!(posted(&gh), ["1/cancel", "2/cancel"]);
        }

        #[test]
        fn a_branch_that_is_not_a_candidates_is_left_without_a_call() {
            for branch in [
                "foundry-queue-build/12-1",
                "foundry-queue-build/12-1-tip",
                "foundry-queue",
                "main",
                "refs/heads/foundry-queue/12-1",
                "",
            ] {
                let gh = FakeTracker::answering([]);
                assert_eq!(gh.cancel_queue_runs(REPO, branch), Ok(0), "{branch}");
                assert_eq!(gh.calls(), Vec::<Vec<String>>::new(), "{branch}");
            }
        }

        #[test]
        fn an_invalid_repo_or_candidate_name_is_refused_before_any_call() {
            let repos = ["", "softfac", "rawphp/softfac?x=1"].map(|repo| (repo, BRANCH));
            let branches = [
                "foundry-queue/",
                "foundry-queue/a/b",
                "foundry-queue/12-1&event=pull_request",
            ]
            .map(|branch| (REPO, branch));
            for (repo, branch) in repos.into_iter().chain(branches) {
                let gh = FakeTracker::answering([]);
                let error = gh.cancel_queue_runs(repo, branch).unwrap_err();
                assert_eq!(
                    failed_kind(&error),
                    OtherKind::InvalidArgument,
                    "{repo} {branch}"
                );
                assert_eq!(gh.calls(), Vec::<Vec<String>>::new(), "{repo} {branch}");
            }
        }

        #[test]
        fn a_listing_that_fails_is_the_error_and_nothing_is_posted() {
            let gh = FakeTracker::answering([refused("Server Error (HTTP 502)")]);
            gh.cancel_queue_runs(REPO, BRANCH).unwrap_err();
            assert_eq!(gh.calls().len(), 1);
        }

        #[test]
        fn a_run_that_finished_meanwhile_is_not_an_error_and_is_not_counted() {
            let gh = hub(
                &[going(1, CHECK, "queued"), going(2, DOCS, "queued")],
                [
                    refused("Cannot cancel a workflow run that is completed. (HTTP 409)"),
                    Answer::ok("{}"),
                ],
            );
            assert_eq!(gh.cancel_queue_runs(REPO, BRANCH), Ok(1));
            assert_eq!(posted(&gh), ["1/cancel", "2/cancel"]);
        }

        #[test]
        fn another_error_is_returned_after_the_remaining_cancels() {
            let gh = hub(
                &[
                    going(1, CHECK, "queued"),
                    going(2, DOCS, "queued"),
                    going(3, 72, "queued"),
                ],
                [
                    refused("Resource not accessible by integration (HTTP 403)"),
                    refused("Not Found (HTTP 404)"),
                    Answer::ok("{}"),
                ],
            );
            let error = gh.cancel_queue_runs(REPO, BRANCH).unwrap_err();
            assert!(error.to_string().contains("HTTP 403"), "{error}");
            assert_eq!(posted(&gh), ["1/cancel", "2/cancel", "3/cancel"]);
        }
    }

    mod rerun_cancelled_pull_runs {
        use super::*;

        #[test]
        fn the_newest_run_of_each_workflow_is_rerun_when_it_was_cancelled() {
            let gh = hub(
                &[
                    ended(4, CHECK, "cancelled"),
                    ended(2, CHECK, "success"),
                    ended(3, DOCS, "cancelled"),
                ],
                [Answer::ok("{}"), Answer::ok("{}")],
            );
            assert_eq!(gh.rerun_cancelled_pull_runs(REPO, SHA), Ok(2));
            let mut posts = posted(&gh);
            posts.sort();
            assert_eq!(posts, ["3/rerun", "4/rerun"]);
        }

        #[test]
        fn an_older_cancelled_run_with_a_newer_run_is_left_alone_in_any_order() {
            for newer in [
                going(9, CHECK, "in_progress"),
                going(9, CHECK, "queued"),
                ended(9, CHECK, "success"),
                ended(9, CHECK, "failure"),
            ] {
                let older = ended(8, CHECK, "cancelled");
                for runs in [[older, newer], [newer, older]] {
                    let gh = hub(&runs, []);
                    assert_eq!(gh.rerun_cancelled_pull_runs(REPO, SHA), Ok(0));
                    assert_eq!(gh.calls().len(), 1);
                }
            }
        }

        #[test]
        fn a_newest_run_that_ended_any_other_way_is_left_alone() {
            for conclusion in ["success", "failure", "timed_out", "skipped", "neutral"] {
                let gh = hub(&[ended(8, CHECK, conclusion)], []);
                assert_eq!(gh.rerun_cancelled_pull_runs(REPO, SHA), Ok(0));
                assert_eq!(gh.calls().len(), 1, "{conclusion}");
            }
        }

        #[test]
        fn a_run_still_going_is_not_rerun_whatever_conclusion_it_shows() {
            let run = Run {
                status: "in_progress",
                ..ended(8, CHECK, "cancelled")
            };
            let gh = hub(&[run], []);
            assert_eq!(gh.rerun_cancelled_pull_runs(REPO, SHA), Ok(0));
            assert_eq!(gh.calls().len(), 1);
        }

        #[test]
        fn a_run_of_a_fork_is_neither_rerun_nor_the_newest() {
            let gh = hub(
                &[
                    of_a_fork(ended(9, CHECK, "cancelled")),
                    ended(8, CHECK, "cancelled"),
                    of_a_fork(ended(7, DOCS, "cancelled")),
                ],
                [Answer::ok("{}")],
            );
            assert_eq!(gh.rerun_cancelled_pull_runs(REPO, SHA), Ok(1));
            assert_eq!(posted(&gh), ["8/rerun"]);
        }

        #[test]
        fn a_refusal_is_returned_after_the_remaining_reruns() {
            let gh = hub(
                &[ended(1, CHECK, "cancelled"), ended(2, DOCS, "cancelled")],
                [refused("Forbidden (HTTP 403)"), Answer::ok("{}")],
            );
            let error = gh.rerun_cancelled_pull_runs(REPO, SHA).unwrap_err();
            assert!(error.to_string().contains("HTTP 403"), "{error}");
            assert_eq!(gh.calls().len(), 3);
        }

        #[test]
        fn a_rerun_github_never_answered_is_the_error_even_after_a_refusal() {
            for answers in [
                [refused("Forbidden (HTTP 403)"), unanswered()],
                [unanswered(), refused("Forbidden (HTTP 403)")],
            ] {
                let gh = hub(
                    &[ended(1, CHECK, "cancelled"), ended(2, DOCS, "cancelled")],
                    answers,
                );
                let error = gh.rerun_cancelled_pull_runs(REPO, SHA).unwrap_err();
                assert_eq!(failed_kind(&error), OtherKind::NoAnswer);
                assert_eq!(gh.calls().len(), 3);
            }
        }
    }
    mod rerun_failed_jobs {
        use super::*;

        fn found(failed: &[u64], going: &[u64]) -> FailedRuns {
            FailedRuns {
                failed: failed.to_vec(),
                going: going.to_vec(),
            }
        }

        #[test]
        fn only_the_newest_run_of_each_workflow_counts_and_only_when_it_failed() {
            for conclusion in ["failure", "timed_out", "cancelled"] {
                let gh = hub(
                    &[
                        ended(4, CHECK, conclusion),
                        ended(2, CHECK, "failure"),
                        ended(3, DOCS, "success"),
                        ended(1, DOCS, "failure"),
                    ],
                    [],
                );
                assert_eq!(gh.failed_pull_runs(REPO, SHA), Ok(found(&[4], &[])));
                assert_eq!(gh.calls().len(), 1, "{conclusion}");
            }
        }

        #[test]
        fn a_run_that_has_not_completed_is_going_whatever_conclusion_it_shows() {
            let run = Run {
                status: "in_progress",
                ..ended(8, CHECK, "failure")
            };
            let gh = hub(
                &[run, ended(7, CHECK, "failure"), ended(5, DOCS, "failure")],
                [],
            );
            assert_eq!(gh.failed_pull_runs(REPO, SHA), Ok(found(&[5], &[8])));
        }

        #[test]
        fn a_run_of_a_fork_or_one_that_ended_any_other_way_is_neither() {
            let gh = hub(
                &[
                    of_a_fork(ended(9, CHECK, "failure")),
                    ended(8, DOCS, "skipped"),
                ],
                [],
            );
            assert_eq!(gh.failed_pull_runs(REPO, SHA), Ok(FailedRuns::default()));
        }

        #[test]
        fn only_the_failed_jobs_of_each_run_named_are_rerun() {
            let gh = hub(&[], [Answer::ok("{}"), Answer::ok("{}")]);
            gh.failed_pull_runs(REPO, SHA).unwrap();
            assert_eq!(gh.rerun_failed_jobs(REPO, &[4, 3]), Ok(2));
            assert_eq!(posted(&gh), ["4/rerun-failed-jobs", "3/rerun-failed-jobs"]);
        }

        #[test]
        fn a_refusal_is_returned_after_the_remaining_reruns() {
            let gh = hub(&[], [refused("Forbidden (HTTP 403)"), Answer::ok("{}")]);
            gh.failed_pull_runs(REPO, SHA).unwrap();
            let error = gh.rerun_failed_jobs(REPO, &[1, 2]).unwrap_err();
            assert!(error.to_string().contains("HTTP 403"), "{error}");
            assert_eq!(gh.calls().len(), 3);
        }
    }
}
