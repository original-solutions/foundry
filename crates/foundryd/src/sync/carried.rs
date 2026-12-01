use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};

pub(crate) fn is_files(path: &str) -> bool {
    matches!(
        path.strip_prefix("/api/workspaces/")
            .map(|rest| rest.split('/').collect::<Vec<_>>())
            .as_deref(),
        Some([_, "files"])
    )
}

pub(crate) enum Target {
    Create,
    Workspace(WorkspaceId),
    Terminal(TerminalId),
    Session(SessionId),
    Machine(MachineId),
    Worker(Worker),
    View,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Worker {
    Create,
    Start(WorkspaceId),
    End(WorkspaceId),
    Message(SessionId),
    Turn(SessionId),
    Tail(TerminalId),
}

pub(crate) const WORKER_ROUTES: [&str; 6] = [
    "/api/factory/workspaces",
    "/api/workspaces/{id}/factory/session",
    "/api/workspaces/{id}/factory/end",
    "/api/sessions/{id}/factory/message",
    "/api/sessions/{id}/factory/turn",
    "/api/terminals/{id}/tail",
];

pub(crate) fn carries(path: &str) -> bool {
    target(path).is_some()
}

pub(crate) fn worker(path: &str) -> Option<Worker> {
    match target(path)? {
        Target::Worker(worker) => Some(worker),
        _ => None,
    }
}

pub(crate) fn target(path: &str) -> Option<Target> {
    let path = match path.split_once('?') {
        Some((before, _)) if is_files(before) => before,
        Some(_) => return None,
        None => path,
    };
    let parts: Vec<&str> = path.strip_prefix("/api/")?.split('/').collect();
    match parts.as_slice() {
        ["workspaces"] => Some(Target::Create),
        [
            "workspaces",
            id,
            "sessions" | "shells" | "archive" | "pr" | "changes" | "files",
        ]
        | ["workspaces", id, "commits", _] => {
            Some(Target::Workspace(WorkspaceId(id.parse().ok()?)))
        }
        ["terminals", id, "close"] => Some(Target::Terminal(TerminalId(id.parse().ok()?))),
        ["sessions", id, "rename" | "trail"] => Some(Target::Session(SessionId(id.parse().ok()?))),
        ["machines", id, "update"]
        | ["machines", id, "secrets"]
        | ["machines", id, "usage"]
        | ["machines", id, "github", "default"] => {
            Some(Target::Machine(MachineId(id.parse().ok()?)))
        }
        ["factory", "workspaces"] => Some(Target::Worker(Worker::Create)),
        ["workspaces", id, "factory", "session"] => {
            Some(Target::Worker(Worker::Start(WorkspaceId(id.parse().ok()?))))
        }
        ["workspaces", id, "factory", "end"] => {
            Some(Target::Worker(Worker::End(WorkspaceId(id.parse().ok()?))))
        }
        ["sessions", id, "factory", "message"] => {
            Some(Target::Worker(Worker::Message(SessionId(id.parse().ok()?))))
        }
        ["sessions", id, "factory", "turn"] => {
            Some(Target::Worker(Worker::Turn(SessionId(id.parse().ok()?))))
        }
        ["terminals", id, "tail"] => {
            Some(Target::Worker(Worker::Tail(TerminalId(id.parse().ok()?))))
        }
        ["factory", "runs", run, "stop"] => {
            run.parse::<foundry_proto::factory::RunId>().ok()?;
            Some(Target::View)
        }
        ["projects", id, "factory" | "host"] => {
            id.parse::<uuid::Uuid>().ok()?;
            Some(Target::View)
        }
        ["attention", id, "retry"] => {
            id.strip_prefix("run_stuck:")?
                .parse::<foundry_proto::factory::RunId>()
                .ok()?;
            Some(Target::View)
        }
        _ => None,
    }
}
