#[cfg(test)]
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
        assert_eq!(base, "foundry/acme__widgets__7__2/build/create");
        assert_eq!(with, format!("{base}/3"));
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
