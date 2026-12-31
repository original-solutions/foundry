use foundry_proto::factory::{
    FactorySettings, Follows, PoolMode, Priority, ProjectDefaults, ProjectFactory,
};
use foundry_proto::messages::PROJECT_DEFAULTS_SINCE;

use super::director_login_older::{acting_peer, portal, sent_edits};
use super::*;

const BEFORE_DEFAULTS: u16 = PROJECT_DEFAULTS_SINCE - 1;

fn on_github(n: u128, name: &str) -> Project {
    Project {
        repo: format!("https://github.com/rawphp/{name}"),
        ..project(n, name)
    }
}

fn defaults(login: &str, on: bool, priority: Priority) -> ProjectDefaults {
    ProjectDefaults {
        login: login.into(),
        on,
        priority,
    }
}

fn set_defaults(defaults: ProjectDefaults) -> Edit {
    Edit::SetFactory {
        settings: FactorySettings {
            project_defaults: Some(defaults),
            ..FactorySettings::default()
        },
    }
}

fn factory(logins: &[&str], on: bool, priority: Priority, follows: Follows) -> ProjectFactory {
    ProjectFactory {
        on,
        logins: logins.iter().map(|login| (*login).to_owned()).collect(),
        priority,
        follows,
        ..ProjectFactory::default()
    }
}

fn edit_of(project: &Project, factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: project.id,
        factory,
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    }
}

fn factory_of(settings: &SharedSettings, project: &Project) -> ProjectFactory {
    settings.project_factory[&project.id].clone()
}

fn followers_hold_their_defaults(settings: &SharedSettings) {
    let Some(defaults) = defaults_of(settings) else {
        return;
    };
    for (project, factory) in &settings.project_factory {
        assert_eq!(
            factory.clone().followed(defaults),
            *factory,
            "{project} under {defaults:?}"
        );
    }
}

fn held_with(projects: &[(Project, ProjectFactory)], set: ProjectDefaults) -> SharedSettings {
    let mut held = base();
    for (project, _) in projects {
        held = numbered(
            &held,
            &Edit::SetProject {
                project: project.clone(),
            },
            id(A),
        );
    }
    held = numbered(&held, &set_defaults(set), id(A));
    for (project, factory) in projects {
        held = numbered(&held, &edit_of(project, factory.clone()), id(A));
    }
    held
}

fn seeded_with(projects: &[Project]) -> (tempfile::TempDir, Arc<Coordinator>) {
    let (dir, coordinator) = alone_with(projects);
    {
        let mut store = lock(&coordinator.store);
        let held = store.settings().unwrap();
        store
            .apply_settings(merge::seeded(&held, coordinator.me))
            .unwrap();
    }
    (dir, coordinator)
}

fn priority_only() -> Follows {
    Follows {
        priority: true,
        ..Follows::default()
    }
}

#[test]
fn a_default_change_sets_every_follower_and_leaves_one_that_overrides_with_the_same_value() {
    let (p, q) = (on_github(7, "p"), on_github(8, "q"));
    let held = held_with(
        &[
            (
                p.clone(),
                factory(&["bot"], true, Priority::High, Follows::ALL),
            ),
            (
                q.clone(),
                factory(&["bot"], true, Priority::High, Follows::default()),
            ),
        ],
        defaults("bot", true, Priority::High),
    );
    let next = numbered(
        &held,
        &set_defaults(defaults("new-bot", true, Priority::Low)),
        id(A),
    );
    assert_eq!(
        factory_of(&next, &p),
        factory(&["new-bot"], true, Priority::Low, Follows::ALL)
    );
    assert_eq!(
        factory_of(&next, &q),
        factory(&["bot"], true, Priority::High, Follows::default())
    );
    let at = next.stamps[&StampKey::Setting(SettingKey::ProjectFactory(p.id))];
    assert_eq!(
        at,
        Stamp {
            seq: next.seq,
            by: id(A)
        }
    );
    assert_eq!(next.factory_seen.get(&id(A)), Some(&next.seq));
    followers_hold_their_defaults(&next);
}

#[test]
fn an_override_that_equals_a_changed_default_follows_it_and_one_on_an_unchanged_default_stays() {
    let (p, q) = (on_github(7, "p"), on_github(8, "q"));
    let held = held_with(
        &[
            (
                p.clone(),
                factory(&["bot"], true, Priority::Low, Follows::default()),
            ),
            (
                q.clone(),
                factory(&["bot"], true, Priority::High, Follows::default()),
            ),
        ],
        defaults("bot", true, Priority::High),
    );
    let next = numbered(
        &held,
        &set_defaults(defaults("bot", true, Priority::Low)),
        id(A),
    );
    assert_eq!(
        factory_of(&next, &p),
        factory(
            &["bot"],
            true,
            Priority::Low,
            Follows {
                login: false,
                on: false,
                priority: true
            }
        )
    );
    assert_eq!(
        factory_of(&next, &q),
        factory(&["bot"], true, Priority::High, Follows::default())
    );
    followers_hold_their_defaults(&next);
}

#[test]
fn a_follower_of_a_disabled_default_is_paused_and_keeps_its_switch() {
    let p = on_github(7, "p");
    let follows = Follows {
        on: true,
        ..Follows::default()
    };
    let held = held_with(
        &[(
            p.clone(),
            factory(&["bot"], true, Priority::Normal, follows),
        )],
        defaults("bot", true, Priority::Normal),
    );
    let next = numbered(
        &held,
        &set_defaults(defaults("bot", false, Priority::Normal)),
        id(A),
    );
    let stored = factory_of(&next, &p);
    assert!(stored.on && stored.paused, "{stored:?}");
}

#[test]
fn seeding_reads_the_most_used_login_the_majority_switch_and_normal() {
    let projects = [
        on_github(1, "a"),
        on_github(2, "b"),
        on_github(3, "c"),
        on_github(4, "d"),
    ];
    let mut held = base();
    held.projects = projects.to_vec();
    let mut put = |n: usize, factory: ProjectFactory| {
        held.project_factory.insert(projects[n].id, factory);
    };
    put(
        0,
        factory(&["bot-b"], true, Priority::Normal, Follows::default()),
    );
    put(
        1,
        factory(&["bot-a"], true, Priority::High, Follows::default()),
    );
    put(
        2,
        factory(
            &["Bot-A", "second"],
            true,
            Priority::Normal,
            Follows::default(),
        ),
    );
    assert_eq!(
        seeded_defaults(&held),
        defaults("bot-a", true, Priority::Normal)
    );

    held.project_factory.remove(&projects[2].id);
    assert_eq!(
        seeded_defaults(&held).login,
        "bot-b",
        "a tie goes to the first project"
    );
    assert!(
        seeded_defaults(&held).on,
        "two of four disabled is no majority"
    );
    held.project_factory
        .get_mut(&projects[1].id)
        .unwrap()
        .paused = true;
    assert_eq!(
        seeded_defaults(&held),
        defaults("bot-b", false, Priority::Normal)
    );
    held.project_factory.clear();
    assert_eq!(
        seeded_defaults(&held),
        defaults("", false, Priority::Normal)
    );

    put_all(
        &mut held,
        &projects,
        [
            factory(
                &["one", "two", "TWO"],
                true,
                Priority::Normal,
                Follows::default(),
            ),
            factory(&["one"], true, Priority::Normal, Follows::default()),
            factory(
                &["two", "three"],
                true,
                Priority::Normal,
                Follows::default(),
            ),
            ProjectFactory {
                paused: true,
                ..factory(
                    &["three", "three"],
                    true,
                    Priority::Normal,
                    Follows::default(),
                )
            },
        ],
    );
    assert_eq!(
        seeded_defaults(&held).login,
        "one",
        "one and two tie; one is listed first"
    );
    held.project_factory
        .get_mut(&projects[1].id)
        .unwrap()
        .paused = true;
    assert_eq!(
        seeded_defaults(&held).login,
        "two",
        "a paused project counts no login"
    );
}

fn put_all(held: &mut SharedSettings, projects: &[Project], factories: [ProjectFactory; 4]) {
    for (project, factory) in projects.iter().zip(factories) {
        held.project_factory.insert(project.id, factory);
    }
}

#[test]
fn seeding_makes_each_project_follow_the_settings_that_equal_the_defaults() {
    let (a, b, c) = (on_github(1, "a"), on_github(2, "b"), on_github(3, "c"));
    let mut held = base();
    held.projects = vec![a.clone(), b.clone(), c.clone()];
    held.project_factory.insert(
        a.id,
        factory(&["bot"], true, Priority::Normal, Follows::default()),
    );
    held.project_factory.insert(
        b.id,
        factory(&["other"], true, Priority::High, Follows::default()),
    );
    let seeded = seeded_defaults(&held);
    let next = numbered(&held, &set_defaults(seeded.clone()), id(A));
    assert_eq!(factory_of(&next, &a).follows, Follows::ALL);
    assert_eq!(
        factory_of(&next, &b).follows,
        Follows {
            on: true,
            ..Follows::default()
        }
    );
    let fresh = factory_of(&next, &c);
    assert_eq!(
        fresh.follows,
        Follows {
            login: true,
            on: false,
            priority: true
        }
    );
    assert_eq!(fresh.logins, vec!["bot".to_owned()]);
    assert_eq!(factory_of(&next, &b).logins, vec!["other".to_owned()]);
    followers_hold_their_defaults(&next);
}

#[tokio::test]
async fn seeding_changes_no_value_of_a_project_whose_flags_were_set_before_it() {
    let projects = [on_github(1, "a"), on_github(2, "b"), on_github(3, "c")];
    let (_dir, coordinator) = alone_with(&projects);
    let mine = factory(&["ops"], true, Priority::High, Follows::ALL);
    let bot = factory(&["bot"], true, Priority::Normal, Follows::default());
    for (project, sent) in projects.iter().zip([mine.clone(), bot.clone(), bot]) {
        coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                edit_of(project, sent),
            )
            .await
            .unwrap();
    }
    assert!(coordinator.keep_project_defaults().await.unwrap());
    let held = coordinator.held().await.unwrap();
    assert_eq!(
        defaults_of(&held),
        Some(&defaults("bot", true, Priority::Normal))
    );
    let follows = Follows {
        on: true,
        ..Follows::default()
    };
    assert_eq!(
        factory_of(&held, &projects[0]),
        ProjectFactory { follows, ..mine }
    );
}

#[tokio::test]
async fn a_project_with_a_stand_in_login_keeps_both_when_its_first_becomes_the_default() {
    let two = factory(&["bot", "ops"], true, Priority::Normal, Follows::default());
    let p = on_github(1, "a");
    let (_dir, coordinator) = alone_with(std::slice::from_ref(&p));
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(&p, two.clone()),
        )
        .await
        .unwrap();
    assert!(coordinator.keep_project_defaults().await.unwrap());
    let seeded = coordinator.held().await.unwrap();
    assert_eq!(defaults_of(&seeded).unwrap().login, "bot");
    let other = held_with(
        &[(p.clone(), two.clone())],
        defaults("other", true, Priority::Normal),
    );
    let to_bot = set_defaults(defaults("bot", true, Priority::Normal));
    for (why, settings) in [
        ("seeded", seeded),
        ("a default change", numbered(&other, &to_bot, id(A))),
    ] {
        let kept = factory_of(&settings, &p);
        assert_eq!(kept.logins, two.logins, "{why}");
        assert!(!kept.follows.login, "{why}");
    }
}

#[tokio::test]
async fn seeding_runs_once() {
    let (_dir, coordinator) = alone_with(&[on_github(1, "a")]);
    assert!(coordinator.keep_project_defaults().await.unwrap());
    let first = coordinator.held().await.unwrap();
    assert_eq!(
        defaults_of(&first),
        Some(&defaults("", false, Priority::Normal))
    );
    assert!(coordinator.keep_project_defaults().await.unwrap());
    assert_eq!(coordinator.held().await.unwrap().seq, first.seq);
}

#[tokio::test]
async fn a_machine_with_no_projects_seeds_nothing_and_says_what_it_waits_for() {
    let (_dir, coordinator) = alone();
    assert!(!coordinator.keep_project_defaults().await.unwrap());
    assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
    let made = coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            set_defaults(defaults("bot", true, Priority::Low)),
        )
        .await;
    let Err(CoordinatorError::Conflict { reason, .. }) = made else {
        panic!("{made:?}");
    };
    let why = "they are not set yet, and it sets them once there is a project";
    assert!(reason.contains(why), "{reason}");
}

#[test]
fn a_machine_that_seeded_before_it_joined_changes_nothing_a_person_set_in_the_fleet() {
    let p = on_github(7, "p");
    let mut lone = base();
    lone.projects = vec![on_github(9, "own")];
    lone.seq = 50;
    let joiner = merge::seeded(&lone, id(B));
    let all = factory(&["bot"], true, Priority::High, Follows::ALL);
    let set = held_with(
        &[(p.clone(), all.clone())],
        defaults("bot", true, Priority::High),
    );
    let fleet = numbered(
        &set,
        &set_fleet(&set, |settings| {
            settings.paused = true;
            settings.max_runs = 7;
        }),
        id(A),
    );
    assert!(joiner.seq > fleet.seq);
    for (first, second) in [(&fleet, &joiner), (&joiner, &fleet)] {
        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
        let settled = normalized(&met, id(A)).unwrap_or(met);
        assert_eq!(fleet_of(&settled), fleet_of(&fleet));
        assert_eq!(factory_of(&settled, &p), all);
    }
}

#[derive(Clone, Copy, Debug)]
enum Defaulted {
    NotYet,
    Seeded,
    Chosen(Priority),
}

fn lone_fleet(n: u128, stored: &ProjectFactory, is: Defaulted) -> (Project, SharedSettings) {
    let p = on_github(n, "p");
    let mut held = base();
    held.projects = vec![p.clone()];
    held.project_factory.insert(p.id, stored.clone());
    if matches!(is, Defaulted::NotYet) {
        return (p, held);
    }
    let mut held = merge::seeded(&held, id(n));
    if let Defaulted::Chosen(priority) = is {
        let now = ProjectDefaults {
            priority,
            ..defaults_of(&held).unwrap().clone()
        };
        held = numbered(&held, &set_defaults(now), id(n));
    }
    (p, held)
}

#[test]
fn fleets_that_seeded_apart_and_then_join_change_no_projects_values() {
    let none = Follows::default();
    let stored = [
        factory(&["bot"], true, Priority::Normal, none),
        factory(&["tom"], true, Priority::Normal, Follows::ALL),
        factory(&[], false, Priority::Normal, none),
        factory(&["ops"], false, Priority::High, Follows::ALL),
    ];
    let states = [
        Defaulted::NotYet,
        Defaulted::Seeded,
        Defaulted::Chosen(Priority::Low),
        Defaulted::Chosen(Priority::High),
    ];
    let meet = |mine: &SharedSettings, theirs: &SharedSettings| {
        let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
        normalized(&met, id(A)).unwrap_or(met)
    };
    let sides = || {
        stored
            .iter()
            .flat_map(|s| states.iter().map(move |is| (s, *is)))
    };
    for ((ours, we), (theirs, they)) in sides().flat_map(|a| sides().map(move |b| (a, b))) {
        let (p, fleet) = lone_fleet(7, ours, we);
        let (q, joiner) = lone_fleet(9, theirs, they);
        let mut sent = factory_of(&fleet, &p);
        sent.director = "boss".into();
        let directed = numbered(&fleet, &edit_of(&p, sent.clone()), id(A));
        sent.model = "haiku".into();
        let remodelled = numbered(&fleet, &edit_of(&p, sent), id(A));
        let at_m = meet(&joiner, &fleet);
        let at_b = meet(&fleet, &joiner);
        assert_eq!(
            (defaults_of(&at_b), at_b.defaults_origin),
            (defaults_of(&at_m), at_m.defaults_origin)
        );
        let mut all = vec![at_m.clone(), at_b.clone()];
        for apart in [&fleet, &directed, &remodelled] {
            let at_a = meet(apart, &at_b);
            all.extend([
                meet(&at_b, apart),
                meet(&at_a, &at_m),
                meet(&at_m, &at_a),
                meet(&at_a, apart),
                meet(&at_a, &joiner),
                meet(&joiner, &at_a),
                at_a,
            ]);
        }
        let before = [factory_of(&fleet, &p), factory_of(&joiner, &q)];
        for met in &all {
            let after = [factory_of(met, &p), factory_of(met, &q)];
            for (was, now) in before.iter().zip(&after) {
                assert_eq!(
                    (&now.logins, now.enabled(), now.priority),
                    (&was.logins, was.enabled(), was.priority),
                    "{we:?} {they:?}: {was:?} became {now:?}"
                );
            }
            assert_eq!(normalized(met, id(A)), None);
        }
    }
}

#[test]
fn a_new_project_follows_all_three_unless_its_repo_cannot_have_its_factory_on() {
    let held = numbered(
        &base(),
        &set_defaults(defaults("bot", true, Priority::High)),
        id(A),
    );
    let gh = on_github(7, "p");
    let next = numbered(
        &held,
        &Edit::SetProject {
            project: gh.clone(),
        },
        id(A),
    );
    let mut on = factory(&["bot"], true, Priority::High, Follows::ALL);
    assert_eq!(factory_of(&next, &gh), on);
    let local = project(8, "q");
    let next = numbered(
        &held,
        &Edit::SetProject {
            project: local.clone(),
        },
        id(A),
    );
    on.on = false;
    on.follows.on = false;
    assert_eq!(factory_of(&next, &local), on);
    let none = numbered(
        &base(),
        &Edit::SetProject {
            project: gh.clone(),
        },
        id(A),
    );
    assert!(!none.project_factory.contains_key(&gh.id));
}

#[test]
fn renaming_a_project_with_no_factory_settings_gives_it_none() {
    let gh = on_github(7, "p");
    let held = held_with(&[], defaults("bot", true, Priority::High));
    let held = SharedSettings {
        projects: vec![gh.clone()],
        ..held
    };
    let renamed = Project {
        name: "q".into(),
        ..gh.clone()
    };
    let next = numbered(
        &held,
        &Edit::SetProject {
            project: renamed.clone(),
        },
        id(A),
    );
    assert_eq!(next.projects, vec![renamed]);
    assert!(!next.project_factory.contains_key(&gh.id));
}

#[test]
fn a_new_project_under_a_blank_default_login_starts_off_and_does_not_follow_factory() {
    let held = numbered(
        &base(),
        &set_defaults(defaults("", true, Priority::High)),
        id(A),
    );
    let gh = on_github(7, "p");
    let next = numbered(
        &held,
        &Edit::SetProject {
            project: gh.clone(),
        },
        id(A),
    );
    let stored = factory_of(&next, &gh);
    assert!(!stored.on);
    assert!(stored.logins.is_empty());
    assert_eq!(
        stored.follows,
        Follows {
            on: false,
            ..Follows::ALL
        }
    );
}

fn unseeded_beside(peer: MachineId) -> SharedSettings {
    let mut held = base();
    held.machines = vec![SettingsMachine {
        id: peer,
        name: "peer".into(),
        address: "100.64.0.9".into(),
        key: Hex::default(),
    }];
    held.projects = vec![on_github(1, "a")];
    held.seq += 1;
    held
}

fn list(coordinator: &Coordinator, peer: MachineId) {
    let mut store = lock(&coordinator.store);
    let mut held = unseeded_beside(peer);
    held.seq += store.settings().unwrap().seq;
    held.priority = vec![coordinator.me, peer];
    store.apply_settings(held).unwrap();
    drop(store);
    lock(&coordinator.taken).insert(peer, Instant::now());
}

#[tokio::test(start_paused = true)]
async fn the_seeding_loop_waits_for_a_listed_machine_that_is_offline_even_one_heard_before() {
    let (_dir, coordinator) = alone();
    list(&coordinator, id(B));
    let seeding = tokio::spawn(super::super::keep_project_defaults(Arc::clone(
        &coordinator,
    )));
    tokio::time::sleep(KEEP_DEFAULTS_EVERY * 3 + STEP).await;
    assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
    seeding.abort();
}

#[tokio::test]
async fn the_defaults_are_seeded_while_every_listed_machine_is_online() {
    let (_dir, coordinator, peer, _there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
    list(&coordinator, peer);
    assert!(coordinator.keep_project_defaults().await.unwrap());
    assert!(defaults_of(&coordinator.held().await.unwrap()).is_some());
}

#[tokio::test(start_paused = true)]
async fn a_machine_no_longer_listed_holds_no_seeding_back() {
    let (_dir, coordinator) = alone();
    let mut held = unseeded_beside(id(B));
    held.machines.clear();
    lock(&coordinator.store).apply_settings(held).unwrap();
    assert!(coordinator.keep_project_defaults().await.unwrap());
}

#[test]
fn defaults_a_copy_lost_on_an_older_build_come_back_from_the_side_that_holds_them() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let older = stripped(&held);
    let upgraded = numbered(
        &older,
        &set_fleet(&older, |settings| settings.max_runs = 4),
        id(B),
    );
    for merged in [
        with_copy(&held, PROJECT_DEFAULTS_SINCE, upgraded.clone()),
        with_copy(&upgraded, PROJECT_DEFAULTS_SINCE, held.clone()),
    ] {
        assert_eq!(defaults_of(&merged), defaults_of(&held));
        assert_eq!(fleet_of(&merged).max_runs, 4);
    }
}

#[test]
fn a_default_change_an_upgraded_machine_dropped_is_not_undone_by_one_that_missed_it() {
    let p = on_github(7, "p");
    let behind = one_follower(&p);
    for change in [
        defaults("bot", false, Priority::High),
        defaults("a-bot", true, Priority::High),
        defaults("z-bot", true, Priority::High),
        defaults("bot", true, Priority::Low),
    ] {
        let full = numbered(&behind, &set_defaults(change.clone()), id(A));
        let upgraded = stripped(&full);
        let woke = with_copy(&behind, PROJECT_DEFAULTS_SINCE, upgraded);
        assert_eq!(factory_stamp(&woke), factory_stamp(&full));
        assert_eq!(defaults_of(&woke), defaults_of(&behind));
        let kept = normalized(&woke, id(9)).unwrap_or_else(|| woke.clone());
        assert_eq!(factory_of(&kept, &p).enabled(), change.on, "{change:?}");
        for theirs in [&woke, &kept] {
            for (first, second) in [(theirs, &full), (&full, theirs)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                assert_eq!(defaults_of(&met), Some(&change));
                let settled = normalized(&met, id(A)).unwrap_or(met);
                assert_eq!(factory_of(&settled, &p).enabled(), change.on, "{change:?}");
                followers_hold_their_defaults(&settled);
            }
        }
    }
}

#[test]
fn a_flag_lost_with_a_default_change_an_older_machine_passed_on_comes_back() {
    let p = on_github(7, "p");
    let alone = [
        (
            Follows {
                login: true,
                ..Follows::default()
            },
            defaults("z-bot", true, Priority::High),
        ),
        (
            Follows {
                on: true,
                ..Follows::default()
            },
            defaults("bot", false, Priority::High),
        ),
        (priority_only(), defaults("bot", true, Priority::Low)),
    ];
    for (follows, now) in alone {
        let was = defaults("bot", true, Priority::High);
        let held = held_with(
            &[(
                p.clone(),
                factory(&["tom"], false, Priority::Normal, Follows::default()),
            )],
            was.clone(),
        );
        let one = ProjectFactory {
            follows,
            ..factory_of(&held, &p)
        }
        .followed(&was);
        let behind = numbered(&held, &edit_of(&p, one), id(A));
        assert_eq!(factory_of(&behind, &p).follows, follows);
        let full = numbered(&behind, &set_defaults(now), id(A));
        let woke = with_copy(&behind, PROJECT_DEFAULTS_SINCE, stripped(&full));
        assert_eq!(factory_of(&woke, &p).follows, Follows::default());
        for (first, second) in [(&woke, &full), (&full, &woke)] {
            let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
            assert_eq!(factory_of(&met, &p), factory_of(&full, &p));
            assert_eq!(normalized(&met, id(A)), None);
        }
    }
}

#[test]
fn a_value_set_on_an_older_machine_stays_when_a_copy_that_still_follows_comes_back() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let older = stripped(&held);
    for set in [
        factory(&["ann"], true, Priority::High, Follows::default()),
        factory(&["bot"], false, Priority::High, Follows::default()),
        factory(&["bot"], true, Priority::Low, Follows::default()),
    ] {
        let on_b = numbered(&older, &edit_of(&p, set.clone()), id(B));
        let taken = with_copy(&held, PROJECT_DEFAULTS_SINCE, on_b);
        let own = factory_of(&taken, &p);
        assert_eq!((&own.logins, own.on), (&set.logins, set.on));
        assert_eq!(own.priority, set.priority);
        for (first, second) in [(&taken, &held), (&held, &taken)] {
            let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
            assert_eq!(factory_of(&met, &p), own);
            assert_eq!(normalized(&met, id(A)), None);
        }
    }
}

#[test]
fn a_default_change_and_another_fleet_edit_made_apart_both_hold() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let on_a = numbered(
        &held,
        &set_defaults(defaults("bot", false, Priority::High)),
        id(A),
    );
    let on_b = numbered(
        &held,
        &set_fleet(&held, |settings| settings.max_runs = 3),
        id(B),
    );
    let on_b = numbered(
        &on_b,
        &set_fleet(&on_b, |settings| settings.max_runs = 4),
        id(B),
    );
    assert!(factory_stamp(&on_b) > factory_stamp(&on_a));
    for (first, second) in [(&on_a, &on_b), (&on_b, &on_a)] {
        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
        assert_eq!(fleet_of(&met).max_runs, 4);
        assert_eq!(defaults_of(&met), defaults_of(&on_a));
    }
}

#[test]
fn a_fleet_edit_overwritten_by_a_default_change_it_did_not_see_shows_the_default_that_holds() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let runs = numbered(
        &held,
        &set_fleet(&held, |settings| settings.max_runs = 4),
        id(B),
    );
    let mut changed = held.clone();
    for priority in [Priority::Normal, Priority::Low] {
        changed = numbered(
            &changed,
            &set_defaults(defaults("bot", true, priority)),
            id(A),
        );
    }
    for (first, second) in [(&runs, &changed), (&changed, &runs)] {
        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
        assert_eq!(defaults_of(&met), defaults_of(&changed));
        let Some(SettingValue::Factory(lost)) = met.overwritten[&SettingKey::Factory].lost.clone()
        else {
            panic!("no overwritten item: {:?}", met.overwritten);
        };
        assert_eq!(lost.max_runs, 4);
        assert_eq!(lost.project_defaults.as_ref(), defaults_of(&changed));
    }
}

#[test]
fn a_kept_factory_brings_back_the_stamp_of_its_defaults() {
    let held = one_follower(&on_github(7, "p"));
    assert_ne!(held.defaults_stamp, Stamp::NONE);
    assert_ne!(held.defaults_origin, Stamp::NONE);
    let mut copy = numbered(
        &held,
        &set_defaults(defaults("bot", false, Priority::High)),
        id(A),
    );
    assert_ne!(copy.defaults_stamp, held.defaults_stamp);
    copy.defaults_origin = Stamp::NONE;
    keep_family(&held, &mut copy, Family::Factory);
    assert_eq!(copy.defaults_stamp, held.defaults_stamp);
    assert_eq!(copy.defaults_origin, held.defaults_origin);
}

#[test]
fn of_two_default_changes_made_apart_the_later_holds_and_the_other_shows_as_overwritten() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let earlier = numbered(
        &held,
        &set_defaults(defaults("bot", true, Priority::Low)),
        id(A),
    );
    let earlier = numbered(
        &earlier,
        &set_fleet(&earlier, |settings| settings.max_runs = 4),
        id(A),
    );
    let mut later = held.clone();
    for login in ["one", "two", "three"] {
        later = numbered(
            &later,
            &set_defaults(defaults(login, true, Priority::High)),
            id(B),
        );
    }
    for (first, second) in [(&earlier, &later), (&later, &earlier)] {
        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
        assert_eq!(defaults_of(&met), defaults_of(&later));
        let Some(SettingValue::Factory(lost)) = met.overwritten[&SettingKey::Factory].lost.clone()
        else {
            panic!("no overwritten item: {:?}", met.overwritten);
        };
        assert_eq!(lost.project_defaults.as_ref(), defaults_of(&earlier));
    }
}

fn copy_edited_on_b(
    held: &SharedSettings,
    project: &Project,
    value: ProjectFactory,
) -> SharedSettings {
    numbered(&stripped(held), &edit_of(project, value), id(B))
}

fn low_then_high(p: &Project) -> [SharedSettings; 2] {
    let before = held_with(
        &[(
            p.clone(),
            factory(&["bot"], true, Priority::Low, priority_only()),
        )],
        defaults("bot", true, Priority::Low),
    );
    let held = numbered(
        &before,
        &set_defaults(defaults("bot", true, Priority::High)),
        id(A),
    );
    [before, held]
}

fn renamed_on_b(before: &SharedSettings, p: &Project) -> SharedSettings {
    ["one", "two"]
        .into_iter()
        .fold(stripped(before), |copy, director| {
            let factory = ProjectFactory {
                director: director.into(),
                ..factory_of(&copy, p)
            };
            numbered(&copy, &edit_of(p, factory), id(B))
        })
}

#[test]
fn a_copy_from_an_older_machine_with_a_stale_value_leaves_the_flag_on_and_the_value_at_the_default()
{
    let p = on_github(7, "p");
    let [before, held] = low_then_high(&p);
    let (merged, _) = with_copy_among(
        &held,
        BEFORE_DEFAULTS,
        renamed_on_b(&before, &p),
        &a_new_b_old(),
    );
    assert_eq!(factory_of(&merged, &p).follows, priority_only());
    assert_eq!(factory_of(&merged, &p).director, "two");
    assert_eq!(defaults_of(&merged), defaults_of(&held));
    let next = normalized(&merged, id(A)).expect("the follower is put back");
    assert_eq!(factory_of(&next, &p).priority, Priority::High);
    assert_eq!(next.seq, merged.seq + 1);
    assert!(normalized(&next, id(A)).is_none());
}

#[test]
fn a_value_a_person_changed_on_an_older_machine_that_had_the_current_one_holds() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let was = factory_of(&held, &p);
    for (changed, follows) in [
        (
            ProjectFactory {
                paused: true,
                ..was.clone()
            },
            Follows {
                on: false,
                ..Follows::ALL
            },
        ),
        (
            ProjectFactory {
                logins: vec!["own".into()],
                ..was.clone()
            },
            Follows {
                login: false,
                ..Follows::ALL
            },
        ),
        (
            ProjectFactory {
                priority: Priority::Low,
                ..was.clone()
            },
            Follows {
                priority: false,
                ..Follows::ALL
            },
        ),
        (
            ProjectFactory {
                director: "dora".into(),
                ..was.clone()
            },
            Follows::ALL,
        ),
    ] {
        let wanted = ProjectFactory {
            follows,
            ..changed.clone()
        };
        let theirs = copy_edited_on_b(&held, &p, changed);
        let (merged, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs.clone(), &a_new_b_old());
        assert_eq!(factory_of(&merged, &p), wanted);
        assert!(normalized(&merged, id(A)).is_none());
        let (again, _) = with_copy_among(&merged, BEFORE_DEFAULTS, theirs, &a_new_b_old());
        assert_eq!(again, merged);
        for (first, second) in [(&merged, &held), (&held, &merged)] {
            let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
            assert_eq!(factory_of(&met, &p), wanted);
        }
    }
}

#[test]
fn a_project_turned_off_on_an_older_machine_stays_off_beside_a_later_edit_that_did_not_see_it() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let was = factory_of(&held, &p);
    let paused = ProjectFactory {
        paused: true,
        ..was.clone()
    };
    let theirs = copy_edited_on_b(&held, &p, paused);
    let (off, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs, &a_new_b_old());
    let unaware = ["one", "two"].into_iter().fold(held, |copy, director| {
        let factory = ProjectFactory {
            director: director.into(),
            ..was.clone()
        };
        numbered(&copy, &edit_of(&p, factory), id(9))
    });
    for (first, second) in [(&off, &unaware), (&unaware, &off)] {
        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
        let met = normalized(&met, id(A)).unwrap_or(met);
        assert!(!factory_of(&met, &p).enabled());
        assert_eq!(factory_of(&met, &p).director, "two");
    }
}

#[test]
fn a_follower_whose_login_an_older_copy_of_the_same_change_lost_still_follows() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let mut theirs = stripped(&held);
    theirs
        .project_factory
        .get_mut(&p.id)
        .unwrap()
        .logins
        .clear();
    let (merged, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs, &a_new_b_old());
    assert_eq!(factory_of(&merged, &p).follows, Follows::ALL);
    let settled = normalized(&merged, id(A)).unwrap_or(merged);
    assert_eq!(factory_of(&settled, &p), factory_of(&held, &p));
}

#[test]
fn copies_passed_to_and_from_an_older_machine_keep_their_number_once_seeded() {
    let held = one_follower(&on_github(7, "p"));
    let (mut newer, mut older) = (held.clone(), stripped(&held));
    for exchange in 0..5 {
        older = stripped(&merge(&older, &stripped(&newer)));
        newer = with_copy(&newer, BEFORE_DEFAULTS, older.clone());
        assert_eq!(newer, held, "exchange {exchange}");
        assert_eq!(older.seq, held.seq, "exchange {exchange}");
    }
}

#[tokio::test]
async fn the_acting_machine_puts_a_follower_back_when_it_takes_an_older_copy() {
    let p = on_github(7, "p");
    let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
    let mut copies = Vec::new();
    for edit in [
        set_defaults(defaults("bot", true, Priority::Low)),
        edit_of(&p, factory(&["bot"], true, Priority::Low, priority_only())),
        set_defaults(defaults("bot", true, Priority::High)),
    ] {
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
        copies.push(coordinator.held().await.unwrap());
    }
    let older = renamed_on_b(&copies[1], &p);
    coordinator
        .take_settings(id(B), BEFORE_DEFAULTS, older)
        .await
        .unwrap();
    let after = coordinator.held().await.unwrap();
    assert_eq!(
        factory_of(&after, &p),
        ProjectFactory {
            director: "two".into(),
            ..factory(&["bot"], true, Priority::High, priority_only())
        }
    );
    followers_hold_their_defaults(&after);
}

async fn edited_from_older(sent: ProjectFactory) -> ProjectFactory {
    let p = on_github(7, "p");
    let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
    for edit in [
        set_defaults(defaults("bot", true, Priority::High)),
        edit_of(&p, factory(&["bot"], true, Priority::High, Follows::ALL)),
    ] {
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    let peer = MachineId::random();
    lock(&coordinator.speaks).insert(peer, BEFORE_DEFAULTS);
    coordinator
        .edit_from(
            Some(peer),
            Instant::now(),
            EditId::random(),
            edit_of(&p, sent),
        )
        .await
        .unwrap();
    factory_of(&coordinator.held().await.unwrap(), &p)
}

#[tokio::test]
async fn an_edit_from_an_older_machine_that_changes_a_followed_value_turns_only_that_flag_off() {
    let stored =
        edited_from_older(factory(&["bot"], true, Priority::Low, Follows::default())).await;
    assert_eq!(
        stored,
        factory(
            &["bot"],
            true,
            Priority::Low,
            Follows {
                priority: false,
                ..Follows::ALL
            }
        )
    );
    let stored = edited_from_older(ProjectFactory {
        paused: true,
        ..factory(&["bot"], true, Priority::High, Follows::default())
    })
    .await;
    assert_eq!(
        stored.follows,
        Follows {
            on: false,
            ..Follows::ALL
        }
    );
    assert!(stored.paused);
    let kept = edited_from_older(factory(&["bot"], true, Priority::High, Follows::default())).await;
    assert_eq!(kept.follows, Follows::ALL);
}

#[tokio::test]
async fn an_edit_from_an_older_machine_that_leaves_priority_out_keeps_following_it() {
    let p = on_github(7, "p");
    let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
    let peer = MachineId::random();
    lock(&coordinator.speaks).insert(peer, BEFORE_DEFAULTS);
    let director_only = Edit::SetProjectFactory {
        project: p.id,
        factory: ProjectFactory {
            director: "boss".into(),
            ..factory(&["bot"], true, Priority::Normal, Follows::default())
        },
        fields: Vec::new(),
        keeps: KeptFactory {
            priority: true,
            ..KeptFactory::default()
        },
    };
    for (from, edit) in [
        (None, set_defaults(defaults("bot", true, Priority::High))),
        (
            None,
            edit_of(&p, factory(&["bot"], true, Priority::High, Follows::ALL)),
        ),
        (Some(peer), director_only),
    ] {
        coordinator
            .edit_from(from, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    let stored = factory_of(&coordinator.held().await.unwrap(), &p);
    assert_eq!(stored.director, "boss");
    assert_eq!(stored.priority, Priority::High);
    assert_eq!(stored.follows, Follows::ALL);
}

#[test]
fn an_edit_a_default_changed_under_is_refused_when_the_default_breaks_it() {
    let gh = on_github(7, "p");
    let local = project(8, "q");
    let naming_boss = ProjectFactory {
        director: "boss".into(),
        ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
    };
    let turned_on = factory(&["bot"], true, Priority::Normal, Follows::ALL);
    let left_off = ProjectFactory {
        paused: true,
        ..factory(&["bot"], false, Priority::Normal, Follows::ALL)
    };
    for (p, login, sent, at) in [
        (&gh, "boss", &naming_boss, Some(field::DIRECTOR)),
        (&gh, "", &turned_on, Some(field::LOGINS)),
        (&local, "bot", &left_off, Some(field::ON)),
        (&gh, "bot", &naming_boss, None),
        (&gh, "ops", &turned_on, None),
        (&gh, "bot", &left_off, None),
    ] {
        let mut held = base();
        held.projects = vec![p.clone()];
        held.factory = Some(FactorySettings {
            project_defaults: Some(defaults(login, true, Priority::Normal)),
            ..FactorySettings::default()
        });
        let kept = keep_unnamed(&held, &mut edit_of(p, sent.clone()), None);
        assert_eq!(
            kept.err().and_then(|refusal| refusal.field),
            at,
            "{login} {sent:?}"
        );
    }
}

async fn edited_leaving_follows_out(sent: ProjectFactory) -> ProjectFactory {
    edited_unnaming(sent, Follows::ALL).await
}

async fn edited_unnaming(sent: ProjectFactory, unnamed: Follows) -> ProjectFactory {
    let p = on_github(7, "p");
    let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
    let leaving_follows_out = Edit::SetProjectFactory {
        project: p.id,
        factory: sent,
        fields: Vec::new(),
        keeps: KeptFactory {
            follows: unnamed,
            ..KeptFactory::default()
        },
    };
    for edit in [
        set_defaults(defaults("bot", true, Priority::High)),
        edit_of(&p, factory(&["bot"], true, Priority::High, Follows::ALL)),
        leaving_follows_out,
    ] {
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    factory_of(&coordinator.held().await.unwrap(), &p)
}

#[tokio::test]
async fn an_edit_that_leaves_follows_out_and_changes_a_followed_value_keeps_it_and_turns_that_flag_off()
 {
    let changed =
        edited_leaving_follows_out(factory(&["ops"], true, Priority::High, Follows::default()))
            .await;
    assert_eq!(
        changed,
        factory(
            &["ops"],
            true,
            Priority::High,
            Follows {
                login: false,
                ..Follows::ALL
            }
        )
    );
    let same =
        edited_leaving_follows_out(factory(&["bot"], true, Priority::High, Follows::default()))
            .await;
    assert_eq!(same.follows, Follows::ALL);
}

fn fleet_of(settings: &SharedSettings) -> FactorySettings {
    settings.factory.clone().unwrap()
}

fn set_fleet(held: &SharedSettings, change: impl FnOnce(&mut FactorySettings)) -> Edit {
    let mut settings = fleet_of(held);
    change(&mut settings);
    Edit::SetFactory { settings }
}

fn stripped(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE_DEFAULTS);
    if let Some(fleet) = copy.factory.as_mut() {
        fleet.project_defaults = None;
    }
    for factory in copy.project_factory.values_mut() {
        factory.follows = Follows::default();
    }
    copy.own_stamps.clear();
    copy.defaults_stamp = Stamp::NONE;
    copy.defaults_origin = Stamp::NONE;
    copy
}

fn a_new_b_old() -> BTreeMap<MachineId, u16> {
    BTreeMap::from([(id(A), PROJECT_DEFAULTS_SINCE), (id(B), BEFORE_DEFAULTS)])
}

fn one_follower(p: &Project) -> SharedSettings {
    held_with(
        &[(
            p.clone(),
            factory(&["bot"], true, Priority::High, Follows::ALL),
        )],
        defaults("bot", true, Priority::High),
    )
}

fn factory_stamp(settings: &SharedSettings) -> Stamp {
    settings.stamps[&StampKey::Setting(SettingKey::Factory)]
}

#[test]
fn a_fleet_setting_an_older_machine_numbered_is_taken_and_the_defaults_are_kept() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let older = stripped(&held);
    let theirs = numbered(
        &older,
        &set_fleet(&older, |settings| settings.max_runs = 4),
        id(B),
    );
    let (merged, _) = with_copy_among(&held, BEFORE_DEFAULTS, theirs, &a_new_b_old());
    assert_eq!(fleet_of(&merged).max_runs, 4);
    assert_eq!(defaults_of(&merged), defaults_of(&held));
    assert_eq!(factory_of(&merged, &p), factory_of(&held, &p));
}

#[test]
fn a_default_change_an_older_machine_relays_waits_for_the_copy_that_carries_it() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let full = numbered(
        &held,
        &set_defaults(defaults("new-bot", true, Priority::High)),
        id(A),
    );
    let (relayed, _) = with_copy_among(&held, BEFORE_DEFAULTS, stripped(&full), &a_new_b_old());
    assert_eq!(defaults_of(&relayed), defaults_of(&held));
    assert_eq!(factory_stamp(&relayed), factory_stamp(&held));
    let taken = with_copy(&relayed, PROJECT_DEFAULTS_SINCE, full.clone());
    assert_eq!(defaults_of(&taken), defaults_of(&full));
    assert_eq!(factory_of(&taken, &p), factory_of(&full, &p));
}

#[test]
fn a_pool_change_an_older_machine_relays_waits_for_the_copy_that_carries_it() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let full = numbered(
        &held,
        &set_fleet(&held, |settings| settings.pool = PoolMode::DeferBulk),
        id(A),
    );
    let (relayed, _) = with_copy_among(&held, BEFORE_DEFAULTS, stripped(&full), &a_new_b_old());
    assert_eq!(fleet_of(&relayed).pool, PoolMode::Ignore);
    assert_eq!(relayed.pool_stamp, held.pool_stamp);
    let taken = with_copy(&relayed, PROJECT_DEFAULTS_SINCE, full);
    assert_eq!(fleet_of(&taken).pool, PoolMode::DeferBulk);
}

#[test]
fn a_change_an_older_machine_makes_over_a_default_change_it_dropped_waits_for_the_full_copy() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let full = numbered(
        &held,
        &set_defaults(defaults("bot", true, Priority::Low)),
        id(A),
    );
    let older = stripped(&full);
    let theirs = numbered(
        &older,
        &set_fleet(&older, |settings| settings.max_runs = 4),
        id(B),
    );
    let (behind, refused) = with_copy_among(&held, BEFORE_DEFAULTS, theirs.clone(), &a_new_b_old());
    assert!(refused.contains(&SettingKey::Factory), "{refused:?}");
    assert_eq!(factory_stamp(&behind), factory_stamp(&held));
    assert_eq!(defaults_of(&behind), defaults_of(&held));

    let (ahead, _) = with_copy_among(&full, BEFORE_DEFAULTS, theirs, &a_new_b_old());
    assert_eq!(fleet_of(&ahead).max_runs, 4);
    for (first, second) in [(&behind, &ahead), (&ahead, &behind)] {
        let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
        assert_eq!(fleet_of(&met).max_runs, 4);
        assert_eq!(defaults_of(&met), defaults_of(&full));
        assert_eq!(factory_of(&met, &p), factory_of(&full, &p));
    }
}

#[test]
fn an_edit_made_without_a_relayed_change_that_was_refused_shows_it_as_overwritten() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let full = numbered(
        &held,
        &set_fleet(&held, |settings| settings.paused = true),
        id(A),
    );
    let (behind, _) = with_copy_among(&held, BEFORE_DEFAULTS, stripped(&full), &a_new_b_old());
    assert!(!fleet_of(&behind).paused);
    let edited = numbered(
        &behind,
        &set_fleet(&behind, |settings| settings.max_runs = 4),
        id(9),
    );
    let met = with_copy(&edited, PROJECT_DEFAULTS_SINCE, full);
    let Some(SettingValue::Factory(lost)) = met
        .overwritten
        .get(&SettingKey::Factory)
        .and_then(|item| item.lost.clone())
    else {
        panic!("no overwritten item: {:?}", met.overwritten);
    };
    assert!(lost.paused);
}

#[tokio::test]
async fn a_default_change_before_the_seeding_is_refused_and_names_who_may_have_seeded() {
    let (_offline_dir, offline) = alone();
    list(&offline, id(B));
    let (_online_dir, online, peer, _there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
    list(&online, peer);
    for (coordinator, why) in [
        (
            offline,
            "they are not set yet, and may already be set on peer, which it cannot \
                     reach now",
        ),
        (
            online,
            "they are not set yet, and it sets them itself within about a minute",
        ),
    ] {
        let before = coordinator.held().await.unwrap();
        assert_eq!(defaults_of(&before), None);
        let made = coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                set_defaults(defaults("bot", true, Priority::Low)),
            )
            .await;
        let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
            panic!("{made:?}");
        };
        assert_eq!(field.as_deref(), Some("project_defaults"));
        assert!(reason.contains(why), "{reason}");
        assert_eq!(coordinator.held().await.unwrap(), before);
        coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                Edit::SetFactory {
                    settings: FactorySettings {
                        max_runs: 4,
                        ..FactorySettings::default()
                    },
                },
            )
            .await
            .unwrap();
    }
}

fn director_changed_by_an_older_build(held: &SharedSettings, p: &Project) -> SharedSettings {
    let mut older = stripped(held);
    for factory in older.project_factory.values_mut() {
        factory.model.clear();
        factory.effort.clear();
    }
    let mut sent = factory_of(&older, p);
    sent.director = "boss".into();
    numbered(&older, &edit_of(p, sent), id(B))
}

#[test]
fn a_projects_own_settings_an_older_build_dropped_come_back_once_it_is_upgraded() {
    let p = on_github(7, "p");
    let own = ProjectFactory {
        model: "haiku".into(),
        effort: "low".into(),
        ..factory(&["bot"], true, Priority::High, Follows::ALL)
    };
    let held = held_with(
        &[(p.clone(), own.clone())],
        defaults("bot", true, Priority::High),
    );
    let mut theirs = director_changed_by_an_older_build(&held, &p);
    let wanted = ProjectFactory {
        director: "boss".into(),
        ..own
    };
    for edited_since in [false, true] {
        if edited_since {
            let mut raised = factory_of(&theirs, &p);
            raised.priority = Priority::Low;
            theirs = numbered(&theirs, &edit_of(&p, raised), id(B));
        }
        for (first, second) in [(&held, &theirs), (&theirs, &held)] {
            let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
            let mut wanted = wanted.clone();
            if edited_since {
                wanted.priority = Priority::Low;
                wanted.follows.priority = false;
            }
            assert_eq!(factory_of(&met, &p), wanted);
        }
    }
}

#[test]
fn a_projects_own_settings_a_person_cleared_stay_cleared() {
    let p = on_github(7, "p");
    let own = |model: &str, effort: &str, follows| ProjectFactory {
        model: model.into(),
        effort: effort.into(),
        ..factory(&["bot"], true, Priority::High, follows)
    };
    let not = |unset: fn(&mut Follows)| {
        let mut follows = Follows::ALL;
        unset(&mut follows);
        follows
    };
    let only = |set: fn(&mut Follows)| {
        let mut follows = Follows::default();
        set(&mut follows);
        follows
    };
    for (was, now) in [
        (own("haiku", "", Follows::ALL), own("", "", Follows::ALL)),
        (own("", "low", Follows::ALL), own("", "", Follows::ALL)),
        (
            own("", "", only(|f| f.login = true)),
            own("", "", Follows::default()),
        ),
        (
            own("", "", only(|f| f.on = true)),
            own("", "", Follows::default()),
        ),
        (
            own("", "", only(|f| f.priority = true)),
            own("", "", Follows::default()),
        ),
        (
            own("", "", Follows::ALL),
            own("", "", not(|f| f.on = false)),
        ),
    ] {
        let held = held_with(
            &[(p.clone(), was.clone())],
            defaults("bot", true, Priority::High),
        );
        let cleared = numbered(&held, &edit_of(&p, now.clone()), id(A));
        let paused = ProjectFactory {
            director: "boss".into(),
            ..now.clone()
        };
        let later = numbered(&cleared, &edit_of(&p, paused.clone()), id(B));
        for (newer, wanted) in [(&cleared, &now), (&later, &paused)] {
            for (first, second) in [(&held, newer), (newer, &held)] {
                let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
                assert_eq!(&factory_of(&met, &p), wanted, "from {was:?}");
                assert_eq!(met.own_stamps, newer.own_stamps);
            }
        }
        let set_again = numbered(&later, &edit_of(&p, was.clone()), id(A));
        let theirs = director_changed_by_an_older_build(&set_again, &p);
        let met = with_copy(&set_again, PROJECT_DEFAULTS_SINCE, theirs);
        assert_eq!(
            factory_of(&met, &p),
            ProjectFactory {
                director: "boss".into(),
                ..was
            }
        );
    }
}

#[test]
fn a_default_change_on_one_side_and_a_projects_own_change_on_the_other_both_hold() {
    let p = on_github(7, "p");
    let was = defaults("bot", true, Priority::High);
    let now = defaults("ops", false, Priority::Low);
    let held = held_with(
        &[(
            p.clone(),
            factory(&["bot"], true, Priority::High, Follows::ALL),
        )],
        was,
    );
    let own = ProjectFactory {
        model: "haiku".into(),
        ..factory(&["bot"], true, Priority::High, Follows::ALL)
    };
    let overridden = ProjectFactory {
        model: "haiku".into(),
        ..factory(&["mine"], true, Priority::Normal, Follows::default())
    };
    let following = ProjectFactory {
        paused: true,
        logins: vec!["ops".into()],
        priority: Priority::Low,
        ..own.clone()
    };
    for (sent, wanted) in [(own, following), (overridden.clone(), overridden)] {
        let edited = numbered(&held, &edit_of(&p, sent), id(B));
        let mut ahead = held.clone();
        ahead.seq = edited.seq;
        let changed = numbered(&ahead, &set_defaults(now.clone()), id(A));
        for (first, second) in [(&edited, &changed), (&changed, &edited)] {
            let met = with_copy(first, PROJECT_DEFAULTS_SINCE, second.clone());
            assert_eq!(factory_of(&met, &p), wanted);
            let again = with_copy(&met, PROJECT_DEFAULTS_SINCE, changed.clone());
            assert_eq!(factory_of(&again, &p), wanted);
        }
    }
}

fn met_all_round(copies: &[SharedSettings]) -> Vec<SharedSettings> {
    let mut met = copies.to_vec();
    for _ in copies {
        for to in 0..met.len() {
            for from in 0..met.len() {
                met[to] = with_copy(&met[to], PROJECT_DEFAULTS_SINCE, met[from].clone());
            }
        }
    }
    met
}

fn in_any_order(copies: &[SharedSettings; 3]) -> Vec<Vec<SharedSettings>> {
    [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
    .into_iter()
    .map(|order| order.into_iter().map(|at| copies[at].clone()).collect())
    .collect()
}

#[test]
fn a_model_set_beside_an_edit_that_did_not_see_it_is_kept_on_every_machine() {
    let p = on_github(7, "p");
    let held = one_follower(&p);
    let mut own = factory_of(&held, &p);
    own.model = "haiku".into();
    let set = numbered(&held, &edit_of(&p, own.clone()), id(B));
    for by in [A, 9] {
        let mut unaware = factory_of(&held, &p);
        unaware.director = "boss".into();
        let newer = numbered(&held, &edit_of(&p, unaware.clone()), id(by));
        let both = ProjectFactory {
            director: "boss".into(),
            ..own.clone()
        };
        let key = StampKey::Setting(SettingKey::ProjectFactory(p.id));
        let wins = newer.stamps[&key] > set.stamps[&key];
        for copies in in_any_order(&[newer, set.clone(), set.clone()]) {
            for met in met_all_round(&copies) {
                let wanted = if wins { &both } else { &own };
                assert_eq!(&factory_of(&met, &p), wanted, "{by}");
                let key = SettingKey::ProjectFactory(p.id);
                assert!(met.overwritten.contains_key(&key));
            }
        }
    }
}

#[test]
fn a_model_a_person_cleared_stays_cleared_when_an_older_build_drops_that_it_was() {
    let p = on_github(7, "p");
    let own = ProjectFactory {
        model: "haiku".into(),
        ..factory(&["bot"], true, Priority::High, Follows::ALL)
    };
    let asleep = held_with(
        &[(p.clone(), own.clone())],
        defaults("bot", true, Priority::High),
    );
    let now = ProjectFactory {
        model: String::new(),
        follows: priority_only(),
        ..own
    };
    let cleared = numbered(&asleep, &edit_of(&p, now.clone()), id(A));
    let upgraded = director_changed_by_an_older_build(&cleared, &p);
    for copies in in_any_order(&[asleep, cleared, upgraded]) {
        for met in met_all_round(&copies) {
            let wanted = ProjectFactory {
                director: "boss".into(),
                ..now.clone()
            };
            assert_eq!(factory_of(&met, &p), wanted);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_takes_over_puts_followers_back_to_the_defaults_with_no_copy_or_edit() {
    let p = on_github(7, "p");
    let (_dir, coordinator) = alone();
    let mut held = one_follower(&p);
    held.project_factory.get_mut(&p.id).unwrap().logins = vec!["x".into()];
    lock(&coordinator.store).apply_settings(held).unwrap();
    let keeping = tokio::spawn(super::super::keep_project_defaults(Arc::clone(
        &coordinator,
    )));
    tokio::time::sleep(KEEP_DEFAULTS_EVERY + STEP).await;
    let after = coordinator.held().await.unwrap();
    assert_eq!(factory_of(&after, &p).logins, ["bot"]);
    assert_eq!(factory_of(&after, &p).follows, Follows::ALL);
    tokio::time::sleep(KEEP_DEFAULTS_EVERY * 2).await;
    assert_eq!(coordinator.held().await.unwrap(), after);
    assert!(!keeping.is_finished());
}

#[tokio::test]
async fn an_edit_that_names_one_flag_keeps_the_others_the_project_follows() {
    let unnamed_but_login = Follows {
        login: false,
        ..Follows::ALL
    };
    for (sent, wanted) in [
        (
            factory(&["ops"], true, Priority::High, Follows::default()),
            factory(
                &["ops"],
                true,
                Priority::High,
                Follows {
                    login: false,
                    ..Follows::ALL
                },
            ),
        ),
        (
            factory(
                &["stale"],
                true,
                Priority::High,
                Follows {
                    login: true,
                    ..Follows::default()
                },
            ),
            factory(&["bot"], true, Priority::High, Follows::ALL),
        ),
        (
            factory(
                &["bot"],
                true,
                Priority::Low,
                Follows {
                    login: true,
                    ..Follows::default()
                },
            ),
            factory(
                &["bot"],
                true,
                Priority::Low,
                Follows {
                    priority: false,
                    ..Follows::ALL
                },
            ),
        ),
    ] {
        assert_eq!(edited_unnaming(sent, unnamed_but_login).await, wanted);
    }
}

#[tokio::test]
async fn a_fleet_save_that_names_no_defaults_goes_on_without_the_ones_held_here() {
    for speaks in [BEFORE_DEFAULTS, PROJECT_DEFAULTS_SINCE] {
        let (_dir, coordinator, _acting, mut there) = acting_peer(speaks).await;
        let held = coordinator.held().await.unwrap();
        lock(&coordinator.store)
            .apply_settings(numbered(
                &held,
                &set_defaults(defaults("old-bot", false, Priority::Normal)),
                id(A),
            ))
            .unwrap();
        let settings = FactorySettings {
            max_runs: 4,
            ..FactorySettings::default()
        };
        let task = tokio::spawn({
            let coordinator = Arc::clone(&coordinator);
            async move { coordinator.edit(Edit::SetFactory { settings }).await }
        });
        let until = Instant::now() + Duration::from_secs(5);
        let sent = loop {
            if let Some(sent) = sent_edits(&mut there).pop() {
                break sent;
            }
            assert!(!task.is_finished(), "the save ended unsent to {speaks}");
            assert!(Instant::now() < until, "the save was never sent on");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        task.abort();
        let Edit::SetFactory { settings } = sent else {
            panic!("{sent:?}");
        };
        assert_eq!(settings.project_defaults, None);
        assert_eq!(settings.max_runs, 4);
    }
}

#[tokio::test]
async fn an_edit_that_keeps_the_director_and_starts_to_follow_that_login_is_refused() {
    let p = on_github(7, "p");
    let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
    let own = ProjectFactory {
        director: "boss".into(),
        ..factory(&["bot"], true, Priority::Normal, Follows::default())
    };
    for edit in [
        set_defaults(defaults("other", true, Priority::Normal)),
        edit_of(&p, own.clone()),
        set_defaults(defaults("boss", true, Priority::Normal)),
    ] {
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    let before = factory_of(&coordinator.held().await.unwrap(), &p);
    let follows = Edit::SetProjectFactory {
        project: p.id,
        factory: ProjectFactory {
            director: String::new(),
            follows: Follows::ALL,
            ..own
        },
        fields: Vec::new(),
        keeps: KeptFactory {
            director: true,
            ..KeptFactory::default()
        },
    };
    let refused = coordinator
        .edit_from(None, Instant::now(), EditId::random(), follows)
        .await
        .unwrap_err();
    assert!(
        matches!(&refused, CoordinatorError::Refused { field, .. } | CoordinatorError::Conflict { field, .. } if field.as_deref() == Some("director")),
        "{refused:?}"
    );
    assert_eq!(factory_of(&coordinator.held().await.unwrap(), &p), before);
}

#[test]
fn defaults_and_follows_dropped_on_the_way_come_back_from_a_copy_of_the_same_change() {
    let p = on_github(7, "p");
    let full = one_follower(&p);
    let dropped = stripped(&full);
    for (held, copy) in [(&dropped, &full), (&full, &dropped)] {
        let merged = with_copy(held, PROJECT_DEFAULTS_SINCE, copy.clone());
        assert_eq!(defaults_of(&merged), defaults_of(&full));
        assert_eq!(factory_of(&merged, &p), factory_of(&full, &p));
    }
}

async fn seeded_alone(p: &Project) -> (tempfile::TempDir, Arc<Coordinator>) {
    let (dir, coordinator) = seeded_with(std::slice::from_ref(p));
    for edit in [
        set_defaults(defaults("bot", true, Priority::High)),
        edit_of(p, factory(&["bot"], true, Priority::High, Follows::ALL)),
    ] {
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    (dir, coordinator)
}

#[tokio::test]
async fn a_fleet_save_that_names_no_defaults_keeps_the_ones_held() {
    let p = on_github(7, "p");
    for speaks in [BEFORE_DEFAULTS, PROJECT_DEFAULTS_SINCE] {
        let (_dir, coordinator) = seeded_alone(&p).await;
        let held = coordinator.held().await.unwrap();
        let peer = MachineId::random();
        lock(&coordinator.speaks).insert(peer, speaks);
        coordinator
            .edit_from(
                Some(peer),
                Instant::now(),
                EditId::random(),
                set_fleet(&held, |settings| {
                    settings.max_runs = 4;
                    settings.project_defaults = None;
                }),
            )
            .await
            .unwrap();
        let after = coordinator.held().await.unwrap();
        assert_eq!(fleet_of(&after).max_runs, 4);
        assert_eq!(defaults_of(&after), defaults_of(&held));
        assert_eq!(factory_of(&after, &p), factory_of(&held, &p));
    }
}

#[test]
fn a_fleet_with_no_enabled_factory_seeds_disabled() {
    let mut held = base();
    held.projects.clear();
    assert_eq!(
        seeded_defaults(&held),
        defaults("", false, Priority::Normal)
    );
}

#[test]
fn a_project_whose_director_is_the_new_default_login_does_not_start_to_follow_it() {
    let p = on_github(7, "p");
    let q = on_github(8, "q");
    let director_only = ProjectFactory {
        director: "Boss".into(),
        ..ProjectFactory::default()
    };
    let boss = defaults("boss", true, Priority::Normal);
    let held = held_with(
        &[(p.clone(), director_only.clone())],
        defaults("bot", true, Priority::Normal),
    );
    let mut unseeded = base();
    unseeded.projects = vec![p.clone(), q.clone()];
    unseeded.project_factory = BTreeMap::from([
        (p.id, director_only),
        (
            q.id,
            factory(&["boss"], true, Priority::Normal, Follows::default()),
        ),
    ]);
    assert_eq!(seeded_defaults(&unseeded), boss);
    for held in [held, unseeded] {
        let next = numbered(&held, &set_defaults(boss.clone()), id(A));
        let stored = factory_of(&next, &p);
        assert!(stored.logins.is_empty(), "{stored:?}");
        assert!(!stored.follows.login, "{stored:?}");
    }
}

#[tokio::test]
async fn seeding_keeps_a_fleet_setting_a_peers_copy_brings_while_it_waits() {
    let (_dir, coordinator, _, _there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
    let peer = coordinator
        .peers
        .online()
        .into_iter()
        .find(|id| *id != coordinator.me)
        .unwrap();
    let held = {
        let mut store = lock(&coordinator.store);
        let mut settings = store.settings().unwrap();
        settings.priority = vec![coordinator.me, peer];
        settings.seq += 1;
        store.apply_settings(settings.clone()).unwrap();
        settings
    };
    let seeding = tokio::spawn({
        let coordinator = Arc::clone(&coordinator);
        async move { coordinator.keep_project_defaults().await }
    });
    tokio::time::sleep(STEP * 2).await;
    assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
    let paused = numbered(
        &held,
        &Edit::SetFactory {
            settings: FactorySettings {
                paused: true,
                max_runs: 1,
                ..FactorySettings::default()
            },
        },
        peer,
    );
    coordinator
        .take_settings(peer, PROJECT_DEFAULTS_SINCE, paused)
        .await
        .unwrap();
    if !seeding.await.unwrap().unwrap() {
        assert!(coordinator.keep_project_defaults().await.unwrap());
    }
    let after = coordinator.held().await.unwrap();
    assert!(defaults_of(&after).is_some());
    assert!(fleet_of(&after).paused);
    assert_eq!(fleet_of(&after).max_runs, 1);
}

#[tokio::test]
async fn a_machine_that_does_not_act_seeds_nothing_and_renumbers_no_follower() {
    let (_dir, coordinator, acting, mut there) = acting_peer(PROJECT_DEFAULTS_SINCE).await;
    assert!(!coordinator.keep_project_defaults().await.unwrap());
    assert_eq!(defaults_of(&coordinator.held().await.unwrap()), None);
    assert!(sent_edits(&mut there).is_empty());

    let held = coordinator.held().await.unwrap();
    let mut theirs = numbered(
        &held,
        &set_defaults(defaults("bot", true, Priority::High)),
        acting,
    );
    coordinator
        .take_settings(acting, PROJECT_DEFAULTS_SINCE, theirs.clone())
        .await
        .unwrap();
    let held = coordinator.held().await.unwrap();
    let director = ProjectFactory {
        director: "chief".into(),
        ..factory_of(&held, &portal())
    };
    theirs = numbered(&theirs, &edit_of(&portal(), director), acting);
    let unlike = theirs.project_factory.get_mut(&portal().id).unwrap();
    unlike.follows = priority_only();
    theirs.own_stamps.insert(
        portal().id,
        Stamp {
            seq: theirs.seq,
            by: acting,
        },
    );
    unlike.priority = Priority::Normal;
    let seq = theirs.seq;
    coordinator
        .take_settings(acting, PROJECT_DEFAULTS_SINCE, theirs)
        .await
        .unwrap();
    assert!(coordinator.keep_project_defaults().await.unwrap());
    let after = coordinator.held().await.unwrap();
    assert_eq!(factory_of(&after, &portal()).follows, priority_only());
    assert_eq!(factory_of(&after, &portal()).priority, Priority::Normal);
    assert_eq!(after.seq, seq);
    assert!(
        after
            .stamps
            .values()
            .all(|stamp| stamp.by != coordinator.me)
    );
}

#[tokio::test]
async fn a_default_login_a_follower_cannot_act_as_is_refused_whole_and_names_it() {
    for (login, why) in [
        (
            "boss",
            "would have its Director login boss as a factory login",
        ),
        ("", "would have its factory on with no login"),
    ] {
        let p = on_github(7, "portal");
        let (_dir, coordinator) = seeded_with(std::slice::from_ref(&p));
        for edit in [
            set_defaults(defaults("bot", true, Priority::Normal)),
            edit_of(
                &p,
                ProjectFactory {
                    director: "boss".into(),
                    ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
                },
            ),
        ] {
            coordinator
                .edit_from(None, Instant::now(), EditId::random(), edit)
                .await
                .unwrap();
        }
        let before = coordinator.held().await.unwrap();
        let made = coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                set_defaults(defaults(login, true, Priority::Normal)),
            )
            .await;
        let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
            panic!("{login:?}: {made:?}");
        };
        assert_eq!(field.as_deref(), Some("project_defaults"));
        assert!(
            reason.contains("\"portal\"") && reason.contains(why),
            "{reason}"
        );
        assert_eq!(coordinator.held().await.unwrap().seq, before.seq);
    }
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass the project defaults on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: the project defaults need protocol \
                 {PROJECT_DEFAULTS_SINCE}"
    )
}

#[tokio::test]
async fn a_save_of_a_default_a_flag_or_a_followed_value_while_an_older_machine_acts_is_refused() {
    let held_follows = Follows {
        priority: true,
        ..Follows::default()
    };
    let builder = |priority, follows| ProjectFactory {
        priority,
        follows,
        ..super::director_login_older::factory(&["builder"], "", "boss")
    };
    for edit in [
        set_defaults(defaults("bot", true, Priority::High)),
        edit_of(&portal(), builder(Priority::Normal, Follows::ALL)),
        edit_of(&portal(), builder(Priority::Low, held_follows)),
    ] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_DEFAULTS).await;
        {
            let mut store = lock(&coordinator.store);
            let mut settings = store.settings().unwrap();
            settings
                .project_factory
                .insert(portal().id, builder(Priority::Normal, held_follows));
            settings.seq += 1;
            store.apply_settings(settings).unwrap();
        }
        let made = coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit.clone())
            .await;
        let Err(CoordinatorError::Refused { reason, .. }) = made else {
            panic!("{edit:?}: {made:?}");
        };
        assert!(
            reason.ends_with(&refusal_text(acting, BEFORE_DEFAULTS)),
            "{reason}"
        );
        assert!(sent_edits(&mut there).is_empty());
    }
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE_DEFAULTS);
    let mut held = base();
    held.projects = vec![portal()];
    held.project_factory
        .insert(portal().id, builder(Priority::Normal, held_follows));
    let edit = edit_of(
        &portal(),
        ProjectFactory {
            paused: true,
            ..builder(Priority::Normal, held_follows)
        },
    );
    assert_eq!(
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
        None
    );
}

#[tokio::test]
async fn a_default_change_a_follower_cannot_take_is_refused_whole_and_names_it() {
    let (p, q) = (on_github(7, "portal"), on_github(8, "quay"));
    let (_dir, coordinator) = alone();
    let mut held = held_with(
        &[
            (
                p.clone(),
                factory(&["bot"], true, Priority::Normal, Follows::ALL),
            ),
            (
                q.clone(),
                factory(&["bot"], true, Priority::Normal, Follows::ALL),
            ),
        ],
        defaults("bot", true, Priority::Normal),
    );
    held.machines.clear();
    held.priority = vec![coordinator.me];
    held.project_host.insert(q.id, project_host("tpl"));
    lock(&coordinator.store).apply_settings(held).unwrap();
    let before = coordinator.held().await.unwrap();
    let made = coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            set_defaults(defaults("new-bot", true, Priority::Normal)),
        )
        .await;
    let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
        panic!("{made:?}");
    };
    assert_eq!(field.as_deref(), Some("project_defaults"));
    assert!(reason.contains("\"quay\""), "{reason}");
    let after = coordinator.held().await.unwrap();
    assert_eq!(after.seq, before.seq);
    assert_eq!(factory_of(&after, &p).logins, vec!["bot".to_owned()]);

    let local = project(9, "local");
    let (_dir, coordinator) = seeded_with(std::slice::from_ref(&local));
    for edit in [
        set_defaults(defaults("bot", false, Priority::Normal)),
        edit_of(
            &local,
            factory(&["bot"], false, Priority::Normal, Follows::ALL),
        ),
    ] {
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
    }
    let made = coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            set_defaults(defaults("bot", true, Priority::Normal)),
        )
        .await;
    let Err(CoordinatorError::Conflict { reason, .. }) = made else {
        panic!("{made:?}");
    };
    assert!(reason.contains("\"local\""), "{reason}");
}

fn unsound(project: &Project, factory: &ProjectFactory) -> bool {
    let turned_on = factory.on && !project.repo.starts_with("https://github.com/");
    (factory.on && factory.logins.is_empty())
        || turned_on
        || crate::secrets::lists_login(&factory.logins, &factory.director)
}

#[test]
fn two_changes_made_apart_never_leave_a_project_with_a_login_or_a_switch_it_cannot_take() {
    let p = on_github(7, "p");
    let local = project(3, "local");
    let off = ProjectFactory {
        on: false,
        ..factory(&["bot"], false, Priority::Normal, Follows::ALL)
    };
    let only_login = Follows {
        login: true,
        ..Follows::default()
    };
    let was = defaults("bot", false, Priority::Normal);
    let cases = [
        (
            "the new default is the Director login",
            &p,
            off.clone(),
            defaults("boss", false, Priority::Normal),
            ProjectFactory {
                director: "boss".into(),
                ..off.clone()
            },
        ),
        (
            "the default goes blank as the project is turned on",
            &p,
            off.clone(),
            defaults("", false, Priority::Normal),
            factory(&["bot"], true, Priority::Normal, only_login),
        ),
        (
            "the default turns on as a repo it cannot be on for is saved",
            &local,
            ProjectFactory {
                follows: only_login,
                ..off.clone()
            },
            defaults("bot", true, Priority::Normal),
            off.clone(),
        ),
    ];
    for (why, project, stored, now, sent) in cases {
        let held = held_with(&[(project.clone(), stored)], was.clone());
        for (first, second) in [(id(A), id(B)), (id(B), id(A))] {
            let edited = numbered(&held, &edit_of(project, sent.clone()), first);
            let changed = numbered(&held, &set_defaults(now.clone()), second);
            for (mine, theirs) in [(&edited, &changed), (&changed, &edited)] {
                let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
                let settled = normalized(&met, id(A)).unwrap_or(met);
                let kept = factory_of(&settled, project);
                assert!(!unsound(project, &kept), "{why}: {kept:?}");
                assert_eq!(kept.clone().followed(&now), kept, "{why}");
                assert_eq!(normalized(&settled, id(A)), None, "{why}");
            }
        }
    }
}

#[test]
fn a_project_turned_off_stays_off_when_the_login_named_with_it_cannot_be_kept() {
    let p = on_github(7, "p");
    let held = held_with(
        &[(
            p.clone(),
            factory(&["bot"], true, Priority::Normal, Follows::ALL),
        )],
        defaults("bot", true, Priority::Normal),
    );
    let only_priority = Follows {
        priority: true,
        ..Follows::default()
    };
    let turned_off = ProjectFactory {
        paused: true,
        ..factory(&["boss"], true, Priority::Normal, only_priority)
    };
    let directed = ProjectFactory {
        director: "boss".into(),
        ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
    };
    let off = numbered(&held, &edit_of(&p, turned_off), id(B));
    let director = numbered(&held, &edit_of(&p, directed), id(A));
    for (mine, theirs) in [(&off, &director), (&director, &off)] {
        let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
        let settled = normalized(&met, id(A)).unwrap_or(met);
        let kept = factory_of(&settled, &p);
        assert!(kept.paused, "{kept:?}");
        assert_eq!(kept.logins, vec!["bot".to_owned()]);
        assert_eq!(kept.director, "boss");
        assert!(!kept.follows.on);
    }
}

#[test]
fn an_older_peers_overwritten_factory_keeps_the_defaults_each_side_had() {
    let stored = defaults("ops", true, Priority::Low);
    let lost = defaults("bot", false, Priority::High);
    let side = |defaults: &ProjectDefaults| {
        Some(SettingValue::Factory(FactorySettings {
            project_defaults: Some(defaults.clone()),
            ..FactorySettings::default()
        }))
    };
    let lost_stamp = Stamp { seq: 1, by: id(B) };
    let mut held = held_with(&[], stored.clone());
    held.overwritten.insert(
        SettingKey::Factory,
        Overwritten {
            kept: side(&stored),
            lost: side(&lost),
            lost_stamp,
        },
    );
    held.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp { seq: 2, by: id(A) },
    );
    let sides = |settings: &SharedSettings| {
        let item = &settings.overwritten[&SettingKey::Factory];
        [&item.kept, &item.lost].map(|value| match value {
            Some(SettingValue::Factory(factory)) => factory.project_defaults.clone(),
            other => panic!("{other:?}"),
        })
    };
    let mut echo = held.for_protocol(BEFORE_DEFAULTS);
    let item = echo.overwritten.get_mut(&SettingKey::Factory).unwrap();
    for value in [&mut item.kept, &mut item.lost] {
        if let Some(SettingValue::Factory(factory)) = value {
            factory.project_defaults = None;
        }
    }
    let out = with_copy(&held, BEFORE_DEFAULTS, echo.clone());
    assert_eq!(sides(&out), [Some(stored.clone()), Some(lost)]);

    let mut other = echo;
    other.seq += 1;
    other
        .overwritten
        .get_mut(&SettingKey::Factory)
        .unwrap()
        .lost_stamp
        .seq = 2;
    other.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp {
            seq: other.seq,
            by: id(B),
        },
    );
    let out = with_copy(&held, BEFORE_DEFAULTS, other);
    assert_eq!(out.overwritten[&SettingKey::Factory].lost_stamp.seq, 2);
    assert_eq!(sides(&out), [Some(stored.clone()), Some(stored)]);
}

#[test]
fn a_turn_on_made_as_the_default_login_went_blank_stays_on_as_the_login_it_had() {
    let p = on_github(7, "p");
    let held = held_with(
        &[(
            p.clone(),
            factory(&["bot"], false, Priority::Normal, Follows::ALL),
        )],
        defaults("bot", false, Priority::Normal),
    );
    let only_login = Follows {
        login: true,
        ..Follows::default()
    };
    let turn_on = edit_of(&p, factory(&["bot"], true, Priority::Normal, only_login));
    let blank = set_defaults(defaults("", false, Priority::Normal));
    for (first, second) in [(id(A), id(B)), (id(B), id(A))] {
        let edited = numbered(&held, &turn_on, first);
        let changed = numbered(&held, &blank, second);
        for (mine, theirs) in [(&edited, &changed), (&changed, &edited)] {
            let met = with_copy(mine, PROJECT_DEFAULTS_SINCE, theirs.clone());
            let settled = normalized(&met, id(A)).unwrap_or(met);
            let kept = factory_of(&settled, &p);
            assert!(kept.enabled(), "{first:?}: {kept:?}");
            assert_eq!(kept.logins, ["bot"], "{first:?}");
        }
    }
}

#[test]
fn a_project_keeps_its_own_login_when_the_default_it_follows_is_one_it_cannot_take() {
    let p = on_github(7, "p");
    let on = ProjectFactory {
        director: "boss".into(),
        ..factory(&["bot"], true, Priority::Normal, Follows::ALL)
    };
    for login in ["boss", ""] {
        let mut held = held_with(
            &[(p.clone(), on.clone())],
            defaults("bot", true, Priority::Normal),
        );
        held.factory.as_mut().unwrap().project_defaults =
            Some(defaults(login, true, Priority::Low));
        let settled = normalized(&held, id(A)).unwrap();
        let follows = Follows {
            login: false,
            ..Follows::ALL
        };
        assert_eq!(
            factory_of(&settled, &p),
            ProjectFactory {
                follows,
                priority: Priority::Low,
                ..on.clone()
            },
            "{login:?}"
        );
        assert_eq!(settled.own_stamps[&p.id].seq, settled.seq);
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn coin(&mut self) -> bool {
        self.below(2) == 0
    }

    fn priority(&mut self) -> Priority {
        [Priority::High, Priority::Normal, Priority::Low][self.below(3) as usize]
    }

    fn login(&mut self) -> &'static str {
        ["", "bot", "other"][self.below(3) as usize]
    }
}

#[test]
fn every_follower_holds_its_default_after_any_save_merge_or_seeding() {
    let projects = [on_github(1, "a"), on_github(2, "b"), project(3, "c")];
    for seed in 1..=40_u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut held = base();
        held.projects = projects.to_vec();
        for step in 0..30 {
            let by = if rng.coin() { id(A) } else { id(B) };
            let project = &projects[rng.below(3) as usize];
            held = match rng.below(6) {
                0 if defaults_of(&held).is_none() => merge::seeded(&held, by),
                0 | 1 => {
                    let set = defaults(rng.login(), rng.coin(), rng.priority());
                    numbered(&held, &set_defaults(set), by)
                }
                2 => {
                    let follows = Follows {
                        login: rng.coin(),
                        on: rng.coin(),
                        priority: rng.coin(),
                    };
                    let login = rng.login();
                    let value = ProjectFactory {
                        director: ["", "bot", "boss"][rng.below(3) as usize].into(),
                        ..factory(
                            &[login]
                                .into_iter()
                                .filter(|l| !l.is_empty())
                                .collect::<Vec<_>>(),
                            rng.coin(),
                            rng.priority(),
                            follows,
                        )
                    };
                    if unsound(project, &value) {
                        continue;
                    }
                    numbered(&held, &edit_of(project, value), by)
                }
                3 => {
                    let value = factory(&["other"], rng.coin(), rng.priority(), Follows::default());
                    if unsound(project, &value) {
                        continue;
                    }
                    let older = copy_edited_on_b(&held, project, value);
                    let speaks =
                        BTreeMap::from([(id(A), PROJECT_DEFAULTS_SINCE), (id(B), BEFORE_DEFAULTS)]);
                    let (merged, _) = with_copy_among(&held, BEFORE_DEFAULTS, older, &speaks);
                    normalized(&merged, id(A)).unwrap_or(merged)
                }
                4 => {
                    let on = rng.coin();
                    let value = ProjectFactory {
                        director: ["", "bot"][rng.below(2) as usize].into(),
                        ..factory(&["other"], on, rng.priority(), Follows::ALL)
                    };
                    if unsound(project, &value) {
                        continue;
                    }
                    let set = defaults(rng.login(), rng.coin(), rng.priority());
                    let mine = numbered(&held, &edit_of(project, value), id(A));
                    let theirs = numbered(&held, &set_defaults(set), id(B));
                    let merged = with_copy(&mine, PROJECT_DEFAULTS_SINCE, theirs);
                    normalized(&merged, id(A)).unwrap_or(merged)
                }
                _ => {
                    let set = defaults(rng.login(), rng.coin(), rng.priority());
                    let theirs = numbered(&held, &set_defaults(set), id(B));
                    let merged = with_copy(&held, PROJECT_DEFAULTS_SINCE, theirs);
                    normalized(&merged, id(A)).unwrap_or(merged)
                }
            };
            for (project, factory) in &held.project_factory {
                let at = projects.iter().find(|p| p.id == *project).unwrap();
                assert!(
                    !unsound(at, factory),
                    "seed {seed} step {step}: {project} {factory:?}"
                );
                if let Some(defaults) = defaults_of(&held) {
                    assert_eq!(
                        factory.clone().followed(defaults),
                        *factory,
                        "seed {seed} step {step}: {project}"
                    );
                }
            }
        }
    }
}
