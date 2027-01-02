use super::*;

struct Watching {
    inner: Arc<crate::factory::pass::testing::Hub>,
    book: Arc<Book>,
    free_during_reads: Mutex<Vec<u32>>,
    found: Vec<crate::factory::github::Feedback>,
}

impl Watching {
    fn hub(&self) -> &crate::factory::pass::testing::Hub {
        &self.inner
    }
}

impl crate::factory::github::IssueHost for Watching {
    crate::factory::github::forward_tracker!(hub => ISSUES except activity_since);
    crate::factory::github::forward_tracker!(hub => retry_stuck);

    fn activity_since(
        &self,
        _: &str,
        _: IssueKey,
        _: &str,
        _: &[String],
    ) -> Result<crate::factory::github::Activity, TrackerError> {
        Ok(crate::factory::github::Activity {
            comments: Vec::new(),
            body_edit: None,
            dropped: Vec::new(),
        })
    }
}

impl crate::factory::github::CodeHost for Watching {
    crate::factory::github::forward_tracker!(hub => CODE except pr_feedback, mark_pr_ready, mark_pr_draft, pull_request);

    fn mark_pr_ready(&self, _: &str, _: u64) -> Result<(), TrackerError> {
        Ok(())
    }

    fn mark_pr_draft(&self, _: &str, _: u64) -> Result<(), TrackerError> {
        Ok(())
    }

    fn pull_request(
        &self,
        _: &str,
        number: u64,
    ) -> Result<Option<crate::factory::github::PullRequest>, TrackerError> {
        Ok(Some(crate::factory::github::PullRequest {
            number,
            is_draft: false,
            open: true,
            merged: false,
            head_ref: "fac/3-1".into(),
            cross_repository: false,
            base_ref: "main".into(),
            head_sha: SHA.into(),
            mergeable: crate::factory::github::Mergeable::Mergeable,
            merge_state: crate::factory::github::MergeState::Clean,
            created_at: "2026-10-29T05:50:00Z".into(),
        }))
    }

    fn pr_feedback(
        &self,
        _: &str,
        _: u64,
        _: &str,
        _: &str,
        _: &[String],
    ) -> Result<Vec<crate::factory::github::Feedback>, TrackerError> {
        let free = self.book.runs_free(1);
        self.free_during_reads.lock().unwrap().push(free);
        Ok(self.found.clone())
    }
}

impl Commenting for Watching {
    fn hide(&self, text: &str) -> String {
        text.to_owned()
    }
}

fn in_pr_open(rig: &Rig) -> RunId {
    let run = rig.run_in(3, 1, State::Building);
    let cause = Cause::new(CauseStep::Start, "test");
    let write = |event: Event| rig.ledger.write(&run, &event, &cause).unwrap();
    write(Event::SessionLaunched {
        thread_id: "t-1".into(),
        worktree: Some(WorkspaceId(uuid::Uuid::from_u128(0x44)).to_string()),
        branch: Some("fac/3-1".into()),
        model_instance: None,
        model: None,
        model_options: None,
        resumed_from: None,
        base: Some("main".into()),
        title: Some("Issue 3".into()),
    });
    write(Event::PrOpened {
        pr: 12,
        url: format!("https://github.com/{REPO}/pull/12"),
    });
    for step in ["build-session-ended", "build-archiving", "build-archived"] {
        write(Event::StepChanged { step: step.into() });
    }
    write(Event::StateChanged {
        from: State::Building,
        to: State::PrOpen,
    });
    rig.hub.issue(3, &["factory:pr-open"]);
    run
}

#[test]
fn a_read_that_finds_nothing_holds_no_slot_while_it_waits_on_github() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    in_pr_open(&rig);
    let book = Arc::new(Book::default());
    let watching = Arc::new(Watching {
        inner: rig.hub.clone(),
        book: book.clone(),
        free_during_reads: Mutex::new(Vec::new()),
        found: Vec::new(),
    });
    let world = World {
        director: "",
        credential: None,
        app_to_install: None,
        app_lacks_actions: false,
        project: &rig.project,
        lease: &rig.lease,
        guard: rig.guard.as_ref(),
        tracker: &*watching,
        worker: &rig.worker,
        view: &rig.view,
        ledger: &rig.ledger,
        store: &rig.store,
        me: me(),
        sending: &rig.sending,
        shared: &rig.shared,
        book: &book,
        clock: &*rig.clock,
        pool: &rig.pool,
        zone: &rig.zone,
    };
    let report = run(&world, &mut rig.memo);
    assert_eq!(report.failed, None, "{report:?}");
    let free = watching.free_during_reads.lock().unwrap().clone();
    assert!(!free.is_empty(), "the feedback was read: {report:?}");
    assert!(
        free.iter().all(|free| *free == 1),
        "the one slot was taken during a read that started no round: {free:?}"
    );
    assert_eq!(book.runs_free(1), 1);
}

fn review() -> crate::factory::github::Feedback {
    crate::factory::github::Feedback {
        id: "pr-comment:9".into(),
        author: "tom".into(),
        kind: crate::factory::github::FeedbackKind::PrComment,
        created_at: "2099-01-01T00:00:00Z".into(),
        body: "please rename it".into(),
        inline: Vec::new(),
        inline_unread: 0,
    }
}

fn pass_finding(
    rig: &mut Rig,
    book: &Arc<Book>,
    found: Vec<crate::factory::github::Feedback>,
) -> PassReport {
    let watching = Arc::new(Watching {
        inner: rig.hub.clone(),
        book: book.clone(),
        free_during_reads: Mutex::new(Vec::new()),
        found,
    });
    let world = World {
        director: "",
        credential: None,
        app_to_install: None,
        app_lacks_actions: false,
        project: &rig.project,
        lease: &rig.lease,
        guard: rig.guard.as_ref(),
        tracker: &*watching,
        worker: &rig.worker,
        view: &rig.view,
        ledger: &rig.ledger,
        store: &rig.store,
        me: me(),
        sending: &rig.sending,
        shared: &rig.shared,
        book,
        clock: &*rig.clock,
        pool: &rig.pool,
        zone: &rig.zone,
    };
    run(&world, &mut rig.memo)
}

fn builder_running_one(version: u64, session: Option<Record<Session>>) -> StoreView {
    let mut view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 1).at(version))
        .held(builder_machine(), builder_held());
    if let Some(session) = session {
        view = view.session(session);
    }
    view.build()
}

#[test]
fn a_feedback_round_holds_its_machine_until_a_sample_shows_its_session() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 3);
    rig.shared.limits.insert(builder_machine(), limits(2));
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    rig.view = builder_running_one(3, None);
    let run = in_pr_open(&rig);
    let book = Arc::new(Book::default());
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains("Decided")),
        "{report:?}"
    );
    let mut other = Rig::new();
    other.project.id = other_project();
    other.shared = rig.shared.clone();
    other.book = book.clone();
    other.view = builder_running_one(3, None);
    other.hub.ready(7);
    let theirs = other.pass();
    assert!(other.claimed_issues().is_empty(), "{theirs:?}");
    let reason = waiting_reason(&theirs, 7).unwrap_or_default();
    assert!(
        reason.starts_with("no machine can take it now")
            && reason.contains("builder: sessions 2 at limit 2"),
        "{reason}"
    );

    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x3f1));
    let session = SessionId(uuid::Uuid::from_u128(0x3f2));
    rig.ledger
        .write(
            &run,
            &Event::SessionLaunched {
                thread_id: session.to_string(),
                worktree: Some(workspace.to_string()),
                branch: Some("fac/3-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: Some("Issue 3".into()),
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    pass_finding(&mut rig, &book, Vec::new());
    other.view = builder_running_one(
        6,
        Some(
            session_record(
                builder_machine(),
                session,
                workspace,
                SessionState::Finished,
            )
            .at(4),
        ),
    );
    let theirs = other.pass();
    assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
}

fn round_beside_another(book: &Arc<Book>) -> (Rig, Rig, RunId) {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 3);
    rig.shared.limits.insert(builder_machine(), limits(2));
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    rig.view = builder_running_one(3, None);
    let run = in_pr_open(&rig);
    let mut other = Rig::new();
    other.project.id = other_project();
    other.shared = rig.shared.clone();
    other.book = book.clone();
    other.view = builder_running_one(3, None);
    other.hub.ready(7);
    (rig, other, run)
}

fn fail_writes_of_3_holding(rig: &Rig, text: &str) {
    let conn = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
    conn.execute_batch(&format!(
        "CREATE TRIGGER fail_3 BEFORE INSERT ON factory_records \
                 WHEN NEW.kind = 'run_event' AND NEW.id LIKE 'rawphp__softfac__3__%' \
                 AND NEW.record LIKE '%{text}%' \
                 BEGIN SELECT RAISE(ABORT, 'the write failed'); END;"
    ))
    .unwrap();
}

struct LostOncePicked {
    book: Arc<Book>,
}

impl Guard for LostOncePicked {
    fn check(&self) -> Result<u64, LeaseLost> {
        if self
            .book
            .lock()
            .holds
            .get(&project_id())
            .is_some_and(|holds| !holds.is_empty())
        {
            Err(LeaseLost {
                reason: "the test's guard lost the lease once a machine was picked".into(),
            })
        } else {
            Ok(1)
        }
    }
}

#[test]
fn a_round_whose_step_fails_before_it_records_its_machine_holds_nothing() {
    let book = Arc::new(Book::default());
    let (mut rig, mut other, run) = round_beside_another(&book);
    fail_writes_of_3_holding(&rig, "feedback-machine ");
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.starts_with("error: ")),
        "{report:?}"
    );
    assert!(
        !rig.ledger.read(&run).unwrap().iter().any(|event| {
            event.data["step"]
                .as_str()
                .is_some_and(|step| step.starts_with("feedback-machine "))
        }),
        "the round recorded no machine"
    );
    let theirs = other.pass();
    assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_round_whose_pass_loses_the_lease_before_it_records_its_machine_holds_nothing() {
    let book = Arc::new(Book::default());
    let (mut rig, mut other, _) = round_beside_another(&book);
    rig.guard = Box::new(LostOncePicked { book: book.clone() });
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert!(report.lease_lost, "{report:?}");
    let theirs = other.pass();
    assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_round_placed_before_a_restart_holds_its_machine_once_the_book_is_seeded() {
    let book = Arc::new(Book::default());
    let (mut rig, _, _) = round_beside_another(&book);
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert_eq!(report.failed, None, "{report:?}");
    let restarted = Arc::new(Book::default());
    seed(&restarted, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
    let (_, mut other, _) = round_beside_another(&restarted);
    let theirs = other.pass();
    assert!(other.claimed_issues().is_empty(), "{theirs:?}");
    let reason = waiting_reason(&theirs, 7).unwrap_or_default();
    assert!(
        reason.starts_with("no machine can take it now")
            && reason.contains("builder: sessions 2 at limit 2"),
        "{reason}"
    );
}

#[test]
fn a_round_whose_run_stops_stuck_after_it_recorded_its_machine_holds_it_no_more() {
    let book = Arc::new(Book::default());
    let (mut rig, mut other, run) = round_beside_another(&book);
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert!(
        report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains("Decided")),
        "{report:?}"
    );
    rig.ledger
        .write(
            &run,
            &Event::StateChanged {
                from: State::PrOpen,
                to: State::Stuck,
            },
            &Cause::new(CauseStep::Forward, "test"),
        )
        .unwrap();
    pass_finding(&mut rig, &book, Vec::new());
    let theirs = other.pass();
    assert_eq!(other.claimed_issues(), vec![7], "{theirs:?}");
    let restarted = Arc::new(Book::default());
    seed(&restarted, &rig.ledger, project_id(), REPO, LOGIN).unwrap();
    let (_, mut after, _) = round_beside_another(&restarted);
    let theirs = after.pass();
    assert_eq!(after.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_check_that_a_round_could_start_holds_no_machine() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 2);
    rig.shared.limits.insert(builder_machine(), limits(2));
    rig.view = builder_running_one(3, None);
    let run = in_pr_open(&rig);
    let book = Arc::new(Book::default());
    let other = book.ticket(other_project());
    assert!(book.begin(
        other,
        Held {
            runs: 2,
            gates: 0,
            ..Held::default()
        },
    ));
    rig.hub.ready(7);
    pass_finding(&mut rig, &book, vec![review()]);
    assert_eq!(rig.status().feedback_waiting.len(), 1);
    assert!(rig.claimed_issues().is_empty());
    book.finish(other, Held::default());
    let report = pass_finding(&mut rig, &book, Vec::new());
    assert!(
        !report
            .runs
            .iter()
            .any(|(r, said)| *r == run && said.contains("Decided")),
        "{report:?}"
    );
    assert_eq!(rig.claimed_issues(), vec![7], "{report:?}");
}

#[test]
fn feedback_that_is_found_with_a_slot_free_starts_its_round_and_the_run_holds_the_slot() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = in_pr_open(&rig);
    let book = Arc::new(Book::default());
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert_eq!(report.failed, None, "{report:?}");
    let said = report
        .runs
        .iter()
        .filter(|(r, _)| *r == run)
        .map(|(_, said)| said.clone())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(said.contains("Decided"), "{said}");
    assert_eq!(book.runs_free(1), 0, "the round holds the one slot");
}

#[test]
fn feedback_that_is_found_with_no_slot_free_waits_and_takes_nothing() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    in_pr_open(&rig);
    let book = Arc::new(Book::default());
    let other = book.ticket(other_project());
    assert!(book.begin(
        other,
        Held {
            runs: 1,
            gates: 0,
            ..Held::default()
        },
    ));
    let report = pass_finding(&mut rig, &book, vec![review()]);
    assert_eq!(report.failed, None, "{report:?}");
    let waiting = &rig.status().feedback_waiting;
    assert_eq!(waiting.len(), 1, "{report:?}");
    assert_eq!(waiting[0].reason, NO_SLOT);
    assert_eq!(
        book.runs_free(1),
        0,
        "only the other project's slot is held"
    );
}
