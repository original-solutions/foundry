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
