use foundry_proto::factory::Power;
use serde_json::Value;

const WORKSPACE_ID: &str = "wsp_";

fn is_workspace_id(id: &str) -> bool {
    id.starts_with(WORKSPACE_ID)
}

/// One operation of Vims: a call that makes or changes something, or a command `exec` runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    /// Vims's id of the operation.
    pub id: String,
    /// Where it is.
    pub state: OpState,
    /// The exit code of an `exec` command that ran to its end.
    pub exit_code: Option<i32>,
    /// Vims's error code for an operation that failed, such as `HOST_COMMAND_TIMEOUT` for a
    /// command that ran past its limit.
    pub error: Option<String>,
    pub error_message: Option<String>,
    /// The workspace the operation made or acts on, as Vims names it (`wsp_…`).
    pub workspace: Option<String>,
}

/// Where an operation is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpState {
    /// Taken and not yet ended: queued, pending or running.
    Running,
    /// Ended as asked. An `exec` that finished has its exit code, whatever it is.
    Finished,
    /// Ended without doing what it was asked, with its error.
    Failed,
    /// Cancelled.
    Cancelled,
    Refused,
    /// A state no other variant names, lowercased.
    Other(String),
}

impl OpState {
    pub(super) fn read(status: &str) -> Self {
        let status = status.to_ascii_lowercase();
        match status.as_str() {
            "queued" | "pending" | "accepted" | "running" | "started" | "in_progress" => {
                OpState::Running
            }
            "succeeded" | "success" | "completed" | "complete" | "done" | "finished" => {
                OpState::Finished
            }
            "failed" | "fail" | "error" | "errored" => OpState::Failed,
            "cancelled" | "canceled" => OpState::Cancelled,
            "refused" | "rejected" => OpState::Refused,
            _ => OpState::Other(status),
        }
    }
}

impl Operation {
    pub fn is_workspace(&self) -> bool {
        is_workspace_id(&self.id)
    }

    /// The operation in `value`, at the top or under `operation`.
    fn from_value(value: &Value) -> Option<Self> {
        let value = inner(value, "operation");
        let id = text(value, &[&["id"], &["operationId"], &["operation_id"]])?;
        let state = OpState::read(&text(value, &[&["status"], &["state"]]).unwrap_or_default());
        let exit_code = first(
            value,
            &[
                &["result", "hostResult", "exitCode"],
                &["exitCode"],
                &["exit_code"],
                &["result", "exitCode"],
                &["result", "exit_code"],
            ],
        )
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
        let error = text(
            value,
            &[
                &["error", "code"],
                &["errorCode"],
                &["error_code"],
                &["result", "error", "code"],
                &["error"],
            ],
        );
        let error_message = text(
            value,
            &[
                &["error", "message"],
                &["errorMessage"],
                &["error_message"],
                &["result", "error", "message"],
            ],
        );
        let target = value.get("target").filter(|target| {
            text(target, &[&["kind"]]).is_some_and(|kind| kind.eq_ignore_ascii_case("workspace"))
        });
        let workspace = target
            .and_then(|target| text(target, &[&["id"]]))
            .or_else(|| {
                text(
                    value,
                    &[
                        &["workspaceId"],
                        &["workspace_id"],
                        &["workspace", "id"],
                        &["workspace"],
                        &["resourceId"],
                        &["result", "workspaceId"],
                        &["result", "workspace", "id"],
                    ],
                )
            });
        Some(Operation {
            id,
            state,
            exit_code,
            error,
            error_message,
            workspace,
        })
    }

    pub(super) fn read(stdout: &str) -> Option<Self> {
        match json(stdout) {
            Some(value) if text(&value, &[&["type"]]).is_none() => Self::from_value(&value),
            _ => stdout
                .lines()
                .rev()
                .filter_map(json)
                .find(|line| text(line, &[&["type"]]).as_deref() == Some("operation"))
                .and_then(|line| Self::from_value(line.get("data")?)),
        }
    }

    /// The operations `operation list` answers: an array, or one under `operations`.
    pub(super) fn read_list(stdout: &str) -> Option<Vec<Self>> {
        let value = json(stdout)?;
        // Guessed: the list at the top, or under `operations`, `items` or `data`.
        let list = match &value {
            Value::Array(list) => list,
            _ => first(&value, &[&["operations"], &["items"], &["data"]])?.as_array()?,
        };
        list.iter().map(Self::from_value).collect()
    }
}

/// What a call that changes a workspace answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// The operation Vims made for it, to be read with `operation show`.
    Operation(Operation),
    /// The workspace, whose state says whether the change has happened.
    Workspace(Workspace),
    /// Nothing: an empty answer, or an empty object.
    Done,
}

impl Change {
    /// The change `stdout` answers. An answer that is an error, or names neither an operation
    /// nor a workspace, cannot be read, so the caller finds out by the call's key rather than
    /// take the change as made.
    pub(super) fn read(stdout: &str) -> Option<Self> {
        Self::read_or(stdout, None)
    }

    /// As [`Change::read`], for a grant, whose answer may be the grant itself: an answer that
    /// is no error, names neither an operation nor a workspace, and has a done state or one of
    /// `grant`'s words beside its own id, is the change made. So is one with no state, for
    /// [`Grant::Put`] only: the grant itself says it stands, which a removal must not. Any other
    /// answer cannot be read. Guessed: P2c records no grant's answer.
    pub(super) fn read_made(stdout: &str, grant: Grant) -> Option<Self> {
        Self::read_or(stdout, Some(grant))
    }

    pub(super) fn read_removed(stdout: &str) -> Option<Self> {
        let deleted = json(stdout).is_some_and(|value| {
            value.get("error").is_none_or(Value::is_null)
                && text(&value, &[&["state"]]).is_some_and(|state| state == "deleted")
        });
        if deleted {
            return Some(Change::Done);
        }
        Self::read(stdout)
    }

    /// The change `stdout` answers, or, for a grant, [`Change::Done`] for an answer that is no
    /// error, names neither an operation nor a workspace, and whose state says the grant's
    /// change is made.
    fn read_or(stdout: &str, made_by: Option<Grant>) -> Option<Self> {
        if stdout.trim().is_empty() {
            return Some(Change::Done);
        }
        let value = json(stdout)?;
        let fields = value.as_object()?;
        if fields.is_empty() {
            return Some(Change::Done);
        }
        // An error with no state of its own is the answer's error, not an operation's.
        let failed = fields.get("error").is_some_and(|error| !error.is_null());
        let state = text(&value, &[&["status"], &["state"]]).map(|status| OpState::read(&status));
        if failed && state.is_none() {
            return None;
        }
        // Where the answer may be the thing made, a bare `id` is an operation's only with a
        // state an operation has.
        let made = made_by.is_some();
        let named = Named::in_answer(&value);
        let id = named.id.as_deref();
        let operation_state = state
            .as_ref()
            .is_some_and(|state| !matches!(state, OpState::Other(_) | OpState::Refused));
        let operation = named.operation
            || (id.is_some() && !named.is_workspace() && (operation_state || !made));
        if operation {
            return Operation::from_value(&value).map(Change::Operation);
        }
        if named.workspace || named.is_workspace() {
            return Workspace::from_value(&value).map(Change::Workspace);
        }
        // The change is made only by an answer that is no error and whose state, if it has one,
        // says it is done, or is one of the grant's words on its own id. A failed or cancelled
        // state is never the change made; work under way, or any other word, may not have
        // happened yet, so the caller finds out by the key.
        let grant = made_by?;
        let made_state = match &state {
            None => grant == Grant::Put,
            Some(OpState::Finished) => true,
            Some(OpState::Other(word)) => id.is_some() && grant.words().contains(&word.as_str()),
            Some(OpState::Running | OpState::Failed | OpState::Cancelled | OpState::Refused) => {
                false
            }
        };
        (!failed && made_state).then_some(Change::Done)
    }
}

/// Which way a grant's change goes, for reading its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grant {
    /// `workspace turn-grant put`.
    Put,
    /// `workspace turn-grant rm`.
    Rm,
}

impl Grant {
    /// The states the grant's own answer has once this change is made. Guessed: P2c records
    /// no grant's answer.
    fn words(self) -> &'static [&'static str] {
        match self {
            Grant::Put => &["active", "granted"],
            Grant::Rm => &["revoked", "removed"],
        }
    }
}

/// What an answer names, by its guessed fields. The checks saw a workspace's id, `wsp_…`; the
/// rest are guesses.
struct Named {
    /// An operation, under `operation` or by `operationId`.
    operation: bool,
    /// A workspace, under `workspace`.
    workspace: bool,
    /// The answer's own `id`: a workspace's when it starts `wsp_`, else an operation's or
    /// another thing's.
    id: Option<String>,
}

impl Named {
    fn in_answer(value: &Value) -> Self {
        Named {
            operation: value.get("operation").is_some_and(Value::is_object)
                || text(value, &[&["operationId"], &["operation_id"]]).is_some(),
            workspace: value.get("workspace").is_some_and(Value::is_object),
            id: text(value, &[&["id"]]),
        }
    }

    /// Whether the answer's own `id` is a workspace's.
    fn is_workspace(&self) -> bool {
        self.id.as_deref().is_some_and(is_workspace_id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Streams {
    Both,
    Stdout,
}

pub(super) fn read_logs(stdout: &str, streams: Streams) -> String {
    if let Some(output) = streamed(stdout, streams) {
        return output;
    }
    // Guessed: plain text, a JSON string, or a string under `logs`, `output` or `text`.
    match json(stdout) {
        Some(Value::String(text)) => text,
        Some(value) => {
            text(&value, &[&["logs"], &["output"], &["text"]]).unwrap_or_else(|| stdout.to_owned())
        }
        None => stdout.to_owned(),
    }
}

fn streamed(stdout: &str, streams: Streams) -> Option<String> {
    let kept = |kind: &str| kind == "stdout" || (streams == Streams::Both && kind == "stderr");
    let mut output = Vec::new();
    let mut events = 0;
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let event = json(line)?;
        if !text(&event, &[&["version"]])?.starts_with("cv.cli.event/") {
            return None;
        }
        if text(&event, &[&["type"]]).is_some_and(|kind| kept(&kind)) {
            let data = text(&event, &[&["dataBase64"]]).unwrap_or_default();
            output.extend(crate::base64::decode(&data)?);
        }
        events += 1;
    }
    (events > 0).then(|| String::from_utf8_lossy(&output).into_owned())
}

/// One workspace, as `vims show` gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    /// Vims's id (`wsp_…`).
    pub id: String,
    /// Its name, when Vims gives one.
    pub name: Option<String>,
    /// Whether it runs.
    pub state: WorkspaceState,
    /// The source key of the build it rests on, `golden:<digest>`.
    pub source_key: Option<String>,
}

/// Whether a workspace runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceState {
    Running,
    /// Put to sleep with `vims pause`.
    Paused,
    /// Ended with `vims stop`: its files kept, its compute gone.
    Stopped,
    /// Put to sleep by Vims, for being idle or for want of credit.
    Asleep,
    /// A state no other variant names, lowercased.
    Other(String),
}

impl WorkspaceState {
    // Guessed spellings, but `ready`, `Stopped` and `Paused`, which Vims's CLI or checks gave.
    fn read(status: &str) -> Self {
        let status = status.to_ascii_lowercase();
        match status.as_str() {
            "ready" | "running" => WorkspaceState::Running,
            "paused" => WorkspaceState::Paused,
            "stopped" => WorkspaceState::Stopped,
            "asleep" | "sleeping" | "idle" => WorkspaceState::Asleep,
            _ => WorkspaceState::Other(status),
        }
    }
}

impl Workspace {
    pub(super) fn read(stdout: &str) -> Option<Self> {
        Self::from_value(&json(stdout)?)
    }

    /// The workspace in `value`, at the top or under `workspace`.
    fn from_value(value: &Value) -> Option<Self> {
        let value = inner(value, "workspace");
        let id = text(value, &[&["id"], &["workspaceId"]])?;
        // Seen in check 1: `versions.base.variantDigest` is `sha256:<digest>` for the same digest
        // as the template's `golden:<digest>` source key.
        let source_key = text(value, &[&["versions", "base", "variantDigest"]]).map(|digest| {
            let digest = digest.strip_prefix("sha256:").unwrap_or(&digest);
            format!("golden:{digest}")
        });
        Some(Workspace {
            id,
            name: text(value, &[&["name"]]),
            state: WorkspaceState::read(
                &text(value, &[&["status", "state"], &["status"], &["state"]]).unwrap_or_default(),
            ),
            source_key,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub vims_id: String,
    pub name: Option<String>,
    pub power: Power,
    pub created: Option<String>,
}

impl Listed {
    pub(super) fn read_page(stdout: &str) -> Option<(Vec<Self>, Option<String>)> {
        let value = json(stdout)?;
        let items = value.get("items")?.as_array()?;
        Some((
            items
                .iter()
                .filter_map(|item| {
                    Some(Listed {
                        vims_id: text(item, &[&["id"]])?,
                        name: text(item, &[&["alias"], &["name"]]),
                        power: power(
                            &text(item, &[&["state"]]).unwrap_or_default(),
                            &text(item, &[&["reason"]]).unwrap_or_default(),
                        ),
                        created: text(item, &[&["createdAt"]]),
                    })
                })
                .collect(),
            text(&value, &[&["page", "nextCursor"]]),
        ))
    }
}

fn power(state: &str, reason: &str) -> Power {
    match WorkspaceState::read(state) {
        WorkspaceState::Running => Power::Running,
        WorkspaceState::Paused if reason.eq_ignore_ascii_case("AUTO_SLEEP") => Power::Asleep,
        WorkspaceState::Paused => Power::Paused,
        WorkspaceState::Asleep => Power::Asleep,
        WorkspaceState::Stopped => Power::Stopped,
        WorkspaceState::Other(_) => Power::Unknown,
    }
}

/// One template, as `vims templates show` gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    /// The source key of the build a new workspace is made from, `golden:<digest>`.
    pub source_key: Option<String>,
    /// The repos the template checks out, each with its path in a workspace.
    pub sources: Vec<TemplateSource>,
    /// The vCPU of its machine.
    pub vcpu: Option<u32>,
    pub retired: bool,
}

/// A repo a template checks out, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateSource {
    /// The repo, as Vims names it.
    pub repo: Option<String>,
    /// The checkout's path in a workspace, with its leading `/`.
    pub path: String,
}

impl Template {
    pub(super) fn read(stdout: &str) -> Option<Self> {
        let value = json(stdout)?;
        let name = text(&value, &[&["name"]])?;
        let source_key = text(&value, &[&["sourceKey"]]).or_else(|| {
            let mut keys = Vec::new();
            golden_keys(&value, &mut keys);
            keys.dedup();
            match keys.as_slice() {
                [one] => Some(one.clone()),
                _ => None,
            }
        });
        let sources = first(&value, &[&["build", "sources"]])
            .and_then(Value::as_array)
            .map(|sources| {
                sources
                    .iter()
                    .filter_map(|source| {
                        Some(TemplateSource {
                            repo: text(source, &[&["repository"]]),
                            path: text(source, &[&["path"]])?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let vcpu = first(&value, &[&["machine", "cpuMillis"]])
            .and_then(Value::as_u64)
            .map(|millis| millis.div_ceil(1000))
            .and_then(|vcpu| u32::try_from(vcpu).ok());
        let retired = text(&value, &[&["retiredAt"]]).is_some();
        Some(Template {
            name,
            source_key,
            sources,
            vcpu,
            retired,
        })
    }
}

/// Every string in `value` that starts `golden:`, in the order found.
fn golden_keys(value: &Value, keys: &mut Vec<String>) {
    match value {
        Value::String(text) if text.starts_with("golden:") => {
            if !keys.contains(text) {
                keys.push(text.clone());
            }
        }
        Value::Array(items) => items.iter().for_each(|item| golden_keys(item, keys)),
        Value::Object(fields) => fields.values().for_each(|item| golden_keys(item, keys)),
        _ => {}
    }
}

/// One connection of the Vims account, as `vims connection list` gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    /// The id a grant names.
    pub id: String,
    /// What it connects to, such as `github`.
    pub provider: Option<String>,
    pub name: Option<String>,
}

impl Connection {
    pub(super) fn read_list(stdout: &str) -> Option<Vec<Self>> {
        let value = json(stdout)?;
        // Guessed: the list at the top or under `connections`, each with `id`, `provider` and
        // `name`.
        let list = match &value {
            Value::Array(list) => list,
            _ => first(&value, &[&["connections"], &["items"], &["data"]])?.as_array()?,
        };
        list.iter()
            .map(|connection| {
                Some(Connection {
                    id: text(connection, &[&["id"]])?,
                    provider: text(connection, &[&["provider"], &["kind"], &["type"]]),
                    name: text(connection, &[&["name"], &["label"]]),
                })
            })
            .collect()
    }
}

/// The GitHub logins Vims acts as, as `vims github` gives them.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct GithubLinks {
    pub links: Vec<GithubLink>,
}

/// A GitHub login Vims acts as, and the owner (an organisation or a user) it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubLink {
    pub owner: String,
    pub login: String,
    pub repos: Option<Vec<String>>,
}

impl GithubLinks {
    pub fn names(&self, repo: &str, login: &str) -> bool {
        let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
        self.links.iter().any(|link| {
            link.owner.eq_ignore_ascii_case(owner)
                && link.login.eq_ignore_ascii_case(login)
                && link.repos.as_ref().is_none_or(|repos| {
                    repos.iter().any(|listed| listed.eq_ignore_ascii_case(name))
                })
        })
    }

    pub(super) fn read(stdout: &str) -> Option<Self> {
        let value = json(stdout)?;
        let connections = value.get("connections")?.as_array()?;
        let links = connections
            .iter()
            .map(|connection| {
                let repos = match connection.get("repositories") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(all)) if all == "all" => None,
                    Some(Value::Array(names)) => Some(
                        names
                            .iter()
                            .map(|name| name.as_str().map(str::to_owned))
                            .collect::<Option<Vec<_>>>()?,
                    ),
                    Some(_) => return None,
                };
                Some(GithubLink {
                    owner: text(connection, &[&["account"]])?,
                    login: text(connection, &[&["as"]])?,
                    repos,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(GithubLinks { links })
    }
}

/// Whether the profile `vims profile show` gives holds the skill named `skill`.
pub(super) fn profile_has_skill(stdout: &str, skill: &str) -> Option<bool> {
    Some(
        json(stdout)?
            .get("manifest")?
            .as_object()?
            .contains_key(&format!("claude/skills/{skill}/SKILL.md")),
    )
}

/// `text` read as JSON, or `None`.
fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text.trim()).ok()
}

/// `value`'s field `name` when that is an object, else `value`.
fn inner<'a>(value: &'a Value, name: &str) -> &'a Value {
    value
        .get(name)
        .filter(|inner| inner.is_object())
        .unwrap_or(value)
}

/// The first of `paths` that leads to a value in `value`.
fn first<'a>(value: &'a Value, paths: &[&[&str]]) -> Option<&'a Value> {
    paths.iter().find_map(|path| {
        path.iter()
            .try_fold(value, |value, field| value.get(field))
            .filter(|found| !found.is_null())
    })
}

/// The first of `paths` that leads to a string that is not empty.
pub(super) fn text(value: &Value, paths: &[&[&str]]) -> Option<String> {
    paths.iter().find_map(|path| {
        path.iter()
            .try_fold(value, |value, field| value.get(field))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod workspace_id {
    use super::*;

    fn operation(id: &str) -> Operation {
        Operation {
            id: id.to_owned(),
            state: OpState::Finished,
            exit_code: None,
            error: None,
            error_message: None,
            workspace: None,
        }
    }

    #[test]
    fn an_entry_whose_id_starts_wsp_is_a_workspace_not_an_operation() {
        assert!(operation("wsp_01JRELAY").is_workspace());
        for id in ["op_1", "", "wsp", "xwsp_1", "WSP_1"] {
            assert!(!operation(id).is_workspace(), "{id}");
        }
    }
}

#[cfg(test)]
mod op_state {
    use super::*;

    #[test]
    fn refused_and_rejected_in_any_case_are_read_as_refused() {
        for word in ["refused", "rejected", "REFUSED", "Rejected"] {
            assert_eq!(OpState::read(word), OpState::Refused, "{word}");
        }
    }

    #[test]
    fn a_word_no_state_names_is_read_as_other() {
        assert_eq!(OpState::read("paused"), OpState::Other("paused".to_owned()));
    }
}
