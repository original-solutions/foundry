//! The Foundry ids of a Vims workspace, its session and its setup terminal (P2c, "What P2
//! gains", Ids).
//!
//! A Vims workspace has no Foundry record of its own, so its [`WorkspaceId`] is worked out from
//! its `create` key: a version 5 UUID, in one namespace fixed here, of the key without its
//! attempt number. A create tried again under the next attempt so keeps its id, and a new lease
//! holder works the same id out. The session's id is the same with the word `session`, and the
//! setup's terminal, which only `FleetView::terminal` and `Worker::tail` ask for, the same with
//! the word `setup`.

use foundry_proto::factory::RunId;
use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
use ring::digest;
use uuid::Uuid;

use super::keys::SEPARATOR;
use super::{Role, Step, key};

/// The namespace of every id here. Fixed: changing it would change every workspace's id.
pub const NAMESPACE: Uuid = Uuid::from_u128(0x1a7e4730_aa83_460c_b0a2_3c6654bfc402);

/// The version 5 UUID of `name` in `namespace`: the first 16 bytes of the SHA-1 of the
/// namespace's bytes then the name's. Built with `ring`, so the crate needs no other feature.
pub fn v5(namespace: &Uuid, name: &str) -> Uuid {
    let mut hash = digest::Context::new(&digest::SHA1_FOR_LEGACY_USE_ONLY);
    hash.update(namespace.as_bytes());
    hash.update(name.as_bytes());
    let sum = hash.finish();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&sum.as_ref()[..16]);
    uuid::Builder::from_sha1_bytes(bytes).into_uuid()
}

/// The `create` key of the workspace of `role` in `run` without its attempt number, made from
/// [`key`] so the two cannot drift apart.
pub fn create_key_base(run: &RunId, role: Role) -> String {
    let full = key(run, role, &Step::Create, 1);
    let (base, _attempt) = full
        .rsplit_once(SEPARATOR)
        .expect("a key ends with its attempt");
    base.to_owned()
}

/// The Foundry id of the workspace of `role` in `run`.
pub fn workspace_id(run: &RunId, role: Role) -> WorkspaceId {
    WorkspaceId(v5(&NAMESPACE, &create_key_base(run, role)))
}

/// The Foundry id of the session of the workspace of `role` in `run`.
pub fn session_id(run: &RunId, role: Role) -> SessionId {
    SessionId(v5(
        &NAMESPACE,
        &format!("{} session", create_key_base(run, role)),
    ))
}

/// The id the workspace's setup answers to as a terminal, so the run reads the setup as it
/// reads a fleet workspace's.
pub fn setup_terminal(run: &RunId, role: Role) -> TerminalId {
    TerminalId(v5(
        &NAMESPACE,
        &format!("{} setup", create_key_base(run, role)),
    ))
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::factory::RunId;
    use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
    use uuid::Uuid;

    use super::*;
    use crate::factory::vims::{Role, Step, key};

    fn run() -> RunId {
        RunId::new("Acme/Widgets", 7, 2).unwrap()
    }

    #[test]
    fn a_version_5_uuid_matches_the_known_vector() {
        let dns = Uuid::parse_str("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap();
        assert_eq!(
            v5(&dns, "python.org").to_string(),
            "886313e1-3b8a-5372-9b90-0c9aee199e5d"
        );
    }

    #[test]
    fn the_namespace_is_fixed_in_the_code() {
        assert_eq!(
            NAMESPACE.to_string(),
            "1a7e4730-aa83-460c-b0a2-3c6654bfc402"
        );
    }

    #[test]
    fn the_create_key_without_its_attempt_is_the_key_up_to_the_attempt() {
        let with = key(&run(), Role::Build, &Step::Create, 3);
        let base = create_key_base(&run(), Role::Build);
        assert_eq!(base, "foundry:acme__widgets__7__2:build:create");
        assert_eq!(with, format!("{base}:3"));
    }

    #[test]
    fn a_workspace_id_is_a_version_5_uuid_of_the_create_key_without_the_attempt() {
        let id = workspace_id(&run(), Role::Build);
        let expected = v5(&NAMESPACE, &create_key_base(&run(), Role::Build));
        assert_eq!(id, WorkspaceId(expected));
        assert_eq!(id.0.get_version_num(), 5);
    }

    #[test]
    fn an_id_is_the_same_whatever_the_attempt_and_differs_by_role_and_run() {
        let build = workspace_id(&run(), Role::Build);
        assert_eq!(build, workspace_id(&run(), Role::Build));
        assert_ne!(build, workspace_id(&run(), Role::Resume(1)));
        assert_ne!(build, workspace_id(&run(), Role::Feedback(1)));
        let other = RunId::new("Acme/Widgets", 7, 3).unwrap();
        assert_ne!(build, workspace_id(&other, Role::Build));
    }

    #[test]
    fn a_session_id_is_of_the_create_key_and_the_word_session() {
        let id = session_id(&run(), Role::Build);
        let expected = v5(
            &NAMESPACE,
            &format!("{} session", create_key_base(&run(), Role::Build)),
        );
        assert_eq!(id, SessionId(expected));
        assert_ne!(id.0, workspace_id(&run(), Role::Build).0);
    }

    #[test]
    fn the_setup_terminal_differs_from_the_workspace_and_the_session() {
        let terminal = setup_terminal(&run(), Role::Build);
        let expected = v5(
            &NAMESPACE,
            &format!("{} setup", create_key_base(&run(), Role::Build)),
        );
        assert_eq!(terminal, TerminalId(expected));
        assert_ne!(terminal.0, workspace_id(&run(), Role::Build).0);
        assert_ne!(terminal.0, session_id(&run(), Role::Build).0);
    }
}
