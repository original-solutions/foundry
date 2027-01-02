use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, ClaudeCode, FactorySettings, GatewayKeys,
    GatewayUrlSource, MachineHeld, Plan, Provider,
};
use foundry_proto::ids::AccountId;
use foundry_proto::record::{MachineSample, Record};
use foundry_proto::settings::{CouncilLens, CouncilSeat, Limits, Machine};

use super::*;
use crate::factory::worker::StoreView;

fn member(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.to_owned()),
        ..CouncilSeat::default()
    }
}

fn ann() -> foundry_proto::factory::IdentityKey {
    foundry_proto::factory::IdentityKey::new("org", "ann@example.com")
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
    holding(mac, online, &[])
}

fn sample(owner: MachineId) -> Record<MachineSample> {
    Record {
        owner,
        version: 1,
        deleted: false,
        body: MachineSample::fixture(),
    }
}

fn held(logins: &[&str]) -> MachineHeld {
    MachineHeld {
        claude: Some(ClaudeCode {
            version: Some("9.0.0".into()),
        }),
        sandbox: Some(true),
        logins: logins.iter().map(|login| (*login).to_owned()).collect(),
        gateway: Some(GatewayKeys {
            key: true,
            management: false,
            url: GatewayUrlSource::Stored,
        }),
        ..MachineHeld::default()
    }
}

fn holding(mac: MachineId, online: bool, logins: &[&str]) -> StoreView {
    let view = StoreView::builder()
        .sample(sample(mac))
        .held(mac, held(logins));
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
fn members_no_machine_can_run_never_start_and_say_what_is_missing() {
    let (mac, mut settings) = fleet(&["fable", "opus"]);
    for member in &mut settings.council.members {
        member.account = Some(ann());
    }
    let placed = Book::default().place_question(&view(mac, true), &settings, ProjectId::random());
    assert!(
        matches!(&placed, QuestionPlace::Never(why) if why.contains("ann@example.com")),
        "{placed:?}"
    );
}

#[test]
fn a_member_its_machine_cannot_run_is_left_out_and_named_with_its_reason() {
    let (mac, mut settings) = fleet(&["fable", "opus", "sonnet"]);
    settings.council.members[1].account = Some(ann());
    let book = Book::default();
    let placed = book.place_question(&view(mac, true), &settings, ProjectId::random());
    let QuestionPlace::Partly {
        machine,
        members,
        missing,
    } = placed
    else {
        panic!("{placed:?}");
    };
    assert_eq!(machine, mac);
    assert_eq!(members, [member("fable"), member("sonnet")]);
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].provider, Provider::Claude);
    assert!(missing[0].reason.contains("ann@example.com"), "{missing:?}");
    assert_eq!(book.lock().gates_free(1), 0);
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

mod the_projects_token {
    use foundry_proto::factory::ProjectFactory;

    use super::*;

    fn needs(settings: &mut SharedSettings, logins: &[&str]) -> ProjectId {
        let project = ProjectId::random();
        settings.project_factory.insert(
            project,
            ProjectFactory {
                on: true,
                logins: logins.iter().map(|login| (*login).to_owned()).collect(),
                ..ProjectFactory::default()
            },
        );
        project
    }

    #[test]
    fn a_machine_that_cannot_fetch_the_project_is_waited_for() {
        let (mac, mut settings) = fleet(&["fable", "opus"]);
        let project = needs(&mut settings, &["tom"]);
        let placed = Book::default().place_question(&view(mac, true), &settings, project);
        assert!(
            matches!(&placed, QuestionPlace::Waits(why) if why.contains("no token for tom")),
            "{placed:?}"
        );
    }

    #[test]
    fn a_machine_that_holds_any_of_the_projects_logins_is_given_the_question() {
        let (mac, mut settings) = fleet(&["fable", "opus"]);
        let project = needs(&mut settings, &["tom", "ann"]);
        for login in ["tom", "ann"] {
            let seen = holding(mac, true, &[login]);
            assert_eq!(
                Book::default().place_question(&seen, &settings, project),
                QuestionPlace::On(mac),
                "{login}"
            );
        }
    }

    #[test]
    fn a_project_whose_factory_is_off_needs_no_login_on_the_machine() {
        let (mac, mut settings) = fleet(&["fable", "opus"]);
        let project = needs(&mut settings, &["tom"]);
        settings.project_factory.get_mut(&project).unwrap().on = false;
        assert_eq!(
            Book::default().place_question(&view(mac, true), &settings, project),
            QuestionPlace::On(mac)
        );
    }

    fn two_machines() -> (MachineId, MachineId, SharedSettings, ProjectId, StoreView) {
        let (few, mut settings) = fleet(&["fable", "opus", "sonnet"]);
        settings.council.members[2].account = Some(ann());
        let most = MachineId::random();
        settings.machines.push(Machine {
            id: most,
            name: "vps".to_owned(),
            address: String::new(),
            key: Default::default(),
        });
        let project = needs(&mut settings, &["tom", "ann"]);
        let mut view = StoreView::builder().account(AccountRecord {
            id: AccountId::random(),
            owner: most,
            provider: Provider::Claude,
            kind: AccountKind::Subscription,
            identity: ann(),
            email: "ann@example.com".to_owned(),
            plan: Plan::default(),
            directory: String::new(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        });
        for (id, login) in [(few, "tom"), (most, "ann")] {
            let mut loaded = sample(id);
            loaded.body.load_per_core = 0.6;
            view = view.sample(loaded).held(id, held(&[login])).online(id);
        }
        (few, most, settings, project, view.build())
    }

    #[test]
    fn the_machine_with_the_most_members_takes_it_whichever_login_it_holds() {
        let (_, most, settings, project, seen) = two_machines();
        assert_eq!(
            Book::default().place_question(&seen, &settings, project),
            QuestionPlace::On(most)
        );
    }

    #[test]
    fn a_busy_machine_with_the_most_members_is_waited_for_whichever_login_it_holds() {
        let (_, most, mut settings, project, seen) = two_machines();
        settings.limits.insert(
            most,
            Limits {
                max_load_per_core: 0.5,
                ..Limits::NONE
            },
        );
        let placed = Book::default().place_question(&seen, &settings, project);
        assert!(matches!(placed, QuestionPlace::Waits(_)), "{placed:?}");
    }
}

#[test]
fn a_council_that_waits_keeps_a_machine_that_runs_only_some_of_its_seats() {
    let (mac, mut settings) = fleet(&["fable", "opus"]);
    settings.council = settings.council.clone().with(
        CouncilLens::Intent,
        CouncilSeat {
            account: Some(ann()),
            ..CouncilSeat::default()
        },
    );
    let book = Book::default();
    gate_waits(&book);
    {
        let mut state = book.lock();
        state.queue[0].need = placing::Need::Council;
        state.queue[0].room = true;
    }
    let seen = holding(mac, true, &["tom"]);
    let kept = book.lock().for_gates(
        &seen,
        &settings,
        &BTreeSet::new(),
        None,
        None,
        placing::Need::Council,
    );
    assert_eq!(kept.machines, [mac].into());
}
