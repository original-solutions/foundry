use super::*;
use foundry_proto::factory::{ClaudeCode, GatewayKeys, GatewayUrlSource, MachineHeld};
use foundry_proto::settings::{CouncilGate, CouncilSeat};

fn sent(gate: Option<Value>) -> Value {
    let mut body = json!({ "on": false, "paused": false });
    if let Some(gate) = gate {
        body["council_gate"] = gate;
    }
    body
}

fn holding(gate: Option<CouncilGate>) -> Option<ProjectFactory> {
    Some(ProjectFactory {
        logins: vec!["softfac-bot".into()],
        council_gate: gate,
        ..ProjectFactory::default()
    })
}

async fn alone(gate: Option<CouncilGate>) -> Served {
    let mut fleet = fleet(1, &format!("https://github.com/{REPO}"), holding(gate)).await;
    fleet.remove(0)
}

fn path() -> String {
    format!("/api/projects/{}/factory", project_id())
}

fn gate_of(served: &Served) -> Option<CouncilGate> {
    factory_of(served).unwrap().council_gate
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_gate_is_off_or_follows_the_default_and_a_save_that_leaves_it_out_keeps_it() {
    let served = alone(None).await;
    for (body, wanted) in [
        (sent(Some(json!("off"))), Some(CouncilGate::Off)),
        (sent(None), Some(CouncilGate::Off)),
        (sent(Some(json!(null))), Some(CouncilGate::Off)),
        (sent(Some(json!(""))), None),
        (sent(None), None),
    ] {
        let (status, answer) = served.post(&path(), Some(body.clone())).await;
        assert_eq!(status, 200, "{body} answered {answer}");
        assert_eq!(gate_of(&served), wanted, "{body}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_gate_takes_neither_decides_from_off_nor_advises_while_the_council_cannot_answer()
 {
    let served = alone(Some(CouncilGate::Off)).await;
    for (word, words) in [
        (
            "advises",
            "The council cannot answer questions: it needs at least two members on different models.",
        ),
        (
            "decides",
            "The council can decide only for a project it advises on. Choose Advises for softfac0 first.",
        ),
        (
            "sometimes",
            "The council's gate is off, advises or decides, or blank to follow the default.",
        ),
    ] {
        let (status, answer) = served.post(&path(), Some(sent(Some(json!(word))))).await;
        assert_eq!(status, 422, "{word} answered {answer}");
        assert_eq!(answer["error"], json!(words), "{word}");
        assert_eq!(answer["field"], json!("council_gate"), "{word}");
        assert_eq!(gate_of(&served), Some(CouncilGate::Off), "{word}");
    }
}

fn seat_on(model: &str) -> CouncilSeat {
    CouncilSeat {
        model: Some(model.into()),
        ..CouncilSeat::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_projects_gate_takes_advises_once_the_council_can_answer_and_its_seats_are_ready() {
    let served = alone(Some(CouncilGate::Off)).await;
    let path = path();
    let asked = || served.post(&path, Some(sent(Some(json!("advises")))));
    {
        let mut store = served.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.council.members = vec![seat_on("opus"), seat_on("sonnet")];
        store.apply_settings(settings).unwrap();
    }
    let (status, answer) = asked().await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(gate_of(&served), Some(CouncilGate::Off));

    let held = MachineHeld {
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
    served
        .store
        .lock()
        .unwrap()
        .write_own_factory(served.me, FactoryBody::Held(held))
        .unwrap();
    let (status, answer) = asked().await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(gate_of(&served), Some(CouncilGate::Advises));
}

mod the_council_decides {
    use super::*;
    use crate::factory::github::FakePull;
    use crate::factory::github::fake::Op;

    const TIP: &str = "c0ffee";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER_REPO: &str = "rawphp/other";
    const PATH: &str = "/api/council/decides";
    const NO_MEMBERS: &str =
        "The council cannot answer questions: it needs at least two members on different models.";

    fn a_file(served: &Served, repo: &str, review: &str) {
        let yaml = format!(
            "factory:\n  instructors: [tom]\n  base: main\n  provision: [cargo fetch]\n  gate: [cargo test]\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: pr\n{review}"
        );
        served.hub.set_tip(repo, "main", TIP);
        served.hub.put_file(repo, ".dw/config.yml", TIP, &yaml);
    }

    fn members_answer(served: &Served) {
        let mut store = served.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.council.members = vec![seat_on("opus"), seat_on("sonnet")];
        store.apply_settings(settings).unwrap();
    }

    fn seats_ready(served: &Served) {
        let held = MachineHeld {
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
        served
            .store
            .lock()
            .unwrap()
            .write_own_factory(served.me, FactoryBody::Held(held))
            .unwrap();
    }

    fn gate_by_default(served: &Served, gate: CouncilGate) {
        let mut store = served.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.council.gate = gate;
        store.apply_settings(settings).unwrap();
    }

    async fn ready(gate: Option<CouncilGate>) -> Served {
        let served = alone(gate).await;
        members_answer(&served);
        seats_ready(&served);
        a_file(&served, REPO, "  review_gate: true\n");
        served
    }

    async fn two(first: Option<CouncilGate>, second: Option<CouncilGate>) -> Served {
        let mut fleet = fleet_of(
            1,
            &[
                (
                    project_id(),
                    &format!("https://github.com/{REPO}"),
                    holding(first),
                ),
                (
                    other_project(),
                    &format!("https://github.com/{OTHER_REPO}"),
                    holding(second),
                ),
            ],
        )
        .await;
        let served = fleet.remove(0);
        members_answer(&served);
        seats_ready(&served);
        served.hub.add_repo(OTHER_REPO, "main");
        for repo in [REPO, OTHER_REPO] {
            a_file(&served, repo, "  review_gate: true\n");
        }
        served
    }

    fn decides() -> Option<Value> {
        Some(sent(Some(json!("decides"))))
    }

    fn all_of(served: &Served) -> SharedSettings {
        served.store.lock().unwrap().settings().unwrap()
    }

    async fn refuses(served: &Served, words: &str) {
        let before = all_of(served);
        for (path, body) in [
            (path(), decides()),
            (PATH.to_owned(), Some(json!({ "projects": [project_id()] }))),
        ] {
            let (status, answer) = served.post(&path, body).await;
            assert_eq!(status, 422, "{path} answered {answer}");
            assert_eq!(answer["error"], json!(words), "{path}");
            assert_eq!(answer["field"], json!("council_gate"), "{path}");
        }
        assert_eq!(all_of(served), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn it_is_refused_from_off_whether_the_projects_own_value_or_the_default() {
        let words = "The council can decide only for a project it advises on. \
                     Choose Advises for softfac0 first.";
        refuses(&ready(Some(CouncilGate::Off)).await, words).await;
        refuses(&ready(None).await, words).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn it_is_refused_without_two_members_on_different_models() {
        let served = alone(Some(CouncilGate::Advises)).await;
        seats_ready(&served);
        a_file(&served, REPO, "  review_gate: true\n");
        refuses(&served, NO_MEMBERS).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn it_is_refused_while_its_seats_are_not_ready() {
        let served = alone(Some(CouncilGate::Advises)).await;
        members_answer(&served);
        a_file(&served, REPO, "  review_gate: true\n");
        let (status, answer) = served.post(&path(), decides()).await;
        assert_eq!(status, 422, "{answer}");
        assert_ne!(answer["error"], json!(NO_MEMBERS));
        refuses(&served, answer["error"].as_str().unwrap()).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn it_is_refused_for_a_project_whose_file_the_gate_does_not_reach() {
        let served = ready(Some(CouncilGate::Advises)).await;
        for (review, words) in [
            (
                "  review_gate: true\n  review: council\n",
                "The council cannot decide for softfac0: its .dw/config.yml sets review.",
            ),
            (
                "  review_gate: false\n",
                "The council cannot decide for softfac0: it has no review.",
            ),
            (
                "  review_gate: [\n",
                "The council cannot decide for softfac0: its .dw/config.yml could not be read.",
            ),
        ] {
            a_file(&served, REPO, review);
            refuses(&served, words).await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_it_advises_on_takes_it_and_keeps_every_other_value() {
        let served = ready(Some(CouncilGate::Advises)).await;
        let before = all_of(&served).project_factory[&project_id()].clone();
        let body = json!({ "projects": [project_id()] });
        let (status, answer) = served.post(PATH, Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectFactory {
            council_gate: Some(CouncilGate::Decides),
            ..before
        };
        assert_eq!(all_of(&served).project_factory[&project_id()], wanted);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_projects_page_takes_it_and_a_later_save_that_repeats_it_is_not_asked_again() {
        let served = ready(Some(CouncilGate::Advises)).await;
        let (status, answer) = served.post(&path(), decides()).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(gate_of(&served), Some(CouncilGate::Decides));
        a_file(&served, REPO, "  review_gate: false\n");
        let (status, answer) = served.post(&path(), decides()).await;
        assert_eq!(status, 200, "{answer}");
        let (status, answer) = served.post(&path(), Some(sent(Some(json!("off"))))).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(gate_of(&served), Some(CouncilGate::Off));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn for_all_projects_it_is_each_ones_own_value_and_the_default_stays() {
        let served = two(None, Some(CouncilGate::Off)).await;
        gate_by_default(&served, CouncilGate::Advises);
        let before = all_of(&served);
        let (status, answer) = served.get(PATH).await;
        assert_eq!(status, 200, "{answer}");
        let named: Vec<&Value> = answer["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|project| &project["id"])
            .collect();
        assert_eq!(named, [&json!(project_id())], "{answer}");
        assert_eq!(answer.get("left"), None, "{answer}");
        assert_eq!(all_of(&served), before);

        let body = json!({ "projects": named });
        let (status, answer) = served.post(PATH, Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        let after = all_of(&served);
        assert_eq!(after.council.gate, CouncilGate::Advises);
        assert_eq!(after.council_gate(project_id()), CouncilGate::Decides);
        assert_eq!(
            after.project_factory[&project_id()].council_gate,
            Some(CouncilGate::Decides)
        );
        assert_eq!(
            after.project_factory[&other_project()],
            before.project_factory[&other_project()]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_project_it_cannot_decide_for_refuses_the_whole_save() {
        let served = two(Some(CouncilGate::Advises), Some(CouncilGate::Advises)).await;
        a_file(&served, OTHER_REPO, "  review_gate: false\n");
        let before = all_of(&served);
        let body = json!({ "projects": [project_id(), other_project()] });
        let (status, answer) = served.post(PATH, Some(body)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(
            answer["error"],
            json!("The council cannot decide for softfac1: it has no review.")
        );
        assert_eq!(all_of(&served), before);

        let (_, answer) = served.get(PATH).await;
        assert_eq!(answer["projects"][0]["name"], json!("softfac0"), "{answer}");
        assert_eq!(answer["projects"].as_array().unwrap().len(), 1, "{answer}");
        assert_eq!(answer["left"][0]["name"], json!("softfac1"), "{answer}");
        assert_eq!(
            answer["left"][0]["why"],
            json!("The council cannot decide for softfac1: it has no review.")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_project_and_one_not_here_are_refused() {
        let served = ready(Some(CouncilGate::Advises)).await;
        let (status, answer) = served.post(PATH, Some(json!({ "projects": [] }))).await;
        assert_eq!(status, 422, "{answer}");
        let body = json!({ "projects": [other_project()] });
        let (status, answer) = served.post(PATH, Some(body)).await;
        assert_eq!(status, 404, "{answer}");
        let (status, answer) = served
            .get(&format!("{PATH}?project={}", other_project()))
            .await;
        assert_eq!(status, 404, "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_question_names_why_when_the_council_cannot_answer_or_the_project_is_off() {
        let served = alone(Some(CouncilGate::Advises)).await;
        seats_ready(&served);
        let (status, answer) = served.get(PATH).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer, json!({ "projects": [], "refused": NO_MEMBERS }));

        let served = ready(Some(CouncilGate::Off)).await;
        let (status, answer) = served
            .get(&format!("{PATH}?project={}", project_id()))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["projects"], json!([]));
        assert_eq!(answer["left"][0]["name"], json!("softfac0"));
    }

    fn did_in(served: &Served, (repo, issue, attempt): (&str, u64, u32), event: &str, data: Value) {
        let mut store = served.store.lock().unwrap();
        let version = store.own_next_factory_version().unwrap();
        let run = foundry_proto::factory::RunEvent {
            run: RunId::new(repo, issue, attempt).unwrap(),
            generation: 1,
            ts: "2026-12-07T01:00:00.000Z".into(),
            ms: 0,
            event: event.into(),
            data,
            cause: Some(json!({ "step": "gate", "reason": "test", "attempt": attempt })),
        };
        let record = FactoryRecord {
            owner: served.me,
            version,
            body: FactoryBody::RunEvent(run),
        };
        store.apply_factory(&record, served.me).unwrap();
    }

    fn stepped(served: &Served, run: (&str, u64, u32), step: String) {
        did_in(served, run, "step_changed", json!({ "step": step }));
    }

    fn opened(served: &Served, run: (&str, u64, u32), pr: u64) {
        let url = format!("https://github.com/{}/pull/{pr}", run.0);
        did_in(served, run, "pr_opened", json!({ "pr": pr, "url": url }));
    }

    fn left_a_finding(served: &Served, run: (&str, u64, u32), pr: u64) {
        opened(served, run, pr);
        let comment = format!("https://github.com/{}/pull/{pr}#issuecomment-77", run.0);
        let step = format!("review-saved 2 open 1 3 {HEAD} 1 0 0 {comment} F1");
        stepped(served, run, step);
    }

    fn passed(served: &Served, run: (&str, u64, u32), pr: u64) {
        opened(served, run, pr);
        let comment = format!("https://github.com/{}/pull/{pr}#issuecomment-77", run.0);
        for step in [
            format!("review-requested {} 1 {HEAD} {}", run.2, served.me),
            format!("review-saved 1 done 1 5 {HEAD} 0 0 0 {comment}"),
            "review-passed 1".to_owned(),
            format!("gate-passed {HEAD} {}", run.2),
        ] {
            stepped(served, run, step);
        }
        let to = json!({ "from": "building", "to": "pr-open" });
        did_in(served, run, "state_changed", to);
    }

    fn in_review(served: &Served, run: (&str, u64, u32), pr: u64) {
        opened(served, run, pr);
        stepped(
            served,
            run,
            format!("review-requested {} 1 {HEAD} {}", run.2, served.me),
        );
    }

    fn stopped(served: &Served, run: (&str, u64, u32), pr_end: Value) {
        let data = json!({
            "outcome": "stuck",
            "total_ms": 1,
            "gate_attempts": 1,
            "review_cycles": null,
            "pr_url": null,
            "pr_end": pr_end,
        });
        did_in(served, run, "finished", data);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_question_lists_the_pull_requests_that_stay_with_review_gate() {
        let served = two(Some(CouncilGate::Advises), Some(CouncilGate::Advises)).await;
        for (issue, pr) in [(5, 50), (4, 40)] {
            left_a_finding(&served, (REPO, issue, 1), pr);
        }
        opened(&served, (REPO, 6, 1), 60);
        passed(&served, (REPO, 7, 1), 70);
        in_review(&served, (REPO, 8, 1), 80);
        left_a_finding(&served, (OTHER_REPO, 5, 1), 51);
        passed(&served, (OTHER_REPO, 7, 1), 71);
        in_review(&served, (OTHER_REPO, 8, 1), 81);
        let (status, answer) = served.get(PATH).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["projects"],
            json!([
                {
                    "id": project_id(),
                    "name": "softfac0",
                    "passed": [70],
                    "open_finding": [40, 50],
                    "in_review": [80],
                },
                {
                    "id": other_project(),
                    "name": "softfac1",
                    "passed": [71],
                    "open_finding": [51],
                    "in_review": [81],
                },
            ])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stopped_runs_pull_request_is_listed_for_its_finding_while_it_is_open() {
        let served = ready(Some(CouncilGate::Advises)).await;
        let mut merged = FakePull::new(41, "factory/41", HEAD);
        merged.pull.open = false;
        merged.pull.merged = true;
        let mut closed = FakePull::new(42, "factory/42", HEAD);
        closed.pull.open = false;
        for pull in [FakePull::new(40, "factory/40", HEAD), merged, closed] {
            served.hub.put_pull(REPO, pull);
        }
        for (issue, pr) in [(4, 40), (5, 41), (6, 42)] {
            left_a_finding(&served, (REPO, issue, 1), pr);
            stopped(&served, (REPO, issue, 1), Value::Null);
        }
        left_a_finding(&served, (REPO, 7, 1), 43);
        stopped(&served, (REPO, 7, 1), json!("merged"));
        let (status, answer) = served.get(PATH).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["projects"],
            json!([{ "id": project_id(), "name": "softfac0", "open_finding": [40] }])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stopped_runs_pull_request_github_does_not_answer_for_fails_the_question() {
        let served = ready(Some(CouncilGate::Advises)).await;
        let pull = FakePull::new(40, "factory/40", HEAD);
        served.hub.put_pull(REPO, pull);
        left_a_finding(&served, (REPO, 4, 1), 40);
        stopped(&served, (REPO, 4, 1), Value::Null);
        served.hub.fail(Op::PullRequest, usize::MAX);
        let (status, answer) = served.get(PATH).await;
        assert_eq!(status, 500, "{answer}");
        let said = answer["error"].as_str().unwrap();
        assert!(
            said.starts_with("the pull requests of \"softfac0\" could not be read: "),
            "{said}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_run_that_cannot_be_read_fails_the_question() {
        let served = ready(Some(CouncilGate::Advises)).await;
        let owner = MachineId::random();
        let run = RunId::new(REPO, 4, 1).unwrap();
        rusqlite::Connection::open(served._dir.path().join("foundry.db"))
            .unwrap()
            .execute(
                "INSERT INTO factory_records (kind, id, owner, version, record)
                 VALUES ('run_event', ?1, ?2, 1, '{\"kind\":\"run_event\",\"later\":true}')",
                rusqlite::params![format!("{run}/{owner}/1"), owner.to_string()],
            )
            .unwrap();
        let (status, answer) = served.get(PATH).await;
        assert_eq!(status, 500, "{answer}");
        let said = answer["error"].as_str().unwrap();
        assert!(
            said.starts_with("the pull requests of \"softfac0\" could not be read: "),
            "{said}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_sent_again_answers_saved_and_saves_only_what_is_left() {
        let served = two(Some(CouncilGate::Advises), Some(CouncilGate::Advises)).await;
        let one = json!({ "projects": [project_id()] });
        for _ in 0..2 {
            let (status, answer) = served.post(PATH, Some(one.clone())).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["saved"], json!(true), "{answer}");
        }
        a_file(&served, REPO, "  review_gate: false\n");
        let both = json!({ "projects": [project_id(), other_project()] });
        let (status, answer) = served.post(PATH, Some(both)).await;
        assert_eq!(status, 200, "{answer}");
        for id in [project_id(), other_project()] {
            let held = all_of(&served).project_factory[&id].council_gate;
            assert_eq!(held, Some(CouncilGate::Decides), "{id}");
        }
    }

    fn settings_change_while_it_reads_github(
        served: &Served,
        change: impl FnOnce(&mut SharedSettings) + Send + 'static,
    ) {
        let store = served.store.clone();
        served.hub.before(Op::BranchTip, move |_| {
            let mut store = store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            change(&mut settings);
            store.apply_settings(settings).unwrap();
        });
    }

    fn while_it_reads_github(
        served: &Served,
        change: impl FnOnce(&mut ProjectFactory) + Send + 'static,
    ) {
        settings_change_while_it_reads_github(served, |settings| {
            change(settings.project_factory.get_mut(&project_id()).unwrap());
        });
    }

    async fn both_advised_until(
        change: impl FnOnce(&mut SharedSettings) + Send + 'static,
    ) -> (Served, u16, Value) {
        let served = two(Some(CouncilGate::Advises), Some(CouncilGate::Advises)).await;
        settings_change_while_it_reads_github(&served, change);
        let both = json!({ "projects": [project_id(), other_project()] });
        let (status, answer) = served.post(PATH, Some(both)).await;
        (served, status, answer)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_refused_part_way_names_the_projects_it_saved() {
        let (served, status, answer) = both_advised_until(|settings| {
            let held = settings.project_factory.get_mut(&other_project()).unwrap();
            held.council_gate = Some(CouncilGate::Off);
        })
        .await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(
            answer["error"],
            json!(
                "The council now decides for softfac0, and the save stopped at softfac1: \
                 The council can decide only for a project it advises on. \
                 Choose Advises for softfac1 first."
            )
        );
        assert_eq!(answer["field"], json!("council_gate"));
        assert_eq!(gate_of(&served), Some(CouncilGate::Decides));
        let other = all_of(&served).project_factory[&other_project()].council_gate;
        assert_eq!(other, Some(CouncilGate::Off));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_removed_part_way_through_a_save_names_the_projects_it_saved() {
        let (served, status, answer) = both_advised_until(|settings| {
            settings.projects.retain(|held| held.id != other_project());
            settings.project_factory.remove(&other_project());
        })
        .await;
        assert_eq!(status, 404, "{answer}");
        assert_eq!(
            answer["error"],
            json!(format!(
                "The council now decides for softfac0, and the save stopped at softfac1: \
                 no project {} here",
                other_project()
            ))
        );
        assert_eq!(gate_of(&served), Some(CouncilGate::Decides));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_save_made_before_the_secrets_stopped_reading_still_answers_saved() {
        let served = ready(Some(CouncilGate::Advises)).await;
        served.secrets.readable_for(1);
        let body = json!({ "projects": [project_id()] });
        let (status, answer) = served.post(PATH, Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(gate_of(&served), Some(CouncilGate::Decides));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_value_saved_while_it_reads_github_is_not_written_back() {
        let served = ready(Some(CouncilGate::Advises)).await;
        while_it_reads_github(&served, |held| {
            held.on = true;
            held.paused = true;
        });
        let body = json!({ "projects": [project_id()] });
        let (status, answer) = served.post(PATH, Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        let held = all_of(&served).project_factory[&project_id()].clone();
        assert_eq!(
            (held.on, held.paused, held.council_gate),
            (true, true, Some(CouncilGate::Decides))
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_gate_turned_off_while_it_reads_github_refuses_the_save() {
        let words = "The council can decide only for a project it advises on. \
                     Choose Advises for softfac0 first.";
        for (path, body) in [
            (path(), decides()),
            (PATH.to_owned(), Some(json!({ "projects": [project_id()] }))),
        ] {
            let served = ready(Some(CouncilGate::Advises)).await;
            while_it_reads_github(&served, |held| held.council_gate = Some(CouncilGate::Off));
            let (status, answer) = served.post(&path, body).await;
            assert_eq!(status, 422, "{path} answered {answer}");
            assert_eq!(answer["error"], json!(words), "{path}");
            assert_eq!(answer["field"], json!("council_gate"), "{path}");
            assert_eq!(gate_of(&served), Some(CouncilGate::Off), "{path}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_projects_page_on_another_machine_has_the_coordinator_read_the_file() {
        let url = format!("https://github.com/{REPO}");
        let fleet = fleet(2, &url, holding(Some(CouncilGate::Advises))).await;
        for served in &fleet {
            members_answer(served);
            seats_ready(served);
        }
        a_file(&fleet[0], REPO, "  review_gate: true\n  review: council\n");
        let (status, answer) = fleet[1].post(&path(), decides()).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(
            answer["error"],
            json!("The council cannot decide for softfac0: its .dw/config.yml sets review.")
        );
        assert_eq!(gate_of(&fleet[0]), Some(CouncilGate::Advises));
        a_file(&fleet[0], REPO, "  review_gate: true\n");
        let (status, answer) = fleet[1].post(&path(), decides()).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(gate_of(&fleet[0]), Some(CouncilGate::Decides));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_machine_that_does_not_coordinate_asks_the_one_that_does() {
        let url = format!("https://github.com/{REPO}");
        let fleet = fleet(2, &url, holding(Some(CouncilGate::Advises))).await;
        for served in &fleet {
            members_answer(served);
            seats_ready(served);
        }
        a_file(&fleet[0], REPO, "  review_gate: true\n");
        let (status, answer) = fleet[1].get(PATH).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["projects"][0]["name"], json!("softfac0"), "{answer}");
        let one = format!("{PATH}?project={}", project_id());
        let (status, answer) = fleet[1].get(&one).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["projects"][0]["name"], json!("softfac0"), "{answer}");
        let unknown = format!("{PATH}?project={}", other_project());
        let (status, answer) = fleet[1].get(&unknown).await;
        assert_eq!(status, 404, "{answer}");
        let body = json!({ "projects": [project_id()] });
        let (status, answer) = fleet[1].post(PATH, Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(gate_of(&fleet[0]), Some(CouncilGate::Decides));
    }
}
