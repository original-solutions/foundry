use super::{Archive, Gate, GateStep, Kind, Log, Mode, Req};
use foundry_proto::state::TerminalState;

use crate::factory::gate;
use crate::factory::gate_spend;
use crate::factory::ledger::cut_output;
use crate::factory::ledger::events::Event;
use crate::factory::ledger::steps::Step;
use crate::factory::messages::{self, Message, prepare_output_tail};
use crate::factory::placing::{self, Slots};
use crate::factory::review::{self, Outcome, Saved, Stuck};
use crate::factory::runs::progress::PassRecord;
use crate::factory::runs::{RunError, Stop};
use crate::factory::text::short_sha;
use crate::factory::worker::CreateWorkspace;
use crate::sessions::factory::BODY_PATH;
use crate::workspaces::{Checkout, FactoryTag, ReviewSetup, Setup};

fn words(stuck: Stuck) -> &'static str {
    match stuck {
        Stuck::RoundsSpent => "review-gate still had open findings when the review rounds ran out",
        Stuck::NoProgress => "a review-gate round did not improve on the round before it",
        Stuck::NoChange => {
            "review-gate was asked to review a head it already reviewed with findings still open"
        }
        Stuck::FileChanged => "the pull request changes .review.md, so a person reviews it",
        Stuck::StateChanged => "review-gate's state on the pull request changed under the run",
        Stuck::HandedOff => "review-gate's state no longer fits in a pull request comment",
        Stuck::CouldNotRun => "the review could not run",
    }
}

fn spent_as(stuck: gate_spend::Stuck) -> Stuck {
    match stuck {
        gate_spend::Stuck::ReviewNoProgress => Stuck::NoProgress,
        _ => Stuck::RoundsSpent,
    }
}

fn summary(saved: &Saved, findings: &[String]) -> String {
    let mut text = format!(
        "review-gate round {} scored {}/5 on commit {}. The full review is at {}.",
        saved.round,
        saved.score,
        short_sha(&saved.head),
        saved.comment
    );
    for finding in findings {
        text.push('\n');
        text.push_str(finding);
    }
    text
}

impl Gate<'_, '_> {
    pub(super) fn reviewed_or_finished(
        &self,
        pass: &PassRecord,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        if !self.ctx.config.review_gate {
            return self.finish_pass(pass, true);
        }
        let (_, log) = self.fresh()?;
        if log.passed_review(pass.attempt, &pass.sha).is_some() {
            return self.finish_pass(pass, true);
        }
        let attempt = pass.attempt;
        if let Some(req) = log
            .reviews
            .last()
            .filter(|req| req.attempt == attempt && !req.cnr)
        {
            if req.ended.is_none() {
                return self.read_gate(req.clone(), slots, false);
            }
            return self.settle_review(req.clone(), turn);
        }
        for req in log
            .reviews
            .iter()
            .filter(|req| req.cnr && !req.archived && req.left.is_none())
        {
            self.archive_gate(req, Mode::Place)?;
        }
        if let Some(cnr) = log.active_review_cnr().filter(|cnr| cnr.attempt == attempt) {
            match gate::backoff(cnr.failures) {
                None => return self.review_stuck(Stuck::CouldNotRun, Some(&cnr.reason), None),
                Some(wait) if log.review_waited < wait => {
                    self.write(
                        &Step::ReviewWaiting {
                            failures: cnr.failures.to_string(),
                        },
                        "review-waiting",
                        Some(attempt),
                    )?;
                    return Ok(GateStep::BackingOff {
                        passes_left: wait - log.review_waited - 1,
                    });
                }
                Some(_) => {}
            }
        }
        let (_, now) = self.fresh()?;
        if now
            .reviews
            .iter()
            .any(|req| req.cnr && !req.archived && req.left.is_none())
        {
            return Ok(GateStep::BackingOff { passes_left: 0 });
        }
        if slots.gates_free == 0 {
            return Ok(GateStep::Queued);
        }
        let k = now.max_k + 1;
        let target =
            match placing::place_review(self.ctx.view, self.shared, &self.ctx.project.login) {
                Ok(target) => target,
                Err(reasons) => {
                    let reason = format!("no machine can review now: {}", reasons.join("; "));
                    return self.review_could_not_run(&now, attempt, k, &reason, None);
                }
            };
        slots.gates_free -= 1;
        self.write(
            &Step::ReviewRequested {
                attempt,
                k,
                head: pass.sha.clone(),
                target: target.to_string(),
            },
            "review-requested",
            Some(attempt),
        )?;
        let req = Req {
            attempt,
            k,
            sha: pass.sha.clone(),
            machine: target.to_string(),
            review: true,
            ..Req::default()
        };
        self.read_gate(req, slots, true)
    }

    pub(super) fn drop_reviews(
        &self,
        pass: &PassRecord,
        head: &str,
        log: &Log,
    ) -> Result<Option<GateStep>, RunError> {
        for req in log
            .reviews
            .iter()
            .filter(|req| req.attempt == pass.attempt && !req.archived && req.left.is_none())
        {
            if !log.saved.iter().any(|round| round.k == req.k)
                && let Some((_, tail)) = self.ended_review(req, log)?
            {
                let text = self.review_text(&tail)?;
                let round = review::Round {
                    gated: &req.sha,
                    head,
                    state_must_name: None,
                };
                if let Some(Outcome::HeadMoved { saved: Some(saved) }) =
                    review::verdict(text.as_bytes(), &round)
                {
                    self.save_round(log, req, &saved)?;
                }
            }
            if self.archive_gate(req, Mode::Place)? == Archive::Waiting {
                return Ok(Some(GateStep::NotReady));
            }
        }
        Ok(None)
    }

    pub(super) fn ended_review(
        &self,
        req: &Req,
        log: &Log,
    ) -> Result<Option<(i32, String)>, RunError> {
        if let Some(ended) = &req.ended {
            return Ok(Some(ended.clone()));
        }
        let ctx = self.ctx;
        let name = gate::review_name(self.run, req.k);
        let Some(terminal) = ctx
            .view
            .workspace_named(ctx.project.id, &name)
            .and_then(|record| record.body.setup)
        else {
            return Ok(None);
        };
        let Some((TerminalState::Exited, Some(code))) = ctx.view.terminal(terminal) else {
            return Ok(None);
        };
        let tail = match log.tail_of(req.k) {
            Some(tail) => tail.clone(),
            None => {
                let Ok(tail) = ctx.tail(terminal) else {
                    return Ok(None);
                };
                let tail = cut_output(&tail).to_owned();
                self.record(
                    Event::GateCleanupFailed {
                        dir: name,
                        error: tail.clone(),
                    },
                    "gate-output",
                    req.attempt,
                )?;
                tail
            }
        };
        self.write(
            &Step::GateEnded { k: req.k, code },
            "gate-ended",
            Some(req.attempt),
        )?;
        Ok(Some((code, tail)))
    }

    pub(super) fn review_runs(&self, req: &Req) -> bool {
        let ctx = self.ctx;
        ctx.view
            .workspace_named(ctx.project.id, &gate::review_name(self.run, req.k))
            .and_then(|record| record.body.setup)
            .and_then(|terminal| ctx.view.terminal(terminal))
            .is_some_and(|(state, _)| state == TerminalState::Running)
    }

    pub(super) fn ended_by_its_tail(&self, req: &Req, log: &Log) -> Result<bool, RunError> {
        let Some(tail) = log.tail_of(req.k) else {
            return Ok(false);
        };
        let text = self.review_text(tail)?;
        let Some(file) = review::parse(text.as_bytes()).filter(|file| {
            file.last
                .as_ref()
                .is_some_and(|saved| saved.head.eq_ignore_ascii_case(&req.sha))
        }) else {
            return Ok(false);
        };
        let code = i32::try_from(file.exit).unwrap_or(i32::MAX);
        self.write(
            &Step::GateEnded { k: req.k, code },
            "gate-ended",
            Some(req.attempt),
        )?;
        Ok(true)
    }

    pub(super) fn review_request(
        &self,
        req: &Req,
    ) -> Result<Result<CreateWorkspace, String>, RunError> {
        let ctx = self.ctx;
        let tracker = ctx.tracker()?;
        let repo = ctx.repo();
        let (title, body) = tracker.pull_request_text(repo, self.pr)?;
        let issue = tracker.issue(repo, self.issue)?;
        let (seen, _) = self.fresh()?;
        let poster = match tracker.review_poster() {
            Ok(poster) => poster,
            Err(why) => return Ok(Err(format!("no login can post the review: {why}"))),
        };
        Ok(Ok(CreateWorkspace {
            project: ctx.project.id,
            name: gate::review_name(self.run, req.k),
            checkout: Checkout::Commit {
                sha: req.sha.clone(),
            },
            setup: Setup::Review(ReviewSetup {
                repo: repo.to_owned(),
                pr: self.pr,
                issue: self.issue,
                attempt: req.attempt,
                k: req.k,
                base: self.base(&seen).to_owned(),
                head: req.sha.clone(),
                title,
                body: review::request_body(&body, self.issue, &issue.body),
                poster: poster.login,
                token: poster.token,
            }),
            tag: FactoryTag {
                project: ctx.project.id,
                run: self.run.to_string(),
            },
            turn_mode: Default::default(),
        }))
    }

    pub(super) fn review_could_not_run(
        &self,
        log: &Log,
        attempt: u32,
        k: u32,
        reason: &str,
        left: Option<&str>,
    ) -> Result<GateStep, RunError> {
        let reason = reason.replace('\n', " ");
        let failures = u32::try_from(
            log.review_cnrs
                .iter()
                .filter(|cnr| cnr.attempt == attempt)
                .count(),
        )
        .unwrap_or(u32::MAX)
            + 1;
        let wait = gate::backoff(failures);
        self.write(
            &Step::ReviewCouldNotRun {
                attempt,
                k,
                failures,
                wait: wait.map_or("-".to_owned(), |wait| wait.to_string()),
                reason: reason.clone(),
            },
            "review-could-not-run",
            Some(attempt),
        )?;
        if let Some(why) = left {
            self.write(
                &Step::GateLeft {
                    k,
                    workspace: "-".into(),
                    why: why.to_owned(),
                },
                "gate-left",
                None,
            )?;
        }
        match wait {
            Some(passes_left) => Ok(GateStep::BackingOff { passes_left }),
            None => self.review_stuck(Stuck::CouldNotRun, Some(&reason), None),
        }
    }

    pub(super) fn settle_review(&self, req: Req, turn: Option<u64>) -> Result<GateStep, RunError> {
        let Some((code, tail)) = req.ended.clone() else {
            return Err(RunError::Invalid("the review has no verdict".into()));
        };
        if self.archive_gate(&req, Mode::Place)? == Archive::Waiting {
            return Ok(GateStep::NotReady);
        }
        let text = self.review_text(&tail)?;
        let (seen, log) = self.fresh()?;
        let pass = seen
            .pass
            .clone()
            .ok_or_else(|| RunError::Invalid("the reviewed pass is not on record".into()))?;
        let last = log
            .saved
            .last()
            .filter(|round| round.k != req.k)
            .map(|round| &round.saved);
        let round = review::Round {
            gated: &req.sha,
            head: &req.sha,
            state_must_name: last,
        };
        let file = review::parse(text.as_bytes());
        let outcome = review::verdict(text.as_bytes(), &round).filter(|_| {
            file.as_ref()
                .is_some_and(|file| file.exit == i64::from(code))
        });
        let findings = file.as_ref().map_or(&[][..], |file| &file.findings[..]);
        let outcome = outcome.map(|outcome| match outcome {
            Outcome::CouldNotRun { saved: Some(saved) }
                if saved.head.eq_ignore_ascii_case(&req.sha) =>
            {
                match saved.status.as_str() {
                    "done" if saved.score == "5" => Outcome::Pass(saved),
                    "open" => Outcome::Findings {
                        saved,
                        findings: findings.to_vec(),
                    },
                    _ => Outcome::CouldNotRun { saved: Some(saved) },
                }
            }
            outcome => outcome,
        });
        match outcome {
            Some(Outcome::Pass(saved)) => {
                self.save_round(&log, &req, &saved)?;
                if !log.review_passed.contains(&req.k) {
                    self.write(
                        &Step::ReviewPassed { k: req.k },
                        "review-passed",
                        Some(req.attempt),
                    )?;
                }
                self.finish_pass(&pass, true)
            }
            Some(Outcome::Findings { saved, findings }) => {
                self.save_round(&log, &req, &saved)?;
                let spend = log.tally(req.attempt).spend(
                    gate_spend::Event::ReviewOpen(saved.open),
                    &self.ctx.config.limits,
                );
                match spend.stuck {
                    Some(stuck) => {
                        self.review_stuck(spent_as(stuck), None, Some((&saved, &findings)))
                    }
                    None => self.send_back(req.attempt, Kind::Review, turn),
                }
            }
            Some(Outcome::CouldNotRun { saved }) => {
                if let Some(saved) = saved.filter(|saved| saved.head.eq_ignore_ascii_case(&req.sha))
                {
                    self.save_round(&log, &req, &saved)?;
                }
                let reason = format!("the review round exited {code}");
                self.review_could_not_run(&log, req.attempt, req.k, &reason, None)
            }
            Some(Outcome::HeadMoved { .. }) | None => {
                let reason = format!("the review round exited {code}");
                self.review_could_not_run(&log, req.attempt, req.k, &reason, None)
            }
            Some(outcome) => {
                let stuck = outcome.stuck().unwrap_or(Stuck::CouldNotRun);
                let saved = file
                    .as_ref()
                    .and_then(|file| file.last.clone())
                    .or(last.cloned());
                self.review_stuck(stuck, None, saved.as_ref().map(|saved| (saved, findings)))
            }
        }
    }

    fn save_round(&self, log: &Log, req: &Req, saved: &Saved) -> Result<(), RunError> {
        if log.saved.iter().any(|round| round.k == req.k) {
            return Ok(());
        }
        self.write(
            &Step::ReviewSaved {
                k: req.k,
                status: saved.status.clone(),
                round: saved.round,
                score: saved.score.clone(),
                head: req.sha.clone(),
                blockers: saved.open.blockers,
                actions: saved.open.actions,
                settled: saved.settled,
                comment: saved.comment.clone(),
            },
            "review-saved",
            Some(req.attempt),
        )
    }

    pub(super) fn review_stuck(
        &self,
        stuck: Stuck,
        detail: Option<&str>,
        saved: Option<(&Saved, &[String])>,
    ) -> Result<GateStep, RunError> {
        let mut reason = words(stuck).to_owned();
        if let Some((saved, findings)) = saved {
            let line = gate::review_line(saved.round, &saved.score, &saved.comment);
            reason.push_str(&format!(". {line}"));
            let ids: Vec<String> = findings
                .iter()
                .filter_map(|finding| finding.split(" | ").next())
                .map(|id| {
                    id.chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                        .take(16)
                        .collect::<String>()
                })
                .filter(|id| !id.is_empty())
                .take(20)
                .collect();
            if !ids.is_empty() {
                reason.push_str(&format!(", open findings {}", ids.join(", ")));
            }
        }
        let session_text = saved
            .map(|(saved, findings)| prepare_output_tail(&summary(saved, findings)))
            .filter(|text| !text.is_empty());
        self.stuck(
            stuck.reason(),
            Stop {
                reason: reason.clone(),
                detail: detail.map(|detail| format!("{reason}: {detail}")),
                session_text,
                ..Stop::default()
            },
        )
    }

    pub(super) fn review_text(&self, tail: &str) -> Result<String, RunError> {
        let hidden = self.ctx.hide(tail);
        if hidden == crate::secrets::HIDDEN_UNREADABLE && tail != hidden {
            return Err(RunError::Invalid(
                "the review's verdict waits: the secret store could not be read".into(),
            ));
        }
        let start = if hidden.starts_with("commit: ") {
            Some(0)
        } else {
            hidden.rfind("\ncommit: ").map(|at| at + 1)
        };
        Ok(start.map_or_else(String::new, |at| hidden[at..].to_owned()))
    }

    pub(super) fn review_found(&self, log: &Log, attempt: u32) -> Result<Message, RunError> {
        let not_on_record = || RunError::Invalid("the review's findings are not on record".into());
        let (_, tail) = log
            .reviews
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.ended.is_some())
            .and_then(|req| req.ended.clone())
            .ok_or_else(not_on_record)?;
        let text = self.review_text(&tail)?;
        let file = review::parse(text.as_bytes()).ok_or_else(not_on_record)?;
        let saved = file.last.ok_or_else(not_on_record)?;
        Ok(messages::review_found(&saved, &file.findings, BODY_PATH))
    }
}
