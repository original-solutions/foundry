use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, ClaudeCode, FactoryBody,
    GatewayKeys, GatewayUrlSource, IdentityKey, MachineHeld, Plan,
};
use foundry_proto::ids::{AccountId, LensId};
use foundry_proto::settings::{AddedLens, CouncilGate};
use serde_json::json;

use super::*;

const RELOAD: &str = "These seats changed in a newer version of this page. Reload it.";

fn grok() -> Value {
    json!({ "agent": { "provider": "grok", "model": "grok-4.5", "effort": "high" } })
}

fn codex() -> Value {
    json!({ "codex": { "model": "gpt-5.5", "effort": "high" } })
}

fn on_grok() -> CouncilSeat {
    CouncilSeat {
        agent: Some(SeatAgent {
            provider: Provider::Grok,
            model: "grok-4.5".into(),
            effort: Some("high".into()),
        }),
        ..CouncilSeat::default()
    }
}

fn on_codex() -> CouncilSeat {
    CouncilSeat {
        codex: Some(AgentModel {
            model: "gpt-5.5".into(),
            effort: "high".into(),
        }),
        ..CouncilSeat::default()
    }
}

fn on_claude(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.into()),
        ..CouncilSeat::default()
    }
}

fn account() -> IdentityKey {
    IdentityKey::new("org-1", "one@example.com")
}

fn with_account(seat: CouncilSeat) -> CouncilSeat {
    CouncilSeat {
        account: Some(account()),
        ..seat
    }
}

fn budget() -> AddedLens {
    AddedLens {
        id: LensId::random(),
        name: "Budget".into(),
        question: "What does this cost to run?".into(),
    }
}

fn on_another_grok() -> CouncilSeat {
    let mut seat = on_grok();
    if let Some(agent) = seat.agent.as_mut() {
        agent.model = "grok-other".into();
    }
    seat
}

fn every_seat_on(account: &IdentityKey) -> CouncilSettings {
    let council = whole_council();
    let seats = council.seats().to_vec();
    seats.into_iter().fold(council, |council, held| {
        council.with(
            held.lens,
            CouncilSeat {
                account: Some(account.clone()),
                ..on_grok()
            },
        )
    })
}

fn whole_council() -> CouncilSettings {
    let mut council = CouncilSettings::default();
    council.members = vec![on_claude("opus"), on_grok()];
    council.lenses = vec![budget()];
    council
}

async fn saved(served: &Served, body: Value) -> CouncilSettings {
    let (status, answer) = served.post(&body).await;
    assert_eq!(status, 200, "{body} answered {answer}");
    let council = served.settings().council;
    assert_eq!(
        answer["settings"],
        serde_json::to_value(&council).unwrap(),
        "{body}"
    );
    council
}

fn message(text: &str, field: &str) -> (String, Value) {
    (text.to_owned(), json!(field))
}

fn able(served: &Served, grok_accounts: &[&str]) {
    let mut store = served.store.lock().unwrap();
    let me = store.settings().unwrap().machines[0].id;
    let agent = AgentHeld {
        provider: Provider::Grok,
        version: Some("9.0.0".into()),
        models: Vec::new(),
        seat: AgentCan {
            can: true,
            ..AgentCan::default()
        },
        build: AgentCan::default(),
        signed_in: None,
        accounts: false,
    };
    let held = MachineHeld {
        agents: vec![agent],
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
    let signed = grok_accounts.iter().map(|email| {
        let id = AccountId::random();
        FactoryBody::Account(AccountRecord {
            id,
            owner: me,
            provider: Provider::Grok,
            kind: AccountKind::Subscription,
            identity: IdentityKey::new("org-1", email),
            email: (*email).to_owned(),
            plan: Plan::default(),
            directory: format!("/accounts/{id}"),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        })
    });
    for body in std::iter::once(FactoryBody::Held(held)).chain(signed) {
        store.write_own_factory(me, body).unwrap();
    }
}

mod members {
    use super::*;

    #[tokio::test]
    async fn members_save_in_order_and_read_back_with_the_seats_untouched() {
        let served = Served::new().await;
        let seats = served.settings().council.seats().to_vec();
        let council = saved(
            &served,
            json!({ "members": [{ "model": "opus", "effort": "high" }, codex(), grok(), {}] }),
        )
        .await;
        let first = CouncilSeat {
            effort: Some("high".into()),
            ..on_claude("opus")
        };
        assert_eq!(
            council.members,
            [first, on_codex(), on_grok(), CouncilSeat::default()]
        );
        assert_eq!(council.seats(), seats);
    }

    #[tokio::test]
    async fn a_member_without_a_model_and_an_effort_of_its_own_is_refused() {
        let served = Served::new().await;
        let agent = |provider: &str, rest: Value| {
            let mut agent = rest;
            agent["provider"] = json!(provider);
            json!({ "agent": agent })
        };
        for (provider, words) in [
            (
                "codex",
                "Choose a Codex model and an effort for this member.",
            ),
            ("grok", "Choose a Grok model and an effort for this member."),
        ] {
            for rest in [
                json!({}),
                json!({ "model": "some-model" }),
                json!({ "effort": "high" }),
                json!({ "model": " ", "effort": "high" }),
            ] {
                let member = agent(provider, rest);
                let (error, field) = served.refused(json!({ "members": [{}, member] })).await;
                assert_eq!(error, words, "{member}");
                assert!(
                    field.as_str().unwrap().starts_with("members_1_"),
                    "{field} for {member}"
                );
            }
        }
        assert_eq!(
            served
                .refused(json!({ "members": [{ "codex": { "model": "gpt-5.5" } }] }))
                .await,
            message(
                "Choose a Codex model and an effort for this member.",
                "members_0_codex"
            )
        );
    }

    #[tokio::test]
    async fn a_member_has_no_lens_and_runs_on_one_agent() {
        let served = Served::new().await;
        let (error, _) = served
            .refused(json!({ "members": [{ "lens": "intent" }] }))
            .await;
        assert_eq!(
            error,
            "a council member takes model, effort, codex, agent and account only; members_0 \
             sends \"lens\""
        );
        let mut both = grok();
        both["codex"] = codex()["codex"].clone();
        assert_eq!(
            served.refused(json!({ "members": [both] })).await,
            message(
                "A member runs on one agent. Send agent or codex, not both.",
                "members_0_agent"
            )
        );
        let (_, field) = served.refused(json!({ "members": {} })).await;
        assert_eq!(field, json!("members"));
        served.refused(json!({ "members": ["opus"] })).await;
    }

    #[tokio::test]
    async fn left_out_members_stay_and_an_explicit_empty_list_clears_them() {
        let served = Served::new().await;
        let held = whole_council();
        served.hold(held.clone());
        let seats = json!({ "seats": [{ "lens": "intent", "model": "opus" }] });
        let council = saved(&served, seats).await;
        assert_eq!(council.members, held.members);
        assert_eq!(council.lenses, held.lenses);
        assert_eq!(council.seats().len(), 1);

        let council = saved(&served, whole()).await;
        assert_eq!(council.members, held.members);
        assert_eq!(council.lenses, held.lenses);
        assert_eq!(council.seats().len(), 3);

        let council = saved(&served, json!({ "members": [] })).await;
        assert_eq!(council.members, []);
        assert_eq!(council.lenses, held.lenses);

        served.hold(held.clone());
        let council = saved(&served, json!({ "members": null, "lenses": null })).await;
        assert_eq!(council.members, []);
        assert_eq!(council.lenses, []);
    }

    #[tokio::test]
    async fn everything_saves_in_one_edit() {
        let served = Served::new().await;
        let council = saved(
            &served,
            json!({
                "seats": [{ "lens": "intent" }, { "lens": "correctness" }],
                "members": [{ "model": "opus" }],
                "lenses": [{ "name": "Budget", "question": "What does this cost to run?" }],
                "gate": "off",
            }),
        )
        .await;
        assert_eq!(council.seats().len(), 2);
        assert_eq!(council.members, [on_claude("opus")]);
        assert_eq!(council.lenses.len(), 1);
        assert!(council.gate.is_off());
    }
}

mod lenses {
    use super::*;

    fn sent(lens: &AddedLens) -> Value {
        json!({ "id": lens.id, "name": lens.name, "question": lens.question })
    }

    #[tokio::test]
    async fn a_lens_is_added_its_question_edited_and_it_is_removed_under_one_id() {
        let served = Served::new().await;
        let added = saved(
            &served,
            json!({ "lenses": [{ "name": " Budget ", "question": "What does this cost?" }] }),
        )
        .await
        .lenses;
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].name, "Budget");
        assert_eq!(added[0].question, "What does this cost?");

        let mut edited = added[0].clone();
        edited.question = "Who pays for this?".into();
        let body =
            json!({ "lenses": [sent(&edited), { "name": "Tone", "question": "Is it kind?" }] });
        let both = saved(&served, body).await.lenses;
        assert_eq!(both[0], edited);
        assert_eq!(both[1].name, "Tone");
        assert_ne!(both[1].id, both[0].id);

        let left = saved(&served, json!({ "lenses": [sent(&both[1])] })).await;
        assert_eq!(left.lenses, both[1..]);
        assert_eq!(saved(&served, json!({ "lenses": [] })).await.lenses, []);
    }

    #[tokio::test]
    async fn a_name_another_lens_has_is_refused() {
        let served = Served::new().await;
        served.hold(whole_council());
        let held = served.settings().council.lenses[0].clone();
        for name in [
            "Budget",
            " budget ",
            "Correctness",
            "shipping risk",
            "INTENT",
        ] {
            let body = json!({ "lenses": [sent(&held), { "name": name, "question": "Why?" }] });
            assert_eq!(
                served.refused(body).await,
                message("A lens with this name exists.", "lenses_1_name"),
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_built_in_lens_can_be_neither_edited_nor_removed() {
        let served = Served::new().await;
        for lens in CouncilLens::ALL {
            let body = json!({ "lenses": [
                { "id": lens.as_str(), "name": "Mine", "question": "Mine?" }
            ] });
            assert_eq!(
                served.refused(body).await,
                message(
                    "Correctness, Shipping risk and Intent cannot be changed.",
                    "lenses_0_id"
                )
            );
        }
        let council = saved(&served, json!({ "lenses": [] })).await;
        assert_eq!(council.seats().len(), 3);
    }

    #[tokio::test]
    async fn a_lens_keeps_its_id_and_its_name() {
        let served = Served::new().await;
        served.hold(whole_council());
        let mut held = served.settings().council.lenses[0].clone();
        held.name = "Money".into();
        assert_eq!(
            served.refused(json!({ "lenses": [sent(&held)] })).await,
            message(
                "A lens keeps its name. Remove it and add another.",
                "lenses_0_name"
            )
        );
        let unknown = budget();
        for id in [json!(unknown.id), json!("nonsense"), json!(7)] {
            let body = json!({ "lenses": [{ "id": id, "name": "Tone", "question": "Kind?" }] });
            assert_eq!(
                served.refused(body).await,
                message("The council has no lens with this id.", "lenses_0_id")
            );
        }
        let held = served.settings().council.lenses[0].clone();
        let twice = json!({ "lenses": [sent(&held), sent(&held)] });
        let (_, field) = served.refused(twice).await;
        assert_eq!(field, json!("lenses_1_id"));
    }

    #[tokio::test]
    async fn a_lens_needs_a_name_and_a_question_of_a_fair_length() {
        let served = Served::new().await;
        let long = |n: usize| "é".repeat(n);
        let name = "A lens needs a name of up to 60 characters.";
        let question = "A lens needs a question of up to 2000 characters.";
        for (lens, words, field) in [
            (json!({ "question": "Why?" }), name, "lenses_0_name"),
            (
                json!({ "name": " ", "question": "Why?" }),
                name,
                "lenses_0_name",
            ),
            (
                json!({ "name": long(61), "question": "Why?" }),
                name,
                "lenses_0_name",
            ),
            (
                json!({ "name": "a\nb", "question": "Why?" }),
                name,
                "lenses_0_name",
            ),
            (json!({ "name": "Tone" }), question, "lenses_0_question"),
            (
                json!({ "name": "Tone", "question": "" }),
                question,
                "lenses_0_question",
            ),
            (
                json!({ "name": "Tone", "question": long(2001) }),
                question,
                "lenses_0_question",
            ),
        ] {
            assert_eq!(
                served.refused(json!({ "lenses": [lens] })).await,
                message(words, field),
                "{lens}"
            );
        }
        let most = json!({ "lenses": [{ "name": long(60), "question": long(2000) }] });
        assert_eq!(saved(&served, most).await.lenses.len(), 1);
        served.refused(json!({ "lenses": "Tone" })).await;
        served.refused(json!({ "lenses": ["Tone"] })).await;
        let extra = json!({ "lenses": [{ "name": "A", "question": "B?", "agent": "grok" }] });
        served.refused(extra).await;
    }

    #[tokio::test]
    async fn a_lens_a_seat_uses_is_not_removed_until_the_seat_goes() {
        let served = Served::new().await;
        let lens = budget();
        let mut council = CouncilSettings::of(vec![
            LensSeat {
                lens: CouncilLens::Intent,
                seat: CouncilSeat::default(),
            },
            LensSeat {
                lens: CouncilLens::Added(lens.id),
                seat: CouncilSeat::default(),
            },
        ]);
        council.lenses = vec![lens];
        served.hold(council);
        assert_eq!(
            served.refused(json!({ "lenses": [] })).await,
            message(
                "A seat uses the lens Budget. Change the seat first.",
                "lenses"
            )
        );
        let both = json!({ "seats": [{ "lens": "intent" }], "lenses": [] });
        assert_eq!(saved(&served, both).await.lenses, []);
    }

    #[tokio::test]
    async fn a_seat_sits_on_a_lens_the_council_holds_and_on_no_other() {
        let served = Served::new().await;
        served.hold(whole_council());
        let id = served.settings().council.lenses[0].id;
        let mut second = grok();
        second["lens"] = json!(id);
        let both = json!({ "seats": [{ "lens": "intent" }, second, { "lens": id }] });
        let council = saved(&served, both).await;
        let on = |lens: CouncilLens, seat: CouncilSeat| LensSeat { lens, seat };
        assert_eq!(
            council.seats(),
            [
                on(CouncilLens::Intent, CouncilSeat::default()),
                on(CouncilLens::Added(id), on_grok()),
                on(CouncilLens::Added(id), CouncilSeat::default()),
            ]
        );
        assert_eq!(
            served
                .refused(json!({ "seats": [{ "lens": "budget" }] }))
                .await,
            message(
                "A seat's lens is one of correctness, shipping_risk or intent.",
                "seats_0_lens"
            )
        );
        let (_, field) = served
            .refused(json!({ "seats": [{ "lens": LensId::random() }] }))
            .await;
        assert_eq!(field, json!("seats_0_lens"));
    }
}

mod gate {
    use super::*;

    #[tokio::test]
    async fn off_is_always_taken_and_a_default_is_never_decides_or_another_word() {
        let served = Served::new().await;
        for off in [json!("off"), json!(""), json!(null)] {
            assert!(saved(&served, json!({ "gate": off })).await.gate.is_off());
        }
        for (gate, words) in [
            (
                json!("decides"),
                "The default cannot be Decides. Choose it on a project.",
            ),
            (
                json!("sometimes"),
                "The council's gate is off, advises or decides.",
            ),
            (
                json!(true),
                "The council's gate is off, advises or decides.",
            ),
        ] {
            assert_eq!(
                served.refused(json!({ "gate": gate })).await,
                message(words, "gate"),
                "{gate}"
            );
        }
    }

    #[tokio::test]
    async fn advises_is_refused_while_the_council_cannot_answer_and_names_what_is_missing() {
        let served = Served::new().await;
        let advises = json!({ "gate": "advises" });
        assert_eq!(
            served.refused(advises.clone()).await,
            message(
                "The council cannot answer questions: it needs at least two members on different models.",
                "gate"
            )
        );
        let mut groks = whole_council();
        groks.members = vec![on_grok(), on_another_grok()];
        served.hold(groks);
        able(&served, &[]);
        assert_eq!(
            served.refused(advises.clone()).await,
            message(
                "The council cannot answer questions: no Grok account is signed in.",
                "gate"
            )
        );
        assert!(served.settings().council.gate.is_off());
        able(&served, &["one@example.com"]);
        assert_eq!(saved(&served, advises).await.gate, CouncilGate::Advises);
    }

    #[tokio::test]
    async fn advises_is_taken_while_one_member_and_one_seat_are_available() {
        let served = Served::new().await;
        able(&served, &[]);
        served.hold(whole_council().with(CouncilLens::Intent, on_grok()));
        let advises = json!({ "gate": "advises" });
        assert_eq!(saved(&served, advises).await.gate, CouncilGate::Advises);
    }

    #[tokio::test]
    async fn advises_is_refused_while_no_machine_can_run_the_seats() {
        let served = Served::new().await;
        able(&served, &["one@example.com"]);
        let other = IdentityKey::new("org-1", "two@example.com");
        let mut council = every_seat_on(&other);
        served.hold(council.clone());
        assert_eq!(
            served.refused(json!({ "gate": "advises" })).await,
            message(
                "No machine can run the council's seats: two@example.com is not signed in.",
                "gate"
            )
        );

        council.gate = CouncilGate::Advises;
        served.hold(council);
        let kept = saved(&served, json!({ "gate": "advises", "members": [] })).await;
        assert_eq!(kept.gate, CouncilGate::Advises);
        assert!(saved(&served, json!({ "gate": "off" })).await.gate.is_off());
    }

    #[tokio::test]
    async fn advises_is_checked_against_the_seats_and_members_saved_with_it() {
        let served = Served::new().await;
        able(&served, &["one@example.com"]);
        let all = json!({ "gate": "advises", "members": [{ "model": "opus" }, grok()] });
        assert_eq!(saved(&served, all).await.gate, CouncilGate::Advises);
    }

    #[tokio::test]
    async fn a_left_out_gate_stays_and_an_explicit_empty_one_clears_it() {
        let served = Served::new().await;
        let mut held = whole_council();
        held.gate = CouncilGate::Advises;
        served.hold(held);
        assert_eq!(saved(&served, whole()).await.gate, CouncilGate::Advises);
        assert_eq!(
            saved(&served, json!({ "members": [] })).await.gate,
            CouncilGate::Advises
        );
        assert!(saved(&served, json!({ "gate": "" })).await.gate.is_off());
    }
}

mod accounts {
    use super::*;

    #[tokio::test]
    async fn a_seat_and_a_member_keep_the_account_they_name() {
        let served = Served::new().await;
        let mut seat = grok();
        seat["account"] = json!(account());
        let member = seat.clone();
        seat["lens"] = json!("intent");
        let mut each = whole();
        each["intent"] = json!({ "account": account() });
        assert_eq!(
            saved(&served, each).await.seats()[2].seat,
            with_account(CouncilSeat::default())
        );
        served.hold(CouncilSettings::default());
        let council = saved(&served, json!({ "seats": [seat], "members": [member] })).await;
        assert_eq!(council.seats()[0].seat, with_account(on_grok()));
        assert_eq!(council.members, [with_account(on_grok())]);
        let (_, field) = served
            .refused(json!({ "members": [{ "account": 7 }] }))
            .await;
        assert_eq!(field, json!("members_0_account"));
    }

    #[tokio::test]
    async fn seats_that_leave_the_account_out_are_refused_while_a_stored_seat_has_one() {
        let served = Served::new().await;
        served.hold(CouncilSettings::default().with(CouncilLens::Intent, with_account(on_grok())));
        let mut part = whole();
        part["intent"] = json!({ "account": "" });
        for body in [
            whole(),
            part,
            json!({ "seats": [{ "lens": "intent" }] }),
            json!({ "seats": [{ "lens": "intent", "account": "" }, { "lens": "correctness" }] }),
        ] {
            assert_eq!(
                served.refused(body.clone()).await,
                message(RELOAD, "seats"),
                "{body}"
            );
        }
        let council = saved(&served, json!({ "members": [{}] })).await;
        assert_eq!(council.seats()[2].seat, with_account(on_grok()));

        for none in [json!(""), json!(null)] {
            served.hold(
                CouncilSettings::default().with(CouncilLens::Intent, with_account(on_grok())),
            );
            let mut seat = grok();
            seat["lens"] = json!("intent");
            seat["account"] = none;
            let council = saved(&served, json!({ "seats": [seat] })).await;
            assert_eq!(council.seats()[0].seat, on_grok());
        }
    }

    #[tokio::test]
    async fn members_that_leave_the_account_out_are_refused_while_a_stored_member_has_one() {
        let served = Served::new().await;
        let mut held = CouncilSettings::default();
        held.members = vec![with_account(on_grok())];
        served.hold(held.clone());
        assert_eq!(
            served.refused(json!({ "members": [grok()] })).await,
            message(
                "These members changed in a newer version of this page. Reload it.",
                "members"
            )
        );
        assert_eq!(saved(&served, whole()).await.members, held.members);
        assert_eq!(saved(&served, json!({ "members": [] })).await.members, []);
    }

    #[tokio::test]
    async fn changing_an_agent_clears_the_account() {
        let served = Served::new().await;
        let mut held =
            CouncilSettings::default().with(CouncilLens::Intent, with_account(on_grok()));
        held.members = vec![with_account(on_grok())];
        served.hold(held.clone());
        let mut moved = codex();
        moved["account"] = json!(account());
        let mut seat = moved.clone();
        seat["lens"] = json!("intent");
        let council = saved(&served, json!({ "seats": [seat], "members": [moved] })).await;
        assert_eq!(council.seats()[0].seat, on_codex());
        assert_eq!(council.members, [on_codex()]);

        served.hold(held.clone());
        let mut each = whole();
        for lens in CouncilLens::ALL {
            each[lens.as_str()] = json!({ "account": "" });
        }
        each["intent"] = json!({ "agent": null, "account": account() });
        let council = saved(&served, each).await;
        assert_eq!(council.seats()[2].seat, CouncilSeat::default());

        served.hold(held.clone());
        let mut same = grok();
        same["account"] = json!(account());
        let council = saved(&served, json!({ "members": [same] })).await;
        assert_eq!(council.members, held.members);
    }
}

#[tokio::test]
async fn an_edit_that_names_nothing_or_something_else_is_refused() {
    let served = Served::new().await;
    served.refused(json!({})).await;
    let mut unknown = json!({ "members": [] });
    unknown["person"] = json!(true);
    assert_eq!(
        served.refused(unknown).await.0,
        "the council settings have no seat \"person\""
    );
    let mut part = json!({ "members": [] });
    part["intent"] = json!({});
    served.refused(part).await;
}

mod what_a_save_leaves_out {
    use super::*;

    #[test]
    fn a_save_keeps_exactly_what_it_leaves_out() {
        let lens = || on_claude("opus");
        let kept = |seats, members, lenses, gate| KeptCouncil {
            seats,
            members,
            lenses,
            gate,
        };
        for (body, keeps) in [
            (json!({ "seats": [] }), kept(false, true, true, true)),
            (
                json!({ "correctness": lens(), "intent": lens(), "regression": lens() }),
                kept(false, true, true, true),
            ),
            (json!({ "members": [] }), kept(true, false, true, true)),
            (json!({ "lenses": [] }), kept(true, true, false, true)),
            (json!({ "gate": "off" }), kept(true, true, true, false)),
            (
                json!({ "seats": [], "members": [], "lenses": [], "gate": "off" }),
                kept(false, false, false, false),
            ),
            (json!({}), kept(false, true, true, true)),
        ] {
            assert_eq!(left_out(body.as_object().unwrap()), keeps, "{body}");
        }
    }

    fn members(model: &str) -> CouncilSettings {
        let mut council = CouncilSettings::default();
        council.members = vec![on_claude(model)];
        council
    }

    #[tokio::test]
    async fn a_save_answers_with_the_council_held_after_it() {
        let served = Served::new().await;
        let me = served.settings().machines[0].id;
        let held_now = members("haiku").with(CouncilLens::Intent, on_claude("opus"));
        let stamp = {
            let mut store = served.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.council = held_now.clone();
            let stamp = Stamp {
                seq: held.seq,
                by: me,
            };
            let key = StampKey::Setting(SettingKey::Council);
            held.stamps.insert(key, stamp);
            store.apply_settings(held).unwrap();
            stamp
        };
        let keeps = KeptCouncil {
            seats: true,
            ..KeptCouncil::default()
        };
        let within = Duration::from_millis(50);
        let answer = |stamp| as_stored(&served.store, stamp, keeps, members("sonnet"), within);
        assert_eq!(answer(stamp).await, held_now);

        let later = Stamp {
            seq: stamp.seq + 1,
            by: me,
        };
        let filled = members("sonnet").with(CouncilLens::Intent, on_claude("opus"));
        assert_eq!(answer(later).await, filled);
    }

    #[tokio::test]
    async fn a_save_made_behind_the_acting_copy_keeps_what_it_left_out_and_answers_with_the_result()
    {
        let newer = members("haiku").with(CouncilLens::Intent, on_claude("opus"));
        let seat = json!({ "lens": "intent", "model": "sonnet", "effort": "high" });
        let member = json!({ "model": "sonnet", "effort": "high" });
        for (body, keeps_members) in [
            (json!({ "seats": [seat] }), true),
            (json!({ "members": [member] }), false),
        ] {
            let served = Served::behind_the_acting_copy(newer.clone()).await;
            assert!(served.settings().council.is_default());
            let mut changes = served.acting.lock().unwrap().changes();
            changes.mark_unchanged();
            let (acting, store) = (served.acting.clone(), served.store.clone());
            let passed_on = tokio::spawn(async move {
                changes.changed().await.unwrap();
                let held = acting.lock().unwrap().settings().unwrap();
                store.lock().unwrap().apply_settings(held).unwrap();
            });
            let answer = saved(&served, body).await;
            passed_on.await.unwrap();
            let held = served.acting.lock().unwrap().settings().unwrap().council;
            assert_eq!(answer, held);
            assert_eq!(held.members == newer.members, keeps_members);
            assert_eq!(held.seats() == newer.seats(), !keeps_members);
            assert!(!held.members.is_empty() && !held.seats().is_empty());
        }
    }
}

mod what_the_members_lack {
    use super::*;

    async fn lacks(served: &Served) -> Value {
        let (status, answer) = served.ask("GET /api/council/members", String::new()).await;
        assert_eq!(status, 200, "{answer}");
        answer
    }

    fn missing(text: &str) -> Value {
        json!({ "missing": format!("The council cannot answer questions: {text}.") })
    }

    #[tokio::test]
    async fn two_members_on_different_models_are_asked_for_first() {
        let served = Served::new().await;
        let too_few = missing("it needs at least two members on different models");
        assert_eq!(lacks(&served).await, too_few);

        able(&served, &["one@example.com"]);
        let mut council = whole_council();
        council.members = vec![on_grok(), on_grok()];
        served.hold(council);
        assert_eq!(lacks(&served).await, too_few);
    }

    #[tokio::test]
    async fn the_agent_or_account_no_machine_has_is_named() {
        let served = Served::new().await;
        served.hold(whole_council());
        able(&served, &[]);
        assert_eq!(
            lacks(&served).await,
            json!({ "notice": "1 of 2 members can run now. Grok: no machine is signed in." })
        );

        able(&served, &["two@example.com"]);
        assert_eq!(lacks(&served).await, json!({}));

        let mut council = whole_council();
        council.members[1] = with_account(on_grok());
        served.hold(council.clone());
        assert_eq!(
            lacks(&served).await,
            json!({
                "notice": "1 of 2 members can run now. Grok: one@example.com is not signed in.",
            })
        );

        council.members[0] = with_account(on_another_grok());
        served.hold(council);
        assert_eq!(
            lacks(&served).await,
            missing("one@example.com is not signed in")
        );
    }

    #[tokio::test]
    async fn only_the_members_are_read_and_not_the_seats() {
        let served = Served::new().await;
        able(&served, &["two@example.com"]);
        let council = whole_council().with(CouncilLens::Intent, with_account(on_grok()));
        served.hold(council);
        assert_eq!(lacks(&served).await, json!({}));
    }
}

mod newest_question {
    use foundry_proto::director_thread::{
        CouncilAbsent, CouncilAsked, CouncilMember, CouncilVote, DirectorAct, DirectorAction,
        DirectorActionState, DirectorIssue, DirectorMessageId,
    };
    use foundry_proto::factory::RunId;
    use foundry_proto::ids::ProjectId;
    use foundry_proto::settings::Project;

    use super::*;

    fn vote(member: &str, choice: u32) -> CouncilVote {
        CouncilVote {
            member: member.into(),
            provider: Provider::Claude,
            model: "opus".into(),
            choice: Some(choice),
            why: "It is smaller.".into(),
        }
    }

    fn member(name: &str) -> CouncilMember {
        CouncilMember {
            name: name.into(),
            provider: Provider::Claude,
            model: "opus".into(),
            effort: "high".into(),
            account: None,
        }
    }

    fn voted(decided: Option<u32>) -> CouncilAsked {
        CouncilAsked {
            turn_at: Some("2027-01-02T10:00:00Z".into()),
            votes: vec![
                vote("Member 01", 1),
                vote("Member 02", decided.unwrap_or(2)),
            ],
            decided,
            ..CouncilAsked::default()
        }
    }

    fn asks(served: &Served, seq: u64, question: &str, decided: Option<u32>, run: Option<RunId>) {
        asks_with(served, seq, question, run, voted(decided));
    }

    fn asks_with(
        served: &Served,
        seq: u64,
        question: &str,
        run: Option<RunId>,
        asked: CouncilAsked,
    ) {
        let mut store = served.store.lock().unwrap();
        let me = store.settings().unwrap().machines[0].id;
        let action = DirectorAction {
            message: DirectorMessageId(uuid::Uuid::from_u128(u128::from(seq))),
            reply: Stamp { seq, by: me },
            index: 0,
            at: "2027-01-02T10:00:00Z".into(),
            act: DirectorAct::Council {
                question: question.into(),
                choices: vec!["Keep it".into(), "Drop it".into()],
                leaning: 2,
                why: "I think so.".into(),
                issues: match run {
                    None => vec![DirectorIssue {
                        repo: "acme/app".into(),
                        issue: 7.into(),
                    }],
                    Some(_) => Vec::new(),
                },
                runs: run.into_iter().collect(),
            },
            before: None,
            releases: Vec::new(),
            result: None,
            state: match asked.decided {
                Some(_) => DirectorActionState::Done,
                None => DirectorActionState::Refused {
                    reason: "The members did not agree.".into(),
                },
            },
            council: Some(asked),
        };
        store
            .write_own_factory(me, FactoryBody::DirectorAction(action))
            .unwrap();
    }

    fn with_project(served: &Served) {
        let mut store = served.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.projects.push(Project {
            id: ProjectId::random(),
            name: "App".into(),
            repo: "https://github.com/acme/app.git".into(),
            login: None,
        });
        store.apply_settings(settings).unwrap();
    }

    async fn newest(served: &Served) -> Value {
        let (status, answer) = served.ask("GET /api/council/members", String::new()).await;
        assert_eq!(status, 200, "{answer}");
        answer["newest"].clone()
    }

    #[tokio::test]
    async fn nothing_is_shown_before_a_question_is_asked() {
        let served = Served::new().await;
        assert_eq!(newest(&served).await, Value::Null);
    }

    #[tokio::test]
    async fn a_question_shows_what_it_was_about_and_each_vote() {
        let served = Served::new().await;
        with_project(&served);
        asks(&served, 4, "Keep the field?", Some(1), None);
        let ballot = |member: &str| {
            json!({
                "member": member, "provider": "claude", "model": "opus",
                "choice": 1, "why": "It is smaller.",
            })
        };
        assert_eq!(
            newest(&served).await,
            json!({
                "question": "Keep the field?",
                "choices": ["Keep it", "Drop it"],
                "project_name": "App",
                "issue": 7,
                "votes": [ballot("Member 01"), ballot("Member 02")],
                "decided": 1,
                "state": "done",
            })
        );
    }

    #[tokio::test]
    async fn a_question_some_members_missed_keeps_how_many_ran_and_why() {
        let served = Served::new().await;
        let asked = CouncilAsked {
            members: vec![member("Member 01"), member("Member 02")],
            missing: vec![CouncilAbsent {
                provider: Provider::Grok,
                reason: "not signed in".into(),
            }],
            ..voted(Some(1))
        };
        asks_with(&served, 4, "Keep the field?", None, asked);
        able(&served, &["one@example.com"]);
        let shown = newest(&served).await;
        assert_eq!(shown["ran"], 2);
        assert_eq!(
            shown["missing"],
            json!([{ "provider": "grok", "reason": "not signed in" }])
        );
    }

    #[tokio::test]
    async fn a_question_about_a_run_shows_the_issue_of_the_run() {
        let served = Served::new().await;
        let run = RunId::new("acme/app", 9, 1).unwrap();
        asks(&served, 4, "Keep the field?", Some(1), Some(run));
        let shown = newest(&served).await;
        assert_eq!(shown["issue"], 9);
        assert_eq!(shown.get("project_name"), None);
    }

    #[tokio::test]
    async fn the_newest_decision_stays_when_a_later_question_had_none() {
        let served = Served::new().await;
        asks(&served, 9, "Second?", Some(2), None);
        asks(&served, 4, "First?", Some(1), None);
        asks(&served, 12, "Third?", None, None);
        assert_eq!(newest(&served).await["question"], "Second?");
    }

    #[tokio::test]
    async fn a_question_no_council_decided_shows_while_there_is_no_decision() {
        let served = Served::new().await;
        asks(&served, 4, "First?", None, None);
        asks(&served, 6, "Second?", None, None);
        let shown = newest(&served).await;
        assert_eq!(shown["question"], "Second?");
        assert_eq!(shown["state"], "refused");
        assert_eq!(shown["reason"], "The members did not agree.");
        assert_eq!(shown.get("decided"), None);
    }
}

mod past_votes {
    use foundry_proto::director_thread::{
        CouncilAsked, CouncilVote, DirectorAct, DirectorAction, DirectorActionState, DirectorIssue,
        DirectorMessageId,
    };

    use super::*;

    const ASKED: &str = "2027-01-02T10:00:00Z";

    fn vote(provider: Provider, model: &str, choice: Option<u32>) -> CouncilVote {
        CouncilVote {
            member: format!("Member on {model}"),
            provider,
            model: model.into(),
            choice,
            why: "It is smaller.".into(),
        }
    }

    fn split() -> Vec<CouncilVote> {
        vec![
            vote(Provider::Claude, "opus", Some(1)),
            vote(Provider::Grok, "grok-4.5", None),
        ]
    }

    fn question(seq: u64, question: &str, votes: Vec<CouncilVote>) -> DirectorAction {
        let machine = MachineId(uuid::Uuid::from_u128(1));
        DirectorAction {
            message: DirectorMessageId(uuid::Uuid::from_u128(u128::from(seq))),
            reply: Stamp { seq, by: machine },
            index: 0,
            at: ASKED.into(),
            act: DirectorAct::Council {
                question: question.into(),
                choices: vec!["Keep it".into(), "Drop it".into()],
                leaning: 2,
                why: "I think so.".into(),
                issues: vec![DirectorIssue {
                    repo: "acme/app".into(),
                    issue: 7.into(),
                }],
                runs: Vec::new(),
            },
            before: None,
            releases: Vec::new(),
            result: None,
            council: Some(CouncilAsked {
                votes,
                ..CouncilAsked::default()
            }),
            state: DirectorActionState::Refused {
                reason: "The members did not agree.".into(),
            },
        }
    }

    fn write(served: &Served, mut action: DirectorAction) {
        let mut store = served.store.lock().unwrap();
        let me = store.settings().unwrap().machines[0].id;
        action.reply.by = me;
        store
            .write_own_factory(me, FactoryBody::DirectorAction(action))
            .unwrap();
    }

    async fn past(served: &Served) -> Value {
        let (status, answer) = served.ask("GET /api/council/votes", String::new()).await;
        assert_eq!(status, 200, "{answer}");
        answer
    }

    async fn questions(served: &Served) -> Vec<String> {
        let answer = past(served).await;
        let held = answer["votes"].as_array().unwrap().iter();
        held.map(|entry| entry["question"].as_str().unwrap().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn there_are_none_before_a_question_is_asked() {
        let served = Served::new().await;
        assert_eq!(past(&served).await, json!({ "votes": [] }));
    }

    #[tokio::test]
    async fn an_entry_holds_when_the_question_and_each_members_choice_and_nothing_else() {
        let served = Served::new().await;
        write(&served, question(4, "Keep the field?", split()));
        assert_eq!(
            past(&served).await,
            json!({ "votes": [{
                "at": ASKED,
                "question": "Keep the field?",
                "votes": [
                    { "provider": "claude", "model": "opus", "choice": "Keep it" },
                    { "provider": "grok", "model": "grok-4.5" },
                ],
            }] })
        );
    }

    #[tokio::test]
    async fn a_choice_outside_the_list_says_it_was_not_offered() {
        let served = Served::new().await;
        for (seq, choice) in [(4, 0), (5, 3)] {
            let votes = vec![vote(Provider::Claude, "opus", Some(choice))];
            write(&served, question(seq, "Keep the field?", votes));
        }
        let answer = past(&served).await;
        for at in 0..2 {
            let said = &answer["votes"][at]["votes"][0]["choice"];
            assert_eq!(said, "a choice that was not offered");
        }
    }

    #[tokio::test]
    async fn the_newest_is_first_by_its_place_in_the_thread_and_not_by_a_clock() {
        let served = Served::new().await;
        let mut second = question(9, "Second?", split());
        second.at = "2027-01-01T10:00:00Z".into();
        let mut third = question(9, "Third?", split());
        third.index = 1;
        write(&served, third);
        write(&served, second);
        write(&served, question(4, "First?", split()));
        assert_eq!(questions(&served).await, ["Third?", "Second?", "First?"]);
    }

    #[tokio::test]
    async fn only_a_question_with_a_vote_is_listed() {
        let served = Served::new().await;
        write(&served, question(4, "Nobody voted?", Vec::new()));
        let mut waits = question(5, "Not asked yet?", Vec::new());
        waits.council = None;
        waits.state = DirectorActionState::Asked;
        write(&served, waits);
        let mut note = question(6, "", split());
        note.act = DirectorAct::NotTaken {
            name: "merge".into(),
            reason: "Too many.".into(),
        };
        write(&served, note);
        let one = vec![vote(Provider::Claude, "opus", Some(2))];
        write(&served, question(7, "One of two voted?", one));
        assert_eq!(questions(&served).await, ["One of two voted?"]);
    }

    #[tokio::test]
    async fn the_time_is_when_the_question_was_asked_and_not_when_it_was_answered() {
        let served = Served::new().await;
        let mut action = question(4, "Keep the field?", Vec::new());
        action.council = None;
        action.state = DirectorActionState::Asked;
        write(&served, action.clone());
        action.council = Some(CouncilAsked {
            turn_at: Some("2027-01-02T10:20:00Z".into()),
            given_at: Some("2027-01-02T10:30:00Z".into()),
            votes: split(),
            ..CouncilAsked::default()
        });
        action.state = DirectorActionState::Done;
        write(&served, action);
        let answer = past(&served).await;
        assert_eq!(answer["votes"].as_array().unwrap().len(), 1);
        assert_eq!(answer["votes"][0]["at"], ASKED);
    }

    #[tokio::test]
    async fn the_members_answer_counts_each_vote_though_the_newest_decision_stays() {
        let served = Served::new().await;
        let members = async || {
            let (status, answer) = served.ask("GET /api/council/members", String::new()).await;
            assert_eq!(status, 200, "{answer}");
            answer
        };
        assert_eq!(members().await.get("voted"), None);
        let mut decided = question(4, "Keep the field?", split());
        decided.council.as_mut().unwrap().decided = Some(1);
        decided.state = DirectorActionState::Done;
        write(&served, decided);
        let before = members().await;
        assert_eq!(before["voted"], 2);
        let one = vec![vote(Provider::Claude, "opus", None)];
        write(&served, question(5, "Drop the page?", one));
        let after = members().await;
        assert_eq!(after["newest"], before["newest"]);
        assert_eq!(after["newest"]["question"], "Keep the field?");
        assert_eq!(after["voted"], 3);
    }

    #[tokio::test]
    async fn an_entry_keeps_its_members_when_the_settings_change() {
        let served = Served::new().await;
        served.hold(whole_council());
        write(&served, question(4, "Keep the field?", split()));
        let before = past(&served).await;
        let council = saved(&served, json!({ "members": [{ "model": "sonnet" }] })).await;
        assert_eq!(council.members, [on_claude("sonnet")]);
        assert_eq!(past(&served).await, before);
        assert_eq!(before["votes"][0]["votes"][0]["model"], "opus");
        assert_eq!(before["votes"][0]["votes"][1]["provider"], "grok");
    }
}

mod what_the_review_seats_lack {
    use super::*;

    async fn lacks(served: &Served) -> Value {
        let (status, answer) = served.ask("GET /api/council/seats", String::new()).await;
        assert_eq!(status, 200, "{answer}");
        answer
    }

    #[tokio::test]
    async fn the_account_no_machine_has_is_named_though_the_members_are_ready() {
        let served = Served::new().await;
        able(&served, &["two@example.com"]);
        let council = whole_council().with(CouncilLens::Intent, with_account(on_grok()));
        let seats = council.seats().len();
        served.hold(council);
        assert_eq!(
            lacks(&served).await,
            json!({
                "notice": format!(
                    "{} of {seats} seats can run now. Grok: one@example.com is not signed in.",
                    seats - 1
                ),
            })
        );

        served.hold(every_seat_on(&account()));
        assert_eq!(
            lacks(&served).await,
            json!({ "missing": "No machine can run the council's seats: one@example.com is not signed in." })
        );
    }

    #[tokio::test]
    async fn ready_seats_lack_nothing_though_the_council_has_no_members() {
        let served = Served::new().await;
        able(&served, &["two@example.com"]);
        served.hold(CouncilSettings::default().with(CouncilLens::Intent, on_grok()));
        assert_eq!(lacks(&served).await, json!({}));
    }
}
