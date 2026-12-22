#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use foundry_proto::ids::ProjectId;

    use super::*;

    const RUN: &str = "9-1-a1";
    const BASE_NOTES: &str = "Base notes: keep the widget small.\n";
    const HEAD_NOTES: &str = "Head notes: the branch rewrote these.\n";
    const SECRET: &str = "https://bot:pw0123@github.com/a/b";

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    struct Repo {
        dir: tempfile::TempDir,
        path: PathBuf,
        base: String,
        head: String,
    }

    impl Repo {
        fn copies(&self) -> PathBuf {
            self.dir.path().join("councils").join("ws")
        }
    }

    fn repo_with(notes: Option<&str>) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tree");
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        std::fs::write(path.join("a.rs"), "fn a() {}\n").unwrap();
        if let Some(notes) = notes {
            std::fs::create_dir(path.join(".dw")).unwrap();
            std::fs::write(path.join(NOTES), notes).unwrap();
        }
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "base"]);
        let base = git(&path, &["rev-parse", "HEAD"]);
        std::fs::write(path.join("a.rs"), "fn a() { b() }\nfn b() {}\n").unwrap();
        std::fs::create_dir_all(path.join(".dw")).unwrap();
        std::fs::write(path.join(NOTES), HEAD_NOTES).unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "head"]);
        let head = git(&path, &["rev-parse", "HEAD"]);
        git(&path, &["checkout", "-q", "--detach", &head]);
        std::fs::create_dir(path.join(".factory")).unwrap();
        Repo {
            dir,
            path,
            base,
            head,
        }
    }

    fn repo() -> Repo {
        repo_with(Some(BASE_NOTES))
    }

    fn start(repo: &Repo) -> CouncilReviewStart {
        CouncilReviewStart {
            project: ProjectId(uuid::Uuid::from_u128(5)),
            repo: "rawphp/softfac".to_owned(),
            pull_request: 12,
            run: RUN.to_owned(),
            review: 1,
            base: repo.base.clone(),
            head: repo.head.clone(),
            issue_body: "Make the widget turn.".to_owned(),
            title: "feat: the widget turns".to_owned(),
            pull_request_body: "Closes #9".to_owned(),
            findings: Vec::new(),
            next_free: 1,
            seats: CouncilLens::ALL
                .into_iter()
                .map(|lens| CouncilSeatStart {
                    lens,
                    model: format!("model-{}", lens.as_str()),
                    effort: "high".to_owned(),
                })
                .collect(),
        }
    }

    fn yes() -> String {
        "I read the diff.\nCOUNCIL-READY: yes\nWIN: high\nRISK: low".to_owned()
    }

    fn no_with(finding: &str) -> String {
        format!("It misses a case.\nCOUNCIL-READY: no\nWIN: medium\nRISK: medium\n{finding}")
    }

    #[derive(Clone, Default)]
    struct Script {
        one: Option<String>,
        two: Option<String>,
        gone: Option<u64>,
        refused_reads: u32,
        start: Option<Refused>,
        busy_sends: u32,
        writes: bool,
    }

    fn answers(one: String, two: Option<String>) -> Script {
        Script {
            one: Some(one),
            two,
            ..Script::default()
        }
    }

    #[derive(Default)]
    struct Seen {
        started: Vec<(SessionId, CouncilStart, Message)>,
        sent: Vec<(SessionId, Message)>,
        ended: Vec<SessionId>,
        busy: HashMap<SessionId, u32>,
    }

    struct Inner {
        worktree: PathBuf,
        copies: PathBuf,
        facts_limit: usize,
        scripts: Vec<Script>,
        seen: Mutex<Seen>,
    }

    #[derive(Clone)]
    struct Scripted(Arc<Inner>);

    impl Scripted {
        fn new(repo: &Repo, scripts: Vec<Script>) -> Scripted {
            Scripted::limited(repo, scripts, FACTS_LIMIT)
        }

        fn limited(repo: &Repo, scripts: Vec<Script>, facts_limit: usize) -> Scripted {
            Scripted(Arc::new(Inner {
                worktree: repo.path.clone(),
                copies: repo.copies(),
                facts_limit,
                scripts,
                seen: Mutex::default(),
            }))
        }

        fn script(&self, session: SessionId) -> Script {
            let seen = lock(&self.0.seen);
            let at = seen
                .started
                .iter()
                .position(|(id, _, _)| *id == session)
                .unwrap();
            self.0.scripts.get(at).cloned().unwrap_or_default()
        }

        fn started(&self) -> Vec<(SessionId, CouncilStart, Message)> {
            lock(&self.0.seen).started.clone()
        }

        fn sent(&self) -> Vec<(SessionId, Message)> {
            lock(&self.0.seen).sent.clone()
        }

        fn ended(&self) -> Vec<SessionId> {
            lock(&self.0.seen).ended.clone()
        }
    }

    impl CouncilHost for Scripted {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            files: Files,
        ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
            let inner = self.0.clone();
            Box::pin(async move {
                match prepare_in(&inner.copies, &inner.worktree, &files, inner.facts_limit).await {
                    Ok(prepared) => Ok((inner.worktree.clone(), prepared)),
                    Err(why) => Err(Unprepared {
                        worktree: Some(inner.worktree.clone()),
                        why,
                    }),
                }
            })
        }

        fn start(
            &self,
            _workspace: WorkspaceId,
            start: CouncilStart,
            first: Message,
        ) -> BoxFuture<'static, Result<SessionId, Refused>> {
            let inner = self.0.clone();
            Box::pin(async move {
                let mut seen = lock(&inner.seen);
                let at = seen.started.len();
                if let Some(refused) = inner.scripts.get(at).and_then(|s| s.start.clone()) {
                    return Err(refused);
                }
                let session = SessionId::random();
                seen.started.push((session, start, first));
                Ok(session)
            })
        }

        fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Look> {
            let script = self.script(session);
            let sent = self.sent().iter().any(|(id, _)| *id == session);
            let worktree = self.0.worktree.clone();
            Box::pin(async move {
                if script.writes {
                    std::fs::write(worktree.join("written.rs"), "fn w() {}\n").unwrap();
                }
                if script.gone == Some(turn) {
                    return Look::Gone;
                }
                let answer = match turn {
                    1 => script.one,
                    _ if sent => script.two,
                    _ => None,
                };
                answer.map_or(Look::Running, Look::Ended)
            })
        }

        fn send(
            &self,
            session: SessionId,
            message: Message,
        ) -> BoxFuture<'static, Result<(), Unsent>> {
            let script = self.script(session);
            let inner = self.0.clone();
            Box::pin(async move {
                let mut seen = lock(&inner.seen);
                let busy = seen.busy.entry(session).or_default();
                if *busy < script.busy_sends {
                    *busy += 1;
                    return Err(Unsent::Busy);
                }
                if script.gone == Some(2) {
                    return Err(Unsent::Gone);
                }
                seen.sent.push((session, message));
                Ok(())
            })
        }

        fn reads_refused(&self, session: SessionId) -> u32 {
            self.script(session).refused_reads
        }

        fn end(&self, session: SessionId) -> BoxFuture<'static, ()> {
            let inner = self.0.clone();
            Box::pin(async move {
                lock(&inner.seen).ended.push(session);
            })
        }
    }

    const QUICK: Duration = Duration::from_millis(10);

    fn job(host: &Scripted, start: CouncilReviewStart, turn: Duration, cap: Duration) -> Job {
        Job {
            workspace: WorkspaceId(uuid::Uuid::from_u128(7)),
            start,
            host: Arc::new(host.clone()),
            remembered: Arc::default(),
            look_every: QUICK,
            turn_limit: turn,
            cap,
        }
    }

    async fn review(host: &Scripted, repo: &Repo) -> (bool, CouncilReviewRead) {
        review_of(
            host,
            repo,
            start(repo),
            Duration::from_secs(5),
            Duration::from_secs(20),
        )
        .await
    }

    async fn review_of(
        host: &Scripted,
        repo: &Repo,
        start: CouncilReviewStart,
        turn: Duration,
        cap: Duration,
    ) -> (bool, CouncilReviewRead) {
        let kept = job(host, start, turn, cap)
            .run(Arc::new(AtomicBool::new(false)))
            .await;
        (kept, written(repo))
    }

    fn written(repo: &Repo) -> CouncilReviewRead {
        let text = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some(format!("head {}", repo.head).as_str()));
        assert_eq!(lines.next(), Some(format!("run {RUN}").as_str()));
        read_result(&text, &repo.head).unwrap()
    }

    fn could_not_run(read: &CouncilReviewRead) -> (CouncilNoRun, String, Option<u64>) {
        match read {
            CouncilReviewRead::CouldNotRun { kind, reason, turn } => (*kind, reason.clone(), *turn),
            other => panic!("not a could-not-run: {other:?}"),
        }
    }

    fn done(read: CouncilReviewRead) -> CouncilDone {
        match read {
            CouncilReviewRead::Done(done) => done,
            other => panic!("not done: {other:?}"),
        }
    }

    fn ids(sessions: &[SessionId]) -> HashSet<SessionId> {
        sessions.iter().copied().collect()
    }

    fn all_started_are_ended(host: &Scripted) {
        let started: Vec<SessionId> = host.started().iter().map(|(id, _, _)| *id).collect();
        assert_eq!(ids(&host.ended()), ids(&started));
        assert_eq!(host.ended().len(), started.len());
    }

    fn hex_decode(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    mod turns {
        use super::*;

        #[tokio::test]
        async fn three_ready_seats_are_a_clean_pass_with_one_turn_and_every_seat_ended() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let (kept, read) = review(&host, &repo).await;

            assert!(kept);
            let done = done(read);
            assert!(done.clean_pass);
            assert_eq!(done.next_free, 1);
            assert_eq!(done.seats.len(), 3);
            for (seat, lens) in done.seats.iter().zip(CouncilLens::ALL) {
                assert_eq!(seat.lens, lens);
                assert_eq!(seat.model, format!("model-{}", lens.as_str()));
                assert_eq!(seat.effort, "high");
                assert_eq!(seat.turn_one, yes());
                assert_eq!(seat.turn_two, None);
                assert_eq!(seat.verdicts.len(), 1);
                assert!(seat.verdicts[0].ready);
                assert_eq!(seat.verdicts[0].win, "high");
                assert_eq!(seat.verdicts[0].risk, "low");
            }
            assert!(host.sent().is_empty());
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn the_seats_start_in_lens_order_each_with_the_seat_line_and_its_brief() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            review(&host, &repo).await;

            let started = host.started();
            assert_eq!(started.len(), 3);
            for ((_, start, first), lens) in started.iter().zip(CouncilLens::ALL) {
                assert_eq!(start.lens, lens);
                assert_eq!(start.model, format!("model-{}", lens.as_str()));
                assert_eq!(start.effort, "high");
                assert_eq!(start.project, ProjectId(uuid::Uuid::from_u128(5)));
                assert_eq!(
                    *first,
                    Message::new(council::SEAT_LINE.to_owned(), council::brief(lens))
                );
            }
        }

        #[tokio::test]
        async fn a_seat_that_is_not_ready_sends_every_seat_the_follow_up_and_numbers_both_turns() {
            let repo = repo();
            let one = no_with("FINDING: new | a.rs:1 | b is never tested");
            let two_named = no_with(
                "FINDING: c1 | a.rs:1 | b is never tested\nFINDING: new | - | the name is vague",
            );
            let host = Scripted::new(
                &repo,
                vec![
                    answers(one.clone(), Some(two_named.clone())),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let done = done(read);
            assert!(!done.clean_pass);
            assert_eq!(done.next_free, 3);
            let first = &done.seats[0];
            assert_eq!(first.turn_one, one);
            assert_eq!(first.turn_two.as_deref(), Some(two_named.as_str()));
            assert_eq!(first.verdicts.len(), 2);
            assert_eq!(first.verdicts[0].findings[0].id, "c1");
            assert_eq!(
                first.verdicts[0].findings[0].site,
                Some(CouncilSite {
                    path: "a.rs".to_owned(),
                    line: 1
                })
            );
            assert_eq!(first.verdicts[1].findings[0].id, "c1");
            assert_eq!(first.verdicts[1].findings[1].id, "c2");
            assert_eq!(first.verdicts[1].findings[1].site, None);
            let sent = host.sent();
            assert_eq!(sent.len(), 3);
            let started: Vec<SessionId> = host.started().iter().map(|(id, _, _)| *id).collect();
            assert_eq!(sent.iter().map(|(id, _)| *id).collect::<Vec<_>>(), started);
            let blocks: Vec<String> = ["COUNCIL-READY: no\nWIN: medium\nRISK: medium\nFINDING: c1 | a.rs:1 | b is never tested", "COUNCIL-READY: yes\nWIN: high\nRISK: low", "COUNCIL-READY: yes\nWIN: high\nRISK: low"]
                .map(str::to_owned)
                .to_vec();
            for (_, message) in &sent {
                assert_eq!(
                    *message,
                    Message::new(
                        council::FOLLOW_UP_LINE.to_owned(),
                        council::follow_up(&blocks)
                    )
                );
            }
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_busy_seat_is_sent_its_follow_up_again_until_it_is_idle() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    Script {
                        busy_sends: 2,
                        ..answers(no_with("FINDING: new | - | x"), Some(yes()))
                    },
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            assert!(!done(read).clean_pass);
            assert_eq!(host.sent().len(), 3);
        }

        #[tokio::test]
        async fn an_open_finding_keeps_its_id_and_new_ids_start_at_next_free() {
            let repo = repo();
            let mut start = start(&repo);
            start.next_free = 5;
            start.findings = vec![
                CouncilFindingHeld {
                    id: "c2".to_owned(),
                    site: None,
                    text: "the retry reads twice".to_owned(),
                    state: CouncilFindingState::Open,
                },
                CouncilFindingHeld {
                    id: "c3".to_owned(),
                    site: None,
                    text: "settled one".to_owned(),
                    state: CouncilFindingState::Settled,
                },
            ];
            let open_yes = || format!("{}\nSTILL-OPEN: none", yes());
            let one = no_with(
                "FINDING: c2 | - | still reads twice\nFINDING: new | - | another\nSTILL-OPEN: c2",
            );
            let host = Scripted::new(
                &repo,
                vec![
                    answers(one, Some(open_yes())),
                    answers(open_yes(), Some(open_yes())),
                    answers(open_yes(), Some(open_yes())),
                ],
            );

            let (_, read) = review_of(
                &host,
                &repo,
                start,
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .await;

            let done = done(read);
            assert_eq!(done.next_free, 6);
            let findings = &done.seats[0].verdicts[0].findings;
            assert_eq!(findings[0].id, "c2");
            assert_eq!(findings[1].id, "c5");
            assert_eq!(
                done.seats[0].verdicts[0].still_open,
                Some(vec!["c2".to_owned()])
            );
        }

        #[tokio::test]
        async fn every_text_of_the_answer_has_its_secrets_hidden() {
            let repo = repo();
            let one = format!(
                "See {SECRET}\n{}",
                no_with(&format!("FINDING: new | - | leaks {SECRET}"))
            );
            let host = Scripted::new(
                &repo,
                vec![
                    answers(one, Some(format!("again {SECRET}\n{}", yes()))),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let file = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
            assert!(!file.contains("pw0123"), "{file}");
            assert!(!format!("{read:?}").contains("pw0123"));
            for (_, message) in host.sent() {
                assert!(!format!("{message:?}").contains("pw0123"));
            }
        }
    }

    mod could_not_run {
        use super::*;

        #[tokio::test]
        async fn a_seat_with_no_verdict_block_is_no_verdict_and_every_seat_is_ended() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    answers("I looked and I like it.".to_owned(), None),
                    answers(yes(), None),
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(kept);
            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::NoVerdict);
            assert_eq!(turn, Some(1));
            assert!(reason.contains("seat 2"), "{reason}");
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_turn_two_answer_with_no_block_is_no_verdict_on_turn_two() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(no_with("FINDING: new | - | x"), Some("done".to_owned())),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::NoVerdict);
            assert_eq!(turn, Some(2));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_does_not_answer_turn_one_in_time_is_timed_out_on_turn_one() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    Script::default(),
                    answers(yes(), None),
                ],
            );

            let (_, read) = review_of(
                &host,
                &repo,
                start(&repo),
                Duration::from_millis(200),
                Duration::from_secs(20),
            )
            .await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::TimedOut);
            assert_eq!(turn, Some(1));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_does_not_answer_turn_two_in_time_is_timed_out_on_turn_two() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(no_with("FINDING: new | - | x"), None),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review_of(
                &host,
                &repo,
                start(&repo),
                Duration::from_millis(200),
                Duration::from_secs(20),
            )
            .await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::TimedOut);
            assert_eq!(turn, Some(2));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn the_cap_ends_a_review_whose_turns_have_time_left() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);

            let begun = std::time::Instant::now();
            let (_, read) = review_of(
                &host,
                &repo,
                start(&repo),
                Duration::from_secs(60),
                Duration::from_millis(200),
            )
            .await;

            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::TimedOut);
            assert_eq!(reason, CAP);
            assert_eq!(turn, None);
            assert!(begun.elapsed() < Duration::from_secs(30));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_whose_read_was_refused_is_read_refused() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    answers(yes(), None),
                    Script {
                        refused_reads: 1,
                        ..answers(yes(), None)
                    },
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::ReadRefused);
            assert_eq!(turn, Some(1));
            assert!(reason.contains("seat 3"), "{reason}");
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_ends_before_its_answer_is_ended() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    Script {
                        gone: Some(1),
                        ..Script::default()
                    },
                    answers(yes(), None),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Ended);
            assert_eq!(turn, Some(1));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_gone_when_turn_two_is_sent_is_ended_on_turn_two() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(no_with("FINDING: new | - | x"), Some(yes())),
                    Script {
                        gone: Some(2),
                        ..answers(yes(), None)
                    },
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Ended);
            assert_eq!(turn, Some(2));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_changes_the_worktree_is_wrote() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    Script {
                        writes: true,
                        ..answers(yes(), None)
                    },
                    answers(yes(), None),
                    answers(yes(), None),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Wrote);
            assert_eq!(turn, Some(1));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_refused_for_its_account_waits_and_ends_the_seats_already_started() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    Script {
                        start: Some(Refused::Account("the account is at its limit".to_owned())),
                        ..Script::default()
                    },
                    answers(yes(), None),
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(!kept);
            assert_eq!(
                read,
                CouncilReviewRead::Waits {
                    reason: "the account is at its limit".to_owned()
                }
            );
            assert_eq!(host.started().len(), 1);
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_does_not_start_is_start_failed() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    answers(yes(), None),
                    Script {
                        start: Some(Refused::Other("no room".to_owned())),
                        ..Script::default()
                    },
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(kept);
            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::StartFailed);
            assert!(
                reason.contains("intent") && reason.contains("no room"),
                "{reason}"
            );
            assert_eq!(turn, None);
            assert_eq!(host.started().len(), 2);
            all_started_are_ended(&host);
        }
    }

    mod copy {
        use super::*;

        fn files(repo: &Repo) -> Files {
            Files::of(&start(repo))
        }

        async fn prepared(repo: &Repo) -> Result<Prepared, String> {
            prepare_in(&repo.copies(), &repo.path, &files(repo), FACTS_LIMIT).await
        }

        #[tokio::test]
        async fn the_patch_is_the_three_dot_diff_and_the_body_carries_the_base_notes() {
            let repo = repo();

            let prepared = prepared(&repo).await.unwrap();

            assert!(matches!(prepared, Prepared::Ready { facts: Ok(_) }));
            let patch = std::fs::read_to_string(repo.path.join(COUNCIL_PATCH_PATH)).unwrap();
            let range = format!("{}...{}", repo.base, repo.head);
            assert_eq!(
                patch,
                format!(
                    "{}\n",
                    git(
                        &repo.path,
                        &[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            &range
                        ]
                    )
                )
            );
            let body = std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap();
            assert!(
                body.contains("Base notes: keep the widget small."),
                "{body}"
            );
            assert!(!body.contains("Head notes"), "{body}");
            assert!(body.contains("Make the widget turn."));
        }

        #[tokio::test]
        async fn a_base_with_no_notes_gives_a_body_without_them() {
            let repo = repo_with(None);

            prepared(&repo).await.unwrap();

            let body = std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap();
            assert!(!body.contains("Head notes"), "{body}");
            assert_eq!(
                body,
                council::council_body(&BodyParts {
                    issue_body: "Make the widget turn.",
                    title: "feat: the widget turns",
                    pull_request_body: "Closes #9",
                    notes: None,
                    findings: &[],
                })
            );
        }

        #[tokio::test]
        async fn long_notes_are_cut() {
            let long = "n".repeat(council::NOTES_LIMIT + 100);
            let repo = repo_with(Some(&long));

            prepared(&repo).await.unwrap();

            let body = std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap();
            assert_eq!(
                body,
                council::council_body(&BodyParts {
                    issue_body: "Make the widget turn.",
                    title: "feat: the widget turns",
                    pull_request_body: "Closes #9",
                    notes: Some(council::cut_notes(&long)),
                    findings: &[],
                })
            );
        }

        #[tokio::test]
        async fn the_diff_facts_are_the_lowercase_hex_of_the_raw_numstat_diff() {
            let repo = repo();

            let Prepared::Ready { facts } = prepared(&repo).await.unwrap() else {
                panic!("held");
            };

            let hex = facts.unwrap();
            assert!(
                hex.chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
            );
            let range = format!("{}...{}", repo.base, repo.head);
            let out = std::process::Command::new("git")
                .args([
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--raw",
                    "--numstat",
                    "-M",
                    "-z",
                    &range,
                ])
                .current_dir(&repo.path)
                .output()
                .unwrap();
            assert_eq!(hex_decode(&hex), out.stdout);
        }

        #[tokio::test]
        async fn diff_facts_over_the_limit_are_none_with_a_reason_and_the_review_still_runs() {
            let repo = repo();
            let host = Scripted::limited(&repo, vec![answers(yes(), None); 3], 8);

            let (_, read) = review(&host, &repo).await;

            let done = done(read);
            assert_eq!(done.diff_facts, None);
            assert!(
                done.diff_facts_failed.contains("KiB"),
                "{}",
                done.diff_facts_failed
            );
        }

        #[tokio::test]
        async fn the_copy_is_always_removed_and_a_leftover_is_swept_first() {
            let repo = repo();
            let leftover = repo.copies().join("old");
            std::fs::create_dir_all(&leftover).unwrap();
            std::fs::write(leftover.join("f"), "x").unwrap();

            prepared(&repo).await.unwrap();

            assert!(!leftover.exists());
            assert_eq!(std::fs::read_dir(repo.copies()).unwrap().count(), 0);
            let mut bad = files(&repo);
            bad.base = "1111111111111111111111111111111111111111".to_owned();
            assert!(
                prepare_in(&repo.copies(), &repo.path, &bad, FACTS_LIMIT)
                    .await
                    .is_err()
            );
            assert_eq!(std::fs::read_dir(repo.copies()).unwrap().count(), 0);
        }

        #[test]
        fn the_sweep_removes_every_leftover_copy() {
            let dir = tempfile::tempdir().unwrap();
            let copies = dir.path().join(COUNCILS);
            std::fs::create_dir_all(copies.join("ws").join("old")).unwrap();

            sweep(&copies);
            sweep(&copies);

            assert!(!copies.exists());
        }

        #[tokio::test]
        async fn a_base_and_head_with_no_merge_base_could_not_run() {
            let repo = repo();
            git(&repo.path, &["checkout", "-q", "--orphan", "lone"]);
            git(&repo.path, &["commit", "-q", "-m", "lone"]);
            let lone = git(&repo.path, &["rev-parse", "HEAD"]);
            git(&repo.path, &["checkout", "-q", "--detach", &repo.head]);
            let mut files = files(&repo);
            files.base = lone;

            let failed = prepare_in(&repo.copies(), &repo.path, &files, FACTS_LIMIT).await;

            assert_eq!(
                failed,
                Err("the base and the head have no merge base".to_owned())
            );
        }

        #[tokio::test]
        async fn a_shallow_worktree_gives_an_incomplete_copy_that_could_not_run() {
            let repo = repo();
            std::fs::write(repo.path.join("a.rs"), "fn a() { c() }\n").unwrap();
            git(&repo.path, &["commit", "-q", "-am", "base two"]);
            let base = git(&repo.path, &["rev-parse", "HEAD"]);
            std::fs::write(repo.path.join("a.rs"), "fn a() { d() }\n").unwrap();
            git(&repo.path, &["commit", "-q", "-am", "head two"]);
            let head = git(&repo.path, &["rev-parse", "HEAD"]);
            git(&repo.path, &["branch", "-f", "main", &head]);
            let source = format!("file://{}", repo.path.display());
            git(
                repo.dir.path(),
                &[
                    "clone", "-q", "--depth", "2", "--branch", "main", &source, "shallow",
                ],
            );
            let shallow = repo.dir.path().join("shallow");
            assert_eq!(
                git(&shallow, &["rev-parse", "--is-shallow-repository"]),
                "true"
            );
            std::fs::create_dir_all(shallow.join(".factory")).unwrap();
            let mut files = files(&repo);
            files.base = base;
            files.head = head;

            let failed = prepare_in(&repo.copies(), &shallow, &files, FACTS_LIMIT).await;

            let why = failed.unwrap_err();
            assert!(
                why == "the copy is shallow" || why == "the base and the head have no merge base",
                "{why}"
            );
            assert!(!shallow.join(COUNCIL_PATCH_PATH).exists());
            assert_eq!(std::fs::read_dir(repo.copies()).unwrap().count(), 0);
        }

        #[tokio::test]
        async fn a_failed_fetch_could_not_run_and_reads_unprepared() {
            let repo = repo();
            let mut start = start(&repo);
            start.base = "2222222222222222222222222222222222222222".to_owned();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let (kept, read) = review_of(
                &host,
                &repo,
                start,
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .await;

            assert!(kept);
            let (kind, reason, _) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Unprepared);
            assert!(reason.contains("fetch"), "{reason}");
            assert!(host.started().is_empty());
        }

        #[tokio::test]
        async fn a_symlinked_target_is_refused_and_nothing_is_removed() {
            let repo = repo();
            let elsewhere = repo.dir.path().join("elsewhere.txt");
            std::fs::write(&elsewhere, "keep me").unwrap();
            std::os::unix::fs::symlink(&elsewhere, repo.path.join(COUNCIL_PATCH_PATH)).unwrap();
            std::fs::write(repo.path.join(RESULT_PATH), "old").unwrap();

            let failed = prepared(&repo).await;

            assert_eq!(failed, Err(format!("{COUNCIL_PATCH_PATH} is a symlink")));
            assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep me");
            assert!(
                std::fs::symlink_metadata(repo.path.join(COUNCIL_PATCH_PATH))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap(),
                "old"
            );
            assert!(!repo.path.join(COUNCIL_BODY_PATH).exists());
        }

        #[tokio::test]
        async fn a_factory_folder_that_is_a_symlink_is_refused_and_nothing_is_written_through_it() {
            let repo = repo();
            let outside = repo.dir.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            std::fs::remove_dir(repo.path.join(".factory")).unwrap();
            std::os::unix::fs::symlink(&outside, repo.path.join(".factory")).unwrap();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let failed = prepared(&repo).await;
            let kept = job(
                &host,
                start(&repo),
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .run(Arc::new(AtomicBool::new(false)))
            .await;

            assert!(failed.is_err());
            assert!(kept);
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
            assert!(host.started().is_empty());
        }

        #[tokio::test]
        async fn a_done_result_for_the_run_and_head_is_held_and_starts_nothing() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);
            review(&host, &repo).await;
            let before = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
            let again = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let (kept, _) = review(&again, &repo).await;

            assert!(kept);
            assert!(again.started().is_empty());
            assert_eq!(
                std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap(),
                before
            );
        }

        #[test]
        fn the_fetch_takes_local_remotes_only_with_no_lazy_fetch_no_grafts_and_no_token() {
            let command = fetch_command(Path::new("/copy"), Path::new("/tree"), "b", "h");

            assert_eq!(
                crate::git_auth::allowed_protocols(&command).map(|(_, value)| value),
                Some("file".to_owned())
            );
            let envs: HashMap<String, Option<String>> = command
                .get_envs()
                .map(|(key, value)| {
                    (
                        key.to_string_lossy().into_owned(),
                        value.map(|value| value.to_string_lossy().into_owned()),
                    )
                })
                .collect();
            assert_eq!(envs["GIT_NO_LAZY_FETCH"].as_deref(), Some("1"));
            assert_eq!(envs["GIT_GRAFT_FILE"].as_deref(), Some(NO_GRAFTS));
            for token in ["GITHUB_TOKEN", "GH_TOKEN", "FOUNDRY_GIT_TOKEN"] {
                assert!(envs.get(token).is_none_or(Option::is_none), "{token}");
            }
            let args: Vec<String> = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let fetch = args.iter().position(|arg| arg == "fetch").unwrap();
            assert_eq!(
                args[fetch..],
                ["fetch", "--no-tags", "--quiet", "/tree", "b", "h"]
            );
        }

        #[test]
        fn a_result_for_another_head_or_with_no_run_line_is_not_read() {
            let head = "0123456789abcdef0123456789abcdef01234567";
            let json = serde_json::to_string(&CouncilReviewRead::Lost).unwrap();

            assert_eq!(
                read_result(&format!("head {head}\nrun {RUN}\n{json}\n"), head),
                Some(CouncilReviewRead::Lost)
            );
            assert_eq!(
                read_result(
                    &format!("head {head}\nrun {RUN}\n{json}\n"),
                    &"f".repeat(40)
                ),
                None
            );
            assert_eq!(read_result(&format!("head {head}\n{json}\n"), head), None);
        }
    }

    mod councils {
        use super::*;

        async fn until(what: &str, check: impl Fn() -> bool) {
            let begun = std::time::Instant::now();
            while !check() {
                assert!(begun.elapsed() < Duration::from_secs(30), "{what}");
                tokio::time::sleep(QUICK).await;
            }
        }

        fn councils(host: &Scripted) -> Councils {
            Councils::new(Arc::new(host.clone())).with_limits(
                QUICK,
                Duration::from_secs(60),
                Duration::from_secs(120),
            )
        }

        #[tokio::test]
        async fn stopping_a_review_ends_only_its_seats_and_forgets_it() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("three seats start", || host.started().len() == 3).await;
            assert!(councils.has(ws, RUN, &repo.head));
            assert!(councils.running(ws, &repo.head));

            assert!(councils.stop(ws));
            until("three seats end", || host.ended().len() == 3).await;

            all_started_are_ended(&host);
            assert!(!councils.has(ws, RUN, &repo.head));
            assert!(!councils.running(ws, &repo.head));
        }

        #[tokio::test]
        async fn a_repeat_start_for_the_run_and_head_starts_nothing_more() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("three seats start", || host.started().len() == 3).await;
            councils.begin(ws, start(&repo));
            tokio::time::sleep(Duration::from_millis(100)).await;

            assert_eq!(host.started().len(), 3);
            councils.stop(ws);
            until("three seats end", || host.ended().len() == 3).await;
        }

        #[tokio::test]
        async fn a_finished_review_is_not_running_and_its_key_is_kept() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the result is written", || {
                repo.path.join(RESULT_PATH).exists()
            })
            .await;
            until("the job is done", || !councils.running(ws, &repo.head)).await;

            assert!(councils.has(ws, RUN, &repo.head));
            assert!(matches!(written(&repo), CouncilReviewRead::Done(_)));
        }

        #[tokio::test]
        async fn a_waiting_review_is_forgotten_so_a_repeat_start_tries_again() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![Script {
                    start: Some(Refused::Account("limit".to_owned())),
                    ..Script::default()
                }],
            );
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the job forgets the start", || {
                !councils.has(ws, RUN, &repo.head)
            })
            .await;

            assert_eq!(
                written(&repo),
                CouncilReviewRead::Waits {
                    reason: "limit".to_owned()
                }
            );
        }
    }
}
