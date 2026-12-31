use super::*;
use foundry_proto::ids::ConnectionId;
use foundry_proto::tracker::{Tickets, TrackerConnection, TrackerPerson, TrackerScope};

const MARK: &str = "unique-tracker-mark";

fn person(id: &str) -> TrackerPerson {
    TrackerPerson {
        id: id.to_owned(),
        name: format!("{id} by name"),
    }
}

fn connection() -> TrackerConnection {
    TrackerConnection {
        address: "https://tracker.example.test/api".to_owned(),
        scope: TrackerScope {
            id: "team-1".to_owned(),
            name: "Engineering".to_owned(),
        },
        prefix: "ENG".to_owned(),
        id: ConnectionId(uuid::Uuid::from_u128(77)),
        person: person("tom"),
        tickets: Tickets::Me,
    }
}

fn chosen(ids: &[&str]) -> Tickets {
    Tickets::People {
        people: ids.iter().map(|id| person(id)).collect(),
    }
}

fn stored(machine: &Served, tracker: Option<TrackerConnection>) {
    let mut store = machine.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    let factory = ProjectFactory {
        tracker,
        ..ProjectFactory::default()
    };
    settings.project_factory.insert(project_id(), factory);
    assert!(store.apply_settings(settings).unwrap());
}

fn body(tracker: Value) -> Value {
    json!({ "on": false, "paused": false, "tracker": tracker })
}

fn sent(tracker: &TrackerConnection) -> Value {
    body(serde_json::to_value(tracker).unwrap())
}

fn tracker_of(machine: &Served) -> Option<TrackerConnection> {
    factory_of(machine).and_then(|factory| factory.tracker)
}

async fn refused(machine: &Served, body: Value) {
    let before = factory_of(machine);
    let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
    assert_eq!(status, 422, "{body}: {answer}");
    assert_eq!(answer["field"], "tracker", "{answer}");
    let why = answer["error"].as_str().unwrap();
    assert!(why.contains("cannot be connected yet"), "{why}");
    assert!(!answer.to_string().contains(MARK), "{answer}");
    assert_eq!(factory_of(machine), before, "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_is_refused_with_a_reason_and_nothing_is_saved() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    refused(alone, sent(&connection())).await;
    let marked = TrackerConnection {
        address: format!("https://{MARK}@tracker.example.test"),
        ..connection()
    };
    refused(alone, sent(&marked)).await;
    assert_eq!(factory_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn any_part_of_a_held_connection_but_whose_tickets_is_refused_a_change() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    stored(alone, Some(connection()));
    let changes: [fn(&mut TrackerConnection); 8] = [
        |c| c.id = ConnectionId(uuid::Uuid::from_u128(78)),
        |c| c.address = format!("https://{MARK}.example.test"),
        |c| c.scope.id = "team-2".to_owned(),
        |c| c.scope.name = "Other".to_owned(),
        |c| c.prefix = "OPS".to_owned(),
        |c| c.prefix = String::new(),
        |c| c.person = person("ann"),
        |c| c.person.name = "Tom".to_owned(),
    ];
    for change in changes {
        let mut changed = connection().with_tickets(Tickets::Everyone);
        change(&mut changed);
        refused(alone, sent(&changed)).await;
    }
    assert_eq!(tracker_of(alone), Some(connection()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whose_tickets_is_changed_and_the_connection_keeps_its_id() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let everyone = fleet.iter();
    stored(&fleet[0], Some(connection()));
    for machine in everyone.clone() {
        until(|| tracker_of(machine).is_some()).await;
    }
    for (n, tickets) in [
        chosen(&["ann", "bob"]),
        chosen(&["bob"]),
        chosen(&[]),
        Tickets::Everyone,
        Tickets::Me,
    ]
    .into_iter()
    .enumerate()
    {
        let asked = connection().with_tickets(tickets);
        let (status, answer) = fleet[n % 2].post(&project_path(), Some(sent(&asked))).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["factory"]["tracker"],
            serde_json::to_value(&asked).unwrap()
        );
        for machine in everyone.clone() {
            until(|| tracker_of(machine).as_ref() == Some(&asked)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_choice_this_build_does_not_know_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    stored(alone, Some(connection()));
    let mut tracker = serde_json::to_value(connection()).unwrap();
    tracker["tickets"] = json!({ "whose": "a_later_choice" });
    let (status, answer) = alone.post(&project_path(), Some(body(tracker))).await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(answer["field"], "tracker");
    assert_eq!(tracker_of(alone), Some(connection()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_that_names_no_tracker_keeps_the_held_one() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let held = connection().with_tickets(chosen(&["ann"]));
    stored(alone, Some(held.clone()));
    for (body, priority) in [
        (
            json!({ "on": false, "paused": false, "priority": "high" }),
            "high",
        ),
        (
            json!({ "on": false, "paused": false, "priority": "low", "tracker": null }),
            "low",
        ),
    ] {
        let (status, answer) = alone.post(&project_path(), Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["priority"], priority);
        assert_eq!(
            answer["factory"]["tracker"],
            serde_json::to_value(&held).unwrap()
        );
        assert_eq!(tracker_of(alone), Some(held.clone()));
    }
}
