use super::*;
use foundry_proto::settings::{AnswersPerIssue, DirectorSettings, NeedsInfoMode, StuckRetryMode};

#[test]
fn an_overwritten_director_setting_is_named_with_both_of_its_values() {
    let mut world = World::new();
    let by = world.peer;
    let item = |kept: SettingValue, lost: SettingValue| Overwritten {
        kept: Some(kept),
        lost: Some(lost),
        lost_stamp: Stamp { seq: 2, by },
    };
    world.settings.overwritten.insert(
        SettingKey::Director,
        item(
            SettingValue::Director(DirectorSettings::new(
                NeedsInfoMode::Off,
                StuckRetryMode::Off,
                AnswersPerIssue::default(),
                true,
                foundry_proto::settings::DisputedFindingMode::Off,
            )),
            SettingValue::Director(DirectorSettings::new(
                NeedsInfoMode::Draft,
                StuckRetryMode::Send,
                AnswersPerIssue::new(3).unwrap(),
                false,
                foundry_proto::settings::DisputedFindingMode::Off,
            )),
        ),
    );
    let items = world.of(Kind::SettingOverwritten);
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(setting_of(&items[0]).ends_with("director"), "{items:?}");
    let what = &items[0].what;
    assert!(
        what.contains(
            "edited the Director setting: kept paused \u{b7} needs info: off \u{b7} \
                     retry: off \u{b7} 1 answer per issue; replaced needs info: draft \u{b7} \
                     retry: send \u{b7} 3 answers per issue"
        ),
        "{what}"
    );
}

mod sending {
    use super::*;

    struct Desk {
        acts: Mutex<Vec<(RunId, Act, MachineId, String)>>,
        refusal: Option<fn() -> Refusal>,
    }

    impl Desking for Desk {
        fn act(
            &self,
            run: &RunId,
            act: Act,
            machine: MachineId,
            name: &str,
        ) -> Result<(), Refusal> {
            self.acts
                .lock()
                .unwrap()
                .push((run.clone(), act, machine, name.to_owned()));
            match self.refusal {
                Some(refusal) => Err(refusal()),
                None => Ok(()),
            }
        }
    }

    fn desk(refusal: Option<fn() -> Refusal>) -> Arc<Desk> {
        Arc::new(Desk {
            acts: Mutex::new(Vec::new()),
            refusal,
        })
    }

    type Call = (String, Option<String>, Vec<u8>);

    struct Bodies {
        status: u16,
        calls: Arc<Mutex<Vec<Call>>>,
    }

    impl Dialer for Bodies {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            let (near, far) = Conn::pair();
            let (status, calls) = (self.status, self.calls.clone());
            tokio::spawn(async move {
                let Conn { send, mut recv } = far;
                let Some(text) = recv.recv().await else {
                    return;
                };
                if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                    calls
                        .lock()
                        .unwrap()
                        .push((call.path, call.content_type, call.body.bytes()));
                }
                let answer = serde_json::json!({
                    "type": "answer",
                    "status": status,
                    "body": "",
                    "version": 0,
                });
                let _ = send.send(answer.to_string()).await;
            });
            Box::pin(async { Ok(near) })
        }
    }

    fn named(machines: &[(MachineId, &str)]) -> Vec<Machine> {
        machines
            .iter()
            .map(|(id, name)| Machine {
                id: *id,
                name: (*name).into(),
                address: "100.64.0.9".into(),
                key: Hex::default(),
            })
            .collect()
    }

    fn path(id: &str, act: &str) -> String {
        format!("/api/attention/{id}/{act}")
    }

    fn acts() -> [(&'static str, Act); 2] {
        [("send", Act::Send), ("leave", Act::Leave)]
    }

    async fn at_desk(
        desk: Option<Arc<Desk>>,
        kind: HeldUpKind,
        peer: MachineId,
    ) -> (Served, String) {
        served_desking(
            None,
            desk.map(|desk| desk as Arc<dyn Desking>),
            Arc::new(NoDial),
            held_up(12, kind, "no"),
            move |me, settings| {
                settings.machines = named(&[(me, "forge-mac"), (peer, "trilogy-mac")]);
                settings.priority = vec![me, peer];
            },
        )
        .await
    }

    fn carried(machine: &str) -> String {
        serde_json::json!({ "machine": machine }).to_string()
    }

    fn marked() -> String {
        format!(
            "{}: 1\r\nContent-Type: application/json\r\n",
            crate::sync::call::CARRIED
        )
    }

    #[cfg(not(macos_check))]
    #[tokio::test]
    async fn the_directors_answer_sends_its_text_and_a_refusal_there_is_the_actions() {
        use crate::factory::director_thread::acts::testing::acted_on;
        use foundry_proto::director_thread::DirectorActionState;
        let refused = DirectorActionState::Refused {
            reason: "the draft was sent already".into(),
        };
        let unknown = DirectorActionState::Unknown {
            reason: "the post's result is not known".into(),
        };
        let conflict: fn() -> Refusal = || Refusal::Conflict("the draft was sent already".into());
        let no_answer: fn() -> Refusal =
            || Refusal::NoAnswer("the post's result is not known".into());
        for (refusal, ends) in [
            (None, DirectorActionState::Done),
            (Some(conflict), refused),
            (Some(no_answer), unknown),
        ] {
            let desk = desk(refusal);
            let (served, _) = at_desk(
                Some(desk.clone()),
                HeldUpKind::NeedsInfo,
                MachineId::random(),
            )
            .await;
            let item = serde_json::json!({
                "do": "answer", "run": run(12), "text": "Use staging.",
            });
            let state = acted_on(served.store.clone(), served.me, served.addr, item).await;
            assert_eq!(state, ends);
            assert_eq!(
                *desk.acts.lock().unwrap(),
                [(
                    run(12),
                    Act::Edited("Use staging.".to_owned()),
                    served.me,
                    "forge-mac".to_owned()
                )]
            );
        }
    }

    #[tokio::test]
    async fn a_dismissed_runs_draft_can_still_be_sent_or_left() {
        for (act, does) in acts() {
            let desk = desk(None);
            let peer = MachineId::random();
            let (served, id) = at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
            let (status, body) = served.call("POST", &path(&id, "dismiss")).await;
            assert_eq!(status, 204, "{act}: {body}");
            assert_eq!(served.dismissed(), BTreeSet::from([id.clone()]));
            let (status, body) = served.call("POST", &path(&id, act)).await;
            assert_eq!(status, 204, "{act}: {body}");
            let done: Vec<Act> = desk
                .acts
                .lock()
                .unwrap()
                .iter()
                .map(|a| a.1.clone())
                .collect();
            assert_eq!(done, [does]);
        }
    }

    mod director_held {
        use super::*;
        use foundry_proto::factory::{HeldDraft, HeldDraftKind, HeldRetry};

        fn held_retry() -> HeldUp {
            HeldUp {
                draft: Some(HeldDraft {
                    kind: HeldDraftKind::StuckRetry,
                    state: "held".into(),
                    reason: Some("Waits for `test` to pass on `main`.".into()),
                    retry: Some(HeldRetry {
                        reason: "`test` is failing on `main` too, at `0123456`.".into(),
                        checks: vec!["test".into()],
                        commit: Some("0123456".into()),
                    }),
                    ..HeldDraft::default()
                }),
                ..held_up(12, HeldUpKind::Stuck, "no")
            }
        }

        #[tokio::test]
        async fn a_send_or_leave_on_a_held_retry_reaches_the_desk_as_on_a_drafted_one() {
            for (route, act) in acts() {
                let desk = desk(None);
                let peer = MachineId::random();
                let (served, id) = served_desking(
                    None,
                    Some(desk.clone() as Arc<dyn Desking>),
                    Arc::new(NoDial),
                    held_retry(),
                    move |me, settings| {
                        settings.machines = named(&[(me, "forge-mac"), (peer, "trilogy-mac")]);
                        settings.priority = vec![me, peer];
                    },
                )
                .await;
                let (status, body) = served.call("POST", &path(&id, route)).await;
                assert_eq!(status, 204, "{route}: {body}");
                assert_eq!(
                    *desk.acts.lock().unwrap(),
                    [(run(12), act, served.me, "forge-mac".to_owned())],
                    "{route}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_send_or_leave_made_on_the_coordinator_records_this_machine_by_name_and_answers_204()
    {
        for kind in [HeldUpKind::NeedsInfo, HeldUpKind::Stuck] {
            for (route, act) in acts() {
                let desk = desk(None);
                let (served, id) = at_desk(Some(desk.clone()), kind, MachineId::random()).await;
                let (status, body) = served.call("POST", &path(&id, route)).await;
                assert_eq!(status, 204, "{route}: {body}");
                assert_eq!(
                    *desk.acts.lock().unwrap(),
                    [(run(12), act, served.me, "forge-mac".to_owned())],
                    "{route}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_carried_send_or_leave_records_the_machine_its_body_names_by_name() {
        for (route, act) in acts() {
            let peer = MachineId::random();
            let desk = desk(None);
            let (served, id) = at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
            let (status, body) = served
                .request(
                    "POST",
                    &path(&id, route),
                    &marked(),
                    &carried(&peer.to_string()),
                )
                .await;
            assert_eq!(status, 204, "{route}: {body}");
            assert_eq!(
                *desk.acts.lock().unwrap(),
                [(run(12), act, peer, "trilogy-mac".to_owned())],
                "{route}"
            );
        }
    }

    #[tokio::test]
    async fn a_carried_call_without_a_readable_machine_is_400_and_changes_nothing() {
        let unreadable = [
            String::new(),
            "{}".to_owned(),
            "not json".to_owned(),
            carried("forge-mac"),
            r#"{"machine":7}"#.to_owned(),
        ];
        for (route, _) in acts() {
            for body in &unreadable {
                let desk = desk(None);
                let (served, id) = at_desk(
                    Some(desk.clone()),
                    HeldUpKind::NeedsInfo,
                    MachineId::random(),
                )
                .await;
                let (status, answer) = served
                    .request("POST", &path(&id, route), &marked(), body)
                    .await;
                assert_eq!(status, 400, "{route} {body:?}: {answer}");
                assert!(answer.contains("machine"), "{route} {body:?}: {answer}");
                assert!(desk.acts.lock().unwrap().is_empty(), "{route} {body:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_send_or_leave_for_an_acting_peer_is_carried_with_this_machine_in_its_body() {
        for (route, _) in acts() {
            for status in [204, 409] {
                let peer = MachineId::random();
                let desk = desk(None);
                let calls = Arc::new(Mutex::new(Vec::new()));
                let (served, id) = served_desking(
                    None,
                    Some(desk.clone()),
                    Arc::new(Bodies {
                        status,
                        calls: calls.clone(),
                    }),
                    held_up(12, HeldUpKind::NeedsInfo, "no"),
                    acting_peer(peer),
                )
                .await;
                let numbered = Outcome::Numbered {
                    stamp: Stamp { seq: 2, by: peer },
                };
                served.answering(peer, numbered).await;
                let (got, body) = served.call("POST", &path(&id, route)).await;
                assert_eq!(got, status, "{route}: {body}");
                let calls = calls.lock().unwrap();
                assert_eq!(calls.len(), 1, "{route}");
                let (carried_path, content_type, sent) = &calls[0];
                assert_eq!(*carried_path, path(&id, route));
                assert_eq!(content_type.as_deref(), Some("application/json"));
                let sent: serde_json::Value = serde_json::from_slice(sent).unwrap();
                assert_eq!(sent, serde_json::json!({ "machine": served.me }), "{route}");
                assert!(desk.acts.lock().unwrap().is_empty(), "{route}");
            }
        }
    }

    #[tokio::test]
    async fn a_send_or_leave_is_acted_here_or_carried_to_the_acting_peer() {
        for (_, act) in acts() {
            let (served, id) =
                at_desk(Some(desk(None)), HeldUpKind::NeedsInfo, MachineId::random()).await;
            let acted = served
                .attention
                .act(&id, act.clone(), false, served.me)
                .await;
            assert!(matches!(acted, Ok(Acted::Done)), "{acted:?}");

            let peer = MachineId::random();
            let desk = desk(None);
            let (served, id) = served_desking(
                None,
                Some(desk.clone()),
                Arc::new(NoDial),
                held_up(12, HeldUpKind::NeedsInfo, "no"),
                acting_peer(peer),
            )
            .await;
            let numbered = Outcome::Numbered {
                stamp: Stamp { seq: 2, by: peer },
            };
            served.answering(peer, numbered).await;
            let acted = served.attention.act(&id, act, false, served.me).await;
            assert!(
                matches!(acted, Ok(Acted::Carry(acting)) if acting == peer),
                "{acted:?}"
            );
            assert!(desk.acts.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_carried_send_on_a_machine_that_no_longer_acts_is_503_and_not_carried_on() {
        let peer = MachineId::random();
        let desk = desk(None);
        let (served, id) = served_desking(
            None,
            Some(desk.clone()),
            Arc::new(NoDial),
            held_up(12, HeldUpKind::NeedsInfo, "no"),
            acting_peer(peer),
        )
        .await;
        served.hear(peer).await;
        for (route, _) in acts() {
            let (status, body) = served
                .request(
                    "POST",
                    &path(&id, route),
                    &marked(),
                    &carried(&peer.to_string()),
                )
                .await;
            assert_eq!(status, 503, "{route}: {body}");
        }
        assert!(desk.acts.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refused_send_or_leave_answers_409_with_the_desks_reason() {
        for (route, _) in acts() {
            let desk = desk(Some(|| {
                Refusal::Conflict("The draft was left, so it is not sent.".into())
            }));
            let (served, id) =
                at_desk(Some(desk.clone()), HeldUpKind::Stuck, MachineId::random()).await;
            let (status, body) = served.call("POST", &path(&id, route)).await;
            assert_eq!(status, 409, "{route}: {body}");
            assert!(
                body.contains("The draft was left, so it is not sent."),
                "{route}: {body}"
            );
        }
    }

    #[tokio::test]
    async fn only_a_stopped_runs_standing_item_can_be_sent_or_left() {
        let desk = desk(None);
        let (served, _) = at_desk(Some(desk.clone()), HeldUpKind::Stuck, MachineId::random()).await;
        let other = served
            .attention
            .items()
            .await
            .unwrap()
            .into_iter()
            .find(|item| item.kind == Kind::GatewayUnhealthy)
            .unwrap()
            .id;
        for (route, _) in acts() {
            for id in [format!("run_needs_info:{}", run(12)), "nonsense".to_owned()] {
                let (status, body) = served.call("POST", &path(&id, route)).await;
                assert_eq!(status, 404, "{route} {id}: {body}");
            }
            let (status, body) = served.call("POST", &path(&other, route)).await;
            assert_eq!(status, 409, "{route}: {body}");
        }
        assert!(desk.acts.lock().unwrap().is_empty());
    }

    struct Mislabelled;

    impl Source for Mislabelled {
        fn items(&self, fleet: &Fleet) -> Vec<Item> {
            vec![Item {
                id: format!("run_stuck:{}", run(12)),
                ..fleet.item(
                    Kind::GatewayUnhealthy,
                    fleet.me,
                    fleet.me,
                    "mislabelled".into(),
                    "nothing".into(),
                )
            }]
        }
    }

    #[tokio::test]
    async fn an_item_whose_id_names_a_stopped_run_but_whose_kind_does_not_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        let desk = desk(None);
        let attention = Attention::new(me, store, peers, coordinator)
            .with_source(Arc::new(Mislabelled))
            .with_desk(desk.clone());
        let id = format!("run_stuck:{}", run(12));
        for (route, act) in acts() {
            let refused = attention.act(&id, act, false, me).await;
            assert!(
                matches!(&refused, Err(Refusal::Conflict(reason)) if reason.starts_with("only a")),
                "{route}: {refused:?}"
            );
        }
        assert!(desk.acts.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_a_desk_a_send_or_leave_is_503() {
        let (served, id) = at_desk(None, HeldUpKind::NeedsInfo, MachineId::random()).await;
        for (route, _) in acts() {
            let (status, body) = served.call("POST", &path(&id, route)).await;
            assert_eq!(status, 503, "{route}: {body}");
        }
    }

    mod stuck_retry_send {
        use super::*;

        #[tokio::test]
        async fn sending_a_retry_draft_for_a_run_the_factory_does_not_mark_retryable_is_409_and_never_reaches_the_desk()
         {
            for held in [
                not_retryable(12, HeldUpKind::Stuck),
                HeldUp {
                    approved_at: None,
                    ..held_up(12, HeldUpKind::Stuck, "no")
                },
            ] {
                let desk = desk(None);
                let (served, id) = served_desking(
                    None,
                    Some(desk.clone() as Arc<dyn Desking>),
                    Arc::new(NoDial),
                    held,
                    |_, _| {},
                )
                .await;
                let (status, body) = served.call("POST", &path(&id, "send")).await;
                assert_eq!(status, 409, "{body}");
                assert!(body.contains("does not mark the run"), "{body}");
                assert!(body.contains("nothing was changed"), "{body}");
                assert!(desk.acts.lock().unwrap().is_empty());
            }
        }

        #[tokio::test]
        async fn leaving_a_retry_draft_for_a_run_the_factory_does_not_mark_retryable_still_reaches_the_desk()
         {
            let desk = desk(None);
            let (served, id) = served_desking(
                None,
                Some(desk.clone() as Arc<dyn Desking>),
                Arc::new(NoDial),
                not_retryable(12, HeldUpKind::Stuck),
                |_, _| {},
            )
            .await;
            let (status, body) = served.call("POST", &path(&id, "leave")).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(desk.acts.lock().unwrap().len(), 1);
        }
    }

    mod edited {
        use super::*;

        fn typed(text: &str) -> String {
            serde_json::json!({ "text": text }).to_string()
        }

        fn json() -> String {
            "Content-Type: application/json\r\n".to_owned()
        }

        #[tokio::test]
        async fn a_send_with_text_records_the_trimmed_text_as_an_edited_send() {
            let desk = desk(None);
            let (served, id) = at_desk(
                Some(desk.clone()),
                HeldUpKind::NeedsInfo,
                MachineId::random(),
            )
            .await;
            let (status, body) = served
                .request(
                    "POST",
                    &path(&id, "send"),
                    &json(),
                    &typed("  Use the staging bucket.\n"),
                )
                .await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(
                *desk.acts.lock().unwrap(),
                [(
                    run(12),
                    Act::Edited("Use the staging bucket.".to_owned()),
                    served.me,
                    "forge-mac".to_owned()
                )]
            );
        }

        #[tokio::test]
        async fn a_send_without_text_still_sends_the_draft() {
            for body in [
                String::new(),
                "{}".to_owned(),
                r#"{"text":null}"#.to_owned(),
            ] {
                let desk = desk(None);
                let (served, id) = at_desk(
                    Some(desk.clone()),
                    HeldUpKind::NeedsInfo,
                    MachineId::random(),
                )
                .await;
                let (status, answer) = served
                    .request("POST", &path(&id, "send"), &json(), &body)
                    .await;
                assert_eq!(status, 204, "{body:?}: {answer}");
                assert_eq!(
                    *desk.acts.lock().unwrap(),
                    [(run(12), Act::Send, served.me, "forge-mac".to_owned())],
                    "{body:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_text_that_is_empty_after_trimming_or_longer_than_the_limit_is_422_naming_text() {
            let long = "a".repeat(crate::factory::director::ANSWER_LIMIT + 1);
            for text in ["", "   \n\t ", long.as_str()] {
                let desk = desk(None);
                let (served, id) = at_desk(
                    Some(desk.clone()),
                    HeldUpKind::NeedsInfo,
                    MachineId::random(),
                )
                .await;
                let (status, body) = served
                    .request("POST", &path(&id, "send"), &json(), &typed(text))
                    .await;
                assert_eq!(status, 422, "{body}");
                let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                assert_eq!(body["field"], "text", "{body}");
                assert!(body["error"].as_str().unwrap().contains("text"), "{body}");
                assert!(desk.acts.lock().unwrap().is_empty());
            }
        }

        #[tokio::test]
        async fn a_text_of_exactly_the_limit_after_trimming_is_sent() {
            let text = format!("  {}  ", "é".repeat(crate::factory::director::ANSWER_LIMIT));
            let desk = desk(None);
            let (served, id) = at_desk(
                Some(desk.clone()),
                HeldUpKind::NeedsInfo,
                MachineId::random(),
            )
            .await;
            let (status, body) = served
                .request("POST", &path(&id, "send"), &json(), &typed(&text))
                .await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(desk.acts.lock().unwrap().len(), 1);
        }

        #[tokio::test]
        async fn a_send_with_text_for_a_retry_draft_is_422_saying_a_retry_has_no_text_to_edit() {
            let desk = desk(None);
            let (served, id) =
                at_desk(Some(desk.clone()), HeldUpKind::Stuck, MachineId::random()).await;
            let (status, body) = served
                .request("POST", &path(&id, "send"), &json(), &typed("Retry it now."))
                .await;
            assert_eq!(status, 422, "{body}");
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["field"], "text", "{body}");
            assert!(
                body["error"]
                    .as_str()
                    .unwrap()
                    .contains("a retry has no text to edit"),
                "{body}"
            );
            assert!(desk.acts.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn an_unreadable_send_body_is_400_and_sends_nothing() {
            let desk = desk(None);
            let (served, id) = at_desk(
                Some(desk.clone()),
                HeldUpKind::NeedsInfo,
                MachineId::random(),
            )
            .await;
            let (status, body) = served
                .request("POST", &path(&id, "send"), &json(), "not json")
                .await;
            assert_eq!(status, 400, "{body}");
            assert!(desk.acts.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn a_carried_edited_send_records_the_text_its_body_carries() {
            let peer = MachineId::random();
            let desk = desk(None);
            let (served, id) = at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
            let body = serde_json::json!({ "machine": peer, "text": "Use staging." });
            let (status, answer) = served
                .request("POST", &path(&id, "send"), &marked(), &body.to_string())
                .await;
            assert_eq!(status, 204, "{answer}");
            assert_eq!(
                *desk.acts.lock().unwrap(),
                [(
                    run(12),
                    Act::Edited("Use staging.".to_owned()),
                    peer,
                    "trilogy-mac".to_owned()
                )]
            );
        }

        #[tokio::test]
        async fn an_edited_send_for_an_acting_peer_is_carried_with_its_text() {
            let peer = MachineId::random();
            let desk = desk(None);
            let calls = Arc::new(Mutex::new(Vec::new()));
            let (served, id) = served_desking(
                None,
                Some(desk.clone()),
                Arc::new(Bodies {
                    status: 204,
                    calls: calls.clone(),
                }),
                held_up(12, HeldUpKind::NeedsInfo, "no"),
                acting_peer(peer),
            )
            .await;
            let numbered = Outcome::Numbered {
                stamp: Stamp { seq: 2, by: peer },
            };
            served.answering(peer, numbered).await;
            let (status, body) = served
                .request(
                    "POST",
                    &path(&id, "send"),
                    &json(),
                    &typed(" Use staging. "),
                )
                .await;
            assert_eq!(status, 204, "{body}");
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 1);
            let (carried_path, _, sent) = &calls[0];
            assert_eq!(*carried_path, path(&id, "send"));
            let sent: serde_json::Value = serde_json::from_slice(sent).unwrap();
            assert_eq!(
                sent,
                serde_json::json!({ "machine": served.me, "text": "Use staging." })
            );
            assert!(desk.acts.lock().unwrap().is_empty());
        }

        async fn carrying_to(
            peer: MachineId,
            speaks: u16,
        ) -> (Served, String, Arc<Desk>, Arc<Mutex<Vec<Call>>>) {
            let desk = desk(None);
            let calls = Arc::new(Mutex::new(Vec::new()));
            let (served, id) = served_desking(
                None,
                Some(desk.clone()),
                Arc::new(Bodies {
                    status: 204,
                    calls: calls.clone(),
                }),
                held_up(12, HeldUpKind::NeedsInfo, "no"),
                acting_peer(peer),
            )
            .await;
            let numbered = Outcome::Numbered {
                stamp: Stamp { seq: 2, by: peer },
            };
            served.answering_at(peer, numbered, speaks).await;
            (served, id, desk, calls)
        }

        #[tokio::test]
        async fn an_edited_send_for_an_acting_peer_on_an_older_foundry_is_503_and_carries_nothing()
        {
            use foundry_proto::messages::EDITED_SEND_SINCE;
            let peer = MachineId::random();
            let (served, id, desk, calls) = carrying_to(peer, EDITED_SEND_SINCE - 1).await;
            let (status, body) = served
                .request("POST", &path(&id, "send"), &json(), &typed("Use staging."))
                .await;
            assert_eq!(status, 503, "{body}");
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            let error = body["error"].as_str().unwrap();
            assert!(error.contains("trilogy-mac"), "{error}");
            assert!(error.contains("older Foundry"), "{error}");
            assert!(error.contains("nothing was sent"), "{error}");
            assert!(calls.lock().unwrap().is_empty());
            assert!(desk.acts.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn a_plain_send_for_an_acting_peer_on_an_older_foundry_is_still_carried() {
            use foundry_proto::messages::EDITED_SEND_SINCE;
            let peer = MachineId::random();
            let (served, id, _, calls) = carrying_to(peer, EDITED_SEND_SINCE - 1).await;
            let (status, body) = served
                .request("POST", &path(&id, "send"), &json(), "")
                .await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(calls.lock().unwrap().len(), 1);
        }

        #[tokio::test]
        async fn a_carried_text_that_is_empty_after_trimming_or_longer_than_the_limit_is_422_naming_text()
         {
            let long = "a".repeat(crate::factory::director::ANSWER_LIMIT + 1);
            for text in ["", "  \n ", long.as_str()] {
                let peer = MachineId::random();
                let desk = desk(None);
                let (served, id) = at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
                let body = serde_json::json!({ "machine": peer, "text": text });
                let (status, answer) = served
                    .request("POST", &path(&id, "send"), &marked(), &body.to_string())
                    .await;
                assert_eq!(status, 422, "{answer}");
                let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
                assert_eq!(answer["field"], "text", "{answer}");
                assert!(desk.acts.lock().unwrap().is_empty());
            }
        }
    }
}
