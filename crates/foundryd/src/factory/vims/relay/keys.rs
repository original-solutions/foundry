use std::fmt;

use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};

use crate::factory::vims::ids::{NAMESPACE, v5};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SessionStep {
    Fence { generation: u64, machine: MachineId },
    Detach { generation: u64, machine: MachineId },
    Launch(u32),
    Prompt,
    Send(u32),
    Capture(u32),
    Kill(u32),
    Wake(u32),
}

impl fmt::Display for SessionStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionStep::Fence {
                generation,
                machine,
            } => write!(f, "fence:{generation}:{machine}"),
            SessionStep::Detach {
                generation,
                machine,
            } => write!(f, "detach:{generation}:{machine}"),
            SessionStep::Launch(k) => write!(f, "launch:{k}"),
            SessionStep::Prompt => f.write_str("prompt"),
            SessionStep::Send(n) => write!(f, "send:{n}"),
            SessionStep::Capture(k) => write!(f, "capture:{k}"),
            SessionStep::Kill(k) => write!(f, "kill:{k}"),
            SessionStep::Wake(k) => write!(f, "wake:{k}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceStep {
    Create,
    Fetch,
    Branch,
    Provision,
    Check(u32),
    Remove,
}

impl fmt::Display for WorkspaceStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WorkspaceStep::Create => f.write_str("create"),
            WorkspaceStep::Fetch => f.write_str("fetch"),
            WorkspaceStep::Branch => f.write_str("branch"),
            WorkspaceStep::Provision => f.write_str("provision"),
            WorkspaceStep::Check(k) => write!(f, "check:{k}"),
            WorkspaceStep::Remove => f.write_str("remove"),
        }
    }
}

const ROOT: &str = "foundry";
const SEPARATOR: char = '/';

pub fn session_key(session: SessionId, step: &SessionStep, attempt: u32) -> String {
    format!("{ROOT}{SEPARATOR}{session}{SEPARATOR}{step}{SEPARATOR}{attempt}")
}

pub fn workspace_key(workspace: WorkspaceId, step: &WorkspaceStep, attempt: u32) -> String {
    format!("{ROOT}{SEPARATOR}{workspace}{SEPARATOR}{step}{SEPARATOR}{attempt}")
}

pub(crate) fn create_key_of(key: &str) -> Option<(WorkspaceId, u32)> {
    let mut parts = key.split(SEPARATOR);
    let (Some(ROOT), Some(id), Some(step), Some(attempt), None) = (
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
        parts.next(),
    ) else {
        return None;
    };
    if step != WorkspaceStep::Create.to_string() {
        return None;
    }
    Some((WorkspaceId(id.parse().ok()?), attempt.parse().ok()?))
}

pub fn new_workspace() -> WorkspaceId {
    WorkspaceId::random()
}

pub fn session_of(workspace: WorkspaceId) -> SessionId {
    SessionId(v5(&NAMESPACE, &format!("{workspace} session")))
}

#[cfg(test)]
mod tests {
    use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
    use uuid::Uuid;

    use super::*;
    use crate::factory::vims::ids::{NAMESPACE, v5};

    const SESSION: &str = "5e550000-0000-4000-8000-000000000001";
    const WORKSPACE: &str = "3a110000-0000-4000-8000-000000000002";
    const MACHINE: &str = "3ac00000-0000-4000-8000-000000000003";

    fn session() -> SessionId {
        SessionId(Uuid::parse_str(SESSION).unwrap())
    }

    fn workspace() -> WorkspaceId {
        WorkspaceId(Uuid::parse_str(WORKSPACE).unwrap())
    }

    fn machine() -> MachineId {
        MachineId(Uuid::parse_str(MACHINE).unwrap())
    }

    #[test]
    fn a_session_s_steps_are_keyed_by_the_session_the_step_and_the_attempt() {
        for (step, name) in [
            (
                SessionStep::Fence {
                    generation: 7,
                    machine: machine(),
                },
                format!("fence:7:{MACHINE}"),
            ),
            (
                SessionStep::Detach {
                    generation: 7,
                    machine: machine(),
                },
                format!("detach:7:{MACHINE}"),
            ),
            (SessionStep::Launch(2), "launch:2".to_owned()),
            (SessionStep::Prompt, "prompt".to_owned()),
            (SessionStep::Send(4), "send:4".to_owned()),
            (SessionStep::Capture(3), "capture:3".to_owned()),
            (SessionStep::Kill(1), "kill:1".to_owned()),
            (SessionStep::Wake(5), "wake:5".to_owned()),
        ] {
            assert_eq!(
                session_key(session(), &step, 2),
                format!("foundry:{SESSION}:{name}:2")
            );
        }
    }

    #[test]
    fn a_manual_workspace_s_steps_are_keyed_by_the_workspace_the_step_and_the_attempt() {
        for (step, name) in [
            (WorkspaceStep::Create, "create"),
            (WorkspaceStep::Fetch, "fetch"),
            (WorkspaceStep::Branch, "branch"),
            (WorkspaceStep::Provision, "provision"),
            (WorkspaceStep::Check(3), "check:3"),
            (WorkspaceStep::Remove, "remove"),
        ] {
            assert_eq!(
                workspace_key(workspace(), &step, 1),
                format!("foundry:{WORKSPACE}:{name}:1")
            );
        }
    }

    #[test]
    fn two_machines_fencing_one_generation_send_different_keys() {
        let other = MachineId(Uuid::from_u128(9));
        let fence = |machine| SessionStep::Fence {
            generation: 3,
            machine,
        };
        assert_ne!(
            session_key(session(), &fence(machine()), 1),
            session_key(session(), &fence(other), 1)
        );
    }

    #[test]
    fn a_detach_and_the_fence_of_one_generation_and_machine_send_different_keys() {
        let fence = SessionStep::Fence {
            generation: 3,
            machine: machine(),
        };
        let detach = SessionStep::Detach {
            generation: 3,
            machine: machine(),
        };
        assert_ne!(
            session_key(session(), &fence, 1),
            session_key(session(), &detach, 1)
        );
    }

    #[test]
    fn the_attempt_is_last_and_each_attempt_is_its_own_key() {
        let one = session_key(session(), &SessionStep::Launch(1), 1);
        let two = session_key(session(), &SessionStep::Launch(1), 2);
        assert_ne!(one, two);
        assert!(two.ends_with(":launch:1:2"), "{two}");
    }

    #[test]
    fn a_create_key_parses_back_to_its_workspace_and_attempt_and_no_other_step_s_key_does() {
        for attempt in [1, 2, 17] {
            assert_eq!(
                create_key_of(&workspace_key(workspace(), &WorkspaceStep::Create, attempt)),
                Some((workspace(), attempt))
            );
        }
        for step in [
            WorkspaceStep::Fetch,
            WorkspaceStep::Branch,
            WorkspaceStep::Provision,
            WorkspaceStep::Check(3),
            WorkspaceStep::Remove,
        ] {
            assert_eq!(create_key_of(&workspace_key(workspace(), &step, 1)), None);
        }
        assert_eq!(
            create_key_of(&session_key(session(), &SessionStep::Launch(1), 1)),
            None
        );
        assert_eq!(create_key_of("foundry:not-a-uuid:create:1"), None);
        assert_eq!(
            create_key_of(&format!("foundry:{WORKSPACE}:create:one")),
            None
        );
    }

    #[test]
    fn a_manual_workspace_s_id_is_minted_at_random() {
        let one = new_workspace();
        let two = new_workspace();
        assert_ne!(one, two);
        assert_eq!(one.0.get_version_num(), 4);
    }

    #[test]
    fn a_manual_session_s_id_is_a_version_5_uuid_of_the_workspace_id_and_the_word_session() {
        let id = session_of(workspace());
        assert_eq!(
            id,
            SessionId(v5(&NAMESPACE, &format!("{WORKSPACE} session")))
        );
        assert_eq!(id.0.get_version_num(), 5);
        assert_eq!(id, session_of(workspace()));
        assert_ne!(id, session_of(WorkspaceId(Uuid::from_u128(1))));
        assert_ne!(id.0, workspace().0);
    }

    mod vims_rule {
        use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
        use uuid::Uuid;

        use super::super::*;

        fn vims_accepts(key: &str) -> bool {
            (8..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'_' | b'-'))
        }

        fn every_session_step_at_its_longest() -> Vec<SessionStep> {
            let machine = MachineId(Uuid::from_u128(u128::MAX));
            let steps = vec![
                SessionStep::Fence {
                    generation: u64::MAX,
                    machine,
                },
                SessionStep::Detach {
                    generation: u64::MAX,
                    machine,
                },
                SessionStep::Launch(u32::MAX),
                SessionStep::Prompt,
                SessionStep::Send(u32::MAX),
                SessionStep::Capture(u32::MAX),
                SessionStep::Kill(u32::MAX),
                SessionStep::Wake(u32::MAX),
            ];
            for step in &steps {
                match step {
                    SessionStep::Fence { .. }
                    | SessionStep::Detach { .. }
                    | SessionStep::Launch(_)
                    | SessionStep::Prompt
                    | SessionStep::Send(_)
                    | SessionStep::Capture(_)
                    | SessionStep::Kill(_)
                    | SessionStep::Wake(_) => {}
                }
            }
            steps
        }

        fn every_workspace_step_at_its_longest() -> Vec<WorkspaceStep> {
            let steps = vec![
                WorkspaceStep::Create,
                WorkspaceStep::Fetch,
                WorkspaceStep::Branch,
                WorkspaceStep::Provision,
                WorkspaceStep::Check(u32::MAX),
                WorkspaceStep::Remove,
            ];
            for step in &steps {
                match step {
                    WorkspaceStep::Create
                    | WorkspaceStep::Fetch
                    | WorkspaceStep::Branch
                    | WorkspaceStep::Provision
                    | WorkspaceStep::Check(_)
                    | WorkspaceStep::Remove => {}
                }
            }
            steps
        }

        #[test]
        fn the_longest_key_of_every_relay_step_is_one_vims_accepts() {
            let session = SessionId(Uuid::from_u128(u128::MAX));
            let workspace = WorkspaceId(Uuid::from_u128(u128::MAX));
            for step in every_session_step_at_its_longest() {
                let key = session_key(session, &step, u32::MAX);
                assert!(vims_accepts(&key), "{key} ({} chars)", key.len());
            }
            for step in every_workspace_step_at_its_longest() {
                let key = workspace_key(workspace, &step, u32::MAX);
                assert!(vims_accepts(&key), "{key} ({} chars)", key.len());
            }
        }
    }
}
