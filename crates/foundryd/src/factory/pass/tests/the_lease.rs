use super::*;

#[test]
fn a_project_with_no_token_writes_no_token_and_touches_nothing_on_github() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.lease = LeaseState::NoToken;
    rig.guard = Box::new(Lost);
    let report = rig.pass();
    assert!(rig.hub.calls().is_empty(), "{:?}", rig.hub.calls());
    assert!(rig.worker.inner.calls().is_empty());
    let status = rig.status();
    assert!(!status.holds);
    assert_eq!(
        status.not_holding,
        Some(NotHolding::NoToken {
            login: LOGIN.into()
        })
    );
    assert_eq!(report.generation, None);
}

#[test]
fn a_project_whose_lease_another_machine_holds_writes_who_holds_it_and_claims_nothing() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.lease = LeaseState::HeldBy {
        machine: builder_machine(),
        generation: 4,
    };
    rig.guard = Box::new(Lost);
    rig.pass();
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    let status = rig.status();
    assert!(!status.holds);
    assert_eq!(
        status.not_holding,
        Some(NotHolding::HeldBy {
            machine: builder_machine(),
            generation: 4
        })
    );
}

#[test]
fn a_pass_that_holds_the_lease_carries_on_what_its_host_owes_once_and_one_that_does_not_never() {
    let tidies = |rig: &Rig| {
        rig.worker
            .inner
            .host_calls()
            .iter()
            .filter(|(_, call)| *call == HostCall::Tidy)
            .count()
    };
    let mut rig = Rig::new();
    rig.pass();
    assert_eq!(tidies(&rig), 1);
    rig.pass();
    assert_eq!(tidies(&rig), 2);
    rig.hub.fail("git/ref/heads/main", 1);
    rig.pass();
    assert_eq!(tidies(&rig), 3);
    rig.lease = LeaseState::Unknown { reason: "x".into() };
    rig.guard = Box::new(Lost);
    rig.pass();
    assert_eq!(tidies(&rig), 3);
    let mut rig = Rig::new();
    rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
    rig.pass();
    assert!(rig.status().idle.is_some());
    assert_eq!(tidies(&rig), 1);
}

#[test]
fn the_status_lists_the_workspaces_its_host_still_has_to_remove() {
    let mut rig = Rig::new();
    rig.pass();
    assert!(rig.status().to_remove.is_empty());
    let left = HostWorkspace {
        kind: HostKind::Vims,
        run: RunId::new(REPO, 4, 1).unwrap(),
        name: "fac/4-1".into(),
        waits_on: Some("Vims cannot be reached, so the workspace may still be running".into()),
        on_host: None,
    };
    rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
    rig.pass();
    assert_eq!(rig.status().to_remove, vec![left.clone()]);
    rig.worker.inner.on_to_remove(Some(Vec::new()));
    rig.hub.fail("git/ref/heads/main", 1);
    rig.pass();
    assert!(rig.status().holds);
    assert!(rig.status().to_remove.is_empty());
    rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
    rig.pass();
    rig.worker.inner.on_to_remove(None);
    rig.hub.fail("git/ref/heads/main", 1);
    rig.pass();
    assert_eq!(rig.status().to_remove, vec![left.clone()]);
    let mut rig = Rig::new();
    rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
    rig.hub.fail("git/ref/heads/main", 1);
    rig.pass();
    assert!(rig.status().holds);
    assert_eq!(rig.status().to_remove, vec![left.clone()]);
    let mut rig = Rig::new();
    rig.worker.inner.on_to_remove(Some(vec![left.clone()]));
    rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
    rig.pass();
    assert!(rig.status().idle.is_some());
    assert_eq!(rig.status().to_remove, vec![left]);
    rig.lease = LeaseState::Unknown { reason: "x".into() };
    rig.guard = Box::new(Lost);
    rig.pass();
    assert!(rig.status().to_remove.is_empty());
}

#[test]
fn every_status_a_pass_writes_names_the_credential_it_acted_with() {
    let app = ActingAs::App {
        slug: "original-solutions-foundry".into(),
    };
    let login = ActingAs::Login {
        login: LOGIN.into(),
    };
    let mut rig = Rig::new();
    rig.pass();
    assert_eq!(rig.status().credential, None);
    for credential in [app, login] {
        rig.credential = Some(credential.clone());
        rig.pass();
        assert_eq!(rig.status().credential, Some(credential.clone()));
        rig.lease = LeaseState::Unknown { reason: "x".into() };
        rig.guard = Box::new(Lost);
        rig.pass();
        assert_eq!(rig.status().credential, Some(credential));
        rig.lease = LeaseState::Held { generation: 1 };
        rig.guard = Box::new(AlwaysHeld(1));
    }
}

#[test]
fn every_status_a_pass_writes_names_the_app_to_install() {
    let mut rig = Rig::new();
    rig.credential = Some(ActingAs::Login {
        login: LOGIN.into(),
    });
    rig.pass();
    assert_eq!(rig.status().app_to_install, None);
    rig.app_to_install = Some("original-solutions-foundry".into());
    rig.pass();
    assert_eq!(rig.status().app_to_install, rig.app_to_install);
    rig.guard = Box::new(Lost);
    rig.pass();
    assert_eq!(rig.status().app_to_install, rig.app_to_install);
}

mod the_council_a_project_uses {
    use super::*;
    use foundry_proto::factory::CouncilRole;

    fn status_with(review: &str) -> FactoryStatus {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}{review}");
        rig.pass();
        rig.status()
    }

    #[test]
    fn a_status_names_what_the_council_does_in_the_projects_config() {
        for (review, council) in [
            ("", None),
            ("  review: \"off\"\n", None),
            ("  review: review-gate\n", None),
            ("  review: shadow\n", Some(CouncilRole::Advises)),
            ("  review: council\n", Some(CouncilRole::Decides)),
        ] {
            let status = status_with(review);
            assert_eq!(status.idle, None, "{review}");
            assert_eq!(status.council, council, "{review}");
        }
    }

    #[test]
    fn a_status_that_holds_no_lease_or_read_no_config_names_no_council() {
        assert_eq!(
            status_with("  review: shadow\n  autonomy: nonsense\n").council,
            None
        );
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  review: council\n");
        rig.guard = Box::new(Lost);
        rig.lease = LeaseState::Unknown { reason: "x".into() };
        rig.pass();
        assert_eq!(rig.status().council, None);
    }

    #[test]
    fn a_status_says_when_no_pass_has_read_the_projects_config() {
        let refused = status_with("  review: shadow\n  autonomy: nonsense\n");
        assert!(refused.config_unread);

        let mut rig = Rig::new();
        rig.hub.fail("git/ref/heads/main", 1);
        rig.pass();
        let failed = rig.status();
        assert!(failed.holds);
        assert_eq!(failed.idle, None);
        assert!(failed.config_unread);

        rig.pass();
        assert!(!rig.status().config_unread);
    }

    #[test]
    fn an_idle_status_that_repeats_a_read_config_does_not_say_it_was_unread() {
        let mut rig = Rig::new();
        rig.pass();
        assert!(!rig.status().config_unread);
        rig.hub.fail("git/ref/heads/main", 3);
        for _ in 0..3 {
            rig.pass();
        }
        assert!(rig.status().idle.is_some());
        assert!(!rig.status().config_unread);
    }

    #[test]
    fn a_first_pass_that_fails_after_it_read_the_config_says_what_the_config_says() {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  review: council\n  owner: someone\n");
        rig.hub.fail("factory:ready", 1);
        assert!(rig.pass().failed.is_some());
        let status = rig.status();
        assert!(status.holds);
        assert!(!status.config_unread);
        assert_eq!(status.council, Some(CouncilRole::Decides));
        assert!(status.owner_ignored);
    }

    #[test]
    fn a_pass_that_fails_after_a_refused_config_was_corrected_drops_the_refusal() {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  autonomy: nonsense\n");
        rig.pass();
        assert!(rig.status().config_unread);
        assert!(rig.status().idle.is_some());
        {
            let mut hub = rig.hub.lock();
            hub.config = format!("{CONFIG}  review: shadow\n");
            hub.head = "c".repeat(40);
        }
        rig.hub.fail("factory:ready", 1);
        let failed = rig.pass().failed;
        assert!(
            failed
                .as_deref()
                .is_some_and(|why| why.contains("injected failure")),
            "{failed:?}"
        );
        let status = rig.status();
        assert!(!status.config_unread);
        assert_eq!(status.idle, None);
        assert_eq!(status.council, Some(CouncilRole::Advises));
    }

    #[test]
    fn a_failed_pass_keeps_the_refusal_of_a_config_not_read_since() {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  review: council\n  autonomy: nonsense\n");
        rig.pass();
        let refusal = rig.status().idle;
        assert!(refusal.is_some());
        rig.hub.fail("git/ref/heads/main", 1);
        assert!(rig.pass().failed.is_some());
        let status = rig.status();
        assert_eq!(status.idle, refusal);
        assert!(status.config_unread);
        assert_eq!(status.council, None);
    }

    #[test]
    fn a_failed_pass_keeps_the_idle_reason_of_the_last_whole_pass() {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.pass();
        let idle = rig.status().idle;
        assert!(idle.as_ref().unwrap().starts_with("only its vims switch"));
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.hub.fail("factory:ready", 1);
        assert!(rig.pass().failed.is_some());
        assert_eq!(rig.status().idle, idle);
    }
}

mod a_status_that_lists_no_runs_yet {
    use super::*;
    use crate::factory::worker::HostPlace;
    use foundry_proto::factory::{HostKind, OnHost, Power};

    fn passes(rig: &mut Rig, failing: &str) -> FactoryStatus {
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.hub.fail(failing, 1);
        assert!(rig.pass().failed.is_some(), "{failing}");
        rig.status()
    }

    #[test]
    fn says_so_until_a_whole_pass_after_a_start() {
        for failing in ["git/ref/heads/main", "factory:ready"] {
            let mut rig = Rig::new();
            assert!(passes(&mut rig, failing).runs_unlisted, "{failing}");
            assert!(passes(&mut rig, failing).runs_unlisted, "{failing}");
            rig.pass();
            assert!(!rig.status().runs_unlisted, "{failing}");
            assert!(!passes(&mut rig, failing).runs_unlisted, "{failing}");
        }
    }

    #[test]
    fn says_so_from_a_refused_config_until_a_whole_pass_after_it_is_corrected() {
        let mut rig = Rig::new();
        rig.pass();
        {
            let mut hub = rig.hub.lock();
            hub.config = format!("{CONFIG}  autonomy: nonsense\n");
            hub.head = "b".repeat(40);
        }
        rig.pass();
        assert!(rig.status().config_unread);
        assert!(rig.status().runs_unlisted);
        {
            let mut hub = rig.hub.lock();
            hub.config = CONFIG.into();
            hub.head = "c".repeat(40);
        }
        let failed = passes(&mut rig, "factory:ready");
        assert!(!failed.config_unread);
        assert!(failed.runs_unlisted);
        rig.pass();
        assert!(!rig.status().runs_unlisted);
    }

    fn hold(rig: &mut Rig, generation: u64) {
        rig.lease = LeaseState::Held { generation };
        rig.guard = Box::new(AlwaysHeld(generation));
    }

    #[test]
    fn says_so_again_and_drops_the_old_list_once_the_lease_was_lost_and_regained() {
        for (failing, seen_lost) in [
            ("git/ref/heads/main", true),
            ("factory:ready", true),
            ("factory:ready", false),
        ] {
            let mut rig = Rig::new();
            rig.hub.ready(5);
            rig.fleet_settings(|f| f.max_runs = 0);
            rig.pass();
            assert_eq!(rig.status().ready.len(), 1);
            if seen_lost {
                rig.lease = LeaseState::HeldBy {
                    machine: builder_machine(),
                    generation: 2,
                };
                rig.guard = Box::new(Lost);
                rig.pass();
                assert!(!rig.status().holds);
            }
            hold(&mut rig, 3);
            let failed = passes(&mut rig, failing);
            assert!(failed.holds);
            assert!(failed.runs_unlisted, "{failing} {seen_lost}");
            assert!(failed.ready.is_empty(), "{failing} {seen_lost}");
            rig.pass();
            assert!(!rig.status().runs_unlisted);
        }
    }

    #[test]
    fn keeps_the_list_when_a_lapsed_hold_goes_on_at_the_same_generation() {
        let mut rig = Rig::new();
        rig.hub.ready(5);
        rig.fleet_settings(|f| f.max_runs = 0);
        rig.pass();
        rig.guard = Box::new(Lost);
        rig.pass();
        assert!(!rig.status().holds);
        hold(&mut rig, 1);
        let failed = passes(&mut rig, "factory:ready");
        assert!(!failed.runs_unlisted);
        assert_eq!(failed.ready.len(), 1);
    }

    fn vims_place(workspaces: Vec<OnHost>) -> HostPlace {
        HostPlace {
            workspace: "fac/5-1".into(),
            waits_on: None,
            rested: false,
            slotless: false,
            excused: Vec::new(),
            power: workspaces.first().map(|on| on.power),
            workspaces,
        }
    }

    fn running() -> OnHost {
        OnHost {
            name: "fac/5-1".into(),
            role: "build".into(),
            vcpu: Some(4),
            power: Power::Running,
            created: None,
        }
    }

    #[test]
    fn says_so_when_a_pass_claimed_a_vims_run_and_then_failed() {
        let mut rig = Rig::new();
        super::overflow::overflowing(&mut rig);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig.pass();
        assert!(!rig.status().runs_unlisted);
        rig.hub.ready(5);
        rig.hub.ready(6);
        rig.clock.advance(SNAPSHOT_EVERY);
        rig.hub.fail("issues/6/", 9);
        let report = rig.pass();
        assert!(report.failed.is_some(), "{report:?}");
        assert_eq!(report.claimed.len(), 1, "{report:?}");
        let failed = rig.status();
        assert!(failed.holds);
        assert!(failed.runs.is_empty());
        assert!(failed.runs_unlisted);
        assert!(passes(&mut rig, "git/ref/heads/main").runs_unlisted);
    }

    #[test]
    fn does_not_say_so_for_a_held_up_run() {
        let mut rig = Rig::new();
        rig.pass();
        rig.run_in(5, 1, State::Stuck);
        assert!(!passes(&mut rig, "factory:ready").runs_unlisted);
    }

    #[test]
    fn gives_a_listed_run_the_workspaces_its_host_has_for_it_now() {
        let mut rig = Rig::new();
        super::overflow::overflowing(&mut rig);
        rig.claimed_at = Some(Target::Host(HostKind::Vims));
        rig.worker.inner.on_to_remove(Some(Vec::new()));
        let run = rig.run_in(5, 1, State::Building);
        rig.hub.issue(5, &[State::Building.label()]);
        rig.hub.edit(5, |i| i.assignees = vec![LOGIN.into()]);
        rig.worker.inner.on_host_place(&run, vims_place(Vec::new()));
        rig.pass();
        let host = |status: &FactoryStatus| status.runs[0].host.clone().unwrap();
        assert!(host(&rig.status()).workspaces.is_empty());
        rig.worker
            .inner
            .on_host_place(&run, vims_place(vec![running()]));
        let failed = passes(&mut rig, "git/ref/heads/main");
        assert!(!failed.runs_unlisted);
        assert_eq!(host(&failed).workspaces, vec![running()]);
        assert_eq!(host(&failed).power, Some(Power::Running));
    }
}

#[test]
fn a_lease_with_no_known_holder_is_not_holding_with_the_reason_as_idle() {
    let mut rig = Rig::new();
    rig.lease = LeaseState::Unknown {
        reason: "the lease ref could not be read".into(),
    };
    rig.guard = Box::new(Lost);
    rig.pass();
    let status = rig.status();
    assert!(!status.holds);
    assert_eq!(status.not_holding, None);
    assert_eq!(
        status.idle.as_deref(),
        Some("the lease ref could not be read")
    );
}

#[test]
fn a_guard_that_fails_in_the_middle_of_a_pass_stops_every_further_change() {
    let orphaned = |rig: &mut Rig| {
        let run = rig.run_in(4, 1, State::Building);
        rig.ledger
            .write(
                &run,
                &Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        rig.view = StoreView::builder()
            .online(me())
            .online(builder_machine())
            .sample(sample(builder_machine(), 0))
            .held(builder_machine(), builder_held())
            .workspace(workspace_record(
                builder_machine(),
                WorkspaceId(uuid::Uuid::from_u128(0x44)),
                "fac/4-1",
            ))
            .build();
    };
    let mut whole = Rig::new();
    for n in [5, 6, 7] {
        whole.hub.ready(n);
    }
    orphaned(&mut whole);
    whole.pass();
    assert!(
        whole
            .worker
            .inner
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Archive { .. })),
        "the whole pass archives the orphan"
    );
    let writes = whole.hub.writes().len();
    assert!(writes > 0);
    for checks in 0..=writes + 20 {
        let mut rig = Rig::new();
        for n in [5, 6, 7] {
            rig.hub.ready(n);
        }
        orphaned(&mut rig);
        rig.guard_for(checks);
        let report = rig.pass();
        assert!(
            rig.hub.late_writes().is_empty(),
            "after {checks} checks: {:?}",
            rig.hub.late_writes()
        );
        assert!(
            rig.worker.late.lock().unwrap().is_empty(),
            "after {checks} checks: {:?}",
            rig.worker.late.lock().unwrap()
        );
        if rig.hub.lost.load(Ordering::SeqCst) {
            assert!(
                report.lease_lost || report.generation.is_none(),
                "after {checks} checks"
            );
            assert!(!rig.status().holds, "after {checks} checks");
        }
    }
}

mod the_council_gate {
    use super::*;
    use foundry_proto::factory::CouncilRole;
    use foundry_proto::settings::CouncilGate;

    fn status_at(gate: CouncilGate, fails: bool) -> FactoryStatus {
        let mut rig = Rig::new();
        rig.hub.lock().config = format!("{CONFIG}  review_gate: true\n");
        rig.project_settings(|factory| factory.council_gate = Some(gate));
        if fails {
            rig.hub.fail("factory:ready", 1);
        }
        assert_eq!(rig.pass().failed.is_some(), fails);
        rig.status()
    }

    #[test]
    fn a_status_names_what_the_projects_gate_gives_the_council() {
        for fails in [false, true] {
            for (gate, council) in [
                (CouncilGate::Off, None),
                (CouncilGate::Advises, Some(CouncilRole::Advises)),
                (CouncilGate::Decides, Some(CouncilRole::Decides)),
            ] {
                assert_eq!(
                    status_at(gate, fails).council,
                    council,
                    "{gate:?}, the pass fails: {fails}"
                );
            }
        }
    }
}
