use foundry_proto::factory::HostKind;
use foundry_proto::ids::MachineId;

use super::testing::*;
use super::*;
use crate::factory::github::STATUS_MARKER;
use crate::factory::ledger::events::ResumedFrom;
use crate::factory::worker::{Call, HostCall, Lost, StoreView, Target};

const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
const WORKSPACE: &str = "00000000-0000-0000-0000-000000000a11";

fn machine() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x2))
}

fn building(rig: &Rig, run: &RunId) {
    rig.step(run, &format!("approved {LABELED_AT}"));
    rig.write(
        run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(run, State::Ready, State::Triage);
    rig.step(run, &format!("workspace-created {WORKSPACE}"));
    rig.write(
        run,
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(WORKSPACE.into()),
            branch: Some("fac/8-1".into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None::<ResumedFrom>,
            base: Some("main".into()),
            title: Some("Make it faster".into()),
        },
    );
    rig.moved(run, State::Triage, State::Building);
    rig.sim.set_labels(&["factory:building"]);
    rig.sim.set_assignees(&[LOGIN]);
}

fn progress(rig: &Rig, run: &RunId, fallback: State) -> Progress {
    let seen = rig.ctx().seen(run).unwrap();
    progress_from(run, CauseStep::Start, &seen, fallback)
}

fn stuck_stop() -> Stop {
    Stop::new("the session said stuck")
}

mod the_stop_a_run_records {
    use super::*;

    #[test]
    fn is_the_factorys_words_then_the_sessions() {
        let stop = Stop {
            reason: "public".into(),
            detail: Some("private detail".into()),
            session_text: Some("what the session said".into()),
            ..Stop::default()
        };
        assert_eq!(
            recorded_reason(&stop),
            "private detail\n\nwhat the session said"
        );
        let plain = Stop {
            session_text: None,
            ..stop.clone()
        };
        assert_eq!(recorded_reason(&plain), "private detail");
        let no_detail = Stop {
            detail: None,
            ..stop.clone()
        };
        assert_eq!(
            recorded_reason(&no_detail),
            "public\n\nwhat the session said"
        );
    }

    #[test]
    fn keeps_the_longer_text_when_the_comment_quotes_less_of_it() {
        let stop = Stop {
            reason: "setup failed".into(),
            session_text: Some("last 20000".into()),
            recorded_text: Some("last 64 KB".into()),
            ..Stop::default()
        };
        assert_eq!(recorded_reason(&stop), "setup failed\n\nlast 64 KB");
    }
}

mod a_stuck_decision_replayed {
    use super::*;

    fn with_decision(raw: &str) -> Seen {
        Seen {
            stuck_stop: Some(raw.into()),
            ..Seen::default()
        }
    }

    #[test]
    fn the_recorded_decision_is_none_with_no_decision() {
        assert!(
            recorded_decision(&run_id(1), &Seen::default())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn the_recorded_decision_is_the_code_and_the_stop_the_ledger_keeps() {
        let seen = with_decision(
            r#"{"code":"session-stuck","stop":{"reason":"said so","branch":"fac/8-1"}}"#,
        );
        let decision = recorded_decision(&run_id(1), &seen).unwrap().unwrap();
        assert_eq!(decision.code.as_str(), "session-stuck");
        assert_eq!(
            decision.stop,
            Stop {
                branch: Some("fac/8-1".into()),
                ..Stop::new("said so")
            }
        );
    }

    #[test]
    fn a_recorded_decision_that_is_not_json_is_invalid_and_names_the_run() {
        let run = run_id(1);
        let parse = serde_json::from_str::<StuckStop>("not json").err().unwrap();
        match recorded_decision(&run, &with_decision("not json")) {
            Err(RunError::Invalid(text)) => {
                assert_eq!(text, format!("the stuck decision of {run}: {parse}"));
            }
            Err(other) => panic!("{other}"),
            Ok(_) => panic!("a decision that is not JSON was read"),
        }
    }

    #[test]
    fn finishing_a_decision_records_its_detail_and_session_text_under_its_code() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let mut at = progress(&rig, &run, State::Building);
        let decision = StuckStop {
            code: StuckCode::Other("test-stuck".into()),
            stop: stuck_stop(),
        };
        let (reason, end) = finish_decision(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            decision,
            Some("the private detail".into()),
            Some("what the session said".into()),
        )
        .unwrap();
        assert_eq!(end, StuckEnd::Stuck);
        assert_eq!(reason, "the private detail\n\nwhat the session said");
        let stuck = rig
            .events(&run)
            .into_iter()
            .find(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(stuck.data["reason"], reason.as_str());
        let comments = rig.sim.comments();
        assert!(
            comments[0].contains("Reason: the session said stuck"),
            "{comments:?}"
        );
        assert!(!comments[0].contains("the private detail"), "{comments:?}");
        let finished = rig.events(&run).pop().unwrap();
        assert_eq!(finished.cause.unwrap()["reason"], "test-stuck");
    }

    #[test]
    fn finishing_a_reason_alone_goes_stuck_as_resumed_with_those_words() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let mut at = progress(&rig, &run, State::Building);
        let end =
            finish_reason(&rig.ctx(), ISSUE.into(), &mut at, "the words it recorded").unwrap();
        assert_eq!(end, StuckEnd::Stuck);
        assert_eq!(StuckCode::StuckResumed.as_str(), "stuck-resumed");
        let comments = rig.sim.comments();
        assert!(
            comments[0].contains("Reason: the words it recorded"),
            "{comments:?}"
        );
        let finished = rig.events(&run).pop().unwrap();
        assert_eq!(
            finished.cause.unwrap()["reason"],
            StuckCode::StuckResumed.as_str()
        );
    }
}

mod director {
    use super::*;

    const OLD_DECISION: &str = r#"{"code":"session-api-error","stop":{"reason":"the build session's model request failed","detail":null,"session_text":null,"recorded_text":null,"branch":"fac/8-1","commits_ahead":2}}"#;

    fn api_error_stop(api_error: Option<&str>) -> Stop {
        Stop {
            reason: "the build session's model request failed".into(),
            detail: Some("the private detail".into()),
            session_text: Some("API Error: the server failed".into()),
            api_error: api_error.map(Into::into),
            ..Stop::default()
        }
    }

    fn stuck_with(api_error: Option<&str>) -> (String, Vec<String>) {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let mut at = progress(&rig, &run, State::Building);
        let end = go_stuck(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            StuckCode::SessionApiError,
            api_error_stop(api_error),
            None,
        )
        .unwrap();
        assert_eq!(end, StuckEnd::Stuck);
        let steps = rig.steps(&run);
        let decision = steps
            .iter()
            .find_map(|s| s.strip_prefix("stuck-stop "))
            .unwrap_or_else(|| panic!("{steps:?}"))
            .to_owned();
        (decision, rig.sim.comments())
    }

    #[test]
    fn a_stuck_stop_keeps_its_model_error_kind_and_blanks_the_text() {
        let (raw, _) = stuck_with(Some("server_error"));
        let seen = Seen {
            stuck_stop: Some(raw.clone()),
            ..Seen::default()
        };
        let decision = recorded_decision(&run_id(1), &seen).unwrap().unwrap();
        assert_eq!(decision.code, StuckCode::SessionApiError);
        assert_eq!(decision.stop.api_error.as_deref(), Some("server_error"));
        assert_eq!(decision.stop.session_text, None);
        assert_eq!(decision.stop.detail, None);
        assert_eq!(decision.stop.recorded_text, None);
        assert!(!raw.contains("the private detail"), "{raw}");
        assert!(!raw.contains("API Error"), "{raw}");
    }

    #[test]
    fn a_stuck_stop_with_no_model_error_writes_no_kind() {
        let (raw, _) = stuck_with(None);
        assert!(!raw.contains("api_error"), "{raw}");
        assert!(!raw.contains("sandbox"), "{raw}");
    }

    #[test]
    fn the_stuck_comment_is_the_same_with_or_without_the_kind() {
        let (_, with_kind) = stuck_with(Some("server_error"));
        let (_, without) = stuck_with(None);
        assert_eq!(with_kind, without);
        assert!(
            with_kind.iter().all(|c| !c.contains("server_error")),
            "{with_kind:?}"
        );
    }

    #[test]
    fn a_stuck_stop_written_before_the_kind_was_recorded_reads_back_with_no_kind() {
        let seen = Seen {
            stuck_stop: Some(OLD_DECISION.into()),
            ..Seen::default()
        };
        let decision = recorded_decision(&run_id(1), &seen).unwrap().unwrap();
        assert_eq!(decision.code, StuckCode::SessionApiError);
        assert_eq!(
            decision.stop,
            Stop {
                branch: Some("fac/8-1".into()),
                commits_ahead: Some(2),
                ..Stop::new("the build session's model request failed")
            }
        );
        assert_eq!(decision.stop.api_error, None);
        assert_eq!(recorded_code(&seen), Some(StuckCode::SessionApiError));
        assert!(retryable(&seen));
    }
}

mod recorded_code {
    use super::*;

    fn with_stuck_stop(raw: Option<&str>) -> Seen {
        Seen {
            stuck_stop: raw.map(Into::into),
            ..Seen::default()
        }
    }

    #[test]
    fn the_code_of_a_readable_decision_is_given() {
        let decision = StuckStop {
            code: StuckCode::SessionGone,
            stop: Stop::new("the session is gone"),
        };
        let raw = serde_json::to_string(&decision).unwrap();
        assert_eq!(
            recorded_code(&with_stuck_stop(Some(&raw)))
                .as_ref()
                .map(StuckCode::as_str),
            Some("session-gone")
        );
    }

    #[test]
    fn no_decision_gives_no_code() {
        assert_eq!(recorded_code(&with_stuck_stop(None)), None);
    }

    #[test]
    fn a_decision_that_is_not_json_gives_no_code() {
        assert_eq!(recorded_code(&with_stuck_stop(Some("not json"))), None);
    }
}

mod where_a_run_stands {
    use super::*;

    #[test]
    fn is_read_from_the_ledger_with_the_fallback_for_a_run_with_no_state() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, "approved x");
        let at = progress(&rig, &run, State::Triage);
        assert_eq!(at.state, State::Triage);
        assert_eq!(at.thread_id, None);
        building(&rig, &run);
        let at = progress(&rig, &run, State::Triage);
        assert_eq!(at.state, State::Building);
        assert_eq!(at.thread_id.as_deref(), Some(SESSION));
        assert_eq!(at.worktree.as_deref(), Some(WORKSPACE));
        assert_eq!(at.machine.as_deref(), Some(machine().to_string().as_str()));
        assert_eq!(at.pr, None);
        assert!(at.stop.is_none());
    }

    #[test]
    fn the_config_follows_the_base_the_launch_recorded() {
        let rig = Rig::new();
        assert_eq!(run_config(&rig.config, None).base, "main");
        assert_eq!(run_config(&rig.config, Some("main")).base, "main");
        assert_eq!(run_config(&rig.config, Some("release/2")).base, "release/2");
        assert_eq!(rig.config.base, "main");
    }
}

mod finishing_a_launch {
    use super::*;

    #[test]
    fn moves_the_label_posts_the_status_and_writes_the_state_last() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, "approved x");
        rig.moved(&run, State::Ready, State::Triage);
        rig.sim.set_labels(&["factory:triage"]);
        let mut at = progress(&rig, &run, State::Triage);
        at.thread_id = Some(SESSION.into());
        finish_building(&rig.ctx(), ISSUE.into(), &mut at).unwrap();
        assert_eq!(rig.sim.labels(), vec!["factory:building"]);
        let comments = rig.sim.comments();
        assert_eq!(comments.len(), 1);
        assert!(comments[0].contains("**Factory status:** building"));
        assert!(!comments[0].contains("Session: none"));
        assert!(comments[0].ends_with(STATUS_MARKER));
        assert_eq!(at.state, State::Building);
        let last = rig.events(&run).pop().unwrap();
        assert_eq!(last.event, "state_changed");
        assert_eq!(last.data["to"], "building");
        assert_eq!(last.cause.unwrap()["reason"], "session-started");
    }

    #[test]
    fn from_building_is_an_invalid_transition_the_caller_guards() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let mut at = progress(&rig, &run, State::Triage);
        assert!(matches!(
            finish_building(&rig.ctx(), ISSUE.into(), &mut at),
            Err(RunError::Transition(_))
        ));
    }
}

mod applying_actions;

mod the_send_helpers {
    use super::*;

    fn sends(tries: &[(&str, SendTries)]) -> Seen {
        Seen {
            sends: tries
                .iter()
                .map(|(key, sent)| ((*key).to_owned(), sent.clone()))
                .collect(),
            ..Seen::default()
        }
    }

    fn may_have_typed() -> SendTries {
        SendTries {
            count: 3,
            tries: 1,
            refused: 0,
            typed: false,
        }
    }

    #[test]
    fn pending_send_names_another_key_that_may_have_typed() {
        let seen = sends(&[("a", may_have_typed()), ("b", may_have_typed())]);
        assert_eq!(pending_send(&seen, "b"), Some("a"));
        assert_eq!(pending_send(&seen, "c"), Some("a"));
    }

    #[test]
    fn pending_send_does_not_name_the_key_asked_about() {
        let seen = sends(&[("a", may_have_typed())]);
        assert_eq!(pending_send(&seen, "a"), None);
    }

    #[test]
    fn pending_send_does_not_name_a_typed_or_refused_key() {
        let typed = SendTries {
            typed: true,
            ..may_have_typed()
        };
        let refused = SendTries {
            refused: 1,
            ..may_have_typed()
        };
        let seen = sends(&[("a", typed), ("b", refused)]);
        assert_eq!(pending_send(&seen, "c"), None);
        assert_eq!(pending_send(&Seen::default(), "c"), None);
    }

    #[test]
    fn record_send_typed_writes_the_step_with_its_cause() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        record_send_typed(&rig.ctx(), &run, CauseStep::Forward, "forward-comment c1").unwrap();
        assert_eq!(
            rig.steps(&run).last().map(String::as_str),
            Some("send-typed forward-comment c1")
        );
        let last = rig.events(&run).pop().unwrap();
        let cause = last.cause.unwrap();
        assert_eq!(cause["step"], "forward");
        assert_eq!(cause["reason"], "send-typed");
        assert!(
            rig.ctx().seen(&run).unwrap().sends.is_empty(),
            "a typed step for a key never tried creates no entry"
        );
    }
}

mod stopping_a_session {
    use super::*;

    #[test]
    fn ends_the_sessions_of_the_build_workspace_and_keeps_it() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        stop_session(&rig.ctx(), &progress(&rig, &run, State::Building)).unwrap();
        assert_eq!(
            rig.worker.calls(),
            vec![Call::EndSessions {
                workspace: workspace_id(WORKSPACE).unwrap()
            }]
        );
    }

    #[test]
    fn has_nothing_to_stop_for_a_run_that_launched_nothing() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, "approved x");
        stop_session(&rig.ctx(), &progress(&rig, &run, State::Triage)).unwrap();
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_launch_that_was_sent_may_have_a_session_in_the_workspace_so_it_is_stopped() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, "approved x");
        rig.step(&run, &format!("workspace-created {WORKSPACE}"));
        rig.step(&run, "launch-sending");
        stop_session(&rig.ctx(), &progress(&rig, &run, State::Triage)).unwrap();
        assert_eq!(rig.worker.calls().len(), 1);
    }

    #[test]
    fn a_lost_lease_calls_nothing() {
        let mut rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.guard = Box::new(Lost);
        let result = stop_session(&rig.ctx(), &progress(&rig, &run, State::Building));
        assert!(matches!(result, Err(RunError::LeaseLost(_))));
        assert!(rig.worker.calls().is_empty());
    }
}

#[test]
fn a_lost_lease_stops_every_change_on_github_and_every_call_to_a_worker() {
    use crate::workspaces::{Checkout, FactoryTag, Setup};
    let mut rig = Rig::new();
    rig.guard = Box::new(Lost);
    let ctx = rig.ctx();
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0xa11));
    let session = SessionId(uuid::Uuid::from_u128(0x5e5));
    let terminal = foundry_proto::ids::TerminalId(uuid::Uuid::from_u128(0x7e));
    let message = Message::new("line".into(), "body".into());
    let request = crate::factory::worker::CreateWorkspace {
        project: project_id(),
        name: "fac/8-1".into(),
        checkout: Checkout::NewBranch {
            base: "main".into(),
            branch: None,
        },
        setup: Setup::Own,
        tag: FactoryTag {
            project: project_id(),
            run: "run".into(),
        },
        turn_mode: Default::default(),
        login: None,
    };
    let start = crate::sessions::factory::FactoryStart {
        builder: String::new(),
        project: project_id(),
        login: LOGIN.into(),
        model: "m".into(),
        effort: "e".into(),
        run: None,
        suite_elsewhere: false,
        provider: foundry_proto::factory::Provider::Claude,
    };
    let results: Vec<(&str, Result<(), RunError>)> = vec![
        ("set_state", ctx.set_state(ISSUE.into(), State::Triage)),
        ("assign", ctx.assign(ISSUE.into(), LOGIN)),
        ("unassign", ctx.unassign(ISSUE.into())),
        ("post_comment", ctx.post_comment(ISSUE.into(), "x")),
        ("upsert_status", ctx.upsert_status(ISSUE.into(), "x")),
        ("comment_on_pr", ctx.comment_on_pr(1, "x")),
        ("mark_pr_ready", ctx.mark_pr_ready(1)),
        ("mark_pr_draft", ctx.mark_pr_draft(1)),
        (
            "create",
            ctx.create(Target::Machine(machine()), request).map(|_| ()),
        ),
        (
            "start_session",
            ctx.start_session(workspace, start, message.clone())
                .map(|_| ()),
        ),
        ("tail", ctx.tail(terminal).map(|_| ())),
        ("send", ctx.send(session, message, None).map(|_| ())),
        ("end_sessions", ctx.end_sessions(workspace)),
        ("archive", ctx.archive(workspace)),
        ("advance", ctx.advance(workspace)),
        ("rest", ctx.rest(workspace)),
        ("wake", ctx.wake(workspace)),
        ("keep", ctx.keep(workspace)),
        ("tracker", ctx.tracker().map(|_| ())),
        ("worker", ctx.worker().map(|_| ())),
        ("host", ctx.host().map(|_| ())),
    ];
    for (name, result) in results {
        assert!(matches!(result, Err(RunError::LeaseLost(_))), "{name}");
    }
    assert!(rig.sim.calls().is_empty());
    assert!(rig.worker.calls().is_empty());
    assert!(rig.worker.host_calls().is_empty());
}

#[test]
fn an_archived_workspace_is_ended_and_archived_with_nothing_asked() {
    let mut rig = Rig::new();
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0xa11));
    rig.view = StoreView::builder()
        .workspace(foundry_proto::record::Record {
            owner: machine(),
            version: 1,
            deleted: true,
            body: foundry_proto::record::Workspace {
                id: workspace,
                project: project_id(),
                name: "fac/8-1".into(),
                branch: "fac/8-1".into(),
                base: "main".into(),
                setup: None,
            },
        })
        .build();
    let ctx = rig.ctx();
    assert!(ctx.end_sessions(workspace).is_ok());
    assert!(ctx.archive(workspace).is_ok());
    assert!(rig.worker.calls().is_empty());
}

mod going_stuck;

mod a_run_that_ends_without_a_gate {
    use super::*;

    fn pull(state: &'static str) -> PullRequest {
        PullRequest {
            number: 12,
            is_draft: false,
            open: state == "OPEN",
            merged: state == "MERGED",
            head_ref: "fac/8-1".into(),
            cross_repository: false,
            base_ref: "main".into(),
            head_sha: SHA.into(),
            mergeable: crate::factory::github::Mergeable::Mergeable,
            merge_state: crate::factory::github::MergeState::Clean,
            created_at: LABELED_AT.into(),
        }
    }

    #[test]
    fn a_merged_pull_request_ends_it_as_merged_after_the_session_is_stopped() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let at = progress(&rig, &run, State::Building);
        end_run(
            &rig.ctx(),
            &at,
            "https://github.com/rawphp/softfac/pull/12",
            Some(&pull("MERGED")),
            CauseStep::Watch,
        )
        .unwrap();
        assert_eq!(rig.worker.calls().len(), 1);
        let finished = rig.events(&run).pop().unwrap();
        assert_eq!(finished.data["outcome"], "pr-open");
        assert_eq!(finished.data["pr_end"], "merged");
        assert_eq!(
            finished.data["pr_url"],
            "https://github.com/rawphp/softfac/pull/12"
        );
        assert_eq!(finished.cause.unwrap()["step"], "watch");
        assert!(rig.sim.writes().is_empty());
    }

    #[test]
    fn a_closed_or_gone_one_ends_it_as_closed() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let at = progress(&rig, &run, State::Building);
        end_run(
            &rig.ctx(),
            &at,
            "url",
            Some(&pull("CLOSED")),
            CauseStep::Watch,
        )
        .unwrap();
        assert_eq!(rig.events(&run).pop().unwrap().data["pr_end"], "closed");
        let other = run_id(2);
        building(&rig, &other);
        let at = progress(&rig, &other, State::Building);
        end_run(&rig.ctx(), &at, "url", None, CauseStep::Watch).unwrap();
        assert_eq!(rig.events(&other).pop().unwrap().data["pr_end"], "closed");
    }

    #[test]
    fn an_own_merge_names_the_url_the_session_wrote_else_the_one_github_gives() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "https://example.test/the-sessions-link".into(),
            },
        );
        let seen = rig.ctx().seen(&run).unwrap();
        end_own_merge(&rig.ctx(), &run, &seen, CauseStep::Start, &pull("MERGED")).unwrap();
        assert_eq!(
            rig.events(&run).pop().unwrap().data["pr_url"],
            "https://example.test/the-sessions-link"
        );
        let other = run_id(2);
        building(&rig, &other);
        let seen = rig.ctx().seen(&other).unwrap();
        end_own_merge(&rig.ctx(), &other, &seen, CauseStep::Start, &pull("MERGED")).unwrap();
        assert_eq!(
            rig.events(&other).pop().unwrap().data["pr_url"],
            "https://github.com/rawphp/softfac/pull/12"
        );
    }

    #[test]
    fn a_closed_issue_whose_run_a_person_stopped_is_abandoned_with_its_session_ended() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let seen = rig.ctx().seen(&run).unwrap();
        let may_exist = abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap();
        assert!(!may_exist);
        assert_eq!(rig.worker.calls().len(), 1);
        let finished = rig.events(&run).pop().unwrap();
        assert_eq!(finished.data["outcome"], "stuck");
        assert_eq!(finished.cause.as_ref().unwrap()["reason"], "issue-closed");
        assert!(finished.cause.unwrap().get("actor").is_none());
        assert!(rig.sim.writes().is_empty());
    }

    #[test]
    fn a_run_left_in_needs_info_is_abandoned_as_needs_info() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.moved(&run, State::Building, State::NeedsInfo);
        let seen = rig.ctx().seen(&run).unwrap();
        abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap();
        assert_eq!(
            rig.events(&run).pop().unwrap().data["outcome"],
            "needs-info"
        );
    }

    #[test]
    fn a_launch_sent_with_no_session_recorded_says_a_session_may_exist() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, "approved x");
        rig.step(&run, &format!("workspace-created {WORKSPACE}"));
        rig.step(&run, "launch-sending");
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap());
        assert_eq!(rig.worker.calls().len(), 1);
    }

    #[test]
    fn a_launch_sent_with_nothing_live_ends_nothing_and_says_no_session_may_exist() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, "approved x");
        rig.step(&run, &format!("workspace-created {WORKSPACE}"));
        rig.step(&run, "launch-sending");
        let seen = rig.ctx().seen(&run).unwrap().nothing_live();
        assert!(!abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap());
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_resume_whose_start_was_sent_ends_its_workspaces_sessions_and_says_one_may_exist() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::SessionInterrupted {
                resumes: 1,
                relaunch: false,
                run_ordinal: None,
                branch: Some("fac/8-1".into()),
                t3_error: None,
                ended_in_pass: 1,
            },
        );
        let resume_ws = WorkspaceId(uuid::Uuid::from_u128(0xb11));
        rig.step(&run, "resume-requested 1 fac/8-1-r1");
        rig.step(&run, &format!("resume-workspace 1 {resume_ws}"));
        rig.step(&run, "resume-sending 1");
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(abandon(&rig.ctx(), &run, &seen, CauseStep::Start).unwrap());
        assert_eq!(
            rig.worker.calls(),
            vec![Call::EndSessions {
                workspace: resume_ws
            }]
        );
    }

    #[test]
    fn a_session_that_cannot_be_ended_leaves_the_run_unfinished() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.worker
            .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(abandon(&rig.ctx(), &run, &seen, CauseStep::Start).is_err());
        assert!(!rig.finished(&run));
    }
}

mod a_closed_issue {
    use super::*;

    #[test]
    fn an_open_issue_is_open_and_asks_of_no_pull_request() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        let seen = rig.ctx().seen(&run).unwrap();
        assert_eq!(
            moved_on_by_closing(&rig.ctx(), &seen, false).unwrap(),
            Closing::Open
        );
        assert!(rig.sim.calls().is_empty());
    }

    #[test]
    fn is_a_persons_move_when_no_reported_pull_request_was_merged() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "u".into(),
            },
        );
        rig.sim.set_pull(
            12,
            SimPull {
                state: "CLOSED",
                draft: false,
                head: "fac/8-1".into(),
                base: "main".into(),
                cross: false,
            },
        );
        let seen = rig.ctx().seen(&run).unwrap();
        assert_eq!(
            moved_on_by_closing(&rig.ctx(), &seen, true).unwrap(),
            Closing::PersonsMove
        );
    }

    #[test]
    fn is_the_runs_own_merge_when_a_reported_pull_request_was_merged() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "u".into(),
            },
        );
        rig.sim.set_pull(
            12,
            SimPull {
                state: "MERGED",
                draft: false,
                head: "fac/8-1".into(),
                base: "main".into(),
                cross: false,
            },
        );
        let seen = rig.ctx().seen(&run).unwrap();
        let closing = moved_on_by_closing(&rig.ctx(), &seen, true).unwrap();
        assert!(matches!(closing, Closing::OwnMerge(pull) if pull.number == 12));
    }

    #[test]
    fn a_failed_read_of_a_pull_request_is_an_error_never_an_answer() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: "u".into(),
            },
        );
        rig.sim.fail("pr view 12", 1);
        let seen = rig.ctx().seen(&run).unwrap();
        assert!(moved_on_by_closing(&rig.ctx(), &seen, true).is_err());
    }

    #[test]
    fn a_run_with_nothing_left_to_write_asks_nothing_of_github() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.moved(&run, State::Building, State::PrOpen);
        let seen = rig.ctx().seen(&run).unwrap();
        let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
        assert_eq!(closing, Closing::Open);
        assert!(detail.is_none());
        assert!(rig.sim.calls().is_empty());
    }

    #[test]
    fn is_read_with_its_detail_for_a_run_that_has_more_to_write() {
        let rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.sim.set_closed(true);
        let seen = rig.ctx().seen(&run).unwrap();
        let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
        assert_eq!(closing, Closing::PersonsMove);
        assert_eq!(detail.unwrap().read().number, ISSUE);
    }

    #[test]
    fn an_issue_the_snapshot_holds_is_open_with_its_detail_and_no_read() {
        let mut rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.sim.set_closed(true);
        rig.snapshot = Some(snapshot_holding(
            &["factory:building", "bug"],
            &[LOGIN],
            UPDATED,
        ));
        let seen = rig.ctx().seen(&run).unwrap();
        let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
        assert_eq!(closing, Closing::Open);
        let detail = detail.unwrap().into_read();
        assert_eq!(detail.number, ISSUE);
        assert_eq!(detail.title, "Make it faster");
        assert_eq!(detail.body, "Do the thing.");
        assert_eq!(detail.labels, vec!["factory:building", "bug"]);
        assert_eq!(detail.assignees, vec![LOGIN]);
        assert_eq!(detail.author.as_deref(), Some("tom"));
        assert_eq!(detail.state, Some(State::Building));
        assert!(!detail.closed);
        assert!(rig.sim.calls().is_empty(), "{:?}", rig.sim.calls());
    }

    #[test]
    fn an_issue_that_left_the_snapshot_is_read_live() {
        let mut rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.sim.set_closed(true);
        rig.snapshot = Some(snapshot_without_the_issue());
        let seen = rig.ctx().seen(&run).unwrap();
        let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
        assert_eq!(closing, Closing::PersonsMove);
        assert!(detail.unwrap().read().closed);
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
    }

    #[test]
    fn an_issue_the_snapshot_holds_with_two_factory_labels_or_none_has_no_state() {
        for labels in [
            &["factory:building", "factory:needs-info"][..],
            &["bug"][..],
            &[][..],
        ] {
            let mut rig = Rig::new();
            let run = run_id(1);
            building(&rig, &run);
            rig.snapshot = Some(snapshot_holding(labels, &[LOGIN], UPDATED));
            let seen = rig.ctx().seen(&run).unwrap();
            let (_, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
            assert_eq!(detail.unwrap().read().state, None, "{labels:?}");
        }
    }

    #[test]
    fn a_run_with_nothing_left_to_write_asks_nothing_with_a_snapshot_either() {
        let mut rig = Rig::new();
        let run = run_id(1);
        building(&rig, &run);
        rig.moved(&run, State::Building, State::PrOpen);
        rig.snapshot = Some(snapshot_without_the_issue());
        let seen = rig.ctx().seen(&run).unwrap();
        let (closing, detail) = closed_issue(&rig.ctx(), &run, &seen).unwrap();
        assert_eq!(closing, Closing::Open);
        assert!(detail.is_none());
        assert!(rig.sim.calls().is_empty());
    }
}

mod the_time_a_wait_has_lasted {
    use std::time::Duration;

    use super::*;

    #[test]
    fn is_the_clock_since_the_record_under_the_same_generation() {
        assert_eq!(
            time_waited(Some((3, 1_000)), 3, 4_500),
            Some(Duration::from_millis(3_500))
        );
        assert_eq!(
            time_waited(Some((3, 1_000)), 3, 1_000),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn starts_again_under_another_generation() {
        assert_eq!(time_waited(Some((3, 1_000)), 4, 9_000), None);
        assert_eq!(time_waited(Some((4, 1_000)), 3, 9_000), None);
    }

    #[test]
    fn starts_again_when_the_clock_reads_below_the_record() {
        assert_eq!(time_waited(Some((3, 5_000)), 3, 4_999), None);
    }

    #[test]
    fn starts_again_with_no_record() {
        assert_eq!(time_waited(None, 3, 9_000), None);
    }
}

mod the_status_comment_of_a_projects_app_bot {
    use super::*;

    #[test]
    fn is_edited_in_place_when_the_project_has_the_bot() {
        let old = format!("old\n\n{STATUS_MARKER}");
        let mut rig = Rig::new();
        rig.project.bot = Some(APP_BOT.into());
        let id = rig.sim.comment_as(APP_BOT, &old);
        rig.ctx().upsert_status(ISSUE.into(), "new").unwrap();
        assert_eq!(rig.sim.comments().len(), 1);
        assert!(rig.sim.comments()[0].starts_with("new"));
        let writes = rig.sim.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert!(
            writes[0].contains(&format!("PATCH repos/{REPO}/issues/comments/{id}")),
            "{writes:?}"
        );

        let rig = Rig::new();
        rig.sim.comment_as(APP_BOT, &old);
        rig.ctx().upsert_status(ISSUE.into(), "new").unwrap();
        assert_eq!(rig.sim.comments().len(), 2);
        assert_eq!(rig.sim.comments()[0], old);
        let writes = rig.sim.writes();
        assert!(
            writes.len() == 1 && writes[0].starts_with(&format!("issue comment {ISSUE}")),
            "{writes:?}"
        );
    }
}

mod the_newest_own_comment_of_a_projects_app_bot {
    use super::*;

    #[test]
    fn is_found_when_the_project_has_the_bot() {
        let marked = format!("said\n\n{MARKER}");
        let mut rig = Rig::new();
        rig.project.bot = Some(APP_BOT.into());
        let id = rig.sim.comment_as(APP_BOT, &marked);
        let found = newest_own(&rig.ctx(), ISSUE.into()).unwrap();
        assert_eq!(found.map(|own| own.id), Some(id));

        rig.sim.comment_as("other-app[bot]", &marked);
        let found = newest_own(&rig.ctx(), ISSUE.into()).unwrap();
        assert_eq!(
            found.map(|own| own.id),
            Some(id),
            "another App's is no one's"
        );

        let rig = Rig::new();
        rig.sim.comment_as(APP_BOT, &marked);
        assert!(newest_own(&rig.ctx(), ISSUE.into()).unwrap().is_none());
    }
}

mod factory_identity_after_a_fallback {
    use super::*;

    fn fallen_back() -> Rig {
        let mut rig = Rig::new();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        rig
    }

    #[test]
    fn the_newest_own_comment_may_be_an_earlier_logins() {
        let marked = format!("said\n\n{MARKER}");
        let rig = fallen_back();
        let id = rig.sim.comment_as(LOGIN, &marked);
        rig.sim.comment_as("mallory", &marked);
        let found = newest_own(&rig.ctx(), ISSUE.into()).unwrap();
        assert_eq!(found.map(|own| own.id), Some(id));
    }

    #[test]
    fn a_strangers_marked_comment_is_still_no_ones() {
        let marked = format!("said\n\n{MARKER}");
        let rig = fallen_back();
        rig.sim.comment_as("mallory", &marked);
        assert!(newest_own(&rig.ctx(), ISSUE.into()).unwrap().is_none());
    }

    #[test]
    fn an_earlier_logins_status_comment_is_edited_in_place() {
        let old = format!("old\n\n{STATUS_MARKER}");
        let rig = fallen_back();
        let id = rig.sim.comment_as(LOGIN, &old);
        rig.ctx().upsert_status(ISSUE.into(), "new").unwrap();
        assert_eq!(rig.sim.comments().len(), 1);
        assert!(rig.sim.comments()[0].starts_with("new"));
        let writes = rig.sim.writes();
        assert_eq!(writes.len(), 1, "{writes:?}");
        assert!(
            writes[0].contains(&format!("PATCH repos/{REPO}/issues/comments/{id}")),
            "{writes:?}"
        );
    }

    #[test]
    fn a_strangers_status_comment_is_left_and_a_new_one_posted() {
        let old = format!("old\n\n{STATUS_MARKER}");
        let rig = fallen_back();
        rig.sim.comment_as("mallory", &old);
        rig.ctx().upsert_status(ISSUE.into(), "new").unwrap();
        assert_eq!(rig.sim.comments().len(), 2);
        assert_eq!(rig.sim.comments()[0], old);
    }
}

mod each_run_as_its_own_hosts_login {
    use foundry_proto::factory::HostKind;

    use super::*;

    const HOST_LOGIN: &str = "vims-login";

    fn two_logins() -> Rig {
        let mut rig = Rig::new();
        rig.project.host = Some(HostKind::Vims);
        rig.project.host_login = Some(HOST_LOGIN.into());
        rig
    }

    #[test]
    fn the_identity_covers_the_fleets_and_the_hosts_logins() {
        let rig = two_logins();
        let identity = rig.project.identity();
        assert!(identity.is_own_login(LOGIN), "{identity:?}");
        assert!(identity.is_own_login("VIMS-LOGIN"), "{identity:?}");
        assert!(!identity.is_own_login("mallory"), "{identity:?}");
    }

    #[test]
    fn a_login_both_keys_name_is_listed_once() {
        let mut rig = two_logins();
        rig.project.host_login = Some(LOGIN.to_ascii_uppercase());
        assert_eq!(rig.project.identity().logins, vec![LOGIN.to_owned()]);
    }

    #[test]
    fn a_run_on_the_host_acts_as_the_hosts_login_and_a_fleet_run_as_the_fleets() {
        let rig = two_logins();
        assert_eq!(rig.project.login_on(Some(HostKind::Vims)), HOST_LOGIN);
        assert_eq!(rig.project.login_on(None), LOGIN);
    }

    #[test]
    fn a_host_run_with_no_host_login_read_acts_as_the_fleets() {
        let mut rig = two_logins();
        rig.project.host_login = None;
        assert_eq!(rig.project.login_on(Some(HostKind::Vims)), LOGIN);
    }

    #[test]
    fn a_comment_by_the_hosts_login_is_the_factorys_own() {
        let marked = format!("said\n\n{MARKER}");
        let rig = two_logins();
        let id = rig.sim.comment_as(HOST_LOGIN, &marked);
        rig.sim.comment_as("mallory", &marked);
        let found = newest_own(&rig.ctx(), ISSUE.into()).unwrap();
        assert_eq!(found.map(|own| own.id), Some(id));
    }

    #[test]
    fn a_third_logins_comment_is_not() {
        let marked = format!("said\n\n{MARKER}");
        let rig = two_logins();
        rig.sim.comment_as("mallory", &marked);
        assert!(newest_own(&rig.ctx(), ISSUE.into()).unwrap().is_none());
    }

    fn assigned_to_machine(rig: &Rig, claim: Target) -> Vec<String> {
        let run = run_id(1);
        let seen = Seen {
            machine: Some(claim.to_string()),
            ..Seen::default()
        };
        let mut at = progress_from(&run, CauseStep::Start, &seen, State::Triage);
        rig.sim.set_assignees(&[]);
        apply_actions(
            &rig.ctx(),
            ISSUE.into(),
            &mut at,
            &[Action::AssignToMachine],
            &Cause::new(CauseStep::Start, "test"),
            &ActionPayload::default(),
        )
        .unwrap();
        rig.sim.assignees()
    }

    #[test]
    fn a_run_claimed_on_the_host_is_assigned_to_machine_as_the_hosts_login() {
        let rig = two_logins();
        assert_eq!(
            assigned_to_machine(&rig, Target::Host(HostKind::Vims)),
            vec![HOST_LOGIN.to_owned()]
        );
    }

    #[test]
    fn a_run_claimed_on_the_host_is_assigned_to_machine_as_the_hosts_login_with_the_host_off() {
        let mut rig = two_logins();
        rig.project.host = None;
        rig.project.finishing.insert(run_id(1), HostKind::Vims);
        rig.project.fleet_login = "edited".into();
        assert_eq!(
            assigned_to_machine(&rig, Target::Host(HostKind::Vims)),
            vec![HOST_LOGIN.to_owned()]
        );
    }

    #[test]
    fn a_fleet_run_is_assigned_to_machine_as_the_fleets_login() {
        let rig = two_logins();
        assert_eq!(
            assigned_to_machine(&rig, Target::Machine(machine())),
            vec![LOGIN.to_owned()]
        );
    }

    #[test]
    fn a_claim_on_the_host_acts_as_the_hosts_login_and_one_on_a_machine_as_the_fleets() {
        let rig = two_logins();
        let ctx = rig.ctx();
        assert_eq!(
            ctx.claiming_login(&Target::Host(HostKind::Vims)),
            HOST_LOGIN
        );
        assert_eq!(ctx.claiming_login(&Target::Machine(machine())), LOGIN);
    }

    fn fleet_with_host_off() -> Rig {
        let mut rig = two_logins();
        rig.project.host = None;
        rig.project.finishing.clear();
        rig
    }

    #[test]
    fn a_project_with_the_host_off_and_no_run_there_leaves_the_hosts_login_out() {
        let identity = fleet_with_host_off().project.identity();
        assert!(identity.is_own_login(LOGIN), "{identity:?}");
        assert!(!identity.is_own_login(HOST_LOGIN), "{identity:?}");
    }

    #[test]
    fn a_project_with_the_host_off_and_a_run_finishing_there_covers_the_hosts_login() {
        let mut rig = fleet_with_host_off();
        rig.project.finishing.insert(run_id(1), HostKind::Vims);
        let identity = rig.project.identity();
        assert!(identity.is_own_login(LOGIN), "{identity:?}");
        assert!(identity.is_own_login(HOST_LOGIN), "{identity:?}");
    }

    #[test]
    fn a_comment_by_an_off_hosts_login_is_not_the_factorys_own_with_no_run_there() {
        let marked = format!("said\n\n{MARKER}");
        let rig = fleet_with_host_off();
        rig.sim.comment_as(HOST_LOGIN, &marked);
        assert!(newest_own(&rig.ctx(), ISSUE.into()).unwrap().is_none());
    }
}

mod overflow {
    use foundry_proto::factory::HostKind;

    use super::*;

    fn overflowing() -> Rig {
        let mut rig = Rig::new();
        rig.project.overflow = Some(HostKind::Vims);
        rig.project.host_login = Some("vims-login".into());
        rig
    }

    #[test]
    fn a_project_that_overflows_owns_its_vims_claims() {
        let rig = overflowing();
        let run = RunId::new(REPO, ISSUE, 1).unwrap();
        assert!(rig.project.owns_host_claim(HostKind::Vims, &run));
        let mut fleet = rig.project.clone();
        fleet.overflow = None;
        assert!(!fleet.owns_host_claim(HostKind::Vims, &run));
    }

    #[test]
    fn the_identity_of_a_project_that_overflows_covers_its_vims_login() {
        let rig = overflowing();
        assert!(rig.project.identity().is_own_login("vims-login"));
        let mut fleet = rig.project.clone();
        fleet.overflow = None;
        assert!(!fleet.identity().is_own_login("vims-login"));
    }
}

mod an_orphaned_wind_up;
