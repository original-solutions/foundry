use super::*;

const STUCK_AT: &str = "2031-05-06T07:09:10Z";
const ASKING: u64 = 9_001;

fn own(rig: &Rig, body: &str, at: &str) {
    rig.hub
        .comment_at(7, LOGIN, &format!("{body}\n\n<!-- softfac -->"), at);
}

fn stuck_events(rig: &Rig) -> Vec<Event> {
    let above = rig.hub.lock().next_comment - 1;
    vec![
        Event::StepChanged {
            step: "resume-by-comment".into(),
        },
        Event::StepChanged {
            step: format!("stuck-commenting {above}"),
        },
        Event::Stuck {
            reason: "it broke".into(),
            branch: None,
            commits_ahead: None,
        },
    ]
}

fn commented_stuck(rig: &Rig) -> RunId {
    let run = stuck_after_a_pull_request_with(rig, 7, stuck_events(rig));
    own(rig, STUCK_SAID, STUCK_AT);
    run
}

fn stuck_on_an_older_build(rig: &Rig) -> RunId {
    let events = stuck_events(rig).split_off(1);
    let run = stuck_after_a_pull_request_with(rig, 7, events);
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
    rig.worker
        .inner
        .on_resume_session(resumed_for(Some(ASKING)));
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
    rig.worker
        .inner
        .on_resume_session(resumed_for(Some(ASKING)));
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
    rig.worker
        .inner
        .on_resume_session(resumed_for(Some(ASKING)));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let next = next_run(&run);
    assert_eq!(
        names(&rig, &next)[3..],
        [
            "comment_forwarded",
            "session_launched",
            "comment_floor",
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

    mod an_issue_whose_pull_request_merged;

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
            provider: foundry_proto::factory::Provider::Claude,
            model: "sonnet".into(),
            ran_model: None,
            state: SessionState::Idle,
            name: None,
            since: None,
            folder: None,
            conversation: Some("conversation-1".into()),
            transcript: None,
            resumed_from: None,
            account: None,
            run: Some(run.clone()),
            origin: None,
            director_thread: false,
            cut_off: false,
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
        resumable_run(rig, run)
    }

    fn resumable_run(rig: &mut Rig, run: RunId) -> RunId {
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
        let by = asker(rig, &RunId::new(REPO, 7, 1).unwrap());
        rig.worker.inner.on_resume_session(resumed_for(by));
        clean(rig);
    }

    fn calls_with(rig: &Rig, needle: &str) -> usize {
        rig.hub
            .calls()
            .iter()
            .filter(|call| call.join(" ").contains(needle))
            .count()
    }

    fn behind(rig: &Rig, speaks: Option<u16>) {
        let other = MachineId(uuid::Uuid::from_u128(0xbe));
        let mut store = rig.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        if settings.machines.iter().all(|machine| machine.id != other) {
            settings.machines.push(foundry_proto::settings::Machine {
                id: other,
                name: "machine-behind".into(),
                address: "100.64.0.9".into(),
                key: Default::default(),
            });
        }
        assert!(store.apply_settings(settings).unwrap());
        if let Some(speaks) = speaks {
            store.note_factory_link(other, speaks).unwrap();
        }
    }

    struct LostAfter {
        hub: Arc<Hub>,
        needle: &'static str,
        seen: usize,
    }

    impl Guard for LostAfter {
        fn check(&self) -> Result<u64, LeaseLost> {
            let read = self
                .hub
                .calls()
                .iter()
                .skip(self.seen)
                .any(|call| call.join(" ").contains(self.needle));
            if read {
                self.hub.lost.store(true, Ordering::SeqCst);
                return Err(LeaseLost {
                    reason: "the lease was lost during the comment read".into(),
                });
            }
            Ok(1)
        }
    }

    fn lost_after(rig: &mut Rig, needle: &'static str) {
        rig.guard = Box::new(LostAfter {
            hub: rig.hub.clone(),
            needle,
            seen: rig.hub.calls().len(),
        });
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
        assert_eq!(comments_handed_over(&rig), [Some(id)]);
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

    fn comments_handed_over(rig: &Rig) -> Vec<Option<u64>> {
        rig.worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                crate::factory::worker::Call::ResumeSession { comment, .. } => Some(comment),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_resume_from_the_card_hands_no_comment_over() {
        let mut rig = Rig::new();
        started(&mut rig, Some("from the card"));
        clean(&mut rig);
        assert_eq!(comments_handed_over(&rig), [None]);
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
    fn does_not_resume_a_run_whose_director_s_question_is_open() {
        use crate::factory::runs::{Stop, StuckCode, StuckStop};

        let asked = crate::factory::decision::Asked {
            k: 1,
            head: "0123456789abcdef0123456789abcdef01234567".into(),
            pr: 12,
            url: "https://github.com/original-solutions/foundry/pull/12".into(),
            questions: vec![],
            decided: vec![],
            ..Default::default()
        };
        let answered = crate::factory::runs::question::Answered {
            run: RunId::new(REPO, 7, 1).unwrap(),
            asked: asked.clone(),
            answers: vec![],
        };
        let asked = format!("director-asked {}", serde_json::to_string(&asked).unwrap());
        let answered = format!(
            "director-answered {}",
            serde_json::to_string(&answered).unwrap()
        );
        let decision = |code| {
            let stop = StuckStop {
                code,
                stop: Stop::new("it broke"),
            };
            serde_json::to_string(&stop).unwrap()
        };
        for (code, steps, state) in [
            (StuckCode::ArbiterUnsure, vec![&asked], None),
            (
                StuckCode::ArbiterUnsure,
                vec![&asked, &answered],
                Some(ResumeState::Starting),
            ),
            (
                StuckCode::ArbiterUnsure,
                vec![],
                Some(ResumeState::Starting),
            ),
            (
                StuckCode::SessionStuck,
                vec![&asked],
                Some(ResumeState::Starting),
            ),
        ] {
            let mut rig = Rig::new();
            let mut events = stuck_events(&rig);
            let steps = steps
                .into_iter()
                .cloned()
                .chain([format!("stuck-stop {}", decision(code.clone()))]);
            events.splice(0..0, steps.map(|step| Event::StepChanged { step }));
            let run = stuck_after_a_pull_request_with(&rig, 7, events);
            own(&rig, STUCK_SAID, STUCK_AT);
            let run = resumable_run(&mut rig, run);
            tom(&rig, "I will look tomorrow", FIRST);
            clean(&mut rig);
            assert_eq!(ask_state(&rig, &run), state, "{code:?}");
        }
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
    fn overtaken_by_a_new_label_is_used_and_says_so_once() {
        let mut rig = Rig::new();
        let run = resumable(&mut rig);
        clean(&mut rig);
        let id = tom(&rig, "try again", FIRST);
        rig.hub
            .edit(7, |issue| issue.labels = vec!["factory:needs-info".into()]);
        clean(&mut rig);
        assert_eq!(reads(&rig), 2);
        assert_eq!(used(&rig, &run), [id]);
        let said = failures(&rig);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].contains("no longer carries factory:stuck"),
            "{said:?}"
        );
        assert!(said[0].contains(FRESH), "{said:?}");
        clean(&mut rig);
        rig.memo = Memo::default();
        rig.hub
            .edit(7, |issue| issue.labels = vec!["factory:stuck".into()]);
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
        assert_eq!(asker(&rig, &run), Some(id));
        assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
        let next = tom(&rig, "and again", SECOND);
        clean(&mut rig);
        assert_eq!(asker(&rig, &run), Some(next));
        assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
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
        assert!(said[0].contains("seven days"), "{said:?}");
        assert!(said[0].contains(FRESH), "{said:?}");
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 1);
        assert_eq!(resume_calls(&rig), []);
        let next = tom(&rig, "again", SECOND);
        clean(&mut rig);
        assert_eq!(used(&rig, &run), [id, next]);
        assert_eq!(failures(&rig).len(), 1);
        stored(&rig, 3, the_session(&run), false);
        behind(&rig, None);
        let last = tom(&rig, "once more", THIRD);
        clean(&mut rig);
        assert_eq!(used(&rig, &run), [id, next, last]);
        let said = failures(&rig);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[1].starts_with("Resume failed (refused): "), "{said:?}");
        assert!(said[1].contains("the protocol of machine"), "{said:?}");
        rig.memo = Memo::default();
        clean(&mut rig);
        assert_eq!(failures(&rig).len(), 2);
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

    mod a_machine_at_its_limits {
        use super::*;

        fn full(rig: &Rig) {
            let mut store = rig.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.limits.insert(builder_machine(), limits(1));
            assert!(store.apply_settings(settings).unwrap());
            store
                .apply(
                    &AnyRecord::MachineSample(sample(builder_machine(), 1).with(|s| {
                        s.load_per_core = 1.5;
                        s.free_data_volume = Bytes(5_000_000_000);
                    })),
                    builder_machine(),
                )
                .unwrap();
        }

        #[test]
        fn a_comment_asks_the_resume_on_that_poll() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            full(&rig);
            let id = tom(&rig, "try again", FIRST);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(id));
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            assert_eq!(failures(&rig), Vec::<String>::new());
        }
    }

    mod the_review_found {
        use super::*;
        use crate::factory::worker::{ResumeRefused, Resumed};
        use foundry_proto::messages::{FACTORY_RESUME_SINCE, RESUME_COMMENTS_SINCE};

        const APPROVAL: &str = "LABELED_EVENT, UNLABELED_EVENT, RENAMED_TITLE_EVENT";

        type Pause = fn(&mut Rig, bool);

        const PAUSES: [(&str, Pause); 2] = [
            ("fleet", |rig, on| rig.fleet_settings(|f| f.paused = on)),
            ("project", |rig, on| rig.project_settings(|p| p.paused = on)),
        ];

        fn as_the_daemon_builds_it(rig: &mut Rig) {
            rig.ledger = Ledger::new(
                rig.store.clone(),
                rig.me,
                0,
                crate::factory::ledger::testing::shown(),
            );
        }

        #[test]
        fn a_later_one_asks_after_a_failure_under_the_lease_generation() {
            let mut rig = Rig::new();
            as_the_daemon_builds_it(&mut rig);
            let run = failed_once(&mut rig);
            let second = tom(&rig, "and again", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(second));
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            let stored = rig.ledger.resume_asks().read_any(&run).unwrap().unwrap();
            assert_eq!(stored.record.generation, 1);
        }

        #[test]
        fn a_later_one_is_refused_after_a_failure_under_the_lease_generation() {
            let mut rig = Rig::new();
            as_the_daemon_builds_it(&mut rig);
            let run = failed_once(&mut rig);
            behind(&rig, None);
            let second = tom(&rig, "and again", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(second));
            assert_eq!(failures(&rig).len(), 2);
            assert_eq!(used(&rig, &run).len(), 2);
        }

        #[test]
        fn a_paused_factory_asks_nothing_until_it_is_unpaused() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                pause(&mut rig, true);
                let id = tom(&rig, "try again", FIRST);
                clean(&mut rig);
                clean(&mut rig);
                assert_eq!(ask_state(&rig, &run), None, "{name}");
                assert_eq!(reads(&rig), 0, "{name}");
                assert_eq!(failures(&rig), Vec::<String>::new(), "{name}");
                pause(&mut rig, false);
                clean(&mut rig);
                assert_eq!(asker(&rig, &run), Some(id), "{name}");
            }
        }

        #[test]
        fn a_resume_asked_before_a_pause_is_launched_only_once_it_is_over() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                let id = tom(&rig, "try again", FIRST);
                clean(&mut rig);
                pause(&mut rig, true);
                clean(&mut rig);
                clean(&mut rig);
                assert_eq!(resume_calls(&rig), [], "{name}");
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                assert_eq!(rig.hub.labels(7), ["factory:stuck"], "{name}");
                pause(&mut rig, false);
                resumes_on(&mut rig);
                assert_eq!(comments_handed_over(&rig), [Some(id)], "{name}");
                assert_eq!(rig.hub.labels(7), ["factory:building"], "{name}");
            }
        }

        fn unanswered_again(rig: &mut Rig, minutes: u64) {
            rig.clock.advance(Duration::from_secs(minutes * 60));
            rig.worker.inner.on_resume_session(Err(silent()));
            clean(rig);
        }

        fn gave_up_unreachable(rig: &Rig, run: &RunId) -> bool {
            matches!(
                ask_state(rig, run),
                Some(ResumeState::Failed {
                    cause: ResumeFailure::Unreachable,
                    ..
                })
            )
        }

        #[test]
        fn a_pause_does_not_count_toward_the_fifteen_minutes_a_resume_may_go_unanswered() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            unanswered_again(&mut rig, 0);
            rig.fleet_settings(|factory| factory.paused = true);
            clean(&mut rig);
            rig.clock.advance(Duration::from_secs(20 * 60));
            clean(&mut rig);
            rig.fleet_settings(|factory| factory.paused = false);
            unanswered_again(&mut rig, 0);
            unanswered_again(&mut rig, 14);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            assert_eq!(resume_calls(&rig).len(), 3);
            unanswered_again(&mut rig, 1);
            assert!(gave_up_unreachable(&rig, &run));
        }

        #[test]
        fn a_machine_out_of_reach_since_before_a_pause_gets_the_fifteen_minutes_after_it() {
            fn unanswered_after(rig: &mut Rig, out_of_reach: u64) {
                unreachable_for_a_while(rig, out_of_reach);
                rig.worker.inner.on_resume_session(Err(silent()));
                clean(rig);
            }
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                tom(&rig, "try again", FIRST);
                clean(&mut rig);
                unanswered_after(&mut rig, 1);
                pause(&mut rig, true);
                clean(&mut rig);
                rig.clock.advance(Duration::from_secs(20 * 60));
                pause(&mut rig, false);
                unanswered_after(&mut rig, 21);
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                rig.clock.advance(Duration::from_secs(14 * 60));
                unanswered_after(&mut rig, 35);
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                rig.clock.advance(Duration::from_secs(60));
                unanswered_after(&mut rig, 36);
                assert!(gave_up_unreachable(&rig, &run), "{name}");
            }
        }

        fn asked_but_unanswered(rig: &mut Rig) -> (RunId, u64) {
            let run = resumable(rig);
            let id = tom(rig, "try again", FIRST);
            clean(rig);
            rig.worker.inner.on_resume_session(Err(silent()));
            clean(rig);
            assert_eq!(ask_state(rig, &run), Some(ResumeState::Starting));
            (run, id)
        }

        fn started_but_unanswered(rig: &mut Rig) -> (RunId, u64) {
            let (run, id) = asked_but_unanswered(rig);
            stored(
                rig,
                1,
                Session {
                    id: replacement(),
                    resumed_from: Some(build_session()),
                    run: Some(next_run(&run)),
                    ..the_session(&run)
                },
                false,
            );
            (run, id)
        }

        fn adopts(rig: &mut Rig, run: &RunId, id: u64, name: &str) {
            rig.worker.inner.on_resume_session(resumed_for(Some(id)));
            clean(rig);
            assert_eq!(rig.hub.labels(7), ["factory:building"], "{name}");
            assert_eq!(launched_of(rig, &next_run(run)).len(), 1, "{name}");
            assert_eq!(comments_handed_over(rig), [Some(id), Some(id)], "{name}");
            assert_eq!(failures(rig), Vec::<String>::new(), "{name}");
        }

        #[test]
        fn a_session_the_machine_already_started_is_taken_over_while_paused() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let (run, id) = started_but_unanswered(&mut rig);
                pause(&mut rig, true);
                adopts(&mut rig, &run, id, name);
            }
        }

        #[test]
        fn a_started_session_out_of_reach_through_a_pause_gets_the_fifteen_minutes_after_it() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let (run, _) = started_but_unanswered(&mut rig);
                pause(&mut rig, true);
                unanswered_again(&mut rig, 10);
                unanswered_again(&mut rig, 10);
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                pause(&mut rig, false);
                unanswered_again(&mut rig, 0);
                unanswered_again(&mut rig, 14);
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                assert_eq!(failures(&rig), Vec::<String>::new(), "{name}");
                unanswered_again(&mut rig, 1);
                assert!(gave_up_unreachable(&rig, &run), "{name}");
            }
        }

        #[test]
        fn one_whose_answer_was_lost_waits_for_a_machine_that_can_no_longer_be_asked() {
            use crate::sync::call::CallError;
            type Lost = fn(&mut Rig) -> (RunId, u64);
            let lost: [(&str, Lost); 2] = [
                ("its record synced", started_but_unanswered),
                ("its record not synced", asked_but_unanswered),
            ];
            let never_sent: [fn() -> CallError; 2] = [
                || CallError::NotListed(MachineId(uuid::Uuid::from_u128(7))),
                || CallError::Older("mac".into()),
            ];
            fn unsent(rig: &mut Rig, minutes: u64, error: CallError, id: u64) {
                rig.clock.advance(Duration::from_secs(minutes * 60));
                rig.worker
                    .inner
                    .on_resume_session(crate::factory::fleet::resumed_by(Err(error), Some(id)));
                clean(rig);
            }
            for (synced, lose) in lost {
                for error in never_sent {
                    let name = format!("{synced}: {}", error());
                    let mut rig = Rig::new();
                    let (run, id) = lose(&mut rig);
                    unsent(&mut rig, 14, error(), id);
                    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                    assert_eq!(failures(&rig), Vec::<String>::new(), "{name}");
                    unsent(&mut rig, 1, error(), id);
                    assert!(gave_up_unreachable(&rig, &run), "{name}");

                    let mut rig = Rig::new();
                    let (run, id) = lose(&mut rig);
                    unsent(&mut rig, 14, error(), id);
                    rig.worker.inner.on_resume_session(resumed_for(Some(id)));
                    clean(&mut rig);
                    assert_eq!(rig.hub.labels(7), ["factory:building"], "{name}");
                    assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1, "{name}");
                }
            }
        }

        fn asked_whether_it_started(rig: &Rig) -> Vec<(SessionId, RunId)> {
            rig.worker
                .inner
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    crate::factory::worker::Call::AlreadyResumed { session, run } => {
                        Some((session, run))
                    }
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn one_no_longer_allowed_is_not_refused_while_its_machine_cannot_say_it_started_nothing() {
            let unsure: [fn() -> ResumeRefused; 4] = [
                silent,
                gone,
                || ResumeRefused::Failed("the store is locked".into()),
                || ResumeRefused::Unknown("no session has that id".into()),
            ];
            for (change, why) in NO_LONGER_ALLOWED {
                for answer in unsure {
                    let mut rig = Rig::new();
                    let (run, _) = asked_but_unanswered(&mut rig);
                    change(&mut rig);
                    rig.worker.inner.on_already_resumed(Err(answer()));
                    clean(&mut rig);
                    rig.clock.advance(Duration::from_secs(14 * 60));
                    rig.worker.inner.on_already_resumed(Err(answer()));
                    clean(&mut rig);
                    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{why}");
                    assert_eq!(failures(&rig), Vec::<String>::new(), "{why}");
                    rig.clock.advance(Duration::from_secs(60));
                    rig.worker.inner.on_already_resumed(Err(answer()));
                    clean(&mut rig);
                    assert!(gave_up_unreachable(&rig, &run), "{why}");
                    assert_eq!(resume_calls(&rig).len(), 1, "{why}");
                    let said = failures(&rig);
                    assert_eq!(said.len(), 1, "{said:?}");
                    assert!(!said[0].contains(why), "{said:?}");
                }
            }
        }

        #[test]
        fn one_no_longer_allowed_whose_machine_says_it_started_it_is_taken_over() {
            for (change, why) in NO_LONGER_ALLOWED {
                let mut rig = Rig::new();
                let (run, id) = asked_but_unanswered(&mut rig);
                change(&mut rig);
                rig.worker
                    .inner
                    .on_already_resumed(resumed_for(Some(id)).map(Some));
                clean(&mut rig);
                assert_eq!(rig.hub.labels(7), ["factory:building"], "{why}");
                assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1, "{why}");
                assert_eq!(resume_calls(&rig).len(), 1, "{why}");
                assert_eq!(failures(&rig), Vec::<String>::new(), "{why}");
            }
        }

        #[test]
        fn one_whose_pull_request_merged_after_its_machine_started_it_is_taken_over() {
            let mut rig = Rig::new();
            let (run, id) = asked_but_unanswered(&mut rig);
            rig.hub.merge_at(12, "fac/7-1", SECOND);
            rig.worker
                .inner
                .on_already_resumed(resumed_for(Some(id)).map(Some));
            rig.worker.inner.on_resume_session(resumed_for(Some(id)));
            clean(&mut rig);
            assert_eq!(rig.hub.labels(7), ["factory:building"]);
            assert_eq!(launched_of(&rig, &next_run(&run)).len(), 1);
            assert_eq!(resume_calls(&rig).len(), 2);
            assert_eq!(failures(&rig), Vec::<String>::new());
        }

        #[test]
        fn one_whose_pull_request_merged_is_given_up_when_its_machine_never_says_if_it_started() {
            let mut rig = Rig::new();
            let (run, _) = asked_but_unanswered(&mut rig);
            rig.hub.merge_at(12, "fac/7-1", SECOND);
            for wait in [0, 14 * 60] {
                rig.clock.advance(Duration::from_secs(wait));
                rig.worker.inner.on_already_resumed(Err(silent()));
                clean(&mut rig);
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
                assert_eq!(failures(&rig), Vec::<String>::new());
            }
            rig.clock.advance(Duration::from_secs(60));
            rig.worker.inner.on_already_resumed(Err(silent()));
            clean(&mut rig);
            assert!(gave_up_unreachable(&rig, &run));
            assert_eq!(rig.hub.labels(7), ["factory:stuck"]);
            assert_eq!(resume_calls(&rig).len(), 1);
            assert_eq!(failures(&rig).len(), 1);
        }

        #[test]
        fn one_no_longer_allowed_whose_machine_says_it_started_nothing_is_refused_once() {
            type Answer = fn() -> Result<Option<Resumed>, ResumeRefused>;
            let never: [Answer; 2] = [
                || Ok(None),
                || {
                    Err(ResumeRefused::Refused(
                        "a run on Vims cannot be resumed".into(),
                    ))
                },
            ];
            for (change, why) in NO_LONGER_ALLOWED {
                for answer in never {
                    let mut rig = Rig::new();
                    let (run, id) = asked_but_unanswered(&mut rig);
                    change(&mut rig);
                    rig.worker.inner.on_already_resumed(answer());
                    refused_once(&mut rig, &run, id, why, 1);
                    assert_eq!(
                        asked_whether_it_started(&rig),
                        [(build_session(), next_run(&run))],
                        "{why}"
                    );
                }
            }
        }

        #[test]
        fn one_whose_author_is_named_in_another_case_still_starts() {
            let mut rig = Rig::new();
            resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            instructors_become(&mut rig, "TOM");
            resumes_on(&mut rig);
            assert_eq!(rig.hub.labels(7), ["factory:building"]);
            assert_eq!(failures(&rig), Vec::<String>::new());
        }

        #[test]
        fn a_session_the_machine_already_started_is_taken_over_once_its_author_is_no_instructor() {
            let mut rig = Rig::new();
            let (run, id) = started_but_unanswered(&mut rig);
            only_ann_instructs(&mut rig);
            adopts(&mut rig, &run, id, "no longer an instructor");
        }

        fn instructors_become(rig: &mut Rig, login: &str) {
            let mut hub = rig.hub.lock();
            hub.config = CONFIG.replace("instructors: [tom]", &format!("instructors: [{login}]"));
            hub.head = SHA2.into();
        }

        fn only_ann_instructs(rig: &mut Rig) {
            instructors_become(rig, "ann");
        }

        struct Edited {
            hub: Arc<Hub>,
            approval: String,
        }

        impl crate::factory::github::Gh for Edited {
            fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
                let asks = |field: &str| args.iter().any(|arg| arg.contains(field));
                if asks("userContentEdits") && !asks("mergedAt") {
                    return Ok(self.approval.clone());
                }
                self.hub.gh(args)
            }

            fn label_writes(&self, repo: &str) -> u64 {
                self.hub.label_writes(repo)
            }
        }

        fn approval_becomes(rig: &mut Rig, approval: String) {
            rig.tracker = Hiding::new(
                Arc::new(Edited {
                    hub: rig.hub.clone(),
                    approval,
                }),
                Arc::new(|text: &str| text.to_string()),
            );
        }

        fn edited_since_by(login: &str) -> String {
            crate::factory::runs::testing::approval_answer(
                LABELED_AT,
                "tom",
                &[("2031-05-06T07:10:30Z", login)],
            )
        }

        fn a_stranger_rewords_it(rig: &mut Rig) {
            approval_becomes(rig, edited_since_by("mallory"));
        }

        fn its_edits_are_cut_off(rig: &mut Rig) {
            let mut answer: serde_json::Value =
                serde_json::from_str(&edited_since_by("tom")).unwrap();
            answer["data"]["repository"]["issue"]["userContentEdits"]["totalCount"] = 500.into();
            approval_becomes(rig, answer.to_string());
        }

        #[test]
        fn one_whose_text_only_an_instructor_edited_still_starts() {
            let mut rig = Rig::new();
            resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            approval_becomes(&mut rig, edited_since_by("tom"));
            resumes_on(&mut rig);
            assert_eq!(rig.hub.labels(7), ["factory:building"]);
        }

        type Change = fn(&mut Rig);

        const NO_LONGER_ALLOWED: [(Change, &str); 3] = [
            (
                only_ann_instructs,
                "tom is no longer an instructor of rawphp/softfac",
            ),
            (
                a_stranger_rewords_it,
                "the text of issue 7 changed since it was approved",
            ),
            (
                its_edits_are_cut_off,
                "the text of issue 7 changed since it was approved",
            ),
        ];

        fn refused_once(rig: &mut Rig, run: &RunId, id: u64, why: &str, calls: usize) {
            clean(rig);
            assert!(
                matches!(
                    ask_state(rig, run),
                    Some(ResumeState::Failed {
                        cause: ResumeFailure::Refused,
                        ..
                    })
                ),
                "{why}"
            );
            assert_eq!(resume_calls(rig).len(), calls, "{why}");
            assert_eq!(used(rig, run), [id], "{why}");
            assert_eq!(rig.hub.labels(7), ["factory:stuck"], "{why}");
            rig.memo = Memo::default();
            clean(rig);
            let said = failures(rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains(why), "{said:?}");
            assert!(said[0].contains(FRESH), "{said:?}");
        }

        #[test]
        fn one_no_longer_allowed_when_a_pause_ends_starts_nothing_and_says_so_once() {
            for (change, why) in NO_LONGER_ALLOWED {
                for (_, pause) in PAUSES {
                    let mut rig = Rig::new();
                    let run = resumable(&mut rig);
                    let id = tom(&rig, "try again", FIRST);
                    clean(&mut rig);
                    pause(&mut rig, true);
                    clean(&mut rig);
                    change(&mut rig);
                    clean(&mut rig);
                    assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{why}");
                    pause(&mut rig, false);
                    refused_once(&mut rig, &run, id, why, 0);
                }
            }
        }

        #[test]
        fn one_no_longer_allowed_before_the_machine_is_asked_starts_nothing_and_says_so_once() {
            for (change, why) in NO_LONGER_ALLOWED {
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                let id = tom(&rig, "try again", FIRST);
                clean(&mut rig);
                change(&mut rig);
                refused_once(&mut rig, &run, id, why, 0);
            }
        }

        #[test]
        fn one_whose_issue_cannot_be_checked_again_waits_and_then_starts() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            rig.hub.fail(APPROVAL, 9);
            rig.pass();
            assert_eq!(resume_calls(&rig), []);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            rig.hub.lock().failures.clear();
            resumes_on(&mut rig);
            assert_eq!(rig.hub.labels(7), ["factory:building"]);
        }

        #[test]
        fn a_resume_from_the_card_is_launched_while_the_factory_is_paused() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                started(&mut rig, None);
                pause(&mut rig, true);
                clean(&mut rig);
                assert_eq!(rig.hub.labels(7), ["factory:building"], "{name}");
            }
        }

        #[test]
        fn a_resume_from_the_card_still_gives_up_after_fifteen_minutes_while_paused() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let run = stuck_after_a_pull_request(&rig, 7);
                ask_with(&rig, &run, None);
                pause(&mut rig, true);
                unanswered_again(&mut rig, 0);
                unanswered_again(&mut rig, 14);
                assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                unanswered_again(&mut rig, 1);
                assert!(gave_up_unreachable(&rig, &run), "{name}");
            }
        }

        #[test]
        fn a_resume_whose_issue_leaves_stuck_while_paused_is_withdrawn() {
            for (name, pause) in PAUSES {
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                tom(&rig, "try again", FIRST);
                clean(&mut rig);
                pause(&mut rig, true);
                rig.hub
                    .edit(7, |issue| issue.labels = vec!["factory:needs-info".into()]);
                clean(&mut rig);
                assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting), "{name}");
                assert_eq!(resume_calls(&rig), [], "{name}");
                assert_eq!(failures(&rig).len(), 1, "{name}");
            }
        }

        #[test]
        fn a_paused_factory_still_answers_a_failure_it_already_owes() {
            let mut rig = Rig::new();
            resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            rig.worker.inner.on_resume_session(Err(gone()));
            rig.hub.fail("Resume failed", 9);
            clean(&mut rig);
            rig.hub.lock().failures.clear();
            rig.fleet_settings(|factory| factory.paused = true);
            clean(&mut rig);
            assert_eq!(failures(&rig).len(), 1);
        }

        #[test]
        fn a_run_an_older_build_stuck_does_not_act_on_its_backlog() {
            let mut rig = Rig::new();
            let run = stuck_on_an_older_build(&rig);
            let run = resumable_run(&mut rig, run);
            tom(&rig, "thanks, I will do this by hand", FIRST);
            tom(&rig, "still on it", SECOND);
            clean(&mut rig);
            clean(&mut rig);
            assert_eq!(ask_state(&rig, &run), None);
            assert_eq!(failures(&rig), Vec::<String>::new());
            let id = tom(&rig, "now resume it", THIRD);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(id));
            assert_eq!(used(&rig, &run), [id]);
        }

        #[test]
        fn a_run_an_older_build_stuck_with_no_backlog_takes_the_next_one() {
            let mut rig = Rig::new();
            let run = stuck_on_an_older_build(&rig);
            let run = resumable_run(&mut rig, run);
            clean(&mut rig);
            let id = tom(&rig, "resume it", FIRST);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(id));
        }

        #[test]
        fn an_older_peer_refuses_a_comment_naming_its_protocol() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            behind(&rig, Some(FACTORY_RESUME_SINCE));
            tom(&rig, "try again", FIRST);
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
            let said = failures(&rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(
                said[0].contains(&format!("below {RESUME_COMMENTS_SINCE}")),
                "{said:?}"
            );
        }

        #[test]
        fn an_older_peer_that_dropped_the_used_list_does_not_free_the_asking_one() {
            let mut rig = Rig::new();
            let run = failed_once(&mut rig);
            let held = rig.ledger.resume_asks().read_any(&run).unwrap().unwrap();
            let first = asker(&rig, &run).unwrap();
            rig.store
                .lock()
                .unwrap()
                .write_own_factory(
                    rig.me,
                    foundry_proto::factory::FactoryBody::ResumeAsk(
                        foundry_proto::factory::ResumeAsk {
                            used: Vec::new(),
                            ..held.record
                        },
                    ),
                )
                .unwrap();
            clean(&mut rig);
            assert_eq!(resume_calls(&rig).len(), 1);
            assert!(!matches!(
                ask_state(&rig, &run),
                Some(ResumeState::Starting)
            ));
            let second = tom(&rig, "and again", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(second));
            assert_eq!(used(&rig, &run), [first, second]);
        }

        #[test]
        fn a_github_failure_while_asking_uses_the_comment_and_says_so_once() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            let id = tom(&rig, "try again", FIRST);
            rig.hub.fail(APPROVAL, 9);
            clean(&mut rig);
            assert_eq!(reads(&rig), 1);
            assert!(calls_with(&rig, APPROVAL) >= 1);
            assert_eq!(used(&rig, &run), [id]);
            let said = failures(&rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("GitHub could not be read"), "{said:?}");
            assert!(said[0].contains(FRESH), "{said:?}");
            rig.hub.lock().failures.clear();
            clean(&mut rig);
            assert_eq!(failures(&rig).len(), 1);
            assert_eq!(resume_calls(&rig), []);
            assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
            let next = tom(&rig, "and again", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(next));
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        }

        #[test]
        fn a_lease_lost_during_the_comment_read_asks_nothing() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            lost_after(&mut rig, "since=");
            rig.pass();
            assert_eq!(reads(&rig), 1);
            assert_eq!(ask_state(&rig, &run), None);
            assert_eq!(rig.hub.late_writes(), Vec::<String>::new());
        }

        #[test]
        fn a_lease_lost_while_a_refused_ask_was_checked_records_and_posts_nothing() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            rig.hub.fail(APPROVAL, 9);
            lost_after(&mut rig, APPROVAL);
            rig.pass();
            assert!(calls_with(&rig, APPROVAL) >= 1);
            assert_eq!(used(&rig, &run), Vec::<u64>::new());
            assert_eq!(ask_state(&rig, &run), None);
            assert_eq!(failures(&rig), Vec::<String>::new());
            assert_eq!(rig.hub.late_writes(), Vec::<String>::new());
        }

        #[test]
        fn a_lease_lost_before_the_failure_is_posted_posts_nothing() {
            let mut rig = Rig::new();
            resumable(&mut rig);
            tom(&rig, "try again", FIRST);
            clean(&mut rig);
            rig.worker.inner.on_resume_session(Err(gone()));
            rig.hub.fail("Resume failed", 9);
            clean(&mut rig);
            rig.hub.lock().failures.clear();
            lost_after(&mut rig, "issues/7/comments");
            let before = calls_with(&rig, "issues/7/comments");
            rig.pass();
            assert!(calls_with(&rig, "issues/7/comments") > before);
            assert_eq!(failures(&rig), Vec::<String>::new());
            assert_eq!(rig.hub.late_writes(), Vec::<String>::new());
        }

        fn attempt_two_sticks(rig: &mut Rig) -> RunId {
            let second = RunId::new(REPO, 7, 2).unwrap();
            let cause = Cause::new(CauseStep::Start, "test");
            let ended = stuck_events(rig).into_iter().chain([Event::StateChanged {
                from: State::Building,
                to: State::Stuck,
            }]);
            for event in ended {
                rig.ledger.write(&second, &event, &cause).unwrap();
            }
            rig.ledger
                .finish(&second, Outcome::Stuck, None, None, &cause, None)
                .unwrap();
            own(rig, STUCK_SAID, "2031-05-06T08:00:00Z");
            rig.hub.edit(7, |issue| {
                issue.labels = vec!["factory:stuck".into()];
                issue.updated_at = "2031-05-06T08:00:01Z".into();
            });
            rig.clock.advance(Duration::from_secs(61));
            stored(
                rig,
                2,
                Session {
                    id: replacement(),
                    conversation: Some("conversation-2".into()),
                    ..the_session(&second)
                },
                false,
            );
            second
        }

        #[test]
        fn the_next_attempt_takes_only_comments_after_its_own_stuck_comment() {
            let mut rig = Rig::new();
            let first = resumable(&mut rig);
            tom(&rig, "alpha", FIRST);
            tom(&rig, "bravo", SECOND);
            clean(&mut rig);
            resumes_on(&mut rig);
            let second = attempt_two_sticks(&mut rig);
            assert_ne!(first, second);
            let before = reads(&rig);
            clean(&mut rig);
            clean(&mut rig);
            assert!(reads(&rig) > before);
            assert_eq!(ask_state(&rig, &second), None);
            assert_eq!(resume_calls(&rig).len(), 1);
            let id = tom(&rig, "charlie", "2031-05-06T08:01:00Z");
            clean(&mut rig);
            assert_eq!(asker(&rig, &second), Some(id));
            assert_eq!(ask_state(&rig, &second), Some(ResumeState::Starting));
            assert_eq!(rig.ledger.read(&next_run(&second)).unwrap(), vec![]);
        }

        #[test]
        fn the_workers_own_words_stay_out_of_the_public_comment() {
            let path = "/home/op/.claude.json";
            let cases = [
                ResumeRefused::Gone(format!("{path} is gone")),
                ResumeRefused::Unknown(format!("{path} is unknown")),
                ResumeRefused::Failed(format!("{path} cannot be used")),
                ResumeRefused::Refused(format!("{path} says no")),
            ];
            for refused in cases {
                let word = refused.failure().word();
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                tom(&rig, "try again", FIRST);
                clean(&mut rig);
                rig.worker.inner.on_resume_session(Err(refused));
                clean(&mut rig);
                let said = failures(&rig);
                assert_eq!(said.len(), 1, "{said:?}");
                assert!(
                    said[0].starts_with(&format!("Resume failed ({word}): ")),
                    "{said:?}"
                );
                assert!(!said[0].contains("/home"), "{said:?}");
                assert!(said[0].contains(FRESH), "{said:?}");
                let Some(ResumeState::Failed { reason, .. }) = ask_state(&rig, &run) else {
                    panic!("{:?}", ask_state(&rig, &run));
                };
                assert!(reason.unwrap().contains(path), "{word}");
            }
        }

        #[test]
        fn an_unreadable_secret_store_uses_the_comment_and_says_so_once() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            let id = tom(&rig, "try again", FIRST);
            let shown = rig.ledger.clone();
            rig.ledger = Ledger::new(
                rig.store.clone(),
                rig.me,
                1,
                Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
            );
            clean(&mut rig);
            assert_eq!(used(&rig, &run), [id]);
            let stored = rig.ledger.resume_asks().read_any(&run).unwrap().unwrap();
            assert_eq!(stored.record.message, None);
            let said = failures(&rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(
                said[0].contains("the factory's secret store could not be read"),
                "{said:?}"
            );
            assert!(said[0].contains(FRESH), "{said:?}");
            rig.ledger = shown;
            clean(&mut rig);
            assert_eq!(failures(&rig).len(), 1);
            assert_ne!(ask_state(&rig, &run), Some(ResumeState::Starting));
            let next = tom(&rig, "and again", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(next));
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        }

        #[test]
        fn a_refusal_not_posted_yet_is_posted_after_the_label_left() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            clean(&mut rig);
            let id = tom(&rig, "try again", FIRST);
            rig.hub.edit(7, |issue| issue.labels.clear());
            rig.hub.fail("Resume failed", 9);
            clean(&mut rig);
            assert_eq!(used(&rig, &run), [id]);
            assert_eq!(failures(&rig), Vec::<String>::new());
            rig.clock.advance(Duration::from_secs(61));
            clean(&mut rig);
            assert_eq!(failures(&rig), Vec::<String>::new());
            rig.hub.lock().failures.clear();
            clean(&mut rig);
            assert_eq!(failures(&rig).len(), 1);
            let before = reads(&rig);
            clean(&mut rig);
            assert_eq!(failures(&rig).len(), 1);
            assert_eq!(reads(&rig), before);
        }

        fn withdrawn_by(
            change: impl FnOnce(&mut crate::factory::pass::testing::HubIssue),
            why: &str,
        ) {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            let id = tom(&rig, "try again", FIRST);
            clean(&mut rig);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            rig.hub.edit(7, change);
            clean(&mut rig);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
            assert_eq!(resume_calls(&rig), []);
            assert_eq!(used(&rig, &run), [id]);
            let said = failures(&rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains(why), "{said:?}");
            assert!(said[0].contains(FRESH), "{said:?}");
            rig.memo = Memo::default();
            clean(&mut rig);
            assert_eq!(failures(&rig).len(), 1);
        }

        #[test]
        fn one_whose_label_moved_while_it_was_starting_says_so_once() {
            withdrawn_by(
                |issue| issue.labels = vec!["factory:needs-info".into()],
                "no longer carries factory:stuck",
            );
        }

        #[test]
        fn one_whose_issue_closed_while_it_was_starting_says_so_once() {
            withdrawn_by(|issue| issue.closed = true, "is closed");
        }

        struct WrittenAfterTheRead {
            hub: Arc<Hub>,
            seen: usize,
            write: Mutex<Option<Box<dyn FnOnce() + Send>>>,
        }

        impl Guard for WrittenAfterTheRead {
            fn check(&self) -> Result<u64, LeaseLost> {
                let read = self
                    .hub
                    .calls()
                    .iter()
                    .skip(self.seen)
                    .any(|call| call.join(" ").contains("since="));
                if read && let Some(write) = self.write.lock().unwrap().take() {
                    write();
                }
                Ok(1)
            }
        }

        fn written_after_the_read(rig: &mut Rig, write: impl FnOnce() + Send + 'static) {
            rig.guard = Box::new(WrittenAfterTheRead {
                hub: rig.hub.clone(),
                seen: rig.hub.calls().len(),
                write: Mutex::new(Some(Box::new(write))),
            });
        }

        fn from_the_card(run: &RunId) -> New {
            New {
                run: run.clone(),
                session: build_session(),
                asked_by: ResumeAsker::Card { machine: me() },
                message: Some("from the card".into()),
            }
        }

        #[test]
        fn one_a_card_resume_overtook_is_used_says_so_and_leaves_the_card_starting() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            let id = tom(&rig, "alpha", FIRST);
            let (asks, card) = (rig.ledger.resume_asks(), from_the_card(&run));
            written_after_the_read(&mut rig, move || {
                asks.write(card).unwrap();
            });
            clean(&mut rig);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
            assert_eq!(asker(&rig, &run), None);
            assert_eq!(used(&rig, &run), [id]);
            let said = failures(&rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(
                said[0].contains("already has a resume starting"),
                "{said:?}"
            );
            rig.worker.inner.on_resume_session(Err(gone()));
            clean(&mut rig);
            clean(&mut rig);
            assert_eq!(resume_calls(&rig).len(), 1);
            assert_eq!(failures(&rig).len(), 1);
            assert_eq!(used(&rig, &run), [id]);
            ask_with(&rig, &run, Some("from the card"));
            resumes_on(&mut rig);
            idle_pass(&mut rig, 1);
            idle_pass(&mut rig, 2);
            assert_eq!(all_sent(&rig, &["alpha"]), ["alpha"]);
        }

        #[test]
        fn one_a_new_holder_overtook_is_left_to_that_holder() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            let id = tom(&rig, "try again", FIRST);
            let holder = crate::factory::resume_asks::ResumeAsks::new(
                rig.store.clone(),
                MachineId(uuid::Uuid::from_u128(0xe1)),
                2,
                crate::factory::ledger::testing::shown(),
            );
            let card = from_the_card(&run);
            written_after_the_read(&mut rig, move || {
                let ask = holder.write(card).unwrap();
                holder.finish(&ask, ResumeState::Deleted).unwrap();
            });
            rig.pass();
            assert_eq!(reads(&rig), 1);
            assert_eq!(used(&rig, &run), Vec::<u64>::new());
            assert_eq!(failures(&rig), Vec::<String>::new());
            taken_over(&mut rig);
            rig.memo = Memo::default();
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(id));
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Starting));
        }

        #[test]
        fn one_the_store_would_not_record_says_so_once_and_never_asks_again() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            let id = tom(&rig, "try again", FIRST);
            let database = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
            database
                .execute_batch(
                    "CREATE TRIGGER refuse BEFORE INSERT ON factory_records
                     WHEN NEW.kind = 'resume_ask'
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END",
                )
                .unwrap();
            for _ in 0..2 {
                let report = rig.pass();
                assert!(report.failed.is_some(), "{report:?}");
            }
            let said = failures(&rig);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(
                said[0].contains("the resume could not be recorded"),
                "{said:?}"
            );
            assert!(!said[0].contains("disk full"), "{said:?}");
            assert_eq!(used(&rig, &run), Vec::<u64>::new());
            database.execute_batch("DROP TRIGGER refuse").unwrap();
            clean(&mut rig);
            assert_eq!(used(&rig, &run), [id]);
            rig.memo = Memo::default();
            clean(&mut rig);
            assert_eq!(resume_calls(&rig), []);
            assert_eq!(failures(&rig).len(), 1);
            let next = tom(&rig, "and again", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(next));
            assert_eq!(used(&rig, &run), [id, next]);
        }

        #[test]
        fn a_refusal_recorded_late_never_replaces_the_ask_that_resumed_the_run() {
            let mut rig = Rig::new();
            let run = resumable(&mut rig);
            tom(&rig, "alpha", FIRST);
            let database = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
            database
                .execute_batch(
                    "CREATE TRIGGER refuse BEFORE INSERT ON factory_records
                     WHEN NEW.kind = 'resume_ask'
                     BEGIN SELECT RAISE(ABORT, 'disk full'); END",
                )
                .unwrap();
            assert!(rig.pass().failed.is_some());
            database.execute_batch("DROP TRIGGER refuse").unwrap();
            ask_with(&rig, &run, Some("from the card"));
            resumes_on(&mut rig);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
            clean(&mut rig);
            assert_eq!(ask_state(&rig, &run), Some(ResumeState::Deleted));
            assert_eq!(failures(&rig).len(), 1);
        }

        #[test]
        fn a_later_one_is_not_forwarded_away_when_an_earlier_one_started_the_session() {
            let mut rig = Rig::new();
            let run = failed_once(&mut rig);
            let first = asker(&rig, &run);
            let second = tom(&rig, "bravo", SECOND);
            clean(&mut rig);
            assert_eq!(asker(&rig, &run), Some(second));
            rig.worker.inner.on_resume_session(resumed_for(first));
            clean(&mut rig);
            assert_eq!(
                events_named(&rig, &next_run(&run), "comment_forwarded"),
                [Event::CommentForwarded {
                    comment_id: first.unwrap().to_string()
                }]
            );
            idle_pass(&mut rig, 1);
            idle_pass(&mut rig, 2);
            idle_pass(&mut rig, 3);
            assert_eq!(all_sent(&rig, &["try again", "bravo"]), ["bravo"]);
        }

        #[test]
        fn one_that_started_the_session_a_card_then_found_is_not_sent_again() {
            let mut rig = Rig::new();
            let run = failed_once(&mut rig);
            let first = asker(&rig, &run);
            ask_with(&rig, &run, Some("from the card"));
            rig.worker.inner.on_resume_session(resumed_for(first));
            clean(&mut rig);
            idle_pass(&mut rig, 1);
            idle_pass(&mut rig, 2);
            assert_eq!(all_sent(&rig, &["try again"]), Vec::<String>::new());
        }

        #[test]
        fn one_that_found_a_session_a_card_started_is_forwarded() {
            let mut rig = Rig::new();
            resumable(&mut rig);
            tom(&rig, "alpha", FIRST);
            clean(&mut rig);
            rig.worker.inner.on_resume_session(resumed_for(None));
            clean(&mut rig);
            idle_pass(&mut rig, 1);
            idle_pass(&mut rig, 2);
            assert_eq!(all_sent(&rig, &["alpha"]), ["alpha"]);
        }

        #[test]
        fn a_first_prompt_sent_again_is_the_one_the_session_started_with() {
            let mut rig = Rig::new();
            let run = failed_once(&mut rig);
            let first = asker(&rig, &run);
            tom(&rig, "bravo", SECOND);
            clean(&mut rig);
            rig.worker.inner.on_resume_session(resumed_for(first));
            replacement_runs(&mut rig, 7, SessionState::Idle);
            clean(&mut rig);
            clean(&mut rig);
            let sent = sends_to(&rig, replacement());
            assert_eq!(
                sent.first(),
                Some(&(
                    crate::factory::messages::resume_first(Some("try again")),
                    Some(0)
                )),
                "{sent:?}"
            );
        }

        #[test]
        fn a_long_one_is_cleaned_and_says_where_it_was_cut() {
            let mut rig = Rig::new();
            resumable(&mut rig);
            let body = format!("start\u{1b}[31m\r\nnext{}", "x".repeat(30_000));
            tom(&rig, &body, FIRST);
            clean(&mut rig);
            resumes_on(&mut rig);
            let calls = resume_calls(&rig);
            let first = calls[0].body.clone().unwrap();
            assert!(!first.contains('\u{1b}'), "an escape reached the session");
            assert!(
                !first.contains('\r'),
                "a carriage return reached the session"
            );
            assert!(first.contains("\nnext"), "the line break was lost");
            assert!(
                first.contains("[The factory cut this text at 20000 characters."),
                "{}",
                &first[first.len() - 300..]
            );
            assert!(first.len() < 21_000, "{}", first.len());
        }

        mod a_cut_one {
            use super::*;

            fn says_where_to_read(body: &str, id: u64) {
                let command = format!(
                    "Read the full text with: gh api repos/{REPO}/issues/comments/{id} --jq .body]"
                );
                assert!(body.ends_with(&command), "{}", &body[body.len() - 200..]);
            }

            #[test]
            fn names_its_own_id_when_it_starts_the_session() {
                let mut rig = Rig::new();
                resumable(&mut rig);
                let id = tom(&rig, &"x".repeat(20_001), FIRST);
                clean(&mut rig);
                resumes_on(&mut rig);
                let calls = resume_calls(&rig);
                says_where_to_read(calls[0].body.as_deref().unwrap(), id);
            }

            #[test]
            fn names_its_own_id_when_it_is_read_again() {
                let mut rig = Rig::new();
                let run = resumable(&mut rig);
                let id = tom(&rig, &"x".repeat(20_001), FIRST);
                clean(&mut rig);
                rig.worker.inner.on_resume_session(Err(gone()));
                clean(&mut rig);
                assert_eq!(asker(&rig, &run), Some(id));
                tom(&rig, "bravo", SECOND);
                clean(&mut rig);
                rig.worker.inner.on_resume_session(resumed_for(Some(id)));
                replacement_runs(&mut rig, 7, SessionState::Idle);
                clean(&mut rig);
                clean(&mut rig);
                let sent = sends_to(&rig, replacement());
                says_where_to_read(sent[0].0.body.as_deref().unwrap(), id);
            }
        }
    }
}
