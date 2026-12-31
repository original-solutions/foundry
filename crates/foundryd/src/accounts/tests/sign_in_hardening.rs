use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bytes::Bytes;
use futures::{StreamExt as _, stream};

use super::*;
use crate::sign_in_terminal::Watched;
use crate::store::Op;

pub(super) struct Shut {
    pub(super) coordinator: Arc<Coordinator>,
    pub(super) open: AtomicBool,
    pub(super) tries: AtomicUsize,
}

impl Orders for Shut {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            self.tries.fetch_add(1, Ordering::SeqCst);
            if !self.open.load(Ordering::SeqCst) {
                return Err(CoordinatorError::NotLinked(MachineId::random()));
            }
            self.coordinator.edit(edit).await.map(|_| ())
        })
    }
}

enum Step {
    Ends(Vec<Result<Bytes, TerminalError>>),
    Hangs,
    Fails(TerminalError),
}

struct Script {
    steps: Mutex<VecDeque<Step>>,
    seen: Mutex<Vec<&'static str>>,
}

impl Script {
    fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn seen(&self) -> Vec<&'static str> {
        lock(&self.seen).clone()
    }
}

impl Watched for Script {
    fn attach(
        &self,
        _: TerminalId,
    ) -> BoxFuture<'_, Result<crate::terminals::Output, TerminalError>> {
        Box::pin(async move {
            lock(&self.seen).push("attach");
            let step = lock(&self.steps).pop_front();
            match step.expect("every attach is scripted") {
                Step::Ends(items) => Ok(stream::iter(items).boxed()),
                Step::Hangs => Ok(stream::pending().boxed()),
                Step::Fails(error) => Err(error),
            }
        })
    }

    fn close(&self, _: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
        Box::pin(async move {
            lock(&self.seen).push("close");
            Ok(())
        })
    }
}

pub(super) fn quick() -> Timing {
    Timing {
        deadline: Duration::from_secs(60),
        kept: Duration::from_secs(3600),
        again: Duration::from_millis(50),
        settle: Duration::from_secs(60),
        recheck: Duration::from_millis(100),
        status: Duration::from_secs(10),
    }
}

fn chunk() -> Result<Bytes, TerminalError> {
    Ok(Bytes::from_static(b"Paste this code"))
}

#[tokio::test(start_paused = true)]
async fn a_watcher_cut_off_attaches_again_and_closes_only_when_the_login_ends() {
    let terminal = TerminalId::random();
    let script = Script::new(vec![
        Step::Ends(vec![chunk(), Err(TerminalError::Detached(terminal))]),
        Step::Ends(vec![Err(TerminalError::Refused {
            id: terminal,
            reason: "busy".into(),
        })]),
        Step::Fails(TerminalError::NotConnected {
            id: terminal,
            source: io::Error::other("the socket did not answer"),
        }),
        Step::Fails(TerminalError::Refused {
            id: terminal,
            reason: "busy".into(),
        }),
        Step::Ends(vec![chunk()]),
    ]);
    assert_eq!(
        watch(&script, terminal, quick().deadline).await,
        Watch::Ended
    );
    assert_eq!(
        script.seen(),
        vec!["attach", "attach", "attach", "attach", "attach", "close"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_watcher_whose_terminal_is_gone_or_unknown_stops_and_closes_it() {
    let terminal = TerminalId::random();
    for gone in [
        TerminalError::Gone(terminal),
        TerminalError::Unknown(terminal),
    ] {
        let script = Script::new(vec![Step::Fails(gone)]);
        assert_eq!(
            watch(&script, terminal, quick().deadline).await,
            Watch::Ended
        );
        assert_eq!(script.seen(), vec!["attach", "close"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_login_not_finished_by_the_deadline_is_late_and_its_terminal_is_closed() {
    let terminal = TerminalId::random();
    let script = Script::new(vec![Step::Hangs]);
    let timing = Timing {
        deadline: Duration::from_secs(5),
        ..quick()
    };
    assert_eq!(watch(&script, terminal, timing.deadline).await, Watch::Late);
    assert_eq!(script.seen(), vec!["attach", "close"]);
}

#[tokio::test]
async fn a_sign_in_not_finished_by_its_deadline_fails_closes_its_terminal_and_leaves_nothing() {
    let mut rig = Rig::new();
    let orders: Arc<dyn Orders> = rig.coordinator.clone();
    rig.rebuilt(
        orders,
        Timing {
            deadline: Duration::from_secs(1),
            ..quick()
        },
    );
    rig.answer(&signed_in("a@example.com"));
    let (id, terminal) = rig.sign_ins.start().await.unwrap();
    assert_eq!(
        rig.ended(id).await,
        Outcome::Failed {
            reason: TOO_LATE.into()
        }
    );
    assert!(!rig.accounts().join(id.to_string()).exists());
    assert!(matches!(
        rig.terminals.attach(terminal).await,
        Err(TerminalError::Unknown(_))
    ));
    assert!(rig.records().is_empty());
    assert!(rig.order().is_empty());
}

#[tokio::test]
async fn a_finished_outcome_is_forgotten_once_it_has_been_kept() {
    let mut rig = Rig::new();
    let orders: Arc<dyn Orders> = rig.coordinator.clone();
    rig.rebuilt(
        orders,
        Timing {
            kept: Duration::from_millis(300),
            ..quick()
        },
    );
    let (id, outcome) = rig.signed_in_as("a@example.com").await;
    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    until("the outcome is forgotten", || {
        rig.sign_ins.outcome(id).is_none()
    })
    .await;
}

#[tokio::test]
async fn two_sign_ins_of_one_identity_at_once_end_in_one_record_and_one_duplicate() {
    let rig = Rig::new();
    rig.answer(&signed_in("a@example.com"));
    let (first, _) = rig.sign_ins.start().await.unwrap();
    let (second, _) = rig.sign_ins.start().await.unwrap();
    rig.go();
    let outcomes = [rig.ended(first).await, rig.ended(second).await];
    let signed = outcomes
        .iter()
        .filter(|outcome| matches!(outcome, Outcome::SignedIn { .. }))
        .count();
    let duplicate = Outcome::Duplicate {
        email: "a@example.com".into(),
    };
    assert_eq!(signed, 1, "{outcomes:?}");
    assert!(outcomes.contains(&duplicate), "{outcomes:?}");
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    let folders: Vec<PathBuf> = std::fs::read_dir(rig.accounts())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    assert_eq!(folders, vec![PathBuf::from(&records[0].directory)]);
    assert_eq!(rig.order(), vec![identity("a@example.com")]);
}

#[tokio::test]
async fn a_re_added_identity_takes_the_fresh_login_into_its_kept_folder_and_is_ready() {
    let rig = Rig::new();
    let old = AccountId::random();
    let kept = AccountRecord {
        status: AccountStatus::SignedOut,
        ..rig.kept(old, "a@example.com", true)
    };
    let folder = PathBuf::from(&kept.directory);
    std::fs::write(folder.join("status.json"), r#"{"loggedIn": false}"#).unwrap();
    std::fs::create_dir_all(folder.join("projects")).unwrap();
    std::fs::write(folder.join("projects").join("transcript"), "kept").unwrap();
    rig.write(kept.clone());

    let (new, outcome) = rig.signed_in_as("a@example.com").await;

    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    assert!(!rig.accounts().join(new.to_string()).exists());
    assert_eq!(
        std::fs::read_to_string(folder.join("status.json")).unwrap(),
        signed_in("a@example.com")
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("projects").join("transcript")).unwrap(),
        "kept"
    );
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0].id, old);
    assert_eq!(records[0].directory, kept.directory);
    assert_eq!(records[0].status, AccountStatus::Ready);
    assert!(!records[0].removed);
}

#[tokio::test]
async fn the_sweep_keeps_a_folder_its_record_names_under_another_path() {
    let rig = Rig::new();
    let (moved, linked) = (AccountId::random(), AccountId::random());
    std::fs::create_dir_all(rig.accounts().join(moved.to_string())).unwrap();
    std::fs::create_dir_all(rig.accounts().join(linked.to_string())).unwrap();
    let link = rig.data.path().join("link");
    std::os::unix::fs::symlink(rig.accounts(), &link).unwrap();
    for (id, directory) in [
        (
            moved,
            PathBuf::from("/elsewhere/home/accounts").join(moved.to_string()),
        ),
        (linked, link.join(linked.to_string())),
    ] {
        rig.write(AccountRecord {
            directory: directory.display().to_string(),
            ..rig.kept(id, &format!("{id}@example.com"), false)
        });
    }

    for id in [moved, linked] {
        std::fs::write(rig.accounts().join(id.to_string()).join(SIGNING_IN), "").unwrap();
    }

    sweep(&rig.accounts(), &rig.store);

    assert!(rig.accounts().join(moved.to_string()).is_dir());
    assert!(rig.accounts().join(linked.to_string()).is_dir());
}

#[tokio::test]
async fn a_record_that_cannot_be_written_fails_the_sign_in_and_its_folder_goes() {
    let rig = Rig::new();
    rig.answer(&signed_in("a@example.com"));
    let (id, _) = rig.sign_ins.start().await.unwrap();
    rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);
    rig.go();
    assert_eq!(
        rig.ended(id).await,
        Outcome::Failed {
            reason: NOT_KEPT.into()
        }
    );
    assert!(!rig.accounts().join(id.to_string()).exists());
    assert!(rig.records().is_empty());
    assert!(rig.order().is_empty());
}

#[tokio::test]
async fn order_edits_that_fail_are_tried_again_and_the_outcome_waits_for_them() {
    let mut rig = Rig::new();
    let old = AccountId::random();
    rig.write(rig.kept(old, "a@example.com", true));
    for edit in [
        Edit::AppendAccount {
            provider: Provider::Claude,
            identity: identity("a@example.com"),
        },
        Edit::RemoveAccount {
            provider: Provider::Claude,
            identity: identity("a@example.com"),
            removed: true,
            re_add: None,
        },
    ] {
        rig.coordinator.edit(edit).await.unwrap();
    }
    let shut = Arc::new(Shut {
        coordinator: rig.coordinator.clone(),
        open: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    });
    let orders: Arc<dyn Orders> = shut.clone();
    rig.rebuilt(orders, quick());
    rig.answer(&signed_in("a@example.com"));
    rig.go();
    let (id, _) = rig.sign_ins.start().await.unwrap();
    until("the edit is tried twice", || {
        shut.tries.load(Ordering::SeqCst) >= 2
    })
    .await;
    assert_eq!(rig.sign_ins.outcome(id), Some(Outcome::Pending));
    assert_eq!(rig.removed(), vec![identity("a@example.com")]);

    shut.open.store(true, Ordering::SeqCst);

    assert!(matches!(rig.ended(id).await, Outcome::SignedIn { .. }));
    assert!(rig.removed().is_empty());
    assert_eq!(rig.order(), vec![identity("a@example.com")]);
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(!records[0].removed);
}
