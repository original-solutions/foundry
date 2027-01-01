use foundry_proto::messages::PROJECT_LOGIN_SINCE;

use super::*;

const BEFORE_LOGIN: u16 = PROJECT_LOGIN_SINCE - 1;

fn with_login(n: u128, name: &str, login: Option<&str>) -> Project {
    Project {
        repo: "https://github.com/acme/shop".into(),
        login: login.map(str::to_owned),
        ..project(n, name)
    }
}

fn set(login: Option<&str>) -> Edit {
    Edit::SetProject {
        project: with_login(1, "shop", login),
    }
}

fn holding_at(project: Project, seq: u64, by: u128) -> SharedSettings {
    let mut held = base();
    held.seq = seq;
    held.stamps.insert(
        StampKey::Setting(SettingKey::Project(project.id)),
        Stamp { seq, by: id(by) },
    );
    held.projects = vec![project];
    held
}

fn refusal_text(speaks: u16) -> String {
    format!(
        "cannot pass a project's GitHub login on to {}, the acting coordinator, which speaks \
         protocol {speaks}: a project's GitHub login needs protocol {PROJECT_LOGIN_SINCE}",
        id(B)
    )
}

fn login_of(settings: &SharedSettings) -> Option<&str> {
    settings.projects[0].login.as_deref()
}

#[test]
fn an_add_naming_a_login_is_held_back_from_an_acting_coordinator_below_project_login_since() {
    let (_dir, coordinator) = alone();
    let held = base();
    let (with, without) = (set(Some("alice")), set(None));
    lock(&coordinator.speaks).insert(id(B), BEFORE_LOGIN);
    assert_eq!(
        coordinator.uncarried(id(B), &with, Held::of(&held, &with)),
        Some(BEFORE_LOGIN)
    );
    assert_eq!(
        coordinator.uncarried(id(B), &without, Held::of(&held, &without)),
        None
    );
    lock(&coordinator.speaks).insert(id(B), PROJECT_LOGIN_SINCE);
    assert_eq!(
        coordinator.uncarried(id(B), &with, Held::of(&held, &with)),
        None
    );
}

#[test]
fn a_held_back_login_is_refused_in_words_forwarded_or_own() {
    let (_dir, coordinator) = alone();
    let held = base();
    let edit = set(Some("alice"));
    for forwarded in [true, false] {
        let error = coordinator.held_back(
            &edit,
            id(B),
            BEFORE_LOGIN,
            forwarded,
            Held::of(&held, &edit),
        );
        let CoordinatorError::Refused { reason, field } = error else {
            panic!("{error:?}");
        };
        assert!(reason.ends_with(&refusal_text(BEFORE_LOGIN)), "{reason}");
        assert_eq!(field, None);
    }
}

#[test]
fn a_rename_carrying_the_login_already_held_goes_to_an_older_acting_coordinator() {
    let (_dir, coordinator) = alone();
    let held = holding_at(with_login(1, "shop", Some("alice")), 1, A);
    let rename = Edit::SetProject {
        project: with_login(1, "store", Some("alice")),
    };
    lock(&coordinator.speaks).insert(id(B), BEFORE_LOGIN);
    assert_eq!(
        coordinator.uncarried(id(B), &rename, Held::of(&held, &rename)),
        None
    );
}

#[tokio::test]
async fn a_rename_with_no_login_keeps_the_login_whoever_sent_it() {
    for speaks in [Some(BEFORE_LOGIN), Some(PROJECT_LOGIN_SINCE), None] {
        let (_dir, coordinator) = alone_with(&[with_login(1, "shop", Some("alice"))]);
        let sender = MachineId::random();
        if let Some(speaks) = speaks {
            lock(&coordinator.speaks).insert(sender, speaks);
        }
        coordinator
            .edit_from(
                Some(sender),
                Instant::now(),
                EditId::random(),
                Edit::SetProject {
                    project: with_login(1, "store", None),
                },
            )
            .await
            .unwrap();
        let stored = coordinator.held().await.unwrap();
        assert_eq!(
            stored.projects,
            [with_login(1, "store", Some("alice"))],
            "{speaks:?}"
        );
    }
}

#[tokio::test]
async fn a_project_given_another_repo_does_not_keep_the_login_of_the_one_before() {
    let (_dir, coordinator) = alone_with(&[with_login(1, "shop", Some("alice"))]);
    coordinator.edit(set_project(1, "shop")).await.unwrap();
    assert_eq!(coordinator.held().await.unwrap().projects[0].login, None);
}

#[test]
fn a_copy_from_an_older_machine_keeps_the_login_whichever_copy_is_newer() {
    for (ours, theirs) in [(5, 4), (4, 5), (5, 5)] {
        let held = holding_at(with_login(1, "shop", Some("alice")), ours, A);
        let copy = holding_at(with_login(1, "store", None), theirs, B);
        for speak in [BEFORE_LOGIN, PROJECT_LOGIN_SINCE] {
            let merged = with_copy(&held, speak, copy.clone());
            assert_eq!(login_of(&merged), Some("alice"), "{ours} {theirs} {speak}");
        }
        assert_eq!(login_of(&merged(&held, &copy)), Some("alice"));
        assert_eq!(login_of(&merged(&copy, &held)), Some("alice"));
    }
}

#[test]
fn a_rename_an_older_coordinator_numbered_lands_and_the_login_stays() {
    let held = holding_at(with_login(1, "shop", Some("alice")), 4, A);
    let copy = holding_at(with_login(1, "store", None), 5, B);
    let merged = with_copy(&held, BEFORE_LOGIN, copy);
    assert_eq!(merged.projects, [with_login(1, "store", Some("alice"))]);
}

#[test]
fn a_copy_that_names_another_repo_does_not_take_the_login() {
    let held = holding_at(with_login(1, "shop", Some("alice")), 4, A);
    let copy = holding_at(project(1, "shop"), 5, B);
    assert_eq!(login_of(&merged(&held, &copy)), None);
}

#[test]
fn two_logins_named_for_one_project_settle_on_the_newer_one() {
    let first = holding_at(with_login(1, "shop", Some("alice")), 4, A);
    let second = holding_at(with_login(1, "shop", Some("bob")), 5, B);
    assert_eq!(login_of(&merged(&first, &second)), Some("bob"));
}

#[test]
fn a_kept_or_lost_project_an_older_machine_sent_back_keeps_its_login() {
    let key = SettingKey::Project(project(1, "").id);
    let item = |login: Option<&str>| Overwritten {
        kept: Some(SettingValue::Project(with_login(1, "store", login))),
        lost: Some(SettingValue::Project(with_login(1, "shop", login))),
        lost_stamp: Stamp { seq: 4, by: id(B) },
    };
    let side = |login: Option<&str>| {
        let mut side = holding_at(with_login(1, "store", login), 5, A);
        side.overwritten.insert(key.clone(), item(login));
        side.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 6, by: id(A) },
        );
        side.seq = 6;
        side
    };
    let (ours, theirs) = (side(Some("alice")), side(None));
    for out in [merged(&ours, &theirs), merged(&theirs, &ours)] {
        assert_eq!(out.overwritten[&key], item(Some("alice")));
    }
}

#[test]
fn an_older_machine_handing_our_copy_back_without_its_logins_changes_nothing() {
    let key = SettingKey::Project(project(1, "").id);
    let side = |login: Option<&str>| {
        let mut side = holding_at(with_login(1, "store", login), 5, A);
        side.overwritten.insert(
            key.clone(),
            Overwritten {
                kept: Some(SettingValue::Project(with_login(1, "store", login))),
                lost: Some(SettingValue::Project(with_login(1, "shop", login))),
                lost_stamp: Stamp { seq: 4, by: id(B) },
            },
        );
        side.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 6, by: id(A) },
        );
        side.seq = 6;
        side
    };
    let held = side(Some("alice"));
    let mut after = held.clone();
    for _ in 0..3 {
        let mut echo = side(None);
        echo.seq = after.seq;
        after = with_copy(&after, BEFORE_LOGIN, echo);
        assert_eq!(after, held);
    }
}

#[test]
fn a_rename_from_an_older_coordinator_is_taken_at_the_number_it_came_with() {
    let held = holding_at(with_login(1, "shop", Some("alice")), 4, A);
    let mut copy = holding_at(with_login(1, "store", None), 5, B);
    copy.seen = [(id(A), 4), (id(B), 5)].into();
    assert_eq!(with_copy(&held, BEFORE_LOGIN, copy).seq, 5);
}
