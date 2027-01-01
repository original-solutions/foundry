use std::sync::{Arc, Mutex, MutexGuard};

use foundry_proto::factory::{
    FactoryBody, QueueNote, QueueNoteState, QueuePlace, QueuePress, QueueRecord, RunEvent, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::Stamp;

use crate::factory::ledger::Hide;
use crate::factory::ledger::read;
use crate::factory::ledger::steps::Step;
use crate::factory::runs::progress::read_progress;
use crate::lock::lock;
use crate::secrets::if_read;
use crate::store::{Applied, Store, StoreError};

pub const OUT_LABEL: &str = "queue:out";
pub const OUT_LABEL_COLOR: &str = "d4c5f9";
pub const OUT_LABEL_DESCRIPTION: &str = "Taken out of the merge queue";
pub const TAKEN_OUT: &str = "taken-out";
pub const NOTE_MOVED: &str = "another coordinator took over before the Release Manager answered the note, so it is not known whether the note was read";

#[derive(Debug, thiserror::Error)]
pub enum QueueError {
    #[error(
        "the merge queue of project {project} is held under generation {held}, above this machine's {mine}"
    )]
    Superseded {
        project: ProjectId,
        held: u64,
        mine: u64,
    },
    #[error("the merge queue of project {project} was not stored: {applied:?}")]
    NotStored {
        project: ProjectId,
        applied: Applied,
    },
    #[error("the secret store could not be read, so the press was not recorded")]
    SecretsUnreadable,
    #[error("the secret store could not be read, so the order was not recorded")]
    ReasonUnreadable,
    #[error("the secret store could not be read, so the note was not recorded")]
    NoteUnreadable,
    #[error("the Release Manager is still answering another note")]
    NoteSent,
    #[error("a hold key named by the press holds a secret, so the press was not recorded")]
    SecretInKey,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press(QueuePress);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order(Vec<QueuePlace>);

impl Order {
    pub fn places(&self) -> &[QueuePlace] {
        &self.0
    }
}

#[derive(Clone)]
pub struct QueueRecords {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    generation: u64,
    hide: Hide,
}

impl QueueRecords {
    pub fn new(store: Arc<Mutex<Store>>, me: MachineId, generation: u64, hide: Hide) -> Self {
        Self {
            store,
            me,
            generation,
            hide,
        }
    }

    pub fn read(&self, project: ProjectId) -> Result<Option<QueueRecord>, StoreError> {
        Ok(self.lock().queue_record(project)?.map(|held| held.record))
    }

    pub fn adopt(&self, project: ProjectId) -> Result<Option<QueueRecord>, QueueError> {
        self.adopted(&mut self.lock(), project)
    }

    pub fn press(
        &self,
        run: RunId,
        head: String,
        waives: Vec<String>,
    ) -> Result<Press, QueueError> {
        let mut kept: Vec<String> = Vec::new();
        for key in waives {
            let hidden = if_read(&key, (self.hide)(&key)).ok_or(QueueError::SecretsUnreadable)?;
            if hidden != key {
                return Err(QueueError::SecretInKey);
            }
            if key != TAKEN_OUT && !kept.contains(&key) {
                kept.push(key);
            }
        }
        Ok(Press(QueuePress {
            run,
            head,
            waives: kept,
        }))
    }

    pub fn add(&self, project: ProjectId, Press(press): Press) -> Result<(), QueueError> {
        self.change(project, |record| {
            let held = record
                .presses
                .iter_mut()
                .find(|held| held.run == press.run && held.head == press.head);
            if let Some(held) = held {
                for key in press.waives {
                    if !held.waives.contains(&key) {
                        held.waives.push(key);
                    }
                }
                return;
            }
            record.presses.retain(|held| held.run != press.run);
            record.presses.push(press);
        })
    }

    pub fn take_out(&self, project: ProjectId, run: &RunId) -> Result<(), QueueError> {
        self.change(project, |record| {
            record.presses.retain(|press| press.run != *run);
            record.next.retain(|marked| marked != run);
            record.order.retain(|place| place.run != *run);
        })
    }

    pub fn reasoned(&self, mut places: Vec<QueuePlace>) -> Result<Order, QueueError> {
        for place in &mut places {
            place.why =
                if_read(&place.why, (self.hide)(&place.why)).ok_or(QueueError::ReasonUnreadable)?;
        }
        Ok(Order(places))
    }

    pub fn give(&self, project: ProjectId, Order(places): Order) -> Result<(), QueueError> {
        self.change(project, |record| record.order = places)
    }

    pub fn keep_places(
        &self,
        project: ProjectId,
        keep: impl Fn(&QueuePlace) -> bool,
    ) -> Result<Vec<QueuePlace>, QueueError> {
        let held = self.read(project)?;
        let order = held.map(|record| record.order).unwrap_or_default();
        if order.iter().all(&keep) {
            return Ok(order);
        }
        self.change(project, |record| {
            record.order.retain(&keep);
            record.order.clone()
        })
    }

    pub fn next(&self, project: ProjectId, run: &RunId) -> Result<bool, QueueError> {
        self.change(project, |record| {
            let marked = !record.next.contains(run);
            if marked {
                record.next.push(run.clone());
            }
            marked
        })
    }

    pub fn ask_try_again(&self, project: ProjectId) -> Result<(), QueueError> {
        self.change(project, |record| record.try_again = true)
    }

    pub fn take_try_again(&self, project: ProjectId) -> Result<bool, QueueError> {
        self.change(project, |record| std::mem::take(&mut record.try_again))
    }

    pub fn note(
        &self,
        project: ProjectId,
        reply: Stamp,
        index: u32,
        text: &str,
    ) -> Result<(), QueueError> {
        let text = if_read(text, (self.hide)(text)).ok_or(QueueError::NoteUnreadable)?;
        self.change(project, |record| match &record.note {
            Some(held) if held.is(reply, index) => Ok(()),
            Some(held) if held.state == QueueNoteState::Sent => Err(QueueError::NoteSent),
            _ => {
                record.note = Some(QueueNote {
                    reply,
                    index,
                    text,
                    state: QueueNoteState::Waiting,
                });
                Ok(())
            }
        })?
    }

    pub fn move_note(
        &self,
        project: ProjectId,
        reply: Stamp,
        index: u32,
        from: &QueueNoteState,
        to: QueueNoteState,
    ) -> Result<bool, QueueError> {
        self.change(project, |record| match &mut record.note {
            Some(note) if note.is(reply, index) && note.state == *from => {
                note.state = to;
                true
            }
            _ => false,
        })
    }

    pub fn end_note(&self, project: ProjectId, why: &str) -> Result<(), QueueError> {
        if self
            .read(project)?
            .is_none_or(|record| record.note.is_none())
        {
            return Ok(());
        }
        let reason = why.to_owned();
        self.change(project, |record| {
            if let Some(note) = &mut record.note {
                match note.state {
                    QueueNoteState::Waiting => note.state = QueueNoteState::Refused { reason },
                    QueueNoteState::Sent => note.state = QueueNoteState::Failed { reason },
                    _ => {}
                }
            }
        })
    }

    fn change<T>(
        &self,
        project: ProjectId,
        edit: impl FnOnce(&mut QueueRecord) -> T,
    ) -> Result<T, QueueError> {
        let mut store = self.lock();
        let held = self
            .adopted(&mut store, project)?
            .unwrap_or_else(|| QueueRecord::new(project, self.generation));
        let mut record = held.clone();
        let made = edit(&mut record);
        if record == held {
            return Ok(made);
        }
        drop_finished(&store, &mut record)?;
        if record != held {
            self.put(&mut store, record)?;
        }
        Ok(made)
    }

    fn adopted(
        &self,
        store: &mut Store,
        project: ProjectId,
    ) -> Result<Option<QueueRecord>, QueueError> {
        let Some(held) = store.queue_record(project)? else {
            return Ok(None);
        };
        if held.record.generation > self.generation {
            return Err(QueueError::Superseded {
                project,
                held: held.record.generation,
                mine: self.generation,
            });
        }
        if held.record.generation == self.generation {
            return Ok(Some(held.record));
        }
        let mut mine = QueueRecord {
            generation: self.generation,
            ..held.record
        };
        if let Some(note) = &mut mine.note
            && matches!(note.state, QueueNoteState::Waiting | QueueNoteState::Sent)
        {
            note.state = QueueNoteState::Failed {
                reason: NOTE_MOVED.to_owned(),
            };
        }
        self.put(store, mine.clone())?;
        Ok(Some(mine))
    }

    fn put(&self, store: &mut Store, record: QueueRecord) -> Result<(), QueueError> {
        let project = record.project;
        match store.write_own_factory(self.me, FactoryBody::Queue(record))? {
            (_, Applied::Stored) => Ok(()),
            (_, applied) => Err(QueueError::NotStored { project, applied }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

pub fn waiting(events: &[RunEvent]) -> bool {
    events
        .iter()
        .filter_map(Step::of)
        .fold(false, |waiting, step| match step {
            Step::QueueJoined { .. } => true,
            Step::QueueLeft { .. }
            | Step::QueueSentBack { .. }
            | Step::QueueHeld { .. }
            | Step::MergeRecorded { .. } => false,
            _ => waiting,
        })
}

fn drop_finished(store: &Store, record: &mut QueueRecord) -> Result<(), StoreError> {
    let mut finished: Vec<RunId> = Vec::new();
    for run in record
        .next
        .iter()
        .chain(record.presses.iter().map(|press| &press.run))
        .chain(record.order.iter().map(|place| &place.run))
    {
        if !finished.contains(run) && read_progress(&read::events(store, run)?).finished {
            finished.push(run.clone());
        }
    }
    record.next.retain(|run| !finished.contains(run));
    record
        .presses
        .retain(|press| !finished.contains(&press.run));
    record.order.retain(|place| !finished.contains(&place.run));
    Ok(())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use foundry_proto::factory::FactoryRecord;
    use tempfile::TempDir;

    use super::*;
    use crate::factory::ledger::events::{Cause, CauseStep, Event, Outcome};
    use crate::factory::ledger::steps::{
        QueueHeldKind, QueueJoinedBy, QueueResult, QueueSentBack, QueueSteppedOut,
    };

    const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
    const MOVED: &str = "0123456789abcdef0123456789abcdef01234567";

    struct Machine {
        _dir: TempDir,
        store: Arc<Mutex<Store>>,
        me: MachineId,
    }

    fn machine() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        Machine {
            _dir: dir,
            store: Arc::new(Mutex::new(store)),
            me: MachineId::random(),
        }
    }

    impl Machine {
        fn queue(&self, generation: u64) -> QueueRecords {
            self.hiding(generation, |text| text.replace("SECRET", "[hidden]"))
        }

        fn hiding(&self, generation: u64, hide: fn(&str) -> String) -> QueueRecords {
            QueueRecords::new(self.store.clone(), self.me, generation, Arc::new(hide))
        }

        fn records(&self, owner: MachineId) -> Vec<FactoryRecord> {
            self.store
                .lock()
                .unwrap()
                .factory_since(owner, 0, 100)
                .unwrap()
        }

        fn write(&self, run: &RunId, event: &Event) {
            crate::factory::ledger::Ledger::new(
                self.store.clone(),
                self.me,
                1,
                Arc::new(str::to_owned),
            )
            .write(run, event, &Cause::new(CauseStep::Pass, "test"))
            .unwrap();
        }

        fn takes(&self, from: &Machine) {
            for record in from.records(from.me) {
                let applied = self
                    .store
                    .lock()
                    .unwrap()
                    .apply_factory(&record, from.me)
                    .unwrap();
                assert_eq!(applied, Applied::Stored);
            }
        }
    }

    fn run(issue: u64) -> RunId {
        RunId::new("acme/app", issue, 1).unwrap()
    }

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|&key| key.to_owned()).collect()
    }

    fn add(queue: &QueueRecords, project: ProjectId, issue: u64, head: &str, waives: &[&str]) {
        let press = queue
            .press(run(issue), head.to_owned(), keys(waives))
            .unwrap();
        queue.add(project, press).unwrap();
    }

    fn pressed(issue: u64, head: &str, waives: &[&str]) -> QueuePress {
        QueuePress {
            run: run(issue),
            head: head.to_owned(),
            waives: keys(waives),
        }
    }

    #[test]
    fn a_press_keeps_its_head_and_the_keys_it_waives() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        add(&queue, project, 7, HEAD, &["title", "taken-out", "title"]);
        assert_eq!(
            queue.read(project).unwrap(),
            Some(QueueRecord {
                presses: vec![pressed(7, HEAD, &["title"])],
                ..QueueRecord::new(project, 3)
            })
        );
    }

    #[test]
    fn a_second_press_adds_its_keys_and_one_for_a_new_head_replaces_the_old() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        add(&queue, project, 7, HEAD, &["title"]);
        add(&queue, project, 8, HEAD, &["body"]);
        add(&queue, project, 7, HEAD, &["title", "body"]);
        assert_eq!(
            queue.read(project).unwrap().unwrap().presses,
            [
                pressed(7, HEAD, &["title", "body"]),
                pressed(8, HEAD, &["body"])
            ]
        );
        add(&queue, project, 7, MOVED, &["comment"]);
        assert_eq!(
            queue.read(project).unwrap().unwrap().presses,
            [pressed(8, HEAD, &["body"]), pressed(7, MOVED, &["comment"])]
        );
    }

    #[test]
    fn a_key_with_a_secret_and_a_store_that_cannot_be_read_both_refuse_the_press() {
        let machine = machine();
        let secret = machine
            .queue(3)
            .press(run(7), HEAD.into(), keys(&["title", "a SECRET"]))
            .unwrap_err();
        assert!(matches!(secret, QueueError::SecretInKey), "{secret}");
        assert!(!secret.to_string().contains("SECRET"));
        let unreadable = machine
            .hiding(3, |_| crate::secrets::HIDDEN_UNREADABLE.to_owned())
            .press(run(7), HEAD.into(), keys(&["title"]))
            .unwrap_err();
        assert!(
            matches!(unreadable, QueueError::SecretsUnreadable),
            "{unreadable}"
        );
        assert_eq!(machine.records(machine.me), []);
    }

    #[test]
    fn marks_keep_the_order_they_were_made_in_and_a_run_is_marked_once() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        assert!(queue.next(project, &run(9)).unwrap());
        assert!(queue.next(project, &run(7)).unwrap());
        assert!(!queue.next(project, &run(9)).unwrap());
        assert_eq!(queue.read(project).unwrap().unwrap().next, [run(9), run(7)]);
    }

    #[test]
    fn taking_a_run_out_removes_only_its_own_press_and_mark() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        queue.take_out(project, &run(9)).unwrap();
        assert_eq!(machine.records(machine.me), [], "nothing to remove");
        for issue in [7, 9, 8] {
            add(&queue, project, issue, HEAD, &["title"]);
            assert!(queue.next(project, &run(issue)).unwrap());
        }
        queue.ask_try_again(project).unwrap();
        queue.take_out(project, &run(9)).unwrap();
        assert_eq!(
            queue.read(project).unwrap(),
            Some(QueueRecord {
                next: vec![run(7), run(8)],
                presses: vec![pressed(7, HEAD, &["title"]), pressed(8, HEAD, &["title"])],
                try_again: true,
                stops: Vec::new(),
                ..QueueRecord::new(project, 3)
            })
        );
    }

    #[test]
    fn try_again_is_taken_once_and_can_be_asked_again() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        assert!(!queue.take_try_again(project).unwrap());
        assert_eq!(machine.records(machine.me), []);
        for _ in 0..2 {
            queue.ask_try_again(project).unwrap();
            assert!(queue.take_try_again(project).unwrap());
            assert!(!queue.take_try_again(project).unwrap());
        }
        assert!(!queue.take_try_again(ProjectId::random()).unwrap());
    }

    #[test]
    fn a_new_coordinator_copies_the_last_record_before_it_writes_and_leaves_the_firsts_alone() {
        let (first, second) = (machine(), machine());
        let project = ProjectId::random();
        let before = first.queue(3);
        add(&before, project, 7, HEAD, &["title"]);
        before.next(project, &run(7)).unwrap();
        before.ask_try_again(project).unwrap();
        let ordered = QueueRecord {
            order: vec![QueuePlace {
                run: run(8),
                head: HEAD.into(),
                why: "it is small".into(),
            }],
            ..before.read(project).unwrap().unwrap()
        };
        before
            .put(&mut first.store.lock().unwrap(), ordered.clone())
            .unwrap();
        second.takes(&first);
        let firsts = second.records(first.me);
        assert_eq!(firsts.len(), 1);

        let after = second.queue(4);
        let writes = AtomicU64::new(0);
        after
            .change(project, |record| {
                assert_eq!(
                    *record,
                    QueueRecord {
                        generation: 4,
                        ..ordered.clone()
                    }
                );
                writes.fetch_add(1, Ordering::SeqCst);
                record.next.push(run(8));
            })
            .unwrap();
        assert_eq!(writes.load(Ordering::SeqCst), 1);

        let mine = second.records(second.me);
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].version, 2, "the copy is written, then the change");
        assert_eq!(
            mine[0].body,
            FactoryBody::Queue(QueueRecord {
                generation: 4,
                next: vec![run(7), run(8)],
                ..ordered
            })
        );
        assert_eq!(second.records(first.me), firsts);
    }

    #[test]
    fn adopting_copies_once_and_writes_nothing_when_nothing_is_held() {
        let (first, second) = (machine(), machine());
        let project = ProjectId::random();
        assert_eq!(second.queue(4).adopt(project).unwrap(), None);
        assert_eq!(second.records(second.me), []);
        first.queue(3).next(project, &run(7)).unwrap();
        second.takes(&first);
        let copied = QueueRecord {
            next: vec![run(7)],
            ..QueueRecord::new(project, 4)
        };
        for _ in 0..2 {
            assert_eq!(
                second.queue(4).adopt(project).unwrap(),
                Some(copied.clone())
            );
        }
        assert_eq!(second.records(second.me)[0].version, 1);
    }

    #[test]
    fn a_machine_whose_generation_is_behind_writes_nothing() {
        let (first, second) = (machine(), machine());
        let project = ProjectId::random();
        second.queue(4).next(project, &run(7)).unwrap();
        first.takes(&second);
        let queue = first.queue(3);
        let refused = [
            queue.adopt(project).map(drop),
            queue.next(project, &run(8)).map(drop),
            queue.ask_try_again(project),
            queue.take_try_again(project).map(drop),
        ];
        for refused in refused {
            assert!(
                matches!(
                    refused,
                    Err(QueueError::Superseded {
                        held: 4,
                        mine: 3,
                        ..
                    })
                ),
                "{refused:?}"
            );
        }
        assert_eq!(first.records(first.me), []);
    }

    #[test]
    fn a_change_drops_the_presses_and_marks_of_runs_that_finished() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        for issue in [7, 8, 9] {
            add(&queue, project, issue, HEAD, &[]);
            queue.next(project, &run(issue)).unwrap();
        }
        machine.write(
            &run(8),
            &Event::Finished {
                outcome: Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
        queue.ask_try_again(project).unwrap();
        let held = queue.read(project).unwrap().unwrap();
        assert_eq!(held.next, [run(7), run(9)]);
        assert_eq!(held.presses, [pressed(7, HEAD, &[]), pressed(9, HEAD, &[])]);
    }

    #[test]
    fn a_call_that_changes_nothing_looks_for_no_finished_run() {
        let machine = machine();
        let project = ProjectId::random();
        let queue = machine.queue(3);
        for issue in [7, 8] {
            queue.next(project, &run(issue)).unwrap();
        }
        machine.write(
            &run(8),
            &Event::Finished {
                outcome: Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
        let next = || queue.read(project).unwrap().unwrap().next;
        assert_eq!(next(), [run(7), run(8)]);
        queue.ask_try_again(project).unwrap();
        assert_eq!(next(), [run(7)]);
    }

    mod the_order {
        use super::*;
        use crate::secrets::HIDDEN_UNREADABLE;

        fn place(issue: u64, why: &str) -> QueuePlace {
            QueuePlace {
                run: run(issue),
                head: HEAD.to_owned(),
                why: why.to_owned(),
            }
        }

        fn given(machine: &Machine, project: ProjectId) -> QueueRecords {
            let queue = machine.queue(3);
            let places = vec![
                place(9, "it fixes the build"),
                place(7, "small"),
                place(8, ""),
            ];
            let order = queue.reasoned(places).unwrap();
            queue.give(project, order).unwrap();
            queue
        }

        #[test]
        fn an_order_is_kept_with_its_reasons_and_a_later_coordinator_reads_it() {
            let machine = machine();
            let project = ProjectId::random();
            given(&machine, project);
            let later = machine.queue(4).adopt(project).unwrap().unwrap();
            assert_eq!(
                later.order,
                [
                    place(9, "it fixes the build"),
                    place(7, "small"),
                    place(8, "")
                ]
            );
        }

        #[test]
        fn a_secret_in_a_reason_is_never_stored() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            let order = queue.reasoned(vec![place(9, "uses SECRET")]).unwrap();
            assert_eq!(order.places(), [place(9, "uses [hidden]")]);
            queue.give(project, order).unwrap();
            let held = queue.read(project).unwrap().unwrap();
            assert_eq!(held.order, [place(9, "uses [hidden]")]);
        }

        #[test]
        fn an_order_whose_reasons_cannot_be_checked_for_secrets_is_refused() {
            let machine = machine();
            let queue = machine.hiding(3, |_| HIDDEN_UNREADABLE.to_owned());
            let refused = queue.reasoned(vec![place(9, "small")]).unwrap_err();
            assert_eq!(
                refused.to_string(),
                "the secret store could not be read, so the order was not recorded"
            );
        }

        #[test]
        fn a_reason_that_is_the_unread_text_itself_is_taken_when_the_secrets_were_read() {
            let machine = machine();
            let order = machine.queue(3).reasoned(vec![place(9, HIDDEN_UNREADABLE)]);
            assert_eq!(order.unwrap().places(), [place(9, HIDDEN_UNREADABLE)]);
        }

        #[test]
        fn the_reasons_stored_stay_as_they_are_when_the_secrets_cannot_be_read() {
            let machine = machine();
            let project = ProjectId::random();
            given(&machine, project);
            let kept = machine
                .hiding(3, |_| HIDDEN_UNREADABLE.to_owned())
                .keep_places(project, |place| place.run != run(8))
                .unwrap();
            assert_eq!(kept, [place(9, "it fixes the build"), place(7, "small")]);
            let held = machine.queue(3).read(project).unwrap().unwrap();
            assert_eq!(held.order, kept);
        }

        #[test]
        fn one_taken_out_leaves_the_order_and_so_does_one_whose_run_finished() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = given(&machine, project);
            queue.take_out(project, &run(9)).unwrap();
            assert_eq!(
                queue.read(project).unwrap().unwrap().order,
                [place(7, "small"), place(8, "")]
            );
            machine.write(
                &run(7),
                &Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            );
            queue.ask_try_again(project).unwrap();
            assert_eq!(queue.read(project).unwrap().unwrap().order, [place(8, "")]);
        }

        #[test]
        fn clearing_an_order_that_was_never_given_writes_nothing() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            assert_eq!(queue.keep_places(project, |_| false).unwrap(), []);
            let nothing = queue.reasoned(Vec::new()).unwrap();
            queue.give(project, nothing).unwrap();
            assert_eq!(machine.records(machine.me), []);
        }
    }

    #[test]
    fn a_run_waits_from_joining_until_it_leaves_whatever_an_older_build_wrote() {
        let head = || HEAD.to_owned();
        let joined = Step::QueueJoined {
            head: head(),
            by: QueueJoinedBy::Press,
        };
        let building = Step::QueueBuilding { head: head(), k: 1 };
        let red = Step::QueueResult {
            head: head(),
            k: 1,
            result: QueueResult::Failed {
                checks: "ci".into(),
            },
        };
        let left = Step::QueueLeft {
            head: head(),
            why: "taken out".into(),
        };
        let sent_back = Step::QueueSentBack {
            head: head(),
            why: QueueSentBack::Conflict,
        };
        let stepped_out = Step::QueueSteppedOut {
            head: head(),
            k: 1,
            why: QueueSteppedOut::Beside { pull: 12 },
        };
        let held = Step::QueueHeld {
            head: head(),
            k: 1,
            kind: QueueHeldKind::NothingToMerge,
            words: "It waits for you".into(),
        };
        let passed = Step::parse(&format!("gate-passed {HEAD} 1"));
        let merged = Step::MergeRecorded {
            head: HEAD.into(),
            sha: HEAD.into(),
        };
        for (steps, expected) in [
            (vec![], false),
            (vec![&passed], false),
            (vec![&joined], true),
            (vec![&joined, &passed], true),
            (vec![&joined, &building], true),
            (vec![&joined, &building, &red], true),
            (vec![&joined, &left], false),
            (vec![&joined, &sent_back], false),
            (vec![&joined, &left, &joined], true),
            (vec![&joined, &building, &stepped_out], true),
            (vec![&joined, &building, &stepped_out, &left], false),
            (vec![&joined, &held], false),
            (vec![&joined, &merged], false),
        ] {
            let machine = machine();
            for step in &steps {
                machine.write(
                    &run(7),
                    &Event::StepChanged {
                        step: step.to_string(),
                    },
                );
            }
            let events = read::events(&machine.store.lock().unwrap(), &run(7)).unwrap();
            assert_eq!(events.len(), steps.len());
            assert_eq!(waiting(&events), expected, "{steps:?}");
        }
    }

    mod queue_note {
        use super::*;

        fn reply(seq: u64) -> Stamp {
            Stamp {
                seq,
                by: MachineId(uuid::Uuid::from_u128(1)),
            }
        }

        fn state(queue: &QueueRecords, project: ProjectId) -> Option<(String, QueueNoteState)> {
            let record = queue.read(project).unwrap()?;
            record.note.map(|note| (note.text, note.state))
        }

        #[test]
        fn a_note_waits_and_the_same_one_pressed_again_changes_nothing() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            queue.note(project, reply(1), 0, "#7 first").unwrap();
            let waiting = Some(("#7 first".to_owned(), QueueNoteState::Waiting));
            assert_eq!(state(&queue, project), waiting);
            assert!(
                queue
                    .move_note(
                        project,
                        reply(1),
                        0,
                        &QueueNoteState::Waiting,
                        QueueNoteState::Sent
                    )
                    .unwrap()
            );
            queue.note(project, reply(1), 0, "#7 first").unwrap();
            let sent = Some(("#7 first".to_owned(), QueueNoteState::Sent));
            assert_eq!(state(&queue, project), sent);
        }

        #[test]
        fn another_note_is_refused_while_one_is_being_answered_and_taken_after() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            queue.note(project, reply(1), 0, "#7 first").unwrap();
            queue
                .move_note(
                    project,
                    reply(1),
                    0,
                    &QueueNoteState::Waiting,
                    QueueNoteState::Sent,
                )
                .unwrap();
            assert!(matches!(
                queue.note(project, reply(2), 0, "#8 first"),
                Err(QueueError::NoteSent)
            ));
            queue
                .move_note(
                    project,
                    reply(1),
                    0,
                    &QueueNoteState::Sent,
                    QueueNoteState::NoReply,
                )
                .unwrap();
            queue.note(project, reply(2), 0, "#8 first").unwrap();
            let waiting = Some(("#8 first".to_owned(), QueueNoteState::Waiting));
            assert_eq!(state(&queue, project), waiting);
        }

        #[test]
        fn a_note_moves_only_from_where_it_is() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            queue.note(project, reply(1), 0, "#7 first").unwrap();
            let moved = queue.move_note(
                project,
                reply(1),
                0,
                &QueueNoteState::Sent,
                QueueNoteState::NoReply,
            );
            assert!(!moved.unwrap());
            let waiting = Some(("#7 first".to_owned(), QueueNoteState::Waiting));
            assert_eq!(state(&queue, project), waiting);
        }

        #[test]
        fn a_note_that_took_the_place_of_the_one_read_does_not_move() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            queue.note(project, reply(1), 0, "#7 first").unwrap();
            queue.note(project, reply(2), 0, "#8 first").unwrap();
            let (from, to) = (QueueNoteState::Waiting, QueueNoteState::Sent);
            for (reply, index) in [(reply(1), 0), (reply(2), 1)] {
                let moved = queue.move_note(project, reply, index, &from, to.clone());
                assert!(!moved.unwrap());
            }
            let waiting = Some(("#8 first".to_owned(), from.clone()));
            assert_eq!(state(&queue, project), waiting);
            assert!(queue.move_note(project, reply(2), 0, &from, to).unwrap());
        }

        #[test]
        fn a_queue_that_stops_refuses_a_note_not_yet_sent_and_fails_one_that_was() {
            let machine = machine();
            let queue = machine.queue(3);
            let (early, late, none) = (
                ProjectId::random(),
                ProjectId::random(),
                ProjectId::random(),
            );
            for project in [early, late] {
                queue.note(project, reply(1), 0, "#7 first").unwrap();
            }
            queue
                .move_note(
                    late,
                    reply(1),
                    0,
                    &QueueNoteState::Waiting,
                    QueueNoteState::Sent,
                )
                .unwrap();
            for project in [early, late, none] {
                queue.end_note(project, "it is off").unwrap();
            }
            let reason = "it is off".to_owned();
            assert_eq!(
                state(&queue, early).unwrap().1,
                QueueNoteState::Refused {
                    reason: reason.clone()
                }
            );
            assert_eq!(
                state(&queue, late).unwrap().1,
                QueueNoteState::Failed { reason }
            );
            assert_eq!(queue.read(none).unwrap(), None);
        }

        #[test]
        fn a_note_an_earlier_holder_took_is_never_sent_by_the_next() {
            for sent in [false, true] {
                let (first, second) = (machine(), machine());
                let project = ProjectId::random();
                let before = first.queue(3);
                before.note(project, reply(1), 0, "#7 first").unwrap();
                if sent {
                    before
                        .move_note(
                            project,
                            reply(1),
                            0,
                            &QueueNoteState::Waiting,
                            QueueNoteState::Sent,
                        )
                        .unwrap();
                }
                second.takes(&first);
                let after = second.queue(4);
                after.ask_try_again(project).unwrap();
                assert_eq!(
                    state(&after, project).unwrap().1,
                    QueueNoteState::Failed {
                        reason: NOTE_MOVED.to_owned()
                    },
                    "sent: {sent}"
                );
            }
        }

        #[test]
        fn a_secret_in_a_note_is_hidden_and_one_that_cannot_be_checked_is_not_kept() {
            let machine = machine();
            let project = ProjectId::random();
            let queue = machine.queue(3);
            queue.note(project, reply(1), 0, "use SECRET").unwrap();
            assert_eq!(state(&queue, project).unwrap().0, "use [hidden]");
            let blind = machine.hiding(3, |_| crate::secrets::HIDDEN_UNREADABLE.to_owned());
            assert!(matches!(
                blind.note(project, reply(2), 0, "#8 first"),
                Err(QueueError::NoteUnreadable)
            ));
            assert_eq!(state(&queue, project).unwrap().0, "use [hidden]");
        }
    }
}
