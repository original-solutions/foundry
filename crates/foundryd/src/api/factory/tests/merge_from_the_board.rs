use super::*;
use crate::factory::github::fake::Op;
use crate::factory::github::{FakePull, Retried, TrackerError};
use foundry_proto::factory::IssueKey;

const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const MOVED: &str = "0123456789abcdef0123456789abcdef01234567";
const PR: u64 = 12;

fn merge_path() -> String {
    format!("/api/factory/runs/{}/merge", run_id())
}

fn write(machine: &Served, generation: u64, event: Event, cause: Cause) {
    machine
        .ledger(generation)
        .write(&run_id(), &event, &cause)
        .unwrap();
}

fn passed(machine: &Served, generation: u64, sha: &str) {
    write(
        machine,
        generation,
        Event::StepChanged {
            step: format!("gate-passed {sha} 1"),
        },
        Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
    );
}

fn pr_opened(machine: &Served, generation: u64) {
    write(
        machine,
        generation,
        Event::PrOpened {
            pr: PR,
            url: format!("https://github.com/{REPO}/pull/{PR}"),
        },
        Cause::new(CauseStep::Pass, "pr-opened"),
    );
}

fn made_ready(machine: &Served, generation: u64) {
    write(
        machine,
        generation,
        Event::StateChanged {
            from: State::Building,
            to: State::PrOpen,
        },
        Cause::new(CauseStep::Pass, "gate-passed"),
    );
}

fn ready_run(machine: &Served, generation: u64, pass: Option<&str>) {
    building_run(machine, generation);
    if let Some(sha) = pass {
        passed(machine, generation, sha);
    }
    pr_opened(machine, generation);
    made_ready(machine, generation);
}

fn held(machine: &Served, generation: u64) {
    machine.hold(
        LeaseState::Held { generation },
        Arc::new(AlwaysHeld(generation)),
    );
}

fn pull_at(machine: &Served, sha: &str) {
    machine
        .hub
        .put_pull(REPO, FakePull::new(PR, "fac/8-1", sha));
}

fn lines(machine: &Served) -> usize {
    machine
        .store
        .lock()
        .unwrap()
        .run_events(&run_id())
        .unwrap()
        .len()
}

fn merged(machine: &Served) -> bool {
    machine
        .hub
        .pull_request(REPO, PR)
        .unwrap()
        .is_some_and(|pull| pull.merged)
}

fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
}

struct Refusing {
    hub: Arc<FakeGitHub>,
    error: fn() -> TrackerError,
}

impl Refusing {
    fn hub(&self) -> &FakeGitHub {
        &self.hub
    }
}

impl IssueHost for Refusing {
    crate::factory::github::forward_tracker!(hub => ISSUES);

    fn retry_stuck(
        &self,
        repo: &str,
        issue: IssueKey,
        approved_at: &str,
    ) -> Result<Retried, TrackerError> {
        IssueHost::retry_stuck(self.hub(), repo, issue, approved_at)
    }
}

impl CodeHost for Refusing {
    crate::factory::github::forward_tracker!(hub => CODE except merge_pull_request);

    fn merge_pull_request(
        &self,
        _: &str,
        _: u64,
        _: &str,
        _: &mut dyn FnMut() -> bool,
    ) -> Result<bool, TrackerError> {
        Err((self.error)())
    }
}

fn refusing(machine: &Served, error: fn() -> TrackerError) {
    let tracker = Arc::new(Refusing {
        hub: machine.hub.clone(),
        error,
    });
    *machine.tracker.lock().unwrap() = Some(tracker.into());
}

fn finished(machine: &Served, generation: u64) {
    write(
        machine,
        generation,
        Event::Finished {
            outcome: crate::factory::ledger::events::Outcome::PrOpen,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
        Cause::new(CauseStep::Pass, "stopped"),
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_on_the_holder_squash_merges_at_the_passed_commit_and_writes_no_record() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    pull_at(holder, HEAD);
    let before = lines(holder);

    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["merged"], json!(true), "{answer}");
    assert_eq!(
        holder.hub.writes(),
        [(Op::MergePullRequest, format!("{PR} {HEAD}"))]
    );
    assert!(merged(holder));
    assert_eq!(lines(holder), before, "the merge writes no ledger record");
    assert_eq!(
        *holder.asked.lock().unwrap(),
        [(REPO.to_owned(), vec!["softfac-bot".to_owned()])],
        "GitHub is asked with the project's logins, as a pass is"
    );
    assert_eq!(
        *holder.pooled.lock().unwrap(),
        [true],
        "the credential is looked up off the async workers"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_of_a_run_not_at_pr_open_is_refused_without_calling_github() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    pull_at(holder, HEAD);
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 409, "no ledger: {answer}");
    assert_eq!(error_of(&answer), "this run is not ready for merge");
    building_run(holder, 3);
    passed(holder, 3, HEAD);
    pr_opened(holder, 3);
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(error_of(&answer), "this run is not ready for merge");
    assert_eq!(holder.hub.calls(), [], "GitHub is not called");
    assert!(holder.asked.lock().unwrap().is_empty());
    assert!(!merged(holder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_of_a_finished_run_left_at_pr_open_is_refused_without_calling_github() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    finished(holder, 3);
    pull_at(holder, HEAD);
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(error_of(&answer), "this run is not ready for merge");
    assert_eq!(holder.hub.calls(), [], "GitHub is not called");
    assert!(holder.asked.lock().unwrap().is_empty());
    assert!(!merged(holder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_whose_github_error_holds_the_token_answers_with_it_hidden() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    refusing(holder, || TrackerError::Other {
        kind: crate::factory::github::OtherKind::Failed,
        message: format!("gh pr merge refused for credential {TOKEN}"),
    });
    let (status, body) = holder.send("POST", &merge_path(), None, &[]).await;
    assert_eq!(status, 502, "{body}");
    assert!(!body.contains(TOKEN), "{body}");
    assert!(
        body.contains("gh pr merge refused for credential ***"),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_refused_for_its_credential_is_409_and_one_with_no_answer_is_504() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    refusing(holder, || TrackerError::Auth {
        command: "gh pr merge".into(),
        stderr: "HTTP 401: Bad credentials".into(),
    });
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).contains("Bad credentials"), "{answer}");
    refusing(holder, || TrackerError::Other {
        kind: crate::factory::github::OtherKind::NoAnswer,
        message: "gh got no answer".into(),
    });
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 504, "{answer}");
    assert_eq!(error_of(&answer), "gh got no answer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_on_a_holder_with_no_github_credential_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    pull_at(holder, HEAD);
    *holder.tracker.lock().unwrap() = None;
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        format!("this machine holds no GitHub credential for {REPO}, so the merge was not made")
    );
    assert_eq!(holder.hub.calls(), [], "GitHub is not called");
    assert!(!merged(holder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_of_a_run_with_no_pass_is_refused_without_calling_github() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, None);
    pull_at(holder, HEAD);
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(
        error_of(&answer),
        "the gate has not passed on this pull request's head"
    );
    assert_eq!(holder.hub.calls(), [], "GitHub is not called");
    assert!(!merged(holder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_of_a_pull_request_already_merged_is_success() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    pull_at(holder, HEAD);
    holder
        .hub
        .merge_pull_request(REPO, PR, HEAD, &mut || true)
        .unwrap();
    let (status, answer) = holder.post(&merge_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["merged"], json!(true), "{answer}");
    assert!(merged(holder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_whose_head_moved_is_refused_by_github_and_can_be_sent_again() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    ready_run(holder, 3, Some(HEAD));
    pull_at(holder, MOVED);
    for _ in 0..2 {
        let (status, answer) = holder.post(&merge_path(), None).await;
        assert_eq!(status, 502, "{answer}");
        assert!(
            error_of(&answer).contains("Head branch was modified"),
            "{answer}"
        );
        assert!(!error_of(&answer).contains(TOKEN), "{answer}");
    }
    assert!(!merged(holder));
    assert_eq!(
        holder.hub.writes(),
        [
            (Op::MergePullRequest, format!("{PR} {HEAD}")),
            (Op::MergePullRequest, format!("{PR} {HEAD}")),
        ],
        "pinned to the passed commit, never the moved head"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_sent_to_a_machine_that_is_not_the_holder_is_made_by_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    held(holder, 3);
    holder.write_status(holding(3, 4));
    ready_run(holder, 3, Some(HEAD));
    pull_at(holder, HEAD);
    pull_at(other, HEAD);
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = other.post(&merge_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["merged"], json!(true), "{answer}");
    assert_eq!(
        holder.hub.writes(),
        [(Op::MergePullRequest, format!("{PR} {HEAD}"))]
    );
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
}

mod while_the_queue_is_on {
    use super::*;
    use foundry_proto::factory::Follows;
    use foundry_proto::factory::MergeQueue;
    use foundry_proto::settings::{KeptFactory, SettingKey, Stamp, StampKey};

    const THROUGH_THE_QUEUE: &str = "This project merges through its queue.";

    fn queued(machine: &Served, mode: MergeQueue) {
        queued_in(&machine.store, project_id(), mode);
    }

    fn changed_in(
        store: &Mutex<Store>,
        project: ProjectId,
        change: impl FnOnce(&mut ProjectFactory),
    ) {
        let mut store = store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        change(settings.project_factory.get_mut(&project).unwrap());
        assert!(store.apply_settings(settings).unwrap());
    }

    fn queued_in(store: &Mutex<Store>, project: ProjectId, mode: MergeQueue) {
        changed_in(store, project, |factory| factory.merge_queue = mode);
    }

    fn chosen_by(store: &Mutex<Store>, by: MachineId, mode: MergeQueue) {
        let mut store = store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        let at = Stamp {
            seq: settings.seq,
            by,
        };
        let key = SettingKey::ProjectQueue(project_id());
        settings.stamps.insert(StampKey::Setting(key), at);
        let factory = settings.project_factory.get_mut(&project_id());
        factory.unwrap().merge_queue = mode;
        assert!(store.apply_settings(settings).unwrap());
    }

    fn off() -> Option<ProjectFactory> {
        on().map(|factory| ProjectFactory {
            on: false,
            ..factory
        })
    }

    async fn two_projects_on_one_repo(
        first: Option<ProjectFactory>,
        second: Option<ProjectFactory>,
    ) -> Vec<Served> {
        let repo = format!("https://github.com/{REPO}");
        fleet_of(
            1,
            &[
                (other_project(), &repo, first),
                (project_id(), &repo, second),
            ],
        )
        .await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_holder_refuses_the_merge_and_sends_nothing_to_github() {
        for mode in [MergeQueue::Press, MergeQueue::Auto] {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, HEAD);
            queued(holder, mode);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
            let (status, body) = holder
                .send("POST", &merge_path(), None, &[(CARRIED, "1")])
                .await;
            assert_eq!(status, 409, "{body}");
            assert!(body.contains(THROUGH_THE_QUEUE), "{body}");
            assert_eq!(holder.hub.calls(), []);
            assert!(!merged(holder));

            queued(holder, MergeQueue::Off);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 200, "{answer}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_merge_carried_from_a_machine_that_sees_no_queue_is_refused_at_the_holder() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        held(holder, 3);
        holder.write_status(holding(3, 4));
        ready_run(holder, 3, Some(HEAD));
        pull_at(holder, HEAD);
        until(|| other.statuses().len() == 1).await;
        let (store, by) = (holder.store.clone(), holder.me);
        *holder.arrives.lock().unwrap() = Some(Box::new(move || {
            chosen_by(&store, by, MergeQueue::Auto);
        }));
        assert!(factory_of(other).unwrap().merge_queue.is_off());

        let (status, answer) = other.post(&merge_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
        assert_eq!(
            holder.heard.lock().unwrap().clone(),
            [(merge_path(), true, None)]
        );
        assert_eq!(holder.hub.calls(), []);
        assert_eq!(other.hub.calls(), []);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_machine_that_holds_no_lease_refuses_it_too() {
        let fleet = fleet(1, "https://github.com/RawPHP/SoftFac.git", on()).await;
        let alone = &fleet[0];
        queued(alone, MergeQueue::Press);
        let (status, answer) = alone.post(&merge_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
        assert_eq!(alone.hub.calls(), []);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_holder_reads_the_queue_of_the_project_it_holds_and_of_no_other_on_the_repo() {
        for other in [off(), on()] {
            let fleet = two_projects_on_one_repo(other, on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, HEAD);

            queued(holder, MergeQueue::Press);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
            assert_eq!(holder.hub.calls(), []);

            queued(holder, MergeQueue::Off);
            queued_in(&holder.store, other_project(), MergeQueue::Press);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert!(merged(holder));
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn with_no_lease_here_the_project_whose_factory_is_on_says_whether_there_is_a_queue() {
        for (first, second, asked, refused) in [
            (off(), on(), other_project(), false),
            (off(), on(), project_id(), true),
            (off(), off(), other_project(), true),
            (off(), off(), project_id(), true),
        ] {
            let fleet = two_projects_on_one_repo(first, second).await;
            let alone = &fleet[0];
            queued_in(&alone.store, asked, MergeQueue::Auto);
            let (_, answer) = alone.post(&merge_path(), None).await;
            assert_eq!(
                error_of(&answer) == THROUGH_THE_QUEUE,
                refused,
                "{asked}: {answer}"
            );
            assert_eq!(alone.hub.calls(), []);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn with_no_lease_here_a_project_run_by_its_host_switch_says_whether_there_is_a_queue() {
        for (asked, refused) in [(other_project(), false), (project_id(), true)] {
            let fleet = two_projects_on_one_repo(off(), off()).await;
            let alone = &fleet[0];
            {
                let mut store = alone.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.project_host.insert(
                    project_id(),
                    foundry_proto::factory::ProjectHost {
                        on: true,
                        paused: false,
                        login: "softfac-bot".into(),
                        options: foundry_proto::factory::HostOptions::Vims(
                            foundry_proto::factory::VimsOptions {
                                template: "portal".into(),
                                gate_template: "gate".into(),
                            },
                        ),
                    },
                );
                assert!(store.apply_settings(settings).unwrap());
            }
            queued_in(&alone.store, asked, MergeQueue::Auto);
            let (_, answer) = alone.post(&merge_path(), None).await;
            assert_eq!(
                error_of(&answer) == THROUGH_THE_QUEUE,
                refused,
                "{asked}: {answer}"
            );
            assert_eq!(alone.hub.calls(), []);
        }
    }

    #[derive(PartialEq)]
    enum At {
        ConfigRead,
        Merge,
        UnsentMerge,
    }

    struct Meanwhile {
        hub: Arc<FakeGitHub>,
        at: At,
        happens: Box<dyn Fn() + Send + Sync>,
    }

    fn while_at(machine: &Served, at: At, happens: impl Fn() + Send + Sync + 'static) {
        *machine.tracker.lock().unwrap() = Some(
            Arc::new(Meanwhile {
                hub: machine.hub.clone(),
                at,
                happens: Box::new(happens),
            })
            .into(),
        );
    }

    fn meanwhile(machine: &Served, happens: impl Fn() + Send + Sync + 'static) {
        while_at(machine, At::Merge, happens);
    }

    impl Meanwhile {
        fn hub(&self) -> &FakeGitHub {
            &self.hub
        }
    }

    impl IssueHost for Meanwhile {
        crate::factory::github::forward_tracker!(hub => ISSUES);

        fn retry_stuck(
            &self,
            repo: &str,
            issue: IssueKey,
            approved_at: &str,
        ) -> Result<Retried, TrackerError> {
            IssueHost::retry_stuck(self.hub(), repo, issue, approved_at)
        }
    }

    impl CodeHost for Meanwhile {
        crate::factory::github::forward_tracker!(hub => CODE except default_branch, merge_pull_request);

        fn default_branch(&self, repo: &str) -> Result<String, TrackerError> {
            if self.at == At::ConfigRead {
                (self.happens)();
            }
            CodeHost::default_branch(self.hub(), repo)
        }

        fn merge_pull_request(
            &self,
            repo: &str,
            pull: u64,
            sha: &str,
            may_send: &mut dyn FnMut() -> bool,
        ) -> Result<bool, TrackerError> {
            (self.happens)();
            if self.at == At::UnsentMerge {
                return Ok(false);
            }
            CodeHost::merge_pull_request(self.hub(), repo, pull, sha, may_send)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_merge_the_tracker_did_not_send_is_never_answered_as_merged() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        pull_at(holder, HEAD);
        while_at(holder, At::UnsentMerge, || {});
        assert!(factory_of(holder).unwrap().merge_queue.is_off());
        let (status, answer) = holder.post(&merge_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_ne!(answer["merged"], true, "{answer}");
        assert_eq!(holder.hub.writes(), []);
        assert!(!merged(holder));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_keeps_and_answers_the_settings_changed_while_it_reads_github_unless_it_names_them()
     {
        for (named, merge_queue, release_manager) in [
            (json!({}), MergeQueue::Auto, false),
            (json!({"merge_queue": "off"}), MergeQueue::Off, false),
            (json!({"release_manager": true}), MergeQueue::Auto, true),
        ] {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let alone = &fleet[0];
            alone.hub.set_tip(REPO, "main", HEAD);
            let config = "factory:\n  instructors: [tomkaczocha]\n  base: main\n  \
                                  provision: [cargo fetch]\n  gate:\n    - cargo test\n  \
                                  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";
            alone.hub.put_file(REPO, ".dw/config.yml", HEAD, config);
            let store = alone.store.clone();
            let limited = MachineId::random();
            while_at(alone, At::ConfigRead, move || {
                changed_in(&store, project_id(), |factory| {
                    factory.merge_queue = MergeQueue::Auto;
                    factory.release_manager = false;
                    factory.machines = [limited].into();
                    factory.priority = Priority::High;
                });
            });
            let mut body = json!({
                "on": true, "paused": true,
                "director": "foundry-director",
                "logins": ["softfac-bot"],
            });
            for (field, value) in named.as_object().unwrap() {
                body[field] = value.clone();
            }
            let (status, answer) = alone.post(&project_path(), Some(body)).await;
            assert_eq!(status, 200, "{answer}");
            let stored = ProjectFactory {
                paused: true,
                director: "foundry-director".into(),
                merge_queue,
                release_manager,
                machines: [limited].into(),
                priority: Priority::High,
                ..on().unwrap()
            };
            assert_eq!(factory_of(alone).unwrap(), stored, "{named}");
            let answered: ProjectFactory =
                serde_json::from_value(answer["factory"].clone()).unwrap();
            assert_eq!(answered, stored.with_legacy_login(), "{named}");
        }
    }

    #[test]
    fn a_save_keeps_exactly_the_settings_its_body_does_not_name() {
        use super::super::super::ProjectEdit;

        let parsed = |named: Value| {
            let mut body = json!({"on": true, "paused": false});
            for (field, value) in named.as_object().unwrap() {
                body[field] = value.clone();
            }
            serde_json::from_value::<ProjectEdit>(body).unwrap()
        };
        let all = KeptFactory {
            machines: true,
            director: true,
            priority: true,
            logins: false,
            model: true,
            effort: true,
            builder: true,
            follows: Follows::ALL,
            council_gate: true,
        };
        let keeps = |named: Value| parsed(named).keeps();
        assert_eq!(keeps(json!({})), all);
        for not_named in [
            json!({"logins": ["builder"]}),
            json!({"login": ""}),
            json!({"login": " "}),
            json!({"login": null}),
        ] {
            assert_eq!(keeps(not_named.clone()), all, "{not_named}");
        }
        for (named, kept) in [
            (
                json!({"machines": []}),
                KeptFactory {
                    machines: false,
                    ..all
                },
            ),
            (
                json!({"director": ""}),
                KeptFactory {
                    director: false,
                    ..all
                },
            ),
            (
                json!({"login": "builder"}),
                KeptFactory {
                    logins: true,
                    ..all
                },
            ),
            (
                json!({"priority": "normal"}),
                KeptFactory {
                    priority: false,
                    ..all
                },
            ),
            (
                json!({"model": ""}),
                KeptFactory {
                    model: false,
                    ..all
                },
            ),
            (
                json!({"effort": "low"}),
                KeptFactory {
                    effort: false,
                    ..all
                },
            ),
            (
                json!({"council_gate": ""}),
                KeptFactory {
                    council_gate: false,
                    ..all
                },
            ),
            (json!({"council_gate": null}), all),
            (json!({"model": null, "effort": null}), all),
            (json!({"follows": null}), all),
            (json!({"follows": {}}), all),
            (
                json!({"follows": {"on": false}}),
                KeptFactory {
                    follows: Follows {
                        on: false,
                        ..Follows::ALL
                    },
                    ..all
                },
            ),
        ] {
            assert_eq!(keeps(named.clone()), kept, "{named}");
        }
        for (named, fields) in [
            (json!({}), &[][..]),
            (json!({"merge_queue": null, "release_manager": null}), &[]),
            (json!({"merge_queue": "off"}), &["merge_queue"]),
            (json!({"release_manager": false}), &["release_manager"]),
            (
                json!({"merge_queue": "off", "release_manager": true}),
                &["merge_queue", "release_manager"],
            ),
        ] {
            assert_eq!(keeps(named.clone()), all, "{named}");
            assert_eq!(parsed(named.clone()).queue_fields(), fields, "{named}");
        }
    }

    const CONFIG: &str = "factory:\n  instructors: [tomkaczocha]\n  base: main\n  \
                                  provision: [cargo fetch]\n  gate:\n    - cargo test\n  \
                                  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

    fn answered(answer: &Value) -> ProjectFactory {
        serde_json::from_value(answer["factory"].clone()).unwrap()
    }

    fn changed_there(factory: &mut ProjectFactory, limited: MachineId) {
        factory.logins.push("second-bot".into());
        factory.merge_queue = MergeQueue::Auto;
        factory.release_manager = false;
        factory.machines = [limited].into();
        factory.priority = Priority::High;
    }

    fn runs_sql(machine: &Served, sql: impl Into<String>) -> impl Fn() + Send + Sync + 'static {
        let path = machine._dir.path().join("foundry.db");
        let sql = sql.into();
        move || {
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(&sql)
                .unwrap();
        }
    }

    const TAKES_NO_COPY: &str = "CREATE TRIGGER takes_no_copy BEFORE UPDATE ON settings \
                                         BEGIN SELECT RAISE(IGNORE); END";

    const UNREADABLE_ONCE_SAVED: &str = "CREATE TRIGGER unreadable_once_saved AFTER UPDATE ON settings \
                 BEGIN UPDATE settings SET settings = 'unreadable'; END";

    async fn saved_through_another_machine(takes_the_copy: bool, named: Value) {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (acting, other) = (&fleet[0], &fleet[1]);
        other.hub.set_tip(REPO, "main", HEAD);
        other.hub.put_file(REPO, ".dw/config.yml", HEAD, CONFIG);
        let limited = MachineId::random();
        let runtime = tokio::runtime::Handle::current();
        let coordinator = acting.coordinator.clone();
        let store = other.store.clone();
        let freeze = runs_sql(other, TAKES_NO_COPY);
        while_at(other, At::ConfigRead, move || {
            let mut factory = on().unwrap();
            changed_there(&mut factory, limited);
            let edit = Edit::SetProjectFactory {
                project: project_id(),
                factory,
                fields: vec![
                    ProjectFactory::MERGE_QUEUE.into(),
                    ProjectFactory::RELEASE_MANAGER.into(),
                ],
                keeps: KeptFactory::default(),
            };
            let earlier = runtime.block_on(coordinator.edit(edit)).unwrap();
            if !takes_the_copy {
                changed_in(&store, project_id(), |factory| {
                    changed_there(factory, limited);
                });
                let mut store = store.lock().unwrap();
                let mut copy = store.settings().unwrap();
                let key = SettingKey::ProjectFactory(project_id());
                copy.seq += 1;
                copy.stamps.insert(StampKey::Setting(key), earlier);
                assert!(store.apply_settings(copy).unwrap());
                freeze();
            }
        });
        let mut body = json!({
            "on": true, "paused": true,
            "director": "foundry-director", "login": "softfac-bot",
        });
        let mut stored = ProjectFactory {
            paused: true,
            director: "foundry-director".into(),
            ..on().unwrap()
        };
        changed_there(&mut stored, limited);
        for (field, value) in named.as_object().unwrap() {
            body[field] = value.clone();
            match field.as_str() {
                ProjectFactory::MERGE_QUEUE => {
                    stored.merge_queue = serde_json::from_value(value.clone()).unwrap();
                }
                ProjectFactory::RELEASE_MANAGER => {
                    stored.release_manager = value.as_bool().unwrap();
                }
                other => panic!("{other} is no queue setting"),
            }
        }
        let (status, answer) = other.post(&project_path(), Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            factory_of(acting).unwrap(),
            stored,
            "{takes_the_copy} {named}"
        );
        assert_eq!(
            answered(&answer),
            stored.with_legacy_login(),
            "{takes_the_copy} {named}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_through_a_machine_that_does_not_act_answers_what_the_acting_one_stored() {
        for takes_the_copy in [true, false] {
            saved_through_another_machine(takes_the_copy, json!({})).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_queue_setting_the_save_names_is_answered_as_sent_when_no_copy_comes() {
        tokio::join!(
            saved_through_another_machine(false, json!({"merge_queue": "off"})),
            saved_through_another_machine(false, json!({"release_manager": true})),
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_queue_setting_the_save_names_is_answered_as_sent_when_the_copy_came_through_an_older_build()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (acting, other) = (&fleet[0], &fleet[1]);
        let project = project_id();
        let key = StampKey::Setting(SettingKey::ProjectQueue(project));
        let stamp = serde_json::to_value(&key).unwrap();
        runs_sql(
            other,
            format!(
                "CREATE TRIGGER without_the_queue AFTER UPDATE ON settings BEGIN \
                         UPDATE settings SET settings = json_set(\
                         json_remove(settings, '$.stamps.\"{}\"'), \
                         '$.project_factory.\"{project}\".release_manager', json('true')); END",
                stamp.as_str().unwrap()
            ),
        )();
        let body = json!({
            "on": true, "paused": true, "logins": ["softfac-bot"],
            "release_manager": false,
        });
        let (status, answer) = other.post(&project_path(), Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        let stored = ProjectFactory {
            paused: true,
            release_manager: false,
            ..on().unwrap()
        };
        assert_eq!(factory_of(acting).unwrap(), stored);
        assert!(acting.settings().stamps.contains_key(&key));
        let copy = other.settings();
        assert!(copy.project_factory[&project].paused);
        assert!(copy.project_factory[&project].release_manager);
        assert!(!copy.stamps.contains_key(&key));
        assert_eq!(answered(&answer), stored.with_legacy_login());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_that_was_made_is_answered_when_the_settings_cannot_be_read_after_it() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        runs_sql(alone, UNREADABLE_ONCE_SAVED)();
        let body = json!({"on": true, "paused": true, "logins": ["softfac-bot"]});
        let (status, answer) = alone.post(&project_path(), Some(body)).await;
        assert!(alone.store.lock().unwrap().settings().is_err());
        assert_eq!(status, 200, "{answer}");
        let sent = ProjectFactory {
            paused: true,
            ..on().unwrap()
        };
        assert_eq!(answered(&answer), sent.with_legacy_login());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_host_save_that_was_made_is_answered_when_the_settings_cannot_be_read_after_it() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        runs_sql(alone, UNREADABLE_ONCE_SAVED)();
        let body = host_body(false, true, "portal", "gate");
        let (status, answer) = alone.post(&host_path(), Some(body)).await;
        assert!(alone.store.lock().unwrap().settings().is_err());
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["host"],
            json!({
                "kind": "vims", "on": false, "paused": true, "login": "",
                "template": "portal", "gate_template": "gate",
            })
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_queue_turned_on_while_github_is_read_for_the_merge_stops_the_send() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        pull_at(holder, HEAD);
        let store = holder.store.clone();
        meanwhile(holder, move || {
            queued_in(&store, project_id(), MergeQueue::Press);
        });
        let (status, answer) = holder.post(&merge_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
        assert_eq!(holder.hub.writes(), []);
        assert!(!merged(holder));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn settings_that_cannot_be_read_while_github_is_read_for_the_merge_stop_the_send() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        pull_at(holder, HEAD);
        let path = holder._dir.path().join("foundry.db");
        meanwhile(holder, move || {
            let hidden = rusqlite::Connection::open(&path)
                .unwrap()
                .execute("UPDATE settings SET settings = 'unreadable'", [])
                .unwrap();
            assert_eq!(hidden, 1);
        });
        let (status, answer) = holder.post(&merge_path(), None).await;
        assert_eq!(status, 500, "{answer}");
        assert_eq!(holder.hub.writes(), []);
        assert!(!merged(holder));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_queue_turned_on_while_the_merge_is_on_its_way_stops_it_before_github() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        pull_at(holder, HEAD);
        let (ready, is_ready) = tokio::sync::oneshot::channel::<()>();
        let turned_on = tokio::task::spawn_blocking({
            let (tracker, asked) = (holder.tracker.clone(), holder.asked.clone());
            let store = holder.store.clone();
            move || {
                let lent = tracker.lock().unwrap();
                ready.send(()).unwrap();
                let deadline = std::time::Instant::now() + WAIT;
                while asked.lock().unwrap().is_empty() {
                    assert!(std::time::Instant::now() < deadline, "not in time");
                    std::thread::sleep(Duration::from_millis(5));
                }
                queued_in(&store, project_id(), MergeQueue::Press);
                drop(lent);
            }
        });
        is_ready.await.unwrap();
        let (status, answer) = holder.post(&merge_path(), None).await;
        turned_on.await.unwrap();
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
        assert_eq!(holder.hub.calls(), []);
        assert!(!merged(holder));
    }
}

mod reading_the_pull_request {
    use super::*;

    fn path() -> String {
        format!("/api/factory/runs/{}/pull", run_id())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_holder_reads_it_for_every_machine_with_no_workspace_and_writes_nothing() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        held(holder, 3);
        holder.write_status(holding(3, 4));
        ready_run(holder, 3, Some(HEAD));
        let mut pull = FakePull::new(PR, "fac/8-1", HEAD);
        pull.files = vec![crate::factory::github::ChangedFile {
            filename: "src/a.rs".into(),
            previous_filename: None,
        }];
        holder.hub.put_pull(REPO, pull);
        pull_at(other, HEAD);
        until(|| other.statuses().len() == 1).await;
        let before = lines(holder);
        for asked in [holder, other] {
            let (status, answer) = asked.post(&path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["pr"]["state"], json!("open"), "{answer}");
            assert_eq!(answer["pr"]["draft"], json!(true), "{answer}");
            assert_eq!(answer["gated"], json!(true), "{answer}");
            assert_eq!(answer["mergeable"], json!("mergeable"), "{answer}");
            assert_eq!(answer["base"], json!("main"), "{answer}");
            assert_eq!(answer["changed"], json!(1), "{answer}");
            assert_eq!(answer["files"][0]["path"], json!("src/a.rs"), "{answer}");
        }
        let read = (Op::PullRequestSummary, PR.to_string());
        assert_eq!(holder.hub.calls(), [read.clone(), read]);
        assert_eq!(holder.hub.writes(), []);
        assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
        assert_eq!(lines(holder), before, "the read writes no ledger record");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_run_that_is_not_ready_is_refused_without_calling_github() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        pull_at(holder, HEAD);
        building_run(holder, 3);
        pr_opened(holder, 3);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), "this run is not ready for merge");
        assert_eq!(holder.hub.calls(), []);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_head_the_gate_did_not_pass_is_not_gated() {
        for pass in [Some(HEAD), None] {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, pass);
            pull_at(holder, &HEAD.chars().rev().collect::<String>());
            let (status, answer) = holder.post(&path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["gated"], json!(false), "{pass:?}: {answer}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_known_secret_in_the_title_or_a_path_is_hidden() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        let mut pull = FakePull::new(PR, "fac/8-1", HEAD);
        pull.title = format!("Use {TOKEN}");
        pull.files = vec![crate::factory::github::ChangedFile {
            filename: format!("src/{TOKEN}.rs"),
            previous_filename: None,
        }];
        holder.hub.put_pull(REPO, pull);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert!(!answer.to_string().contains(TOKEN), "{answer}");
        assert_eq!(answer["pr"]["title"], json!("Use ***"), "{answer}");
        assert_eq!(answer["files"][0]["path"], json!("src/***.rs"), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn nothing_is_read_while_the_secret_store_cannot_be_read() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        pull_at(holder, HEAD);
        holder.secrets.readable(false);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 503, "{answer}");
        assert_eq!(holder.hub.calls(), []);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_pull_request_github_does_not_give_is_an_error_and_not_an_empty_answer() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        ready_run(holder, 3, Some(HEAD));
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 502, "{answer}");
        assert!(error_of(&answer).contains("Not Found"), "{answer}");
        *holder.tracker.lock().unwrap() = None;
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            error_of(&answer).ends_with("so the pull request was not read"),
            "{answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_already_carried_or_with_no_holder_is_refused() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    pull_at(first, HEAD);
    pull_at(second, HEAD);
    let (status, answer) = second.post(&merge_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("no machine is known to hold the lease"),
        "{answer}"
    );
    held(second, 1);
    second.write_status(holding(1, 1));
    ready_run(second, 1, Some(HEAD));
    until(|| first.statuses().len() == 1).await;
    let (status, body) = first
        .send("POST", &merge_path(), None, &[(CARRIED, "1")])
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("lease"), "{body}");
    assert_eq!(first.hub.calls(), []);
    assert_eq!(second.hub.calls(), [], "the carried merge went no further");
    assert!(!merged(second));
}

mod resolve_conflicts {
    use super::*;

    fn path() -> String {
        format!("/api/factory/runs/{}/resolve-conflicts", run_id())
    }

    fn waiting_run(machine: &Served, generation: u64) {
        building_run(machine, generation);
        write(
            machine,
            generation,
            Event::SessionLaunched {
                thread_id: "00000000-0000-0000-0000-0000000005e6".into(),
                worktree: Some("/tmp/fac-8-1".into()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None,
                base: Some("main".into()),
                title: None,
            },
            Cause::new(CauseStep::Pass, "launched"),
        );
        passed(machine, generation, HEAD);
        pr_opened(machine, generation);
        made_ready(machine, generation);
    }

    fn asks(machine: &Served) -> usize {
        machine
            .store
            .lock()
            .unwrap()
            .run_events(&run_id())
            .unwrap()
            .iter()
            .filter(|event| event.data["step"] == "resolve-conflicts-asked")
            .count()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_request_on_the_holder_writes_one_step_and_a_second_writes_nothing() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        waiting_run(holder, 3);
        let before = lines(holder);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["asked"], json!(true), "{answer}");
        assert_eq!(lines(holder), before + 1);
        assert_eq!(asks(holder), 1);
        let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
        let asked = events.last().unwrap();
        assert_eq!(asked.event, "step_changed");
        assert_eq!(asked.generation, 3);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["asked"], json!(true), "{answer}");
        assert_eq!(lines(holder), before + 1);
        assert_eq!(holder.hub.calls(), [], "GitHub is not called");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_request_for_a_run_not_at_pr_open_or_finished_is_409_and_writes_nothing() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 409, "no ledger: {answer}");
        assert_eq!(error_of(&answer), "this run is not waiting for merge");
        building_run(holder, 3);
        let before = lines(holder);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), "this run is not waiting for merge");
        assert_eq!(lines(holder), before);
        pr_opened(holder, 3);
        made_ready(holder, 3);
        finished(holder, 3);
        let before = lines(holder);
        let (status, answer) = holder.post(&path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(error_of(&answer), "this run is not waiting for merge");
        assert_eq!(lines(holder), before);
        assert_eq!(asks(holder), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_request_sent_to_a_machine_that_is_not_the_holder_is_written_by_the_holder() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        held(holder, 3);
        holder.write_status(holding(3, 4));
        waiting_run(holder, 3);
        until(|| other.statuses().len() == 1).await;
        let (status, answer) = other.post(&path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["asked"], json!(true), "{answer}");
        let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
        let asked = events.last().unwrap();
        assert_eq!(asked.data["step"], "resolve-conflicts-asked");
        assert_eq!(asked.generation, 3, "written at the holder's generation");
        let written_by_other = other
            .store
            .lock()
            .unwrap()
            .run_events_by(&run_id(), other.me, None)
            .unwrap()
            .len();
        assert_eq!(
            written_by_other, 0,
            "the machine asked writes nothing itself"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_request_already_carried_or_with_no_holder_is_refused() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (first, second) = (&fleet[0], &fleet[1]);
        let (status, answer) = second.post(&path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            error_of(&answer).contains("no machine is known to hold the lease"),
            "{answer}"
        );
        held(second, 1);
        second.write_status(holding(1, 1));
        waiting_run(second, 1);
        until(|| first.statuses().len() == 1).await;
        let (status, body) = first.send("POST", &path(), None, &[(CARRIED, "1")]).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("lease"), "{body}");
        assert_eq!(asks(second), 0, "the carried request went no further");
    }
}
