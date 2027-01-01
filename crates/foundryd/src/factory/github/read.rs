//! Reads from GitHub: issues, comments, labels and pull requests.
//!
//! Each read runs `gh` through [`Gh::gh`] and reads its answer, so the real `gh` and the
//! fake are read alike. Ported from the reading half of the runner's `src/tracker/github.ts`,
//! and from `src/tracker/approvalHistory.ts`, the pure half of the approval rule.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

use foundry_proto::factory::IssueKey;
use serde::de::DeserializeOwned;

use super::gh::{invalid_argument, parse_error};
use super::write::{github_refusal, queue_branch};
use super::{Gh, OtherKind, TrackerError};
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
    pub number: IssueKey,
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
    pub number: IssueKey,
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
    pub number: IssueKey,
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
    pub number: IssueKey,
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
    #[serde(default)]
    app_id: Option<u64>,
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
            number: item.number.into(),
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
    pub number: IssueKey,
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
    pub fn issue(&self, number: impl Into<IssueKey>) -> Option<&SnapshotIssue> {
        let number = number.into();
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
                number: number.into(),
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
        number: raw.number.into(),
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
) -> Result<BTreeMap<IssueKey, IssueLabels>, TrackerError> {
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
) -> Result<BTreeMap<IssueKey, IssueLabels>, TrackerError> {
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
        args.push(format!(
            "u{n}={}",
            crate::factory::github_issue_url(repo, *n)
        ));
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
            number.into(),
            IssueLabels {
                number: number.into(),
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
    open_linked(gh, repo, issue, "blocked_by")
}

pub fn open_blocked<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
) -> Result<Vec<Blocker>, TrackerError> {
    open_linked(gh, repo, issue, "blocking")
}

fn open_linked<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    link: &str,
) -> Result<Vec<Blocker>, TrackerError> {
    let args = vec![
        "api".to_string(),
        format!("repos/{repo}/issues/{issue}/dependencies/{link}"),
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
            number: raw.number.into(),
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
            number: reference.number.into(),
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

fn select_checks(
    names: &[String],
    runs: &[RawCheckRun],
    outcome: fn(&str, Option<&str>) -> (CheckState, String),
) -> Vec<CheckStatus> {
    names
        .iter()
        .map(|name| {
            let mut found: Option<CheckStatus> = None;
            for run in runs.iter().filter(|run| &run.name == name) {
                let (state, conclusion) = outcome(&run.status, run.conclusion.as_deref());
                if found
                    .as_ref()
                    .is_none_or(|f| check_rank(state) > check_rank(f.state))
                {
                    found = Some(CheckStatus {
                        name: name.clone(),
                        state,
                        conclusion,
                        url: run
                            .html_url
                            .clone()
                            .filter(|url| crate::git_auth::github_page(url)),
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
        .collect()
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
    let statuses = select_checks(names, &runs, check_outcome);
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
    let mut runs: Vec<RawCheckRun> = gh_pages(gh, &args, "JSON arrays of check runs")?;
    runs.retain(|run| run.app_id == Some(ACTIONS_APP_ID));
    let statuses = select_checks(names, &runs, actions_outcome);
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

pub(crate) const FINDING_MARKER: &str = "<!-- review-gate-v2:finding ";

pub(crate) struct FindingThread {
    pub(crate) epoch: String,
    pub(crate) id: String,
    pub(crate) ended: bool,
    nit: bool,
}

impl FindingThread {
    pub(crate) fn read(body: &str) -> Option<Self> {
        let body = body.replace("\r\n", "\n");
        let (marker, rest) = body.trim_start().split_once('\n')?;
        let (epoch, id) = finding_marker(marker.trim())?;
        let mut paragraphs = rest
            .split("\n\n")
            .map(str::trim)
            .filter(|paragraph| !paragraph.is_empty());
        let nit = paragraphs
            .next()
            .is_some_and(|title| title.ends_with(" · nit"));
        Some(Self {
            epoch: epoch.to_owned(),
            id: id.to_owned(),
            ended: paragraphs.any(ends_a_thread),
            nit,
        })
    }
}

fn finding_marker(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix(FINDING_MARKER)?
        .strip_suffix(" -->")?
        .split_once(' ')
        .filter(|(epoch, id)| {
            epoch.len() == 40
                && is_lower_hex(epoch)
                && !id.is_empty()
                && !id.contains(|c: char| c.is_ascii_whitespace() || c == '>')
        })
}

fn ends_a_thread(paragraph: &str) -> bool {
    paragraph.starts_with("settled:")
        || paragraph
            .strip_prefix("fixed in ")
            .is_some_and(|sha| (7..=40).contains(&sha.len()) && is_lower_hex(sha))
}

fn is_closed_finding(body: &str) -> bool {
    FindingThread::read(body).is_some_and(|thread| thread.nit || thread.ended)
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
    for path in lists_of(repo, pr) {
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

fn lists_of(repo: &str, pr: u64) -> [String; 3] {
    [
        format!("repos/{repo}/pulls/{pr}/reviews?per_page=100"),
        format!("repos/{repo}/pulls/{pr}/comments?per_page=100"),
        issue_list(repo, pr),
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
        at: &edit.edited_at,
        who: edit.editor.as_ref(),
    });
    let renames = found.timeline_items.nodes.iter().filter_map(|event| {
        let TimelineNode::RenamedTitleEvent(rename) = event else {
            return None;
        };
        Some(IssueChange {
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
    id: u64,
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

#[derive(Clone, Copy)]
pub(super) struct Writers<'a> {
    instructors: &'a [String],
    factory: Option<&'a FactoryIdentity>,
}

impl<'a> Writers<'a> {
    pub(super) fn people(instructors: &'a [String]) -> Self {
        Self {
            instructors,
            factory: None,
        }
    }

    pub(super) fn with_factory(instructors: &'a [String], factory: &'a FactoryIdentity) -> Self {
        Self {
            instructors,
            factory: Some(factory),
        }
    }

    pub(super) fn wrote(&self, author: &str, typename: &str, body: &str) -> bool {
        match self.factory {
            None => is_instructor_comment(author, typename, body, self.instructors),
            Some(_) => {
                let author = Actor {
                    login: author.to_owned(),
                    typename: Some(typename.to_owned()),
                };
                self.edited(Some(&author)) && !body.trim().is_empty()
            }
        }
    }

    pub(super) fn edited(&self, editor: Option<&Actor>) -> bool {
        is_human_instructor(editor, self.instructors)
            || editor.is_some_and(|editor| {
                self.factory.is_some_and(|factory| {
                    factory.is_factory(&editor.login, editor.typename.as_deref())
                })
            })
    }
}

fn kept(judged: Vec<JudgedComment<'_>>) -> Vec<InstructorComment> {
    judged
        .into_iter()
        .filter(|judged| matches!(judged.verdict, EditVerdict::Instructors))
        .map(|judged| InstructorComment {
            author: judged.author.to_owned(),
            written_at: judged.row.created_at.clone(),
            edited_at: judged.edited_at,
            body: judged.body.to_owned(),
        })
        .collect()
}

pub fn trusted_comments<G: Gh + ?Sized>(
    gh: &G,
    repo: &str,
    issue: u64,
    instructors: &[String],
    factory: &FactoryIdentity,
) -> Result<Vec<InstructorComment>, TrackerError> {
    let args = super::write::comments_call(repo, issue);
    let rows: Vec<TypedCommentRow> =
        gh_pages(gh, &args, "JSON arrays of comments with the author's type")?;
    let writers = Writers::with_factory(instructors, factory);
    Ok(kept(judged_comments(gh, &args, &rows, writers)?))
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
    let comments = kept(judged_comments(
        gh,
        &args,
        &rows,
        Writers::people(instructors),
    )?);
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

struct JudgedComment<'a> {
    row: &'a TypedCommentRow,
    author: &'a str,
    body: &'a str,
    edited_at: Option<String>,
    verdict: EditVerdict,
}

fn judged_comments<'a, G: Gh + ?Sized>(
    gh: &G,
    args: &[String],
    rows: impl IntoIterator<Item = &'a TypedCommentRow>,
    writers: Writers<'_>,
) -> Result<Vec<JudgedComment<'a>>, TrackerError> {
    let mut written: Vec<(&TypedCommentRow, &str, &str)> = rows
        .into_iter()
        .filter_map(|row| {
            let user = row.user.as_ref()?;
            let body = row.body.as_deref().unwrap_or_default();
            writers.wrote(&user.login, &user.typename, body).then_some((
                row,
                user.login.as_str(),
                body,
            ))
        })
        .collect();
    for (row, ..) in &written {
        require_utc_second(args, "created_at", &row.created_at)?;
    }
    written.sort_by_key(|(row, ..)| row.created_at.as_str());
    let edited = |row: &TypedCommentRow| row.updated_at.as_deref() != Some(row.created_at.as_str());
    let edited_ids: Vec<&str> = written
        .iter()
        .filter(|(row, ..)| edited(row))
        .filter_map(|(row, ..)| row.node_id.as_deref())
        .collect();
    let editors = comment_editors(gh, &edited_ids)?;
    written
        .into_iter()
        .map(|(row, author, body)| {
            let (verdict, edited_at) = if edited(row) {
                let node = row.node_id.as_deref().and_then(|id| editors.get(id));
                (
                    check_edits(node, writers),
                    node.and_then(|node| node.last_edited_at.clone()),
                )
            } else {
                (EditVerdict::Instructors, None)
            };
            if let Some(at) = &edited_at {
                require_utc_second(args, "lastEditedAt", at)?;
            }
            Ok(JudgedComment {
                row,
                author,
                body,
                edited_at,
                verdict,
            })
        })
        .collect()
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
    let args = [
        "api".to_string(),
        format!("{comments_path}?since={since}&per_page=100"),
        "--paginate".to_string(),
    ];
    let listed: Vec<TypedCommentRow> =
        gh_pages(gh, &args, "JSON arrays of comments with the author's type")?;
    let after = listed.iter().filter(|row| row.created_at.as_str() > since);
    let mut comments = Vec::new();
    let mut dropped = Vec::new();
    for judged in judged_comments(gh, &args, after, Writers::people(instructors))? {
        let id = judged.row.id.to_string();
        match judged.verdict {
            EditVerdict::Instructors => comments.push(Comment {
                id,
                author: judged.author.to_owned(),
                created_at: judged.row.created_at.clone(),
                body: judged.body.to_owned(),
            }),
            EditVerdict::Other => dropped.push(Dropped {
                id,
                reason: DropReason::EditedByOther,
            }),
            EditVerdict::Unverifiable => dropped.push(Dropped {
                id,
                reason: DropReason::Unverifiable,
            }),
            EditVerdict::Gone => {}
        }
    }

    let answer: ActivityAnswer = gh_json(gh, &query, "a GraphQL response with the issue")?;
    let found = answer.data.repository.issue;
    let body_edit = instructors_body_edit(
        &found.user_content_edits,
        found.last_edited_at.as_deref(),
        found.editor.as_ref(),
        since,
        instructors,
    )
    .filter(|at| at.as_str() > since)
    .zip(found.editor)
    .map(|(edited_at, editor)| BodyEdit {
        edited_at,
        editor: editor.login,
        body: found.body.unwrap_or_default(),
    });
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
fn check_edits(node: Option<&CommentEditors>, writers: Writers<'_>) -> EditVerdict {
    let Some(node) = node else {
        return EditVerdict::Gone;
    };
    let last_other = node.last_edited_at.is_some() && !writers.edited(node.editor.as_ref());
    // Every entry, the creation included (its editor is the author, an instructor).
    let any_other = node
        .user_content_edits
        .nodes
        .iter()
        .any(|edit| !writers.edited(edit.editor.as_ref()));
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
    Ok(Comparison {
        holds_base: raw.merge_base.eq_ignore_ascii_case(base),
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
mod tests;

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
            r#"[{"id":1,"user":{"login":"tom"},"created_at":"2026-10-04T10:00:01Z","body":"x"}]"#,
            r#"[{"id":1,"user":{"login":"tom","type":"User"},"created_at":"yesterday","body":"x"}]"#,
            r#"[{"id":1,"user":{"login":"tom","type":"User"},"created_at":"2026-13-41T10:00:01Z","body":"x"}]"#,
            r#"[{"id":1,"user":{"login":"tom","type":"User"},"created_at":"1969-12-31T23:59:59Z","body":"x"}]"#,
            r#"[{"id":1,"user":{"login":"tom","type":"User"},"body":"x"}]"#,
        ] {
            read(row).unwrap_err();
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "read/tests/merge_queue.rs"]
mod merge_queue;
