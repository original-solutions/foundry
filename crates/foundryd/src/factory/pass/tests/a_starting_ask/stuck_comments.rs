use super::*;

const STUCK_AT: &str = "2031-05-06T07:09:10Z";
const ASKING: u64 = 9_001;

fn own(rig: &Rig, body: &str, at: &str) {
    rig.hub
        .comment_at(7, LOGIN, &format!("{body}\n\n<!-- softfac -->"), at);
}

fn commented_stuck(rig: &Rig) -> RunId {
    let above = rig.hub.lock().next_comment - 1;
    let run = stuck_after_a_pull_request_with(
        rig,
        7,
        vec![
            Event::StepChanged {
                step: format!("stuck-commenting {above}"),
            },
            Event::Stuck {
                reason: "it broke".into(),
                branch: None,
                commits_ahead: None,
            },
        ],
    );
    own(rig, STUCK_SAID, STUCK_AT);
    run
}

fn ask_from_comment(rig: &Rig, run: &RunId, id: u64, message: &str) {
    rig.ledger
        .resume_asks()
        .write(New {
            run: run.clone(),
            session: build_session(),
            asked_by: ResumeAsker::Comment {
                id,
                login: "tom".into(),
            },
            message: Some(message.into()),
        })
        .unwrap();
}

fn events_named(rig: &Rig, run: &RunId, name: &str) -> Vec<Event> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .filter(|event| event.event == name)
        .filter_map(|event| Event::from_parts(&event.event, &event.data))
        .collect()
}

#[test]
fn the_floor_is_the_stuck_comments_when_later_own_comments_follow_it() {
    let mut rig = Rig::new();
    own(&rig, "The factory asks a question.", "2031-05-06T07:08:00Z");
    let run = commented_stuck(&rig);
    own(&rig, "Resume failed (gone): lost.", "2031-05-06T07:20:00Z");
    ask_from_comment(&rig, &run, ASKING, "try again");
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        events_named(&rig, &next_run(&run), "comment_floor"),
        [Event::CommentFloor {
            at: "2031-05-06T07:09:09Z".into()
        }]
    );
}

#[test]
fn an_earlier_attempts_stuck_comment_is_not_this_runs() {
    let mut rig = Rig::new();
    own(&rig, STUCK_SAID, "2031-05-06T06:00:00Z");
    let run = commented_stuck(&rig);
    rig.hub.lock().comments.pop();
    ask_from_comment(&rig, &run, ASKING, "try again");
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let stuck_ms = rig
        .ledger
        .read(&run)
        .unwrap()
        .into_iter()
        .rfind(|event| event.event == "stuck")
        .unwrap()
        .ms;
    rig.pass();
    assert_eq!(
        events_named(&rig, &next_run(&run), "comment_floor"),
        [Event::CommentFloor {
            at: second_before(stuck_ms)
        }]
    );
}

#[test]
fn the_asking_comment_is_recorded_as_forwarded_before_the_run_builds() {
    let mut rig = Rig::new();
    let run = commented_stuck(&rig);
    ask_from_comment(&rig, &run, ASKING, "try again");
    replacement_runs(&mut rig, 7, SessionState::Working);
    rig.worker.inner.on_resume_session(resumed());
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let next = next_run(&run);
    assert_eq!(
        names(&rig, &next)[3..],
        [
            "session_launched",
            "comment_floor",
            "comment_forwarded",
            "state_changed"
        ]
    );
    assert_eq!(
        events_named(&rig, &next, "comment_forwarded"),
        [Event::CommentForwarded {
            comment_id: ASKING.to_string()
        }]
    );
}

mod an_instructors_comment {
    use super::*;
    use foundry_proto::ids::TerminalId;
    use foundry_proto::record::{AnyRecord, Record, Session};

    const BEFORE: &str = "2031-05-06T07:08:00Z";
    const FIRST: &str = "2031-05-06T07:10:00Z";
    const SECOND: &str = "2031-05-06T07:11:00Z";
    const THIRD: &str = "2031-05-06T07:12:00Z";
    const FRESH: &str = "Set `factory:ready` to start a fresh run.";

    fn the_session(run: &RunId) -> Session {
        Session {
            id: build_session(),
            workspace: WorkspaceId(uuid::Uuid::from_u128(WORKSPACE)),
            terminal: TerminalId::random(),
            model: "sonnet".into(),
            state: SessionState::Idle,
            name: None,
            since: None,
            folder: None,
            conversation: Some("conversation-1".into()),
            transcript: None,
            resumed_from: None,
            account: None,
            run: Some(run.clone()),
        }
    }

    fn stored(rig: &Rig, version: u64, body: Session, deleted: bool) {
        rig.store
            .lock()
            .unwrap()
            .apply(
                &AnyRecord::Session(Record {
                    owner: builder_machine(),
                    version,
                    deleted,
                    body,
                }),
                builder_machine(),
            )
            .unwrap();
    }

    fn resumable(rig: &mut Rig) -> RunId {
        let run = commented_stuck(rig);
        stored(rig, 1, the_session(&run), false);
        rig.fleet_settings(|factory| factory.feedback_seconds = 0);
        replacement_runs(rig, 7, SessionState::Working);
        run
    }

    fn tom(rig: &Rig, body: &str, at: &str) -> u64 {
        let id = rig.hub.lock().next_comment;
        rig.hub.comment_at(7, "tom", body, at);
        id
    }

    fn clean(rig: &mut Rig) {
        let report = rig.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }

    fn reads(rig: &Rig) -> usize {
        rig.hub
            .calls()
            .iter()
            .map(|call| call.join(" "))
            .filter(|call| call.contains("issues/7/comments") && call.contains("since="))
            .count()
    }

    fn asker(rig: &Rig, run: &RunId) -> Option<u64> {
        let stored = rig.ledger.resume_asks().read_any(run).unwrap()?;
        match stored.record.asked_by {
            ResumeAsker::Comment { id, .. } => Some(id),
            ResumeAsker::Card { .. } => None,
        }
    }

    fn used(rig: &Rig, run: &RunId) -> Vec<u64> {
        rig.ledger
            .resume_asks()
            .read_any(run)
            .unwrap()
            .map(|stored| stored.record.used)
            .unwrap_or_default()
    }

    fn posted(rig: &Rig, needle: &str) -> Vec<String> {
        rig.hub
            .lock()
            .comments
            .iter()
            .filter(|(_, issue, author, body)| {
                *issue == 7 && author == LOGIN && body.contains(needle)
            })
            .map(|(_, _, _, body)| body.clone())
            .collect()
    }

    fn failures(rig: &Rig) -> Vec<String> {
        posted(rig, "Resume failed (")
    }

    fn gone() -> crate::factory::worker::ResumeRefused {
        crate::factory::worker::ResumeRefused::Gone("the workspace is gone".into())
    }

    fn resumes_on(rig: &mut Rig) {
        rig.worker.inner.on_resume_session(resumed());
        clean(rig);
    }

    fn idle_pass(rig: &mut Rig, turn: u64) {
        rig.hub.edit(7, |issue| {
            issue.updated_at = format!("2031-05-06T08:00:{turn:02}Z");
        });
        rig.clock.advance(Duration::from_secs(61));
        let run = RunId::new(REPO, 7, 2).unwrap();
        rig.ledger
            .write(
                &run,
                &Event::StepChanged {
                    step: format!("turn-read {turn}"),
                },
                &Cause::new(CauseStep::Advance, "turn-read"),
            )
            .unwrap();
        replacement_runs_at(rig, 7, SessionState::Idle, turn);
        rig.worker.inner.on_send(Ok(turn + 1));
        clean(rig);
    }

    fn sent(rig: &Rig, bodies: &[&str]) -> Vec<Vec<String>> {
        sends_to(rig, replacement())
            .into_iter()
            .map(|(message, _)| {
                let text = format!("{}\n{}", message.line, message.body.unwrap_or_default());
                let mut found: Vec<(usize, String)> = bodies
                    .iter()
                    .flat_map(|body| {
                        text.match_indices(body)
                            .map(|(at, _)| (at, (*body).to_owned()))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                found.sort();
                found.into_iter().map(|(_, body)| body).collect()
            })
            .collect()
    }

    fn all_sent(rig: &Rig, bodies: &[&str]) -> Vec<String> {
        sent(rig, bodies).into_iter().flatten().collect()
    }

    fn set_rounds(rig: &Rig, rounds: u32) {
        rig.hub.lock().config = CONFIG.replace(
            "interruption_resumes: 2 }",
            &format!("interruption_resumes: 2, stuck_rounds: {rounds} }}"),
        );
    }

    #[test]
    fn resumes_the_run_with_the_comment_as_its_first_message() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let id = tom(&rig, "try the other approach", FIRST);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(asker(&rig, &run), Some(id));
        assert_eq!(rig.ledger.read(&next_run(&run)).unwrap(), vec![]);
        resumes_on(&mut rig);
        assert_eq!(
            resume_calls(&rig),
            [crate::factory::messages::resume_first(Some(
                "try the other approach"
            ))]
        );
        let next = next_run(&run);
        assert_eq!(
            events_named(&rig, &next, "comment_forwarded"),
            [Event::CommentForwarded {
                comment_id: id.to_string()
            }]
        );
        assert_eq!(rig.hub.labels(7), ["factory:building"]);
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn before_the_stuck_comment_is_ignored() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "too early", BEFORE);
        clean(&mut rig);
        assert_eq!(reads(&rig), 1);
        assert_eq!(ask_state(&rig, &run), None);
    }

    #[test]
    fn in_the_second_of_the_stuck_comment_counts_only_when_it_was_created_after_it() {
        let mut rig = Rig::new();
        let early = tom(&rig, "just before", STUCK_AT);
        let run = resumable(&mut rig);
        let late = tom(&rig, "just after", STUCK_AT);
        assert!(early < late);
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(late));
    }

    #[test]
    fn is_the_only_kind_that_asks() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        rig.hub.comment_at(7, "mallory", "do my thing", FIRST);
        own(&rig, "a post of the factory", FIRST);
        tom(
            &rig,
            &format!("{}\nfindings", crate::factory::review::POSTED_MARKER),
            FIRST,
        );
        clean(&mut rig);
        assert_eq!(reads(&rig), 1);
        assert_eq!(ask_state(&rig, &run), None);
    }

    #[test]
    fn is_not_read_when_the_stuck_run_has_no_session_to_resume() {
        type Spoil = fn(&Rig, &RunId);
        let cases: [(&str, Spoil); 3] = [
            ("missing", |_, _| {}),
            ("deleted", |rig, run| {
                stored(rig, 1, the_session(run), true);
            }),
            ("no conversation", |rig, run| {
                let session = Session {
                    conversation: None,
                    ..the_session(run)
                };
                stored(rig, 1, session, false);
            }),
        ];
        for (name, spoil) in cases {
            let mut rig = Rig::new();
            let run = commented_stuck(&rig);
            spoil(&rig, &run);
            rig.fleet_settings(|factory| factory.feedback_seconds = 0);
            replacement_runs(&mut rig, 7, SessionState::Working);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            clean(&mut rig);
            assert_eq!(reads(&rig), 0, "{name}");
            assert_eq!(ask_state(&rig, &run), None, "{name}");
        }
    }

    #[test]
    fn is_read_once_every_feedback_seconds() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        rig.fleet_settings(|factory| factory.feedback_seconds = 600);
        clean(&mut rig);
        assert_eq!(reads(&rig), 1);
        tom(&rig, "try again", FIRST);
        rig.clock.advance(Duration::from_secs(599));
        clean(&mut rig);
        assert_eq!(reads(&rig), 1);
        assert_eq!(ask_state(&rig, &run), None);
        rig.clock.advance(Duration::from_secs(1));
        clean(&mut rig);
        assert_eq!(reads(&rig), 2);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    }

    #[test]
    fn is_not_read_once_the_label_leaves_stuck() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        clean(&mut rig);
        let before = reads(&rig);
        rig.hub
            .edit(7, |issue| issue.labels = vec!["factory:needs-info".into()]);
        rig.clock.advance(Duration::from_secs(61));
        tom(&rig, "try again", FIRST);
        clean(&mut rig);
        clean(&mut rig);
        assert_eq!(reads(&rig), before);
        assert_eq!(ask_state(&rig, &run), None);
    }

    #[test]
    fn does_not_resume_twice_over_two_polls() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let id = tom(&rig, "try again", FIRST);
        clean(&mut rig);
        rig.worker.inner.on_resume_session(Err(silent()));
        let read = reads(&rig);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(reads(&rig), read);
        resumes_on(&mut rig);
        replacement_runs_at(&mut rig, 7, SessionState::Working, 1);
        clean(&mut rig);
        clean(&mut rig);
        assert_eq!(resume_calls(&rig).len(), 2);
        assert_eq!(asker(&rig, &run), Some(id));
        assert_eq!(rig.ledger.read(&next_run(&next_run(&run))).unwrap(), vec![]);
    }

    #[test]
    fn that_failed_never_asks_again_and_a_later_one_does() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let first = tom(&rig, "try again", FIRST);
        clean(&mut rig);
        rig.worker.inner.on_resume_session(Err(gone()));
        clean(&mut rig);
        clean(&mut rig);
        clean(&mut rig);
        assert_eq!(resume_calls(&rig).len(), 1);
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed {
                cause: ResumeFailure::Gone,
                ..
            })
        ));
        assert_eq!(asker(&rig, &run), Some(first));
        let second = tom(&rig, "and again", SECOND);
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(second));
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        assert_eq!(used(&rig, &run), [first, second]);
    }

    #[test]
    fn asks_oldest_first() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "newer", SECOND);
        let older = tom(&rig, "older", FIRST);
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(older));
    }

    #[test]
    fn refused_for_an_unreachable_machine_waits_and_then_starts() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        unreachable_for_a_while(&mut rig, 1);
        let id = tom(&rig, "try again", FIRST);
        clean(&mut rig);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(failures(&rig), Vec::<String>::new());
        replacement_runs(&mut rig, 7, SessionState::Working);
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(id));
        resumes_on(&mut rig);
        assert_eq!(rig.hub.labels(7), ["factory:building"]);
    }

    #[test]
    fn refused_for_no_slot_waits_and_then_starts() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let id = tom(&rig, "try again", FIRST);
        for _ in 0..3 {
            rig.book.take_run(rig.book.ticket(other_project()), 3);
        }
        clean(&mut rig);
        assert_eq!(reads(&rig), 1);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(failures(&rig), Vec::<String>::new());
        rig.book = Arc::new(seeded(&rig));
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(id));
    }

    #[test]
    fn overtaken_by_a_new_label_asks_nothing_and_says_nothing() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        clean(&mut rig);
        tom(&rig, "try again", FIRST);
        rig.hub
            .edit(7, |issue| issue.labels = vec!["factory:needs-info".into()]);
        clean(&mut rig);
        assert_eq!(reads(&rig), 2);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn refused_for_anything_else_is_used_and_says_so_once() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let old = Session {
            since: Some(1),
            ..the_session(&run)
        };
        stored(&rig, 2, old, false);
        let id = tom(&rig, "try again", FIRST);
        clean(&mut rig);
        assert!(
            matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Refused,
                    ..
                })
            ),
            "{:?}",
            ask_state(&rig, &run)
        );
        assert_eq!(used(&rig, &run), [id]);
        let said = failures(&rig);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("Resume failed (refused): "), "{said:?}");
        assert!(said[0].contains(FRESH), "{said:?}");
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
        assert_eq!(resume_calls(&rig), []);
        let next = tom(&rig, "again", SECOND);
        clean(&mut rig);
        assert_eq!(used(&rig, &run), [id, next]);
        assert_eq!(failures(&rig).len(), 1);
    }

    fn failed_once(rig: &mut Rig) -> RunId {
        let run = resumable(rig);
        tom(rig, "try again", FIRST);
        clean(rig);
        rig.worker.inner.on_resume_session(Err(gone()));
        clean(rig);
        run
    }

    #[test]
    fn whose_resume_failed_is_answered_once_across_a_restart_and_a_takeover() {
        let mut rig = Rig::new();
        let run = failed_once(&mut rig);
        let said = failures(&rig);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("Resume failed (gone): "), "{said:?}");
        assert!(said[0].contains(FRESH), "{said:?}");
        rig.memo = Memo::default();
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
        taken_over(&mut rig);
        rig.memo = Memo::default();
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
        tom(&rig, "and again", SECOND);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        rig.worker.inner.on_resume_session(Err(gone()));
        clean(&mut rig);
        assert_eq!(resume_calls(&rig).len(), 2);
        assert_eq!(failures(&rig).len(), 1);
    }

    #[test]
    fn whose_resume_failed_for_another_cause_is_answered_again() {
        let mut rig = Rig::new();
        failed_once(&mut rig);
        tom(&rig, "and again", SECOND);
        clean(&mut rig);
        rig.worker
            .inner
            .on_resume_session(Err(crate::factory::worker::ResumeRefused::Failed(
                "it would not start".into(),
            )));
        clean(&mut rig);
        let said = failures(&rig);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[1].starts_with("Resume failed (error): "), "{said:?}");
    }

    #[test]
    fn quoting_a_failure_does_not_stand_in_for_the_factorys_own() {
        let mut rig = Rig::new();
        failed_once(&mut rig);
        let own = failures(&rig).remove(0);
        rig.hub
            .lock()
            .comments
            .retain(|(_, _, _, body)| !body.starts_with("Resume failed ("));
        tom(&rig, &own, THIRD);
        rig.memo = Memo::default();
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
    }

    #[test]
    fn waits_until_the_last_failure_is_posted() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let first = tom(&rig, "try again", FIRST);
        clean(&mut rig);
        tom(&rig, "and again", SECOND);
        rig.worker.inner.on_resume_session(Err(gone()));
        rig.hub.fail("Resume failed", 9);
        clean(&mut rig);
        assert_eq!(failures(&rig), Vec::<String>::new());
        assert_eq!(asker(&rig, &run), Some(first));
        rig.hub.lock().failures.clear();
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
        assert_ne!(asker(&rig, &run), Some(first));
    }

    #[test]
    fn is_not_what_a_failed_card_resume_answers() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        ask_with(&rig, &run, None);
        rig.worker.inner.on_resume_session(Err(gone()));
        clean(&mut rig);
        clean(&mut rig);
        assert!(matches!(
            ask_state(&rig, &run),
            Some(ResumeState::Failed { .. })
        ));
        assert_eq!(failures(&rig), Vec::<String>::new());
    }

    #[test]
    fn at_the_stuck_cap_gets_the_hold_once_and_starts_nothing() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        set_rounds(&rig, 1);
        clean(&mut rig);
        assert_eq!(posted(&rig, "ended stuck"), Vec::<String>::new());
        tom(&rig, "try again", FIRST);
        clean(&mut rig);
        let held = posted(&rig, "ended stuck 1 times");
        assert_eq!(held.len(), 1, "{held:?}");
        tom(&rig, "and again", SECOND);
        clean(&mut rig);
        rig.memo = Memo::default();
        clean(&mut rig);
        assert_eq!(posted(&rig, "ended stuck 1 times").len(), 1);
        assert_eq!(ask_state(&rig, &run), None);
        assert_eq!(resume_calls(&rig), []);
    }

    #[test]
    fn at_the_stuck_cap_does_not_hold_a_card_resume() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        set_rounds(&rig, 1);
        tom(&rig, "try again", FIRST);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), None);
        ask_with(&rig, &run, None);
        resumes_on(&mut rig);
        assert_eq!(resume_calls(&rig).len(), 1);
        assert_eq!(rig.hub.labels(7), ["factory:building"]);
    }

    #[test]
    fn that_cannot_be_read_does_not_fail_the_pass() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "try again", FIRST);
        rig.hub.fail("issues/7/comments?since=", 9);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), None);
        rig.hub.lock().failures.clear();
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
    }

    #[test]
    fn from_the_same_poll_is_forwarded_and_the_asking_one_is_not_sent_again() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        tom(&rig, "alpha", FIRST);
        tom(&rig, "bravo", SECOND);
        clean(&mut rig);
        resumes_on(&mut rig);
        idle_pass(&mut rig, 1);
        idle_pass(&mut rig, 2);
        assert_eq!(all_sent(&rig, &["alpha", "bravo"]), ["bravo"]);
        assert_eq!(
            events_named(&rig, &next_run(&run), "comment_forwarded").len(),
            2
        );
    }

    #[test]
    fn created_while_the_ask_was_starting_is_forwarded_once_in_order() {
        let mut rig = Rig::new();
        resumable(&mut rig);
        tom(&rig, "alpha", FIRST);
        clean(&mut rig);
        tom(&rig, "charlie", THIRD);
        tom(&rig, "bravo", SECOND);
        resumes_on(&mut rig);
        idle_pass(&mut rig, 1);
        idle_pass(&mut rig, 2);
        idle_pass(&mut rig, 3);
        assert_eq!(
            all_sent(&rig, &["alpha", "bravo", "charlie"]),
            ["bravo", "charlie"]
        );
    }

    #[test]
    fn created_after_the_label_moved_is_forwarded_as_for_any_run() {
        let mut rig = Rig::new();
        resumable(&mut rig);
        tom(&rig, "alpha", FIRST);
        clean(&mut rig);
        resumes_on(&mut rig);
        assert_eq!(rig.hub.labels(7), ["factory:building"]);
        tom(&rig, "bravo", SECOND);
        idle_pass(&mut rig, 1);
        idle_pass(&mut rig, 2);
        assert_eq!(all_sent(&rig, &["alpha", "bravo"]), ["bravo"]);
    }

    #[test]
    fn posted_while_stuck_is_forwarded_after_a_card_resume() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        rig.fleet_settings(|factory| factory.feedback_seconds = 600);
        clean(&mut rig);
        tom(&rig, "alpha", FIRST);
        clean(&mut rig);
        assert_eq!(ask_state(&rig, &run), None);
        ask_with(&rig, &run, Some("from the card"));
        resumes_on(&mut rig);
        idle_pass(&mut rig, 1);
        idle_pass(&mut rig, 2);
        assert_eq!(all_sent(&rig, &["alpha", "from the card"]), ["alpha"]);
    }

    #[test]
    fn whose_own_ask_failed_is_forwarded_when_a_later_one_starts() {
        let mut rig = Rig::new();
        failed_once(&mut rig);
        tom(&rig, "bravo", SECOND);
        clean(&mut rig);
        resumes_on(&mut rig);
        idle_pass(&mut rig, 1);
        idle_pass(&mut rig, 2);
        assert_eq!(all_sent(&rig, &["try again", "bravo"]), ["try again"]);
    }

    #[test]
    fn sharing_the_asking_ones_timestamp_is_sent_once() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        let asking = tom(&rig, "alpha", FIRST);
        tom(&rig, "bravo", FIRST);
        tom(&rig, "charlie", FIRST);
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(asking));
        resumes_on(&mut rig);
        idle_pass(&mut rig, 1);
        idle_pass(&mut rig, 2);
        idle_pass(&mut rig, 3);
        assert_eq!(
            all_sent(&rig, &["alpha", "bravo", "charlie"]),
            ["bravo", "charlie"]
        );
    }
}
