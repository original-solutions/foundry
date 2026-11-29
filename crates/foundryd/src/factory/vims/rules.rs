#[cfg(test)]
mod tests {
    use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
    use foundry_proto::settings::SharedSettings;

    use super::*;
    use crate::factory::vims::{FakeVims, Reply};

    fn ask() -> TurnOn {
        TurnOn {
            owner: "Trilogy-Care".into(),
            repo: "Trilogy-Care/portal".into(),
            login: "tomkaczocha".into(),
            template: "portal".into(),
            gate_template: None,
        }
    }

    const LINKED: &str =
        r#"{"installations":[{"account":{"login":"Trilogy-Care"},"login":"tomkaczocha"}]}"#;

    fn template(repo: &str, extra: &str) -> Reply {
        Reply::ok(format!(
            r#"{{"template":{{"name":"t","sources":[{{"repo":"{repo}","path":"/w/portal"}}]{extra}}}}}"#
        ))
    }

    fn fake(templates: &[Reply]) -> FakeVims {
        let fake = FakeVims::new();
        fake.on("github", Reply::ok(LINKED));
        for reply in templates {
            fake.on("templates show", reply.clone());
        }
        fake
    }

    fn refusal(fake: &FakeVims, ask: &TurnOn) -> String {
        check_turn_on(fake, ask).expect_err("refused")
    }

    #[test]
    fn a_login_vims_names_for_the_owner_and_a_template_with_the_repo_pass() {
        let fake = fake(&[template("trilogy-care/portal", "")]);
        assert_eq!(check_turn_on(&fake, &ask()), Ok(()));
    }

    #[test]
    fn a_source_given_as_a_url_matches_without_case_and_without_a_git_suffix() {
        for repo in [
            "https://github.com/trilogy-care/PORTAL.git",
            "git@github.com:Trilogy-Care/portal.git",
            "Trilogy-Care/portal.git",
        ] {
            let fake = fake(&[template(repo, "")]);
            assert_eq!(check_turn_on(&fake, &ask()), Ok(()), "{repo}");
        }
    }

    #[test]
    fn a_login_vims_does_not_name_for_the_owner_is_refused_naming_the_setting() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(r#"{"installations":[{"account":{"login":"Trilogy-Care"},"login":"someone"}]}"#),
        );
        let why = check_turn_on(&fake, &ask()).expect_err("refused");
        assert!(why.contains("host:vims.login"), "{why}");
        assert!(!why.contains("someone"), "{why}");
        // Nothing was asked of the template.
        assert_eq!(fake.calls().len(), 1);
    }

    #[test]
    fn an_owner_vims_names_no_login_for_is_refused() {
        let fake = FakeVims::new();
        fake.on(
            "github",
            Reply::ok(r#"{"installations":[{"account":{"login":"Other-Org"},"login":"tomkaczocha"}]}"#),
        );
        let why = check_turn_on(&fake, &ask()).expect_err("refused");
        assert!(why.contains("host:vims.login"), "{why}");
    }

    #[test]
    fn a_missing_template_is_refused_as_not_on_vims() {
        let fake = fake(&[Reply::refused("NOT_FOUND", "no template portal-secret")]);
        let why = refusal(&fake, &ask());
        assert!(why.contains("the template does not exist on Vims"), "{why}");
        assert!(!why.contains("portal-secret"), "{why}");
    }

    #[test]
    fn a_retired_template_is_refused() {
        let fake = fake(&[template("Trilogy-Care/portal", r#","retired":true"#)]);
        let why = refusal(&fake, &ask());
        assert!(why.contains("the template is retired"), "{why}");
    }

    #[test]
    fn a_template_without_the_repo_as_a_source_is_refused() {
        let fake = fake(&[template("Trilogy-Care/other", "")]);
        let why = refusal(&fake, &ask());
        assert!(
            why.contains("the template does not have the project's repo as its source"),
            "{why}"
        );
        assert!(!why.contains("other"), "{why}");
    }

    #[test]
    fn a_gate_template_is_checked_and_named_as_the_gate_template() {
        let mut gated = ask();
        gated.gate_template = Some("gate".into());
        let good = template("Trilogy-Care/portal", "");
        for (second, words) in [
            (
                Reply::refused("NOT_FOUND", ""),
                "the gate template does not exist on Vims",
            ),
            (
                template("Trilogy-Care/portal", r#","retired":true"#),
                "the gate template is retired",
            ),
            (
                template("Trilogy-Care/other", ""),
                "the gate template does not have the project's repo as its source",
            ),
        ] {
            let fake = fake(&[good.clone(), second]);
            let why = refusal(&fake, &gated);
            assert!(why.contains(words), "{why}");
        }
        assert_eq!(check_turn_on(&fake(&[good.clone(), good]), &gated), Ok(()));
    }

    #[test]
    fn a_vims_that_cannot_be_asked_is_refused_without_its_error_text() {
        let fake = fake(&[Reply::refused("PRECONDITION_FAILED", "token tok_secret rejected")]);
        let why = refusal(&fake, &ask());
        assert!(why.contains("Vims could not be asked"), "{why}");
        assert!(!why.contains("tok_secret"), "{why}");
        let none = FakeVims::new();
        let why = check_turn_on(&none, &ask()).expect_err("refused");
        assert!(why.contains("Vims could not be asked"), "{why}");
    }

    fn held_with(owners: &[&str], login: &str) -> SharedSettings {
        let mut held = SharedSettings::default();
        held.host.insert(
            HostKind::Vims,
            HostSettings::Vims(VimsSettings {
                owners: owners.iter().map(|o| (*o).to_owned()).collect(),
                login: login.into(),
                vcpu_limit: 8,
            }),
        );
        held
    }

    #[test]
    fn the_owners_and_login_are_the_held_settings_or_the_defaults() {
        let none = SharedSettings::default();
        assert_eq!(owners(&none), ["Trilogy-Care"]);
        assert_eq!(fleet_login(&none), "tomkaczocha");
        let held = held_with(&["Acme", "Other"], "robot");
        assert_eq!(owners(&held), ["Acme", "Other"]);
        assert_eq!(fleet_login(&held), "robot");
    }

    #[test]
    fn a_repo_is_allowed_when_its_owner_is_listed_in_any_case() {
        let held = held_with(&["acme"], "robot");
        assert!(allowed(&held, "https://github.com/ACME/portal.git"));
        assert!(!allowed(&held, "https://github.com/rawphp/portal"));
        assert!(!allowed(&held, "https://example.invalid/acme/portal.git"));
        assert_eq!(
            owner_of("git@github.com:Acme/portal.git").as_deref(),
            Some("Acme")
        );
        assert_eq!(owner_of("https://example.invalid/acme/portal"), None);
    }
}
