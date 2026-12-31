use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use foundry_proto::factory::{IssueKey, RunId};

use crate::factory::github::{
    Commenting, FactoryIdentity, IssueHost, MergedHold, MergedPull, TrackerError, own_comments,
};
use crate::factory::ledger::Ledger;
use crate::factory::lifecycle::State;
use crate::factory::runs::progress::{read_progress, run_names};
use crate::lock::lock;
use crate::store::StoreError;

const MARKER: &str = "foundry:merged-hold";

type Issue = (String, IssueKey);

static TELLING: Mutex<BTreeMap<Issue, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());

fn telling() -> MutexGuard<'static, BTreeMap<Issue, Arc<Mutex<()>>>> {
    lock(&TELLING)
}

fn one_at_a_time<T>(repo: &str, issue: IssueKey, tell: impl FnOnce() -> T) -> T {
    let own = telling()
        .entry((repo.to_ascii_lowercase(), issue))
        .or_default()
        .clone();
    let said = {
        let _own = lock(&own);
        tell()
    };
    drop(own);
    telling().retain(|_, lock| Arc::strong_count(lock) > 1);
    said
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Judged {
    Clear,
    Held(MergedPull),
    Waits(String),
}

fn marker(pr: u64) -> String {
    format!("<!-- {MARKER} {pr} -->")
}

pub fn comment(pr: u64) -> String {
    format!(
        "Pull request #{pr}, which the factory opened for this issue, has merged, so the factory does not build the issue again.\n\nEdit the issue's body to what is still owed, then set `factory:ready`. Only an instructor's edit made after the merge counts.\n\n{}",
        marker(pr)
    )
}

pub fn told(body: &str) -> Option<u64> {
    let (before, after) = (format!("<!-- {MARKER} "), " -->");
    body.lines().find_map(|line| {
        let pr = line.trim().strip_prefix(&before)?.strip_suffix(after)?;
        pr.parse().ok()
    })
}

pub fn reason(issue: IssueKey, pr: u64) -> String {
    format!(
        "issue {issue:#} is held: its pull request #{pr} has merged and no instructor has edited the issue's body since"
    )
}

pub fn judge(
    ledger: &Ledger,
    tracker: &(impl Commenting + ?Sized),
    repo: &str,
    issue: IssueKey,
    instructors: &[String],
) -> Result<Judged, StoreError> {
    let mut prs = BTreeSet::new();
    let mut branches = BTreeSet::new();
    for attempt in 1..ledger.next_attempt(repo, issue)? {
        let Ok(run) = RunId::new(repo, issue, attempt) else {
            continue;
        };
        let events = ledger.read(&run)?;
        let names = run_names(&events, &read_progress(&events));
        prs.extend(names.prs);
        branches.extend(names.branches);
    }
    Ok(
        match tracker.merged_hold(repo, issue, &prs, &branches, instructors) {
            Ok(MergedHold::Clear) => Judged::Clear,
            Ok(MergedHold::Held(pull)) => Judged::Held(pull),
            Ok(MergedHold::EditsCut(pull)) => Judged::Waits(format!(
                "issue {issue:#} waits: its pull request #{} has merged, and GitHub's list of the edits of the issue's body is cut off, so an instructor's edit since could not be looked for",
                pull.number
            )),
            Err(error) => Judged::Waits(format!(
                "issue {issue:#} waits: whether a pull request of its runs has merged, or its body was edited since, could not be read: {}",
                tracker.hide(&error.to_string())
            )),
        },
    )
}

pub fn put_back(
    tracker: &(impl Commenting + ?Sized),
    repo: &str,
    issue: IssueKey,
    identity: &FactoryIdentity,
    pr: u64,
) -> Result<(), String> {
    tell_and_move(tracker, repo, issue, identity, pr).map_err(|error| {
        format!(
            "issue {issue:#} waits: its pull request #{pr} has merged, and the issue could not be put back to {}: {}",
            State::Proposed.label(),
            tracker.hide(&error.to_string())
        )
    })
}

fn tell_and_move(
    tracker: &(impl Commenting + ?Sized),
    repo: &str,
    issue: IssueKey,
    identity: &FactoryIdentity,
    pr: u64,
) -> Result<(), TrackerError> {
    one_at_a_time(repo, issue, || {
        let said = own_comments(tracker, repo, issue, identity)?
            .iter()
            .any(|own| told(&own.body) == Some(pr));
        if !said {
            tracker.post_comment(repo, issue, &comment(pr))?;
        }
        IssueHost::set_state(tracker, repo, issue, State::Proposed)
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::Arc;

    use foundry_proto::ids::MachineId;

    use super::*;
    use crate::factory::github::fake::{FakeGitHub, FakeIssue, Op, approval_history};
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    use crate::factory::ledger::testing::{T0, ledger, open_store, ticking};

    const REPO: &str = "rawphp/softfac";
    const LOGIN: &str = "softfac-bot";
    const CREATED: &str = "2026-10-04T08:00:00Z";
    const LABELED: &str = "2026-10-04T09:00:00Z";
    const MERGED: &str = "2026-10-04T10:00:00Z";
    const AFTER: &str = "2026-10-04T10:30:00Z";

    fn hub() -> FakeGitHub {
        let hub = FakeGitHub::new(LOGIN, Arc::new(|text: &str| text.to_owned()));
        hub.add_repo(REPO, "main");
        hub.put_issue(
            REPO,
            7,
            FakeIssue {
                labels: vec!["factory:ready".into()],
                history: approval_history(LABELED, "tom", &[(CREATED, "tom")]),
                ..FakeIssue::default()
            },
        );
        hub
    }

    fn factory() -> FactoryIdentity {
        FactoryIdentity {
            logins: vec![LOGIN.into()],
            bots: Vec::new(),
        }
    }

    fn judged(hub: &FakeGitHub, opened: &[(u32, u64)]) -> Judged {
        let (_dir, store) = open_store();
        let ledger = ledger(&store, MachineId::random(), 1, ticking(T0, 1));
        for (attempt, pr) in opened {
            ledger
                .write(
                    &RunId::new(REPO, 7, *attempt).unwrap(),
                    &Event::PrOpened {
                        pr: *pr,
                        url: format!("https://github.com/{REPO}/pull/{pr}"),
                    },
                    &Cause::new(CauseStep::Start, "test"),
                )
                .unwrap();
        }
        judge(&ledger, hub, REPO, 7.into(), &["tom".to_owned()]).unwrap()
    }

    fn held(number: u64, at: &str) -> Judged {
        Judged::Held(MergedPull {
            number,
            merged_at: at.into(),
        })
    }

    #[test]
    fn an_issue_with_no_run_is_clear_and_is_not_asked_about() {
        let hub = hub();
        hub.merge_at(REPO, 12, "fac/7-1", MERGED);
        assert_eq!(judged(&hub, &[]), Judged::Clear);
        assert_eq!(hub.calls(), []);
    }

    #[test]
    fn the_newest_merge_of_every_attempt_holds_the_issue() {
        let hub = hub();
        hub.merge_at(REPO, 12, "fac/7-1", AFTER);
        hub.merge_at(REPO, 13, "fac/7-2", MERGED);
        assert_eq!(judged(&hub, &[(1, 12), (2, 13)]), held(12, AFTER));
        assert_eq!(judged(&hub, &[(1, 14), (2, 13)]), held(13, MERGED));
    }

    #[test]
    fn an_instructors_edit_after_the_merge_lifts_it() {
        let hub = hub();
        hub.merge_at(REPO, 12, "fac/7-1", MERGED);
        hub.set_history(
            REPO,
            7,
            approval_history(LABELED, "tom", &[(CREATED, "tom"), (AFTER, "tom")]),
        );
        assert_eq!(judged(&hub, &[(1, 12)]), Judged::Clear);
    }

    #[test]
    fn a_read_that_fails_and_a_list_of_edits_cut_off_each_wait_with_their_reason() {
        let hub = hub();
        hub.merge_at(REPO, 12, "fac/7-1", MERGED);
        hub.fail(Op::MergedHold, 1);
        let Judged::Waits(why) = judged(&hub, &[(1, 12)]) else {
            panic!("a failed read was judged");
        };
        assert!(why.starts_with("issue #7 waits: whether"), "{why}");
        assert!(why.contains("could not be read"), "{why}");

        let mut cut = approval_history(LABELED, "tom", &[(AFTER, "eve")]);
        cut.user_content_edits.total_count = 200;
        hub.set_history(REPO, 7, cut);
        let Judged::Waits(why) = judged(&hub, &[(1, 12)]) else {
            panic!("a list cut off was judged");
        };
        assert!(why.contains("#12") && why.contains("is cut off"), "{why}");
        assert_eq!(hub.labels(REPO, 7), ["factory:ready"]);
        assert_eq!(hub.comments(REPO, 7), Vec::<String>::new());
    }

    #[test]
    fn a_put_back_that_fails_after_its_comment_does_not_say_it_twice() {
        for op in [Op::PostComment, Op::SetState] {
            let hub = hub();
            hub.lose(op, 1);
            let why = put_back(&hub, REPO, 7.into(), &factory(), 12).unwrap_err();
            assert!(
                why.contains("could not be put back to factory:proposed"),
                "{why}"
            );
            assert_eq!(put_back(&hub, REPO, 7.into(), &factory(), 12), Ok(()));
            assert_eq!(hub.comments(REPO, 7).len(), 1, "{op:?}");
            assert_eq!(hub.labels(REPO, 7), ["factory:proposed"], "{op:?}");
        }
    }

    #[test]
    fn telling_one_issue_keeps_only_that_issue_waiting() {
        let (entered, inside) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                one_at_a_time("rawphp/one", 7.into(), || {
                    entered.send(()).unwrap();
                    released.recv().unwrap();
                });
            });
            inside.recv().unwrap();
            assert_eq!(one_at_a_time("rawphp/one", 8.into(), || 8), 8);
            assert_eq!(one_at_a_time("rawphp/two", 7.into(), || 7), 7);
            let held = telling()
                .get(&("rawphp/one".to_owned(), 7.into()))
                .cloned()
                .unwrap();
            assert!(held.try_lock().is_err());
            drop(held);
            release.send(()).unwrap();
        });
        assert_eq!(one_at_a_time("rawphp/one", 7.into(), || 7), 7);
        assert!(!telling().contains_key(&("rawphp/one".to_owned(), 7.into())));
    }

    #[test]
    fn each_merged_pull_request_is_said_once() {
        let hub = hub();
        for pr in [1, 12, 1, 12] {
            put_back(&hub, REPO, 7.into(), &factory(), pr).unwrap();
        }
        let said = hub.comments(REPO, 7);
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].starts_with("Pull request #1,"), "{said:?}");
        assert!(said[1].starts_with("Pull request #12,"), "{said:?}");
    }

    #[test]
    fn a_comment_that_cannot_be_read_or_posted_leaves_the_label() {
        for op in [Op::IssueComments, Op::PostComment] {
            let hub = hub();
            hub.fail(op, 1);
            put_back(&hub, REPO, 7.into(), &factory(), 12).unwrap_err();
            assert_eq!(hub.labels(REPO, 7), ["factory:ready"], "{op:?}");
            assert_eq!(hub.comments(REPO, 7).len(), 0, "{op:?}");
        }
    }
}
