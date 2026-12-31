use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use foundry_proto::factory::FactoryRecord;

use super::sign_in_hardening::quick;
use super::sign_in_round_two::listed_then_removed;
use super::*;
use crate::store::Op;

fn named(edit: &Edit) -> &IdentityKey {
    let (Edit::AppendAccount { identity, .. } | Edit::RemoveAccount { identity, .. }) = edit else {
        panic!("{edit:?} is not an edit a sign-in sends");
    };
    identity
}

pub(super) struct Stalls {
    coordinator: Arc<Coordinator>,
    stalled: IdentityKey,
    pub(super) open: AtomicBool,
    pub(super) tries: AtomicUsize,
}

impl Orders for Stalls {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            if *named(&edit) == self.stalled && !self.open.load(Ordering::SeqCst) {
                self.tries.fetch_add(1, Ordering::SeqCst);
                return Err(CoordinatorError::NotLinked(MachineId::random()));
            }
            self.coordinator.edit(edit).await.map(|_| ())
        })
    }
}

pub(super) fn stalls(rig: &Rig, email: &str) -> Arc<Stalls> {
    Arc::new(Stalls {
        coordinator: rig.coordinator.clone(),
        stalled: identity(email),
        open: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    })
}

struct Unanswered {
    coordinator: Arc<Coordinator>,
}

impl Orders for Unanswered {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                self.coordinator.edit(edit).await.unwrap();
                return Err(CoordinatorError::NoAnswer {
                    acting: MachineId::random(),
                });
            }
            self.coordinator.edit(edit).await.map(|_| ())
        })
    }
}

struct NotYetUpgraded {
    coordinator: Arc<Coordinator>,
    upgraded: AtomicBool,
    tries: AtomicUsize,
}

impl Orders for NotYetUpgraded {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            if !self.upgraded.load(Ordering::SeqCst) {
                self.tries.fetch_add(1, Ordering::SeqCst);
                return Err(CoordinatorError::Older {
                    acting: MachineId::random(),
                    speaks: 1,
                });
            }
            self.coordinator.edit(edit).await.map(|_| ())
        })
    }
}

struct OlderAtRemoves {
    coordinator: Arc<Coordinator>,
    upgraded: AtomicBool,
    tries: AtomicUsize,
}

impl Orders for OlderAtRemoves {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            let conditional = matches!(
                edit,
                Edit::RemoveAccount {
                    removed: true,
                    re_add: Some(_),
                    ..
                }
            );
            if conditional && !self.upgraded.load(Ordering::SeqCst) {
                self.tries.fetch_add(1, Ordering::SeqCst);
                return Err(CoordinatorError::Older {
                    acting: MachineId::random(),
                    speaks: foundry_proto::messages::RE_ADDS_SINCE - 1,
                });
            }
            self.coordinator.edit(edit).await.map(|_| ())
        })
    }
}

pub(super) fn not_kept() -> Outcome {
    Outcome::Failed {
        reason: NOT_KEPT.into(),
    }
}

pub(super) async fn removed_here(rig: &Rig, email: &str) -> AccountId {
    let old = AccountId::random();
    rig.write(rig.kept(old, email, true));
    listed_then_removed(rig, email).await;
    old
}

pub(super) fn still_removed(rig: &Rig, old: AccountId) {
    assert_eq!(rig.removed(), vec![identity("a@example.com")]);
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].removed);
    assert!(!rig.accounts().join(old.to_string()).join(ADDING).exists());
}

#[tokio::test]
async fn a_re_add_whose_record_cannot_be_written_puts_the_identity_back_in_the_removed_set() {
    let rig = Rig::new();
    let old = removed_here(&rig, "a@example.com").await;
    rig.answer(&signed_in("a@example.com"));
    let (new, _) = rig.sign_ins.start().await.unwrap();
    rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);
    rig.go();

    assert_eq!(rig.ended(new).await, not_kept());
    assert!(!rig.accounts().join(new.to_string()).exists());
    still_removed(&rig, old);
}

#[tokio::test]
async fn a_re_add_whose_un_remove_landed_unanswered_is_put_back_and_fails() {
    let mut rig = Rig::new();
    let old = removed_here(&rig, "a@example.com").await;
    let orders: Arc<dyn Orders> = Arc::new(Unanswered {
        coordinator: rig.coordinator.clone(),
    });
    rig.rebuilt(
        orders,
        Timing {
            settle: Duration::from_millis(300),
            ..quick()
        },
    );

    let (new, outcome) = rig.signed_in_as("a@example.com").await;

    assert_eq!(outcome, not_kept());
    assert!(!rig.accounts().join(new.to_string()).exists());
    still_removed(&rig, old);
}

#[tokio::test]
async fn another_sign_in_ends_while_a_re_add_waits_on_its_un_remove() {
    let mut rig = Rig::new();
    removed_here(&rig, "a@example.com").await;
    let stalls = stalls(&rig, "a@example.com");
    let orders: Arc<dyn Orders> = stalls.clone();
    rig.rebuilt(orders, quick());
    rig.answer(&signed_in("a@example.com"));
    rig.go();
    let (re_add, _) = rig.sign_ins.start().await.unwrap();
    until("the re-add sends its un-remove", || {
        stalls.tries.load(Ordering::SeqCst) >= 1
    })
    .await;

    let (other, outcome) = rig.signed_in_as("b@example.com").await;

    assert!(
        matches!(&outcome, Outcome::SignedIn { email, .. } if email == "b@example.com"),
        "{outcome:?}"
    );
    assert!(rig.accounts().join(other.to_string()).is_dir());
    assert_eq!(rig.sign_ins.outcome(re_add), Some(Outcome::Pending));
    stalls.open.store(true, Ordering::SeqCst);
    let outcome = rig.ended(re_add).await;
    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    assert!(rig.removed().is_empty());
    assert_eq!(rig.records().iter().filter(|r| !r.removed).count(), 2);
}

#[tokio::test]
async fn a_second_sign_in_of_an_identity_being_re_added_is_a_duplicate() {
    let mut rig = Rig::new();
    let old = removed_here(&rig, "a@example.com").await;
    let stalls = stalls(&rig, "a@example.com");
    let orders: Arc<dyn Orders> = stalls.clone();
    rig.rebuilt(orders, quick());
    rig.answer(&signed_in("a@example.com"));
    rig.go();
    let (first, _) = rig.sign_ins.start().await.unwrap();
    until("the re-add sends its un-remove", || {
        stalls.tries.load(Ordering::SeqCst) >= 1
    })
    .await;

    let (second, _) = rig.sign_ins.start().await.unwrap();

    assert_eq!(
        rig.ended(second).await,
        Outcome::Duplicate {
            email: "a@example.com".into()
        }
    );
    assert!(!rig.accounts().join(second.to_string()).exists());
    stalls.open.store(true, Ordering::SeqCst);
    let outcome = rig.ended(first).await;
    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(!records[0].removed);
    assert_eq!(records[0].id, old);
}

struct LostAnswer {
    coordinator: Arc<Coordinator>,
    open: AtomicBool,
    tries: AtomicUsize,
}

impl Orders for LostAnswer {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            match edit {
                Edit::RemoveAccount { removed: false, .. } => {
                    self.coordinator.edit(edit).await.unwrap();
                    Err(CoordinatorError::NoAnswer {
                        acting: MachineId::random(),
                    })
                }
                Edit::RemoveAccount { removed: true, .. } if !self.open.load(Ordering::SeqCst) => {
                    self.tries.fetch_add(1, Ordering::SeqCst);
                    Err(CoordinatorError::NotLinked(MachineId::random()))
                }
                edit => self.coordinator.edit(edit).await.map(|_| ()),
            }
        })
    }
}

pub(super) fn re_removal(rig: &Rig, old: AccountId) -> PathBuf {
    rig.accounts().join(old.to_string()).join(REMOVING)
}

async fn put_back_lost(rig: &mut Rig) -> (AccountId, Arc<LostAnswer>) {
    let old = removed_here(rig, "a@example.com").await;
    let lost = Arc::new(LostAnswer {
        coordinator: rig.coordinator.clone(),
        open: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    });
    let orders: Arc<dyn Orders> = lost.clone();
    rig.rebuilt(
        orders,
        Timing {
            settle: Duration::from_millis(300),
            ..quick()
        },
    );
    let (new, outcome) = rig.signed_in_as("a@example.com").await;
    assert_eq!(outcome, not_kept());
    assert!(!rig.accounts().join(new.to_string()).exists());
    assert!(rig.removed().is_empty());
    (old, lost)
}

fn opened(rig: &mut Rig) {
    let orders: Arc<dyn Orders> = rig.coordinator.clone();
    rig.rebuilt(orders, quick());
}

#[tokio::test]
async fn a_put_back_that_cannot_land_is_owed_and_the_order_keeper_sends_it_until_it_lands() {
    let mut rig = Rig::new();
    let (old, lost) = put_back_lost(&mut rig).await;
    let owed = re_removal(&rig, old);
    assert!(owed.exists());

    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    let before = lost.tries.load(Ordering::SeqCst);
    until("the keeper tries the owed re-removal", || {
        lost.tries.load(Ordering::SeqCst) >= before + 2
    })
    .await;
    assert!(owed.exists());
    assert!(rig.removed().is_empty());

    lost.open.store(true, Ordering::SeqCst);
    until(
        "the keeper puts the identity back in the removed set",
        || rig.removed() == vec![identity("a@example.com")],
    )
    .await;
    until("the keeper clears what it sent", || !owed.exists()).await;
    keeper.abort();
    still_removed(&rig, old);
}

#[tokio::test]
async fn an_identity_signed_in_again_after_a_put_back_that_could_not_land_stays_added() {
    let mut rig = Rig::new();
    let (old, _) = put_back_lost(&mut rig).await;
    opened(&mut rig);

    let (_, outcome) = rig.signed_in_as("a@example.com").await;
    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    tokio::time::sleep(quick().recheck * 6).await;
    keeper.abort();

    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(!records[0].removed);
    assert_eq!(records[0].id, old);
    assert!(rig.removed().is_empty());
    assert!(!re_removal(&rig, old).exists());
}

#[tokio::test]
async fn the_order_keeper_does_not_remove_an_identity_another_machine_re_added() {
    let mut rig = Rig::new();
    let (old, _) = put_back_lost(&mut rig).await;
    let other = MachineId::random();
    let elsewhere = AccountRecord {
        id: AccountId::random(),
        owner: other,
        removed: false,
        ..rig.kept(AccountId::random(), "a@example.com", false)
    };
    rig.store
        .lock()
        .unwrap()
        .apply_factory(
            &FactoryRecord {
                owner: other,
                version: 1,
                body: FactoryBody::Account(elsewhere),
            },
            other,
        )
        .unwrap();
    opened(&mut rig);

    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    tokio::time::sleep(quick().recheck * 6).await;
    keeper.abort();

    assert!(rig.removed().is_empty());
    assert!(!re_removal(&rig, old).exists());
}

#[tokio::test]
async fn the_order_keeper_does_not_remove_an_identity_re_added_since_before_its_record_arrives() {
    let mut rig = Rig::new();
    let (old, _) = put_back_lost(&mut rig).await;
    rig.coordinator
        .edit(Edit::RemoveAccount {
            provider: Provider::Claude,
            identity: identity("a@example.com"),
            removed: false,
            re_add: Some(foundry_proto::settings::ReAddId::random()),
        })
        .await
        .unwrap();
    opened(&mut rig);

    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until("the keeper clears what it owed", || {
        !re_removal(&rig, old).exists()
    })
    .await;
    keeper.abort();

    assert!(rig.removed().is_empty());
    assert!(rig.records().iter().all(|record| record.removed));
}

#[tokio::test]
async fn an_owed_re_removal_with_no_id_in_its_marker_is_sent_unconditionally() {
    let mut rig = Rig::new();
    let (old, _) = put_back_lost(&mut rig).await;
    rig.coordinator
        .edit(Edit::RemoveAccount {
            provider: Provider::Claude,
            identity: identity("a@example.com"),
            removed: false,
            re_add: Some(foundry_proto::settings::ReAddId::random()),
        })
        .await
        .unwrap();
    std::fs::write(re_removal(&rig, old), "").unwrap();
    opened(&mut rig);

    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until("the keeper clears what it owed", || {
        !re_removal(&rig, old).exists()
    })
    .await;
    keeper.abort();

    assert_eq!(rig.removed(), vec![identity("a@example.com")]);
}

#[tokio::test]
async fn an_owed_re_removal_an_older_coordinator_answers_older_stays_owed() {
    let mut rig = Rig::new();
    let (old, _) = put_back_lost(&mut rig).await;
    let older = Arc::new(OlderAtRemoves {
        coordinator: rig.coordinator.clone(),
        upgraded: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    });
    let orders: Arc<dyn Orders> = older.clone();
    rig.rebuilt(orders, quick());

    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until("the keeper meets the older coordinator twice", || {
        older.tries.load(Ordering::SeqCst) >= 2
    })
    .await;
    assert!(re_removal(&rig, old).exists());
    assert!(rig.removed().is_empty());

    older.upgraded.store(true, Ordering::SeqCst);
    until(
        "the keeper puts the identity back in the removed set",
        || rig.removed() == vec![identity("a@example.com")],
    )
    .await;
    until("the keeper clears what it sent", || {
        !re_removal(&rig, old).exists()
    })
    .await;
    keeper.abort();
}

#[tokio::test]
async fn a_re_add_that_failed_can_be_signed_in_again_and_brings_back_the_kept_record() {
    let rig = Rig::new();
    let old = removed_here(&rig, "a@example.com").await;
    rig.answer(&signed_in("a@example.com"));
    let (failed, _) = rig.sign_ins.start().await.unwrap();
    rig.store.lock().unwrap().fail(Op::ApplyFactory, 1);
    rig.go();
    assert_eq!(rig.ended(failed).await, not_kept());
    still_removed(&rig, old);

    let (_, outcome) = rig.signed_in_as("a@example.com").await;

    assert!(
        matches!(&outcome, Outcome::SignedIn { email, .. } if email == "a@example.com"),
        "{outcome:?}"
    );
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(!records[0].removed);
    assert_eq!(records[0].id, old);
    assert!(rig.removed().is_empty());
}

struct CutOff {
    coordinator: Arc<Coordinator>,
}

impl Orders for CutOff {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            if matches!(edit, Edit::RemoveAccount { removed: false, .. }) {
                self.coordinator.edit(edit).await.unwrap();
                return std::future::pending().await;
            }
            self.coordinator.edit(edit).await.map(|_| ())
        })
    }
}

#[tokio::test]
async fn a_re_add_cut_off_after_its_un_remove_landed_leaves_a_re_removal_the_keeper_sends() {
    let mut rig = Rig::new();
    let old = removed_here(&rig, "a@example.com").await;
    let orders: Arc<dyn Orders> = Arc::new(CutOff {
        coordinator: rig.coordinator.clone(),
    });
    rig.rebuilt(orders, quick());
    rig.answer(&signed_in("a@example.com"));
    rig.go();
    rig.sign_ins.start().await.unwrap();
    until("the re-add's un-remove lands", || rig.removed().is_empty()).await;

    opened(&mut rig);
    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until(
        "the keeper puts the identity back in the removed set",
        || rig.removed() == vec![identity("a@example.com")],
    )
    .await;
    until("the keeper clears what it sent", || {
        !re_removal(&rig, old).exists()
    })
    .await;
    keeper.abort();
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(records[0].removed);
}

#[tokio::test]
async fn a_re_add_an_older_coordinator_refuses_leaves_an_owed_re_removal_owed() {
    let mut rig = Rig::new();
    let (old, _) = put_back_lost(&mut rig).await;
    let older = Arc::new(NotYetUpgraded {
        coordinator: rig.coordinator.clone(),
        upgraded: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    });
    let orders: Arc<dyn Orders> = older.clone();
    rig.rebuilt(orders, quick());

    let (_, outcome) = rig.signed_in_as("a@example.com").await;

    assert_eq!(outcome, not_kept());
    let owed = re_removal(&rig, old);
    assert!(owed.exists());
    older.upgraded.store(true, Ordering::SeqCst);
    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until(
        "the keeper puts the identity back in the removed set",
        || rig.removed() == vec![identity("a@example.com")],
    )
    .await;
    until("the keeper clears what it sent", || !owed.exists()).await;
    keeper.abort();
    still_removed(&rig, old);
}

struct PutBackRefused {
    coordinator: Arc<Coordinator>,
    refused: AtomicBool,
    tries: AtomicUsize,
}

impl Orders for PutBackRefused {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            match edit {
                Edit::RemoveAccount { removed: false, .. } => {
                    self.coordinator.edit(edit).await.unwrap();
                    Err(CoordinatorError::NoAnswer {
                        acting: MachineId::random(),
                    })
                }
                Edit::RemoveAccount { removed: true, .. } => {
                    self.tries.fetch_add(1, Ordering::SeqCst);
                    if self.refused.load(Ordering::SeqCst) {
                        return Err(CoordinatorError::Refused {
                            reason: "refused in this test".into(),
                            field: None,
                        });
                    }
                    Err(CoordinatorError::Older {
                        acting: MachineId::random(),
                        speaks: 1,
                    })
                }
                edit => self.coordinator.edit(edit).await.map(|_| ()),
            }
        })
    }
}

#[tokio::test]
async fn a_put_back_answered_older_is_owed_kept_while_older_and_dropped_once_refused() {
    let mut rig = Rig::new();
    let old = removed_here(&rig, "a@example.com").await;
    let answers = Arc::new(PutBackRefused {
        coordinator: rig.coordinator.clone(),
        refused: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    });
    let orders: Arc<dyn Orders> = answers.clone();
    rig.rebuilt(
        orders,
        Timing {
            settle: Duration::from_millis(300),
            ..quick()
        },
    );

    let (_, outcome) = rig.signed_in_as("a@example.com").await;

    assert_eq!(outcome, not_kept());
    assert_eq!(answers.tries.load(Ordering::SeqCst), 1);
    let owed = re_removal(&rig, old);
    assert!(owed.exists());
    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until("the keeper meets the older coordinator", || {
        answers.tries.load(Ordering::SeqCst) >= 3
    })
    .await;
    assert!(owed.exists());

    answers.refused.store(true, Ordering::SeqCst);
    until("the keeper drops what was refused", || !owed.exists()).await;
    let tries = answers.tries.load(Ordering::SeqCst);
    tokio::time::sleep(quick().recheck * 6).await;
    keeper.abort();
    assert_eq!(answers.tries.load(Ordering::SeqCst), tries);
    assert!(rig.removed().is_empty());
}

struct Gated {
    coordinator: Arc<Coordinator>,
    gate: tokio::sync::Semaphore,
    entered: AtomicBool,
    landed: Mutex<Vec<bool>>,
}

impl Orders for Gated {
    fn edit(&self, edit: Edit) -> BoxFuture<'_, Result<(), NotOrdered>> {
        classified(async move {
            let un_removes = match edit {
                Edit::RemoveAccount { removed, .. } => Some(removed),
                _ => None,
            };
            if un_removes == Some(true) {
                self.entered.store(true, Ordering::SeqCst);
                drop(self.gate.acquire().await.unwrap());
            }
            let answer = self.coordinator.edit(edit).await.map(|_| ());
            if let Some(removed) = un_removes {
                self.landed.lock().unwrap().push(removed);
            }
            answer
        })
    }
}

fn gated(rig: &Rig) -> Arc<Gated> {
    Arc::new(Gated {
        coordinator: rig.coordinator.clone(),
        gate: tokio::sync::Semaphore::new(0),
        entered: AtomicBool::new(false),
        landed: Mutex::new(Vec::new()),
    })
}

async fn owed_here(rig: &Rig) -> AccountId {
    let old = removed_here(rig, "a@example.com").await;
    std::fs::write(re_removal(rig, old), "").unwrap();
    rig.coordinator
        .edit(Edit::RemoveAccount {
            provider: Provider::Claude,
            identity: identity("a@example.com"),
            removed: false,
            re_add: None,
        })
        .await
        .unwrap();
    old
}

#[tokio::test]
async fn a_re_add_that_starts_while_the_keeper_re_removes_lands_after_it_and_stays_added() {
    let mut rig = Rig::new();
    let old = owed_here(&rig).await;
    let gated = gated(&rig);
    let orders: Arc<dyn Orders> = gated.clone();
    rig.rebuilt(orders, quick());
    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until("the keeper sends the owed re-removal", || {
        gated.entered.load(Ordering::SeqCst)
    })
    .await;

    rig.answer(&signed_in("a@example.com"));
    rig.go();
    let (re_add, _) = rig.sign_ins.start().await.unwrap();
    until("the re-add starts", || {
        lock(&rig.sign_ins.inner.re_adding).contains(&identity("a@example.com"))
    })
    .await;
    tokio::time::sleep(quick().recheck * 3).await;
    gated.gate.add_permits(64);
    let outcome = rig.ended(re_add).await;
    tokio::time::sleep(quick().recheck * 6).await;
    keeper.abort();

    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    assert_eq!(*gated.landed.lock().unwrap(), vec![true, false]);
    assert!(rig.removed().is_empty());
    let records = rig.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert!(!records[0].removed);
    assert_eq!(records[0].id, old);
    assert!(!re_removal(&rig, old).exists());
}

#[tokio::test]
async fn the_order_keeper_sends_nothing_for_an_identity_being_re_added() {
    let mut rig = Rig::new();
    let old = owed_here(&rig).await;
    let gated = gated(&rig);
    gated.gate.add_permits(64);
    let orders: Arc<dyn Orders> = gated.clone();
    rig.rebuilt(orders, quick());
    lock(&rig.sign_ins.inner.re_adding).insert(identity("a@example.com"));

    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    tokio::time::sleep(quick().recheck * 6).await;
    assert!(gated.landed.lock().unwrap().is_empty());
    assert!(re_removal(&rig, old).exists());

    lock(&rig.sign_ins.inner.re_adding).remove(&identity("a@example.com"));
    until("the keeper sends the owed re-removal", || {
        rig.removed() == vec![identity("a@example.com")]
    })
    .await;
    until("the keeper clears what it sent", || {
        !re_removal(&rig, old).exists()
    })
    .await;
    keeper.abort();
    assert_eq!(*gated.landed.lock().unwrap(), vec![true]);
}

#[tokio::test]
async fn an_append_an_older_coordinator_refuses_stays_owed_until_the_keeper_sends_it() {
    let mut rig = Rig::new();
    let older = Arc::new(NotYetUpgraded {
        coordinator: rig.coordinator.clone(),
        upgraded: AtomicBool::new(false),
        tries: AtomicUsize::new(0),
    });
    let orders: Arc<dyn Orders> = older.clone();
    rig.rebuilt(orders, quick());

    let (id, outcome) = rig.signed_in_as("a@example.com").await;
    assert!(matches!(outcome, Outcome::SignedIn { .. }), "{outcome:?}");
    let owing = rig.accounts().join(id.to_string()).join(ADDING);
    assert!(owing.exists());
    let keeper = tokio::spawn(rig.sign_ins.clone().keep_order());
    until("the keeper meets the older coordinator", || {
        older.tries.load(Ordering::SeqCst) >= 2
    })
    .await;
    assert!(owing.exists());
    assert!(rig.order().is_empty());

    older.upgraded.store(true, Ordering::SeqCst);
    until(
        "the keeper appends the account once the coordinator is upgraded",
        || rig.order() == vec![identity("a@example.com")],
    )
    .await;
    until("the keeper clears what it sent", || !owing.exists()).await;
    keeper.abort();
}
