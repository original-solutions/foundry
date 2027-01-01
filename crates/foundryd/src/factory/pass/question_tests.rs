use foundry_proto::factory::{
    ClaudeCode, FactorySettings, GatewayKeys, GatewayUrlSource, MachineHeld, Provider,
};
use foundry_proto::record::{MachineSample, Record};
use foundry_proto::settings::{CouncilSeat, Machine};

use super::*;
use crate::factory::worker::StoreView;

fn member(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.to_owned()),
        ..CouncilSeat::default()
    }
}

fn fleet(models: &[&str]) -> (MachineId, SharedSettings) {
    let mac = MachineId::random();
    let mut settings = SharedSettings {
        machines: vec![Machine {
            id: mac,
            name: "mac".to_owned(),
            address: String::new(),
            key: Default::default(),
        }],
        factory: Some(FactorySettings {
            max_gates: 1,
            ..FactorySettings::default()
        }),
        ..SharedSettings::default()
    };
    settings.council.members = models.iter().map(|model| member(model)).collect();
    (mac, settings)
}

fn view(mac: MachineId, online: bool) -> StoreView {
    let view = StoreView::builder()
        .sample(Record {
            owner: mac,
            version: 1,
            deleted: false,
            body: MachineSample::fixture(),
        })
        .held(
            mac,
            MachineHeld {
                claude: Some(ClaudeCode {
                    version: Some("9.0.0".into()),
                }),
                sandbox: Some(true),
                gateway: Some(GatewayKeys {
                    key: true,
                    management: false,
                    url: GatewayUrlSource::Stored,
                }),
                ..MachineHeld::default()
            },
        );
    if online { view.online(mac) } else { view }.build()
}

fn gate_waits(book: &Book) {
    book.lock().queue.push(Queued {
        project: ProjectId::random(),
        run: RunId::new("o/r", 5, 1).unwrap(),
        attempt: 1,
        need: placing::Need::Gate,
        room: false,
        floor: placing::Floor::Any,
        login: "tom".to_owned(),
        since: 1,
        pass: Some(1),
        seen: BTreeMap::new(),
        provider: Provider::Claude,
    });
}

#[test]
fn a_question_goes_to_a_machine_that_runs_every_member_and_holds_a_gate_slot() {
    let (mac, settings) = fleet(&["fable", "opus"]);
    let book = Book::default();
    assert_eq!(
        book.place_question(&view(mac, true), &settings, ProjectId::random()),
        QuestionPlace::On(mac)
    );
    assert_eq!(book.lock().gates_free(1), 0);
    book.hold_question(None);
    assert_eq!(book.lock().gates_free(1), 1);
}

#[test]
fn one_member_or_two_on_one_model_never_start() {
    for models in [&["fable"][..], &["opus", "opus"]] {
        let (mac, settings) = fleet(models);
        let book = Book::default();
        assert_eq!(
            book.place_question(&view(mac, true), &settings, ProjectId::random()),
            QuestionPlace::Never("it needs at least two members on different models".to_owned())
        );
        assert_eq!(book.lock().gates_free(1), 1);
    }
}

#[test]
fn a_member_no_machine_can_run_never_starts_and_says_what_is_missing() {
    let (mac, mut settings) = fleet(&["fable", "opus"]);
    settings.council.members[1].account = Some(foundry_proto::factory::IdentityKey::new(
        "org",
        "ann@example.com",
    ));
    let placed = Book::default().place_question(&view(mac, true), &settings, ProjectId::random());
    assert!(
        matches!(&placed, QuestionPlace::Never(why) if why.contains("ann@example.com")),
        "{placed:?}"
    );
}

#[test]
fn a_machine_that_is_offline_or_paused_is_waited_for() {
    let (mac, settings) = fleet(&["fable", "opus"]);
    let offline = Book::default().place_question(&view(mac, false), &settings, ProjectId::random());
    assert!(matches!(offline, QuestionPlace::Waits(_)), "{offline:?}");
    let mut paused = settings;
    paused.paused.insert(mac);
    let placed = Book::default().place_question(&view(mac, true), &paused, ProjectId::random());
    assert!(matches!(placed, QuestionPlace::Waits(_)), "{placed:?}");
}

#[test]
fn a_question_gives_way_to_a_gate_that_waits_and_takes_the_slot_it_leaves() {
    let (mac, mut settings) = fleet(&["fable", "opus"]);
    let book = Book::default();
    gate_waits(&book);
    let (seen, project) = (view(mac, true), ProjectId::random());
    assert_eq!(
        book.place_question(&seen, &settings, project),
        QuestionPlace::Waits("no gate slot is free".to_owned())
    );
    settings.factory.as_mut().unwrap().max_gates = 2;
    assert_eq!(
        book.place_question(&seen, &settings, project),
        QuestionPlace::On(mac)
    );
}
