use foundry_proto::messages::OVERFLOW_SINCE;

use super::*;

const ALONE: &str =
    "cannot overflow to vims while factory:<project>.logins is not host:vims.login alone";
const LOGINS_CHANGED: &str = "cannot change factory:<project>.logins from host:vims.login \
                                      alone while overflow to vims is on";
const TEMPLATES_WHILE_RUN: &str =
    "cannot change vims's templates while the project has a vims run that has not ended";
const FACTORY_OFF_WHILE_RUN: &str =
    "cannot turn the factory off while the project has a vims run that has not ended";
const REMOVE_WHILE_RUN: &str = "cannot remove a project while it has a vims run that has not ended";
const P2C_OFF: &str = "cannot turn vims off or change its templates while the project \
                               has a run that has not ended";

fn event(h: &Hosted, issue: u64, event: &str, data: serde_json::Value) {
    let me = h.coordinator.me;
    let mut store = lock(&h.coordinator.store);
    let version = store.own_next_factory_version().unwrap();
    store
        .apply_factory(
            &FactoryRecord {
                owner: me,
                version,
                body: FactoryBody::RunEvent(RunEvent {
                    run: RunId::new("Trilogy-Care/portal", issue, 1).unwrap(),
                    generation: 1,
                    ts: "2026-10-04T10:00:00.000Z".into(),
                    ms: 0,
                    event: event.into(),
                    data,
                    cause: None,
                }),
            },
            me,
        )
        .unwrap();
}

fn rewrite(h: &Hosted, change: impl FnOnce(&mut SharedSettings)) {
    let mut held = lock(&h.coordinator.store).settings().unwrap();
    held.seq += 1;
    change(&mut held);
    lock(&h.coordinator.store).apply_settings(held).unwrap();
}

fn vims_run(h: &Hosted, issue: u64) {
    event(h, issue, "claimed", serde_json::json!({"machine": "vims"}));
}

fn fleet_run(h: &Hosted, issue: u64) {
    event(
        h,
        issue,
        "claimed",
        serde_json::json!({"machine": id(5).to_string()}),
    );
}

fn factory(on: bool, paused: bool, logins: &[&str]) -> ProjectFactory {
    ProjectFactory {
        on,
        paused,
        logins: logins.iter().map(|l| (*l).to_owned()).collect(),
        ..ProjectFactory::default()
    }
}

fn factory_edit(on: bool, paused: bool, logins: &[&str]) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory: factory(on, paused, logins),
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    }
}

fn factory_held(held: &mut SharedSettings, on: bool, logins: &[&str]) {
    held.project_factory
        .insert(portal().id, factory(on, false, logins));
}

fn host_with(on: bool, template: &str, gate: &str) -> Edit {
    Edit::SetProjectHost {
        project: portal().id,
        host: host(on, template, gate, ""),
    }
}

fn off_already(held: &mut SharedSettings) {
    held.project_host
        .insert(portal().id, host(false, "portal", "", "tomkaczocha"));
}

fn speaks(h: &Hosted, protocol: Option<u16>) {
    let mut speaks = lock(&h.coordinator.speaks);
    match protocol {
        Some(protocol) => speaks.insert(id(5), protocol),
        None => speaks.remove(&id(5)),
    };
}

const STEPS: usize = 9;

fn broken_from(first: usize, factory_on: bool) -> (Hosted, Edit) {
    let broken = |step: usize| step >= first;
    let h = hosted(|held| {
        held.machines = vec![machine(5)];
        if broken(1) {
            held.projects[0].repo = "/srv/git/p".into();
        }
        if broken(5) {
            held.host
                .insert(HostKind::Vims, HostSettings::Vims(VimsSettings::default()));
        }
        let logins: &[&str] = if broken(6) {
            &["someone"]
        } else {
            &["tomkaczocha"]
        };
        factory_held(held, factory_on, logins);
    });
    speaks(
        &h,
        Some(if broken(7) {
            OVERFLOW_SINCE - 1
        } else {
            OVERFLOW_SINCE
        }),
    );
    if broken(8) {
        held_for(&h.coordinator, &["someone"]);
    }
    linked(&h.vims, if broken(9) { "someone" } else { "tomkaczocha" });
    let template = if broken(3) { "" } else { "portal" };
    let gate = if broken(4) { "-g" } else { "" };
    let login = if broken(2) { "someone" } else { "" };
    let edit = Edit::SetProjectHost {
        project: portal().id,
        host: host(true, template, gate, login),
    };
    (h, edit)
}

fn expected(step: usize) -> (String, Option<&'static str>) {
    match step {
        1 => (rules::NOT_ON_GITHUB.to_owned(), None),
        2 => (rules::LOGIN_EDITED.to_owned(), Some(field::LOGIN)),
        3 => (
            "cannot have vims on with a blank template".to_owned(),
            Some(field::TEMPLATE),
        ),
        4 => (
            "cannot turn vims on: a template name starts with `-`".to_owned(),
            Some(field::GATE_TEMPLATE),
        ),
        5 => (rules::NO_FLEET_LOGIN.to_owned(), Some(field::LOGIN)),
        6 => (ALONE.to_owned(), Some(field::ON)),
        7 => (
            format!(
                "cannot overflow to vims while machine {} speaks protocol {}, below {}",
                id(5),
                OVERFLOW_SINCE - 1,
                OVERFLOW_SINCE
            ),
            Some(field::ON),
        ),
        8 => (rules::NO_TOKEN.to_owned(), Some(field::LOGIN)),
        _ => unreachable!(),
    }
}

async fn each_step_refuses_in_order(factory_on: bool) {
    for step in 1..STEPS {
        let (h, edit) = broken_from(step, factory_on);
        assert_eq!(
            refusal(&h, &edit).await,
            expected(step),
            "step {step}, factory on: {factory_on}"
        );
        assert!(h.vims.calls().is_empty(), "step {step}");
        assert_eq!(stored_host(&h).await, None, "step {step}");
    }
    let (h, edit) = broken_from(STEPS, factory_on);
    let (_, field) = refusal(&h, &edit).await;
    assert_eq!(field, Some(field::LOGIN));
    assert!(!h.vims.calls().is_empty());
    let (h, edit) = broken_from(STEPS + 1, factory_on);
    numbered_ok(&h, &edit).await;
    let stored = stored_host(&h).await.unwrap();
    assert!(stored.on);
    assert_eq!(stored.login, "tomkaczocha");
}

#[tokio::test]
async fn each_turn_on_step_refuses_with_its_text_and_field_in_order_with_the_factory_on() {
    each_step_refuses_in_order(true).await;
}

#[tokio::test]
async fn each_turn_on_step_refuses_with_its_text_and_field_in_order_with_the_factory_off() {
    each_step_refuses_in_order(false).await;
}

#[tokio::test]
async fn a_turn_on_is_refused_at_the_overflow_step_for_a_machine_whose_protocol_is_not_known() {
    let (h, edit) = broken_from(STEPS + 1, true);
    speaks(&h, None);
    assert_eq!(
        refusal(&h, &edit).await,
        (
            format!(
                "cannot overflow to vims while the protocol of machine {} is not known",
                id(5)
            ),
            Some(field::ON)
        )
    );
}

#[test]
fn the_overflow_step_names_a_machine_below_it_and_one_whose_protocol_is_not_known() {
    assert_eq!(
        rules::overflow_behind(id(5), Some(OVERFLOW_SINCE - 1)),
        format!(
            "cannot overflow to vims while machine {} speaks protocol {}, below {}",
            id(5),
            OVERFLOW_SINCE - 1,
            OVERFLOW_SINCE
        )
    );
    assert_eq!(
        rules::overflow_behind(id(5), None),
        format!(
            "cannot overflow to vims while the protocol of machine {} is not known",
            id(5)
        )
    );
}

#[tokio::test]
async fn the_login_rule_compares_without_case_and_refuses_two_logins() {
    let (h, edit) = broken_from(STEPS + 1, true);
    rewrite(&h, |held| {
        factory_held(held, true, &["tomkaczocha", "someone"])
    });
    assert_eq!(
        refusal(&h, &edit).await,
        (ALONE.to_owned(), Some(field::ON))
    );

    let (h, edit) = broken_from(STEPS + 1, true);
    rewrite(&h, |held| factory_held(held, true, &["TomKaczocha"]));
    numbered_ok(&h, &edit).await;
}

#[tokio::test]
async fn a_turn_on_is_refused_by_the_login_rule_when_the_project_has_no_factory_setting() {
    let (h, edit) = broken_from(STEPS + 1, true);
    rewrite(&h, |held| held.project_factory.clear());
    assert_eq!(
        refusal(&h, &edit).await,
        (ALONE.to_owned(), Some(field::ON))
    );
}

#[tokio::test]
async fn vims_turns_on_with_the_factory_on_and_a_fleet_run_not_ended() {
    let (h, edit) = broken_from(STEPS + 1, true);
    fleet_run(&h, 3);
    event(
        &h,
        3,
        "state_changed",
        serde_json::json!({"from": "ready", "to": "building"}),
    );
    numbered_ok(&h, &edit).await;
    let held = h.coordinator.held().await.unwrap();
    assert!(held.project_host[&portal().id].on);
    assert!(held.project_factory[&portal().id].on);
}

#[tokio::test]
async fn the_factory_turns_on_while_vims_is_on_with_its_logins_the_vims_login_alone() {
    let h = hosted(|held| {
        on_already(held);
        factory_held(held, false, &["tomkaczocha"]);
    });
    numbered_ok(&h, &factory_edit(true, false, &["tomkaczocha"])).await;
    let h = hosted(on_already);
    numbered_ok(&h, &factory_edit(true, false, &["TomKaczocha"])).await;
    assert!(h.coordinator.held().await.unwrap().project_factory[&portal().id].on);
}

#[tokio::test]
async fn the_factory_turned_on_with_another_login_while_vims_is_on_is_refused() {
    for logins in [&["someone"][..], &["tomkaczocha", "someone"][..]] {
        let h = hosted(on_already);
        assert_eq!(
            refusal(&h, &factory_edit(true, false, logins)).await,
            (LOGINS_CHANGED.to_owned(), Some(field::LOGINS)),
            "{logins:?}"
        );
    }
}

#[tokio::test]
async fn a_logins_edit_that_breaks_the_rule_is_refused_while_vims_is_on() {
    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    assert_eq!(
        refusal(&h, &factory_edit(true, false, &["someone"])).await,
        (LOGINS_CHANGED.to_owned(), Some(field::LOGINS))
    );
}

#[tokio::test]
async fn a_logins_edit_that_breaks_the_rule_is_allowed_while_vims_is_off() {
    let h = hosted(|held| {
        off_already(held);
        fleet_on(held);
    });
    numbered_ok(&h, &factory_edit(true, false, &["someone"])).await;
    let h = hosted(fleet_on);
    numbered_ok(&h, &factory_edit(true, false, &["someone"])).await;
}

#[tokio::test]
async fn an_edit_that_leaves_the_factory_off_is_not_judged_by_the_login_rule() {
    let h = hosted(|held| {
        on_already(held);
        factory_held(held, false, &["tomkaczocha"]);
    });
    numbered_ok(&h, &factory_edit(false, false, &["someone"])).await;
    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    numbered_ok(&h, &factory_edit(false, false, &["someone"])).await;
}

#[tokio::test]
async fn an_edit_of_the_pause_alone_is_allowed_while_vims_is_on() {
    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    numbered_ok(&h, &factory_edit(true, true, &["tomkaczocha"])).await;
    let h = hosted(|held| {
        on_already(held);
        factory_held(held, true, &["someone"]);
    });
    numbered_ok(&h, &factory_edit(true, true, &["someone"])).await;
}

#[tokio::test]
async fn an_edit_of_the_vims_login_is_not_refused_for_the_login_rule() {
    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    let edit = Edit::SetHost {
        settings: HostSettings::Vims(VimsSettings {
            login: "someone".into(),
            ..VimsSettings::default()
        }),
    };
    numbered_ok(&h, &edit).await;
}

#[tokio::test]
async fn vims_turned_off_while_the_factory_is_on_is_allowed_with_a_vims_run_not_ended() {
    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    vims_run(&h, 9);
    store_to_remove(&h, true, 1);
    numbered_ok(&h, &host_with(false, "portal", "")).await;
    assert!(!stored_host(&h).await.unwrap().on);
}

#[tokio::test]
async fn vims_turned_off_while_the_factory_is_off_is_refused_with_p2cs_text() {
    for factory_on in [None, Some(false)] {
        for run in [vims_run, fleet_run] {
            let h = hosted(|held| {
                on_already(held);
                if let Some(on) = factory_on {
                    factory_held(held, on, &["tomkaczocha"]);
                }
            });
            run(&h, 9);
            assert_eq!(
                refusal(&h, &host_with(false, "portal", "")).await,
                (P2C_OFF.to_owned(), Some(field::ON))
            );
        }
        let h = hosted(|held| {
            on_already(held);
            if let Some(on) = factory_on {
                factory_held(held, on, &["tomkaczocha"]);
            }
        });
        store_to_remove(&h, true, 1);
        assert_eq!(
            refusal(&h, &host_with(false, "portal", "")).await,
            (
                "cannot turn vims off or change its templates while a workspace of \
                         the project is still to be removed from vims"
                    .to_owned(),
                Some(field::ON)
            )
        );
    }
}

#[tokio::test]
async fn a_template_change_is_refused_with_a_vims_run_not_ended_with_the_switch_on() {
    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    vims_run(&h, 9);
    assert_eq!(
        refusal(&h, &host_with(true, "other", "")).await,
        (TEMPLATES_WHILE_RUN.to_owned(), Some(field::TEMPLATE))
    );
    assert_eq!(
        refusal(&h, &host_with(true, "portal", "gate")).await,
        (TEMPLATES_WHILE_RUN.to_owned(), Some(field::GATE_TEMPLATE))
    );
    assert!(h.vims.calls().is_empty());
}

#[tokio::test]
async fn a_template_change_is_refused_with_a_vims_run_not_ended_with_the_switch_off() {
    for factory_on in [true, false] {
        let h = hosted(|held| {
            off_already(held);
            factory_held(held, factory_on, &["tomkaczocha"]);
        });
        vims_run(&h, 9);
        event(
            &h,
            9,
            "state_changed",
            serde_json::json!({"from": "building", "to": "pr-open"}),
        );
        assert_eq!(
            refusal(&h, &host_with(false, "other", "")).await,
            (TEMPLATES_WHILE_RUN.to_owned(), Some(field::TEMPLATE))
        );
        assert_eq!(
            refusal(&h, &host_with(false, "portal", "gate")).await,
            (TEMPLATES_WHILE_RUN.to_owned(), Some(field::GATE_TEMPLATE))
        );
    }
}

#[tokio::test]
async fn a_template_change_is_refused_with_a_vims_workspace_still_to_be_removed() {
    let h = hosted(|held| {
        off_already(held);
        fleet_on(held);
    });
    store_to_remove(&h, true, 1);
    assert_eq!(
        refusal(&h, &host_with(false, "other", "")).await,
        (
            "cannot change its templates while a workspace of the project is still to \
                     be removed from vims"
                .to_owned(),
            Some(field::TEMPLATE)
        )
    );
}

#[tokio::test]
async fn a_template_change_is_allowed_with_only_fleet_runs() {
    let h = hosted(|held| {
        off_already(held);
        fleet_on(held);
    });
    fleet_run(&h, 3);
    numbered_ok(&h, &host_with(false, "other", "")).await;

    let h = hosted(|held| {
        on_already(held);
        fleet_on(held);
    });
    fleet_run(&h, 3);
    h.vims.on("templates show", good_template());
    h.vims.on("templates show", good_template());
    numbered_ok(&h, &host_with(true, "portal", "portal")).await;
}

#[tokio::test]
async fn a_vims_run_finished_does_not_refuse_a_template_change() {
    let h = hosted(|held| {
        off_already(held);
        fleet_on(held);
    });
    vims_run(&h, 9);
    event(&h, 9, "finished", serde_json::json!({}));
    numbered_ok(&h, &host_with(false, "other", "")).await;
}

#[tokio::test]
async fn the_factory_turned_off_while_vims_is_off_is_refused_with_a_vims_run_not_ended() {
    for host in [None, Some(off_already as fn(&mut SharedSettings))] {
        let h = hosted(|held| {
            fleet_on(held);
            if let Some(host) = host {
                host(held);
            }
        });
        vims_run(&h, 9);
        assert_eq!(
            refusal(&h, &factory_edit(false, false, &["tomkaczocha"])).await,
            (FACTORY_OFF_WHILE_RUN.to_owned(), Some(field::ON))
        );
    }
}

#[tokio::test]
async fn the_factory_turned_off_while_vims_is_off_is_refused_with_a_vims_workspace_still_to_be_removed()
 {
    let h = hosted(|held| {
        fleet_on(held);
        off_already(held);
    });
    store_to_remove(&h, true, 1);
    assert_eq!(
        refusal(&h, &factory_edit(false, false, &["tomkaczocha"])).await,
        (
            "cannot turn the factory off while a workspace of the project is still to \
                     be removed from vims"
                .to_owned(),
            Some(field::ON)
        )
    );
}

#[tokio::test]
async fn the_factory_turned_off_while_vims_is_off_is_allowed_with_only_fleet_runs() {
    let h = hosted(|held| {
        fleet_on(held);
        off_already(held);
    });
    fleet_run(&h, 3);
    numbered_ok(&h, &factory_edit(false, false, &["tomkaczocha"])).await;
}

#[tokio::test]
async fn a_factory_edit_that_leaves_it_off_is_not_judged_as_turning_it_off() {
    let h = hosted(|held| factory_held(held, false, &["tomkaczocha"]));
    vims_run(&h, 9);
    numbered_ok(&h, &factory_edit(false, false, &["tomkaczocha"])).await;
}

#[tokio::test]
async fn the_factory_turned_off_while_vims_is_on_is_allowed() {
    let h = hosted(|held| {
        fleet_on(held);
        on_already(held);
    });
    vims_run(&h, 9);
    numbered_ok(&h, &factory_edit(false, false, &["tomkaczocha"])).await;
}

#[tokio::test]
async fn removing_a_project_is_refused_while_its_vims_switch_is_on() {
    let h = hosted(on_already);
    assert_eq!(
        refused(&h, &Edit::RemoveProject { id: portal().id }).await,
        "cannot remove a project while its vims switch is on"
    );
}

#[tokio::test]
async fn removing_a_project_is_refused_while_a_workspace_of_it_is_still_to_be_removed() {
    let h = hosted(off_already);
    store_to_remove(&h, true, 1);
    assert_eq!(
        refused(&h, &Edit::RemoveProject { id: portal().id }).await,
        "cannot remove a project while a workspace of the project is still to be \
                 removed from vims"
    );
}

#[tokio::test]
async fn removing_a_project_with_both_switches_off_is_refused_with_a_vims_run_not_ended() {
    for step in [None, Some("pr-open"), Some("stuck")] {
        let h = hosted(|held| {
            off_already(held);
            factory_held(held, false, &["tomkaczocha"]);
        });
        vims_run(&h, 9);
        if let Some(step) = step {
            event(
                &h,
                9,
                "state_changed",
                serde_json::json!({"from": "building", "to": step}),
            );
        }
        assert_eq!(
            refusal(&h, &Edit::RemoveProject { id: portal().id }).await,
            (REMOVE_WHILE_RUN.to_owned(), None),
            "{step:?}"
        );
    }
}

#[tokio::test]
async fn removing_a_project_with_only_the_factory_on_is_allowed_with_a_fleet_run_not_ended() {
    let h = hosted(|held| {
        fleet_on(held);
        off_already(held);
    });
    fleet_run(&h, 3);
    numbered_ok(&h, &Edit::RemoveProject { id: portal().id }).await;
}

#[tokio::test]
async fn the_factory_turned_on_from_off_with_its_stored_logins_is_refused_while_vims_is_on() {
    let h = hosted(|held| {
        on_already(held);
        factory_held(held, false, &["someone"]);
    });
    assert_eq!(
        refusal(&h, &factory_edit(true, false, &["someone"])).await,
        (LOGINS_CHANGED.to_owned(), Some(field::LOGINS))
    );
}

#[tokio::test]
async fn a_vims_run_known_only_by_its_host_run_record_refuses_each_vims_run_check() {
    let claimed_without_machine = |held: fn(&mut SharedSettings)| {
        let h = hosted(held);
        event(&h, 9, "claimed", serde_json::json!({}));
        store_host_run(&h, 0);
        h
    };
    let h = claimed_without_machine(|held| {
        off_already(held);
        factory_held(held, false, &["tomkaczocha"]);
    });
    assert_eq!(
        refusal(&h, &Edit::RemoveProject { id: portal().id }).await,
        (REMOVE_WHILE_RUN.to_owned(), None)
    );
    let h = claimed_without_machine(|held| {
        off_already(held);
        fleet_on(held);
    });
    assert_eq!(
        refusal(&h, &host_with(false, "other", "")).await,
        (TEMPLATES_WHILE_RUN.to_owned(), Some(field::TEMPLATE))
    );
    let h = claimed_without_machine(|held| {
        off_already(held);
        fleet_on(held);
    });
    assert_eq!(
        refusal(&h, &factory_edit(false, false, &["tomkaczocha"])).await,
        (FACTORY_OFF_WHILE_RUN.to_owned(), Some(field::ON))
    );
}
