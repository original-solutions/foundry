use super::*;
use crate::secrets::{GITHUB_DEFAULT, github_logins, github_token};
use foundry_proto::factory::{FactorySettings, ProjectDefaults};

const OLD: &str = "ghp_OLDtokenVALUE0123456789";

fn save_project_default(daemon: &Daemon, login: &str) {
    let mut store = daemon.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.factory = Some(FactorySettings {
        project_defaults: Some(ProjectDefaults {
            login: login.into(),
            ..ProjectDefaults::default()
        }),
        ..FactorySettings::default()
    });
    assert!(store.apply_settings(settings).unwrap());
}

fn project_default(daemon: &Daemon) -> String {
    let settings = daemon.store.lock().unwrap().settings().unwrap();
    settings.factory.unwrap().project_defaults.unwrap().login
}

#[tokio::test]
async fn a_token_saved_for_the_project_defaults_spelling_is_the_one_its_runs_find() {
    let daemon = Daemon::new(TURN).await;
    daemon.secrets.set(GITHUB_DEFAULT, "FM_BOT").unwrap();
    daemon.secrets.set("github:FM_BOT", OLD).unwrap();
    save_project_default(&daemon, "fm_bot");

    let reply = daemon
        .settings(
            &daemon.store_path("secrets"),
            &secret("github:fm_bot", TOKEN),
            false,
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);

    let found = github_token(&*daemon.secrets, &project_default(&daemon)).unwrap();
    assert!(found.as_deref() == Some(TOKEN), "not the token just saved");
    assert_eq!(github_logins(&*daemon.secrets).unwrap(), ["FM_BOT"]);
}
