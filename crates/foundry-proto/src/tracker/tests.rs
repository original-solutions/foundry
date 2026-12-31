use super::*;
use crate::factory::ProjectFactory;
use crate::ids::ConnectionId;

fn person(id: &str, name: &str) -> TrackerPerson {
    TrackerPerson {
        id: id.into(),
        name: name.into(),
    }
}

fn sam() -> TrackerPerson {
    person("u-1", "Sam")
}

fn ana() -> TrackerPerson {
    person("u-2", "Ana")
}

fn someone_else() -> TrackerPerson {
    person("u-9", "Lee")
}

fn people(chosen: &[TrackerPerson]) -> Tickets {
    Tickets::People {
        people: chosen.to_vec(),
    }
}

fn sams(tickets: Tickets) -> TrackerConnection {
    TrackerConnection {
        address: "https://tracker.example/foundry".into(),
        scope: TrackerScope {
            id: "board-7".into(),
            name: "Issues".into(),
        },
        prefix: "ISS".into(),
        id: ConnectionId::random(),
        person: sam(),
        tickets,
    }
}

mod whose_tickets {
    use super::*;

    fn taken(tickets: Tickets) -> [bool; 4] {
        let connection = sams(tickets);
        [
            connection.takes(Some(&sam())),
            connection.takes(Some(&ana())),
            connection.takes(Some(&someone_else())),
            connection.takes(None),
        ]
    }

    #[test]
    fn me_takes_the_connected_persons_tickets_only() {
        assert_eq!(taken(Tickets::Me), [true, false, false, false]);
    }

    #[test]
    fn people_takes_the_chosen_and_the_connected_person_only_when_chosen() {
        assert_eq!(taken(people(&[ana()])), [false, true, false, false]);
        assert_eq!(taken(people(&[ana(), sam()])), [true, true, false, false]);
    }

    #[test]
    fn people_with_nobody_chosen_takes_nothing() {
        assert_eq!(taken(people(&[])), [false; 4]);
    }

    #[test]
    fn everyone_takes_every_ticket_assigned_or_not() {
        assert_eq!(taken(Tickets::Everyone), [true; 4]);
    }

    #[test]
    fn a_choice_this_build_does_not_know_takes_nothing() {
        assert_eq!(taken(Tickets::Unknown), [false; 4]);
    }

    #[test]
    fn a_person_is_told_by_id_and_never_by_name() {
        let namesake = person("u-9", "Sam");
        let renamed = person("u-1", "Samantha");
        for tickets in [Tickets::Me, people(&[sam()])] {
            let connection = sams(tickets);
            assert!(!connection.takes(Some(&namesake)));
            assert!(connection.takes(Some(&renamed)));
        }
    }
}

mod the_person_after_a_claim {
    use super::*;

    fn every_choice() -> [Tickets; 6] {
        [
            Tickets::Me,
            people(&[]),
            people(&[ana()]),
            people(&[sam(), ana()]),
            Tickets::Everyone,
            Tickets::Unknown,
        ]
    }

    #[test]
    fn a_claim_never_replaces_the_assigned_person() {
        for tickets in every_choice() {
            let connection = sams(tickets.clone());
            for assigned in [sam(), ana(), someone_else()] {
                assert_eq!(
                    connection.assigned_after_a_claim(Some(&assigned)),
                    Some(&assigned),
                    "{tickets:?}"
                );
            }
        }
    }

    #[test]
    fn a_ticket_nobody_has_goes_to_the_connected_person_under_everyone_only() {
        for tickets in every_choice() {
            let connection = sams(tickets.clone());
            let after = connection.assigned_after_a_claim(None).cloned();
            let expected = (tickets == Tickets::Everyone).then(sam);
            assert_eq!(after, expected, "{tickets:?}");
        }
    }
}

mod a_change_to_a_claimed_ticket {
    use super::*;
    use AfterAChange::{GiveUp, GoOn};

    #[test]
    fn a_new_person_the_setting_takes_goes_on() {
        let chosen = sams(people(&[sam(), ana()]));
        assert_eq!(chosen.after_a_change(Some(&ana())), GoOn);
        let everyone = sams(Tickets::Everyone);
        assert_eq!(everyone.after_a_change(Some(&someone_else())), GoOn);
        assert_eq!(sams(Tickets::Me).after_a_change(Some(&sam())), GoOn);
    }

    #[test]
    fn a_new_person_the_setting_leaves_out_gives_it_up() {
        assert_eq!(sams(Tickets::Me).after_a_change(Some(&ana())), GiveUp);
        let chosen = sams(people(&[ana()]));
        assert_eq!(chosen.after_a_change(Some(&someone_else())), GiveUp);
        assert_eq!(chosen.after_a_change(Some(&sam())), GiveUp);
    }

    #[test]
    fn nobody_assigned_any_more_gives_it_up_except_under_everyone() {
        assert_eq!(sams(Tickets::Me).after_a_change(None), GiveUp);
        assert_eq!(sams(people(&[])).after_a_change(None), GiveUp);
        assert_eq!(sams(people(&[sam()])).after_a_change(None), GiveUp);
        assert_eq!(sams(Tickets::Everyone).after_a_change(None), GoOn);
    }

    #[test]
    fn a_narrowed_setting_gives_up_the_tickets_it_no_longer_takes() {
        let mut connection = sams(Tickets::Everyone);
        assert_eq!(connection.after_a_change(Some(&ana())), GoOn);
        connection.tickets = people(&[ana(), sam()]);
        assert_eq!(connection.after_a_change(Some(&ana())), GoOn);
        connection.tickets = people(&[sam()]);
        assert_eq!(connection.after_a_change(Some(&ana())), GiveUp);
        assert_eq!(connection.after_a_change(Some(&sam())), GoOn);
        connection.tickets = Tickets::Me;
        assert_eq!(connection.after_a_change(Some(&ana())), GiveUp);
        assert_eq!(connection.after_a_change(Some(&sam())), GoOn);
    }
}

mod on_the_wire {
    use super::*;
    use serde_json::json;

    fn project(tracker: Option<TrackerConnection>) -> ProjectFactory {
        ProjectFactory {
            tracker,
            ..ProjectFactory::default()
        }
    }

    #[test]
    fn a_connection_is_written_only_when_set() {
        let without = serde_json::to_value(project(None)).unwrap();
        assert!(without.get("tracker").is_none(), "{without}");
    }

    #[test]
    fn a_connection_is_written_whole_and_read_back() {
        let connection = sams(people(&[ana()]));
        let factory = project(Some(connection.clone()));
        let json = serde_json::to_value(&factory).unwrap();
        assert_eq!(
            json["tracker"],
            json!({
                "address": "https://tracker.example/foundry",
                "scope": {"id": "board-7", "name": "Issues"},
                "prefix": "ISS",
                "id": connection.id.to_string(),
                "person": {"id": "u-1", "name": "Sam"},
                "tickets": {"whose": "people", "people": [{"id": "u-2", "name": "Ana"}]},
            })
        );
        let back: ProjectFactory = serde_json::from_value(json).unwrap();
        assert_eq!(back, factory);
    }

    #[test]
    fn the_connected_persons_own_tickets_are_the_default_and_a_prefix_can_be_absent() {
        let connection = TrackerConnection {
            prefix: String::new(),
            ..sams(Tickets::Me)
        };
        let json = serde_json::to_value(&connection).unwrap();
        assert!(json.get("tickets").is_none(), "{json}");
        assert!(json.get("prefix").is_none(), "{json}");
        let back: TrackerConnection = serde_json::from_value(json).unwrap();
        assert_eq!(back, connection);
    }

    #[test]
    fn a_projects_settings_from_before_this_parse_with_no_connection() {
        let old: ProjectFactory =
            serde_json::from_value(json!({"on": true, "logins": ["sam"]})).unwrap();
        assert!(old.on);
        assert_eq!(old.tracker, None);
    }

    #[test]
    fn a_later_builds_choice_and_fields_parse_and_take_nothing() {
        let mut json = serde_json::to_value(sams(Tickets::Everyone)).unwrap();
        json["tickets"] = json!({"whose": "team", "team": "t-1"});
        json["added_later"] = json!(1);
        let read: TrackerConnection = serde_json::from_value(json).unwrap();
        assert_eq!(read.tickets, Tickets::Unknown);
        assert!(!read.takes(Some(&sam())));
    }

    #[test]
    fn two_projects_that_differ_only_in_their_connection_are_not_equal() {
        let mut connection = sams(Tickets::Me);
        let before = project(Some(connection.clone()));
        assert_ne!(before, project(None));
        connection.tickets = Tickets::Everyone;
        assert_ne!(before, project(Some(connection)));
    }
}

mod what_a_save_names {
    use super::*;

    fn holding(tracker: &TrackerConnection) -> ProjectFactory {
        ProjectFactory {
            tracker: Some(tracker.clone()),
            ..ProjectFactory::default()
        }
    }

    fn named(name: &str) -> Vec<String> {
        vec![name.to_owned()]
    }

    #[test]
    fn a_save_that_names_neither_keeps_the_held_connection() {
        let held = sams(Tickets::Me);
        let sent = holding(&sams(Tickets::Everyone));
        assert_eq!(holding(&held).tracker_with(&sent, &[]), Some(held.clone()));
        let silent = ProjectFactory::default();
        assert_eq!(holding(&held).tracker_with(&silent, &[]), Some(held));
    }

    #[test]
    fn a_save_that_names_the_connection_replaces_or_removes_it() {
        let held = holding(&sams(Tickets::Me));
        let next = sams(Tickets::Everyone);
        let fields = named(ProjectFactory::TRACKER);
        assert_eq!(held.tracker_with(&holding(&next), &fields), Some(next));
        assert_eq!(held.tracker_with(&ProjectFactory::default(), &fields), None);
    }

    #[test]
    fn a_save_that_names_whose_tickets_changes_nothing_else() {
        let held = sams(Tickets::Me);
        let sent = TrackerConnection {
            address: "https://elsewhere.example".into(),
            person: someone_else(),
            tickets: people(&[ana()]),
            ..held.clone()
        };
        let fields = named(ProjectFactory::TRACKER_TICKETS);
        assert_eq!(
            holding(&held).tracker_with(&holding(&sent), &fields),
            Some(TrackerConnection {
                tickets: people(&[ana()]),
                ..held
            })
        );
    }

    #[test]
    fn whose_tickets_chosen_for_another_connection_are_not_put_on_this_one() {
        let held = sams(Tickets::Me);
        let sent = holding(&sams(Tickets::Everyone));
        let fields = named(ProjectFactory::TRACKER_TICKETS);
        assert_eq!(
            holding(&held).tracker_with(&sent, &fields),
            Some(held.clone())
        );
        assert_eq!(ProjectFactory::default().tracker_with(&sent, &fields), None);
    }
}

mod the_machines_that_hold_a_token {
    use crate::factory::MachineHeld;
    use crate::ids::ProjectId;

    #[test]
    fn a_machine_names_its_projects_and_says_when_it_holds_none_or_cannot_tell() {
        let project = ProjectId::random();
        let held = MachineHeld {
            trackers: Some(vec![project]),
            ..MachineHeld::default()
        };
        let json = serde_json::to_value(&held).unwrap();
        assert_eq!(json["trackers"], serde_json::json!([project]));
        assert_eq!(serde_json::from_value::<MachineHeld>(json).unwrap(), held);
        let none = serde_json::to_value(MachineHeld::default()).unwrap();
        assert!(none.get("trackers").is_none());
        let old: MachineHeld = serde_json::from_value(none).unwrap();
        assert_eq!(old.trackers, None);
        let empty = MachineHeld {
            trackers: Some(Vec::new()),
            ..MachineHeld::default()
        };
        let json = serde_json::to_value(&empty).unwrap();
        assert_eq!(json["trackers"], serde_json::json!([]));
        assert_eq!(serde_json::from_value::<MachineHeld>(json).unwrap(), empty);
    }
}

mod what_may_be_connected {
    use super::*;

    fn fault(change: impl FnOnce(&mut TrackerConnection)) -> Option<TrackerFault> {
        let mut connection = sams(Tickets::Me);
        change(&mut connection);
        connection.fault()
    }

    #[test]
    fn a_whole_connection_has_no_fault() {
        assert_eq!(fault(|_| {}), None);
        assert_eq!(fault(|c| c.prefix.clear()), None);
        assert_eq!(fault(|c| c.prefix = "R2D2".into()), None);
        assert_eq!(fault(|c| c.prefix = "ABCDEFGHIJ".into()), None);
        assert_eq!(fault(|c| c.tickets = people(&[])), None);
        assert_eq!(fault(|c| c.tickets = Tickets::Everyone), None);
    }

    #[test]
    fn a_prefix_is_a_capital_then_up_to_nine_capitals_or_digits() {
        for prefix in ["iss", "2ISS", "IS-S", "ABCDEFGHIJK", " ISS", "É"] {
            assert_eq!(
                fault(|c| c.prefix = prefix.into()),
                Some(TrackerFault::Prefix),
                "{prefix}"
            );
        }
    }

    #[test]
    fn a_person_or_scope_with_no_id_is_refused() {
        assert_eq!(
            fault(|c| c.person.id = " ".into()),
            Some(TrackerFault::Person)
        );
        assert_eq!(fault(|c| c.scope.id.clear()), Some(TrackerFault::Scope));
        assert_eq!(
            fault(|c| c.tickets = people(&[ana(), person("", "Lee")])),
            Some(TrackerFault::People)
        );
    }

    #[test]
    fn a_choice_this_build_does_not_know_is_refused() {
        assert_eq!(
            fault(|c| c.tickets = Tickets::Unknown),
            Some(TrackerFault::Tickets)
        );
    }
}
