use super::*;
use foundry_proto::factory::{ClaudeCode, GatewayKeys, GatewayUrlSource, MachineHeld};
use foundry_proto::settings::{CouncilGate, CouncilSeat};

fn sent(gate: Option<Value>) -> Value {
    let mut body = json!({ "on": false, "paused": false });
    if let Some(gate) = gate {
        body["council_gate"] = gate;
    }
    body
}

fn holding(gate: Option<CouncilGate>) -> Option<ProjectFactory> {
    Some(ProjectFactory {
        logins: vec!["softfac-bot".into()],
        council_gate: gate,
        ..ProjectFactory::default()
    })
}

async fn alone(gate: Option<CouncilGate>) -> Served {
    let mut fleet = fleet(1, &format!("https://github.com/{REPO}"), holding(gate)).await;
    fleet.remove(0)
}

fn path() -> String {
    format!("/api/projects/{}/factory", project_id())
}

fn gate_of(served: &Served) -> Option<CouncilGate> {
    factory_of(served).unwrap().council_gate
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_gate_is_off_or_follows_the_default_and_a_save_that_leaves_it_out_keeps_it() {
    let served = alone(None).await;
    for (body, wanted) in [
        (sent(Some(json!("off"))), Some(CouncilGate::Off)),
        (sent(None), Some(CouncilGate::Off)),
        (sent(Some(json!(null))), Some(CouncilGate::Off)),
        (sent(Some(json!(""))), None),
        (sent(None), None),
    ] {
        let (status, answer) = served.post(&path(), Some(body.clone())).await;
        assert_eq!(status, 200, "{body} answered {answer}");
        assert_eq!(gate_of(&served), wanted, "{body}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_gate_takes_neither_decides_yet_nor_advises_while_the_council_cannot_answer() {
    let served = alone(Some(CouncilGate::Off)).await;
    for (word, words) in [
        (
            "advises",
            "The council cannot answer questions: it needs at least two members on different models.",
        ),
        (
            "decides",
            "The council's gate cannot be turned on in this version yet.",
        ),
        (
            "sometimes",
            "The council's gate is off, advises or decides, or blank to follow the default.",
        ),
    ] {
        let (status, answer) = served.post(&path(), Some(sent(Some(json!(word))))).await;
        assert_eq!(status, 422, "{word} answered {answer}");
        assert_eq!(answer["error"], json!(words), "{word}");
        assert_eq!(answer["field"], json!("council_gate"), "{word}");
        assert_eq!(gate_of(&served), Some(CouncilGate::Off), "{word}");
    }
}

fn seat_on(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.into()),
        ..CouncilSeat::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_gate_takes_advises_once_the_council_can_answer_and_its_seats_are_ready() {
    let served = alone(Some(CouncilGate::Off)).await;
    let path = path();
    let asked = || served.post(&path, Some(sent(Some(json!("advises")))));
    {
        let mut store = served.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.council.members = vec![seat_on("opus"), seat_on("sonnet")];
        store.apply_settings(settings).unwrap();
    }
    let (status, answer) = asked().await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(gate_of(&served), Some(CouncilGate::Off));

    let held = MachineHeld {
        sandbox: Some(true),
        claude: Some(ClaudeCode {
            version: Some("9.0.0".into()),
        }),
        gateway: Some(GatewayKeys {
            key: true,
            management: false,
            url: GatewayUrlSource::Stored,
        }),
        ..MachineHeld::default()
    };
    served
        .store
        .lock()
        .unwrap()
        .write_own_factory(served.me, FactoryBody::Held(held))
        .unwrap();
    let (status, answer) = asked().await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(gate_of(&served), Some(CouncilGate::Advises));
}
