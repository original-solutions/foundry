use foundry_proto::factory::{FactorySettings, HostKind, ProjectFactory};

use super::super::testing::HeldFor;
use super::super::testing::*;
use super::*;
use crate::factory::github::{Claim, FactoryIdentity, IssueHost, newest_claim};
use crate::factory::ledger::events::Event;
use crate::factory::lifecycle::State;
use crate::factory::messages::CUT_SHORT_COMMENT;
use crate::factory::worker::Lost;

fn claim(ctx: &RunContext<'_>, issue: u64, target: Target) -> Result<ClaimOutcome, RunError> {
    super::claim(ctx, &SharedSettings::default(), issue.into(), target)
}

fn advance(ctx: &RunContext<'_>, run: &RunId) -> Result<StartStep, RunError> {
    super::advance(ctx, run, &SharedSettings::default())
}

fn settings(fleet_paused: bool, project_paused: bool) -> super::super::RunSettings {
    super::super::RunSettings {
        fleet: FactorySettings {
            paused: fleet_paused,
            ..FactorySettings::default()
        },
        project: ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            paused: project_paused,
            ..Default::default()
        },
        machines: Vec::new(),
        claim_mode: foundry_proto::factory::TurnMode::Headless,
        director: foundry_proto::settings::DirectorSettings::default(),
    }
}

#[test]
fn a_claim_names_the_machine_in_the_status_comment_by_its_name() {
    let mut rig = Rig::new();
    rig.settings.machines = vec![named_machine(rig.machine, "foundry-w2")];
    claimed(&rig);
    assert!(
        rig.sim
            .comments()
            .iter()
            .any(|c| c.contains("- Machine: foundry-w2\n")),
        "{:?}",
        rig.sim.comments()
    );
}

fn claim_it(rig: &Rig) -> Result<ClaimOutcome, RunError> {
    claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine))
}

fn claimed(rig: &Rig) -> RunId {
    match claim_it(rig).unwrap() {
        ClaimOutcome::Claimed { run } => run,
        other => panic!("expected a claim, got {other:?}"),
    }
}

fn login_identity(bot: Option<&str>) -> FactoryIdentity {
    FactoryIdentity {
        logins: vec![LOGIN.into()],
        bots: bot.map(str::to_string).into_iter().collect(),
    }
}

fn newest(rig: &Rig) -> Option<Claim> {
    let comments = rig.tracker.issue_comments(REPO, ISSUE.into()).unwrap();
    newest_claim(&comments, &login_identity(None))
}

mod claims_paused_by_hand {
    use super::*;

    #[test]
    fn the_fleet_s_pause_and_the_project_s_pause_each_hold_claims_back() {
        assert_eq!(
            claims_paused(&settings(true, false)),
            Some(ClaimPause::Fleet)
        );
        assert_eq!(
            claims_paused(&settings(false, true)),
            Some(ClaimPause::Project)
        );
    }

    #[test]
    fn a_project_pause_beside_a_fleet_pause_changes_nothing() {
        assert_eq!(
            claims_paused(&settings(true, true)),
            claims_paused(&settings(true, false))
        );
    }

    #[test]
    fn turning_the_pause_off_lets_the_held_claim_go_ahead() {
        let mut rig = Rig::new();
        rig.settings = settings(true, false);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped { .. }
        ));
        rig.settings = settings(false, false);
        assert_eq!(claims_paused(&rig.settings), None);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
    }

    #[test]
    fn a_pause_skips_the_claim_with_words_naming_the_setting_that_holds_it() {
        assert_eq!(
            ClaimPause::Fleet.reason(),
            "claims are paused for the fleet"
        );
        assert_eq!(
            ClaimPause::Project.reason(),
            "claims are paused for this project"
        );
        let mut rig = Rig::new();
        rig.settings = settings(false, true);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: ClaimPause::Project.reason().into()
            }
        );
    }

    #[test]
    fn a_paused_claim_writes_nothing_to_github_or_the_ledger() {
        let mut rig = Rig::new();
        rig.settings = settings(false, true);
        let outcome = claim_it(&rig).unwrap();
        assert_eq!(
            outcome,
            ClaimOutcome::Skipped {
                reason: "claims are paused for this project".into()
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn default_settings_pause_nothing() {
        assert_eq!(
            claims_paused(&crate::factory::runs::RunSettings::default()),
            None
        );
    }

    #[test]
    fn a_project_that_is_off_is_still_held_back_by_the_fleet_pause() {
        let mut held = settings(true, false);
        held.project.on = false;
        assert_eq!(claims_paused(&held), Some(ClaimPause::Fleet));
    }

    #[test]
    fn every_combination_of_the_two_pauses_answers_and_the_fleet_s_wins() {
        let table = [
            (false, false, None),
            (true, false, Some(ClaimPause::Fleet)),
            (false, true, Some(ClaimPause::Project)),
            (true, true, Some(ClaimPause::Fleet)),
        ];
        for (fleet, project, wanted) in table {
            assert_eq!(claims_paused(&settings(fleet, project)), wanted);
        }
    }

    #[test]
    fn a_paused_claim_is_no_error() {
        let mut rig = Rig::new();
        rig.settings = settings(true, false);
        assert!(claim_it(&rig).is_ok());
    }
}

mod a_fresh_ready_issue {
    use std::sync::Arc;

    use super::*;
    use crate::factory::github::Hiding;

    #[test]
    fn a_claim_writes_the_comment_the_label_the_assignee_and_the_status_in_order() {
        let rig = Rig::new();
        let run = claimed(&rig);
        assert_eq!(run, run_id(1));
        let writes = rig.sim.writes();
        assert_eq!(writes.len(), 4, "{writes:#?}");
        assert!(writes[0].starts_with("issue comment 8"));
        assert!(writes[0].contains("<!-- foundry:claim "));
        assert!(writes[1].contains("--add-label factory:triage --remove-label factory:ready"));
        assert!(writes[2].ends_with("--add-assignee softfac-bot"));
        assert!(writes[3].starts_with("issue comment 8"));
        assert!(writes[3].contains("**Factory status:** triage"));
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        assert_eq!(rig.sim.assignees(), vec![LOGIN]);
        assert_eq!(
            rig.names(&run),
            vec!["step_changed", "claimed", "state_changed"]
        );
        assert_eq!(rig.steps(&run), vec![format!("approved {LABELED_AT}")]);
    }

    #[test]
    fn a_fresh_claim_names_this_machine_and_the_label_that_began_it() {
        let rig = Rig::new();
        let run = claimed(&rig);
        assert_eq!(
            newest(&rig),
            Some(Claim::Foundry {
                run: run.clone(),
                target: Target::Machine(rig.machine),
                mode: foundry_proto::factory::TurnMode::Headless,
            })
        );
        let events = rig.events(&run);
        assert_eq!(events[0].cause.as_ref().unwrap()["actor"], "tom");
        assert_eq!(events[1].data["machine"], rig.machine.to_string());
        assert_eq!(events[1].data["github_user"], LOGIN);
    }

    #[test]
    fn a_claim_at_a_host_names_its_kind_in_the_marker_and_the_claimed_line() {
        let rig = Rig::new();
        let host = Target::Host(HostKind::Vims);
        let ClaimOutcome::Claimed { run } = claim(&rig.ctx(), ISSUE, host).unwrap() else {
            panic!("a claim");
        };
        let marker = format!("<!-- foundry:claim {run} vims -->");
        let comments = rig.sim.comments();
        assert!(
            comments
                .iter()
                .any(|body| body.trim_end().lines().last() == Some(marker.as_str())),
            "{comments:?}"
        );
        assert_eq!(
            newest(&rig),
            Some(Claim::Foundry {
                run: run.clone(),
                target: host,
                mode: foundry_proto::factory::TurnMode::Headless,
            })
        );
        assert_eq!(rig.events(&run)[1].data["machine"], "vims");
    }

    #[test]
    fn a_refusal_posts_the_comment_moves_the_issue_to_proposed_and_makes_no_run() {
        let rig = Rig::new();
        rig.sim
            .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
        let outcome = claim_it(&rig).unwrap();
        assert_eq!(
            outcome,
            ClaimOutcome::Refused {
                reason: "issue #8 was not approved: factory:ready was not applied by an instructor"
                    .into()
            }
        );
        let comments = rig.sim.comments();
        assert_eq!(comments.len(), 1);
        assert!(comments[0].contains("did not start on this issue"));
        assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_fresh_claim_approves_a_label_the_projects_app_bot_applied() {
        let by_the_bot = || with_the_bot(&approval_answer(LABELED_AT, APP_SLUG, &[]));
        let mut rig = Rig::new();
        rig.project.bot = Some(APP_BOT.into());
        rig.step(&run_id(1), &format!("approved {LABELED_AT}"));
        rig.moved(&run_id(1), State::Ready, State::Triage);
        rig.sim.set_approval(by_the_bot());
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
        let events = rig.events(&run_id(2));
        assert_eq!(events[0].cause.as_ref().unwrap()["actor"], APP_BOT);
        let finished = rig.events(&run_id(1)).pop().unwrap().cause.unwrap();
        assert_eq!(finished["reason"], "new-attempt-started");
        assert_eq!(finished["actor"], APP_BOT);

        let rig = Rig::new();
        rig.sim.set_approval(by_the_bot());
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Refused { .. }
        ));
    }

    #[test]
    fn a_refusal_already_explained_since_the_label_is_not_commented_again() {
        let rig = Rig::new();
        rig.sim
            .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
        claim_it(&rig).unwrap();
        rig.sim.set_labels(&["factory:ready"]);
        claim_it(&rig).unwrap();
        assert_eq!(rig.sim.comments().len(), 1);
        assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
    }

    #[test]
    fn a_refusal_with_no_label_time_is_not_repeated_while_it_is_the_newest_comment() {
        let rig = Rig::new();
        rig.sim.set_approval(
            serde_json::json!({"data": {"repository": {"issue": {
                "timelineItems": {"totalCount": 0, "nodes": []},
                "lastEditedAt": null,
                "editor": null,
                "userContentEdits": {"totalCount": 0, "nodes": []},
            }}}})
            .to_string(),
        );
        claim_it(&rig).unwrap();
        rig.sim.set_labels(&["factory:ready"]);
        claim_it(&rig).unwrap();
        assert_eq!(rig.sim.comments().len(), 1);
    }

    #[test]
    fn a_refusal_pasted_by_another_login_is_still_explained() {
        let posted = {
            let rig = Rig::new();
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            claim_it(&rig).unwrap();
            rig.sim.comments().remove(0)
        };
        let rig = Rig::new();
        rig.sim
            .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
        rig.sim.comment_as("mallory", &posted);
        claim_it(&rig).unwrap();
        let explained = rig
            .sim
            .comments()
            .iter()
            .filter(|c| c.contains("did not start on this issue"))
            .count();
        assert_eq!(explained, 2, "mallory's and the factory's");
    }

    #[test]
    fn a_refusal_after_a_newer_label_is_commented_again() {
        let rig = Rig::new();
        rig.sim
            .set_approval(approval_answer("2026-10-04T10:00:00Z", "mallory", &[]));
        claim_it(&rig).unwrap();
        rig.sim.set_labels(&["factory:ready"]);
        rig.sim
            .set_approval(approval_answer("2026-10-04T23:00:00Z", "mallory", &[]));
        claim_it(&rig).unwrap();
        assert_eq!(rig.sim.comments().len(), 2);
    }

    #[test]
    fn a_short_timeline_after_a_newer_label_is_commented_again() {
        let rig = Rig::new();
        rig.sim
            .set_approval(cut_off_at_label("2026-10-04T10:00:00Z"));
        claim_it(&rig).unwrap();
        rig.sim.set_labels(&["factory:ready"]);
        rig.sim
            .set_approval(cut_off_at_label("2026-10-04T23:00:00Z"));
        claim_it(&rig).unwrap();
        let comments = rig.sim.comments();
        assert_eq!(comments.len(), 2);
        for comment in comments {
            assert!(comment.contains("apply `factory:ready` again"), "{comment}");
            assert!(comment.contains("recent history"), "{comment}");
        }
    }

    fn cut_off_at_label(labeled_at: &str) -> String {
        let mut answer: serde_json::Value =
            serde_json::from_str(&approval_answer(labeled_at, "tom", &[])).unwrap();
        let timeline = &mut answer["data"]["repository"]["issue"]["timelineItems"];
        let later = serde_json::json!({
            "__typename": "LabeledEvent",
            "createdAt": "2026-10-04T23:30:00Z",
            "actor": {"__typename": "User", "login": "eve"},
            "label": {"name": "bug"},
        });
        let nodes = timeline["nodes"].as_array_mut().unwrap();
        nodes.extend((1..crate::factory::github::read::HISTORY_PAGE).map(|_| later.clone()));
        timeline["totalCount"] = serde_json::json!(crate::factory::github::read::HISTORY_PAGE + 5);
        answer.to_string()
    }

    #[test]
    fn an_issue_that_is_assigned_closed_or_not_ready_is_skipped_with_nothing_written() {
        let rig = Rig::new();
        rig.sim.set_assignees(&["someone"]);
        let outcome = claim_it(&rig).unwrap();
        assert_eq!(
            outcome,
            ClaimOutcome::Skipped {
                reason: "issue #8 is already assigned to someone".into()
            }
        );
        let rig = Rig::new();
        rig.sim.set_labels(&["factory:proposed"]);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: "issue #8 is not factory:ready".into()
            }
        );
        let rig = Rig::new();
        rig.sim.set_closed(true);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: "issue #8 is closed".into()
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_ready_issue_postponed_on_its_live_fetch_is_skipped_with_nothing_written() {
        let rig = Rig::new();
        rig.sim.set_labels(&["factory:ready", "Postponed"]);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: "labelled postponed, so it is not claimed".into()
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_postponed_issue_that_is_closed_or_not_ready_keeps_that_reason() {
        let rig = Rig::new();
        rig.sim.set_labels(&["factory:ready", "postponed"]);
        rig.sim.set_closed(true);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: "issue #8 is closed".into()
            }
        );
        let rig = Rig::new();
        rig.sim.set_labels(&["factory:proposed", "postponed"]);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: "issue #8 is not factory:ready".into()
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_claim_that_finds_an_assignee_is_skipped_and_makes_no_run() {
        let rig = Rig::new();
        rig.sim.set_assignees(&["someone", LOGIN]);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped { .. }
        ));
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    pub(super) struct Issues {
        sim: Arc<Sim>,
        known: Vec<(&'static str, u64, &'static str)>,
        hidden: Vec<(&'static str, u64)>,
        unanswered: Vec<(&'static str, u64)>,
        reads: std::sync::Mutex<Vec<String>>,
        attempts: std::sync::Mutex<Vec<String>>,
    }

    impl crate::factory::github::Gh for Issues {
        fn gh(&self, args: &[String]) -> Result<String, crate::factory::github::TrackerError> {
            let args_ref: Vec<&str> = args.iter().map(String::as_str).collect();
            if let ["api", path] = args_ref.as_slice() {
                let is_issue_read = path.strip_prefix("repos/").is_some_and(|rest| {
                    rest.rsplit_once("/issues/").is_some_and(|(_, n)| {
                        !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                    })
                });
                if is_issue_read {
                    self.attempts.lock().unwrap().push((*path).to_string());
                }
                for (repo, number) in &self.unanswered {
                    if *path == format!("repos/{repo}/issues/{number}") {
                        return Err(crate::factory::github::TrackerError::Other {
                            kind: crate::factory::github::OtherKind::NoAnswer,
                            message: "HTTP 502".into(),
                        });
                    }
                }
                for (repo, number) in &self.hidden {
                    if *path == format!("repos/{repo}/issues/{number}") {
                        return Err(crate::factory::github::TrackerError::NotFound {
                            command: format!("gh api {path}"),
                            status: 1,
                            stderr: "gh: Not Found (HTTP 404)".into(),
                        });
                    }
                }
                for (repo, number, state) in &self.known {
                    if *path == format!("repos/{repo}/issues/{number}") {
                        self.reads.lock().unwrap().push((*path).to_string());
                        return Ok(format!("{{\"state\":\"{state}\"}}"));
                    }
                }
            }
            self.sim.gh(args)
        }
    }

    fn rig_with_body(
        body: &str,
        known: Vec<(&'static str, u64, &'static str)>,
    ) -> (Rig, Arc<Issues>) {
        let mut rig = Rig::new();
        rig.sim.set_body(body);
        let issues = answer_issue_reads(&mut rig, known, vec![]);
        (rig, issues)
    }

    pub(super) fn answer_issue_reads(
        rig: &mut Rig,
        known: Vec<(&'static str, u64, &'static str)>,
        unanswered: Vec<(&'static str, u64)>,
    ) -> Arc<Issues> {
        let issues = Arc::new(Issues {
            sim: rig.sim.clone(),
            known,
            hidden: vec![],
            unanswered,
            reads: Default::default(),
            attempts: Default::default(),
        });
        rig.tracker = Hiding::new(issues.clone(), Arc::new(|t: &str| t.to_string()));
        issues
    }

    fn skipped_for(rig: &Rig, reason: &str) {
        assert_eq!(
            claim_it(rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: reason.into()
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    fn blocked_for(rig: &Rig, reason: &str, blockers: &[(&str, u64)]) {
        assert_eq!(
            claim_it(rig).unwrap(),
            ClaimOutcome::Blocked {
                reason: reason.into(),
                blockers: blockers
                    .iter()
                    .map(|&(repo, number)| Blocker {
                        repo: repo.into(),
                        number: number.into(),
                        readable: true,
                    })
                    .collect(),
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_live_body_that_names_an_open_blocker_is_not_claimed() {
        let (rig, _) = rig_with_body("Do it.\n\n## Depends on\n- #9\n", vec![(REPO, 9, "open")]);
        blocked_for(
            &rig,
            "blocked by #9 (from Depends on, add the GitHub link)",
            &[(REPO, 9)],
        );
    }

    #[test]
    fn a_live_body_that_names_an_open_blocker_in_another_repo_is_not_claimed() {
        let (rig, _) = rig_with_body(
            "## Depends on\n- other/repo#3\n",
            vec![("other/repo", 3, "open")],
        );
        blocked_for(
            &rig,
            "blocked by other/repo#3 (from Depends on, add the GitHub link)",
            &[("other/repo", 3)],
        );
    }

    #[test]
    fn a_live_body_with_two_open_and_one_closed_blocker_names_only_the_open_ones() {
        let (rig, _) = rig_with_body(
            "## Depends on\n- #4\n- #6\n- #9\n",
            vec![(REPO, 4, "open"), (REPO, 6, "closed"), (REPO, 9, "open")],
        );
        blocked_for(
            &rig,
            "blocked by #4 (from Depends on, add the GitHub link), #9 (from Depends on, add the GitHub link)",
            &[(REPO, 4), (REPO, 9)],
        );
    }

    #[test]
    fn a_live_body_whose_blocker_cannot_be_read_is_not_claimed() {
        let (rig, _) = rig_with_body("## Depends on\n- #9\n", vec![]);
        assert!(claim_it(&rig).is_err());
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_live_body_whose_blocker_github_hides_is_blocked_as_unreadable() {
        let mut rig = Rig::new();
        rig.sim
            .set_body("## Depends on\n- Trilogy-Care/tc-review-gate#42\n- #9\n");
        let issues = Arc::new(Issues {
            sim: rig.sim.clone(),
            known: vec![(REPO, 9, "closed")],
            hidden: vec![("Trilogy-Care/tc-review-gate", 42)],
            unanswered: vec![],
            reads: Default::default(),
            attempts: Default::default(),
        });
        rig.tracker = Hiding::new(issues.clone(), Arc::new(|t: &str| t.to_string()));
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Blocked {
                reason: "blocked by Trilogy-Care/tc-review-gate#42 (from Depends on, not readable \
                         by the factory's credential)"
                    .into(),
                blockers: vec![Blocker {
                    repo: "Trilogy-Care/tc-review-gate".into(),
                    number: 42.into(),
                    readable: false,
                }],
            }
        );
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
        assert_eq!(issues.reads.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_live_body_with_an_open_blocker_is_skipped_before_approval_is_judged() {
        let (rig, _) = rig_with_body("## Depends on\n- #9\n", vec![(REPO, 9, "open")]);
        rig.sim
            .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
        blocked_for(
            &rig,
            "blocked by #9 (from Depends on, add the GitHub link)",
            &[(REPO, 9)],
        );
    }

    #[test]
    fn a_closed_issue_whose_live_body_names_an_open_blocker_is_skipped_as_closed() {
        let (rig, _) = rig_with_body("## Depends on\n- #9\n", vec![(REPO, 9, "open")]);
        rig.sim.set_closed(true);
        skipped_for(&rig, "issue #8 is closed");
    }

    #[test]
    fn a_live_body_whose_blocker_is_closed_is_claimed() {
        let (rig, _) = rig_with_body("## Depends on\n- #9\n", vec![(REPO, 9, "closed")]);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
    }

    #[test]
    fn a_live_body_with_no_depends_on_is_claimed_and_reads_no_other_issue() {
        let (rig, issues) = rig_with_body("Do it.\n", vec![]);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
        assert!(issues.reads.lock().unwrap().is_empty());
        assert!(issues.attempts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_lost_lease_claims_nothing() {
        let mut rig = Rig::new();
        rig.guard = Box::new(Lost);
        assert!(matches!(
            claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)),
            Err(RunError::LeaseLost(_))
        ));
        assert!(rig.sim.writes().is_empty());
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_comment_that_carries_foundrys_marker_but_was_written_by_someone_else_counts_for_nothing() {
        let rig = Rig::new();
        let run = claimed(&rig);
        rig.sim.comment_as(
            "mallory",
            &crate::factory::github::claim_comment(&run_id(7), &Target::Machine(rig.machine)),
        );
        assert_eq!(
            newest(&rig),
            Some(Claim::Foundry {
                run,
                target: Target::Machine(rig.machine),
                mode: foundry_proto::factory::TurnMode::Headless,
            })
        );
    }
}

mod a_claim_cut_short {
    use super::*;

    #[test]
    fn after_the_comment_leaves_the_issue_ready_and_the_next_claims_comment_is_the_newest() {
        let rig = Rig::new();
        rig.sim.fail("--add-label", 1);
        let first = claim_it(&rig);
        assert!(matches!(first, Err(RunError::Tracker(_))), "{first:?}");
        assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
        assert!(rig.sim.assignees().is_empty());
        assert_eq!(rig.sim.comments().len(), 1);
        assert_eq!(
            newest(&rig),
            Some(Claim::Foundry {
                run: run_id(1),
                target: Target::Machine(rig.machine),
                mode: foundry_proto::factory::TurnMode::Headless,
            })
        );
        assert!(rig.finished(&run_id(1)));
        let run = claimed(&rig);
        assert_eq!(run, run_id(2));
        assert_eq!(rig.sim.comments().len(), 3);
        assert_eq!(
            newest(&rig),
            Some(Claim::Foundry {
                run: run_id(2),
                target: Target::Machine(rig.machine),
                mode: foundry_proto::factory::TurnMode::Headless,
            })
        );
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
    }

    #[test]
    fn is_the_error_when_nothing_was_applied_with_nothing_written() {
        let rig = Rig::new();
        rig.sim.fail("--add-label", 1);
        assert!(claim_it(&rig).is_err());
        let writes = rig.sim.writes();
        assert_eq!(writes.len(), 2, "{writes:#?}");
        assert!(writes[0].contains("foundry:claim"));
        assert!(writes[1].contains("--add-label"));
        assert!(
            rig.ledger
                .issue_runs(REPO, ISSUE.into())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn is_finished_when_github_applied_it_and_says_so_in_the_run_s_ledger() {
        let rig = Rig::new();
        rig.sim.fail("--add-assignee", 1);
        let run = claimed(&rig);
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        assert_eq!(rig.sim.assignees(), vec![LOGIN]);
        assert!(
            rig.steps(&run)
                .contains(&"claim-repaired finished".to_string())
        );
        assert!(!rig.finished(&run));
    }

    #[test]
    fn is_finished_with_a_claim_when_the_assignee_call_fails() {
        let rig = Rig::new();
        rig.sim.fail("--add-assignee", 1);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
    }

    #[test]
    fn adds_the_missing_assignee_when_only_the_labels_moved() {
        let rig = Rig::new();
        rig.sim.set_labels(&["factory:triage"]);
        let run = run_id(1);
        let error = RunError::Invalid("the claim call failed".into());
        repair_claim(&rig.ctx(), ISSUE.into(), &run, LOGIN, error).unwrap();
        assert_eq!(rig.sim.assignees(), vec![LOGIN]);
    }

    #[test]
    fn sets_the_label_when_the_issue_is_ours_but_still_labelled_ready() {
        let rig = Rig::new();
        rig.sim.set_assignees(&[LOGIN]);
        let error = RunError::Invalid("the claim call failed".into());
        repair_claim(&rig.ctx(), ISSUE.into(), &run_id(1), LOGIN, error).unwrap();
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
    }

    #[test]
    fn treats_an_assignee_that_is_another_login_of_the_project_as_ours() {
        let mut rig = Rig::new();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        rig.sim.set_assignees(&[LOGIN]);
        let error = RunError::Invalid("the claim call failed".into());
        repair_claim(&rig.ctx(), ISSUE.into(), &run_id(1), LOGIN, error).unwrap();
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        assert_eq!(rig.sim.assignees(), vec![LOGIN]);
    }

    #[test]
    fn assigns_and_labels_when_both_factory_labels_are_gone_and_nobody_is_assigned() {
        let rig = Rig::new();
        rig.sim.set_labels(&[]);
        let error = RunError::Invalid("the claim call failed".into());
        repair_claim(&rig.ctx(), ISSUE.into(), &run_id(1), LOGIN, error).unwrap();
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        assert_eq!(rig.sim.assignees(), vec![LOGIN]);
    }

    #[test]
    fn releases_the_issue_to_proposed_with_a_comment_when_it_cannot_be_finished() {
        let rig = Rig::new();
        rig.sim.fail("--add-assignee", usize::MAX);
        let outcome = claim_it(&rig);
        assert!(outcome.is_err());
        assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
        assert!(rig.sim.assignees().is_empty());
        assert!(
            rig.sim
                .comments()
                .contains(&format!("{CUT_SHORT_COMMENT}\n\n<!-- softfac -->"))
        );
        assert!(
            rig.steps(&run_id(1))
                .contains(&"claim-repaired released".to_string())
        );
        assert!(rig.finished(&run_id(1)));
    }

    #[test]
    fn is_the_error_with_nothing_written_when_someone_else_is_assigned() {
        let rig = Rig::new();
        rig.sim.set_labels(&["factory:triage"]);
        rig.sim.set_assignees(&["someone"]);
        let error = RunError::Invalid("the claim call failed".into());
        let result = repair_claim(&rig.ctx(), ISSUE.into(), &run_id(1), LOGIN, error);
        assert!(matches!(result, Err(RunError::Invalid(_))));
        assert!(rig.sim.writes().is_empty());
    }

    #[test]
    fn is_the_error_untouched_when_the_issue_cannot_be_read_again() {
        let rig = Rig::new();
        rig.sim.fail("issue view", usize::MAX);
        let error = RunError::Invalid("the claim call failed".into());
        let result = repair_claim(&rig.ctx(), ISSUE.into(), &run_id(1), LOGIN, error);
        assert!(matches!(result, Err(RunError::Invalid(_))));
        assert!(rig.sim.writes().is_empty());
    }

    #[test]
    fn a_claim_that_loses_its_lease_after_the_comment_is_an_error_and_leaves_the_issue_ready_and_the_run_for_the_next_claim()
     {
        let mut rig = Rig::new();
        rig.guard = Box::new(HeldFor::new(5));
        assert!(matches!(
            claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)),
            Err(RunError::LeaseLost(_))
        ));
        assert_eq!(rig.sim.writes().len(), 1);
        assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
        assert!(!rig.finished(&run_id(1)));
    }

    mod a_lease_lost_at_the_re_read {
        use super::*;
        use crate::factory::worker::AlwaysHeld;

        fn the_next_claim_finishes_the_run_and_writes_only_its_own_claim(mut rig: Rig) {
            rig.guard = Box::new(AlwaysHeld(1));
            let before = rig.sim.writes().len();
            assert_eq!(claimed(&rig), run_id(2));
            assert!(rig.finished(&run_id(1)));
            assert!(!rig.finished(&run_id(2)));
            assert_eq!(
                newest(&rig),
                Some(Claim::Foundry {
                    run: run_id(2),
                    target: Target::Machine(rig.machine),
                    mode: foundry_proto::factory::TurnMode::Headless,
                })
            );
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert_eq!(rig.sim.assignees(), vec![LOGIN]);
            let fresh = Rig::new();
            claimed(&fresh);
            let writes = rig.sim.writes();
            assert_eq!(
                writes.len() - before,
                fresh.sim.writes().len(),
                "{writes:#?}"
            );
        }

        #[test]
        fn after_the_comment_leaves_the_run_for_the_next_claim_which_finishes_it() {
            let mut rig = Rig::new();
            rig.guard = Box::new(HeldFor::new(5));
            let result = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine));
            assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
            assert_eq!(rig.sim.writes().len(), 1);
            assert!(!rig.finished(&run_id(1)));
            the_next_claim_finishes_the_run_and_writes_only_its_own_claim(rig);
        }

        #[test]
        fn after_a_failed_label_is_the_lost_lease_and_leaves_the_run_for_the_next_claim() {
            let mut rig = Rig::new();
            rig.sim.fail("--add-label", 1);
            rig.guard = Box::new(HeldFor::new(6));
            let result = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine));
            assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
            let writes = rig.sim.writes();
            assert_eq!(writes.len(), 2, "{writes:#?}");
            assert!(writes[1].contains("--add-label"));
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert!(!rig.finished(&run_id(1)));
            the_next_claim_finishes_the_run_and_writes_only_its_own_claim(rig);
        }
    }
}

mod a_cut_short_claim_whose_issue_left_ready {
    use super::*;
    use crate::factory::worker::AlwaysHeld;

    fn cut_after_the_label() -> Rig {
        let mut rig = Rig::new();
        rig.guard = Box::new(HeldFor::new(6));
        let result = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine));
        assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        assert!(rig.sim.assignees().is_empty());
        rig.guard = Box::new(AlwaysHeld(1));
        rig
    }

    fn cut_at_the_re_read() -> Rig {
        let mut rig = Rig::new();
        rig.sim.fail("--add-label", 1);
        rig.guard = Box::new(HeldFor::new(6));
        let result = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine));
        assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
        assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
        rig.guard = Box::new(AlwaysHeld(1));
        rig
    }

    fn cut_both_ways() -> [Rig; 2] {
        [cut_after_the_label(), cut_at_the_re_read()]
    }

    #[test]
    fn moved_to_proposed_is_finished_with_nothing_written_on_github() {
        for rig in cut_both_ways() {
            let run = run_id(1);
            assert!(!rig.finished(&run));
            rig.sim.set_labels(&["factory:proposed"]);
            let writes = rig.sim.writes().len();
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(matches!(step, StartStep::Released { .. }), "{step:?}");
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes().len(), writes);
            assert!(rig.worker.calls().is_empty());
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["outcome"], "stuck");
            let cause = finished.cause.unwrap();
            assert_eq!(cause["reason"], "claim-cut-short");
            assert_eq!(cause["label"], "factory:proposed");
        }
    }

    #[test]
    fn with_no_factory_label_left_is_finished() {
        for rig in cut_both_ways() {
            let run = run_id(1);
            rig.sim.set_labels(&[]);
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(matches!(step, StartStep::Released { .. }), "{step:?}");
            assert!(rig.finished(&run));
        }
    }

    #[test]
    fn left_at_ready_is_left_for_the_issue_s_next_claim() {
        for rig in cut_both_ways() {
            let run = run_id(1);
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let writes = rig.sim.writes().len();
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(matches!(step, StartStep::Skipped { .. }), "{step:?}");
            assert!(!rig.finished(&run));
            assert_eq!(rig.sim.writes().len(), writes);
            assert_eq!(claimed(&rig), run_id(2));
            assert!(rig.finished(&run));
        }
    }

    #[test]
    fn in_triage_or_building_with_someone_else_assigned_is_wound_up_with_nothing_written() {
        for labels in [["factory:triage"], ["factory:building"]] {
            let rig = cut_after_the_label();
            let run = run_id(1);
            rig.sim.set_labels(&labels);
            rig.sim.set_assignees(&["someone"]);
            let writes = rig.sim.writes().len();
            let step = advance(&rig.ctx(), &run).unwrap();
            assert!(matches!(step, StartStep::Released { .. }), "{step:?}");
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes().len(), writes);
            assert_eq!(rig.sim.labels(), labels);
            assert_eq!(rig.sim.assignees(), ["someone"]);
        }
    }

    #[test]
    fn in_triage_or_building_with_no_other_assignee_is_not_finished() {
        for labels in [["factory:triage"], ["factory:building"]] {
            let rig = cut_after_the_label();
            let run = run_id(1);
            rig.sim.set_labels(&labels);
            let step = advance(&rig.ctx(), &run);
            assert!(!rig.finished(&run));
            if labels == ["factory:building"] {
                assert!(matches!(step, Ok(StartStep::Skipped { .. })), "{step:?}");
            } else {
                assert!(rig.steps(&run).contains(&"claim-assigning".to_string()));
            }
        }
        let rig = cut_at_the_re_read();
        let run = run_id(1);
        rig.sim.set_labels(&["factory:triage"]);
        let _ = advance(&rig.ctx(), &run);
        assert!(!rig.finished(&run));
        assert!(rig.steps(&run).contains(&"claim-assigning".to_string()));
    }

    #[test]
    fn whose_labels_still_hold_ready_triage_or_building_beside_another_is_not_finished() {
        let sets: [&[&str]; 4] = [
            &["factory:ready", "factory:triage"],
            &["factory:triage", "factory:proposed"],
            &["factory:building", "factory:proposed"],
            &["factory:ready", "factory:proposed"],
        ];
        for labels in sets {
            for rig in cut_both_ways() {
                let run = run_id(1);
                rig.sim.set_labels(labels);
                let writes = rig.sim.writes().len();
                let step = advance(&rig.ctx(), &run).unwrap();
                assert!(
                    matches!(step, StartStep::Skipped { .. }),
                    "{labels:?}: {step:?}"
                );
                assert!(!rig.finished(&run), "{labels:?}");
                assert_eq!(rig.sim.writes().len(), writes, "{labels:?}");
            }
        }
    }

    #[test]
    fn the_release_says_the_issue_holds_no_claim_label_and_the_claim_was_not_completed() {
        let rig = cut_after_the_label();
        rig.sim.set_labels(&["factory:proposed"]);
        assert_eq!(
            advance(&rig.ctx(), &run_id(1)).unwrap(),
            StartStep::Released {
                reason: format!(
                    "issue #{ISSUE} holds none of factory:ready, factory:triage or factory:building, and run {} never completed its claim",
                    run_id(1)
                )
            }
        );
    }

    #[test]
    fn taken_over_from_its_claim_comment_and_moved_to_proposed_is_recorded_and_finished() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.sim.set_labels(&["factory:proposed"]);
        rig.foundry_claim(&run, rig.machine);
        let writes = rig.sim.writes().len();
        let step = advance(&rig.ctx(), &run).unwrap();
        assert!(matches!(step, StartStep::Released { .. }), "{step:?}");
        let names = rig.names(&run);
        assert_eq!(names.last().map(String::as_str), Some("finished"));
        assert!(names.contains(&"claimed".to_string()), "{names:?}");
        let finished = rig.events(&run).pop().unwrap();
        assert_eq!(finished.cause.unwrap()["reason"], "claim-cut-short");
        assert_eq!(rig.sim.writes().len(), writes);
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn a_lost_lease_while_reading_the_issue_writes_nothing_and_finishes_nothing() {
        for checks in [0, 1] {
            for mut rig in cut_both_ways() {
                let run = run_id(1);
                rig.sim.set_labels(&["factory:proposed"]);
                let writes = rig.sim.writes().len();
                let events = rig.events(&run).len();
                rig.guard = Box::new(HeldFor::new(checks));
                let result = advance(&rig.ctx(), &run);
                assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
                assert!(!rig.finished(&run));
                assert_eq!(rig.events(&run).len(), events);
                assert_eq!(rig.sim.writes().len(), writes);
            }
        }
    }
}

mod older_runs_of_the_issue {
    use super::*;

    fn unfinished_in(rig: &Rig, run: &RunId, state: State) {
        rig.step(run, &format!("approved {LABELED_AT}"));
        rig.moved(run, State::Ready, State::Triage);
        if state != State::Triage {
            rig.moved(run, State::Triage, state);
        }
    }

    #[test]
    fn a_new_attempt_finishes_every_unfinished_older_run_by_its_last_state_first() {
        let rig = Rig::new();
        unfinished_in(&rig, &run_id(1), State::NeedsInfo);
        unfinished_in(&rig, &run_id(2), State::PrOpen);
        unfinished_in(&rig, &run_id(3), State::Building);
        let run = claimed(&rig);
        assert_eq!(run, run_id(4));
        let outcome = |run: &RunId| rig.events(run).pop().unwrap();
        assert_eq!(outcome(&run_id(1)).data["outcome"], "needs-info");
        assert_eq!(outcome(&run_id(2)).data["outcome"], "pr-open");
        assert_eq!(outcome(&run_id(3)).data["outcome"], "stuck");
        let cause = outcome(&run_id(1)).cause.unwrap();
        assert_eq!(cause["reason"], "new-attempt-started");
        assert_eq!(cause["actor"], "tom");
        assert_eq!(cause["label"], "factory:ready");
        assert!(rig.worker.calls().is_empty());
    }

    #[test]
    fn an_older_run_whose_review_is_running_stops_the_start_before_anything_is_written() {
        let rig = Rig::new();
        unfinished_in(&rig, &run_id(1), State::Building);
        rig.step(
            &run_id(1),
            &format!("review-requested 1 2 {SHA} {}", rig.machine),
        );
        let result = claim_it(&rig);
        assert!(
            matches!(result, Err(RunError::GateRunning { .. })),
            "{result:?}"
        );
        assert_eq!(rig.ledger.issue_runs(REPO, ISSUE.into()).unwrap().len(), 1);
    }

    #[test]
    fn an_older_run_whose_gate_is_running_stops_the_start_before_anything_is_written() {
        let rig = Rig::new();
        unfinished_in(&rig, &run_id(1), State::Building);
        rig.write(
            &run_id(1),
            Event::GateCheckout {
                attempt: 1,
                dir: "/g".into(),
                sha: SHA.into(),
                base_sha: SHA.into(),
            },
        );
        let result = claim_it(&rig);
        assert!(matches!(result, Err(RunError::GateRunning { .. })));
        assert!(rig.sim.writes().is_empty());
        assert!(!rig.finished(&run_id(1)));
        assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
    }
}

mod an_issue_whose_pull_request_merged {
    use super::*;
    use crate::factory::worker::AlwaysHeld;

    #[test]
    fn is_told_and_moved_only_while_the_lease_is_held() {
        let mut rig = Rig::new();
        rig.write(
            &run_id(1),
            Event::PrOpened {
                pr: 12,
                url: format!("https://github.com/{REPO}/pull/12"),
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
        rig.guard = Box::new(HeldFor::new(1));
        let lost = claim_it(&rig);
        assert!(matches!(lost, Err(RunError::LeaseLost(_))), "{lost:?}");
        assert!(rig.sim.writes().is_empty(), "{:?}", rig.sim.writes());

        rig.guard = Box::new(AlwaysHeld(1));
        let held = claim_it(&rig).unwrap();
        assert!(matches!(held, ClaimOutcome::Refused { .. }), "{held:?}");
        assert_eq!(rig.sim.labels(), ["factory:proposed"]);
        assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
    }
}

mod a_closed_issue {
    use super::*;

    fn unfinished(rig: &Rig, run: &RunId, state: State) {
        rig.step(run, &format!("approved {LABELED_AT}"));
        rig.moved(run, State::Ready, State::Triage);
        if state != State::Triage {
            rig.moved(run, State::Triage, state);
        }
    }

    fn launched(rig: &Rig, run: &RunId, workspace: u128) {
        let id = uuid::Uuid::from_u128(workspace);
        rig.step(run, &format!("workspace-created {id}"));
        rig.write(
            run,
            Event::SessionLaunched {
                thread_id: uuid::Uuid::from_u128(workspace + 1).to_string(),
                worktree: Some(id.to_string()),
                branch: None,
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: None,
                title: None,
            },
        );
    }

    #[test]
    fn ends_every_unfinished_run_of_it_oldest_first_and_writes_nothing_on_github() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::Building);
        launched(&rig, &run_id(1), 0xa0);
        unfinished(&rig, &run_id(2), State::NeedsInfo);
        rig.sim.set_closed(true);
        let outcome = claim_it(&rig).unwrap();
        assert_eq!(
            outcome,
            ClaimOutcome::Abandoned {
                may_have_session: vec![],
                error: None
            }
        );
        assert_eq!(
            rig.events(&run_id(1)).pop().unwrap().data["outcome"],
            "stuck"
        );
        assert_eq!(
            rig.events(&run_id(2)).pop().unwrap().data["outcome"],
            "needs-info"
        );
        assert!(rig.sim.writes().is_empty());
        assert_eq!(rig.worker.calls().len(), 1);
    }

    #[test]
    fn never_ends_a_run_whose_gate_is_running_and_then_ends_none_of_them() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::Building);
        unfinished(&rig, &run_id(2), State::Building);
        rig.write(
            &run_id(2),
            Event::GateCheckout {
                attempt: 1,
                dir: "/g".into(),
                sha: SHA.into(),
                base_sha: SHA.into(),
            },
        );
        rig.sim.set_closed(true);
        assert!(matches!(claim_it(&rig), Err(RunError::GateRunning { .. })));
        assert!(!rig.finished(&run_id(1)));
        assert!(!rig.finished(&run_id(2)));
    }

    #[test]
    fn leaves_a_pr_open_run_and_a_run_whose_own_merge_closed_it_alone() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::PrOpen);
        unfinished(&rig, &run_id(2), State::Building);
        rig.write(
            &run_id(2),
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
                head: "fac/8-2".into(),
                base: "main".into(),
                cross: false,
            },
        );
        rig.sim.set_closed(true);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Skipped {
                reason: "issue #8 is closed".into()
            }
        );
        assert!(!rig.finished(&run_id(1)));
        assert!(!rig.finished(&run_id(2)));
    }

    #[test]
    fn ends_a_run_whose_pull_request_was_closed_unmerged() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::Building);
        rig.write(
            &run_id(1),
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
        rig.sim.set_closed(true);
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Abandoned { .. }
        ));
        assert!(rig.finished(&run_id(1)));
    }

    #[test]
    fn with_a_launch_sent_and_no_thread_recorded_says_a_session_may_exist() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::Triage);
        rig.step(
            &run_id(1),
            &format!("workspace-created {}", uuid::Uuid::from_u128(0xa0)),
        );
        rig.step(&run_id(1), "launch-sending");
        rig.sim.set_closed(true);
        assert_eq!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Abandoned {
                may_have_session: vec![run_id(1)],
                error: None
            }
        );
    }

    #[test]
    fn whose_archive_fails_is_an_error_with_nothing_written_and_the_next_call_ends_it() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::Building);
        launched(&rig, &run_id(1), 0xa0);
        rig.sim.set_closed(true);
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                "gone".into(),
            )));
        assert!(claim_it(&rig).is_err());
        assert!(!rig.finished(&run_id(1)));
        assert!(rig.sim.writes().is_empty());
        assert!(matches!(
            claim_it(&rig).unwrap(),
            ClaimOutcome::Abandoned { .. }
        ));
        assert!(rig.finished(&run_id(1)));
    }

    #[test]
    fn whose_later_run_fails_to_end_still_names_the_runs_it_ended_with_the_error() {
        let rig = Rig::new();
        unfinished(&rig, &run_id(1), State::Triage);
        unfinished(&rig, &run_id(2), State::Building);
        launched(&rig, &run_id(2), 0xb0);
        rig.sim.set_closed(true);
        rig.worker
            .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
                "gone".into(),
            )));
        let outcome = claim_it(&rig).unwrap();
        match outcome {
            ClaimOutcome::Abandoned {
                may_have_session,
                error,
            } => {
                assert!(may_have_session.is_empty());
                assert!(error.unwrap().contains("gone"));
            }
            other => panic!("{other:?}"),
        }
        assert!(rig.finished(&run_id(1)));
        assert!(!rig.finished(&run_id(2)));
    }
}

#[test]
fn a_call_to_the_worker_is_never_made_by_a_claim() {
    let rig = Rig::new();
    claimed(&rig);
    assert!(rig.worker.calls().is_empty());
}

#[test]
fn a_lease_lost_between_the_steps_of_a_claim_stops_it_there() {
    let table = [
        (4, 0, "factory:ready"),
        (5, 1, "factory:ready"),
        (6, 2, "factory:triage"),
        (7, 3, "factory:triage"),
    ];
    for (checks, writes, label) in table {
        let mut rig = Rig::new();
        rig.guard = Box::new(HeldFor::new(checks));
        let result = claim_it(&rig);
        assert!(
            matches!(result, Err(RunError::LeaseLost(_))),
            "{checks}: {result:?}"
        );
        assert_eq!(rig.sim.writes().len(), writes, "{checks}");
        assert_eq!(rig.sim.labels(), vec![label], "{checks}");
        assert!(rig.worker.calls().is_empty());
    }
}

mod the_launch {
    use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
    use foundry_proto::record::{Record, Terminal};
    use foundry_proto::state::{SessionState, TerminalState};

    use super::super::super::testing::*;
    use super::super::*;
    use super::{advance, claim};
    use crate::factory::ledger::events::Event;
    use crate::factory::lifecycle::approval::Refusal;
    use crate::factory::messages::{
        CANNOT_CONFIRM, LAUNCH_FAILED, Message, ResumeFrom, TEXT_CHANGED,
    };
    use crate::factory::worker::{Call, HostCall, Lost, StoreView, WorkerError};
    use crate::sessions::factory::{BODY_PATH, SendRefused};
    use crate::workspaces::{Checkout, FactoryTag, Setup};

    fn ws_id() -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(0xa11))
    }

    fn setup_terminal() -> TerminalId {
        TerminalId(uuid::Uuid::from_u128(0x7e))
    }

    fn session() -> SessionId {
        SessionId(uuid::Uuid::from_u128(0x5e5))
    }

    fn elsewhere() -> MachineId {
        MachineId(uuid::Uuid::from_u128(0x77))
    }

    fn terminal_record(
        owner: MachineId,
        state: TerminalState,
        exit_code: Option<i32>,
    ) -> Record<Terminal> {
        Record {
            owner,
            version: 1,
            deleted: false,
            body: Terminal {
                id: setup_terminal(),
                workspace: ws_id(),
                state,
                exit_code,
            },
        }
    }

    fn show_workspace(rig: &mut Rig) {
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
            .build();
    }

    fn show_setup(rig: &mut Rig, state: TerminalState, code: Option<i32>) {
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(
                workspace_record(rig.machine, ws_id(), "fac/8-1")
                    .with(|w| w.setup = Some(setup_terminal())),
            )
            .terminal(terminal_record(rig.machine, state, code))
            .build();
    }

    fn pass(rig: &Rig, run: &RunId) -> StartStep {
        advance(&rig.ctx(), run).unwrap()
    }

    fn claimed_rig() -> (Rig, RunId) {
        let rig = Rig::new();
        rig.worker.on_create(Ok(ws_id()));
        rig.worker.on_start_session(Ok(session()));
        let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
            ClaimOutcome::Claimed { run } => run,
            other => panic!("{other:?}"),
        };
        (rig, run)
    }

    fn claim_run(rig: &Rig) -> RunId {
        match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
            ClaimOutcome::Claimed { run } => run,
            other => panic!("{other:?}"),
        }
    }

    fn workspace_shown() -> (Rig, RunId) {
        let (mut rig, run) = claimed_rig();
        assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
        show_workspace(&mut rig);
        (rig, run)
    }

    #[test]
    fn an_assignee_that_is_another_login_of_the_project_is_the_factorys() {
        let (mut rig, run) = claimed_rig();
        rig.project.fleet_login = "second".into();
        rig.project.logins = vec![LOGIN.into(), "second".into()];
        assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
    }

    fn started() -> (Rig, RunId) {
        let (rig, run) = workspace_shown();
        assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
        (rig, run)
    }

    fn calls(rig: &Rig) -> Vec<Call> {
        rig.worker.calls()
    }

    fn creates(rig: &Rig) -> Vec<Call> {
        calls(rig)
            .into_iter()
            .filter(|call| matches!(call, Call::Create { .. }))
            .collect()
    }

    fn start_sessions(rig: &Rig) -> Vec<Call> {
        calls(rig)
            .into_iter()
            .filter(|call| matches!(call, Call::StartSession { .. }))
            .collect()
    }

    fn stuck_comment(rig: &Rig) -> String {
        rig.sim
            .comments()
            .into_iter()
            .find(|comment| comment.contains("could not finish this issue"))
            .expect("a stuck comment")
    }

    #[test]
    fn claims_launches_the_session_and_moves_the_issue_to_building() {
        let (rig, run) = workspace_shown();
        assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
        match &start_sessions(&rig)[..] {
            [Call::StartSession { first, login, .. }] => {
                assert_eq!(first, &launch_message());
                assert_eq!(login, LOGIN);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(rig.sim.labels(), vec!["factory:building"]);
        assert_eq!(rig.sim.assignees(), vec![LOGIN]);
        assert!(
            rig.sim
                .writes()
                .iter()
                .any(|write| write.contains("**Factory status:** building"))
        );
        let names = rig.names(&run);
        let launched = names.iter().position(|n| n == "session_launched").unwrap();
        let building = names.iter().rposition(|n| n == "state_changed").unwrap();
        assert!(launched < building, "{names:?}");
        let last = rig.events(&run).into_iter().last().unwrap();
        assert_eq!(last.data["to"], "building");
        assert!(!rig.finished(&run));
    }

    #[test]
    fn with_review_gate_on_the_launch_says_the_factory_reviews_the_pull_request() {
        let (mut rig, run) = workspace_shown();
        rig.config.review_gate = true;
        assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
        match &start_sessions(&rig)[..] {
            [Call::StartSession { first, .. }] => {
                assert_eq!(first, &messages::reviewed(launch_message(), true));
                assert_ne!(first, &launch_message());
            }
            other => panic!("{other:?}"),
        }
    }

    fn launch_message() -> Message {
        messages::launch(REPO, ISSUE.into(), LOGIN, None, BODY_PATH)
    }

    mod project_builder {
        use super::*;

        fn launched(claimed_with: &str, later: &str) -> (Vec<String>, Message) {
            let mut rig = Rig::new();
            rig.settings.project.builder = claimed_with.into();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            let run = claim_run(&rig);
            rig.settings.project.builder = later.into();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            show_workspace(&mut rig);
            pass(&rig, &run);
            let steps = rig
                .steps(&run)
                .into_iter()
                .filter(|step| step.starts_with("builder"))
                .collect();
            assert_eq!(rig.worker.started_builders(), [claimed_with]);
            match start_sessions(&rig).remove(0) {
                Call::StartSession { first, .. } => (steps, first),
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_run_is_launched_with_the_builder_it_was_claimed_with() {
            let (steps, first) = launched("acme-build", "other-build");
            assert_eq!(steps, ["builder acme-build"]);
            assert_eq!(
                first.line,
                format!("/acme-build {REPO}#{ISSUE} {BODY_PATH}")
            );
            assert_eq!(first.body, launch_message().body);
        }

        #[test]
        fn a_run_claimed_with_no_builder_is_launched_as_before_and_records_none() {
            assert_eq!(launched("", "acme-build"), (vec![], launch_message()));
        }
    }

    mod factory_build_session {
        use super::*;
        use foundry_proto::messages::FACTORY_RUN_SINCE;

        fn shown_speaking(rig: &mut Rig, protocol: u16) {
            rig.view = StoreView::builder()
                .online(rig.machine)
                .speaks(rig.machine, protocol)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .build();
        }

        #[test]
        fn a_launch_on_a_machine_that_speaks_factory_run_names_its_run() {
            let (mut rig, run) = workspace_shown();
            shown_speaking(&mut rig, FACTORY_RUN_SINCE);
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(rig.worker.started_runs(), [Some(run)]);
        }

        #[test]
        fn a_launch_on_an_older_machine_names_no_run() {
            let (mut rig, run) = workspace_shown();
            shown_speaking(&mut rig, FACTORY_RUN_SINCE - 1);
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(rig.worker.started_runs(), [None]);
        }

        #[test]
        fn a_launch_on_a_machine_whose_protocol_is_unknown_names_no_run() {
            let (mut rig, run) = workspace_shown();
            rig.view = StoreView::builder()
                .online(rig.machine)
                .protocol_unknown(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(rig.worker.started_runs(), [None]);
        }
    }

    mod codex_builds;

    mod whole_suite_elsewhere {
        use super::*;
        use foundry_proto::messages::SUITE_ELSEWHERE_SINCE;

        fn told(
            review: bool,
            speaks: impl Fn(
                MachineId,
                crate::factory::worker::FleetViewBuilder,
            ) -> crate::factory::worker::FleetViewBuilder,
        ) -> Vec<bool> {
            let (mut rig, run) = workspace_shown();
            rig.config.review_gate = review;
            let view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"));
            rig.view = speaks(rig.machine, view).build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            rig.worker.started_suites_elsewhere()
        }

        #[test]
        fn a_launch_with_review_on_is_told() {
            let told = told(true, |m, view| view.speaks(m, SUITE_ELSEWHERE_SINCE));
            assert_eq!(told, [true]);
        }

        #[test]
        fn a_launch_with_review_off_is_not_told() {
            let told = told(false, |m, view| view.speaks(m, SUITE_ELSEWHERE_SINCE));
            assert_eq!(told, [false]);
        }

        #[test]
        fn a_launch_on_an_older_machine_starts_and_is_not_told() {
            let told = told(true, |m, view| view.speaks(m, SUITE_ELSEWHERE_SINCE - 1));
            assert_eq!(told, [false]);
        }

        #[test]
        fn a_launch_on_a_machine_whose_protocol_is_unknown_starts_and_is_not_told() {
            let told = told(true, |m, view| view.protocol_unknown(m));
            assert_eq!(told, [false]);
        }
    }

    mod each_run_as_its_own_hosts_login {
        use super::*;
        use foundry_proto::factory::HostKind;

        const HOST_LOGIN: &str = "vims-login";

        fn vims() -> Target {
            Target::Host(HostKind::Vims)
        }

        fn two_logins() -> Rig {
            let mut rig = Rig::new();
            rig.project.host = Some(HostKind::Vims);
            rig.project.host_login = Some(HOST_LOGIN.into());
            rig.worker.takes_hosts().on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            rig
        }

        fn claimed_at(rig: &Rig, target: Target) -> RunId {
            match claim(&rig.ctx(), ISSUE, target).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            }
        }

        fn claimed_as(rig: &Rig, run: &RunId) -> String {
            let events = rig.events(run);
            let claimed = events
                .iter()
                .find(|event| event.event == "claimed")
                .expect("a claimed line");
            claimed.data["github_user"].as_str().unwrap().to_owned()
        }

        #[test]
        fn a_vims_claim_whose_assignee_call_fails_is_repaired_as_the_hosts_login() {
            let rig = two_logins();
            rig.sim.fail("--add-assignee", 1);
            claimed_at(&rig, vims());
            assert_eq!(rig.sim.assignees(), vec![HOST_LOGIN]);
        }

        #[test]
        fn a_vims_claim_cut_short_after_the_label_is_assigned_as_the_hosts_login_after_a_logins_edit()
         {
            let mut rig = two_logins();
            rig.guard = Box::new(HeldFor::new(6));
            assert!(matches!(
                claim(&rig.ctx(), ISSUE, vims()),
                Err(RunError::LeaseLost(_))
            ));
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(rig.sim.assignees().is_empty());
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            let run = run_id(1);
            rig.project.host = None;
            rig.project.finishing.insert(run.clone(), HostKind::Vims);
            rig.project.fleet_login = "edited".into();
            rig.project.logins = vec!["edited".into()];
            pass(&rig, &run);
            assert_eq!(rig.sim.assignees(), vec![HOST_LOGIN]);
            assert!(rig.steps(&run).contains(&"claim-assigning".to_string()));
        }

        #[test]
        fn a_claim_on_vims_is_recorded_and_assigned_as_the_hosts_login() {
            let rig = two_logins();
            let run = claimed_at(&rig, vims());
            assert_eq!(claimed_as(&rig, &run), HOST_LOGIN);
            assert_eq!(rig.sim.assignees(), vec![HOST_LOGIN]);
        }

        #[test]
        fn a_claim_on_the_fleet_is_recorded_and_assigned_as_the_fleets_login() {
            let rig = two_logins();
            let run = claimed_at(&rig, Target::Machine(rig.machine));
            assert_eq!(claimed_as(&rig, &run), LOGIN);
            assert_eq!(rig.sim.assignees(), vec![LOGIN]);
        }

        #[test]
        fn a_launch_on_vims_names_the_hosts_login_and_its_session_acts_as_it() {
            let mut rig = two_logins();
            let run = claimed_at(&rig, vims());
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            rig.view = StoreView::builder()
                .online(elsewhere())
                .workspace(workspace_record(elsewhere(), ws_id(), "fac/8-1"))
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, login, .. }] => {
                    assert_eq!(
                        first,
                        &messages::launch(REPO, ISSUE.into(), HOST_LOGIN, None, BODY_PATH)
                    );
                    assert_eq!(login, HOST_LOGIN);
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_launch_on_the_fleet_names_the_fleets_login() {
            let mut rig = two_logins();
            let run = claimed_at(&rig, Target::Machine(rig.machine));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            show_workspace(&mut rig);
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, login, .. }] => {
                    assert_eq!(first, &launch_message());
                    assert_eq!(login, LOGIN);
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_finishing_vims_claim_by_the_hosts_login_is_taken_over_as_it_after_a_logins_edit() {
            let mut rig = two_logins();
            rig.project.host = None;
            rig.project.fleet_login = "edited".into();
            rig.project.logins = vec!["edited".into()];
            rig.project.finishing.insert(run_id(1), HostKind::Vims);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[HOST_LOGIN]);
            rig.sim.comment_as(
                HOST_LOGIN,
                &crate::factory::github::claim_comment(&run_id(1), &vims()),
            );
            let step = advance(&rig.ctx(), &run_id(1));
            assert!(!matches!(&step, Ok(StartStep::Skipped { .. })), "{step:?}");
            assert_eq!(claimed_as(&rig, &run_id(1)), HOST_LOGIN);
        }

        #[test]
        fn a_claim_marker_by_a_third_login_is_not_the_factorys() {
            let mut rig = two_logins();
            rig.project.host = None;
            rig.project.finishing.insert(run_id(1), HostKind::Vims);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[HOST_LOGIN]);
            rig.sim.comment_as(
                "mallory",
                &crate::factory::github::claim_comment(&run_id(1), &vims()),
            );
            let step = advance(&rig.ctx(), &run_id(1));
            assert!(matches!(&step, Ok(StartStep::Skipped { .. })), "{step:?}");
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
        }
    }

    mod the_build_workspace {
        use super::*;

        #[test]
        fn is_asked_for_on_the_machine_the_claim_names_by_the_runs_name() {
            let (rig, run) = claimed_rig();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(
                calls(&rig),
                vec![Call::Create {
                    target: Target::Machine(rig.machine),
                    request: crate::factory::worker::CreateWorkspace {
                        project: project_id(),
                        name: "fac/8-1".into(),
                        checkout: Checkout::NewBranch {
                            base: "main".into(),
                            branch: Some("fac/8-1".into()),
                        },
                        setup: Setup::Own,
                        tag: FactoryTag {
                            project: project_id(),
                            run: run.to_string(),
                        },
                        turn_mode: Default::default(),
                        login: None,
                    },
                }]
            );
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        }

        #[test]
        fn is_recorded_before_it_is_asked_for_and_its_answer_after() {
            let rig = Rig::new();
            rig.worker
                .on_create(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_create(Ok(ws_id()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            assert!(advance(&rig.ctx(), &run).is_err());
            let steps = rig.steps(&run);
            assert!(steps.contains(&"workspace-requested fac/8-1".to_string()));
            assert!(!steps.iter().any(|s| s.starts_with("workspace-created")));
            pass(&rig, &run);
            assert!(
                rig.steps(&run)
                    .contains(&format!("workspace-created {}", ws_id()))
            );
        }

        #[test]
        fn a_create_whose_record_arrives_a_pass_later_is_not_asked_for_twice() {
            let (mut rig, run) = claimed_rig();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(creates(&rig).len(), 1);
            show_workspace(&mut rig);
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(creates(&rig).len(), 1);
        }

        #[test]
        fn a_create_that_failed_with_no_answer_is_asked_again_next_pass() {
            let rig = Rig::new();
            rig.worker
                .on_create(Err(WorkerError::Unreachable("down".into())));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            assert!(matches!(
                advance(&rig.ctx(), &run),
                Err(RunError::Worker(WorkerError::Unreachable(_)))
            ));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(creates(&rig).len(), 2);
            let both = creates(&rig);
            assert_eq!(both[0], both[1]);
        }

        #[test]
        fn one_the_fleet_already_shows_is_found_before_any_create() {
            let (mut rig, run) = claimed_rig();
            show_setup(&mut rig, TerminalState::Exited, Some(0));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(creates(&rig).is_empty());
            assert!(
                rig.steps(&run)
                    .contains(&format!("workspace-created {}", ws_id()))
            );
        }
    }

    mod turn_mode {
        use super::super::newest;
        use super::*;
        use crate::factory::github::claim_comment_in;
        use crate::factory::runs::turn_mode;
        use foundry_proto::factory::{HostKind, TurnMode};

        fn on_vims(claim_mode: TurnMode) -> Rig {
            let mut rig = Rig::new();
            rig.project.host = Some(HostKind::Vims);
            rig.settings.claim_mode = claim_mode;
            rig.worker.on_create(Ok(ws_id()));
            rig
        }

        fn claimed_at(rig: &Rig, target: Target) -> RunId {
            match claim(&rig.ctx(), ISSUE, target).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            }
        }

        fn created_mode(rig: &Rig) -> TurnMode {
            match &creates(rig)[..] {
                [Call::Create { request, .. }] => request.turn_mode,
                other => panic!("{other:?}"),
            }
        }

        fn vims() -> Target {
            Target::Host(HostKind::Vims)
        }

        #[test]
        fn a_claim_with_relay_on_is_relay_in_its_marker_its_ledger_and_its_create() {
            let rig = on_vims(TurnMode::Relay);
            let run = claimed_at(&rig, vims());
            let marker = format!("<!-- foundry:claim {run} vims relay -->");
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .any(|body| body.trim_end().lines().last() == Some(marker.as_str())),
                "{:?}",
                rig.sim.comments()
            );
            assert_eq!(
                newest(&rig),
                Some(Claim::Foundry {
                    run: run.clone(),
                    target: vims(),
                    mode: TurnMode::Relay,
                })
            );
            assert_eq!(turn_mode(&rig.events(&run)), TurnMode::Relay);
            let _ = advance(&rig.ctx(), &run);
            assert_eq!(created_mode(&rig), TurnMode::Relay);
        }

        #[test]
        fn a_claim_with_relay_off_is_headless_and_its_marker_has_no_third_word() {
            let rig = on_vims(TurnMode::Headless);
            let run = claimed_at(&rig, vims());
            let marker = format!("<!-- foundry:claim {run} vims -->");
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .any(|body| body.trim_end().lines().last() == Some(marker.as_str()))
            );
            assert_eq!(turn_mode(&rig.events(&run)), TurnMode::Headless);
            let _ = advance(&rig.ctx(), &run);
            assert_eq!(created_mode(&rig), TurnMode::Headless);
        }

        #[test]
        fn a_claim_at_a_machine_is_headless_whatever_relay_says() {
            let rig = on_vims(TurnMode::Relay);
            let run = claimed_at(&rig, Target::Machine(rig.machine));
            assert_eq!(turn_mode(&rig.events(&run)), TurnMode::Headless);
            assert_eq!(
                newest(&rig),
                Some(Claim::Foundry {
                    run,
                    target: Target::Machine(rig.machine),
                    mode: TurnMode::Headless,
                })
            );
        }

        #[test]
        fn relay_turned_off_after_the_claim_leaves_the_run_on_the_relay() {
            let mut rig = on_vims(TurnMode::Relay);
            let run = claimed_at(&rig, vims());
            rig.settings.claim_mode = TurnMode::Headless;
            let _ = advance(&rig.ctx(), &run);
            assert_eq!(created_mode(&rig), TurnMode::Relay);
        }

        #[test]
        fn a_new_holder_with_no_events_reads_the_mode_from_the_claim_marker() {
            let rig = on_vims(TurnMode::Headless);
            let run = run_id(1);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim
                .comment_as(LOGIN, &claim_comment_in(&run, &vims(), TurnMode::Relay));
            let _ = advance(&rig.ctx(), &run);
            assert_eq!(turn_mode(&rig.events(&run)), TurnMode::Relay);
            assert_eq!(created_mode(&rig), TurnMode::Relay);
        }

        #[test]
        fn a_new_holder_reading_a_headless_marker_stays_headless() {
            let rig = on_vims(TurnMode::Relay);
            let run = run_id(1);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim
                .comment_as(LOGIN, &claim_comment_in(&run, &vims(), TurnMode::Headless));
            let _ = advance(&rig.ctx(), &run);
            assert_eq!(turn_mode(&rig.events(&run)), TurnMode::Headless);
            assert_eq!(created_mode(&rig), TurnMode::Headless);
        }

        fn mode_is_the_first_line(rig: &Rig, run: &RunId) {
            let events = rig.events(run);
            let first = events
                .first()
                .and_then(crate::factory::runs::progress::step_text);
            assert_eq!(first.as_deref(), Some("turn-mode relay"), "{events:?}");
            assert!(
                events.iter().any(|event| event.event == "claimed"),
                "{events:?}"
            );
        }

        #[test]
        fn a_claim_on_the_relay_writes_its_mode_as_the_run_s_first_line() {
            let rig = on_vims(TurnMode::Relay);
            let run = claimed_at(&rig, vims());
            mode_is_the_first_line(&rig, &run);
        }

        #[test]
        fn a_new_holder_writes_the_marker_s_relay_mode_as_the_run_s_first_line() {
            let rig = on_vims(TurnMode::Headless);
            let run = run_id(1);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim
                .comment_as(LOGIN, &claim_comment_in(&run, &vims(), TurnMode::Relay));
            let _ = advance(&rig.ctx(), &run);
            mode_is_the_first_line(&rig, &run);
        }
    }

    mod a_claim_with_no_run_events {
        use super::*;

        fn taken_over(rig: &Rig, claim_machine: MachineId) -> RunId {
            let run = run_id(1);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.foundry_claim(&run, claim_machine);
            run
        }

        #[test]
        fn is_launched_on_the_machine_its_comment_names() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            match &creates(&rig)[..] {
                [Call::Create { target, request }] => {
                    assert_eq!(*target, Target::Machine(elsewhere()));
                    assert_eq!(request.name, "fac/8-1");
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn records_what_it_learned_before_it_acts() {
            let rig = Rig::new();
            rig.worker
                .on_create(Err(WorkerError::Unreachable("down".into())));
            let run = taken_over(&rig, elsewhere());
            assert!(advance(&rig.ctx(), &run).is_err());
            let events = rig.events(&run);
            let claimed = events.iter().find(|e| e.event == "claimed").unwrap();
            assert_eq!(claimed.data["machine"], elsewhere().to_string());
            assert_eq!(claimed.data["github_user"], LOGIN);
            assert_eq!(
                rig.steps(&run)[0],
                format!("approved {LABELED_AT}"),
                "{:?}",
                rig.steps(&run)
            );
            assert!(events.iter().any(|e| e.event == "state_changed"));
        }

        #[test]
        fn with_a_build_workspace_is_carried_on_without_a_create() {
            let mut rig = Rig::new();
            rig.worker.on_start_session(Ok(session()));
            let run = taken_over(&rig, rig.machine);
            show_setup(&mut rig, TerminalState::Exited, Some(0));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(creates(&rig).is_empty());
        }

        #[test]
        fn a_comment_by_someone_else_is_no_claim() {
            let rig = Rig::new();
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim.comment_as(
                "mallory",
                &crate::factory::github::claim_comment(&run_id(1), &Target::Machine(elsewhere())),
            );
            let step = pass(&rig, &run_id(1));
            assert!(matches!(step, StartStep::Skipped { .. }));
            assert!(calls(&rig).is_empty());
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
        }

        #[test]
        fn a_claim_that_names_another_run_leaves_this_one_alone() {
            let rig = Rig::new();
            taken_over(&rig, rig.machine);
            rig.foundry_claim(&run_id(2), rig.machine);
            let step = pass(&rig, &run_id(1));
            assert!(matches!(step, StartStep::Skipped { .. }));
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_foreign_claim_is_left_alone() {
            let rig = Rig::new();
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim
                .comment_as(LOGIN, "Claimed.\n\n<!-- softfac:claim mac-mini -->");
            let step = pass(&rig, &run_id(1));
            assert!(matches!(step, StartStep::Skipped { .. }));
            assert!(calls(&rig).is_empty());
            assert!(rig.sim.writes().is_empty());
        }

        #[test]
        fn a_claim_at_a_host_is_left_alone_as_another_factorys() {
            let rig = Rig::new();
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim.comment_as(
                LOGIN,
                &crate::factory::github::claim_comment(
                    &run_id(1),
                    &Target::Host(foundry_proto::factory::HostKind::Vims),
                ),
            );
            let step = pass(&rig, &run_id(1));
            assert_eq!(
                step,
                StartStep::Skipped {
                    reason: "the issue's newest claim is another factory's".into()
                }
            );
            assert!(calls(&rig).is_empty());
            assert!(rig.sim.writes().is_empty());
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
        }

        #[test]
        fn a_claim_at_the_projects_own_host_is_taken_over() {
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim.comment_as(
                LOGIN,
                &crate::factory::github::claim_comment(
                    &run_id(1),
                    &Target::Host(foundry_proto::factory::HostKind::Vims),
                ),
            );
            let step = advance(&rig.ctx(), &run_id(1));
            assert!(
                !matches!(&step, Ok(StartStep::Skipped { reason }) if reason.contains("another factory's")),
                "{step:?}"
            );
        }

        fn finishing_on_vims(rig: &mut Rig, attempt: u32) {
            rig.project.host = None;
            rig.project
                .finishing
                .insert(run_id(1), foundry_proto::factory::HostKind::Vims);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.sim.comment_as(
                LOGIN,
                &crate::factory::github::claim_comment(
                    &run_id(attempt),
                    &Target::Host(foundry_proto::factory::HostKind::Vims),
                ),
            );
        }

        #[test]
        fn a_vims_claim_of_a_run_still_finishing_on_vims_is_taken_over_with_the_switch_off() {
            let mut rig = Rig::new();
            finishing_on_vims(&mut rig, 1);
            let step = advance(&rig.ctx(), &run_id(1));
            assert!(
                !matches!(&step, Ok(StartStep::Skipped { reason }) if reason.contains("another factory's")),
                "{step:?}"
            );
        }

        #[test]
        fn a_vims_claim_of_another_attempt_is_left_alone_while_this_run_finishes_on_vims() {
            let mut rig = Rig::new();
            finishing_on_vims(&mut rig, 2);
            let step = pass(&rig, &run_id(1));
            assert_eq!(
                step,
                StartStep::Skipped {
                    reason: "the issue's newest claim is another factory's".into()
                }
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_vims_projects_own_claim_at_a_machine_is_carried_on_at_that_machine() {
            let mut rig = Rig::new();
            rig.project.host = Some(foundry_proto::factory::HostKind::Vims);
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            let events = rig.events(&run);
            let claimed = events.iter().find(|e| e.event == "claimed").unwrap();
            assert_eq!(claimed.data["machine"], elsewhere().to_string());
            match &creates(&rig)[..] {
                [Call::Create { target, .. }] => {
                    assert_eq!(*target, Target::Machine(elsewhere()));
                }
                other => panic!("one create at the machine: {other:?}"),
            }
        }

        #[test]
        fn never_claims_an_issue_put_back_to_ready_that_is_the_claim_step_s() {
            let rig = Rig::new();
            rig.foundry_claim(&run_id(1), rig.machine);
            let step = pass(&rig, &run_id(1));
            assert!(matches!(step, StartStep::Skipped { .. }));
            assert!(rig.sim.writes().is_empty());
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
        }

        #[test]
        fn with_no_run_goes_stuck_the_factory_cannot_confirm_what_it_was_approved_on() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(calls(&rig).is_empty());
            assert!(rig.finished(&run));
        }

        fn label_event(
            kind: &str,
            label: &str,
            at: &str,
            typename: &str,
            login: &str,
        ) -> serde_json::Value {
            serde_json::json!({
                "__typename": kind,
                "createdAt": at,
                "actor": {"__typename": typename, "login": login},
                "label": {"name": label},
            })
        }

        fn claim_swap(at: &str) -> [serde_json::Value; 2] {
            [
                label_event("UnlabeledEvent", "factory:ready", at, "User", LOGIN),
                label_event("LabeledEvent", "factory:triage", at, "User", LOGIN),
            ]
        }

        fn timeline_of(nodes: Vec<serde_json::Value>, edits_by: &[(&str, &str)]) -> String {
            let mut answer: serde_json::Value =
                serde_json::from_str(&approval_answer(LABELED_AT, "tom", edits_by)).unwrap();
            let timeline = &mut answer["data"]["repository"]["issue"]["timelineItems"];
            timeline["totalCount"] = nodes.len().into();
            timeline["nodes"] = nodes.into();
            answer.to_string()
        }

        fn removed_by_the_claim(by: &str, edits_by: &[(&str, &str)]) -> String {
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                LABELED_AT,
                "User",
                by,
            )];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            timeline_of(nodes, edits_by)
        }

        fn goes_stuck_unapproved(rig: &Rig, run: &RunId) {
            assert_eq!(
                pass(rig, run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert!(
                !rig.steps(run).iter().any(|s| s.starts_with("approved ")),
                "{:?}",
                rig.steps(run)
            );
            assert!(calls(rig).is_empty());
        }

        fn approval_reads(rig: &Rig) -> usize {
            let query = format!("query={}", crate::factory::github::read::APPROVAL_QUERY);
            rig.sim
                .calls()
                .iter()
                .filter(|call| call[..2] == ["api", "graphql"] && call.contains(&query))
                .count()
        }

        #[test]
        fn a_takeover_reads_the_approval_history_once() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            rig.sim.set_approval(removed_by_the_claim("tom", &[]));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(approval_reads(&rig), 1);

            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim.set_approval(removed_by_the_claim("mallory", &[]));
            goes_stuck_unapproved(&rig, &run);
            assert_eq!(approval_reads(&rig), 1);
        }

        #[test]
        fn a_takeover_approves_on_the_projects_app_bot_as_on_the_factorys_login() {
            let by_the_bot = || {
                let mut nodes = vec![label_event(
                    "LabeledEvent",
                    "factory:ready",
                    LABELED_AT,
                    "Bot",
                    "original-solutions-foundry",
                )];
                for kind in ["UnlabeledEvent", "LabeledEvent"] {
                    let label = if kind == "UnlabeledEvent" {
                        "factory:ready"
                    } else {
                        "factory:triage"
                    };
                    nodes.push(label_event(
                        kind,
                        label,
                        "2026-10-04T10:05:00Z",
                        "Bot",
                        "original-solutions-foundry",
                    ));
                }
                timeline_of(nodes, &[])
            };
            let mut rig = Rig::new();
            rig.project.bot = Some("original-solutions-foundry[bot]".into());
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            rig.sim.set_approval(by_the_bot());
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            let approved = rig.events(&run)[0].cause.clone().unwrap();
            assert_eq!(approved["reason"], "approved");
            assert_eq!(approved["actor"], "original-solutions-foundry[bot]");

            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim.set_approval(by_the_bot());
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_takeover_approves_on_a_ready_removal_by_an_earlier_login_of_the_project() {
            let mut rig = Rig::new();
            rig.project.fleet_login = "second".into();
            rig.project.logins = vec![LOGIN.into(), "second".into()];
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            rig.sim.set_approval(removed_by_the_claim("tom", &[]));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            let approved = rig.events(&run)[0].cause.clone().unwrap();
            assert_eq!(approved["reason"], "approved");
            assert_eq!(approved["actor"], "tom");
        }

        #[test]
        fn a_takeover_finds_a_claim_comment_the_projects_app_bot_posted() {
            let bot_claimed = |rig: &Rig| -> RunId {
                let run = run_id(1);
                rig.sim.set_labels(&["factory:triage"]);
                rig.sim.set_assignees(&[LOGIN]);
                rig.sim.comment_as(
                    APP_BOT,
                    &crate::factory::github::claim_comment(&run, &Target::Machine(elsewhere())),
                );
                rig.sim.set_approval(removed_by_the_claim("tom", &[]));
                run
            };
            let mut rig = Rig::new();
            rig.project.bot = Some(APP_BOT.into());
            rig.worker.on_create(Ok(ws_id()));
            let run = bot_claimed(&rig);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert!(!rig.ledger.read(&run).unwrap().is_empty());

            let rig = Rig::new();
            let run = bot_claimed(&rig);
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert!(rig.ledger.read(&run).unwrap().is_empty());
        }

        #[test]
        fn a_malformed_timestamp_in_the_history_fails_the_takeover_before_it_records_anything() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                "2026-10-04 10:00:00Z",
                "User",
                "mallory",
            )];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(rig.ledger.read(&run).unwrap().is_empty());
            assert_eq!(rig.sim.labels(), ["factory:triage"]);
            assert!(calls(&rig).is_empty());
            assert_eq!(approval_reads(&rig), 1);
        }

        #[test]
        fn records_the_approval_of_the_label_the_claim_removed() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            rig.sim.set_approval(removed_by_the_claim("tom", &[]));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(rig.steps(&run)[0], format!("approved {LABELED_AT}"));
            assert!(!rig.finished(&run));
        }

        #[test]
        fn an_approval_the_factory_cannot_confirm_on_an_issue_closed_during_the_pass_abandons_the_run()
         {
            let mut rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
            let seen = issue_views(&rig.sim.calls(), ISSUE);
            rig.sim.close_after("issue view", seen + 2);
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes(), writes);
        }

        #[test]
        fn a_label_the_claim_removed_that_a_stranger_applied_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim.set_approval(removed_by_the_claim("mallory", &[]));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_text_a_stranger_edited_after_the_label_the_claim_removed_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim.set_approval(removed_by_the_claim(
                "tom",
                &[("2026-10-04T10:01:00Z", "mallory")],
            ));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_label_applied_and_removed_after_the_claim_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                LABELED_AT,
                "User",
                "tom",
            )];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            nodes.push(label_event(
                "LabeledEvent",
                "factory:ready",
                "2026-10-04T10:06:00Z",
                "User",
                "mallory",
            ));
            nodes.push(label_event(
                "UnlabeledEvent",
                "factory:ready",
                "2026-10-04T10:07:00Z",
                "User",
                "mallory",
            ));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_claims_removal_with_no_label_before_it_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            rig.sim
                .set_approval(timeline_of(claim_swap("2026-10-04T10:05:00Z").into(), &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_label_the_claim_removed_with_no_actor_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let mut label = label_event("LabeledEvent", "factory:ready", LABELED_AT, "User", "tom");
            label["actor"] = serde_json::Value::Null;
            let mut nodes = vec![label];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn the_claims_removal_is_known_by_its_login_in_any_case() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                LABELED_AT,
                "User",
                "tom",
            )];
            nodes.push(label_event(
                "UnlabeledEvent",
                "factory:ready",
                "2026-10-04T10:05:00Z",
                "User",
                &LOGIN.to_uppercase(),
            ));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(rig.steps(&run)[0], format!("approved {LABELED_AT}"));
        }

        #[test]
        fn a_strangers_label_in_force_at_the_claim_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let mut nodes = vec![
                label_event("LabeledEvent", "factory:ready", LABELED_AT, "User", "tom"),
                label_event(
                    "UnlabeledEvent",
                    "factory:ready",
                    "2026-10-04T10:01:00Z",
                    "User",
                    "tom",
                ),
                label_event(
                    "LabeledEvent",
                    "factory:ready",
                    "2026-10-04T10:02:00Z",
                    "User",
                    "mallory",
                ),
            ];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_label_taken_off_by_someone_other_than_the_claim_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let nodes = vec![
                label_event("LabeledEvent", "factory:ready", LABELED_AT, "User", "tom"),
                label_event(
                    "UnlabeledEvent",
                    "factory:ready",
                    "2026-10-04T10:01:00Z",
                    "User",
                    "tom",
                ),
                label_event(
                    "LabeledEvent",
                    "factory:triage",
                    "2026-10-04T10:02:00Z",
                    "User",
                    "mallory",
                ),
            ];
            rig.sim.set_approval(timeline_of(nodes, &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_label_an_app_applied_under_an_instructors_login_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                LABELED_AT,
                "Bot",
                "tom",
            )];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_label_the_claim_removed_with_an_edit_history_cut_off_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let mut answer: serde_json::Value = serde_json::from_str(&removed_by_the_claim(
                "tom",
                &[("2026-10-04T10:01:00Z", "tom")],
            ))
            .unwrap();
            answer["data"]["repository"]["issue"]["userContentEdits"]["totalCount"] = 150.into();
            rig.sim.set_approval(answer.to_string());
            goes_stuck_unapproved(&rig, &run);
        }

        fn carried_on_approved_at(rig: &Rig, run: &RunId, labeled_at: &str) {
            assert_eq!(pass(rig, run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(rig.steps(run)[0], format!("approved {labeled_at}"));
        }

        #[test]
        fn a_label_withdrawn_after_an_earlier_attempts_claim_goes_stuck() {
            let rig = Rig::new();
            let run = taken_over(&rig, rig.machine);
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                LABELED_AT,
                "User",
                "tom",
            )];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            nodes.push(label_event(
                "LabeledEvent",
                "factory:ready",
                "2026-10-04T11:00:00Z",
                "User",
                "tom",
            ));
            nodes.push(label_event(
                "UnlabeledEvent",
                "factory:ready",
                "2026-10-04T11:05:00Z",
                "User",
                "tom",
            ));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            goes_stuck_unapproved(&rig, &run);
        }

        #[test]
        fn a_second_attempt_is_approved_on_the_label_its_own_claim_took_off() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            let again = "2026-10-04T11:00:00Z";
            let mut nodes = vec![label_event(
                "LabeledEvent",
                "factory:ready",
                LABELED_AT,
                "User",
                "tom",
            )];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            nodes.push(label_event(
                "UnlabeledEvent",
                "factory:triage",
                "2026-10-04T10:30:00Z",
                "User",
                LOGIN,
            ));
            nodes.push(label_event(
                "LabeledEvent",
                "factory:stuck",
                "2026-10-04T10:30:00Z",
                "User",
                LOGIN,
            ));
            nodes.push(label_event(
                "LabeledEvent",
                "factory:ready",
                again,
                "User",
                "tom",
            ));
            nodes.extend(claim_swap("2026-10-04T11:05:00Z"));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            carried_on_approved_at(&rig, &run, again);
        }

        #[test]
        fn other_labels_around_the_claim_leave_its_approval_as_it_was() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = taken_over(&rig, elsewhere());
            let mut nodes = vec![
                label_event("LabeledEvent", "factory:ready", LABELED_AT, "User", "tom"),
                label_event(
                    "UnlabeledEvent",
                    "factory:proposed",
                    LABELED_AT,
                    "User",
                    "tom",
                ),
                label_event(
                    "LabeledEvent",
                    "bug",
                    "2026-10-04T10:01:00Z",
                    "Bot",
                    "triage-bot",
                ),
            ];
            nodes.extend(claim_swap("2026-10-04T10:05:00Z"));
            nodes.push(label_event(
                "UnlabeledEvent",
                "factory:triage",
                "2026-10-04T10:06:00Z",
                "User",
                LOGIN,
            ));
            nodes.push(label_event(
                "LabeledEvent",
                "factory:building",
                "2026-10-04T10:06:00Z",
                "User",
                LOGIN,
            ));
            rig.sim.set_approval(timeline_of(nodes, &[]));
            carried_on_approved_at(&rig, &run, LABELED_AT);
        }
    }

    mod the_setup {
        use super::*;

        #[test]
        fn still_running_is_waited_for_with_no_session() {
            let (mut rig, run) = claimed_rig();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            show_setup(&mut rig, TerminalState::Running, None);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Setup));
            assert!(start_sessions(&rig).is_empty());
            assert!(
                !calls(&rig)
                    .iter()
                    .any(|call| matches!(call, Call::Tail { .. }))
            );
        }

        #[test]
        fn still_running_is_advanced_once_a_pass_with_its_workspace() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Running, None);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Setup));
            let advanced: Vec<_> = rig
                .worker
                .host_calls()
                .into_iter()
                .map(|(_, c)| c)
                .collect();
            assert_eq!(advanced, [HostCall::Advance { workspace: ws_id() }]);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Setup));
            assert_eq!(rig.worker.host_calls().len(), 2);
        }

        #[test]
        fn that_exited_cleanly_is_not_advanced() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(0));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(rig.worker.host_calls().is_empty());
        }

        #[test]
        fn that_is_over_starts_no_session_on_a_machine_that_has_not_heard() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            let hears = |rig: &mut Rig, unheard: Vec<foundry_proto::ids::ProjectId>| {
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                    .held(
                        rig.machine,
                        foundry_proto::factory::MachineHeld {
                            unheard,
                            ..Default::default()
                        },
                    )
                    .build();
            };
            hears(&mut rig, vec![project_id()]);
            for _ in 0..3 {
                let step = pass(&rig, &run);
                let StartStep::NeedsMachine { reason } = &step else {
                    panic!("{step:?}");
                };
                assert!(
                    reason.ends_with(": has not heard from the coordinator for over 5 minutes"),
                    "{reason}"
                );
            }
            assert!(start_sessions(&rig).is_empty());
            assert!(crate::factory::runs::building::waits_for_a_machine(
                &rig.ledger.read(&run).unwrap()
            ));
            hears(&mut rig, Vec::new());
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(start_sessions(&rig).len(), 1);
        }

        #[test]
        fn that_failed_keeps_the_workspace() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(2));
            rig.worker.on_tail(Ok("setup failed".into()));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            let kept: Vec<_> = rig
                .worker
                .host_calls()
                .into_iter()
                .map(|(_, c)| c)
                .collect();
            assert_eq!(kept, [HostCall::Keep { workspace: ws_id() }]);
        }

        #[test]
        fn on_an_unreachable_machine_is_waited_for() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Unreachable, None);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Setup));
        }

        #[test]
        fn that_exited_cleanly_goes_on_to_the_session() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(0));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
        }

        #[test]
        fn on_a_host_that_stays_unknown_makes_the_run_stuck_with_that_as_its_reason() {
            let host = Target::Host(foundry_proto::factory::HostKind::Vims);
            let rig = Rig::new();
            let run = match claim(&rig.ctx(), ISSUE, host).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let view_owner = elsewhere();
            let mut rig = rig;
            rig.view = StoreView::builder()
                .online(view_owner)
                .workspace(
                    workspace_record(view_owner, ws_id(), "fac/8-1")
                        .with(|w| w.setup = Some(setup_terminal())),
                )
                .terminal(terminal_record(view_owner, TerminalState::Exited, None))
                .build();
            rig.worker.on_tail(Ok(
                "the fetch step of the build workspace ended without an exit code\nmore".into(),
            ));
            let step = pass(&rig, &run);
            let StartStep::Stuck { reason } = step else {
                panic!("stuck: {step:?}");
            };
            assert_eq!(
                reason,
                "the build workspace's setup failed: `the fetch step of the build workspace ended without an exit code`"
            );
            assert!(!reason.contains('\n'));
            let comment = stuck_comment(&rig);
            assert!(comment.contains(&format!("Reason: {reason}")), "{comment}");
            assert!(
                rig.events(&run)
                    .iter()
                    .any(|e| e.data.to_string().contains("setup-failed")
                        || e.event.contains("setup-failed")),
                "the same code"
            );
        }

        #[test]
        fn on_a_host_that_exited_with_a_code_keeps_the_plain_reason() {
            let host = Target::Host(foundry_proto::factory::HostKind::Vims);
            let rig = Rig::new();
            let run = match claim(&rig.ctx(), ISSUE, host).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let view_owner = elsewhere();
            let mut rig = rig;
            rig.view = StoreView::builder()
                .online(view_owner)
                .workspace(
                    workspace_record(view_owner, ws_id(), "fac/8-1")
                        .with(|w| w.setup = Some(setup_terminal())),
                )
                .terminal(terminal_record(view_owner, TerminalState::Exited, Some(2)))
                .build();
            rig.worker
                .on_tail(Ok("cargo fetch exited 2\nsetup failed".into()));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: SETUP_FAILED.into()
                }
            );
            let comment = stuck_comment(&rig);
            let reason_line = comment
                .lines()
                .find(|line| line.starts_with("Reason: "))
                .unwrap_or_else(|| panic!("no reason line: {comment}"));
            assert_eq!(reason_line, format!("Reason: {SETUP_FAILED}"), "{comment}");
        }

        #[test]
        fn that_failed_makes_the_run_stuck_with_the_terminals_tail() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(2));
            rig.worker.on_tail(Ok(
                "npm ERR! the install failed\nsetup failed: cargo fetch exited 2".into(),
            ));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: SETUP_FAILED.into()
                }
            );
            let comment = stuck_comment(&rig);
            assert!(comment.contains(&format!("Reason: {SETUP_FAILED}")));
            assert!(comment.contains("setup failed: cargo fetch exited 2"));
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(rig.sim.assignees().is_empty());
            assert!(rig.finished(&run));
            assert!(start_sessions(&rig).is_empty());
            assert!(
                !calls(&rig)
                    .iter()
                    .any(|call| matches!(call, Call::Archive { .. }))
            );
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            assert!(
                stuck.data["reason"]
                    .as_str()
                    .unwrap()
                    .contains("cargo fetch exited 2")
            );
        }

        #[test]
        fn a_long_tail_is_cut_in_the_comment_and_kept_longer_in_the_event() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(1));
            let tail = format!("{}THE-END", "x".repeat(70_000));
            rig.worker.on_tail(Ok(tail));
            pass(&rig, &run);
            let comment = &stuck_comment(&rig);
            assert!(comment.contains("THE-END"));
            assert!(comment.contains("[cut]"));
            assert!(comment.chars().count() < 21_000);
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            let recorded = stuck.data["reason"].as_str().unwrap();
            assert!(recorded.ends_with("THE-END"));
            assert!(recorded.len() > 30_000);
            assert!(recorded.len() <= 64 * 1024);
        }

        #[test]
        fn whose_tail_cannot_be_read_is_asked_again_next_pass() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(1));
            rig.worker
                .on_tail(Err(WorkerError::Unreachable("down".into())));
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(!rig.finished(&run));
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        }
    }

    mod the_approval_checked_before_the_session {
        use super::*;
        use crate::factory::github::IssueHost;

        #[test]
        fn is_checked_before_the_session_starts_not_after() {
            let (rig, run) = workspace_shown();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            let names = rig.names(&run);
            let steps = rig.steps(&run);
            let rechecked = steps
                .iter()
                .position(|s| s == "approval-rechecked")
                .unwrap();
            let sending = steps.iter().position(|s| s == "launch-sending").unwrap();
            assert!(rechecked < sending, "{steps:?}");
            let launched = names.iter().position(|n| n == "session_launched").unwrap();
            assert!(
                names
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| *n == "step_changed")
                    .any(|(at, _)| at < launched)
            );
        }

        #[test]
        fn a_label_the_claim_removed_still_starts_the_session() {
            let (rig, run) = workspace_shown();
            let mut answer: serde_json::Value =
                serde_json::from_str(&approval_answer(LABELED_AT, "tom", &[])).unwrap();
            let timeline = &mut answer["data"]["repository"]["issue"]["timelineItems"];
            timeline["totalCount"] = 2.into();
            timeline["nodes"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "__typename": "UnlabeledEvent",
                    "createdAt": "2026-10-04T10:05:00Z",
                    "actor": {"__typename": "User", "login": LOGIN},
                    "label": {"name": "factory:ready"},
                }));
            rig.sim.set_approval(answer.to_string());
            assert_eq!(
                rig.sim
                    .approval(REPO, ISSUE.into(), &rig.ctx().config.instructors, &[])
                    .unwrap(),
                Approval::Refused(Refusal::LabelNotFound)
            );
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(start_sessions(&rig).len(), 1);
            assert_eq!(rig.sim.labels(), vec!["factory:building"]);
            assert!(!rig.finished(&run));
        }

        #[test]
        fn a_label_that_now_reads_as_a_strangers_still_starts_the_session() {
            let (rig, run) = workspace_shown();
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(
                !rig.sim
                    .comments()
                    .iter()
                    .any(|c| c.contains("did not start on this issue"))
            );
        }

        #[test]
        fn a_text_edited_before_the_approval_the_run_recorded_goes_stuck() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_workspace(&mut rig);
            rig.sim.set_approval(approval_answer(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T10:30:00Z", "mallory")],
            ));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: TEXT_CHANGED.into()
                }
            );
            assert!(start_sessions(&rig).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn a_text_the_projects_app_bot_edited_after_the_approval_still_starts_the_session() {
            let edited_by_the_bot = || {
                with_the_bot(&approval_answer(
                    "2026-10-04T12:00:00Z",
                    "tom",
                    &[("2026-10-04T10:30:00Z", APP_SLUG)],
                ))
            };
            let (mut rig, run) = workspace_shown();
            rig.project.bot = Some(APP_BOT.into());
            rig.sim.set_approval(edited_by_the_bot());
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });

            let (rig, run) = workspace_shown();
            rig.sim.set_approval(edited_by_the_bot());
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: TEXT_CHANGED.into()
                }
            );
            assert!(start_sessions(&rig).is_empty());
        }

        #[test]
        fn a_text_history_that_cannot_be_judged_goes_stuck() {
            let (rig, run) = workspace_shown();
            let mut answer: serde_json::Value = serde_json::from_str(&approval_answer(
                LABELED_AT,
                "tom",
                &[("2026-10-04T10:30:00Z", "tom")],
            ))
            .unwrap();
            answer["data"]["repository"]["issue"]["userContentEdits"]["totalCount"] = 5.into();
            rig.sim.set_approval(answer.to_string());
            assert_eq!(
                rig.sim
                    .text_check(
                        REPO,
                        ISSUE.into(),
                        LABELED_AT,
                        &rig.ctx().config.instructors,
                        &[]
                    )
                    .unwrap(),
                TextCheck::Unjudged
            );
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: TEXT_CHANGED.into()
                }
            );
            assert!(start_sessions(&rig).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn passed_is_recorded_once() {
            let (rig, run) = started();
            assert_eq!(
                rig.steps(&run)
                    .iter()
                    .filter(|s| *s == "approval-rechecked")
                    .count(),
                1
            );
        }

        #[test]
        fn a_failed_read_is_an_error_and_the_next_pass_checks_again() {
            let (rig, run) = workspace_shown();
            rig.sim.fail("graphql", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(start_sessions(&rig).is_empty());
            assert!(!rig.steps(&run).contains(&"approval-rechecked".to_string()));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
        }
    }

    mod the_session {
        use super::*;

        #[test]
        fn is_started_with_the_launch_message_and_the_issue_moves_to_building() {
            let (rig, run) = started();
            assert_eq!(
                start_sessions(&rig),
                vec![Call::StartSession {
                    workspace: ws_id(),
                    project: project_id(),
                    login: LOGIN.into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    first: launch_message(),
                }]
            );
            assert_eq!(rig.sim.labels(), vec!["factory:building"]);
            let comments = rig.sim.comments();
            assert!(
                comments
                    .last()
                    .unwrap()
                    .contains("**Factory status:** building")
            );
            let names = rig.names(&run);
            assert_eq!(
                names[names.len() - 2..],
                ["session_launched", "state_changed"]
            );
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.data["thread_id"], session().to_string());
            assert_eq!(launched.data["worktree"], ws_id().to_string());
            assert_eq!(launched.data["branch"], "fac/8-1");
            assert_eq!(launched.data["base"], "main");
            assert_eq!(launched.data["title"], "Make it faster");
            assert_eq!(launched.data["model"], "opus");
            assert_eq!(launched.data["resumed_from"], serde_json::Value::Null);
            assert!(rig.steps(&run).contains(&"launch-sending".to_string()));
            let seen = rig.ctx().seen(&run).unwrap();
            assert_eq!(seen.state, Some(State::Building));
            assert_eq!(
                seen.thread_id.as_deref(),
                Some(session().to_string().as_str())
            );
        }

        #[test]
        fn launches_on_the_project_s_model_and_records_it() {
            let (mut rig, run) = claimed_rig();
            rig.settings.fleet.model = "sonnet".into();
            rig.settings.fleet.effort = "low".into();
            pass(&rig, &run);
            show_workspace(&mut rig);
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { model, effort, .. }] => {
                    assert_eq!(model, "sonnet");
                    assert_eq!(effort, "low");
                }
                other => panic!("{other:?}"),
            }
            assert!(rig.steps(&run).contains(&"launch-model sonnet".to_string()));
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.data["model"], "sonnet");
            assert_eq!(launched.data["model_options"][0]["id"], "effort");
            assert_eq!(launched.data["model_options"][0]["value"], "low");
        }

        #[test]
        fn a_launch_sent_again_keeps_the_model_the_first_send_decided_and_asks_no_cooldown() {
            let (mut rig, run) = claimed_rig();
            rig.settings.fleet.model = "sonnet".into();
            pass(&rig, &run);
            show_workspace(&mut rig);
            rig.settings.fleet.model = "haiku".into();
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { model, .. }] => assert_eq!(model, "sonnet"),
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_launch_t3_refuses_goes_stuck_with_the_detail_in_the_ledger_only() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Err(WorkerError::Failed(
                "no such skill factory-build".into(),
            )));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            let step = pass(&rig, &run);
            assert_eq!(
                step,
                StartStep::Stuck {
                    reason: LAUNCH_FAILED.into()
                }
            );
            let comment = stuck_comment(&rig);
            assert!(comment.contains(LAUNCH_FAILED));
            assert!(!comment.contains("factory-build"));
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            let reason = stuck.data["reason"].as_str().unwrap();
            assert!(reason.contains("no such skill factory-build"));
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn a_launch_the_machine_refuses_for_the_sandbox_waits_and_starts_when_it_can() {
            let mut rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            let run = claim_run(&rig);
            pass(&rig, &run);
            show_workspace(&mut rig);
            for _ in 0..3 {
                rig.worker.on_start_session(Err(WorkerError::Held(
                    crate::sandbox::SANDBOX_REASON.into(),
                )));
                let error = advance(&rig.ctx(), &run).unwrap_err().to_string();
                assert!(error.contains(crate::sandbox::SANDBOX_REASON), "{error}");
            }
            assert!(!rig.finished(&run));
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            rig.worker.on_start_session(Ok(session()));
            assert!(matches!(pass(&rig, &run), StartStep::Started { .. }));
            assert_eq!(start_sessions(&rig).len(), 4);
        }

        mod credential_link_wait {
            use std::sync::atomic::Ordering;

            use super::*;
            use crate::sandbox::{CREDENTIALS_REASON, LISTING_REASON};

            #[test]
            fn a_launch_refused_for_a_link_for_fifteen_minutes_is_stuck_with_that_reason() {
                let refusal = format!(
                    "{CREDENTIALS_REASON}: the link ~/.aws/credentials leads out to a place the sandbox does not close"
                );
                stuck_after_fifteen_minutes(&refusal, CREDENTIALS_REASON, ".aws");
            }

            #[test]
            fn a_launch_whose_folders_are_not_listed_for_fifteen_minutes_is_stuck_with_that_reason()
            {
                let refusal = format!("{LISTING_REASON}: they were not listed in 30 s");
                stuck_after_fifteen_minutes(&refusal, LISTING_REASON, "bwrap");
            }

            fn stuck_after_fifteen_minutes(refusal: &str, reason: &str, unsaid: &str) {
                let mut rig = Rig::new();
                rig.worker.on_create(Ok(ws_id()));
                let run = claim_run(&rig);
                pass(&rig, &run);
                show_workspace(&mut rig);
                let cell = clocked(&mut rig);
                let refuse = |rig: &Rig| {
                    rig.worker
                        .on_start_session(Err(WorkerError::Held(refusal.to_owned())));
                };
                refuse(&rig);
                assert!(advance(&rig.ctx(), &run).is_err());
                cell.fetch_add(SANDBOX_LAST_WAIT, Ordering::SeqCst);
                refuse(&rig);
                assert_eq!(
                    pass(&rig, &run),
                    StartStep::Stuck {
                        reason: reason.into()
                    }
                );
                let events = rig.events(&run);
                let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
                assert_eq!(stuck.data["reason"], refusal);
                let comment = stuck_comment(&rig);
                assert!(comment.contains(reason), "{comment}");
                assert!(!comment.contains(unsaid), "{comment}");
            }
        }

        mod sandbox_wait {
            use std::sync::atomic::Ordering;

            use super::*;
            use crate::sandbox::SANDBOX_REASON;

            #[test]
            fn a_launch_refused_for_the_sandbox_for_fifteen_minutes_is_stuck_with_that_reason() {
                let mut rig = Rig::new();
                rig.worker.on_create(Ok(ws_id()));
                let run = claim_run(&rig);
                pass(&rig, &run);
                show_workspace(&mut rig);
                let cell = clocked(&mut rig);
                let refuse = |rig: &Rig| {
                    rig.worker
                        .on_start_session(Err(WorkerError::Held(SANDBOX_REFUSAL.into())));
                };
                for after in [0, SANDBOX_LAST_WAIT / 2, SANDBOX_LAST_WAIT / 2 - 1] {
                    cell.fetch_add(after, Ordering::SeqCst);
                    refuse(&rig);
                    assert!(advance(&rig.ctx(), &run).is_err());
                    assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
                }
                cell.fetch_add(1, Ordering::SeqCst);
                refuse(&rig);
                assert_eq!(
                    pass(&rig, &run),
                    StartStep::Stuck {
                        reason: SANDBOX_REASON.into()
                    }
                );
                assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
                let events = rig.events(&run);
                let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
                assert_eq!(stuck.data["reason"], SANDBOX_REFUSAL);
                let comment = stuck_comment(&rig);
                assert!(comment.contains(SANDBOX_REASON), "{comment}");
                assert!(!comment.contains("No permissions"), "{comment}");
                let waiting = events
                    .iter()
                    .filter(|e| e.data["step"] == "sandbox-waiting")
                    .count();
                assert_eq!(waiting, 1);
            }
        }

        mod the_live_location {
            use super::*;

            #[test]
            fn a_first_launch_refused_in_the_pass_that_sent_it_ends_its_workspaces_sessions() {
                let rig = Rig::new();
                rig.worker.on_create(Ok(ws_id()));
                rig.worker
                    .on_start_session(Err(WorkerError::Failed("refused".into())));
                let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                    ClaimOutcome::Claimed { run } => run,
                    other => panic!("{other:?}"),
                };
                let mut rig = rig;
                pass(&rig, &run);
                show_workspace(&mut rig);
                assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
                assert!(
                    calls(&rig).contains(&Call::EndSessions { workspace: ws_id() }),
                    "{:?}",
                    calls(&rig)
                );
            }
        }

        #[test]
        fn a_refused_launch_on_an_issue_closed_during_the_pass_abandons_the_run() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Err(WorkerError::Failed(
                "no such skill factory-build".into(),
            )));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            rig.snapshot = Some(snapshot_holding(&["factory:triage"], &[LOGIN], UPDATED));
            let seen = issue_views(&rig.sim.calls(), ISSUE);
            rig.sim.close_after("issue view", seen + 1);
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes(), writes);
        }

        #[test]
        fn a_resumed_launch_failed_stuck_path_keeps_the_detail_in_the_ledger() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Err(WorkerError::Failed(
                "no such skill factory-build".into(),
            )));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(!rig.names(&run).contains(&"stuck".to_string()));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            let reason = stuck.data["reason"].as_str().unwrap();
            assert!(reason.contains("no such skill factory-build"), "{reason}");
            assert!(!stuck_comment(&rig).contains("factory-build"));
        }

        mod skills_hub {
            use super::*;

            #[test]
            fn a_start_refused_for_a_hub_with_no_factory_build_goes_stuck_with_why_and_is_not_placed_again()
             {
                let refusal = "this machine's skills hub has no factory-build";
                let rig = Rig::new();
                rig.worker.on_create(Ok(ws_id()));
                rig.worker
                    .on_start_session(Err(WorkerError::Failed(refusal.into())));
                let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                    ClaimOutcome::Claimed { run } => run,
                    other => panic!("{other:?}"),
                };
                let mut rig = rig;
                pass(&rig, &run);
                show_workspace(&mut rig);
                assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
                let stuck = rig
                    .events(&run)
                    .into_iter()
                    .find(|e| e.event == "stuck")
                    .unwrap();
                let reason = stuck.data["reason"].as_str().unwrap();
                assert!(reason.contains(refusal), "{reason}");
                assert!(rig.finished(&run));
                assert_eq!(start_sessions(&rig).len(), 1);
                let after = calls(&rig);
                pass(&rig, &run);
                assert_eq!(calls(&rig), after, "a stuck run is not placed again");
                assert_eq!(start_sessions(&rig).len(), 1);
            }
        }

        #[test]
        fn a_first_launch_that_never_went_out_has_no_such_note() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Failed("refused".into())));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            pass(&rig, &run);
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            let reason = stuck.data["reason"].as_str().unwrap();
            assert!(reason.contains("refused"));
            assert!(!reason.contains(crate::factory::messages::SESSION_MAY_EXIST));
        }

        #[test]
        fn a_launch_that_cannot_be_sent_after_an_earlier_one_may_have_been_says_a_session_may_exist()
         {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("did not answer".into())));
            rig.worker
                .on_start_session(Err(WorkerError::Failed("refused".into())));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            assert!(advance(&rig.ctx(), &run).is_err());
            pass(&rig, &run);
            let stuck = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "stuck")
                .unwrap();
            let reason = stuck.data["reason"].as_str().unwrap();
            assert!(reason.contains(crate::factory::messages::SESSION_MAY_EXIST));
            assert!(reason.contains("foundry:"));
        }

        #[test]
        fn a_launch_with_no_room_waits_in_triage_and_the_next_pass_sends_the_same_launch_again() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(!rig.finished(&run));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            match &start_sessions(&rig)[..] {
                [one, two] => assert_eq!(one, two),
                other => panic!("{other:?}"),
            }
            assert_eq!(
                calls(&rig)
                    .iter()
                    .filter(|call| matches!(call, Call::EndSessions { .. }))
                    .count(),
                1
            );
        }

        #[test]
        fn writes_the_launch_sending_step_once_and_sends_under_the_same_command_id() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            let _ = advance(&rig.ctx(), &run);
            pass(&rig, &run);
            assert_eq!(
                rig.steps(&run)
                    .iter()
                    .filter(|s| *s == "launch-sending")
                    .count(),
                1
            );
        }

        #[test]
        fn a_session_the_fleet_shows_for_a_launch_that_may_have_gone_out_is_adopted() {
            let (mut rig, run) = workspace_shown();
            rig.step(&run, "approval-rechecked");
            rig.step(&run, "launch-sending");
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .session(session_record(
                    rig.machine,
                    session(),
                    ws_id(),
                    SessionState::Working,
                ))
                .turn(foundry_proto::factory::SessionTurn {
                    session: session(),
                    workspace: ws_id(),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(start_sessions(&rig).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:building"]);
            assert!(rig.names(&run).contains(&"session_launched".to_string()));
        }

        #[test]
        fn a_lost_lease_starts_nothing_and_writes_nothing() {
            let (mut rig, run) = workspace_shown();
            rig.guard = Box::new(Lost);
            let writes = rig.sim.writes().len();
            assert!(matches!(
                advance(&rig.ctx(), &run),
                Err(RunError::LeaseLost(_))
            ));
            assert!(start_sessions(&rig).is_empty());
            assert_eq!(rig.sim.writes().len(), writes);
            assert!(!rig.steps(&run).contains(&"launch-sending".to_string()));
        }

        #[test]
        fn a_session_already_launched_is_not_started_again() {
            let (rig, run) = started();
            pass(&rig, &run);
            pass(&rig, &run);
            assert_eq!(start_sessions(&rig).len(), 1);
        }
    }

    mod the_launch_asked_for_again {
        use super::*;

        pub(super) fn show_session(rig: &mut Rig, state: SessionState, turn: Option<(u64, u64)>) {
            let mut view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .session(session_record(rig.machine, session(), ws_id(), state));
            if let Some((turn, prompts)) = turn {
                view = view.turn(foundry_proto::factory::SessionTurn {
                    session: session(),
                    workspace: ws_id(),
                    project: project_id(),
                    turn,
                    prompts,
                    question: false,
                });
            }
            rig.view = view.build();
        }

        pub(super) fn sends(rig: &Rig) -> Vec<Call> {
            calls(rig)
                .into_iter()
                .filter(|call| matches!(call, Call::Send { .. }))
                .collect()
        }

        #[test]
        fn a_session_idle_a_pass_after_the_launch_is_asked_for_the_launch_again_by_count() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
            assert_eq!(
                sends(&rig),
                vec![Call::Send {
                    session: session(),
                    message: launch_message(),
                    only_if_prompts: Some(0),
                }]
            );
            assert!(rig.steps(&run).contains(&"launch-resending 0".to_string()));
        }

        #[test]
        fn the_pass_that_started_the_session_sends_nothing() {
            let (rig, _run) = started();
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_session_idle_with_a_turn_zero_record_and_no_prompts_is_asked_again() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, Some((0, 0)));
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
        }

        #[test]
        fn a_session_idle_because_its_turn_ended_gets_nothing() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, Some((1, 1)));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_session_whose_prompt_count_rose_is_not_asked_again() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, Some((0, 1)));
            pass(&rig, &run);
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_session_that_is_working_is_left_alone() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Working, None);
            pass(&rig, &run);
            assert!(sends(&rig).is_empty());
        }

        #[test]
        fn a_refusal_because_the_count_rose_means_it_was_typed() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Err(SendRefused::CountRose { now: 1 }));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            let steps = rig.steps(&run);
            assert_eq!(
                steps[steps.len() - 2..],
                ["launch-resending 0".to_owned(), "launch-taken 1".to_owned()]
            );
            assert!(launch_typed(&rig.events(&run)));
        }

        #[test]
        fn a_refusal_because_the_session_is_not_idle_records_no_launch_taken() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(!launch_typed(&rig.events(&run)));
        }

        #[test]
        fn a_refusal_because_the_session_is_not_idle_is_looked_at_again_next_pass() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Err(SendRefused::NotIdle));
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
            assert_eq!(sends(&rig).len(), 2);
        }

        #[test]
        fn is_asked_once_per_pass() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Ok(0));
            pass(&rig, &run);
            assert_eq!(sends(&rig).len(), 1);
        }

        #[test]
        fn a_launch_the_worker_took_again_is_not_asked_for_while_the_view_is_behind() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Ok(0));
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
            let steps = rig.steps(&run).len();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(sends(&rig).len(), 1);
            assert_eq!(rig.steps(&run).len(), steps);
        }

        #[test]
        fn a_send_that_could_not_reach_the_machine_is_an_error() {
            let (mut rig, run) = started();
            show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Err(SendRefused::Failed {
                reason: "the machine is down".into(),
                prompts: None,
            }));
            assert!(matches!(
                advance(&rig.ctx(), &run),
                Err(RunError::Send(SendRefused::Failed { .. }))
            ));
        }
    }

    mod an_open_question {
        use std::sync::{Arc, Mutex};

        use super::super::claim_it;
        use super::an_issue_set_ready_again::{rig_for_second_attempt, show_second, url};
        use super::*;
        use crate::factory::arbiter;
        use crate::factory::decision::{self, Asked, Decided, Question, recorded::CASES};
        use crate::factory::github::{
            ArbiterPosting, DirectorPoster, DirectorPosting, Hiding, IssueComment, NoPoster,
            Poster, TrackerError,
        };
        use crate::factory::runs::question;
        use crate::factory::runs::stuck::StuckCode;
        use crate::factory::runs::{StuckEnd, go_stuck, progress_from};

        const DIRECTOR: &str = "foundry-director";
        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
        const MOVED: &str = "fedcba9876543210fedcba9876543210fedcba98";
        const PULL: &str = "https://github.com/original-solutions/foundry/pull/12";

        #[derive(Debug)]
        struct Desk {
            posted: Arc<Mutex<Vec<String>>>,
            by: &'static str,
            refused: Arc<Mutex<bool>>,
        }

        impl DirectorPoster for Desk {
            fn login(&self) -> &str {
                DIRECTOR
            }

            fn post_pr_comment(
                &self,
                _: &str,
                pr: u64,
                body: &str,
            ) -> Result<String, TrackerError> {
                assert_eq!(pr, 12);
                if *self.refused.lock().unwrap() {
                    return Err(no_answer());
                }
                self.posted.lock().unwrap().push(body.to_string());
                Ok(String::new())
            }

            fn pr_comments(&self, _: &str, pr: u64) -> Result<Vec<IssueComment>, TrackerError> {
                assert_eq!(pr, 12);
                Ok(self
                    .posted
                    .lock()
                    .unwrap()
                    .iter()
                    .zip(1..)
                    .map(|(body, id)| IssueComment {
                        id,
                        author: Some(self.by.into()),
                        body: body.clone(),
                        created_at: LABELED_AT.into(),
                    })
                    .collect())
            }

            fn post_comment(&self, _: &str, _: IssueKey, _: &str) -> Result<String, TrackerError> {
                panic!("an answer comments on no issue as the director")
            }

            fn issue_comments(
                &self,
                _: &str,
                _: IssueKey,
            ) -> Result<Vec<IssueComment>, TrackerError> {
                panic!("an answer reads no issue's comments as the director")
            }

            fn move_label(
                &self,
                _: &str,
                _: IssueKey,
                _: State,
                _: State,
            ) -> Result<(), TrackerError> {
                panic!("an answer moves no label as the director")
            }
        }

        fn no_answer() -> TrackerError {
            TrackerError::Timeout {
                command: "gh api".into(),
                seconds: 60,
            }
        }

        fn directed_rig() -> (Rig, Arc<Mutex<Vec<String>>>) {
            rig_with_comments_by(DIRECTOR)
        }

        fn rig_with_comments_by(by: &'static str) -> (Rig, Arc<Mutex<Vec<String>>>) {
            let posted: Arc<Mutex<Vec<String>>> = Arc::default();
            let rig = rig_posting(
                Arc::new(|| {
                    Ok(Poster {
                        login: DIRECTOR.into(),
                        token: "a-token".into(),
                    })
                }),
                &posted,
                by,
                &Arc::default(),
            );
            (rig, posted)
        }

        fn rig_posting(
            arbiter: ArbiterPosting,
            posted: &Arc<Mutex<Vec<String>>>,
            by: &'static str,
            refused: &Arc<Mutex<bool>>,
        ) -> Rig {
            let mut rig = rig_for_second_attempt();
            rig.settings.project.director = DIRECTOR.into();
            let (posted, refused) = (posted.clone(), refused.clone());
            rig.tracker = Hiding::new(rig.sim.clone(), Arc::new(|text: &str| text.into()))
                .with_director_poster(DirectorPosting::new(
                    || Ok(()),
                    || panic!("a kept ruling is never posted with the project's own credential"),
                ))
                .with_arbiter_poster(arbiter)
                .with_ruling_poster(Arc::new(move |poster| {
                    assert_eq!(poster.login, DIRECTOR);
                    Arc::new(Desk {
                        posted: posted.clone(),
                        by,
                        refused: refused.clone(),
                    })
                }));
            rig
        }

        fn unsure(ids: &[&str]) -> Vec<Question> {
            let rulings: Vec<arbiter::Ruling> = ids
                .iter()
                .map(|id| arbiter::Ruling {
                    id: (*id).into(),
                    verdict: arbiter::Verdict::Unsure,
                    reason: "the spec says nothing".into(),
                })
                .collect();
            decision::complete(Vec::new(), &rulings)
        }

        fn asked(ids: &[&str], decided: &[(&str, bool)]) -> Asked {
            Asked {
                k: 1,
                head: HEAD.into(),
                pr: 12,
                url: PULL.into(),
                questions: unsure(ids),
                decided: decided
                    .iter()
                    .map(|(id, stands)| Decided {
                        id: (*id).into(),
                        stands: *stands,
                        reason: format!("the reason for {id}"),
                    })
                    .collect(),
                ..Asked::default()
            }
        }

        fn stop_with(rig: &Rig, steps: &[String]) -> RunId {
            let run = run_id(1);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.moved(&run, State::Ready, State::Triage);
            rig.moved(&run, State::Triage, State::Building);
            for step in steps {
                rig.step(&run, step);
            }
            let seen = rig.ctx().seen(&run).unwrap();
            let mut at = progress_from(&run, CauseStep::Start, &seen, State::Building);
            let end = go_stuck(
                &rig.ctx(),
                ISSUE.into(),
                &mut at,
                StuckCode::ArbiterUnsure,
                Stop::new("the Director was unsure about a disputed finding"),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            run
        }

        fn stop(rig: &Rig, asked: &Asked) -> RunId {
            let json = serde_json::to_string(asked).unwrap();
            stop_with(rig, &[format!("director-asked {json}")])
        }

        fn ready(rig: &Rig) -> ClaimOutcome {
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            claim_it(rig).unwrap()
        }

        fn waits(rig: &Rig, ids: &str) {
            assert_eq!(
                ready(rig),
                ClaimOutcome::Refused {
                    reason: format!(
                        "issue #8 waits for an answer to the Director's question on {ids}"
                    )
                }
            );
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
            assert!(calls(rig).is_empty());
        }

        fn starts(rig: &Rig) -> RunId {
            match ready(rig) {
                ClaimOutcome::Claimed { run } => {
                    assert_eq!(run, run_id(2));
                    run
                }
                other => panic!("{other:?}"),
            }
        }

        fn first_message(mut rig: Rig, run: &RunId) -> String {
            assert_eq!(pass(&rig, run), StartStep::Waiting(Wait::Workspace));
            show_second(&mut rig, "fac/8-2");
            assert_eq!(pass(&rig, run), StartStep::Started { session: session() });
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => first.body.clone().unwrap(),
                other => panic!("{other:?}"),
            }
        }

        fn pointers(rig: &Rig) -> Vec<String> {
            rig.sim
                .comments()
                .into_iter()
                .filter(|comment| comment.contains("started no run"))
                .collect()
        }

        #[test]
        fn the_stuck_comment_opens_with_the_question_and_ends_with_the_marker_of_its_own() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[("F2", false)]));
            let comments = rig.sim.comments();
            let decisions: Vec<&String> = comments
                .iter()
                .filter(|comment| comment.contains("foundry-decision"))
                .collect();
            assert_eq!(decisions, [&comments[0]], "{comments:?}");
            let comment = &comments[0];
            assert!(
                comment.starts_with("Does finding F1 need a change?"),
                "{comment}"
            );
            for part in [
                PULL,
                "\nsettle F1: No change is needed.\n",
                "\nfix F1: <instruction>\n",
                "Answering does not edit the issue",
                "- F2 is waived: the reason for F2",
                "Reason: the Director was unsure about a disputed finding",
            ] {
                assert!(comment.contains(part), "{part} in {comment}");
            }
            assert_eq!(
                comment.lines().last(),
                Some("<!-- foundry-decision 8-1 -->")
            );
            assert_eq!(
                rig.steps(&run_id(1))
                    .iter()
                    .filter(|s| *s == "resume-by-comment")
                    .count(),
                0
            );
        }

        #[test]
        fn a_stop_replayed_after_its_comment_landed_posts_no_second() {
            for (landed, posted) in [("foundry-decision 8-1", 1), ("foundry-decision 7-1", 2)] {
                let rig = rig_for_second_attempt();
                rig.sim
                    .comment_as(LOGIN, &format!("The question?\n\n<!-- {landed} -->"));
                let json = serde_json::to_string(&asked(&["F1"], &[])).unwrap();
                stop_with(
                    &rig,
                    &[
                        format!("director-asked {json}"),
                        "stuck-commenting 0".into(),
                    ],
                );
                let decisions = rig
                    .sim
                    .comments()
                    .iter()
                    .filter(|comment| comment.contains("foundry-decision"))
                    .count();
                assert_eq!(decisions, posted, "{landed}");
            }
        }

        #[test]
        fn ready_alone_starts_no_run_and_says_so_once_naming_the_question_and_the_pull_request() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[]));
            waits(&rig, "F1");
            waits(&rig, "F1");
            let pointers = pointers(&rig);
            assert_eq!(pointers.len(), 1, "{pointers:?}");
            assert!(
                pointers[0].contains("- F1: Does finding F1 need a change?"),
                "{}",
                pointers[0]
            );
            assert!(pointers[0].contains(PULL), "{}", pointers[0]);
            assert!(!pointers[0].contains("foundry-decision"), "{}", pointers[0]);
        }

        #[test]
        fn a_pointer_someone_else_wrote_does_not_stand_in_for_the_factorys() {
            let rig = rig_for_second_attempt();
            let asked = asked(&["F1"], &[]);
            stop(&rig, &asked);
            let open: Vec<&decision::Question> = asked.questions.iter().collect();
            rig.sim
                .comment_as("stranger", &decision::pointer(&asked, &open));
            waits(&rig, "F1");
            assert_eq!(pointers(&rig).len(), 2);
        }

        #[test]
        fn a_question_asked_again_is_pointed_to_again() {
            let rig = rig_for_second_attempt();
            let asked = asked(&["F1"], &[]);
            let open: Vec<&decision::Question> = asked.questions.iter().collect();
            rig.sim.comment_as(LOGIN, &decision::pointer(&asked, &open));
            stop(&rig, &asked);
            waits(&rig, "F1");
            assert_eq!(pointers(&rig).len(), 2);
        }

        #[test]
        fn a_line_from_anyone_else_does_nothing() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[]));
            rig.sim.comment_as("stranger", "settle F1: Keep it.");
            rig.sim.comment_as("stranger", "fix F1: Drop it.");
            waits(&rig, "F1");
            assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
        }

        #[test]
        fn a_line_in_a_review_answers_nothing() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[]));
            rig.sim.review_as("tom", "settle F1: Keep it.");
            waits(&rig, "F1");
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            starts(&rig);
        }

        #[test]
        fn a_secret_in_an_answer_is_hidden_before_it_is_kept() {
            let mut rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[]));
            rig.tracker = Hiding::new(
                rig.sim.clone(),
                Arc::new(|text: &str| text.replace("hunter2", "[hidden]")),
            );
            rig.sim.comment_as("tom", "fix F1: Drop hunter2 now.");
            let run = starts(&rig);
            let steps = rig.steps(&run).join("\n");
            assert!(steps.contains("Drop [hidden] now."), "{steps}");
            assert!(!steps.contains("hunter2"), "{steps}");
        }

        #[test]
        fn every_open_question_needs_its_own_line() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1", "F2"], &[]));
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            waits(&rig, "F2");
            assert!(!pointers(&rig)[0].contains("- F1"), "{:?}", pointers(&rig));
            rig.sim.comment_as("tom", "fix F2: Drop the retry.");
            let run = starts(&rig);
            let answered = match question::last(&rig.ledger.read(&run).unwrap()) {
                Some(question::Told::Answered(answered)) => answered,
                other => panic!("{other:?}"),
            };
            assert_eq!(answered.run, run_id(1));
            assert_eq!(answered.asked, asked(&["F1", "F2"], &[]));
            let by: Vec<(&str, &str)> = answered
                .answers
                .iter()
                .map(|answer| (answer.id.as_str(), answer.by.as_str()))
                .collect();
            assert_eq!(by, [("F1", "tom"), ("F2", "tom")]);
            let text = first_message(rig, &run);
            assert!(text.contains("F2: Drop the retry."), "{text}");
            assert!(
                text.contains("These findings need no change: F1."),
                "{text}"
            );
        }

        mod answered_from_foundry {
            use foundry_proto::factory::{AnswerKind, GivenAnswer};

            use super::*;

            fn stored(rig: &Rig, run: &RunId, kind: AnswerKind, text: &str) {
                rig.ledger
                    .run_answers()
                    .answer(
                        run,
                        vec![GivenAnswer {
                            id: "F1".into(),
                            kind,
                            text: text.into(),
                        }],
                    )
                    .unwrap();
            }

            fn posted(rig: &Rig, run: &RunId) {
                let id = rig.sim.comment_as(DIRECTOR, "what the board posted");
                rig.ledger
                    .run_answers()
                    .posted(run, &format!("{PULL}#issuecomment-{id}"))
                    .unwrap();
            }

            #[test]
            fn a_fix_reaches_the_next_session_as_its_instruction() {
                let rig = rig_for_second_attempt();
                let run = stop(&rig, &asked(&["F1"], &[]));
                stored(&rig, &run, AnswerKind::Fix, "Widen the change.");
                posted(&rig, &run);
                let next = starts(&rig);
                let text = first_message(rig, &next);
                assert!(text.contains("F1: Widen the change."), "{text}");
            }

            #[test]
            fn a_settled_finding_needs_no_change_in_the_next_session() {
                let rig = rig_for_second_attempt();
                let run = stop(&rig, &asked(&["F1"], &[]));
                stored(&rig, &run, AnswerKind::Settle, "Keep it.");
                posted(&rig, &run);
                let next = starts(&rig);
                let text = first_message(rig, &next);
                assert!(
                    text.contains("These findings need no change: F1."),
                    "{text}"
                );
            }

            #[test]
            fn a_settle_is_credited_to_the_board_whatever_the_director_login() {
                for director in ["", DIRECTOR, "director-bot"] {
                    let mut rig = rig_for_second_attempt();
                    rig.settings.project.director = director.into();
                    let run = stop(&rig, &asked(&["F1"], &[]));
                    stored(&rig, &run, AnswerKind::Settle, "Keep it.");
                    posted(&rig, &run);
                    let next = starts(&rig);
                    let reasons: Vec<String> = question::kept_settles(&rig.ctx(), &next, 12, 1)
                        .unwrap()
                        .into_iter()
                        .map(|settle| settle.reason)
                        .collect();
                    assert_eq!(
                        reasons,
                        ["settled by the Foundry board: Keep it."],
                        "{director:?}"
                    );
                }
            }

            #[test]
            fn each_recorded_case_reaches_the_next_session_as_it_was_answered_on_the_board() {
                let shared: serde_json::Value = serde_json::from_str(include_str!(
                    "../../../../../../web/src/recorded_decision_cases.json"
                ))
                .unwrap();
                let shared = shared["cases"].as_array().unwrap();
                assert_eq!(shared.len(), CASES.len());
                for (case, shared) in CASES.iter().zip(shared) {
                    let director = shared["director"].as_str().unwrap();
                    assert!(director.starts_with(case.said), "{director}");
                    let disputed: Vec<String> =
                        case.disputed.iter().map(|id| (*id).into()).collect();
                    let ruled = arbiter::rulings(director, &disputed);
                    let settled = format!("These findings need no change: {}.", case.asked);
                    for kind in [AnswerKind::Settle, AnswerKind::Fix] {
                        let rig = rig_for_second_attempt();
                        let run = stop(
                            &rig,
                            &Asked {
                                questions: decision::questions(director, &ruled),
                                decided: decision::decided(&ruled),
                                ..asked(&[], &[])
                            },
                        );
                        let answer = GivenAnswer {
                            id: case.asked.into(),
                            kind,
                            text: "Said on the board.".into(),
                        };
                        rig.ledger.run_answers().answer(&run, vec![answer]).unwrap();
                        posted(&rig, &run);
                        let next = starts(&rig);
                        let text = first_message(rig, &next);
                        let fix = format!("{}: Said on the board.", case.asked);
                        assert_eq!(
                            text.contains(&settled),
                            kind == AnswerKind::Settle,
                            "{text}"
                        );
                        assert_eq!(text.contains(&fix), kind == AnswerKind::Fix, "{text}");
                    }
                }
            }

            #[test]
            fn an_answer_that_is_not_posted_yet_starts_nothing() {
                let rig = rig_for_second_attempt();
                let run = stop(&rig, &asked(&["F1"], &[]));
                stored(&rig, &run, AnswerKind::Fix, "Widen the change.");
                waits(&rig, "F1");
            }

            #[test]
            fn the_newest_of_the_board_and_an_instructors_comment_wins() {
                for (board_last, kept) in [(true, "Widen the change."), (false, "Drop it.")] {
                    let rig = rig_for_second_attempt();
                    let run = stop(&rig, &asked(&["F1"], &[]));
                    stored(&rig, &run, AnswerKind::Fix, "Widen the change.");
                    if board_last {
                        rig.sim.comment_as("tom", "fix F1: Drop it.");
                        posted(&rig, &run);
                    } else {
                        posted(&rig, &run);
                        rig.sim.comment_as("tom", "fix F1: Drop it.");
                    }
                    let next = starts(&rig);
                    let answered = match question::last(&rig.ledger.read(&next).unwrap()) {
                        Some(question::Told::Answered(answered)) => answered,
                        other => panic!("{other:?}"),
                    };
                    assert_eq!(answered.answers.len(), 1);
                    assert_eq!(answered.answers[0].text, kept);
                }
            }
        }

        #[test]
        fn a_line_posted_before_the_question_answers_nothing() {
            let rig = rig_for_second_attempt();
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            for _ in 0..60 {
                rig.sim.comment_as("tom", "Still reading.");
            }
            stop(&rig, &asked(&["F1"], &[]));
            waits(&rig, "F1");
        }

        #[test]
        fn a_kept_wrong_ruling_is_posted_as_the_director_once_the_question_is_answered() {
            let (rig, posted) = directed_rig();
            stop(&rig, &asked(&["F1"], &[("F2", false), ("F3", true)]));
            waits(&rig, "F1");
            assert!(posted.lock().unwrap().is_empty());
            rig.sim.comment_as("tom", "fix F1: Drop it.");
            let run = starts(&rig);
            let posted = posted.lock().unwrap().clone();
            assert_eq!(posted.len(), 1, "{posted:?}");
            assert!(
                posted[0].contains("\nsettle F2: the reason for F2"),
                "{}",
                posted[0]
            );
            assert!(!posted[0].contains("settle F3"), "{}", posted[0]);
            assert!(!posted[0].contains("F1"), "{}", posted[0]);
            let text = first_message(rig, &run);
            for part in [
                "F1: Drop it.",
                "F3: the reason for F3",
                "These findings need no change: F2.",
            ] {
                assert!(text.contains(part), "{part} in {text}");
            }
        }

        #[test]
        fn a_kept_wrong_ruling_is_dropped_when_the_pull_requests_head_moved() {
            for (head, posts) in [(HEAD, 1), (MOVED, 0)] {
                let (rig, posted) = directed_rig();
                rig.sim.set_pull(
                    12,
                    SimPull {
                        state: "OPEN",
                        draft: true,
                        head: "fac/8-1".into(),
                        base: "main".into(),
                        cross: false,
                    },
                );
                stop(
                    &rig,
                    &Asked {
                        head: head.into(),
                        ..asked(&["F1"], &[("F2", false), ("F3", true)])
                    },
                );
                rig.sim.comment_as("tom", "fix F1: Drop it.");
                let run = starts(&rig);
                assert_eq!(posted.lock().unwrap().len(), posts, "{head}");
                let recorded = match question::last(&rig.events(&run)) {
                    Some(question::Told::Answered(answered)) => answered.asked.decided,
                    other => panic!("{other:?}"),
                };
                let ids: Vec<&str> = recorded.iter().map(|ruling| ruling.id.as_str()).collect();
                let kept: &[&str] = if posts == 1 { &["F2", "F3"] } else { &["F3"] };
                assert_eq!(ids, kept, "{head}");
                let text = first_message(rig, &run);
                assert!(text.contains("F1: Drop it."), "{text}");
                assert!(text.contains("F3: the reason for F3"), "{text}");
                assert_eq!(text.contains("F2"), posts == 1, "{head}: {text}");
            }
        }

        #[test]
        fn a_moved_head_needs_no_director_to_post_the_dropped_ruling() {
            let rig = rig_for_second_attempt();
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "OPEN",
                    draft: true,
                    head: "fac/8-1".into(),
                    base: "main".into(),
                    cross: false,
                },
            );
            stop(
                &rig,
                &Asked {
                    head: MOVED.into(),
                    ..asked(&["F1"], &[("F2", false)])
                },
            );
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            starts(&rig);
        }

        #[test]
        fn a_kept_wrong_ruling_is_posted_again_only_when_its_comment_is_not_the_directors() {
            for (by, comments) in [(DIRECTOR, 1), ("stranger", 2)] {
                let (rig, posted) = rig_with_comments_by(by);
                let run = stop(&rig, &asked(&["F1"], &[("F2", false)]));
                posted.lock().unwrap().push(arbiter::comment(
                    &run,
                    1,
                    HEAD,
                    &[arbiter::Ruling {
                        id: "F2".into(),
                        verdict: arbiter::Verdict::Wrong,
                        reason: "the reason for F2".into(),
                    }],
                ));
                rig.sim.comment_as("tom", "settle F1: Keep it.");
                starts(&rig);
                assert_eq!(posted.lock().unwrap().len(), comments, "{by}");
            }
        }

        #[test]
        fn a_kept_wrong_ruling_with_no_director_to_post_it_starts_no_run() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[("F2", false)]));
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            match ready(&rig) {
                ClaimOutcome::Skipped { reason } => assert!(
                    reason.starts_with("the Director's rulings on issue #8 are not posted: "),
                    "{reason}"
                ),
                other => panic!("{other:?}"),
            }
            assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
        }

        #[test]
        fn a_kept_standing_ruling_alone_needs_no_director_to_post() {
            let rig = rig_for_second_attempt();
            stop(&rig, &asked(&["F1"], &[("F2", true)]));
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            let run = starts(&rig);
            let text = first_message(rig, &run);
            assert!(text.contains("F2: the reason for F2"), "{text}");
        }

        #[test]
        fn a_run_stopped_before_the_question_was_kept_starts_on_ready_alone() {
            let rig = rig_for_second_attempt();
            stop_with(&rig, &[]);
            assert!(rig.sim.comments()[0].contains("could not finish"));
            let run = starts(&rig);
            assert!(pointers(&rig).is_empty());
            let text = first_message(rig, &run);
            assert!(!text.contains("Director was unsure"), "{text}");
        }

        #[test]
        fn the_four_recorded_cases_are_each_answered_by_a_pasted_line_to_a_resumed_run() {
            for case in CASES {
                for kind in ["settle", "fix"] {
                    let disputed: Vec<String> =
                        case.disputed.iter().map(|id| (*id).into()).collect();
                    let ruled = arbiter::rulings(case.said, &disputed);
                    let (rig, _) = directed_rig();
                    stop(
                        &rig,
                        &Asked {
                            questions: decision::complete(
                                decision::questions(case.said, &ruled),
                                &ruled,
                            ),
                            decided: decision::decided(&ruled),
                            ..asked(&[], &[])
                        },
                    );
                    waits(&rig, case.asked);
                    let head = format!("{kind} {}: ", case.asked);
                    let line = rig.sim.comments()[0]
                        .lines()
                        .find(|line| line.starts_with(&head))
                        .unwrap()
                        .replace("<instruction>", "Widen the change.");
                    rig.sim.comment_as("tom", &line);
                    let run = starts(&rig);
                    let text = first_message(rig, &run);
                    let told = match kind {
                        "fix" => line.trim_start_matches("fix ").to_string(),
                        _ => format!("These findings need no change: {}.", case.asked),
                    };
                    assert!(text.contains(&told), "{told} in {text}");
                }
            }
        }

        #[test]
        fn a_kept_wrong_ruling_is_not_posted_by_a_login_the_director_may_not_share() {
            for (login, words) in [("tom", "instructor"), ("softfac-app[bot]", "[bot]")] {
                let (mut rig, posted) = directed_rig();
                rig.settings.project.director = login.into();
                stop(&rig, &asked(&["F1"], &[("F2", false)]));
                rig.sim.comment_as("tom", "settle F1: Keep it.");
                match ready(&rig) {
                    ClaimOutcome::Skipped { reason } => {
                        assert!(reason.contains(words), "{login}: {reason}");
                    }
                    other => panic!("{login}: {other:?}"),
                }
                assert!(posted.lock().unwrap().is_empty(), "{login}");
                assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty(), "{login}");
            }
        }

        #[test]
        fn a_kept_wrong_ruling_is_posted_by_the_project_connection_when_no_director_is_named() {
            let (mut rig, posted) = directed_rig();
            rig.settings.project.director = String::new();
            reviewed_by(&mut rig, foundry_proto::messages::REVIEW_SETTLES_SINCE);
            stop(&rig, &asked(&["F1"], &[("F2", false)]));
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            starts(&rig);
            let posted = posted.lock().unwrap();
            assert_eq!(posted.len(), 1, "{posted:?}");
            assert!(posted[0].contains("F2"), "{posted:?}");
        }

        fn reviewed_by(rig: &mut Rig, speaks: u16) {
            use foundry_proto::factory::MachineHeld;
            use foundry_proto::record::{MachineSample, Record};
            rig.view = StoreView::builder()
                .online(rig.machine)
                .sample(Record {
                    owner: rig.machine,
                    version: 1,
                    deleted: false,
                    body: MachineSample::fixture(),
                })
                .held(
                    rig.machine,
                    MachineHeld {
                        logins: vec![rig.project.fleet_login.clone()],
                        skill: true,
                        review: true,
                        sandbox: Some(true),
                        ..Default::default()
                    },
                )
                .speaks(rig.machine, speaks)
                .build();
        }

        #[test]
        fn a_kept_wrong_ruling_starts_no_run_when_no_machine_would_hand_it_to_the_next_review() {
            let (mut rig, posted) = directed_rig();
            rig.settings.project.director = String::new();
            reviewed_by(&mut rig, foundry_proto::messages::REVIEW_SETTLES_SINCE - 1);
            stop(&rig, &asked(&["F1"], &[("F2", false)]));
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            let ClaimOutcome::Skipped { reason } = ready(&rig) else {
                panic!("the run was claimed");
            };
            assert!(reason.contains("REVIEW_SETTLES_SINCE"), "{reason}");
            assert!(posted.lock().unwrap().is_empty());
            assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
        }

        #[test]
        fn a_kept_wrong_ruling_starts_no_run_when_the_projects_own_machines_would_not_hand_it_on() {
            use crate::factory::runs::testing::named_machine;
            use foundry_proto::factory::ProjectFactory;
            use foundry_proto::ids::MachineId;
            let other = MachineId(uuid::Uuid::from_u128(0x77));
            for (allows_reader, claims) in [(false, false), (true, true)] {
                let (mut rig, posted) = directed_rig();
                rig.settings.project.director = String::new();
                reviewed_by(&mut rig, foundry_proto::messages::REVIEW_SETTLES_SINCE);
                stop(&rig, &asked(&["F1"], &[("F2", false)]));
                rig.sim.comment_as("tom", "settle F1: Keep it.");
                rig.sim.set_labels(&["factory:ready"]);
                rig.sim.set_assignees(&[]);
                let mut shared = SharedSettings {
                    machines: vec![
                        named_machine(rig.machine, "mac"),
                        named_machine(other, "vps"),
                    ],
                    ..SharedSettings::default()
                };
                let allowed = if allows_reader { rig.machine } else { other };
                shared.project_factory.insert(
                    rig.project.id,
                    ProjectFactory {
                        machines: [allowed].into(),
                        ..ProjectFactory::default()
                    },
                );
                let outcome = super::super::super::claim(
                    &rig.ctx(),
                    &shared,
                    ISSUE.into(),
                    Target::Machine(rig.machine),
                )
                .unwrap();
                match outcome {
                    ClaimOutcome::Skipped { reason } if !claims => {
                        assert!(reason.contains("REVIEW_SETTLES_SINCE"), "{reason}");
                        assert!(posted.lock().unwrap().is_empty());
                        assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
                    }
                    ClaimOutcome::Claimed { .. } if claims => {
                        assert_eq!(posted.lock().unwrap().len(), 1);
                    }
                    other => panic!("{allows_reader}: {other:?}"),
                }
            }
        }

        #[test]
        fn a_kept_ruling_that_could_not_be_posted_starts_no_run_and_is_posted_once_later() {
            let posted: Arc<Mutex<Vec<String>>> = Arc::default();
            let (refused, later) = (Arc::new(Mutex::new(true)), Arc::new(Mutex::new(true)));
            let unreachable = later.clone();
            let rig = rig_posting(
                Arc::new(move || {
                    if *unreachable.lock().unwrap() {
                        return Err(NoPoster::Later(no_answer()));
                    }
                    Ok(Poster {
                        login: DIRECTOR.into(),
                        token: "a-token".into(),
                    })
                }),
                &posted,
                DIRECTOR,
                &refused,
            );
            stop(&rig, &asked(&["F1"], &[("F2", false)]));
            rig.sim.comment_as("tom", "settle F1: Keep it.");
            for mends in [&later, &refused] {
                rig.sim.set_labels(&["factory:ready"]);
                rig.sim.set_assignees(&[]);
                let error = claim_it(&rig).unwrap_err();
                assert!(
                    matches!(error, RunError::Tracker(TrackerError::Timeout { .. })),
                    "{error:?}"
                );
                assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
                assert!(posted.lock().unwrap().is_empty());
                *mends.lock().unwrap() = false;
            }
            starts(&rig);
            assert_eq!(posted.lock().unwrap().len(), 1);
        }

        #[test]
        fn a_kept_ruling_an_earlier_comment_gave_on_this_head_is_not_posted_again() {
            for (head, verdict, ids) in [
                (HEAD, arbiter::Verdict::Wrong, &["F3"][..]),
                (HEAD, arbiter::Verdict::Stands, &["F2", "F3"]),
                (MOVED, arbiter::Verdict::Wrong, &["F2", "F3"]),
            ] {
                let (rig, posted) = directed_rig();
                let run = stop(
                    &rig,
                    &Asked {
                        k: 2,
                        ..asked(&["F1"], &[("F2", false), ("F3", false)])
                    },
                );
                posted.lock().unwrap().push(arbiter::comment(
                    &run,
                    1,
                    head,
                    &[arbiter::Ruling {
                        id: "F2".into(),
                        verdict,
                        reason: "an earlier reason".into(),
                    }],
                ));
                rig.sim.comment_as("tom", "settle F1: Keep it.");
                starts(&rig);
                let posted = posted.lock().unwrap();
                assert_eq!(posted.len(), 2, "{posted:?}");
                let settled: Vec<&str> = posted[1]
                    .lines()
                    .filter_map(|line| line.strip_prefix("settle ")?.split(':').next())
                    .collect();
                assert_eq!(settled, ids, "{head} {verdict:?}");
            }
        }

        fn sticks(rig: &Rig, run: &RunId) {
            sticks_under(rig, run, StuckCode::SessionStuck);
        }

        fn sticks_under(rig: &Rig, run: &RunId, code: StuckCode) {
            let seen = rig.ctx().seen(run).unwrap();
            let mut at = progress_from(run, CauseStep::Start, &seen, seen.state.unwrap());
            let end = go_stuck(
                &rig.ctx(),
                ISSUE.into(),
                &mut at,
                code,
                Stop::new("the session gave up"),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
        }

        fn claims(rig: &Rig, attempt: u32) -> RunId {
            match ready(rig) {
                ClaimOutcome::Claimed { run } => {
                    assert_eq!(run, run_id(attempt));
                    run
                }
                other => panic!("{other:?}"),
            }
        }

        fn launches(rig: &mut Rig, run: &RunId) -> String {
            let launched = start_sessions(rig).len();
            rig.view = StoreView::builder().online(rig.machine).build();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            assert_eq!(pass(rig, run), StartStep::Waiting(Wait::Workspace));
            show_second(rig, &format!("fac/8-{}", run.attempt()));
            assert_eq!(pass(rig, run), StartStep::Started { session: session() });
            match &start_sessions(rig)[launched..] {
                [Call::StartSession { first, .. }] => first.body.clone().unwrap(),
                other => panic!("{other:?}"),
            }
        }

        fn answered_second_attempt(line: &str) -> (Rig, RunId) {
            let rig = Rig::new();
            stop(
                &rig,
                &Asked {
                    url: url(12),
                    ..asked(&["F1"], &[])
                },
            );
            rig.sim.comment_as("tom", line);
            let run = starts(&rig);
            (rig, run)
        }

        const INSTRUCTION: &str = "F1: Drop the retry.";

        #[test]
        fn an_answer_reaches_the_next_attempt_on_the_same_open_pull_request() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            assert!(launches(&mut rig, &second).contains(INSTRUCTION));
            sticks(&rig, &second);
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(text.contains(INSTRUCTION), "{text}");
        }

        #[test]
        fn an_answer_a_session_was_given_is_not_repeated_off_its_pull_request() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            assert!(launches(&mut rig, &second).contains(INSTRUCTION));
            sticks(&rig, &second);
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(!text.contains(INSTRUCTION), "{text}");
        }

        #[test]
        fn an_answer_no_session_was_given_reaches_the_next_attempt() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            sticks(&rig, &second);
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(text.contains(INSTRUCTION), "{text}");
            sticks(&rig, &third);
            let fourth = claims(&rig, 4);
            let text = launches(&mut rig, &fourth);
            assert!(!text.contains(INSTRUCTION), "{text}");
        }

        #[test]
        fn an_answer_is_not_repeated_once_a_later_attempt_was_done() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            assert!(launches(&mut rig, &second).contains(INSTRUCTION));
            rig.moved(&second, State::Building, State::PrOpen);
            sticks(&rig, &second);
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(!text.contains(INSTRUCTION), "{text}");
        }

        #[test]
        fn a_persons_resume_of_the_run_that_was_answered_is_given_the_answer_again() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            assert!(launches(&mut rig, &second).contains(INSTRUCTION));
            sticks(&rig, &second);
            let given = |resumed: &RunId, third: &RunId| {
                rig.ledger
                    .write(
                        third,
                        &Event::CommentFloor {
                            at: LABELED_AT.into(),
                        },
                        &Cause::new(CauseStep::Start, "resume"),
                    )
                    .unwrap();
                rig.ledger
                    .write(
                        third,
                        &Event::SessionLaunched {
                            thread_id: session().to_string(),
                            worktree: None,
                            branch: Some("fac/8-2".into()),
                            model_instance: None,
                            model: None,
                            model_options: None,
                            resumed_from: Some(ResumedFrom {
                                run: resumed.to_string(),
                                branch: "fac/8-2".into(),
                            }),
                            base: Some("main".into()),
                            title: None,
                        },
                        &Cause::new(CauseStep::Start, "resume"),
                    )
                    .unwrap();
                question::answered_paragraph(&rig.ctx(), third).unwrap()
            };
            assert!(given(&second, &run_id(3)).unwrap().contains(INSTRUCTION));
            assert_eq!(given(&run_id(1), &run_id(4)), None);
        }

        #[test]
        fn a_fresh_attempt_on_a_time_limited_runs_branch_is_not_given_its_answer_when_resumed() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            assert!(launches(&mut rig, &second).contains(INSTRUCTION));
            sticks_under(&rig, &second, StuckCode::TimeLimit);
            rig.sim.add_branch("fac/8-2");
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(!text.contains(INSTRUCTION), "{text}");
            let from = rig.events(&third).iter().find_map(|event| {
                match Event::from_parts(&event.event, &event.data) {
                    Some(Event::SessionLaunched { resumed_from, .. }) => resumed_from,
                    _ => None,
                }
            });
            assert_eq!(from.unwrap().run, second.to_string());
            assert_eq!(
                question::answered_paragraph(&rig.ctx(), &third).unwrap(),
                None
            );
        }

        fn opens_its_pull_request(rig: &Rig) {
            rig.write(
                &run_id(1),
                Event::PrOpened {
                    pr: 12,
                    url: PULL.into(),
                },
            );
        }

        fn merges(rig: &Rig) {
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
        }

        fn edits_the_issue(rig: &Rig) {
            rig.sim.set_approval(approval_answer(
                LABELED_AT,
                "tom",
                &[("2026-12-31T00:00:00Z", "tom")],
            ));
        }

        #[test]
        fn a_question_on_a_merged_pull_request_holds_no_run_once_the_issue_is_edited() {
            for answer in [None, Some("fix F1: Drop the retry.")] {
                let (rig, posted) = directed_rig();
                opens_its_pull_request(&rig);
                stop(&rig, &asked(&["F1"], &[("F2", false), ("F3", true)]));
                if let Some(line) = answer {
                    rig.sim.comment_as("tom", line);
                }
                merges(&rig);
                match ready(&rig) {
                    ClaimOutcome::Refused { reason } => {
                        assert!(reason.contains("#12 has merged"), "{reason}");
                    }
                    other => panic!("{other:?}"),
                }
                assert_eq!(rig.sim.labels(), ["factory:proposed"]);
                assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());

                edits_the_issue(&rig);
                let run = starts(&rig);
                assert!(pointers(&rig).is_empty(), "{answer:?}");
                assert!(posted.lock().unwrap().is_empty(), "{answer:?}");
                assert_eq!(question::last(&rig.events(&run)), None, "{answer:?}");
                let text = first_message(rig, &run);
                for old in ["F1", "F2", "F3"] {
                    assert!(!text.contains(old), "{answer:?}: {old} in {text}");
                }
            }
        }

        #[test]
        fn an_answer_no_session_was_given_is_dropped_once_its_pull_request_merged() {
            let mut rig = Rig::new();
            opens_its_pull_request(&rig);
            stop(&rig, &asked(&["F1"], &[]));
            rig.sim.comment_as("tom", "fix F1: Drop the retry.");
            let second = starts(&rig);
            sticks(&rig, &second);
            merges(&rig);
            edits_the_issue(&rig);
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(!text.contains(INSTRUCTION), "{text}");
        }

        #[test]
        fn only_the_newest_attempts_answer_is_given() {
            let (mut rig, second) = answered_second_attempt("fix F1: Drop the retry.");
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            assert!(launches(&mut rig, &second).contains(INSTRUCTION));
            let json = serde_json::to_string(&asked(&["F2"], &[])).unwrap();
            rig.step(&second, &format!("director-asked {json}"));
            let seen = rig.ctx().seen(&second).unwrap();
            let mut at = progress_from(&second, CauseStep::Start, &seen, State::Building);
            let end = go_stuck(
                &rig.ctx(),
                ISSUE.into(),
                &mut at,
                StuckCode::ArbiterUnsure,
                Stop::new("the Director was unsure about a disputed finding"),
                None,
            )
            .unwrap();
            assert_eq!(end, StuckEnd::Stuck);
            rig.sim.comment_as("tom", "fix F2: Name the field.");
            let third = claims(&rig, 3);
            let text = launches(&mut rig, &third);
            assert!(text.contains("F2: Name the field."), "{text}");
            assert!(!text.contains(INSTRUCTION), "{text}");
        }
    }

    mod an_issue_set_ready_again {
        use super::*;

        pub(super) fn url(pr: u64) -> String {
            format!("https://github.com/{REPO}/pull/{pr}")
        }

        pub(super) fn second_attempt(rig: &Rig) -> RunId {
            let first = run_id(1);
            rig.step(&first, &format!("approved {LABELED_AT}"));
            rig.moved(&first, State::Ready, State::Triage);
            rig.moved(&first, State::Triage, State::NeedsInfo);
            let _ = rig.ledger.finish(
                &first,
                Outcome::NeedsInfo,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            );
            match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            }
        }

        pub(super) fn rig_for_second_attempt() -> Rig {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            rig
        }

        pub(super) fn first_create(rig: &Rig) -> crate::factory::worker::CreateWorkspace {
            match &creates(rig)[..] {
                [Call::Create { request, .. }] => request.clone(),
                other => panic!("{other:?}"),
            }
        }

        pub(super) fn show_second(rig: &mut Rig, name: &str) {
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), name))
                .build();
        }

        #[test]
        fn with_an_open_pull_request_of_the_logins_carries_on_from_its_branch() {
            let mut rig = rig_for_second_attempt();
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            let run = second_attempt(&rig);
            assert_eq!(run, run_id(2));
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            let request = first_create(&rig);
            assert_eq!(request.name, "fac/8-2");
            assert_eq!(
                request.checkout,
                Checkout::Branch {
                    name: "fac/8-1".into()
                }
            );
            let steps = rig.steps(&run);
            let pr = steps
                .iter()
                .position(|s| s == &format!("launch-pull-request fac/8-1 {}", url(12)))
                .unwrap();
            let resuming = steps
                .iter()
                .position(|s| s == "launch-resuming fac/8-1")
                .unwrap();
            let requested = steps
                .iter()
                .position(|s| s == "workspace-requested fac/8-2")
                .unwrap();
            assert!(pr < resuming && resuming < requested);
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-2"))
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(
                    first,
                    &messages::resumed(
                        REPO,
                        ISSUE.into(),
                        LOGIN,
                        &ResumeFrom::ExistingPr {
                            branch: "fac/8-1".into(),
                            pr_url: url(12)
                        },
                        None,
                        BODY_PATH
                    )
                ),
                other => panic!("{other:?}"),
            }
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.data["resumed_from"]["branch"], "fac/8-1");
            assert_eq!(launched.data["resumed_from"]["run"], run.to_string());
            assert!(
                rig.steps(&run)
                    .contains(&"launch-sending resumed-from fac/8-1".to_string())
            );
        }

        #[test]
        fn matches_the_factory_s_login_on_github_whatever_its_case() {
            let rig = rig_for_second_attempt();
            rig.sim
                .closing_pull(12, "fac/8-1", "main", "SoftFac-Bot", false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-1".into()
                }
            );
        }

        #[test]
        fn carries_on_from_an_open_pull_request_an_earlier_login_of_the_project_opened() {
            let mut rig = rig_for_second_attempt();
            rig.project.fleet_login = "second".into();
            rig.project.logins = vec![LOGIN.into(), "second".into()];
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-1".into()
                }
            );
        }

        #[test]
        fn carries_on_from_an_open_pull_request_of_the_projects_app_bot() {
            let mut rig = rig_for_second_attempt();
            rig.project.bot = Some(APP_BOT.into());
            rig.sim.closing_pull_by_the_bot(12, "fac/8-1", "main");
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-1".into()
                }
            );

            let rig = rig_for_second_attempt();
            rig.sim.closing_pull_by_the_bot(12, "fac/8-1", "main");
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn does_not_take_another_login_s_pull_request_when_no_host_has_that_login() {
            let rig = rig_for_second_attempt();
            rig.sim
                .closing_pull(12, "fac/8-1", "main", "someone-else", false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn never_takes_another_login_s_open_pull_request_on_a_paradev_branch() {
            let rig = rig_for_second_attempt();
            rig.sim
                .closing_pull(12, "paradev/8-abc", "main", "superset-app", false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn takes_the_newest_open_pull_request_of_the_factory_s_own_on_github() {
            let rig = rig_for_second_attempt();
            rig.sim.closing_pull(12, "fac/8-old", "main", LOGIN, false);
            rig.sim.closing_pull(14, "fac/8-new", "main", LOGIN, false);
            rig.sim.closing_pull(13, "fac/8-mid", "main", LOGIN, false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-new".into()
                }
            );
        }

        #[test]
        fn passes_over_pull_requests_that_are_not_the_factory_s_own_on_this_base() {
            let rig = rig_for_second_attempt();
            rig.sim.closing_pull(12, "fac/8-fork", "main", LOGIN, true);
            rig.sim
                .closing_pull(13, "fac/8-other-base", "release", LOGIN, false);
            rig.sim.closing_pull(14, "-x", "main", LOGIN, false);
            rig.sim.closing_pull(15, "fac/8-ok", "main", LOGIN, false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-ok".into()
                }
            );
        }

        #[test]
        fn after_needs_info_continues_the_pull_request_the_earlier_run_s_ledger_names() {
            let rig = rig_for_second_attempt();
            rig.write(
                &run_id(1),
                Event::PrOpened {
                    pr: 12,
                    url: url(12),
                },
            );
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "OPEN",
                    draft: true,
                    head: "fac/8-1".into(),
                    base: "main".into(),
                    cross: false,
                },
            );
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-1".into()
                }
            );
            assert!(
                rig.steps(&run)
                    .contains(&format!("launch-pull-request fac/8-1 {}", url(12)))
            );
        }

        #[test]
        fn continues_the_pull_request_a_stopping_session_left_open() {
            let rig = rig_for_second_attempt();
            rig.write(
                &run_id(1),
                Event::PrLeft {
                    pr: 12,
                    url: url(12),
                },
            );
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "OPEN",
                    draft: true,
                    head: "fac/8-left".into(),
                    base: "main".into(),
                    cross: false,
                },
            );
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-left".into()
                }
            );
        }

        #[test]
        fn falls_back_to_a_plain_start_when_the_ledger_s_pull_request_is_no_longer_open() {
            let rig = rig_for_second_attempt();
            rig.write(
                &run_id(1),
                Event::PrOpened {
                    pr: 12,
                    url: url(12),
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
            let run = second_attempt(&rig);
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn sent_again_reuses_the_recorded_pull_request_and_asks_github_nothing() {
            let mut rig = rig_for_second_attempt();
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            let run = second_attempt(&rig);
            pass(&rig, &run);
            let asked = rig.sim.calls().len();
            show_second(&mut rig, "fac/8-2");
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            let later: Vec<String> = rig.sim.calls()[asked..]
                .iter()
                .map(|call| call.join(" "))
                .collect();
            assert!(
                later
                    .iter()
                    .all(|call| !call.contains("closedByPullRequestsReferences")
                        && !call.starts_with("pr view")
                        && !call.starts_with("pr list")),
                "{later:#?}"
            );
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(
                    first,
                    &messages::resumed(
                        REPO,
                        ISSUE.into(),
                        LOGIN,
                        &ResumeFrom::ExistingPr {
                            branch: "fac/8-1".into(),
                            pr_url: url(12)
                        },
                        None,
                        BODY_PATH
                    )
                ),
                other => panic!("{other:?}"),
            }
        }

        pub(super) fn time_limited_first_attempt(rig: &Rig, branch: &str) {
            let first = run_id(1);
            rig.step(&first, &format!("approved {LABELED_AT}"));
            rig.moved(&first, State::Ready, State::Triage);
            rig.write(
                &first,
                Event::SessionLaunched {
                    thread_id: session().to_string(),
                    worktree: Some(ws_id().to_string()),
                    branch: Some(branch.into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: None,
                    title: None,
                },
            );
            rig.moved(&first, State::Triage, State::Building);
            rig.ledger
                .write(
                    &first,
                    &Event::Stuck {
                        reason: "the run passed its time limit".into(),
                        branch: None,
                        commits_ahead: None,
                    },
                    &Cause::new(CauseStep::Watch, "time-limit"),
                )
                .unwrap();
            rig.moved(&first, State::Building, State::Stuck);
            rig.ledger
                .finish(
                    &first,
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Watch, "time-limit"),
                    None,
                )
                .unwrap();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
        }

        #[test]
        fn continues_from_the_branch_an_earlier_time_limited_run_left_on_origin() {
            let rig = rig_for_second_attempt();
            time_limited_first_attempt(&rig, "fac/8-1");
            rig.sim.add_branch("fac/8-1");
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            pass(&rig, &run);
            assert_eq!(
                first_create(&rig).checkout,
                Checkout::Branch {
                    name: "fac/8-1".into()
                }
            );
            let mut rig = rig;
            show_second(&mut rig, "fac/8-2");
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(
                    first,
                    &messages::resumed(
                        REPO,
                        ISSUE.into(),
                        LOGIN,
                        &ResumeFrom::TimeLimit {
                            run: run_id(1),
                            branch: "fac/8-1".into()
                        },
                        None,
                        BODY_PATH
                    )
                ),
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn starts_from_base_when_the_branch_is_not_on_origin() {
            let rig = rig_for_second_attempt();
            time_limited_first_attempt(&rig, "fac/8-1");
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn is_not_made_from_a_branch_name_that_could_be_taken_for_a_git_option() {
            let rig = rig_for_second_attempt();
            time_limited_first_attempt(&rig, "-x");
            rig.sim.add_branch("-x");
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn is_not_made_when_the_issue_text_changed_since_the_earlier_approval() {
            let rig = rig_for_second_attempt();
            time_limited_first_attempt(&rig, "fac/8-1");
            rig.sim.add_branch("fac/8-1");
            rig.sim.set_approval(approval_answer(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T11:00:00Z", "tom")],
            ));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
        }

        #[test]
        fn is_an_error_that_leaves_the_issue_in_triage_when_the_branch_cannot_be_looked_up() {
            let rig = rig_for_second_attempt();
            time_limited_first_attempt(&rig, "fac/8-1");
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            rig.sim.fail("git/ref/heads", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(creates(&rig).is_empty());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("workspace-requested"))
            );
        }

        #[test]
        fn a_first_attempt_is_a_plain_start() {
            let (rig, run) = claimed_rig();
            pass(&rig, &run);
            assert!(matches!(
                first_create(&rig).checkout,
                Checkout::NewBranch { .. }
            ));
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("launch-pull-request")
                        || s.starts_with("launch-resuming"))
            );
        }
    }

    mod director {
        use foundry_proto::factory::{
            DirectorDecision, DirectorDraft, DirectorRecord, DirectorState, DirectorStateName,
            DirectorStop,
        };
        use foundry_proto::settings::{NeedsInfoMode, StuckRetryMode};

        use super::an_issue_set_ready_again::{rig_for_second_attempt, show_second, url};
        use super::*;
        use crate::factory::director::Sent;
        use crate::factory::director_records::{DirectorRecordError, Move, New};
        use crate::store::StoreError;

        const READIED_AT: &str = "2026-10-05T10:00:00Z";
        const ANSWER: &str = "Use the second option.";

        fn stopped() -> RunId {
            run_id(1)
        }

        fn stop_run(rig: &Rig, outcome: Outcome, state: State) {
            let first = stopped();
            rig.step(&first, &format!("approved {LABELED_AT}"));
            rig.moved(&first, State::Ready, State::Triage);
            rig.moved(&first, State::Triage, state);
            let _ = rig.ledger.finish(
                &first,
                outcome,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            );
        }

        fn rig_stopped(outcome: Outcome, state: State) -> Rig {
            let mut rig = rig_for_second_attempt();
            rig.settings.machines = vec![named_machine(rig.machine, "foundry-w2")];
            stop_run(&rig, outcome, state);
            rig.sim
                .set_approval(approval_answer(READIED_AT, LOGIN, &[]));
            rig
        }

        fn needs_info_rig() -> Rig {
            rig_stopped(Outcome::NeedsInfo, State::NeedsInfo)
        }

        fn needs_info() -> DirectorStop {
            DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            }
        }

        fn stuck_retry() -> DirectorStop {
            DirectorStop::StuckRetry {
                mode: StuckRetryMode::Send,
            }
        }

        fn answer() -> DirectorDraft {
            DirectorDraft::Answer {
                text: ANSWER.into(),
                citations: vec![],
                learnings: vec![],
            }
        }

        fn retry() -> DirectorDraft {
            DirectorDraft::Retry {
                reason: "The runner timed out.".into(),
                checks: vec![],
                default_commit: None,
            }
        }

        fn recorded(rig: &Rig, stop: DirectorStop, title: &str) {
            recorded_by(rig, stop, title, "tom");
        }

        fn recorded_by(rig: &Rig, stop: DirectorStop, title: &str, approved_by: &str) {
            rig.ctx()
                .director
                .write(New {
                    run: stopped(),
                    stop,
                    title,
                    body: "Do the thing.",
                    approved_at: LABELED_AT,
                    approved_by,
                    apps: &[],
                    state: DirectorState::Waiting,
                    reason: None,
                })
                .unwrap();
        }

        fn drafted(rig: &Rig, draft: DirectorDraft) {
            rig.ctx()
                .director
                .move_to(
                    &stopped(),
                    DirectorStateName::Waiting,
                    Move {
                        draft: Some(draft),
                        ..Move::to(DirectorState::Drafted)
                    },
                )
                .unwrap();
        }

        fn readied(rig: &Rig, attempt: u32, decision: DirectorDecision) {
            rig.ctx()
                .director
                .move_to(
                    &stopped(),
                    DirectorStateName::Drafted,
                    Move {
                        decision: Some(decision),
                        ..Move::to(DirectorState::Readied { attempt })
                    },
                )
                .unwrap();
        }

        fn sent(rig: &Rig) -> DirectorDecision {
            DirectorDecision::Sent {
                machine: rig.machine,
            }
        }

        fn answered(rig: &Rig, attempt: u32, decision: DirectorDecision) {
            recorded(rig, needs_info(), "Make it faster");
            drafted(rig, answer());
            readied(rig, attempt, decision);
        }

        fn record(rig: &Rig) -> DirectorRecord {
            rig.ctx().director.read(&stopped()).unwrap().unwrap().record
        }

        fn no_second_run(rig: &Rig) {
            assert!(rig.ledger.read(&run_id(2)).unwrap().is_empty());
            assert!(calls(rig).is_empty());
        }

        fn refused_as_a_non_instructor_s_label(rig: &Rig) {
            assert_eq!(
                claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap(),
                ClaimOutcome::Refused {
                    reason:
                        "issue #8 was not approved: factory:ready was not applied by an instructor"
                            .into()
                }
            );
            let comments = rig.sim.comments();
            assert_eq!(comments.len(), 1, "{comments:?}");
            assert!(comments[0].contains("did not start on this issue"));
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            no_second_run(rig);
        }

        fn moved_back(rig: &Rig, label: &str) {
            let outcome = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap();
            assert!(
                matches!(outcome, ClaimOutcome::Refused { .. }),
                "{outcome:?}"
            );
            assert!(rig.sim.comments().is_empty(), "{:?}", rig.sim.comments());
            assert_eq!(rig.sim.labels(), vec![label]);
            let record = record(rig);
            assert_eq!(record.state, DirectorState::Refused);
            assert!(
                record.reason.as_deref().is_some_and(|r| !r.is_empty()),
                "{record:?}"
            );
            no_second_run(rig);
        }

        fn accepted(rig: &Rig) -> RunId {
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            assert_eq!(run, run_id(2));
            run
        }

        fn paragraph(sent: &Sent, text: &str) -> String {
            messages::director_paragraph(&stopped(), sent, text)
        }

        fn directed(from: Option<&ResumeFrom>, paragraph: &str) -> Message {
            messages::directed_launch(
                REPO,
                ISSUE.into(),
                LOGIN,
                from,
                Some(paragraph),
                None,
                BODY_PATH,
            )
        }

        fn person() -> String {
            paragraph(
                &Sent::Person {
                    machine: "foundry-w2",
                },
                ANSWER,
            )
        }

        fn launched(rig: &mut Rig, run: &RunId) -> Message {
            assert_eq!(pass(rig, run), StartStep::Waiting(Wait::Workspace));
            show_second(rig, "fac/8-2");
            assert_eq!(pass(rig, run), StartStep::Started { session: session() });
            match &start_sessions(rig)[..] {
                [Call::StartSession { first, .. }] => first.clone(),
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_director_s_label_with_no_record_is_refused_as_a_non_instructor_s() {
            let rig = needs_info_rig();
            refused_as_a_non_instructor_s_label(&rig);
        }

        #[test]
        fn a_director_s_label_on_a_first_attempt_is_refused_as_a_non_instructor_s() {
            let rig = Rig::new();
            rig.sim
                .set_approval(approval_answer(READIED_AT, LOGIN, &[]));
            assert_eq!(
                claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap(),
                ClaimOutcome::Refused {
                    reason:
                        "issue #8 was not approved: factory:ready was not applied by an instructor"
                            .into()
                }
            );
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
        }

        #[test]
        fn a_record_readied_for_another_attempt_authorises_nothing() {
            let rig = needs_info_rig();
            answered(&rig, 3, sent(&rig));
            refused_as_a_non_instructor_s_label(&rig);
            assert_eq!(record(&rig).state, DirectorState::Readied { attempt: 3 });
        }

        #[test]
        fn a_record_not_readied_authorises_nothing() {
            let rig = needs_info_rig();
            recorded(&rig, needs_info(), "Make it faster");
            drafted(&rig, answer());
            refused_as_a_non_instructor_s_label(&rig);
            assert_eq!(record(&rig).state, DirectorState::Drafted);
        }

        #[test]
        fn an_answer_no_person_sent_authorises_nothing() {
            let rig = needs_info_rig();
            answered(&rig, 2, DirectorDecision::Director);
            refused_as_a_non_instructor_s_label(&rig);
        }

        #[test]
        fn a_record_of_a_run_older_than_the_newest_stopped_run_authorises_nothing() {
            let rig = needs_info_rig();
            answered(&rig, 3, sent(&rig));
            let second = run_id(2);
            rig.step(&second, &format!("approved {LABELED_AT}"));
            rig.moved(&second, State::Ready, State::Triage);
            rig.moved(&second, State::Triage, State::NeedsInfo);
            let _ = rig.ledger.finish(
                &second,
                Outcome::NeedsInfo,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            );
            let outcome = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap();
            assert!(
                matches!(outcome, ClaimOutcome::Refused { .. }),
                "{outcome:?}"
            );
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert!(rig.ledger.read(&run_id(3)).unwrap().is_empty());
        }

        #[test]
        fn a_label_a_project_login_applied_in_another_case_is_judged_as_the_director_s() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            rig.sim
                .set_approval(approval_answer(READIED_AT, "SoftFac-Bot", &[]));
            accepted(&rig);
        }

        #[test]
        fn a_changed_title_moves_the_issue_back_to_needs_info_with_no_comment_and_no_run() {
            let rig = needs_info_rig();
            recorded(&rig, needs_info(), "Make it slower");
            drafted(&rig, answer());
            readied(&rig, 2, sent(&rig));
            moved_back(&rig, "factory:needs-info");
        }

        #[test]
        fn a_changed_body_moves_the_issue_back_to_needs_info() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            rig.sim.set_body("Do another thing.");
            moved_back(&rig, "factory:needs-info");
        }

        #[test]
        fn an_edit_by_a_non_instructor_since_the_approval_moves_the_issue_back() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            rig.sim.set_approval(approval_answer(
                READIED_AT,
                LOGIN,
                &[("2026-10-04T12:00:00Z", "mallory")],
            ));
            moved_back(&rig, "factory:needs-info");
        }

        #[test]
        fn a_stuck_retry_that_fails_a_check_moves_the_issue_back_to_stuck() {
            let rig = rig_stopped(Outcome::Stuck, State::Stuck);
            recorded(&rig, stuck_retry(), "Make it faster");
            drafted(&rig, retry());
            readied(&rig, 2, DirectorDecision::Director);
            rig.sim.set_body("Do another thing.");
            moved_back(&rig, "factory:stuck");
        }

        #[test]
        fn an_accepted_label_records_the_original_approval_and_the_record_it_used() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let run = accepted(&rig);
            let steps = rig.steps(&run);
            assert_eq!(
                steps[..2],
                [
                    format!("approved {LABELED_AT}"),
                    format!("director-accepted {}", stopped()),
                ],
                "{steps:?}"
            );
            let events = rig.events(&run);
            assert_eq!(events[0].cause.as_ref().unwrap()["actor"], "tom");
            assert!(
                !rig.sim
                    .comments()
                    .iter()
                    .any(|c| c.contains("did not start on this issue"))
            );
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert_eq!(record(&rig).state, DirectorState::Readied { attempt: 2 });
        }

        #[test]
        fn a_record_authorises_one_attempt() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let run = accepted(&rig);
            let _ = rig.ledger.finish(
                &run,
                Outcome::NeedsInfo,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            );
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let outcome = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap();
            assert_eq!(
                outcome,
                ClaimOutcome::Refused {
                    reason:
                        "issue #8 was not approved: factory:ready was not applied by an instructor"
                            .into()
                }
            );
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert!(rig.ledger.read(&run_id(3)).unwrap().is_empty());
        }

        #[test]
        fn a_takeover_of_a_director_label_claim_goes_stuck_unconfirmed() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let run = run_id(2);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.foundry_claim(&run, rig.machine);
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("director-accepted")),
                "{:?}",
                rig.steps(&run)
            );
            assert!(calls(&rig).is_empty());
            assert_eq!(record(&rig).state, DirectorState::Readied { attempt: 2 });
        }

        #[test]
        fn the_launch_carries_the_director_s_answer_and_who_sent_it() {
            let mut rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let run = accepted(&rig);
            let first = launched(&mut rig, &run);
            assert_eq!(first, directed(None, &person()));
            assert!(first.body.unwrap().contains(ANSWER));
        }

        #[test]
        fn the_launch_carries_a_person_s_edited_text_in_place_of_the_draft() {
            let mut rig = needs_info_rig();
            let edited = "Use the first option.";
            answered(
                &rig,
                2,
                DirectorDecision::SentEdited {
                    machine: rig.machine,
                    text: edited.into(),
                },
            );
            let run = accepted(&rig);
            let first = launched(&mut rig, &run);
            assert_eq!(
                first,
                directed(
                    None,
                    &paragraph(
                        &Sent::EditedByPerson {
                            machine: "foundry-w2"
                        },
                        edited
                    )
                )
            );
            assert!(!first.body.unwrap().contains(ANSWER));
        }

        #[test]
        fn the_launch_onto_an_open_pull_request_carries_the_answer() {
            let mut rig = needs_info_rig();
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            answered(&rig, 2, sent(&rig));
            let run = accepted(&rig);
            let first = launched(&mut rig, &run);
            assert_eq!(
                first,
                directed(
                    Some(&ResumeFrom::ExistingPr {
                        branch: "fac/8-1".into(),
                        pr_url: url(12)
                    }),
                    &person()
                )
            );
        }

        #[test]
        fn the_launch_asked_for_again_carries_the_answer_again() {
            let mut rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let run = accepted(&rig);
            launched(&mut rig, &run);
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-2"))
                .session(session_record(
                    rig.machine,
                    session(),
                    ws_id(),
                    SessionState::Idle,
                ))
                .build();
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
            let sent: Vec<Message> = calls(&rig)
                .into_iter()
                .filter_map(|call| match call {
                    Call::Send { message, .. } => Some(message),
                    _ => None,
                })
                .collect();
            assert_eq!(sent, vec![directed(None, &person())]);
        }

        mod a_comment_of_the_director_s {
            use foundry_proto::director_thread::DirectorActionState as ActionState;

            use super::*;

            const SAID: &str = "Leave the old endpoint in place.";

            fn told(rig: &Rig, seq: u64, text: &str) -> String {
                rig.ctx()
                    .director
                    .keep_comment(REPO, ISSUE, seq, text, ActionState::Done)
            }

            fn forwarded(rig: &Rig, run: &RunId) -> Vec<String> {
                rig.ledger
                    .read(run)
                    .unwrap()
                    .into_iter()
                    .filter(|event| event.event == "comment_forwarded")
                    .map(|event| event.data["comment_id"].as_str().unwrap().to_owned())
                    .collect()
            }

            fn whole(message: &Message) -> String {
                format!(
                    "{}\n{}",
                    message.line,
                    message.body.clone().unwrap_or_default()
                )
            }

            fn retried() -> (Rig, RunId) {
                let rig = rig_stopped(Outcome::Stuck, State::Stuck);
                recorded(&rig, stuck_retry(), "Make it faster");
                drafted(&rig, retry());
                readied(&rig, 2, DirectorDecision::Director);
                let run = accepted(&rig);
                (rig, run)
            }

            #[test]
            fn is_in_a_later_attempt_s_launch_and_recorded_as_given() {
                let (mut rig, run) = retried();
                let id = told(&rig, 1, SAID);
                let message = whole(&launched(&mut rig, &run));
                for said in [
                    SAID,
                    "The factory's Director commented on this issue for a person's message.",
                    "It never overrides the issue body or an instructor's comment",
                    "FACTORY-STOP: needs-info",
                ] {
                    assert!(message.contains(said), "{said}: {message}");
                }
                assert_eq!(forwarded(&rig, &run), [id]);
            }

            #[test]
            fn follows_the_answer_an_earlier_attempt_was_given() {
                let mut rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                told(&rig, 1, SAID);
                let run = accepted(&rig);
                let message = whole(&launched(&mut rig, &run));
                let answer = message.find(ANSWER).unwrap();
                let comment = message.find(SAID).unwrap();
                assert!(answer < comment, "{message}");
            }

            #[test]
            fn that_was_not_posted_leaves_the_launch_as_it_was() {
                let (mut rig, run) = retried();
                rig.ctx()
                    .director
                    .keep_comment(REPO, ISSUE, 1, SAID, ActionState::Asked);
                assert_eq!(launched(&mut rig, &run), launch_message());
                assert!(forwarded(&rig, &run).is_empty());
            }

            #[test]
            fn is_said_again_in_the_same_words_when_the_launch_is_asked_for_again() {
                let (mut rig, run) = retried();
                let id = told(&rig, 1, SAID);
                let first = launched(&mut rig, &run);
                told(&rig, 2, "Added since.");
                rig.view = StoreView::builder()
                    .online(rig.machine)
                    .workspace(workspace_record(rig.machine, ws_id(), "fac/8-2"))
                    .session(session_record(
                        rig.machine,
                        session(),
                        ws_id(),
                        SessionState::Idle,
                    ))
                    .build();
                rig.worker.on_send(Ok(0));
                assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
                let sent: Vec<Message> = calls(&rig)
                    .into_iter()
                    .filter_map(|call| match call {
                        Call::Send { message, .. } => Some(message),
                        _ => None,
                    })
                    .collect();
                assert_eq!(sent, vec![first]);
                assert_eq!(forwarded(&rig, &run), [id]);
            }

            #[test]
            fn that_does_not_fit_beside_the_others_waits_for_the_running_session() {
                let (mut rig, run) = retried();
                let first = told(&rig, 1, &"a".repeat(12_000));
                told(&rig, 2, &"b".repeat(12_000));
                let message = whole(&launched(&mut rig, &run));
                assert!(message.contains(&"a".repeat(12_000)));
                assert!(!message.contains(&"b".repeat(12_000)));
                assert_eq!(forwarded(&rig, &run), [first]);
            }
        }

        #[test]
        fn a_stuck_retry_is_accepted_and_its_launch_carries_no_paragraph() {
            let mut rig = rig_stopped(Outcome::Stuck, State::Stuck);
            recorded(&rig, stuck_retry(), "Make it faster");
            drafted(&rig, retry());
            readied(&rig, 2, DirectorDecision::Director);
            let run = accepted(&rig);
            assert!(
                rig.steps(&run)
                    .contains(&format!("director-accepted {}", stopped()))
            );
            assert_eq!(launched(&mut rig, &run), launch_message());
        }

        #[test]
        fn a_later_attempt_an_instructor_readied_carries_no_paragraph() {
            let mut rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let second = accepted(&rig);
            let _ = rig.ledger.finish(
                &second,
                Outcome::NeedsInfo,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            );
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            rig.sim
                .set_approval(approval_answer("2026-10-06T10:00:00Z", "tom", &[]));
            let third = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            assert_eq!(third, run_id(3));
            assert!(
                !rig.steps(&third)
                    .iter()
                    .any(|s| s.starts_with("director-accepted"))
            );
            assert_eq!(pass(&rig, &third), StartStep::Waiting(Wait::Workspace));
            show_second(&mut rig, "fac/8-3");
            assert_eq!(
                pass(&rig, &third),
                StartStep::Started { session: session() }
            );
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => {
                    assert!(!first.body.clone().unwrap().contains(ANSWER), "{first:?}")
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_director_s_claim_cut_short_is_accepted_when_claimed_again() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            rig.sim.fail("--add-label", 1);
            let first = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine));
            assert!(matches!(first, Err(RunError::Tracker(_))), "{first:?}");
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            assert_eq!(run, run_id(3));
            assert!(
                rig.steps(&run)
                    .contains(&format!("director-accepted {}", stopped())),
                "{:?}",
                rig.steps(&run)
            );
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        }

        #[test]
        fn a_text_history_that_cannot_be_judged_moves_the_issue_back() {
            let rig = needs_info_rig();
            answered(&rig, 2, sent(&rig));
            let mut answer: serde_json::Value = serde_json::from_str(&approval_answer(
                READIED_AT,
                LOGIN,
                &[("2026-10-04T10:30:00Z", "tom")],
            ))
            .unwrap();
            answer["data"]["repository"]["issue"]["userContentEdits"]["totalCount"] = 5.into();
            rig.sim.set_approval(answer.to_string());
            moved_back(&rig, "factory:needs-info");
            assert_eq!(
                record(&rig).reason.as_deref(),
                Some(refusal_reason(&Refusal::EditHistoryIncomplete {
                    labeled_at: LABELED_AT.into()
                }))
            );
        }

        #[test]
        fn an_approver_no_longer_an_instructor_moves_the_issue_back() {
            let mut rig = needs_info_rig();
            rig.config.instructors = vec!["ivy".into()];
            answered(&rig, 2, sent(&rig));
            moved_back(&rig, "factory:needs-info");
            assert!(
                record(&rig).reason.unwrap().contains("no longer"),
                "{:?}",
                record(&rig)
            );
        }

        #[test]
        fn an_answer_to_an_attempt_the_app_bot_approved_is_accepted() {
            for approved_by in [APP_BOT.to_owned(), APP_BOT.to_uppercase()] {
                let mut rig = needs_info_rig();
                rig.project.bot = Some(APP_BOT.into());
                recorded_by(&rig, needs_info(), "Make it faster", &approved_by);
                drafted(&rig, answer());
                readied(&rig, 2, sent(&rig));
                let run = accepted(&rig);
                let events = rig.events(&run);
                assert_eq!(events[0].cause.as_ref().unwrap()["actor"], approved_by);
                assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            }
        }

        #[test]
        fn a_director_record_held_by_another_machine_ends_the_pass() {
            let error = director_error(DirectorRecordError::Superseded {
                run: stopped(),
                held: 3,
                mine: 2,
            });
            assert!(matches!(error, RunError::LeaseLost(_)), "{error:?}");
        }

        #[test]
        fn a_store_failure_of_a_director_record_stays_a_store_error() {
            let error = director_error(DirectorRecordError::Store(StoreError::TooLarge {
                what: "generation",
                value: 1,
            }));
            assert!(matches!(error, RunError::Store(_)), "{error:?}");
            let error = director_error(DirectorRecordError::Missing { run: stopped() });
            assert!(matches!(error, RunError::Invalid(_)), "{error:?}");
        }

        mod a_host_projects_director_label {
            use super::*;
            use foundry_proto::factory::HostKind;

            fn at_vims(rig: &mut Rig) -> Target {
                rig.project.host = Some(HostKind::Vims);
                rig.worker.takes_hosts();
                Target::Host(HostKind::Vims)
            }

            #[test]
            fn a_host_projects_label_with_a_sent_answer_is_accepted_with_no_director_named() {
                let mut rig = needs_info_rig();
                let host = at_vims(&mut rig);
                answered(&rig, 2, sent(&rig));
                match claim(&rig.ctx(), ISSUE, host).unwrap() {
                    ClaimOutcome::Claimed { run } => assert_eq!(run, run_id(2)),
                    other => panic!("{other:?}"),
                }
                assert!(
                    rig.steps(&run_id(2))
                        .contains(&format!("director-accepted {}", stopped())),
                    "{:?}",
                    rig.steps(&run_id(2))
                );
            }
        }

        mod project_connection {
            use super::*;
            use crate::factory::runs::start::tests::claim_it;

            const EDITED_AT: &str = "2026-10-05T12:00:00Z";

            fn labelled(rig: &Rig, by: &str, edits: &[(&str, &str)]) {
                rig.sim
                    .set_approval(with_the_bot(&approval_answer(READIED_AT, by, edits)));
            }

            fn app_rig() -> Rig {
                let mut rig = needs_info_rig();
                rig.project.bot = Some(APP_BOT.into());
                labelled(&rig, APP_SLUG, &[]);
                rig
            }

            fn sole_login_rig() -> Rig {
                let mut rig = needs_info_rig();
                rig.config.instructors = vec![LOGIN.into()];
                rig
            }

            fn answered_for(rig: &Rig, approved_by: &str) {
                recorded_by(rig, needs_info(), "Make it faster", approved_by);
                drafted(rig, answer());
                readied(rig, 2, sent(rig));
            }

            fn taken_as_the_director_s(rig: &Rig, approved_by: &str) -> RunId {
                let run = accepted(rig);
                assert_eq!(
                    rig.steps(&run)[..2],
                    [
                        format!("approved {LABELED_AT}"),
                        format!("director-accepted {}", stopped()),
                    ]
                );
                assert_eq!(
                    rig.events(&run)[0].cause.as_ref().unwrap()["actor"],
                    approved_by
                );
                run
            }

            fn taken_as_an_ordinary_approval(rig: &Rig, by: &str) {
                let run = accepted(rig);
                let steps = rig.steps(&run);
                assert_eq!(steps[0], format!("approved {READIED_AT}"));
                assert!(
                    !steps.iter().any(|s| s.starts_with("director-accepted")),
                    "{steps:?}"
                );
                assert_eq!(rig.events(&run)[0].cause.as_ref().unwrap()["actor"], by);
            }

            fn refused_for_the_edit(rig: &Rig) {
                assert_eq!(
                    claim_it(rig).unwrap(),
                    ClaimOutcome::Refused {
                        reason: format!(
                            "issue #8 was not approved: {}",
                            refusal_reason(&Refusal::EditedAfterLabel {
                                labeled_at: READIED_AT.into()
                            })
                        )
                    }
                );
                assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
                no_second_run(rig);
            }

            #[test]
            fn the_app_bot_s_label_with_a_readied_record_delivers_the_answer() {
                let mut rig = app_rig();
                answered(&rig, 2, sent(&rig));
                let run = taken_as_the_director_s(&rig, "tom");
                assert_eq!(launched(&mut rig, &run), directed(None, &person()));
            }

            #[test]
            fn the_app_bot_s_label_with_no_readied_record_is_an_ordinary_approval() {
                taken_as_an_ordinary_approval(&app_rig(), APP_BOT);

                let rig = app_rig();
                recorded(&rig, needs_info(), "Make it faster");
                drafted(&rig, answer());
                taken_as_an_ordinary_approval(&rig, APP_BOT);
            }

            #[test]
            fn a_person_named_as_the_app_s_slug_is_not_the_app() {
                let rig = app_rig();
                rig.sim
                    .set_approval(approval_answer(READIED_AT, APP_SLUG, &[]));
                answered(&rig, 2, sent(&rig));
                refused_as_a_non_instructor_s_label(&rig);
                assert_eq!(record(&rig).state, DirectorState::Readied { attempt: 2 });
            }

            #[test]
            fn the_only_login_and_only_instructor_with_a_readied_record_delivers_the_answer() {
                let mut rig = sole_login_rig();
                answered_for(&rig, LOGIN);
                let run = taken_as_the_director_s(&rig, LOGIN);
                assert_eq!(launched(&mut rig, &run), directed(None, &person()));
            }

            #[test]
            fn the_only_login_and_only_instructor_with_no_record_is_an_ordinary_approval() {
                taken_as_an_ordinary_approval(&sole_login_rig(), LOGIN);
            }

            #[test]
            fn a_project_login_s_label_is_refused_or_accepted_by_the_record_alone() {
                refused_as_a_non_instructor_s_label(&needs_info_rig());

                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                taken_as_the_director_s(&rig, "tom");
            }

            #[test]
            fn another_instructor_s_label_beside_a_readied_record_is_an_ordinary_approval() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                labelled(&rig, "tom", &[]);
                taken_as_an_ordinary_approval(&rig, "tom");
            }

            fn moved_by(rig: &Rig, login: &str) {
                rig.ctx()
                    .director
                    .move_to(
                        &stopped(),
                        DirectorStateName::Readied,
                        Move {
                            posted_by: Some(login.into()),
                            ..Move::to(DirectorState::Readied { attempt: 2 })
                        },
                    )
                    .unwrap();
            }

            fn dora_rig() -> Rig {
                let mut rig = needs_info_rig();
                rig.settings.project.director = "dora".into();
                labelled(&rig, "Dora", &[]);
                rig
            }

            #[test]
            fn the_stored_director_login_s_label_needs_a_readied_record() {
                let rig = dora_rig();
                answered(&rig, 2, sent(&rig));
                taken_as_the_director_s(&rig, "tom");

                refused_as_a_non_instructor_s_label(&dora_rig());

                let rig = dora_rig();
                recorded(&rig, needs_info(), "Make it faster");
                drafted(&rig, answer());
                refused_as_a_non_instructor_s_label(&rig);

                let mut rig = dora_rig();
                rig.settings.project.director = String::new();
                answered(&rig, 2, sent(&rig));
                refused_as_a_non_instructor_s_label(&rig);

                let mut rig = needs_info_rig();
                rig.settings.project.director = LOGIN.into();
                answered(&rig, 2, sent(&rig));
                taken_as_the_director_s(&rig, "tom");
            }

            #[test]
            fn a_stranger_s_edit_after_the_project_s_label_moves_the_issue_back() {
                for by in [LOGIN, APP_SLUG] {
                    let mut rig = sole_login_rig();
                    rig.project.bot = Some(APP_BOT.into());
                    answered_for(&rig, LOGIN);
                    labelled(&rig, by, &[(EDITED_AT, "mallory")]);
                    moved_back(&rig, "factory:needs-info");
                    assert_eq!(
                        record(&rig).reason.as_deref(),
                        Some(refusal_reason(&Refusal::EditedAfterLabel {
                            labeled_at: LABELED_AT.into()
                        })),
                        "{by}"
                    );
                }
            }

            #[test]
            fn a_stranger_s_edit_after_the_stored_director_login_s_label_moves_the_issue_back() {
                let rig = dora_rig();
                answered(&rig, 2, sent(&rig));
                labelled(&rig, "dora", &[(EDITED_AT, "mallory")]);
                moved_back(&rig, "factory:needs-info");
            }

            #[test]
            fn the_label_of_the_login_the_record_names_is_the_director_s() {
                for (by, named) in [(APP_SLUG, APP_BOT), ("former-bot", "former-bot")] {
                    let rig = needs_info_rig();
                    answered(&rig, 2, sent(&rig));
                    moved_by(&rig, named);
                    labelled(&rig, by, &[]);
                    let run = taken_as_the_director_s(&rig, "tom");
                    assert_eq!(rig.events(&run)[0].cause.as_ref().unwrap()["actor"], "tom");
                }
            }

            #[test]
            fn an_answer_the_unread_app_itself_approved_is_still_delivered() {
                let rig = needs_info_rig();
                answered_for(&rig, APP_BOT);
                moved_by(&rig, APP_BOT);
                labelled(&rig, APP_SLUG, &[]);
                taken_as_the_director_s(&rig, APP_BOT);
            }

            #[test]
            fn the_unread_app_s_own_edit_after_its_label_is_passed_over_at_the_claim() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                moved_by(&rig, APP_BOT);
                labelled(&rig, APP_SLUG, &[(EDITED_AT, APP_SLUG)]);
                taken_as_the_director_s(&rig, "tom");
            }

            #[test]
            fn a_stranger_s_edit_after_the_unread_app_s_label_moves_the_issue_back() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                moved_by(&rig, APP_BOT);
                labelled(&rig, APP_SLUG, &[(EDITED_AT, "mallory")]);
                moved_back(&rig, "factory:needs-info");
            }

            #[test]
            fn the_app_that_posted_is_still_known_once_a_login_moved_the_label() {
                for (approved_by, edits) in [
                    (APP_BOT, &[][..]),
                    ("tom", &[(EDITED_AT, APP_SLUG)][..]),
                    (APP_BOT, &[(EDITED_AT, APP_SLUG)][..]),
                ] {
                    for mover in [LOGIN, "former-bot"] {
                        let rig = needs_info_rig();
                        answered_for(&rig, approved_by);
                        moved_by(&rig, APP_BOT);
                        moved_by(&rig, mover);
                        labelled(&rig, mover, edits);
                        taken_as_the_director_s(&rig, approved_by);
                    }
                }
            }

            #[test]
            fn an_app_s_approval_stands_when_only_a_login_ever_wrote() {
                let mut rig = needs_info_rig();
                answered_for(&rig, APP_BOT);
                moved_by(&rig, LOGIN);
                labelled(&rig, LOGIN, &[(EDITED_AT, APP_SLUG)]);
                let run = taken_as_the_director_s(&rig, APP_BOT);
                assert_eq!(launched(&mut rig, &run), directed(None, &person()));
            }

            #[test]
            fn every_app_that_wrote_is_still_known_once_the_project_has_another() {
                for approved_by in [APP_BOT, "tom"] {
                    let mut rig = needs_info_rig();
                    rig.project.bot = Some("another-app[bot]".into());
                    answered_for(&rig, approved_by);
                    moved_by(&rig, APP_BOT);
                    moved_by(&rig, "another-app[bot]");
                    labelled(&rig, LOGIN, &[(EDITED_AT, APP_SLUG)]);
                    let run = taken_as_the_director_s(&rig, approved_by);
                    assert_eq!(launched(&mut rig, &run), directed(None, &person()));
                }
            }

            #[test]
            fn the_unread_app_s_own_edit_is_passed_over_before_the_launch() {
                let mut rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                moved_by(&rig, APP_BOT);
                labelled(&rig, APP_SLUG, &[(EDITED_AT, APP_SLUG)]);
                let run = taken_as_the_director_s(&rig, "tom");
                assert_eq!(launched(&mut rig, &run), directed(None, &person()));
            }

            #[test]
            fn a_stranger_s_edit_after_the_claim_still_stops_the_launch() {
                for editor in ["mallory", "another-app"] {
                    let mut rig = needs_info_rig();
                    answered(&rig, 2, sent(&rig));
                    moved_by(&rig, APP_BOT);
                    labelled(&rig, APP_SLUG, &[(EDITED_AT, APP_SLUG)]);
                    let run = taken_as_the_director_s(&rig, "tom");
                    assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
                    labelled(&rig, APP_SLUG, &[(EDITED_AT, editor)]);
                    show_second(&mut rig, "fac/8-2");
                    assert_eq!(
                        pass(&rig, &run),
                        StartStep::Stuck {
                            reason: messages::TEXT_CHANGED.into()
                        },
                        "{editor}"
                    );
                }
            }

            #[test]
            fn a_person_named_as_the_recorded_app_s_slug_is_not_the_app() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                moved_by(&rig, APP_BOT);
                rig.sim
                    .set_approval(approval_answer(READIED_AT, APP_SLUG, &[]));
                refused_as_a_non_instructor_s_label(&rig);
            }

            #[test]
            fn the_app_s_label_is_refused_when_neither_the_project_nor_the_record_names_it() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                moved_by(&rig, LOGIN);
                labelled(&rig, APP_SLUG, &[]);
                refused_as_a_non_instructor_s_label(&rig);
            }

            fn cut_off(rig: &Rig, by: &str, connection: &str) {
                let mut history: serde_json::Value =
                    serde_json::from_str(&with_the_bot(&approval_answer(READIED_AT, by, &[])))
                        .unwrap();
                history["data"]["repository"]["issue"][connection]["totalCount"] = 500.into();
                rig.sim.set_approval(history.to_string());
            }

            #[test]
            fn a_history_too_long_to_judge_after_the_project_s_label_moves_the_issue_back() {
                for connection in ["userContentEdits", "timelineItems"] {
                    for by in [LOGIN, APP_SLUG] {
                        let mut rig = sole_login_rig();
                        rig.project.bot = Some(APP_BOT.into());
                        answered_for(&rig, LOGIN);
                        cut_off(&rig, by, connection);
                        let judged = rig
                            .ctx()
                            .tracker()
                            .unwrap()
                            .approval(
                                REPO,
                                ISSUE.into(),
                                &rig.config.instructors,
                                &[APP_BOT.into()],
                            )
                            .unwrap();
                        assert!(
                            matches!(
                                (connection, &judged),
                                (
                                    "userContentEdits",
                                    Approval::Refused(Refusal::EditHistoryIncomplete { .. })
                                ) | (
                                    "timelineItems",
                                    Approval::Refused(Refusal::TimelineShortOfLabel { .. })
                                )
                            ),
                            "{connection}: {judged:?}"
                        );
                        moved_back(&rig, "factory:needs-info");
                        assert_eq!(
                            record(&rig).reason.as_deref(),
                            Some(refusal_reason(&Refusal::EditHistoryIncomplete {
                                labeled_at: LABELED_AT.into()
                            })),
                            "{connection} {by}"
                        );
                    }
                }
            }

            fn taken_over(rig: &Rig) -> (RunId, StartStep) {
                let run = run_id(2);
                rig.sim.set_labels(&["factory:triage"]);
                rig.sim.set_assignees(&[LOGIN]);
                rig.foundry_claim(&run, rig.machine);
                let step = pass(rig, &run);
                (run, step)
            }

            #[test]
            fn a_takeover_of_the_project_s_own_readied_label_goes_stuck_unconfirmed() {
                let sole = sole_login_rig();
                answered_for(&sole, LOGIN);
                let app = app_rig();
                answered(&app, 2, sent(&app));
                for rig in [sole, app] {
                    let (run, step) = taken_over(&rig);
                    assert_eq!(
                        step,
                        StartStep::Stuck {
                            reason: CANNOT_CONFIRM.into()
                        }
                    );
                    assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
                    let steps = rig.steps(&run);
                    assert!(
                        !steps.iter().any(
                            |s| s.starts_with("approved") || s.starts_with("director-accepted")
                        ),
                        "{steps:?}"
                    );
                    assert!(calls(&rig).is_empty());
                    assert_eq!(record(&rig).state, DirectorState::Readied { attempt: 2 });
                }
            }

            #[test]
            fn a_takeover_keeps_an_ordinary_approval() {
                let beside = needs_info_rig();
                answered(&beside, 2, sent(&beside));
                labelled(&beside, "tom", &[]);
                let unready = sole_login_rig();
                recorded_by(&unready, needs_info(), "Make it faster", LOGIN);
                drafted(&unready, answer());
                for rig in [sole_login_rig(), app_rig(), beside, unready] {
                    let (run, step) = taken_over(&rig);
                    assert!(!matches!(step, StartStep::Stuck { .. }), "{step:?}");
                    assert!(
                        rig.steps(&run).contains(&format!("approved {READIED_AT}")),
                        "{:?}",
                        rig.steps(&run)
                    );
                }
            }

            #[test]
            fn a_stranger_s_edit_with_no_record_is_refused_as_an_ordinary_approval_s_is() {
                let rig = sole_login_rig();
                labelled(&rig, LOGIN, &[(EDITED_AT, "mallory")]);
                refused_for_the_edit(&rig);
            }

            #[test]
            fn a_stranger_s_edit_after_another_instructor_s_label_leaves_the_record_alone() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                labelled(&rig, "tom", &[(EDITED_AT, "mallory")]);
                refused_for_the_edit(&rig);
                assert_eq!(record(&rig).state, DirectorState::Readied { attempt: 2 });
            }
        }

        mod director_thread {
            use super::*;
            use foundry_proto::director_thread::{DirectorEvent, DirectorEventKind};
            use foundry_proto::factory::FactoryBody;
            use foundry_proto::settings::DirectorSettings;
            use std::sync::Arc;

            use crate::factory::github::{
                DirectorPoster, DirectorPosting, Hiding, IssueComment, TrackerError,
            };
            use crate::factory::runs::directing::{Desk, Sending};

            fn events(rig: &Rig) -> Vec<DirectorEvent> {
                rig.ledger
                    .director_thread()
                    .read()
                    .unwrap()
                    .into_iter()
                    .filter_map(|body| match body {
                        FactoryBody::DirectorEvent(event) => Some(event),
                        _ => None,
                    })
                    .collect()
            }

            #[test]
            fn a_refused_answer_writes_one_refused_event_with_its_reason() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                rig.sim.set_body("Do another thing.");
                moved_back(&rig, "factory:needs-info");

                let events = events(&rig);
                assert_eq!(events.len(), 1, "{events:?}");
                assert_eq!(events[0].event, DirectorEventKind::DraftRefused);
                assert_eq!(Some(events[0].text.clone()), record(&rig).reason);
                assert_eq!(events[0].project, Some(rig.ctx().project.id));
                assert_eq!(
                    (events[0].issue, events[0].run.clone()),
                    (Some(ISSUE.into()), Some(stopped()))
                );
                assert_eq!(events[0].work, None);
            }

            #[derive(Debug)]
            struct Director;

            impl DirectorPoster for Director {
                fn login(&self) -> &str {
                    "foundry-director"
                }

                fn post_comment(
                    &self,
                    _: &str,
                    _: IssueKey,
                    _: &str,
                ) -> Result<String, TrackerError> {
                    panic!("a readied answer posts no comment")
                }

                fn issue_comments(
                    &self,
                    _: &str,
                    _: IssueKey,
                ) -> Result<Vec<IssueComment>, TrackerError> {
                    panic!("a readied answer reads no comment as the director")
                }

                fn post_pr_comment(
                    &self,
                    _: &str,
                    _: u64,
                    _: &str,
                ) -> Result<String, TrackerError> {
                    panic!("a readied answer posts no comment")
                }

                fn pr_comments(&self, _: &str, _: u64) -> Result<Vec<IssueComment>, TrackerError> {
                    panic!("a readied answer reads no comment as the director")
                }

                fn move_label(
                    &self,
                    _: &str,
                    _: IssueKey,
                    _: State,
                    _: State,
                ) -> Result<(), TrackerError> {
                    panic!("an answer whose label landed moves no label")
                }
            }

            fn carried_on(rig: &Rig) {
                let tracker = Hiding::new(rig.sim.clone(), Arc::new(|text: &str| text.into()))
                    .with_director_poster(DirectorPosting::new(
                        || Ok(()),
                        || Ok(Arc::new(Director) as Arc<dyn DirectorPoster>),
                    ));
                let mut settings = DirectorSettings::default();
                settings.needs_info = NeedsInfoMode::Draft;
                let records = rig.ledger.director_records();
                Desk {
                    project: rig.ctx().project.id,
                    repo: REPO,
                    me: rig.machine,
                    sending: &Sending::default(),
                    guard: rig.guard.as_ref(),
                    tracker: &tracker,
                    records: &records,
                    settings: &settings,
                    instructors: &["tom".into()],
                    authors: rig.project.identity(),
                }
                .carry_on(&stopped(), &rig.ledger.read(&stopped()).unwrap())
                .expect("the lease is held");
            }

            fn one_refusal(rig: &Rig) {
                let events = events(rig);
                assert_eq!(events.len(), 1, "{events:?}");
                assert_eq!(events[0].event, DirectorEventKind::DraftRefused);
                assert_eq!(Some(events[0].text.clone()), record(rig).reason);
            }

            #[test]
            fn a_refusal_whose_event_was_not_stored_is_not_stored_and_the_next_claim_writes_both() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                let readied = record(&rig);
                rig.sim.set_body("Do another thing.");
                rig.ledger.fail(crate::store::Op::ThreadEntry, 1);
                assert!(claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).is_err());
                assert!(events(&rig).is_empty());
                assert_eq!(rig.sim.labels(), ["factory:ready"]);

                carried_on(&rig);
                assert_eq!(record(&rig), readied);

                moved_back(&rig, "factory:needs-info");
                one_refusal(&rig);
            }

            fn a_label_that_did_not_move_is_moved_by_the_next_claim(rig: &Rig, label: &str) {
                rig.sim.set_body("Do another thing.");
                rig.sim.fail("--add-label", 1);
                assert!(claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).is_err());
                assert_eq!(rig.sim.labels(), ["factory:ready"]);
                assert_eq!(record(rig).state, DirectorState::Refused);
                one_refusal(rig);

                moved_back(rig, label);
                one_refusal(rig);
            }

            #[test]
            fn a_refused_answer_whose_label_did_not_move_is_moved_by_the_next_claim_with_no_second_event()
             {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                a_label_that_did_not_move_is_moved_by_the_next_claim(&rig, "factory:needs-info");
            }

            #[test]
            fn a_refused_retry_whose_label_did_not_move_is_moved_by_the_next_claim_with_no_second_event()
             {
                let rig = rig_stopped(Outcome::Stuck, State::Stuck);
                recorded(&rig, stuck_retry(), "Make it faster");
                drafted(&rig, retry());
                readied(&rig, 2, DirectorDecision::Director);
                a_label_that_did_not_move_is_moved_by_the_next_claim(&rig, "factory:stuck");
            }

            const LATER: &str = "2026-10-05T14:00:00Z";

            fn refused_with_its_label_left(rig: &Rig) {
                rig.sim.set_body("Do another thing.");
                rig.sim.fail("--add-label", 1);
                assert!(claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).is_err());
                assert_eq!(rig.sim.labels(), ["factory:ready"]);
                let refused = record(rig);
                assert_eq!(refused.state, DirectorState::Refused);
                assert_eq!(refused.refused_label.as_deref(), Some(READIED_AT));
                one_refusal(rig);
            }

            fn trusted_labellers() -> [(Rig, &'static str); 2] {
                let mut by_the_bot = needs_info_rig();
                by_the_bot.project.bot = Some(APP_BOT.into());
                by_the_bot.sim.set_approval(with_the_bot(&approval_answer(
                    READIED_AT,
                    APP_SLUG,
                    &[],
                )));
                answered(&by_the_bot, 2, sent(&by_the_bot));

                let mut by_the_login = needs_info_rig();
                by_the_login.config.instructors = vec![LOGIN.into()];
                recorded_by(&by_the_login, needs_info(), "Make it faster", LOGIN);
                drafted(&by_the_login, answer());
                readied(&by_the_login, 2, sent(&by_the_login));
                [(by_the_bot, APP_SLUG), (by_the_login, LOGIN)]
            }

            #[test]
            fn a_trusted_label_left_by_a_refusal_is_moved_back_and_not_taken_as_an_approval() {
                for (rig, _) in trusted_labellers() {
                    refused_with_its_label_left(&rig);
                    moved_back(&rig, "factory:needs-info");
                    one_refusal(&rig);
                }
            }

            #[test]
            fn a_trusted_label_put_on_after_a_refusal_is_an_ordinary_approval() {
                for (rig, by) in trusted_labellers() {
                    refused_with_its_label_left(&rig);
                    rig.sim
                        .set_approval(with_the_bot(&approval_answer(LATER, by, &[])));
                    let run = accepted(&rig);
                    assert_eq!(rig.steps(&run)[0], format!("approved {LATER}"));
                    one_refusal(&rig);
                }
            }

            #[test]
            fn an_accepted_answer_writes_no_refused_event() {
                let rig = needs_info_rig();
                answered(&rig, 2, sent(&rig));
                accepted(&rig);
                assert!(events(&rig).is_empty());
            }
        }
    }

    mod an_issue_that_names_its_base {
        use super::*;

        pub(super) fn claimed_with_body(body: &str) -> (Rig, RunId) {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            rig.sim.set_body(body);
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            (rig, run)
        }

        #[test]
        fn launches_from_the_named_branch_on_origin_and_records_it() {
            let (mut rig, run) = claimed_with_body("Do it.\n\n## Base\nrelease/2\n");
            rig.sim.add_branch("release/2");
            pass(&rig, &run);
            match &creates(&rig)[..] {
                [Call::Create { request, .. }] => assert_eq!(
                    request.checkout,
                    Checkout::NewBranch {
                        base: "release/2".into(),
                        branch: Some("fac/8-1".into())
                    }
                ),
                other => panic!("{other:?}"),
            }
            assert!(
                rig.steps(&run)
                    .contains(&"launch-base release/2".to_string())
            );
            show_workspace(&mut rig);
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(
                    first,
                    &messages::launch(REPO, ISSUE.into(), LOGIN, Some("release/2"), BODY_PATH)
                ),
                other => panic!("{other:?}"),
            }
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.data["base"], "release/2");
        }

        #[test]
        fn a_decision_cut_short_leaves_no_base_to_the_next_decision() {
            let (mut rig, run) = claimed_with_body("Do it.");
            rig.step(&run, "launch-model sonnet");
            rig.step(&run, "launch-base release/2");
            pass(&rig, &run);
            match &creates(&rig)[..] {
                [Call::Create { request, .. }] => assert_eq!(
                    request.checkout,
                    Checkout::NewBranch {
                        base: "main".into(),
                        branch: Some("fac/8-1".into())
                    }
                ),
                other => panic!("{other:?}"),
            }
            show_workspace(&mut rig);
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(
                    first,
                    &messages::launch(REPO, ISSUE.into(), LOGIN, None, BODY_PATH)
                ),
                other => panic!("{other:?}"),
            }
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.data["base"], "main");
        }

        #[test]
        fn an_issue_with_no_base_records_the_project_s_base_and_says_nothing_more() {
            let (mut rig, run) = claimed_with_body("Do it.");
            pass(&rig, &run);
            show_workspace(&mut rig);
            pass(&rig, &run);
            assert!(!rig.steps(&run).iter().any(|s| s.starts_with("launch-base")));
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.data["base"], "main");
        }

        #[test]
        fn a_base_that_is_not_a_branch_name_goes_stuck_before_any_launch_is_sent() {
            let (rig, run) = claimed_with_body("## Base\nrelease..2\n");
            let step = pass(&rig, &run);
            assert_eq!(
                step,
                StartStep::Stuck {
                    reason: messages::base_not_a_branch("release..2")
                }
            );
            assert!(calls(&rig).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn a_base_that_origin_does_not_have_goes_stuck_before_any_launch_is_sent() {
            let (rig, run) = claimed_with_body("## Base\nrelease/2\n");
            let step = pass(&rig, &run);
            assert_eq!(
                step,
                StartStep::Stuck {
                    reason: messages::base_not_on_origin("release/2")
                }
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_base_with_an_empty_or_dot_segment_is_not_a_branch_name() {
            for base in ["release//2", "release/./2", "release/../2"] {
                let (rig, run) = claimed_with_body(&format!("## Base\n{base}\n"));
                assert_eq!(
                    pass(&rig, &run),
                    StartStep::Stuck {
                        reason: messages::base_not_a_branch(base)
                    },
                    "{base}"
                );
            }
        }

        #[test]
        fn a_base_whose_lookup_fails_claims_and_waits_for_the_next_pass() {
            let (rig, run) = claimed_with_body("## Base\nrelease/2\n");
            rig.sim.add_branch("release/2");
            rig.sim.fail("git/ref/heads", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(creates(&rig).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
        }

        #[test]
        fn the_first_send_records_the_base_it_decided_before_the_launch() {
            let (rig, run) = claimed_with_body("## Base\nrelease/2\n");
            rig.sim.add_branch("release/2");
            pass(&rig, &run);
            let steps = rig.steps(&run);
            let base = steps
                .iter()
                .position(|s| s == "launch-base release/2")
                .unwrap();
            let requested = steps
                .iter()
                .position(|s| s.starts_with("workspace-requested"))
                .unwrap();
            assert!(base < requested);
        }
    }

    mod a_fresh_ready_issue {
        use super::*;

        #[test]
        fn sends_the_launch_message_under_the_project_s_login() {
            let (rig, _run) = started();
            match &start_sessions(&rig)[..] {
                [Call::StartSession { login, first, .. }] => {
                    assert_eq!(login, LOGIN);
                    assert_eq!(first, &launch_message());
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_build_on_another_machine_sends_the_same_launch_message() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(elsewhere())).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            rig.view = StoreView::builder()
                .online(elsewhere())
                .workspace(workspace_record(elsewhere(), ws_id(), "fac/8-1"))
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(first, &launch_message()),
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn launches_on_the_fleet_s_model_and_effort_and_records_the_model_in_the_first_pass() {
            let mut rig = Rig::new();
            rig.settings.fleet.model = "claude-opus-4-1".into();
            rig.settings.fleet.effort = "high".into();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker.on_start_session(Ok(session()));
            let run = claim_run(&rig);
            pass(&rig, &run);
            assert!(
                rig.steps(&run)
                    .contains(&"launch-model claude-opus-4-1".to_string())
            );
            show_workspace(&mut rig);
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { model, effort, .. }] => {
                    assert_eq!(model, "claude-opus-4-1");
                    assert_eq!(effort, "high");
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_launch_decided_again_writes_its_model_over_one_a_crash_left_unsent() {
            let (rig, run) = claimed_rig();
            rig.step(&run, "launch-model stale-model");
            pass(&rig, &run);
            let fleet = rig.settings.fleet.model.clone();
            assert_eq!(
                rig.steps(&run)
                    .into_iter()
                    .rfind(|s| s.starts_with("launch-model "))
                    .unwrap(),
                format!("launch-model {fleet}")
            );
            assert_eq!(read_progress(&rig.events(&run)).launch_model, Some(fleet));
        }

        #[test]
        fn records_the_fleet_s_model_with_its_effort_as_the_first_option() {
            let (rig, run) = started();
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            let options = &launched.data["model_options"];
            assert_eq!(options[0]["id"], "effort");
            assert_eq!(options[0]["value"], rig.settings.fleet.effort.as_str());
            assert_eq!(launched.data["model"], rig.settings.fleet.model.as_str());
        }

        #[test]
        fn records_a_launch_that_has_no_worktree_yet() {
            let (rig, run) = claimed_rig();
            rig.step(&run, &format!("workspace-created {}", ws_id()));
            rig.write(
                &run,
                Event::SessionLaunched {
                    thread_id: session().to_string(),
                    worktree: None,
                    branch: None,
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: None,
                    title: None,
                },
            );
            let seen = rig.ctx().seen(&run).unwrap();
            assert_eq!(seen.thread_id, Some(session().to_string()));
            assert_eq!(seen.worktree, None);
            let at =
                crate::factory::runs::progress_from(&run, CauseStep::Start, &seen, State::Building);
            assert_eq!(at.worktree, Some(ws_id().to_string()));
        }
    }

    mod an_issue_in_triage_that_is_ours {
        use super::*;

        #[test]
        fn the_new_attempt_comes_after_a_finished_older_run_and_the_older_run_is_left_alone() {
            let rig = Rig::new();
            let first = run_id(1);
            rig.step(&first, &format!("approved {LABELED_AT}"));
            rig.moved(&first, State::Ready, State::Triage);
            rig.ledger
                .finish(
                    &first,
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Start, "test"),
                    None,
                )
                .unwrap();
            let before = rig.events(&first);
            assert_eq!(claim_run(&rig), run_id(2));
            assert_eq!(rig.events(&first), before);
        }

        #[test]
        fn with_an_unfinished_run_that_records_no_approval_goes_stuck_in_that_run() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.write(
                &run,
                Event::Claimed {
                    machine: rig.machine.to_string(),
                    github_user: LOGIN.into(),
                },
            );
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn with_an_unfinished_run_in_stuck_finishes_it_and_goes_stuck_in_a_new_attempt() {
            let rig = Rig::new();
            let first = run_id(1);
            rig.step(&first, &format!("approved {LABELED_AT}"));
            rig.moved(&first, State::Ready, State::Triage);
            rig.moved(&first, State::Triage, State::Stuck);
            rig.sim.set_body("## Base\nrelease..2\n");
            let run = claim_run(&rig);
            assert_eq!(run, run_id(2));
            assert!(rig.finished(&first));
            assert_eq!(rig.events(&first).pop().unwrap().data["outcome"], "stuck");
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: messages::base_not_a_branch("release..2")
                }
            );
            assert!(rig.finished(&run));
        }

        #[test]
        fn goes_on_with_a_triage_run_of_ours_as_start_does() {
            let (rig, run) = claimed_rig();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(creates(&rig).len(), 1);
        }

        #[test]
        fn winds_up_with_nothing_written_a_ready_issue_someone_is_assigned_to() {
            let (rig, run) = claimed_rig();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&["someone"]);
            let writes = rig.sim.writes();
            assert!(matches!(pass(&rig, &run), StartStep::Released { .. }));
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes(), writes);
            assert_eq!(rig.sim.assignees(), ["someone"]);
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn winds_up_taking_only_its_own_assignment_off_a_stuck_issue_whose_run_never_went_stuck_a_person_stopped_it()
         {
            let (rig, run) = claimed_rig();
            rig.sim.set_labels(&["factory:stuck"]);
            let writes = rig.sim.writes().len();
            assert!(matches!(pass(&rig, &run), StartStep::Released { .. }));
            assert!(rig.finished(&run));
            let after = rig.sim.writes();
            assert_eq!(after.len(), writes + 1, "{after:?}");
            assert!(
                after[writes].contains(&format!("--remove-assignee {LOGIN}")),
                "{after:?}"
            );
            assert!(rig.sim.assignees().is_empty());
            assert_eq!(rig.sim.labels(), ["factory:stuck"]);
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn leaves_a_stuck_issue_alone_when_its_run_is_finished_or_it_has_none() {
            let (rig, run) = claimed_rig();
            rig.sim.set_labels(&["factory:stuck"]);
            rig.ledger
                .finish(
                    &run,
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Start, "test"),
                    None,
                )
                .unwrap();
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert!(matches!(pass(&rig, &run_id(5)), StartStep::Skipped { .. }));
            assert!(rig.ledger.read(&run_id(5)).unwrap().is_empty());
            assert!(calls(&rig).is_empty());
        }
    }

    mod the_launch_decided {
        use super::*;

        #[test]
        fn the_workspace_is_asked_for_on_the_run_s_own_project() {
            let (rig, run) = claimed_rig();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            match &creates(&rig)[..] {
                [Call::Create { request, .. }] => {
                    assert_eq!(request.project, project_id());
                    assert_eq!(request.tag.project, project_id());
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn the_fleet_s_default_model_and_the_session_s_model_are_never_empty() {
            assert!(!fleet_default_model().is_empty());
            let (rig, _run) = started();
            match &start_sessions(&rig)[..] {
                [Call::StartSession { model, .. }] => assert!(!model.is_empty()),
                other => panic!("{other:?}"),
            }
        }

        fn fleet_default_model() -> String {
            foundry_proto::factory::FactorySettings::default().model
        }

        #[test]
        fn the_workspace_is_named_for_the_attempt_and_tagged_with_the_run() {
            let (rig, run) = claimed_rig();
            pass(&rig, &run);
            match &creates(&rig)[..] {
                [Call::Create { request, .. }] => {
                    assert_eq!(request.name, "fac/8-1");
                    assert_eq!(request.tag.run, run.to_string());
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_claim_succeeds_and_calls_no_worker_while_the_worker_is_unreachable() {
            let rig = Rig::new();
            rig.worker
                .on_create(Err(WorkerError::Unreachable("down".into())));
            assert!(matches!(
                claim_it_for_the_launch(&rig),
                ClaimOutcome::Claimed { .. }
            ));
            assert!(calls(&rig).is_empty());
        }

        fn claim_it_for_the_launch(rig: &Rig) -> ClaimOutcome {
            claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap()
        }

        #[test]
        fn a_second_attempt_gets_the_next_number_and_its_own_command_id() {
            let rig = super::an_issue_set_ready_again::rig_for_second_attempt();
            let run = super::an_issue_set_ready_again::second_attempt(&rig);
            assert_eq!(run, run_id(2));
            pass(&rig, &run);
            let request = super::an_issue_set_ready_again::first_create(&rig);
            assert_eq!(request.name, "fac/8-2");
            assert_eq!(request.tag.run, run.to_string());
        }

        #[test]
        fn a_text_that_changed_before_the_second_look_archives_the_session_and_goes_stuck() {
            let (rig, run) = workspace_shown();
            rig.step(&run, "launch-sending");
            rig.sim.set_approval(approval_answer(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T10:30:00Z", "mallory")],
            ));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: TEXT_CHANGED.into()
                }
            );
            assert!(calls(&rig).contains(&Call::EndSessions { workspace: ws_id() }));
            assert!(start_sessions(&rig).is_empty());
        }

        #[test]
        fn an_archive_that_fails_is_an_error_before_anything_is_written_and_the_next_start_retries()
        {
            let (rig, run) = workspace_shown();
            rig.step(&run, "launch-sending");
            rig.sim.set_approval(approval_answer(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T10:30:00Z", "mallory")],
            ));
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("down".into())));
            let writes = rig.sim.writes();
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.writes(), writes);
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(!rig.finished(&run));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert!(rig.finished(&run));
            assert_eq!(
                calls(&rig)
                    .iter()
                    .filter(|call| matches!(call, Call::EndSessions { .. }))
                    .count(),
                2
            );
        }

        #[test]
        fn the_second_look_comes_before_the_launch_is_sent_and_the_label_after_the_launch_is_recorded()
         {
            let (rig, run) = started();
            let trail: Vec<String> = rig
                .events(&run)
                .into_iter()
                .map(|event| match event.data["step"].as_str() {
                    Some(step) => step.to_owned(),
                    None => event.event,
                })
                .collect();
            let at = |what: &str| trail.iter().position(|t| t == what).unwrap();
            let building = trail.iter().rposition(|t| t == "state_changed").unwrap();
            assert!(at("approval-rechecked") < at("launch-sending"));
            assert!(at("launch-sending") < at("session_launched"));
            assert!(at("session_launched") < building);
        }

        #[test]
        fn a_label_change_that_fails_after_the_launch_is_a_runner_error_with_no_rollback() {
            let (rig, run) = workspace_shown();
            rig.sim.fail("--add-label factory:building", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(rig.names(&run).contains(&"session_launched".to_string()));
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(!rig.finished(&run));
            assert!(
                !calls(&rig)
                    .iter()
                    .any(|call| matches!(call, Call::EndSessions { .. }))
            );
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(rig.sim.labels(), vec!["factory:building"]);
            assert_eq!(start_sessions(&rig).len(), 1);
            assert!(
                rig.events(&run)
                    .iter()
                    .any(|e| e.event == "state_changed" && e.data["to"] == "building")
            );
        }

        #[test]
        fn an_unassign_that_fails_in_the_stuck_path_is_a_runner_error() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(1));
            rig.worker.on_tail(Ok("boom".into()));
            rig.sim.fail("--remove-assignee", 1);
            assert!(matches!(
                advance(&rig.ctx(), &run),
                Err(RunError::Tracker(_))
            ));
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(!rig.finished(&run));
        }
    }

    mod a_launch_that_an_earlier_pass_may_have_sent {
        use super::*;

        #[test]
        fn a_start_asked_for_again_sends_the_same_launch_message() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = claim_run(&rig);
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            let _ = advance(&rig.ctx(), &run);
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [
                    Call::StartSession { first: one, .. },
                    Call::StartSession { first: two, .. },
                ] => {
                    assert_eq!(one, two)
                }
                other => panic!("{other:?}"),
            }
        }
    }

    mod a_resume {
        use super::*;

        #[test]
        fn with_no_session_launches_and_then_looks_at_the_text_once() {
            let (rig, run) = workspace_shown();
            let graphql = |rig: &Rig| {
                rig.sim
                    .calls()
                    .iter()
                    .filter(|call| call.iter().any(|a| a == "graphql"))
                    .count()
            };
            let before = graphql(&rig);
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            let looked = graphql(&rig) - before;
            assert!(looked >= 1);
            pass(&rig, &run);
            assert_eq!(graphql(&rig) - before, looked);
            assert_eq!(
                rig.steps(&run)
                    .iter()
                    .filter(|s| *s == "approval-rechecked")
                    .count(),
                1
            );
        }

        #[test]
        fn with_a_session_that_was_not_looked_at_again_does_not_launch_again() {
            let (rig, run) = started();
            let asked = rig.sim.calls().len();
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(start_sessions(&rig).len(), 1);
            assert!(
                rig.sim.calls()[asked..]
                    .iter()
                    .all(|call| !call.iter().any(|a| a == "graphql"))
            );
        }

        #[test]
        fn with_a_second_look_that_passed_does_not_repeat_it() {
            let (rig, run) = started();
            let rechecked = |rig: &Rig, run: &RunId| {
                rig.steps(run)
                    .iter()
                    .filter(|s| *s == "approval-rechecked")
                    .count()
            };
            assert_eq!(rechecked(&rig, &run), 1);
            pass(&rig, &run);
            pass(&rig, &run);
            assert_eq!(rechecked(&rig, &run), 1);
        }
    }

    mod stopping_a_session_that_goes_stuck {
        use super::*;

        #[test]
        fn a_removal_that_cannot_archive_the_threads_on_the_worktree_is_an_error_with_nothing_written_and_the_next_start_removes_it()
         {
            let (rig, run) = started();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("down".into())));
            let writes = rig.sim.writes();
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.writes(), writes);
            assert!(!rig.finished(&run));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert!(rig.finished(&run));
            assert_eq!(
                calls(&rig)
                    .iter()
                    .filter(|call| matches!(call, Call::EndSessions { .. }))
                    .count(),
                2
            );
        }

        #[test]
        fn a_stuck_line_on_an_issue_a_person_closes_during_the_pass_abandons_the_run() {
            let (mut rig, run) = started();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            let seen = issue_views(&rig.sim.calls(), ISSUE);
            rig.sim.close_after("issue view", seen + 1);
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes(), writes);
        }

        #[test]
        fn a_stuck_line_on_an_issue_the_runs_own_merge_closes_during_the_pass_ends_the_run() {
            let (mut rig, run) = started();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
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
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
            let seen = issue_views(&rig.sim.calls(), ISSUE);
            rig.sim.close_after("issue view", seen + 1);
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), StartStep::Ended);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes(), writes);
        }

        #[test]
        fn a_thread_t3_no_longer_knows_is_stopped_at_the_worktree_the_ledger_records() {
            let (mut rig, run) = started();
            rig.view = StoreView::builder().online(rig.machine).build();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert!(calls(&rig).contains(&Call::EndSessions { workspace: ws_id() }));
        }
    }

    mod a_closed_issue_of_a_run {
        use super::*;

        #[test]
        fn is_the_same_for_resume() {
            let (rig, run) = claimed_rig();
            rig.sim.set_closed(true);
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes(), writes);
            let (rig, run) = started();
            rig.sim.set_closed(true);
            let writes = rig.sim.writes();
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert!(calls(&rig).contains(&Call::EndSessions { workspace: ws_id() }));
            assert_eq!(rig.sim.writes(), writes);
        }

        #[test]
        fn leaves_the_actor_out_when_github_names_none_or_cannot_be_asked() {
            let (rig, run) = claimed_rig();
            rig.sim.set_closed(true);
            pass(&rig, &run);
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.event, "finished");
            assert!(finished.cause.unwrap().get("actor").is_none());
        }
    }

    mod the_resume_cases {
        use super::an_issue_set_ready_again::{
            first_create, rig_for_second_attempt, show_second, url,
        };
        use super::*;

        #[derive(Default)]
        struct Earlier<'a> {
            launched: Option<&'a str>,
            recorded: Option<&'a str>,
            resumed_from: Option<(RunId, &'a str)>,
            pr: Option<u64>,
            reason: &'a str,
            interrupted: Option<(bool, Option<&'a str>)>,
            launched_again: &'a [&'a str],
            sandbox_waiting: bool,
            stop: Option<Stop>,
            questions: bool,
        }

        fn stuck_stop(code: &str, stop: &Stop) -> String {
            let decision = crate::factory::runs::StuckStop {
                code: code.into(),
                stop: stop.clone(),
            };
            format!("stuck-stop {}", serde_json::to_string(&decision).unwrap())
        }

        fn earlier(rig: &Rig, attempt: u32, e: &Earlier<'_>) {
            let run = run_id(attempt);
            let end = Cause::new(CauseStep::Watch, e.reason);
            rig.step(&run, &format!("approved {LABELED_AT}"));
            rig.moved(&run, State::Ready, State::Triage);
            let launched = |branch: Option<&str>, from: Option<&(RunId, &str)>| {
                rig.write(
                    &run,
                    Event::SessionLaunched {
                        thread_id: session().to_string(),
                        worktree: Some(ws_id().to_string()),
                        branch: branch.map(Into::into),
                        model_instance: None,
                        model: None,
                        model_options: None,
                        resumed_from: from.map(|(run, branch)| ResumedFrom {
                            run: run.to_string(),
                            branch: (*branch).into(),
                        }),
                        base: None,
                        title: None,
                    },
                );
            };
            launched(e.launched, e.resumed_from.as_ref());
            rig.moved(&run, State::Triage, State::Building);
            if let Some(pr) = e.pr {
                rig.write(&run, Event::PrOpened { pr, url: url(pr) });
            }
            if let Some((relaunch, branch)) = e.interrupted {
                rig.write(
                    &run,
                    Event::SessionInterrupted {
                        resumes: 1,
                        relaunch,
                        run_ordinal: if relaunch { None } else { Some(1) },
                        branch: branch.map(Into::into),
                        t3_error: None,
                        ended_in_pass: 2,
                    },
                );
            }
            for branch in e.launched_again {
                launched(Some(branch), None);
            }
            if e.sandbox_waiting {
                rig.step(&run, "sandbox-waiting");
            }
            if let Some(stop) = &e.stop {
                rig.step(&run, &stuck_stop(e.reason, stop));
            }
            if e.questions {
                rig.write(
                    &run,
                    Event::QuestionsPosted {
                        questions: "1. Which?".into(),
                    },
                );
                rig.moved(&run, State::Building, State::NeedsInfo);
                rig.ledger
                    .finish(&run, Outcome::NeedsInfo, None, None, &end, None)
                    .unwrap();
            } else {
                rig.ledger
                    .write(
                        &run,
                        &Event::Stuck {
                            reason: "the run ended".into(),
                            branch: e.recorded.map(Into::into),
                            commits_ahead: Some(2),
                        },
                        &end,
                    )
                    .unwrap();
                rig.moved(&run, State::Building, State::Stuck);
                rig.ledger
                    .finish(&run, Outcome::Stuck, None, None, &end, None)
                    .unwrap();
            }
        }

        fn open_pull(rig: &Rig, pr: u64, head: &str) {
            rig.sim.set_pull(
                pr,
                SimPull {
                    state: "OPEN",
                    draft: true,
                    head: head.into(),
                    base: "main".into(),
                    cross: false,
                },
            );
        }

        fn next(rig: &Rig) -> RunId {
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            claim_run(rig)
        }

        fn on_branch(name: &str) -> Checkout {
            Checkout::Branch { name: name.into() }
        }

        fn plain(rig: &Rig) {
            assert!(
                matches!(first_create(rig).checkout, Checkout::NewBranch { .. }),
                "{:?}",
                first_create(rig).checkout
            );
        }

        fn lookups(rig: &Rig) -> Vec<String> {
            rig.sim
                .calls()
                .iter()
                .map(|call| call.join(" "))
                .filter(|call| call.contains("git/ref/heads/"))
                .map(|call| call.rsplit("heads/").next().unwrap().to_owned())
                .collect()
        }

        fn time_limited<'a>(launched: Option<&'a str>, recorded: Option<&'a str>) -> Earlier<'a> {
            Earlier {
                launched,
                recorded,
                reason: StuckCode::TimeLimit.as_str(),
                ..Earlier::default()
            }
        }

        #[test]
        fn continues_from_its_branch_after_a_run_whose_interruption_was_resumed_in_its_own_thread()
        {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    launched: Some("fac/8-1"),
                    resumed_from: Some((run_id(1), "fac/old")),
                    interrupted: Some((false, Some("fac/8-1"))),
                    reason: "session-ended-badly",
                    ..Earlier::default()
                },
            );
            rig.sim.add_branch("fac/8-1");
            rig.sim.add_branch("fac/old");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            assert_eq!(lookups(&rig), vec!["fac/8-1"]);
        }

        #[test]
        fn of_a_resumed_run_falls_back_to_the_branch_its_session_was_told_to_push_to() {
            let rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            earlier(
                &rig,
                2,
                &Earlier {
                    resumed_from: Some((run_id(1), "fac/8-1")),
                    ..time_limited(None, Some("fac/own"))
                },
            );
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            assert_eq!(run, run_id(3));
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            assert_eq!(lookups(&rig), vec!["fac/own", "fac/8-1"]);
        }

        #[test]
        fn of_a_resumed_run_continues_from_the_branch_its_stuck_line_records_when_origin_has_it() {
            let rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            earlier(
                &rig,
                2,
                &Earlier {
                    resumed_from: Some((run_id(1), "fac/8-1")),
                    ..time_limited(None, Some("fac/own"))
                },
            );
            rig.sim.add_branch("fac/own");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/own"));
            assert_eq!(lookups(&rig), vec!["fac/own"]);
        }

        mod after_a_sandbox_wait {
            use std::sync::atomic::Ordering;

            use super::*;
            use crate::sandbox::SANDBOX_REASON;

            fn held_too_long(reason: &str) -> Stop {
                Stop {
                    sandbox: true,
                    ..Stop::new(reason)
                }
            }

            fn refused_resume() -> Earlier<'static> {
                Earlier {
                    launched: Some("fac/8-1"),
                    interrupted: Some((false, Some("fac/8-1"))),
                    sandbox_waiting: true,
                    stop: Some(held_too_long(SANDBOX_REASON)),
                    reason: StuckCode::ResumeLaunchFailed.as_str(),
                    ..Earlier::default()
                }
            }

            fn never_launched(rig: &Rig, attempt: u32, steps: &[&str]) {
                let run = run_id(attempt);
                let end = Cause::new(CauseStep::Watch, StuckCode::LaunchFailed.as_str());
                rig.step(&run, &format!("approved {LABELED_AT}"));
                rig.moved(&run, State::Ready, State::Triage);
                for step in steps {
                    rig.step(&run, step);
                }
                rig.step(
                    &run,
                    &stuck_stop(
                        StuckCode::LaunchFailed.as_str(),
                        &held_too_long(SANDBOX_REASON),
                    ),
                );
                rig.ledger
                    .write(
                        &run,
                        &Event::Stuck {
                            reason: SANDBOX_REFUSAL.into(),
                            branch: None,
                            commits_ahead: None,
                        },
                        &end,
                    )
                    .unwrap();
                rig.moved(&run, State::Triage, State::Stuck);
                rig.ledger
                    .finish(&run, Outcome::Stuck, None, None, &end, None)
                    .unwrap();
            }

            #[test]
            fn of_a_resume_continues_from_the_interrupted_sessions_branch() {
                let mut rig = rig_for_second_attempt();
                earlier(&rig, 1, &refused_resume());
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                show_second(&mut rig, "fac/8-2");
                pass(&rig, &run);
                match &start_sessions(&rig)[..] {
                    [Call::StartSession { first, .. }] => assert_eq!(
                        first,
                        &messages::resumed(
                            REPO,
                            ISSUE.into(),
                            LOGIN,
                            &ResumeFrom::Sandbox {
                                run: run_id(1),
                                branch: "fac/8-1".into()
                            },
                            None,
                            BODY_PATH
                        )
                    ),
                    other => panic!("{other:?}"),
                }
            }

            #[test]
            fn of_a_resume_falls_back_to_the_branch_the_run_itself_continued() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
                earlier(
                    &rig,
                    2,
                    &Earlier {
                        launched: Some("fac/8-2"),
                        resumed_from: Some((run_id(1), "fac/8-1")),
                        interrupted: Some((false, Some("fac/8-2"))),
                        ..refused_resume()
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                assert_eq!(lookups(&rig), vec!["fac/8-2", "fac/8-1"]);
            }

            #[test]
            fn before_a_first_session_continues_from_the_branch_that_launch_was_to_continue() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
                never_launched(&rig, 2, &["launch-resuming fac/8-1", "sandbox-waiting"]);
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                assert_eq!(run, run_id(3));
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            }

            #[test]
            fn of_a_first_launch_from_base_starts_from_base() {
                let rig = rig_for_second_attempt();
                never_launched(&rig, 1, &["sandbox-waiting"]);
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
                assert!(lookups(&rig).is_empty());
            }

            #[test]
            fn that_ended_before_a_resume_launch_failed_starts_from_base() {
                for sandbox_waiting in [true, false] {
                    let rig = rig_for_second_attempt();
                    earlier(
                        &rig,
                        1,
                        &Earlier {
                            sandbox_waiting,
                            stop: Some(Stop::new(messages::LAUNCH_FAILED)),
                            ..refused_resume()
                        },
                    );
                    rig.sim.add_branch("fac/8-1");
                    let run = next(&rig);
                    pass(&rig, &run);
                    plain(&rig);
                    assert!(lookups(&rig).is_empty());
                }
            }

            #[test]
            fn is_known_by_the_recorded_cause_whatever_the_stop_says() {
                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        stop: Some(held_too_long("an earlier wording of the reason")),
                        ..refused_resume()
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));

                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        stop: Some(Stop::new(SANDBOX_REASON)),
                        ..refused_resume()
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
            }

            fn retried_after_a_held_launch_ends_with(refusal: WorkerError) -> Checkout {
                let mut rig = Rig::new();
                rig.worker.on_create(Ok(ws_id()));
                rig.worker.on_create(Ok(ws_id()));
                earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
                rig.sim.add_branch("fac/8-1");
                let second = next(&rig);
                pass(&rig, &second);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                show_second(&mut rig, "fac/8-2");
                let cell = clocked(&mut rig);
                rig.worker
                    .on_start_session(Err(WorkerError::Held(SANDBOX_REFUSAL.into())));
                assert!(advance(&rig.ctx(), &second).is_err());
                cell.fetch_add(SANDBOX_LAST_WAIT, Ordering::SeqCst);
                rig.worker.on_start_session(Err(refusal));
                assert!(matches!(pass(&rig, &second), StartStep::Stuck { .. }));
                let third = next(&rig);
                assert_eq!(third, run_id(3));
                pass(&rig, &third);
                match &creates(&rig)[..] {
                    [_, Call::Create { request, .. }] => request.checkout.clone(),
                    other => panic!("{other:?}"),
                }
            }

            #[test]
            fn that_lasted_until_the_run_was_stuck_continues_from_the_branch() {
                assert_eq!(
                    retried_after_a_held_launch_ends_with(WorkerError::Held(
                        SANDBOX_REFUSAL.into()
                    )),
                    on_branch("fac/8-1")
                );
            }

            #[test]
            fn that_ended_before_the_launch_failed_for_another_cause_says_nothing_of_the_sandbox() {
                let checkout = retried_after_a_held_launch_ends_with(WorkerError::Failed(
                    "this machine's skills hub has no factory-build".into(),
                ));
                assert!(
                    matches!(checkout, Checkout::NewBranch { .. }),
                    "{checkout:?}"
                );
            }

            #[test]
            fn at_a_feedback_round_with_no_open_pull_request_starts_from_base() {
                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        reason: StuckCode::FeedbackLaunchFailed.as_str(),
                        ..refused_resume()
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
            }
        }

        mod after_a_session_api_error {
            use super::*;

            fn failed<'a>(launched: Option<&'a str>, recorded: Option<&'a str>) -> Earlier<'a> {
                Earlier {
                    launched,
                    recorded,
                    reason: "session-api-error",
                    ..Earlier::default()
                }
            }

            #[test]
            fn continues_from_the_branch_the_run_launched_on_with_words_for_the_failed_request() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &failed(Some("fac/8-1"), Some("fac/8-1")));
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                let mut rig = rig;
                show_second(&mut rig, "fac/8-2");
                pass(&rig, &run);
                match &start_sessions(&rig)[..] {
                    [Call::StartSession { first, .. }] => assert_eq!(
                        first,
                        &messages::resumed(
                            REPO,
                            ISSUE.into(),
                            LOGIN,
                            &ResumeFrom::ApiError {
                                run: run_id(1),
                                branch: "fac/8-1".into()
                            },
                            None,
                            BODY_PATH
                        )
                    ),
                    other => panic!("{other:?}"),
                }
            }

            #[test]
            fn of_a_resumed_run_falls_back_to_the_branch_its_session_was_told_to_push_to() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
                earlier(
                    &rig,
                    2,
                    &Earlier {
                        resumed_from: Some((run_id(1), "fac/8-1")),
                        ..failed(None, Some("fac/own"))
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                assert_eq!(run, run_id(3));
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                assert_eq!(lookups(&rig), vec!["fac/own", "fac/8-1"]);
            }

            #[test]
            fn starts_from_base_when_the_branch_is_not_on_origin() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &failed(Some("fac/8-1"), Some("fac/8-1")));
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
            }
        }

        mod after_a_session_that_ended_badly {
            use super::*;

            fn ended_badly<'a>(
                launched: Option<&'a str>,
                launched_again: &'a [&'a str],
            ) -> Earlier<'a> {
                Earlier {
                    launched,
                    interrupted: (!launched_again.is_empty()).then_some((false, None)),
                    launched_again,
                    reason: StuckCode::SessionEndedBadly.as_str(),
                    ..Earlier::default()
                }
            }

            fn first_message(rig: &mut Rig, run: &RunId) -> String {
                show_second(rig, "fac/8-2");
                pass(rig, run);
                match &start_sessions(rig)[..] {
                    [Call::StartSession { first, .. }] => first.body.clone().unwrap(),
                    other => panic!("{other:?}"),
                }
            }

            #[test]
            fn continues_from_the_branch_it_pushed_and_the_first_message_names_it() {
                let mut rig = rig_for_second_attempt();
                earlier(&rig, 1, &ended_badly(Some("fac/8-1"), &[]));
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                let first = first_message(&mut rig, &run);
                assert!(
                    first.contains(&format!(
                        "A previous attempt of this issue ({}) stopped when its session ended before it reported a result.",
                        run_id(1)
                    )),
                    "{first}"
                );
                assert!(first.contains("`git push origin HEAD:fac/8-1`"), "{first}");
            }

            #[test]
            fn of_a_run_resumed_twice_uses_the_newest_sessions_branch() {
                let rig = rig_for_second_attempt();
                let again = ["fac/8-1-r1", "fac/8-1-r2"];
                earlier(&rig, 1, &ended_badly(Some("fac/8-1"), &again));
                for branch in ["fac/8-1", "fac/8-1-r1", "fac/8-1-r2"] {
                    rig.sim.add_branch(branch);
                }
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1-r2"));
                assert_eq!(lookups(&rig), vec!["fac/8-1-r2"]);
            }

            #[test]
            fn of_a_run_resumed_twice_passes_over_the_sessions_that_pushed_nothing() {
                let rig = rig_for_second_attempt();
                let again = ["fac/8-1-r1", "fac/8-1-r2"];
                earlier(&rig, 1, &ended_badly(Some("fac/8-1"), &again));
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                assert_eq!(lookups(&rig), vec!["fac/8-1-r2", "fac/8-1-r1", "fac/8-1"]);
            }

            #[test]
            fn tries_the_branch_the_run_itself_resumed_from_last() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &time_limited(Some("fac/8-1"), None));
                earlier(
                    &rig,
                    2,
                    &Earlier {
                        resumed_from: Some((run_id(1), "fac/8-1")),
                        ..ended_badly(Some("fac/8-2"), &["fac/8-2-r1"])
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                assert_eq!(run, run_id(3));
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                assert_eq!(lookups(&rig), vec!["fac/8-2-r1", "fac/8-2", "fac/8-1"]);
            }

            #[test]
            fn reads_the_branch_from_the_stuck_line_when_no_launch_line_has_one() {
                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        recorded: Some("fac/8-1"),
                        ..ended_badly(None, &[])
                    },
                );
                rig.sim.add_branch("fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            }

            #[test]
            fn asks_origin_once_for_each_branch_its_launch_lines_name_and_for_no_other() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &time_limited(Some("fac/8-1"), None));
                earlier(
                    &rig,
                    2,
                    &Earlier {
                        recorded: Some("fac/own"),
                        resumed_from: Some((run_id(1), "fac/8-1")),
                        ..ended_badly(Some("fac/8-1"), &["fac/8-2-r1"])
                    },
                );
                rig.sim.add_branch("fac/own");
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
                assert_eq!(lookups(&rig), vec!["fac/8-2-r1", "fac/8-1"]);
            }

            #[test]
            fn of_a_run_relaunched_after_an_interruption_uses_the_newest_sessions_branch() {
                let mut rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        interrupted: Some((true, Some("fac/8-1"))),
                        ..ended_badly(Some("fac/8-1"), &["fac/8-1-r1"])
                    },
                );
                rig.sim.add_branch("fac/8-1");
                rig.sim.add_branch("fac/8-1-r1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1-r1"));
                let first = first_message(&mut rig, &run);
                assert!(first.contains("its session ended before"), "{first}");
            }

            #[test]
            fn starts_from_base_when_none_of_its_branches_is_on_origin() {
                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        resumed_from: Some((run_id(1), "fac/old")),
                        ..ended_badly(Some("fac/8-1"), &["fac/8-1-r1"])
                    },
                );
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
                assert_eq!(lookups(&rig), vec!["fac/8-1-r1", "fac/8-1", "fac/old"]);
            }

            #[test]
            fn continues_the_open_pull_request_before_its_branch() {
                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        pr: Some(12),
                        ..ended_badly(Some("fac/8-1"), &["fac/8-1-r1"])
                    },
                );
                rig.sim.add_branch("fac/8-1-r1");
                open_pull(&rig, 12, "fac/8-1");
                let run = next(&rig);
                pass(&rig, &run);
                assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
                assert!(lookups(&rig).is_empty());
            }

            #[test]
            fn starts_from_base_when_the_issue_text_changed_since_the_earlier_approval() {
                let rig = rig_for_second_attempt();
                earlier(&rig, 1, &ended_badly(Some("fac/8-1"), &[]));
                rig.sim.add_branch("fac/8-1");
                rig.sim.set_approval(approval_answer(
                    "2026-10-04T12:00:00Z",
                    "tom",
                    &[("2026-10-04T11:00:00Z", "tom")],
                ));
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
                assert!(lookups(&rig).is_empty());
            }

            #[test]
            fn starts_from_base_when_the_run_asked_questions() {
                let rig = rig_for_second_attempt();
                earlier(
                    &rig,
                    1,
                    &Earlier {
                        questions: true,
                        ..ended_badly(Some("fac/8-1"), &["fac/8-1-r1"])
                    },
                );
                rig.sim.add_branch("fac/8-1");
                rig.sim.add_branch("fac/8-1-r1");
                let run = next(&rig);
                pass(&rig, &run);
                plain(&rig);
                assert!(lookups(&rig).is_empty());
            }

            #[test]
            fn keeps_its_words_when_the_launch_is_asked_for_again() {
                let mut rig = rig_for_second_attempt();
                earlier(&rig, 1, &ended_badly(Some("fac/8-1"), &["fac/8-1-r1"]));
                rig.sim.add_branch("fac/8-1-r1");
                let run = next(&rig);
                pass(&rig, &run);
                let first = first_message(&mut rig, &run);
                super::super::the_launch_asked_for_again::show_session(
                    &mut rig,
                    SessionState::Idle,
                    None,
                );
                rig.worker.on_send(Ok(0));
                assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
                match &super::super::the_launch_asked_for_again::sends(&rig)[..] {
                    [Call::Send { message, .. }] => {
                        assert_eq!(message.body.as_deref(), Some(first.as_str()));
                        assert!(
                            first.contains("`git push origin HEAD:fac/8-1-r1`"),
                            "{first}"
                        );
                    }
                    other => panic!("{other:?}"),
                }
            }
        }

        #[test]
        fn continues_from_the_branch_a_relaunch_after_an_interruption_left() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    interrupted: Some((true, Some("fac/8-1"))),
                    reason: "session-interrupted",
                    ..Earlier::default()
                },
            );
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            let mut rig = rig;
            show_second(&mut rig, "fac/8-2");
            pass(&rig, &run);
            match &start_sessions(&rig)[..] {
                [Call::StartSession { first, .. }] => assert_eq!(
                    first,
                    &messages::resumed(
                        REPO,
                        ISSUE.into(),
                        LOGIN,
                        &ResumeFrom::Interrupted {
                            run: run_id(1),
                            branch: "fac/8-1".into()
                        },
                        None,
                        BODY_PATH
                    )
                ),
                other => panic!("{other:?}"),
            }
            let launched = rig
                .events(&run)
                .into_iter()
                .find(|e| e.event == "session_launched")
                .unwrap();
            assert_eq!(launched.cause.unwrap()["reason"], "resumed-from-branch");
        }

        #[test]
        fn is_not_made_after_an_interruption_s_relaunch_that_then_asked_questions() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    interrupted: Some((true, Some("fac/8-1"))),
                    questions: true,
                    reason: "session-interrupted",
                    ..Earlier::default()
                },
            );
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            plain(&rig);
            assert!(lookups(&rig).is_empty());
        }

        #[test]
        fn reads_the_branch_from_the_stuck_line_when_the_launch_line_has_none() {
            let rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(None, Some("fac/8-1")));
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
        }

        #[test]
        fn prefers_the_branch_on_the_launch_line() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &time_limited(Some("fac/launched"), Some("fac/8-1")),
            );
            rig.sim.add_branch("fac/launched");
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/launched"));
        }

        #[test]
        fn writes_no_launch_sending_step_when_github_fails_while_deciding() {
            let rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            rig.sim.fail("git/ref/heads", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("launch-sending") || s.starts_with("launch-resuming"))
            );
        }

        #[test]
        fn is_an_error_that_leaves_the_issue_in_triage_when_the_issue_text_cannot_be_read() {
            let rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            rig.sim.fail("graphql", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(creates(&rig).is_empty());
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
        }

        #[test]
        fn is_not_made_when_the_earlier_run_stopped_for_another_reason() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    launched: Some("fac/8-1"),
                    recorded: Some("fac/8-1"),
                    reason: "session-said-stuck",
                    ..Earlier::default()
                },
            );
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            plain(&rig);
            assert!(lookups(&rig).is_empty());
        }

        #[test]
        fn is_not_made_when_the_earlier_run_recorded_no_branch() {
            let rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(None, None));
            let run = next(&rig);
            pass(&rig, &run);
            plain(&rig);
            assert!(lookups(&rig).is_empty());
        }

        #[test]
        fn records_the_decision_in_the_launch_sending_step_before_the_launch_is_sent() {
            let mut rig = rig_for_second_attempt();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            show_second(&mut rig, "fac/8-2");
            pass(&rig, &run);
            let steps = rig.steps(&run);
            let at = |step: &str| steps.iter().position(|s| s == step).unwrap();
            assert!(at("launch-resuming fac/8-1") < at("launch-sending resumed-from fac/8-1"));
        }

        fn rig_whose_first_start_is_lost() -> Rig {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_start_session(Ok(session()));
            rig
        }

        #[test]
        fn sent_again_reuses_the_recorded_decision_and_asks_github_nothing() {
            let mut rig = rig_whose_first_start_is_lost();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            show_second(&mut rig, "fac/8-2");
            assert!(advance(&rig.ctx(), &run).is_err());
            let asked = rig.sim.calls().len();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(
                rig.sim.calls()[asked..]
                    .iter()
                    .map(|call| call.join(" "))
                    .all(|call| !call.contains("git/ref/heads")
                        && !call.contains("closedByPullRequestsReferences")
                        && !call.starts_with("pr view"))
            );
            let resumed = messages::resumed(
                REPO,
                ISSUE.into(),
                LOGIN,
                &ResumeFrom::TimeLimit {
                    run: run_id(1),
                    branch: "fac/8-1".into(),
                },
                None,
                BODY_PATH,
            );
            match &start_sessions(&rig)[..] {
                [
                    Call::StartSession { first: one, .. },
                    Call::StartSession { first: two, .. },
                ] => {
                    assert_eq!(one, &resumed);
                    assert_eq!(two, &resumed);
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn sent_again_after_a_plain_start_stays_plain_though_a_resume_is_now_possible() {
            let mut rig = rig_whose_first_start_is_lost();
            earlier(&rig, 1, &time_limited(Some("fac/8-1"), Some("fac/8-1")));
            let run = next(&rig);
            pass(&rig, &run);
            show_second(&mut rig, "fac/8-2");
            assert!(advance(&rig.ctx(), &run).is_err());
            rig.sim.add_branch("fac/8-1");
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            plain(&rig);
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("launch-resuming"))
            );
            match &start_sessions(&rig)[..] {
                [
                    Call::StartSession { first: one, .. },
                    Call::StartSession { first: two, .. },
                ] => {
                    assert_eq!(one, &launch_message());
                    assert_eq!(two, &launch_message());
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn after_a_session_that_said_stuck_continues_its_pull_request() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    launched: Some("fac/8-1"),
                    pr: Some(12),
                    reason: "session-said-stuck",
                    ..Earlier::default()
                },
            );
            open_pull(&rig, 12, "fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            assert!(
                rig.steps(&run)
                    .contains(&format!("launch-pull-request fac/8-1 {}", url(12)))
            );
        }

        #[test]
        fn is_an_error_that_leaves_the_issue_in_triage_when_github_cannot_read_the_ledger_s_pull_request()
         {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    launched: Some("fac/8-1"),
                    pr: Some(12),
                    reason: "session-said-stuck",
                    ..Earlier::default()
                },
            );
            open_pull(&rig, 12, "fac/8-1");
            let run = next(&rig);
            rig.sim.fail("pr view", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(creates(&rig).is_empty());
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("workspace-requested"))
            );
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
        }

        #[test]
        fn after_a_time_limit_the_pull_request_wins_over_the_branch() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    pr: Some(12),
                    ..time_limited(Some("fac/8-1"), Some("fac/8-1"))
                },
            );
            open_pull(&rig, 12, "fac/8-pr");
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-pr"));
            assert!(
                rig.steps(&run)
                    .contains(&format!("launch-pull-request fac/8-pr {}", url(12)))
            );
        }

        #[test]
        fn is_made_even_when_the_issue_text_changed_since_the_earlier_approval() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    launched: Some("fac/8-1"),
                    pr: Some(12),
                    reason: "session-said-stuck",
                    ..Earlier::default()
                },
            );
            open_pull(&rig, 12, "fac/8-1");
            rig.sim.set_approval(approval_answer(
                "2026-10-04T12:00:00Z",
                "tom",
                &[("2026-10-04T11:00:00Z", "tom")],
            ));
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
        }

        #[test]
        fn with_an_empty_ledger_continues_the_open_pull_request_github_says_closes_the_issue() {
            let rig = rig_for_second_attempt();
            rig.sim.closing_pull(12, "fac/8-1", "main", LOGIN, false);
            let run = claim_run(&rig);
            assert_eq!(run, run_id(1));
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
        }

        fn plain_attempt(rig: &Rig, attempt: u32) {
            earlier(
                rig,
                attempt,
                &Earlier {
                    reason: "session-said-stuck",
                    ..Earlier::default()
                },
            );
        }

        fn with_pull(rig: &Rig, attempt: u32, pr: u64) {
            earlier(
                rig,
                attempt,
                &Earlier {
                    pr: Some(pr),
                    reason: "session-said-stuck",
                    ..Earlier::default()
                },
            );
        }

        #[test]
        fn continues_the_ledger_s_pull_request_of_an_attempt_before_the_last_one() {
            let rig = rig_for_second_attempt();
            with_pull(&rig, 1, 12);
            plain_attempt(&rig, 2);
            open_pull(&rig, 12, "fac/8-1");
            let run = next(&rig);
            assert_eq!(run, run_id(3));
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
        }

        #[test]
        fn continues_the_newest_attempt_s_pull_request_when_two_attempts_recorded_one_each() {
            let rig = rig_for_second_attempt();
            with_pull(&rig, 1, 12);
            with_pull(&rig, 2, 13);
            open_pull(&rig, 12, "fac/8-1");
            open_pull(&rig, 13, "fac/8-2");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-2"));
        }

        #[test]
        fn passes_over_the_ledger_s_pull_request_when_it_is_not_on_this_base_from_a_fork_or_on_a_branch_a_command_cannot_be_handed()
         {
            let rig = rig_for_second_attempt();
            with_pull(&rig, 1, 12);
            with_pull(&rig, 2, 13);
            with_pull(&rig, 3, 14);
            rig.sim.set_pull(
                12,
                SimPull {
                    state: "OPEN",
                    draft: true,
                    head: "fac/8-fork".into(),
                    base: "main".into(),
                    cross: true,
                },
            );
            rig.sim.set_pull(
                13,
                SimPull {
                    state: "OPEN",
                    draft: true,
                    head: "fac/8-other".into(),
                    base: "release".into(),
                    cross: false,
                },
            );
            open_pull(&rig, 14, "-x");
            let run = next(&rig);
            assert_eq!(run, run_id(4));
            pass(&rig, &run);
            plain(&rig);
        }

        #[test]
        fn finds_the_open_pull_request_by_the_project_s_login_and_not_another_s_for_a_resume() {
            let rig = rig_for_second_attempt();
            rig.sim.closing_pull(12, "fac/8-host", "main", LOGIN, false);
            rig.sim
                .closing_pull(13, "fac/8-other", "main", "a-host-login", false);
            let run = claim_run(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-host"));
        }

        #[test]
        fn falls_back_to_the_branch_after_a_time_limit_when_the_pull_request_is_closed() {
            let rig = rig_for_second_attempt();
            earlier(
                &rig,
                1,
                &Earlier {
                    pr: Some(12),
                    ..time_limited(Some("fac/8-1"), Some("fac/8-1"))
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
            rig.sim.add_branch("fac/8-1");
            let run = next(&rig);
            pass(&rig, &run);
            assert_eq!(first_create(&rig).checkout, on_branch("fac/8-1"));
            assert!(
                !rig.steps(&run)
                    .iter()
                    .any(|s| s.starts_with("launch-pull-request"))
            );
        }

        #[test]
        fn is_an_error_that_leaves_the_issue_in_triage_when_github_cannot_list_the_pull_requests() {
            let rig = rig_for_second_attempt();
            let run = claim_run(&rig);
            rig.sim.fail("closedByPullRequestsReferences", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(creates(&rig).is_empty());
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
        }
    }

    mod the_base_cases {
        use super::an_issue_that_names_its_base::claimed_with_body;
        use super::*;

        #[test]
        fn a_base_the_tracker_refuses_as_a_name_is_not_a_branch_name_not_an_error() {
            let (rig, run) = claimed_with_body("## Base\nrelease/2\n");
            rig.sim.refuse("git/ref/heads");
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: messages::base_not_a_branch("release/2")
                }
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_launch_sent_again_keeps_the_base_the_first_send_decided_and_asks_github_nothing() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_start_session(Ok(session()));
            rig.sim.set_body("Do it.\n\n## Base\nrelease/2\n");
            rig.sim.add_branch("release/2");
            let run = claim_run(&rig);
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            assert!(advance(&rig.ctx(), &run).is_err());
            rig.sim.set_body("Do it.");
            let asked = rig.sim.calls().len();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(
                rig.sim.calls()[asked..]
                    .iter()
                    .all(|call| !call.join(" ").contains("git/ref/heads"))
            );
            let wanted = messages::launch(REPO, ISSUE.into(), LOGIN, Some("release/2"), BODY_PATH);
            match &start_sessions(&rig)[..] {
                [
                    Call::StartSession { first: one, .. },
                    Call::StartSession { first: two, .. },
                ] => {
                    assert_eq!(one, &wanted);
                    assert_eq!(two, &wanted);
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_launch_asked_for_again_keeps_the_named_base() {
            let (mut rig, run) = claimed_with_body("Do it.\n\n## Base\nrelease/2\n");
            rig.sim.add_branch("release/2");
            pass(&rig, &run);
            show_workspace(&mut rig);
            pass(&rig, &run);
            super::the_launch_asked_for_again::show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
            match &super::the_launch_asked_for_again::sends(&rig)[..] {
                [Call::Send { message, .. }] => assert_eq!(
                    message,
                    &messages::launch(REPO, ISSUE.into(), LOGIN, Some("release/2"), BODY_PATH)
                ),
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_launch_asked_for_again_keeps_the_resume() {
            let (mut rig, run) = {
                let rig = super::an_issue_set_ready_again::rig_for_second_attempt();
                super::an_issue_set_ready_again::time_limited_first_attempt(&rig, "fac/8-1");
                rig.sim.add_branch("fac/8-1");
                let run = claim_run(&rig);
                (rig, run)
            };
            pass(&rig, &run);
            super::an_issue_set_ready_again::show_second(&mut rig, "fac/8-2");
            pass(&rig, &run);
            super::the_launch_asked_for_again::show_session(&mut rig, SessionState::Idle, None);
            rig.worker.on_send(Ok(0));
            assert_eq!(pass(&rig, &run), StartStep::Resent { session: session() });
            match &super::the_launch_asked_for_again::sends(&rig)[..] {
                [Call::Send { message, .. }] => assert_eq!(
                    message,
                    &messages::resumed(
                        REPO,
                        ISSUE.into(),
                        LOGIN,
                        &ResumeFrom::TimeLimit {
                            run: run_id(1),
                            branch: "fac/8-1".into()
                        },
                        None,
                        BODY_PATH
                    )
                ),
                other => panic!("{other:?}"),
            }
        }
    }

    mod claim_comments_of_several_machines {
        use super::*;

        #[test]
        fn a_claim_another_machine_won_makes_no_run_no_launch_and_no_status_comment() {
            let mut rig = Rig::new();
            rig.guard = Box::new(Lost);
            assert!(matches!(
                claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)),
                Err(RunError::LeaseLost(_))
            ));
            assert!(rig.sim.writes().is_empty());
            assert!(
                rig.ledger
                    .issue_runs(REPO, ISSUE.into())
                    .unwrap()
                    .is_empty()
            );
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_triage_issue_of_the_shared_login_is_not_resumed_when_another_machine_won_it() {
            let rig = Rig::new();
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.foundry_claim(&run_id(2), elsewhere());
            let writes = rig.sim.writes();
            assert!(matches!(pass(&rig, &run_id(1)), StartStep::Skipped { .. }));
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
            assert_eq!(rig.sim.writes(), writes);
        }

        #[test]
        fn a_triage_issue_whose_winning_claim_names_this_machine_is_resumed() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.foundry_claim(&run_id(1), rig.machine);
            assert_eq!(pass(&rig, &run_id(1)), StartStep::Waiting(Wait::Workspace));
            match &creates(&rig)[..] {
                [Call::Create { target, .. }] => {
                    assert_eq!(*target, Target::Machine(rig.machine))
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_triage_run_that_a_later_claim_of_the_issue_beat_is_finished() {
            let (rig, first) = claimed_rig();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let second = claim_run(&rig);
            assert_eq!(second, run_id(2));
            assert!(rig.finished(&first));
            assert!(!rig.finished(&second));
        }

        #[test]
        fn a_failed_claim_that_finds_another_machine_s_claim_landed_takes_nothing() {
            let rig = Rig::new();
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&["another-factory"]);
            let error = RunError::Invalid("the claim call failed".into());
            assert!(repair_claim(&rig.ctx(), ISSUE.into(), &run_id(1), LOGIN, error).is_err());
            assert!(rig.sim.writes().is_empty());
            assert_eq!(rig.sim.assignees(), vec!["another-factory"]);
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
        }

        fn unfinished(rig: &Rig, run: &RunId, state: State) {
            rig.step(run, &format!("approved {LABELED_AT}"));
            rig.moved(run, State::Ready, State::Triage);
            if state != State::Triage {
                rig.moved(run, State::Triage, state);
            }
        }

        #[test]
        fn a_new_claim_finishes_the_earlier_unfinished_runs_and_writes_only_its_own_on_github() {
            let rig = Rig::new();
            unfinished(&rig, &run_id(1), State::Building);
            unfinished(&rig, &run_id(2), State::Triage);
            let run = claim_run(&rig);
            assert_eq!(run, run_id(3));
            assert!(rig.finished(&run_id(1)) && rig.finished(&run_id(2)));
            assert_eq!(rig.sim.writes().len(), 4, "the claim's own writes only");
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_new_claim_leaves_its_own_run_unfinished_and_a_finished_run_untouched() {
            let rig = Rig::new();
            unfinished(&rig, &run_id(1), State::Triage);
            rig.ledger
                .finish(
                    &run_id(1),
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Start, "test"),
                    None,
                )
                .unwrap();
            let before = rig.events(&run_id(1));
            let run = claim_run(&rig);
            assert!(!rig.finished(&run));
            assert_eq!(rig.events(&run_id(1)), before);
        }

        #[test]
        fn a_new_claim_finishes_an_earlier_run_with_no_claimed_line() {
            let rig = Rig::new();
            rig.step(&run_id(1), &format!("approved {LABELED_AT}"));
            assert!(!read_progress(&rig.events(&run_id(1))).claimed);
            claim_run(&rig);
            assert!(rig.finished(&run_id(1)));
        }

        #[test]
        fn a_triage_issue_whose_claim_comments_cannot_be_read_is_not_resumed() {
            let rig = Rig::new();
            rig.sim.set_labels(&["factory:triage"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.foundry_claim(&run_id(1), rig.machine);
            rig.sim.fail("/comments", 1);
            let writes = rig.sim.writes();
            assert!(advance(&rig.ctx(), &run_id(1)).is_err());
            assert!(rig.ledger.read(&run_id(1)).unwrap().is_empty());
            assert_eq!(rig.sim.writes(), writes);
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_failed_claim_whose_claim_comments_cannot_be_read_fails_with_the_claim_s_error() {
            let rig = Rig::new();
            rig.sim.fail("--add-label", usize::MAX);
            match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)) {
                Err(RunError::Tracker(error)) => {
                    assert!(error.to_string().contains("--add-label"), "{error}")
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn a_claimed_run_is_resumed_without_reading_the_issue_s_comments() {
            let (rig, run) = claimed_rig();
            let asked = rig.sim.calls().len();
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert!(
                rig.sim.calls()[asked..]
                    .iter()
                    .all(|call| !call.join(" ").contains("/comments"))
            );
        }
    }

    mod a_start_cut_short {
        use super::*;

        fn end_sessions(rig: &Rig) -> Vec<Call> {
            calls(rig)
                .into_iter()
                .filter(|call| matches!(call, Call::EndSessions { .. }))
                .collect()
        }

        fn archives(rig: &Rig) -> Vec<Call> {
            calls(rig)
                .into_iter()
                .filter(|call| matches!(call, Call::Archive { .. }))
                .collect()
        }

        fn said(rig: &Rig, words: &str) -> usize {
            rig.sim
                .comments()
                .iter()
                .filter(|comment| comment.contains(words))
                .count()
        }

        #[test]
        fn a_stuck_path_cut_short_after_the_label_moved_is_finished_by_the_next_pass() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(1));
            rig.worker.on_tail(Ok("boom".into()));
            rig.sim.fail("--remove-assignee", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert_eq!(rig.sim.assignees(), vec![LOGIN]);
            assert!(!rig.finished(&run));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert!(rig.finished(&run));
            assert!(rig.sim.assignees().is_empty());
            assert_eq!(said(&rig, "could not finish this issue"), 1);
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn a_resumed_stuck_path_posts_the_setup_tail() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(2));
            rig.worker.on_tail(Ok("setup tail words".into()));
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(said(&rig, "could not finish this issue"), 0);
            rig.worker.on_tail(Ok("setup tail words".into()));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert!(stuck_comment(&rig).contains("setup tail words"));
        }

        #[test]
        fn a_stuck_path_cut_short_after_the_unassign_is_finished_by_the_next_pass() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(1));
            rig.worker.on_tail(Ok("boom".into()));
            rig.sim.fail("Factory status", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(rig.sim.assignees().is_empty());
            assert!(!rig.finished(&run));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_withdraw_cut_short_after_the_label_moved_is_finished_by_the_next_pass() {
            let (rig, run) = workspace_shown();
            rig.step(&run, "approval-withdrawn");
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            rig.worker
                .on_archive(Err(WorkerError::Unreachable("down".into())));
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert!(!rig.finished(&run));
            assert!(matches!(pass(&rig, &run), StartStep::Unapproved { .. }));
            assert!(rig.finished(&run));
            assert_eq!(archives(&rig).len(), 2);
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert_eq!(said(&rig, "did not start on this issue"), 1);
        }

        #[test]
        fn a_withdraw_cut_short_after_the_unassign_is_finished_by_the_next_pass() {
            let (rig, run) = workspace_shown();
            rig.step(&run, "approval-withdrawn");
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            rig.sim.fail("--add-label factory:proposed", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(rig.sim.assignees().is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(matches!(pass(&rig, &run), StartStep::Unapproved { .. }));
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert!(rig.finished(&run));
            assert_eq!(archives(&rig).len(), 1);
            assert_eq!(said(&rig, "did not start on this issue"), 1);
        }

        #[test]
        fn a_withdraw_cut_short_and_approved_again_is_finished_with_no_second_comment() {
            let (rig, run) = workspace_shown();
            rig.step(&run, "approval-withdrawn");
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            rig.sim.fail("--add-label factory:proposed", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert_eq!(said(&rig, "did not start on this issue"), 1);
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "tom", &[]));
            assert!(matches!(pass(&rig, &run), StartStep::Unapproved { .. }));
            assert_eq!(said(&rig, "did not start on this issue"), 1);
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
            assert!(rig.sim.assignees().is_empty());
            assert_eq!(archives(&rig).len(), 1);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_withdraw_approved_again_by_the_projects_app_bot_says_nothing_more() {
            use crate::factory::runs::testing::{APP_BOT, APP_SLUG, with_the_bot};
            let withdrawn = |bot: Option<&str>| {
                let (mut rig, run) = workspace_shown();
                rig.project.bot = bot.map(str::to_owned);
                rig.step(&run, "approval-withdrawn");
                rig.sim.set_approval(approval_answer(
                    LABELED_AT,
                    "tom",
                    &[("2026-10-04T10:30:00Z", "mallory")],
                ));
                rig.sim.fail("--add-label factory:proposed", 1);
                assert!(advance(&rig.ctx(), &run).is_err());
                assert_eq!(said(&rig, "did not start on this issue"), 1);
                rig.sim
                    .set_approval(with_the_bot(&approval_answer(LABELED_AT, APP_SLUG, &[])));
                assert!(matches!(pass(&rig, &run), StartStep::Unapproved { .. }));
                assert!(rig.finished(&run));
                said(&rig, "did not start on this issue")
            };
            assert_eq!(withdrawn(Some(APP_BOT)), 1);
            assert_eq!(withdrawn(None), 2);
        }

        #[test]
        fn a_claim_cut_short_after_the_label_is_carried_on_by_the_next_pass() {
            let mut rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.guard = Box::new(HeldFor::new(6));
            assert!(matches!(
                claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)),
                Err(RunError::LeaseLost(_))
            ));
            assert_eq!(rig.sim.labels(), vec!["factory:triage"]);
            assert!(rig.sim.assignees().is_empty());
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            let run = run_id(1);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(rig.sim.assignees(), vec![LOGIN]);
            assert_eq!(creates(&rig).len(), 1);
            assert!(rig.steps(&run).contains(&"claim-assigning".to_string()));
        }

        #[test]
        fn a_whole_claim_later_unassigned_by_a_person_is_skipped() {
            let (rig, run) = claimed_rig();
            rig.sim.set_assignees(&[]);
            let writes = rig.sim.writes().len();
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert_eq!(rig.sim.writes().len(), writes);
            assert!(rig.sim.assignees().is_empty());
            assert!(!rig.steps(&run).contains(&"claim-assigning".to_string()));
        }

        #[test]
        fn a_stuck_decision_with_a_64_kb_tail_is_read_back_and_posts_no_second_comment() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(1));
            rig.worker.on_tail(Ok("y".repeat(70_000)));
            rig.sim.fail("--add-label", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            let stuck_comments = |rig: &Rig| {
                rig.sim
                    .comments()
                    .iter()
                    .filter(|c| c.contains("could not finish this issue"))
                    .count()
            };
            assert_eq!(stuck_comments(&rig), 1);
            assert!(
                rig.steps(&run)
                    .iter()
                    .all(|step| step.len() < 4_000 && !step.contains("yyyyyyyy")),
                "no step holds the tail"
            );
            rig.worker.on_tail(Err(WorkerError::Failed("gone".into())));
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert_eq!(stuck_comments(&rig), 1);
            assert!(start_sessions(&rig).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn a_begun_stuck_path_leaves_an_issue_put_back_to_ready_to_the_claim_step() {
            let (rig, run) = claimed_rig();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let writes = rig.sim.writes().len();
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert_eq!(rig.sim.writes().len(), writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn a_begun_withdraw_leaves_an_issue_put_back_to_ready_to_the_claim_step() {
            let (rig, run) = workspace_shown();
            rig.step(&run, "approval-withdrawn");
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let writes = rig.sim.writes().len();
            let asked = calls(&rig).len();
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert_eq!(rig.sim.writes().len(), writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert_eq!(calls(&rig).len(), asked);
        }

        #[test]
        fn a_begun_stuck_path_on_a_closed_issue_is_abandoned_with_no_writes() {
            let (rig, run) = claimed_rig();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.sim.set_closed(true);
            let writes = rig.sim.writes().len();
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert_eq!(rig.sim.writes().len(), writes);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_setup_whose_tail_the_machine_cannot_give_goes_stuck_with_the_reason_alone() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, None);
            rig.worker
                .on_tail(Err(WorkerError::Failed("the holder is gone".into())));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: SETUP_FAILED.into()
                }
            );
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(!stuck_comment(&rig).contains("the holder is gone"));
        }

        #[test]
        fn a_stuck_comment_that_landed_without_its_line_goes_stuck_with_no_second_start() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Failed("refused".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            rig.sim.lose("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(said(&rig, "could not finish this issue"), 1);
            assert!(!rig.finished(&run));
            assert_eq!(start_sessions(&rig).len(), 1);
            assert!(matches!(pass(&rig, &run), StartStep::Stuck { .. }));
            assert_eq!(start_sessions(&rig).len(), 1);
            assert_eq!(said(&rig, "could not finish this issue"), 1);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
        }

        #[test]
        fn the_approval_withdrawn_step_is_read() {
            let (rig, run) = claimed_rig();
            assert!(!read_progress(&rig.events(&run)).withdrawn);
            rig.step(&run, "approval-withdrawn");
            assert!(read_progress(&rig.events(&run)).withdrawn);
        }

        #[test]
        fn a_start_whose_answer_was_lost_ends_the_sessions_before_it_starts_again() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("did not answer".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(end_sessions(&rig).is_empty());
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            let kinds: Vec<&str> = calls(&rig)
                .iter()
                .map(|call| match call {
                    Call::Create { .. } => "create",
                    Call::StartSession { .. } => "start",
                    Call::EndSessions { .. } => "end",
                    _ => "other",
                })
                .collect();
            assert_eq!(kinds, vec!["create", "start", "end", "start"]);
            assert!(
                rig.steps(&run)
                    .contains(&"launch-ending-sessions".to_string())
            );
        }

        #[test]
        fn a_start_whose_answer_was_lost_adopts_the_factory_session_the_fleet_shows() {
            let (mut rig, run) = workspace_shown();
            rig.step(&run, "launch-sending");
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .session(session_record(
                    rig.machine,
                    session(),
                    ws_id(),
                    SessionState::Working,
                ))
                .turn(foundry_proto::factory::SessionTurn {
                    session: session(),
                    workspace: ws_id(),
                    project: project_id(),
                    turn: 1,
                    prompts: 1,
                    question: false,
                })
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert!(start_sessions(&rig).is_empty());
            assert!(end_sessions(&rig).is_empty());
        }

        #[test]
        fn a_session_with_no_turn_record_is_not_adopted_as_the_runs_own() {
            let (mut rig, run) = workspace_shown();
            rig.step(&run, "launch-sending");
            rig.view = StoreView::builder()
                .online(rig.machine)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .session(session_record(
                    rig.machine,
                    session(),
                    ws_id(),
                    SessionState::Working,
                ))
                .build();
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(start_sessions(&rig).len(), 1);
            assert_eq!(end_sessions(&rig).len(), 1);
        }

        #[test]
        fn a_start_retried_a_pass_later_checks_the_text_again() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("down".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = match claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap() {
                ClaimOutcome::Claimed { run } => run,
                other => panic!("{other:?}"),
            };
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            assert!(advance(&rig.ctx(), &run).is_err());
            rig.sim.set_approval(approval_answer(
                LABELED_AT,
                "tom",
                &[("2026-10-04T10:30:00Z", "mallory")],
            ));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: TEXT_CHANGED.into()
                }
            );
            assert_eq!(start_sessions(&rig).len(), 1);
            assert_eq!(end_sessions(&rig).len(), 1);
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_setup_that_exited_with_no_exit_code_makes_the_run_stuck_with_the_tail() {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, None);
            rig.worker.on_tail(Ok("the holder is gone".into()));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: SETUP_FAILED.into()
                }
            );
            assert!(stuck_comment(&rig).contains("the holder is gone"));
            assert!(start_sessions(&rig).is_empty());
            assert!(rig.finished(&run));
        }

        #[test]
        fn a_found_workspace_with_no_setup_terminal_is_asked_for_again_before_it_is_taken_as_done()
        {
            let (mut rig, run) = claimed_rig();
            show_workspace(&mut rig);
            assert_eq!(pass(&rig, &run), StartStep::Waiting(Wait::Workspace));
            assert_eq!(creates(&rig).len(), 1);
            assert!(start_sessions(&rig).is_empty());
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(creates(&rig).len(), 1);
        }

        #[test]
        fn with_a_session_and_no_recorded_approval_archives_it_and_goes_stuck() {
            let rig = Rig::new();
            let run = run_id(1);
            rig.sim.set_labels(&["factory:building"]);
            rig.sim.set_assignees(&[LOGIN]);
            rig.write(
                &run,
                Event::Claimed {
                    machine: rig.machine.to_string(),
                    github_user: LOGIN.into(),
                },
            );
            rig.write(
                &run,
                Event::SessionLaunched {
                    thread_id: session().to_string(),
                    worktree: Some(ws_id().to_string()),
                    branch: None,
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: None,
                    title: None,
                },
            );
            rig.moved(&run, State::Ready, State::Building);
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: CANNOT_CONFIRM.into()
                }
            );
            assert_eq!(
                end_sessions(&rig),
                vec![Call::EndSessions { workspace: ws_id() }]
            );
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(rig.finished(&run));
        }
    }

    mod a_stuck_decision_replayed {
        use super::*;

        #[test]
        fn a_long_setup_tail_read_again_is_kept_longer_in_the_event_and_the_step_says_the_recorded_words()
         {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(2));
            let tail = format!("{}THE-END", "x".repeat(70_000));
            rig.worker.on_tail(Ok(tail.clone()));
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            rig.worker.on_tail(Ok(tail));
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: SETUP_FAILED.into()
                }
            );
            let comment = &stuck_comment(&rig);
            assert!(comment.contains("THE-END"));
            assert!(comment.chars().count() < 21_000);
            let stuck = rig
                .events(&run)
                .into_iter()
                .rfind(|e| e.event == "stuck")
                .unwrap();
            let recorded = stuck.data["reason"].as_str().unwrap();
            assert!(recorded.ends_with("THE-END"), "{}", &recorded[..80]);
            assert!(recorded.len() > 30_000, "{}", recorded.len());
            assert!(recorded.len() <= 64 * 1024, "{}", recorded.len());
        }

        #[test]
        fn the_newest_detail_step_in_the_ledger_is_recorded_and_kept_off_the_issue() {
            let (rig, run) = claimed_rig();
            rig.step(&run, "stuck-detail the private words");
            rig.step(
                &run,
                "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
            );
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: "said so".into()
                }
            );
            let stuck = rig
                .events(&run)
                .into_iter()
                .rfind(|e| e.event == "stuck")
                .unwrap();
            assert_eq!(stuck.data["reason"], "the private words");
            let comment = stuck_comment(&rig);
            assert!(comment.contains("Reason: said so"), "{comment}");
            assert!(!comment.contains("the private words"), "{comment}");
        }
    }

    mod a_run_that_is_not_this_steps {
        use super::*;

        #[test]
        fn ends_the_unfinished_run_of_a_closed_issue_and_writes_nothing_on_github() {
            let (rig, run) = started();
            let before = rig.sim.writes().len();
            rig.sim.set_closed(true);
            assert_eq!(pass(&rig, &run), StartStep::Abandoned);
            assert!(rig.finished(&run));
            assert_eq!(rig.sim.writes().len(), before);
            assert!(calls(&rig).contains(&Call::EndSessions { workspace: ws_id() }));
        }

        #[test]
        fn a_closed_issue_whose_own_pull_request_was_merged_ends_the_run_as_its_own_merge() {
            let (rig, run) = started();
            rig.write(
                &run,
                Event::PrOpened {
                    pr: 12,
                    url: format!("https://github.com/{REPO}/pull/12"),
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
            rig.sim.set_closed(true);
            assert_eq!(pass(&rig, &run), StartStep::Ended);
            let finished = rig.events(&run).pop().unwrap();
            assert_eq!(finished.data["pr_end"], "merged");
        }

        #[test]
        fn a_finished_run_is_skipped() {
            let (rig, run) = started();
            rig.ledger
                .finish(
                    &run,
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Start, "test"),
                    None,
                )
                .unwrap();
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
        }

        #[test]
        fn an_issue_put_back_to_ready_is_left_to_the_claim_step() {
            let (rig, run) = claimed_rig();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert!(calls(&rig).is_empty());
        }

        #[test]
        fn with_an_unfinished_run_in_another_state_is_left_to_the_step_that_owns_it() {
            let (rig, run) = started();
            rig.moved(&run, State::Building, State::PrOpen);
            let before = rig.names(&run);
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert_eq!(rig.names(&run), before);
        }

        #[test]
        fn finishes_a_stuck_path_cut_short_after_its_label_moved() {
            let (rig, run) = claimed_rig();
            rig.sim.set_labels(&["factory:stuck"]);
            assert_eq!(rig.sim.assignees(), vec![LOGIN]);
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            assert_eq!(
                pass(&rig, &run),
                StartStep::Stuck {
                    reason: "the earlier reason".into()
                }
            );
            assert_eq!(rig.sim.labels(), vec!["factory:stuck"]);
            assert!(rig.sim.assignees().is_empty());
            assert!(rig.finished(&run));
            assert!(creates(&rig).is_empty());
        }

        #[test]
        fn a_stuck_path_cut_short_does_not_post_the_comment_again() {
            let (rig, run) = claimed_rig();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            pass(&rig, &run);
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .all(|comment| !comment.contains("could not finish"))
            );
        }

        #[test]
        fn a_workspace_whose_sessions_cannot_be_ended_is_an_error_and_the_run_is_left_unfinished() {
            let (rig, run) = started();
            rig.worker
                .on_end_sessions(Err(WorkerError::Unreachable("down".into())));
            rig.write(
                &run,
                Event::Stuck {
                    reason: "the earlier reason".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            rig.moved(&run, State::Building, State::Triage);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert!(!rig.finished(&run));
        }
    }

    mod the_pull_requests_of_the_issue {
        use super::super::login_identity;
        use super::*;

        #[test]
        fn an_author_is_the_runs_own_by_the_projects_login_whatever_its_case() {
            assert!(is_own_pull(Some("SoftFac-Bot"), &login_identity(None)));
            assert!(is_own_pull(Some(LOGIN), &login_identity(None)));
            assert!(!is_own_pull(Some("someone"), &login_identity(None)));
            assert!(!is_own_pull(
                Some("app/superset-app"),
                &login_identity(None)
            ));
            assert!(!is_own_pull(None, &login_identity(None)));
        }

        #[test]
        fn a_pull_request_by_the_projects_app_bot_is_the_runs_own() {
            const BOT: &str = "original-solutions-foundry[bot]";
            assert!(is_own_pull(
                Some("app/original-solutions-foundry"),
                &login_identity(Some(BOT))
            ));
            assert!(is_own_pull(
                Some("app/Original-Solutions-Foundry"),
                &login_identity(Some(BOT))
            ));
            assert!(is_own_pull(Some(LOGIN), &login_identity(Some(BOT))));
            assert!(!is_own_pull(
                Some("app/superset-app"),
                &login_identity(Some(BOT))
            ));
            assert!(!is_own_pull(
                Some("original-solutions-foundry"),
                &login_identity(Some(BOT))
            ));
            assert!(!is_own_pull(
                Some("app/original-solutions-foundry"),
                &login_identity(None)
            ));
        }

        #[test]
        fn a_pull_request_is_resumable_in_this_repo_onto_the_base_on_a_safe_branch() {
            assert!(is_resumable_pull(false, "main", "fac/8-1", "main"));
            assert!(!is_resumable_pull(true, "main", "fac/8-1", "main"));
            assert!(!is_resumable_pull(false, "release", "fac/8-1", "main"));
            assert!(!is_resumable_pull(false, "main", "-x", "main"));
            assert!(!is_resumable_pull(false, "main", "fac/8 1", "main"));
            assert!(!is_resumable_pull(false, "main", "a..b", "main"));
        }
    }

    mod the_query_for_the_pull_requests_closing_the_issue {
        use super::*;
        use crate::factory::github::read::{CLOSING_PRS_QUERY, open_pull_requests_closing};
        use crate::factory::github::{Answer, FakeTracker};

        #[test]
        fn is_one_graphql_call_for_the_issue_and_reads_a_bot_as_app_slash_its_login() {
            let fake = FakeTracker::new();
            let args =
                crate::factory::github::read::issue_query_args(REPO, CLOSING_PRS_QUERY, ISSUE)
                    .unwrap();
            fake.on(
                args.clone(),
                Answer::ok(
                    serde_json::json!({"data": {"repository": {"issue": {
                        "closedByPullRequestsReferences": {"nodes": [
                            {"number": 12, "url": "u12", "state": "OPEN", "headRefName": "a",
                             "baseRefName": "main", "isCrossRepository": false,
                             "author": {"__typename": "Bot", "login": "superset-app"}},
                            {"number": 13, "url": "u13", "state": "CLOSED", "headRefName": "b",
                             "baseRefName": "main", "isCrossRepository": false,
                             "author": {"__typename": "User", "login": "rawphp"}},
                            {"number": 14, "url": "u14", "state": "OPEN", "headRefName": "c",
                             "baseRefName": "main", "isCrossRepository": true, "author": null},
                        ]}
                    }}}})
                    .to_string(),
                ),
            );
            let pulls = open_pull_requests_closing(&fake, REPO, ISSUE).unwrap();
            assert_eq!(fake.calls(), vec![args]);
            assert_eq!(pulls.len(), 2);
            assert_eq!(pulls[0].number, 12);
            assert_eq!(pulls[0].author.as_deref(), Some("app/superset-app"));
            assert_eq!(pulls[1].number, 14);
            assert_eq!(pulls[1].author, None);
            assert!(pulls[1].cross_repository);
        }
    }
    mod start_recovery_gaps {
        use super::super::a_fresh_ready_issue::answer_issue_reads;
        use super::*;
        use crate::factory::runs::progress::UNREACHABLE_FOR;

        fn calls_of(rig: &Rig, end: bool) -> Vec<Call> {
            calls(rig)
                .into_iter()
                .filter(|call| {
                    if end {
                        matches!(call, Call::EndSessions { .. })
                    } else {
                        matches!(call, Call::Archive { .. })
                    }
                })
                .collect()
        }

        fn show_gone(rig: &mut Rig, span: std::time::Duration) {
            rig.view = StoreView::builder()
                .unreachable(rig.machine, span)
                .workspace(workspace_record(rig.machine, ws_id(), "fac/8-1"))
                .build();
        }

        fn launch_sent_in_triage() -> (Rig, RunId) {
            let (rig, run) = workspace_shown();
            rig.step(&run, "launch-sending");
            assert_eq!(read_progress(&rig.events(&run)).state, Some(State::Triage));
            (rig, run)
        }

        fn wound_up(rig: &Rig, run: &RunId, writes: usize) {
            assert!(matches!(pass(rig, run), StartStep::Released { .. }));
            assert!(rig.finished(run));
            assert_eq!(rig.sim.writes().len(), writes);
        }

        #[test]
        fn a_triage_run_whose_issue_lost_its_claim_label_is_wound_up_with_only_its_own_assignment_taken_off()
         {
            for labels in [&[][..], &["factory:proposed"], &["factory:stuck"]] {
                let (rig, run) = launch_sent_in_triage();
                rig.sim.set_labels(labels);
                assert_eq!(rig.sim.assignees(), vec![LOGIN]);
                let writes = rig.sim.writes().len();
                wound_up(&rig, &run, writes + 1);
                assert!(rig.sim.assignees().is_empty());
                assert_eq!(rig.sim.labels(), labels);
                assert_eq!(calls_of(&rig, true).len(), 1);
                assert_eq!(calls_of(&rig, false).len(), 1);
            }
        }

        #[test]
        fn a_triage_run_whose_issue_was_given_to_someone_else_is_wound_up_with_nothing_written() {
            let (rig, run) = launch_sent_in_triage();
            rig.sim.set_assignees(&["someone"]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes);
            assert_eq!(rig.sim.assignees(), vec!["someone"]);
            assert_eq!(calls_of(&rig, true).len(), 1);
            assert_eq!(calls_of(&rig, false).len(), 1);
        }

        #[test]
        fn a_triage_run_that_lost_its_label_on_a_machine_gone_past_the_wait_ends_nothing() {
            let (mut rig, run) = launch_sent_in_triage();
            show_gone(&mut rig, UNREACHABLE_FOR);
            rig.sim.set_labels(&[]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes + 1);
            assert!(rig.sim.assignees().is_empty());
            assert!(calls_of(&rig, true).is_empty());
            assert!(calls_of(&rig, false).is_empty());
        }

        #[test]
        fn a_triage_run_that_still_holds_its_claim_is_not_wound_up() {
            let (rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:triage"]);
            assert!(!matches!(pass(&rig, &run), StartStep::Released { .. }));
            assert!(!rig.finished(&run));
        }

        #[test]
        fn a_triage_run_whose_issue_moved_to_building_is_not_wound_up() {
            let (rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:building"]);
            rig.sim.set_assignees(&[LOGIN]);
            assert!(!matches!(pass(&rig, &run), StartStep::Released { .. }));
            assert!(!rig.finished(&run));
        }

        #[test]
        fn a_triage_run_assigned_to_two_logins_of_the_project_is_not_wound_up() {
            let (mut rig, run) = launch_sent_in_triage();
            rig.project.logins = vec![LOGIN.into(), "second".into()];
            rig.sim.set_assignees(&[LOGIN, "second"]);
            assert!(!matches!(pass(&rig, &run), StartStep::Released { .. }));
            assert!(!rig.finished(&run));
        }

        #[test]
        fn a_run_with_no_state_whose_claimed_issue_was_given_to_someone_else_is_wound_up() {
            for label in ["factory:triage", "factory:building"] {
                let (rig, run) = claimed_with_no_state();
                rig.sim.set_labels(&[label]);
                rig.sim.set_assignees(&["someone"]);
                let writes = rig.sim.writes().len();
                wound_up(&rig, &run, writes);
                assert_eq!(rig.sim.labels(), vec![label]);
                assert_eq!(rig.sim.assignees(), vec!["someone"]);
                assert!(calls_of(&rig, false).is_empty());
            }
        }

        #[test]
        fn a_triage_run_put_back_to_ready_still_assigned_to_the_factory_is_wound_up_and_unassigned()
        {
            let (rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[LOGIN]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes + 1);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert!(rig.sim.assignees().is_empty());
            assert_eq!(calls_of(&rig, false).len(), 1);
        }

        #[test]
        fn a_triage_run_put_back_to_ready_and_postponed_is_wound_up_with_nothing_written() {
            let (rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:ready", "postponed"]);
            rig.sim.set_assignees(&[]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready", "postponed"]);
        }

        #[test]
        fn a_triage_run_put_back_to_ready_while_claims_are_paused_is_wound_up_with_nothing_written()
        {
            for (fleet, project) in [(true, false), (false, true)] {
                let (mut rig, run) = launch_sent_in_triage();
                rig.settings.fleet.paused = fleet;
                rig.settings.project.paused = project;
                rig.sim.set_labels(&["factory:ready"]);
                rig.sim.set_assignees(&[]);
                let writes = rig.sim.writes().len();
                wound_up(&rig, &run, writes);
                assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
                assert!(rig.sim.assignees().is_empty());
            }
        }

        #[test]
        fn a_triage_run_put_back_to_ready_for_the_claim_to_take_is_left_to_it() {
            let (rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert!(!rig.finished(&run));
            assert!(calls_of(&rig, false).is_empty());
        }

        #[test]
        fn a_run_with_no_state_whose_issue_at_ready_was_given_to_someone_else_is_wound_up() {
            let (rig, run) = claimed_with_no_state();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&["someone"]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert_eq!(rig.sim.assignees(), vec!["someone"]);
        }

        fn depend_on_an_issue(rig: &mut Rig, state: &'static str) {
            rig.sim.set_body("Do it.\n\n## Depends on\n- #9\n");
            answer_issue_reads(rig, vec![(REPO, 9, state)], vec![]);
        }

        fn claimed_with_no_state() -> (Rig, RunId) {
            let mut rig = Rig::new();
            rig.guard = Box::new(crate::factory::runs::testing::HeldFor::new(6));
            let result = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine));
            assert!(matches!(result, Err(RunError::LeaseLost(_))), "{result:?}");
            rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
            let run = run_id(1);
            assert_eq!(read_progress(&rig.events(&run)).state, None);
            (rig, run)
        }

        #[test]
        fn a_triage_run_put_back_to_ready_with_an_open_blocker_is_wound_up_with_nothing_written() {
            let (mut rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            depend_on_an_issue(&mut rig, "open");
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert_eq!(calls_of(&rig, true).len(), 1);
            assert_eq!(calls_of(&rig, false).len(), 1);
        }

        #[test]
        fn a_triage_run_put_back_to_ready_whose_blocker_is_closed_is_left_to_the_claim() {
            let (mut rig, run) = launch_sent_in_triage();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            depend_on_an_issue(&mut rig, "closed");
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert!(!rig.finished(&run));
            assert!(calls_of(&rig, false).is_empty());
        }

        #[test]
        fn a_run_with_no_state_whose_issue_at_ready_is_postponed_is_wound_up_with_nothing_written()
        {
            let (rig, run) = claimed_with_no_state();
            rig.sim.set_labels(&["factory:ready", "postponed"]);
            rig.sim.set_assignees(&[]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready", "postponed"]);
        }

        #[test]
        fn a_run_with_no_state_at_ready_assigned_only_to_the_factory_is_wound_up_and_unassigned() {
            let (rig, run) = claimed_with_no_state();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[LOGIN]);
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes + 1);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
            assert!(rig.sim.assignees().is_empty());
        }

        #[test]
        fn a_run_with_no_state_at_ready_with_an_open_blocker_is_wound_up_with_nothing_written() {
            let (mut rig, run) = claimed_with_no_state();
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            depend_on_an_issue(&mut rig, "open");
            let writes = rig.sim.writes().len();
            wound_up(&rig, &run, writes);
            assert_eq!(rig.sim.labels(), vec!["factory:ready"]);
        }

        #[test]
        fn a_run_put_back_to_ready_whose_stuck_path_has_begun_is_left_alone_though_the_claim_cannot_take_it()
         {
            let (mut rig, run) = claimed_rig();
            pass(&rig, &run);
            show_setup(&mut rig, TerminalState::Exited, Some(2));
            rig.worker.on_tail(Ok("it broke".into()));
            rig.sim.fail("issue comment", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            rig.sim.set_labels(&["factory:ready", "postponed"]);
            rig.sim.set_assignees(&[]);
            let before = (rig.events(&run), rig.sim.writes());
            assert!(matches!(pass(&rig, &run), StartStep::Skipped { .. }));
            assert_eq!((rig.events(&run), rig.sim.writes()), before);
            assert!(!rig.finished(&run));
            assert!(calls_of(&rig, false).is_empty());
        }

        fn left_alone_at_ready_though_the_claim_cannot_take_it(rig: &Rig, run: &RunId) {
            rig.sim.set_labels(&["factory:ready", "postponed"]);
            rig.sim.set_assignees(&[]);
            let before = (rig.events(run), rig.sim.writes());
            assert!(matches!(pass(rig, run), StartStep::Skipped { .. }));
            assert_eq!((rig.events(run), rig.sim.writes()), before);
            assert!(!rig.finished(run));
            assert!(calls_of(rig, true).is_empty());
            assert!(calls_of(rig, false).is_empty());
        }

        #[test]
        fn a_run_put_back_to_ready_that_went_stuck_is_left_alone_though_the_claim_cannot_take_it() {
            let (rig, run) = launch_sent_in_triage();
            rig.write(
                &run,
                Event::Stuck {
                    reason: "it broke".into(),
                    branch: None,
                    commits_ahead: None,
                },
            );
            left_alone_at_ready_though_the_claim_cannot_take_it(&rig, &run);
        }

        #[test]
        fn a_run_put_back_to_ready_whose_decision_is_recorded_is_left_alone_though_the_claim_cannot_take_it()
         {
            let (rig, run) = launch_sent_in_triage();
            rig.step(
                &run,
                "stuck-stop {\"code\":\"setup-failed\",\"stop\":{\"reason\":\"it broke\"}}",
            );
            left_alone_at_ready_though_the_claim_cannot_take_it(&rig, &run);
        }

        #[test]
        fn a_run_put_back_to_ready_whose_withdraw_has_begun_is_left_alone_though_the_claim_cannot_take_it()
         {
            let (rig, run) = launch_sent_in_triage();
            rig.step(&run, "approval-withdrawn");
            left_alone_at_ready_though_the_claim_cannot_take_it(&rig, &run);
        }

        fn ready_again_for_the_claim(rig: &Rig, run: &RunId) {
            rig.sim.set_labels(&["factory:ready"]);
            rig.sim.set_assignees(&[]);
            let before = (rig.events(run), rig.sim.writes());
            assert!(matches!(pass(rig, run), StartStep::Skipped { .. }));
            assert_eq!((rig.events(run), rig.sim.writes()), before);
            assert!(!rig.finished(run));
            assert!(calls_of(rig, false).is_empty());
        }

        #[test]
        fn a_run_put_back_to_ready_whose_blocker_cannot_be_read_is_left_to_the_claim() {
            let (mut rig, run) = launch_sent_in_triage();
            rig.sim.set_body("Do it.\n\n## Depends on\n- #9\n");
            answer_issue_reads(&mut rig, vec![], vec![(REPO, 9)]);
            ready_again_for_the_claim(&rig, &run);
        }

        #[test]
        fn a_run_put_back_to_ready_whose_depends_on_names_too_many_issues_is_left_to_the_claim() {
            let (rig, run) = launch_sent_in_triage();
            let named: String = (1..=101).map(|n| format!("- #{}\n", 1000 + n)).collect();
            rig.sim
                .set_body(&format!("Do it.\n\n## Depends on\n{named}"));
            ready_again_for_the_claim(&rig, &run);
        }

        #[test]
        fn a_triage_run_whose_claim_label_sits_beside_another_factory_label_is_not_wound_up() {
            for labels in [
                &["factory:triage", "factory:proposed"][..],
                &["factory:triage", "factory:building"][..],
                &["factory:building", "factory:ready"][..],
            ] {
                let (rig, run) = launch_sent_in_triage();
                rig.sim.set_labels(labels);
                rig.sim.set_assignees(&[LOGIN]);
                assert!(
                    !matches!(pass(&rig, &run), StartStep::Released { .. }),
                    "{labels:?}"
                );
                assert!(!rig.finished(&run), "{labels:?}");
                assert!(calls_of(&rig, false).is_empty(), "{labels:?}");
            }
        }

        #[test]
        fn a_withdraw_on_a_machine_gone_past_the_wait_archives_nothing_and_finishes() {
            let (mut rig, run) = workspace_shown();
            rig.step(&run, "approval-withdrawn");
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            show_gone(&mut rig, UNREACHABLE_FOR);
            assert!(matches!(pass(&rig, &run), StartStep::Unapproved { .. }));
            assert!(rig.finished(&run));
            assert!(calls_of(&rig, false).is_empty());
            assert_eq!(rig.sim.labels(), vec!["factory:proposed"]);
        }

        #[test]
        fn a_withdraw_on_a_machine_away_less_than_the_wait_still_archives() {
            let (mut rig, run) = workspace_shown();
            rig.step(&run, "approval-withdrawn");
            rig.sim
                .set_approval(approval_answer(LABELED_AT, "mallory", &[]));
            show_gone(
                &mut rig,
                UNREACHABLE_FOR - std::time::Duration::from_secs(1),
            );
            assert!(matches!(pass(&rig, &run), StartStep::Unapproved { .. }));
            assert_eq!(calls_of(&rig, false).len(), 1);
        }

        #[test]
        fn a_relaunch_whose_sessions_cannot_be_ended_records_the_ending_once() {
            let rig = Rig::new();
            rig.worker.on_create(Ok(ws_id()));
            rig.worker
                .on_start_session(Err(WorkerError::Unreachable("did not answer".into())));
            rig.worker.on_start_session(Ok(session()));
            let run = claim_run(&rig);
            let mut rig = rig;
            pass(&rig, &run);
            show_workspace(&mut rig);
            assert!(advance(&rig.ctx(), &run).is_err());
            for _ in 0..3 {
                rig.worker
                    .on_end_sessions(Err(WorkerError::Unreachable("down".into())));
            }
            for _ in 0..3 {
                assert!(advance(&rig.ctx(), &run).is_err());
            }
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            let endings = rig
                .steps(&run)
                .iter()
                .filter(|step| *step == "launch-ending-sessions")
                .count();
            assert_eq!(endings, 1);
            assert_eq!(calls_of(&rig, true).len(), 4);
        }
    }

    mod first_build_activity {
        use foundry_proto::factory::RunActivity;

        use super::*;
        use crate::factory::runs::activity::live_activity;

        #[test]
        fn the_events_a_first_start_writes_read_as_set_up_until_the_state_moves_then_as_building() {
            let (rig, run) = started();
            let events = rig.events(&run);
            let moved = events
                .iter()
                .position(|e| e.event == "state_changed" && e.data["to"] == "building")
                .unwrap();
            assert_eq!(events[moved - 1].event, "session_launched");
            assert_eq!(
                live_activity(&events[..moved]).0,
                Some(RunActivity::SettingUp)
            );
            assert_eq!(
                live_activity(&events),
                (Some(RunActivity::Building), Some(events[moved].ms))
            );
        }

        #[test]
        fn a_start_whose_label_change_failed_is_building_once_the_next_pass_moves_it() {
            let (rig, run) = workspace_shown();
            rig.sim.fail("--add-label factory:building", 1);
            assert!(advance(&rig.ctx(), &run).is_err());
            assert_eq!(
                live_activity(&rig.events(&run)).0,
                Some(RunActivity::SettingUp)
            );
            assert_eq!(pass(&rig, &run), StartStep::Started { session: session() });
            assert_eq!(
                live_activity(&rig.events(&run)).0,
                Some(RunActivity::Building)
            );
        }
    }
}

mod guarding_a_resumed_run {
    use foundry_proto::factory::{ResumeAsk, ResumeAsker, ResumeState};
    use foundry_proto::ids::{SessionId, WorkspaceId};

    use super::super::super::testing::*;
    use super::super::*;
    use super::{advance, claim};
    use crate::factory::ledger::events::{Event, ResumedFrom};
    use crate::factory::ledger::testing::put_resume_ask;
    use crate::factory::lifecycle::State;

    fn ask_for(rig: &Rig, run: &RunId, version: u64, state: ResumeState) {
        put_resume_ask(
            &rig.ledger,
            rig.machine,
            version,
            ResumeAsk {
                run: run.clone(),
                generation: 1,
                session: SessionId::random(),
                asked_by: ResumeAsker::Card {
                    machine: rig.machine,
                },
                message: None,
                state,
                used: Vec::new(),
                public_reason: false,
            },
        );
    }

    fn finished_first(rig: &Rig) -> RunId {
        let first = run_id(1);
        rig.step(&first, &format!("approved {LABELED_AT}"));
        rig.moved(&first, State::Ready, State::Triage);
        rig.moved(&first, State::Triage, State::Stuck);
        rig.ledger
            .finish(
                &first,
                Outcome::Stuck,
                None,
                None,
                &Cause::new(CauseStep::Start, "test"),
                None,
            )
            .unwrap();
        first
    }

    fn resumed_second(rig: &Rig, resumed: bool) -> RunId {
        let first = finished_first(rig);
        let run = run_id(2);
        rig.write(
            &run,
            Event::Claimed {
                machine: rig.machine.to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::SessionLaunched {
                thread_id: SessionId::random().to_string(),
                worktree: Some(WorkspaceId(uuid::Uuid::from_u128(0xa11)).to_string()),
                branch: Some("fac/8-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: resumed.then(|| ResumedFrom {
                    run: first.to_string(),
                    branch: "fac/8-1".into(),
                }),
                base: None,
                title: None,
            },
        );
        rig.moved(&run, State::Triage, State::Building);
        rig.sim.set_labels(&["factory:ready"]);
        rig.sim.set_assignees(&["someone-else"]);
        run
    }

    #[test]
    fn advance_does_not_release_a_resumed_run_whose_issue_is_not_building() {
        let rig = Rig::new();
        let run = resumed_second(&rig, true);
        let before = rig.events(&run);

        let step = advance(&rig.ctx(), &run).unwrap();

        assert!(matches!(step, StartStep::Skipped { .. }), "{step:?}");
        assert_eq!(rig.events(&run), before);
        assert!(!rig.finished(&run));
    }

    #[test]
    fn advance_still_releases_a_run_that_was_not_resumed_when_its_issue_is_taken() {
        let rig = Rig::new();
        let run = resumed_second(&rig, false);

        let step = advance(&rig.ctx(), &run).unwrap();

        assert!(matches!(step, StartStep::Released { .. }), "{step:?}");
    }

    #[test]
    fn a_claim_is_refused_while_the_ask_of_the_issues_newest_run_is_starting() {
        let rig = Rig::new();
        let first = finished_first(&rig);
        ask_for(&rig, &first, 1, ResumeState::Starting);
        let before = rig.events(&first);

        let outcome = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap();

        assert!(
            matches!(outcome, ClaimOutcome::Skipped { .. }),
            "{outcome:?}"
        );
        assert_eq!(rig.events(&first), before);
        assert_eq!(rig.ledger.next_attempt(REPO, ISSUE.into()).unwrap(), 2);
    }

    #[test]
    fn a_claim_goes_ahead_once_the_ask_is_deleted() {
        let rig = Rig::new();
        let first = finished_first(&rig);
        ask_for(&rig, &first, 1, ResumeState::Starting);
        ask_for(&rig, &first, 2, ResumeState::Deleted);

        let outcome = claim(&rig.ctx(), ISSUE, Target::Machine(rig.machine)).unwrap();

        assert!(
            matches!(outcome, ClaimOutcome::Claimed { .. }),
            "{outcome:?}"
        );
    }
}

mod typed_launch_step {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::launch_typed;
    use crate::factory::ledger::events::names;
    use crate::factory::ledger::steps::launch_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    fn event_of(text: &str) -> RunEvent {
        RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: names::STEP_CHANGED.into(),
            data: json!({ "step": text }),
            cause: None,
        }
    }

    #[test]
    fn only_an_accepted_launch_taken_or_resent_step_says_the_launch_was_typed() {
        for (name, text) in ACCEPTED.iter().chain(LENIENT) {
            let typed = matches!(*name, "LaunchTaken" | "LaunchResent");
            assert_eq!(launch_typed(&[event_of(text)]), typed, "{text:?}");
        }
    }

    #[test]
    fn a_rejected_step_does_not_say_the_launch_was_typed() {
        assert!(!REJECTED.is_empty());
        for (_, text) in REJECTED {
            assert!(!launch_typed(&[event_of(text)]), "{text:?}");
        }
    }
}

mod factory_identity {
    use super::*;
    use crate::factory::runs::start::is_own_pull;

    #[test]
    fn a_pull_request_by_an_earlier_login_is_the_runs_own_after_a_fallback() {
        let identity = FactoryIdentity {
            logins: vec!["second".into(), LOGIN.into()],
            bots: Vec::new(),
        };
        assert!(is_own_pull(Some(LOGIN), &identity));
        assert!(is_own_pull(Some("SECOND"), &identity));
        assert!(!is_own_pull(Some("mallory"), &identity));
    }
}
